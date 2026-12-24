//! Starts Claude Code and speaks its `stream-json` with it. Everything Styr knows about that format is here and in
//! `threads::Live::on_line`. What it knows about Claude Code's commands is here, and about its files in `conversations`.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Poll, ready};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, watch};

pub mod conversations;

/// Modes the window may ask for. The one that skips every question is left out on purpose.
pub const MODES: [&str; 4] = ["default", "acceptEdits", "plan", "auto"];

/// Set by a Claude Code this server was started from; they would make ours believe it runs inside that one.
const NOT_OURS: [&str; 5] =
    ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CODE_CHILD_SESSION"];

pub struct Start<'a> {
    pub cwd: &'a str,
    pub model: Option<&'a str>,
    pub mode: Option<&'a str>,
    pub resume: Option<&'a str>,
    /// Lets Claude Code make a working copy of the folder with this name and start in it.
    pub copy: Option<&'a str>,
}

pub enum Out {
    Line(Value),
    /// It ended, with its exit code, the last it wrote about errors, and whether that proves which messages it read.
    Gone(Option<i32>, String, bool),
}

/// How far an answer has come on its way to the engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    Waiting,
    /// The operating system has some of it, but not known to be all.
    Begun,
    Written,
    TakenBack,
}

/// An answer on its way to the engine. The thread and the writer share it, and its lock decides which of them was first.
pub struct Answer {
    stage: Mutex<Stage>,
    /// What closed this particular reply while its receipt was pending.
    pub(crate) failure: OnceLock<&'static str>,
}

impl Answer {
    pub(crate) fn waiting() -> Self {
        Self { stage: Mutex::new(Stage::Waiting), failure: OnceLock::new() }
    }

    fn stage(&self) -> std::sync::MutexGuard<'_, Stage> {
        self.stage.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn written() -> Self {
        let answer = Self::waiting();
        *answer.stage() = Stage::Written;
        answer
    }

    /// From now on no more of it is written, unless all of it already was. Says how far it had come. After `Begun` the
    /// engine's input ends in half a line, so nothing more can be said to it.
    pub fn take_back(&self) -> Stage {
        let mut stage = self.stage();
        let was = *stage;
        if was != Stage::Written {
            *stage = Stage::TakenBack;
        }
        was
    }
}

struct Outgoing {
    message: Value,
    answer: Option<(Arc<Answer>, oneshot::Sender<()>)>,
}

/// A running Claude Code. Dropping it closes its input, which ends it.
pub struct Proc {
    pub pid: Option<u32>,
    #[cfg(windows)]
    pub(crate) copy_job: Option<Arc<crate::copy_job::CopyJob>>,
    input: mpsc::UnboundedSender<Outgoing>,
    ended: watch::Receiver<bool>,
    end: Arc<End>,
}

/// How a program ended.
#[derive(Default)]
struct End {
    /// By itself. For an `ssh` that also means that the agent over there did.
    clean: AtomicBool,
    /// Styr killed it. Windows gives such a program an ordinary exit code.
    killed: AtomicBool,
}

/// Waits for a program to end. What is known of how is in `end` before anyone can hear of it.
fn follow(mut child: Child, ending: watch::Sender<bool>, end: Arc<End>) -> tokio::task::JoinHandle<Option<i32>> {
    tokio::spawn(async move {
        let status = child.wait().await;
        let code = status.as_ref().ok().and_then(|s| s.code());
        // `ssh` gives 255 when the connection fails.
        if code.is_some_and(|code| code != 255) && !end.killed.load(Ordering::Relaxed) {
            end.clean.store(true, Ordering::Relaxed);
        }
        ending.send_replace(status.is_ok());
        code
    })
}

/// One that has been told to end, by a closed input or a kill, and may still be doing so.
#[derive(Clone)]
pub struct Ending {
    pid: Option<u32>,
    #[cfg(windows)]
    copy_job: Option<Arc<crate::copy_job::CopyJob>>,
    ended: watch::Receiver<bool>,
    end: Arc<End>,
    /// The user has been told that it stays.
    told: Arc<AtomicBool>,
}

impl Ending {
    /// Whether the user has been told that it has not ended, so that a word from them can be about this one.
    pub fn is_told(&self) -> bool {
        self.told.load(Ordering::Relaxed)
    }

    pub fn tell(&self) {
        self.told.store(true, Ordering::Relaxed);
    }

    /// Whether the end of an `ssh` was the agent's own, and not a lost connection or a kill.
    pub fn is_clean(&self) -> bool {
        self.end.clean.load(Ordering::Relaxed)
    }

    /// The user says that the agent over there has ended.
    pub fn vouch(&self) {
        self.end.clean.store(true, Ordering::Relaxed);
    }

    /// Whether a kill would also end the workers that may go on in a finished separate copy after it.
    pub fn has_workers(&self) -> bool {
        #[cfg(windows)]
        return self.copy_job.is_some();
        #[cfg(not(windows))]
        false
    }

    pub fn is_over(&self) -> bool {
        // Without a sender nobody can tell any more, as when the wait for it failed.
        *self.ended.borrow() || self.ended.has_changed().is_err()
    }

    /// Whether it ends in this time.
    pub async fn within(&mut self, time: std::time::Duration) -> bool {
        tokio::time::timeout(time, self.ended.wait_for(|ended| *ended)).await.is_ok()
    }

    /// Ends it and everything it started.
    pub fn kill(&self) {
        if self.is_over() {
            // Its number can belong to another program by now.
            return;
        }
        self.end.killed.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        end_now(self.pid, self.copy_job.as_deref());
        #[cfg(not(windows))]
        end_now(self.pid);
    }
}

impl Proc {
    pub fn send(&self, message: Value) {
        // A closed channel means it just ended; `Out::Gone` is on its way and says so.
        self.input.send(Outgoing { message, answer: None }).ok();
    }

    /// Sends an answer, which must not be told as sent when it was not and can be taken back until it is. An error means
    /// that it was taken back, or that the engine ended or closed its input first. A receipt means that the whole message is
    /// in its input, not that it has read it.
    pub fn deliver(&self, message: Value) -> (Arc<Answer>, oneshot::Receiver<()>) {
        let (written, receipt) = oneshot::channel();
        let answer = Arc::new(Answer::waiting());
        self.input.send(Outgoing { message, answer: Some((answer.clone(), written)) }).ok();
        (answer, receipt)
    }

    /// An engine that never reads: what is sent to it stays in line until the other half is dropped, as when it has ended.
    #[cfg(test)]
    pub(crate) fn never_reads() -> (Self, impl Send) {
        let (input, line) = mpsc::unbounded_channel();
        let proc = Self {
            pid: None,
            input,
            ended: watch::channel(true).1,
            end: Arc::new(End { clean: true.into(), ..End::default() }),
            #[cfg(windows)]
            copy_job: None,
        };
        (proc, line)
    }

    /// As for `Ending`.
    pub fn is_clean(&self) -> bool {
        self.end.clean.load(Ordering::Relaxed)
    }

    /// Ends it and everything it started.
    pub fn kill(&self) {
        self.end.killed.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        end_now(self.pid, self.copy_job.as_deref());
        #[cfg(not(windows))]
        end_now(self.pid);
    }

    /// Closes its input, which ends it when it has read what is there.
    pub fn close(self) -> Ending {
        Ending {
            pid: self.pid,
            #[cfg(windows)]
            copy_job: self.copy_job,
            ended: self.ended,
            end: self.end,
            told: Arc::default(),
        }
    }
}

fn end_now(pid: Option<u32>, #[cfg(windows)] job: Option<&crate::copy_job::CopyJob>) {
    #[cfg(windows)]
    if let Some(job) = job {
        job.stop();
        return;
    }
    let Some(pid) = pid else { return };
    #[cfg(windows)]
    let mut cmd = std::process::Command::new("taskkill");
    #[cfg(windows)]
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
    #[cfg(not(windows))]
    let mut cmd = std::process::Command::new("kill");
    #[cfg(not(windows))]
    cmd.args(["-KILL", "--", &format!("-{pid}")]);
    quiet(&mut cmd).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok();
}

/// No console window for programs started in the background.
pub fn quiet(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Where Claude Code is: `STYR_CLAUDE`, else on PATH, else where its installer puts it.
pub fn find() -> Option<PathBuf> {
    if let Some(set) = std::env::var_os("STYR_CLAUDE") {
        return Some(set.into());
    }
    let name = if cfg!(windows) { "claude.exe" } else { "claude" };
    let on_path = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|f| f.is_file()));
    on_path.or_else(|| std::env::home_dir().map(|h| h.join(".local").join("bin").join(name)).filter(|f| f.is_file()))
}

/// What carries on a conversation in a terminal, as pairs of a flag and its value.
pub fn resume<'a>(session: &'a str, mode: Option<&'a str>, model: Option<&'a str>) -> Vec<(&'static str, &'a str)> {
    let choices = [("--permission-mode", mode), ("--model", model)];
    std::iter::once(("--resume", session)).chain(choices.into_iter().filter_map(|(flag, value)| Some((flag, value?)))).collect()
}

/// Asks who has a conversation open now. Documented, but an older Claude Code has no such list.
pub const WHO: [&str; 2] = ["agents", "--json"];

/// Whether anyone but `ours` has the conversation, by the answer to `WHO`. None when that is no list.
pub fn is_open(said: &str, session: &str, ours: Option<u32>) -> Option<bool> {
    let Ok(Value::Array(all)) = serde_json::from_str(said) else { return None };
    let has = |a: &Value| a["sessionId"].as_str().is_some_and(|s| conversations::same(s, session));
    Some(all.iter().any(|a| has(a) && (ours.is_none() || a["pid"].as_u64() != ours.map(u64::from))))
}

fn arguments<'a>(s: &Start<'a>) -> Vec<&'a str> {
    let mut args = vec![
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-prompt-tool",
        "stdio",
        "--append-system-prompt",
        "This conversation is shown in Styr. If asked to archive this thread, explain that only the user can do it in Styr \
         once you finish working. They can choose Archive in the thread header or press Ctrl+E. Do not try to archive it yourself.",
    ];
    for (flag, value) in [("--model", s.model), ("--permission-mode", s.mode), ("--resume", s.resume)] {
        if let Some(value) = value {
            args.extend([flag, value]);
        }
    }
    args
}

/// Starts it. What it says goes to `out`, one line at a time.
pub fn start(s: &Start, out: impl Fn(Out) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + 'static) -> Result<Proc> {
    let args = arguments(s);
    let remote = crate::ssh::parse(s.cwd)?;
    let mut launch = None;
    let mut cmd = match remote {
        Some(target) => {
            let (ssh, this) = target.agent(&args)?;
            launch = Some(this);
            ssh
        }
        None => {
            let program = find().context("Claude Code was not found on this computer. Install it and sign in, then try again.")?;
            let mut local = std::process::Command::new(program);
            local.args(args).current_dir(s.cwd);
            if let Some(name) = s.copy {
                local.args(["--worktree", name]);
            }
            local
        }
    };
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for name in NOT_OURS {
        cmd.env_remove(name);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    quiet(&mut cmd);
    let (ending, mut ended) = watch::channel(false);
    let end = ended.clone();
    let via_ssh = remote.is_some();
    let failure =
        if via_ssh { "SSH could not start. Check that OpenSSH is installed on this computer." } else { "Claude Code could not start." };
    #[cfg(windows)]
    let (mut child, copy_job) = if s.copy.is_some() && !via_ssh {
        let (child, job) = crate::copy_job::CopyJob::spawn(&mut Command::from(cmd), ended.clone()).context(failure)?;
        (child, Some(Arc::new(job)))
    } else {
        (Command::from(cmd).spawn().context(failure)?, None)
    };
    #[cfg(not(windows))]
    let mut child = Command::from(cmd).spawn().context(failure)?;
    let pid = child.id();
    let stdin = child.stdin.take().context("no stdin")?;
    let stdout = child.stdout.take().context("no stdout")?;
    let stderr = child.stderr.take().context("no stderr")?;

    // Something it left running can hold its pipes open, so they do not tell when it ends.
    let how = Arc::<End>::default();
    let exit = follow(child, ending, how.clone());
    let (input, queue) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        tokio::select! {
            biased;
            _ = ended.wait_for(|ended| *ended) => {}
            () = write_all(stdin, queue) => {}
        }
    });
    let errors = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut last = std::collections::VecDeque::new();
        while let Ok(Some(line)) = lines.next_line().await {
            if last.len() == 12 {
                last.pop_front();
            }
            last.push_back(line);
        }
        last.into_iter().collect::<Vec<_>>().join("\n")
    });
    tokio::spawn(async move {
        let mut stdout = BufReader::new(stdout);
        let mut line = vec![];
        let mut heard = false;
        while stdout.read_until(b'\n', &mut line).await.is_ok_and(|n| n > 0) {
            heard = true;
            let said = serde_json::from_str(&String::from_utf8_lossy(&line));
            line.clear();
            // Anything that is not JSON is a stray print from a hook or a plugin.
            if let Ok(value) = said {
                out(Out::Line(value)).await;
            }
        }
        let code = exit.await.ok().flatten();
        // Something it left running can hold the error pipe open.
        let said = tokio::time::timeout(std::time::Duration::from_secs(1), errors).await;
        let said = said.ok().and_then(Result::ok).unwrap_or_default();
        let certain = launch.as_ref().is_none_or(|launch| launch.never_started(code, &said, heard));
        let reason = match launch {
            Some(launch) => launch.reason(code, said),
            None => said,
        };
        out(Out::Gone(code, reason, certain)).await;
    });
    let proc = Proc {
        pid,
        input,
        ended: end,
        end: how,
        #[cfg(windows)]
        copy_job,
    };
    proc.send(control("init", json!({ "subtype": "initialize" })));
    Ok(proc)
}

/// Writes what is sent to the engine until its input breaks. Letting go of the queue then tells everyone who waits for a
/// receipt.
async fn write_all(mut stdin: impl AsyncWrite + Unpin, mut queue: mpsc::UnboundedReceiver<Outgoing>) {
    while let Some(Outgoing { message, answer }) = queue.recv().await {
        let line = format!("{message}\n");
        let whole = match answer {
            None => stdin.write_all(line.as_bytes()).await.is_ok() && stdin.flush().await.is_ok(),
            Some((answer, written)) => match write_answer(&mut stdin, line.as_bytes(), &answer).await {
                Stage::Written => {
                    written.send(()).ok();
                    true
                }
                Stage::TakenBack => true,
                Stage::Waiting | Stage::Begun => false,
            },
        };
        if !whole {
            break;
        }
    }
}

/// Writes an answer unless it is taken back first: `Written`, `TakenBack` before any of it was written, or `Begun` when it
/// broke off. Each step is taken under the answer's lock, so nothing is written once `take_back` has returned.
///
/// The end of the line waits until the rest is in the engine's input. Windows writes on its own once it has been handed
/// something, and that cannot be undone. Without its last brace, what it was handed is never a whole answer.
async fn write_answer(stdin: &mut (impl AsyncWrite + Unpin), line: &[u8], answer: &Answer) -> Stage {
    let (body, end) = line.split_at(line.len() - 2);
    let mut begun = false;
    for (mut left, last) in [(body, false), (end, true)] {
        let step = std::future::poll_fn(|cx| {
            let mut stage = answer.stage();
            if *stage == Stage::TakenBack {
                return Poll::Ready(false);
            }
            while !left.is_empty() {
                match ready!(Pin::new(&mut *stdin).poll_write(cx, left)) {
                    Ok(n) if n > 0 => left = &left[n..],
                    _ => return Poll::Ready(false),
                }
                begun = true;
                *stage = Stage::Begun;
            }
            let flushed = ready!(Pin::new(&mut *stdin).poll_flush(cx)).is_ok();
            if flushed && last {
                *stage = Stage::Written;
            }
            Poll::Ready(flushed)
        });
        if !step.await {
            return if !begun && *answer.stage() == Stage::TakenBack { Stage::TakenBack } else { Stage::Begun };
        }
    }
    Stage::Written
}

pub fn control(id: &str, request: Value) -> Value {
    json!({ "type": "control_request", "request_id": id, "request": request })
}

pub fn user(uuid: &str, content: Vec<Value>) -> Value {
    json!({ "type": "user", "uuid": uuid, "message": { "role": "user", "content": content } })
}

pub fn answer(request: &str, response: Value) -> Value {
    json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request, "response": response } })
}

pub fn refuse(request: &str, why: &str) -> Value {
    json!({ "type": "control_response", "response": { "subtype": "error", "request_id": request, "error": why } })
}

/// The rules Claude Code itself suggests for "do not ask again", kept to this conversation: nothing is written to the
/// user's settings, and none may switch questions off altogether.
pub fn for_this_thread(suggestions: &Value) -> Vec<Value> {
    let Some(list) = suggestions.as_array() else { return vec![] };
    list.iter()
        .filter(|s| match s["type"].as_str() {
            Some("addRules") => s["behavior"] == "allow",
            Some("addDirectories") => true,
            Some("setMode") => s["mode"] == "acceptEdits",
            _ => false,
        })
        .map(|s| {
            let mut s = s.clone();
            s["destination"] = "session".into();
            s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An engine whose input holds `room` bytes, sent a yes and then a stop.
    async fn answered(room: impl Fn(usize) -> usize) -> (Arc<Answer>, oneshot::Receiver<()>, tokio::io::DuplexStream) {
        let yes = answer("ask", json!({ "behavior": "allow" }));
        let length = yes.to_string().len() + 1;
        let (stdin, engine) = tokio::io::duplex(room(length));
        let (input, queue) = mpsc::unbounded_channel();
        let proc = Proc {
            ended: watch::channel(true).1,
            end: Arc::new(End { clean: true.into(), ..End::default() }),
            pid: None,
            input,
            #[cfg(windows)]
            copy_job: None,
        };
        let (answer, receipt) = proc.deliver(yes);
        proc.send(control("stop", json!({ "subtype": "interrupt" })));
        tokio::spawn(write_all(stdin, queue));
        (answer, receipt, engine)
    }

    async fn heard(mut engine: tokio::io::DuplexStream) -> String {
        let mut said = String::new();
        let all = tokio::io::AsyncReadExt::read_to_string(&mut engine, &mut said);
        tokio::time::timeout(std::time::Duration::from_secs(10), all).await.expect("the input closes").expect("text");
        said
    }

    /// Lets the writer come as far as it can. The runtime has one thread, and the writer never waits for anything but room.
    async fn as_far_as_it_gets() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn half_an_answer_taken_back_is_never_a_whole_one() {
        // From one byte, to all but the line feed.
        for left_out in [None, Some(3), Some(2), Some(1)] {
            let (answer, receipt, engine) = answered(|length| left_out.map_or(1, |n| length - n)).await;
            as_far_as_it_gets().await;
            assert_eq!(answer.take_back(), Stage::Begun);
            let said = heard(engine).await;
            assert!(!said.is_empty() && !said.contains("interrupt"), "nothing follows half a line");
            if left_out != Some(1) {
                assert!(serde_json::from_str::<Value>(&said).is_err(), "even at the end of the input: {said}");
            }
            assert!(receipt.await.is_err());
        }
    }

    /// A pipe as on Windows: it takes whatever it is handed at once, writes it on its own and cannot be told to stop.
    struct Handed(Vec<u8>);

    impl AsyncWrite for Handed {
        fn poll_write(mut self: Pin<&mut Self>, _: &mut std::task::Context<'_>, more: &[u8]) -> Poll<std::io::Result<usize>> {
            self.0.extend_from_slice(more);
            Poll::Ready(Ok(more.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut std::task::Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut std::task::Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn what_windows_was_handed_of_an_answer_is_never_a_whole_one() {
        let line = format!("{}\n", answer("ask", json!({ "behavior": "allow" })));
        let (mut pipe, answer) = (Handed(vec![]), Answer::waiting());
        {
            let mut writing = std::pin::pin!(write_answer(&mut pipe, line.as_bytes(), &answer));
            assert!(futures::poll!(&mut writing).is_pending());
            assert_eq!(answer.take_back(), Stage::Begun);
            assert_eq!(futures::poll!(&mut writing), Poll::Ready(Stage::Begun));
        }
        assert!(!pipe.0.is_empty() && serde_json::from_slice::<Value>(&pipe.0).is_err());
    }

    #[tokio::test]
    async fn an_answer_taken_back_in_line_is_skipped_and_the_rest_is_said() {
        let (answer, receipt, engine) = answered(|_| 1).await;
        // The writer has not run yet.
        assert_eq!(answer.take_back(), Stage::Waiting);
        let said = heard(engine).await;
        assert_eq!(said.lines().count(), 1);
        assert!(said.contains("interrupt"));
        assert!(receipt.await.is_err());
    }

    #[tokio::test]
    async fn a_written_answer_cannot_be_taken_back() {
        let (answer, receipt, engine) = answered(|length| length).await;
        as_far_as_it_gets().await;
        assert_eq!(answer.take_back(), Stage::Written);
        assert!(receipt.await.is_ok());
        let said = heard(engine).await;
        assert_eq!(said.lines().count(), 2);
        assert!(said.contains("allow"));
    }

    /// What Styr killed never counts as ended by itself, also on Windows, where it has an ordinary exit code.
    #[tokio::test]
    async fn a_killed_program_did_not_end_by_itself() -> Result<()> {
        for (killed, code) in [(true, 0), (false, 0), (false, 1), (false, 255)] {
            let mut cmd = std::process::Command::new(if cfg!(windows) { "cmd" } else { "sh" });
            let script = match (killed, cfg!(windows)) {
                (true, true) => "ping -n 30 127.0.0.1".into(),
                (true, false) => "sleep 30".into(),
                _ => format!("exit {code}"),
            };
            cmd.args([if cfg!(windows) { "/C" } else { "-c" }, &script]).stdout(Stdio::null());
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
            let child = Command::from(cmd).spawn()?;
            let (pid, end, (ending, ended)) = (child.id(), Arc::<End>::default(), watch::channel(false));
            let exit = follow(child, ending, end.clone());
            let proc = Proc {
                pid,
                input: mpsc::unbounded_channel().0,
                ended,
                end,
                #[cfg(windows)]
                copy_job: None,
            };
            if killed {
                proc.kill();
            }
            let exit = tokio::time::timeout(std::time::Duration::from_secs(20), exit).await??;
            assert_eq!(proc.is_clean(), !killed && code != 255, "{killed} {code} {exit:?}");
        }
        Ok(())
    }

    #[test]
    fn window_context_is_appended_on_start_and_resume() -> Result<()> {
        for resume in [None, Some("session")] {
            let args = arguments(&Start { cwd: ".", model: None, mode: None, resume, copy: None });
            assert!(!args.contains(&"--system-prompt"));
            let context = args.windows(2).find(|pair| pair[0] == "--append-system-prompt").context("missing window context")?[1];
            for word in ["Styr", "Archive", "Ctrl+E"] {
                assert!(context.contains(word));
            }
        }
        Ok(())
    }

    #[test]
    fn suggested_rules_stay_in_the_thread() {
        let asked = json!([
            { "type": "addRules", "behavior": "allow", "rules": [{ "toolName": "Bash", "ruleContent": "npm test" }], "destination": "localSettings" },
            { "type": "setMode", "mode": "bypassPermissions", "destination": "session" },
            { "type": "setMode", "mode": "acceptEdits", "destination": "userSettings" },
            { "type": "removeRules", "behavior": "deny", "rules": [], "destination": "userSettings" }
        ]);
        let kept = for_this_thread(&asked);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|k| k["destination"] == "session"));
    }
}
