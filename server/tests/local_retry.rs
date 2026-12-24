//! A local message that an agent may already have acted on stays uncertain when the retry the user confirmed is not read, also
//! after a restart. One that no agent ever got keeps its ordinary retry. The real server on a loopback port and a data folder of
//! its own. The fake agent is wrapped in a shell script that notes what it was sent and what it finished, so this runs on Unix only.
#![cfg(unix)]
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

const TEXT: &str = "do the work once";

struct Styr {
    process: tokio::process::Child,
    http: reqwest::Client,
    port: u16,
    token: String,
}

impl Styr {
    async fn start(dir: &Path, agent: &str) -> Result<Self> {
        let home = dir.join("home");
        std::fs::remove_file(home.join("port")).ok();
        let process = common::styrd()
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", dir.join(agent))
            .env("NOTES", dir)
            .env_remove("STYR_DEV_ORIGIN")
            .spawn()?;
        let port = until("the server", async || std::fs::read_to_string(home.join("port")).ok()?.parse().ok()).await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let styr = Self { process, http: reqwest::Client::builder().no_proxy().build()?, port, token };
        styr.post("/api/trust", json!({ "cwd": dir.join("project") })).await?;
        Ok(styr)
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let url = format!("http://127.0.0.1:{}{path}", self.port);
        let answer = self.http.post(url).bearer_auth(&self.token).json(&body).send().await?;
        let (status, body) = (answer.status(), answer.json().await?);
        ensure!(status.is_success(), "{path}: {status} {body}");
        Ok(body)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let url = format!("http://127.0.0.1:{}{path}", self.port);
        Ok(self.http.get(url).bearer_auth(&self.token).send().await?.error_for_status()?.json().await?)
    }

    async fn begin(&self, dir: &Path) -> Result<String> {
        let first = json!({ "cwd": dir.join("project"), "text": TEXT, "uuid": uuid::Uuid::new_v4().to_string() });
        Ok(self.post("/api/threads", first).await?["id"].as_str().context("id")?.into())
    }

    /// The UUID and status of the only message with the text `said`.
    async fn message(&self, id: &str, said: &str) -> Result<(String, String)> {
        let items = self.get(&format!("/api/threads/{id}")).await?["items"].clone();
        let mine: Vec<_> = items.as_array().context("items")?.iter().filter(|i| i["kind"] == "user" && i["text"] == said).collect();
        ensure!(mine.len() == 1, "{} messages instead of one", mine.len());
        Ok((mine[0]["uuid"].as_str().context("uuid")?.into(), mine[0]["status"].as_str().context("status")?.into()))
    }

    async fn is(&self, id: &str, said: &str, status: &str) -> Result<()> {
        until(status, async || (self.message(id, said).await.ok()?.1 == status).then_some(())).await
    }

    async fn again(&self, id: &str, confirm: bool) -> Result<()> {
        let uuid = self.message(id, TEXT).await?.0;
        self.post(&format!("/api/threads/{id}/again"), json!({ "uuid": uuid, "confirm_uncertain": confirm })).await?;
        Ok(())
    }

    /// It is uncertain, and nothing happens without a new yes.
    async fn needs_a_yes(&self, dir: &Path, id: &str) -> Result<()> {
        let before = (self.message(id, TEXT).await?, noted(dir));
        ensure!(before.0.1 == "uncertain", "the message is {}", before.0.1);
        let error = self.again(id, false).await.err().context("sent again without a warning")?.to_string();
        ensure!(error.contains("400") && error.contains("Delivery uncertain"), "{error}");
        // Long enough for an agent that should not be there to show up.
        tokio::time::sleep(Duration::from_millis(300)).await;
        ensure!((self.message(id, TEXT).await?, noted(dir)) == before, "a refused retry changed something");
        ensure!(self.unsent().await? == 1);
        Ok(())
    }

    async fn unsent(&self) -> Result<u64> {
        self.get("/api/state").await?["threads"][0]["unsent"].as_u64().context("unsent")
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

/// How many times an agent was sent the text, and how many times one finished it.
fn noted(dir: &Path) -> (usize, usize) {
    let count = |file| std::fs::read_to_string(dir.join(file)).unwrap_or_default().lines().filter(|l| l.contains(TEXT)).count();
    (count("sent"), count("done"))
}

/// `agent` works as usual, `unheard` does the work but nothing it says gets out, and `broken` ends before it reads.
fn new_project() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join("project"))?;
    let works = |out: &str| {
        format!(
            "#!/bin/sh\ntee -a \"$NOTES/sent\" | '{}' \"$@\" | while IFS= read -r line; do\n  case \"$line\" in *'\"type\":\"assistant\"'*) \
             printf '%s\\n' \"$line\" >> \"$NOTES/done\" ;; esac\n  {out}\ndone\n",
            env!("CARGO_BIN_EXE_fake_claude")
        )
    };
    let broken = "#!/bin/sh\necho 'could not start' >&2\nexit 3\n".to_string();
    for (name, script) in [("agent", works("printf '%s\\n' \"$line\"")), ("unheard", works(":")), ("broken", broken)] {
        std::fs::write(dir.path().join(name), script)?;
        std::fs::set_permissions(dir.path().join(name), PermissionsExt::from_mode(0o755))?;
    }
    Ok(dir)
}

/// The agent finishes the work, but the server is killed before it hears even that the message was read.
async fn finished_unheard(dir: &Path) -> Result<String> {
    let mut styr = Styr::start(dir, "unheard").await?;
    let id = styr.begin(dir).await?;
    until("the work", async || (noted(dir) == (1, 1)).then_some(())).await?;
    styr.process.kill().await?;
    Ok(id)
}

/// After a yes the message has not been read, and `sent` agents in all were sent it. Whatever happens next needs a new yes, which
/// gives one more delivery.
async fn still_uncertain(styr: Styr, dir: &Path, id: &str, sent: usize) -> Result<()> {
    until("the retry to end", async || matches!(styr.message(id, TEXT).await.ok()?.1.as_str(), "failed" | "uncertain").then_some(()))
        .await?;
    styr.needs_a_yes(dir, id).await?;
    styr.quit().await?;
    // Another retry that fails, and another restart, make it no more certain.
    let styr = Styr::start(dir, "missing").await?;
    styr.needs_a_yes(dir, id).await?;
    styr.again(id, true).await?;
    styr.needs_a_yes(dir, id).await?;
    styr.quit().await?;

    let styr = Styr::start(dir, "agent").await?;
    styr.needs_a_yes(dir, id).await?;
    ensure!(noted(dir) == (sent, 1), "{:?}", noted(dir));
    styr.again(id, true).await?;
    styr.is(id, TEXT, "read").await?;
    until("the work", async || (noted(dir) == (sent + 1, 2)).then_some(())).await?;
    ensure!(styr.unsent().await? == 0);
    ensure!(styr.again(id, true).await.is_err(), "a read message was sent again");
    styr.quit().await?;
    ensure!(noted(dir) == (sent + 1, 2));
    Ok(())
}

#[tokio::test]
async fn a_confirmed_retry_without_an_agent_stays_uncertain() -> Result<()> {
    let dir = new_project()?;
    let id = finished_unheard(dir.path()).await?;
    let styr = Styr::start(dir.path(), "missing").await?;
    styr.needs_a_yes(dir.path(), &id).await?;
    styr.again(&id, true).await?;
    still_uncertain(styr, dir.path(), &id, 1).await
}

#[tokio::test]
async fn a_confirmed_retry_to_an_agent_that_ends_stays_uncertain() -> Result<()> {
    let dir = new_project()?;
    let id = finished_unheard(dir.path()).await?;
    let styr = Styr::start(dir.path(), "broken").await?;
    styr.again(&id, true).await?;
    still_uncertain(styr, dir.path(), &id, 1).await
}

#[tokio::test]
async fn a_confirmed_retry_without_its_folder_stays_uncertain() -> Result<()> {
    let dir = new_project()?;
    let id = finished_unheard(dir.path()).await?;
    let styr = Styr::start(dir.path(), "agent").await?;
    std::fs::rename(dir.path().join("project"), dir.path().join("away"))?;
    styr.again(&id, true).await?;
    std::fs::rename(dir.path().join("away"), dir.path().join("project"))?;
    still_uncertain(styr, dir.path(), &id, 1).await
}

/// The confirmed retry waits behind other work when the user stops it. `read` asks for what waits to be read at once.
async fn stopped_in_line(work: &str, read: bool) -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let id = finished_unheard(dir).await?;
    let styr = Styr::start(dir, "agent").await?;
    let other = json!({ "uuid": uuid::Uuid::new_v4().to_string(), "text": work });
    styr.post(&format!("/api/threads/{id}/send"), other).await?;
    styr.is(&id, work, "read").await?;
    styr.again(&id, true).await?;
    styr.is(&id, TEXT, "queued").await?;
    styr.post(&format!("/api/threads/{id}/stop"), json!({ "read": read })).await?;
    still_uncertain(styr, dir, &id, 2).await
}

#[tokio::test]
async fn a_confirmed_retry_given_back_by_a_stop_stays_uncertain() -> Result<()> {
    stopped_in_line("långsamt", false).await
}

/// The agent has to be killed, and the next one gets nothing by itself.
#[tokio::test]
async fn a_confirmed_retry_in_line_to_a_deaf_agent_stays_uncertain() -> Result<()> {
    stopped_in_line("döv", true).await
}

#[tokio::test]
async fn a_message_no_agent_ever_got_keeps_its_ordinary_retry() -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let styr = Styr::start(dir, "missing").await?;
    let id = styr.begin(dir).await?;
    styr.is(&id, TEXT, "failed").await?;
    styr.again(&id, false).await?;
    styr.is(&id, TEXT, "failed").await?;
    styr.quit().await?;

    let styr = Styr::start(dir, "agent").await?;
    ensure!(styr.message(&id, TEXT).await?.1 == "failed" && noted(dir) == (0, 0));
    styr.again(&id, false).await?;
    styr.is(&id, TEXT, "read").await?;
    until("the work", async || (noted(dir) == (1, 1)).then_some(())).await?;
    ensure!(styr.unsent().await? == 0);
    styr.quit().await
}
