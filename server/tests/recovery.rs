//! Exercise a cold backup through the real store, without a listener or an agent.
use anyhow::Result;
use std::fs;
use std::path::Path;
use styrd::model::{Body, Item, Thread};
use styrd::store::Store;

fn copy_home(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir(to)?;
    for file in fs::read_dir(from)? {
        let file = file?;
        fs::copy(file.path(), to.join(file.file_name()))?;
    }
    Ok(())
}

#[test]
fn cold_restore_preserves_last_message_and_picture() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("home");
    let backup = root.path().join("backup");
    let restored = root.path().join("restored");
    fs::create_dir(&home)?;
    {
        let store = Store::open(&home.join("styr.db"))?;
        let thread: Thread = serde_json::from_value(serde_json::json!({
            "id": "test", "title": "Synthetic", "cwd": "scratch", "state": "idle",
            "created": 1, "updated": 2, "archived": false, "unread": true
        }))?;
        store.save_thread(&thread)?;
        let image = store.add_image("image/png", b"sample")?;
        let mut item = Item {
            id: 0,
            ts: 2,
            body: Body::User { uuid: "receipt".into(), text: "last message".into(), images: vec![image], status: "read".into() },
        };
        store.add_item(&thread.id, &mut item)?;
    }
    copy_home(&home, &backup)?;
    copy_home(&backup, &restored)?;
    let store = Store::open(&restored.join("styr.db"))?;
    let threads = store.threads()?;
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].id, "test");
    let items = store.items(&threads[0].id)?;
    let [Item { body: Body::User { text, images, .. }, .. }] = items.as_slice() else {
        anyhow::bail!("expected one restored user message");
    };
    assert_eq!(text, "last message");
    assert_eq!(images.len(), 1);
    assert_eq!(store.image(images[0])?, Some(("image/png".into(), b"sample".to_vec())));
    Ok(())
}

/// A second open request can reach disk before the thread changes from idle to waiting.
#[tokio::test]
async fn an_open_question_does_not_hide_an_earlier_unconfirmed_answer() -> Result<()> {
    for cwd in ["scratch", "ssh://example.invalid/tmp"] {
        let root = tempfile::tempdir()?;
        let path = root.path().join("styr.db");
        let store = Store::open(&path)?;
        let thread: Thread = serde_json::from_value(serde_json::json!({
            "id": "test", "title": "Synthetic", "cwd": cwd, "state": "idle", "answer_unconfirmed": true,
            "created": 1, "updated": 2, "archived": false, "unread": false
        }))?;
        store.save_thread(&thread)?;
        for (request, status, answer) in [("first", "denied", Some(serde_json::json!({"choice":"deny"}))), ("second", "open", None)] {
            let body = Body::Ask {
                request: request.into(),
                tool_id: None,
                what: "tool".into(),
                tool: "Bash".into(),
                input: serde_json::json!({}),
                rules: vec![],
                reason: None,
                status: status.into(),
                answer,
            };
            store.add_item(&thread.id, &mut Item { id: 0, ts: 2, body })?;
        }
        drop(store);
        for _ in 0..2 {
            let hub = styrd::threads::Threads::new(Store::open(&path)?)?;
            let (_, items) = hub.read(&thread.id).await?;
            assert_eq!(items.len(), 3);
            assert!(matches!(&items[0].body, Body::Ask { status, answer: Some(a), .. } if status == "denied" && a["choice"] == "deny"));
            assert!(matches!(&items[1].body, Body::Ask { status, answer: None, .. } if status == "gone"));
            let Body::Note { text } = &items[2].body else { anyhow::bail!("missing recovery note") };
            assert!(text.contains("interrupted") && text.contains("your answer"), "{text}");
            assert_eq!(text.contains("SSH"), cwd.starts_with("ssh://"));
        }
    }
    Ok(())
}
