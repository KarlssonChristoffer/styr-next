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
    // Only a failed message can be sent again or taken back, and `unsent` is what puts a resting thread under Min tur.
    assert_eq!(mine, [(uuid, "keep me", "failed")], "unsent={}, state={:?}", thread.unsent, thread.state);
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
            assert_eq!(status, if text == "read" { "read" } else { "failed" });
            assert_eq!(images.len(), 1);
            assert_eq!(threads.store.image(images[0])?, Some(("image/png".into(), text.as_bytes().to_vec())));
        }
    }
    Ok(())
}
