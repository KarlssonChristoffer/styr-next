//! Remote locations must survive storage without looking like local paths.
use anyhow::Result;
use styrd::{store::Store, threads::Threads};

#[tokio::test]
async fn remote_folder_survives_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let cwd = "ssh://dev-box/tmp/Åsa's project";
    let threads = Threads::new(Store::open(&db)?)?;
    threads.trust(cwd)?;
    threads.create(cwd, None, None, false, "test").await?;
    assert!(threads.create(cwd, None, None, true, "test").await.is_err());
    drop(threads);
    let restored = Threads::new(Store::open(&db)?)?;
    assert_eq!(restored.list().await[0].cwd, cwd);
    Ok(())
}

#[tokio::test]
async fn remote_requires_its_own_approval() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let threads = Threads::new(Store::open(&dir.path().join("test.db"))?)?;
    threads.trust(&dir.path().to_string_lossy())?;
    threads.trust("ssh://other/tmp/project")?;
    threads.trust("ssh://dev-box/tmp")?;
    assert!(!threads.trusts("ssh://dev-box/tmp/project")?);
    assert!(threads.create("ssh://dev-box/tmp/project", None, None, false, "test").await.is_err());
    Ok(())
}
