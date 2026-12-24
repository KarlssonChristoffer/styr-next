//! A permission nobody answered must not be answerable after the server restarts. No listener: the threads are driven directly.
use anyhow::{Context, Result};
use std::sync::Arc;
use std::time::Duration;
use styrd::model::{Body, Item, State, Thread};
use styrd::{store::Store, threads::Threads};

/// Waits until the thread looks right.
async fn until(threads: &Threads, ok: impl Fn(&Thread, &[Item]) -> bool) -> Result<(Thread, Vec<Item>)> {
    for _ in 0..400 {
        let thread = threads.list().await.pop().context("no thread")?;
        let items = threads.read(&thread.id).await?.1;
        if ok(&thread, &items) {
            return Ok((thread, items));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    anyhow::bail!("timed out waiting for the expected thread state")
}

/// The one permission asked in the thread, as (request, status).
fn ask(items: &[Item]) -> Option<(&str, &str)> {
    items.iter().find_map(|i| match &i.body {
        Body::Ask { request, status, .. } => Some((request.as_str(), status.as_str())),
        _ => None,
    })
}

async fn refused(threads: &Arc<Threads>, thread: &str, request: &str) {
    for choice in ["allow", "allow_thread", "deny"] {
        assert!(threads.answer(thread, request, choice, None, None).await.is_err(), "{choice} was taken after the restart");
    }
}

#[test]
fn an_unanswered_permission_cannot_be_answered_after_a_restart() -> Result<()> {
    // Re-run this dedicated test binary with a private environment. The test harness itself can have other threads.
    let fake = std::ffi::OsStr::new(env!("CARGO_BIN_EXE_fake_claude"));
    if std::env::var_os("STYR_CLAUDE").as_deref() != Some(fake) || std::env::var("FAKE_PACE").as_deref() != Ok("1") {
        let status = std::process::Command::new(std::env::current_exe()?).env("STYR_CLAUDE", fake).env("FAKE_PACE", "1").status()?;
        anyhow::ensure!(status.success(), "isolated restart test failed: {status}");
        return Ok(());
    }
    tokio::runtime::Runtime::new()?.block_on(async {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("styr.db");
        let cwd = dir.path().to_string_lossy();

        let before = Threads::new(Store::open(&db)?)?;
        before.trust(&cwd)?;
        let id = before.create(&cwd, None, None, false, "lov").await?.id;
        before.send(&id, &uuid::Uuid::new_v4().to_string(), "lov", vec![]).await?;
        let (waiting, items) = until(&before, |t, i| t.state == State::NeedsYou && ask(i).is_some()).await?;
        let (request, status) = ask(&items).context("no permission")?;
        assert_eq!(status, "open");
        assert!(waiting.session.as_ref().is_some_and(|id| !id.is_empty()), "missing session before restart");
        let request = request.to_string();
        before.shut_down().await;
        drop(before);

        let after = Threads::new(Store::open(&db)?)?;
        let thread = after.list().await.pop().context("the thread is gone")?;
        assert_eq!((thread.state, &thread.wants), (State::Failed, &None));
        assert_eq!(ask(&after.read(&id).await?.1), Some((request.as_str(), "gone")));
        refused(&after, &id, &request).await;
        assert!(!after.has_engine(&id).await, "a late answer started the agent");

        // With an engine running again on the same talk, the old yes still reaches nobody.
        after.send(&id, &uuid::Uuid::new_v4().to_string(), "vidare", vec![]).await?;
        assert!(after.has_engine(&id).await);
        refused(&after, &id, &request).await;
        let (thread, items) =
            until(&after, |t, i| t.state == State::Idle && matches!(i.last(), Some(Item { body: Body::Turn { .. }, .. }))).await?;
        assert_eq!(thread.session, waiting.session);
        assert_eq!(ask(&items), Some((request.as_str(), "gone")));
        after.shut_down().await;
        Ok(())
    })
}
