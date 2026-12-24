//! The only way in. Every call shows the token, comes from this computer and, from a browser, from Styr's own window.
use crate::dictation::{self, Dictation};
use crate::model::{Image, Item};
use crate::threads::{self, Threads};
use anyhow::{Context, Result};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tower_http::cors::CorsLayer;

/// The window's address: Tauri's on Windows, and on macOS and Linux.
const WINDOWS: [&str; 3] = ["http://tauri.localhost", "https://tauri.localhost", "tauri://localhost"];
const MAX_IMAGE: usize = 5 * 1024 * 1024;

#[derive(Clone)]
pub struct App {
    pub threads: Arc<Threads>,
    pub dictation: Arc<Dictation>,
    pub token: Arc<str>,
    /// The key is not the first one. What the window saved under an earlier key can be this server's too.
    pub new_key: bool,
    pub port: u16,
    /// One more address the window may have, while Styr itself is being developed (`STYR_DEV_ORIGIN`).
    pub dev: Option<Arc<str>>,
    pub quit: Arc<tokio::sync::Notify>,
}

pub fn router(app: App) -> Router {
    let mut origins: Vec<HeaderValue> = WINDOWS.iter().map(|o| HeaderValue::from_static(o)).collect();
    origins.extend(app.dev.as_deref().and_then(|d| d.parse().ok()));
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([Method::GET, Method::POST, Method::PATCH])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
    let closed = Router::new()
        .route("/api/state", get(state))
        .route("/api/threads", post(create))
        .route("/api/conversations", get(earlier).post(carry_on))
        .route("/api/threads/{id}/terminal", post(terminal))
        .route("/api/prepare", post(prepare))
        .route("/api/trust", get(trusts).post(trust))
        .route("/api/threads/{id}", get(read).patch(change))
        .route("/api/threads/{id}/send", post(send))
        .route("/api/threads/{id}/stop", post(stop))
        .route("/api/threads/{id}/limit", post(limit))
        .route("/api/threads/{id}/warm", post(warm))
        .route("/api/threads/{id}/answer", post(answer))
        .route("/api/threads/{id}/v1/answer", post(answer))
        .route("/api/threads/{id}/withdraw", get(withdrawal_receipt).post(withdraw))
        .route("/api/threads/{id}/again", post(again))
        .route("/api/threads/{id}/undo", get(undo_points))
        .route("/api/threads/{id}/undo/{point}", get(undo_look).post(undo))
        .route("/api/search", get(search))
        .route("/api/files", get(files))
        .route("/api/images/{id}", get(image))
        .route("/api/dictation", get(dictation))
        .route("/api/dictation/install", post(install_dictation))
        .route("/api/dictation/remove", post(remove_dictation))
        .route("/api/dictation/words", post(words).layer(DefaultBodyLimit::max(dictation::MOST)))
        .route("/api/quit", post(quit))
        .merge(crate::changes::routes(app.threads.clone()))
        .merge(crate::look::routes())
        .layer(DefaultBodyLimit::max(40 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(app.clone(), token_shown));
    Router::new()
        .route("/health", get(|| async { Json(json!({ "styr": env!("CARGO_PKG_VERSION") })) }))
        // Shows its token in the first message instead: a browser cannot send a header with a socket.
        .route("/ws", get(socket))
        .merge(closed)
        .layer(cors)
        .layer(middleware::from_fn_with_state(app.clone(), from_here))
        .with_state(app)
}

/// Turns away other web pages, also those that point a name of their own at this computer.
async fn from_here(State(app): State<App>, req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let ours = [format!("127.0.0.1:{}", app.port), format!("localhost:{}", app.port)].iter().any(|h| h == host);
    if !ours || !origin_ok(&app, req.headers()) {
        return (StatusCode::FORBIDDEN, "not from here").into_response();
    }
    next.run(req).await
}

fn origin_ok(app: &App, headers: &HeaderMap) -> bool {
    match headers.get(header::ORIGIN) {
        None => true,
        Some(o) => o.to_str().is_ok_and(|o| WINDOWS.contains(&o) || app.dev.as_deref() == Some(o)),
    }
}

async fn token_shown(State(app): State<App>, req: Request, next: Next) -> Response {
    let given = req.headers().get(header::AUTHORIZATION).and_then(|h| h.to_str().ok()).and_then(|h| h.strip_prefix("Bearer "));
    if !given.is_some_and(|g| same(g, &app.token)) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "The access key is missing or incorrect." }))).into_response();
    }
    next.run(req).await
}

/// Compares without telling by its speed how much was right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

struct Failed(anyhow::Error);
impl<E: Into<anyhow::Error>> From<E> for Failed {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}
impl IntoResponse for Failed {
    fn into_response(self) -> Response {
        let mut said = json!({ "error": format!("{:#}", self.0) });
        if self.0.is::<threads::Unchecked>() {
            // The window can offer to send with `closed`.
            said["unchecked"] = json!("terminal");
        }
        (StatusCode::BAD_REQUEST, Json(said)).into_response()
    }
}
type Answer = Result<Json<Value>, Failed>;

async fn state(State(app): State<App>) -> Json<Value> {
    let t = &app.threads;
    let threads = t.list().await;
    let folders = folders(&threads.iter().map(|t| project(&t.cwd)).collect::<Vec<_>>());
    let engine = t.engine.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let limit = t.limit.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Json(json!({
        "threads": threads,
        "decision_ids": 1,
        "changes": 1,
        "undo": 1,
        // Can move conversations to and from a terminal.
        "terminal": 1,
        "new_key": app.new_key,
        "folders": folders,
        "engine": engine,
        "limit": limit,
        "claude": crate::claude::find().is_some(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

/// The project a folder belongs to: a working copy that Claude Code made lies inside its project.
fn project(cwd: &str) -> String {
    if cwd.starts_with("ssh://") {
        return cwd.into();
    }
    let slashes = cwd.replace('\\', "/");
    slashes.find("/.claude/worktrees/").map_or(cwd, |at| &cwd[..at]).into()
}

/// Folders to pick from: those with threads first, then those Claude Code has been used in.
fn folders(used: &[String]) -> Vec<String> {
    let known = std::env::home_dir()
        .and_then(|h| std::fs::read(h.join(".claude.json")).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| Some(v["projects"].as_object()?.keys().rev().cloned().collect::<Vec<_>>()))
        .unwrap_or_default();
    recent_folders(used, &known)
}

fn recent_folders(used: &[String], known: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| "/System".into()).to_lowercase();
    let own = |p: &String| std::path::Path::new(p).parent().is_some() && !p.to_lowercase().starts_with(&system);
    used.iter()
        .chain(known)
        .filter_map(|p| {
            if crate::ssh::parse(p).ok()?.is_some() {
                return seen.insert(p.clone()).then(|| p.clone());
            }
            let path = if cfg!(windows) { p.replace('/', "\\") } else { p.clone() };
            // Claude's own app makes a throwaway folder for a talk without one.
            (own(&path)
                && !path.contains("worktrees")
                && !path.contains("\\scratch-20")
                && !path.contains("/scratch-20")
                && seen.insert(path.to_lowercase())
                && std::path::Path::new(&path).is_dir())
            .then_some(path)
        })
        .take(40)
        .collect()
}

#[test]
fn remote_folders_preserve_case_and_slashes() {
    let remote = "ssh://box/tmp/Repo/.claude/worktrees/test";
    assert_eq!(project(remote), remote);
    let paths = ["ssh://box/tmp/Repo", "ssh://box/tmp/repo", "ssh://box/tmp/Repo"].map(String::from);
    assert_eq!(recent_folders(&paths, &[]), paths[..2]);
}

#[derive(Deserialize)]
struct Sent {
    uuid: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    images: Vec<SentImage>,
    /// The user says that no terminal has the conversation, after Styr could not find out.
    #[serde(default)]
    closed: bool,
}
#[derive(Deserialize)]
struct SentImage {
    media: String,
    data: String,
}

fn images(sent: Vec<SentImage>) -> Result<Vec<Image>> {
    sent.into_iter()
        .map(|i| {
            anyhow::ensure!(threads::PICTURES.contains(&i.media.as_str()), "Styr cannot send this image type.");
            let bytes = base64::engine::general_purpose::STANDARD.decode(i.data).context("Styr cannot read this image.")?;
            anyhow::ensure!(bytes.len() <= MAX_IMAGE, "This image is too large. The limit is 5 MB.");
            Ok(Image { media: i.media, bytes })
        })
        .collect()
}

#[derive(Deserialize)]
struct New {
    cwd: String,
    model: Option<String>,
    mode: Option<String>,
    /// In a working copy of its own.
    #[serde(default)]
    copy: bool,
    #[serde(flatten)]
    first: Sent,
}

/// Goes on when the window that asked has left. A message is saved before its agent starts, and must not be stranded there.
async fn to_the_end<T: Send + 'static>(work: impl Future<Output = anyhow::Result<T>> + Send + 'static) -> anyhow::Result<T> {
    tokio::spawn(work).await?
}

/// Runs slow reading where it holds up nothing else. The work can ask if anyone still waits for it. Nobody does once the
/// window has hung up or the server is closing, because this is then dropped.
pub(crate) async fn while_wanted<T: Send + 'static>(work: impl FnOnce(&dyn Fn() -> bool) -> Result<T> + Send + 'static) -> Result<T> {
    struct Leaving(Arc<AtomicBool>);
    impl Drop for Leaving {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let left = Arc::new(AtomicBool::new(false));
    let _leaving = Leaving(left.clone());
    tokio::task::spawn_blocking(move || work(&|| !left.load(Ordering::Relaxed))).await?
}

async fn create(State(app): State<App>, Json(new): Json<New>) -> Answer {
    let first = new.first;
    let pictures = images(first.images)?;
    let threads = app.threads.clone();
    let uuid = first.uuid.clone();
    let begin = async move { threads.begin(&new.cwd, new.model, new.mode, new.copy, &first.uuid, &first.text, pictures).await };
    let id = to_the_end(begin).await?;
    receipt(&app, &id, &uuid, json!({ "id": id }))
}

/// On its own address, so an older server refuses it instead of starting without the conversation.
#[derive(Deserialize)]
struct CarryOn {
    conversation: String,
    #[serde(flatten)]
    new: New,
}

async fn carry_on(State(app): State<App>, Json(CarryOn { conversation, new }): Json<CarryOn>) -> Answer {
    let first = new.first;
    let pictures = images(first.images)?;
    let threads = app.threads.clone();
    let uuid = first.uuid.clone();
    let begin = async move {
        threads.begin_from(&new.cwd, new.model, new.mode, new.copy, &first.uuid, &first.text, pictures, Some(conversation)).await
    };
    let id = to_the_end(begin).await?;
    receipt(&app, &id, &uuid, json!({ "id": id }))
}

/// Conversations had in a folder outside Styr. Nothing of them is kept.
async fn earlier(State(app): State<App>, Query(f): Query<Folder>) -> Answer {
    Ok(Json(app.threads.earlier(&f.cwd).await?))
}

async fn terminal(State(app): State<App>, Path(id): Path<String>) -> Answer {
    Ok(Json(json!({ "commands": to_the_end(async move { app.threads.hand_over(&id).await }).await? })))
}

#[derive(Deserialize)]
struct Soon {
    cwd: String,
    model: Option<String>,
    mode: Option<String>,
}

async fn prepare(State(app): State<App>, Json(s): Json<Soon>) -> Answer {
    app.threads.prepare(&s.cwd, s.model, s.mode).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Folder {
    cwd: String,
}

/// Whether agents may start in a folder without asking the user first, and whether git can make copies of it.
async fn trusts(State(app): State<App>, Query(f): Query<Folder>) -> Answer {
    Ok(Json(json!({ "trusted": app.threads.trusts(&f.cwd)?, "git": crate::threads::can_copy(&f.cwd) })))
}

async fn trust(State(app): State<App>, Json(f): Json<Folder>) -> Answer {
    app.threads.trust(&f.cwd)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Find {
    cwd: String,
    q: String,
}

/// Files in a folder that git knows or would add, best match first, for `@` in the message box.
async fn files(State(app): State<App>, Query(f): Query<Find>) -> Json<Value> {
    if !app.threads.trusts(&f.cwd).unwrap_or(false) {
        return Json(json!([]));
    }
    // A folder can name a program of its own for git to run here (`core.fsmonitor`). Not for a list of files.
    let args = ["-c", "core.fsmonitor=false", "-c", "core.quotepath=off", "ls-files", "-co", "--exclude-standard"];
    let listed = threads::run(&f.cwd, "git", &args).await.unwrap_or_default();
    let q = f.q.to_lowercase().replace('\\', "/");
    let mut found: Vec<(usize, usize, &str)> = listed
        .lines()
        .filter_map(|path| {
            let low = path.to_lowercase();
            let name = low.rsplit('/').next().unwrap_or(&low);
            let rank = if name.starts_with(&q) {
                0
            } else if name.contains(&q) {
                1
            } else if low.contains(&q) {
                2
            } else {
                return None;
            };
            Some((rank, path.len(), path))
        })
        .collect();
    found.sort_unstable();
    Json(found.into_iter().take(30).map(|(_, _, path)| path).collect())
}

async fn dictation(State(app): State<App>) -> Json<Value> {
    Json(app.dictation.state().await)
}

/// Only from a button that says what is downloaded, how much and from where.
async fn install_dictation(State(app): State<App>) -> Answer {
    app.dictation.install()?;
    Ok(Json(json!({})))
}

async fn remove_dictation(State(app): State<App>) -> Answer {
    app.dictation.remove().await?;
    Ok(Json(json!({})))
}

/// Sound in and words out. Neither is kept or logged.
async fn words(State(app): State<App>, sound: axum::body::Bytes) -> Answer {
    Ok(Json(json!({ "words": app.dictation.hear(sound).await? })))
}

async fn read(State(app): State<App>, Path(id): Path<String>) -> Answer {
    let (rev, items): (u64, Vec<Item>) = app.threads.read(&id).await?;
    Ok(Json(json!({ "rev": rev, "items": items })))
}

async fn send(State(app): State<App>, Path(id): Path<String>, Json(m): Json<Sent>) -> Answer {
    let pictures = images(m.images)?;
    let threads = app.threads.clone();
    let thread = id.clone();
    let uuid = m.uuid.clone();
    to_the_end(async move { threads.send_when(&thread, &m.uuid, &m.text, pictures, m.closed).await }).await?;
    receipt(&app, &id, &uuid, json!({}))
}

#[derive(Deserialize)]
struct Stop {
    /// Go on at once with the messages that wait, instead of giving them back.
    #[serde(default)]
    read: Option<ReadNow>,
    /// Every decision that waited in the window, by item ID. If others wait now, nothing happens. Without it, as in older
    /// windows and for a plain stop, whatever waits is denied.
    #[serde(default)]
    decisions: Option<HashSet<i64>>,
}

// compat-until: 2027-01-23. Earlier windows chose one UUID, newer ones choose all or none.
#[derive(Deserialize)]
#[serde(untagged)]
enum ReadNow {
    All(bool),
    One(String),
}

async fn stop(State(app): State<App>, Path(id): Path<String>, Json(s): Json<Stop>) -> Answer {
    let (all, one) = match s.read {
        Some(ReadNow::All(all)) => (all, None),
        Some(ReadNow::One(ref uuid)) => (false, Some(uuid.as_str())),
        None => (false, None),
    };
    app.threads.stop(&id, all, one, s.decisions).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Which {
    uuid: String,
}

async fn withdrawal_receipt(State(app): State<App>, Path(id): Path<String>, Query(w): Query<Which>) -> Answer {
    receipt(&app, &id, &w.uuid, json!({ "withdrawn": false }))
}

fn receipt(app: &App, id: &str, uuid: &str, mut body: Value) -> Answer {
    let (withdrawn, replacement) = app.threads.store.resolution(id, uuid)?;
    if withdrawn {
        body["withdrawn"] = json!(true);
    }
    if let Some(latest) = replacement {
        body["replacement"] = json!(latest);
    }
    Ok(Json(body))
}

async fn withdraw(State(app): State<App>, Path(id): Path<String>, Json(w): Json<Which>) -> Answer {
    app.threads.withdraw(&id, &w.uuid).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Retry {
    uuid: String,
    #[serde(default)]
    confirm_uncertain: bool,
    /// As in `Sent`.
    #[serde(default)]
    closed: bool,
}

async fn again(State(app): State<App>, Path(id): Path<String>, Json(w): Json<Retry>) -> Answer {
    to_the_end(async move { app.threads.retry_when(&id, &w.uuid, w.confirm_uncertain, w.closed).await }).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Words {
    q: String,
}

/// Threads where something was said with these words in it, and the line they are on.
async fn search(State(app): State<App>, Query(w): Query<Words>) -> Answer {
    let q = w.q.trim().to_lowercase();
    if q.chars().count() < 2 {
        return Ok(Json(json!({})));
    }
    let (threads, words) = (app.threads.clone(), q.clone());
    let found = while_wanted(move |wanted| threads.store.search_while(&words, wanted)).await?;
    let found = found.into_iter().map(|(thread, text)| {
        let line = text.lines().find(|l| l.to_lowercase().contains(&q)).unwrap_or(&text).trim();
        let line = line.trim_start_matches('#').strip_prefix(' ').unwrap_or(line).trim_start_matches("- ");
        let before = line.to_lowercase().find(&q).map_or(0, |at| line.to_lowercase()[..at].chars().count());
        let cut: String = line.chars().skip(before.saturating_sub(16)).take(120).collect();
        (thread, if before > 16 { format!("…{cut}") } else { cut }.into())
    });
    Ok(Json(Value::Object(found.collect())))
}

async fn undo_points(State(app): State<App>, Path(id): Path<String>) -> Answer {
    Ok(Json(app.threads.undo_points(&id).await?))
}

async fn undo_look(State(app): State<App>, Path((id, point)): Path<(String, String)>) -> Answer {
    Ok(Json(app.threads.undo_look(&id, &point).await?))
}

#[derive(Deserialize)]
struct Yes {
    /// From the look the user said yes to.
    seen: String,
}

async fn undo(State(app): State<App>, Path((id, point)): Path<(String, String)>, Json(yes): Json<Yes>) -> Answer {
    let changes = to_the_end(async move { app.threads.undo(&id, &point, &yes.seen).await }).await?;
    Ok(Json(json!({ "changes": changes })))
}

#[derive(Deserialize)]
struct Wait {
    wait: bool,
    /// The time the user saw that the limit opens.
    at: Option<i64>,
}

async fn limit(State(app): State<App>, Path(id): Path<String>, Json(w): Json<Wait>) -> Answer {
    app.threads.wait_for_limit(&id, w.wait, w.at).await?;
    Ok(Json(json!({})))
}

async fn warm(State(app): State<App>, Path(id): Path<String>) -> Answer {
    app.threads.warm(&id).await?;
    Ok(Json(json!({})))
}

async fn change(State(app): State<App>, Path(id): Path<String>, Json(p): Json<Value>) -> Answer {
    app.threads.patch(&id, &p).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Reply {
    request: String,
    choice: String,
    message: Option<String>,
    answers: Option<Value>,
}

async fn answer(State(app): State<App>, Path(id): Path<String>, Json(r): Json<Reply>) -> Answer {
    app.threads.answer(&id, &r.request, &r.choice, r.message, r.answers).await?;
    Ok(Json(json!({})))
}

async fn image(State(app): State<App>, Path(id): Path<i64>) -> Result<Response, Failed> {
    Ok(match app.threads.store.image(id)? {
        Some((media, bytes)) => ([(header::CONTENT_TYPE, media)], bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

async fn quit(State(app): State<App>) -> Json<Value> {
    app.quit.notify_one();
    Json(json!({}))
}

async fn socket(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.max_message_size(4096).on_upgrade(move |ws| follow(app, ws))
}

async fn follow(app: App, mut ws: WebSocket) {
    let first = tokio::time::timeout(Duration::from_secs(5), ws.recv()).await;
    let Ok(Some(Ok(Message::Text(token)))) = first else { return };
    if !same(&token, &app.token) {
        return;
    }
    let mut news = app.threads.listen();
    let mut behind = app.threads.behind.subscribe();
    if ws.send(Message::Text(r#"{"t":"hello"}"#.into())).await.is_err() {
        return;
    }
    let mut beat = tokio::time::interval(Duration::from_secs(20));
    loop {
        tokio::select! {
            said = news.recv() => match said {
                // Also while it waits for a window that has stopped reading.
                Ok(text) => tokio::select! {
                    sent = ws.send(Message::Text(text.into())) => if sent.is_err() { return },
                    _ = behind.changed() => return,
                },
                // It fell too far behind. Closing makes the window connect again and read everything afresh.
                Err(_) => return,
            },
            got = ws.recv() => match got {
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                _ => {}
            },
            _ = beat.tick() => if ws.send(Message::Text(r#"{"t":"beat"}"#.into())).await.is_err() { return },
        }
    }
}

#[test]
fn previous_windows_can_still_select_one_waiting_message() {
    for body in [json!({}), json!({"read":null}), json!({"read":"a-message-id"}), json!({"read":true}), json!({"read":false})] {
        assert!(serde_json::from_value::<Stop>(body.clone()).is_ok(), "{body}");
    }
}

/// Work that only ends when nobody waits for it, as a request to a server on a port of its own.
#[cfg(test)]
async fn endless() -> Result<(u16, std::sync::mpsc::Receiver<&'static str>)> {
    let (tell, told) = std::sync::mpsc::channel();
    let work = move || {
        let tell = tell.clone();
        async move {
            let ended = while_wanted(move |wanted| {
                tell.send("began")?;
                while wanted() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(tell.send("stopped")?)
            });
            ended.await.map_err(Failed)
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move { axum::serve(listener, Router::new().route("/", get(work))).await });
    Ok((port, told))
}

#[cfg(test)]
fn ask(port: u16) -> Result<std::net::TcpStream> {
    let mut window = std::net::TcpStream::connect(("127.0.0.1", port))?;
    std::io::Write::write_all(&mut window, b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")?;
    Ok(window)
}

/// The waits are only for a failure. Nothing here depends on how fast the computer is.
#[test]
fn work_stops_when_the_window_hangs_up() -> Result<()> {
    let server = tokio::runtime::Runtime::new()?;
    let (port, told) = server.block_on(endless())?;
    let window = ask(port)?;
    assert_eq!(told.recv_timeout(Duration::from_secs(20))?, "began");
    drop(window);
    let ended = told.recv_timeout(Duration::from_secs(20));
    server.shutdown_background();
    assert_eq!(ended?, "stopped");
    Ok(())
}

#[test]
fn work_does_not_keep_a_closing_server_open() -> Result<()> {
    let server = tokio::runtime::Runtime::new()?;
    let (port, told) = server.block_on(endless())?;
    let _window = ask(port)?;
    assert_eq!(told.recv_timeout(Duration::from_secs(20))?, "began");
    // As at the end of `main`, which waits for work that has begun. On a thread, so that a failure is not a hang.
    std::thread::spawn(move || drop(server));
    assert_eq!(told.recv_timeout(Duration::from_secs(20))?, "stopped");
    Ok(())
}
