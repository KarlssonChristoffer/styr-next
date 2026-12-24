//! The whole server against a pretend Claude Code: what the user does, and what the window then gets to see.
use futures::StreamExt;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use styrd::{api, store::Store, threads::Threads};
use tempfile::TempDir;
use tokio_tungstenite::tungstenite::Message;

const TOKEN: &str = "0123456789012345678901234567890123456789012345678901234567890123";

struct Styr {
    dir: PathBuf,
    base: String,
    http: reqwest::Client,
    threads: Arc<Threads>,
    server: tokio::task::JoinHandle<()>,
}

impl Styr {
    async fn start(dir: &TempDir) -> Self {
        // Every test sets the same value, before any thread starts.
        unsafe { std::env::set_var("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude")) };
        // Windows looks through a program it has not seen before, for seconds. Once, before any test measures.
        static KNOWN: std::sync::Once = std::sync::Once::new();
        KNOWN.call_once(|| drop(std::process::Command::new(env!("CARGO_BIN_EXE_fake_claude")).args(["--resume", "borta"]).output()));
        let threads = Threads::new(Store::open(&dir.path().join("styr.db")).unwrap()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = api::App { threads: threads.clone(), token: TOKEN.into(), port, dev: None, quit: Default::default() };
        let server = tokio::spawn(async move { axum::serve(listener, api::router(app)).await.unwrap() });
        let styr = Self { dir: dir.path().into(), base: format!("http://127.0.0.1:{port}"), http: reqwest::Client::new(), threads, server };
        assert_eq!(styr.post("/api/trust", json!({ "cwd": styr.dir })).await.0, 200);
        styr
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self.http.post(format!("{}{path}", self.base)).bearer_auth(TOKEN).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn patch(&self, thread: &str, body: Value) {
        let to = format!("{}/api/threads/{thread}", self.base);
        let r = self.http.patch(to).bearer_auth(TOKEN).json(&body).send().await.unwrap();
        assert_eq!(r.status().as_u16(), 200);
    }

    async fn get(&self, path: &str) -> Value {
        self.http.get(format!("{}{path}", self.base)).bearer_auth(TOKEN).send().await.unwrap().json().await.unwrap()
    }

    async fn begin(&self, text: &str) -> String {
        let (status, body) = self.post("/api/threads", json!({ "cwd": self.dir, "text": text, "uuid": id() })).await;
        assert_eq!(status, 200, "{body}");
        body["id"].as_str().unwrap().into()
    }

    async fn send(&self, thread: &str, text: &str) {
        let (status, body) = self.post(&format!("/api/threads/{thread}/send"), json!({ "text": text, "uuid": id() })).await;
        assert_eq!(status, 200, "{body}");
    }

    async fn thread(&self, id: &str) -> Value {
        self.get("/api/state").await["threads"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap().clone()
    }

    async fn items(&self, id: &str) -> Vec<Value> {
        self.get(&format!("/api/threads/{id}")).await["items"].as_array().unwrap().clone()
    }

    /// Waits until the thread looks right, and says what it looked like when it never does.
    async fn until(&self, id: &str, what: &str, ok: impl Fn(&Value, &[Value]) -> bool) -> Vec<Value> {
        for _ in 0..400 {
            let (thread, items) = (self.thread(id).await, self.items(id).await);
            if ok(&thread, &items) {
                return items;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("never: {what}\n{}\n{:#?}", self.thread(id).await, self.items(id).await);
    }

    async fn done(&self, id: &str) -> Vec<Value> {
        self.until(id, "idle", |t, i| t["state"] == "idle" && i.last().is_some_and(|l| l["kind"] == "turn")).await
    }
}

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn of<'a>(items: &'a [Value], kind: &str) -> Vec<&'a Value> {
    items.iter().filter(|i| i["kind"] == kind).collect()
}
fn message_uuid<'a>(items: &'a [Value], text: &str, status: &str) -> &'a str {
    let mut matching = items.iter().filter(|i| i["kind"] == "user" && i["text"] == text && i["status"] == status);
    let item = matching.next().unwrap_or_else(|| panic!("missing {status} message: {text}"));
    assert!(matching.next().is_none(), "duplicate {status} message: {text}");
    item["uuid"].as_str().expect("user message uuid")
}
fn said(items: &[Value]) -> String {
    of(items, "text").iter().filter_map(|i| i["text"].as_str()).collect()
}
fn open_ask(items: &[Value]) -> Option<String> {
    of(items, "ask").into_iter().find(|a| a["status"] == "open").map(|a| a["request"].as_str().unwrap().into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_gets_an_answer_and_a_second_one_keeps_the_same_talk() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("hej\nmer text").await;
    let items = styr.done(&t).await;
    assert_eq!(items[0]["status"], "read");
    assert_eq!(said(&items), "Du skrev: hej\nmer text");
    let thread = styr.thread(&t).await;
    assert_eq!(thread["title"], "hej");
    assert_eq!(thread["unread"], true);
    let session = thread["session"].clone();
    styr.send(&t, "igen").await;
    styr.until(&t, "two turns", |_, i| of(i, "turn").len() == 2).await;
    assert_eq!(styr.thread(&t).await["session"], session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_message_twice_is_sent_once() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("hej").await;
    let twice = json!({ "text": "en gång", "uuid": id() });
    styr.post(&format!("/api/threads/{t}/send"), twice.clone()).await;
    styr.post(&format!("/api/threads/{t}/send"), twice).await;
    let items = styr.done(&t).await;
    assert_eq!(of(&items, "user").len(), 2);
}

/// The first POST may have committed even if the window did not hear its answer. Only a
/// creation receipt can recover that thread. Neither endpoint may reinsert a withdrawn message.
async fn withdrawn_receipt(first: bool) {
    let dir = TempDir::new().unwrap();
    let mut styr = Styr::start(&dir).await;
    let uuid = id();
    let message = json!({"cwd": styr.dir, "text": "egen tur", "uuid": uuid, "images": [{"media":"image/gif","data":"AQI="}]});
    let t = if first {
        let (status, response) = styr.post("/api/threads", message.clone()).await;
        assert_eq!(status, 200);
        response["id"].as_str().unwrap().to_string()
    } else {
        let t = styr.begin("start").await;
        styr.done(&t).await;
        assert_eq!(styr.post(&format!("/api/threads/{t}/send"), message.clone()).await.0, 200);
        t
    };
    let path = format!("/api/threads/{t}");
    styr.until(&t, "unread", |_, i| i.iter().any(|m| m["uuid"] == uuid && m["status"] == "queued")).await;
    assert_eq!(styr.post(&format!("{path}/withdraw"), json!({"uuid": uuid})).await.0, 200);
    styr.until(&t, "tool after cancellation", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    assert_eq!(styr.post(&format!("{path}/stop"), json!({})).await.0, 200);
    styr.until(&t, "idle", |t, _| t["state"] == "idle").await;
    for restarted in [false, true] {
        if restarted {
            styr.server.abort();
            styr.threads.shut_down().await;
            styr = Styr::start(&dir).await;
        }
        let before = styr.items(&t).await;
        let receipt = styr.get(&format!("{path}/withdraw?uuid={uuid}")).await;
        assert_eq!(receipt["withdrawn"], true);
        let create = styr.post("/api/threads", message.clone()).await;
        if first {
            assert_eq!(create, (200, json!({"id": t, "withdrawn": true})));
        } else {
            assert_eq!(create.0, 400, "a follow-up never created this thread");
        }
        for (field, value) in [("text", json!("egen tur")), ("text", json!("different")), ("images", json!([]))] {
            let mut retry = message.clone();
            retry[field] = value;
            let (status, body) = styr.post(&format!("{path}/send"), retry).await;
            assert_eq!(status, 400);
            assert!(body["error"].as_str().unwrap().contains("taken back"));
        }
        assert_eq!(styr.items(&t).await, before);
        assert_eq!(styr.threads.list().await.len(), 1);
        assert_eq!(styr.thread(&t).await["unsent"], 0);
        if restarted {
            assert!(!styr.threads.has_engine(&t).await);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawn_uuid_does_not_confirm_a_follow_up_or_create_a_thread() {
    withdrawn_receipt(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawn_uuid_of_a_first_message_recovers_only_the_thread() {
    withdrawn_receipt(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_and_missing_messages_cannot_be_retried_or_taken_back() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("hello").await;
    let before = styr.done(&t).await;
    let read = of(&before, "user")[0];
    assert_eq!(read["status"], "read");
    for (uuid, reason) in [(read["uuid"].clone(), "The agent has already read this message."), (json!(id()), "Message not found.")] {
        for action in ["again", "withdraw"] {
            let (code, body) = styr.post(&format!("/api/threads/{t}/{action}"), json!({"uuid":uuid})).await;
            assert_eq!(code, 400);
            assert_eq!(body["error"], reason);
            assert_eq!(styr.items(&t).await, before);
        }
    }
    styr.threads.shut_down().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_now_receipt_follows_a_first_message_through_two_restarts() {
    let dir = TempDir::new().unwrap();
    let mut styr = Styr::start(&dir).await;
    let original = id();
    let first = json!({"cwd": styr.dir, "uuid": original, "text": "egen tur", "images": [{"media":"image/gif","data":"AQI="}]});
    let (_, made) = styr.post("/api/threads", first.clone()).await;
    let t = made["id"].as_str().unwrap();
    let path = format!("/api/threads/{t}");
    let mut current = original.clone();
    for _ in 0..2 {
        styr.until(t, "queued", |_, i| i.iter().any(|m| m["uuid"] == current && m["status"] == "queued")).await;
        let (code, body) = styr.post(&format!("{path}/again"), json!({"uuid": current, "confirm_uncertain": true})).await;
        assert_eq!(code, 400);
        assert_eq!(body["error"], "This message is still being sent.");
        styr.server.abort();
        styr.threads.shut_down().await;
        styr = Styr::start(&dir).await;
        let before = styr.items(t).await;
        assert_eq!(of(&before, "user")[0]["status"], "uncertain");
        if current != original {
            // Another window still has the confirmation for the previous attempt.
            let stale = json!({"uuid": original, "confirm_uncertain": true});
            for (action, request) in [("again", stale), ("withdraw", json!({"uuid": original}))] {
                let (code, body) = styr.post(&format!("{path}/{action}"), request).await;
                assert_eq!(code, 400);
                assert_eq!(body["error"], "This message was retried. Check its current status in the thread.");
                assert_eq!(styr.items(t).await, before);
            }
        }
        let receipt = format!("{path}/withdraw?uuid={current}");
        let saved = styr.get(&receipt).await;
        assert_eq!(styr.post(&format!("{path}/again"), json!({"uuid": current})).await.0, 400);
        assert_eq!(styr.items(t).await, before);
        assert_eq!(styr.get(&receipt).await, saved);
        assert_eq!(styr.post(&format!("{path}/again"), json!({"uuid": current, "confirm_uncertain":true})).await.0, 200);
        let items = styr.items(t).await;
        let users = of(&items, "user");
        assert_eq!(users.len(), 1);
        let next = users[0]["uuid"].as_str().unwrap();
        assert_ne!(next, current);
        for old in [&original, &current] {
            let receipt = styr.get(&format!("{path}/withdraw?uuid={old}")).await;
            assert_eq!(receipt, json!({"withdrawn": false, "replacement":next}));
            let other = styr.get(&format!("/api/threads/other/withdraw?uuid={old}")).await;
            assert_eq!(other, json!({"withdrawn": false}));
        }
        let again = styr.post("/api/threads", first.clone()).await;
        assert_eq!(again, (200, json!({"id":t, "replacement":next})));
        let mut changed = first.clone();
        changed["images"][0]["data"] = json!("AwQ=");
        assert_eq!(styr.post("/api/threads", changed.clone()).await.0, 400);
        assert_eq!(styr.post(&format!("{path}/send"), changed).await.0, 400);
        current = next.into();
    }
    styr.threads.shut_down().await;
}

const USED: &str = "This message ID already belongs to another message. Nothing was sent. Send it as a new message.";
const ELSEWHERE: &str = "This message ID belongs to another thread. Nothing was sent.";
const TAKEN_BACK: &str = "This message was taken back. Nothing was sent. Send it as a new message.";

fn picture(media: &str, bytes: &str) -> Value {
    use base64::Engine;
    json!({ "media": media, "data": base64::engine::general_purpose::STANDARD.encode(bytes) })
}

/// Rows in the tables a message can end up in, read past the server.
fn kept(dir: &TempDir) -> Vec<i64> {
    let db = rusqlite::Connection::open(dir.path().join("styr.db")).unwrap();
    let count = |table| db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap();
    ["items", "images", "sent", "withdrawn"].map(count).into()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_message_id_never_passes_for_another_message() {
    let dir = TempDir::new().unwrap();
    let mut styr = Styr::start(&dir).await;
    let (t, other) = (styr.begin("hej").await, styr.begin("hej").await);
    styr.done(&t).await;
    styr.done(&other).await;
    let (one, two) = (picture("image/png", "one"), picture("image/png", "two"));
    let pictured = json!({ "uuid": id(), "text": "Å ", "images": [one, two] });
    let plain = json!({ "uuid": id(), "text": "bara text" });
    let to = |thread: &str| format!("/api/threads/{thread}/send");
    for (turns, message) in [(2, &pictured), (3, &plain)] {
        assert_eq!(styr.post(&to(&t), message.clone()).await, (200, json!({})));
        styr.until(&t, "read", |t, i| t["state"] == "idle" && of(i, "turn").len() == turns).await;
    }

    let but = |message: &Value, key: &str, value: Value| {
        let mut changed = message.clone();
        changed[key] = value;
        changed
    };
    let wrong = [
        ("another text", &t, but(&pictured, "text", json!("B "))),
        ("a trimmed text", &t, but(&pictured, "text", json!("Å"))),
        ("no text", &t, but(&pictured, "text", json!(""))),
        ("no pictures", &t, but(&pictured, "images", json!([]))),
        ("a picture less", &t, but(&pictured, "images", json!([one]))),
        ("a picture more", &t, but(&pictured, "images", json!([one, two, two]))),
        ("another order", &t, but(&pictured, "images", json!([two, one]))),
        ("another picture", &t, but(&pictured, "images", json!([one, picture("image/png", "tvo")]))),
        ("another image type", &t, but(&pictured, "images", json!([one, picture("image/gif", "two")]))),
        ("a first picture", &t, but(&plain, "images", json!([one]))),
        ("another thread", &other, pictured.clone()),
        ("another thread and text", &other, but(&plain, "text", json!("B"))),
    ];
    for restarted in [false, true] {
        if restarted {
            styr.server.abort();
            styr.threads.shut_down().await;
            styr = Styr::start(&dir).await;
        }
        let before = (kept(&dir), styr.items(&t).await, styr.items(&other).await);
        let mut news = styr.threads.listen();
        let mut accepted = vec![];
        for (what, thread, message) in &wrong {
            let answer = styr.post(&to(thread), message.clone()).await;
            let why = if thread == &&other { ELSEWHERE } else { USED };
            if answer != (400, json!({ "error": why })) {
                accepted.push((what, answer));
            }
        }
        assert!(accepted.is_empty(), "restarted: {restarted}, not refused: {accepted:?}");
        for message in [&pictured, &plain] {
            assert_eq!(styr.post(&to(&t), message.clone()).await, (200, json!({})), "restarted: {restarted}");
        }
        assert!(news.try_recv().is_err(), "a repeated ID was announced");
        assert_eq!((kept(&dir), styr.items(&t).await, styr.items(&other).await), before);
        assert!(
            !restarted || !styr.threads.has_engine(&t).await && !styr.threads.has_engine(&other).await,
            "a repeated ID started an agent"
        );
    }
}

/// Whichever comes first owns the ID. Its own retries succeed and all others are told that theirs was not sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn different_messages_with_one_id_at_once_leave_one_winner() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let threads = [styr.begin("hej").await, styr.begin("hej").await];
    for t in &threads {
        styr.done(t).await;
    }
    for round in 0..10 {
        let uuid = id();
        let bodies: Vec<_> = (0..12)
            .map(|n| {
                let images = json!([picture("image/png", if n % 3 == 0 { "one" } else { "two" })]);
                (&threads[n % 2], json!({ "uuid": uuid, "text": format!("text {}", n % 3 / 2), "images": images }))
            })
            .collect();
        let sends = bodies.iter().map(async |(t, body)| styr.post(&format!("/api/threads/{t}/send"), body.clone()).await);
        let answers = futures::future::join_all(sends).await;
        let mut saved = vec![];
        for t in &threads {
            saved.extend(styr.items(t).await.into_iter().filter(|i| i["uuid"] == uuid.as_str()).map(|i| (t, i)));
        }
        let [(thread, item)] = &saved[..] else { panic!("round {round}: {saved:?}") };
        let shown = styr.http.get(format!("{}/api/images/{}", styr.base, item["images"][0])).bearer_auth(TOKEN).send().await.unwrap();
        let shown = picture("image/png", &shown.text().await.unwrap());
        for ((to, body), (status, answer)) in bodies.iter().zip(&answers) {
            let same = to == thread && body["text"] == item["text"] && body["images"][0] == shown;
            assert_eq!(*status, if same { 200 } else { 400 }, "round {round}: {body} {answer}");
        }
    }
    assert_eq!(kept(&dir)[1], 10, "a refused message left its picture");
}

/// An ID outlives its message. What was taken back or sent again under a new ID never returns. When a damaged row or a lost
/// picture leaves nothing to compare, only the thread is known, and a retry there is still answered as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_never_brings_back_what_was_taken_back_or_sent_again() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let other = styr.begin("hej").await;
    styr.done(&other).await;
    let t = styr.begin("långsamt").await;
    styr.until(&t, "tool runs", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    let to = |thread: &str| format!("/api/threads/{thread}/send");
    let with = |uuid: &str, text: &str| json!({ "uuid": uuid, "text": text });
    let (back, again) = (id(), id());
    styr.post(&to(&t), with(&back, "ångrat")).await;
    styr.post(&to(&t), with(&again, "igen")).await;
    let waits = |status: &'static str| move |_: &Value, i: &[Value]| i.iter().filter(|x| x["status"] == status).count() == 2;
    for status in ["queued", "failed"] {
        if status == "failed" {
            styr.post(&format!("/api/threads/{t}/stop"), json!({})).await;
        }
        styr.until(&t, status, waits(status)).await;
        assert_eq!(styr.post(&to(&t), with(&back, "ångrat")).await, (200, json!({})), "{status}");
        assert_eq!(styr.post(&to(&t), with(&back, "annat")).await, (400, json!({ "error": USED })), "{status}");
    }
    styr.until(&t, "stopped", |t, _| t["state"] == "idle").await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/withdraw"), json!({ "uuid": back })).await.0, 200);
    assert_eq!(styr.post(&format!("/api/threads/{t}/again"), json!({ "uuid": again })).await.0, 200);
    styr.until(&t, "sent again", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;

    let before = (kept(&dir), styr.items(&t).await, styr.items(&other).await);
    // A retry of what was taken back is told so. One of what was sent again is told which message has its content now.
    assert_eq!(styr.post(&to(&t), with(&back, "ångrat")).await, (400, json!({ "error": TAKEN_BACK })));
    assert_eq!(styr.post(&to(&t), with(&back, "annat")).await, (400, json!({ "error": TAKEN_BACK })));
    let (status, receipt) = styr.post(&to(&t), with(&again, "igen")).await;
    assert_eq!((status, receipt["replacement"].is_string()), (200, true), "{receipt}");
    assert_eq!(styr.post(&to(&t), with(&again, "annat")).await, (400, json!({ "error": USED })));
    for (uuid, text) in [(&back, "ångrat"), (&again, "igen")] {
        assert_eq!(styr.post(&to(&other), with(uuid, text)).await, (400, json!({ "error": ELSEWHERE })));
    }
    assert_eq!((kept(&dir), styr.items(&t).await, styr.items(&other).await), before);
    let receipt = styr.get(&format!("/api/threads/{t}/withdraw?uuid={back}")).await;
    assert_eq!(receipt["withdrawn"], true);

    // Nor when the stored picture or the message itself is damaged.
    let pictured = json!({ "uuid": id(), "text": "bild", "images": [picture("image/png", "one")] });
    assert_eq!(styr.post(&to(&other), pictured.clone()).await.0, 200);
    styr.until(&other, "read", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    let db = rusqlite::Connection::open(dir.path().join("styr.db")).unwrap();
    db.execute("DELETE FROM images", []).unwrap();
    assert_eq!(styr.post(&to(&other), pictured.clone()).await, (200, json!({})));
    let mut changed = pictured.clone();
    changed["text"] = "annat".into();
    assert_eq!(styr.post(&to(&other), changed).await, (400, json!({ "error": USED })), "the text is still known");
    db.execute("UPDATE items SET data = '{' WHERE data ->> 'uuid' = ?1", [pictured["uuid"].as_str()]).unwrap();
    assert_eq!(styr.post(&to(&other), pictured).await, (200, json!({})));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_message_id_is_not_judged_while_the_server_closes() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("hej").await;
    styr.done(&t).await;
    let sent = json!({ "uuid": id(), "text": "en gång" });
    let changed = json!({ "uuid": sent["uuid"], "text": "annat" });
    let to = format!("/api/threads/{t}/send");
    assert_eq!(styr.post(&to, sent.clone()).await.0, 200);
    styr.until(&t, "read", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    styr.threads.shut_down().await;
    for message in [&sent, &changed] {
        let (status, body) = styr.post(&to, message.clone()).await;
        assert_eq!(status, 400);
        assert!(body["error"].as_str().unwrap().starts_with("Styr is closing"), "{body}");
    }
    styr.server.abort();
    let styr = Styr::start(&dir).await;
    let items = styr.items(&t).await;
    assert_eq!(styr.post(&to, sent).await, (200, json!({})));
    assert_eq!(styr.post(&to, changed).await, (400, json!({ "error": USED })));
    assert_eq!(styr.items(&t).await, items);
    assert!(!styr.threads.has_engine(&t).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tools_show_what_they_did() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("verktyg").await;
    let items = styr.done(&t).await;
    let tools = of(&items, "tool");
    assert_eq!(tools.len(), 4);
    assert!(tools.iter().all(|x| x["status"] == "ok" && x["ended"].is_i64()));
    assert_eq!(tools[3]["output"], "12 tester gick igenom");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_in_the_middle_steers_without_stopping() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("långsamt").await;
    styr.until(&t, "tool runs", |t, _| t["activity"]["phase"] == "tool" && t["activity"]["tool"]["input"].is_object()).await;
    styr.send(&t, "gör den blå").await;
    let queued = styr
        .until(&t, "queued", |t, i| {
            t["activity"]["phase"] == "tool" && i.iter().any(|x| x["text"] == "gör den blå" && x["status"] == "queued")
        })
        .await;
    std::fs::write(dir.path().join("go"), "").unwrap();
    let items = styr.done(&t).await;
    assert_eq!(message_uuid(&items, "gör den blå", "read"), message_uuid(&queued, "gör den blå", "queued"));
    assert_eq!(said(&items).matches("Uppfattat: gör den blå").count(), 1);
    assert_eq!(of(&items, "turn").len(), 1);
    assert!(of(&items, "user").iter().all(|u| u["status"] == "read"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_stops_and_the_thread_goes_on_after() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("långsamt").await;
    styr.until(&t, "tool runs", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    styr.post(&format!("/api/threads/{t}/stop"), json!({})).await;
    let items = styr.done(&t).await;
    assert_eq!(items.last().unwrap()["result"], "stopped");
    assert_eq!(of(&items, "tool")[0]["status"], "stopped");
    styr.send(&t, "vidare").await;
    let items = styr.until(&t, "second turn", |_, i| of(i, "turn").len() == 2).await;
    assert!(said(&items).contains("Du skrev: vidare"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_gives_back_what_was_not_read() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("långsamt").await;
    styr.until(&t, "tool runs", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    styr.send(&t, "ett").await;
    styr.send(&t, "två").await;
    styr.until(&t, "both wait", |_, i| i.iter().filter(|x| x["status"] == "queued").count() == 2).await;
    styr.post(&format!("/api/threads/{t}/stop"), json!({})).await;
    let items = styr.until(&t, "stopped", |t, i| t["state"] == "idle" && i.iter().any(|x| x["kind"] == "turn")).await;
    // The turn that was stopped comes first, then what it never read.
    let kinds: Vec<_> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["user", "tool", "turn", "user", "user"]);
    assert!(items[3..].iter().all(|i| i["status"] == "failed"));

    let thread = styr.thread(&t).await;
    assert_eq!((&thread["unsent"], &thread["unread"]), (&json!(2), &json!(false)));
    assert_eq!((&items[3]["text"], &items[4]["text"]), (&json!("ett"), &json!("två")));
    let uuid = |text| json!({ "uuid": message_uuid(&items, text, "failed") });
    assert_eq!(styr.post(&format!("/api/threads/{t}/withdraw"), uuid("ett")).await.0, 200);
    assert_eq!(styr.post(&format!("/api/threads/{t}/again"), uuid("två")).await.0, 200);
    let items = styr.until(&t, "sent again", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    assert_eq!(said(&items), "Du skrev: två");
    for (text, withdrawn) in [("ett", true), ("två", false)] {
        let id = uuid(text);
        let receipt = styr.get(&format!("/api/threads/{t}/withdraw?uuid={}", id["uuid"].as_str().unwrap())).await;
        assert_eq!(receipt["withdrawn"], withdrawn);
        if !withdrawn {
            let latest = message_uuid(&items, text, "read");
            assert_eq!(receipt["replacement"], latest);
            let retry = json!({"text": text, "uuid": id["uuid"]});
            let response = styr.post(&format!("/api/threads/{t}/send"), retry).await;
            assert_eq!(response, (200, json!({"replacement":latest})));
            assert_eq!(styr.items(&t).await, items);
        }
    }
    assert_eq!(styr.thread(&t).await["unsent"], 0);
    assert!(!items.iter().any(|i| i["text"] == "ett"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_message_can_be_taken_back_or_read_at_once() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("långsamt").await;
    styr.until(&t, "tool runs", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    styr.send(&t, "ångrat").await;
    styr.send(&t, "viktigt").await;
    let items = styr.until(&t, "both wait", |_, i| i.iter().filter(|x| x["status"] == "queued").count() == 2).await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/withdraw"), json!({ "uuid": message_uuid(&items, "ångrat", "queued") })).await.0, 200);
    let left = styr.until(&t, "any", |_, _| true).await;
    assert!(!left.iter().any(|x| x["text"] == "ångrat"), "it is gone when the server says so, not later");
    styr.post(&format!("/api/threads/{t}/stop"), json!({ "read": true })).await;
    let items = styr.until(&t, "read", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    assert_eq!(of(&items, "turn")[0]["result"], "interrupted");
    assert_eq!(said(&items), "Du skrev: viktigt");
}

/// The IDs of the decisions that wait.
fn waiting(items: &[Value]) -> Vec<i64> {
    items.iter().filter(|i| i["kind"] == "ask" && i["status"] == "open").map(|i| i["id"].as_i64().unwrap()).collect()
}

/// A stop that names decisions counts only while exactly those wait: not one more, one fewer or another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupt_denies_only_the_decisions_the_window_had() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("kvar lov").await;
    styr.until(&t, "asks twice", |_, i| waiting(i).len() == 2).await;
    styr.send(&t, "later").await;
    let items = styr.until(&t, "waits", |_, i| i.iter().any(|x| x["text"] == "later" && x["status"] == "queued")).await;
    let both = waiting(&items);
    let stop = format!("/api/threads/{t}/stop");
    let refused = async |seen: Value| {
        let before = styr.items(&t).await;
        let (status, body) = styr.post(&stop, json!({ "read": true, "decisions": seen })).await;
        assert_eq!(status, 400, "{seen}");
        assert!(body["error"].as_str().unwrap().starts_with("The agent's questions have changed."), "{body}");
        // Longer than the agent needs to act on an interrupt.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(styr.items(&t).await, before, "{seen}: nothing may change");
        assert_eq!(styr.thread(&t).await["state"], "needs_you", "{seen}");
    };
    for seen in [json!([]), json!([both[0]]), json!([both[1]]), json!([both[0], both[1], both[1] + 1])] {
        refused(seen).await;
    }
    // Another client answers the first. The highest ID is the same as before.
    let first = of(&items, "ask")[0]["request"].clone();
    assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), json!({ "request": first, "choice": "deny" })).await.0, 200);
    styr.until(&t, "one left", |_, i| waiting(i) == both[1..]).await;
    refused(json!(both)).await;

    assert_eq!(styr.post(&stop, json!({ "read": true, "decisions": [both[1]] })).await.0, 200);
    let items = styr.until(&t, "read", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    assert_eq!(of(&items, "turn")[0]["result"], "interrupted");
    assert!(of(&items, "ask").iter().all(|a| a["status"] == "denied"));
    assert!(said(&items).ends_with("Du skrev: later"));
}

/// Older windows name no decisions, and neither does Stop agent. Both still stop everything, in any order of the IDs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_without_decisions_or_with_all_of_them_denies_everything() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    for body in
        [json!({}), json!({ "read": true }), json!({ "read": false, "decisions": null }), json!({ "read": true, "decisions": "all" })]
    {
        let t = styr.begin("kvar lov").await;
        let items = styr.until(&t, "asks twice", |_, i| waiting(i).len() == 2).await;
        let mut body = body;
        if body["decisions"] == "all" {
            body["decisions"] = waiting(&items).into_iter().rev().collect();
        }
        assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), body.clone()).await.0, 200, "{body}");
        let items = styr.until(&t, "stopped", |t, i| t["state"] == "idle" && of(i, "turn").len() == 1).await;
        assert!(of(&items, "ask").iter().all(|a| a["status"] == "denied"), "{body}");
    }
}

/// What it left running still asks when the turn is done. There is no turn to stop, only that question to deny.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_between_turns_is_not_denied_unseen() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("kvar").await;
    let items = styr.until(&t, "done and asking", |t, i| t["state"] == "needs_you" && of(i, "turn").len() == 1).await;
    let stop = format!("/api/threads/{t}/stop");
    assert_eq!(styr.post(&stop, json!({ "read": true, "decisions": [] })).await.0, 400);
    assert_eq!(waiting(&styr.items(&t).await), waiting(&items));
    assert_eq!(styr.post(&stop, json!({ "read": true, "decisions": waiting(&items) })).await.0, 200);
    assert_eq!(of(&styr.items(&t).await, "ask")[0]["status"], "denied");
}

/// Send the interrupt in the same batch as the first message, before any HTTP polling can hide the race.
#[test]
fn the_deaf_agent_ignores_even_an_immediate_stop() {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_fake_claude"))
        .env("FAKE_PACE", "25")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let user = |text| json!({"type":"user","uuid":text,"message":{"content":[{"type":"text","text":text}]}});
    let stop = json!({"type":"control_request","request":{"subtype":"interrupt"}});
    writeln!(child.stdin.take().unwrap(), "{}\n{stop}\n{}", user("döv"), user("B")).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let events: Vec<Value> = output.stdout.as_slice().lines().map(|line| serde_json::from_str(&line.unwrap()).unwrap()).collect();
    assert!(events.iter().any(|e| e["command_uuid"] == "B" && e["state"] == "queued"));
    assert!(!events.iter().any(|e| e["type"] == "result" || (e["command_uuid"] == "B" && e["state"] == "started")));
}

/// At pace 0 every timed wait is over at once, as for a test that gets no processor time until long afterwards. The slow
/// tool must still run until the test has seen it, sent its message and said `go`.
#[tokio::test]
async fn the_slow_tool_runs_until_the_test_lets_it_go() {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let dir = TempDir::new().unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_fake_claude"))
        .current_dir(dir.path())
        .env("FAKE_PACE", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let go = dir.path().join("go");
    // The test owns the child. Even a failed assertion in the conversation must close both pipes before we reap it.
    let conversation = tokio::spawn(within(15, "slow tool, queued messages and result", async move {
        let mut read_to = async |last: &(dyn Fn(&Value) -> bool + Sync)| {
            let mut events: Vec<Value> = vec![];
            while !events.last().is_some_and(last) {
                events.push(serde_json::from_str(&lines.next_line().await.unwrap().expect("the agent ended")).unwrap());
            }
            events
        };
        let block = |e: &Value, kind: &str| e["message"]["content"][0]["type"] == kind;
        let mut send = async |text: &str| {
            let user = json!({"type":"user","uuid":text,"message":{"content":[{"type":"text","text":text}]}});
            input.write_all(format!("{user}\n").as_bytes()).await.unwrap();
        };
        send("långsamt").await;
        read_to(&|e| block(e, "tool_use")).await;
        for text in ["A", "B"] {
            send(text).await;
            let events = read_to(&|e| e["command_uuid"] == text && e["state"] == "queued").await;
            assert!(!events.iter().any(|e| block(e, "tool_result")), "the tool ended before the test let it go");
        }
        std::fs::write(go, "").unwrap();
        let events = read_to(&|e| e["type"] == "result").await;
        let at = |ok: &dyn Fn(&Value) -> bool| events.iter().position(ok).expect("an event");
        let read = |text: &'static str| at(&move |e| e["command_uuid"] == text && e["state"] == "started");
        assert!(at(&|e| block(e, "tool_result")) < read("A") && read("A") < read("B"), "waiting messages are read when the tool is done");
    }))
    .await;
    let Ok(status) = tokio::time::timeout(Duration::from_secs(5), child.wait()).await else {
        within(5, "reap the stuck agent", child.kill()).await.unwrap();
        panic!("the agent did not exit after its input closed");
    };
    conversation.unwrap();
    assert!(status.unwrap().success());
}

/// Fails with what it waited for, instead of hanging.
async fn within<T>(seconds: u64, what: &str, wait: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(seconds), wait).await.unwrap_or_else(|_| panic!("never within {seconds} s: {what}"))
}

/// Waits until `count` have the thread in hand: the server's list, the test, and everyone who works on it or is in line for
/// its lock. On a runtime with one thread, whoever has taken it is also in line before the test gets to look.
async fn in_hand<T>(live: &Arc<T>, count: usize, who: &str) {
    let all = async {
        while Arc::strong_count(live) != count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within(30, who, all).await;
}

/// The agent hears neither the stop nor the withdrawal, so it is ended after eight seconds, in the middle of the
/// withdrawal, and a new one gets what still waits. With `full` one of the waiting messages cannot be handed over.
///
/// The withdrawal gives up after a number of looks, and each look needs the thread's lock. The lock is fair, so the test
/// decides the order by holding it, however slow the computer is. That needs a runtime with one thread, see `in_hand`.
async fn taken_back_while_a_deaf_agent_is_replaced(full: bool) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("döv").await;
    styr.until(&t, "read", |_, i| i.iter().any(|u| u["kind"] == "user" && u["text"] == "döv" && u["status"] == "read")).await;
    for text in ["ångrat", "andra", "tredje"] {
        styr.send(&t, text).await;
    }
    let items = styr.until(&t, "all wait", |_, i| i.iter().filter(|x| x["status"] == "queued").count() == 3).await;
    if full {
        let db = rusqlite::Connection::open(dir.path().join("styr.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_again BEFORE INSERT ON items
             WHEN NEW.data ->> 'text' = 'andra' AND NEW.data ->> 'status' = 'sending'
             BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
    }
    let live = styr.threads.get(&t).unwrap();
    let held = live.lock().await;
    in_hand(&live, 2, "only the list and the test have the thread").await;
    let stop = async { styr.post(&format!("/api/threads/{t}/stop"), json!({ "read": true })).await };
    let registered = async {
        in_hand(&live, 3, "the stop is in line").await;
        let since = std::time::Instant::now();
        drop(held);
        let held = live.lock().await;
        // A different owner can satisfy the count, and even a no-op stop returns 200.
        assert_eq!(held.thread.activity.as_ref().map(|a| a.phase.as_str()), Some("stopping"), "stop must precede withdrawal");
        (held, since)
    };
    let exchange = async {
        let ((stopped, _), (held, since)) = tokio::join!(stop, registered);
        assert_eq!(stopped, 200);
        let path = format!("/api/threads/{t}/withdraw");
        let withdrawal = styr.post(&path, json!({ "uuid": message_uuid(&items, "ångrat", "queued") }));
        let replacement = async {
            in_hand(&live, 3, "the withdrawal is in line").await;
            drop(held);
            // Reacquire behind the withdrawal so it cannot time out before replacement.
            let held = live.lock().await;
            in_hand(&live, 4, "the deaf agent is to be replaced").await;
            assert!(since.elapsed() >= Duration::from_secs(8), "the agent must be replaced during the withdrawal");
            drop(held);
        };
        tokio::join!(withdrawal, replacement).0
    };
    let (status, body) = within(60, "the stop and the withdrawal are answered", exchange).await;
    assert_eq!(status, 200, "{body}");
    assert!(!styr.items(&t).await.iter().any(|i| i["text"] == "ångrat"), "it is gone when the server says so, not later");

    let settled = |i: &[Value]| of(i, "user").iter().all(|u| u["status"] == "read" || u["status"] == "failed");
    let items = styr
        .until(&t, "the new agent is done", |t, i| {
            t["state"] == "idle" && settled(i) && said(i).contains("tredje") && i.last().unwrap()["kind"] != "text"
        })
        .await;
    let mut users: Vec<_> = of(&items, "user").iter().map(|u| (u["text"].as_str().unwrap(), u["status"].as_str().unwrap())).collect();
    users.sort_unstable();
    let (second, answers) = if full { ("failed", "Du skrev: tredje") } else { ("read", "Du skrev: andraDu skrev: tredje") };
    assert_eq!(users, [("andra", second), ("döv", "read"), ("tredje", "read")]);
    assert_eq!(said(&items), answers);
    assert_eq!(styr.thread(&t).await["unsent"], i32::from(full));
}

#[tokio::test(flavor = "current_thread")]
async fn a_message_taken_back_never_reaches_the_next_agent() {
    within(120, "the whole replacement", taken_back_while_a_deaf_agent_is_replaced(false)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_message_the_next_agent_cannot_get_is_kept() {
    within(120, "the whole replacement", taken_back_while_a_deaf_agent_is_replaced(true)).await;
}

/// The withdrawal gives up before the deaf agent is replaced. The message is still not passed on: it is kept, and can
/// be sent again once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_withdrawal_that_times_out_before_the_agent_is_replaced_keeps_the_message_back() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("döv").await;
    styr.until(&t, "read", |_, i| i.iter().any(|u| u["kind"] == "user" && u["text"] == "döv" && u["status"] == "read")).await;
    for text in ["ångrat", "andra"] {
        styr.send(&t, text).await;
    }
    let items = styr.until(&t, "both wait", |_, i| i.iter().filter(|x| x["status"] == "queued").count() == 2).await;
    // Stop starts the replacement timer. Start it only after withdrawal has timed out,
    // or a delayed client can legitimately get a successful withdrawal at replacement.
    let since = std::time::Instant::now();
    let (status, body) =
        styr.post(&format!("/api/threads/{t}/withdraw"), json!({ "uuid": message_uuid(&items, "ångrat", "queued") })).await;
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("The agent is not responding"), "{body}");
    assert!(since.elapsed() < Duration::from_secs(8), "the withdrawal must give up before the agent is replaced");

    let waiting = styr.items(&t).await;
    for text in ["ångrat", "andra"] {
        assert_eq!(message_uuid(&waiting, text, "queued"), message_uuid(&items, text, "queued"));
    }
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({ "read": true })).await.0, 200);
    let settled = |i: &[Value]| of(i, "user").iter().all(|u| u["status"] == "read" || u["status"] == "failed");
    let items = styr
        .until(&t, "the new agent is done", |t, i| {
            t["state"] == "idle" && settled(i) && said(i).contains("andra") && i.last().unwrap()["kind"] == "turn"
        })
        .await;
    let users = |items: &[Value]| {
        let mut users: Vec<_> = of(items, "user")
            .iter()
            .map(|u| (u["text"].as_str().unwrap().to_string(), u["status"].as_str().unwrap().to_string()))
            .collect();
        users.sort_unstable();
        users
    };
    let user = |text: &str, status: &str| (text.to_string(), status.to_string());
    assert_eq!(users(&items), [user("andra", "read"), user("döv", "read"), user("ångrat", "failed")]);
    assert_eq!(said(&items), "Du skrev: andra");
    assert_eq!(styr.thread(&t).await["unsent"], 1);

    let kept = message_uuid(&items, "ångrat", "failed");
    let (path, which) = (format!("/api/threads/{t}/again"), json!({ "uuid": kept }));
    let (one, two) = tokio::join!(styr.post(&path, which.clone()), styr.post(&path, which.clone()));
    assert_eq!([one.0, two.0].iter().filter(|&&status| status == 200).count(), 1, "{one:?} {two:?}");

    let items = styr
        .until(&t, "sent again", |t, i| {
            t["state"] == "idle" && settled(i) && said(i).contains("ångrat") && i.last().unwrap()["kind"] == "turn"
        })
        .await;
    assert_eq!(users(&items), [user("andra", "read"), user("döv", "read"), user("ångrat", "read")]);
    assert_eq!(said(&items), "Du skrev: andraDu skrev: ångrat");
    assert_eq!(styr.thread(&t).await["unsent"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_says_what_is_wanted_and_the_clock_leaves_out_the_wait() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("lov").await;
    let items = styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await;
    let wants = styr.thread(&t).await["wants"].clone();
    assert_eq!((wants["what"].as_str(), wants["text"].as_str()), (Some("permission"), Some("Skicka grenen till GitHub")));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    styr.post(&format!("/api/threads/{t}/answer"), json!({ "request": open_ask(&items), "choice": "allow" })).await;
    let items = styr.done(&t).await;
    assert!(items.last().unwrap()["ms"].as_i64().unwrap() < 1200, "{}", items.last().unwrap());
    assert!(styr.thread(&t).await["wants"].is_null());

    // A thread that only waits for an answer can be put away.
    styr.send(&t, "fråga").await;
    styr.until(&t, "asks", |t, _| t["wants"]["text"] == "Vilken färg ska knappen ha?").await;
    let r = styr.http.patch(format!("{}/api/threads/{t}", styr.base)).bearer_auth(TOKEN).json(&json!({ "archived": true }));
    assert_eq!(r.send().await.unwrap().status(), 200);
    let thread = styr.thread(&t).await;
    assert_eq!((&thread["state"], &thread["archived"], &thread["unread"]), (&json!("idle"), &json!(true), &json!(false)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_finds_what_was_said() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("Hej\nÄndra den gröna knappen på 100% bredd").await;
    styr.done(&t).await;
    styr.begin("något helt annat").await;
    let found = styr.get("/api/search?q=100%25%20bredd").await;
    assert_eq!(found.as_object().unwrap().len(), 1);
    assert_eq!(found[&t], "…röna knappen på 100% bredd");
    assert_eq!(styr.get("/api/search?q=%C3%A4ndra").await.as_object().unwrap().len(), 1, "å, ä and ö have small letters too");
}

/// The window shows the reply without its marks for bold and code, and that is what the user searches for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_finds_words_as_the_window_shows_them() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("The button says **Pay** in `cart.ts` now").await;
    styr.done(&t).await;
    for q in ["says%20Pay%20in", "in%20cart.ts%20now"] {
        assert!(styr.get(&format!("/api/search?q={q}")).await[&t].is_string(), "{q} is on the screen but was not found");
    }
    let line = |said: Value| said[&t].as_str().map(String::from);
    let found = line(styr.get("/api/search?q=pay%20in").await).unwrap();
    assert!(found.ends_with("The button says Pay in cart.ts now"), "{found}");
    // The user's own message is shown as it was written, and the source of a reply can be pasted into the search.
    assert!(line(styr.get("/api/search?q=**pay**%20in").await).is_some());
}

/// A message's first sentence names a new thread. A name the user types is theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_the_user_gives_a_thread_is_kept_whole() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("hej").await;
    styr.done(&t).await;
    let name = "Checkout page v2. Test the receipt";
    styr.patch(&t, json!({ "title": name })).await;
    assert_eq!(styr.thread(&t).await["title"], name);
    let long = "A name longer than the seventy characters a new thread gets from its first message";
    styr.patch(&t, json!({ "title": format!("  {long} ") })).await;
    assert_eq!(styr.thread(&t).await["title"], long);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_waits_for_the_answer() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("fråga").await;
    let items = styr.until(&t, "asks", |t, i| t["state"] == "needs_you" && open_ask(i).is_some()).await;
    let answers = json!({ "Vilken färg ska knappen ha?": "Grön" });
    let path = format!("/api/threads/{t}/answer");
    let ask = json!({ "request": open_ask(&items), "choice": "allow", "answers": answers });
    assert_eq!(styr.post(&path, ask.clone()).await.0, 200);
    let items = styr.done(&t).await;
    assert_eq!(said(&items), "Du valde Grön.");
    let (status, body) = styr.post(&path, ask).await;
    assert_eq!(status, 400, "a closed question takes no second answer");
    assert_eq!(body["error"], "This question is closed.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn yes_for_the_thread_never_reaches_the_users_settings() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("lov").await;
    let items = styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await;
    styr.post(&format!("/api/threads/{t}/answer"), json!({ "request": open_ask(&items), "choice": "allow_thread" })).await;
    assert!(said(&styr.done(&t).await).starts_with("Svar: allow session"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_carries_the_reason() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("lov").await;
    let items = styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await;
    let no = json!({ "request": open_ask(&items), "choice": "deny", "message": "inte än" });
    styr.post(&format!("/api/threads/{t}/answer"), no).await;
    let items = styr.done(&t).await;
    assert!(said(&items).contains("deny - inte än"));
    assert_eq!(of(&items, "ask")[0]["status"], "denied");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_closes_an_open_question() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("plan").await;
    styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await;
    styr.post(&format!("/api/threads/{t}/stop"), json!({})).await;
    let items = styr.done(&t).await;
    assert!(open_ask(&items).is_none());
}

#[tokio::test]
async fn reused_request_cannot_approve_a_different_command() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("one id: ask FIRST, read, result FIRST").await;
    let first = open_ask(&styr.until(&t, "first", |_, i| open_ask(i).is_some()).await).unwrap();
    let old = format!("/api/threads/{t}/answer");
    assert_eq!(styr.post(&old, json!({"request":first,"choice":"deny"})).await.0, 200);
    styr.done(&t).await;
    styr.send(&t, "one id: ask SECOND, read").await;
    let next = styr.until(&t, "second", |_, i| of(i, "ask").len() == 2).await;
    let second = open_ask(&next).unwrap();
    for stale in [&first[..], "shared"] {
        assert_eq!(styr.post(&old, json!({"request":stale,"choice":"allow"})).await.0, 400);
    }
    assert_ne!(first, second);
    assert_ne!(second, "shared");
    assert_eq!(styr.get("/api/state").await["decision_ids"], 1);
    let new = format!("/api/threads/{t}/v1/answer");
    assert_eq!(styr.post(&new, json!({"request":first,"choice":"deny"})).await.0, 400);
    assert_eq!(styr.post(&new, json!({"request":second,"choice":"allow"})).await.0, 200);
    let items = styr.until(&t, "second read", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    assert_eq!(said(&items), "[deny][allow]");
}

#[tokio::test]
async fn sequential_approval_then_denial_with_the_same_engine_id() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("one id: ask FIRST, read, result FIRST").await;
    let path = format!("/api/threads/{t}/v1/answer");
    for (count, choice) in [(1, "allow"), (2, "deny")] {
        if count == 2 {
            // Only this message shows that the yes was read.
            styr.done(&t).await;
            styr.send(&t, "one id: ask SECOND, read").await;
        }
        let items = styr.until(&t, "next decision", |_, i| of(i, "ask").len() == count && open_ask(i).is_some()).await;
        assert_eq!(styr.post(&path, json!({"request":open_ask(&items),"choice":choice})).await.0, 200);
    }
    let items = styr.until(&t, "second read", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    assert_eq!(said(&items), "[allow][deny]");
}

/// The agent asks again under an ID that has had a reply, and nothing shows that it has read that reply. The old reply may
/// settle the new question, so it is never offered, and a restart does not offer it either.
async fn unread_reply_then_reuse(steps: &str, act: &str, kept: &[&str]) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin(&format!("one id: {steps}")).await;
    let mut old = vec![];
    if steps.starts_with("ask") || steps.starts_with("tool ") {
        let stop = act == "stop";
        let between = |t: &Value, i: &[Value]| open_ask(i).is_some() && (!stop || t["state"] == "needs_you" && !of(i, "turn").is_empty());
        let request = open_ask(&styr.until(&t, "first question", between).await).unwrap();
        let (path, body) = if stop {
            ("stop", json!({}))
        } else {
            let reason = (act == "deny with reason").then_some("not now");
            ("v1/answer", json!({ "request": request, "choice": act.split(' ').next(), "message": reason }))
        };
        assert_eq!(styr.post(&format!("/api/threads/{t}/{path}"), body).await.0, 200);
        if act == "allow then stop" {
            assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
        }
        old.push(request);
    }
    std::fs::write(dir.path().join("go"), "").unwrap();
    let second = |i: &[Value]| of(i, "ask").iter().any(|a| a["input"]["command"] == "SECOND");
    let items = styr.until(&t, "reuse handled", |t, i| t["error"].is_string() || second(i)).await;
    assert!(!second(&items), "a question was offered that an old reply may settle");
    let failed = styr.thread(&t).await;
    assert_eq!((&failed["state"], &failed["wants"]), (&json!("failed"), &Value::Null));
    assert!(failed["error"].as_str().unwrap().contains("Check what ran before continuing."), "{failed}");
    assert!(!styr.threads.has_engine(&t).await);

    styr.server.abort();
    styr.threads.shut_down().await;
    let styr = Styr::start(&dir).await;
    let items = styr.items(&t).await;
    assert_eq!(of(&items, "ask").iter().map(|a| a["status"].as_str().unwrap()).collect::<Vec<_>>(), kept);
    for request in old {
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), json!({ "request": request, "choice": "allow" })).await.0, 400);
    }
    assert_eq!(styr.thread(&t).await["error"], failed["error"]);

    // The next agent has read nothing under that ID, so it starts clean.
    styr.send(&t, "one id: ask NEW, read").await;
    let request = open_ask(&styr.until(&t, "new question", |_, i| open_ask(i).is_some()).await);
    assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), json!({ "request": request, "choice": "allow" })).await.0, 200);
    assert!(said(&styr.done(&t).await).contains("[allow]"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_from_stop_is_remembered_when_the_agent_cancels_and_reuses_the_id() {
    unread_reply_then_reuse("ask FIRST, done, until go, cancel, ask SECOND, read", "stop", &["denied"]).await;
}

/// Without a cancellation too: the old no would settle SECOND, and the yes meant for SECOND would run THIRD.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_from_stop_is_remembered_when_the_agent_reuses_the_id_without_cancelling() {
    unread_reply_then_reuse("ask FIRST, done, until go, ask SECOND, read, until yes, ask THIRD, read", "stop", &["denied"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_hook_is_remembered_when_the_agent_reuses_the_id_without_cancelling() {
    unread_reply_then_reuse("hook, ask SECOND, read", "allow", &[]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_after_a_failed_turn_is_remembered_when_the_agent_cancels_and_reuses_the_id() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("one id: ask FIRST, until go, fail, cancel, ask SECOND, read").await;
    styr.until(&t, "first question", |_, i| open_ask(i).is_some()).await;
    std::fs::write(dir.path().join("go"), "").unwrap();
    let reused = |t: &Value| t["error"].as_str().is_some_and(|e| e.contains("Check what ran before continuing."));
    let items = styr.until(&t, "reuse handled", |t, i| reused(t) || of(i, "ask").len() == 2).await;
    assert_eq!(of(&items, "ask").len(), 1, "a question was offered that an old no may settle");
    assert_eq!(of(&items, "ask")[0]["status"], "gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_hook_is_remembered_when_the_agent_cancels_and_reuses_the_id() {
    unread_reply_then_reuse("hook, cancel, ask SECOND, read", "allow", &[]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hook_in_between_does_not_forget_a_written_approval() {
    unread_reply_then_reuse("ask FIRST, until go, hook, cancel, ask SECOND, read", "allow", &["allowed"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unread_answer_from_the_user_is_never_left_for_the_next_question() {
    for (act, kept) in [("allow", "allowed"), ("deny", "denied")] {
        unread_reply_then_reuse("ask FIRST, until go, ask SECOND, read", act, &[kept]).await;
        // An error of the agent's own says nothing about the answer.
        unread_reply_then_reuse("ask FIRST, until go, error FIRST, ask SECOND, read", act, &[kept]).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unread_answer_from_the_user_is_remembered_after_the_turn() {
    unread_reply_then_reuse("ask FIRST, until go, done, ask SECOND, read", "allow", &["allowed"]).await;
    unread_reply_then_reuse("ask FIRST, until go, fail, ask SECOND, read", "allow then stop", &["allowed"]).await;
}

/// An unrelated success or a matching refusal under the recycled tool ID must not unlock an unread answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recycled_tool_cannot_confirm_an_approval() {
    for steps in ["error FIRST, tool FIRST, ok FIRST", "tool FIRST, ok FIRST", "error FIRST, ok FIRST"] {
        let steps = format!("ask FIRST, until go, {steps}, ask SECOND, read");
        unread_reply_then_reuse(&steps, "allow", &["allowed"]).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recycled_tool_cannot_confirm_a_denial() {
    let steps = "ask FIRST, until go, error FIRST, tool FIRST, no FIRST, ask SECOND, read";
    unread_reply_then_reuse(steps, "deny with reason", &["denied"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_tools_cannot_confirm_an_approval() {
    let steps = "tool FIRST, ask FIRST, until go, tool FIRST, ok FIRST, error FIRST, ask SECOND, read";
    unread_reply_then_reuse(steps, "allow", &["allowed"]).await;
}

/// Something else than the user's answer let the tool run or refused it. The agent may cancel the question before the next
/// one, after it or never, so a result that fits the answer must not free the ID in the meantime.
async fn result_before_cancellation(act: &str, result: &str, kept: &str) {
    for rest in ["cancel, ask SECOND, read", "ask SECOND, cancel, read", "ask SECOND, read"] {
        for first in ["ask FIRST", "tool FIRST, ask FIRST"] {
            unread_reply_then_reuse(&format!("{first}, until go, {result} FIRST, {rest}"), act, &[kept]).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_before_the_cancellation_cannot_confirm_an_approval() {
    result_before_cancellation("allow", "ok", "allowed").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_before_the_cancellation_cannot_confirm_a_denial() {
    result_before_cancellation("deny with reason", "no", "denied").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_independent_refusal_cannot_confirm_a_denial_without_a_reason() {
    result_before_cancellation("deny", "refused", "denied").await;
}

/// SECOND can already have taken FIRST's no while it still looks open. A yes to SECOND could then reach
/// THIRD even if the server never shows that question. Check the agent's read independently of the history.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unread_denial_must_not_shift_an_approval_to_a_third_question() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let steps = "one id: ask FIRST, until go, refused FIRST, cancel, ask SECOND, read, until advance, ask THIRD, read-third";
    let t = styr.begin(steps).await;
    let path = format!("/api/threads/{t}/v1/answer");
    let first = open_ask(&styr.until(&t, "FIRST", |_, i| open_ask(i).is_some()).await).unwrap();
    assert_eq!(styr.post(&path, json!({ "request": first, "choice": "deny" })).await.0, 200);
    std::fs::write(dir.path().join("go"), "").unwrap();
    let items = styr.until(&t, "reuse handled", |t, i| t["error"].is_string() || said(i).contains("[deny]")).await;
    if let Some(second) = open_ask(&items) {
        assert_eq!(of(&items, "ask")[1]["input"]["command"], "SECOND");
        assert_ne!(first, second);
        assert_eq!(styr.post(&path, json!({ "request": second, "choice": "allow" })).await.0, 200);
        std::fs::write(dir.path().join("advance"), "").unwrap();
        styr.until(&t, "agent stopped", |t, _| t["state"] == "failed").await;
    }
    let history = styr.items(&t).await;
    assert!(!of(&history, "ask").iter().any(|a| a["input"]["command"] == "THIRD"));
    let read = std::fs::read_to_string(dir.path().join("third-read"));
    assert_ne!(read.as_deref().ok(), Some("allow"), "THIRD read the approval for SECOND");
    assert_eq!(of(&history, "ask").len(), 1, "SECOND must never invite an answer");
    assert!(!styr.threads.has_engine(&t).await);
}

/// The same agent, but with a message it has read after the old answer. Now that answer can settle nothing, and the ID is free.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_message_frees_the_id_after_a_result_and_a_cancellation() {
    for (choice, result) in [("allow", "ok"), ("deny", "no")] {
        let dir = TempDir::new().unwrap();
        let styr = Styr::start(&dir).await;
        let t = styr.begin(&format!("one id: ask FIRST, until go, {result} FIRST, cancel")).await;
        let request = open_ask(&styr.until(&t, "FIRST", |_, i| open_ask(i).is_some()).await);
        let answer = json!({ "request": request, "choice": choice, "message": "not now" });
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), answer).await.0, 200);
        std::fs::write(dir.path().join("go"), "").unwrap();
        styr.done(&t).await;
        let session = styr.thread(&t).await["session"].clone();
        styr.send(&t, "one id: ask SECOND, read").await;
        let request = open_ask(&styr.until(&t, "SECOND", |t, i| t["error"].is_string() || open_ask(i).is_some()).await);
        let other = if choice == "allow" { "deny" } else { "allow" };
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), json!({ "request": request, "choice": other })).await.0, 200);
        let items = styr.until(&t, "SECOND read", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
        assert_eq!(said(&items), format!("[{other}]"), "SECOND got the old {choice}");
        assert!(styr.threads.has_engine(&t).await);
        assert_eq!(styr.thread(&t).await["session"], session);
    }
}

/// An agent with a new request ID for every question needs no proof, not even when its tool IDs repeat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unique_request_ids_need_no_proof() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("one id: fresh A, fresh B, fresh A, fresh A").await;
    for (n, choice) in ["allow", "deny", "allow", "deny"].into_iter().enumerate() {
        let items = styr.until(&t, "question", |_, i| of(i, "ask").len() == n + 1 && open_ask(i).is_some()).await;
        let answer = json!({ "request": open_ask(&items), "choice": choice });
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), answer).await.0, 200);
    }
    assert_eq!(said(&styr.done(&t).await), "[allow][deny][allow][deny]");
    assert!(styr.threads.has_engine(&t).await);
}

/// Even an agent that has read the answer and gives back what it says needs a later message before it uses the ID again. Its
/// result looks no different from one that came without the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_cannot_confirm_an_answer_that_was_read() {
    for (act, kept) in [("allow", "allowed"), ("deny", "denied"), ("deny with reason", "denied")] {
        for first in ["ask FIRST", "tool FIRST, ask FIRST"] {
            unread_reply_then_reuse(&format!("{first}, until go, read, result FIRST, ask SECOND, read"), act, &[kept]).await;
        }
    }
}

/// With a message in between, every question under one ID gets a decision of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn true_reuse_works_after_the_users_own_answers() {
    three_decisions("").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn true_reuse_works_with_distinct_tool_rows() {
    three_decisions("tool").await;
}

/// Two identical tool results do not prove that the agent read two answers. A later message does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn true_reuse_works_when_both_ids_repeat_after_a_later_message() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let steps = "one id: tool A, ask A, read, result A";
    let t = styr.begin(steps).await;
    for (n, choice) in ["allow", "deny", "allow"].into_iter().enumerate() {
        if n > 0 {
            styr.send(&t, steps).await;
        }
        let items = styr.until(&t, "fresh question", |_, i| open_ask(i).is_some()).await;
        let answer = json!({ "request": open_ask(&items), "choice": choice });
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), answer).await.0, 200);
        let done = styr.done(&t).await;
        assert_eq!(of(&done, "turn").len(), n + 1);
        assert!(styr.threads.has_engine(&t).await);
    }
    let items = styr.items(&t).await;
    assert_eq!(said(&items), "[allow][deny][allow]");
    assert_eq!(of(&items, "ask").iter().map(|a| a["status"].as_str().unwrap()).collect::<Vec<_>>(), ["allowed", "denied", "allowed"]);
}

/// The last answer is in the pipe but the agent never reads it before asking THIRD. Its only evidence is an old result.
/// `first` is a turn of its own with a question about A that is answered and read. `prior` counts the questions before the last.
async fn late_result(first: &str, prefix: &str, prior: usize, choice: &str) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let late = if choice == "allow" { "ok" } else { "no" };
    let last = format!("one id: {prefix}ask A, until go, {late} A, ask THIRD, read");
    let t = styr.begin(if first.is_empty() { &last } else { first }).await;
    for n in if first.is_empty() { prior } else { 0 }..=prior {
        let items = styr.until(&t, "question about A", |_, i| of(i, "ask").len() == n + 1).await;
        let ask = of(&items, "ask")[n];
        assert_eq!(ask["status"], "open");
        let answer = json!({ "request": ask["request"], "choice": choice, "message": "not now" });
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), answer).await.0, 200);
        if n < prior {
            styr.done(&t).await;
            styr.send(&t, &last).await;
        }
    }
    std::fs::write(dir.path().join("go"), "").unwrap();
    let items = styr.until(&t, "reuse handled", |t, i| t["error"].is_string() || of(i, "ask").len() > prior + 1).await;
    assert_eq!(of(&items, "ask").len(), prior + 1, "THIRD could take an unread {choice}");
    assert_eq!(said(&items), if first.is_empty() { String::new() } else { format!("[{choice}]") });
    assert!(!styr.threads.has_engine(&t).await);
    assert_eq!(styr.thread(&t).await["state"], "failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_result_after_yes() {
    late_result("one id: ask A, read, result A", "", 1, "allow").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_result_after_no() {
    late_result("one id: ask A, read, result A", "", 1, "deny").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_result_after_visible_yes() {
    late_result("one id: tool A, ask A, read, result A", "tool A, ", 1, "allow").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_result_after_visible_no() {
    late_result("one id: tool A, ask A, read, result A", "tool A, ", 1, "deny").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_result_after_two_questions() {
    late_result("", "also A, another A, ok A, ", 2, "allow").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_result_after_cancellation() {
    late_result("", "ask A, cancel, ", 1, "allow").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_result_after_overlapping_turn() {
    late_result("", "tool A, tool A, done, tool A, ", 0, "allow").await;
}

async fn three_decisions(tool: &str) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let steps = |command| match tool {
        "" => format!("one id: ask {command}, read, result {command}"),
        _ => format!("one id: {tool} {command}, ask {command}, read, result {command}"),
    };
    let t = styr.begin(&steps("A")).await;
    for (n, (command, choice)) in [("A", "allow"), ("B", "deny"), ("C", "allow")].into_iter().enumerate() {
        if n > 0 {
            styr.send(&t, &steps(command)).await;
        }
        let asked = |_: &Value, i: &[Value]| open_ask(i).is_some() && of(i, "ask").last().unwrap()["input"]["command"] == command;
        let request = open_ask(&styr.until(&t, command, asked).await);
        let answer = json!({ "request": request, "choice": choice });
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), answer).await.0, 200);
        styr.until(&t, "turn done", |t, i| t["state"] == "idle" && of(i, "turn").len() == n + 1).await;
        assert!(styr.threads.has_engine(&t).await);
    }
    let items = styr.items(&t).await;
    assert_eq!(said(&items), "[allow][deny][allow]");
    let asks: Vec<_> = of(&items, "ask").iter().map(|a| a["status"].as_str().unwrap()).collect();
    assert_eq!(asks, ["allowed", "denied", "allowed"]);
}

/// Styr's own replies do not end an agent for good: once it has a later message, the ID can be used again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_message_frees_the_id_after_every_reply_of_styrs_own() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("one id: hook, read").await;
    styr.until(&t, "hook refused", |t, i| t["state"] == "idle" && said(i) == "[error]").await;
    styr.send(&t, "one id: ask A, done, read").await;
    styr.until(&t, "A in the background", |t, i| t["state"] == "needs_you" && of(i, "turn").len() == 2).await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
    styr.until(&t, "no after stop", |t, i| t["state"] == "idle" && said(i) == "[error][deny]").await;
    styr.send(&t, "one id: ask B, fail, read").await;
    styr.until(&t, "no after failure", |_, i| said(i) == "[error][deny][deny]").await;
    styr.send(&t, "one id: ask C, read").await;
    let request = open_ask(&styr.until(&t, "C", |_, i| open_ask(i).is_some()).await);
    assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), json!({ "request": request, "choice": "allow" })).await.0, 200);
    let items = styr.until(&t, "C read", |_, i| said(i) == "[error][deny][deny][allow]").await;
    let asks: Vec<_> = of(&items, "ask").iter().map(|a| a["status"].as_str().unwrap()).collect();
    assert_eq!(asks, ["denied", "gone", "allowed"]);
}

/// The first reply was read, and Stop closed the question after it. The agent reads in order, so once it has the next
/// message it has every earlier reply as well, and the ID is free again for the same agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_message_the_agent_has_read_frees_the_id() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("one id: ask A, read, result A").await;
    let request = open_ask(&styr.until(&t, "A", |_, i| open_ask(i).is_some()).await);
    assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), json!({ "request": request, "choice": "allow" })).await.0, 200);
    styr.done(&t).await;
    styr.send(&t, "one id: ask B, read").await;
    styr.until(&t, "B", |_, i| of(i, "ask").len() == 2).await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
    styr.until(&t, "stopped", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    assert!(styr.threads.has_engine(&t).await);
    styr.send(&t, "one id: ask C, read").await;
    let items = styr.until(&t, "C or a failure", |t, i| t["state"] == "failed" || of(i, "ask").len() == 3).await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), json!({ "request": open_ask(&items), "choice": "allow" })).await.0, 200);
    let items = styr.until(&t, "C read", |t, i| t["state"] == "idle" && of(i, "turn").len() == 3).await;
    assert_eq!(said(&items), "[allow][allow]");
    let asks: Vec<_> = of(&items, "ask").iter().map(|a| a["status"].as_str().unwrap()).collect();
    assert_eq!(asks, ["allowed", "denied", "allowed"]);
}

/// Two requests open at once under one ID. Nobody can say which of them an answer is for, so none may be sent and nothing
/// more may be asked by that agent. A restart keeps the reason, and the next agent can use the ID again.
async fn overlapping_requests(prompt: &str, attempted: bool) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin(prompt).await;
    let request = open_ask(&styr.until(&t, "first", |_, i| open_ask(i).is_some()).await);
    let first = if attempted {
        block_input(&styr, &t, true).await;
        let first = answering(&styr, &t, &request);
        tokio::time::sleep(Duration::from_millis(50)).await;
        on_its_way(&styr, &t, &request).await;
        Some(first)
    } else {
        std::fs::write(dir.path().join("go"), "").unwrap();
        None
    };
    std::fs::write(dir.path().join("overlap"), "").unwrap();
    let items = styr.until(&t, "overlap handled", |t, i| t["state"] == "failed" || of(i, "ask").len() > 1).await;
    assert_eq!(of(&items, "ask").len(), 1, "the ambiguous ID was offered for another decision");
    let failed = styr.thread(&t).await;
    assert_eq!((&failed["state"], &failed["wants"]), (&json!("failed"), &Value::Null));
    let error = failed["error"].as_str().unwrap();
    assert!(error.contains("Check what ran before continuing."), "{error}");
    assert!(!styr.threads.has_engine(&t).await);
    if let Some(first) = first {
        assert_eq!(within(10, "the attempted answer is refused", first).await.unwrap().0, 400);
    }
    // An agent that was still there would now read whatever was left for it.
    std::fs::write(dir.path().join("go"), "").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!dir.path().join("answered").exists(), "an answer reached the agent");
    let refused = async |styr: &Styr| {
        for path in ["answer", "v1/answer"] {
            for stale in [request.as_deref().unwrap(), "shared"] {
                let yes = json!({ "request": stale, "choice": "allow" });
                assert_eq!(styr.post(&format!("/api/threads/{t}/{path}"), yes).await.0, 400);
            }
        }
    };
    refused(&styr).await;
    let kept = ("gone".to_string(), attempted.then(|| "allow".to_string()));
    let history = serde_json::to_string(&styr.items(&t).await).unwrap();
    assert!(!history.contains("refused both"), "only what was observed may be claimed");
    assert_eq!(on_disk(&dir), kept);

    styr.server.abort();
    styr.threads.shut_down().await;
    let styr = Styr::start(&dir).await;
    assert_eq!(on_disk(&dir), kept);
    let after = styr.thread(&t).await;
    assert_eq!((&after["state"], &after["error"]), (&json!("failed"), &failed["error"]));
    refused(&styr).await;

    for (count, choice) in [(2, "deny"), (3, "allow")] {
        styr.send(&t, "one id: ask NEXT, read").await;
        let items = styr.until(&t, "next decision", |_, i| of(i, "ask").len() == count && open_ask(i).is_some()).await;
        refused(&styr).await;
        let answer = json!({ "request": open_ask(&items), "choice": choice });
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), answer).await.0, 200);
        styr.until(&t, "answer read", |t, i| t["state"] == "idle" && said(i).ends_with(&format!("[{choice}]"))).await;
    }
    let items = styr.items(&t).await;
    let asks: Vec<_> = of(&items, "ask").iter().map(|a| a["status"].as_str().unwrap()).collect();
    assert_eq!(asks, ["gone", "denied", "allowed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_request_ids_end_the_agent() {
    overlapping_requests("overlap requests", false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hook_callback_with_the_id_of_an_open_question_ends_the_agent() {
    overlapping_requests("overlap hook", false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_request_ids_keep_the_attempted_choice() {
    overlapping_requests("overlap requests", true).await;
}

/// Command, status and output of every tool row.
fn tool_rows(items: &[Value]) -> Vec<(&str, &str, &str)> {
    let text = |v| Value::as_str(v).unwrap();
    items.iter().filter(|t| t["kind"] == "tool").map(|t| (text(&t["input"]["command"]), text(&t["status"]), text(&t["output"]))).collect()
}

/// Two rows nobody can match with a result: neither may show one, and both must say why.
fn assert_unattributed(items: &[Value], commands: [&str; 2]) {
    assert!(of(items, "tool").iter().all(|t| t["outcome_unknown"] == true));
    let rows = tool_rows(items);
    assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), commands);
    for (_, status, output) in rows {
        assert_eq!(status, "stopped");
        assert!(output.contains("cannot tell which result"), "{output}");
        assert!(!output.contains("RESULT"), "a result was given to a command: {output}");
        // The window hides shorter output from a stopped tool.
        assert!(output.len() >= 200);
    }
    assert_eq!(of(items, "note").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replayed_tool_result_cannot_succeed_for_the_next_command() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("shared tool: +FIRST;-passed;+SECOND;-passed;@next;!failed").await;
    let check = |items: &[Value]| {
        assert_eq!(tool_rows(items)[0], ("FIRST", "ok", "passed"));
        let second = of(items, "tool")[1];
        assert_eq!(second["outcome_unknown"], true, "a replay cannot prove the second command succeeded");
        assert_ne!(second["status"], "ok");
        assert_ne!(second["output"], "passed");
    };
    let before = styr
        .until(&t, "second result", |_, items| {
            of(items, "tool").get(1).is_some_and(|r| r["status"] != "running" || r["outcome_unknown"] == true)
        })
        .await;
    check(&before);
    std::fs::write(dir.path().join("next"), "").unwrap();
    check(&styr.done(&t).await);
    styr.server.abort();
    styr.threads.shut_down().await;
    check(&Styr::start(&dir).await.items(&t).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replayed_tool_result_is_scoped_to_the_engine_not_the_turn() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("shared tool: +FIRST;-one;+SECOND;-two").await;
    assert_eq!(tool_rows(&styr.done(&t).await), [("FIRST", "ok", "one"), ("SECOND", "ok", "two")]);
    styr.send(&t, "shared tool: +THIRD;-one;!three").await;
    let items = styr.until(&t, "second turn", |_, i| of(i, "turn").len() == 2).await;
    assert_eq!(of(&items, "tool")[2]["outcome_unknown"], true);

    styr.server.abort();
    styr.threads.shut_down().await;
    let styr = Styr::start(&dir).await;
    styr.send(&t, "shared tool: +FOURTH;-one").await;
    let items = styr.until(&t, "third turn", |_, i| of(i, "turn").len() == 3).await;
    assert_eq!(tool_rows(&items)[3], ("FOURTH", "ok", "one"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_tool_ids_never_give_a_result_to_the_wrong_command() {
    for (second, results) in [
        ("SECOND", ["-RESULT", "!RESULT"]),
        ("SECOND", ["!RESULT", "-RESULT"]),
        ("gh pr create", ["-RESULT", "-RESULT"]),
        ("gh pr create", ["!RESULT", "!RESULT"]),
    ] {
        let dir = TempDir::new().unwrap();
        let styr = Styr::start(&dir).await;
        let url = "https://github.com/a/b/pull/1";
        let [one, two] = results;
        let t = styr.begin(&format!("shared tool: +gh pr create;+{second};>helper;{one} {url};@next;{two} {url};@end")).await;
        // The turn is still going, so what the first result did is seen before the second comes.
        let items = styr.until(&t, "two rows", |_, i| of(i, "tool").len() == 2 && of(i, "note").len() == 1).await;
        assert!(tool_rows(&items).iter().all(|r| r.1 == "running" && !r.2.contains("RESULT")), "{items:#?}");
        assert!(of(&items, "tool").iter().all(|t| t["outcome_unknown"] == true));
        assert!(of(&items, "tool").iter().all(|t| t["steps"] == 0), "a helper's step was given to a command");
        std::fs::write(dir.path().join("next"), "").unwrap();
        let items = styr.until(&t, "both ended", |_, i| tool_rows(i).iter().all(|r| r.1 != "running")).await;
        assert_unattributed(&items, ["gh pr create", second]);
        assert_eq!(styr.thread(&t).await["pr"], Value::Null, "a pull request was read from an unattributed result");
        std::fs::write(dir.path().join("end"), "").unwrap();
        assert_unattributed(&styr.done(&t).await, ["gh pr create", second]);

        styr.server.abort();
        styr.threads.shut_down().await;
        let styr = Styr::start(&dir).await;
        assert_unattributed(&styr.items(&t).await, ["gh pr create", second]);
        // Once all results are in, the ID is good for a tool of its own again.
        styr.send(&t, "shared tool: +THIRD;-third").await;
        let items = styr.until(&t, "second turn", |_, i| of(i, "turn").len() == 2).await;
        assert_eq!(tool_rows(&items)[2], ("THIRD", "ok", "third"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_between_the_results_of_a_shared_tool_id_confirms_neither() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    // The third row shows that the server has read the first result.
    let t = styr.begin("shared tool: +SAME;+SAME;-RESULT;+THIRD;@never").await;
    styr.until(&t, "three rows", |_, i| of(i, "tool").len() == 3).await;
    styr.server.abort();
    styr.threads.shut_down().await;
    let styr = Styr::start(&dir).await;
    let items = styr.items(&t).await;
    let rows = tool_rows(&items);
    assert!(of(&items, "tool").iter().all(|t| t["outcome_unknown"] == true));
    assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), ["SAME", "SAME", "THIRD"]);
    assert!(rows.iter().all(|r| r.1 == "stopped" && r.2.contains("cannot tell which result")), "{rows:?}");
    assert_eq!(styr.thread(&t).await["state"], "failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shared_tool_id_stays_unattributed_until_every_result_is_in() {
    // With the same words three times, two of them may be replays, and then two results are still to come.
    for (results, all_in) in [(["one", "two", "three"], true), (["RESULT", "RESULT", "RESULT"], false)] {
        let [one, two, three] = results;
        let dir = TempDir::new().unwrap();
        let styr = Styr::start(&dir).await;
        let t = styr.begin(&format!("shared tool: +ONE;+TWO;-{one};+THREE;-{two};-{three};+FOUR;-four;+FIVE;!five")).await;
        let items = styr.done(&t).await;
        let rows = tool_rows(&items);
        assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), ["ONE", "TWO", "THREE", "FOUR", "FIVE"]);
        let uncertain = if all_in { 3 } else { 5 };
        assert!(rows[..uncertain].iter().all(|r| r.1 == "stopped" && r.2.contains("cannot tell which result")), "{rows:?}");
        if all_in {
            assert_eq!(rows[3..], [("FOUR", "ok", "four"), ("FIVE", "failed", "five")]);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_that_shares_a_tool_id_does_not_answer_for_the_command() {
    for steps in ["+FIRST;*question;-RESULT;-RESULT", "*question;+FIRST;-RESULT;-RESULT"] {
        let dir = TempDir::new().unwrap();
        let styr = Styr::start(&dir).await;
        let t = styr.begin(&format!("shared tool: {steps}")).await;
        let items = styr.done(&t).await;
        let rows = tool_rows(&items);
        assert_eq!((rows.len(), rows[0].1), (1, "stopped"), "{rows:?}");
        assert!(rows[0].2.contains("cannot tell which result"));
    }
}

/// The window puts a decision on the rows with the same `tool_id`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decision_is_only_linked_to_the_one_command_it_was_about() {
    for (steps, linked, statuses) in [
        // One after the other: the no belongs to the first alone.
        ("+FIRST;?FIRST;!denied;+SECOND;-second", Some(0), ["failed", "ok"]),
        ("+FIRST;-first;+SECOND;?SECOND;!denied", Some(1), ["ok", "failed"]),
        // Asked while both were running: nobody can say whose it is, even with the same command.
        ("+SAME;+SAME;?SAME;!denied;-ran", None, ["stopped", "stopped"]),
    ] {
        let dir = TempDir::new().unwrap();
        let styr = Styr::start(&dir).await;
        let t = styr.begin(&format!("shared tool: {steps}")).await;
        let asked = open_ask(&styr.until(&t, "a question", |_, i| open_ask(i).is_some()).await);
        let no = json!({ "request": asked, "choice": "deny" });
        assert_eq!(styr.post(&format!("/api/threads/{t}/v1/answer"), no).await.0, 200);
        let before = styr.done(&t).await;
        styr.server.abort();
        styr.threads.shut_down().await;
        let after = Styr::start(&dir).await.items(&t).await;
        for items in [before, after] {
            let (tools, asks) = (of(&items, "tool"), of(&items, "ask"));
            assert_eq!(tools.iter().map(|r| r["status"].as_str().unwrap()).collect::<Vec<_>>(), statuses, "{steps}");
            assert_eq!(asks[0]["status"], "denied");
            let same: Vec<_> = (0..tools.len()).filter(|&i| tools[i]["tool_id"] == asks[0]["tool_id"]).collect();
            assert_eq!(same, linked.into_iter().collect::<Vec<usize>>(), "{steps}");
        }
    }
}

/// Several windows at once: each call is in line for the thread's lock before the next is made, and none is let in until
/// all are. That needs a runtime with one thread, see `in_hand`.
async fn in_line(styr: &Styr, thread: &str, calls: Vec<(&str, Value)>) -> Vec<(u16, Value)> {
    let live = styr.threads.get(thread).unwrap();
    let held = live.lock().await;
    in_hand(&live, 2, "only the list and the test have the thread").await;
    let mut waiting = vec![];
    for (n, (what, body)) in calls.into_iter().enumerate() {
        let call = styr.http.post(format!("{}/api/threads/{thread}/{what}", styr.base)).bearer_auth(TOKEN).json(&body);
        waiting.push(tokio::spawn(async move {
            let r = call.send().await.unwrap();
            (r.status().as_u16(), r.json().await.unwrap())
        }));
        in_hand(&live, 3 + n, "the call is in line").await;
    }
    drop(held);
    let mut said = vec![];
    for call in waiting {
        said.push(within(30, "the call is answered", call).await.unwrap());
    }
    said
}

/// What the windows have been told since `heard` began to listen.
fn told(heard: &mut tokio::sync::broadcast::Receiver<String>) -> Vec<Value> {
    std::iter::from_fn(|| heard.try_recv().ok()).map(|m| serde_json::from_str(&m).unwrap()).collect()
}

const STOPPING: &str = "The agent is stopping. It no longer takes an answer.";

#[tokio::test(flavor = "current_thread")]
async fn two_windows_answer_at_once_and_only_the_first_counts() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    for (first, second, status, reply) in [
        ("allow", "deny", "allowed", "Svar: allow -"),
        ("deny", "allow", "denied", "Svar: deny -"),
        ("allow_thread", "deny", "allowed", "Svar: allow session"),
    ] {
        let t = styr.begin("lov").await;
        let request = open_ask(&styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await);
        let answer = |choice: &str| ("answer", json!({ "request": request, "choice": choice }));
        let got = in_line(&styr, &t, vec![answer(first), answer(second)]).await;
        assert_eq!((got[0].0, got[1].0), (200, 400), "{got:?}");
        assert_eq!(got[1].1["error"], "This question is closed.");
        let items = styr.done(&t).await;
        assert_eq!((&of(&items, "ask")[0]["status"], &of(&items, "ask")[0]["answer"]["choice"]), (&json!(status), &json!(first)));
        assert!(said(&items).starts_with(reply), "{}", said(&items));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn answers_in_line_behind_a_stop_are_refused() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("lov").await;
    let request = open_ask(&styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await);
    let answer = |choice: &str| ("answer", json!({ "request": request, "choice": choice }));
    let mut heard = styr.threads.listen();
    let got = in_line(&styr, &t, vec![("stop", json!({})), answer("allow"), answer("allow_thread"), answer("deny")]).await;
    assert_eq!(got[0].0, 200);
    for (status, body) in &got[1..] {
        assert_eq!((*status, &body["error"]), (400, &json!(STOPPING)));
    }
    let items = styr.done(&t).await;
    let ask = of(&items, "ask")[0];
    assert_eq!((&ask["status"], &ask["answer"]), (&json!("denied"), &Value::Null));
    assert_eq!(of(&items, "tool")[0]["status"], "stopped");
    assert_eq!(items.last().unwrap()["result"], "stopped");
    let closed = |m: &Value| m["t"] == "thread" && m["data"]["wants"].is_null() && m["data"]["activity"]["phase"] == "stopping";
    assert!(told(&mut heard).iter().any(closed), "the windows hear that nothing waits for the user while it stops");

    // The next turn asks and is answered as usual.
    styr.send(&t, "lov").await;
    let request = open_ask(&styr.until(&t, "asks again", |_, i| open_ask(i).is_some()).await);
    let answer = ("answer", json!({ "request": request, "choice": "allow" }));
    let got = in_line(&styr, &t, vec![answer, ("stop", json!({}))]).await;
    assert_eq!((got[0].0, got[1].0), (200, 200), "an answer before the stop counts");
    let items = styr.done(&t).await;
    assert_eq!(of(&items, "ask")[1]["status"], "allowed");
}

/// The agent never hears the stop, so it is ended after eight seconds. Until then no window can say yes.
#[tokio::test(flavor = "current_thread")]
async fn a_deaf_agent_takes_no_answer_while_it_is_stopped() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("kvar").await;
    let items = styr.until(&t, "done and asking", |t, i| t["state"] == "needs_you" && of(i, "turn").len() == 1).await;
    let request = open_ask(&items);
    styr.send(&t, "döv").await;
    styr.until(&t, "read", |_, i| i.iter().any(|u| u["text"] == "döv" && u["status"] == "read")).await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
    for choice in ["allow", "allow_thread", "deny"] {
        let (status, body) = styr.post(&format!("/api/threads/{t}/answer"), json!({ "request": request, "choice": choice })).await;
        assert_eq!((status, &body["error"]), (400, &json!(STOPPING)));
    }
    let items = styr.until(&t, "stopped", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    assert_eq!((&of(&items, "ask")[0]["status"], &of(&items, "ask")[0]["answer"]), (&json!("denied"), &Value::Null));
    assert!(styr.thread(&t).await["wants"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_that_cannot_be_saved_are_refused_and_the_turn_goes_on() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let db = rusqlite::Connection::open(dir.path().join("styr.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_ask BEFORE INSERT ON items WHEN NEW.data ->> 'kind' = 'ask' BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    let mut heard = styr.threads.listen();
    let t = styr.begin("kvar lov").await;
    let items = styr.done(&t).await;
    assert!(of(&items, "ask").is_empty());
    assert!(!told(&mut heard).iter().any(|m| m["item"]["kind"] == "ask"), "no window may show a request that was not saved");
    assert!(said(&items).starts_with("Svar: deny - Styr could not save this request"), "{}", said(&items));
    assert_eq!(of(&items, "tool")[0]["status"], "failed");
    assert!(styr.thread(&t).await["wants"].is_null());

    db.execute_batch("DROP TRIGGER reject_ask").unwrap();
    styr.send(&t, "lov").await;
    let items = styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/answer"), json!({ "request": open_ask(&items), "choice": "allow" })).await.0, 200);
    assert!(said(&styr.done(&t).await).contains("Svar: allow -"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_cannot_be_saved_leaves_the_one_beside_it_alone() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let db = rusqlite::Connection::open(dir.path().join("styr.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_one BEFORE INSERT ON items
         WHEN NEW.data ->> 'kind' = 'ask' AND NEW.data ->> '$.input.command' = 'git fetch'
         BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    let t = styr.begin("kvar lov").await;
    let items = styr.until(&t, "asks", |t, i| t["state"] == "needs_you" && open_ask(i).is_some()).await;
    let asks = of(&items, "ask");
    assert_eq!((asks.len(), &asks[0]["input"]["command"]), (1, &json!("git push origin min-gren")));
    let yes = json!({ "request": open_ask(&items), "choice": "allow_thread" });
    assert_eq!(styr.post(&format!("/api/threads/{t}/answer"), yes).await.0, 200);
    let items = styr.done(&t).await;
    assert!(said(&items).starts_with("Svar: allow session"));
    assert!(styr.thread(&t).await["wants"].is_null());
}

#[tokio::test]
async fn an_answer_waiting_for_the_thread_is_refused_when_shutdown_begins() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("lov").await;
    let items = styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await;
    let request = open_ask(&items).unwrap();

    // Queue the answer first. Shutdown marks the server as closing before it waits for the same lock.
    let live = styr.threads.get(&t).unwrap();
    let held = live.lock().await;
    let mut answer = std::pin::pin!(styr.threads.answer(&t, &request, "allow", None, None));
    assert!(futures::poll!(&mut answer).is_pending());
    let mut closing = std::pin::pin!(styr.threads.shut_down());
    assert!(futures::poll!(&mut closing).is_pending());
    drop(held);
    let refused = within(5, "late answer", answer).await.unwrap_err();
    assert!(refused.to_string().starts_with("Styr is closing"));
    within(5, "shutdown", closing).await;

    // Both window versions can still have an accepted connection.
    for route in ["answer", "v1/answer"] {
        let path = format!("/api/threads/{t}/{route}");
        let (status, body) = styr.post(&path, json!({ "request": request, "choice": "allow" })).await;
        assert_eq!(status, 400);
        assert!(body["error"].as_str().unwrap().starts_with("Styr is closing"));
    }
    assert_eq!(on_disk(&dir), ("open".into(), None));
}

/// The status and the choice of the only request in the thread, as they are on disk.
fn on_disk(dir: &TempDir) -> (String, Option<String>) {
    let db = rusqlite::Connection::open(dir.path().join("styr.db")).unwrap();
    let kept = "SELECT data ->> 'status', data ->> '$.answer.choice' FROM items WHERE data ->> 'kind' = 'ask'";
    db.query_row(kept, [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
}

/// The agent has ended, but what it left running holds its pipes open, so nothing else tells that it is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_an_agent_that_has_ended_is_not_told_as_delivered() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("abandoned").await;
    let items = styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await;
    let mut heard = styr.threads.listen();
    let yes = json!({ "request": open_ask(&items), "choice": "allow" });
    let path = format!("/api/threads/{t}/answer");
    let (status, body) = styr.post(&path, yes.clone()).await;
    assert_eq!((status, &body["error"]), (400, &json!("Styr could not confirm delivery of your answer.")));
    let items = styr.until(&t, "failed", |t, i| t["state"] == "failed" && of(i, "turn").len() == 1).await;
    let ask = of(&items, "ask")[0];
    assert_eq!((&ask["status"], &ask["answer"]["choice"]), (&json!("gone"), &json!("allow")), "what the user said is kept");
    assert_eq!(on_disk(&dir), ("gone".into(), Some("allow".into())));
    assert!(!told(&mut heard).iter().any(|m| m["item"]["status"] == "allowed"), "no window was told that it was allowed");
    assert!(styr.thread(&t).await["wants"].is_null());
    assert_eq!(styr.post(&path, yes).await.0, 400);

    // The next agent starts clean: nobody sends it the old yes.
    styr.send(&t, "lov").await;
    let items = styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await;
    assert_eq!(of(&items, "ask").len(), 2);
    assert_eq!(styr.post(&path, json!({ "request": open_ask(&items), "choice": "deny" })).await.0, 200);
    assert!(said(&styr.done(&t).await).starts_with("Svar: deny -"));
}

/// An agent that asks and then reads nothing more, with so much sent to it that an answer cannot get through.
async fn asked_by_a_busy_agent(styr: &Styr) -> (String, Option<String>) {
    let t = styr.begin("lov busy").await;
    let request = block_input(styr, &t, true).await;
    (t, request)
}

async fn block_input(styr: &Styr, t: &str, fill: bool) -> Option<String> {
    let request = open_ask(&styr.until(t, "asks", |_, i| open_ask(i).is_some()).await);
    styr.send(t, "last one read").await;
    styr.until(t, "read by the agent", |_, i| i.iter().any(|u| u["text"] == "last one read" && u["status"] == "queued")).await;
    if !fill {
        return request;
    }
    // More than any pipe holds. A picture, since the pretend agent repeats every word.
    let picture = json!({ "media": "image/png", "data": "AAAA".repeat(500_000) });
    let (status, body) = styr.post(&format!("/api/threads/{t}/send"), json!({ "uuid": id(), "images": [picture] })).await;
    assert_eq!(status, 200, "{body}");
    request
}

async fn let_agent_read_answer(dir: &TempDir, choice: &str) {
    std::fs::write(dir.path().join("go"), "").unwrap();
    within(10, "agent reads full line", async {
        while !std::fs::read_to_string(dir.path().join("answered")).is_ok_and(|s| s.trim() == format!("\"{choice}\"")) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

/// Queue cancellation ahead of settle on the thread lock, then let the agent read the whole
/// line before either can run. Styr can no longer prevent that read, but must flag the reuse.
#[tokio::test(flavor = "current_thread")]
async fn cancellation_sees_written_before_settle() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("cancel partial").await;
    let request = block_input(&styr, &t, false).await;
    let first = answering(&styr, &t, &request);
    tokio::time::sleep(Duration::from_millis(200)).await;
    on_its_way(&styr, &t, &request).await;

    let live = styr.threads.get(&t).unwrap();
    let held = live.lock().await;
    in_hand(&live, 3, "list, test and pending receipt").await;
    std::fs::write(dir.path().join("cancel"), "").unwrap();
    in_hand(&live, 4, "cancellation waiting for the thread").await;
    let_agent_read_answer(&dir, "allow").await;
    drop(held);

    assert_eq!(within(10, "first answer settled", first).await.unwrap().0, 200);
    let items = styr.until(&t, "reuse detected", |t, i| t["state"] == "failed" || of(i, "ask").len() == 2).await;
    assert_eq!(of(&items, "ask").len(), 1);
    assert_eq!(of(&items, "ask")[0]["status"], "allowed");
    assert_eq!(on_disk(&dir), ("allowed".into(), Some("allow".into())));
    assert!(styr.thread(&t).await["error"].as_str().unwrap().contains("Check what ran"));
    assert_eq!(styr.thread(&t).await["state"], "failed");
}

/// A full line can still be unread when the agent cancels and immediately reuses the ID.
/// Hold its reader until Styr sees the second request. No second choice is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_written_approval_cannot_be_offered_as_a_new_decision() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("cancel queued").await;
    let request = block_input(&styr, &t, false).await.unwrap();
    let path = format!("/api/threads/{t}/v1/answer");
    assert_eq!(styr.post(&path, json!({"request":request,"choice":"allow"})).await.0, 200);
    assert!(!dir.path().join("answered").exists());
    std::fs::write(dir.path().join("cancel"), "").unwrap();
    let items = styr.until(&t, "ID reused", |t, i| t["state"] == "failed" || of(i, "ask").len() == 2).await;
    if open_ask(&items).is_some() {
        std::fs::write(dir.path().join("go"), "").unwrap();
        let reply = styr.until(&t, "response to second command", |_, i| said(i).contains("second ")).await;
        assert!(!said(&reply).contains("second allowed"), "the first approval reached the second command");
    }
    let failed = styr.thread(&t).await;
    assert_eq!(failed["state"], "failed");
    assert!(failed["error"].as_str().unwrap().contains("Check what ran"));
    assert_eq!(of(&items, "ask").len(), 1);
    assert_eq!(styr.post(&path, json!({"request":request,"choice":"deny"})).await.0, 400);
    styr.server.abort();
    styr.threads.shut_down().await;
    let restarted = Styr::start(&dir).await;
    let history = restarted.items(&t).await;
    let asks = of(&history, "ask");
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0]["status"], "allowed");
    assert_eq!(asks[0]["answer"]["choice"], "allow");
    let after = restarted.thread(&t).await;
    assert_eq!(after["state"], "failed");
    assert_eq!(after["error"], failed["error"]);
}

async fn cancelled_answer(partial: bool) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin(if partial { "cancel partial" } else { "cancel queued" }).await;
    let request = block_input(&styr, &t, !partial).await;
    let first = answering(&styr, &t, &request);
    tokio::time::sleep(Duration::from_millis(200)).await;
    on_its_way(&styr, &t, &request).await;
    std::fs::write(dir.path().join("cancel"), "").unwrap();
    let items = styr.until(&t, "cancel processed", |t, i| t["state"] == "failed" || of(i, "ask").len() == 2).await;
    assert_eq!(of(&items, "ask")[0]["status"], "gone");
    assert_eq!(of(&items, "ask")[0]["answer"]["choice"], "allow");
    if partial {
        assert_eq!(of(&items, "ask").len(), 1, "a torn answer must retire the agent before reuse");
        assert_eq!(styr.thread(&t).await["state"], "failed");
        assert_eq!(within(10, "partial decision refused", first).await.unwrap().0, 400);
    } else {
        let second = open_ask(&items).unwrap();
        assert_ne!(Some(&second), request.as_ref());
        std::fs::write(dir.path().join("go"), "").unwrap();
        assert_eq!(within(10, "old decision refused", first).await.unwrap().0, 400);
        let deny = json!({"request":second,"choice":"deny"});
        assert_eq!(styr.post(&format!("/api/threads/{t}/answer"), deny).await.0, 200);
        styr.until(&t, "agent got the denial", |_, i| said(i).contains("second denied") || said(i).contains("second allowed")).await;
        assert_eq!(std::fs::read_to_string(dir.path().join("answered")).unwrap().trim(), "\"deny\"");
    }
    styr.server.abort();
    styr.threads.shut_down().await;
    let restarted = Styr::start(&dir).await;
    let history = restarted.items(&t).await;
    let asks = of(&history, "ask");
    assert_eq!(asks[0]["status"], "gone");
    assert_eq!(asks[0]["answer"]["choice"], "allow");
    if !partial {
        assert_eq!(asks[1]["status"], "denied");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_queued_answer_cannot_reach_a_reused_id() {
    cancelled_answer(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_partial_answer_ends_the_agent_before_id_reuse() {
    cancelled_answer(true).await;
}

/// Waits until the server has let go of the thread with an answer on its way.
async fn on_its_way(styr: &Styr, t: &str, request: &Option<String>) {
    let again = async {
        loop {
            let (status, body) = styr.post(&format!("/api/threads/{t}/answer"), json!({ "request": request, "choice": "deny" })).await;
            assert_eq!(status, 400, "a second answer must not count");
            if body["error"] == "Another answer is already on its way to the agent." {
                return;
            }
        }
    };
    within(10, "the first answer is on its way", again).await;
}

fn answering(styr: &Styr, t: &str, request: &Option<String>) -> tokio::task::JoinHandle<(u16, Value)> {
    let call = styr.http.post(format!("{}/api/threads/{t}/answer", styr.base)).bearer_auth(TOKEN);
    let call = call.json(&json!({ "request": request, "choice": "allow" }));
    tokio::spawn(async move {
        let r = call.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_the_agent_has_not_got_yet_is_not_told_as_given_and_holds_nobody_up() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (t, request) = asked_by_a_busy_agent(&styr).await;
    let first = answering(&styr, &t, &request);
    tokio::time::sleep(Duration::from_millis(50)).await;
    on_its_way(&styr, &t, &request).await;
    assert_eq!(open_ask(&styr.items(&t).await), request, "still open while it is on its way");
    let other = within(10, "another thread works meanwhile", async {
        let other = styr.begin("hej").await;
        styr.done(&other).await
    });
    assert_eq!(said(&other.await), "Du skrev: hej");
    assert!(!first.is_finished());
    std::fs::write(dir.path().join("go"), "").unwrap();
    let (status, body) = within(30, "the answer gets through", first).await.unwrap();
    assert_eq!(status, 200, "{body}");
    let items = styr.done(&t).await;
    assert_eq!(on_disk(&dir), ("allowed".into(), Some("allow".into())));
    assert!(said(&items).starts_with("Svar: allow -"));
}

/// Which is heard first, that the agent ended or that the answer never got through, is chance. Hence several at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_agent_that_dies_leaves_the_choice_that_was_on_its_way() {
    let one = async || {
        let dir = TempDir::new().unwrap();
        let styr = Styr::start(&dir).await;
        let (t, request) = asked_by_a_busy_agent(&styr).await;
        let first = answering(&styr, &t, &request);
        tokio::time::sleep(Duration::from_millis(50)).await;
        on_its_way(&styr, &t, &request).await;
        std::fs::write(dir.path().join("die"), "").unwrap();
        let (status, body) = within(30, "the answer is refused", first).await.unwrap();
        assert_eq!(status, 400);
        let items = styr.until(&t, "failed", |t, i| t["state"] == "failed" && of(i, "turn").len() == 1).await;
        let ask = of(&items, "ask")[0];
        let read = (ask["status"].as_str().unwrap().into(), ask["answer"]["choice"].as_str().map(String::from));
        let saved = on_disk(&dir);
        styr.threads.shut_down().await;
        drop(styr);
        let styr = Styr::start(&dir).await;
        assert!(!styr.threads.has_engine(&t).await);
        ([read, saved, on_disk(&dir)], body["error"].clone())
    };
    let all = futures::future::join_all((0..8).map(|_| one())).await;
    let kept = ("gone".to_string(), Some("allow".to_string()));
    for (_, error) in &all {
        let ended = "The agent ended. Styr could not confirm delivery of your answer.";
        let unknown = "Styr could not confirm delivery of your answer.";
        assert!(error == ended || error == unknown, "no Stop was requested: {error}");
    }
    let lost = all.iter().filter(|(run, _)| run.iter().any(|found| *found != kept)).count();
    assert_eq!(lost, 0, "of {}: {all:?}", all.len());
}

async fn stopped_with_an_answer_on_its_way(leaves: bool) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (t, request) = asked_by_a_busy_agent(&styr).await;
    let first = answering(&styr, &t, &request);
    tokio::time::sleep(Duration::from_millis(50)).await;
    on_its_way(&styr, &t, &request).await;
    if leaves {
        first.abort();
    }
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
    let items = styr.until(&t, "stopped", |t, i| t["state"] == "idle" && of(i, "turn").len() == 1).await;
    assert_eq!(of(&items, "ask")[0]["status"], "denied");
    assert!(styr.thread(&t).await["wants"].is_null());
    if !leaves {
        assert_eq!(within(30, "the answer is refused", first).await.unwrap().0, 400);
    }
    assert_eq!(on_disk(&dir), ("denied".into(), None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_an_answer_that_never_got_through() {
    stopped_with_an_answer_on_its_way(false).await;
}

/// The window that answered goes away before the agent has got it. The question still ends the right way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_an_answer_whose_window_went_away() {
    stopped_with_an_answer_on_its_way(true).await;
}

/// The agent reads again after the stop has been answered, long before it would be replaced. The yes was still in line behind
/// a message, so the agent never gets it, but the stop and the messages do get through.
async fn read_again_after_a_stop(read: bool) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (t, request) = asked_by_a_busy_agent(&styr).await;
    let session = styr.thread(&t).await["session"].clone();
    let first = answering(&styr, &t, &request);
    tokio::time::sleep(Duration::from_millis(50)).await;
    on_its_way(&styr, &t, &request).await;
    let since = std::time::Instant::now();
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({ "read": read })).await.0, 200);
    std::fs::write(dir.path().join("go"), "").unwrap();
    let turns = if read { 3 } else { 1 };
    let items = styr.until(&t, "stopped", |t, i| t["state"] == "idle" && of(i, "turn").len() == turns).await;
    assert!(since.elapsed() < Duration::from_secs(8), "the agent stopped by itself");
    assert_eq!(std::fs::read_to_string(dir.path().join("answered")).ok(), None, "the agent got an answer after the stop");
    let (status, body) = within(10, "the answer is refused", first).await.unwrap();
    assert_eq!((status, &body["error"]), (400, &json!("The agent was stopped before it got your answer.")));
    assert_eq!(on_disk(&dir), ("denied".into(), None));
    assert_eq!(of(&items, "tool")[0]["status"], "stopped");
    assert_eq!(of(&items, "turn")[0]["result"], if read { "interrupted" } else { "stopped" });
    assert!(!said(&items).contains("Svar:"), "{}", said(&items));
    assert_eq!(said(&items).contains("Du skrev: last one read"), read);
    assert_eq!(styr.thread(&t).await["unsent"], if read { 0 } else { 2 });

    // It is still the same agent, and its next question is answered as usual.
    styr.send(&t, "lov").await;
    let request = open_ask(&styr.until(&t, "asks again", |_, i| open_ask(i).is_some()).await);
    assert_eq!(styr.post(&format!("/api/threads/{t}/answer"), json!({ "request": request, "choice": "allow" })).await.0, 200);
    assert!(said(&styr.done(&t).await).contains("Svar: allow -"));
    assert_eq!(styr.thread(&t).await["session"], session);
    assert_eq!(std::fs::read_to_string(dir.path().join("answered")).unwrap(), "\"allow\"\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_in_line_when_the_turn_is_stopped_never_reaches_the_agent() {
    read_again_after_a_stop(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_in_line_is_dropped_when_the_agent_is_stopped_to_read_on() {
    read_again_after_a_stop(true).await;
}

/// Fail the turn without closing the agent or cancelling its question. Resume reading only after the server saw the result.
async fn fail_then_read(styr: &Styr, t: &str) {
    std::fs::write(styr.dir.join("fail-turn"), "").unwrap();
    styr.until(t, "failed turn", |_, items| of(items, "turn").first().is_some_and(|turn| turn["result"] == "failed")).await;
    std::fs::write(styr.dir.join("go"), "").unwrap();
}

#[tokio::test]
async fn failed_turn_takes_back_a_queued_approval() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (t, request) = asked_by_a_busy_agent(&styr).await;
    let first = answering(&styr, &t, &request);
    styr.until(&t, "choice saved", |_, _| on_disk(&dir).1.is_some()).await;
    on_its_way(&styr, &t, &request).await;
    fail_then_read(&styr, &t).await;
    let (status, body) = within(10, "answer refused", first).await.unwrap();
    assert_eq!((status, &body["error"]), (400, &json!("Styr could not confirm delivery of your answer.")));
    let items = styr
        .until(&t, "queue read and request refused", |t, i| {
            t["state"] == "idle"
                && of(i, "turn").len() == 3
                && std::fs::read_to_string(dir.path().join("answered")).is_ok_and(|s| s.ends_with('\n'))
        })
        .await;
    assert_eq!(said(&items).matches("Du skrev: last one read").count(), 1);
    assert_eq!(styr.thread(&t).await["unsent"], 0);
    assert_eq!(on_disk(&dir), ("gone".into(), Some("allow".into())));
    assert_eq!(std::fs::read_to_string(dir.path().join("answered")).unwrap(), "\"deny\"\n");
}

#[tokio::test]
async fn failed_turn_retires_an_agent_with_half_an_answer() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (t, first) = half_an_answer(&styr, &dir).await;
    fail_then_read(&styr, &t).await;
    assert_eq!(within(10, "answer refused", first).await.unwrap(), 400);
    assert!(!styr.threads.has_engine(&t).await);
    assert!(!dir.path().join("answered").exists());
    assert_eq!(on_disk(&dir), ("gone".into(), Some("allow".into())));
    let items = styr.items(&t).await;
    let queued = message_uuid(&items, "last one read", "failed");
    assert_eq!(styr.thread(&t).await["unsent"], 1);
    assert_eq!(styr.post(&format!("/api/threads/{t}/again"), json!({ "uuid": queued })).await.0, 200);
    assert_eq!(said(&styr.done(&t).await), "Du skrev: last one read");
    assert_eq!(styr.thread(&t).await["unsent"], 0);
}

async fn half_an_answer(styr: &Styr, dir: &TempDir) -> (String, tokio::task::JoinHandle<u16>) {
    let t = styr.begin("fråga busy").await;
    let request = open_ask(&styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await);
    styr.send(&t, "last one read").await;
    styr.until(&t, "read by the agent", |_, i| i.iter().any(|u| u["text"] == "last one read" && u["status"] == "queued")).await;
    let long = json!({ "request": request, "choice": "allow", "answers": { "Vilken färg ska knappen ha?": "x".repeat(2_000_000) } });
    let call = styr.http.post(format!("{}/api/threads/{t}/answer", styr.base)).bearer_auth(TOKEN).json(&long);
    let first = tokio::spawn(async move { call.send().await.unwrap().status().as_u16() });
    styr.until(&t, "choice saved", |_, _| on_disk(dir).1.is_some()).await;
    on_its_way(styr, &t, &request).await;
    (t, first)
}

/// The answer itself is too long for the pipe, so the agent has the beginning of it when the turn is stopped. Nothing can be
/// said after half a line, so the agent is ended at once and the next one gets the messages, if they were to be read.
async fn stopped_with_half_an_answer_written(read: bool) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (t, first) = half_an_answer(&styr, &dir).await;
    let since = std::time::Instant::now();
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({ "read": read })).await.0, 200);
    std::fs::write(dir.path().join("go"), "").unwrap();
    let turns = if read { 2 } else { 1 };
    let items = styr.until(&t, "stopped", |t, i| t["state"] == "idle" && of(i, "turn").len() == turns).await;
    assert!(since.elapsed() < Duration::from_secs(8), "nobody waits for an agent that cannot be told to stop");
    assert_eq!(within(10, "the answer is refused", first).await.unwrap(), 400);
    assert_eq!(std::fs::read_to_string(dir.path().join("answered")).ok(), None, "the agent got an answer after the stop");
    assert_eq!(on_disk(&dir), ("denied".into(), None));
    assert_eq!(of(&items, "turn")[0]["result"], if read { "interrupted" } else { "stopped" });
    assert_eq!(said(&items), if read { "Du skrev: last one read" } else { "" });
    assert_eq!(styr.thread(&t).await["unsent"], i32::from(!read));
    styr.send(&t, "hej").await;
    styr.until(&t, "works again", |t, i| t["state"] == "idle" && said(i).ends_with("Du skrev: hej")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn half_an_answer_is_never_finished_after_a_stop() {
    stopped_with_half_an_answer_written(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_go_to_the_next_agent_when_half_an_answer_was_written() {
    stopped_with_half_an_answer_written(true).await;
}

async fn background_question(styr: &Styr, prompt: &str) -> (String, Option<String>) {
    let t = styr.begin(prompt).await;
    let request = open_ask(&styr.until(&t, "asks", |t, i| t["state"] == "needs_you" && of(i, "turn").len() == 1).await);
    styr.send(&t, "last one read").await;
    styr.until(&t, "nothing runs", |t, i| t["state"] == "needs_you" && of(i, "turn").len() == 2).await;
    (t, request)
}

/// Queue Stop before settle, then let the agent read the entire answer before either can take the lock.
async fn stop_after_background_write(choice: &str, status: &str, reason: Option<String>) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (t, request) = background_question(&styr, "kvar busy large request").await;
    let body = json!({"request":request,"choice":choice,"message":reason});
    let call = styr.http.post(format!("{}/api/threads/{t}/answer", styr.base)).bearer_auth(TOKEN).json(&body);
    let first = tokio::spawn(async move { call.send().await.unwrap().status().as_u16() });
    within(10, "choice saved", async {
        while on_disk(&dir).1.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    on_its_way(&styr, &t, &request).await;

    let live = styr.threads.get(&t).unwrap();
    let held = live.lock().await;
    in_hand(&live, 3, "pending receipt").await;
    let call = styr.http.post(format!("{}/api/threads/{t}/stop", styr.base)).bearer_auth(TOKEN).json(&json!({}));
    let stop = tokio::spawn(async move { call.send().await.unwrap().status().as_u16() });
    in_hand(&live, 4, "stop before settle").await;
    let_agent_read_answer(&dir, choice).await;
    drop(held);
    assert_eq!(within(10, "stop", stop).await.unwrap(), 200);
    let response = within(10, "answer", first).await.unwrap();
    let check = |items: &[Value]| {
        let asks = of(items, "ask");
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0]["status"], status);
        assert_eq!(asks[0]["answer"]["choice"], choice);
        assert!(asks[0]["answer"]["message"] == body["message"]);
    };
    check(&styr.items(&t).await);
    assert_eq!(response, 200);
    assert!(styr.thread(&t).await["wants"].is_null());
    styr.server.abort();
    styr.threads.shut_down().await;
    let restarted = Styr::start(&dir).await;
    check(&restarted.items(&t).await);
    assert_eq!(restarted.post(&format!("/api/threads/{t}/answer"), body).await.0, 400);
}

#[tokio::test(flavor = "current_thread")]
async fn stop_between_turns_keeps_a_written_approval() {
    stop_after_background_write("allow", "allowed", None).await;
}

#[tokio::test(flavor = "current_thread")]
async fn stop_between_turns_keeps_a_written_denial_and_reason() {
    stop_after_background_write("deny", "denied", Some("Do not change this. ".repeat(100_000))).await;
}

/// Something in the background asked, no turn is running, and the answer itself is too long to get through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_between_turns_ends_an_answer_that_never_got_through() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (t, request) = background_question(&styr, "kvar busy").await;
    let long = json!({ "request": request, "choice": "deny", "message": "x".repeat(2_000_000) });
    let call = styr.http.post(format!("{}/api/threads/{t}/answer", styr.base)).bearer_auth(TOKEN).json(&long);
    let first = tokio::spawn(async move { call.send().await.unwrap().status().as_u16() });
    tokio::time::sleep(Duration::from_millis(200)).await;
    on_its_way(&styr, &t, &request).await;
    let stop = format!("/api/threads/{t}/stop");
    assert_eq!(within(5, "the stop is answered", styr.post(&stop, json!({}))).await.0, 200);
    let items = styr.items(&t).await;
    assert_eq!((&of(&items, "ask")[0]["status"], &styr.thread(&t).await["state"]), (&json!("denied"), &json!("idle")));
    assert_eq!(within(30, "the answer is refused", first).await.unwrap(), 400);
    styr.send(&t, "hej").await;
    let items = styr.until(&t, "works again", |t, i| t["state"] == "idle" && said(i).contains("Du skrev: hej")).await;
    assert_eq!(of(&items, "ask")[0]["status"], "denied");
}

/// Two background questions, no turn. The first answer blocks the pipe, so nothing of the second is sent when Stop ends the
/// engine. That window hears it was the Stop, and the Stop does not follow the thread into its next turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_between_turns_explains_an_unsent_answer_and_ends_with_it() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("kvar").await;
    for (turns, next) in [(1, "kvar busy"), (2, "last one read")] {
        styr.until(&t, "asks", |t, i| t["state"] == "needs_you" && of(i, "turn").len() == turns).await;
        styr.send(&t, next).await;
    }
    let items = styr.until(&t, "nothing runs", |t, i| t["state"] == "needs_you" && of(i, "turn").len() == 3).await;
    let asks = of(&items, "ask");
    assert_eq!(asks.len(), 2);
    let answers = [
        json!({ "request": asks[0]["request"], "choice": "deny", "message": "x".repeat(2_000_000) }),
        json!({ "request": asks[1]["request"], "choice": "allow" }),
    ];
    let mut waiting = vec![];
    for (n, answer) in answers.iter().enumerate() {
        let call = styr.http.post(format!("{}/api/threads/{t}/answer", styr.base)).bearer_auth(TOKEN).json(answer);
        waiting.push(tokio::spawn(async move {
            let r = call.send().await.unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }));
        // The choice is saved and handed to the writer under one lock, which Stop also needs.
        styr.until(&t, "choice saved", |_, i| of(i, "ask")[n]["answer"]["choice"] == answer["choice"]).await;
    }
    assert!(waiting.iter().all(|call| !call.is_finished()), "both answers are still on their way");

    assert_eq!(within(5, "the stop is answered", styr.post(&format!("/api/threads/{t}/stop"), json!({}))).await.0, 200);
    let (status, body) = within(10, "the unsent answer is refused", waiting.remove(1)).await.unwrap();
    assert_eq!((status, &body["error"]), (400, &json!("The agent was stopped before it got your answer.")));
    assert_eq!(within(10, "the answer in the way is refused", waiting.remove(0)).await.unwrap().0, 400);
    for ask in of(&styr.items(&t).await, "ask") {
        assert_eq!((&ask["status"], &ask["answer"]), (&json!("denied"), &Value::Null));
    }

    // Were it still stopping, the next turn would refuse the answer and end as stopped.
    styr.send(&t, "lov").await;
    let request = open_ask(&styr.until(&t, "asks again", |_, i| open_ask(i).is_some()).await);
    let (status, body) = styr.post(&format!("/api/threads/{t}/answer"), json!({ "request": request, "choice": "allow" })).await;
    assert_eq!(status, 200, "{body}");
    let items = styr.done(&t).await;
    assert_eq!(of(&items, "ask")[2]["status"], "allowed");
    assert_eq!(items.last().unwrap()["result"], "done");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_cannot_be_saved_is_not_sent_and_can_be_given_again() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("lov").await;
    let request = open_ask(&styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await);
    let db = rusqlite::Connection::open(dir.path().join("styr.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_answer BEFORE UPDATE ON items WHEN NEW.data ->> 'kind' = 'ask' BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    let path = format!("/api/threads/{t}/answer");
    for choice in ["allow", "allow_thread", "deny"] {
        let (status, body) = styr.post(&path, json!({ "request": request, "choice": choice })).await;
        assert_eq!(status, 400);
        assert!(body["error"].as_str().unwrap().starts_with("Styr could not save your answer"), "{body}");
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let items = styr.items(&t).await;
    assert_eq!(open_ask(&items), request, "it still waits for the user");
    assert_eq!((said(&items).as_str(), &of(&items, "tool")[0]["status"]), ("", &json!("running")), "the agent heard nothing");
    assert_eq!(styr.thread(&t).await["state"], "needs_you");

    db.execute_batch("DROP TRIGGER reject_answer").unwrap();
    assert_eq!(styr.post(&path, json!({ "request": request, "choice": "allow" })).await.0, 200);
    assert!(said(&styr.done(&t).await).starts_with("Svar: allow -"));
    assert_eq!(on_disk(&dir), ("allowed".into(), Some("allow".into())));
}

/// The agent has the answer, or was stopped, but that could not be written down. The windows still read what is true.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outcome_that_could_not_be_saved_is_read_right_and_saved_later() {
    for (what, body, status) in [("answer", json!({ "choice": "allow" }), "allowed"), ("stop", json!({}), "denied")] {
        let dir = TempDir::new().unwrap();
        let styr = Styr::start(&dir).await;
        let t = styr.begin("lov").await;
        let request = open_ask(&styr.until(&t, "asks", |_, i| open_ask(i).is_some()).await);
        let db = rusqlite::Connection::open(dir.path().join("styr.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_outcome BEFORE UPDATE ON items
             WHEN NEW.data ->> 'kind' = 'ask' AND NEW.data ->> 'status' <> 'open'
             BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
        let mut body = body;
        body["request"] = json!(request);
        assert_eq!(styr.post(&format!("/api/threads/{t}/{what}"), body).await.0, 200);
        let items = styr.done(&t).await;
        assert_eq!(of(&items, "ask")[0]["status"], status);
        assert_eq!(on_disk(&dir).0, "open", "a restart must not find a success that was never confirmed");
        db.execute_batch("DROP TRIGGER reject_outcome").unwrap();
        styr.send(&t, "hej").await;
        styr.until(&t, "the next turn", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
        assert_eq!(on_disk(&dir).0, status);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_and_an_error_are_told_and_the_thread_still_works() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("krasch").await;
    let items = styr.until(&t, "failed", |t, _| t["state"] == "failed").await;
    assert!(items.last().unwrap()["error"].as_str().unwrap().contains("Claude Code exited unexpectedly: exit code 3."));
    styr.send(&t, "ett fel").await;
    let items = styr.until(&t, "failed again", |t, i| t["state"] == "failed" && of(i, "turn").len() == 2).await;
    assert!(items.last().unwrap()["error"].as_str().unwrap().contains("529"));
    styr.send(&t, "hej").await;
    assert!(said(&styr.done(&t).await).contains("Du skrev: hej"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_everything_and_goes_on_with_the_same_talk() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("långsamt").await;
    styr.until(&t, "tool runs", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    let session = styr.thread(&t).await["session"].clone();
    styr.server.abort();
    styr.threads.shut_down().await;

    let styr = Styr::start(&dir).await;
    let thread = styr.thread(&t).await;
    assert_eq!((thread["state"].as_str(), thread["activity"].is_null()), (Some("failed"), true));
    let items = styr.items(&t).await;
    assert_eq!(of(&items, "tool")[0]["status"], "stopped");
    assert_eq!(items.last().unwrap()["kind"], "note");
    assert_eq!(items.last().unwrap()["text"], r#"Styr restarted while the agent was working. Type "continue" to resume."#);
    styr.send(&t, "fortsätt").await;
    let items = styr.done(&t).await;
    assert!(said(&items).contains("Du skrev: fortsätt"));
    assert_eq!(styr.thread(&t).await["session"], session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_after_withdrawal_reaches_the_engines_own_turn() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("hej").await;
    styr.done(&t).await;
    styr.send(&t, "egen tur").await;
    let items = styr
        .until(&t, "thinking with unread message", |t, i| t["activity"]["phase"] == "thinking" && i.iter().any(|i| i["status"] == "queued"))
        .await;
    let queued = message_uuid(&items, "egen tur", "queued");
    assert_eq!(styr.post(&format!("/api/threads/{t}/withdraw"), json!({"uuid":queued})).await.0, 200);
    styr.until(&t, "tool after cancellation", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
    let items = styr.until(&t, "interrupt receipt", |t, i| t["state"] == "idle" && of(i, "turn").len() == 2).await;
    assert_eq!(items.last().unwrap()["result"], "stopped");
    assert_eq!(said(&items).matches("interrupt received").count(), 1);
    assert_eq!(of(&items, "user").len(), 1);
    assert_eq!(styr.thread(&t).await["unsent"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archive_between_turns_keeps_the_queue_withdrawable() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("vänta mellan turer").await;
    styr.send(&t, "B").await;
    let items = styr
        .until(&t, "between turns", |t, i| {
            t["state"] == "idle" && of(i, "turn").len() == 1 && i.iter().any(|i| i["text"] == "B" && i["status"] == "queued")
        })
        .await;
    let b = message_uuid(&items, "B", "queued");
    let archive = || styr.http.patch(format!("{}/api/threads/{t}", styr.base)).bearer_auth(TOKEN).json(&json!({"archived": true}));
    let response = archive().send().await.unwrap();
    assert_eq!(response.status(), 400);
    assert_eq!(response.json::<Value>().await.unwrap()["error"], "A message is waiting. Take it back or wait until the agent has read it.");
    assert_eq!(styr.thread(&t).await["archived"], false);
    // Expire the idle timeout while B still needs this engine.
    styr.threads.stop_idle(-1).await;
    assert!(styr.threads.has_engine(&t).await);
    assert_eq!(styr.post(&format!("/api/threads/{t}/withdraw"), json!({"uuid": b})).await.0, 200);
    let remaining = styr.items(&t).await;
    assert!(!remaining.iter().any(|i| i["uuid"] == b));
    assert_eq!(of(&remaining, "turn").len(), 1);
    assert_eq!(archive().send().await.unwrap().status(), 200);
    assert_eq!(styr.thread(&t).await["archived"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archive_is_refused_while_working_and_undone_by_a_message() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("långsamt").await;
    styr.until(&t, "tool runs", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    let patch = |body: Value| {
        let call = styr.http.patch(format!("{}/api/threads/{t}", styr.base)).bearer_auth(TOKEN).json(&body);
        async move { call.send().await.unwrap().status().as_u16() }
    };
    assert_eq!(patch(json!({ "archived": true })).await, 400);
    styr.post(&format!("/api/threads/{t}/stop"), json!({})).await;
    styr.done(&t).await;
    assert_eq!(patch(json!({ "archived": true })).await, 200);
    assert_eq!(patch(json!({ "mode": "bypassPermissions" })).await, 400, "no mode without questions");
    assert_eq!(patch(json!({ "model": "--dangerously-skip-permissions" })).await, 400);
    styr.send(&t, "hej").await;
    styr.until(&t, "back", |t, _| t["archived"] == false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unused_engine_stops_and_comes_back() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("hej").await;
    styr.done(&t).await;
    assert!(styr.threads.has_engine(&t).await);
    styr.threads.stop_idle(-1).await;
    assert!(!styr.threads.has_engine(&t).await);
    styr.send(&t, "igen").await;
    styr.until(&t, "two turns", |_, i| of(i, "turn").len() == 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_the_agent_looked_at_can_be_shown() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("titta på en bild").await;
    let items = styr.done(&t).await;
    let id = of(&items, "tool")[0]["images"][0].as_i64().unwrap();
    let r = styr.http.get(format!("{}/api/images/{id}", styr.base)).bearer_auth(TOKEN).send().await.unwrap();
    assert_eq!(r.headers()["content-type"], "image/png");
    assert!(r.bytes().await.unwrap().starts_with(b"\x89PNG"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finds_files_by_name_first() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    for (name, args) in [("src/kassa.ts", ["init", "-q"]), ("kassa/lager.ts", ["add", "."])] {
        std::fs::create_dir_all(dir.path().join(name).parent().unwrap()).unwrap();
        std::fs::write(dir.path().join(name), "x").unwrap();
        assert!(std::process::Command::new("git").args(args).current_dir(dir.path()).status().unwrap().success());
    }
    let url = reqwest::Url::parse_with_params("http://x/api/files", [("cwd", dir.path().to_str().unwrap()), ("q", "Kassa")]).unwrap();
    let found = styr.get(&format!("/api/files?{}", url.query().unwrap())).await;
    assert_eq!(found, json!(["src/kassa.ts", "kassa/lager.ts"]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_started_ahead_is_used_once_and_never_seen_before() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let soon = json!({ "cwd": styr.dir });
    assert_eq!(styr.post("/api/prepare", soon.clone()).await.0, 200);
    assert_eq!(styr.post("/api/prepare", soon.clone()).await.0, 200);
    assert_eq!(styr.get("/api/state").await["threads"], json!([]));
    let t = styr.begin("hej").await;
    // It was up already, so it never had to say that it starts.
    assert_eq!(said(&styr.done(&t).await), "Du skrev: hej");
    let other = styr.begin("hej igen").await;
    styr.done(&other).await;
    assert_ne!(styr.thread(&t).await["session"], styr.thread(&other).await["session"]);
    styr.post("/api/prepare", soon).await;
    drop(styr);
    let styr = Styr::start(&dir).await;
    assert_eq!(styr.get("/api/state").await["threads"].as_array().unwrap().len(), 2, "nothing saved for one never used");
}

/// How the agent of a thread came up, from what a window is told: "waiting" when it was started ahead, else "starting".
async fn came_up(news: &mut tokio::sync::broadcast::Receiver<String>, thread: &str) -> String {
    let phase = async {
        loop {
            let m: Value = serde_json::from_str(&news.recv().await.unwrap()).unwrap();
            if m["thread"] == thread
                && let Some(phase) = m["data"]["activity"]["phase"].as_str()
            {
                return phase.to_string();
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), phase).await.expect("the agent never got it")
}

/// What the windows were told about threads since last time.
fn announced(news: &mut tokio::sync::broadcast::Receiver<String>) -> Vec<Value> {
    std::iter::from_fn(|| news.try_recv().ok()).map(|m| serde_json::from_str(&m).unwrap()).filter(|m: &Value| m["t"] != "engine").collect()
}

/// Windows keeps a folder in place until the agent that stood in it is gone.
async fn rename(from: &std::path::Path, to: &std::path::Path) {
    for _ in 0..200 {
        if std::fs::rename(from, to).is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the folder never moved");
}

async fn first_message_again_after_the_folder_moved(copy: bool) {
    let dir = TempDir::new().unwrap();
    let mut styr = Styr::start(&dir).await;
    let (project, other) = (styr.dir.join("project"), styr.dir.join("other"));
    if copy {
        std::fs::create_dir(&project).unwrap();
        let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--no-gpg-sign", "--quiet", "--allow-empty", "-m", "one"];
        for args in [&["init", "--quiet"][..], &commit] {
            assert!(std::process::Command::new("git").args(args).current_dir(&project).status().unwrap().success());
        }
    } else {
        std::fs::create_dir_all(project.join(".git/refs/heads/main")).unwrap();
    }
    std::fs::create_dir(&other).unwrap();
    let new = json!({ "cwd": project, "text": "hej", "uuid": id(), "copy": copy });
    let (status, made) = styr.post("/api/threads", new.clone()).await;
    assert_eq!(status, 200, "{made}");
    let t = made["id"].as_str().unwrap().to_string();
    styr.done(&t).await;
    if copy {
        // Looked up beside the thread after the turn. It would change the thread and hold the folder further down.
        styr.until(&t, "the branch", |t, _| t["branch"].is_string()).await;
    }
    styr.threads.stop_idle(-1).await;
    rename(&project, &styr.dir.join("moved")).await;

    for restarted in [false, true] {
        if restarted {
            styr.server.abort();
            styr = Styr::start(&dir).await;
        }
        assert_eq!(styr.post("/api/prepare", json!({ "cwd": other })).await.0, 200);
        let before = (styr.get("/api/state").await["threads"].clone(), styr.items(&t).await);
        let mut news = styr.threads.listen();
        let stranger = styr.http.post(format!("{}/api/threads", styr.base)).json(&new).send().await.unwrap();
        assert_eq!(stranger.status().as_u16(), 401, "a known message is no key");
        let again = styr.post("/api/threads", new.clone()).await;
        assert_eq!(again, (200, json!({ "id": t })), "restarted: {restarted}");
        assert_eq!((styr.get("/api/state").await["threads"].clone(), styr.items(&t).await), before);
        assert_eq!(announced(&mut news), Vec::<Value>::new());
        assert!(!styr.threads.has_engine(&t).await, "the agent was started again");

        // The one started ahead is still there for the next thread.
        let (_, next) = styr.post("/api/threads", json!({ "cwd": other, "text": "hej", "uuid": id() })).await;
        let next = next["id"].as_str().unwrap();
        assert_eq!(came_up(&mut news, next).await, "waiting", "the retry used up the agent started ahead");
        styr.done(next).await;

        // The same words as a new message are new work, and that folder is gone.
        let mut fresh = new.clone();
        fresh["uuid"] = id().into();
        let count = styr.threads.list().await.len();
        assert_eq!(styr.post("/api/threads", fresh).await.0, 400);
        assert_eq!(styr.threads.list().await.len(), count);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_message_again_finds_its_thread_after_the_folder_moved() {
    first_message_again_after_the_folder_moved(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_message_again_finds_its_copy_after_the_folder_moved() {
    first_message_again_after_the_folder_moved(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_message_again_leaves_the_agent_started_ahead_in_the_same_folder() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let new = json!({ "cwd": styr.dir, "text": "hej", "uuid": id() });
    let (_, made) = styr.post("/api/threads", new.clone()).await;
    let t = made["id"].as_str().unwrap();
    styr.done(t).await;
    assert_eq!(styr.post("/api/prepare", json!({ "cwd": styr.dir })).await.0, 200);
    let answers = futures::future::join_all((0..8).map(|_| styr.post("/api/threads", new.clone()))).await;
    assert!(answers.iter().all(|a| *a == (200, json!({ "id": t }))), "{answers:?}");
    let mut news = styr.threads.listen();
    let next = styr.begin("hej igen").await;
    assert_eq!(came_up(&mut news, &next).await, "waiting", "the retry used up the agent started ahead");
}

/// Whichever of them makes the thread gets the agent started ahead. The others never take it from the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_first_message_at_once_uses_the_agent_started_ahead() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    for round in 1..=20 {
        assert_eq!(styr.post("/api/prepare", json!({ "cwd": styr.dir })).await.0, 200);
        let mut news = styr.threads.listen();
        let new = json!({ "cwd": styr.dir, "text": "hej", "uuid": id() });
        let answers = futures::future::join_all((0..8).map(|_| styr.post("/api/threads", new.clone()))).await;
        let t = answers[0].1["id"].as_str().unwrap();
        assert!(answers.iter().all(|a| *a == (200, json!({ "id": t }))), "{answers:?}");
        assert_eq!(styr.threads.list().await.len(), round);
        assert_eq!(came_up(&mut news, t).await, "waiting", "round {round}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_message_again_finds_its_thread_while_the_server_closes() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let mut new = json!({ "cwd": styr.dir, "text": "hej", "uuid": id() });
    let (_, made) = styr.post("/api/threads", new.clone()).await;
    let t = made["id"].as_str().unwrap();
    styr.done(t).await;
    styr.threads.shut_down().await;
    let items = styr.items(t).await;
    assert_eq!(styr.post("/api/threads", new.clone()).await, (200, json!({ "id": t })));
    assert_eq!(styr.items(t).await, items);
    assert!(!styr.threads.has_engine(t).await, "an agent started after shutdown");
    new["uuid"] = id().into();
    let (status, refused) = styr.post("/api/threads", new).await;
    assert_eq!(status, 400);
    assert!(refused["error"].as_str().unwrap().contains("Styr is closing"), "{refused}");
    assert_eq!(styr.threads.list().await.len(), 1);
}

/// What a window has not read waits in the server's memory. A window that stops reading is let go of before that is too much, and
/// reads everything again when it comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_that_stops_reading_is_let_go_of() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let follow = async || {
        let (mut ws, _) = tokio_tungstenite::connect_async(styr.base.replace("http", "ws") + "/ws").await.unwrap();
        futures::SinkExt::send(&mut ws, Message::Text(TOKEN.into())).await.unwrap();
        assert!(ws.next().await.unwrap().unwrap().into_text().unwrap().contains("hello"));
        ws
    };
    let mut stuck = follow().await;
    for _ in 0..6 {
        let t = styr.begin("too much: open").await;
        styr.until(&t, "stopped", |t, _| t["state"] == "failed").await;
    }
    let mut read = 0;
    let rest = async {
        while let Some(Ok(Message::Text(text))) = stuck.next().await {
            read += text.len();
        }
    };
    tokio::time::timeout(Duration::from_secs(20), rest).await.expect("it is still connected");
    assert!(read < 90 * 1024 * 1024, "{read}");
    let mut back = follow().await;
    let t = styr.begin("hej").await;
    let heard = async { while !back.next().await.unwrap().unwrap().to_text().unwrap().contains(&t) {} };
    tokio::time::timeout(Duration::from_secs(20), heard).await.expect("nothing comes to the new connection");
}

/// The promise the window builds on: what it read plus the numbered messages after it is what the server has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reading_and_listening_add_up_to_the_same_thread() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("lång").await;
    let (mut ws, _) = tokio_tungstenite::connect_async(styr.base.replace("http", "ws") + "/ws").await.unwrap();
    futures::SinkExt::send(&mut ws, Message::Text(TOKEN.into())).await.unwrap();
    assert!(ws.next().await.unwrap().unwrap().into_text().unwrap().contains("hello"));
    styr.until(&t, "writes", |_, i| said(i).len() > 200).await;
    let start = styr.get(&format!("/api/threads/{t}")).await;
    let mut rev = start["rev"].as_u64().unwrap();
    let mut items = start["items"].as_array().unwrap().clone();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(15), ws.next()).await.expect("quiet").unwrap().unwrap();
        let m: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
        if m["thread"] != t.as_str() || m["rev"].as_u64().unwrap() <= rev {
            continue;
        }
        assert_eq!(m["rev"].as_u64().unwrap(), rev + 1, "no gaps");
        rev += 1;
        match m["t"].as_str().unwrap() {
            "item" => match items.iter_mut().find(|i| i["id"] == m["item"]["id"]) {
                Some(old) => *old = m["item"].clone(),
                None => items.push(m["item"].clone()),
            },
            "more" => {
                let item = items.iter_mut().find(|i| i["id"] == m["id"]).unwrap();
                item["text"] = format!("{}{}", item["text"].as_str().unwrap(), m["text"].as_str().unwrap()).into();
            }
            _ => {}
        }
        if items.last().unwrap()["kind"] == "turn" {
            break;
        }
    }
    assert_eq!(items, styr.items(&t).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_gets_in_without_the_token_or_from_another_page() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let url = format!("{}/api/state", styr.base);
    let status = |r: reqwest::RequestBuilder| async { r.send().await.unwrap().status().as_u16() };
    assert_eq!(status(styr.http.get(&url)).await, 401);
    assert_eq!(status(styr.http.get(&url).bearer_auth("fel")).await, 401);
    // The window's own address is no key.
    assert_eq!(status(styr.http.get(&url).header("origin", "http://tauri.localhost")).await, 401);
    assert_eq!(status(styr.http.get(&url).bearer_auth(TOKEN)).await, 200);
    assert_eq!(status(styr.http.get(&url).bearer_auth(TOKEN).header("origin", "http://tauri.localhost")).await, 200);
    assert_eq!(status(styr.http.get(&url).bearer_auth(TOKEN).header("origin", "https://evil.example")).await, 403);
    assert_eq!(status(styr.http.get(&url).bearer_auth(TOKEN).header("host", "evil.example")).await, 403);
    for path in ["/api/threads", "/api/threads/x/send", "/api/threads/x/answer", "/api/quit"] {
        assert_eq!(status(styr.http.post(format!("{}{path}", styr.base))).await, 401, "{path}");
    }
    let (mut ws, _) = tokio_tungstenite::connect_async(styr.base.replace("http", "ws") + "/ws").await.unwrap();
    futures::SinkExt::send(&mut ws, Message::Text("fel".into())).await.unwrap();
    assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))), "a wrong token hears nothing");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_agent_starts_in_a_folder_the_user_has_not_said_yes_to() {
    let (mine, theirs) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let styr = Styr::start(&mine).await;
    let there = json!({ "cwd": theirs.path(), "text": "hej", "uuid": id() });
    assert_eq!(styr.post("/api/prepare", there.clone()).await.0, 400);
    assert_eq!(styr.post("/api/threads", there.clone()).await.0, 400);
    assert_eq!(styr.get("/api/state").await["threads"], json!([]));
    assert_eq!(styr.post("/api/trust", there.clone()).await.0, 200);
    assert_eq!(styr.post("/api/threads", there).await.0, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_back_to_the_usual_mode_starts_an_engine_that_never_had_the_other() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("hej").await;
    styr.done(&t).await;
    let patch = |body: Value| styr.http.patch(format!("{}/api/threads/{t}", styr.base)).bearer_auth(TOKEN).json(&body).send();
    patch(json!({ "mode": "plan" })).await.unwrap();
    styr.until(&t, "plan", |t, _| t["mode_now"] == "plan").await;
    patch(json!({ "mode": null })).await.unwrap();
    assert!(!styr.threads.has_engine(&t).await);
    styr.send(&t, "igen").await;
    styr.until(&t, "usual", |t, i| of(i, "turn").len() == 2 && t["mode_now"] == "auto").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_counts_what_was_never_read() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("långsamt").await;
    styr.until(&t, "tool runs", |t, _| t["activity"]["tool"]["input"].is_object()).await;
    styr.send(&t, "sen").await;
    styr.until(&t, "waits", |_, i| i.iter().any(|i| i["status"] == "queued")).await;
    styr.threads.shut_down().await;
    drop(styr);
    let styr = Styr::start(&dir).await;
    assert_eq!(styr.thread(&t).await["unsent"], 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_in_a_copy_of_its_own_stays_in_the_same_copy() {
    follow_up_in_copy("idle").await;
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn follow_up_in_copy_after_resetting_mode() {
    follow_up_in_copy("renew").await;
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn follow_up_in_copy_after_stop_and_read_now() {
    follow_up_in_copy("stop").await;
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn follow_up_in_copy_waits_for_the_agent_with_a_deadline() {
    follow_up_in_copy("held").await;
}

async fn follow_up_in_copy(retire: &str) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let (_, made) = styr.post("/api/threads", json!({ "cwd": styr.dir, "text": "hej", "uuid": id(), "copy": true })).await;
    assert!(made["error"].is_string(), "a folder without git has no copies");
    for args in
        [&["init", "--quiet"][..], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--quiet", "--allow-empty", "-m", "one"]]
    {
        assert!(std::process::Command::new("git").args(args).current_dir(&styr.dir).status().unwrap().success());
    }
    let (_, made) = styr.post("/api/threads", json!({ "cwd": styr.dir, "text": "hej", "uuid": id(), "copy": true })).await;
    let t = made["id"].as_str().unwrap().to_string();
    styr.done(&t).await;
    let copy = styr.thread(&t).await["cwd"].as_str().unwrap().to_string();
    assert!(copy.contains("worktrees"), "{copy}");
    let folders = styr.get("/api/state").await["folders"].clone();
    let selected = PathBuf::from(folders[0].as_str().expect("project folder"));
    // On macOS the same temporary directory is visible under /var and /private/var.
    assert_eq!(
        selected.canonicalize().expect("selected folder"),
        styr.dir.canonicalize().expect("test project"),
        "new threads start from the project, not the copy"
    );
    #[cfg(windows)]
    {
        styr.send(&t, "copy worker").await;
        styr.done(&t).await;
        let worker = PathBuf::from(&copy).join("worker");
        styr.until(&t, "a worker in the completed copy", |_, _| worker.exists()).await;
    }
    if retire == "stop" {
        styr.send(&t, "döv").await;
        styr.until(&t, "busy", |_, i| i.iter().any(|u| u["text"] == "döv" && u["status"] == "read")).await;
        styr.send(&t, "igen").await;
        styr.until(&t, "queued", |_, i| i.iter().any(|u| u["text"] == "igen" && u["status"] == "queued")).await;
        assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({ "read": true })).await.0, 200);
    } else {
        let hold = PathBuf::from(&copy).join("hold-agent");
        if retire == "held" {
            std::fs::write(&hold, "").unwrap();
        }
        if retire == "renew" {
            styr.patch(&t, json!({ "mode": "plan" })).await;
            styr.patch(&t, json!({ "mode": null })).await;
        } else {
            styr.threads.stop_idle(-1).await;
        }
        assert!(!styr.threads.has_engine(&t).await);
        let start = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(6), styr.send(&t, "igen")).await.unwrap();
        if retire == "held" {
            assert!(start.elapsed() >= Duration::from_secs(3));
            assert_eq!(styr.thread(&t).await["state"], "failed");
            let items = styr.items(&t).await;
            let uuid = message_uuid(&items, "igen", "failed");
            assert!(!said(&items).contains("Du skrev: igen"));
            std::fs::remove_file(hold).unwrap();
            let ended = PathBuf::from(&copy).join("agent-ended");
            styr.until(&t, "agent ended", |_, _| ended.exists()).await;
            assert_eq!(message_uuid(&styr.items(&t).await, "igen", "failed"), uuid);
            assert_eq!(styr.post(&format!("/api/threads/{t}/again"), json!({ "uuid": uuid })).await.0, 200);
        }
    }
    let items =
        styr.until(&t, "follow-up", |t, i| t["state"] == "failed" || (t["state"] == "idle" && said(i).ends_with("Du skrev: igen"))).await;
    assert_eq!(styr.thread(&t).await["state"], "idle");
    message_uuid(&items, "igen", "read");
    assert_eq!(said(&items).matches("Du skrev: igen").count(), 1);
    assert_eq!(styr.thread(&t).await["cwd"], copy.as_str());
    #[cfg(windows)]
    {
        if retire == "stop" {
            return;
        }
        let cwd = PathBuf::from(copy);
        assert!(cwd.join("agent-ended").exists());
        assert!(!cwd.join("finished").exists());
        std::fs::write(cwd.join("go"), "").unwrap();
        styr.until(&t, "worker finished", |_, _| cwd.join("finished").exists()).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_does_not_outlive_the_agent_that_asked() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("kvar").await;
    let items = styr.until(&t, "done and asking", |t, i| t["state"] == "needs_you" && of(i, "turn").len() == 1).await;
    let request = of(&items, "ask")[0]["request"].clone();
    for archived in [true, false] {
        styr.patch(&t, json!({ "archived": archived })).await;
    }
    let items = styr.until(&t, "idle", |t, _| t["state"] == "idle" && t["wants"].is_null()).await;
    assert_eq!(of(&items, "ask")[0]["status"], "gone");
    let (code, _) = styr.post(&format!("/api/threads/{t}/answer"), json!({ "request": request, "choice": "allow" })).await;
    assert_ne!(code, 200, "a yes that nobody hears is not a yes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_is_not_told_as_the_users_own_stop() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("kvar krasch").await;
    let items = styr.until(&t, "failed", |t, _| t["state"] == "failed").await;
    assert_eq!(of(&items, "ask")[0]["status"], "gone");
}

/// Stopped at its question, FIRST never had a result. The next one under its ID may be its own, whatever runs then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_owed_from_a_stopped_turn_is_not_given_to_the_next_command() {
    for results in ["-from FIRST;!from SECOND", "!from FIRST;-from SECOND"] {
        let dir = TempDir::new().unwrap();
        let styr = Styr::start(&dir).await;
        let t = styr.begin("shared tool: +FIRST;?FIRST").await;
        styr.until(&t, "the question", |t, _| t["state"] == "needs_you").await;
        assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
        styr.done(&t).await;
        // Once both results are in, the ID is good for a command of its own again.
        styr.send(&t, &format!("shared tool: +SECOND;{results};+THIRD;-third")).await;
        let items = styr.until(&t, "second turn", |_, i| of(i, "turn").len() == 2).await;
        let check = |items: &[Value]| {
            let rows = tool_rows(items);
            assert_eq!(of(items, "tool")[1]["outcome_unknown"], true, "{rows:?}");
            assert!(rows[1].1 == "stopped" && !rows[1].2.contains("from "), "{rows:?}");
            assert_eq!((rows[0], rows[2]), (("FIRST", "stopped", ""), ("THIRD", "ok", "third")));
        };
        check(&items);
        styr.server.abort();
        styr.threads.shut_down().await;
        check(&Styr::start(&dir).await.items(&t).await);
    }
}

/// What may be a replay of FIRST's result settles nothing, so SECOND's own can still come when THIRD runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replayed_result_does_not_settle_what_the_id_owes() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("shared tool: +FIRST;-passed;+SECOND;-passed;?SECOND").await;
    styr.until(&t, "the question", |t, _| t["state"] == "needs_you").await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
    styr.done(&t).await;
    styr.send(&t, "shared tool: +THIRD;-from SECOND").await;
    let items = styr.until(&t, "second turn", |_, i| of(i, "turn").len() == 2).await;
    let rows = tool_rows(&items);
    assert_eq!(rows[0], ("FIRST", "ok", "passed"));
    let unknown: Vec<_> = of(&items, "tool").iter().map(|r| r["outcome_unknown"] == true).collect();
    assert_eq!(unknown, [false, true, true], "{rows:?}");
    assert!(!rows[2].2.contains("from SECOND"), "{rows:?}");
}

/// FIRST finished before A and B started together under its ID. A replay of FIRST cannot count as B's result.
/// When only A has a fresh result, the next one may still belong to B even though C is now running.
async fn check_overlap_receipts(results: &str, last: &str, ambiguous: bool) {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin(&format!("shared tool: +FIRST;-old;+A;+B;{results};+C;{last}")).await;
    let items = styr.done(&t).await;
    styr.server.abort();
    styr.threads.shut_down().await;
    let restored = Styr::start(&dir).await.items(&t).await;
    assert_eq!(of(&items, "tool"), of(&restored, "tool"), "restart changed the command history");

    let rows = tool_rows(&items);
    assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), ["FIRST", "A", "B", "C"]);
    assert_eq!(rows[0], ("FIRST", "ok", "old"));
    let unknown: Vec<_> = of(&items, "tool").iter().map(|r| r["outcome_unknown"] == true).collect();
    assert_eq!(unknown, [false, true, true, ambiguous], "{rows:?}");
    if ambiguous {
        assert_eq!(rows[3].1, "stopped");
        assert!(!rows[3].2.contains("from B"), "{rows:?}");
    } else {
        assert_eq!(rows[3], ("C", "ok", "own"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlap_receipts_allow_reuse_after_two_fresh_results() {
    check_overlap_receipts("-from A;-from B", "-own", false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlap_receipts_replay_first_cannot_pass_success_to_c() {
    check_overlap_receipts("-old;-from A", "-from B", true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlap_receipts_replay_last_cannot_pass_success_to_c() {
    check_overlap_receipts("-from A;-old", "-from B", true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlap_receipts_replay_first_cannot_pass_failure_to_c() {
    check_overlap_receipts("-old;-from A", "!from B", true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlap_receipts_replay_last_cannot_pass_failure_to_c() {
    check_overlap_receipts("-from A;-old", "!from B", true).await;
}

/// The turn is stopped after the replay. A and B still owe a result each, and C runs before they come. When all three are in, the ID is
/// good again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlap_receipts_survive_a_stop_and_recover_when_all_are_in() {
    let dir = TempDir::new().unwrap();
    let styr = Styr::start(&dir).await;
    let t = styr.begin("shared tool: +FIRST;-old;+A;+B;-old;?B").await;
    styr.until(&t, "the question", |t, _| t["state"] == "needs_you").await;
    assert_eq!(styr.post(&format!("/api/threads/{t}/stop"), json!({})).await.0, 200);
    styr.done(&t).await;
    styr.send(&t, "shared tool: +C;-from A;!from B;-from C;+D;-own").await;
    let items = styr.until(&t, "second turn", |_, i| of(i, "turn").len() == 2).await;
    let rows = tool_rows(&items);
    let unknown: Vec<_> = of(&items, "tool").iter().map(|r| r["outcome_unknown"] == true).collect();
    assert_eq!(unknown, [false, true, true, true, false], "{rows:?}");
    assert!(rows[1..4].iter().all(|r| r.1 == "stopped" && !r.2.contains("from ")), "{rows:?}");
    assert_eq!((rows[0], rows[4]), (("FIRST", "ok", "old"), ("D", "ok", "own")));
}

/// A's result comes twice while B still runs. The second cannot be B's receipt, since it looks just like a replay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlap_receipts_replay_within_the_overlap_cannot_pass_a_result_to_c() {
    for last in ["-from B", "!from B"] {
        check_overlap_receipts("-from A;-from A", last, true).await;
    }
}
