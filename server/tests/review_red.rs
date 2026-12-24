//! Faults found in review. Each test fails until its fault is fixed. The ignored ones are limits that docs/ARCHITECTURE.md already
//! names or implies. Run those with `--ignored`. No listener: the threads are driven directly.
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
/// `closes-output`: closes its output in the middle of a turn and stays.
/// `closes-on-answer`: asks, and closes its input without having read the answer when there is a file named `now`.
static AGENT: LazyLock<PathBuf> = LazyLock::new(|| {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("review-red-agent");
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
elif [ -f closes-output ]; then
    begin
    exec 1>&-
    : > there
    exec sleep 60
elif [ -f closes-on-answer ]; then
    begin
    printf '%s\n' "$ask"
    while [ ! -f now ]; do sleep 0.02; done
    exec 0<&-
    exec sleep 60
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

/// SQLite refuses one picture from a tool. The row of the tool waits and is saved, but its picture is gone and nothing tells.
#[tokio::test]
async fn a_refused_picture_from_a_tool_is_saved_later() -> Result<()> {
    let styr = Styr::start("plain").await?;
    styr.sql.execute_batch(
        "CREATE TABLE refused (n INTEGER);
         CREATE TRIGGER refuse BEFORE INSERT ON images BEGIN INSERT INTO refused VALUES (1); SELECT RAISE(FAIL, 'refused'); END;",
    )?;
    styr.send("bild").await?;
    styr.until("the turn", 10, |t, i| t.state == State::Idle && turns(i) == ["done"]).await?;
    ensure!(styr.sql.query_row("SELECT count(*) FROM refused", [], |r| r.get::<_, i64>(0))? > 0, "nothing was refused");
    styr.sql.execute_batch("DROP TRIGGER refuse")?;
    styr.threads.stop_idle(i64::MAX).await;
    let items = styr.now().await?.1;
    let tool = items
        .iter()
        .find_map(|i| if let Body::Tool { images, status, .. } = &i.body { Some((status.as_str(), images.len())) } else { None });
    assert_eq!(tool, Some(("ok", 1)), "the tool reads as done, but the picture it gave is lost without a word");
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

/// The agent has closed its output and stays, so nothing more can ever be heard from it.
#[tokio::test]
#[ignore = "known limit: only Stop ends the turn"]
async fn an_agent_that_closed_its_output_does_not_keep_the_thread_working() -> Result<()> {
    let styr = Styr::start("closes-output").await?;
    styr.send("go").await?;
    let ended = styr.until("the turn ends", 8, |t, _| t.state == State::Failed).await;
    styr.threads.shut_down().await;
    ended.map(drop)
}

/// The yes is whole in the agent's input when the agent closes it unread, in the middle of a turn. No write fails.
#[tokio::test]
#[ignore = "known limit: only Stop ends the turn"]
async fn an_answer_lost_in_a_closed_input_ends_the_turn() -> Result<()> {
    let styr = Styr::start("closes-on-answer").await?;
    styr.send("go").await?;
    let items = styr.until("a question", 10, |t, _| t.state == State::NeedsYou).await?;
    let request =
        items.iter().find_map(|i| if let Body::Ask { request, .. } = &i.body { Some(request.clone()) } else { None }).context("ask")?;
    styr.threads.answer(&styr.id, &request, "allow", None, None).await?;
    std::fs::write(styr.at("now"), "")?;
    let ended = styr.until("the turn ends", 8, |t, _| t.state == State::Failed).await;
    // Stop still gets the thread back.
    let since = Instant::now();
    styr.threads.stop(&styr.id, false, None, None).await?;
    let stopped = styr.until("the stop", 12, |t, _| matches!(t.state, State::Idle | State::Failed)).await;
    println!("after a stop: {:?}, ok {}", since.elapsed(), stopped.is_ok());
    ended.map(drop)
}
