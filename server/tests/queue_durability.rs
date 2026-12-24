//! A waiting message moves in the history when the agent reads it or the turn ends. When SQLite refuses that move, nothing may
//! be lost, doubled or told wrongly: not then, not after a restart, and not once the disk works again. The whole program,
//! with a fake agent, on a loopback port and a data folder of its own.
//!
//! Unit tests in threads.rs cover a refused insert inside one process. Here the server is real and is really started again.
mod common;
use anyhow::{Context, Result, ensure};
use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

/// Where SQLite says no.
#[derive(Clone, Copy, Debug)]
enum Fault {
    /// Before the old row is taken away.
    Delete,
    /// When the old row is gone, before the new one is there.
    Insert,
    /// When both are done, and only the commit is left.
    Commit,
    /// Not in a move: when a message is marked as read.
    Status,
}

/// Those in a move.
const FAULTS: [Fault; 3] = [Fault::Delete, Fault::Insert, Fault::Commit];

impl Fault {
    /// Lives in the database file, so it is still there after a restart.
    fn begin(self, dir: &Path) -> Result<()> {
        let sql = match self {
            Self::Delete => {
                "CREATE TRIGGER queue_fault BEFORE DELETE ON items WHEN OLD.data ->> 'kind' = 'user'
                 BEGIN SELECT RAISE(ABORT, 'queue_fault'); END;"
            }
            Self::Insert => {
                "CREATE TRIGGER queue_fault BEFORE INSERT ON items WHEN NEW.data ->> 'kind' = 'user'
                 BEGIN SELECT RAISE(ABORT, 'queue_fault'); END;"
            }
            Self::Status => {
                "CREATE TRIGGER queue_fault BEFORE UPDATE ON items WHEN NEW.data ->> 'kind' = 'user'
                 BEGIN SELECT RAISE(ABORT, 'queue_fault'); END;"
            }
            // A deferred foreign key is only looked at by COMMIT.
            Self::Commit => {
                "CREATE TABLE queue_fault_parent (id INTEGER PRIMARY KEY);
                 CREATE TABLE queue_fault_child (id INTEGER REFERENCES queue_fault_parent (id) DEFERRABLE INITIALLY DEFERRED);
                 CREATE TRIGGER queue_fault AFTER INSERT ON items WHEN NEW.data ->> 'kind' = 'user'
                 BEGIN INSERT INTO queue_fault_child VALUES (1); END;"
            }
        };
        Ok(database(dir)?.execute_batch(sql)?)
    }

    fn end(dir: &Path) -> Result<()> {
        let sql = "DROP TRIGGER queue_fault; DROP TABLE IF EXISTS queue_fault_child; DROP TABLE IF EXISTS queue_fault_parent;";
        Ok(database(dir)?.execute_batch(sql)?)
    }

    /// How many writes it has refused, by the server's own log. Zero would make every other check here worth nothing.
    fn refused(dir: &Path) -> Result<usize> {
        let log = std::fs::read_to_string(dir.join("log"))?;
        Ok(log.lines().filter(|l| l.contains("queue_fault") || l.contains("FOREIGN KEY constraint failed")).count())
    }
}

/// The file, read and changed past the server.
fn database(dir: &Path) -> Result<rusqlite::Connection> {
    Ok(rusqlite::Connection::open(dir.join("home/styr.db"))?)
}

fn rows(dir: &Path, table: &str) -> Result<i64> {
    Ok(database(dir)?.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
}

/// What the user wrote, kept to compare with.
#[derive(Clone)]
struct Wrote {
    uuid: String,
    text: String,
    media: &'static str,
    picture: Vec<u8>,
}

impl Wrote {
    /// Text that is easy to damage, and a picture with every byte there is, different for each message.
    fn new(start: &str, media: &'static str, mark: u8) -> Self {
        let text = format!("{start}  åäö 🧪\n\t'one' \"two\" \\three\\ {{\"id\":0}} -- ;\n\nend {mark}");
        let picture = [mark, 0, 0xff].into_iter().chain(0..=255).collect();
        Self { uuid: uuid::Uuid::new_v4().to_string(), text, media, picture }
    }
}

/// A window: hears everything, and builds the thread from it as the real one does.
struct Window {
    socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    thread: String,
    rev: u64,
    items: Vec<Value>,
    /// Every message about this thread since it opened. Their numbers have no gaps.
    heard: Vec<Value>,
}

impl Window {
    /// Listens until it knows as much as the server does now, and checks that both then have the same thread.
    async fn catch_up(&mut self, styr: &Styr) -> Result<()> {
        let now = styr.get(&format!("/api/threads/{}", self.thread)).await?;
        let until = now["rev"].as_u64().context("rev")?;
        while self.rev < until {
            let next = tokio::time::timeout(Duration::from_secs(15), self.socket.next()).await.context("quiet")?;
            let Message::Text(text) = next.context("the socket closed")?? else { continue };
            let m: Value = serde_json::from_str(&text)?;
            if m["thread"] != self.thread.as_str() || m["rev"].as_u64().is_none_or(|r| r <= self.rev) {
                continue;
            }
            ensure!(m["rev"] == self.rev + 1, "a message about the thread is missing after {}", self.rev);
            self.rev += 1;
            match m["t"].as_str().context("t")? {
                "item" => match self.items.iter_mut().find(|i| i["id"] == m["item"]["id"]) {
                    Some(old) => *old = m["item"].clone(),
                    None => self.items.push(m["item"].clone()),
                },
                "more" => {
                    let item = self.items.iter_mut().find(|i| i["id"] == m["id"]).context("more of an unknown text")?;
                    item["text"] = format!("{}{}", item["text"].as_str().unwrap_or(""), m["text"].as_str().unwrap_or("")).into();
                }
                "drop" => {
                    let before = self.items.len();
                    self.items.retain(|i| i["id"] != m["id"]);
                    ensure!(self.items.len() + 1 == before, "told to drop something it never had");
                }
                _ => {}
            }
            self.heard.push(m);
        }
        ensure!(self.rev == until, "the window is ahead of the server");
        let items = now["items"].as_array().context("items")?;
        ensure!(&self.items == items, "the window has another thread than the server");
        Ok(())
    }

    /// What was told about one message, in order.
    fn told(&self, message: &Wrote) -> Vec<(i64, &str)> {
        let about = self.heard.iter().filter(|m| m["item"]["uuid"] == message.uuid.as_str());
        about.filter_map(|m| Some((m["item"]["id"].as_i64()?, m["item"]["status"].as_str()?))).collect()
    }

    fn dropped(&self) -> Vec<i64> {
        self.heard.iter().filter(|m| m["t"] == "drop").filter_map(|m| m["id"].as_i64()).collect()
    }

    /// A move is two messages next to each other: the old one goes, and the same one comes back under a new number.
    fn moved(&self, message: &Wrote, old: i64, new: i64) -> bool {
        self.heard.windows(2).any(|two| {
            let gone = two[0]["t"] == "drop" && two[0]["id"] == old;
            gone && two[1]["item"]["id"] == new && two[1]["item"]["uuid"] == message.uuid.as_str()
        })
    }
}

struct Styr {
    process: tokio::process::Child,
    http: reqwest::Client,
    port: u16,
    token: String,
    dir: PathBuf,
}

impl Styr {
    async fn start(dir: &Path) -> Result<Self> {
        let home = dir.join("home");
        // The one before this may have been killed and left its port behind.
        std::fs::remove_file(home.join("port")).ok();
        let log = std::fs::File::options().create(true).append(true).open(dir.join("log"))?;
        let process = common::styrd()
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
            // The slow tool then runs until there is a file named `go`, not for a time.
            .env("FAKE_PACE", "1")
            .env_remove("FAKE_COPY")
            .env_remove("STYR_DEV_ORIGIN")
            .stderr(log)
            .spawn()?;
        let port = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok()) {
                    return port;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .context("the server never started")?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let http = reqwest::Client::builder().no_proxy().build()?;
        Ok(Self { process, http, port, token, dir: dir.into() })
    }

    /// Killed, as in a crash: nothing gets the time to save or tidy.
    async fn crash_and_start(mut self) -> Result<Self> {
        self.process.kill().await?;
        Self::start(&self.dir).await
    }

    async fn quit(mut self) -> Result<PathBuf> {
        self.post("/api/quit", json!({})).await?;
        let status = tokio::time::timeout(Duration::from_secs(15), self.process.wait()).await??;
        ensure!(status.success(), "{status}");
        Ok(self.dir)
    }

    async fn quit_and_start(self) -> Result<Self> {
        Self::start(&self.quit().await?).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        let answer = self.http.post(to).bearer_auth(&self.token).json(&body).send().await?;
        let (status, body) = (answer.status(), answer.json().await?);
        ensure!(status == 200, "{path}: {status} {body}");
        Ok(body)
    }

    async fn fetch(&self, path: &str) -> Result<reqwest::Response> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        Ok(self.http.get(to).bearer_auth(&self.token).send().await?.error_for_status()?)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        Ok(self.fetch(path).await?.json().await?)
    }

    async fn thread(&self) -> Result<Value> {
        let state = self.get("/api/state").await?;
        let threads = state["threads"].as_array().context("threads")?;
        ensure!(threads.len() == 1, "{} threads instead of one", threads.len());
        Ok(threads[0].clone())
    }

    async fn items(&self, thread: &str) -> Result<Vec<Value>> {
        Ok(self.get(&format!("/api/threads/{thread}")).await?["items"].as_array().context("items")?.clone())
    }

    async fn until(&self, thread: &str, what: &str, ok: impl Fn(&Value, &[Value]) -> bool) -> Result<Vec<Value>> {
        for _ in 0..800 {
            let (about, items) = (self.thread().await?, self.items(thread).await?);
            if ok(&about, &items) {
                return Ok(items);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::bail!("never: {what}\n{}\n{:#?}", self.thread().await?, self.items(thread).await?)
    }

    async fn begin(&self, text: &str) -> Result<String> {
        self.post("/api/trust", json!({ "cwd": self.dir })).await?;
        let new = json!({ "cwd": self.dir, "text": text, "uuid": uuid::Uuid::new_v4().to_string() });
        Ok(self.post("/api/threads", new).await?["id"].as_str().context("id")?.into())
    }

    async fn window(&self, thread: &str) -> Result<Window> {
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ws", self.port)).await?;
        socket.send(Message::Text(self.token.clone().into())).await?;
        let hello = socket.next().await.context("no hello")??;
        ensure!(hello.to_text()?.contains("hello"), "no hello");
        // Read only now, so nothing falls between the two.
        let now = self.get(&format!("/api/threads/{thread}")).await?;
        let items = now["items"].as_array().context("items")?.clone();
        Ok(Window { socket, thread: thread.into(), rev: now["rev"].as_u64().context("rev")?, items, heard: vec![] })
    }

    async fn send(&self, thread: &str, message: &Wrote) -> Result<()> {
        let data = base64::engine::general_purpose::STANDARD.encode(&message.picture);
        let images = json!([{ "media": message.media, "data": data }]);
        let body = json!({ "uuid": message.uuid, "text": message.text, "images": images });
        self.post(&format!("/api/threads/{thread}/send"), body).await?;
        Ok(())
    }

    /// Sends messages while the agent is busy, waits until it has them in line, and gives their numbers.
    async fn queue(&self, thread: &str, messages: [&Wrote; 2]) -> Result<[i64; 2]> {
        let mut ids = [0; 2];
        for (id, message) in ids.iter_mut().zip(messages) {
            self.send(thread, message).await?;
            let waits = |i: &Value| i["uuid"] == message.uuid.as_str() && i["status"] == "queued";
            let items = self.until(thread, "queued", |_, items| items.iter().any(waits)).await?;
            *id = items.iter().find(|i| waits(i)).and_then(|i| i["id"].as_i64()).context("id")?;
        }
        Ok(ids)
    }

    async fn until_asked(&self, thread: &str) -> Result<String> {
        let open = |i: &&Value| i["kind"] == "ask" && i["status"] == "open";
        let items = self.until(thread, "asks", |t, i| t["state"] == "needs_you" && i.iter().any(|i| open(&i))).await?;
        Ok(items.iter().find(open).and_then(|i| i["request"].as_str()).context("request")?.into())
    }

    async fn answer(&self, thread: &str, request: &str) -> Result<()> {
        let answers = json!({ "Vilken färg ska knappen ha?": "Grön" });
        let body = json!({ "request": request, "choice": "allow", "answers": answers });
        self.post(&format!("/api/threads/{thread}/answer"), body).await?;
        Ok(())
    }

    async fn until_tool(&self, thread: &str) -> Result<()> {
        self.until(thread, "tool runs", |t, _| t["activity"]["tool"]["input"].is_object()).await?;
        Ok(())
    }

    /// Resting, after this many turns.
    async fn until_done(&self, thread: &str, turns: usize) -> Result<Vec<Value>> {
        let ended = |items: &[Value]| items.iter().filter(|i| i["kind"] == "turn").count() == turns;
        self.until(thread, "turn is done", |t, i| t["activity"].is_null() && ended(i)).await
    }

    /// Each of these is there exactly once, under this number and status, as the user wrote it, both on disk and to a window.
    /// They are in the order of their numbers. Besides them there are `others` messages without pictures.
    async fn holds(&self, thread: &str, others: usize, messages: &[(&Wrote, i64, &str)]) -> Result<()> {
        let items = self.items(thread).await?;
        let users: Vec<_> = items.iter().filter(|i| i["kind"] == "user").collect();
        ensure!(users.len() == messages.len() + others, "{} messages: {users:#?}", users.len());
        ensure!(items.windows(2).all(|two| two[0]["id"].as_i64() < two[1]["id"].as_i64()), "not in order");
        let db = database(&self.dir)?;
        for (message, id, status) in messages {
            let mine: Vec<_> = users.iter().filter(|i| i["uuid"] == message.uuid.as_str()).collect();
            ensure!(mine.len() == 1, "{} copies of one message: {users:#?}", mine.len());
            let shown = mine[0];
            ensure!((shown["id"].as_i64(), shown["status"].as_str()) == (Some(*id), Some(*status)), "expected {id} {status}: {shown}");
            ensure!(shown["text"] == message.text.as_str(), "another text: {shown}");
            let images = shown["images"].as_array().context("images")?;
            ensure!(images.len() == 1, "{} pictures instead of one", images.len());
            let answer = self.fetch(&format!("/api/images/{}", images[0])).await?;
            ensure!(answer.headers()["content-type"] == message.media, "another kind of picture");
            ensure!(answer.bytes().await? == message.picture, "another picture");

            let saved: String = db.query_row("SELECT data FROM items WHERE id = ?1 AND thread = ?2", (id, thread), |r| r.get(0))?;
            let mut saved: Value = serde_json::from_str(&saved)?;
            saved["id"] = (*id).into();
            // Kept as failed with a mark, for earlier versions. See to_row in server/src/store.rs.
            if *status == "uncertain" {
                let kept = saved.as_object_mut().context("row")?;
                ensure!(kept.remove("uncertain") == Some(true.into()) && kept["status"] == "failed", "kept in another form: {kept:?}");
                kept.insert("status".into(), "uncertain".into());
            }
            ensure!(saved == **shown, "the disk says {saved}, the server {shown}");
        }
        let all = "SELECT COUNT(*) FROM items WHERE data ->> 'kind' = 'user'";
        ensure!(db.query_row(all, [], |r| r.get::<_, i64>(0))? as usize == users.len(), "rows that no window sees");
        let unsent = users.iter().filter(|i| matches!(i["status"].as_str(), Some("failed" | "uncertain"))).count();
        ensure!(self.thread().await?["unsent"] == unsent, "the list does not say {unsent} unsent");
        Ok(())
    }

    /// The same request once more changes nothing: its receipt is still there.
    async fn takes_no_second(&self, thread: &str, messages: [&Wrote; 2]) -> Result<()> {
        let before = (rows(&self.dir, "items")?, rows(&self.dir, "sent")?, rows(&self.dir, "images")?);
        for message in messages {
            self.send(thread, message).await?;
        }
        let after = (rows(&self.dir, "items")?, rows(&self.dir, "sent")?, rows(&self.dir, "images")?);
        ensure!(before == after, "sent again: {before:?} became {after:?}");
        Ok(())
    }
}

/// How many times the agent said it got these words.
fn heard_by_agent(items: &[Value], text: &str) -> usize {
    items.iter().filter(|i| i["kind"] == "text").filter_map(|i| i["text"].as_str()).map(|said| said.matches(text).count()).sum()
}

fn place(items: &[Value], what: impl Fn(&Value) -> bool) -> Result<usize> {
    items.iter().position(what).context("not in the thread")
}

async fn each(scenario: impl AsyncFn(Fault, &Path) -> Result<()>) -> Result<()> {
    for fault in FAULTS {
        let dir = tempfile::tempdir()?;
        scenario(fault, dir.path()).await.with_context(|| format!("{fault:?}"))?;
    }
    Ok(())
}

/// The agent reads two waiting messages, neither can be moved, and the server dies in the same turn.
#[tokio::test]
async fn read_but_not_moved_is_kept_through_a_crash() -> Result<()> {
    each(async |fault, dir| {
        let (one, two) = (Wrote::new("one", "image/png", 1), Wrote::new("two", "image/gif", 2));
        let styr = Styr::start(dir).await?;
        // Reads what waits when the tool ends, and then asks, which holds the turn open.
        let t = styr.begin("långsamt fråga").await?;
        styr.until_tool(&t).await?;
        let mut window = styr.window(&t).await?;
        let [a, b] = styr.queue(&t, [&one, &two]).await?;
        fault.begin(dir)?;
        std::fs::write(dir.join("go"), "")?;
        styr.until_asked(&t).await?;

        ensure!(Fault::refused(dir)? == 2, "{} moves refused instead of two", Fault::refused(dir)?);
        let kept = [(&one, a, "read"), (&two, b, "read")];
        styr.holds(&t, 1, &kept).await?;
        window.catch_up(&styr).await?;
        ensure!(window.dropped().is_empty(), "told to drop {:?}", window.dropped());
        ensure!(window.told(&one) == [(a, "sending"), (a, "queued"), (a, "read")], "{:?}", window.told(&one));
        ensure!(window.told(&two) == [(b, "sending"), (b, "queued"), (b, "read")], "{:?}", window.told(&two));
        let read = styr.items(&t).await?;
        ensure!([&one, &two].iter().all(|m| heard_by_agent(&read, &m.text) == 1), "not read exactly once");

        // The disk is still broken at the first start, and works at the second.
        let styr = styr.crash_and_start().await?;
        styr.holds(&t, 1, &kept).await?;
        ensure!(styr.thread().await?["state"] == "failed", "the cut-off turn is not told");
        styr.takes_no_second(&t, [&one, &two]).await?;
        Fault::end(dir)?;
        let styr = styr.crash_and_start().await?;
        styr.holds(&t, 1, &kept).await?;

        // Moving works again for new messages, and leaves the old ones alone.
        std::fs::remove_file(dir.join("go"))?;
        let (three, four) = (Wrote::new("three", "image/webp", 3), Wrote::new("four", "image/jpeg", 4));
        styr.post(&format!("/api/threads/{t}/send"), json!({ "text": "långsamt", "uuid": uuid::Uuid::new_v4().to_string() })).await?;
        styr.until_tool(&t).await?;
        let mut window = styr.window(&t).await?;
        let [c, d] = styr.queue(&t, [&three, &four]).await?;
        std::fs::write(dir.join("go"), "")?;
        let items = styr.until_done(&t, 1).await?;
        window.catch_up(&styr).await?;
        ensure!(window.dropped() == [c, d], "told to drop {:?}", window.dropped());
        let new_c = window.told(&three).last().context("three")?.0;
        let new_d = window.told(&four).last().context("four")?.0;
        ensure!(window.moved(&three, c, new_c) && window.moved(&four, d, new_d), "a move was told in pieces");
        ensure!(heard_by_agent(&items, &one.text) == 1, "an old message was sent again");
        let all = [kept[0], kept[1], (&three, new_c, "read"), (&four, new_d, "read")];
        styr.holds(&t, 2, &all).await?;
        let styr = styr.quit_and_start().await?;
        styr.holds(&t, 2, &all).await?;
        ensure!(styr.items(&t).await? == items, "a restart at rest changed the thread");
        ensure!((rows(dir, "sent")?, rows(dir, "images")?) == (6, 4), "receipts or pictures were added or lost");
        Ok(())
    })
    .await
}

/// A turn ends with two messages waiting for the next one. Neither can be moved, the first starts the next turn, and the
/// server dies with the second still waiting.
#[tokio::test]
async fn waiting_at_the_end_of_a_turn_is_kept_through_a_crash() -> Result<()> {
    each(async |fault, dir| {
        let (one, two) = (Wrote::new("långsamt", "image/png", 1), Wrote::new("two", "image/gif", 2));
        let styr = Styr::start(dir).await?;
        let t = styr.begin("fråga").await?;
        let request = styr.until_asked(&t).await?;
        let mut window = styr.window(&t).await?;
        let [a, b] = styr.queue(&t, [&one, &two]).await?;
        fault.begin(dir)?;
        styr.answer(&t, &request).await?;
        styr.until_tool(&t).await?;

        ensure!(Fault::refused(dir)? == 2, "{} moves refused instead of two", Fault::refused(dir)?);
        styr.holds(&t, 1, &[(&one, a, "read"), (&two, b, "queued")]).await?;
        window.catch_up(&styr).await?;
        ensure!(window.dropped().is_empty(), "told to drop {:?}", window.dropped());
        ensure!(window.told(&one) == [(a, "sending"), (a, "queued"), (a, "read")], "{:?}", window.told(&one));
        ensure!(window.told(&two) == [(b, "sending"), (b, "queued")], "{:?}", window.told(&two));

        let styr = styr.crash_and_start().await?;
        let kept = [(&one, a, "read"), (&two, b, "uncertain")];
        styr.holds(&t, 1, &kept).await?;
        styr.takes_no_second(&t, [&one, &two]).await?;
        Fault::end(dir)?;
        let styr = styr.crash_and_start().await?;
        styr.holds(&t, 1, &kept).await?;

        // The user sends it once more. It gets a new name, and is still the only one.
        let mut window = styr.window(&t).await?;
        styr.post(&format!("/api/threads/{t}/again"), json!({ "uuid": two.uuid, "confirm_uncertain": true })).await?;
        let items = styr.until_done(&t, 2).await?;
        window.catch_up(&styr).await?;
        ensure!(window.dropped() == [b], "told to drop {:?}", window.dropped());
        let next = items.iter().rfind(|i| i["kind"] == "user").context("message")?;
        let (id, uuid) = (next["id"].as_i64().context("id")?, next["uuid"].as_str().context("uuid")?.to_string());
        ensure!(uuid != two.uuid && id > b, "the message was not replaced: {next}");
        let again = Wrote { uuid, ..two.clone() };
        ensure!(window.moved(&again, b, id), "the replacement was told in pieces");
        ensure!(heard_by_agent(&items, &again.text) == 1, "not read exactly once");
        let all = [kept[0], (&again, id, "read")];
        styr.holds(&t, 1, &all).await?;
        let styr = styr.quit_and_start().await?;
        styr.holds(&t, 1, &all).await?;
        ensure!((rows(dir, "sent")?, rows(dir, "images")?) == (4, 2), "receipts or pictures were added or lost");
        Ok(())
    })
    .await
}

/// The move at the end of a turn fails, and the disk works again before the message is read. It then moves, once.
#[tokio::test]
async fn a_message_that_could_not_be_moved_is_moved_later() -> Result<()> {
    each(async |fault, dir| {
        let (one, two) = (Wrote::new("långsamt", "image/png", 1), Wrote::new("two", "image/gif", 2));
        let styr = Styr::start(dir).await?;
        let t = styr.begin("fråga").await?;
        let request = styr.until_asked(&t).await?;
        let mut window = styr.window(&t).await?;
        let [a, b] = styr.queue(&t, [&one, &two]).await?;
        fault.begin(dir)?;
        styr.answer(&t, &request).await?;
        styr.until_tool(&t).await?;
        ensure!(Fault::refused(dir)? == 2, "{} moves refused instead of two", Fault::refused(dir)?);
        styr.holds(&t, 1, &[(&one, a, "read"), (&two, b, "queued")]).await?;

        Fault::end(dir)?;
        std::fs::write(dir.join("go"), "")?;
        let items = styr.until_done(&t, 2).await?;
        window.catch_up(&styr).await?;
        ensure!(window.dropped() == [b], "told to drop {:?}", window.dropped());
        let new = window.told(&two).last().context("two")?.0;
        ensure!(window.moved(&two, b, new), "the move was told in pieces");
        ensure!(window.told(&two) == [(b, "sending"), (b, "queued"), (b, "read"), (new, "read")], "{:?}", window.told(&two));
        // After the step where the agent read it, and before what it said about it.
        let at = place(&items, |i| i["id"] == new)?;
        ensure!(place(&items, |i| i["kind"] == "tool")? < at, "above the step it was read after");
        ensure!(place(&items, |i| i["text"].as_str().is_some_and(|s| s.contains("Uppfattat")))? == at + 1, "not by its answer");

        let all = [(&one, a, "read"), (&two, new, "read")];
        styr.holds(&t, 1, &all).await?;
        let styr = styr.crash_and_start().await?;
        styr.holds(&t, 1, &all).await?;
        ensure!(styr.items(&t).await? == items, "a restart at rest changed the thread");
        styr.takes_no_second(&t, [&one, &two]).await?;
        ensure!((rows(dir, "sent")?, rows(dir, "images")?) == (3, 2), "receipts or pictures were added or lost");
        Ok(())
    })
    .await
}

/// The user stops the turn. What was never read is given back, but cannot be moved below the end of the turn.
#[tokio::test]
async fn given_back_by_a_stop_is_kept_and_can_be_sent_again() -> Result<()> {
    each(async |fault, dir| {
        let (one, two) = (Wrote::new("one", "image/png", 1), Wrote::new("two", "image/gif", 2));
        let styr = Styr::start(dir).await?;
        let t = styr.begin("långsamt").await?;
        styr.until_tool(&t).await?;
        let mut window = styr.window(&t).await?;
        let [a, b] = styr.queue(&t, [&one, &two]).await?;
        fault.begin(dir)?;
        styr.post(&format!("/api/threads/{t}/stop"), json!({})).await?;
        let stopped = styr.until_done(&t, 1).await?;

        ensure!(Fault::refused(dir)? == 2, "{} moves refused instead of two", Fault::refused(dir)?);
        let kept = [(&one, a, "failed"), (&two, b, "failed")];
        styr.holds(&t, 1, &kept).await?;
        window.catch_up(&styr).await?;
        ensure!(window.dropped().is_empty(), "told to drop {:?}", window.dropped());
        ensure!(window.told(&one) == [(a, "sending"), (a, "queued"), (a, "failed")], "{:?}", window.told(&one));
        ensure!(window.told(&two) == [(b, "sending"), (b, "queued"), (b, "failed")], "{:?}", window.told(&two));

        let styr = styr.quit_and_start().await?;
        styr.holds(&t, 1, &kept).await?;
        ensure!(styr.items(&t).await? == stopped, "a restart at rest changed the thread");
        styr.takes_no_second(&t, [&one, &two]).await?;

        // No restart between the disk working again and the retry.
        Fault::end(dir)?;
        let mut all = vec![];
        for (turns, message) in [(2, one), (3, two)] {
            styr.post(&format!("/api/threads/{t}/again"), json!({ "uuid": message.uuid })).await?;
            let items = styr.until_done(&t, turns).await?;
            let next = items.iter().rfind(|i| i["kind"] == "user").context("message")?;
            let (id, uuid) = (next["id"].as_i64().context("id")?, next["uuid"].as_str().context("uuid")?.to_string());
            ensure!(uuid != message.uuid && heard_by_agent(&items, &message.text) == 1, "not sent again exactly once");
            all.push((Wrote { uuid, ..message }, id));
        }
        let all: Vec<_> = all.iter().map(|(message, id)| (message, *id, "read")).collect();
        styr.holds(&t, 1, &all).await?;
        let styr = styr.crash_and_start().await?;
        styr.holds(&t, 1, &all).await?;
        ensure!((rows(dir, "sent")?, rows(dir, "images")?) == (5, 2), "receipts or pictures were added or lost");
        Ok(())
    })
    .await
}

enum Recovery {
    Quit,
    NextTurn,
    Minute,
    StillBlocked,
}

async fn read_but_not_saved_as_read(recovery: Recovery) -> Result<()> {
    let started = std::time::Instant::now();
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let (one, two) = (Wrote::new("långsamt", "image/png", 1), Wrote::new("two", "image/gif", 2));
    let styr = Styr::start(dir).await?;
    let t = styr.begin("hej").await?;
    styr.until_done(&t, 1).await?;
    let mut window = styr.window(&t).await?;
    Fault::Status.begin(dir)?;
    styr.send(&t, &one).await?;
    styr.until_tool(&t).await?;
    styr.send(&t, &two).await?;
    let line = |i: &Value| i["uuid"] == two.uuid.as_str() && i["status"] == "queued";
    styr.until(&t, "queued", |_, items| items.iter().any(line)).await?;
    std::fs::write(dir.join("go"), "")?;
    let items = styr.until_done(&t, 2).await?;
    window.catch_up(&styr).await?;

    ensure!(Fault::refused(dir)? >= 2, "nothing was refused");
    ensure!([&one, &two].iter().all(|m| heard_by_agent(&items, &m.text) == 1), "not read exactly once");
    for message in [&one, &two] {
        let shown = items.iter().find(|i| i["uuid"] == message.uuid.as_str()).context("message")?;
        ensure!(shown["status"] == "read", "read by the agent, but shown as {}", shown["status"]);
        let again = styr.post(&format!("/api/threads/{t}/again"), json!({ "uuid": message.uuid })).await;
        ensure!(again.is_err(), "it could be sent once more");
    }

    let disk_reads = || {
        database(dir)?
            .query_row(
                "SELECT COUNT(*) FROM items WHERE data ->> 'uuid' IN (?1, ?2) AND data ->> 'status' = 'read'",
                (&one.uuid, &two.uuid),
                |row| row.get::<_, i64>(0),
            )
            .map_err(anyhow::Error::from)
    };
    ensure!(disk_reads()? == 0, "the failed writes must still be pending");
    if matches!(recovery, Recovery::StillBlocked) {
        styr.quit().await?;
        ensure!(disk_reads()? == 0, "the final attempt must fail too");
        Fault::end(dir)?;
        let mut expected = items;
        for row in &mut expected {
            if row["uuid"] == one.uuid || row["uuid"] == two.uuid {
                row["status"] = "uncertain".into();
            }
        }
        let again = format!("/api/threads/{t}/again");
        let mut restarted = Styr::start(dir).await?;
        for opening in 1..=2 {
            if opening == 2 {
                restarted = restarted.quit_and_start().await?;
            }
            ensure!(restarted.items(&t).await? == expected, "history changed on opening {opening}");
            for message in [&one, &two] {
                let retry = restarted.post(&again, json!({"uuid":message.uuid})).await;
                ensure!(retry.expect_err("ordinary retry must be refused").to_string().contains("Delivery uncertain"));
                ensure!(restarted.items(&t).await? == expected, "refused retry changed history on opening {opening}");
            }
            ensure!(restarted.thread().await?["unsent"] == 2);
            ensure!((rows(dir, "sent")?, rows(dir, "images")?) == (3, 2));
        }

        // Both were heard before shutdown. Only the confirmed message may be heard a second time.
        restarted.post(&again, json!({"uuid":two.uuid, "confirm_uncertain":true})).await?;
        let done = restarted.until_done(&t, 3).await?;
        ensure!(heard_by_agent(&done, &one.text) == 1, "unconfirmed message was repeated");
        ensure!(heard_by_agent(&done, &two.text) == 2, "expected one additional delivery");
        let original = expected.iter().find(|i| i["uuid"] == one.uuid).context("first message")?;
        let next = done.iter().rfind(|i| i["kind"] == "user").context("replacement")?;
        let uuid = next["uuid"].as_str().context("replacement UUID")?.to_owned();
        ensure!(uuid != two.uuid, "retry reused the original receipt");
        let replacement = Wrote { uuid, ..two };
        let kept = [
            (&one, original["id"].as_i64().context("original id")?, "uncertain"),
            (&replacement, next["id"].as_i64().context("replacement id")?, "read"),
        ];
        restarted.holds(&t, 1, &kept).await?;
        expected.retain(|row| row["uuid"] != two.uuid);
        ensure!(done.starts_with(&expected), "confirmed retry changed earlier history");
        // Idle can be momentary. Give a delayed duplicate time to reach the agent, then check the saved history too.
        tokio::time::sleep(Duration::from_millis(200)).await;
        ensure!(restarted.items(&t).await? == done, "history changed after the confirmed delivery");
        let restarted = restarted.quit_and_start().await?;
        ensure!(restarted.items(&t).await? == done, "saved history changed after the confirmed delivery");
        restarted.quit().await?;
        ensure!((rows(dir, "sent")?, rows(dir, "images")?) == (4, 2));
        return Ok(());
    }
    let others = if matches!(recovery, Recovery::NextTurn) { 2 } else { 1 };
    Fault::end(dir)?;
    let styr = if matches!(recovery, Recovery::Minute) {
        // No API calls, new turns or orderly shutdown can help the periodic save.
        tokio::time::timeout(Duration::from_secs(80), async {
            while disk_reads()? != 2 {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            anyhow::Ok(())
        })
        .await??;
        ensure!(started.elapsed() >= Duration::from_secs(59), "saved before the one-minute tick");
        styr.crash_and_start().await?
    } else if matches!(recovery, Recovery::Quit) {
        styr.quit_and_start().await?
    } else {
        styr.post(&format!("/api/threads/{t}/send"), json!({ "text": "hej", "uuid": uuid::Uuid::new_v4().to_string() })).await?;
        styr.until_done(&t, 3).await?;
        styr.crash_and_start().await?
    };
    let id = |message: &Wrote| items.iter().find(|i| i["uuid"] == message.uuid.as_str()).and_then(|i| i["id"].as_i64());
    let kept = [(&one, id(&one).context("one")?, "read"), (&two, id(&two).context("two")?, "read")];
    styr.holds(&t, others, &kept).await?;
    ensure!((rows(dir, "sent")?, rows(dir, "images")?) == (others as i64 + 2, 2), "receipts or pictures were added or lost");
    Ok(())
}

#[tokio::test]
async fn read_but_not_saved_as_read_is_saved_when_the_server_closes() -> Result<()> {
    read_but_not_saved_as_read(Recovery::Quit).await
}

#[tokio::test]
async fn read_but_not_saved_as_read_is_saved_with_the_next_turn() -> Result<()> {
    read_but_not_saved_as_read(Recovery::NextTurn).await
}

#[tokio::test]
async fn blocked_at_shutdown_requires_confirmation_after_restart() -> Result<()> {
    read_but_not_saved_as_read(Recovery::StillBlocked).await
}

/// The agent has read a message sent after the answer, but SQLite refuses every thread save that says so. The disk then still
/// says that the agent works and may not have the answer. Once the minute's retry has saved the thread, a killed server must not
/// tell either.
async fn thread_not_saved_until_the_minute() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let started = std::time::Instant::now();
    let styr = Styr::start(dir).await?;
    let t = styr.begin("kvar busy").await?;
    // An answer during the turn is never marked.
    let turn_over = |t: &Value, items: &[Value]| t["state"] == "needs_you" && items.iter().any(|i| i["kind"] == "turn");
    styr.until(&t, "asks at rest", turn_over).await?;
    let request = styr.until_asked(&t).await?;
    styr.answer(&t, &request).await?;
    let sql = database(dir)?;
    sql.execute_batch(
        "CREATE TRIGGER queue_fault BEFORE UPDATE ON threads WHEN OLD.answer_unconfirmed = 1 AND NEW.answer_unconfirmed = 0
         BEGIN SELECT RAISE(FAIL, 'queue_fault'); END;",
    )?;
    styr.post(&format!("/api/threads/{t}/send"), json!({ "text": "vidare", "uuid": uuid::Uuid::new_v4().to_string() })).await?;
    std::fs::write(dir.join("go"), "")?;
    styr.until_done(&t, 2).await?;
    let before = (styr.thread().await?, styr.items(&t).await?);
    ensure!(before.0["state"] == "idle", "{}", before.0);
    let disk = || -> Result<(String, bool)> {
        Ok(sql.query_row("SELECT data ->> 'state', answer_unconfirmed FROM threads", [], |row| Ok((row.get(0)?, row.get(1)?)))?)
    };
    ensure!(disk()? == ("working".into(), true), "the failed save must still be pending: {:?}", disk()?);
    Fault::end(dir)?;
    // No API calls, new turns or orderly shutdown can help the periodic save.
    tokio::time::timeout(Duration::from_secs(80), async {
        while disk()? != ("idle".into(), false) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        anyhow::Ok(())
    })
    .await
    .context("the thread was never saved again")??;
    ensure!(started.elapsed() >= Duration::from_secs(59), "saved before the one-minute tick");
    let mut styr = styr;
    for _ in 0..2 {
        styr = styr.crash_and_start().await?;
        let after = (styr.thread().await?, styr.items(&t).await?);
        for key in ["state", "error", "unread", "title"] {
            ensure!(after.0[key] == before.0[key], "{key} changed: {}", after.0);
        }
        ensure!(after.1 == before.1, "a false warning: {:#?}", after.1);
    }
    Ok(())
}

/// Two servers share the wait. tools/test-server.sh runs this test by its exact name beside the others.
#[tokio::test]
async fn idle_minute_saves_read_receipts_before_a_crash() -> Result<()> {
    tokio::try_join!(read_but_not_saved_as_read(Recovery::Minute), thread_not_saved_until_the_minute())?;
    Ok(())
}
