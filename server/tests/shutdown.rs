//! Text the window has already shown must survive an orderly shutdown. Fake agent, no listener.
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
        assert_eq!(messages(&items), [(first, "lång", "read"), (second, "wait for me", "failed")]);
        assert_eq!(items.iter().filter(|i| matches!(i.body, Body::Note { .. })).count(), 1);
        let now = serde_json::to_value(items)?;
        assert!(before.is_none_or(|b| b == now), "a second restart changed the history");
        before = Some(now);
    }
    Ok(())
}
