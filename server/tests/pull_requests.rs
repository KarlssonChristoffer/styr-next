//! Which pull requests become a thread's own, with the real server and Git and a stand-in for `gh` that lists what it is asked. No
//! network is used.
#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[path = "common/mod.rs"]
mod common;

struct Styr {
    process: tokio::process::Child,
    http: reqwest::Client,
    base: String,
    token: String,
}

/// The folders of one test: `home` for Styr, `project` with a remote, and `bin` with `gh`.
struct Lab(tempfile::TempDir);

impl Lab {
    fn new(remote: &str) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        let lab = Self(tempfile::tempdir()?);
        for folder in ["home", "project", "bin"] {
            std::fs::create_dir(lab.at(folder))?;
        }
        for args in [&["init", "-q", "-b", "work"][..], &["remote", "add", "origin", remote]] {
            let git = std::process::Command::new("git").args(args).current_dir(lab.at("project")).status()?;
            ensure!(git.success());
        }
        let gh = lab.at("bin/gh");
        // Answers for an address it is given, as the real one would. The branch has no pull request.
        std::fs::write(
            &gh,
            "#!/bin/sh\necho \"$*\" >> \"$ASKED\"\ncase \"$3\" in https://*) echo \"{\\\"url\\\":\\\"$3\\\",\\\"state\\\":\\\"OPEN\\\",\
             \\\"headRefName\\\":\\\"work\\\",\\\"statusCheckRollup\\\":[]}\" ;; *) exit 1 ;; esac\n",
        )?;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o700))?;
        Ok(lab)
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.at("asked")).unwrap_or_default()
    }

    async fn start(&self) -> Result<Styr> {
        let home = self.at("home");
        std::fs::remove_file(home.join("port")).ok();
        let path = format!("{}:{}", self.at("bin").display(), std::env::var("PATH")?);
        let process = common::styrd()
            .envs([("STYR_HOME", home.as_os_str()), ("HOME", home.as_os_str()), ("STYR_PORT", "0".as_ref())])
            .envs([("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude").as_ref()), ("ASKED", self.at("asked").as_os_str())])
            .env("PATH", path)
            .spawn()?;
        let port = until("the server", async || std::fs::read_to_string(home.join("port")).ok()?.parse::<u16>().ok()).await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let http = reqwest::Client::builder().no_proxy().build()?;
        Ok(Styr { process, http, base: format!("http://127.0.0.1:{port}/api"), token })
    }
}

async fn until<T>(what: &str, ready: impl AsyncFn() -> Option<T>) -> Result<T> {
    for _ in 0..800 {
        if let Some(found) = ready().await {
            return Ok(found);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    anyhow::bail!("{what} never came")
}

impl Styr {
    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let answer = self.http.post(format!("{}{path}", self.base)).bearer_auth(&self.token).json(&body).send().await?;
        ensure!(answer.status().is_success(), "{path}: {}", answer.status());
        Ok(answer.json().await?)
    }

    async fn thread(&self) -> Option<Value> {
        let state = self.http.get(format!("{}/state", self.base)).bearer_auth(&self.token).send().await.ok()?;
        state.json::<Value>().await.ok()?["threads"].get(0).cloned()
    }

    /// The thread after a turn, when `gh` has been asked this many times in all.
    async fn looked(&self, lab: &Lab, times: usize) -> Result<Value> {
        until("a look at the pull request", async || (lab.asked().lines().count() >= times).then_some(())).await?;
        // What was found is told right after. Nothing shows when it was nothing.
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.thread().await.context("no thread")
    }

    async fn say(&self, cwd: &Path, text: &str) -> Result<String> {
        self.post("/trust", json!({ "cwd": cwd })).await?;
        let new = json!({ "cwd": cwd, "text": text, "uuid": uuid::Uuid::new_v4().to_string() });
        Ok(self.post("/threads", new).await?["id"].as_str().context("no id")?.into())
    }
}

async fn opened(remote: &str, url: &str) -> Result<(Value, String)> {
    let lab = Lab::new(remote)?;
    let mut styr = lab.start().await?;
    styr.say(&lab.at("project"), &format!("shared tool: +gh pr create;-{url}")).await?;
    let mut thread = styr.looked(&lab, 1).await?;
    if lab.asked().lines().count() > 1 || !thread["pr"].is_null() {
        thread = until("the pull request", async || styr.thread().await.filter(|t| t["pr"]["state"] == "OPEN")).await?;
    }
    styr.process.kill().await?;
    Ok((thread["pr"].clone(), lab.asked()))
}

#[tokio::test]
async fn a_pull_request_in_the_projects_repository_is_followed() -> Result<()> {
    for (remote, url) in [
        ("git@github.com:a/b.git", "https://github.com/a/b/pull/1"),
        ("https://code.example.com/team/app.git", "https://code.example.com/team/app/pull/7"),
    ] {
        let (pr, asked) = opened(remote, url).await?;
        assert_eq!((pr["url"].as_str(), pr["mine"].as_bool()), (Some(url), Some(true)), "{asked}");
    }
    Ok(())
}

#[tokio::test]
async fn an_address_from_elsewhere_is_neither_shown_nor_asked() -> Result<()> {
    for url in ["https://outside.example/a/b/pull/1", "https://github.com/other/b/pull/1", "https://github.com@outside.example/a/b/pull/1"]
    {
        let (pr, asked) = opened("git@github.com:a/b.git", url).await?;
        assert!(pr.is_null() && !asked.contains("https://"), "{pr} {asked}");
    }
    Ok(())
}

/// An older version took any address and saved it.
#[tokio::test]
async fn a_saved_address_from_elsewhere_is_dropped_at_the_next_look() -> Result<()> {
    for (url, stays) in [("https://outside.example/a/b/pull/1", false), ("https://github.com/a/b/pull/1", true)] {
        let lab = Lab::new("https://github.com/a/b")?;
        let mut styr = lab.start().await?;
        let id = styr.say(&lab.at("project"), "hej").await?;
        styr.looked(&lab, 1).await?;
        styr.process.kill().await?;
        let db = rusqlite::Connection::open(lab.at("home/styr.db"))?;
        db.execute("UPDATE threads SET data = json_set(data, '$.pr', json(?1))", [json!({ "url": url, "mine": true }).to_string()])?;
        drop(db);
        let mut styr = lab.start().await?;
        styr.post(&format!("/threads/{id}/send"), json!({ "text": "hej", "uuid": uuid::Uuid::new_v4().to_string() })).await?;
        let thread = styr.looked(&lab, 2).await?;
        styr.process.kill().await?;
        assert_eq!(thread["pr"]["url"].as_str(), stays.then_some(url));
        assert_eq!(lab.asked().contains(url), stays, "{}", lab.asked());
    }
    Ok(())
}
