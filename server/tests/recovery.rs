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
