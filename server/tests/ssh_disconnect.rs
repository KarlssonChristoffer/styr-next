//! What the user meets when an SSH connection breaks in the middle of something, comes back, or the server restarts meanwhile.
//! The whole program on a loopback port, with a stand-in for `ssh` and the fake agent behind it. Nothing leaves this computer: the
//! server's PATH holds the stand-in and `kill`, and no other `ssh`.
//!
//! The test plays the remote computer. It decides which lines get through in each direction, so it knows both what the agent there
//! did and what Styr could see of it. Styr knows only the latter, and must not claim more.
#![cfg(unix)]
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

/// The local `ssh` program. Each connection gets a folder with what Styr wrote (`up`) and what it may read (`down`), and lasts until
/// there is a file named `cut`, Styr closes its input, the folder goes away or five minutes have passed. With a file named `lingers`
/// in the lab a closed input does not end it while the test lives, as when the agent over there does not leave. Git is never there.
/// What is in `cut` is the last it says about errors. With a file named `fails` in the lab it only says what is there. With one named
/// `runs` it is the shell over there itself, for a command that ends before there is an agent.
/// It ends its own process group, so it first checks that it leads one, as every agent Styr starts does.
const SSH: &str = r#"#!/bin/sh
PATH=/usr/bin:/bin
while [ "$#" -gt 0 ] && [ "$1" != -- ]; do shift; done
[ "$#" -eq 3 ] && [ "$2" = stand-in.invalid ] || exit 64
case $3 in *"exec 'claude'"*) ;; *) exit 1 ;; esac
[ "$(ps -o pgid= -p $$ | tr -d ' ')" = "$$" ] || exit 65
[ ! -e "$LAB/fails" ] || { cat "$LAB/fails" >&2; exit 255; }
[ ! -e "$LAB/runs" ] || HOME=$LAB/remote-home exec /bin/sh -c "$3"
n=1
until mkdir "$LAB/link-$n" 2>/dev/null; do n=$((n + 1)); [ "$n" -lt 10 ] || exit 66; done
link=$LAB/link-$n
printf '%s' "$3" >"$link/command"
printf '%s' "$$" >"$link/pid"
: >"$link/down"
exec 3<&0
if [ -e "$LAB/block-large-answer" ]; then
    # Hold the input open but stop reading before the large answer. In the control there is no earlier decision.
    (while IFS= read -r line; do
        printf '%s\n' "$line"
        case "$line" in *control_response*|*"kvar large request only"*) exec sleep 45;; esac
    done) <&3 >"$link/up" &
else
    cat <&3 >"$link/up" &
fi
up=$!
tail -n +1 -f "$link/down" &
: >"$link/open"
i=0
while [ -d "$link" ] && [ ! -e "$link/cut" ] && [ "$i" -lt 15000 ]; do
    kill -0 "$up" 2>/dev/null || { [ -e "$LAB/lingers" ] && kill -0 "$TEST_PID" 2>/dev/null; } || break
    sleep 0.02
    i=$((i + 1))
done
trap '' TERM
kill -TERM 0
wait
[ ! -e "$link/cut" ] || cat "$link/cut" >&2
[ ! -e "$link/exit-code" ] || exit "$(cat "$link/exit-code")"
exit 255
"#;

/// How long Styr is watched for connecting by itself. Later than this is not seen.
const QUIET: Duration = Duration::from_millis(1500);
/// Longer than the server lets shown text wait before it saves it, when there is more.
const SAVE_DUE: Duration = Duration::from_millis(1100);

async fn until<T>(what: &str, ready: impl AsyncFn() -> Option<T>) -> Result<T> {
    let wait = async {
        loop {
            if let Some(found) = ready().await {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait).await.with_context(|| format!("waited too long for {what}"))
}

/// Two computers in one scratch folder: Styr's, and the one it reaches over SSH.
struct Lab(tempfile::TempDir);

impl Lab {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let at = |name: &str| dir.path().join(name);
        for name in ["bin", "home", "remote-home/.local/bin", "Åsa's project"] {
            std::fs::create_dir_all(at(name))?;
        }
        std::fs::write(at("bin/ssh"), SSH)?;
        std::fs::set_permissions(at("bin/ssh"), std::fs::Permissions::from_mode(0o755))?;
        let kill = ["/bin/kill", "/usr/bin/kill"].into_iter().find(|p| Path::new(p).is_file()).context("no kill program")?;
        symlink(kill, at("bin/kill"))?;
        symlink(env!("CARGO_BIN_EXE_fake_claude"), at("remote-home/.local/bin/claude"))?;
        Ok(Self(dir))
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn address(&self) -> String {
        format!("ssh://stand-in.invalid{}", self.at("Åsa's project").display())
    }

    /// From now on only a kill ends the local `ssh`, not a closed input.
    fn linger(&self) -> Result<()> {
        Ok(std::fs::write(self.at("lingers"), "")?)
    }

    /// How many times Styr has connected to start an agent.
    fn links(&self) -> usize {
        (1..10).take_while(|n| self.at(&format!("link-{n}")).exists()).count()
    }

    async fn dialled(&self, n: usize) -> Result<PathBuf> {
        let link = self.at(&format!("link-{n}"));
        until(&format!("connection {n}"), async || link.join("open").exists().then_some(())).await?;
        Ok(link)
    }

    /// Lets connection `n` through and runs what it asks for, in a shell as `sshd` does. Everything passes in both directions, but
    /// only the first `pieces` of text from the agent. The rest is held back. With none, nothing at all comes from there.
    async fn accept(&self, n: usize, pieces: usize) -> Result<Link> {
        let dir = self.dialled(n).await?;
        let command = std::fs::read_to_string(dir.join("command"))?;
        let mut remote = Command::new("/bin/sh")
            .args(["-c", &command])
            .env_clear()
            .env("HOME", self.at("remote-home"))
            .env("PATH", "/usr/bin:/bin")
            .env("FAKE_PACE", "1")
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let wire = Arc::new(Wire {
            up: true.into(),
            down: (pieces > 0).into(),
            pieces: pieces.into(),
            cut: false.into(),
            held: Mutex::default(),
            written: Mutex::default(),
            heard: Mutex::default(),
            said: Mutex::default(),
        });
        let mut pumps = tokio::task::JoinSet::new();
        pumps.spawn(wire.clone().carry_up(dir.join("up"), remote.stdin.take().context("stdin")?));
        pumps.spawn(wire.clone().carry_down(remote.stdout.take().context("stdout")?, dir.join("down")));
        Ok(Link { dir, command, wire, _remote: remote, _pumps: pumps })
    }

    /// Breaks connection `n` before anything in it has reached the other computer.
    async fn lose(&self, n: usize, text: &str) -> Result<()> {
        let dir = self.dialled(n).await?;
        until("the message in the connection", async || std::fs::read_to_string(dir.join("up")).ok()?.contains(text).then_some(())).await?;
        std::fs::write(dir.join("cut"), "")?;
        Ok(())
    }
}

/// What passes between the computers, and what each side has really said.
struct Wire {
    up: AtomicBool,
    down: AtomicBool,
    pieces: AtomicUsize,
    cut: AtomicBool,
    /// Lines from the agent that have not got through.
    held: Mutex<VecDeque<String>>,
    /// By Styr, to its own `ssh`.
    written: Mutex<Vec<Value>>,
    /// By the agent, of that.
    heard: Mutex<Vec<Value>>,
    /// By the agent, whether or not it got through.
    said: Mutex<Vec<Value>>,
}

impl Wire {
    async fn carry_up(self: Arc<Self>, from: PathBuf, mut to: tokio::process::ChildStdin) -> Result<()> {
        let mut done = 0;
        // Leaving closes the agent's input, as when `sshd` finds out.
        while !self.cut.load(SeqCst) {
            let all = std::fs::read(&from).unwrap_or_default();
            while let Some(end) = all[done..].iter().position(|b| *b == b'\n') {
                let line = &all[done..=done + end];
                let value: Value = serde_json::from_slice(line)?;
                if self.up.load(SeqCst) {
                    to.write_all(line).await?;
                    self.heard.lock().unwrap().push(value.clone());
                }
                self.written.lock().unwrap().push(value);
                done += end + 1;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok(())
    }

    async fn carry_down(self: Arc<Self>, from: tokio::process::ChildStdout, to: PathBuf) -> Result<()> {
        let mut to = tokio::fs::File::options().append(true).open(to).await?;
        let mut lines = BufReader::new(from).lines();
        while let Some(line) = lines.next_line().await? {
            let value: Value = serde_json::from_str(&line)?;
            if self.down.load(SeqCst) {
                to.write_all(format!("{line}\n").as_bytes()).await?;
                to.flush().await?;
                if piece(&value).is_some() && self.pieces.fetch_sub(1, SeqCst) == 1 {
                    self.down.store(false, SeqCst);
                }
            } else {
                self.held.lock().unwrap().push_back(line);
            }
            self.said.lock().unwrap().push(value);
        }
        Ok(())
    }
}

fn piece(said: &Value) -> Option<&str> {
    said["event"]["delta"]["text"].as_str()
}

fn words(lines: &[Value]) -> Vec<String> {
    let users = lines.iter().filter(|v| v["type"] == "user");
    users.map(|v| v["message"]["content"][0]["text"].as_str().unwrap_or_default().to_string()).collect()
}

/// A connection the other computer took. Dropping it ends the agent there.
struct Link {
    dir: PathBuf,
    command: String,
    wire: Arc<Wire>,
    _remote: Child,
    _pumps: tokio::task::JoinSet<Result<()>>,
}

impl Link {
    fn cut(&self) -> Result<()> {
        self.cut_saying("")
    }

    /// `why` is the last there is on `ssh`'s error output. Programs over there write to it too.
    fn cut_saying(&self, why: &str) -> Result<()> {
        // Whole at once, since the stand-in looks for it all the time.
        std::fs::write(self.dir.join("cutting"), why)?;
        std::fs::rename(self.dir.join("cutting"), self.dir.join("cut"))?;
        self.wire.cut.store(true, SeqCst);
        Ok(())
    }

    /// Lets `n` more pieces of text through. The agent must have finished its turn, so that nothing else is written meanwhile.
    fn more(&self, n: usize) -> Result<()> {
        let mut held = self.wire.held.lock().unwrap();
        let mut down = std::fs::File::options().append(true).open(self.dir.join("down"))?;
        let mut left = n;
        while left > 0 {
            let line = held.pop_front().context("the agent wrote no more")?;
            left -= usize::from(piece(&serde_json::from_str(&line)?).is_some());
            down.write_all(format!("{line}\n").as_bytes())?;
        }
        Ok(())
    }

    /// The messages the agent got.
    fn messages(&self) -> Vec<String> {
        words(&self.wire.heard.lock().unwrap())
    }

    /// The decisions the agent got.
    fn decisions(&self) -> Vec<Value> {
        let heard = self.wire.heard.lock().unwrap();
        heard.iter().filter(|v| v["type"] == "control_response").map(|v| v["response"]["response"]["behavior"].clone()).collect()
    }

    async fn agent_said(&self, what: &str, is: impl Fn(&Value) -> bool) -> Result<()> {
        until(what, async || self.wire.said.lock().unwrap().iter().any(&is).then_some(())).await
    }

    async fn styr_wrote(&self, what: &str, is: impl Fn(&Value) -> bool) -> Result<()> {
        until(what, async || self.wire.written.lock().unwrap().iter().any(&is).then_some(())).await
    }

    /// The first `n` pieces of text the agent wrote, and all of it.
    fn text(&self, n: usize) -> (String, String) {
        let said = self.wire.said.lock().unwrap();
        let pieces: Vec<&str> = said.iter().filter_map(piece).collect();
        (pieces[..n].concat(), pieces.concat())
    }

    /// The local `ssh` has ended. One nobody has collected yet counts as ended.
    async fn client_ended(&self) -> Result<()> {
        let pid = std::fs::read_to_string(self.dir.join("pid"))?;
        until("the local ssh to end", async || {
            let ps = Command::new("/bin/ps").args(["-o", "stat=", "-p", &pid]).output().await.ok()?;
            let stat = String::from_utf8_lossy(&ps.stdout).trim().to_string();
            (stat.is_empty() || stat.starts_with('Z')).then_some(())
        })
        .await
    }
}

/// Styr, with one thread in it.
struct Styr {
    process: Child,
    http: reqwest::Client,
    base: String,
    token: String,
}

struct View {
    thread: Value,
    items: Vec<Value>,
}

impl View {
    fn of(&self, kind: &str) -> Vec<&Value> {
        self.items.iter().filter(|i| i["kind"] == kind).collect()
    }

    /// The user's messages, as (text, status).
    fn messages(&self) -> Vec<(&str, &str)> {
        self.of("user").iter().map(|i| (i["text"].as_str().unwrap_or("?"), i["status"].as_str().unwrap_or("?"))).collect()
    }

    fn uuid(&self, text: &str) -> Result<String> {
        let found = self.of("user").into_iter().find(|i| i["text"] == text);
        Ok(found.and_then(|i| i["uuid"].as_str()).context("no such message")?.into())
    }

    /// The decisions, as (request, status).
    fn asks(&self) -> Vec<(String, &str)> {
        self.of("ask").iter().map(|i| (i["request"].as_str().unwrap_or("?").into(), i["status"].as_str().unwrap_or("?"))).collect()
    }

    /// Failed because the connection broke, and says that the work may still be going on.
    fn lost(&self) -> bool {
        let says = |v: &Value| v.as_str().is_some_and(|s| s.contains("SSH failed or disconnected") && s.contains("already running"));
        let turn = self.of("turn").last().is_some_and(|t| t["result"] == "failed" && says(&t["error"]));
        turn && self.thread["state"] == "failed" && says(&self.thread["error"]) && self.thread["activity"].is_null()
    }

    /// Everything the user can see, without what differs between any two runs.
    fn told(&self) -> Value {
        let mut items = self.items.clone();
        for item in items.iter_mut().filter_map(Value::as_object_mut) {
            for key in ["id", "ts", "uuid", "tool_id", "ended", "ms", "request"] {
                item.remove(key);
            }
        }
        let t = &self.thread;
        json!({ "items": items, "state": t["state"], "error": t["error"], "unsent": t["unsent"], "wants": t["wants"], "activity": t["activity"] })
    }
}

impl Styr {
    async fn start(lab: &Lab) -> Result<Self> {
        let home = lab.at("home");
        // The one before this may have been killed and left its port behind.
        std::fs::remove_file(home.join("port")).ok();
        let process = common::styrd()
            .env_clear()
            .env("STYR_HOME", &home)
            .env("STYR_PORT", "0")
            .env("HOME", &home)
            .env("PATH", lab.at("bin"))
            .env("LAB", lab.0.path())
            .env("TEST_PID", std::process::id().to_string())
            .stdin(Stdio::null())
            .spawn()?;
        let port = until("the server", async || std::fs::read_to_string(home.join("port")).ok()?.parse::<u16>().ok()).await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(20)).build()?;
        Ok(Self { process, http, base: format!("http://127.0.0.1:{port}/api"), token })
    }

    /// The server goes away, by its own quit or killed on the spot, and a new one opens the same data.
    async fn restart(mut self, lab: &Lab, killed: bool) -> Result<Self> {
        if killed {
            self.process.start_kill()?;
        } else {
            self.post("/quit", json!({})).await?;
        }
        let status = tokio::time::timeout(Duration::from_secs(20), self.process.wait()).await??;
        ensure!(status.success() != killed, "{status}");
        Self::start(lab).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let answer = self.http.post(format!("{}{path}", self.base)).bearer_auth(&self.token).json(&body).send().await?;
        let (status, body) = (answer.status(), answer.json().await?);
        ensure!(status.is_success(), "{path}: {status} {body}");
        Ok(body)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let answer = self.http.get(format!("{}{path}", self.base)).bearer_auth(&self.token).send().await?;
        Ok(answer.error_for_status()?.json().await?)
    }

    async fn begin(&self, lab: &Lab, text: &str) -> Result<()> {
        self.post("/trust", json!({ "cwd": lab.address() })).await?;
        self.post("/threads", json!({ "cwd": lab.address(), "text": text, "uuid": uuid::Uuid::new_v4().to_string() })).await?;
        Ok(())
    }

    async fn view(&self) -> Result<View> {
        let thread = self.get("/state").await?["threads"][0].clone();
        let items = self.get(&format!("/threads/{}", thread["id"].as_str().context("no thread")?)).await?["items"].clone();
        Ok(View { thread, items: items.as_array().context("items")?.clone() })
    }

    /// To the thread.
    async fn tell(&self, what: &str, body: Value) -> Result<()> {
        let thread = self.view().await?.thread;
        self.post(&format!("/threads/{}/{what}", thread["id"].as_str().context("no thread")?), body).await?;
        Ok(())
    }

    async fn send(&self, text: &str) -> Result<()> {
        self.tell("send", json!({ "uuid": uuid::Uuid::new_v4().to_string(), "text": text })).await
    }

    async fn until(&self, what: &str, ok: impl Fn(&View) -> bool) -> Result<View> {
        until(what, async || self.view().await.ok().filter(&ok)).await
    }

    /// Failed with the connection, and not trying again by itself.
    async fn lost(&self, lab: &Lab) -> Result<View> {
        let view = self.until("the lost connection", View::lost).await?;
        self.waits_for_the_user(lab).await?;
        Ok(view)
    }

    /// Starts no agent by itself, neither at once nor a moment later, and changes nothing the user sees. Every connection leaves
    /// its folder behind, so one that comes and goes is seen too, and one on its way is still a program that runs.
    async fn waits_for_the_user(&self, lab: &Lab) -> Result<()> {
        let (before, links) = (self.view().await?, lab.links());
        let since = std::time::Instant::now();
        while since.elapsed() < QUIET {
            ensure!(lab.links() == links, "Styr connected by itself");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.rests().await?;
        ensure!(lab.links() == links, "Styr connected by itself");
        let after = self.view().await?;
        ensure!((after.told(), &after.items) == (before.told(), &before.items), "the thread changed by itself");
        Ok(())
    }

    /// It runs no other program, so no agent and no `ssh`.
    async fn rests(&self) -> Result<()> {
        let me = self.process.id().context("the server has ended")?.to_string();
        until("the server to rest", async || {
            let ps = Command::new("/bin/ps").args(["-A", "-o", "ppid=,stat="]).output().await.ok().filter(|ps| ps.status.success())?;
            let all = String::from_utf8_lossy(&ps.stdout).to_string();
            let mut running = all.lines().filter_map(|l| l.split_whitespace().collect::<Vec<_>>().try_into().ok());
            (!running.any(|[parent, stat]: [&str; 2]| parent == me && !stat.starts_with('Z'))).then_some(())
        })
        .await
    }

    async fn idle(&self) -> Result<View> {
        self.until("the answer", |v| v.thread["state"] == "idle").await
    }

    /// Sending it again without a yes to a possible duplicate is refused, and changes nothing.
    async fn needs_a_yes(&self, uuid: &str) -> Result<()> {
        let before = self.view().await?;
        let why = self.tell("again", json!({ "uuid": uuid })).await.err().context("sent again without a yes")?.to_string();
        ensure!(why.contains("400") && why.contains("Delivery uncertain"), "{why}");
        ensure!(self.view().await?.items == before.items, "a refused retry changed something");
        Ok(())
    }

    /// Nothing the user can choose gets an old decision through.
    async fn stale(&self, request: &str) -> Result<()> {
        for route in ["answer", "v1/answer"] {
            for choice in ["allow", "allow_thread", "deny"] {
                let late = self.tell(route, json!({ "request": request, "choice": choice })).await;
                let why = format!("{:#}", late.err().with_context(|| format!("a late {choice} was taken"))?);
                ensure!(why.contains("This question is closed"), "{why}");
            }
        }
        Ok(())
    }
}

fn goes_on_in(link: &Link, session: &Value) -> Result<()> {
    let resume = format!("'--resume' '{}'", session.as_str().context("no session")?);
    ensure!(link.command.contains(&resume), "a new conversation was started");
    Ok(())
}

/// Text in the middle: the agent finished its answer, and only the beginning of it got here.
#[tokio::test]
async fn a_cut_in_the_middle_of_an_answer_keeps_what_was_seen_and_repeats_nothing() -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "lång").await?;
    let link = lab.accept(1, 3).await?;
    assert!(!link.command.contains("--resume"));
    link.agent_said("the end of its turn", |v| v["type"] == "result" && v["is_error"] == false).await?;
    let (seen, whole) = link.text(3);
    assert!(whole.len() > seen.len());
    let before = styr.until("the first words", |v| v.of("text").iter().any(|t| t["text"] == seen)).await?;
    // The agent is done, but nothing here can tell.
    assert_eq!(before.thread["state"], "working");
    link.cut()?;

    let after = styr.lost(&lab).await?;
    let [text] = after.of("text")[..] else { anyhow::bail!("the text was lost or repeated") };
    assert_eq!((&text["text"], &text["done"]), (&json!(seen), &json!(true)));
    assert_eq!(after.messages(), [("lång", "read")]);
    assert_eq!(after.thread["unsent"], 0);
    assert_eq!(after.thread["session"], before.thread["session"]);

    styr.send("vidare").await?;
    let link = lab.accept(2, usize::MAX).await?;
    goes_on_in(&link, &before.thread["session"])?;
    let done = styr.idle().await?;
    assert_eq!(link.messages(), ["vidare"], "the first message must not run twice by itself");
    assert_eq!(done.messages(), [("lång", "read"), ("vidare", "read")]);
    assert_eq!(done.of("text")[0], text, "the interrupted answer was changed");
    assert_eq!(done.thread["error"], Value::Null);
    assert_eq!(lab.links(), 2);
    Ok(())
}

/// A follow-up the agent has in its queue when the connection breaks. Returns what the user is told about it.
/// The server restarts before the user decides, by its own quit or `killed`.
async fn follow_up(read_there: bool, killed: bool) -> Result<Value> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "långsamt").await?;
    let link = lab.accept(1, usize::MAX).await?;
    styr.until("the tool", |v| !v.of("tool").is_empty()).await?;
    styr.send("nästa").await?;
    let queued = styr.until("the queue", |v| v.messages() == [("långsamt", "read"), ("nästa", "queued")]).await?;
    let old = queued.uuid("nästa")?;
    // The agent says nothing more until its tool is done, so the silence starts exactly here.
    link.wire.down.store(false, SeqCst);
    if read_there {
        std::fs::write(lab.at("Åsa's project/go"), "")?;
        link.agent_said("that it read the follow-up", |v| v["command_uuid"] == old.as_str() && v["state"] == "completed").await?;
        link.agent_said("the end of its turn", |v| v["type"] == "result").await?;
    }
    link.cut()?;

    let lost = styr.lost(&lab).await?;
    assert_eq!(lost.messages(), [("långsamt", "read"), ("nästa", "uncertain")]);
    assert_eq!(lost.thread["unsent"], 1);
    let told = lost.told();

    // Only the user sends it again, once, and as a message of its own.
    styr.needs_a_yes(&old).await?;
    let styr = styr.restart(&lab, killed).await?;
    styr.waits_for_the_user(&lab).await?;
    assert_eq!(styr.view().await?.items, lost.items, "the restart changed what the user is told");
    styr.needs_a_yes(&old).await?;
    // Two windows say yes at once. Only one of them may send it.
    let yes = || styr.tell("again", json!({ "uuid": old, "confirm_uncertain": true }));
    let (one, other) = tokio::join!(yes(), yes());
    assert_eq!(usize::from(one.is_ok()) + usize::from(other.is_ok()), 1, "{one:?} {other:?}");
    let second = lab.accept(2, usize::MAX).await?;
    goes_on_in(&second, &queued.thread["session"])?;
    let done = styr.idle().await?;
    assert_eq!(second.messages(), ["nästa"]);
    assert_eq!(done.messages(), [("långsamt", "read"), ("nästa", "read")]);
    assert_eq!(done.thread["unsent"], 0);
    assert_ne!(done.uuid("nästa")?, old);
    for confirm in [false, true] {
        let late = styr.tell("again", json!({ "uuid": old, "confirm_uncertain": confirm })).await;
        assert!(late.is_err(), "the same message was sent again twice");
    }
    // The second connection stays open, so only what comes through it and a third one would tell.
    tokio::time::sleep(QUIET).await;
    assert_eq!(second.messages(), ["nästa"]);
    assert_eq!(lab.links(), 2);
    // Read twice there if it was read before the cut. Nothing here can prevent it, which is why the error says to check.
    let reads = [&link, &second].map(|l| {
        let said = l.wire.said.lock().unwrap();
        let mine = said.iter().filter_map(piece).collect::<String>();
        mine.matches("nästa").count()
    });
    assert_eq!(reads, [usize::from(read_there), 1]);
    Ok(told)
}

#[tokio::test]
async fn a_queued_follow_up_is_given_back_the_same_way_whether_or_not_it_was_read_there() -> Result<()> {
    let (unread, read) = tokio::try_join!(follow_up(false, false), follow_up(true, true))?;
    assert_eq!(unread, read, "Styr claims to know what happened on the other computer");
    Ok(())
}

/// Styr's own `ssh` took the message, and the other computer never saw it. Then connecting fails once more.
#[tokio::test]
async fn text_that_never_arrived_is_kept_until_the_user_gets_it_through() -> Result<()> {
    const TEXT: &str = "rad ett 'citat' $HOME\nrad två åäö";
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "hej").await?;
    let link = lab.accept(1, usize::MAX).await?;
    let session = styr.idle().await?.thread["session"].clone();

    link.wire.up.store(false, SeqCst);
    let first = uuid::Uuid::new_v4().to_string();
    let message = json!({ "uuid": first, "text": TEXT });
    styr.tell("send", message.clone()).await?;
    link.styr_wrote("the message", |v| v["uuid"] == first.as_str()).await?;
    assert_eq!(styr.view().await?.messages(), [("hej", "read"), (TEXT, "sending")], "it is not read until the agent says so");
    link.cut()?;
    let kept = [("hej", "read"), (TEXT, "uncertain")];
    let lost = styr.lost(&lab).await?;
    assert_eq!((lost.messages(), &lost.thread["unsent"]), (kept.to_vec(), &json!(1)));
    assert_eq!(link.messages(), ["hej"]);

    // A window that never heard the answer sends the same message once more. It is a receipt, not a new attempt.
    styr.tell("send", message).await?;
    let same = styr.view().await?;
    assert_eq!((same.told(), &same.items), (lost.told(), &lost.items));
    styr.rests().await?;

    styr.needs_a_yes(&first).await?;
    styr.tell("again", json!({ "uuid": first, "confirm_uncertain": true })).await?;
    lab.lose(2, "rad ett").await?;
    let lost = styr.until("the second lost connection", |v| v.lost() && v.of("turn").len() == 3).await?;
    styr.waits_for_the_user(&lab).await?;
    assert_eq!((lost.messages(), &lost.thread["unsent"]), (kept.to_vec(), &json!(1)));

    let styr = styr.restart(&lab, false).await?;
    styr.rests().await?;
    let back = styr.view().await?;
    assert_eq!((back.messages(), &back.thread["unsent"]), (kept.to_vec(), &json!(1)));
    let again = back.uuid(TEXT)?;
    styr.needs_a_yes(&again).await?;
    styr.tell("again", json!({ "uuid": again, "confirm_uncertain": true })).await?;
    let link = lab.accept(3, usize::MAX).await?;
    goes_on_in(&link, &session)?;
    let done = styr.idle().await?;
    assert_eq!(link.messages(), [TEXT]);
    assert_eq!((done.messages(), &done.thread["unsent"]), (vec![("hej", "read"), (TEXT, "read")], &json!(0)));
    assert_eq!(lab.links(), 3);
    Ok(())
}

#[tokio::test]
async fn an_approval_that_waited_when_the_connection_broke_can_never_be_given() -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "lov").await?;
    let link = lab.accept(1, usize::MAX).await?;
    let asked = styr.until("the question", |v| v.thread["state"] == "needs_you").await?;
    let old = asked.asks()[0].0.clone();
    link.cut()?;
    let lost = styr.lost(&lab).await?;
    assert_eq!(lost.asks(), [(old.clone(), "gone")]);
    assert_eq!(lost.thread["wants"], Value::Null);
    styr.stale(&old).await?;
    styr.rests().await?;
    assert!(link.decisions().is_empty());

    // The same question again, from the agent that took over. The old answer must not be taken for it.
    styr.send("lov").await?;
    let link = lab.accept(2, usize::MAX).await?;
    goes_on_in(&link, &asked.thread["session"])?;
    let again = styr.until("the new question", |v| v.thread["state"] == "needs_you").await?;
    let new = again.asks()[1].0.clone();
    assert_ne!(new, old);
    styr.stale(&old).await?;
    assert_eq!(styr.view().await?.asks(), [(old.clone(), "gone"), (new.clone(), "open")]);
    styr.tell("v1/answer", json!({ "request": new, "choice": "deny" })).await?;
    let done = styr.idle().await?;
    assert_eq!(link.decisions(), ["deny"], "only the answer to the new question may arrive");
    assert_eq!(done.asks(), [(old, "gone"), (new, "denied")]);
    assert_eq!(lab.links(), 2);
    Ok(())
}

/// "Allowed" means that the local `ssh` has the answer. That the command ran is nothing Styr can know, so it must not say so, and
/// must not send the answer to the next agent either.
#[tokio::test]
async fn an_answer_lost_on_the_way_is_not_told_as_done_and_not_sent_again() -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "lov").await?;
    let link = lab.accept(1, usize::MAX).await?;
    let asked = styr.until("the question", |v| v.thread["state"] == "needs_you").await?;
    let request = asked.asks()[0].0.clone();
    link.wire.up.store(false, SeqCst);
    styr.tell("v1/answer", json!({ "request": request, "choice": "allow" })).await?;
    link.styr_wrote("the answer", |v| v["type"] == "control_response").await?;
    let answered = styr.view().await?;
    assert_eq!((answered.asks(), &answered.thread["state"]), (vec![(request.clone(), "allowed")], &json!("working")));
    link.cut()?;
    let lost = styr.lost(&lab).await?;
    assert!(link.decisions().is_empty());
    let [tool] = lost.of("tool")[..] else { anyhow::bail!("one command") };
    assert_eq!((&tool["status"], &tool["output"]), (&json!("stopped"), &json!("")));

    let styr = styr.restart(&lab, false).await?;
    styr.rests().await?;
    assert_eq!(styr.view().await?.items, lost.items);
    styr.stale(&request).await?;
    styr.send("vidare").await?;
    let link = lab.accept(2, usize::MAX).await?;
    styr.idle().await?;
    assert_eq!((link.messages(), link.decisions()), (vec!["vidare".to_string()], vec![]));
    assert_eq!(lab.links(), 2);
    Ok(())
}

/// The server goes away while the agent waits for a yes, with a follow-up in its queue. An orderly end kills the local `ssh`, which
/// would otherwise stay. A killed server cannot, so there only the closed input ends it.
async fn restart_while_waiting(killed: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "lov").await?;
    let link = lab.accept(1, usize::MAX).await?;
    styr.until("the question", |v| v.thread["state"] == "needs_you").await?;
    styr.send("nästa").await?;
    let before = styr.until("the queue", |v| v.messages() == [("lov", "read"), ("nästa", "queued")]).await?;
    let request = before.asks()[0].0.clone();

    if !killed {
        lab.linger()?;
    }
    let styr = styr.restart(&lab, killed).await?;
    link.client_ended().await?;
    styr.waits_for_the_user(&lab).await?;
    let back = styr.view().await?;
    assert_eq!((&back.thread["state"], &back.thread["unsent"], &back.thread["wants"]), (&json!("failed"), &json!(1), &Value::Null));
    assert_eq!(back.messages(), [("lov", "read"), ("nästa", "uncertain")]);
    assert_eq!(back.asks(), [(request.clone(), "gone")]);
    assert_eq!((back.of("note").len(), back.of("tool")[0]["status"].as_str()), (1, Some("stopped")));
    styr.stale(&request).await?;

    let styr = styr.restart(&lab, killed).await?;
    styr.waits_for_the_user(&lab).await?;
    let twice = styr.view().await?;
    assert_eq!((twice.told(), &twice.items), (back.told(), &back.items), "a second restart changed something");
    styr.stale(&request).await?;

    // The local queue cannot prove whether the remote agent already read the follow-up.
    let uuid = back.uuid("nästa")?;
    let retry = styr.tell("again", json!({ "uuid": uuid })).await;
    let why = retry.expect_err("ordinary retry must be refused").to_string();
    ensure!(why.contains("400") && why.contains("Delivery uncertain"), "{why}");
    assert_eq!(styr.view().await?.items, back.items);
    assert_eq!(lab.links(), 1);
    styr.tell("again", json!({ "uuid": uuid, "confirm_uncertain": true })).await?;
    // Neither restart nor any late answer connected, so this is the second connection.
    let second = lab.accept(2, usize::MAX).await?;
    goes_on_in(&second, &before.thread["session"])?;
    let done = styr.idle().await?;
    styr.stale(&request).await?;
    assert_eq!((second.messages(), second.decisions()), (vec!["nästa".to_string()], vec![]));
    assert_eq!((done.messages(), &done.thread["unsent"]), (vec![("lov", "read"), ("nästa", "read")], &json!(0)));
    assert!(link.decisions().is_empty());
    assert_eq!(lab.links(), 2);
    Ok(())
}

#[tokio::test]
async fn a_restart_while_an_approval_waits_gives_back_the_follow_up_and_nothing_else() -> Result<()> {
    tokio::try_join!(restart_while_waiting(false), restart_while_waiting(true))?;
    Ok(())
}

/// The server goes away in the middle of an answer. An orderly end keeps all the user saw. A killed one can lose the latest of it,
/// but not what was there at the last periodic save. The fourth piece comes when that save is due, and the user sees it only once
/// it is saved. The fifth comes right after.
async fn restart_while_writing(killed: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "lång").await?;
    let link = lab.accept(1, 3).await?;
    link.agent_said("the end of its turn", |v| v["type"] == "result").await?;
    let [(first, _), (saved, _), (seen, _)] = [3, 4, 5].map(|n| link.text(n));
    let shows = |text: String| move |v: &View| v.of("text").iter().any(|t| t["text"] == text);
    styr.until("the first words", shows(first)).await?;
    tokio::time::sleep(SAVE_DUE).await;
    link.more(1)?;
    styr.until("the words that are saved", shows(saved.clone())).await?;
    link.more(1)?;
    let before = styr.until("the last words", shows(seen.clone())).await?;

    if !killed {
        lab.linger()?;
    }
    let styr = styr.restart(&lab, killed).await?;
    link.client_ended().await?;
    styr.waits_for_the_user(&lab).await?;
    let back = styr.view().await?;
    let [text] = back.of("text")[..] else { anyhow::bail!("the text was lost or repeated") };
    let kept = text["text"].as_str().context("text")?;
    let enough = if killed { seen.starts_with(kept) && kept.starts_with(&saved) } else { seen == kept };
    assert!(enough, "kept {} of {} bytes, and {} were due to be saved", kept.len(), seen.len(), saved.len());
    assert_eq!(text["done"], true);
    assert_eq!((back.messages(), &back.thread["unsent"]), (vec![("lång", "read")], &json!(0)));
    assert_eq!((&back.thread["state"], back.of("note").len()), (&json!("failed"), 1));

    styr.send("vidare").await?;
    let link = lab.accept(2, usize::MAX).await?;
    goes_on_in(&link, &before.thread["session"])?;
    let done = styr.idle().await?;
    assert_eq!(link.messages(), ["vidare"]);
    assert_eq!(done.of("text")[0], text);
    assert_eq!(lab.links(), 2);
    Ok(())
}

#[tokio::test]
async fn a_restart_in_the_middle_of_an_answer_goes_on_in_the_same_conversation() -> Result<()> {
    tokio::try_join!(restart_while_writing(false), restart_while_writing(true))?;
    Ok(())
}

/// The connection goes silent without ending, so Styr ends its own `ssh` when the agent does not stop. That says no more about what
/// was read there than a cut does. Not even "Send now" may then send it again by itself.
async fn stop_in_silence(read: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "långsamt").await?;
    let link = lab.accept(1, usize::MAX).await?;
    styr.until("the tool", |v| !v.of("tool").is_empty()).await?;
    styr.send("nästa").await?;
    let queued = styr.until("the queue", |v| v.messages() == [("långsamt", "read"), ("nästa", "queued")]).await?;
    let uuid = queued.uuid("nästa")?;
    link.wire.down.store(false, SeqCst);
    std::fs::write(lab.at("Åsa's project/go"), "")?;
    link.agent_said("that it read the follow-up", |v| v["command_uuid"] == uuid.as_str() && v["state"] == "completed").await?;
    link.wire.up.store(false, SeqCst);

    styr.tell("stop", json!({ "read": read })).await?;
    let kept = [("långsamt", "read"), ("nästa", "uncertain")];
    let stopped = styr.until("the end of the silent agent", |v| v.thread["state"] != "working").await?;
    assert_eq!((stopped.messages(), &stopped.thread["unsent"]), (kept.to_vec(), &json!(1)));
    link.client_ended().await?;
    styr.waits_for_the_user(&lab).await?;
    styr.needs_a_yes(&uuid).await?;
    assert_eq!(lab.links(), 1);
    Ok(())
}

#[tokio::test]
async fn a_stop_while_the_connection_is_silent_sends_nothing_again_without_a_yes() -> Result<()> {
    tokio::try_join!(stop_in_silence(false), stop_in_silence(true))?;
    Ok(())
}

/// What `ssh` says when it never got in. A program over there can say the same, so the words prove nothing.
const REFUSALS: [&str; 5] = [
    "ssh: connect to host stand-in.invalid port 22: Connection refused\r\n",
    "ssh: Could not resolve hostname stand-in.invalid: Name or service not known\r\n",
    "Welcome\ndev@stand-in.invalid: Permission denied (publickey,password).\r\n",
    "Host key verification failed.\r\n",
    "styr-ssh-missing-claude\n",
];

/// The agent did the work, nothing of it got here, and the last words look like a connection that never was.
async fn done_but_called_refused(why: &str, killed: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "hej").await?;
    let first = lab.accept(1, 0).await?;
    first.agent_said("the end of its turn", |v| v["type"] == "result" && v["is_error"] == false).await?;
    first.cut_saying(why)?;
    let failed = styr.until("the lost connection", |v| v.thread["state"] == "failed").await?;
    assert_eq!((failed.messages(), &failed.thread["unsent"]), (vec![("hej", "uncertain")], &json!(1)), "{why}");
    let said = failed.thread["error"].as_str().context("no error")?;
    ensure!(said.contains("already running"), "the user is not told to check: {said}");
    let old = failed.uuid("hej")?;
    styr.needs_a_yes(&old).await?;

    let styr = styr.restart(&lab, killed).await?;
    styr.waits_for_the_user(&lab).await?;
    assert_eq!(styr.view().await?.items, failed.items);
    styr.needs_a_yes(&old).await?;
    styr.tell("again", json!({ "uuid": old, "confirm_uncertain": true })).await?;
    let second = lab.accept(2, usize::MAX).await?;
    let done = styr.idle().await?;
    assert_eq!((first.messages(), second.messages()), (vec!["hej".to_string()], vec!["hej".to_string()]));
    assert_eq!((done.messages(), &done.thread["unsent"], lab.links()), (vec![("hej", "read")], &json!(0), 2));
    Ok(())
}

#[tokio::test]
async fn finished_work_is_uncertain_whatever_the_last_words_of_ssh_look_like() -> Result<()> {
    let [refused, unknown, denied, key, ours] = REFUSALS;
    tokio::try_join!(
        done_but_called_refused(refused, false),
        done_but_called_refused(unknown, true),
        done_but_called_refused(denied, false),
        done_but_called_refused(key, true),
        done_but_called_refused(ours, false),
    )?;
    Ok(())
}

/// A nested SSH command can report a refusal for a different host on the same error stream.
#[tokio::test]
async fn a_denial_for_another_host_cannot_prove_the_agent_never_read_the_message() -> Result<()> {
    done_but_called_refused("nested@other.invalid: Permission denied (publickey).\r\n", false).await
}

/// Ways in which a start ends before there is an agent.
#[derive(Clone, Copy, Debug)]
enum Ends {
    /// Styr has only the words of `ssh` for it.
    Refused,
    /// Styr's own command says so, over there.
    NoFolder,
    NoAgent,
    /// There is no `ssh` to start.
    NoSsh,
}

impl Ends {
    /// Makes every start end so, or none.
    fn set(self, lab: &Lab, on: bool) -> Result<()> {
        let file = |name: &str| if on { std::fs::write(lab.at(name), REFUSALS[0]) } else { std::fs::remove_file(lab.at(name)) };
        let away = |name: &str| {
            let (here, there) = (lab.at(name), lab.at("away"));
            if on { std::fs::rename(here, there) } else { std::fs::rename(there, here) }
        };
        match self {
            Ends::Refused => file("fails")?,
            Ends::NoFolder => (file("runs")?, away("Åsa's project")?).1,
            Ends::NoAgent => (file("runs")?, away("remote-home/.local/bin/claude")?).1,
            Ends::NoSsh => away("bin/ssh")?,
        }
        Ok(())
    }
}

/// A message that may have been read is sent again with a yes, and that never gets there. The first time is as uncertain as before.
async fn yes_that_never_arrived(ends: Ends, killed: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "hej").await?;
    let first = lab.accept(1, 0).await?;
    first.agent_said("the end of its turn", |v| v["type"] == "result" && v["is_error"] == false).await?;
    first.cut()?;
    let mut uuid = styr.lost(&lab).await?.uuid("hej")?;

    ends.set(&lab, true)?;
    let mut styr = styr;
    // The second time from a server that has only what was saved.
    for turns in [2, 3] {
        styr.tell("again", json!({ "uuid": uuid, "confirm_uncertain": true })).await?;
        let failed = styr.until("the failed start", |v| v.thread["state"] == "failed" && v.of("turn").len() == turns).await?;
        assert_eq!((failed.messages(), &failed.thread["unsent"]), (vec![("hej", "uncertain")], &json!(1)), "{ends:?}");
        uuid = failed.uuid("hej")?;
        styr.needs_a_yes(&uuid).await?;
        styr = styr.restart(&lab, killed).await?;
        styr.waits_for_the_user(&lab).await?;
        assert_eq!(styr.view().await?.items, failed.items, "{ends:?}");
        styr.needs_a_yes(&uuid).await?;
    }

    ends.set(&lab, false)?;
    let yes = || styr.tell("again", json!({ "uuid": uuid, "confirm_uncertain": true }));
    let (one, other) = tokio::join!(yes(), yes());
    assert_eq!(usize::from(one.is_ok()) + usize::from(other.is_ok()), 1, "{one:?} {other:?}");
    let second = lab.accept(2, usize::MAX).await?;
    let done = styr.idle().await?;
    tokio::time::sleep(QUIET).await;
    assert_eq!((second.messages(), lab.links()), (vec!["hej".to_string()], 2));
    assert_eq!((done.messages(), &done.thread["unsent"]), (vec![("hej", "read")], &json!(0)));
    Ok(())
}

#[tokio::test]
async fn a_yes_that_never_arrived_leaves_the_message_as_uncertain_as_before() -> Result<()> {
    tokio::try_join!(
        yes_that_never_arrived(Ends::Refused, false),
        yes_that_never_arrived(Ends::NoFolder, true),
        yes_that_never_arrived(Ends::NoAgent, false),
        yes_that_never_arrived(Ends::NoSsh, true),
    )?;
    Ok(())
}

/// The agent says itself that it never read the second one. That says nothing about the first.
#[tokio::test]
async fn a_yes_that_a_stop_took_back_leaves_the_message_as_uncertain_as_before() -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "hej").await?;
    let first = lab.accept(1, 0).await?;
    first.agent_said("the end of its turn", |v| v["type"] == "result" && v["is_error"] == false).await?;
    first.cut()?;
    let old = styr.lost(&lab).await?.uuid("hej")?;

    styr.send("långsamt").await?;
    let second = lab.accept(2, usize::MAX).await?;
    styr.until("the tool", |v| !v.of("tool").is_empty()).await?;
    styr.tell("again", json!({ "uuid": old, "confirm_uncertain": true })).await?;
    styr.until("the queue", |v| v.messages().contains(&("hej", "queued"))).await?;
    styr.tell("stop", json!({})).await?;
    let stopped = styr.until("the stop", |v| v.thread["state"] == "idle").await?;
    second.agent_said("that it left the message", |v| v["state"] == "cancelled").await?;
    assert!(stopped.messages().contains(&("hej", "uncertain")), "{:?}", stopped.messages());
    let new = stopped.uuid("hej")?;
    styr.needs_a_yes(&new).await?;
    let styr = styr.restart(&lab, false).await?;
    assert_eq!(styr.view().await?.items, stopped.items);
    styr.needs_a_yes(&new).await?;
    assert_eq!(lab.links(), 2);
    Ok(())
}

/// Sending it again needs no yes, also after a restart.
async fn never_sent(ends: Ends) -> Result<()> {
    let lab = Lab::new()?;
    ends.set(&lab, true)?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "hej").await?;
    let failed = styr.until("the failed start", |v| v.thread["state"] == "failed").await?;
    assert_eq!((failed.messages(), &failed.thread["unsent"]), (vec![("hej", "failed")], &json!(1)), "{ends:?}");
    styr.waits_for_the_user(&lab).await?;
    let styr = styr.restart(&lab, false).await?;
    assert_eq!(styr.view().await?.items, failed.items);

    ends.set(&lab, false)?;
    styr.tell("again", json!({ "uuid": failed.uuid("hej")? })).await?;
    let link = lab.accept(1, usize::MAX).await?;
    let done = styr.idle().await?;
    assert_eq!((link.messages(), done.messages()), (vec!["hej".to_string()], vec![("hej", "read")]));
    assert_eq!((&done.thread["unsent"], lab.links()), (&json!(0), 1));
    Ok(())
}

#[tokio::test]
async fn a_message_that_was_provably_never_sent_can_be_sent_again_at_once() -> Result<()> {
    tokio::try_join!(never_sent(Ends::NoFolder), never_sent(Ends::NoAgent), never_sent(Ends::NoSsh))?;
    Ok(())
}

/// Model a remote wrapper returning the same diagnostic and exit code as the preflight shell.
/// The fake agent actually finished. Only stderr and the exit code reach the local client.
async fn completed_with_start_error(code: u8, marker: &str, prior_uncertainty: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "hej").await?;
    let completed = |v: &Value| v["type"] == "result" && v["is_error"] == false;
    if prior_uncertainty {
        let first = lab.accept(1, 0).await?;
        first.agent_said("the original result", completed).await?;
        first.cut()?;
        let old = styr.lost(&lab).await?.uuid("hej")?;
        styr.needs_a_yes(&old).await?;
        styr.tell("again", json!({ "uuid": old, "confirm_uncertain": true })).await?;
    }
    let n = if prior_uncertainty { 2 } else { 1 };
    let link = lab.accept(n, 0).await?;
    link.agent_said("completed work before the diagnostic", completed).await?;
    assert_eq!(link.messages(), ["hej"]);
    std::fs::write(link.dir.join("exit-code"), code.to_string())?;
    link.cut_saying(marker)?;
    let lost = styr.until("the diagnostic", |v| v.thread["state"] == "failed" && v.of("turn").len() == n).await?;
    let uuid = lost.uuid("hej")?;
    let styr = styr.restart(&lab, false).await?;
    assert_eq!(styr.view().await?.items, lost.items);

    // Check delivery before status so the failure proves that the same work ran again.
    let retry = styr.tell("again", json!({ "uuid": uuid })).await;
    let Err(error) = retry else {
        let repeated = lab.accept(n + 1, usize::MAX).await?;
        repeated.agent_said("the duplicate result", completed).await?;
        assert_eq!(repeated.messages(), ["hej"]);
        anyhow::bail!("ordinary retry repeated completed work after restart (code {code}, prior uncertainty: {prior_uncertainty})");
    };
    let why = error.to_string();
    ensure!(why.contains("400") && why.contains("Delivery uncertain"), "{why}");
    assert_eq!(lost.messages(), [("hej", "uncertain")]);
    assert_eq!(styr.view().await?.items, lost.items);
    styr.waits_for_the_user(&lab).await?;
    assert_eq!(lab.links(), n);
    Ok(())
}

#[tokio::test]
async fn completed_work_with_a_missing_agent_marker_still_needs_confirmation() -> Result<()> {
    completed_with_start_error(124, "styr-ssh-missing-claude\n", false).await
}

#[tokio::test]
async fn completed_work_with_a_missing_folder_marker_still_needs_confirmation() -> Result<()> {
    completed_with_start_error(125, "styr-ssh-missing-folder\n", false).await
}

#[tokio::test]
async fn completed_work_with_a_start_error_preserves_prior_uncertainty() -> Result<()> {
    tokio::try_join!(
        completed_with_start_error(124, "styr-ssh-missing-claude\n", true),
        completed_with_start_error(125, "styr-ssh-missing-folder\n", true),
    )?;
    Ok(())
}

/// The turn is done, and something left running asks. The local `ssh` takes the answer, but it never gets to the agent.
/// Returns the connection, what the user saw then, and the question.
async fn answered_between_turns(lab: &Lab, styr: &Styr, choice: &str) -> Result<(Link, View, String)> {
    styr.begin(lab, "kvar").await?;
    let link = lab.accept(1, usize::MAX).await?;
    link.agent_said("that it is done with the message", |v| v["state"] == "completed").await?;
    // What the agent says to this comes after that, so Styr has heard both when it shows.
    let thread = styr.view().await?.thread;
    let to = format!("{}/threads/{}", styr.base, thread["id"].as_str().context("no thread")?);
    styr.http.patch(to).bearer_auth(&styr.token).json(&json!({ "mode": "plan" })).send().await?.error_for_status()?;
    let asked = styr.until("the mode", |v| v.thread["mode_now"] == "plan").await?;
    let request = asked.asks()[0].0.clone();
    assert_eq!((asked.asks()[0].1, asked.of("turn")[0]["result"].as_str()), ("open", Some("done")));

    link.wire.up.store(false, SeqCst);
    styr.tell("v1/answer", json!({ "request": request, "choice": choice })).await?;
    link.styr_wrote("the answer", |v| v["type"] == "control_response").await?;
    let answered = styr.view().await?;
    assert_eq!(answered.thread["state"], "idle");
    Ok((link, answered, request))
}

/// The next message starts a new agent, which gets that message and never the old answer.
async fn goes_on_without_the_answer(lab: &Lab, styr: &Styr, request: &str) -> Result<()> {
    styr.waits_for_the_user(lab).await?;
    styr.stale(request).await?;
    styr.send("vidare").await?;
    let link = lab.accept(2, usize::MAX).await?;
    let done = styr.idle().await?;
    assert_eq!((link.messages(), link.decisions()), (vec!["vidare".to_string()], vec![]));
    assert_eq!((&done.thread["error"], lab.links()), (&Value::Null, 2));
    Ok(())
}

/// "Allowed" says only that the local `ssh` has the answer, so the user must be told that the connection went.
async fn answer_lost_with_the_connection(choice: &str, killed: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    let (link, answered, request) = answered_between_turns(&lab, &styr, choice).await?;
    link.cut()?;
    link.client_ended().await?;
    styr.waits_for_the_user(&lab).await?;
    let lost = styr.view().await?;
    ensure!(lost.lost(), "nothing tells that the connection went: {}, error {}", lost.thread["state"], lost.thread["error"]);
    assert_eq!(lost.asks(), answered.asks(), "the choice was changed");
    assert_eq!(lost.of("turn").len(), 2);

    let styr = styr.restart(&lab, killed).await?;
    let back = styr.view().await?;
    assert_eq!((back.told(), &back.items), (lost.told(), &lost.items), "the restart changed what the user is told");
    goes_on_without_the_answer(&lab, &styr, &request).await?;
    assert!(link.decisions().is_empty());
    Ok(())
}

#[tokio::test]
async fn an_answer_between_turns_lost_with_the_connection_is_told_and_not_sent_again() -> Result<()> {
    tokio::try_join!(answer_lost_with_the_connection("allow", false), answer_lost_with_the_connection("deny", true))?;
    Ok(())
}

/// The server goes away instead, and takes the connection with it.
async fn answer_lost_with_the_server(killed: bool, follow_up: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    let (link, answered, request) = answered_between_turns(&lab, &styr, "allow").await?;
    if follow_up {
        styr.send("follow up").await?;
    }
    if !killed {
        lab.linger()?;
    }
    let styr = styr.restart(&lab, killed).await?;
    link.client_ended().await?;
    let back = styr.view().await?;
    let notes: Vec<_> = back.of("note").iter().filter_map(|n| n["text"].as_str()).collect();
    ensure!(
        back.thread["state"] == "failed" && notes.len() == 1 && notes[0].contains("your answer"),
        "nothing tells that the answer may be lost: {}, {notes:?}",
        back.thread["state"]
    );
    assert_eq!(back.asks(), answered.asks(), "the choice was changed");

    if follow_up {
        assert!(notes[0].contains("SSH") && notes[0].contains("interrupted"));
        assert_eq!(back.messages().last(), Some(&("follow up", "uncertain")));
        styr.needs_a_yes(&back.uuid("follow up")?).await?;
    }
    let styr = styr.restart(&lab, killed).await?;
    let twice = styr.view().await?;
    assert_eq!((twice.told(), &twice.items), (back.told(), &back.items), "a second restart changed something");
    goes_on_without_the_answer(&lab, &styr, &request).await?;
    assert!(link.decisions().is_empty());
    Ok(())
}

#[tokio::test]
async fn an_answer_between_turns_lost_with_the_server_is_told_once_and_not_sent_again() -> Result<()> {
    tokio::try_join!(answer_lost_with_the_server(false, false), answer_lost_with_the_server(true, false))?;
    Ok(())
}

#[tokio::test]
async fn an_interrupted_follow_up_does_not_hide_the_unconfirmed_answer() -> Result<()> {
    answer_lost_with_the_server(true, true).await
}

/// Without an answer that may be lost, a connection that goes while the thread rests is no failure. `later` is a message the agent
/// has read after the answer, so it has the answer too.
async fn rests_after_a_cut(text: &str, later: bool, killed: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, text).await?;
    let link = lab.accept(1, usize::MAX).await?;
    let request = styr.until("the question", |v| v.thread["state"] == "needs_you").await?.asks()[0].0.clone();
    styr.until("the end of the turn or a question in it", |v| text == "lov" || v.of("turn").len() == 1).await?;
    styr.tell("v1/answer", json!({ "request": request, "choice": "allow" })).await?;
    let turns = if later { 2 } else { 1 };
    if later {
        styr.send("vidare").await?;
    }
    styr.until("the answer", |v| v.thread["state"] == "idle" && v.of("turn").len() == turns).await?;
    let ended = |link: &Link| link.wire.said.lock().unwrap().iter().filter(|v| v["state"] == "completed").count() == turns;
    until("the end of the last message", async || ended(&link).then_some(())).await?;
    // Heard after that, so nothing is still on its way.
    let thread = styr.view().await?.thread;
    let to = format!("{}/threads/{}", styr.base, thread["id"].as_str().context("no thread")?);
    styr.http.patch(to).bearer_auth(&styr.token).json(&json!({ "mode": "plan" })).send().await?.error_for_status()?;
    let before = styr.until("the mode", |v| v.thread["mode_now"] == "plan").await?;
    assert_eq!(link.decisions(), ["allow"]);
    link.cut()?;
    link.client_ended().await?;
    styr.waits_for_the_user(&lab).await?;
    let after = styr.view().await?;
    assert_eq!((after.told(), &after.items), (before.told(), &before.items), "a rest was told as a failure");
    let styr = styr.restart(&lab, killed).await?;
    let back = styr.view().await?;
    assert_eq!((back.told(), &back.items), (before.told(), &before.items));
    Ok(())
}

#[tokio::test]
async fn a_connection_lost_at_rest_is_no_failure_when_no_answer_is_in_doubt() -> Result<()> {
    tokio::try_join!(rests_after_a_cut("lov", false, false), rests_after_a_cut("kvar", true, true))?;
    Ok(())
}

// Approvals, tool results, stop and restart together over SSH.

const GATE: &str = "Styr cannot tell if it had read the last reply";

fn rows(v: &View) -> Vec<(String, String, String, bool)> {
    let s = |x: &Value| x.as_str().unwrap_or("").to_string();
    v.of("tool").iter().map(|t| (s(&t["input"]["command"]), s(&t["status"]), s(&t["output"]), t["outcome_unknown"] == true)).collect()
}

/// The approvals gate ends the engine over SSH: the follow-up is uncertain, a restart keeps it, and the next agent decides anew.
async fn gate_over_ssh(killed: bool, cancel: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    let again = if cancel { "cancel, ask SECOND" } else { "ask SECOND" };
    styr.begin(&lab, &format!("one id: tool FIRST, ask FIRST, until reuse, {again}, until never")).await?;
    let link = lab.accept(1, usize::MAX).await?;
    let asked = styr.until("the question", |v| v.thread["state"] == "needs_you").await?;
    let first = asked.asks()[0].0.clone();
    styr.tell("v1/answer", json!({ "request": first, "choice": "allow" })).await?;
    link.styr_wrote("the yes", |v| v["type"] == "control_response").await?;
    styr.send("nästa").await?;
    link.styr_wrote("the follow-up", |v| v["type"] == "user" && v["message"]["content"][0]["text"] == "nästa").await?;
    std::fs::write(lab.at("Åsa's project/reuse"), "")?;
    let ended = styr.until("the gate", |v| v.thread["state"] == "failed").await?;
    let error = ended.thread["error"].as_str().unwrap_or_default();
    ensure!(error.contains(if cancel { "reused a cancelled question ID" } else { GATE }), "{error}");
    link.client_ended().await?;
    assert_eq!(ended.asks(), [(first.clone(), "allowed")], "SECOND must not be offered");
    assert_eq!(ended.messages()[1], ("nästa", "uncertain"));
    assert_eq!((&ended.thread["unsent"], &ended.thread["wants"]), (&json!(1), &Value::Null));
    styr.waits_for_the_user(&lab).await?;
    let uuid = ended.uuid("nästa")?;
    styr.needs_a_yes(&uuid).await?;
    let styr = styr.restart(&lab, killed).await?;
    styr.waits_for_the_user(&lab).await?;
    assert_eq!(styr.view().await?.items, ended.items);
    styr.stale(&first).await?;
    styr.needs_a_yes(&uuid).await?;
    styr.tell("again", json!({ "uuid": uuid, "confirm_uncertain": true })).await?;
    let second = lab.accept(2, usize::MAX).await?;
    goes_on_in(&second, &asked.thread["session"])?;
    styr.idle().await?;
    styr.send("one id: ask THIRD, read").await?;
    let third = styr.until("the new question", |v| v.thread["state"] == "needs_you").await?.asks()[1].0.clone();
    styr.stale(&first).await?;
    styr.tell("v1/answer", json!({ "request": third, "choice": "deny" })).await?;
    let done = styr.idle().await?;
    assert_eq!(second.decisions(), ["deny"]);
    assert_eq!(done.asks(), [(first, "allowed"), (third, "denied")]);
    assert_eq!((&done.thread["unsent"], lab.links()), (&json!(0), 2));
    Ok(())
}

#[tokio::test]
async fn reused_request_over_ssh_leaves_the_follow_up_uncertain() -> Result<()> {
    tokio::try_join!(gate_over_ssh(false, false), gate_over_ssh(true, true))?;
    Ok(())
}

/// A replayed result comes while the question about the second use is open. Then the connection goes, before or after a yes.
async fn replay_while_asking(answer: bool, killed: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "one id: tool A, ok A, tool A, ask A, until replay, ok A, until never").await?;
    let link = lab.accept(1, usize::MAX).await?;
    let asked = styr.until("the question", |v| v.thread["state"] == "needs_you").await?;
    let request = asked.asks()[0].0.clone();
    assert_eq!(asked.of("ask")[0]["tool_id"], asked.of("tool")[1]["tool_id"]);
    if answer {
        styr.tell("v1/answer", json!({ "request": request, "choice": "allow" })).await?;
        link.styr_wrote("the yes", |v| v["type"] == "control_response").await?;
    }
    std::fs::write(lab.at("Åsa's project/replay"), "")?;
    let replayed = styr.until("the replay", |v| v.of("tool")[1]["outcome_unknown"] == true).await?;
    let first = ("A".to_string(), "ok".to_string(), "ok".to_string(), false);
    let r = rows(&replayed);
    assert_eq!((&r[0], r[1].2.as_str(), r[1].3), (&first, "", true));
    assert_eq!(replayed.asks(), [(request.clone(), if answer { "allowed" } else { "open" })], "a replay settles no question");
    link.cut()?;
    let lost = styr.lost(&lab).await?;
    assert_eq!(lost.asks(), [(request.clone(), if answer { "allowed" } else { "gone" })]);
    assert_eq!(rows(&lost), r);
    let styr = styr.restart(&lab, killed).await?;
    styr.waits_for_the_user(&lab).await?;
    assert_eq!(styr.view().await?.items, lost.items);
    styr.stale(&request).await?;
    // The next agent uses the same ID with the same words. It is a new process, so its result is its own.
    styr.send("one id: tool A, ok A").await?;
    let second = lab.accept(2, usize::MAX).await?;
    let done = styr.idle().await?;
    let all = rows(&done);
    assert_eq!((&all[..2], &all[2]), (&r[..], &first));
    assert!(second.decisions().is_empty());
    assert_eq!(lab.links(), 2);
    Ok(())
}

#[tokio::test]
async fn replayed_result_during_an_approval_survives_a_cut_and_a_restart() -> Result<()> {
    tokio::try_join!(replay_while_asking(false, true), replay_while_asking(true, false))?;
    Ok(())
}

/// Half an answer is in `ssh` when the user stops, or when `ssh` dies.
async fn half_over_ssh(stop: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "hold half").await?;
    let link = lab.accept(1, usize::MAX).await?;
    let asked = styr.until("the question", |v| v.thread["state"] == "needs_you").await?;
    let request = asked.asks()[0].0.clone();
    styr.send("nästa").await?;
    link.styr_wrote("the follow-up", |v| v["message"]["content"][0]["text"] == "nästa").await?;
    // The local ssh reads no more, so two megabytes of yes cannot fit.
    let group = format!("-{}", std::fs::read_to_string(link.dir.join("pid"))?);
    let signal = async |name: &str| Command::new("/bin/kill").args([name, "--", &group]).status().await;
    ensure!(signal("-STOP").await?.success());
    let yes = styr.tell("v1/answer", json!({ "request": request, "choice": "allow" }));
    let end = async {
        // No answer at all, so it can never come first and be taken. Styr looks for one on its way before it reads the choice.
        until("the yes on its way", async || {
            let e = styr.tell("v1/answer", json!({ "request": request, "choice": "none" })).await.err()?.to_string();
            e.contains("already on its way").then_some(())
        })
        .await?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        if stop {
            styr.tell("stop", json!({ "read": true })).await
        } else {
            ensure!(signal("-KILL").await?.success());
            Ok(())
        }
    };
    let (yes, end) = tokio::join!(yes, end);
    end?;
    assert!(yes.is_err(), "half an answer was told as given");
    link.client_ended().await?;
    let ended = styr.until("the end", |v| v.thread["state"] != "working" && v.thread["state"] != "needs_you").await?;
    assert_eq!(ended.asks(), [(request.clone(), if stop { "denied" } else { "gone" })]);
    assert_eq!((ended.messages(), &ended.thread["unsent"]), (vec![("hold half", "read"), ("nästa", "uncertain")], &json!(1)));
    styr.waits_for_the_user(&lab).await?;
    let uuid = ended.uuid("nästa")?;
    styr.needs_a_yes(&uuid).await?;
    let styr = styr.restart(&lab, false).await?;
    assert_eq!(styr.view().await?.items, ended.items);
    styr.stale(&request).await?;
    styr.needs_a_yes(&uuid).await?;
    assert!(link.decisions().is_empty());
    assert_eq!(lab.links(), 1);
    Ok(())
}

#[tokio::test]
async fn half_an_answer_over_ssh_repeats_nothing() -> Result<()> {
    tokio::try_join!(half_over_ssh(true), half_over_ssh(false))?;
    Ok(())
}

/// Stop goes out while a question is open and the line is silent. Then the line is cut, or the grace runs out.
async fn stop_an_approval_in_silence(cut: bool, read: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "lov").await?;
    let link = lab.accept(1, usize::MAX).await?;
    let request = styr.until("the question", |v| v.thread["state"] == "needs_you").await?.asks()[0].0.clone();
    styr.send("nästa").await?;
    styr.until("the queue", |v| v.messages() == [("lov", "read"), ("nästa", "queued")]).await?;
    link.wire.down.store(false, SeqCst);
    link.wire.up.store(false, SeqCst);
    styr.tell("stop", json!({ "read": read })).await?;
    link.styr_wrote("the stop", |v| v["request"]["subtype"] == "interrupt").await?;
    let late = styr.tell("v1/answer", json!({ "request": request, "choice": "allow" })).await;
    assert!(late.is_err(), "a yes was taken after the stop");
    if cut {
        link.cut()?;
    }
    link.client_ended().await?;
    let ended = styr.until("the end", |v| v.of("turn").len() == 1).await?;
    assert_eq!(ended.asks(), [(request.clone(), "denied")]);
    assert!(ended.of("note").is_empty(), "no answer was given");
    assert_eq!((ended.messages(), &ended.thread["unsent"]), (vec![("lov", "read"), ("nästa", "uncertain")], &json!(1)));
    styr.waits_for_the_user(&lab).await?;
    styr.needs_a_yes(&ended.uuid("nästa")?).await?;
    let styr = styr.restart(&lab, cut).await?;
    assert_eq!(styr.view().await?.items, ended.items);
    styr.stale(&request).await?;
    assert!(link.decisions().is_empty());
    assert!(link.wire.written.lock().unwrap().iter().all(|v| v["response"]["response"]["behavior"] != "allow"));
    assert_eq!(lab.links(), 1);
    Ok(())
}

#[tokio::test]
async fn stop_during_an_approval_in_silence_repeats_nothing() -> Result<()> {
    tokio::try_join!(
        stop_an_approval_in_silence(true, false),
        stop_an_approval_in_silence(true, true),
        stop_an_approval_in_silence(false, true),
    )?;
    Ok(())
}

/// Two background questions have outlived their turns. The first answer reaches only the local ssh.
/// Stop cuts the second answer in half. Without a first answer there is nothing to warn about.
async fn between_turns_over_ssh(first: Option<&str>) -> Result<()> {
    let lab = Lab::new()?;
    std::fs::write(lab.at("block-large-answer"), "")?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, if first.is_some() { "kvar" } else { "kvar large request only" }).await?;
    let link = lab.accept(1, usize::MAX).await?;
    styr.until("the first question", |v| v.asks().len() == 1 && v.of("turn").len() == 1).await?;
    if first.is_some() {
        styr.send("kvar large request").await?;
    }
    let count = 1 + usize::from(first.is_some());
    let ready = styr.until("between turns", |v| v.asks().len() == count && v.of("turn").len() == count).await?;
    assert_eq!(ready.thread["state"], "needs_you");
    let asks = ready.asks();
    link.wire.up.store(false, SeqCst);
    if let Some(choice) = first {
        styr.tell("v1/answer", json!({ "request": asks[0].0, "choice": choice })).await?;
        link.styr_wrote("the first answer", |v| v["type"] == "control_response").await?;
    }
    let request = &asks[count - 1].0;
    let yes = styr.tell("v1/answer", json!({ "request": request, "choice": "allow" }));
    let stop = async {
        until("the large answer on its way", async || {
            let e = styr.tell("v1/answer", json!({ "request": request, "choice": "none" })).await.err()?.to_string();
            e.contains("already on its way").then_some(())
        })
        .await?;
        styr.tell("stop", json!({})).await
    };
    let (yes, stop) = tokio::join!(yes, stop);
    stop?;
    assert!(yes.is_err(), "the incomplete answer was accepted");
    link.client_ended().await?;
    let stopped = styr.view().await?;
    assert_eq!(stopped.thread["state"], "idle");
    assert_eq!(stopped.of("turn").last().context("missing stop")?["result"], "stopped");
    if let Some(choice) = first {
        assert_eq!(stopped.asks()[0].1, if choice == "allow" { "allowed" } else { "denied" });
    }
    assert_eq!(stopped.asks()[count - 1].1, "denied");
    let styr = styr.restart(&lab, false).await?;
    assert_eq!(styr.view().await?.items, stopped.items);
    let styr = styr.restart(&lab, true).await?;
    assert_eq!(styr.view().await?.items, stopped.items);
    styr.waits_for_the_user(&lab).await?;
    for (id, _) in asks {
        styr.stale(&id).await?;
    }
    assert!(link.decisions().is_empty());
    assert_eq!(lab.links(), 1);
    let notes = stopped.of("note");
    assert_eq!(notes.len(), usize::from(first.is_some()), "warning after Stop for {first:?}");
    if first.is_some() {
        let text = notes[0]["text"].as_str().context("missing warning")?;
        assert!(text.contains("cannot tell") && text.contains("answer"), "{text}");
    }
    Ok(())
}

#[tokio::test]
async fn ssh_stop_between_turns_keeps_the_unread_yes_in_doubt() -> Result<()> {
    between_turns_over_ssh(Some("allow")).await
}

#[tokio::test]
async fn ssh_stop_between_turns_keeps_the_unread_no_in_doubt() -> Result<()> {
    between_turns_over_ssh(Some("deny")).await
}

#[tokio::test]
async fn ssh_stop_between_turns_does_not_warn_for_a_partial_answer_alone() -> Result<()> {
    between_turns_over_ssh(None).await
}

/// A later message was written but never read. Stop must account for the earlier decision even if ssh exits first.
async fn stop_after_ssh_answer(choice: &str, cut: bool) -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    let (link, answered, request) = answered_between_turns(&lab, &styr, choice).await?;
    styr.send("nästa").await?;
    link.styr_wrote("the follow-up", |v| v["message"]["content"][0]["text"] == "nästa").await?;
    styr.tell("stop", json!({})).await?;
    link.styr_wrote("the stop", |v| v["request"]["subtype"] == "interrupt").await?;
    if cut {
        link.cut()?;
    }
    link.client_ended().await?;
    let stopped = styr.until("the stop", |v| v.of("turn").len() == 2).await?;
    assert_eq!(stopped.of("turn")[1]["result"], "stopped");
    assert_eq!(stopped.asks(), answered.asks());
    assert_eq!(stopped.messages(), [("kvar", "read"), ("nästa", "uncertain")]);
    let notes = stopped.of("note");
    assert_eq!(notes.len(), 1);
    let text = notes[0]["text"].as_str().context("missing warning")?;
    assert!(text.contains("SSH") && text.contains("cannot tell") && text.contains("will not send it again"), "{text}");
    let styr = styr.restart(&lab, false).await?;
    assert_eq!(styr.view().await?.items, stopped.items);
    let styr = styr.restart(&lab, true).await?;
    assert_eq!(styr.view().await?.items, stopped.items);
    styr.needs_a_yes(&stopped.uuid("nästa")?).await?;
    goes_on_without_the_answer(&lab, &styr, &request).await?;
    assert!(link.decisions().is_empty());
    Ok(())
}

#[tokio::test]
async fn ssh_stop_during_a_follow_up_warns_once_about_the_earlier_answer() -> Result<()> {
    tokio::try_join!(stop_after_ssh_answer("allow", false), stop_after_ssh_answer("deny", true))?;
    Ok(())
}

/// The connection works, but the agent over there never ends, so the local `ssh` does not either.
#[tokio::test]
async fn an_agent_that_never_ends_over_there_holds_the_thread_only_until_the_user_says_so() -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "one").await?;
    let first = lab.accept(1, usize::MAX).await?;
    let session = styr.idle().await?.thread["session"].clone();
    lab.linger()?;
    // Said before anyone has asked, it is about another agent than this one.
    let why = styr.tell("terminal", json!({ "closed": true })).await.err().context("two could write at once")?.to_string();
    ensure!(why.contains("400") && why.contains("ended"), "{why}");
    let why = styr.tell("terminal", json!({})).await.err().context("two could write at once")?.to_string();
    ensure!(why.contains("other computer") && why.contains(r#""unchecked":"agent""#), "{why}");
    styr.tell("terminal", json!({ "closed": true })).await?;
    first.client_ended().await?;

    // Back again. The agent of this turn is let go of as the turn ends, and stays too.
    styr.send("two").await?;
    let second = lab.accept(2, usize::MAX).await?;
    goes_on_in(&second, &session)?;
    styr.until("the second answer", |v| v.of("turn").len() == 2).await?;
    let message = json!({ "uuid": uuid::Uuid::new_v4().to_string(), "text": "three" });
    let why = styr.tell("send", message.clone()).await.err().context("two could write at once")?.to_string();
    ensure!(why.contains(r#""unchecked":"agent""#), "{why}");
    ensure!(styr.view().await?.messages().len() == 2 && lab.links() == 2, "nothing was taken or started");
    let mut sure = message;
    sure["closed"] = json!(true);
    styr.tell("send", sure).await?;
    second.client_ended().await?;
    let third = lab.accept(3, usize::MAX).await?;
    goes_on_in(&third, &session)?;
    styr.until("the third answer", |v| v.of("turn").len() == 3).await?;
    assert_eq!(third.messages(), ["three"]);
    Ok(())
}

/// Nobody has been told of the agent before the message, so a word about it can only come after that.
#[tokio::test]
async fn a_message_waits_for_the_agent_whose_background_work_was_stopped() -> Result<()> {
    let lab = Lab::new()?;
    let styr = Styr::start(&lab).await?;
    styr.begin(&lab, "bakgrund").await?;
    let first = lab.accept(1, usize::MAX).await?;
    let session = styr.idle().await?.thread["session"].clone();
    lab.linger()?;
    styr.tell("background/stop", json!({})).await?;
    // Longer than an agent gets to end.
    tokio::time::sleep(Duration::from_secs(11)).await;
    let mut message = json!({ "uuid": uuid::Uuid::new_v4().to_string(), "text": "two", "closed": true });
    let why = styr.tell("send", message.clone()).await.err().context("two could write at once")?.to_string();
    ensure!(why.contains(r#""unchecked":"agent""#) && lab.links() == 1, "{why}");
    message["closed"] = json!(false);
    ensure!(styr.tell("send", message.clone()).await.is_err() && lab.links() == 1, "two could write at once");
    message["closed"] = json!(true);
    styr.tell("send", message).await?;
    first.client_ended().await?;
    let second = lab.accept(2, usize::MAX).await?;
    goes_on_in(&second, &session)?;
    styr.until("the second answer", |v| v.of("turn").len() == 2).await?;
    Ok(())
}

/// The end of the local `ssh` says nothing about the agent over there when it was killed or the connection broke.
#[tokio::test]
async fn the_command_is_not_given_unasked_after_a_forced_stop_or_a_lost_connection() -> Result<()> {
    for forced in [true, false] {
        let lab = Lab::new()?;
        let styr = Styr::start(&lab).await?;
        styr.begin(&lab, "one").await?;
        let link = lab.accept(1, usize::MAX).await?;
        styr.idle().await?;
        if forced {
            styr.send("döv").await?;
            styr.until("the turn", |v| v.thread["state"] == "working").await?;
            styr.tell("stop", json!({})).await?;
            styr.until("the forced stop", |v| v.thread["state"] != "working").await?;
        } else {
            link.cut()?;
            link.client_ended().await?;
            styr.rests().await?;
        }
        for closed in [true, false] {
            let why = styr.tell("terminal", json!({ "closed": closed })).await.err().context("the agent may still run")?.to_string();
            ensure!(why.contains(r#""unchecked":"agent""#), "{why}");
            if closed {
                ensure!(why.contains("connection to the other computer failed"), "{why}");
            }
        }
        styr.tell("terminal", json!({ "closed": true })).await?;
        styr.tell("terminal", json!({})).await?;
    }
    Ok(())
}
