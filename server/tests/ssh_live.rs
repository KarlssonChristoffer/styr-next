//! Opt-in SSH checks use a disposable Git folder and a private database, without a listener.
use anyhow::{Result, ensure};
use std::time::Duration;
use styrd::{
    model::{Body, State},
    store::Store,
    threads::Threads,
};

#[tokio::test]
#[ignore = "requires an approved scratch SSH address without Claude Code"]
async fn missing_remote_agent_survives_restart_without_replay() -> Result<()> {
    let cwd = std::env::var("STYR_TEST_SSH")?;
    ensure!(cwd.starts_with("ssh://") && std::env::var_os("STYR_CLAUDE").is_none());
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.db");
    let hub = Threads::new(Store::open(&db)?)?;
    hub.trust(&cwd)?;
    let thread = hub.create(&cwd, None, None, false, "trial").await?;
    let uuid = uuid::Uuid::now_v7().to_string();
    let prompt = "Do not use tools. Reply only pear.";
    hub.send(&thread.id, &uuid, prompt, vec![]).await?;
    tokio::time::timeout(Duration::from_secs(30), async {
        while hub.list().await[0].state == State::Working {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    hub.shut_down().await;
    drop(hub);

    let restored = Threads::new(Store::open(&db)?)?;
    restored.send(&thread.id, &uuid, prompt, vec![]).await?;
    let t = restored.list().await.remove(0);
    let (_, items) = restored.read(&thread.id).await?;
    ensure!(t.cwd == cwd && t.state == State::Failed && t.session.is_none());
    ensure!(t.unsent == 1 && items.iter().filter(|i| matches!(i.body, Body::Turn { .. })).count() == 1);
    ensure!(t.error.as_deref().is_some_and(|s| s.contains("hittar inte claude")));
    Ok(())
}
