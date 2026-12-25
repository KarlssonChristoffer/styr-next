//! A stop between two turns, and a picture SQLite refuses. The agent is a small shell script where the order of what it says
//! matters. No listener: the threads are driven directly.
#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use styrd::model::{Body, Item, State, Thread};
use styrd::{store::Store, threads::Threads};

/// The fake agent, except in a folder with one of these files. All of them list what they read in `heard`.
/// `asks-with-one-in-line`: its first turn leaves a question open and ends with the next message still in line.
/// `two-in-line`: ends its first turn with two messages in line. A cancelled one is dropped, and then the other begins at once.
/// `another-between`: ends its first turn with one message in line, and reads that one only when it has got another.
/// `dies-after-reading`: reads one more message in its first turn and ends without finishing it.
/// `slow-to-stop`: takes in one more message after the first interrupt, and ends its turn only when it has heard more.
/// `slow-to-cancel`: like it, but has begun with the first of them before it reads that it is cancelled.
static AGENT: LazyLock<PathBuf> = LazyLock::new(|| {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("small-losses-agent");
    let new = path.with_extension(std::process::id().to_string());
    let script = format!(
        r#"#!/bin/sh
id() {{ rest=${{1#*uuid\":\"}}; printf '%s' "${{rest%%\"*}}"; }}
state() {{ printf '{{"type":"command_lifecycle","command_uuid":"%s","state":"%s"}}\n' "$1" "$2"; }}
hear() {{ IFS= read -r line && printf '%s\n' "$line" >> heard; }}
begin() {{ hear; hear; first=$(id "$line"); state "$first" started; printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}'; }}
ask='{{"type":"control_request","request_id":"r","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"echo"}}}}}}'
if [ -f asks-with-one-in-line ]; then
    begin
    printf '%s\n' "$ask"
    hear; state "$(id "$line")" queued
    printf '%s\n' '{{"type":"result","subtype":"success"}}'
    while hear; do :; done
    exit 0
elif [ -f another-between ]; then
    begin
    hear; one=$(id "$line"); state "$one" queued
    printf '%s\n' '{{"type":"result","subtype":"success"}}'
    hear; two=$(id "$line"); state "$two" queued
    state "$one" started; printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}'
    state "$two" started; printf '%s\n' '{{"type":"result","subtype":"success"}}'
    while hear; do :; done
    exit 0
elif [ -f dies-after-reading ]; then
    begin
    hear; one=$(id "$line"); state "$one" queued
    printf '%s\n' '{{"type":"assistant","message":{{"model":"<synthetic>","content":[{{"type":"text","text":"between"}}]}}}}'
    state "$one" started
    printf '%s\n' '{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t","name":"Bash","input":{{"command":"ls"}}}}]}}}}'
    exit 3
elif [ -f slow-to-stop ]; then
    begin
    hear
    hear; one=$(id "$line"); state "$one" queued
    hear
    state "$one" cancelled
    printf '%s\n' '{{"type":"result","subtype":"error_during_execution","is_error":true}}'
    while hear; do :; done
    exit 0
elif [ -f slow-to-cancel ]; then
    begin
    hear; one=$(id "$line"); state "$one" queued
    hear; two=$(id "$line"); state "$two" queued
    printf '%s\n' '{{"type":"result","subtype":"success"}}'
    while hear; do
        case $line in
            *cancel_async_message*) state "$one" started; printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}' ;;
            *interrupt*) printf '%s\n' '{{"type":"result","subtype":"error_during_execution","is_error":true}}'; state "$one" completed; state "$two" started; printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}' ;;
        esac
    done
    exit 0
elif [ -f two-in-line ]; then
    begin
    hear; one=$(id "$line"); state "$one" queued
    hear; two=$(id "$line"); state "$two" queued
    printf '%s\n' '{{"type":"result","subtype":"success"}}'
    while hear; do
        case $line in
            *cancel_async_message*) state "$one" cancelled; state "$two" started; printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}' ;;
            *interrupt*) printf '%s\n' '{{"type":"result","subtype":"error_during_execution","is_error":true}}' ;;
        esac
    done
    exit 0
fi
exec '{}' "$@"
"#,
        env!("CARGO_BIN_EXE_fake_claude")
    );
    std::fs::write(&new, script).expect("a script");
    std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o700)).expect("a program");
    std::fs::rename(new, &path).expect("a whole script");
    path
});

struct Styr {
    threads: Arc<Threads>,
    id: String,
    sql: rusqlite::Connection,
    dir: tempfile::TempDir,
}

impl Styr {
    async fn start(agent: &str) -> Result<Self> {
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
        let styr = Self { threads, id, sql: rusqlite::Connection::open(db)?, dir };
        std::fs::write(styr.at(agent), "")?;
        Ok(styr)
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join("project").join(name)
    }

    fn heard(&self) -> String {
        std::fs::read_to_string(self.at("heard")).unwrap_or_default()
    }

    async fn send(&self, text: &str) -> Result<String> {
        let uuid = uuid::Uuid::new_v4().to_string();
        self.threads.send(&self.id, &uuid, text, vec![]).await?;
        Ok(uuid)
    }

    async fn now(&self) -> Result<(Thread, Vec<Item>)> {
        Ok((self.threads.list().await.pop().context("no thread")?, self.threads.read(&self.id).await?.1))
    }

    async fn until(&self, what: &str, within: u64, ok: impl Fn(&Thread, &[Item]) -> bool) -> Result<Vec<Item>> {
        let since = Instant::now();
        loop {
            let (thread, items) = self.now().await?;
            if ok(&thread, &items) {
                return Ok(items);
            }
            ensure!(since.elapsed() < Duration::from_secs(within), "not within {within} s: {what}\n{thread:?}\n{items:#?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

fn status<'a>(items: &'a [Item], message: &str) -> Option<&'a str> {
    items.iter().find_map(|i| match &i.body {
        Body::User { uuid, status, .. } if uuid == message => Some(status.as_str()),
        _ => None,
    })
}

fn turns(items: &[Item]) -> Vec<&str> {
    items.iter().filter_map(|i| if let Body::Turn { result, .. } = &i.body { Some(result.as_str()) } else { None }).collect()
}

/// SQLite refuses a picture from a tool. The agent has it, so the turn goes on, but the thread has to say that it is missing.
#[tokio::test]
async fn a_picture_that_cannot_be_saved_is_told() -> Result<()> {
    let styr = Styr::start("plain").await?;
    styr.sql.execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON images BEGIN SELECT RAISE(FAIL, 'refused'); END;")?;
    styr.send("bild").await?;
    let items = styr.until("the turn", 10, |t, i| t.state == State::Idle && turns(i) == ["done"]).await?;
    let missing = |i: &Item| matches!(&i.body, Body::Note { text } if text.contains("picture") && text.contains("could not save"));
    assert_eq!(items.iter().filter(|i| missing(i)).count(), 1, "the picture is lost without a word: {items:#?}");
    styr.sql.execute_batch("DROP TRIGGER refuse")?;
    styr.send("bild").await?;
    let items = styr.until("the next turn", 10, |t, i| t.state == State::Idle && turns(i).len() == 2).await?;
    assert_eq!(items.iter().filter(|i| missing(i)).count(), 1, "a saved picture is not missing");
    Ok(())
}

/// A question from the background is open and a message is in line between two turns. Stop says no to the question, but it must also
/// give the message back, as it does when no question is open.
#[tokio::test]
async fn a_stop_between_turns_with_an_open_question_also_stops_the_message() -> Result<()> {
    let styr = Styr::start("asks-with-one-in-line").await?;
    styr.send("go").await?;
    styr.until("the question", 10, |t, _| t.state == State::NeedsYou).await?;
    let message = styr.send("not now").await?;
    styr.until("the end of the turn", 10, |_, i| turns(i) == ["done"] && status(i, &message) == Some("queued")).await?;
    styr.threads.stop(&styr.id, false, None, None).await?;
    let since = Instant::now();
    while !styr.heard().contains("deny") {
        ensure!(since.elapsed() < Duration::from_secs(10), "the stop never reached the agent");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(styr.heard().contains("cancel_async_message"), "the stop was accepted, but the agent goes on with the message");
    Ok(())
}

/// An earlier window stops all but one message, between two turns. The interrupt meant for the other must not hit that one.
#[tokio::test]
async fn the_one_message_to_read_is_not_interrupted() -> Result<()> {
    let styr = Styr::start("two-in-line").await?;
    styr.send("go").await?;
    styr.send("give back").await?;
    let one = styr.send("read this").await?;
    styr.until("the end of the turn", 10, |_, i| turns(i) == ["done"] && status(i, &one) == Some("queued")).await?;
    styr.threads.stop(&styr.id, false, Some(&one), None).await?;
    styr.until("it is read", 10, |_, i| status(i, &one) == Some("read")).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (thread, items) = styr.now().await?;
    assert_eq!((turns(&items), thread.state), (vec!["done"], State::Working), "the message the user chose was interrupted");
    Ok(())
}

/// The same, but the message to give back had begun before the agent read that it was cancelled. Then that turn is the one to end.
#[tokio::test]
async fn a_message_that_began_before_it_was_cancelled_is_still_stopped() -> Result<()> {
    let styr = Styr::start("slow-to-cancel").await?;
    styr.send("go").await?;
    let back = styr.send("give back").await?;
    let one = styr.send("read this").await?;
    styr.until("the end of the turn", 10, |_, i| turns(i) == ["done"] && status(i, &one) == Some("queued")).await?;
    styr.threads.stop(&styr.id, false, Some(&one), None).await?;
    let items = styr.until("the other is read", 5, |_, i| status(i, &one) == Some("read")).await?;
    assert_eq!((turns(&items), status(&items, &back)), (vec!["done", "stopped"], Some("read")));
    Ok(())
}

/// Found by message_order.rs. A message sent between two turns, while another is in line, was taken for the first of the next turn, so
/// the history kept it above the one the agent read before it.
#[tokio::test]
async fn a_message_sent_between_turns_stays_below_the_one_in_line() -> Result<()> {
    let styr = Styr::start("another-between").await?;
    let mut sent = vec![styr.send("go").await?, styr.send("in line").await?];
    styr.until("the end of the turn", 10, |_, i| turns(i) == ["done"] && status(i, &sent[1]) == Some("queued")).await?;
    sent.push(styr.send("between").await?);
    let items = styr.until("both are read", 10, |_, i| turns(i).len() == 2).await?;
    let shown: Vec<_> =
        items.iter().filter_map(|i| if let Body::User { uuid, .. } = &i.body { Some(uuid.clone()) } else { None }).collect();
    assert_eq!(shown, sent);
    Ok(())
}

/// Found by message_order.rs. A message the agent had read in the turn was moved below its end as if it had not.
#[tokio::test]
async fn a_message_read_before_the_agent_died_stays_in_its_turn() -> Result<()> {
    let styr = Styr::start("dies-after-reading").await?;
    styr.send("go").await?;
    let read = styr.send("read in the turn").await?;
    let items = styr.until("the end of the agent", 10, |t, i| t.state == State::Failed && turns(i) == ["failed"]).await?;
    assert_eq!(status(&items, &read), Some("read"));
    let place = |is: &dyn Fn(&Body) -> bool| items.iter().position(|i| is(&i.body));
    let message = place(&|b| matches!(b, Body::User { uuid, .. } if *uuid == read));
    assert!(message < place(&|b| matches!(b, Body::Tool { .. })), "it is shown after what the agent did next: {items:#?}");
    Ok(())
}

/// A message is written while the agent winds down after a stop. A second stop is for that one.
#[tokio::test]
async fn a_second_stop_also_stops_what_was_sent_after_the_first() -> Result<()> {
    let styr = Styr::start("slow-to-stop").await?;
    let first = styr.send("go").await?;
    styr.until("the turn", 5, |_, i| status(i, &first) == Some("read")).await?;
    styr.threads.stop(&styr.id, false, None, None).await?;
    let message = styr.send("not this either").await?;
    styr.until("it is in line", 5, |_, i| status(i, &message) == Some("queued")).await?;
    styr.threads.stop(&styr.id, false, None, None).await?;
    let items = styr.until("the turn is stopped", 5, |_, i| turns(i) == ["stopped"]).await?;
    assert_eq!(status(&items, &message), Some("failed"));
    assert!(styr.heard().contains("cancel_async_message"));
    Ok(())
}

/// A server killed between two saves must not leave a message as read where it was written, above others the agent read before it.
#[tokio::test]
async fn a_message_is_saved_as_read_and_moved_at_once() -> Result<()> {
    let styr = Styr::start("dies-after-reading").await?;
    styr.sql.execute_batch(
        "CREATE TABLE was (status TEXT);
         CREATE TRIGGER moved BEFORE DELETE ON items BEGIN INSERT INTO was VALUES (OLD.data ->> 'status'); END;",
    )?;
    styr.send("go").await?;
    // Something between them, so that it has to move.
    let read = styr.send("read in the turn").await?;
    styr.until("the end of the agent", 10, |t, i| t.state == State::Failed && status(i, &read) == Some("read")).await?;
    let mut was = styr.sql.prepare("SELECT status FROM was")?;
    let was: Vec<String> = was.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
    assert_eq!(was, ["queued"], "it was saved as read before it had its new place");
    Ok(())
}
