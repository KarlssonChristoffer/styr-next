//! A thread in a separate copy, when its agent goes away before it has told where the copy is. The whole program, with a fake
//! agent and real Git, on a loopback port and a data folder of its own.
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

struct Styr {
    process: tokio::process::Child,
    http: reqwest::Client,
    port: u16,
    token: String,
}

impl Styr {
    /// `how` far the agent gets with a copy; see `FAKE_COPY` in the fake agent. Empty is all the way.
    async fn start(dir: &Path, how: &str) -> Result<Self> {
        let home = dir.join("home");
        // The one before this may have been killed and left its port behind.
        std::fs::remove_file(home.join("port")).ok();
        let agent = if how == "missing" { dir.join("missing-agent") } else { PathBuf::from(env!("CARGO_BIN_EXE_fake_claude")) };
        let process = common::styrd()
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", agent)
            .env("FAKE_COPY", how)
            .env_remove("STYR_DEV_ORIGIN")
            .spawn()?;
        let port = until("the server", async || std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok())).await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let styr = Self { process, http: reqwest::Client::builder().no_proxy().build()?, port, token };
        styr.post("/api/trust", json!({ "cwd": project(dir) })).await?;
        Ok(styr)
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        let answer = self.http.post(to).bearer_auth(&self.token).json(&body).send().await?;
        let (status, body) = (answer.status(), answer.json().await?);
        ensure!(status.is_success(), "{path}: {status} {body}");
        Ok(body)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        Ok(self.http.get(to).bearer_auth(&self.token).send().await?.error_for_status()?.json().await?)
    }

    async fn begin(&self, dir: &Path) -> Result<String> {
        let new = json!({ "cwd": project(dir), "text": "hej", "uuid": uuid::Uuid::new_v4().to_string(), "copy": true });
        Ok(self.post("/api/threads", new).await?["id"].as_str().context("id")?.into())
    }

    /// The first thread that was made.
    async fn thread(&self) -> Result<Value> {
        let threads = self.get("/api/state").await?["threads"].clone();
        threads.as_array().context("threads")?.iter().min_by_key(|t| t["id"].to_string()).cloned().context("no thread")
    }

    /// The only message there is, with its UUID and status.
    async fn message(&self, id: &str) -> Result<(String, String)> {
        let items = self.get(&format!("/api/threads/{id}")).await?["items"].clone();
        let users: Vec<_> = items.as_array().context("items")?.iter().filter(|i| i["kind"] == "user").collect();
        ensure!(users.len() == 1, "{} messages instead of one", users.len());
        Ok((users[0]["uuid"].as_str().context("uuid")?.into(), users[0]["status"].as_str().context("status")?.into()))
    }

    /// The user sends the only message again.
    async fn again(&self, id: &str) -> Result<()> {
        let (uuid, status) = self.message(id).await?;
        ensure!(matches!(status.as_str(), "failed" | "uncertain"), "nothing may be sent by itself, but the message is {status}");
        self.post(&format!("/api/threads/{id}/again"), json!({ "uuid": uuid, "confirm_uncertain": status == "uncertain" })).await?;
        Ok(())
    }

    async fn done(&self, id: &str) -> Result<()> {
        until("the answer", async || {
            let thread = self.thread().await.ok()?;
            (thread["state"] == "idle" && self.message(id).await.ok()?.1 == "read").then_some(())
        })
        .await
    }

    async fn wrong_project(&self, id: &str) -> Result<()> {
        let path = format!("/api/threads/{id}");
        let before = self.get(&path).await?["items"].clone();
        let uuid = self.message(id).await?.0;
        let receipt = format!("{path}/withdraw?uuid={uuid}");
        let original = self.get(&receipt).await?;
        let why = self.again(id).await.expect_err("wrong project must reject Send now").to_string();
        assert!(why.contains("400") && why.contains("not the project this thread was started in"), "{why}");
        assert_eq!(self.get(&path).await?["items"], before);
        assert_eq!(self.get(&receipt).await?, original);
        assert_eq!(self.thread().await?["unsent"], 1);
        Ok(())
    }

    /// Sending again starts nothing, says why and keeps the message, as uncertain as it was.
    async fn refused(&self, id: &str, why: &str) -> Result<()> {
        let before = self.message(id).await?.1;
        self.again(id).await?;
        let thread = self.thread().await?;
        let error = thread["error"].as_str().unwrap_or_default();
        ensure!(error.contains(why), "{why:?} is not why: {thread}");
        ensure!(thread["state"] == "failed" && thread["unsent"] == 1, "{thread}");
        let after = self.message(id).await?.1;
        ensure!(after == before, "the message was {before} and is now {after}");
        Ok(())
    }

    async fn quit(mut self) -> Result<()> {
        self.post("/api/quit", json!({})).await?;
        let status = tokio::time::timeout(Duration::from_secs(20), self.process.wait()).await??;
        ensure!(status.success(), "{status}");
        Ok(())
    }
}

async fn until<T>(what: &str, ready: impl AsyncFn() -> Option<T>) -> Result<T> {
    let wait = async {
        loop {
            if let Some(found) = ready().await {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait).await.with_context(|| format!("waited too long for {what}"))
}

fn project(dir: &Path) -> PathBuf {
    dir.join("project")
}

fn git(at: &Path, args: &[&str]) -> Result<String> {
    // Finish Git's own writes before all_in snapshots every file, including the contents of .git.
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "maintenance.autoDetach=false"])
        .args(args)
        .current_dir(at)
        .output()?;
    ensure!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    Ok(String::from_utf8(out.stdout)?.trim().into())
}

/// A project with one commit.
fn new_project() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(project(dir.path()))?;
    git(&project(dir.path()), &["init", "--quiet"])?;
    std::fs::write(project(dir.path()).join("a.txt"), "a")?;
    git(&project(dir.path()), &["add", "a.txt"])?;
    git(&project(dir.path()), &["commit", "--quiet", "-m", "one"])?;
    Ok(dir)
}

/// What the thread's copy is called, and where it belongs.
fn name(id: &str) -> String {
    styrd::copy::name(id)
}

fn place(dir: &Path, id: &str) -> PathBuf {
    project(dir).join(".claude").join("worktrees").join(name(id))
}

/// What Git knows of as copies.
fn copies(dir: &Path) -> Result<Vec<PathBuf>> {
    let list = git(&project(dir), &["worktree", "list", "--porcelain"])?;
    Ok(list.lines().filter_map(|l| l.strip_prefix("worktree ")).skip(1).map(PathBuf::from).collect())
}

/// A new thread whose agent got as far as `how` with its copy before the server closed.
async fn interrupted(dir: &Path, how: &str) -> Result<String> {
    let styr = Styr::start(dir, how).await?;
    let id = styr.begin(dir).await?;
    if how != "none" {
        stuck(dir).await?;
    }
    styr.quit().await?;
    Ok(id)
}

async fn stuck(dir: &Path) -> Result<()> {
    until("the copy", async || project(dir).join("stuck").exists().then_some(())).await
}

// Git expands Windows short names such as RUNNER~1 even when the test folder keeps them.
fn same(a: &Path, b: impl AsRef<Path>) -> Result<bool> {
    Ok(a.canonicalize()? == b.as_ref().canonicalize()?)
}

#[test]
fn copies_with_the_same_name_in_different_projects_are_distinct() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let first = dir.path().join("first/copy");
    let other = dir.path().join("other/copy");
    std::fs::create_dir_all(&first)?;
    std::fs::create_dir_all(&other)?;
    assert!(same(&first, first.join("../copy"))?);
    assert!(!same(&first, &other)?);
    Ok(())
}

/// The thread works in the only copy there is.
async fn in_only_copy(styr: &Styr, dir: &Path) -> Result<PathBuf> {
    let copies = copies(dir)?;
    ensure!(copies.len() == 1, "{} copies instead of one: {copies:?}", copies.len());
    let thread = styr.thread().await?;
    ensure!(same(&copies[0], thread["cwd"].as_str().context("cwd")?)?, "not in its copy: {thread}");
    Ok(copies[0].clone())
}

#[tokio::test]
async fn sending_again_after_a_shutdown_goes_on_in_the_same_copy() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let id = interrupted(dir, "held").await?;
    // Work of any kind that was left there.
    let copy = copies(dir)?.remove(0);
    std::fs::write(copy.join("b.txt"), "committed")?;
    git(&copy, &["add", "b.txt"])?;
    git(&copy, &["commit", "--quiet", "-m", "two"])?;
    std::fs::write(copy.join("a.txt"), "changed")?;
    std::fs::write(copy.join("c.txt"), "new")?;
    let before = (git(&copy, &["rev-parse", "HEAD"])?, git(&copy, &["status", "--porcelain"])?);

    let styr = Styr::start(dir, "").await?;
    assert_eq!(styr.message(&id).await?.1, "uncertain", "only the user sends it again");
    styr.again(&id).await?;
    styr.done(&id).await?;
    assert!(same(&in_only_copy(&styr, dir).await?, &copy)?);
    assert_eq!((git(&copy, &["rev-parse", "HEAD"])?, git(&copy, &["status", "--porcelain"])?), before);
    assert_eq!(std::fs::read_to_string(copy.join("a.txt"))?, "changed");
    let items = styr.get(&format!("/api/threads/{id}")).await?["items"].to_string();
    assert!(items.contains("continues in the separate copy"), "the user is told: {items}");
    styr.quit().await
}

#[tokio::test]
async fn typing_after_each_restart_makes_no_more_copies() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let id = interrupted(dir, "held").await?;
    for _ in 0..2 {
        let styr = Styr::start(dir, "").await?;
        styr.post(&format!("/api/threads/{id}/warm"), json!({})).await?;
        assert_eq!(styr.thread().await?["copy"], true, "typing does not go into a copy either");
        assert_eq!(styr.message(&id).await?.1, "uncertain", "typing sends nothing");
        styr.quit().await?;
    }
    assert_eq!(copies(dir)?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn sending_again_after_a_stop_goes_on_in_the_same_copy() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let styr = Styr::start(dir, "held").await?;
    let id = styr.begin(dir).await?;
    stuck(dir).await?;
    std::fs::remove_file(project(dir).join("stuck"))?;
    styr.post(&format!("/api/threads/{id}/stop"), json!({})).await?;
    until("the stop", async || (styr.message(&id).await.ok()?.1 == "failed").then_some(())).await?;
    styr.again(&id).await?;
    // A refused start is terminal. Report the reason instead of waiting for an agent that cannot arrive.
    let next = until("the next agent", async || {
        let thread = styr.thread().await.ok()?;
        (project(dir).join("stuck").exists() || thread["state"] == "idle" || thread["state"] == "failed").then_some(thread)
    })
    .await?;
    ensure!(next["state"] != "failed", "could not resume the copy: {}", next["error"]);
    in_only_copy(&styr, dir).await?;
    styr.done(&id).await?;
    styr.quit().await
}

#[tokio::test]
async fn a_copy_that_was_never_made_is_made_once() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let id = interrupted(dir, "none").await?;
    assert!(copies(dir)?.is_empty());
    let styr = Styr::start(dir, "").await?;
    styr.again(&id).await?;
    styr.done(&id).await?;
    in_only_copy(&styr, dir).await?;
    styr.quit().await
}

/// The first agent exited before reporting its folder. Its worker still owns the copy.
#[cfg(windows)]
async fn interrupted_worker(dir: &Path) -> Result<(Styr, String, PathBuf, u32)> {
    let styr = Styr::start(dir, "worker").await?;
    let id = styr.begin(dir).await?;
    let copy = place(dir, &id);
    until("the worker and the failed start", async || {
        (copy.join("worker").exists() && styr.thread().await.ok()?["state"] == "failed").then_some(())
    })
    .await?;
    let pid = std::fs::read_to_string(copy.join("worker"))?.parse::<u32>()?;
    Ok((styr, id, copy, pid))
}

#[cfg(windows)]
async fn worker_gone(pid: u32) -> Result<()> {
    until("the worker to exit", async || {
        let list = styrd::threads::run(".", "tasklist", &["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).await?;
        (!list.contains(&format!("\"{pid}\""))).then_some(())
    })
    .await
}

#[cfg(windows)]
#[tokio::test]
async fn a_worker_can_outlive_its_agent_without_sharing_the_copy() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let (styr, id, copy, pid) = interrupted_worker(dir).await?;
    let refused = styr.refused(&id, "may still be running").await;
    std::fs::write(copy.join("go"), "")?;
    until("the worker to finish", async || copy.join("finished").exists().then_some(())).await?;
    worker_gone(pid).await?;
    refused?;
    styr.again(&id).await?;
    styr.done(&id).await?;
    assert!(same(&in_only_copy(&styr, dir).await?, &copy)?);
    assert_eq!(std::fs::read_to_string(copy.join("finished"))?, "work saved");
    styr.quit().await
}

#[cfg(windows)]
#[tokio::test]
async fn the_worker_ends_with_the_server_and_the_copy_can_resume() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let (mut styr, id, copy, pid) = interrupted_worker(dir).await?;
    styr.process.kill().await?;
    worker_gone(pid).await?;
    let restarted = Styr::start(dir, "").await?;
    restarted.again(&id).await?;
    restarted.done(&id).await?;
    assert!(same(&in_only_copy(&restarted, dir).await?, &copy)?);
    restarted.quit().await
}

/// Windows ends every agent together with the server.
#[cfg(unix)]
#[tokio::test]
async fn a_copy_with_an_agent_still_in_it_is_left_alone() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let mut styr = Styr::start(dir, "outlive").await?;
    let id = styr.begin(dir).await?;
    stuck(dir).await?;
    styr.process.kill().await?;

    let styr = Styr::start(dir, "").await?;
    styr.refused(&id, "may still be running").await?;
    assert_eq!(copies(dir)?.len(), 1);
    // When it has ended, the user can go on.
    std::fs::write(project(dir).join("go"), "")?;
    styr.again(&id).await?;
    styr.done(&id).await?;
    in_only_copy(&styr, dir).await?;
    styr.quit().await
}

/// The user went on in a new thread in the copy, and then comes back to the old one.
#[tokio::test]
async fn a_copy_another_thread_works_in_is_left_to_it() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let id = interrupted(dir, "held").await?;
    let styr = Styr::start(dir, "").await?;
    let new = json!({ "cwd": copies(dir)?[0], "text": "hej", "uuid": uuid::Uuid::new_v4().to_string() });
    let other = styr.post("/api/threads", new).await?["id"].as_str().context("id")?.to_string();
    styr.refused(&id, "Another thread").await?;
    // Once that is put away it has no agent.
    until("the other thread", async || {
        let patch = styr.http.patch(format!("http://127.0.0.1:{}/api/threads/{other}", styr.port)).bearer_auth(&styr.token);
        patch.json(&json!({ "archived": true })).send().await.ok()?.status().is_success().then_some(())
    })
    .await?;
    styr.again(&id).await?;
    styr.done(&id).await?;
    in_only_copy(&styr, dir).await?;
    styr.quit().await
}

/// The window can close, or lose its connection, while the server waits for the old agent.
#[cfg(unix)]
#[tokio::test]
async fn a_message_survives_a_window_that_leaves_while_it_is_sent() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let mut styr = Styr::start(dir, "outlive").await?;
    let id = styr.begin(dir).await?;
    stuck(dir).await?;
    styr.process.kill().await?;

    let styr = Styr::start(dir, "").await?;
    let (uuid, _) = styr.message(&id).await?;
    // Typing meanwhile holds nothing up.
    let since = std::time::Instant::now();
    for _ in 0..5 {
        styr.post(&format!("/api/threads/{id}/warm"), json!({})).await?;
    }
    styr.thread().await?;
    assert!(since.elapsed() < Duration::from_secs(3), "typing took {:?}", since.elapsed());
    let again = styr.http.post(format!("http://127.0.0.1:{}/api/threads/{id}/again", styr.port)).bearer_auth(&styr.token);
    let left = again.json(&json!({ "uuid": uuid, "confirm_uncertain": true })).timeout(Duration::from_millis(700)).send().await;
    ensure!(left.is_err_and(|e| e.is_timeout()), "it was answered before the window left");
    let kept = async || {
        let sent_again = styr.message(&id).await.ok()?;
        (sent_again.0 != uuid && sent_again.1 == "uncertain" && styr.thread().await.ok()?["unsent"] == 1).then_some(())
    };
    until("the message to come back", kept).await?;
    std::fs::write(project(dir).join("go"), "")?;
    styr.again(&id).await?;
    styr.done(&id).await?;
    styr.quit().await
}

#[tokio::test]
async fn a_half_made_copy_is_left_as_it_is() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let id = interrupted(dir, "partial").await?;
    let styr = Styr::start(dir, "").await?;
    styr.refused(&id, "not finished").await?;
    // Git holds this lock while it puts the files in place.
    let record = project(dir).join(".git/worktrees").join(name(&id));
    std::fs::copy(project(dir).join(".git/index"), record.join("index"))?;
    std::fs::write(record.join("index.lock"), "")?;
    styr.refused(&id, "not finished").await?;
    let error = styr.thread().await?["error"].to_string();
    assert!(error.contains("Do not work in it"), "an agent there would take the missing files for deleted: {error}");
    let copies = copies(dir)?;
    assert_eq!(copies.len(), 1);
    assert_eq!(std::fs::read_dir(&copies[0])?.count(), 1, "only its .git, as it was left");
    styr.quit().await
}

/// Anything in the place of the copy that is not surely the thread's own stops it, and is not touched.
#[tokio::test]
async fn a_folder_or_branch_that_is_not_surely_its_own_is_left_alone() -> Result<()> {
    for what in ["folder", "branch", "other project", "other branch", "removed"] {
        let dir = new_project()?;
        let dir = dir.path();
        let at = project(dir);
        let id = interrupted(dir, if ["other branch", "removed"].contains(&what) { "held" } else { "none" }).await?;
        let (name, place) = (name(&id), place(dir, &id));
        match what {
            "folder" => std::fs::create_dir_all(&place)?,
            "branch" => drop(git(&at, &["branch", &format!("worktree-{name}")])?),
            "other project" => {
                std::fs::create_dir_all(&place)?;
                git(&place, &["init", "--quiet"])?;
            }
            "other branch" => drop(git(&copies(dir)?[0], &["switch", "--quiet", "-c", "mine"])?),
            _ => std::fs::remove_dir_all(&copies(dir)?[0])?,
        }
        if place.exists() {
            std::fs::write(place.join("mine.txt"), "mine")?;
        }
        let before = (git(&at, &["for-each-ref"])?, copies(dir)?);
        let styr = Styr::start(dir, "").await?;
        styr.refused(&id, "cannot be sure").await.context(what)?;
        assert_eq!((git(&at, &["for-each-ref"])?, copies(dir)?), before, "{what}");
        if place.exists() {
            assert_eq!(std::fs::read_to_string(place.join("mine.txt"))?, "mine", "{what}");
        }
        assert!(same(&at, styr.thread().await?["cwd"].as_str().context("cwd")?)?, "{what}");
        styr.quit().await?;
    }
    Ok(())
}

/// Before copies had names of their own, nothing told which one a thread had, or whether its agent was gone. And what is there
/// before the first start is never the thread's own.
#[tokio::test]
async fn a_start_without_a_trace_is_not_made_again() -> Result<()> {
    for trace in [None, Some("starting"), Some("planned")] {
        let dir = new_project()?;
        let dir = dir.path();
        let id = interrupted(dir, "none").await?;
        let db = rusqlite::Connection::open(dir.join("home/styr.db"))?;
        let data: String = db.query_row("SELECT data FROM threads", [], |r| r.get(0))?;
        let mut thread: Value = serde_json::from_str(&data)?;
        thread["copying"] = json!(trace);
        db.execute("UPDATE threads SET data = ?1", [thread.to_string()])?;
        drop(db);
        if trace == Some("planned") {
            git(
                &project(dir),
                &["worktree", "add", "--quiet", "-b", &format!("worktree-{}", name(&id)), &place(dir, &id).to_string_lossy()],
            )?;
        }
        let before = copies(dir)?;
        let styr = Styr::start(dir, "").await?;
        styr.refused(&id, "cannot be sure").await.with_context(|| format!("{trace:?}"))?;
        assert_eq!(copies(dir)?, before, "{trace:?}");
        styr.quit().await?;
    }
    Ok(())
}

/// A folder that leads to another one, as a user can make it without being an administrator.
fn link(at: &Path, to: &Path) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at)?;
    #[cfg(windows)]
    {
        // mklink treats a forward slash as the start of a switch.
        let at: PathBuf = at.components().collect();
        let to: PathBuf = to.components().collect();
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(at).arg(to).output()?;
        ensure!(made.status.success(), "mklink: {}", String::from_utf8_lossy(&made.stderr));
    }
    Ok(())
}

/// The agent may spell the same Windows folder differently when reporting its working directory.
#[cfg(windows)]
#[test]
fn a_copy_keeps_its_boundary_with_different_capitalization() -> Result<()> {
    let dir = new_project()?;
    let root = project(dir.path());
    let copy = root.join(".claude").join("worktrees").join("example");
    git(&root, &["worktree", "add", "--quiet", "--detach", copy.to_str().context("copy")?])?;
    let paths = [root.join(r".Claude\Worktrees\example"), root.join(".CLAUDE/WORKTREES/example")];
    for path in &paths {
        assert_eq!(path.canonicalize()?, copy.canonicalize()?);
        styrd::copy::stays_inside(path.to_str().context("folder")?, false)?;
    }

    let outside = dir.path().join("project-other");
    std::fs::rename(&copy, &outside)?;
    link(&copy, &outside)?;
    for path in &paths {
        let error = styrd::copy::stays_inside(path.to_str().context("folder")?, false).expect_err("outside copy");
        assert!(error.to_string().contains("outside this project"));
    }
    unlink(&copy)?;
    Ok(())
}

/// Takes away only the link.
fn unlink(at: &Path) -> Result<()> {
    if cfg!(windows) {
        std::fs::remove_dir(at)?
    } else {
        std::fs::remove_file(at)?
    }
    Ok(())
}

/// Everything in a folder, with what the files say.
fn all_in(folder: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    Ok(seen_in(folder)?.into_iter().map(|(path, says, _)| (path, says)).collect())
}

/// What `all_in` gives, and what each is. The last part only explains a difference, `untouched` leaves it out.
type Seen = (PathBuf, Vec<u8>, std::fs::FileType);

fn seen_in(folder: &Path) -> Result<Vec<Seen>> {
    let mut all = vec![];
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let (path, kind) = (entry.path(), entry.file_type()?);
        if path.is_dir() {
            all.push((path.clone(), vec![], kind));
            all.extend(seen_in(&path)?);
        } else {
            all.push((path.clone(), std::fs::read(&path)?, kind));
        }
    }
    all.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(all)
}

/// Exactly the same paths with exactly the same bytes.
fn untouched(before: &[Seen], after: &[Seen]) -> bool {
    before.iter().map(|(path, says, _)| (path, says)).eq(after.iter().map(|(path, says, _)| (path, says)))
}

/// How a folder changed, for a log anyone may read. Only the fixed words here, never a name, a path or what a file says.
fn changes(folder: &Path, before: &[Seen], after: &[Seen]) -> String {
    let find = |all: &[Seen], path: &Path| all.iter().position(|(at, ..)| at == path);
    let mut told = std::collections::BTreeSet::new();
    for (path, says, kind) in before {
        let how = match find(after, path).map(|n| &after[n]) {
            None => "removed",
            Some((.., now)) if now != kind => "type",
            Some((_, now, _)) if now != says => "content",
            Some(_) => continue,
        };
        told.insert((how, sort_of(folder, path)));
    }
    for (path, ..) in after.iter().filter(|(path, ..)| find(before, path).is_none()) {
        told.insert(("added", sort_of(folder, path)));
    }
    if told.is_empty() {
        return "nothing".into();
    }
    told.iter().map(|(how, sort)| format!("{how} in {sort}")).collect::<Vec<_>>().join(", ")
}

/// What sort of thing a path is, in a fixed word.
fn sort_of(folder: &Path, path: &Path) -> &'static str {
    let parts: Vec<_> = path.strip_prefix(folder).unwrap_or(Path::new("")).iter().collect();
    let Some(git) = parts.iter().position(|part| *part == ".git") else { return "project" };
    let inside = &parts[git + 1..];
    if inside.last().is_some_and(|name| Path::new(name).extension().is_some_and(|e| e == "lock")) {
        "git lock"
    } else if matches!(inside, [name] if *name == "index") || matches!(inside, [held, _, name] if *held == "worktrees" && *name == "index")
    {
        "git index"
    } else {
        "other git"
    }
}

#[test]
fn a_change_is_told_without_what_is_private() -> Result<()> {
    let git = "project/.git";
    // What is done to which path, and all that may be said about it.
    let cases = [
        ("add", "project/SECRET_new.pem", "added in project"),
        ("remove", "project/SECRET_token.key", "removed in project"),
        ("write", "project/SECRET_token.key", "content in project"),
        ("retype", "project/SECRET_token.key", "type in project"),
        ("write", "project/.git/index", "content in git index"),
        ("write", "project/.git/worktrees/SECRET_copy/index", "content in git index"),
        ("add", "project/.git/index.lock", "added in git lock"),
        ("add", "project/.git/refs/heads/SECRET_branch.lock", "added in git lock"),
        ("write", "project/.git/config", "content in other git"),
        ("retype", "project/.git/config", "type in other git"),
        // Names that only look like Git's own.
        ("write", "project/.git/refs/heads/index", "content in other git"),
        ("write", "project/index", "content in project"),
        ("add", "project/SECRET.lock", "added in project"),
        ("write", "project/.claude/worktrees/SECRET_copy/.git", "content in other git"),
    ];
    for (n, (how, what, told)) in cases.into_iter().enumerate() {
        // The folder's own place says nothing about what is in it, not even with a `.git` there.
        let dir = tempfile::Builder::new().prefix("SECRET_home").tempdir()?;
        let dir = dir.path().join(".git");
        let folder = dir.join("project");
        for held in ["worktrees/SECRET_copy", "refs/heads"] {
            std::fs::create_dir_all(dir.join(git).join(held))?;
        }
        std::fs::create_dir_all(folder.join(".claude/worktrees/SECRET_copy"))?;
        for (_, file, _) in cases.iter().filter(|(how, ..)| *how != "add") {
            std::fs::write(dir.join(file), "SECRET_dummy_before")?;
        }
        let before = seen_in(&folder)?;
        assert!(untouched(&before, &seen_in(&folder)?));
        assert_eq!(changes(&folder, &before, &before), "nothing");

        let at = dir.join(what);
        match how {
            "remove" => std::fs::remove_file(&at)?,
            "retype" => {
                std::fs::remove_file(&at)?;
                std::fs::create_dir(&at)?;
            }
            _ => std::fs::write(&at, "SECRET_dummy_after")?,
        }
        let after = seen_in(&folder)?;
        assert!(!untouched(&before, &after), "case {n}");
        // Exactly this and no more, so nothing private is in it.
        assert_eq!(changes(&folder, &before, &after), told, "case {n}");
    }

    // Several at once are each told once, in a fixed order.
    let dir = tempfile::tempdir()?;
    let folder = dir.path();
    std::fs::create_dir(folder.join(".git"))?;
    std::fs::write(folder.join(".git/index"), "SECRET_dummy_before")?;
    let before = seen_in(folder)?;
    for file in ["SECRET_one", "SECRET_two", ".git/index", ".git/index.lock"] {
        std::fs::write(folder.join(file), "SECRET_dummy_after")?;
    }
    assert_eq!(changes(folder, &before, &seen_in(folder)?), "added in git lock, added in project, content in git index");
    Ok(())
}

/// The user trusts everything around the project too, so only the project itself is left to stop a copy.
async fn trusting_all(dir: &Path, how: &str) -> Result<Styr> {
    let styr = Styr::start(dir, how).await?;
    styr.post("/api/trust", json!({ "cwd": dir })).await?;
    Ok(styr)
}

#[tokio::test]
async fn no_copy_is_made_through_a_link_out_of_the_project() -> Result<()> {
    for what in [".claude", ".claude/worktrees", "nowhere"] {
        let dir = new_project()?;
        let dir = dir.path();
        // Its name begins like the project's.
        let outside = dir.join("project-other");
        std::fs::create_dir(&outside)?;
        std::fs::write(outside.join("mine.txt"), "mine")?;
        let at = project(dir).join(if what == "nowhere" { ".claude" } else { what });
        std::fs::create_dir_all(at.parent().context("parent")?)?;
        link(&at, &outside)?;
        if what == "nowhere" {
            std::fs::rename(&outside, dir.join("moved"))?;
        }
        let refs = git(&project(dir), &["for-each-ref"])?;

        let styr = trusting_all(dir, "").await?;
        let id = styr.begin(dir).await?;
        until("the outcome", async || (styr.message(&id).await.ok()?.1 != "sending").then_some(())).await?;
        styr.refused(&id, "outside this project").await.context(what)?;
        assert!(std::fs::symlink_metadata(&at).is_ok_and(|m| !m.is_dir()), "{what}: the link is left");
        let kept = if what == "nowhere" { dir.join("moved") } else { outside.clone() };
        assert_eq!(all_in(&kept)?, [(kept.join("mine.txt"), b"mine".to_vec())], "{what}");
        assert_eq!(outside.exists(), what != "nowhere");
        assert_eq!((git(&project(dir), &["for-each-ref"])?, copies(dir)?), (refs, vec![]), "{what}");

        // Nothing was started, so the same message goes on once the link is gone.
        unlink(&at)?;
        styr.again(&id).await?;
        styr.done(&id).await?;
        in_only_copy(&styr, dir).await?;
        styr.quit().await?;
    }
    Ok(())
}

/// The copy was made inside the project, and what holds it has been moved out since.
#[tokio::test]
async fn a_copy_is_not_opened_again_through_a_link_out_of_the_project() -> Result<()> {
    let holders = [("held", ".claude"), ("held", ".claude/worktrees"), ("", ".claude"), ("", ".claude/worktrees"), ("", "the copy")];
    for (how, what) in holders {
        let dir = new_project()?;
        let dir = dir.path();
        let styr = trusting_all(dir, how).await?;
        let id = styr.begin(dir).await?;
        if how == "held" {
            stuck(dir).await?
        } else {
            styr.done(&id).await?
        }
        styr.quit().await?;
        let at = if what == "the copy" { copies(dir)?.remove(0) } else { project(dir).join(what) };
        let outside = dir.join("outside");
        std::fs::rename(&at, &outside)?;
        link(&at, &outside)?;
        let before = (all_in(&outside)?, git(&project(dir), &["for-each-ref"])?);

        let styr = Styr::start(dir, "").await?;
        let cwd = styr.thread().await?["cwd"].clone();
        if how == "held" {
            styr.refused(&id, "outside this project").await.context(what)?;
        } else {
            let next = json!({ "text": "mer", "uuid": uuid::Uuid::new_v4().to_string() });
            styr.post(&format!("/api/threads/{id}/send"), next).await?;
            let thread = styr.thread().await?;
            assert!(thread["error"].as_str().is_some_and(|e| e.contains("outside this project")), "{what}: {thread}");
            assert_eq!(thread["unsent"], 1, "{what}: the message is kept");
            assert!(styr.post(&format!("/api/threads/{id}/warm"), json!({})).await.is_err(), "{what}: nor by typing");
        }
        assert_eq!(styr.thread().await?["cwd"], cwd, "{what}");
        assert_eq!((all_in(&outside)?, git(&project(dir), &["for-each-ref"])?), before, "{what}");
        styr.quit().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_link_that_stays_in_the_project_still_holds_copies() -> Result<()> {
    for how in ["held", ""] {
        let dir = new_project()?;
        let dir = dir.path();
        std::fs::create_dir_all(project(dir).join("settings/claude"))?;
        link(&project(dir).join(".claude"), &project(dir).join("settings/claude"))?;
        let styr = Styr::start(dir, how).await?;
        let id = styr.begin(dir).await?;
        if how == "held" {
            stuck(dir).await?
        } else {
            styr.done(&id).await?
        }
        styr.quit().await?;

        let styr = Styr::start(dir, "").await?;
        if how == "held" {
            styr.again(&id).await?;
            styr.done(&id).await?;
        } else {
            styr.post(&format!("/api/threads/{id}/send"), json!({ "text": "mer", "uuid": uuid::Uuid::new_v4().to_string() })).await?;
            until("the next answer", async || (styr.thread().await.ok()?["state"] == "idle").then_some(())).await?;
            assert_eq!(styr.thread().await?["unsent"], 0);
        }
        in_only_copy(&styr, dir).await?;
        styr.quit().await?;
    }
    Ok(())
}

/// Puts another project where the thread's own was. Gives where that one is now.
fn replace(dir: &Path, with: &str) -> Result<PathBuf> {
    let (at, moved) = (project(dir), dir.join("moved"));
    std::fs::rename(&at, &moved)?;
    match with {
        "another project" => {
            std::fs::create_dir(&at)?;
            git(&at, &["init", "--quiet"])?;
            std::fs::write(at.join("other.txt"), "other")?;
            git(&at, &["add", "other.txt"])?;
            git(&at, &["commit", "--quiet", "-m", "other"])?;
        }
        // The same commits, so nothing Git tells sets it apart.
        "a fresh clone" => drop(git(dir, &["clone", "--quiet", "moved", "project"])?),
        // Only the folder is the same one.
        "a new .git" => {
            std::fs::rename(&moved, &at)?;
            std::fs::create_dir(&moved)?;
            for part in [".git", ".claude"].iter().filter(|part| at.join(part).exists()) {
                std::fs::rename(at.join(part), moved.join(part))?;
            }
            git(&at, &["init", "--quiet"])?;
            git(&at, &["add", "a.txt"])?;
            git(&at, &["commit", "--quiet", "-m", "one"])?;
        }
        // It has everything, also what says that the copy is the thread's own.
        _ => {
            std::fs::create_dir(&at)?;
            for (from, _) in all_in(&moved)? {
                let to = at.join(from.strip_prefix(&moved)?);
                if from.is_dir() {
                    std::fs::create_dir(&to)?;
                } else {
                    std::fs::copy(&from, &to)?;
                }
            }
        }
    }
    Ok(moved)
}

/// The project was moved after the interruption and another one took its path. Nothing may start there, and the message must
/// not go out a second time.
#[tokio::test]
async fn a_project_that_took_the_place_of_the_threads_own_gets_no_agent() -> Result<()> {
    for with in ["another project", "a fresh clone", "a new .git", "everything copied"] {
        for how in ["held", "none"] {
            let what = format!("{with}, {how}");
            let dir = new_project()?;
            let dir = dir.path();
            let id = interrupted(dir, how).await?;
            let made = copies(dir)?;
            if how == "held" {
                std::fs::write(made[0].join("b.txt"), "work")?;
            }
            let moved = replace(dir, with).context(what.clone())?;
            let before = (seen_in(&moved)?, seen_in(&project(dir))?);

            let styr = Styr::start(dir, "").await?;
            styr.wrong_project(&id).await.context(what.clone())?;
            let after = (seen_in(&moved)?, seen_in(&project(dir))?);
            assert!(
                untouched(&before.0, &after.0) && untouched(&before.1, &after.1),
                "{what}: nothing is touched in either, but its own had {} and the other had {}",
                changes(&moved, &before.0, &after.0),
                changes(&project(dir), &before.1, &after.1)
            );
            styr.quit().await?;

            // With its own project back, the thread goes on where it was.
            if with == "a new .git" {
                std::fs::rename(project(dir).join(".git"), dir.join("replaced"))?;
                for part in std::fs::read_dir(&moved)? {
                    let part = part?;
                    std::fs::rename(part.path(), project(dir).join(part.file_name()))?;
                }
            } else {
                std::fs::rename(project(dir), dir.join("replaced"))?;
                std::fs::rename(&moved, project(dir))?;
            }
            let styr = Styr::start(dir, "").await?;
            styr.again(&id).await?;
            styr.done(&id).await.context(what.clone())?;
            let copy = in_only_copy(&styr, dir).await.context(what.clone())?;
            if how == "held" {
                assert_eq!(copy, made[0], "{what}");
                assert_eq!(std::fs::read_to_string(copy.join("b.txt"))?, "work", "{what}");
            }
            styr.quit().await?;
        }
    }
    Ok(())
}

/// The path is another way to the same project, so it is no reason to refuse.
#[tokio::test]
async fn a_moved_project_that_its_old_path_still_leads_to_goes_on() -> Result<()> {
    for how in ["held", "none"] {
        let dir = new_project()?;
        let dir = dir.path();
        let id = interrupted(dir, how).await?;
        std::fs::rename(project(dir), dir.join("moved"))?;
        link(&project(dir), &dir.join("moved"))?;
        let styr = Styr::start(dir, "").await?;
        styr.again(&id).await?;
        styr.done(&id).await.context(how)?;
        in_only_copy(&styr, dir).await.context(how)?;
        styr.quit().await?;
    }
    Ok(())
}

/// A failed spawn leaves a planned copy, even though a message already belongs to that project.
async fn failed_spawn(dir: &Path) -> Result<String> {
    let styr = Styr::start(dir, "missing").await?;
    let first = json!({
        "cwd": project(dir), "copy": true, "uuid": uuid::Uuid::new_v4().to_string(), "text": "keep this",
        "images": [{"media": "image/png", "data": "iVBORw0KGgo="}]
    });
    let id = styr.post("/api/threads", first).await?["id"].as_str().context("id")?.to_owned();
    assert_eq!(styr.message(&id).await?.1, "failed");
    styr.quit().await?;
    Ok(id)
}

#[tokio::test]
async fn a_failed_spawn_can_be_retried_with_the_original_project_back() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let id = failed_spawn(dir).await?;
    let moved = replace(dir, "another project")?;
    let styr = Styr::start(dir, "").await?;
    styr.wrong_project(&id).await?;
    styr.quit().await?;
    std::fs::rename(project(dir), dir.join("other"))?;
    std::fs::rename(moved, project(dir))?;
    let styr = Styr::start(dir, "").await?;
    styr.again(&id).await?;
    styr.done(&id).await?;
    in_only_copy(&styr, dir).await?;
    styr.quit().await
}

/// An older database names the path but not the project. Even the whole Git worktree can have been copied.
async fn unknown_project(how: &str, replacement: Option<&str>) -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let id = if how == "planned" { failed_spawn(dir).await? } else { interrupted(dir, how).await? };
    let db = rusqlite::Connection::open(dir.join("home/styr.db"))?;
    assert_eq!(db.execute("UPDATE threads SET data = json_remove(data, '$.project') WHERE id = ?1", [&id])?, 1);
    drop(db);
    if let Some(with) = replacement {
        replace(dir, with)?;
    }
    let before = seen_in(&project(dir))?;
    let styr = Styr::start(dir, "").await?;
    let history = format!("/api/threads/{id}");
    let original = styr.get(&history).await?["items"].clone();
    let (uuid, status) = styr.message(&id).await?;
    let receipt = format!("{history}/withdraw?uuid={uuid}");
    let before_retry = styr.get(&receipt).await?;
    if how != "planned" {
        assert_eq!(status, "uncertain");
        let err = styr.post(&format!("{history}/again"), json!({"uuid": uuid})).await.expect_err("unconfirmed retry");
        assert!(err.to_string().contains("Delivery uncertain"));
        assert_eq!(styr.get(&history).await?["items"], original);
        assert_eq!(styr.get(&receipt).await?, before_retry);
    }
    let why = styr.again(&id).await.expect_err("retry must not replace the message").to_string();
    assert!(why.contains("400") && why.contains("cannot be sure"), "{why}");
    styr.quit().await?;
    let styr = Styr::start(dir, "").await?;
    assert_eq!(styr.get(&history).await?["items"], original);
    assert_eq!(styr.message(&id).await?.1, if how == "planned" { "failed" } else { "uncertain" });
    assert_eq!(styr.get(&receipt).await?, before_retry);
    assert_eq!(styr.thread().await?["unsent"], 1);
    if how == "planned" {
        let user = original.as_array().context("items")?.iter().find(|i| i["kind"] == "user").context("user")?;
        let image = user["images"][0].as_i64().context("image")?;
        let url = format!("http://127.0.0.1:{}/api/images/{image}", styr.port);
        let response = styr.http.get(url).bearer_auth(&styr.token).send().await?.error_for_status()?;
        assert_eq!(&response.bytes().await?[..], b"\x89PNG\r\n\x1a\n");
    }
    // A different message on the same thread cannot adopt today's project either.
    let next = json!({"uuid": uuid::Uuid::new_v4().to_string(), "text": "next"});
    styr.post(&format!("{history}/send"), next).await?;
    let thread = styr.thread().await?;
    assert_eq!(thread["unsent"], 2);
    assert!(thread["error"].as_str().is_some_and(|s| s.contains("cannot be sure")));
    let after = seen_in(&project(dir))?;
    assert!(untouched(&before, &after), "nothing is touched, but the project had {}", changes(&project(dir), &before, &after));
    styr.quit().await
}

#[tokio::test]
async fn unknown_project_after_failed_spawn() -> Result<()> {
    unknown_project("planned", Some("another project")).await
}

#[tokio::test]
async fn unknown_project_with_a_complete_duplicate() -> Result<()> {
    unknown_project("held", Some("everything copied")).await
}

#[tokio::test]
async fn unknown_project_is_not_inferred_from_what_remains() -> Result<()> {
    unknown_project("held", None).await?;
    unknown_project("none", None).await?;
    unknown_project("held", Some("a fresh clone")).await
}
