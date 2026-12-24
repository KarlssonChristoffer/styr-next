//! Remote locations must survive storage without looking like local paths.
use anyhow::Result;
use styrd::{store::Store, threads::Threads};

#[tokio::test]
async fn remote_folder_survives_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let cwd = "ssh://dev-box/tmp/Åsa's project";
    let threads = Threads::new(Store::open(&db)?)?;
    threads.create(cwd, None, None, "test").await?;
    drop(threads);
    let restored = Threads::new(Store::open(&db)?)?;
    assert_eq!(restored.list().await[0].cwd, cwd);
    Ok(())
}
