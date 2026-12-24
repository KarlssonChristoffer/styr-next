//! A manual retry must never leave two sendable copies. A missing scratch folder prevents any engine from starting.
use anyhow::Result;
use rusqlite::Connection;
use styrd::{
    model::{Body, Image, Item},
    store::Store,
    threads::Threads,
};

#[tokio::test]
async fn retry_replaces_the_original_and_its_receipt_atomically() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("retry.db");
    let folder = tempfile::tempdir()?;
    let cwd = folder.path().to_string_lossy();
    let hub = Threads::new(Store::open(&db)?)?;
    hub.trust(&cwd)?;
    let id = hub.create(&cwd, None, None, false, "retry").await?.id;
    folder.close()?;
    let uuid = uuid::Uuid::new_v4().to_string();
    let body = Body::User { uuid: uuid.clone(), text: "once".into(), images: vec![], status: "sending".into() };
    let mut original = Item { id: 0, ts: 1, body };
    let image = Image { media: "image/png".into(), bytes: vec![7, 8] };
    assert!(hub.store.take_message(&id, &mut original, &[image])?);
    drop(hub);

    let hub = Threads::new(Store::open(&db)?)?;
    let mut events = hub.listen();
    let sql = Connection::open(&db)?;
    sql.execute_batch("CREATE TRIGGER reject_delete BEFORE DELETE ON items BEGIN SELECT RAISE(ABORT, 'retry interrupted'); END;")?;
    assert!(hub.again(&id, &uuid).await.expect_err("needs confirmation").to_string().contains("Delivery uncertain"));
    let result = hub.retry(&id, &uuid, true).await;
    drop(hub);

    let hub = Threads::new(Store::open(&db)?)?;
    assert_eq!(hub.store.unsent(&id)?, 1, "only the original may be offered after a failed retry");
    assert!(format!("{:#}", result.expect_err("delete trigger")).contains("retry interrupted"));
    assert!(events.try_recv().is_err());
    assert_eq!(hub.read(&id).await?.1[0].id, original.id);
    assert_eq!(sql.query_row("SELECT count(*) FROM sent", [], |row| row.get::<_, i64>(0))?, 1);
    assert_eq!(sql.query_row("SELECT count(*) FROM images", [], |row| row.get::<_, i64>(0))?, 1);
    sql.execute_batch("DROP TRIGGER reject_delete")?;

    // The replacement commits but its agent cannot start. Only that replacement may be retried.
    hub.retry(&id, &uuid, true).await?;
    assert!(hub.again(&id, &uuid).await.is_err());
    drop(hub);
    let hub = Threads::new(Store::open(&db)?)?;
    assert_eq!(hub.store.unsent(&id)?, 1);
    assert_eq!(sql.query_row("SELECT count(*) FROM sent", [], |row| row.get::<_, i64>(0))?, 2);
    assert_eq!(sql.query_row("SELECT count(*) FROM images", [], |row| row.get::<_, i64>(0))?, 1);
    let (_, items) = hub.read(&id).await?;
    let messages: Vec<_> = items.iter().filter(|item| matches!(item.body, Body::User { .. })).collect();
    assert_eq!(messages.len(), 1);
    let Body::User { uuid: new, text, images, status } = &messages[0].body else { unreachable!() };
    assert_ne!(new, &uuid);
    assert_eq!(text, "once");
    // The original may have been read, however the retry ended.
    assert_eq!(status, "uncertain");
    assert_eq!(images.len(), 1);
    assert_eq!(hub.store.image(images[0])?, Some(("image/png".into(), vec![7, 8])));
    Ok(())
}
