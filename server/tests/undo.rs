//! Undo from a message: the whole program with a fake agent and real Git, on a loopback port and a data folder of its own.
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

struct Styr {
    process: tokio::process::Child,
    http: reqwest::Client,
    port: u16,
    token: String,
}

impl Styr {
    async fn start(dir: &Path) -> Result<Self> {
        let home = dir.join("home");
        std::fs::remove_file(home.join("port")).ok();
        let process = common::styrd()
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
            .env_remove("STYR_DEV_ORIGIN")
            .spawn()?;
        let port = until("the server", async || std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok())).await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let styr = Self { process, http: reqwest::Client::builder().no_proxy().build()?, port, token };
        styr.post("/api/trust", json!({ "cwd": dir.join("project") })).await?;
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
        let answer = self.http.get(to).bearer_auth(&self.token).send().await?;
        let (status, body) = (answer.status(), answer.json().await?);
        ensure!(status.is_success(), "{path}: {status} {body}");
        Ok(body)
    }

    async fn begin(&self, dir: &Path, text: &str, copy: bool) -> Result<String> {
        let new = json!({ "cwd": dir.join("project"), "text": text, "uuid": uuid::Uuid::new_v4().to_string(), "copy": copy });
        Ok(self.post("/api/threads", new).await?["id"].as_str().context("id")?.into())
    }

    async fn send(&self, id: &str, text: &str) -> Result<()> {
        self.post(&format!("/api/threads/{id}/send"), json!({ "text": text, "uuid": uuid::Uuid::new_v4().to_string() })).await?;
        Ok(())
    }

    /// Waits for the turns so far to end.
    async fn rest(&self, id: &str, turns: usize) -> Result<()> {
        until("the agent to finish", async || {
            let state = self.get("/api/state").await.ok()?;
            let thread = state["threads"].as_array()?.iter().find(|t| t["id"] == id)?.clone();
            let items = self.get(&format!("/api/threads/{id}")).await.ok()?["items"].as_array()?.clone();
            (thread["state"] == "idle" && items.iter().filter(|i| i["kind"] == "turn").count() >= turns).then_some(())
        })
        .await?;
        // The engine tells that it is done with the message just after the turn.
        tokio::time::sleep(Duration::from_millis(50)).await;
        Ok(())
    }

    async fn undo(&self, id: &str) -> Result<Value> {
        self.get(&format!("/api/threads/{id}/undo")).await
    }

    async fn look(&self, id: &str, point: &Value) -> Result<Value> {
        self.get(&format!("/api/threads/{id}/undo/{}", point["id"].as_str().context("point")?)).await
    }

    async fn back(&self, id: &str, point: &Value, look: &Value) -> Result<Value> {
        self.post(&format!("/api/threads/{id}/undo/{}", point["id"].as_str().context("point")?), json!({ "seen": look["seen"] })).await
    }

    async fn quit(mut self) -> Result<()> {
        self.post("/api/quit", json!({})).await?;
        ensure!(tokio::time::timeout(Duration::from_secs(20), self.process.wait()).await??.success());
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

fn git(at: &Path, args: &[&str]) -> Result<String> {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "maintenance.auto=false", "-c", "gc.auto=0"])
        .args(args)
        .current_dir(at)
        .output()?;
    ensure!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    Ok(String::from_utf8(out.stdout)?.trim().into())
}

fn new_project() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join("src"))?;
    git(&project, &["init", "--quiet"])?;
    // Git for Windows would otherwise write other line ends in the copy than the project has, before the first message.
    git(&project, &["config", "core.autocrlf", "false"])?;
    for (path, text) in [("README.md", "as it was\r\nwith two kinds\nof lines"), ("old.txt", "old"), ("src/deep.txt", "deep")] {
        std::fs::write(project.join(path), text)?;
    }
    std::fs::write(project.join(".gitignore"), "*.log\n")?;
    git(&project, &["-c", "core.autocrlf=false", "add", "."])?;
    git(&project, &["commit", "--quiet", "-m", "one"])?;
    Ok(dir)
}

fn place(dir: &Path, id: &str) -> PathBuf {
    dir.join("project/.claude/worktrees").join(styrd::copy::name(id))
}

/// Every file below a folder, byte for byte, without the folder's own `.git`.
fn all_in(at: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
    let (mut found, mut left) = (BTreeMap::new(), vec![at.to_path_buf()]);
    while let Some(dir) = left.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path == at.join(".git") {
                continue;
            }
            if path.is_dir() {
                left.push(path);
            } else {
                found.insert(path.strip_prefix(at)?.into(), std::fs::read(&path)?);
            }
        }
    }
    Ok(found)
}

/// What the user calls their Git: where everything points, what is staged and what was done.
fn users_git(copy: &Path) -> Result<Vec<String>> {
    let index = git(copy, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    Ok(vec![
        git(copy, &["for-each-ref"])?,
        git(copy, &["reflog", "--all"])?,
        git(copy, &["stash", "list"])?,
        git(copy, &["symbolic-ref", "HEAD"])?,
        format!("{:?}", std::fs::read(index)?),
    ])
}

fn paths(look: &Value) -> Vec<(String, String)> {
    let one = |f: &Value| (f["what"].as_str().unwrap_or("").into(), f["path"].as_str().unwrap_or("").into());
    look["files"].as_array().into_iter().flatten().map(one).collect()
}

#[tokio::test]
async fn files_go_back_to_a_message_and_forward_again() -> Result<()> {
    let dir = new_project()?;
    let styr = Styr::start(dir.path()).await?;
    assert_eq!(styr.get("/api/state").await?["undo"], 1);
    // Its first act is to edit, before it says a word. A snapshot that came late would have the edits in it.
    let id = styr.begin(dir.path(), "edit files", true).await?;
    styr.rest(&id, 1).await?;
    let copy = place(dir.path(), &id);
    let (after, git_after) = (all_in(&copy)?, users_git(&copy)?);
    assert_eq!(after[Path::new("README.md")], b"changed by the agent");

    let undo = styr.undo(&id).await?;
    assert_eq!(undo["offered"], true, "{undo}");
    let point = undo["points"][0].clone();
    assert!(point["missing"].is_null(), "{undo}");
    let look = styr.look(&id, &point).await?;
    let want = [("change", "README.md"), ("remove", "made/by agent.txt"), ("restore", "old.txt")];
    assert_eq!(paths(&look), want.map(|(a, b)| (a.to_string(), b.to_string())), "{look}");
    assert_eq!(all_in(&copy)?, after, "looking changes nothing");
    styr.back(&id, &point, &look).await?;
    let first = all_in(&dir.path().join("project"))?.into_iter().filter(|(p, _)| !p.starts_with(".git") && !p.starts_with(".claude"));
    assert_eq!(all_in(&copy)?, first.collect(), "as the project was");
    assert!(!copy.join("made").exists(), "nor is an empty folder left");
    assert_eq!(users_git(&copy)?, git_after, "refs, reflog, stash, branch and index");

    // It can be undone too, also after a restart.
    styr.quit().await?;
    let styr = Styr::start(dir.path()).await?;
    let undo = styr.undo(&id).await?;
    let before = undo["points"].as_array().context("points")?.iter().find(|p| p["back"] == true).context("a way back")?.clone();
    assert!(before["done"] == true && before["note"].as_i64() > Some(0), "{undo}");
    let look = styr.look(&id, &before).await?;
    styr.back(&id, &before, &look).await?;
    assert_eq!(all_in(&copy)?, after);
    styr.quit().await
}

#[tokio::test]
async fn nothing_is_put_back_that_the_user_has_not_seen_or_while_the_agent_works() -> Result<()> {
    let dir = new_project()?;
    let styr = Styr::start(dir.path()).await?;
    let id = styr.begin(dir.path(), "edit files", true).await?;
    styr.rest(&id, 1).await?;
    let copy = place(dir.path(), &id);
    let point = styr.undo(&id).await?["points"][0].clone();
    let look = styr.look(&id, &point).await?;
    std::fs::write(copy.join("mine.txt"), "written after the look")?;
    let before = all_in(&copy)?;
    let why = styr.back(&id, &point, &look).await.expect_err("changed since").to_string();
    assert!(why.contains("changed since you looked"), "{why}");
    assert_eq!(all_in(&copy)?, before);

    let look = styr.look(&id, &point).await?;
    styr.send(&id, "långsamt").await?;
    for _ in 0..2 {
        let why = styr.back(&id, &point, &look).await.expect_err("working").to_string();
        assert!(why.contains("agent is working"), "{why}");
        styr.look(&id, &point).await.expect_err("the files are moving");
    }
    // Written meanwhile, so it has no point of its own, and says so.
    styr.send(&id, "hej").await?;
    let missing = until("the reason", async || {
        styr.undo(&id).await.ok()?["points"].as_array()?.iter().find_map(|p| p["missing"].as_str().map(String::from))
    });
    let missing = missing.await?;
    assert!(missing.contains("while the agent was working"), "{missing}");
    assert_eq!(all_in(&copy)?, before);
    std::fs::write(dir.path().join("project/go"), "")?;
    std::fs::write(copy.join("go"), "")?;
    styr.rest(&id, 2).await?;
    styr.quit().await
}

#[tokio::test]
async fn commits_stay_and_are_told() -> Result<()> {
    let dir = new_project()?;
    let styr = Styr::start(dir.path()).await?;
    let id = styr.begin(dir.path(), "commit files", true).await?;
    styr.rest(&id, 1).await?;
    let copy = place(dir.path(), &id);
    let head = git(&copy, &["rev-parse", "HEAD"])?;
    let point = styr.undo(&id).await?["points"][0].clone();
    let look = styr.look(&id, &point).await?;
    assert_eq!(look["commits"], 1, "{look}");
    styr.back(&id, &point, &look).await?;
    assert_eq!(git(&copy, &["rev-parse", "HEAD"])?, head);
    assert_eq!(std::fs::read(copy.join("old.txt"))?, b"old");
    styr.quit().await
}

#[tokio::test]
async fn the_users_own_folder_has_no_undo_and_says_why() -> Result<()> {
    let dir = new_project()?;
    let styr = Styr::start(dir.path()).await?;
    let id = styr.begin(dir.path(), "edit files", false).await?;
    styr.rest(&id, 1).await?;
    let undo = styr.undo(&id).await?;
    assert_eq!(undo["offered"], false);
    assert!(undo["why"].as_str().is_some_and(|w| w.contains("own folder")), "{undo}");
    assert_eq!(undo["points"], json!([]));
    assert!(styr.get(&format!("/api/threads/{id}/undo/1")).await.is_err());
    styr.quit().await
}

#[tokio::test]
async fn a_message_is_sent_also_when_nothing_can_be_remembered() -> Result<()> {
    let dir = new_project()?;
    let styr = Styr::start(dir.path()).await?;
    let id = styr.begin(dir.path(), "hej", true).await?;
    styr.rest(&id, 1).await?;
    // A file where the store should be, as after a full or broken disk.
    let store = dir.path().join("project/.git/worktrees").join(styrd::copy::name(&id)).join("styr-undo");
    assert!(store.is_dir(), "outside everything that is the user's");
    std::fs::remove_dir_all(&store)?;
    std::fs::write(&store, "")?;
    styr.send(&id, "edit files").await?;
    styr.rest(&id, 2).await?;
    assert_eq!(std::fs::read(place(dir.path(), &id).join("README.md"))?, b"changed by the agent", "it was sent");
    // Nothing could be written about it either. A message without a point is shown as one that cannot be undone.
    assert_eq!(styr.undo(&id).await?["points"], json!([]));

    // With the store in place again the next message has a point, and so has a reason when only the snapshot fails.
    std::fs::remove_file(&store)?;
    styr.send(&id, "hej").await?;
    styr.rest(&id, 3).await?;
    assert!(styr.undo(&id).await?["points"][0]["missing"].is_null());
    std::fs::remove_dir_all(store.join("objects"))?;
    std::fs::write(store.join("objects"), "")?;
    std::fs::write(place(dir.path(), &id).join("new.txt"), "new")?;
    styr.send(&id, "hej").await?;
    styr.rest(&id, 4).await?;
    let undo = styr.undo(&id).await?;
    assert!(undo["points"][1]["missing"].as_str().is_some_and(|why| why.contains("could not save the files")), "{undo}");
    styr.quit().await
}

/// The process is killed at any time while many files go back. Whatever is there then, every version of every file can be had.
#[tokio::test]
async fn killed_halfway_nothing_is_lost() -> Result<()> {
    let dir = new_project()?;
    // Windows takes many times as long to force each file to the disk.
    let many = if cfg!(windows) { 100 } else { 400 };
    for n in 0..many {
        std::fs::write(dir.path().join(format!("project/src/{n}.txt")), format!("first {n}"))?;
    }
    git(&dir.path().join("project"), &["add", "."])?;
    git(&dir.path().join("project"), &["commit", "--quiet", "-m", "many"])?;
    let mut styr = Styr::start(dir.path()).await?;
    let id = styr.begin(dir.path(), "edit files", true).await?;
    styr.rest(&id, 1).await?;
    let copy = place(dir.path(), &id);
    let mut cut = 0;
    for round in 0..14u64 {
        for n in 0..many {
            std::fs::write(copy.join(format!("src/{n}.txt")), format!("work of round {round} in {n}"))?;
        }
        let whole = all_in(&copy)?;
        let point = styr.undo(&id).await?["points"][0].clone();
        let look = styr.look(&id, &point).await?;
        let store = dir.path().join("project/.git/worktrees").join(styrd::copy::name(&id)).join("styr-undo");
        let aside = || {
            std::fs::read_dir(&store)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("old-"))
                .count()
        };
        let earlier = aside();
        let kill = async {
            // From when the first file is moved, so most rounds end halfway.
            while aside() == earlier {
                tokio::time::sleep(Duration::from_micros(200)).await;
            }
            tokio::time::sleep(Duration::from_micros(round * 700)).await;
        };
        tokio::select! {
            _ = styr.back(&id, &point, &look) => {}
            () = kill => {}
        }
        styr.process.kill().await?;
        styr = Styr::start(dir.path()).await?;
        let undo = styr.undo(&id).await?;
        let points = undo["points"].as_array().context("points")?;
        let before = points.iter().rfind(|p| p["back"] == true).context("the state before was saved first")?.clone();
        cut += usize::from(before["done"] != true);
        // Forward to what was there, byte for byte, and then all the way back.
        let look = styr.look(&id, &before).await?;
        if !paths(&look).is_empty() {
            styr.back(&id, &before, &look).await?;
        }
        assert!(all_in(&copy)? == whole, "round {round} did not come back byte for byte");
        let look = styr.look(&id, &point).await?;
        styr.back(&id, &point, &look).await?;
        assert_eq!(std::fs::read(copy.join("src/7.txt"))?, b"first 7");
        assert_eq!(std::fs::read(copy.join("old.txt"))?, b"old");
        assert!(styr.undo(&id).await?["points"].as_array().context("points")?.iter().all(|p| p["back"] != true || p["done"] == true));
    }
    assert!(cut > 3, "only {cut} rounds were cut off halfway");
    styr.quit().await
}

/// A pipe named .gitignore in the copy: the message goes, but can Styr close?
#[cfg(unix)]
#[tokio::test]
async fn styr_can_close_when_git_waits_for_ever() -> Result<()> {
    let dir = new_project()?;
    let mut styr = Styr::start(dir.path()).await?;
    let id = styr.begin(dir.path(), "hej", true).await?;
    styr.rest(&id, 1).await?;
    let copy = place(dir.path(), &id);
    std::fs::create_dir(copy.join("x"))?;
    ensure!(std::process::Command::new("mkfifo").arg(copy.join("x/.gitignore")).status()?.success());
    styr.send(&id, "hej").await?;
    styr.rest(&id, 2).await?;
    styr.post("/api/quit", json!({})).await?;
    let ended = tokio::time::timeout(Duration::from_secs(15), styr.process.wait()).await;
    let alive = ended.is_err();
    styr.process.kill().await.ok();
    std::process::Command::new("sh").arg("-c").arg(format!("timeout 1 sh -c 'echo > {}'", copy.join("x/.gitignore").display())).status()?;
    ensure!(!alive, "Styr did not end in 15 seconds and still holds its data folder");
    Ok(())
}
