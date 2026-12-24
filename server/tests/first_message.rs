//! The first message of a new thread, when the server closes or its answer is lost. The whole program, with a fake agent,
//! on a loopback port and a data folder of its own.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A small GIF and its base64.
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";
const GIF_TEXT: &str = "R0lGODlhAQABAAAAADs=";

struct Styr {
    process: tokio::process::Child,
    http: reqwest::Client,
    port: u16,
    token: String,
}

impl Styr {
    async fn start(dir: &Path) -> Result<Self> {
        let home = dir.join("home");
        // The one before this may have been killed and left its port behind.
        std::fs::remove_file(home.join("port")).ok();
        let process = tokio::process::Command::new(env!("CARGO_BIN_EXE_styrd"))
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
            .env("FAKE_PACE", "12")
            .env_remove("STYR_DEV_ORIGIN")
            .kill_on_drop(true)
            .spawn()?;
        let port = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok()) {
                    return port;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let http = reqwest::Client::builder().no_proxy().build()?;
        let styr = Self { process, http, port, token };
        ensure!(styr.post("/api/trust", &json!({ "cwd": dir })).await?.0 == 200);
        Ok(styr)
    }

    async fn post(&self, path: &str, body: &Value) -> Result<(u16, Value)> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        let answer = self.http.post(to).bearer_auth(&self.token).json(body).send().await?;
        Ok((answer.status().as_u16(), answer.json().await?))
    }

    async fn get(&self, path: &str) -> Result<reqwest::Response> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        Ok(self.http.get(to).bearer_auth(&self.token).send().await?.error_for_status()?)
    }

    async fn threads(&self) -> Result<Vec<Value>> {
        let state: Value = self.get("/api/state").await?.json().await?;
        Ok(state["threads"].as_array().context("threads")?.clone())
    }

    async fn items(&self, thread: &str) -> Result<Vec<Value>> {
        let read: Value = self.get(&format!("/api/threads/{thread}")).await?.json().await?;
        Ok(read["items"].as_array().context("items")?.clone())
    }

    /// Sends the first message on a line of its own, and leaves its answer unread.
    async fn create_unheard(&self, new: &Value) -> Result<TcpStream> {
        let body = new.to_string();
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await?;
        let head = format!(
            "POST /api/threads HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.port,
            self.token,
            body.len()
        );
        stream.write_all((head + &body).as_bytes()).await?;
        Ok(stream)
    }

    /// The only thread there is holds the only message there is, with its text and exact picture.
    async fn only_message(&self, text: &str) -> Result<(String, Value)> {
        let threads = self.threads().await?;
        ensure!(threads.len() == 1, "{} threads instead of one", threads.len());
        let id = threads[0]["id"].as_str().context("id")?.to_string();
        let items = self.items(&id).await?;
        let users: Vec<_> = items.iter().filter(|i| i["kind"] == "user").collect();
        ensure!(users.len() == 1, "{} messages instead of one", users.len());
        ensure!(users[0]["text"] == text, "another text");
        let images = users[0]["images"].as_array().context("images")?;
        ensure!(images.len() == 1, "{} images instead of one", images.len());
        let picture = self.get(&format!("/api/images/{}", images[0])).await?.bytes().await?;
        ensure!(picture == GIF, "another picture");
        Ok((id, users[0].clone()))
    }
}

fn first(dir: &Path, text: &str) -> Value {
    let uuid = uuid::Uuid::new_v4().to_string();
    json!({ "cwd": dir, "text": text, "uuid": uuid, "images": [{ "media": "image/gif", "data": GIF_TEXT }] })
}

/// How many rows a table has, read past the server.
fn rows(dir: &Path, table: &str) -> Result<i64> {
    let db = rusqlite::Connection::open(dir.join("home/styr.db"))?;
    Ok(db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
}

/// Closes the server while it makes a thread. False when the two never overlapped: the held write can also keep the
/// server from hearing anything new.
async fn close_while_creating(dir: &Path, new: &Value) -> Result<bool> {
    let mut styr = Styr::start(dir).await?;
    // Holds the creation in its first write, with its thread locked, until shutdown waits in line for that thread.
    let db = rusqlite::Connection::open(dir.join("home/styr.db"))?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let mut line = styr.create_unheard(new).await?;
    tokio::time::timeout(Duration::from_secs(3), async {
        // The list waits for the locked thread. Until then it answers at once.
        while tokio::time::timeout(Duration::from_millis(500), styr.threads()).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .context("the creation never started")?;
    let Ok(quit) = tokio::time::timeout(Duration::from_secs(1), styr.post("/api/quit", &json!({}))).await else {
        return Ok(false);
    };
    ensure!(quit?.0 == 200);
    tokio::time::sleep(Duration::from_millis(200)).await;
    db.execute_batch("COMMIT")?;
    drop(db);
    let mut answer = vec![];
    line.read_to_end(&mut answer).await.ok();
    let answer = String::from_utf8_lossy(&answer).lines().next().unwrap_or("no answer").to_string();
    let status = tokio::time::timeout(Duration::from_secs(10), styr.process.wait()).await??;
    ensure!(status.success(), "{status}");
    println!("answer: {answer}, threads: {}, items: {}", rows(dir, "threads")?, rows(dir, "items")?);
    Ok(true)
}

#[tokio::test]
async fn closing_while_a_thread_is_made_keeps_its_first_message() -> Result<()> {
    let mut tries = 0;
    let (dir, new) = loop {
        let dir = tempfile::tempdir()?;
        let new = first(dir.path(), "lång");
        if close_while_creating(dir.path(), &new).await? {
            break (dir, new);
        }
        tries += 1;
        ensure!(tries < 10, "shutdown never overlapped the creation");
    };

    let styr = Styr::start(dir.path()).await?;
    let (id, message) = styr.only_message("lång").await?;
    assert_eq!(message["status"], "uncertain", "the user decides whether it is sent again");
    assert_eq!(styr.threads().await?[0]["unsent"], 1);
    // The same request again finds the thread, and starts nothing.
    let (status, body) = styr.post("/api/threads", &new).await?;
    assert_eq!((status, body["id"].as_str()), (200, Some(id.as_str())));
    assert_eq!(styr.only_message("lång").await?, (id, message));
    Ok(())
}

#[tokio::test]
async fn a_lost_answer_leads_back_to_the_same_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut styr = Styr::start(dir.path()).await?;
    let new = first(dir.path(), "hej");
    let _line = styr.create_unheard(&new).await?;
    tokio::time::timeout(Duration::from_secs(10), async {
        while styr.threads().await?.first().is_none_or(|t| t["state"] != "idle" || t["unread"] != true) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await??;
    let (id, message) = styr.only_message("hej").await?;
    let said = styr.items(&id).await?.len();

    // Both with the server still running and after it was killed.
    for restarted in [false, true] {
        if restarted {
            styr.process.kill().await?;
            styr = Styr::start(dir.path()).await?;
        }
        let (status, body) = styr.post("/api/threads", &new).await?;
        println!("restarted: {restarted}, threads: {}, same thread: {}", rows(dir.path(), "threads")?, body["id"] == id.as_str());
        assert_eq!((status, body["id"].as_str()), (200, Some(id.as_str())), "sent to another thread");
        assert_eq!(styr.only_message("hej").await?, (id.clone(), message.clone()));
        assert_eq!(styr.threads().await?[0]["state"], "idle", "the agent got it again");
        assert_eq!(styr.items(&id).await?.len(), said);
    }
    Ok(())
}

#[tokio::test]
async fn a_refused_first_message_leaves_no_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let styr = Styr::start(dir.path()).await?;
    let new = first(dir.path(), "hej");
    // With an agent started ahead, which the first attempt takes over.
    ensure!(styr.post("/api/prepare", &json!({ "cwd": dir.path() })).await?.0 == 200);
    let db = rusqlite::Connection::open(dir.path().join("home/styr.db"))?;
    db.execute_batch("CREATE TRIGGER reject_item BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT, 'full'); END;")?;
    let mut left = vec![];
    let nothing = json!({ "cwd": dir.path(), "text": " ", "uuid": uuid::Uuid::new_v4().to_string() });
    let nameless = json!({ "cwd": dir.path(), "text": "hej", "uuid": "" });
    for (what, body) in [("failed write", &new), ("empty message", &nothing), ("no valid ID", &nameless)] {
        let before = rows(dir.path(), "threads")?;
        ensure!(styr.post("/api/threads", body).await?.0 == 400, "{what} was accepted");
        if rows(dir.path(), "threads")? != before || !styr.threads().await?.is_empty() {
            left.push(what);
        }
    }
    assert!(left.is_empty(), "an empty thread was left by: {left:?}");
    assert_eq!((rows(dir.path(), "images")?, rows(dir.path(), "sent")?), (0, 0));
    db.execute_batch("DROP TRIGGER reject_item")?;
    ensure!(styr.post("/api/threads", &new).await?.0 == 200);
    styr.only_message("hej").await?;
    Ok(())
}

#[tokio::test]
async fn the_same_first_message_at_once_makes_one_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let styr = Styr::start(dir.path()).await?;
    let new = first(dir.path(), "hej");
    let answers = futures::future::try_join_all((0..8).map(|_| styr.post("/api/threads", &new))).await?;
    let (id, _) = styr.only_message("hej").await?;
    assert!(answers.iter().all(|(status, body)| *status == 200 && body["id"] == id.as_str()), "{answers:?}");
    Ok(())
}
