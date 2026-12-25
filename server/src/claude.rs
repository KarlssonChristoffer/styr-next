//! Starts Claude Code and speaks its `stream-json` with it. Everything Styr knows about that format is here and in
//! `threads::Live::on_line`.
use crate::model::clip_str;
use anyhow::{Context, Result};
use serde::de::IgnoredAny;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Poll, ready};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, watch};

/// Modes the window may ask for. The one that skips every question is left out on purpose.
pub const MODES: [&str; 4] = ["default", "acceptEdits", "plan", "auto"];

/// How long to wait in all for more output once the agent has exited, when something it started still holds its output open.
const LEFT_OPEN: Duration = Duration::from_secs(2);
/// More than any pipe holds. What comes after this much was written when the agent had already exited.
const LEFT_IN_PIPE: usize = 2 * 1024 * 1024;
/// The longest line Styr takes in. It says again what it was sent, and one message can have 40 MB of pictures.
const LONGEST: usize = 64 * 1024 * 1024;
/// The same for everything but what it was sent and what its tools gave back. A model cannot write a tenth of this at once.
const LONGEST_SAID: usize = 8 * 1024 * 1024;
/// How many values a long line may have. Each takes far more memory here than in the line.
const MOST_VALUES: usize = 500_000;
/// How much of the end of its error output is looked at.
const LAST_ERRORS: usize = 16 * 1024;
/// How long an agent that closed its input gets to exit by itself.
const CLOSED_INPUT: Duration = Duration::from_secs(1);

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
    /// With how long it was.
    Line(Value, usize),
    /// It said more than Styr can take in, so nothing after this is heard. It has to be ended, with this as the reason.
    TooMuch(&'static str),
    /// It has closed its input and goes on. What it had not read by then is lost, and it hears nothing more.
    Deaf,
    /// It ended, with its exit code, why, and whether that proves which messages it read.
    Gone(Option<i32>, Why, bool),
}

/// Why it ended, as far as Styr can tell. What a program writes about its errors can hold keys and private paths, and a thread is
/// kept and copied with backups. So its words go no further than this file, and only Styr's own are told.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    /// It wrote nothing about it.
    Silent,
    /// It wrote something Styr does not know.
    Unknown,
    Known(&'static str),
}

/// Its memory of the talk is gone.
pub const NO_CONVERSATION: &str = "Claude Code can no longer find this conversation.";
pub(crate) const CLOSED: &str = "it closed its input, so your messages could not reach it.";

/// Errors a user can do something about, by words in them. The window knows some of the words here too, and says what to do.
const KNOWN: [(&[&str], &str); 4] = [
    (&["No conversation found"], NO_CONVERSATION),
    (&["Invalid API key", "/login"], "Claude Code is not signed in. Run claude in a terminal and log in there."),
    (&["unknown option"], "This version of Claude Code does not know an option that Styr uses. Update Claude Code and try again."),
    (&["ENOTFOUND", "ECONNREFUSED", "ECONNRESET", "ETIMEDOUT"], "Claude Code had no network connection."),
];

impl Why {
    /// What its error output says.
    pub(crate) fn of(errors: &str) -> Self {
        if errors.trim().is_empty() {
            return Self::Silent;
        }
        let known = KNOWN.iter().find(|(words, _)| words.iter().any(|word| errors.contains(word)));
        known.map_or(Self::Unknown, |(_, why)| Self::Known(why))
    }

    /// For the user, when it ended with this code.
    pub(crate) fn told(self, code: Option<i32>) -> String {
        let code = code.map_or("unknown".into(), |c| c.to_string());
        match self {
            Self::Known(why) => why.into(),
            Self::Silent => format!("exit code {code}"),
            Self::Unknown => format!("exit code {code}. {NOT_KEPT}"),
        }
    }
}

/// What to tell instead of an error an older version saved with what the agent wrote in it. Nothing when it is Styr's own words.
pub(crate) fn without_its_words(error: &str) -> Option<String> {
    const REMOVED: &str = "Styr no longer keeps what it wrote about the error, since that can hold private details.";
    let (what, why) = error.split_once(": ")?;
    if !["Claude Code exited unexpectedly", "Claude Code did not start", "Claude Code stängdes oväntat"].contains(&what) {
        return None;
    }
    let code = why.strip_prefix("exit code ").map(|rest| rest.strip_suffix(NOT_KEPT).map_or(rest, |code| code.trim_end_matches(". ")));
    let own = code.is_some_and(|code| code == "unknown" || code.parse::<i32>().is_ok())
        || [REMOVED, CLOSED].contains(&why)
        || crate::ssh::REASONS.contains(&why)
        || KNOWN.iter().any(|(_, known)| *known == why);
    if own {
        return None;
    }
    let told = if let Why::Known(known) = Why::of(why) { known } else { REMOVED };
    Some(format!("{what}: {told}"))
}

const NOT_KEPT: &str = "Styr does not keep what it wrote about the error, since that can hold private details. To see it, run claude in a \
                        terminal in the same folder.";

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
            #[cfg(windows)]
            copy_job: None,
        };
        (proc, line)
    }

    /// Ends it and everything it started.
    pub fn kill(&self) {
        #[cfg(windows)]
        if let Some(job) = &self.copy_job {
            job.stop();
            return;
        }
        kill(self.pid);
    }
}

fn kill(pid: Option<u32>) {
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

fn arguments<'a>(s: &Start<'a>) -> Vec<&'a str> {
    let mut args = vec![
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

    // Something it left running can hold its pipes open, so only this tells when it ends.
    let exit = tokio::spawn(async move {
        let status = child.wait().await;
        ending.send_replace(status.is_ok());
        status.ok().and_then(|s| s.code())
    });
    let (input, queue) = mpsc::unbounded_channel();
    let deaf = Arc::new(AtomicBool::new(false));
    let (mut exited, is_deaf) = (ended.clone(), deaf.clone());
    let (tell_deaf, mut heard_deaf) = oneshot::channel();
    let closed = closed(&stdin);
    #[cfg(windows)]
    let job = copy_job.clone();
    tokio::spawn(async move {
        // What is already in the pipe is lost without any write that fails.
        let watch = async {
            closed.await;
            tokio::time::sleep(CLOSED_INPUT).await;
            tell_deaf.send(()).ok();
            std::future::pending::<()>().await;
        };
        let broke = tokio::select! {
            biased;
            _ = ended.wait_for(|ended| *ended) => false,
            broke = write_all(stdin, queue) => broke,
            () = watch => false,
        };
        // It hears nothing more, not even a stop, so what waits for it would wait forever. One that is on its way out may go
        // by itself, since ending it also ends what it started.
        if broke && tokio::time::timeout(CLOSED_INPUT, ended.wait_for(|ended| *ended)).await.is_err() {
            is_deaf.store(true, Ordering::SeqCst);
            #[cfg(windows)]
            if let Some(job) = job {
                return job.stop();
            }
            kill(pid);
        }
    });
    let errors = tokio::spawn(async move {
        let (mut stderr, mut some, mut last) = (stderr, vec![0; 8192], vec![]);
        while let Ok(n @ 1..) = stderr.read(&mut some).await {
            last.extend_from_slice(&some[..n]);
            last.drain(..last.len().saturating_sub(LAST_ERRORS));
        }
        String::from_utf8_lossy(&last).into_owned()
    });
    tokio::spawn(async move {
        let mut stdout = BufReader::new(stdout);
        let mut line = vec![];
        let mut heard = false;
        let (mut gone, mut asked_deaf) = (false, false);
        let (mut left, mut room) = (LEFT_OPEN, LEFT_IN_PIPE);
        loop {
            gone |= *exited.borrow();
            // What is read of a line stays in `line` when reading it is cut off.
            let mut some = (&mut stdout).take((LONGEST + 1).saturating_sub(line.len()) as u64);
            let read = some.read_until(b'\n', &mut line);
            let more = if gone {
                // All it wrote is in the pipe by now, and that is there to read at once. Only what others write can keep us waiting.
                let since = Instant::now();
                let more = tokio::time::timeout(left, read).await.is_ok_and(|read| read.is_ok_and(|n| n > 0));
                left = left.saturating_sub(since.elapsed());
                room = room.saturating_sub(line.len());
                more && room > 0
            } else {
                // What it has said comes first.
                let read = tokio::select! {
                    biased;
                    read = read => Some(read.is_ok_and(|n| n > 0)),
                    _ = exited.wait_for(|exited| *exited) => {
                        gone = true;
                        continue;
                    }
                    // This is also done when nothing more is written to it, and can only be asked once.
                    heard = &mut heard_deaf, if !asked_deaf => {
                        asked_deaf = true;
                        if heard.is_err() {
                            continue;
                        }
                        None
                    }
                };
                let Some(more) = read else {
                    deaf.store(true, Ordering::SeqCst);
                    out(Out::Deaf).await;
                    continue;
                };
                more
            };
            if !line.is_empty() {
                heard = true;
                // A new one each time, so a thread does not keep the room its longest line took.
                match understood(&std::mem::take(&mut line)) {
                    Ok(Some((value, length))) => out(Out::Line(value, length)).await,
                    Ok(None) => {}
                    Err(why) => {
                        out(Out::TooMuch(why)).await;
                        break;
                    }
                }
            }
            if !more {
                break;
            }
        }
        let code = exit.await.ok().flatten();
        // Something it left running can hold the error pipe open.
        let said = tokio::time::timeout(left.min(Duration::from_secs(1)), errors).await;
        let said = said.ok().and_then(Result::ok).unwrap_or_default();
        let certain = launch.as_ref().is_none_or(|launch| launch.never_started(code, &said, heard));
        let why = match launch {
            _ if deaf.load(Ordering::SeqCst) && said.trim().is_empty() => Why::Known(CLOSED),
            Some(launch) => launch.reason(code, &said),
            None => Why::of(&said),
        };
        out(Out::Gone(code, why, certain)).await;
        // A tool it left running would be ended by its next print if nobody held the other end. The error pipe is read on too.
        tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await.ok();
    });
    let proc = Proc {
        pid,
        input,
        #[cfg(windows)]
        copy_job,
    };
    proc.send(control("init", json!({ "subtype": "initialize" })));
    Ok(proc)
}

/// What a line says and how long it is, or nothing when it is a stray print from a hook or a plugin. An error is why the agent
/// cannot go on: to skip what cannot be read could leave it waiting for an answer to a question nobody saw.
fn understood(line: &[u8]) -> Result<Option<(Value, usize)>, &'static str> {
    const TOO_LONG: &str = "The agent sent more at once than Styr can take in, so Styr stopped the agent.";
    if line.len() > LONGEST || line.len() > 1024 * 1024 && values(line) > MOST_VALUES {
        return Err(TOO_LONG);
    }
    let text = String::from_utf8_lossy(line);
    let mut read = serde_json::from_str::<Value>(&text);
    // Text cut in the middle of a character is JSON all the same, and Claude Code does cut text.
    let json = read.is_ok() || serde_json::from_str::<IgnoredAny>(&text).is_ok();
    if json && read.is_err() {
        read = serde_json::from_str(&without_half_characters(&text));
    }
    match read {
        Ok(value) if line.len() > LONGEST_SAID && value["type"] != "user" => Err(TOO_LONG),
        Ok(value) => Ok(Some((value, line.len()))),
        // JSON that the library will not go into. It has no other name for the first of these.
        Err(e) if e.to_string().starts_with("recursion limit exceeded") || e.is_data() => {
            Err("The agent sent something nested too deeply for Styr to read, so Styr stopped the agent.")
        }
        // A number too large to read asks for nothing.
        Err(_) if json && text.trim_start().starts_with('{') => {
            Err("The agent sent something that Styr could not read, so Styr stopped the agent.")
        }
        Err(_) => Ok(None),
    }
}

/// JSON writes a character outside the first 65,536 as two halves. Half of one stands for nothing, and the library refuses the
/// whole line for it. It becomes the usual sign for a character that is missing, as for bytes that are not text.
fn without_half_characters(json: &str) -> String {
    let unit = |at: usize| {
        let digits = json.get(at..at + 6)?.strip_prefix("\\u")?;
        u16::from_str_radix(digits, 16).ok()
    };
    let (mut whole, mut from, mut at) = (String::with_capacity(json.len()), 0, 0);
    while let Some(next) = json[at..].find('\\') {
        at += next;
        at += match (unit(at), unit(at + 6)) {
            (Some(0xd800..=0xdbff), Some(0xdc00..=0xdfff)) => 12,
            (Some(0xd800..=0xdfff), _) => {
                whole.push_str(&json[from..at]);
                whole.push_str("\\ufffd");
                from = at + 6;
                6
            }
            // The one after it is escaped, so it begins nothing of its own.
            _ => 2,
        };
    }
    whole.push_str(&json[from..]);
    whole
}

/// About how many values a line of JSON has.
fn values(line: &[u8]) -> usize {
    let (mut count, mut text, mut escaped) = (0, false, false);
    for b in line {
        match b {
            _ if escaped => escaped = false,
            b'\\' if text => escaped = true,
            b'"' => text = !text,
            b',' | b'[' | b'{' if !text => count += 1,
            _ => {}
        }
    }
    count
}

/// Done when nobody can read the engine's input any more. Windows only tells when something is written to it.
#[cfg(unix)]
fn closed(stdin: &tokio::process::ChildStdin) -> impl Future<Output = ()> + Send + use<> {
    use std::os::fd::AsFd;
    // A handle of its own, which goes away with the writer, so letting go of the engine still closes its input.
    let input = stdin.as_fd().try_clone_to_owned();
    async move {
        use tokio::io::{Interest, unix::AsyncFd};
        // SAFETY: the handle is owned, so it is open and stays the same one for as long as the `AsyncFd` has it.
        let input = input.ok().and_then(|fd| unsafe { AsyncFd::register_with_interest(fd, Interest::WRITABLE) }.ok());
        if let Some(input) = input {
            while let Ok(mut ready) = input.writable().await {
                if ready.ready().is_write_closed() {
                    return;
                }
                // There is room to write, which says nothing. The next news may be that it closed.
                ready.clear_ready();
            }
        }
        std::future::pending().await
    }
}
#[cfg(not(unix))]
fn closed(_: &tokio::process::ChildStdin) -> impl Future<Output = ()> + Send + use<> {
    std::future::pending()
}

/// Writes what is sent to the engine until its input breaks. Letting go of the queue then tells everyone who waits for a
/// receipt. True when the input broke, and not when there is no more to write.
async fn write_all(mut stdin: impl AsyncWrite + Unpin, mut queue: mpsc::UnboundedReceiver<Outgoing>) -> bool {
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
            return true;
        }
    }
    false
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

/// What an engine has running that can outlive its turn.
#[derive(Default)]
pub struct Background {
    tasks: Vec<Task>,
    /// It tells the whole list each time. Then the start and end of each says nothing more, and could come out of order.
    whole: bool,
}

struct Task {
    id: String,
    /// None for housekeeping of its own.
    text: Option<String>,
}

impl Background {
    /// Whether this message was about them.
    pub fn hear(&mut self, m: &Value) -> bool {
        let task = |t: &Value| {
            let text = t["description"].as_str().filter(|text| !text.trim().is_empty()).unwrap_or("A background task");
            let text = (t["ambient"] != true).then(|| clip_str(text, 200));
            Some(Task { id: t["task_id"].as_str()?.into(), text })
        };
        match m["subtype"].as_str() {
            Some("background_tasks_changed") => {
                self.tasks = m["tasks"].as_array().into_iter().flatten().filter_map(task).collect();
                self.whole = true;
            }
            Some("task_started") if !self.whole && m["is_backgrounded"] == true => self.tasks.extend(task(m)),
            Some("task_notification") if !self.whole => self.tasks.retain(|t| m["task_id"] != *t.id),
            _ => return false,
        }
        true
    }

    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.tasks.iter().map(|t| &t.id)
    }

    /// What ends all of them between two turns. The interrupt ends the helpers. One stopped by its ID would wake the agent, which
    /// then goes on by itself. Commands do not hear the interrupt and do not wake it.
    pub fn stop(&self) -> impl Iterator<Item = Value> {
        let one = |id: &String| control(STOP_TASK, json!({ "subtype": "stop_task", "task_id": id }));
        std::iter::once(control("stop", json!({ "subtype": "interrupt" }))).chain(self.ids().map(one))
    }

    /// The first of them, for the user. The thread carries these each time it changes.
    pub fn shown(&self) -> Vec<String> {
        self.tasks.iter().filter_map(|t| t.text.clone()).take(20).collect()
    }
}

/// Goes back with the reply to `stop_task`. An error only means that the task had already ended.
pub const STOP_TASK: &str = "stop-task";

/// What Claude Code wants the user to know beside the reply: that another model answers, and its warnings. Its less important
/// lines are left out, as in its own window.
pub fn told(m: &Value) -> Option<&str> {
    let tell = match m["subtype"].as_str()? {
        "model_fallback" | "model_refusal_fallback" | "model_refusal_no_fallback" => true,
        "informational" => matches!(m["level"].as_str(), Some("warning" | "suggestion")) || m["prevent_continuation"] == true,
        _ => false,
    };
    m["content"].as_str().filter(|text| tell && !text.trim().is_empty())
}

/// The model that answers from now on, when it had to change. A helper's own change is not the thread's.
pub fn fallback(m: &Value) -> Option<&str> {
    let changed = matches!(m["subtype"].as_str(), Some("model_fallback" | "model_refusal_fallback")) && m["scope"] != "local";
    m["fallback_model"].as_str().filter(|_| changed)
}

/// The rules Claude Code itself suggests for "do not ask again", kept to this conversation: nothing is written to the
/// user's settings. It also suggests another mode for the whole thread, which is more than the user was asked about.
pub fn for_this_thread(suggestions: &Value) -> Vec<Value> {
    let Some(list) = suggestions.as_array() else { return vec![] };
    list.iter()
        .filter(|s| match s["type"].as_str() {
            Some("addRules") => s["behavior"] == "allow",
            Some("addDirectories") => true,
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

    #[test]
    fn a_line_is_read_skipped_or_too_much() {
        let read = |line: &str| understood(line.as_bytes()).map(|said| said.map(|(value, _)| value));
        assert_eq!(read("{\"type\":\"result\"}\n"), Ok(Some(json!({ "type": "result" }))));
        for stray in ["npm warn", "{not json}", "\n", "{\"type\":"] {
            assert_eq!(read(stray), Ok(None));
        }
        let deep = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert!(read(&deep(100)).is_ok_and(|said| said.is_some()) && read(&deep(1000)).is_err());
        let long = |kind: &str| read(&json!({ "type": kind, "text": "x,".repeat(LONGEST_SAID / 2) }).to_string());
        assert!(long("user").is_ok_and(|said| said.is_some()), "pictures the user sent come back");
        assert!(long("assistant").is_err());
        assert_eq!(values(br#"{"a":["1,2\",[3",4],"b":{}}"#), 5);
    }

    #[test]
    fn only_words_styr_knows_are_told_and_kept() {
        for (errors, told) in [
            ("", "exit code 1"),
            ("Error: marker /login", "log in"),
            ("connect ECONNREFUSED marker", "network"),
            ("marker", "exit code 1. Styr does not keep"),
        ] {
            let why = Why::of(errors).told(Some(1));
            assert!(why.contains(told) && !why.contains("marker"), "{why}");
            let saved = format!("Claude Code exited unexpectedly: {why}");
            assert!(saved.len() < 300, "the list would cut it");
            assert_eq!(without_its_words(&saved), None, "a new error is taken for an old one");
        }
        for own in crate::ssh::REASONS.iter().chain([&CLOSED, &"exit code unknown"]) {
            assert_eq!(without_its_words(&format!("Claude Code did not start: {own}")), None);
        }
        for old in ["exit code 1 marker", "marker", "exit code marker", "marker\nERR: No conversation found"] {
            let told = without_its_words(&format!("Claude Code exited unexpectedly: {old}")).expect("not Styr's own");
            assert!(!told.contains("marker"));
            assert_eq!(without_its_words(&told), None);
        }
        assert_eq!(without_its_words("API Error: 529"), None);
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
        assert_eq!(kept.len(), 1);
        assert!(kept[0]["type"] == "addRules" && kept[0]["destination"] == "session");
    }

    #[test]
    fn the_whole_list_of_tasks_counts_over_the_start_and_end_of_each() {
        let mut background = Background::default();
        let start = |id: &str| json!({ "subtype": "task_started", "task_id": id, "description": id, "is_backgrounded": true });
        assert!(background.hear(&start("one")) && background.hear(&start("two")));
        assert!(!background.hear(&json!({ "subtype": "task_started", "task_id": "waited for" })));
        background.hear(&json!({ "subtype": "task_notification", "task_id": "one" }));
        assert_eq!(background.shown(), ["two"]);
        let tasks = json!([{ "task_id": "three", "description": " " }, { "task_id": "own", "description": "own", "ambient": true }]);
        background.hear(&json!({ "subtype": "background_tasks_changed", "tasks": tasks }));
        assert_eq!((background.shown(), background.ids().count()), (vec!["A background task".to_string()], 2));
        background.hear(&json!({ "subtype": "background_tasks_changed", "tasks": [] }));
        // The start of one that has already ended.
        background.hear(&start("three"));
        assert!(background.is_empty());
    }

    #[test]
    fn a_change_of_model_and_a_warning_are_told() {
        let line = |level: &str| json!({ "subtype": "informational", "level": level, "content": "text" });
        for (level, tell) in [("info", false), ("notice", false), ("suggestion", true), ("warning", true)] {
            assert_eq!(told(&line(level)).is_some(), tell, "{level}");
        }
        let mut stopped = line("notice");
        stopped["prevent_continuation"] = true.into();
        assert!(told(&stopped).is_some());
        assert_eq!(told(&json!({ "subtype": "hook_response", "content": "text" })), None);
        let mut other = json!({ "subtype": "model_refusal_fallback", "fallback_model": "b", "content": "Switched" });
        assert_eq!((told(&other), fallback(&other)), (Some("Switched"), Some("b")));
        other["scope"] = "local".into();
        assert_eq!((told(&other), fallback(&other)), (Some("Switched"), None));
        assert_eq!(fallback(&json!({ "subtype": "model_refusal_no_fallback", "fallback_model": "b" })), None);
    }
}
