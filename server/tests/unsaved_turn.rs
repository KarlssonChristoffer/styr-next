//! The end of a turn that could not be saved is never shown, and the messages waiting behind it are kept. Fake agent.
use anyhow::{Context, Result, ensure};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;
use styrd::{
    model::{Body, State},
    store::Store,
    threads::Threads,
};
use tokio_tungstenite::tungstenite::Message;

const PICTURE: &str = "R0lGODlhAQABAAAAACw=";

fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// The whole program on a loopback port of its own, with its data in a scratch folder.
struct Server {
    child: tokio::process::Child,
    port: u16,
    key: String,
    http: reqwest::Client,
}

impl Server {
    async fn start(dir: &Path) -> Result<Self> {
        let home = dir.join("home");
        // Left by the server before this one.
        std::fs::remove_file(home.join("port")).ok();
        let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_styrd"))
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
            .env_remove("FAKE_PACE")
            .env_remove("STYR_DEV_ORIGIN")
            .kill_on_drop(true)
            .spawn()?;
        let port = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                // Written last, so the key is there too.
                if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok()) {
                    return port;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        let key = std::fs::read_to_string(home.join("token"))?;
        Ok(Self { child, port, key, http: reqwest::Client::builder().no_proxy().build()? })
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let sent = self.http.post(format!("http://127.0.0.1:{}{path}", self.port)).bearer_auth(&self.key).json(&body).send().await?;
        Ok(sent.error_for_status()?.json().await?)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let got = self.http.get(format!("http://127.0.0.1:{}{path}", self.port)).bearer_auth(&self.key).send().await?;
        Ok(got.error_for_status()?.json().await?)
    }

    async fn thread(&self, id: &str) -> Result<Value> {
        let state = self.get("/api/state").await?;
        Ok(state["threads"].as_array().context("threads")?.iter().find(|t| t["id"] == id).context("thread")?.clone())
    }

    async fn items(&self, id: &str) -> Result<Vec<Value>> {
        Ok(self.get(&format!("/api/threads/{id}")).await?["items"].as_array().context("items")?.clone())
    }

    async fn until(&self, id: &str, what: &str, ok: impl Fn(&Value, &[Value]) -> bool) -> Result<Vec<Value>> {
        for _ in 0..800 {
            let (thread, items) = (self.thread(id).await?, self.items(id).await?);
            if ok(&thread, &items) {
                return Ok(items);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        anyhow::bail!("never: {what}")
    }
}

/// Text, status and number of pictures of what the user wrote.
fn messages(items: &[Value]) -> Vec<(&str, &str, usize)> {
    let mine = items.iter().filter(|i| i["kind"] == "user");
    mine.map(|i| (i["text"].as_str().unwrap(), i["status"].as_str().unwrap(), i["images"].as_array().map_or(0, Vec::len))).collect()
}

#[tokio::test]
async fn an_unsaved_turn_end_is_not_shown_and_the_queue_survives_a_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut server = Server::start(dir.path()).await?;
    server.post("/api/trust", json!({ "cwd": dir.path() })).await?;
    let (mut window, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await?;
    window.send(Message::Text(server.key.clone().into())).await?;
    window.next().await.context("no hello")??;

    // The tool runs until it is stopped, so both messages wait behind it.
    let new = json!({ "cwd": dir.path(), "text": "långsamt", "uuid": new_id() });
    let id = server.post("/api/threads", new).await?["id"].as_str().context("id")?.to_string();
    server.until(&id, "a running tool", |_, i| i.iter().any(|i| i["kind"] == "tool" && i["status"] == "running")).await?;
    let send = format!("/api/threads/{id}/send");
    server.post(&send, json!({ "text": "first", "uuid": new_id(), "images": [{ "media": "image/gif", "data": PICTURE }] })).await?;
    server.post(&send, json!({ "text": "second", "uuid": new_id() })).await?;
    let queued = [("långsamt", "read", 0), ("first", "queued", 1), ("second", "queued", 0)];
    server.until(&id, "two queued messages", |_, i| messages(i) == queued).await?;

    let db = rusqlite::Connection::open(dir.path().join("home").join("styr.db"))?;
    db.execute_batch("CREATE TRIGGER reject_item BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT, 'full'); END;")?;
    server.post(&format!("/api/threads/{id}/stop"), json!({})).await?;
    // From the stop until the thread is told as idle, which comes after everything else about the end of its turn.
    let mut told: Vec<Value> = vec![];
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let Message::Text(text) = window.next().await.context("the window was closed")?? else { continue };
            let news: Value = serde_json::from_str(&text)?;
            let stopping = news["data"]["activity"]["phase"] == "stopping";
            if news["thread"] != id.as_str() || told.is_empty() && !stopping {
                continue;
            }
            let over = news["t"] == "thread" && news["data"]["state"] == "idle";
            told.push(news);
            if over {
                return anyhow::Ok(());
            }
        }
    })
    .await??;

    let items = server.items(&id).await?;
    let saved: HashSet<i64> = items.iter().filter_map(|i| i["id"].as_i64()).collect();
    let phantom: Vec<_> =
        told.iter().filter(|m| m["t"] == "item" && !m["item"]["id"].as_i64().is_some_and(|i| saved.contains(&i))).collect();
    assert!(phantom.is_empty(), "told about something that is not on disk: {phantom:?}");
    assert!(told.windows(2).all(|two| two[1]["rev"].as_i64() == two[0]["rev"].as_i64().map(|r| r + 1)), "a message was skipped");
    assert!(told.iter().all(|m| m["t"] != "drop"), "a message that could not be moved was removed");
    let kept = [("långsamt", "read", 0), ("first", "failed", 1), ("second", "failed", 0)];
    assert_eq!(messages(&items), kept);
    assert_eq!(server.thread(&id).await?["unsent"], 2);

    // Killed, not closed: only what is on disk counts.
    server.child.kill().await?;
    db.execute_batch("DROP TRIGGER reject_item")?;
    drop(db);
    let mut server = Server::start(dir.path()).await?;
    let items = server.items(&id).await?;
    assert_eq!(messages(&items), kept);
    assert_eq!(server.thread(&id).await?["unsent"], 2);

    // Both can still be sent, picture and all, and are there once.
    for (n, text) in ["first", "second"].into_iter().enumerate() {
        let uuid = &items.iter().find(|i| i["text"] == text).context("message")?["uuid"];
        server.post(&format!("/api/threads/{id}/again"), json!({ "uuid": uuid })).await?;
        let over = |t: &Value, i: &[Value]| t["state"] == "idle" && i.iter().filter(|i| i["kind"] == "turn").count() == n + 1;
        server.until(&id, "an answer after the restart", over).await?;
    }
    let items = server.items(&id).await?;
    assert_eq!(messages(&items), [("långsamt", "read", 0), ("first", "read", 1), ("second", "read", 0)]);
    assert_eq!(server.thread(&id).await?["unsent"], 0);
    server.post("/api/quit", json!({})).await?;
    let status = tokio::time::timeout(Duration::from_secs(10), server.child.wait()).await??;
    ensure!(status.success(), "{status}");
    Ok(())
}

/// The other end of a turn: its agent never started. A folder that is gone makes sure of that.
#[tokio::test]
async fn an_unsaved_failed_start_is_not_shown_and_keeps_the_message() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.db");
    let folder = tempfile::tempdir()?;
    let cwd = folder.path().to_string_lossy().into_owned();
    let hub = Threads::new(Store::open(&path)?)?;
    hub.trust(&cwd)?;
    let id = hub.create(&cwd, None, None, false, "test").await?.id;
    folder.close()?;
    rusqlite::Connection::open(&path)?.execute_batch(
        "CREATE TRIGGER reject_turn BEFORE INSERT ON items WHEN NEW.data ->> 'kind' = 'turn'
         BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )?;
    let mut heard = hub.listen();
    hub.send(&id, &new_id(), "keep me", vec![]).await?;
    while let Ok(news) = heard.try_recv() {
        let news: Value = serde_json::from_str(&news)?;
        assert_ne!(news["item"]["kind"], "turn", "told about a turn that is not on disk");
    }
    let thread = hub.list().await.remove(0);
    assert_eq!((thread.state, thread.unsent), (State::Failed, 1));
    assert!(thread.error.is_some(), "the reason is still told with the thread");
    drop(hub);
    let hub = Threads::new(Store::open(&path)?)?;
    let items = hub.read(&id).await?.1;
    let [item] = &items[..] else { anyhow::bail!("expected only the message") };
    assert!(matches!(&item.body, Body::User { text, status, .. } if text == "keep me" && status == "failed"));
    assert_eq!(hub.list().await[0].unsent, 1);
    Ok(())
}
