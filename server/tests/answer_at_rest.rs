//! An agent on this computer that ends while the thread rests, after the user answered something it left running. The whole program
//! on a loopback port of its own, with the fake agent, which lists what it has really read. Styr cannot see that list.
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long Styr is watched for starting an agent by itself. Later than this is not seen.
const QUIET: Duration = Duration::from_millis(1500);
const DOUBT: &str = "Styr cannot tell if it got your answer";

struct Styr {
    dir: tempfile::TempDir,
    child: tokio::process::Child,
    http: reqwest::Client,
    base: String,
    key: String,
    id: String,
}

/// Everything the user can see of the thread.
#[derive(Clone, Debug, PartialEq)]
struct View {
    state: Value,
    error: Value,
    wants: Value,
    items: Vec<Value>,
}

impl View {
    fn of(&self, kind: &str) -> Vec<&Value> {
        self.items.iter().filter(|i| i["kind"] == kind).collect()
    }

    fn asks(&self) -> Vec<(&str, &str)> {
        self.of("ask").iter().map(|a| (a["status"].as_str().unwrap_or("?"), a["answer"]["choice"].as_str().unwrap_or("-"))).collect()
    }

    fn doubts(&self) -> usize {
        self.of("note").iter().filter(|n| n["text"].as_str().is_some_and(|t| t.contains(DOUBT))).count()
    }
}

async fn launch(dir: &tempfile::TempDir) -> Result<(tokio::process::Child, String, String)> {
    let home = dir.path().join("home");
    // Left by the server before this one.
    std::fs::remove_file(home.join("port")).ok();
    let child = common::styrd()
        .env("STYR_HOME", &home)
        .env("HOME", dir.path())
        .env("USERPROFILE", dir.path())
        .env("STYR_PORT", "0")
        .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
        .env("FAKE_RECEIPTS", dir.path().join("receipts"))
        .env_remove("FAKE_RETRY")
        .env_remove("FAKE_RETRY_NOTES")
        .env_remove("FAKE_PACE")
        .env_remove("STYR_DEV_ORIGIN")
        .spawn()?;
    let since = Instant::now();
    loop {
        // Written last, so the key is there too.
        if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse::<u16>().ok()) {
            return Ok((child, format!("http://127.0.0.1:{port}/api"), std::fs::read_to_string(home.join("token"))?));
        }
        ensure!(since.elapsed() < Duration::from_secs(30), "the server did not start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

impl Styr {
    async fn begin(text: &str) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("project"))?;
        let (child, base, key) = launch(&dir).await?;
        let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(20)).build()?;
        let mut styr = Self { dir, child, http, base, key, id: String::new() };
        let cwd = styr.at("");
        styr.post("/trust", json!({ "cwd": cwd })).await?;
        let new = json!({ "cwd": cwd, "text": text, "uuid": uuid::Uuid::new_v4().to_string() });
        styr.id = styr.post("/threads", new).await?["id"].as_str().context("id")?.into();
        Ok(styr)
    }

    /// The server goes away, by its own quit or killed on the spot, and a new one opens the same data.
    async fn restart(&mut self, killed: bool) -> Result<()> {
        if killed {
            self.child.start_kill()?;
        } else {
            self.post("/quit", json!({})).await?;
        }
        let status = tokio::time::timeout(Duration::from_secs(20), self.child.wait()).await??;
        ensure!(status.success() != killed, "{status}");
        (self.child, self.base, self.key) = launch(&self.dir).await?;
        Ok(())
    }

    /// In the agent's folder.
    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join("project").join(name)
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let sent = self.http.post(format!("{}{path}", self.base)).bearer_auth(&self.key).json(&body).send().await?;
        let (status, body) = (sent.status(), sent.json().await?);
        ensure!(status.is_success(), "{path}: {status} {body}");
        Ok(body)
    }

    async fn tell(&self, what: &str, body: Value) -> Result<Value> {
        self.post(&format!("/threads/{}/{what}", self.id), body).await
    }

    async fn send(&self, text: &str) -> Result<()> {
        self.tell("send", json!({ "text": text, "uuid": uuid::Uuid::new_v4().to_string() })).await.map(drop)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let got = self.http.get(format!("{}{path}", self.base)).bearer_auth(&self.key).send().await?;
        Ok(got.error_for_status()?.json().await?)
    }

    async fn thread(&self) -> Result<Value> {
        let all = self.get("/state").await?;
        Ok(all["threads"].as_array().context("threads")?.iter().find(|t| t["id"] == self.id.as_str()).context("thread")?.clone())
    }

    async fn view(&self) -> Result<View> {
        let mut t = self.thread().await?;
        let items = self.get(&format!("/threads/{}", self.id)).await?["items"].as_array().context("items")?.clone();
        Ok(View { state: t["state"].take(), error: t["error"].take(), wants: t["wants"].take(), items })
    }

    async fn until(&self, what: &str, ok: impl Fn(&View) -> bool) -> Result<View> {
        let since = Instant::now();
        loop {
            let view = self.view().await?;
            if ok(&view) {
                return Ok(view);
            }
            ensure!(since.elapsed() < Duration::from_secs(20), "never: {what}: {} {}", view.state, view.error);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The agent gets one more thing to read, which changes nothing for the user. With `busy` and no `go` it then reads no more.
    async fn mode(&self, mode: &str) -> Result<()> {
        let to = format!("{}/threads/{}", self.base, self.id);
        self.http.patch(to).bearer_auth(&self.key).json(&json!({ "mode": mode })).send().await?.error_for_status()?;
        let since = Instant::now();
        while self.thread().await?["mode_now"] != mode {
            ensure!(since.elapsed() < Duration::from_secs(20), "the agent never took the mode");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }

    async fn answer(&self, view: &View, choice: &str) -> Result<()> {
        let open = view.of("ask").into_iter().find(|a| a["status"] == "open").context("no open question")?;
        self.tell("v1/answer", json!({ "request": open["request"], "choice": choice })).await.map(drop)
    }

    /// What each agent has read, by process ID.
    fn receipts(&self) -> Result<Vec<(String, String)>> {
        let all = std::fs::read_to_string(self.dir.path().join("receipts"))?;
        Ok(all.lines().filter_map(|l| l.split_once(' ')).map(|(pid, what)| (pid.into(), what.into())).collect())
    }

    fn read(&self, what: &str) -> Result<usize> {
        Ok(self.receipts()?.iter().filter(|(_, r)| r == what).count())
    }

    fn end_agent(&self, end: End) -> Result<()> {
        match end {
            End::Code(code) => {
                // Whole at once, since the agent looks for it all the time.
                std::fs::write(self.at("dying"), code.to_string())?;
                std::fs::rename(self.at("dying"), self.at("die"))?;
            }
            #[cfg(unix)]
            End::Signal => {
                let pid = self.receipts()?.pop().context("no agent")?.0;
                ensure!(std::process::Command::new("kill").args(["-KILL", &pid]).status()?.success());
            }
        }
        Ok(())
    }

    /// Nothing starts and nothing changes by itself.
    async fn stays(&self, as_it_was: &View) -> Result<()> {
        let receipts = self.receipts()?;
        let since = Instant::now();
        while since.elapsed() < QUIET {
            assert_eq!(self.receipts()?, receipts, "Styr started or told an agent something by itself");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(&self.view().await?, as_it_was, "the thread changed by itself");
        Ok(())
    }

    /// Neither a restart nor the next message sends an answer again, and a late one is refused.
    async fn goes_on(&mut self, killed: bool, starts: usize) -> Result<()> {
        let before = self.view().await?;
        self.restart(killed).await?;
        self.stays(&before).await?;
        for ask in before.of("ask") {
            for choice in ["allow", "deny"] {
                let late = self.tell("v1/answer", json!({ "request": ask["request"], "choice": choice })).await;
                assert!(late.is_err(), "{choice} was taken after the end");
            }
        }
        let (allowed, denied) = (self.read("allow")?, self.read("deny")?);
        std::fs::remove_file(self.at("die")).ok();
        self.send("vidare igen").await?;
        let turns = before.of("turn").len() + 1;
        let after = self.until("the next answer", |v| v.state == "idle" && v.of("turn").len() == turns).await?;
        assert_eq!((after.asks(), &after.error), (before.asks(), &Value::Null));
        assert_eq!((self.read("start")?, self.read("vidare igen")?), (starts + 1, 1));
        assert_eq!((self.read("allow")?, self.read("deny")?), (allowed, denied), "an answer was sent again");
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum End {
    Code(i32),
    #[cfg(unix)]
    Signal,
}

/// The mode change blocks the fake agent's next read. Stop must replace it after the grace period.
async fn forced_stop(choice: Option<&str>) -> Result<()> {
    let mut styr = Styr::begin(if choice.is_some() { "kvar busy" } else { "busy" }).await?;
    let state = if choice.is_some() { "needs_you" } else { "idle" };
    let ready = styr.until("between turns", |v| v.state == state && v.of("turn").len() == 1).await?;
    styr.mode("plan").await?;
    if let Some(choice) = choice {
        styr.answer(&ready, choice).await?;
    }
    let before = styr.view().await?;
    assert_eq!(before.asks(), choice.map(|c| (name(c), c)).into_iter().collect::<Vec<_>>());
    assert_eq!(before.doubts(), 0);
    styr.send("follow up").await?;
    styr.tell("stop", json!({})).await?;
    let stopped = styr.until("forced stop", |v| v.state == "idle" && v.of("turn").len() == 2).await?;
    assert_eq!(stopped.of("turn")[1]["result"], "stopped");
    assert_eq!(stopped.error, Value::Null);
    assert_eq!(stopped.asks(), before.asks());
    assert_eq!((styr.read("allow")?, styr.read("deny")?, styr.read("follow up")?), (0, 0, 0));
    let thread = styr.thread().await?;
    assert_eq!(thread["unsent"], 1);
    assert_ne!(thread["answer_unconfirmed"], true, "Stop already reported this answer");
    assert_eq!(stopped.doubts(), usize::from(choice.is_some()), "decision: {choice:?}");
    styr.goes_on(false, 1).await?;
    assert_eq!(styr.read("follow up")?, 0);
    Ok(())
}

#[tokio::test]
async fn forced_stop_warns_only_about_an_unconfirmed_answer() -> Result<()> {
    tokio::try_join!(forced_stop(Some("allow")), forced_stop(Some("deny")), forced_stop(None))?;
    Ok(())
}

/// No turn runs. With `first`, that answer is whole in the agent's input but unread. The agent reads no more, so a second yes gets
/// only halfway, and Stop ends the agent at once. The first still reads as given, so the user must be told. The second never was.
async fn stopped_between_turns(first: Option<&str>) -> Result<()> {
    const STUCK: &str = "kvar large request busy";
    let mut styr = Styr::begin(if first.is_some() { "kvar" } else { STUCK }).await?;
    if first.is_some() {
        styr.until("the first question", |v| v.state == "needs_you" && v.of("turn").len() == 1).await?;
        styr.send(STUCK).await?;
    }
    let asks = 1 + usize::from(first.is_some());
    let ready = styr.until("the questions", |v| v.state == "needs_you" && v.of("turn").len() == asks).await?;
    assert_eq!(ready.asks(), vec![("open", "-"); asks]);
    styr.mode("plan").await?;
    if let Some(choice) = first {
        styr.answer(&ready, choice).await?;
    }
    let before = styr.view().await?;
    let request = &before.of("ask")[asks - 1]["request"];
    let stop = async {
        let since = Instant::now();
        // No answer at all, so it can never come first and be taken.
        while !styr
            .tell("v1/answer", json!({ "request": request, "choice": "none" }))
            .await
            .is_err_and(|e| e.to_string().contains("on its way"))
        {
            ensure!(since.elapsed() < Duration::from_secs(20), "the second answer was never on its way");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        styr.tell("stop", json!({})).await
    };
    let (second, stop) = tokio::join!(styr.answer(&before, "allow"), stop);
    stop?;
    assert!(second.is_err(), "half an answer was told as given");
    let stopped = styr.until("the stop", |v| v.state == "idle" && v.of("turn").len() == asks + 1).await?;
    let mut kept: Vec<_> = first.map(|c| (name(c), c)).into_iter().collect();
    kept.push(("denied", "-"));
    assert_eq!((stopped.asks(), &stopped.error), (kept, &Value::Null));
    assert_eq!((styr.read("allow")?, styr.read("deny")?), (0, 0));
    assert_eq!(stopped.doubts(), usize::from(first.is_some()), "decision: {first:?}");
    styr.goes_on(false, 1).await
}

#[tokio::test]
async fn a_stop_between_turns_warns_about_an_answer_the_agent_never_read() -> Result<()> {
    tokio::try_join!(stopped_between_turns(None), stopped_between_turns(Some("allow")), stopped_between_turns(Some("deny")))?;
    Ok(())
}

fn name(choice: &str) -> &str {
    if choice == "allow" { "allowed" } else { "denied" }
}

/// The turn is done, the user answers what was left running. `read` says if it had read the answer.
async fn answered_at_rest(choice: &str, read: bool) -> Result<(Styr, View)> {
    let styr = Styr::begin("kvar busy").await?;
    let asked = styr.until("the question", |v| v.state == "needs_you" && v.of("turn").len() == 1).await?;
    if !read {
        // It takes this and then nothing more.
        styr.mode("plan").await?;
    }
    styr.answer(&asked, choice).await?;
    let answered = styr.view().await?;
    assert_eq!((answered.asks(), &answered.state), (vec![(name(choice), choice)], &json!("idle")));
    let since = Instant::now();
    while read && styr.read(choice)? == 0 {
        ensure!(since.elapsed() < Duration::from_secs(20), "the agent never read the answer");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok((styr, answered))
}

/// The local agent has stopped reading. End the server first, while the answer is still in the pipe.
async fn server_ends_before_the_answer_is_read(choice: &str, killed: bool) -> Result<()> {
    let (mut styr, answered) = answered_at_rest(choice, false).await?;
    styr.restart(killed).await?;
    // On Unix the blocked agent can outlive a killed server. Let it exit without reading the pipe.
    styr.end_agent(End::Code(3))?;
    let back = styr.view().await?;
    styr.stays(&back).await?;
    assert_eq!((styr.read("start")?, styr.read(choice)?), (1, 0));
    assert_eq!(back.asks(), answered.asks());
    assert!(back.items.starts_with(&answered.items));
    assert!(back.of("note").iter().any(|n| n["text"].as_str().is_some_and(|t| t.contains("local agent") && !t.contains("SSH"))));
    styr.goes_on(false, 1).await?;
    ensure!(
        back.state == "failed" && back.doubts() == 1,
        "{choice}, killed: {killed}, unread answer after restart: {}, {} warnings",
        back.state,
        back.doubts()
    );
    Ok(())
}

#[tokio::test]
async fn an_unread_answer_survives_server_quit_as_unconfirmed() -> Result<()> {
    tokio::try_join!(server_ends_before_the_answer_is_read("allow", false), server_ends_before_the_answer_is_read("deny", false),)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Refusal {
    Once,
    Always,
    Ignore,
    AllThreadWrites,
}

/// The agent cannot read the answer until released. A later message it reads proves delivery of the answer too.
async fn marker_refused_while_the_answer_is_settled(fault: Refusal, read: bool) -> Result<()> {
    let mut styr = Styr::begin("kvar busy").await?;
    let asked = styr.until("the question", |v| v.state == "needs_you" && v.of("turn").len() == 1).await?;
    styr.mode("plan").await?;
    let sql = rusqlite::Connection::open(styr.dir.path().join("home").join("styr.db"))?;
    let once = fault == Refusal::Once;
    let blocked = fault == Refusal::AllThreadWrites;
    let reject = if fault == Refusal::Ignore { "IGNORE" } else { "FAIL, 'marker refused'" };
    sql.execute_batch(&format!(
        "CREATE TABLE refused(n INTEGER);
         CREATE TRIGGER reject_marker BEFORE UPDATE ON threads WHEN ({blocked} OR NEW.answer_unconfirmed = 1)
         AND (NOT {once} OR NOT EXISTS (SELECT 1 FROM refused))
         BEGIN INSERT INTO refused VALUES (1); SELECT RAISE({reject}); END;"
    ))?;
    let choice = if blocked || read { "deny" } else { "allow" };
    let reply = styr.answer(&asked, choice).await;
    let refused: i64 = sql.query_row("SELECT count(*) FROM refused", [], |row| row.get(0))?;
    assert!(if once { refused == 1 } else { refused >= 2 }, "{fault:?}: {refused} refusals");
    sql.execute_batch("DROP TRIGGER reject_marker")?;
    drop(sql);
    if blocked {
        assert!(reply.unwrap_err().to_string().contains("could not confirm delivery"));
        assert_eq!(styr.view().await?.asks(), [("gone", choice)]);
    } else {
        reply?;
    }
    if read {
        std::fs::write(styr.at("go"), "")?;
        styr.send("vidare").await?;
        styr.until("the later message", |v| v.state == "idle" && v.of("turn").len() == 2).await?;
        assert_eq!((styr.read(choice)?, styr.read("vidare")?), (1, 1));
    }
    styr.restart(false).await?;
    let back = styr.view().await?;
    assert_eq!((styr.read("start")?, styr.read(choice)?), (1, usize::from(read)));
    assert_eq!(back.asks(), [(if blocked { "gone" } else { name(choice) }, choice)]);
    assert_eq!(back.doubts(), usize::from(!read && !blocked), "{fault:?}");
    if read {
        assert_eq!(back.state, "idle");
    }
    // A second restart keeps the same history and a new message never repeats the answer.
    styr.goes_on(false, 1).await
}

#[tokio::test]
async fn a_marker_refused_once_is_saved_with_the_answer() -> Result<()> {
    marker_refused_while_the_answer_is_settled(Refusal::Once, false).await
}

#[tokio::test]
async fn a_marker_refused_before_shutdown_does_not_hide_an_unread_answer() -> Result<()> {
    marker_refused_while_the_answer_is_settled(Refusal::Always, false).await
}

#[tokio::test]
async fn a_marker_update_that_changes_no_row_is_not_a_success() -> Result<()> {
    marker_refused_while_the_answer_is_settled(Refusal::Ignore, false).await
}

#[tokio::test]
async fn a_marker_refused_in_both_forms_keeps_the_attempt_as_unconfirmed() -> Result<()> {
    marker_refused_while_the_answer_is_settled(Refusal::AllThreadWrites, false).await
}

#[tokio::test]
async fn a_later_receipt_clears_the_fallback_marker() -> Result<()> {
    marker_refused_while_the_answer_is_settled(Refusal::Always, true).await
}

/// A later message proves that the agent has the answer. SQLite refuses every thread save that would clear the marker until that turn
/// is over, and then works again before an orderly quit. The proof is still in memory, so no warning may follow.
async fn marker_clear_refused_until_after_the_turn(reject: Option<&str>) -> Result<()> {
    let (mut styr, answered) = answered_at_rest("allow", false).await?;
    let sql = rusqlite::Connection::open(styr.dir.path().join("home").join("styr.db"))?;
    sql.execute_batch("CREATE TABLE refused(n INTEGER)")?;
    if let Some(reject) = reject {
        sql.execute_batch(&format!(
            "CREATE TRIGGER reject_clear BEFORE UPDATE ON threads WHEN OLD.answer_unconfirmed = 1 AND NEW.answer_unconfirmed = 0
             BEGIN INSERT INTO refused VALUES (1); SELECT RAISE({reject}); END;"
        ))?;
    }
    std::fs::write(styr.at("go"), "")?;
    styr.send("vidare").await?;
    let before = styr.until("the later message", |v| v.state == "idle" && v.of("turn").len() == 2).await?;
    assert_eq!((styr.read("allow")?, styr.read("vidare")?), (1, 1));
    assert!(before.of("user").iter().all(|u| u["status"] == "read"));
    assert_eq!((before.asks(), before.doubts()), (answered.asks(), 0));
    let refused: i64 = sql.query_row("SELECT count(*) FROM refused", [], |row| row.get(0))?;
    let marked: bool = sql.query_row("SELECT answer_unconfirmed FROM threads", [], |row| row.get(0))?;
    assert_eq!((refused > 0, marked), (reject.is_some(), reject.is_some()));
    // The disk takes everything again while the server still runs.
    sql.execute_batch("DROP TRIGGER IF EXISTS reject_clear")?;
    drop(sql);
    styr.restart(false).await?;
    let back = styr.view().await?;
    // A second restart adds nothing, and a new message never repeats the answer.
    styr.goes_on(false, 1).await?;
    ensure!(
        back == before,
        "{reject:?}: the agent had read a later message, but after the restart: {}, {} warnings",
        back.state,
        back.doubts()
    );
    Ok(())
}

#[tokio::test]
async fn a_marker_cleared_without_trouble_gives_no_warning() -> Result<()> {
    marker_clear_refused_until_after_the_turn(None).await
}

#[tokio::test]
async fn a_refused_marker_clear_is_saved_before_an_orderly_quit() -> Result<()> {
    marker_clear_refused_until_after_the_turn(Some("FAIL, 'clear refused'")).await
}

#[tokio::test]
async fn a_skipped_marker_clear_is_saved_before_an_orderly_quit() -> Result<()> {
    marker_clear_refused_until_after_the_turn(Some("IGNORE")).await
}

#[tokio::test]
async fn an_unread_answer_survives_server_loss_as_unconfirmed() -> Result<()> {
    tokio::try_join!(server_ends_before_the_answer_is_read("allow", true), server_ends_before_the_answer_is_read("deny", true),)?;
    Ok(())
}

/// The server ends with the answer unread and something newer still waiting: a follow-up, or with `asks` a second question. That the
/// thread was busy with the newer one must not hide the warning about the answer.
async fn server_ends_with_more_waiting(choice: &str, asks: bool, killed: bool) -> Result<()> {
    let mut styr = Styr::begin(if asks { "kvar" } else { "kvar busy" }).await?;
    let mut asked = styr.until("the question", |v| v.state == "needs_you" && v.of("turn").len() == 1).await?;
    if asks {
        styr.send("kvar busy").await?;
        asked = styr.until("the second question", |v| v.state == "needs_you" && v.of("turn").len() == 2).await?;
    }
    // It takes this and then nothing more.
    styr.mode("plan").await?;
    styr.answer(&asked, choice).await?;
    if !asks {
        styr.send("follow up").await?;
    }
    let before = styr.thread().await?;
    assert_eq!((&before["answer_unconfirmed"], &before["state"]), (&json!(true), &json!(if asks { "needs_you" } else { "working" })));
    styr.restart(killed).await?;
    styr.end_agent(End::Code(3))?;
    let back = styr.view().await?;
    assert_eq!((back.asks()[0], &back.state), ((name(choice), choice), &json!("failed")));
    assert_eq!((styr.read("start")?, styr.read(choice)?, styr.read("follow up")?), (1, 0, 0));
    styr.goes_on(!killed, 1).await?;
    ensure!(back.doubts() == 1, "{choice}, second question: {asks}, killed: {killed}: {} warnings about the answer", back.doubts());
    Ok(())
}

#[tokio::test]
async fn a_follow_up_does_not_hide_an_unread_answer_when_the_server_ends() -> Result<()> {
    tokio::try_join!(server_ends_with_more_waiting("allow", false, false), server_ends_with_more_waiting("deny", false, true))?;
    Ok(())
}

#[tokio::test]
async fn a_second_question_does_not_hide_an_unread_answer_when_the_server_ends() -> Result<()> {
    tokio::try_join!(server_ends_with_more_waiting("allow", true, true), server_ends_with_more_waiting("deny", true, false))?;
    Ok(())
}

async fn answered_then_ended(choice: &str, read: bool, end: End) -> Result<(Styr, View)> {
    let (styr, answered) = answered_at_rest(choice, read).await?;
    styr.end_agent(end)?;
    Ok((styr, answered))
}

/// "Allowed" and "denied" say only that the answer is in the agent's input. When it then crashes nobody knows if it was read, so the
/// user must be told. That also goes for one that did read it, since Styr cannot tell them apart.
async fn told_after_a_crash(choice: &str, read: bool, end: End, killed: bool) -> Result<()> {
    let (mut styr, answered) = answered_then_ended(choice, read, end).await?;
    tokio::time::sleep(QUIET).await;
    let lost = styr.view().await?;
    assert_eq!(styr.read(choice)?, usize::from(read), "the test itself is wrong about what was read");
    ensure!(
        lost.state == "failed" && lost.doubts() == 1,
        "{choice}, read: {read}, {end:?}: nothing tells that the answer may be lost: {}, {} notes",
        lost.state,
        lost.of("note").len()
    );
    assert!(lost.error.as_str().is_some_and(|e| e.contains("exited unexpectedly")), "{}", lost.error);
    assert_eq!(lost.asks(), answered.asks(), "the choice was changed");
    assert_eq!((lost.of("turn").len(), &lost.of("turn")[1]["result"]), (2, &json!("failed")));
    styr.stays(&lost).await?;
    styr.goes_on(killed, 1).await
}

#[tokio::test]
async fn a_yes_the_agent_never_read_is_told_when_it_crashes_at_rest() -> Result<()> {
    told_after_a_crash("allow", false, End::Code(3), false).await
}

#[tokio::test]
async fn a_no_the_agent_never_read_is_told_when_it_crashes_at_rest() -> Result<()> {
    told_after_a_crash("deny", false, End::Code(3), true).await
}

#[tokio::test]
async fn an_answer_only_the_agent_knows_it_read_is_told_too() -> Result<()> {
    tokio::try_join!(told_after_a_crash("allow", true, End::Code(3), true), told_after_a_crash("deny", true, End::Code(3), false))?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn an_answer_is_told_when_a_signal_ends_the_agent_at_rest() -> Result<()> {
    tokio::try_join!(told_after_a_crash("allow", false, End::Signal, true), told_after_a_crash("deny", false, End::Signal, false))?;
    Ok(())
}

/// SQLite refuses the end of an agent that never read the answer. Saving the thread later must not lose the warning or repeat it.
async fn told_once_when_the_crash_is_not_saved(items: bool, recovers: bool, killed: bool) -> Result<()> {
    let (mut styr, answered) = answered_at_rest("allow", false).await?;
    let sql = rusqlite::Connection::open(styr.dir.path().join("home").join("styr.db"))?;
    let refuse = |name, what| format!("CREATE TRIGGER {name} BEFORE {what} BEGIN SELECT RAISE(FAIL, 'refused'); END;");
    sql.execute_batch(&refuse("refuse_thread", "UPDATE ON threads"))?;
    if items {
        sql.execute_batch(&refuse("refuse_item", "INSERT ON items"))?;
    }
    styr.end_agent(End::Code(3))?;
    styr.until("the crash", |v| v.state == "failed").await?;
    let release = "DROP TRIGGER refuse_thread; DROP TRIGGER IF EXISTS refuse_item;";
    if recovers {
        sql.execute_batch(release)?;
        // Any later change saves the thread, also one that has nothing to do with the answer.
        if killed {
            // Asked of the disk itself, since the window can read what waits to be saved.
            let warnings = "SELECT count(*) FROM items WHERE data ->> 'kind' = 'note' AND data ->> 'text' LIKE '%cannot tell if it got%'";
            assert_eq!(sql.query_row(warnings, [], |row| row.get::<_, i64>(0))?, 0, "the warning was never refused");
            assert_eq!(styr.view().await?.doubts(), 1, "the user cannot read the warning until the disk works");
            let to = format!("{}/threads/{}", styr.base, styr.id);
            styr.http.patch(to).bearer_auth(&styr.key).json(&json!({ "title": "renamed" })).send().await?.error_for_status()?;
            assert_eq!(sql.query_row(warnings, [], |row| row.get::<_, i64>(0))?, 1, "the warning was not saved with the thread");
            assert_eq!(styr.view().await?.doubts(), 1, "the warning is shown twice");
        }
        styr.restart(killed).await?;
    } else {
        // Refused to the end. The next server must be able to write.
        styr.post("/quit", json!({})).await?;
        tokio::time::timeout(Duration::from_secs(20), styr.child.wait()).await??;
        sql.execute_batch(release)?;
        (styr.child, styr.base, styr.key) = launch(&styr.dir).await?;
    }
    drop(sql);
    let back = styr.view().await?;
    assert_eq!((back.asks(), &back.state), (answered.asks(), &json!("failed")));
    assert_eq!(back.doubts(), 1, "items refused: {items}, recovers: {recovers}, killed: {killed}");
    assert_eq!(styr.read("allow")?, 0);
    styr.goes_on(false, 1).await
}

#[tokio::test]
async fn a_crash_that_could_not_be_saved_still_warns_exactly_once() -> Result<()> {
    tokio::try_join!(
        told_once_when_the_crash_is_not_saved(false, true, false),
        told_once_when_the_crash_is_not_saved(true, true, false),
        told_once_when_the_crash_is_not_saved(true, true, true),
        told_once_when_the_crash_is_not_saved(true, false, false),
    )?;
    Ok(())
}

/// An agent that ends by itself without an error is an ordinary end, and the thread goes on resting.
async fn rests_after_a_clean_end(choice: &str, killed: bool) -> Result<()> {
    let (mut styr, answered) = answered_then_ended(choice, true, End::Code(0)).await?;
    styr.stays(&answered).await?;
    styr.goes_on(killed, 1).await
}

#[tokio::test]
async fn a_clean_end_at_rest_is_no_failure() -> Result<()> {
    tokio::try_join!(rests_after_a_clean_end("allow", false), rests_after_a_clean_end("deny", true))?;
    Ok(())
}

/// A message the agent has read after the answer proves that it has the answer too. An answer in a turn that is over is not in doubt
/// either. With `again`, a second question is answered after that message, and that answer is in doubt although the first is not.
async fn crash_after_a_later_message(text: &str, choice: &str, again: bool, killed: bool) -> Result<()> {
    let mut styr = Styr::begin(text).await?;
    std::fs::write(styr.at("go"), "")?;
    let background = text.contains("kvar");
    let asked = styr.until("the question", |v| v.state == "needs_you" && v.of("turn").len() == usize::from(background)).await?;
    styr.answer(&asked, choice).await?;
    if background {
        styr.send(if again { "kvar" } else { "vidare" }).await?;
    }
    let (state, turns) = (if again { "needs_you" } else { "idle" }, if background { 2 } else { 1 });
    styr.until("the last turn", |v| v.state == state && v.of("turn").len() == turns).await?;
    assert_eq!(styr.read(choice)?, 1);
    assert_ne!(styr.thread().await?["answer_unconfirmed"], true, "the later message proves delivery");
    std::fs::remove_file(styr.at("go"))?;
    styr.mode("plan").await?;
    if again {
        styr.answer(&styr.view().await?, choice).await?;
    }
    let before = styr.view().await?;
    styr.end_agent(End::Code(3))?;
    if again {
        let lost = styr.until("the doubt", |v| v.state == "failed").await?;
        assert_eq!((lost.doubts(), lost.asks()), (1, vec![(name(choice), choice); 2]));
        assert_eq!(styr.read(choice)?, 1, "the second was never read");
        styr.stays(&lost).await?;
    } else {
        styr.stays(&before).await?;
    }
    styr.goes_on(killed, 1).await
}

#[tokio::test]
async fn a_crash_at_rest_is_no_failure_when_the_answer_is_known_to_be_read() -> Result<()> {
    tokio::try_join!(
        crash_after_a_later_message("kvar busy", "allow", false, false),
        crash_after_a_later_message("kvar busy", "deny", false, true),
        crash_after_a_later_message("lov busy", "allow", false, true),
        crash_after_a_later_message("lov busy", "deny", false, false),
    )?;
    Ok(())
}

#[tokio::test]
async fn a_read_message_clears_only_the_answers_before_it() -> Result<()> {
    crash_after_a_later_message("kvar busy", "allow", true, false).await
}
