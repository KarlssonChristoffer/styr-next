//! Starts Claude Code and speaks its `stream-json` with it. Everything Styr knows about that format is here and in
//! `threads::Live::on_line`.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, watch};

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
    /// Lets Claude Code make a working copy of the folder and start in it.
    pub copy: bool,
}

pub enum Out {
    Line(Value),
    /// It ended, with its exit code and the last it wrote about errors.
    Gone(Option<i32>, String),
}

/// A running Claude Code. Dropping it closes its input, which ends it.
pub struct Proc {
    pub pid: Option<u32>,
    input: mpsc::UnboundedSender<(Value, Option<oneshot::Sender<()>>)>,
}

impl Proc {
    pub fn send(&self, message: Value) {
        // A closed channel means it just ended; `Out::Gone` is on its way and says so.
        self.input.send((message, None)).ok();
    }

    /// Sends something that must not be told as sent when it was not. An error means that the engine ended or closed its
    /// input first. A receipt means that the whole message is in its input, not that it has read it.
    pub fn deliver(&self, message: Value) -> oneshot::Receiver<()> {
        let (written, receipt) = oneshot::channel();
        self.input.send((message, Some(written))).ok();
        receipt
    }

    /// Ends it and everything it started.
    pub fn kill(&self) {
        let Some(pid) = self.pid else { return };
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
pub fn start(s: &Start, out: impl Fn(Out) -> futures::future::BoxFuture<'static, ()> + Send + 'static) -> Result<Proc> {
    let args = arguments(s);
    let remote = crate::ssh::parse(s.cwd)?;
    let mut cmd = match remote {
        Some(target) => target.command("claude", &args)?,
        None => {
            let program = find().context("Claude Code was not found on this computer. Install it and sign in, then try again.")?;
            let mut local = std::process::Command::new(program);
            local.args(args).current_dir(s.cwd);
            if s.copy {
                local.arg("--worktree");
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
    let via_ssh = remote.is_some();
    let failure =
        if via_ssh { "SSH could not start. Check that OpenSSH is installed on this computer." } else { "Claude Code could not start." };
    let mut child = Command::from(cmd).spawn().context(failure)?;
    let pid = child.id();
    let mut stdin = child.stdin.take().context("no stdin")?;
    let stdout = child.stdout.take().context("no stdout")?;
    let stderr = child.stderr.take().context("no stderr")?;

    // Something it left running can hold its pipes open, so they do not tell when it ends.
    let (ending, mut ended) = watch::channel(false);
    let exit = tokio::spawn(async move {
        let code = child.wait().await.ok().and_then(|s| s.code());
        ending.send_replace(true);
        code
    });
    let (input, mut queue) = mpsc::unbounded_channel::<(Value, Option<oneshot::Sender<()>>)>();
    tokio::spawn(async move {
        while let Some((message, written)) = queue.recv().await {
            let line = format!("{message}\n");
            let write = async { stdin.write_all(line.as_bytes()).await.is_ok() && stdin.flush().await.is_ok() };
            let whole = tokio::select! {
                biased;
                _ = ended.wait_for(|ended| *ended) => false,
                whole = write => whole,
            };
            if !whole {
                // Letting go of the queue tells everyone who waits for a receipt.
                break;
            }
            if let Some(written) = written {
                written.send(()).ok();
            }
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
        while stdout.read_until(b'\n', &mut line).await.is_ok_and(|n| n > 0) {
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
        let reason = if via_ssh { crate::ssh::reason(code, said) } else { said };
        out(Out::Gone(code, reason)).await;
    });
    let proc = Proc { pid, input };
    proc.send(control("init", json!({ "subtype": "initialize" })));
    Ok(proc)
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

    #[test]
    fn window_context_is_appended_on_start_and_resume() -> Result<()> {
        for resume in [None, Some("session")] {
            let args = arguments(&Start { cwd: ".", model: None, mode: None, resume, copy: false });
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
