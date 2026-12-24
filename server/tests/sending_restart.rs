//! A message that was saved but never confirmed as read must not get stuck when the server restarts. No listener, no agent.
use anyhow::Result;
use std::path::Path;
use styrd::model::{Body, Item, State};
use styrd::store::Store;
use styrd::threads::Threads;

/// Leaves a resting thread on disk with one message in `status`, as a server that died there would, and starts Styr twice.
async fn restart_with(status: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let folder = dir.path().to_string_lossy().into_owned();
    let uuid = uuid::Uuid::now_v7().to_string();
    let threads = Threads::new(Store::open(&db)?)?;
    threads.trust(&folder)?;
    let id = threads.create(&folder, None, None, false, "test").await?.id;
    let body = Body::User { uuid: uuid.clone(), text: "keep me".into(), images: vec![], status: status.into() };
    assert!(threads.store.take_message(&id, &mut Item { id: 0, ts: 1, body }, &[])?);
    drop(threads);

    let first = restarted(&db, &id, &uuid).await?;
    let second = restarted(&db, &id, &uuid).await?;
    assert_eq!(first, second, "a second restart must not warn again");
    Ok(())
}

/// Opens the same file again, checks what the user meets, and returns the whole history.
async fn restarted(db: &Path, id: &str, uuid: &str) -> Result<serde_json::Value> {
    let threads = Threads::new(Store::open(db)?)?;
    let thread = threads.list().await.remove(0);
    let (_, items) = threads.read(id).await?;
    let mine: Vec<_> = items
        .iter()
        .filter_map(|i| match &i.body {
            Body::User { uuid, text, status, .. } => Some((uuid.as_str(), text.as_str(), status.as_str())),
            _ => None,
        })
        .collect();
    assert!(!threads.has_engine(id).await, "a restart must not send anything by itself");
    // An unknown delivery needs review, also when the thread is idle.
    assert_eq!(mine, [(uuid, "keep me", "uncertain")], "unsent={}, state={:?}", thread.unsent, thread.state);
    assert_eq!(thread.unsent, 1);
    assert_ne!(thread.state, State::Working);
    Ok(serde_json::to_value(items)?)
}

/// Died after the message was saved, before the thread was marked as working.
#[tokio::test]
async fn a_message_saved_just_before_a_restart_can_be_recovered() -> Result<()> {
    restart_with("sending").await
}

/// Died between two turns, with a message waiting for the next one.
#[tokio::test]
async fn a_message_queued_between_turns_can_be_recovered_after_a_restart() -> Result<()> {
    restart_with("queued").await
}

#[tokio::test]
async fn restart_keeps_the_picture_and_counts_only_unconfirmed_messages() -> Result<()> {
    use styrd::model::Image;
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let folder = dir.path().to_string_lossy().into_owned();
    let threads = Threads::new(Store::open(&db)?)?;
    threads.trust(&folder)?;
    let id = threads.create(&folder, None, None, false, "test").await?.id;
    let mut ids = Vec::new();
    for status in ["read", "failed", "sending", "queued"] {
        let uuid = uuid::Uuid::now_v7().to_string();
        let body = Body::User { uuid, text: status.into(), images: vec![], status: status.into() };
        let mut item = Item { id: 0, ts: 1, body };
        let pictures = [Image { media: "image/png".into(), bytes: status.as_bytes().to_vec() }];
        assert!(threads.store.take_message(&id, &mut item, &pictures)?);
        ids.push(item.id);
    }
    drop(threads);

    for _ in 0..2 {
        let threads = Threads::new(Store::open(&db)?)?;
        let thread = threads.list().await.remove(0);
        assert_eq!(thread.unsent, 3);
        assert_eq!(thread.state, State::Idle);
        assert!(!threads.has_engine(&id).await);
        let (_, items) = threads.read(&id).await?;
        assert_eq!(items.len(), ids.len());
        for (item, expected) in items.iter().zip(&ids) {
            assert_eq!(item.id, *expected);
            let Body::User { text, images, status, .. } = &item.body else { anyhow::bail!("missing message") };
            assert_eq!(status, if matches!(text.as_str(), "read" | "failed") { text.as_str() } else { "uncertain" });
            assert_eq!(images.len(), 1);
            assert_eq!(threads.store.image(images[0])?, Some(("image/png".into(), text.as_bytes().to_vec())));
        }
    }
    Ok(())
}

#[tokio::test]
async fn malformed_history_does_not_block_recovery_of_valid_messages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let folder = dir.path().to_string_lossy();
    let threads = Threads::new(Store::open(&db)?)?;
    threads.trust(&folder)?;
    let broken = threads.create(&folder, None, None, false, "broken").await?.id;
    let healthy = threads.create(&folder, None, None, false, "healthy").await?.id;
    for id in [&broken, &healthy] {
        let body = Body::User { uuid: uuid::Uuid::now_v7().to_string(), text: "saved".into(), images: vec![], status: "sending".into() };
        assert!(threads.store.take_message(id, &mut Item { id: 0, ts: 1, body }, &[])?);
    }
    drop(threads);
    // Simulate a database from before the pending-message index was introduced.
    let conn = rusqlite::Connection::open(&db)?;
    conn.execute_batch("DROP INDEX IF EXISTS pending_messages")?;
    conn.execute("INSERT INTO items (thread, data) VALUES (?1, 'broken JSON')", [&broken])?;
    drop(conn);

    for _ in 0..2 {
        let threads = Threads::new(Store::open(&db)?)?;
        let list = threads.list().await;
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|t| t.unsent == 1));
        let (_, items) = threads.read(&healthy).await?;
        assert!(matches!(&items[..], [Item { body: Body::User { status, .. }, .. }] if status == "uncertain"));
        assert!(threads.read(&broken).await.is_err(), "do not silently discard damaged history");
    }
    Ok(())
}

#[tokio::test]
async fn recovered_messages_can_be_withdrawn_or_sent_again() -> Result<()> {
    // Limit the fake engine setting to a child process running this test only.
    let fake = std::ffi::OsStr::new(env!("CARGO_BIN_EXE_fake_claude"));
    if std::env::var_os("STYR_CLAUDE").as_deref() != Some(fake) {
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "recovered_messages_can_be_withdrawn_or_sent_again"])
            .env("STYR_CLAUDE", fake)
            .env("FAKE_PACE", "1")
            .status()?;
        anyhow::ensure!(status.success(), "isolated recovery test failed: {status}");
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let folder = dir.path().to_string_lossy();
    let before = Threads::new(Store::open(&db)?)?;
    before.trust(&folder)?;
    let id = before.create(&folder, None, None, false, "retry").await?.id;
    let take = uuid::Uuid::now_v7().to_string();
    let retry = uuid::Uuid::now_v7().to_string();
    for (uuid, status, text) in [(&take, "queued", "remove"), (&retry, "sending", "retry once")] {
        let body = Body::User { uuid: uuid.clone(), text: text.into(), images: vec![], status: status.into() };
        assert!(before.store.take_message(&id, &mut Item { id: 0, ts: 1, body }, &[])?);
    }
    drop(before);
    let threads = Threads::new(Store::open(&db)?)?;
    threads.withdraw(&id, &take).await?;
    assert_eq!(threads.list().await[0].unsent, 1);
    assert!(!threads.has_engine(&id).await);
    assert!(threads.again(&id, &retry).await.is_err());
    assert!(!threads.has_engine(&id).await);
    threads.retry(&id, &retry, true).await?;
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while threads.list().await[0].state == State::Working {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await?;
    let (_, items) = threads.read(&id).await?;
    threads.shut_down().await;
    assert_eq!(threads.list().await[0].unsent, 0);
    let users: Vec<_> = items.iter().filter(|i| matches!(i.body, Body::User { .. })).collect();
    assert_eq!(users.len(), 1);
    assert!(matches!(&users[0].body, Body::User { uuid, text, status, .. }
        if uuid != &retry && text == "retry once" && status == "read"));
    assert!(items.iter().any(|i| matches!(&i.body, Body::Text { text, .. } if text.contains("retry once"))));
    Ok(())
}
