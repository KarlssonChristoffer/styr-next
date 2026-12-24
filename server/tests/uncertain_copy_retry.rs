//! An uncertain message in a thread with a planned separate copy, when another project has taken the original's place.
//! Confirming that a duplicate is acceptable says nothing about which project it may go to. The real server, real Git and the
//! fake agent, on a loopback port and a data folder of its own.
//!
//! Needs both the original-project check and the uncertain delivery status. The agent is wrapped in a shell script that keeps
//! what each start was sent, so this runs on Unix only.
#![cfg(unix)]
mod common;
use anyhow::{Context, Result, ensure};
use base64::Engine;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const TEXT: &str = "Behåll exakt:  två mellanslag\n\n\t\"citat\" \\ 'x' `y` 🧾\nlast line";
/// Every byte value after the signature, so nothing can be taken for text on the way.
fn picture() -> Vec<u8> {
    b"\x89PNG\r\n\x1a\n".iter().copied().chain(0..=255).collect()
}

struct Styr {
    process: tokio::process::Child,
    http: reqwest::Client,
    port: u16,
    token: String,
}

impl Styr {
    /// `how` far the agent gets with a copy; see `FAKE_COPY` in the fake agent.
    async fn start(dir: &Path, how: &str) -> Result<Self> {
        let home = dir.join("home");
        std::fs::remove_file(home.join("port")).ok();
        let process = common::styrd()
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", dir.join("agent"))
            .env("SEEN", dir.join("seen"))
            .env("FAKE_COPY", how)
            .env_remove("STYR_DEV_ORIGIN")
            .spawn()?;
        let port = until("the server", async || std::fs::read_to_string(home.join("port")).ok()?.parse().ok()).await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let styr = Self { process, http: reqwest::Client::builder().no_proxy().build()?, port, token };
        // Trust covers the path, so it cannot be what stops another project there.
        styr.post("/api/trust", json!({ "cwd": dir.join("project") })).await?;
        Ok(styr)
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let answer = self.http.post(self.url(path)).bearer_auth(&self.token).json(&body).send().await?;
        let (status, body) = (answer.status(), answer.json().await?);
        ensure!(status.is_success(), "{path}: {status} {body}");
        Ok(body)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        Ok(self.http.get(self.url(path)).bearer_auth(&self.token).send().await?.error_for_status()?.json().await?)
    }

    async fn thread(&self) -> Result<Value> {
        let state = self.get("/api/state").await?;
        let threads = state["threads"].as_array().context("threads")?;
        ensure!(threads.len() == 1, "{} threads", threads.len());
        Ok(threads[0].clone())
    }

    /// The only message there is.
    async fn message(&self, id: &str) -> Result<Value> {
        let thread = self.get(&format!("/api/threads/{id}")).await?;
        let users: Vec<_> = thread["items"].as_array().context("items")?.iter().filter(|i| i["kind"] == "user").collect();
        ensure!(users.len() == 1, "{} messages instead of one", users.len());
        Ok(users[0].clone())
    }

    /// The text and picture are what the user gave.
    async fn is_whole(&self, message: &Value) -> Result<()> {
        ensure!(message["text"] == TEXT, "{message}");
        ensure!(message["images"].as_array().is_some_and(|i| i.len() == 1), "{message}");
        let image = self.http.get(self.url(&format!("/api/images/{}", message["images"][0]))).bearer_auth(&self.token);
        let image = image.send().await?.error_for_status()?;
        ensure!(image.headers()["content-type"] == "image/png");
        ensure!(image.bytes().await? == picture(), "the picture changed");
        Ok(())
    }

    async fn retry(&self, id: &str, uuid: &str, confirm: bool) -> Result<Value> {
        self.post(&format!("/api/threads/{id}/again"), json!({ "uuid": uuid, "confirm_uncertain": confirm })).await
    }

    /// Refused with 400 for this reason. Not one row, file or agent start comes of it.
    async fn refused(&self, dir: &Path, id: &str, uuid: &str, confirm: bool, why: &str) -> Result<()> {
        let receipt = format!("/api/threads/{id}/withdraw?uuid={uuid}");
        let all = async || anyhow::Ok((self.get(&receipt).await?, self.thread().await?, rows(dir)?, seen(dir)?, files(dir)?));
        let before = all().await?;
        let error = self.retry(id, uuid, confirm).await.err().context("the retry was accepted")?.to_string();
        ensure!(error.contains("400") && error.contains(why), "{why:?} is not why: {error}");
        // Long enough for an agent that should not be there to show up.
        tokio::time::sleep(Duration::from_millis(300)).await;
        ensure!(all().await? == before, "a refused retry changed something");
        ensure!(before.0["withdrawn"] == false && before.0.get("replacement").is_none(), "{}", before.0);
        ensure!(before.1["unsent"] == 1, "{}", before.1);
        let message = self.message(id).await?;
        ensure!(message["uuid"] == uuid && message["status"] == "uncertain", "{message}");
        self.is_whole(&message).await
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

fn sh(at: &Path, script: &str) -> Result<()> {
    let out = std::process::Command::new("sh").args(["-ec", script]).current_dir(at).output()?;
    ensure!(out.status.success(), "{script}: {}", String::from_utf8_lossy(&out.stderr));
    Ok(())
}

/// Everything saved about messages: the history, the receipts, the links between them and the pictures.
fn rows(dir: &Path) -> Result<Vec<String>> {
    let db = rusqlite::Connection::open_with_flags(dir.join("home/styr.db"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut all = vec![];
    for sql in [
        "SELECT 'item ' || id || thread || data FROM items ORDER BY id",
        "SELECT 'sent ' || uuid || thread FROM sent ORDER BY uuid",
        "SELECT 'first ' || quote(uuid) || quote(thread) FROM first_messages ORDER BY uuid",
        "SELECT 'withdrawn ' || quote(uuid) || quote(thread) FROM withdrawn ORDER BY uuid",
        "SELECT 'replacement ' || uuid || thread || latest FROM replacements ORDER BY uuid",
        "SELECT 'image ' || id || media || hex(bytes) FROM images ORDER BY id",
    ] {
        let mut query = db.prepare(sql)?;
        for row in query.query_map([], |r| r.get(0))? {
            all.push(row?);
        }
    }
    Ok(all)
}

/// The messages each started agent was sent, one entry per start.
fn seen(dir: &Path) -> Result<Vec<(PathBuf, Vec<Value>)>> {
    let mut starts = vec![];
    for file in std::fs::read_dir(dir.join("seen"))? {
        let path = file?.path();
        let said = std::fs::read_to_string(&path)?;
        let lines = said.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
        starts.push((path, lines.filter(|v| v["type"] == "user").collect()));
    }
    starts.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(starts)
}

/// Both projects, the one at the path and the one that was moved.
fn files(dir: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    fn walk(at: &Path, all: &mut Vec<(PathBuf, Vec<u8>)>) -> Result<()> {
        for entry in std::fs::read_dir(at)? {
            let path = entry?.path();
            if path.is_dir() {
                walk(&path, all)?;
                all.push((path, vec![]));
            } else {
                all.push((path.clone(), std::fs::read(&path)?));
            }
        }
        Ok(())
    }
    let mut all = vec![];
    for part in ["project", "moved"].map(|p| dir.join(p)).iter().filter(|p| p.exists()) {
        walk(part, &mut all)?;
    }
    all.sort();
    Ok(all)
}

/// `how` far the first agent got with its copy, and `with` the shell commands that put another project at the path.
async fn confirmed_only_for_the_original(how: &str, with: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let commit = "git add . && git -c user.name=t -c user.email=t@t commit --quiet -m one";
    sh(dir, &format!("mkdir seen project && cd project && git init --quiet && echo a > a.txt && {commit}"))?;
    let agent = format!("#!/bin/sh\ntee \"$SEEN/$$\" | '{}' \"$@\"\n", env!("CARGO_BIN_EXE_fake_claude"));
    std::fs::write(dir.join("agent"), agent)?;
    std::fs::set_permissions(dir.join("agent"), PermissionsExt::from_mode(0o755))?;

    // The agent gets the message, but the server is killed before it hears that it was read.
    let mut styr = Styr::start(dir, how).await?;
    let uuid = uuid::Uuid::new_v4().to_string();
    let data = base64::engine::general_purpose::STANDARD.encode(picture());
    let first = json!({
        "cwd": dir.join("project"), "copy": true, "uuid": uuid, "text": TEXT,
        "images": [{ "media": "image/png", "data": data }]
    });
    let id = styr.post("/api/threads", first).await?["id"].as_str().context("id")?.to_string();
    until("the first agent to get the message", async || {
        let starts = seen(dir).ok()?;
        (starts.iter().any(|s| s.1.len() == 1) && (how == "none" || dir.join("project/stuck").exists())).then_some(())
    })
    .await?;
    styr.process.kill().await?;
    let starts = seen(dir)?.len();

    sh(dir, &format!("mv project moved && {with}"))?;
    // Refused on every attempt, also after another restart.
    for _ in 0..2 {
        let styr = Styr::start(dir, "").await?;
        for confirm in [true, false, true] {
            // Which reason an unconfirmed retry gets does not matter here, only that it is refused.
            let why = if confirm { "not the project this thread was started in" } else { "" };
            styr.refused(dir, &id, &uuid, confirm, why).await?;
        }
        styr.quit().await?;
    }

    // The original comes back while the server runs. It still needs a confirmation.
    let styr = Styr::start(dir, "").await?;
    styr.refused(dir, &id, &uuid, true, "not the project this thread was started in").await?;
    sh(dir, "mv project replaced && mv moved project")?;
    styr.refused(dir, &id, &uuid, false, "Delivery uncertain").await?;
    ensure!(seen(dir)?.len() == starts, "an agent was started without a confirmed retry in the original project");

    styr.retry(&id, &uuid, true).await?;
    until("the answer", async || {
        (styr.thread().await.ok()?["state"] == "idle" && styr.message(&id).await.ok()?["status"] == "read").then_some(())
    })
    .await?;
    let message = styr.message(&id).await?;
    styr.is_whole(&message).await?;
    let next = message["uuid"].as_str().context("uuid")?.to_string();
    ensure!(next != uuid);
    let receipt = styr.get(&format!("/api/threads/{id}/withdraw?uuid={uuid}")).await?;
    ensure!(receipt["replacement"] == next && receipt["withdrawn"] == false, "{receipt}");
    ensure!(styr.thread().await?["unsent"] == 0);

    // What the agent itself was sent.
    let sent = seen(dir)?;
    ensure!(sent.len() == starts + 1, "{} starts for one retry", sent.len() - starts);
    let again: Vec<_> = sent.iter().flat_map(|s| &s.1).filter(|m| m["uuid"] == next).collect();
    ensure!(again.len() == 1, "sent {} times", again.len());
    let image = json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": data } });
    ensure!(again[0]["message"]["content"] == json!([image, { "type": "text", "text": TEXT }]), "{}", again[0]);
    let total = sent.iter().map(|s| s.1.len()).sum::<usize>();
    ensure!(total == 2, "{total} messages instead of the first and one retry");

    // Neither ID can be sent once more, and a restart sends nothing by itself.
    let done = rows(dir)?;
    for used in [&uuid, &next] {
        ensure!(styr.retry(&id, used, true).await.is_err(), "a second retry was accepted");
    }
    ensure!(rows(dir)? == done);
    styr.quit().await?;
    let styr = Styr::start(dir, "").await?;
    ensure!(styr.message(&id).await? == message);
    styr.quit().await?;
    ensure!(seen(dir)?.len() == starts + 1);
    ensure!(!files(dir)?.is_empty() && dir.join("replaced").exists());
    Ok(())
}

const ANOTHER: &str = "mkdir project && cd project && git init --quiet && echo b > b.txt && git add . \
                       && git -c user.name=t -c user.email=t@t commit --quiet -m other";
/// Has everything, also what says that the copy is the thread's own.
const DUPLICATE: &str = "cp -pR moved project";

#[tokio::test]
async fn before_the_copy_was_made_another_project_gets_nothing() -> Result<()> {
    confirmed_only_for_the_original("none", ANOTHER).await
}

#[tokio::test]
async fn before_the_copy_was_made_a_duplicate_gets_nothing() -> Result<()> {
    confirmed_only_for_the_original("none", DUPLICATE).await
}

#[tokio::test]
async fn with_a_copy_made_another_project_gets_nothing() -> Result<()> {
    confirmed_only_for_the_original("held", ANOTHER).await
}

#[tokio::test]
async fn with_a_copy_made_a_duplicate_gets_nothing() -> Result<()> {
    confirmed_only_for_the_original("held", DUPLICATE).await
}
