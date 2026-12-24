//! A test that starts the whole program takes it along when it ends, however it ends. Killed or terminated, it runs no
//! destructors, so `kill_on_drop` is not enough. Only Linux: the others have no such help from the system.
#![cfg(target_os = "linux")]
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::time::Duration;

/// Tells the test, started again as a process of its own, where to work. Then it is the one that ends.
const OWNER: &str = "STYR_TEST_OWNER";

/// A process, and when it started, so that a number used again is not taken for the same one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Process {
    pid: u32,
    parent: u32,
    began: u64,
}

impl Process {
    /// None when it has ended, also when nobody has asked how.
    fn find(pid: u32) -> Option<Self> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // Its name comes first, in parentheses, and can hold anything.
        let rest: Vec<_> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        (!["Z", "X"].contains(rest.first()?)).then_some(())?;
        Some(Self { pid, parent: rest.get(1)?.parse().ok()?, began: rest.get(19)?.parse().ok()? })
    }

    fn children(&self) -> Result<Vec<Self>> {
        let pids = std::fs::read_dir("/proc")?.filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok());
        Ok(pids.filter_map(Self::find).filter(|p| p.parent == self.pid).collect())
    }

    /// Its parent changes when that one ends, so only the start is compared.
    fn runs(&self) -> bool {
        Self::find(self.pid).is_some_and(|now| now.began == self.began)
    }
}

/// Ends what is left when a check fails, so a failure here leaves nothing running either.
struct Owned(Vec<Process>);

impl Drop for Owned {
    fn drop(&mut self) {
        for left in self.0.iter().filter(|p| p.runs()) {
            signal("KILL", left.pid).ok();
        }
    }
}

fn signal(name: &str, pid: u32) -> Result<()> {
    ensure!(Command::new("kill").args([&format!("-{name}"), "--", &pid.to_string()]).status()?.success(), "kill -{name}");
    Ok(())
}

async fn until<T>(what: &str, get: impl AsyncFn() -> Option<T>) -> Result<T> {
    for _ in 0..1500 {
        if let Some(got) = get().await {
            return Ok(got);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    anyhow::bail!("never: {what}")
}

/// Starts the server, with an agent in the middle of a step that does not end by itself, and then ends as told.
async fn own(dir: &Path) -> Result<()> {
    let home = dir.join("home");
    let server = common::styrd()
        .env("STYR_HOME", &home)
        .env("HOME", dir)
        .env("USERPROFILE", dir)
        .env("STYR_PORT", "0")
        .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
        .env("FAKE_PACE", "1")
        .env_remove("FAKE_COPY")
        .env_remove("STYR_DEV_ORIGIN")
        .spawn()?;
    let port: u16 = until("the server", async || std::fs::read_to_string(home.join("port")).ok()?.parse().ok()).await?;
    let token = std::fs::read_to_string(home.join("token"))?;
    let http = reqwest::Client::builder().no_proxy().build()?;
    let at = |path: &str| format!("http://127.0.0.1:{port}{path}");
    let new = json!({ "cwd": dir, "text": "långsamt", "uuid": uuid::Uuid::new_v4().to_string() });
    for (path, body) in [("/api/trust", json!({ "cwd": dir })), ("/api/threads", new)] {
        http.post(at(path)).bearer_auth(&token).json(&body).send().await?.error_for_status()?;
    }
    until("the tool runs", async || {
        let state: Value = http.get(at("/api/state")).bearer_auth(&token).send().await.ok()?.json().await.ok()?;
        state["threads"][0]["activity"]["tool"]["input"].is_object().then_some(())
    })
    .await?;
    std::fs::write(dir.join("server.new"), server.id().context("pid")?.to_string())?;
    std::fs::rename(dir.join("server.new"), dir.join("server"))?;
    let how = until("told how to end", async || std::fs::read_to_string(dir.join("end")).ok().filter(|h| !h.is_empty())).await?;
    assert!(how != "panic", "fails as told");
    Ok(())
}

/// Runs `own` in a process of its own, ends it with `end`, and checks that everything it started is gone.
async fn nothing_is_left(test: &str, end: impl FnOnce(&Path, u32) -> Result<()>, ended: impl FnOnce(ExitStatus) -> bool) -> Result<()> {
    if let Some(dir) = std::env::var_os(OWNER) {
        return own(Path::new(&dir)).await;
    }
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let mut owner = Command::new(std::env::current_exe()?);
    owner.args(["--exact", test, "--nocapture"]).env(OWNER, dir);
    // Its verdict is not ours: one of them is meant to fail. What went wrong is on stderr.
    owner.stdout(std::process::Stdio::null());
    common::end_with_us(&mut owner);
    let mut owner = tokio::process::Command::from(owner).kill_on_drop(true).spawn()?;
    let pid = owner.id().context("pid")?;
    let ready = async || std::fs::read_to_string(dir.join("server")).ok()?.parse().ok();
    let server = tokio::select! {
        found = until("the owner is ready", ready) => Process::find(found?).context("the server has ended")?,
        status = owner.wait() => anyhow::bail!("the owner ended too early: {}", status?),
    };
    // Owned signals surviving processes on drop, including when a later assertion fails.
    ensure!(server.parent == pid, "test process {pid} is not the owner of {server:?}");
    let agents = server.children()?;
    ensure!(!agents.is_empty(), "no fake agent under {server:?}");
    let owned = Owned([vec![server], agents].concat());

    end(dir, pid)?;
    let status = tokio::time::timeout(Duration::from_secs(15), owner.wait()).await.context("the owner goes on")??;
    ensure!(ended(status), "ended in another way: {status}");
    let gone = until("all have ended", async || (!owned.0.iter().any(Process::runs)).then_some(()));
    let gone = tokio::time::timeout(Duration::from_secs(5), gone).await;
    let left: Vec<_> = owned.0.iter().filter(|p| p.runs()).collect();
    ensure!(gone.is_ok() && left.is_empty(), "still running, the server first: {left:?} of {:?}", owned.0);
    Ok(())
}

#[tokio::test]
async fn nothing_is_left_by_a_test_that_is_done() -> Result<()> {
    let end = |dir: &Path, _| Ok(std::fs::write(dir.join("end"), "done")?);
    nothing_is_left("nothing_is_left_by_a_test_that_is_done", end, |s| s.success()).await
}

#[tokio::test]
async fn nothing_is_left_by_a_test_that_fails() -> Result<()> {
    let end = |dir: &Path, _| Ok(std::fs::write(dir.join("end"), "panic")?);
    nothing_is_left("nothing_is_left_by_a_test_that_fails", end, |s| s.code() == Some(101)).await
}

#[tokio::test]
async fn nothing_is_left_by_a_test_that_is_cancelled() -> Result<()> {
    nothing_is_left("nothing_is_left_by_a_test_that_is_cancelled", |_, pid| signal("TERM", pid), |s| s.signal() == Some(15)).await
}

#[tokio::test]
async fn nothing_is_left_by_a_test_that_is_killed() -> Result<()> {
    nothing_is_left("nothing_is_left_by_a_test_that_is_killed", |_, pid| signal("KILL", pid), |s| s.signal() == Some(9)).await
}
