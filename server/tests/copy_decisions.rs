//! The next agent in a recovered copy, when it asks with the same ID as the one before it.
use anyhow::{Context, Result, ensure};
use futures::StreamExt;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Per case, starting when it gets a slot. A stop alone takes 8 seconds.
const LONGEST: Duration = Duration::from_secs(60);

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
        let process = tokio::process::Command::new(env!("CARGO_BIN_EXE_styrd"))
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
            .env("FAKE_COPY", how)
            .env_remove("STYR_DEV_ORIGIN")
            .kill_on_drop(true)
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

    async fn begin(&self, dir: &Path, text: &str) -> Result<String> {
        let new = json!({ "cwd": project(dir), "text": text, "uuid": uuid::Uuid::new_v4().to_string(), "copy": true });
        Ok(self.post("/api/threads", new).await?["id"].as_str().context("id")?.into())
    }

    /// The first thread that was made.
    async fn thread(&self) -> Result<Value> {
        let threads = self.get("/api/state").await?["threads"].clone();
        threads.as_array().context("threads")?.iter().min_by_key(|t| t["id"].to_string()).cloned().context("no thread")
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
    let out = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(at).output()?;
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

/// What Git knows of as copies.
fn copies(dir: &Path) -> Result<Vec<PathBuf>> {
    let list = git(&project(dir), &["worktree", "list", "--porcelain"])?;
    Ok(list.lines().filter_map(|l| l.strip_prefix("worktree ")).skip(1).map(PathBuf::from).collect())
}

async fn stuck(dir: &Path) -> Result<()> {
    until("the copy", async || project(dir).join("stuck").exists().then_some(())).await
}

fn same(a: &Path, b: &str) -> Result<bool> {
    Ok(a.canonicalize()? == Path::new(b).canonicalize()?)
}

/// The thread works in the only copy there is.
async fn in_only_copy(styr: &Styr, dir: &Path) -> Result<PathBuf> {
    let copies = copies(dir)?;
    ensure!(copies.len() == 1, "{} copies instead of one: {copies:?}", copies.len());
    let thread = styr.thread().await?;
    ensure!(same(&copies[0], thread["cwd"].as_str().context("cwd")?)?, "not in its copy: {thread}");
    Ok(copies[0].clone())
}

/// How the question of the old agent was left.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Left {
    Open,
    /// Allowed, the whole answer written, then cancelled by the agent.
    Cancelled,
    /// Allowed, but only the beginning of the answer reached the agent.
    Half,
}

/// How the old agent was replaced.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Restart,
    Stop,
    StopToRead,
    Died,
}

fn of<'a>(items: &'a [Value], kind: &str) -> Vec<&'a Value> {
    items.iter().filter(|i| i["kind"] == kind).collect()
}

fn open(items: &[Value]) -> Option<String> {
    let mut open = of(items, "ask").into_iter().filter(|a| a["status"] == "open");
    let one = open.next()?["request"].as_str().map(String::from);
    assert!(open.next().is_none(), "one question at a time");
    one
}

impl Styr {
    async fn items(&self, id: &str) -> Result<Vec<Value>> {
        Ok(self.get(&format!("/api/threads/{id}")).await?["items"].as_array().context("items")?.clone())
    }

    async fn see<T>(&self, id: &str, what: &str, found: impl Fn(&[Value]) -> Option<T>) -> Result<T> {
        match until(what, async || found(&self.items(id).await.ok()?)).await {
            Ok(found) => Ok(found),
            Err(e) => {
                let items = self.items(id).await?;
                let short: Vec<_> = items.iter().map(|i| i.to_string().chars().take(160).collect::<String>()).collect();
                Err(e.context(format!("{short:#?} error: {}", self.thread().await?["error"])))
            }
        }
    }

    async fn retry(&self, id: &str, text: &str, restarted: bool) -> Result<()> {
        let find = |items: &[Value]| {
            let item = of(items, "user").into_iter().find(|u| u["text"] == text)?;
            matches!(item["status"].as_str(), Some("failed" | "uncertain")).then(|| item.clone())
        };
        let item = self.see(id, "the unread message", find).await?;
        let expected = if restarted { "uncertain" } else { "failed" };
        ensure!(item["status"] == expected, "unexpected delivery status for {text}: {}", item["status"]);
        let path = format!("/api/threads/{id}/again");
        let uuid = item["uuid"].as_str().context("message UUID")?;
        if restarted {
            let err = self.post(&path, json!({ "uuid": uuid })).await.expect_err("retry needs confirmation");
            ensure!(err.to_string().contains("400 Bad Request") && err.to_string().contains("Delivery uncertain"), "{err}");
            ensure!(find(&self.items(id).await?) == Some(item.clone()), "a refused retry replaced the message");
        }
        self.post(&path, json!({ "uuid": uuid, "confirm_uncertain": restarted })).await?;
        Ok(())
    }

    async fn choose(&self, id: &str, request: &str, choice: &str) -> Result<Value> {
        self.post(&format!("/api/threads/{id}/v1/answer"), json!({ "request": request, "choice": choice })).await
    }
}

async fn replaced(recover_by_restart: bool, left: Left, end: End) -> Result<()> {
    let dir = new_project()?;
    let dir = dir.path();
    let first = if left == Left::Half { "hold half" } else { "cancel and hold" };

    // The start is cut off with a finished copy, and the user sends again.
    let mut styr = Styr::start(dir, "held").await?;
    let id = styr.begin(dir, first).await?;
    stuck(dir).await?;
    if recover_by_restart {
        styr.quit().await?;
        styr = Styr::start(dir, "").await?;
    } else {
        styr.post(&format!("/api/threads/{id}/stop"), json!({})).await?;
    }
    let copy = copies(dir)?.remove(0);
    std::fs::write(copy.join("work.txt"), "mine")?;
    styr.retry(&id, first, recover_by_restart).await?;
    let old = styr.see(&id, "the old question", open).await?;
    in_only_copy(&styr, dir).await?;
    ensure!(styr.thread().await?["copying"].is_null());

    // The replacement agent will use the same request and tool IDs as the old one.
    let follow_up = "one id: ask FIRST, read";
    let send = format!("/api/threads/{id}/send");
    styr.post(&send, json!({ "uuid": uuid::Uuid::new_v4().to_string(), "text": follow_up })).await?;
    let queued = |i: &[Value]| of(i, "user").iter().any(|u| u["text"] == follow_up && u["status"] == "queued").then_some(());
    styr.see(&id, "the message in line", queued).await?;
    let mut half = None;
    match left {
        Left::Open => {}
        Left::Cancelled => {
            styr.choose(&id, &old, "allow").await?;
            std::fs::write(copy.join("cancel"), "")?;
            styr.see(&id, "the cancellation", |i| of(i, "text").iter().any(|t| t["text"] == "cancelled").then_some(())).await?;
        }
        Left::Half => {
            let to = format!("http://127.0.0.1:{}/api/threads/{id}/v1/answer", styr.port);
            let call = styr.http.post(to).bearer_auth(&styr.token).json(&json!({ "request": old, "choice": "allow" }));
            half = Some(tokio::spawn(async move { call.send().await.is_ok_and(|r| r.status().is_success()) }));
            styr.see(&id, "the saved choice", |i| (of(i, "ask")[0]["answer"]["choice"] == "allow").then_some(())).await?;
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }

    match end {
        End::Restart => {
            styr.quit().await?;
            styr = Styr::start(dir, "").await?;
        }
        End::Stop => drop(styr.post(&format!("/api/threads/{id}/stop"), json!({})).await?),
        End::StopToRead => drop(styr.post(&format!("/api/threads/{id}/stop"), json!({ "read": true })).await?),
        End::Died => std::fs::write(copy.join("die"), "")?,
    }
    if end != End::StopToRead {
        styr.retry(&id, follow_up, end == End::Restart).await?;
    }
    if let Some(half) = half {
        ensure!(!half.await?, "an answer that never got through was told as given");
    }

    // The next agent asks with the same ID. It is a question of its own, and nothing answers it but the user.
    // Until a deaf agent is replaced, the old question is still shown as open.
    let new = styr.see(&id, "a fresh question", |i| open(i).filter(|now| *now != old)).await?;
    ensure!(styr.choose(&id, &old, "allow").await.is_err(), "the old decision was taken");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let items = styr.items(&id).await?;
    ensure!(open(&items) == Some(new.clone()), "the fresh question did not stay open");
    let asks = of(&items, "ask");
    ensure!(asks.len() == 2 && asks[1]["input"]["command"] == "FIRST" && asks[1]["answer"].is_null(), "{}", asks[1]);
    ensure!(asks[0]["request"] == old.as_str());
    let was = (asks[0]["status"].as_str().context("status")?, asks[0]["answer"]["choice"].as_str());
    let expected = match (left, end) {
        (Left::Cancelled, _) => ("allowed", Some("allow")),
        (_, End::Stop | End::StopToRead) => ("denied", None),
        (Left::Half, _) => ("gone", Some("allow")),
        (Left::Open, _) => ("gone", None),
    };
    ensure!(was == expected, "history says {was:?}, not {expected:?}");
    let thread = styr.thread().await?;
    ensure!(thread["state"] == "needs_you" && thread["error"].is_null() && thread["unsent"] == 0, "{thread}");

    styr.choose(&id, &new, "deny").await?;
    // A tool result is not proof of receipt. Let the same agent read a later message before it reuses the ID.
    until("first denial read", async || (styr.thread().await.ok()?["state"] == "idle").then_some(())).await?;
    let uuid = uuid::Uuid::new_v4().to_string();
    styr.post(&send, json!({ "uuid": uuid, "text": "one id: ask SECOND, read" })).await?;
    let last = styr.see(&id, "the second question", |i| open(i).filter(|_| of(i, "ask").len() == 3)).await?;
    ensure!(last != new && last != old);
    ensure!(styr.choose(&id, &old, "allow").await.is_err() && styr.choose(&id, &new, "allow").await.is_err());
    styr.choose(&id, &last, "deny").await?;
    until("rest", async || (styr.thread().await.ok()?["state"] == "idle").then_some(())).await?;

    ensure!(in_only_copy(&styr, dir).await? == copy);
    ensure!(std::fs::read_to_string(copy.join("work.txt"))? == "mine");
    ensure!(git(&copy, &["rev-parse", "HEAD"])? == git(&project(dir), &["rev-parse", "HEAD"])?);
    let before = styr.items(&id).await?;
    ensure!(of(&before, "user").iter().any(|u| u["uuid"] == uuid && u["status"] == "read"));
    let replies: Vec<_> = of(&before, "text").into_iter().filter(|t| t["done"] == true).filter_map(|t| t["text"].as_str()).collect();
    ensure!(replies.ends_with(&["[deny]", "[deny]"]), "the agent must read both new denials");
    styr.quit().await?;
    let styr = Styr::start(dir, "").await?;
    ensure!(styr.items(&id).await? == before, "the history changed with a restart");
    let statuses: Vec<_> = of(&before, "ask").iter().map(|a| a["status"].clone()).collect();
    ensure!(statuses == [json!(expected.0), json!("denied"), json!("denied")], "{statuses:?}");
    styr.quit().await
}

async fn every_way(recover_by_restart: bool) {
    let mut all = vec![];
    for left in [Left::Open, Left::Cancelled, Left::Half] {
        for end in [End::Restart, End::Stop, End::StopToRead, End::Died] {
            all.push(async move {
                let case = tokio::time::timeout(LONGEST, replaced(recover_by_restart, left, end)).await;
                (left, end, case.unwrap_or_else(|_| Err(anyhow::anyhow!("took longer than {LONGEST:?}"))))
            });
        }
    }
    let mut failed = 0;
    // Each case runs Git, a server and several agents. Avoid starting 24 copies at once on Windows.
    let mut cases = futures::stream::iter(all).buffer_unordered(2);
    while let Some((left, end, result)) = cases.next().await {
        println!("{left:?} {end:?}: {}", result.as_ref().map_or_else(|e| format!("FAILED {e:#}"), |()| "ok".into()));
        failed += usize::from(result.is_err());
    }
    assert_eq!(failed, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_decision_reaches_the_next_agent_in_a_copy_found_after_a_restart() {
    every_way(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_decision_reaches_the_next_agent_in_a_copy_found_after_a_stop() {
    every_way(false).await;
}
