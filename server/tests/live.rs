//! Explicit, paid local smoke test. No network listener, real projects or transcript output.
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};
use styrd::{
    model::{Body, State},
    store::Store,
    threads::Threads,
};

#[tokio::test]
#[ignore = "uses the signed-in local Claude Code for two turns"]
async fn local_agent_resumes_in_a_working_copy() -> Result<()> {
    ensure!(std::env::var_os("STYR_CLAUDE").is_none(), "remove the agent override first");
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    for args in [
        vec!["init", "-q", "-b", "main"],
        vec!["-c", "user.name=Trial", "-c", "user.email=trial@example.invalid", "commit", "-q", "--allow-empty", "-m", "Start"],
    ] {
        ensure!(std::process::Command::new("git").args(args).current_dir(&project).output()?.status.success(), "scratch git failed");
    }
    let db = dir.path().join("test.db");
    let cwd = project.to_string_lossy();
    let mut hub = Threads::new(Store::open(&db)?)?;
    hub.trust(&cwd)?;
    let thread = hub.create(&cwd, None, None, true, "trial").await?;
    let mut copy = String::new();
    for (index, prompt) in
        ["Do not use tools. Remember the word fikonbro. Reply only fikonbro.", "No tools. Repeat only the word I asked you to remember."]
            .iter()
            .enumerate()
    {
        let start = Instant::now();
        hub.send(&thread.id, &uuid::Uuid::now_v7().to_string(), prompt, vec![]).await?;
        loop {
            let t = hub.list().await.remove(0);
            if t.state == State::Idle {
                let (_, items) = hub.read(&thread.id).await?;
                let answers =
                    items.iter().filter(|i| matches!(&i.body,Body::Text{text,..} if text.to_lowercase().contains("fikonbro"))).count();
                ensure!(answers == index + 1, "unexpected answer count");
                ensure!(
                    std::path::Path::new(&t.cwd).canonicalize()?.starts_with(project.canonicalize()?.join(".claude").join("worktrees")),
                    "worktree missing"
                );
                if index == 0 {
                    copy = t.cwd;
                } else {
                    ensure!(copy == t.cwd, "worktree changed");
                }
                println!("turn {} confirmed in {} ms", index + 1, start.elapsed().as_millis());
                break;
            }
            if t.state != State::Working || start.elapsed() > Duration::from_secs(90) {
                let state = t.state;
                hub.shut_down().await;
                anyhow::bail!("real trial stopped in {state:?}");
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        hub.shut_down().await;
        drop(hub);
        tokio::time::sleep(Duration::from_millis(700)).await;
        hub = Threads::new(Store::open(&db)?)?;
    }
    Ok(())
}
