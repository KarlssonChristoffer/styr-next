//! The whole server with the real Claude Code, in scratch folders. Run it after each update of Claude Code, and after each change
//! to how Styr speaks with it. See "Trying the real Claude Code" in docs/ARCHITECTURE.md.
//!
//! As it is, a stand-in on this computer plays the model. It needs no account, costs nothing and never reads the user's own
//! settings. With `STYR_TRIAL=signed-in` the user's own Claude Code and account do the same, which uses quota.
mod api;
#[path = "../common/mod.rs"]
mod common;
use anyhow::{Context, Result, bail, ensure};
use api::{ASKED, Api};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const WHY: &str = "needs Claude Code on this computer";
/// Runs until the test makes a file named `go`, or for a minute. It leaves a mark each time around.
const UNTIL_GO: &str = "for i in $(seq 300); do echo x >> ticks; [ -e go ] && break; sleep 0.2; done";

/// What Claude Code is known to say.
const KNOWN: &[&str] = &[
    "started",
    "assistant",
    "command_lifecycle",
    "control_cancel_request",
    "control_request/can_use_tool",
    "control_response",
    "result",
    "stream_event/content_block_delta/input_json_delta",
    "stream_event/content_block_delta/signature_delta",
    "stream_event/content_block_delta/text_delta",
    "stream_event/content_block_delta/thinking_delta",
    "stream_event/content_block_start/text",
    "stream_event/content_block_start/thinking",
    "stream_event/content_block_start/tool_use",
    "stream_event/content_block_stop",
    "stream_event/message_delta",
    "stream_event/message_start",
    "stream_event/message_stop",
    "system/api_retry",
    // Only the helper's own rows say what it does.
    "system/background_tasks_changed",
    "system/compact_boundary",
    "system/init",
    "system/informational",
    "system/model_fallback",
    "system/status",
    "system/task_notification",
    "system/task_progress",
    "system/task_started",
    "system/task_updated",
    "user",
];

fn signed_in() -> bool {
    std::env::var("STYR_TRIAL").as_deref() == Ok("signed-in")
}

struct Trial {
    dir: tempfile::TempDir,
    api: Option<(Api, u16)>,
    real: PathBuf,
    styrd: Option<tokio::process::Child>,
    http: reqwest::Client,
    port: u16,
    token: String,
    key: Option<&'static str>,
}

impl Trial {
    async fn new() -> Result<Self> {
        Self::with(Some("not-a-key")).await
    }

    /// Without a key, the stand-in's Claude Code is not signed in.
    async fn with(key: Option<&'static str>) -> Result<Self> {
        ensure!(std::env::var_os("STYR_CLAUDE").is_none(), "remove STYR_CLAUDE first");
        let real = styrd::claude::find().context(WHY)?;
        let mut dir = tempfile::tempdir()?;
        if std::env::var_os("STYR_TRIAL_KEEP").is_some() {
            dir.disable_cleanup(true);
            println!("Kept in {}", dir.path().display());
        }
        for folder in ["project", "tapes", "user"] {
            std::fs::create_dir(dir.path().join(folder))?;
        }
        let api = if signed_in() { None } else { Some(Api::start().await?) };
        let http = reqwest::Client::builder().no_proxy().build()?;
        let mut trial = Self { dir, api, real, styrd: None, http, port: 0, token: String::new(), key };
        git(&trial.project(), &["init", "-q", "-b", "main"])?;
        trial.start().await?;
        trial.post("/api/trust", json!({ "cwd": trial.project() })).await?;
        Ok(trial)
    }

    fn project(&self) -> PathBuf {
        // As the server and Claude Code see it, also where the folder for scratch files is a link.
        let project = self.dir.path().join("project");
        if cfg!(windows) { project } else { project.canonicalize().unwrap_or(project) }
    }

    fn has(&self, file: &str) -> bool {
        self.project().join(file).exists()
    }

    fn api(&self) -> Option<&Api> {
        self.api.as_ref().map(|(api, _)| api)
    }

    async fn start(&mut self) -> Result<()> {
        let home = self.dir.path().join("home");
        std::fs::remove_file(home.join("port")).ok();
        let mut cmd = common::styrd();
        cmd.env("STYR_HOME", &home).env("STYR_PORT", "0").env_remove("STYR_DEV_ORIGIN");
        cmd.env("STYR_CLAUDE", env!("CARGO_BIN_EXE_claude_tap")).env("STYR_TAP_REAL", &self.real);
        cmd.env("STYR_TAP_TO", self.dir.path().join("tapes"));
        if let Some((_, port)) = &self.api {
            // Nothing of the user's own: no settings, no account, and no way out to one.
            let own = |name: &str| ["CLAUDE", "ANTHROPIC", "AWS_", "GOOGLE_", "GCLOUD_"].iter().any(|start| name.starts_with(start));
            for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(own)) {
                cmd.env_remove(name);
            }
            let user = self.dir.path().join("user");
            cmd.env("HOME", &user).env("USERPROFILE", &user).env("CLAUDE_CONFIG_DIR", user.join(".claude"));
            cmd.env("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}"));
            self.key.map(|key| cmd.env("ANTHROPIC_API_KEY", key));
            cmd.env("NO_PROXY", "127.0.0.1").env("no_proxy", "127.0.0.1");
            cmd.env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1").env("DISABLE_AUTOUPDATER", "1");
        }
        self.styrd = Some(cmd.spawn()?);
        let since = Instant::now();
        self.port = loop {
            if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok()) {
                break port;
            }
            ensure!(since.elapsed() < Duration::from_secs(30), "the server did not start");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        self.token = std::fs::read_to_string(home.join("token"))?;
        Ok(())
    }

    /// Ends the server, in order or at once, and starts it again.
    async fn restart(&mut self, kill: bool) -> Result<()> {
        if !kill {
            self.post("/api/quit", json!({})).await?;
        }
        let mut styrd = self.styrd.take().context("no server")?;
        if kill {
            styrd.kill().await?;
        }
        tokio::time::timeout(Duration::from_secs(30), styrd.wait()).await.context("the server did not close")??;
        self.start().await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        let answer = self.http.post(to).bearer_auth(&self.token).json(&body).send().await?;
        let (status, said) = (answer.status(), answer.text().await?);
        ensure!(status.is_success(), "{path}: {status} {said}");
        Ok(serde_json::from_str(&said)?)
    }

    async fn change(&self, thread: &str, to: Value) -> Result<()> {
        let at = format!("http://127.0.0.1:{}/api/threads/{thread}", self.port);
        self.http.patch(at).bearer_auth(&self.token).json(&to).send().await?.error_for_status()?;
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        Ok(self.http.get(to).bearer_auth(&self.token).send().await?.error_for_status()?.json().await?)
    }

    /// A new thread that is asked to do these steps.
    async fn open(&self, mode: &str, steps: &[&str]) -> Result<Talk<'_>> {
        self.open_in(mode, false, steps).await
    }

    async fn open_in(&self, mode: &str, copy: bool, steps: &[&str]) -> Result<Talk<'_>> {
        let uuid = uuid::Uuid::new_v4().to_string();
        let model = std::env::var("STYR_TRIAL_MODEL").unwrap_or("sonnet".into());
        let new = json!({ "cwd": self.project(), "copy": copy, "mode": mode, "model": model, "uuid": uuid, "text": asked(steps) });
        let made = self.post("/api/threads", new).await?;
        Ok(self.talk(made["id"].as_str().context("id")?))
    }

    fn talk(&self, id: &str) -> Talk<'_> {
        Talk { trial: self, id: id.into() }
    }

    /// Everything the agents have said so far, with what each was started with.
    fn tapes(&self) -> Result<Vec<Value>> {
        let mut said = vec![];
        for tape in std::fs::read_dir(self.dir.path().join("tapes"))? {
            let tape = std::fs::read(tape?.path())?;
            said.extend(tape.split(|b| *b == b'\n').filter_map(|line| serde_json::from_slice(line).ok()));
        }
        Ok(said)
    }

    /// Every kind of message has to be one that somebody has looked at. A new one can hide something the user needs to see.
    fn nothing_new(&self) -> Result<()> {
        let kind = |m: &Value| {
            let part = |key: &str| m[key].as_str().map(|t| format!("/{t}")).unwrap_or_default();
            let inner = match m["type"].as_str().unwrap_or("") {
                "stream_event" => {
                    let e = &m["event"];
                    [&e["type"], &e["content_block"]["type"], &e["delta"]["type"]]
                        .iter()
                        .filter_map(|t| t.as_str())
                        .map(|t| format!("/{t}"))
                        .collect()
                }
                "control_request" => format!("/{}", m["request"]["subtype"].as_str().unwrap_or("")),
                "system" => part("subtype"),
                _ => String::new(),
            };
            format!("{}{inner}", m["type"].as_str().unwrap_or("?"))
        };
        let tapes = self.tapes()?;
        let seen: BTreeSet<String> = tapes.iter().map(kind).collect();
        let new: Vec<&String> = seen.iter().filter(|k| !KNOWN.contains(&k.as_str())).collect();
        ensure!(new.is_empty(), "Claude Code says something new. Decide what Styr does with it, then add it to KNOWN: {new:?}");
        Ok(())
    }
}

fn git(folder: &Path, args: &[&str]) -> Result<()> {
    ensure!(std::process::Command::new("git").args(args).current_dir(folder).status()?.success(), "git {args:?}");
    Ok(())
}

fn asked(steps: &[&str]) -> String {
    let steps: String = steps.iter().map(|step| format!("\n- {step}")).collect();
    format!("{ASKED}{steps}")
}

struct Talk<'a> {
    trial: &'a Trial,
    id: String,
}

impl Talk<'_> {
    async fn thread(&self) -> Result<Value> {
        let state = self.trial.get("/api/state").await?;
        let mut all = state["threads"].as_array().context("threads")?.iter();
        all.find(|t| t["id"] == *self.id).cloned().context("the thread is gone")
    }

    async fn items(&self) -> Result<Vec<Value>> {
        let read = self.trial.get(&format!("/api/threads/{}", self.id)).await?;
        Ok(read["items"].as_array().context("items")?.clone())
    }

    async fn all(&self, kind: &str) -> Result<Vec<Value>> {
        Ok(self.items().await?.into_iter().filter(|i| i["kind"] == kind).collect())
    }

    async fn send(&self, steps: &[&str]) -> Result<String> {
        let uuid = uuid::Uuid::new_v4().to_string();
        self.act("send", json!({ "uuid": uuid, "text": asked(steps) })).await?;
        Ok(uuid)
    }

    async fn act(&self, what: &str, body: Value) -> Result<Value> {
        self.trial.post(&format!("/api/threads/{}/{what}", self.id), body).await
    }

    /// Waits until this holds. It tells the kinds of rows when it never does, not what they say.
    async fn until(&self, what: &str, holds: impl AsyncFn() -> Result<bool>) -> Result<()> {
        let since = Instant::now();
        let long = Duration::from_secs(if signed_in() { 180 } else { 25 });
        while !holds().await? {
            if since.elapsed() > long {
                let (thread, items) = (self.thread().await?, self.items().await?);
                let rows: Vec<String> = items.iter().map(|i| format!("{} {}{}", i["kind"], i["status"], i["result"])).collect();
                bail!("waited in vain for {what}. The thread is {} ({}), with {rows:#?}", thread["state"], thread["error"]);
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        Ok(())
    }

    /// Waits for this many turns to have ended, and tells how the last did.
    async fn turns(&self, n: usize) -> Result<String> {
        let what = format!("turn {n} to end");
        self.until(&what, async || {
            ensure!(
                self.thread().await?["state"] != "needs_you",
                "the agent asked for something unexpected: {}",
                self.thread().await?["wants"]
            );
            Ok(self.all("turn").await?.len() >= n)
        })
        .await?;
        let turns = self.all("turn").await?;
        ensure!(turns.len() == n, "{} turns instead of {n}", turns.len());
        Ok(turns[n - 1]["result"].as_str().unwrap_or("").into())
    }

    /// Waits for a question, a plan or a permission to be open, and gives it.
    async fn ask(&self, what: &str) -> Result<Value> {
        self.until(&format!("a {what}"), async || Ok(self.all("ask").await?.iter().any(|a| a["status"] == "open"))).await?;
        let ask = self.all("ask").await?.into_iter().find(|a| a["status"] == "open").context("it closed")?;
        ensure!(ask["what"] == what, "a {} came instead of a {what}", ask["what"]);
        ensure!(self.thread().await?["state"] == "needs_you");
        Ok(ask)
    }

    async fn answer(&self, ask: &Value, choice: &str, more: Value) -> Result<()> {
        let mut body = json!({ "request": ask["request"], "choice": choice });
        body.as_object_mut().context("object")?.extend(more.as_object().cloned().unwrap_or_default());
        self.act("v1/answer", body).await?;
        Ok(())
    }

    async fn allow(&self) -> Result<()> {
        let ask = self.ask("permission").await?;
        self.answer(&ask, "allow", json!({})).await
    }

    async fn status(&self, uuid: &str) -> Result<Option<String>> {
        let users = self.all("user").await?;
        Ok(users.iter().find(|u| u["uuid"] == uuid).and_then(|u| u["status"].as_str()).map(String::from))
    }

    /// How many replies have this word in them.
    async fn replies(&self, word: &str) -> Result<usize> {
        Ok(self.all("text").await?.iter().filter(|t| t["text"].as_str().is_some_and(|t| t.contains(word))).count())
    }

    /// The command that runs until `go` has begun.
    async fn begun(&self) -> Result<()> {
        self.until("the command to run", async || Ok(self.trial.has("ticks"))).await
    }

    /// The command that ran until `go` was ended, and not only left behind.
    async fn ended(&self) -> Result<()> {
        let ticks = || std::fs::metadata(self.trial.project().join("ticks")).map_or(0, |m| m.len());
        tokio::time::sleep(Duration::from_millis(500)).await;
        let then = ticks();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        ensure!(ticks() == then, "the command still runs after the stop");
        Ok(())
    }
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_command_runs_after_a_yes_and_not_after_a_no() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &["Bash: touch one.txt", "Bash: touch two.txt", "Reply: FINISHED"]).await?;
    let first = talk.ask("permission").await?;
    ensure!(first["input"]["command"] == "touch one.txt" && !trial.has("one.txt"), "it ran before the yes");
    talk.answer(&first, "allow", json!({})).await?;
    talk.until("the second question", async || Ok(talk.all("ask").await?.len() == 2)).await?;
    ensure!(trial.has("one.txt"));
    let second = talk.ask("permission").await?;
    talk.answer(&second, "deny", json!({ "message": "Not that file, thanks" })).await?;
    ensure!(talk.turns(1).await? == "done");
    ensure!(!trial.has("two.txt"), "a refused command ran");
    let tools = talk.all("tool").await?;
    ensure!(tools.len() == 2 && tools[0]["status"] == "ok" && tools[1]["status"] == "failed", "{tools:#?}");
    ensure!(tools[1]["output"].as_str().is_some_and(|o| o.contains("Not that file, thanks")), "the reason was lost");
    // The decision belongs to the row of its tool.
    ensure!(talk.all("ask").await?.iter().zip(&tools).all(|(ask, tool)| ask["tool_id"] == tool["tool_id"]));
    ensure!(talk.replies("FINISHED").await? == 1 && talk.thread().await?["state"] == "idle");
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn allow_in_this_thread_covers_the_command_until_the_agent_ends() -> Result<()> {
    let mut trial = Trial::new().await?;
    let same = ["Bash: touch one.txt", "Reply: FINISHED"];
    let talk = trial.open("default", &same).await?;
    let ask = talk.ask("permission").await?;
    println!("Claude Code suggests: {}", ask["rules"]);
    talk.answer(&ask, "allow_thread", json!({})).await?;
    ensure!(talk.turns(1).await? == "done");
    talk.send(&same).await?;
    ensure!(talk.turns(2).await? == "done" && talk.all("ask").await?.len() == 1, "the same command asked again");
    // Claude Code also suggests to stop asking about file edits, which is more than the user said yes to.
    ensure!(talk.thread().await?["mode_now"] == "default", "a yes to one command changed the mode");
    let write = format!("Write: {} | hello", trial.project().join("notes.txt").display());
    talk.send(&[&write, "Reply: FINISHED"]).await?;
    let edit = talk.ask("permission").await?;
    ensure!(!edit["rules"].to_string().contains("setMode"), "it offers to change the mode");
    talk.answer(&edit, "allow", json!({})).await?;
    ensure!(talk.turns(3).await? == "done" && talk.thread().await?["mode_now"] == "default");
    // Something else still asks.
    talk.send(&["Bash: git config trial.other yes", "Reply: FINISHED"]).await?;
    let other = talk.ask("permission").await?;
    talk.answer(&other, "deny", json!({})).await?;
    ensure!(talk.turns(4).await? == "done");
    ensure!(!trial.has(".claude/settings.local.json"), "it was written to the project's settings");
    let id = talk.id.clone();
    trial.restart(false).await?;
    let talk = trial.talk(&id);
    talk.send(&same).await?;
    talk.allow().await?;
    ensure!(talk.turns(5).await? == "done");
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_second_stop_works_as_the_first() -> Result<()> {
    let trial = Trial::new().await?;
    let slow = [&format!("Bash: {UNTIL_GO}"), "Reply: FINISHED"];
    let talk = trial.open("default", &slow).await?;
    for turn in [1, 2] {
        talk.allow().await?;
        talk.begun().await?;
        let since = Instant::now();
        talk.act("stop", json!({})).await?;
        ensure!(talk.turns(turn).await? == "stopped");
        println!("stop {turn} took {} ms", since.elapsed().as_millis());
        ensure!(talk.all("tool").await?[turn - 1]["status"] == "stopped", "{:#?}", talk.all("tool").await?);
        talk.ended().await?;
        std::fs::remove_file(trial.project().join("ticks"))?;
        if turn == 1 {
            talk.send(&slow).await?;
        }
    }
    talk.send(&["Reply: STILL HERE"]).await?;
    ensure!(talk.turns(3).await? == "done" && talk.replies("STILL HERE").await? == 1 && talk.replies("FINISHED").await? == 0);
    ensure!(trial.tapes()?.iter().filter(|m| m["type"] == "started").count() == 1, "a stop needed a new agent");
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_stop_ends_a_reply_and_an_open_question() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &["Count: 1000", "Reply: FINISHED"]).await?;
    talk.until("some of the reply", async || Ok(talk.replies("3").await? == 1)).await?;
    talk.act("stop", json!({})).await?;
    ensure!(talk.turns(1).await? == "stopped");
    ensure!(talk.all("text").await?.iter().all(|t| t["done"] == true && !t["text"].as_str().unwrap_or("").contains("1000")));
    talk.send(&["Bash: touch one.txt", "Reply: FINISHED"]).await?;
    talk.ask("permission").await?;
    talk.act("stop", json!({})).await?;
    talk.until("the second stop", async || Ok(talk.all("turn").await?.len() == 2)).await?;
    ensure!(talk.turns(2).await? == "stopped" && talk.all("ask").await?[0]["status"] == "denied", "{:#?}", talk.all("ask").await?);
    tokio::time::sleep(Duration::from_millis(500)).await;
    ensure!(!trial.has("one.txt"), "a stopped question ran its command");
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn interrupt_and_send_reads_the_waiting_message_once() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &[&format!("Bash: {UNTIL_GO}"), "Reply: FINISHED"]).await?;
    talk.allow().await?;
    talk.begun().await?;
    let next = talk.send(&["Reply: SECOND"]).await?;
    talk.until("the message to wait", async || Ok(talk.status(&next).await?.as_deref() == Some("queued"))).await?;
    talk.act("stop", json!({ "read": true, "decisions": [] })).await?;
    ensure!(talk.turns(2).await? == "done");
    ensure!(talk.all("turn").await?[0]["result"] == "interrupted");
    ensure!(talk.status(&next).await?.as_deref() == Some("read") && talk.all("user").await?.len() == 2);
    ensure!(talk.replies("SECOND").await? == 1 && talk.replies("FINISHED").await? == 0);
    talk.ended().await?;
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_waiting_message_is_read_between_steps_or_taken_back() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &[&format!("Bash: {UNTIL_GO}"), "Reply: FIRST"]).await?;
    talk.allow().await?;
    talk.begun().await?;
    let (kept, back) = (talk.send(&["Reply: SECOND"]).await?, talk.send(&["Reply: REGRETTED"]).await?);
    talk.until("both to wait", async || Ok(talk.status(&back).await?.as_deref() == Some("queued"))).await?;
    talk.act("withdraw", json!({ "uuid": back })).await?;
    ensure!(talk.status(&back).await?.is_none() && talk.status(&kept).await?.as_deref() == Some("queued"));
    std::fs::write(trial.project().join("go"), "")?;
    talk.until("the message to be read and answered", async || {
        Ok(talk.replies("SECOND").await? == 1 && talk.thread().await?["state"] == "idle")
    })
    .await?;
    ensure!(talk.status(&kept).await?.as_deref() == Some("read") && talk.replies("FIRST").await? == 1);
    ensure!(talk.replies("REGRETTED").await? == 0);
    if let Some(api) = trial.api() {
        ensure!(api.times_heard("REGRETTED") == 0, "a withdrawn message reached the model");
    }
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_thread_goes_on_after_the_server_closed_or_was_killed() -> Result<()> {
    let mut trial = Trial::new().await?;
    let talk = trial.open("default", &["Reply: FIKONBRO"]).await?;
    ensure!(talk.turns(1).await? == "done");
    let (id, session) = (talk.id.clone(), talk.thread().await?["session"].clone());
    ensure!(session.is_string());
    trial.restart(false).await?;
    let talk = trial.talk(&id);
    talk.send(&["Bash: touch one.txt", "Reply: AGAIN"]).await?;
    talk.ask("permission").await?;
    trial.restart(true).await?;
    let talk = trial.talk(&id);
    ensure!(talk.thread().await?["state"] == "failed" && talk.all("ask").await?[0]["status"] == "gone");
    ensure!(!trial.has("one.txt"), "a question nobody answered ran its command");
    talk.send(&["Reply: LAST"]).await?;
    talk.until("a reply after the crash", async || Ok(talk.replies("LAST").await? == 1 && talk.thread().await?["state"] == "idle")).await?;
    ensure!(talk.thread().await?["session"] == session, "it began another conversation");
    ensure!(talk.replies("FIKONBRO").await? == 1, "the history was told twice");
    if let Some(api) = trial.api() {
        let last = api.heard.lock().unwrap().last().context("no request")?["messages"].to_string();
        ensure!(last.matches("FIKONBRO").count() == 2, "the model did not get the talk from before");
    }
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_question_gets_the_chosen_answer() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &["AskUserQuestion: Which colour? | Red | Green", "Reply: FINISHED"]).await?;
    let ask = talk.ask("question").await?;
    let question = ask["input"]["questions"][0]["question"].as_str().context("question")?;
    talk.answer(&ask, "allow", json!({ "answers": { question: "Green" } })).await?;
    ensure!(talk.turns(1).await? == "done" && talk.all("ask").await?[0]["status"] == "answered");
    let told = trial.tapes()?.iter().filter(|m| m["type"] == "user").any(|m| m["message"].to_string().contains("=\\\"Green\\\""));
    ensure!(told, "Claude Code did not take the answer");
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_plan_is_shown_rejected_and_then_run() -> Result<()> {
    let trial = Trial::new().await?;
    let plan = ["Plan: Make the file one.txt with touch.", "Reply: PLANNED"];
    let talk = trial.open("plan", &plan).await?;
    let first = talk.ask("plan").await?;
    ensure!(first["input"]["plan"].as_str().is_some_and(|p| p.contains("one.txt")), "the plan is not in the question: {}", first["input"]);
    talk.answer(&first, "deny", json!({ "message": "Think again" })).await?;
    ensure!(talk.turns(1).await? == "done" && talk.thread().await?["mode_now"] == "plan");
    talk.send(&["Plan: Make the file one.txt with touch.", "Bash: touch one.txt", "Reply: PLANNED"]).await?;
    let second = talk.ask("plan").await?;
    talk.answer(&second, "allow", json!({})).await?;
    talk.until("the end or a question", async || Ok(talk.thread().await?["state"] != "working")).await?;
    println!("After the plan the mode is {}, state {}", talk.thread().await?["mode_now"], talk.thread().await?["state"]);
    talk.allow().await?;
    ensure!(talk.turns(2).await? == "done" && trial.has("one.txt"));
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn mode_and_model_change_in_a_running_thread() -> Result<()> {
    let trial = Trial::new().await?;
    let file = trial.project().join("notes.txt");
    let write = format!("Write: {} | hello", file.display());
    let talk = trial.open("default", &[&write, "Reply: FINISHED"]).await?;
    let ask = talk.ask("permission").await?;
    talk.answer(&ask, "deny", json!({})).await?;
    ensure!(talk.turns(1).await? == "done" && !file.exists());
    trial.change(&talk.id, json!({ "mode": "acceptEdits", "model": "haiku" })).await?;
    talk.send(&[&write, "Reply: FINISHED"]).await?;
    ensure!(talk.turns(2).await? == "done" && file.exists(), "the mode did not change");
    let thread = talk.thread().await?;
    ensure!(thread["mode_now"] == "acceptEdits" && thread["model_now"].as_str().is_some_and(|m| m.contains("haiku")), "{thread}");
    ensure!(talk.all("note").await?.is_empty(), "Claude Code rejected a change");
    trial.nothing_new()
}

/// `--bare` is to become the default for `-p`. Then the user's rules, hooks and sign-in go, and so do questions and plans.
#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn it_starts_with_the_users_rules_and_every_tool_styr_shows() -> Result<()> {
    let trial = Trial::new().await?;
    std::fs::write(trial.project().join("CLAUDE.md"), "The trial's own rule: QUINCE\n")?;
    let talk = trial.open("default", &["Reply: FINISHED"]).await?;
    ensure!(talk.turns(1).await? == "done");
    let tapes = trial.tapes()?;
    let init = tapes.iter().find(|m| m["subtype"] == "init").context("no init")?;
    println!("Claude Code {}", init["claude_code_version"]);
    ensure!(!tapes.iter().any(|m| m["type"] == "started" && m["args"].to_string().contains("\"-p\"")), "started with -p");
    let has = |tool: &str| init["tools"].as_array().is_some_and(|t| t.iter().any(|t| t == tool));
    for tool in ["AskUserQuestion", "ExitPlanMode", "Bash", "Edit", "Write"] {
        ensure!(has(tool), "Claude Code started without {tool}. Has --bare become the default?");
    }
    if let Some(api) = trial.api() {
        ensure!(api.times_heard("QUINCE") > 0, "CLAUDE.md was not read. Has --bare become the default?");
    }
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn trouble_with_the_service_is_told_and_passes() -> Result<()> {
    // Only the stand-in can refuse on demand.
    if signed_in() {
        return Ok(());
    }
    let trial = Trial::new().await?;
    let api = trial.api().context("no stand-in")?;
    api.refuse.store(400, Ordering::SeqCst);
    let talk = trial.open("default", &["Reply: FINISHED"]).await?;
    ensure!(talk.turns(1).await? == "failed");
    ensure!(
        talk.thread().await?["error"].as_str().is_some_and(|e| e.contains("refused by the trial")),
        "{}",
        talk.thread().await?["error"]
    );
    // It tried other models first, and the user has to know which one answers.
    let notes = talk.all("note").await?;
    ensure!(notes.iter().any(|n| n["text"].as_str().is_some_and(|t| t.contains("Switched to"))), "another model was not told: {notes:?}");
    // Claude Code tries again for minutes when the sign-in is refused.
    api.refuse.store(401, Ordering::SeqCst);
    talk.send(&["Reply: FINISHED"]).await?;
    talk.until("a new attempt", async || Ok(talk.thread().await?["activity"]["phase"] == "retrying")).await?;
    ensure!(talk.thread().await?["activity"]["tool"]["status"] == 401);
    talk.act("stop", json!({})).await?;
    ensure!(talk.turns(2).await? == "stopped");
    api.refuse.store(0, Ordering::SeqCst);
    talk.send(&["Reply: BACK"]).await?;
    ensure!(talk.turns(3).await? == "done" && talk.replies("BACK").await? == 1);
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn one_who_is_not_signed_in_is_told_so() -> Result<()> {
    if signed_in() {
        return Ok(());
    }
    let trial = Trial::with(None).await?;
    let talk = trial.open("default", &["Reply: FINISHED"]).await?;
    ensure!(talk.turns(1).await? == "failed");
    ensure!(talk.thread().await?["error"].as_str().is_some_and(|e| e.contains("/login")), "{}", talk.thread().await?["error"]);
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_copy_of_the_folder_is_made_and_kept() -> Result<()> {
    let mut trial = Trial::new().await?;
    let start = ["-c", "user.name=Trial", "-c", "user.email=trial@example.invalid", "commit", "-q", "--allow-empty", "-m", "Start"];
    git(&trial.project(), &start)?;
    let talk = trial.open_in("default", true, &["Bash: touch one.txt", "Reply: FINISHED"]).await?;
    talk.allow().await?;
    ensure!(talk.turns(1).await? == "done");
    let (id, copy) = (talk.id.clone(), talk.thread().await?["cwd"].as_str().context("cwd")?.to_string());
    ensure!(Path::new(&copy).canonicalize()?.starts_with(trial.project().canonicalize()?.join(".claude").join("worktrees")), "{copy}");
    ensure!(Path::new(&copy).join("one.txt").exists() && !trial.has("one.txt"), "it worked in the project itself");
    trial.restart(false).await?;
    let talk = trial.talk(&id);
    talk.send(&["Reply: AGAIN"]).await?;
    ensure!(talk.turns(2).await? == "done" && talk.thread().await?["cwd"] == *copy);
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn work_left_in_the_background_starts_a_turn_of_its_own() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &[&format!("Bash in the background: {UNTIL_GO}"), "Reply: STARTED"]).await?;
    talk.allow().await?;
    ensure!(talk.turns(1).await? == "done" && talk.replies("STARTED").await? == 1);
    talk.begun().await?;
    ensure!(talk.thread().await?["background"] == json!(["A step of the trial"]), "nobody can see that it still works");
    std::fs::write(trial.project().join("go"), "")?;
    ensure!(talk.turns(2).await? == "done");
    let thread = talk.thread().await?;
    ensure!(thread["state"] == "idle" && thread["background"].is_null(), "{thread}");
    trial.nothing_new()
}

/// Grows for as long as something writes to it, at most for 20 seconds.
const TICKS: &str = "for i in $(seq 200); do echo x >> ticks; sleep 0.1; done";

async fn still_ticks(trial: &Trial) -> Result<bool> {
    let ticks = || std::fs::metadata(trial.project().join("ticks")).map_or(0, |file| file.len());
    let before = ticks();
    tokio::time::sleep(Duration::from_millis(700)).await;
    Ok(ticks() > before)
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_stop_ends_what_runs_in_the_background() -> Result<()> {
    for step in ["Bash in the background", "Agent that runs one command"] {
        let trial = Trial::new().await?;
        let talk = trial.open("default", &[&format!("{step}: {TICKS}"), "Reply: STARTED"]).await?;
        talk.allow().await?;
        ensure!(talk.turns(1).await? == "done");
        talk.until("the first tick", async || Ok(trial.has("ticks"))).await?;
        ensure!(talk.thread().await?["background"].as_array().is_some_and(|b| b.len() == 1), "{step} is not shown");
        talk.act("stop", json!({ "background": true })).await?;
        talk.until("the end of it", async || Ok(talk.thread().await?["background"].is_null())).await?;
        ensure!(!still_ticks(&trial).await?, "{step} goes on after a stop");
        let thread = talk.thread().await?;
        ensure!(thread["state"] == "idle" && thread["activity"].is_null() && talk.turns(1).await? == "done", "{thread}");
        talk.send(&["Reply: AFTER"]).await?;
        ensure!(talk.turns(2).await? == "done" && talk.replies("AFTER").await? == 1);
        trial.nothing_new()?;
    }
    Ok(())
}

/// Stopping the agent mid-turn leaves its commands, for example a dev server, as in Claude Code itself. They still show.
#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_stop_during_a_turn_leaves_the_command_for_the_next_stop() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &[&format!("Bash in the background: {TICKS}"), "Count: 2000"]).await?;
    talk.allow().await?;
    talk.until("both", async || Ok(trial.has("ticks") && talk.thread().await?["activity"]["phase"] == "writing")).await?;
    talk.act("stop", json!({})).await?;
    ensure!(talk.turns(1).await? == "stopped");
    ensure!(still_ticks(&trial).await? && talk.thread().await?["background"].as_array().is_some_and(|b| b.len() == 1));
    talk.act("stop", json!({ "background": true })).await?;
    talk.until("the end of it", async || Ok(talk.thread().await?["background"].is_null())).await?;
    ensure!(!still_ticks(&trial).await? && talk.turns(1).await? == "stopped");
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn archiving_ends_what_runs_in_the_background() -> Result<()> {
    for asks in [false, true] {
        let trial = Trial::new().await?;
        let next = if asks { "Bash: git config trial.other yes" } else { "Reply: STARTED" };
        let talk = trial.open("default", &[&format!("Bash in the background: {TICKS}"), next]).await?;
        talk.allow().await?;
        talk.until("the first tick", async || Ok(trial.has("ticks"))).await?;
        if asks {
            talk.ask("permission").await?;
        } else {
            ensure!(talk.turns(1).await? == "done");
        }
        trial.change(&talk.id, json!({ "archived": true })).await?;
        talk.until("the end of it", async || Ok(!still_ticks(&trial).await?)).await?;
        ensure!(talk.thread().await?["background"].is_null() && std::fs::metadata(trial.project().join("ticks"))?.len() < 200);
        trial.nothing_new()?;
    }
    Ok(())
}

/// One of two commands ends and wakes the agent, while the user stops everything. Whoever is first, it does not go on.
#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_stop_as_the_agent_wakes_is_a_stop() -> Result<()> {
    for round in 0..8 {
        let trial = Trial::new().await?;
        let both = [&format!("Bash in the background: {UNTIL_GO}"), &format!("Bash in the background: {TICKS}"), "Count: 2000"];
        let talk = trial.open("default", &both).await?;
        talk.allow().await?;
        talk.until("the first to run", async || Ok(talk.thread().await?["background"].is_array())).await?;
        talk.allow().await?;
        talk.until("both", async || Ok(talk.thread().await?["background"].as_array().is_some_and(|b| b.len() == 2))).await?;
        talk.act("stop", json!({})).await?;
        let before = talk.all("turn").await?.len().max(1);
        talk.turns(before).await?;
        std::fs::write(trial.project().join("go"), "")?;
        while talk.thread().await?["background"].as_array().is_some_and(|b| b.len() == 2) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(Duration::from_millis(round % 4)).await;
        talk.act("stop", json!({ "background": true })).await?;
        talk.until("rest", async || Ok(talk.thread().await?["background"].is_null() && talk.thread().await?["state"] == "idle")).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let (thread, turns) = (talk.thread().await?, talk.all("turn").await?);
        ensure!(thread["state"] == "idle" && turns.iter().all(|t| t["result"] != "failed"), "round {round}: {thread} {turns:?}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_helper_asks_and_its_result_starts_a_turn() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &["Agent that runs one command: touch one.txt", "Reply: FINISHED"]).await?;
    talk.allow().await?;
    // It works in the background, so the first turn can end before it has begun.
    ensure!(talk.turns(2).await? == "done" && trial.has("one.txt") && talk.replies("FINISHED").await? >= 1);
    let tools = talk.all("tool").await?;
    println!("The helper's row says {} and {} steps", tools[0]["status"], tools[0]["steps"]);
    ensure!(tools.len() == 1, "the helper's own tools became rows: {tools:#?}");
    trial.nothing_new()
}

#[tokio::test]
#[ignore = "needs Claude Code on this computer"]
async fn a_shortened_conversation_says_so_and_goes_on() -> Result<()> {
    let trial = Trial::new().await?;
    let talk = trial.open("default", &["Reply: FIRST"]).await?;
    ensure!(talk.turns(1).await? == "done");
    talk.act("send", json!({ "uuid": uuid::Uuid::new_v4().to_string(), "text": "/compact" })).await?;
    ensure!(talk.turns(2).await? == "done");
    ensure!(talk.all("note").await?.iter().any(|n| n["text"].as_str().is_some_and(|t| t.contains("summarized"))));
    talk.send(&["Reply: AFTER"]).await?;
    ensure!(talk.turns(3).await? == "done" && talk.replies("AFTER").await? == 1);
    trial.nothing_new()
}
