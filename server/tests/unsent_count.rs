//! The count of unsent messages must match the rows after a server died between saving the two. No listener, no agent.
use anyhow::Result;
use std::path::Path;
use styrd::model::{Body, Item, State, Thread};
use styrd::store::Store;
use styrd::threads::Threads;

/// What the list says, what is on disk for it, and the whole history.
#[derive(PartialEq, Debug)]
struct Met {
    listed: usize,
    saved: usize,
    state: State,
    engine: bool,
    items: serde_json::Value,
}

/// Opens the same file again, as a restart does. The folder is never trusted, so nothing here could start a real agent.
async fn restarted(db: &Path, id: &str) -> Result<Met> {
    let threads = Threads::new(Store::open(db)?)?;
    let thread = threads.list().await.remove(0);
    let (_, items) = threads.read(id).await?;
    let saved = threads.store.threads()?.remove(0).unsent;
    let engine = threads.has_engine(id).await;
    Ok(Met { listed: thread.unsent, saved, state: thread.state, engine, items: serde_json::to_value(items)? })
}

/// Leaves an idle thread with one failed message, lets `interrupt` make the disk disagree with itself, and starts Styr twice.
/// `left` says whether the message is still there afterwards.
async fn restart_after(left: bool, interrupt: impl FnOnce(&Store, i64) -> Result<()>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let store = Store::open(&db)?;
    let id = "test".to_string();
    let thread: Thread = serde_json::from_value(serde_json::json!({
        "id": id, "title": "test", "cwd": dir.path(), "state": "idle",
        "created": 1, "updated": 1, "archived": false, "unread": false
    }))?;
    store.save_thread(&thread)?;
    let uuid = uuid::Uuid::now_v7().to_string();
    let body = Body::User { uuid, text: "keep me".into(), images: vec![], status: "failed".into() };
    let mut item = Item { id: 0, ts: 1, body };
    assert!(store.take_message(&id, &mut item, &[])?);
    interrupt(&store, item.id)?;
    drop(store);

    let first = restarted(&db, &id).await?;
    let second = restarted(&db, &id).await?;

    // Exactly the rows that were on disk: nothing sent again, nothing added, nothing brought back.
    let rows = if left { vec![item] } else { vec![] };
    let expected = || -> Result<Met> {
        let items = serde_json::to_value(&rows)?;
        Ok(Met { listed: rows.len(), saved: rows.len(), state: State::Idle, engine: false, items })
    };
    assert_eq!((first, second), (expected()?, expected()?), "(first restart, second restart)");
    Ok(())
}

/// Died after the message was saved as failed, before the thread's count was.
#[tokio::test]
async fn a_failed_message_the_count_missed_is_counted_after_a_restart() -> Result<()> {
    restart_after(true, |store, _| {
        assert_eq!(store.threads()?[0].unsent, 0, "the interrupted state");
        Ok(())
    })
    .await
}

/// Died after a withdrawn message was deleted, before the thread's count was saved.
#[tokio::test]
async fn a_withdrawn_message_is_not_counted_after_a_restart() -> Result<()> {
    restart_after(false, |store, item| {
        let mut thread = store.threads()?.remove(0);
        thread.unsent = 1;
        store.save_thread(&thread)?;
        store.delete_item(item)
    })
    .await
}
