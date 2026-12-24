//! A test that starts the whole program takes it along when it ends, however it ends. Killed or terminated, it runs no
//! destructors, so `kill_on_drop` is not enough. Only Linux: the others have no such help from the system.
#![cfg(target_os = "linux")]
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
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

// A pidfd stays bound to the same process, even after its numeric PID is reused.
// Stable Rust does not yet expose pidfds for arbitrary descendants.
unsafe extern "C" {
    fn pidfd_open(pid: i32, flags: u32) -> i32;
    fn pidfd_send_signal(fd: i32, signal: i32, info: *const std::ffi::c_void, flags: u32) -> i32;
}

struct Pinned {
    process: Process,
    fd: OwnedFd,
}

impl Pinned {
    fn child(process: Process, parent: u32) -> Result<Self> {
        // SAFETY: integer arguments only. Open before validating the live parent and start time.
        let raw = unsafe { pidfd_open(process.pid.try_into()?, 0) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error()).context("cannot pin child for safe cleanup");
        }
        // SAFETY: the successful call returned a new descriptor owned only here.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let live = Process::find(process.pid).context("child disappeared during verification")?;
        ensure!(live.parent == parent && process.parent == parent, "wrong parent for child {}", process.pid);
        ensure!(live.began == process.began, "wrong start time for child {}", process.pid);
        Ok(Self { process, fd })
    }

    fn signal(&self, number: i32) -> Result<()> {
        // SAFETY: the descriptor stays open for this call and a null info requests the default signal data.
        if unsafe { pidfd_send_signal(self.fd.as_raw_fd(), number, std::ptr::null(), 0) } < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
}

struct Owned(Vec<Pinned>);

impl Owned {
    fn watch(server: Process, parent: u32, children: impl FnOnce(&Process) -> Result<Vec<Process>>) -> Result<Self> {
        let mut owned = Self(vec![Pinned::child(server, parent)?]);
        let agents = children(&server)?;
        ensure!(!agents.is_empty(), "no fake agent under {server:?}");
        for agent in agents {
            let child = Pinned::child(agent, server.pid)?;
            owned.0[0].signal(0).context("server ended while checking its children")?;
            owned.0.push(child);
        }
        Ok(owned)
    }

    fn remaining(&self) -> impl Iterator<Item = Process> + '_ {
        self.0.iter().map(|child| child.process).filter(Process::runs)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        for child in &self.0 {
            // Already exited is normal. Never fall back to a numeric PID.
            child.signal(9).ok();
        }
    }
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
    // Stay alive so Linux parent death cannot hide a missing kill_on_drop.
    let child = Process::find(server.id().context("missing server")?).context("server already gone")?;
    drop(server);
    let stopped = until("server drop", async || (!child.runs()).then_some(()));
    tokio::time::timeout(Duration::from_secs(3), stopped).await.context("dropping the server handle did not stop it")??;
    Ok(())
}

/// Runs `own` in a process of its own, ends it with `end`, and checks that everything it started is gone.
async fn nothing_is_left(test: &str, end: impl FnOnce(&Path, &Pinned) -> Result<()>, ended: impl FnOnce(ExitStatus) -> bool) -> Result<()> {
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
    let owned = Owned::watch(server, pid, Process::children)?;
    let owner_ref = Pinned::child(Process::find(pid).context("owner ended")?, std::process::id())?;
    end(dir, &owner_ref)?;
    let status = tokio::time::timeout(Duration::from_secs(15), owner.wait()).await.context("the owner goes on")??;
    ensure!(ended(status), "ended in another way: {status}");
    let gone = until("all have ended", async || owned.remaining().next().is_none().then_some(()));
    let gone = tokio::time::timeout(Duration::from_secs(5), gone).await;
    let left: Vec<_> = owned.remaining().collect();
    ensure!(gone.is_ok() && left.is_empty(), "still running: {left:?}");
    Ok(())
}

#[tokio::test]
async fn nothing_is_left_by_a_test_that_is_done() -> Result<()> {
    let end = |dir: &Path, _: &Pinned| Ok(std::fs::write(dir.join("end"), "done")?);
    nothing_is_left("nothing_is_left_by_a_test_that_is_done", end, |s| s.success()).await
}

#[tokio::test]
async fn nothing_is_left_by_a_test_that_fails() -> Result<()> {
    let end = |dir: &Path, _: &Pinned| Ok(std::fs::write(dir.join("end"), "panic")?);
    nothing_is_left("nothing_is_left_by_a_test_that_fails", end, |s| s.code() == Some(101)).await
}

#[tokio::test]
async fn nothing_is_left_by_a_test_that_is_cancelled() -> Result<()> {
    nothing_is_left("nothing_is_left_by_a_test_that_is_cancelled", |_, owner| owner.signal(15), |s| s.signal() == Some(15)).await
}

#[tokio::test]
async fn nothing_is_left_by_a_test_that_is_killed() -> Result<()> {
    nothing_is_left("nothing_is_left_by_a_test_that_is_killed", |_, owner| owner.signal(9), |s| s.signal() == Some(9)).await
}

/// No parent-death signal or server handle can help while this child is still held by the test.
#[tokio::test]
async fn cleanup_is_armed_before_agent_checks() -> Result<()> {
    for empty in [true, false] {
        let mut child = tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn()?;
        let server = Process::find(child.id().context("pid")?).context("missing child")?;
        let result =
            Owned::watch(server, std::process::id(), |_| if empty { Ok(vec![]) } else { anyhow::bail!("injected enumeration failure") });
        ensure!(result.is_err());
        let status = tokio::time::timeout(Duration::from_secs(3), child.wait()).await??;
        ensure!(status.signal() == Some(9));
    }
    Ok(())
}

#[tokio::test]
async fn wrong_parent_or_start_cannot_arm_cleanup() -> Result<()> {
    let mut child = tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn()?;
    let server = Process::find(child.id().context("pid")?).context("missing child")?;
    let unexpected = |_: &Process| -> Result<Vec<Process>> { panic!("ownership must be checked first") };
    // Only one of the recorded and live parents should disagree with the expected parent at a time.
    let changed = Process { parent: server.pid, ..server };
    for parent in [std::process::id(), server.pid] {
        let wrong_parent = Owned::watch(changed, parent, unexpected).err().context("accepted wrong parent")?;
        assert_eq!(wrong_parent.to_string(), format!("wrong parent for child {}", server.pid));
    }
    let stale = Process { began: server.began + 1, ..server };
    let wrong_start = Owned::watch(stale, std::process::id(), unexpected).err().context("accepted wrong start time")?;
    assert_eq!(wrong_start.to_string(), format!("wrong start time for child {}", server.pid));
    ensure!(server.runs());
    child.kill().await?;
    Ok(())
}

/// Model PID reuse without racing the kernel. Even if every saved numeric field now identifies a
/// live replacement, cleanup must only use the original (already dead) process handle.
#[tokio::test]
async fn stale_handle_cannot_signal_a_replacement() -> Result<()> {
    let mut original = tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn()?;
    let first = Process::find(original.id().context("pid")?).context("missing original")?;
    let mut pinned = Pinned::child(first, std::process::id())?;
    original.kill().await?;

    let mut other = tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn()?;
    pinned.process = Process::find(other.id().context("pid")?).context("missing replacement")?;
    drop(Owned(vec![pinned]));
    ensure!(tokio::time::timeout(Duration::from_millis(150), other.wait()).await.is_err(), "replacement was stopped");
    other.kill().await?;
    Ok(())
}
