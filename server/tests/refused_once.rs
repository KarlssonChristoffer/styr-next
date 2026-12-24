//! SQLite refuses a write and then works again, or an agent goes away in a way its pipes do not tell. What the user sees must
//! still be true, and what they wrote must still be theirs to send or take back. No listener: the threads are driven directly.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use styrd::model::{Body, Item, State, Thread};
use styrd::{store::Store, threads::Threads};

/// Used by every test here. The fake agent, except in a folder with one of these files:
/// `closes-input`: it closes its input and stays, with its output open. If the file has words in it, it says them first.
/// `asks-at-rest`: it asks something large, ends the turn, and reads no more until there is a file named `drain`. Then it reads all
/// of the answer but the last few thousand bytes, so the rest is in the pipe and nobody has read it.
/// It says that it has come so far with a file named `there`.
#[cfg(unix)]
static AGENT: LazyLock<PathBuf> = LazyLock::new(|| {
    // Cargo's own scratch folder, since nothing tidies up after a static.
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("refused-once-agent");
    let new = path.with_extension(std::process::id().to_string());
    let fake = env!("CARGO_BIN_EXE_fake_claude");
    let script = format!(
        r#"#!/bin/sh
if [ -f closes-input ]; then
    exec 0<&-
    cat closes-input
    : > there
    exec sleep 30
elif [ -f asks-at-rest ]; then
    large=$(head -c 2000000 /dev/zero | tr '\0' x)
    printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}'
    printf '%s"%s"%s\n' '{{"type":"control_request","request_id":"r","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":' "$large" '}}}}}}'
    printf '%s\n' '{{"type":"result","subtype":"success"}}'
    while [ ! -f drain ]; do sleep 0.02; done
    head -c 1998000 > /dev/null
    : > there
    exec sleep 30
fi
exec '{fake}' "$@"
"#
    );
    std::fs::write(&new, script).expect("a script");
    std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o700)).expect("a program");
    std::fs::rename(new, &path).expect("a whole script");
    path
});
#[cfg(not(unix))]
static AGENT: LazyLock<PathBuf> = LazyLock::new(|| env!("CARGO_BIN_EXE_fake_claude").into());

struct Styr {
    threads: Arc<Threads>,
    id: String,
    sql: rusqlite::Connection,
    dir: tempfile::TempDir,
}

impl Styr {
    async fn start() -> Result<Self> {
        static SET: std::sync::Once = std::sync::Once::new();
        // Every test uses the same value, set once.
        SET.call_once(|| unsafe { std::env::set_var("STYR_CLAUDE", &*AGENT) });
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("project"))?;
        let db = dir.path().join("styr.db");
        let threads = Threads::new(Store::open(&db)?)?;
        let cwd = dir.path().join("project").to_string_lossy().into_owned();
        threads.trust(&cwd)?;
        let id = threads.create(&cwd, None, None, false, "test").await?.id;
        Ok(Self { threads, id, sql: rusqlite::Connection::open(db)?, dir })
    }

    /// In the agent's folder.
    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join("project").join(name)
    }

    /// SQLite refuses this write, `once` or until `works_again`.
    fn refuse(&self, write: &str, when: &str, once: bool) -> Result<()> {
        let first = if once { "AND NOT EXISTS (SELECT 1 FROM refused)" } else { "" };
        // FAIL keeps the count. The write itself is still refused.
        Ok(self.sql.execute_batch(&format!(
            "CREATE TABLE refused (n INTEGER);
             CREATE TRIGGER refuse BEFORE {write} ON items WHEN {when} {first}
             BEGIN INSERT INTO refused VALUES (1); SELECT RAISE(FAIL, 'refused'); END;"
        ))?)
    }

    fn works_again(&self) -> Result<()> {
        let refused: i64 = self.sql.query_row("SELECT COUNT(*) FROM refused", [], |r| r.get(0))?;
        ensure!(refused > 0, "nothing was refused, so this proves nothing");
        Ok(self.sql.execute_batch("DROP TRIGGER refuse")?)
    }

    /// What the server does about once a minute.
    async fn minute(&self) {
        self.threads.stop_idle(i64::MAX).await;
    }

    async fn send(&self, text: &str) -> Result<String> {
        let uuid = uuid::Uuid::new_v4().to_string();
        self.threads.send(&self.id, &uuid, text, vec![]).await?;
        Ok(uuid)
    }

    async fn thread(&self) -> Result<Thread> {
        self.threads.list().await.pop().context("no thread")
    }

    async fn items(&self) -> Result<Vec<Item>> {
        Ok(self.threads.read(&self.id).await?.1)
    }

    async fn until(&self, what: &str, within: u64, ok: impl Fn(&Thread, &[Item]) -> bool) -> Result<Vec<Item>> {
        let since = Instant::now();
        loop {
            let (thread, items) = (self.thread().await?, self.items().await?);
            if ok(&thread, &items) {
                return Ok(items);
            }
            ensure!(since.elapsed() < Duration::from_secs(within), "not within {within} s: {what}\n{thread:?}\n{items:#?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// The special agents say with this file that they have come to where the test wants them.
#[cfg(unix)]
async fn there(styr: &Styr) -> Result<()> {
    let since = Instant::now();
    while !styr.at("there").exists() {
        ensure!(since.elapsed() < Duration::from_secs(10), "the agent never got there");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(())
}

fn open_request(items: &[Item]) -> Result<String> {
    let open = |i: &Item| match &i.body {
        Body::Ask { request, status, .. } if status == "open" => Some(request.clone()),
        _ => None,
    };
    items.iter().find_map(open).context("no open question")
}

fn doubts(items: &[Item]) -> usize {
    let doubt = |i: &&Item| matches!(&i.body, Body::Note { text } if text.contains("Styr cannot tell if it got your answer"));
    items.iter().filter(doubt).count()
}

fn turns(items: &[Item]) -> usize {
    items.iter().filter(|i| matches!(i.body, Body::Turn { .. })).count()
}

fn status<'a>(items: &'a [Item], message: &str) -> Option<&'a str> {
    items.iter().find_map(|i| match &i.body {
        Body::User { uuid, status, .. } if uuid == message => Some(status.as_str()),
        _ => None,
    })
}

const GIVEN_BACK: &str = "NEW.data ->> 'kind' = 'user' AND NEW.data ->> 'status' = 'failed'";

/// The window was told that the message was not read. Then the user must be able to take it back or send it again.
async fn still_the_users(styr: &Styr, message: &str, take_back: bool) -> Result<()> {
    styr.works_again()?;
    styr.minute().await;
    let shown = status(&styr.items().await?, message).context("the message is gone")?.to_string();
    let result = if take_back { styr.threads.withdraw(&styr.id, message).await } else { styr.threads.again(&styr.id, message).await };
    result.with_context(|| format!("no agent has the message, and it reads as {shown}, but take back is {take_back}"))
}

/// The agent cannot start, and SQLite refuses once to save that the message was not sent.
#[tokio::test]
async fn a_message_whose_failed_start_was_not_saved_can_be_recovered() -> Result<()> {
    for take_back in [true, false] {
        let styr = Styr::start().await?;
        std::fs::remove_dir(styr.at(""))?;
        styr.refuse("UPDATE", GIVEN_BACK, true)?;
        let message = styr.send("keep me").await?;
        assert_eq!(styr.thread().await?.state, State::Failed);
        still_the_users(&styr, &message, take_back).await?;
    }
    Ok(())
}

/// The agent dies with a message it never read, and SQLite refuses once to save that.
#[tokio::test]
async fn a_message_whose_dead_agent_was_not_saved_can_be_recovered() -> Result<()> {
    for take_back in [true, false] {
        let styr = Styr::start().await?;
        styr.send("lov busy").await?;
        styr.until("a question", 10, |t, _| t.state == State::NeedsYou).await?;
        // The agent takes this and reads no more after it.
        styr.send("one it takes").await?;
        let message = styr.send("keep me").await?;
        styr.refuse("UPDATE", &format!("{GIVEN_BACK} AND NEW.data ->> 'uuid' = '{message}'"), true)?;
        std::fs::write(styr.at("die"), "3")?;
        styr.until("the crash", 10, |t, i| t.state == State::Failed && turns(i) == 1).await?;
        std::fs::remove_file(styr.at("die"))?;
        still_the_users(&styr, &message, take_back).await?;
    }
    Ok(())
}

/// One refused write at the end of a reply. The disk works again at once, and the server is never stopped.
#[tokio::test]
async fn a_reply_whose_last_save_was_refused_is_saved_later() -> Result<()> {
    let styr = Styr::start().await?;
    styr.refuse("UPDATE", "NEW.data ->> 'kind' = 'text'", true)?;
    styr.send("hej").await?;
    styr.until("the turn", 10, |t, i| t.state == State::Idle && turns(i) == 1).await?;
    styr.works_again()?;
    styr.minute().await;
    let items = styr.items().await?;
    let said: Vec<_> =
        items.iter().filter_map(|i| if let Body::Text { text, done } = &i.body { Some((text.as_str(), *done)) } else { None }).collect();
    assert_eq!(said, [("Du skrev: hej", true)], "the window showed the whole reply, but it is gone when the thread is read again");
    Ok(())
}

/// One refused write when a command ends. The turn is over, so nothing runs.
#[tokio::test]
async fn a_command_whose_result_was_refused_does_not_run_forever() -> Result<()> {
    let styr = Styr::start().await?;
    styr.refuse("UPDATE", "NEW.data ->> 'kind' = 'tool' AND NEW.data ->> 'status' <> 'running'", true)?;
    styr.send("verktyg").await?;
    styr.until("the turn", 10, |t, i| t.state == State::Idle && turns(i) == 1).await?;
    styr.works_again()?;
    styr.minute().await;
    let items = styr.items().await?;
    let running = items.iter().filter(|i| matches!(&i.body, Body::Tool { status, .. } if status == "running")).count();
    assert_eq!(running, 0, "the turn is done, but a command still reads as running");
    Ok(())
}

/// Two commands run beside each other, and neither row could be saved. The first fails and the second succeeds.
#[tokio::test]
async fn commands_that_could_not_be_saved_do_not_get_each_others_results() -> Result<()> {
    let styr = Styr::start().await?;
    styr.refuse("INSERT", "NEW.data ->> 'kind' = 'tool'", false)?;
    let mut heard = styr.threads.listen();
    styr.send("one id: tool echo A, tool echo B, no echo A, ok echo B").await?;
    styr.until("the turn", 10, |t, i| t.state == State::Idle && turns(i) == 1).await?;
    styr.works_again()?;
    while let Ok(news) = heard.try_recv() {
        let news: Value = serde_json::from_str(&news)?;
        let row = &news["item"];
        if row["input"] == json!({ "command": "echo B" }) {
            assert_ne!(row["output"], "not now", "the window was told that B failed, with the words of A: {row}");
        }
    }
    Ok(())
}

/// Twice, the user answers what the agent left running and the agent dies without having read it. No warning can be saved until
/// both have happened.
#[tokio::test]
async fn two_lost_answers_give_two_warnings_when_the_disk_works_again() -> Result<()> {
    let styr = Styr::start().await?;
    styr.refuse("INSERT", "NEW.data ->> 'kind' = 'note'", false)?;
    for lost in 1..=2 {
        styr.send("kvar busy").await?;
        let rests = |t: &Thread, i: &[Item]| t.state == State::NeedsYou && turns(i) == 2 * lost - 1;
        let items = styr.until("a question at rest", 10, rests).await?;
        // It takes this and reads no more, so it never has the answer.
        styr.threads.patch(&styr.id, &json!({ "mode": "plan" })).await?;
        styr.until("the mode", 10, |t, _| t.mode_now.as_deref() == Some("plan")).await?;
        styr.threads.answer(&styr.id, &open_request(&items)?, "allow", None, None).await?;
        std::fs::write(styr.at("die"), "3")?;
        styr.until("the crash", 10, |t, i| t.state == State::Failed && turns(i) == 2 * lost).await?;
        std::fs::remove_file(styr.at("die"))?;
        assert_eq!(std::fs::read_to_string(styr.at("answered")).unwrap_or_default(), "", "the agent read the answer");
    }
    styr.works_again()?;
    styr.minute().await;
    assert_eq!(doubts(&styr.items().await?), 2, "one of the two lost answers is never told");
    Ok(())
}

/// The agent has exited with an error. Something it started still holds its output, here for some seconds, for a server the agent
/// started in the background as long as it runs.
#[tokio::test]
async fn an_agent_that_has_exited_does_not_keep_the_thread_working() -> Result<()> {
    let styr = Styr::start().await?;
    styr.send("abandoned").await?;
    styr.until("the thread says that the agent ended", 3, |t, _| t.state == State::Failed).await?;
    Ok(())
}

/// The agent has closed its input but lives on. A message written to it cannot arrive, and Styr's own write fails.
#[cfg(unix)]
#[tokio::test]
async fn a_message_to_an_agent_with_closed_input_is_not_left_as_sending() -> Result<()> {
    let styr = Styr::start().await?;
    std::fs::write(styr.at("closes-input"), "")?;
    styr.threads.warm(&styr.id).await?;
    there(&styr).await?;
    let message = styr.send("keep me").await?;
    let result = styr.until("the message is given back", 3, |_, i| status(i, &message) == Some("failed")).await;
    styr.threads.shut_down().await;
    result.map(drop)
}

/// The agent asks, closes its input and lives on with its output open. A yes cannot reach it, and the next agent must not get it.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_to_an_agent_with_closed_input_is_told_as_lost() -> Result<()> {
    let styr = Styr::start().await?;
    let asks = json!({ "type": "control_request", "request_id": "r",
        "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "echo" } } });
    std::fs::write(styr.at("closes-input"), format!("{asks}\n"))?;
    styr.send("ask me").await?;
    there(&styr).await?;
    let request = open_request(&styr.until("a question", 10, |t, _| t.state == State::NeedsYou).await?)?;
    let lost = styr.threads.answer(&styr.id, &request, "allow", None, None).await;
    assert!(lost.is_err(), "told as delivered");
    let given = |items: &[Item]| items.iter().filter(|i| matches!(&i.body, Body::Ask { status, .. } if status == "gone")).count();
    styr.until("the turn fails", 5, |t, i| t.state == State::Failed && t.error.is_some() && given(i) == 1).await?;

    // The next agent asks the same way and waits: nobody sends it the old yes.
    std::fs::remove_file(styr.at("closes-input"))?;
    styr.send("lov").await?;
    let items = styr.until("its own question", 10, |t, _| t.state == State::NeedsYou).await?;
    assert_ne!(open_request(&items)?, request);
    assert!(styr.threads.answer(&styr.id, &request, "allow", None, None).await.is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(styr.thread().await?.state, State::NeedsYou, "the old yes answered the new question");
    Ok(())
}

/// Nothing runs but a question. The user's yes gets all the way into the agent's input, but the agent has not read the end of it when
/// a stop, already waiting for the thread, ends the agent. The answer reads as given, so the doubt must be told.
#[cfg(unix)]
#[tokio::test]
async fn a_stop_that_comes_before_the_receipt_tells_that_the_answer_may_be_lost() -> Result<()> {
    let styr = Styr::start().await?;
    std::fs::write(styr.at("asks-at-rest"), "")?;
    styr.send("ask me").await?;
    let items = styr.until("a question at rest", 10, |t, i| t.state == State::NeedsYou && turns(i) == 1).await?;
    let (threads, id, request) = (styr.threads.clone(), styr.id.clone(), open_request(&items)?);
    let yes = tokio::spawn(async move { threads.answer(&id, &request, "allow", None, None).await });
    // An answer has the thread to itself for 250 ms.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let live = styr.threads.get(&styr.id)?;
    let held = live.lock().await;
    let (threads, id) = (styr.threads.clone(), styr.id.clone());
    let stop = tokio::spawn(async move { threads.stop(&id, false, None, None).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    std::fs::write(styr.at("drain"), "")?;
    there(&styr).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(held);
    stop.await??;
    let told = tokio::time::timeout(Duration::from_secs(10), yes).await??;
    let items = styr.items().await?;
    let allowed = items.iter().any(|i| matches!(&i.body, Body::Ask { status, .. } if status == "allowed"));
    assert!(!allowed && told.is_err() || doubts(&items) == 1, "allowed: {allowed}, {told:?}, and no warning: the agent never read the yes");
    Ok(())
}

/// One window interrupts to have a waiting message read at once. Before the agent has stopped, another window stops the agent.
/// The last word was stop, so the message is given back and no agent starts.
#[tokio::test]
async fn a_stop_after_interrupt_and_send_also_stops_the_message() -> Result<()> {
    let styr = Styr::start().await?;
    styr.send("döv").await?;
    styr.until("the deaf agent works", 10, |t, _| t.activity.as_ref().is_some_and(|a| a.phase == "thinking")).await?;
    let message = styr.send("not now").await?;
    styr.until("in line", 10, |_, i| status(i, &message) == Some("queued")).await?;
    styr.threads.stop(&styr.id, true, None, None).await?;
    styr.threads.stop(&styr.id, false, None, None).await?;
    styr.until("the deaf agent is replaced", 12, |_, i| turns(i) > 0).await?;
    // Sent again it gets another ID.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let items = styr.items().await?;
    assert_eq!(status(&items, &message), Some("failed"), "the stop was accepted, but the message went to a new agent: {items:#?}");
    Ok(())
}
