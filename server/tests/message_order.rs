//! Two windows send, stop, interrupt, take back, retry and answer at random while the server is killed or quits and starts again.
//! Each message must reach the agent at most once and in the order the server took it in, or else say that it failed or is uncertain.
//! The whole program with the fake agent, on loopback ports and in data folders of its own.
//!
//! The seeds below run every time. A seed decides what is done and how long it waits, not how the programs are scheduled, so one that
//! failed may need some tries. Run others, for example after a merge, with
//! `STYR_ORDER_SEEDS=100-160 cargo test -p styrd --test message_order -- --nocapture`.
mod common;
use anyhow::{Context, Result, ensure};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

/// Together they do everything in `Did` many times, except `sent_on`. That one depends on time and is in only some runs.
const SEEDS: [u64; 6] = [1, 7, 14, 20, 23, 28];
/// Times the server runs for each seed.
const RUNS: usize = 4;
/// Things done in each run.
const STEPS: usize = 14;

/// SplitMix64.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % sides as u64) as usize
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> Option<&'a T> {
        if from.is_empty() { None } else { Some(&from[self.roll(from.len())]) }
    }

    async fn pause(&mut self) {
        let ms = [0, 0, 5, 20, 60, 150][self.roll(6)];
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

/// How the windows reach the server.
struct Styr {
    http: reqwest::Client,
    port: u16,
    token: String,
}

impl Styr {
    async fn start(dir: &Path) -> Result<(Self, tokio::process::Child)> {
        let home = dir.join("home");
        let log = std::fs::File::options().create(true).append(true).open(dir.join("log"))?;
        // The server removes the one a killed server left, but this could read it before that.
        std::fs::remove_file(home.join("port")).ok();
        let process = common::styrd()
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
            .env("FAKE_RETRY_NOTES", dir)
            .env("FAKE_PACE", "1")
            .env_remove("FAKE_RETRY")
            .env_remove("FAKE_RECEIPTS")
            .env_remove("FAKE_COPY")
            .env_remove("STYR_DEV_ORIGIN")
            .stderr(log)
            .spawn()?;
        let since = Instant::now();
        let port = loop {
            if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok()) {
                break port;
            }
            ensure!(since.elapsed() < Duration::from_secs(30), "the server never started");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let token = std::fs::read_to_string(home.join("token"))?;
        Ok((Self { http: reqwest::Client::builder().no_proxy().build()?, port, token }, process))
    }

    /// What the server said, or nothing when it did not answer. Then nobody knows what it did.
    async fn post(&self, path: &str, body: &Value) -> Option<(bool, Value)> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        let answer = self.http.post(to).bearer_auth(&self.token).json(body).send().await.ok()?;
        Some((answer.status() == 200, answer.json().await.ok()?))
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        Ok(self.http.get(to).bearer_auth(&self.token).send().await?.error_for_status()?.json().await?)
    }

    async fn window(&self, thread: &str) -> Result<Window> {
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ws", self.port)).await?;
        socket.send(Message::Text(self.token.clone().into())).await?;
        let hello = socket.next().await.context("no hello")??;
        ensure!(hello.to_text()?.contains("hello"), "no hello");
        // Read only now, so nothing falls between the two.
        let now = self.get(&format!("/api/threads/{thread}")).await?;
        let items = now["items"].as_array().context("items")?.clone();
        Ok(Window { socket, thread: thread.into(), rev: now["rev"].as_u64().context("rev")?, items })
    }
}

/// Builds the thread from the news alone, as the real window does.
struct Window {
    socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    thread: String,
    rev: u64,
    items: Vec<Value>,
}

impl Window {
    /// Takes in the news up to `until`, or all there is when the server has gone. Notes the first number of each message.
    async fn hear(&mut self, until: Option<u64>, first: &mut HashMap<String, i64>) -> Result<()> {
        while until.is_none_or(|until| self.rev < until) {
            let next = tokio::time::timeout(Duration::from_secs(15), self.socket.next()).await.context("the window heard nothing more")?;
            let Some(Ok(next)) = next else {
                ensure!(until.is_none(), "the server let go of a window");
                return Ok(());
            };
            let Message::Text(text) = next else { continue };
            let m: Value = serde_json::from_str(&text)?;
            if m["thread"] != self.thread.as_str() || m["rev"].as_u64().is_none_or(|rev| rev <= self.rev) {
                continue;
            }
            ensure!(m["rev"] == self.rev + 1, "news about the thread is missing after {}", self.rev);
            self.rev += 1;
            let at = |items: &[Value], id: &Value| items.iter().position(|i| i["id"] == *id);
            match m["t"].as_str().context("t")? {
                "item" => {
                    let item = &m["item"];
                    if let (Some(uuid), Some(id)) = (item["uuid"].as_str(), item["id"].as_i64()) {
                        first.entry(uuid.into()).or_insert(id);
                    }
                    match at(&self.items, &item["id"]) {
                        Some(old) => self.items[old] = item.clone(),
                        None => self.items.push(item.clone()),
                    }
                }
                "more" => {
                    let old = at(&self.items, &m["id"]).context("more of an unknown text")?;
                    let text = format!("{}{}", self.items[old]["text"].as_str().unwrap_or(""), m["text"].as_str().unwrap_or(""));
                    self.items[old]["text"] = text.into();
                }
                "drop" => drop(self.items.remove(at(&self.items, &m["id"]).context("told to drop something it never had")?)),
                _ => {}
            }
        }
        Ok(())
    }
}

/// What became of one message as the user knows it, under whatever ID it has now.
#[derive(Clone, Copy, PartialEq)]
enum Fate {
    /// The server never answered. It has it or not.
    Unknown,
    Taken,
    /// The user may have taken it back. The receipt tells.
    TakingBack,
}

struct Wrote {
    text: String,
    /// The ID it was sent with, and then those the server gave it when it was sent again.
    uuid: String,
    earlier: Vec<String>,
    fate: Fate,
}

/// How often each thing really happened. A run where nothing did proves nothing.
#[derive(Default, Debug)]
struct Did {
    began: usize,
    stopped: usize,
    interrupted: usize,
    taken_back: usize,
    again: usize,
    confirmed: usize,
    answered: usize,
    killed: usize,
    quit: usize,
    resent: usize,
    sent_on: usize,
}

impl Did {
    fn counts(&mut self) -> [(&'static str, &mut usize); 11] {
        [
            ("began", &mut self.began),
            ("stopped", &mut self.stopped),
            ("interrupted", &mut self.interrupted),
            ("taken back", &mut self.taken_back),
            ("again", &mut self.again),
            ("confirmed", &mut self.confirmed),
            ("answered", &mut self.answered),
            ("killed", &mut self.killed),
            ("quit", &mut self.quit),
            ("resent", &mut self.resent),
            ("sent on", &mut self.sent_on),
        ]
    }

    fn add(&mut self, mut other: Self) {
        for ((_, all), (_, more)) in self.counts().into_iter().zip(other.counts()) {
            *all += *more;
        }
    }

    fn everything(&mut self) -> Result<()> {
        let never = self.counts().into_iter().filter(|(what, times)| **times == 0 && *what != "sent on");
        let never: Vec<_> = never.map(|(what, _)| what).collect();
        ensure!(never.is_empty(), "this never happened, so nothing is proven about it: {never:?}");
        Ok(())
    }
}

struct Run {
    dice: Dice,
    dir: tempfile::TempDir,
    thread: String,
    wrote: Vec<Wrote>,
    first: HashMap<String, i64>,
    /// Those the server sent on by itself when it had replaced an agent, with the number of the first one.
    sent_on: HashMap<String, i64>,
    /// IDs the server has told are uncertain. Only these may have begun although they were sent again or taken back.
    uncertain: HashSet<String>,
    did: Did,
}

const KINDS: [&str; 14] =
    ["", "", "", "verktyg", "verktyg", "verktyg", "verktyg", "lista", "fråga", "lov", "kvar", "krasch", "fel", "verktyg fråga"];

impl Run {
    fn write(&mut self) -> usize {
        let n = self.wrote.len();
        let kind = if self.dice.roll(40) == 0 { "döv" } else { KINDS[self.dice.roll(KINDS.len())] };
        let uuid = uuid::Uuid::new_v4().to_string();
        self.wrote.push(Wrote { text: format!("message {n}; {kind}"), uuid, earlier: vec![], fate: Fate::Unknown });
        n
    }

    async fn send(&self, styr: &Styr, n: usize) -> Option<bool> {
        let body = json!({ "uuid": self.wrote[n].uuid, "text": self.wrote[n].text, "images": [] });
        styr.post(&self.to("send"), &body).await.map(|(ok, _)| ok)
    }

    fn to(&self, what: &str) -> String {
        format!("/api/threads/{}/{what}", self.thread)
    }

    async fn items(&self, styr: &Styr) -> Result<Vec<Value>> {
        Ok(styr.get(&format!("/api/threads/{}", self.thread)).await?["items"].as_array().context("items")?.clone())
    }

    /// The numbers of the messages that read as one of these.
    fn those(&self, items: &[Value], statuses: &[&str]) -> Vec<usize> {
        let is = |uuid: &str| items.iter().any(|i| i["uuid"] == uuid && statuses.iter().any(|s| i["status"] == *s));
        (0..self.wrote.len()).filter(|&n| is(&self.wrote[n].uuid)).collect()
    }

    /// Does one thing, as one of the windows, and holds what the answer promises.
    async fn step(&mut self, styr: &Styr) -> Result<()> {
        match self.dice.roll(20) {
            0..=7 => {
                let n = self.write();
                ensure!(self.send(styr, n).await == Some(true), "message {n} was refused");
                self.wrote[n].fate = Fate::Taken;
            }
            // Both windows at once, and one of them twice, as after an answer that got lost.
            8 | 9 => {
                let (a, b) = (self.write(), self.write());
                let sent = tokio::join!(self.send(styr, a), self.send(styr, b), self.send(styr, a));
                ensure!(sent == (Some(true), Some(true), Some(true)), "messages {a} and {b}: {sent:?}");
                self.wrote[a].fate = Fate::Taken;
                self.wrote[b].fate = Fate::Taken;
                self.did.resent += 1;
            }
            10 | 11 => {
                self.did.stopped += 1;
                styr.post(&self.to("stop"), &json!({})).await.context("stop")?;
            }
            12 | 13 => {
                self.did.interrupted += 1;
                styr.post(&self.to("stop"), &json!({ "read": true })).await.context("interrupt")?;
            }
            // One window interrupts to have its message read, and the other stops.
            14 => {
                let (to, read, stop) = (self.to("stop"), json!({ "read": true }), json!({}));
                tokio::join!(styr.post(&to, &read), styr.post(&to, &stop));
                self.did.stopped += 1;
                self.did.interrupted += 1;
            }
            15 => {
                let items = self.items(styr).await?;
                let waiting = self.those(&items, &["sending", "queued", "failed", "uncertain"]);
                let Some(&n) = self.dice.pick(&waiting) else { return Ok(()) };
                self.note(&items);
                self.take_back(styr, n).await?;
            }
            16 | 17 => {
                let items = self.items(styr).await?;
                let Some(&n) = self.dice.pick(&self.those(&items, &["failed", "uncertain"])) else { return Ok(()) };
                self.note(&items);
                self.again(styr, n).await?;
            }
            _ => self.answer(styr).await?,
        }
        Ok(())
    }

    async fn take_back(&mut self, styr: &Styr, n: usize) -> Result<()> {
        self.wrote[n].fate = Fate::TakingBack;
        let (ok, _) = styr.post(&self.to("withdraw"), &json!({ "uuid": self.wrote[n].uuid })).await.context("withdraw")?;
        if !ok {
            // The agent had begun with it.
            self.wrote[n].fate = Fate::Taken;
        }
        self.did.taken_back += usize::from(ok);
        Ok(())
    }

    /// Sends it again, with a yes only if it is uncertain. Both windows ask, and only one may get it.
    async fn again(&mut self, styr: &Styr, n: usize) -> Result<()> {
        let old = self.wrote[n].uuid.clone();
        let sure = self.uncertain.contains(&old);
        let (to, body) = (self.to("again"), json!({ "uuid": old, "confirm_uncertain": sure }));
        let (a, b) = tokio::join!(styr.post(&to, &body), styr.post(&to, &body));
        let ok = usize::from(a.context("again")?.0) + usize::from(b.context("again")?.0);
        ensure!(ok < 2, "message {n} was sent again twice");
        if ok == 1 {
            self.follow(styr, n).await?;
            self.did.again += 1;
            self.did.confirmed += usize::from(sure);
        }
        Ok(())
    }

    /// Finds the ID a message has now.
    async fn follow(&mut self, styr: &Styr, n: usize) -> Result<()> {
        let old = &self.wrote[n].uuid;
        let receipt = styr.get(&format!("/api/threads/{}/withdraw?uuid={old}", self.thread)).await?;
        if let Some(new) = receipt["replacement"].as_str() {
            if self.uncertain.contains(old) {
                // Still so if it is not read this time either.
                self.uncertain.insert(new.into());
            }
            let old = std::mem::replace(&mut self.wrote[n].uuid, new.into());
            self.wrote[n].earlier.push(old);
        }
        Ok(())
    }

    async fn answer(&mut self, styr: &Styr) -> Result<()> {
        let items = self.items(styr).await?;
        let open: Vec<_> = items.iter().filter(|i| i["kind"] == "ask" && i["status"] == "open").collect();
        let Some(ask) = self.dice.pick(&open) else { return Ok(()) };
        let choice = if self.dice.roll(2) == 0 { "allow" } else { "deny" };
        let answers = json!({ "Vilken färg ska knappen ha?": "Grön" });
        let body = json!({ "request": ask["request"], "choice": choice, "answers": answers });
        self.did.answered += usize::from(styr.post(&self.to("answer"), &body).await.context("answer")?.0);
        Ok(())
    }

    /// Remembers what the server has told about the messages.
    fn note(&mut self, items: &[Value]) {
        let uncertain = items.iter().filter(|i| i["status"] == "uncertain").filter_map(|i| i["uuid"].as_str());
        self.uncertain.extend(uncertain.map(String::from));
    }

    /// Answers what is asked, until nothing waits and nothing runs.
    async fn rest(&mut self, styr: &Styr) -> Result<Vec<Value>> {
        let since = Instant::now();
        let (mut quiet, mut nudged) = (0, false);
        loop {
            let state = styr.get("/api/state").await?;
            let items = self.items(styr).await?;
            let waits = items.iter().any(|i| ["sending", "queued", "open", "running"].iter().any(|s| i["status"] == *s));
            // The server replaces a message on its own shortly after it has ended an agent that would not stop.
            quiet = if waits || !state["threads"][0]["activity"].is_null() { 0 } else { quiet + 1 };
            if quiet == 5 {
                return Ok(items);
            }
            ensure!(since.elapsed() < Duration::from_secs(60), "it never came to rest: {}\n{items:#?}", state["threads"][0]);
            self.answer(styr).await?;
            // Only an agent that hears nothing. After eight seconds the server replaces it, and gives the next one what waits.
            if since.elapsed() > Duration::from_secs(3) && !nudged {
                nudged = true;
                styr.post(&self.to("stop"), &json!({ "read": true })).await.context("interrupt")?;
            }
            if since.elapsed() > Duration::from_secs(25) {
                styr.post(&self.to("stop"), &json!({})).await.context("stop")?;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    /// Which messages the agents began with, and which agent, in order.
    fn began(&self) -> Result<Vec<(u64, String)>> {
        let notes = std::fs::read_to_string(self.dir.path().join("began")).unwrap_or_default();
        notes
            .lines()
            .map(|line| {
                let note: Value = serde_json::from_str(line)?;
                Ok((note["agent"].as_u64().context("agent")?, note["uuid"].as_str().context("uuid")?.into()))
            })
            .collect()
    }

    /// Everything the user can count on, once the thread is at rest.
    async fn check(&mut self, styr: &Styr, items: &[Value]) -> Result<()> {
        self.note(items);
        for n in 0..self.wrote.len() {
            let before = self.wrote[n].uuid.clone();
            self.follow(styr, n).await?;
            // The user did not send it again, or `again` would have followed it.
            if self.wrote[n].uuid != before
                && let Some(&number) = self.first.get(&before)
            {
                self.sent_on.insert(self.wrote[n].uuid.clone(), number);
                self.did.sent_on += 1;
            }
        }
        let began = self.began()?;
        self.did.began = began.len();
        let times = |uuid: &str| began.iter().filter(|(_, b)| b == uuid).count();
        for (_, uuid) in &began {
            ensure!(times(uuid) == 1, "the agent began with {uuid} {} times", times(uuid));
            ensure!(
                self.wrote.iter().any(|w| w.uuid == *uuid || w.earlier.contains(uuid)),
                "the agent began with {uuid}, which nobody sent"
            );
        }

        // The order the server took them in, which both windows were told. One agent never goes back.
        let mut last = HashMap::new();
        for (agent, uuid) in &began {
            let Some(&number) = self.first.get(uuid) else { continue };
            let before = last.insert(agent, number).unwrap_or(0);
            ensure!(before < number, "an agent began with row {number} after row {before}");
        }

        // What it sent on keeps the order it had before.
        let sent_on: Vec<_> = began.iter().filter_map(|(_, uuid)| self.sent_on.get(uuid)).collect();
        ensure!(sent_on.is_sorted(), "messages were sent on in another order: {sent_on:?}");

        let users: Vec<_> = items.iter().filter(|i| i["kind"] == "user").collect();
        ensure!(items.windows(2).all(|two| two[0]["id"].as_i64() < two[1]["id"].as_i64()), "rows out of order");
        for row in &users {
            let uuid = row["uuid"].as_str().context("uuid")?;
            let known = self.wrote.iter().filter(|w| w.uuid == uuid).count();
            ensure!(known == 1, "a row nobody wrote: {row}");
            match row["status"].as_str().context("status")? {
                "read" => ensure!(times(uuid) == 1, "reads as read, but no agent began with it: {row}"),
                "failed" => ensure!(times(uuid) == 0, "reads as not sent, but an agent began with it: {row}"),
                "uncertain" => {}
                other => anyhow::bail!("{other} at rest: {row}"),
            }
        }
        // The history has what was read in the order it was read.
        let place = |uuid: &str| users.iter().position(|row| row["uuid"] == uuid && row["status"] == "read");
        let places: Vec<_> = began.iter().filter_map(|(_, uuid)| place(uuid)).collect();
        ensure!(places.is_sorted(), "the history has another order than the agents: {places:?}\nbegan: {began:#?}\n{items:#?}");

        for (n, wrote) in self.wrote.iter().enumerate() {
            // Sent again without a yes from the user means that it had never begun.
            let twice = wrote.earlier.iter().find(|old| times(old) > 0 && !self.uncertain.contains(*old));
            ensure!(twice.is_none(), "message {n} was sent again as unread, but an agent had begun with it");
            let rows: Vec<_> = users.iter().filter(|row| row["uuid"] == wrote.uuid.as_str()).collect();
            let receipt = styr.get(&format!("/api/threads/{}/withdraw?uuid={}", self.thread, wrote.uuid)).await?;
            if receipt["withdrawn"] == true {
                ensure!(wrote.fate == Fate::TakingBack, "message {n} was taken back by nobody");
                ensure!(rows.is_empty(), "message {n} was taken back and is still there");
                let may = self.uncertain.contains(&wrote.uuid);
                ensure!(may || times(&wrote.uuid) == 0, "message {n} was taken back as unread, but an agent began with it");
                continue;
            }
            ensure!(rows.len() == 1, "message {n} is there {} times", rows.len());
            ensure!(rows[0]["text"] == wrote.text.as_str(), "message {n} has other words: {}", rows[0]);
        }
        Ok(())
    }

    /// Sends what got no answer once more with the same ID, as the window lets the user do.
    async fn settle_unknown(&mut self, styr: &Styr) -> Result<()> {
        for n in 0..self.wrote.len() {
            if self.wrote[n].fate == Fate::Unknown {
                ensure!(self.send(styr, n).await == Some(true), "message {n} could not be sent again after the restart");
                self.wrote[n].fate = Fate::Taken;
                self.did.resent += 1;
            }
        }
        Ok(())
    }
}

async fn play(seed: u64) -> Result<Did> {
    let dir = tempfile::tempdir()?;
    let (mut styr, mut process) = Styr::start(dir.path()).await?;
    let mut run = Run {
        dice: Dice(seed),
        dir,
        thread: String::new(),
        wrote: vec![],
        first: HashMap::new(),
        sent_on: HashMap::new(),
        uncertain: HashSet::new(),
        did: Did::default(),
    };
    let cwd = json!(run.dir.path());
    styr.post("/api/trust", &json!({ "cwd": cwd })).await.context("trust")?;
    let n = run.write();
    let new = json!({ "cwd": cwd, "text": run.wrote[n].text, "uuid": run.wrote[n].uuid });
    // Both windows create it, and get the same thread.
    let (a, b) = tokio::join!(styr.post("/api/threads", &new), styr.post("/api/threads", &new));
    let (a, b) = (a.context("no thread")?.1, b.context("no thread")?.1);
    ensure!(a["id"].is_string() && a["id"] == b["id"], "two threads for one message: {a} {b}");
    run.thread = a["id"].as_str().context("id")?.into();
    run.wrote[n].fate = Fate::Taken;

    for round in 0..RUNS {
        let mut windows = [styr.window(&run.thread).await?, styr.window(&run.thread).await?];
        run.settle_unknown(&styr).await?;
        for _ in 0..STEPS {
            run.dice.pause().await;
            run.step(&styr).await?;
        }
        if run.dice.roll(3) > 0 && round + 1 < RUNS {
            // One more message is on its way, and maybe lost, when the server goes.
            let n = run.write();
            let wait = Duration::from_micros(run.dice.roll(4000) as u64);
            let kill = run.dice.roll(3) > 0;
            let quit = json!({});
            let sent = tokio::join!(run.send(&styr, n), async {
                tokio::time::sleep(wait).await;
                if kill {
                    return process.start_kill();
                }
                styr.post("/api/quit", &quit).await;
                Ok(())
            });
            let (sent, killed) = sent;
            killed?;
            if sent == Some(true) {
                run.wrote[n].fate = Fate::Taken;
            }
            let ended = tokio::time::timeout(Duration::from_secs(20), process.wait()).await.context("the server never ended")??;
            ensure!(kill || ended.success(), "it did not quit well: {ended}");
            run.did.killed += usize::from(kill);
            run.did.quit += usize::from(!kill);
            for window in &mut windows {
                window.hear(None, &mut run.first).await?;
            }
            (styr, process) = Styr::start(run.dir.path()).await?;
            // At rest until somebody writes. What the agents had is told now.
            let items = run.items(&styr).await?;
            run.note(&items);
            continue;
        }
        let items = run.rest(&styr).await?;
        let now = styr.get(&format!("/api/threads/{}", run.thread)).await?;
        for window in &mut windows {
            window.hear(now["rev"].as_u64(), &mut run.first).await?;
            ensure!(json!(window.items) == now["items"], "a window has another thread than the server");
        }
        run.check(&styr, &items).await?;
    }
    process.kill().await?;
    Ok(run.did)
}

/// What the environment asks for, as `7` or `100-160`, or else the kept ones.
fn seeds() -> Result<Vec<u64>> {
    let Ok(asked) = std::env::var("STYR_ORDER_SEEDS") else { return Ok(SEEDS.into()) };
    let (from, to) = asked.split_once('-').unwrap_or((&asked, &asked));
    Ok((from.trim().parse()?..=to.trim().parse()?).collect())
}

#[tokio::test]
async fn every_message_is_read_once_and_in_order_or_said_not_to_be() -> Result<()> {
    let (mut all, mut wrong) = (Did::default(), vec![]);
    for some in seeds()?.chunks(6) {
        // On one thread, see `common::styrd`. The servers and agents are programs of their own.
        let played = futures::future::join_all(some.iter().map(|&seed| async move { (seed, play(seed).await) })).await;
        for (seed, did) in played {
            match did {
                Ok(did) => {
                    println!("seed {seed}: {did:?}");
                    all.add(did);
                }
                Err(e) => wrong.push(format!("seed {seed}: {e:#}")),
            }
        }
    }
    ensure!(wrong.is_empty(), "{} went wrong\n{}", wrong.len(), wrong.join("\n\n"));
    if std::env::var_os("STYR_ORDER_SEEDS").is_none() {
        all.everything()?;
    }
    Ok(())
}
