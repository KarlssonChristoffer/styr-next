//! What SQLite refuses waits in memory, with its number and in order, until SQLite takes it. Here it refuses more than once: a disk
//! that stays broken, many rows at a time, a restart meanwhile, and a user who does something about a message that waits. Also
//! agents that are gone while something they started goes on. No listener: the threads are driven directly.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use styrd::model::{Body, Item, State, Thread};
use styrd::{store::Store, threads::Threads};

/// The fake agent, except in a folder with a file named `leaves`. Then it says 400 lines at once, leaves a program behind that is in
/// the file, with the agent's own output, and exits with an error. With a file named `closes`, it closes its input without having read
/// anything as soon as there is one named `now`. With `reads-and-closes` it reads one message, closes its input and only then replies.
/// With `talks-on` it does the same, tells so in a file named `closed`, and never stops talking. With `falls-silent` it reads one
/// message, closes its output and stays. If there is one named `leaves-late`, it exits with an error a second later.
#[cfg(unix)]
static AGENT: LazyLock<PathBuf> = LazyLock::new(|| {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("waiting-rows-agent");
    let new = path.with_extension(std::process::id().to_string());
    let script = format!(
        r#"#!/bin/sh
if [ -f leaves ]; then
    sh ./leaves &
    printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}' '{{"type":"stream_event","event":{{"type":"content_block_start","content_block":{{"type":"text"}}}}}}' > say
    i=0
    while [ $i -lt 400 ]; do
        i=$((i+1))
        printf '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"text":"%s "}}}}}}\n' $i >> say
    done
    cat say
    exit 3
elif [ -f closes ]; then
    while [ ! -f now ]; do sleep 0.02; done
    exec 0<&-
    exec sleep 60
elif [ -f reads-and-closes ]; then
    read -r init
    read -r message
    uuid=${{message#*uuid\":\"}}
    printf '{{"type":"command_lifecycle","command_uuid":"%s","state":"started"}}\n' "${{uuid%%\"*}}"
    exec 0<&-
    sleep 2.5
    printf '%s\n' '{{"type":"result","subtype":"success"}}'
    exec sleep 60
elif [ -f falls-silent ]; then
    read -r init
    read -r message
    uuid=${{message#*uuid\":\"}}
    printf '{{"type":"command_lifecycle","command_uuid":"%s","state":"started"}}\n' "${{uuid%%\"*}}"
    echo $$ > pid
    echo 'connect ECONNRESET' >&2
    exec 1>&-
    if [ -f leaves-late ]; then
        sleep 1
        exit 3
    fi
    exec sleep 60
elif [ -f talks-on ]; then
    read -r init
    read -r message
    uuid=${{message#*uuid\":\"}}
    printf '{{"type":"command_lifecycle","command_uuid":"%s","state":"started"}}\n' "${{uuid%%\"*}}"
    exec 0<&-
    : > closed
    while :; do
        printf '%s\n' '{{"type":"keep_alive"}}'
        sleep 0.05
    done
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
        let sql = rusqlite::Connection::open(db)?;
        sql.execute_batch("CREATE TABLE refused (what TEXT)")?;
        Ok(Self { threads, id, sql, dir })
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join("project").join(name)
    }

    /// From now on SQLite takes nothing new and no change in the history, but it does take a message from the user.
    fn breaks(&self) -> Result<()> {
        Ok(self.sql.execute_batch(
            "CREATE TRIGGER no_insert BEFORE INSERT ON items WHEN NOT (NEW.data ->> 'kind' = 'user' AND NEW.data ->> 'status' = 'sending')
             BEGIN INSERT INTO refused VALUES (NEW.data ->> 'kind'); SELECT RAISE(FAIL, 'refused'); END;
             CREATE TRIGGER no_update BEFORE UPDATE ON items
             BEGIN INSERT INTO refused VALUES (NEW.data ->> 'kind'); SELECT RAISE(FAIL, 'refused'); END;",
        )?)
    }

    fn refused(&self) -> Result<i64> {
        Ok(self.sql.query_row("SELECT COUNT(*) FROM refused", [], |r| r.get(0))?)
    }

    fn works_again(&self) -> Result<()> {
        ensure!(self.refused()? > 0, "nothing was refused, so this proves nothing");
        Ok(self.sql.execute_batch("DROP TRIGGER no_insert; DROP TRIGGER no_update;")?)
    }

    async fn minute(&self) {
        self.threads.stop_idle(i64::MAX).await;
    }

    async fn send(&self, text: &str) -> Result<String> {
        let uuid = uuid::Uuid::new_v4().to_string();
        self.threads.send(&self.id, &uuid, text, vec![]).await?;
        Ok(uuid)
    }

    async fn thread(&self) -> Result<Thread> {
        self.threads.list().await.into_iter().find(|t| t.id == self.id).context("no thread")
    }

    async fn items(&self) -> Result<Vec<Item>> {
        Ok(self.threads.read(&self.id).await?.1)
    }

    /// What a new server would find.
    fn disk(&self) -> Result<Vec<Item>> {
        self.threads.store.items(&self.id)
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

    async fn says(&self, text: &str) -> Result<String> {
        let uuid = self.send(text).await?;
        // Also in a turn whose end waits to be saved, since the thread itself tells it.
        self.until("the reply", 20, |t, i| t.state == State::Idle && status(i, &uuid) == Some("read")).await?;
        Ok(uuid)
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

fn as_json(items: &[Item]) -> Value {
    json!(items)
}

/// Kinds in order, with every reply and command it stands for.
fn story(items: &[Item]) -> Vec<String> {
    let line = |i: &Item| match &i.body {
        Body::User { text, status, .. } => format!("user {text}: {status}"),
        Body::Text { text, done } => format!("text {}: {done}", text.trim()),
        Body::Tool { name, status, output, .. } => format!("tool {name}: {status} {output}"),
        Body::Ask { status, .. } => format!("ask: {status}"),
        Body::Note { text } => format!("note {text}"),
        Body::Turn { result, .. } => format!("turn {result}"),
    };
    items.iter().map(line).collect()
}

/// A window as app/src/lib/talk.ts keeps it: a skipped number makes it read the thread again.
struct Window {
    heard: tokio::sync::broadcast::Receiver<String>,
    rev: u64,
    items: Vec<Value>,
    read_again: usize,
}

impl Window {
    async fn open(styr: &Styr) -> Result<Self> {
        let heard = styr.threads.listen();
        let (rev, items) = styr.threads.read(&styr.id).await?;
        Ok(Self { heard, rev, items: serde_json::from_value(as_json(&items))?, read_again: 0 })
    }

    async fn catch_up(&mut self, styr: &Styr) -> Result<()> {
        while let Ok(news) = self.heard.try_recv() {
            let news: Value = serde_json::from_str(&news)?;
            if news["thread"] != styr.id.as_str() {
                continue;
            }
            let rev = news["rev"].as_u64().context("a message without a number")?;
            if rev <= self.rev {
                continue;
            }
            if rev != self.rev + 1 {
                let (rev, items) = styr.threads.read(&styr.id).await?;
                (self.rev, self.items) = (rev, serde_json::from_value(as_json(&items))?);
                self.read_again += 1;
                continue;
            }
            self.rev = rev;
            match news["t"].as_str() {
                Some("item") => match self.items.iter_mut().rfind(|i| i["id"] == news["item"]["id"]) {
                    Some(item) => *item = news["item"].clone(),
                    None => self.items.push(news["item"].clone()),
                },
                Some("drop") => self.items.retain(|i| i["id"] != news["id"]),
                Some("more") => {
                    let item = self.items.iter_mut().rfind(|i| i["id"] == news["id"]).context("text for nothing")?;
                    item["text"] = format!("{}{}", item["text"].as_str().context("text")?, news["text"].as_str().context("text")?).into();
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Two whole turns while nothing about them can be saved. The user reads it all meanwhile, a message in between keeps its place, and
/// the disk gets exactly that when it works again, once.
#[tokio::test]
async fn a_disk_that_stays_broken_loses_and_reorders_nothing() -> Result<()> {
    let styr = Styr::start().await?;
    let sound = Styr::start().await?;
    let mut window = Window::open(&styr).await?;
    styr.breaks()?;
    for text in ["verktyg", "hej"] {
        styr.says(text).await?;
        sound.says(text).await?;
    }
    let shown = styr.items().await?;
    assert!(styr.disk()?.len() == 2 && shown.len() > 8, "both are in memory only: {:?}", story(&shown));
    window.catch_up(&styr).await?;
    assert_eq!(Value::from(window.items.clone()), as_json(&shown), "a window has something else than it reads");

    // Each minute tries every row once and no more.
    let tried = styr.refused()?;
    for _ in 0..3 {
        styr.minute().await;
    }
    let each = (styr.refused()? - tried) / 3;
    assert!(each > 0 && each <= shown.len() as i64 + 2, "{each} attempts a minute for {} rows", shown.len());
    assert_eq!(as_json(&styr.items().await?), as_json(&shown));

    styr.works_again()?;
    styr.minute().await;
    let saved = styr.disk()?;
    assert_eq!(as_json(&saved), as_json(&styr.items().await?), "something still waits");
    assert_eq!(story(&saved), story(&sound.disk()?), "not what a disk that always worked has");
    assert!(saved.windows(2).all(|two| two[0].id < two[1].id));
    let kept: Vec<_> = saved.iter().filter(|i| !matches!(i.body, Body::Turn { .. })).cloned().collect();
    assert_eq!(as_json(&kept), as_json(&shown), "a row changed its number or place when it was saved");
    // The ends of the turns came late, in the middle of what the window had.
    window.catch_up(&styr).await?;
    assert_eq!(Value::from(window.items.clone()), as_json(&saved));
    assert!(window.read_again > 0);

    // Nothing is left to do, and a new server finds the same.
    styr.sql.execute_batch("CREATE TRIGGER wrote AFTER UPDATE ON items BEGIN SELECT RAISE(FAIL, 'written again'); END;")?;
    styr.minute().await;
    assert_eq!(as_json(&styr.items().await?), as_json(&saved));
    styr.sql.execute_batch("DROP TRIGGER wrote")?;
    drop(styr.threads);
    let again = Threads::new(Store::open(&styr.dir.path().join("styr.db"))?)?;
    assert_eq!(as_json(&again.read(&styr.id).await?.1), as_json(&saved));
    Ok(())
}

/// Another thread goes on while the rows of the first wait. Their numbers are never given to it.
#[tokio::test]
async fn rows_that_wait_do_not_share_numbers_with_another_thread() -> Result<()> {
    let mut styr = Styr::start().await?;
    let cwd = styr.thread().await?.cwd;
    styr.breaks()?;
    styr.says("verktyg").await?;
    let first = styr.id.clone();
    let shown = styr.items().await?;
    styr.works_again()?;
    styr.id = styr.threads.create(&cwd, None, None, false, "other").await?.id;
    styr.says("verktyg").await?;
    let other = styr.items().await?;
    styr.id = first;
    assert!(styr.disk()?.len() < shown.len());
    styr.minute().await;
    let saved = styr.disk()?;
    assert!(saved.iter().all(|i| other.iter().all(|o| o.id != i.id)), "two threads have the same row");
    assert_eq!(saved.len(), shown.len() + 1, "all of it and the end of the turn");
    Ok(())
}

/// Closing Styr saves what waits. A server that is killed instead cannot, and then the message is still the user's.
#[tokio::test]
async fn a_restart_while_rows_wait() -> Result<()> {
    for orderly in [true, false] {
        let styr = Styr::start().await?;
        let read = styr.says("hej").await?;
        styr.breaks()?;
        // Its agent has to start anew, which it cannot.
        styr.threads.stop_idle(-1).await;
        // Windows moves no folder that a program still stands in, and the agent takes a moment to end.
        let ending = std::time::Instant::now();
        while let Err(e) = std::fs::rename(styr.at(""), styr.dir.path().join("away")) {
            anyhow::ensure!(ending.elapsed() < Duration::from_secs(10), "the agent does not let go of its folder: {e}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let message = styr.send("keep me").await?;
        let shown = styr.items().await?;
        assert_eq!((status(&shown, &message), styr.thread().await?.unsent), (Some("failed"), 1));
        assert_eq!(status(&styr.disk()?, &message), Some("sending"));
        styr.works_again()?;
        if orderly {
            styr.threads.shut_down().await;
        }
        let Styr { threads, id, sql, dir } = styr;
        drop(threads);
        std::fs::rename(dir.path().join("away"), dir.path().join("project"))?;
        let threads = Threads::new(Store::open(&dir.path().join("styr.db"))?)?;
        let styr = Styr { threads, id, sql, dir };
        let found = styr.items().await?;
        assert_eq!(status(&found, &read), Some("read"));
        assert_eq!(status(&found, &message), Some(if orderly { "failed" } else { "uncertain" }));
        assert_eq!(turns(&found), if orderly { vec!["done", "failed"] } else { vec!["done"] });
        assert_eq!(styr.thread().await?.unsent, 1);
        styr.threads.retry(&styr.id, &message, true).await?;
        let sent = |i: &[Item]| i.iter().filter(|i| matches!(&i.body, Body::User { text, .. } if text == "keep me")).count();
        let items = styr.until("the reply", 10, |t, i| t.state == State::Idle && turns(i).last() == Some(&"done")).await?;
        assert_eq!(sent(&items), 1);
    }
    Ok(())
}

/// SQLite takes new rows but no changes until Styr has closed. The next one finds rows that never ended, in a thread at rest.
#[tokio::test]
async fn nothing_runs_forever_after_a_quit_that_could_not_save() -> Result<()> {
    let styr = Styr::start().await?;
    styr.sql.execute_batch(
        "CREATE TRIGGER no_update BEFORE UPDATE ON items WHEN NEW.data ->> 'kind' IN ('tool', 'text')
         BEGIN INSERT INTO refused VALUES ('update'); SELECT RAISE(FAIL, 'refused'); END;",
    )?;
    styr.says("verktyg").await?;
    styr.threads.shut_down().await;
    assert!(styr.refused()? > 0);
    let Styr { threads, id, sql, dir } = styr;
    drop(threads);
    let threads = Threads::new(Store::open(&dir.path().join("styr.db"))?)?;
    let styr = Styr { threads, id, sql, dir };
    assert_eq!(styr.thread().await?.state, State::Idle);
    let unfinished = |i: &&Item| match &i.body {
        Body::Tool { status, .. } => status == "running",
        Body::Text { done, .. } => !done,
        _ => false,
    };
    assert!(styr.disk()?.iter().any(|i| unfinished(&i)), "this proves nothing");
    assert_eq!(styr.items().await?.iter().filter(unfinished).count(), 0);
    Ok(())
}

/// The user takes back or resends a message whose status is still refused by SQLite. The waiting save must not bring it back.
#[tokio::test]
async fn a_message_whose_save_waits_can_be_taken_back_or_sent() -> Result<()> {
    for take_back in [true, false] {
        let styr = Styr::start().await?;
        styr.breaks()?;
        std::fs::rename(styr.at(""), styr.dir.path().join("away"))?;
        let message = styr.send("keep me").await?;
        assert_eq!(styr.thread().await?.unsent, 1, "the list does not tell that there is something to review");
        std::fs::rename(styr.dir.path().join("away"), styr.at(""))?;
        if take_back {
            styr.threads.withdraw(&styr.id, &message).await?;
        } else {
            styr.threads.again(&styr.id, &message).await?;
            styr.until("the reply", 10, |t, _| t.state == State::Idle).await?;
        }
        styr.works_again()?;
        styr.minute().await;
        assert_eq!(status(&styr.disk()?, &message), None, "the old message is back");
        assert_eq!(as_json(&styr.disk()?), as_json(&styr.items().await?));
        let left = styr.items().await?.iter().filter(|i| matches!(i.body, Body::User { .. })).count();
        assert_eq!((left, styr.thread().await?.unsent), (usize::from(!take_back), 0));
    }
    Ok(())
}

/// Nothing works for so long that Styr cannot keep more in memory. The agent is stopped and says so, no message is taken in, and all
/// that was shown is saved later.
#[tokio::test]
async fn an_agent_that_can_never_be_saved_is_stopped() -> Result<()> {
    let styr = Styr::start().await?;
    styr.breaks()?;
    let steps: Vec<_> = (0..1500).map(|n| format!("tool {n}, ok {n}")).collect();
    let since = Instant::now();
    styr.send(&format!("one id: {}", steps.join(", "))).await?;
    let shown = styr.until("the agent is stopped", 60, |t, _| t.state == State::Failed).await?;
    println!("stopped after {:?} and {} refused writes", since.elapsed(), styr.refused()?);
    assert!((900..1010).contains(&shown.len()), "{} rows wait", shown.len());
    assert!(styr.thread().await?.error.is_some_and(|e| e.contains("cannot save")));
    assert!(!styr.threads.has_engine(&styr.id).await);
    for _ in 0..3 {
        let refused = styr.send("more").await.unwrap_err().to_string();
        assert!(refused.contains("cannot save") && refused.contains("nothing was sent"), "{refused}");
    }
    assert_eq!(styr.items().await?.len(), shown.len(), "it still grows");

    styr.works_again()?;
    styr.says("hej").await?;
    let saved = styr.disk()?;
    assert_eq!(as_json(&saved), as_json(&styr.items().await?));
    assert_eq!(turns(&saved), ["failed", "done"]);
    let commands: Vec<_> = saved.iter().filter(|i| matches!(&i.body, Body::Tool { .. })).map(|i| i.id).collect();
    assert_eq!(commands.len(), shown.iter().filter(|i| matches!(&i.body, Body::Tool { .. })).count());
    Ok(())
}

/// An agent exits right after a lot of output, and leaves a program behind.
#[cfg(unix)]
async fn leaves(program: &str) -> Result<Styr> {
    let styr = Styr::start().await?;
    std::fs::write(styr.at("leaves"), program)?;
    let message = styr.send("go").await?;
    let items = styr.until("the end is told", 5, |t, _| t.state == State::Failed).await?;
    let said: Vec<_> = items.iter().filter_map(|i| if let Body::Text { text, .. } = &i.body { Some(text.trim()) } else { None }).collect();
    let all = (1..=400).map(|n| n.to_string()).collect::<Vec<_>>().join(" ");
    assert_eq!(said, [all], "the last it said is lost");
    assert_eq!((status(&items, &message), turns(&items)), (Some("failed"), vec!["failed"]));
    Ok(styr)
}

/// The program prints long after that, to the output it got from the agent. That must not end it.
#[cfg(unix)]
#[tokio::test]
async fn what_an_exited_agent_left_running_goes_on() -> Result<()> {
    let styr = leaves("sleep 4; echo still; sleep 0.2; echo here; echo also >&2; sleep 0.2; : > survived").await?;
    assert!(!styr.at("survived").exists(), "it was already done, so this proves nothing");
    let since = Instant::now();
    while !styr.at("survived").exists() {
        ensure!(since.elapsed() < Duration::from_secs(15), "the program was ended with the agent");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

/// The program never stops talking, so waiting for silence would take forever.
#[cfg(unix)]
#[tokio::test]
async fn a_program_that_never_is_quiet_does_not_hide_that_the_agent_is_gone() -> Result<()> {
    for pause in ["sleep 0.05", ":"] {
        let styr = leaves(&format!("while [ ! -f enough ]; do echo noise; {pause}; done")).await?;
        std::fs::write(styr.at("enough"), "")?;
    }
    Ok(())
}

/// The agent hears both stops. It may have begun with the message in between, but then it is stopped in that too.
#[tokio::test]
async fn a_stop_right_after_interrupt_and_send_is_never_overtaken() -> Result<()> {
    for round in 0..30 {
        let styr = Styr::start().await?;
        styr.send("långsamt").await?;
        styr.until("a command", 10, |_, i| i.iter().any(|i| matches!(i.body, Body::Tool { .. }))).await?;
        let message = styr.send("långsamt again").await?;
        styr.until("in line", 10, |_, i| status(i, &message) == Some("queued")).await?;
        styr.threads.stop(&styr.id, true, None, None).await?;
        // From at once until well after the agent has begun with the message.
        tokio::time::sleep(Duration::from_micros(round * 400)).await;
        styr.threads.stop(&styr.id, false, None, None).await?;
        let over = |t: &Thread, i: &[Item]| {
            t.state == State::Idle && t.activity.is_none() && matches!(status(i, &message), Some("failed" | "read"))
        };
        let items = styr.until("everything is stopped", 5, over).await?;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(styr.thread().await?.state, State::Idle, "round {round}: it went on after the stop");
        let expected: &[&[&str]] = &[&["interrupted"], &["stopped"], &["interrupted", "stopped"], &["stopped", "stopped"]];
        assert!(expected.contains(&&turns(&items)[..]), "round {round}: {:?}", story(&items));
        assert_eq!(status(&items, &message) == Some("read"), turns(&items).len() == 2, "round {round}: {:?}", story(&items));
    }
    Ok(())
}

/// The message is in the agent's input when the agent closes it unread, so no write fails and nothing else ever tells.
#[cfg(unix)]
#[tokio::test]
async fn a_message_lost_in_a_closed_input_is_given_back() -> Result<()> {
    let styr = Styr::start().await?;
    std::fs::write(styr.at("closes"), "")?;
    let message = styr.send("keep me").await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(status(&styr.items().await?, &message), Some("sending"));
    std::fs::write(styr.at("now"), "")?;
    styr.until("the message is given back", 5, |t, i| t.state == State::Failed && status(i, &message) == Some("failed")).await?;
    assert!(styr.thread().await?.error.is_some_and(|e| e.contains("closed its input")));
    std::fs::remove_file(styr.at("closes"))?;
    styr.threads.again(&styr.id, &message).await?;
    styr.until("the reply", 10, |t, _| t.state == State::Idle).await?;
    Ok(())
}

/// An agent that has read everything may close its input and finish. The next message cannot reach it and comes back.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_that_closes_its_input_may_finish() -> Result<()> {
    let styr = Styr::start().await?;
    std::fs::write(styr.at("reads-and-closes"), "")?;
    styr.send("go").await?;
    let items = styr.until("the end of the turn", 10, |t, _| matches!(t.state, State::Idle | State::Failed)).await?;
    assert_eq!(turns(&items), ["done"], "it was ended in the middle of its work: {:?}", styr.thread().await?.error);
    let message = styr.send("keep me").await?;
    styr.until("the message is given back", 5, |t, i| t.state == State::Failed && status(i, &message) == Some("failed")).await?;
    Ok(())
}

/// Nothing more can be heard from an agent that has closed its output, so its turn would go on until the user stopped it.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_that_closes_its_output_is_ended() -> Result<()> {
    let styr = Styr::start().await?;
    std::fs::write(styr.at("falls-silent"), "")?;
    let message = styr.send("go").await?;
    let waits = styr.send("keep me").await?;
    let given_back = |i: &[Item]| status(i, &message) == Some("read") && status(i, &waits) == Some("failed");
    let items = styr.until("the turn fails", 8, |t, i| t.state == State::Failed && given_back(i)).await?;
    assert_eq!(turns(&items), ["failed"]);
    assert!(styr.thread().await?.error.is_some_and(|e| e.contains("closed its output")));
    let pid = std::fs::read_to_string(styr.at("pid"))?;
    let alive = std::process::Command::new("kill").args(["-0", pid.trim()]).stderr(std::process::Stdio::null()).status()?;
    assert!(!alive.success(), "the agent was left running");
    std::fs::remove_file(styr.at("falls-silent"))?;
    styr.threads.again(&styr.id, &waits).await?;
    styr.until("the reply", 10, |t, _| t.state == State::Idle).await?;
    Ok(())
}

/// It closed its output on its way out, so its own exit code tells why.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_that_exits_soon_after_closing_its_output_is_not_ended() -> Result<()> {
    let styr = Styr::start().await?;
    std::fs::write(styr.at("falls-silent"), "")?;
    std::fs::write(styr.at("leaves-late"), "")?;
    styr.send("go").await?;
    styr.until("the turn fails", 8, |t, _| t.state == State::Failed).await?;
    let error = styr.thread().await?.error.context("no error")?;
    assert!(error.contains("no network connection"), "{error}");
    Ok(())
}

/// The write fails while the agent is in the middle of saying something, so there is more to read after Styr has given up on its input.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_that_talks_on_with_its_input_closed_is_ended() -> Result<()> {
    let styr = Styr::start().await?;
    std::fs::write(styr.at("talks-on"), "")?;
    styr.send("go").await?;
    while !styr.at("closed").exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let message = styr.send("keep me").await?;
    styr.until("the message is given back", 5, |t, i| t.state == State::Failed && status(i, &message) == Some("failed")).await?;
    Ok(())
}
