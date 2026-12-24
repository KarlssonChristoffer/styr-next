//! Text the window has already shown must survive an orderly shutdown, and nothing may start behind its back. Fake agent.
mod common;
use anyhow::{Context, Result, ensure};
use std::time::Duration;
use styrd::model::{Body, Item, State};
use styrd::store::Store;
use styrd::threads::Threads;

fn texts(items: &[Item]) -> Vec<&str> {
    items.iter().filter_map(|i| if let Body::Text { text, .. } = &i.body { Some(text.as_str()) } else { None }).collect()
}

fn messages(items: &[Item]) -> Vec<(i64, &str, &str)> {
    items
        .iter()
        .filter_map(|i| if let Body::User { text, status, .. } = &i.body { Some((i.id, text.as_str(), status.as_str())) } else { None })
        .collect()
}

#[tokio::test]
async fn shutdown_keeps_the_text_already_shown() -> Result<()> {
    // Limit the fake engine setting to a child process running this test only.
    let fake = std::ffi::OsStr::new(env!("CARGO_BIN_EXE_fake_claude"));
    if std::env::var_os("STYR_CLAUDE").as_deref() != Some(fake) {
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "shutdown_keeps_the_text_already_shown", "--nocapture"])
            .env("STYR_CLAUDE", fake)
            .env("FAKE_PACE", "12")
            .status()?;
        ensure!(status.success(), "isolated shutdown test failed: {status}");
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let folder = dir.path().to_string_lossy();
    let hub = Threads::new(Store::open(&db)?)?;
    hub.trust(&folder)?;
    let id = hub.create(&folder, None, None, false, "shutdown").await?.id;
    let mut window = hub.listen();
    hub.send(&id, &uuid::Uuid::now_v7().to_string(), "lång", vec![]).await?;

    // Collect exactly what a window is told. Stop well inside the first second, before the periodic save.
    let mut shown = String::new();
    let mut waiting = false;
    tokio::time::timeout(Duration::from_secs(20), async {
        while shown.chars().count() < 120 || !waiting {
            let message: serde_json::Value = serde_json::from_str(&window.recv().await?)?;
            if message["t"] == "more" {
                if shown.is_empty() {
                    hub.send(&id, &uuid::Uuid::now_v7().to_string(), "wait for me", vec![]).await?;
                }
                shown.push_str(message["text"].as_str().context("text")?);
            }
            waiting |= message["item"]["text"] == "wait for me" && message["item"]["status"] == "queued";
        }
        anyhow::Ok(())
    })
    .await??;
    hub.shut_down().await;
    while let Ok(message) = window.try_recv() {
        let message: serde_json::Value = serde_json::from_str(&message)?;
        if message["t"] == "more" {
            shown.push_str(message["text"].as_str().context("text")?);
        }
    }
    let saved = hub.store.items(&id)?;
    let kept: usize = texts(&saved).iter().map(|t| t.chars().count()).sum();
    println!("shown: {} characters, saved: {kept}", shown.chars().count());
    assert!(texts(&saved) == [shown.as_str()], "the text on disk differs from the text shown");
    let [(first, "lång", "read"), (second, "wait for me", "queued")] = messages(&saved)[..] else {
        anyhow::bail!("shutdown changed the queue")
    };

    // Closing again, or a late line from the engine, changes nothing.
    hub.shut_down().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(serde_json::to_value(hub.store.items(&id)?)?, serde_json::to_value(&saved)?);
    drop(hub);

    let mut before = None;
    for _ in 0..2 {
        let hub = Threads::new(Store::open(&db)?)?;
        let thread = hub.list().await.remove(0);
        assert_eq!((thread.state, thread.unsent), (State::Failed, 1));
        assert!(!hub.has_engine(&id).await, "a restart must not send anything by itself");
        let (_, items) = hub.read(&id).await?;
        assert!(texts(&items) == [shown.as_str()], "restart lost or repeated text");
        assert!(items.iter().all(|i| !matches!(i.body, Body::Text { done: false, .. })));
        assert_eq!(messages(&items), [(first, "lång", "read"), (second, "wait for me", "uncertain")]);
        assert_eq!(items.iter().filter(|i| matches!(i.body, Body::Note { .. })).count(), 1);
        let now = serde_json::to_value(items)?;
        assert!(before.is_none_or(|b| b == now), "a second restart changed the history");
        before = Some(now);
    }
    Ok(())
}

/// Asks for everything that can start an agent or give it something to do.
async fn all_refused(hub: &std::sync::Arc<Threads>, folder: &str, busy: &str, idle: &str, failed: &str) -> Result<()> {
    let new = || uuid::Uuid::now_v7().to_string();
    let answers = [
        ("send, same thread", hub.send(busy, &new(), "late", vec![]).await),
        ("send, another thread", hub.send(idle, &new(), "late", vec![]).await),
        ("send again", hub.again(idle, failed).await),
        ("warm", hub.warm(idle).await),
        ("prepare", hub.prepare(folder, None, None).await),
        ("create", hub.create(folder, None, None, false, "late").await.map(drop)),
    ];
    let accepted: Vec<_> = answers.iter().filter(|(_, answer)| answer.is_ok()).map(|(what, _)| *what).collect();
    ensure!(accepted.is_empty(), "accepted after shutdown began: {accepted:?}");
    for (what, answer) in answers {
        let error = format!("{:#}", answer.unwrap_err());
        ensure!(error.contains("Styr is closing"), "{what}: {error}");
    }
    Ok(())
}

#[tokio::test]
async fn nothing_starts_once_shutdown_has_begun() -> Result<()> {
    let fake = std::ffi::OsStr::new(env!("CARGO_BIN_EXE_fake_claude"));
    if std::env::var_os("STYR_CLAUDE").as_deref() != Some(fake) {
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "nothing_starts_once_shutdown_has_begun", "--nocapture"])
            .env("STYR_CLAUDE", fake)
            .env("FAKE_PACE", "12")
            .status()?;
        ensure!(status.success(), "isolated shutdown test failed: {status}");
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let folder = dir.path().to_string_lossy();
    let failed = uuid::Uuid::now_v7().to_string();
    let store = Store::open(&db)?;
    let hub = Threads::new(store)?;
    hub.trust(&folder)?;
    let busy = hub.create(&folder, None, None, false, "busy").await?.id;
    let idle = hub.create(&folder, None, None, false, "idle").await?.id;
    let body = Body::User { uuid: failed.clone(), text: "never read".into(), images: vec![], status: "failed".into() };
    hub.store.add_item(&idle, &mut Item { id: 0, ts: 1, body })?;
    hub.send(&busy, &uuid::Uuid::now_v7().to_string(), "lång", vec![]).await?;
    let before = (serde_json::to_value(hub.store.items(&idle)?)?, hub.store.threads()?.len());

    // Shutdown has begun but cannot finish: this holds the thread it has to save.
    let live = hub.get(&busy)?;
    let held = live.lock().await;
    let closing = tokio::spawn({
        let hub = hub.clone();
        async move { hub.shut_down().await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!closing.is_finished());
    let late = uuid::Uuid::now_v7().to_string();
    let other = hub.send(&idle, &late, "late", vec![]).await;
    // Waits for the same thread, behind the shutdown.
    let same = tokio::spawn({
        let (hub, busy) = (hub.clone(), busy.clone());
        async move { hub.send(&busy, &uuid::Uuid::now_v7().to_string(), "late", vec![]).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(held);
    closing.await?;
    assert!(other.is_err(), "another thread accepted a message during shutdown");
    assert!(same.await?.is_err(), "the thread being saved accepted a message");

    all_refused(&hub, &folder, &busy, &idle, &failed).await?;
    assert!(!hub.has_engine(&busy).await && !hub.has_engine(&idle).await);
    let after = (serde_json::to_value(hub.store.items(&idle)?)?, hub.store.threads()?.len());
    assert_eq!(after, before, "a refused request left something behind");
    drop(hub);

    // Only the closing server refuses. The next one accepts the very same message.
    let hub = Threads::new(Store::open(&db)?)?;
    hub.send(&idle, &late, "late", vec![]).await?;
    assert!(hub.has_engine(&idle).await);
    assert!(messages(&hub.read(&idle).await?.1).iter().any(|(_, text, _)| *text == "late"));
    hub.shut_down().await;
    Ok(())
}

/// Shutdown gets the lock after a slow write but before its receipt can close the question.
#[tokio::test]
async fn an_answer_that_arrives_as_shutdown_begins_is_told_as_unconfirmed() -> Result<()> {
    if !in_answer_process("an_answer_that_arrives_as_shutdown_begins_is_told_as_unconfirmed")? {
        return Ok(());
    }
    for active in [false, true] {
        for choice in ["allow", "deny"] {
            answer_during_shutdown(choice, active, true, Marker::Normal).await?;
        }
        answer_during_shutdown("allow", active, false, Marker::Normal).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_failed_shutdown_marker_does_not_hide_an_unconfirmed_answer() -> Result<()> {
    if !in_answer_process("a_failed_shutdown_marker_does_not_hide_an_unconfirmed_answer")? {
        return Ok(());
    }
    answer_during_shutdown("allow", false, true, Marker::FailOnce).await?;
    answer_during_shutdown("allow", false, true, Marker::FailAlways).await
}

#[tokio::test]
async fn an_unwritable_thread_keeps_the_attempt_without_claiming_delivery() -> Result<()> {
    if !in_answer_process("an_unwritable_thread_keeps_the_attempt_without_claiming_delivery")? {
        return Ok(());
    }
    answer_during_shutdown("deny", true, true, Marker::NoThreadWrites).await
}

fn in_answer_process(test: &str) -> Result<bool> {
    let fake = std::ffi::OsStr::new(env!("CARGO_BIN_EXE_fake_claude"));
    if std::env::var_os("STYR_CLAUDE").as_deref() != Some(fake) || std::env::var("FAKE_RECEIPTS").as_deref() != Ok("receipts") {
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", test, "--nocapture"])
            .env("STYR_CLAUDE", fake)
            .env_remove("FAKE_PACE")
            .env_remove("FAKE_RETRY")
            .env_remove("FAKE_RETRY_NOTES")
            .env("FAKE_RECEIPTS", "receipts")
            .status()?;
        ensure!(status.success(), "isolated shutdown test failed: {status}");
        return Ok(false);
    }
    Ok(true)
}

#[derive(Debug)]
enum Marker {
    Normal,
    FailOnce,
    FailAlways,
    NoThreadWrites,
}

async fn answer_during_shutdown(choice: &'static str, active: bool, complete: bool, marker: Marker) -> Result<()> {
    let ask = |items: &[Item]| {
        items.iter().find_map(|i| match &i.body {
            Body::Ask { request, status, answer, .. } => {
                Some((request.clone(), status.clone(), answer.as_ref().and_then(|a| a["choice"].as_str()).map(String::from)))
            }
            _ => None,
        })
    };
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let folder = dir.path().to_string_lossy();
    let hub = Threads::new(Store::open(&db)?)?;
    hub.trust(&folder)?;
    let id = hub.create(&folder, None, None, false, "answer").await?.id;
    // With "lov" the agent waits on another question instead of finishing the turn.
    let text = if active { "kvar large request busy lov" } else { "kvar large request busy" };
    hub.send(&id, &uuid::Uuid::now_v7().to_string(), text, vec![]).await?;
    let soon = Duration::from_secs(20);
    let pause = || tokio::time::sleep(Duration::from_millis(10));
    let request = tokio::time::timeout(soon, async {
        while !hub.store.items(&id)?.iter().any(|i| match &i.body {
            Body::Ask { tool_id: Some(_), .. } => active,
            Body::Turn { .. } => !active,
            _ => false,
        }) {
            pause().await;
        }
        // It takes this and then nothing more, until there is a file named `go`.
        hub.patch(&id, &serde_json::json!({ "mode": "plan" })).await?;
        while hub.list().await[0].mode_now.as_deref() != Some("plan") {
            pause().await;
        }
        ask(&hub.store.items(&id)?).context("no question").map(|(request, ..)| request)
    })
    .await??;
    let answer = tokio::spawn({
        let (hub, id, request) = (hub.clone(), id.clone(), request.clone());
        // An allow echoes the large input. A denial needs a large reason to fill the pipe too.
        let reason = (choice == "deny").then(|| "x".repeat(2_000_000));
        async move { hub.answer(&id, &request, choice, reason, None).await }
    });
    // The choice is saved before it is sent, and the thread is let go once the agent turns out to be slow.
    let live = hub.get(&id)?;
    let held = tokio::time::timeout(soon, async {
        loop {
            let held = live.lock().await;
            if ask(&hub.store.items(&id)?) == Some((request.clone(), "open".into(), Some(choice.into()))) {
                return anyhow::Ok(held);
            }
            drop(held);
            pause().await;
        }
    })
    .await??;
    // Poll up to the contended lock before letting the writer finish. Tokio grants the lock in queue order.
    let mut closing = Box::pin(hub.shut_down());
    assert!(futures::poll!(&mut closing).is_pending());
    assert!(!answer.is_finished());
    let receipts = || std::fs::read_to_string(dir.path().join("receipts"));
    if complete {
        std::fs::write(dir.path().join("go"), "")?;
        tokio::time::timeout(soon, async {
            while !receipts().is_ok_and(|read| read.lines().any(|line| line.ends_with(choice))) {
                pause().await;
            }
        })
        .await?;
    }
    // FAIL preserves the trigger's counter even when it rejects the update. The last case also rejects a marker saved in the thread JSON.
    let fault = if matches!(marker, Marker::Normal) {
        None
    } else {
        let sql = rusqlite::Connection::open(&db)?;
        let once = matches!(marker, Marker::FailOnce);
        let all = matches!(marker, Marker::NoThreadWrites);
        sql.execute_batch(&format!(
            "CREATE TABLE refused(n INTEGER);
             CREATE TRIGGER reject_marker BEFORE UPDATE ON threads WHEN ({all} OR NEW.answer_unconfirmed = 1)
             AND (NOT {once} OR NOT EXISTS (SELECT 1 FROM refused))
             BEGIN INSERT INTO refused VALUES (1); SELECT RAISE(FAIL, 'marker refused'); END;"
        ))?;
        Some(sql)
    };
    drop(held);
    closing.await;
    let confirmed_write = complete && !matches!(marker, Marker::NoThreadWrites);
    let response = tokio::time::timeout(soon, answer).await??;
    assert_eq!(response.is_ok(), confirmed_write, "{marker:?}");
    if matches!(marker, Marker::NoThreadWrites) {
        assert!(response.unwrap_err().to_string().contains("could not confirm delivery"));
    }
    drop((live, hub));
    if let Some(sql) = fault {
        let count = sql.query_row("SELECT count(*) FROM refused", [], |row| row.get::<_, i64>(0))?;
        if matches!(marker, Marker::FailOnce) {
            assert_eq!(count, 1);
        } else {
            assert!(count >= 2, "{marker:?} rejected only {count} writes");
        }
        sql.execute_batch("DROP TRIGGER reject_marker")?;
    }
    let read = receipts()?;
    assert_eq!(read.lines().filter(|line| line.ends_with(choice)).count(), usize::from(complete));
    let status = match (confirmed_write, choice) {
        (false, _) => "gone",
        (true, "allow") => "allowed",
        _ => "denied",
    };
    for _ in 0..2 {
        let back = Threads::new(Store::open(&db)?)?;
        let (_, items) = back.read(&id).await?;
        assert_eq!(ask(&items), Some((request.clone(), status.into(), Some(choice.into()))));
        let notes: Vec<_> = items
            .iter()
            .filter_map(|i| match &i.body {
                Body::Note { text } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(notes.len(), 1);
        assert_eq!(
            notes[0].contains("cannot tell if it got your answer"),
            confirmed_write,
            "{choice}, active={active}, {marker:?}: {notes:?}"
        );
        assert_eq!(back.list().await[0].state, State::Failed);
        assert!(back.answer(&id, &request, choice, None, None).await.is_err());
        assert!(!back.has_engine(&id).await);
        assert_eq!(receipts()?, read);
    }
    Ok(())
}

/// A request whose head has arrived, on a connection the server already accepted. The body follows when told to.
async fn half_sent(port: u16, token: &str, thread: &str) -> Result<(tokio::net::TcpStream, String)> {
    use tokio::io::AsyncWriteExt;
    let body = serde_json::json!({ "uuid": uuid::Uuid::now_v7().to_string(), "text": "lång" }).to_string();
    let head = format!(
        "POST /api/threads/{thread}/send HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
    stream.write_all(head.as_bytes()).await?;
    Ok((stream, body))
}

/// The whole program on a loopback port of its own: two requests that end after the last save.
#[tokio::test]
async fn an_accepted_connection_cannot_send_after_the_last_save() -> Result<()> {
    use futures::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::Message;
    let dir = tempfile::tempdir()?;
    let home = dir.path().join("home");
    let mut server = common::styrd()
        .env("STYR_HOME", &home)
        .env("HOME", dir.path())
        .env("USERPROFILE", dir.path())
        .env("STYR_PORT", "0")
        .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
        .env("FAKE_PACE", "12")
        .env_remove("STYR_DEV_ORIGIN")
        .spawn()?;
    let port: u16 = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            // Written last, so the key is there too.
            if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok()) {
                return port;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    let token = std::fs::read_to_string(home.join("token"))?;
    let http = reqwest::Client::builder().no_proxy().build()?;
    let post = async |path: &str, body: serde_json::Value| -> Result<serde_json::Value> {
        let sent = http.post(format!("http://127.0.0.1:{port}{path}")).bearer_auth(&token).json(&body).send().await?;
        Ok(sent.error_for_status()?.json().await?)
    };
    let (mut window, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws")).await?;
    window.send(Message::Text(token.clone().into())).await?;
    window.next().await.context("no hello")??;

    post("/api/trust", serde_json::json!({ "cwd": dir.path() })).await?;
    let mut shown = std::collections::HashMap::<String, String>::new();
    let hear = |shown: &mut std::collections::HashMap<String, String>, message: Message| -> Result<()> {
        if let Message::Text(text) = message {
            let message: serde_json::Value = serde_json::from_str(&text)?;
            if message["t"] == "more" {
                let thread = message["thread"].as_str().context("thread")?;
                shown.entry(thread.into()).or_default().push_str(message["text"].as_str().context("text")?);
            }
        }
        Ok(())
    };
    // The first thread has answered and rests, the second is in the middle of its text.
    let mut ids: Vec<String> = vec![];
    for (text, state) in [("hej", "idle"), ("lång", "working")] {
        let uuid = uuid::Uuid::now_v7().to_string();
        let new = serde_json::json!({ "cwd": dir.path(), "text": text, "uuid": uuid });
        let id = post("/api/threads", new).await?["id"].as_str().context("id")?.to_string();
        tokio::time::timeout(Duration::from_secs(20), async {
            while shown.get(&id).is_none_or(|t| t.chars().count() < 20) || state_of(&http, port, &token, &id).await? != state {
                hear(&mut shown, window.next().await.context("the window was closed")??)?;
            }
            anyhow::Ok(())
        })
        .await??;
        ids.push(id);
    }

    let mut late = vec![];
    for id in &ids {
        late.push(half_sent(port, &token, id).await?);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    post("/api/quit", serde_json::json!({})).await?;
    // The closed listener shows that shutdown has begun. A short pause lets it save.
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(100), tokio::net::TcpStream::connect(("127.0.0.1", port))).await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(40)).await;
    for (stream, body) in &mut late {
        stream.write_all(body.as_bytes()).await.ok();
    }
    let mut answers = vec![];
    for (stream, _) in &mut late {
        let mut answer = vec![];
        // The program can be gone before it answers. The window then keeps the message, as after any lost reply.
        stream.read_to_end(&mut answer).await.ok();
        answers.push(String::from_utf8_lossy(&answer).lines().next().unwrap_or("no answer").to_string());
    }
    while let Some(Ok(message)) = window.next().await {
        hear(&mut shown, message)?;
    }
    let status = tokio::time::timeout(Duration::from_secs(10), server.wait()).await??;
    assert!(status.success(), "{status}");

    let hub = Threads::new(Store::open(&home.join("styr.db"))?)?;
    let mut lost = vec![];
    for id in &ids {
        let items = hub.read(id).await?.1;
        let (saved, seen) = (texts(&items).concat(), shown.remove(id).unwrap_or_default());
        println!("{}: shown {}, saved {}", messages(&items)[0].1, seen.chars().count(), saved.chars().count());
        if saved != seen {
            lost.push(id);
        }
    }
    println!("late answers: {answers:?}");
    assert!(lost.is_empty(), "text shown before the restart is gone in {} threads", lost.len());
    assert!(answers.iter().all(|a| !a.contains(" 200 ")), "a message was accepted after the last save: {answers:?}");
    for (id, first) in ids.iter().zip(["hej", "lång"]) {
        let items = hub.read(id).await?.1;
        assert!(matches!(messages(&items)[..], [(_, text, "read")] if text == first), "a refused message was saved");
    }
    Ok(())
}

async fn state_of(http: &reqwest::Client, port: u16, token: &str, id: &str) -> Result<String> {
    let state: serde_json::Value = http.get(format!("http://127.0.0.1:{port}/api/state")).bearer_auth(token).send().await?.json().await?;
    let threads = state["threads"].as_array().context("threads")?;
    Ok(threads.iter().find(|t| t["id"] == id).context("thread")?["state"].as_str().context("state")?.into())
}
