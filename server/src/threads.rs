//! Runs the threads. One lock per thread: everything that changes a thread happens under it, is saved, and goes to the
//! window as a numbered message, so a window that missed one notices and reads the thread again.
use crate::claude::{self, Out, Proc, Start};
use crate::model::{Activity, Body, Item, State, Thread, clip, clip_str, last_question, now, title_of};
use crate::store::Store;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard as StdGuard};
use std::time::Duration;
use tokio::sync::{Mutex, broadcast};

/// An engine nobody has used for this long is stopped; the next message starts it again.
const IDLE_STOP: i64 = 30 * 60_000;
/// How long Stop waits for the agent to stop by itself.
const STOP_GRACE: Duration = Duration::from_secs(8);
/// Kinds of pictures that go both ways.
pub const PICTURES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const LONG_TEXT: usize = 20_000;
const LONG_OUTPUT: usize = 12_000;

/// One thread while the server runs.
pub struct Live {
    pub thread: Thread,
    /// Counts the messages about this thread.
    rev: u64,
    proc: Option<Proc>,
    /// Which start of the engine this is; what an older one still says is ignored.
    run: u64,
    /// Items still changing. Newer here than on disk.
    open: HashMap<i64, Item>,
    /// The text now being written, and when it was last saved.
    writing: Option<(i64, i64)>,
    /// Items by the engine's tool id.
    tools: HashMap<String, i64>,
    /// Items by permission request.
    asks: HashMap<String, i64>,
    /// Messages the engine has not finished with, by uuid.
    sent: HashMap<String, i64>,
    background: HashSet<String>,
    turn: Option<i64>,
    /// The message that started the turn, and the newest item.
    first: i64,
    last: i64,
    /// Messages the agent never read, to be shown after the turn that left them.
    left: Vec<Item>,
    /// Messages the user takes back while they wait.
    withdrawn: HashSet<String>,
    /// Since when it waits for the user, and how long it did before in this turn.
    asked_at: Option<i64>,
    waited: i64,
    /// The last whole text it wrote.
    said: String,
    stopping: bool,
    /// Stopped only to read what the user wrote meanwhile.
    read_now: bool,
    /// Last sign of use, for `IDLE_STOP`.
    used: i64,
    /// Started ahead of its first message. Nobody sees it and nothing is saved until then.
    spare: bool,
}

impl Live {
    fn new(thread: Thread) -> Self {
        Self {
            thread,
            rev: 0,
            proc: None,
            run: 0,
            open: HashMap::new(),
            writing: None,
            tools: HashMap::new(),
            asks: HashMap::new(),
            sent: HashMap::new(),
            background: HashSet::new(),
            turn: None,
            first: 0,
            last: 0,
            left: vec![],
            withdrawn: HashSet::new(),
            asked_at: None,
            waited: 0,
            said: String::new(),
            stopping: false,
            read_now: false,
            used: now(),
            spare: false,
        }
    }
}

pub use crate::model::Image;

pub struct Threads {
    pub store: Store,
    lives: StdMutex<HashMap<String, Arc<Mutex<Live>>>>,
    tx: broadcast::Sender<String>,
    runs: AtomicU64,
    /// The thread started ahead, by id.
    spare: StdMutex<Option<String>>,
    /// Models and commands, as Claude Code last listed them.
    pub engine: StdMutex<Value>,
    /// The plan's limits, as Claude Code last told them.
    pub limit: StdMutex<Value>,
}

fn held<T>(m: &StdMutex<T>) -> StdGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A failed write is worth a line, never a stopped thread.
fn saved(result: Result<()>) {
    if let Err(e) = result {
        eprintln!("styrd: kunde inte spara: {e:#}");
    }
}

impl Threads {
    pub fn new(store: Store) -> Result<Arc<Self>> {
        let mut lives = HashMap::new();
        for mut thread in store.threads()? {
            // No engine survives the server, so whatever ran was cut off.
            let cut = matches!(thread.state, State::Working | State::NeedsYou);
            if cut {
                thread.state = State::Failed;
                thread.activity = None;
                thread.wants = None;
                thread.unread = true;
                for mut item in store.items(&thread.id)? {
                    if close(&mut item.body, "gone") {
                        store.save_item(&item)?;
                    }
                }
                let text = "Styr startade om mitt i arbetet. Skriv \"fortsätt\" så tar agenten vid där den var.".to_string();
                store.add_item(&thread.id, &mut Item { id: 0, ts: now(), body: Body::Note { text } })?;
                store.save_thread(&thread)?;
            }
            lives.insert(thread.id.clone(), Arc::new(Mutex::new(Live::new(thread))));
        }
        let hub = Arc::new(Self {
            store,
            lives: StdMutex::new(lives),
            tx: broadcast::channel(4096).0,
            runs: AtomicU64::new(0),
            spare: StdMutex::new(None),
            engine: StdMutex::new(Value::Null),
            limit: StdMutex::new(Value::Null),
        });
        let tidy = Arc::downgrade(&hub);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let Some(hub) = tidy.upgrade() else { return };
                hub.stop_idle(IDLE_STOP).await;
            }
        });
        Ok(hub)
    }

    pub fn listen(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }

    fn say(&self, message: Value) {
        // Nobody listening is fine: the window reads everything when it opens.
        self.tx.send(message.to_string()).ok();
    }

    fn say_in(&self, live: &mut Live, mut message: Value) {
        if live.spare {
            return;
        }
        live.rev += 1;
        message["thread"] = live.thread.id.clone().into();
        message["rev"] = live.rev.into();
        self.say(message);
    }

    pub fn get(&self, id: &str) -> Result<Arc<Mutex<Live>>> {
        held(&self.lives).get(id).cloned().context("Tråden finns inte")
    }

    pub async fn list(&self) -> Vec<Thread> {
        let all: Vec<_> = held(&self.lives).values().cloned().collect();
        let mut out = Vec::with_capacity(all.len());
        for live in all {
            let live = live.lock().await;
            if !live.spare {
                out.push(live.thread.clone());
            }
        }
        out.sort_by_key(|t| std::cmp::Reverse(t.updated));
        out
    }

    /// Everything said in a thread, and the number the next message about it follows on.
    pub async fn read(&self, id: &str) -> Result<(u64, Vec<Item>)> {
        let live = self.get(id)?;
        let live = live.lock().await;
        let mut items = self.store.items(id)?;
        for item in &mut items {
            if let Some(newer) = live.open.get(&item.id) {
                *item = newer.clone();
            }
        }
        Ok((live.rev, items))
    }

    fn changed(&self, live: &mut Live) {
        if live.spare {
            return;
        }
        saved(self.store.save_thread(&live.thread));
        let thread = json!(live.thread);
        self.say_in(live, json!({ "t": "thread", "data": thread }));
    }

    fn put(&self, live: &mut Live, item: &Item) {
        saved(self.store.save_item(item));
        self.say_in(live, json!({ "t": "item", "item": item }));
    }

    fn add(&self, live: &mut Live, body: Body) -> Item {
        let mut item = Item { id: 0, ts: now(), body };
        saved(self.store.add_item(&live.thread.id, &mut item));
        self.announce(live, &item);
        item
    }

    fn announce(&self, live: &mut Live, item: &Item) {
        live.last = item.id;
        self.say_in(live, json!({ "t": "item", "item": item }));
    }

    /// Shows a message where the agent read it, or after the turn that never did, instead of where it was written.
    fn move_down(&self, live: &mut Live, item: Item) -> Item {
        live.open.remove(&item.id);
        self.remove(live, item.id);
        self.add(live, item.body)
    }

    fn remove(&self, live: &mut Live, id: i64) {
        saved(self.store.delete_item(id));
        self.say_in(live, json!({ "t": "drop", "id": id }));
    }

    /// Changes an open item, saves it and shows it. It stays open only while `keep`.
    fn edit(&self, live: &mut Live, id: i64, keep: bool, change: impl FnOnce(&mut Body)) {
        let Some(mut item) = live.open.remove(&id) else { return };
        change(&mut item.body);
        self.put(live, &item);
        if keep {
            live.open.insert(id, item);
        }
    }

    fn doing(&self, live: &mut Live, phase: &str, tool: Option<Value>) {
        if live.stopping && phase != "stopping" {
            return;
        }
        if live.thread.activity.as_ref().is_some_and(|a| a.phase == phase && a.tool == tool) {
            return;
        }
        live.thread.activity = Some(Activity { phase: phase.into(), since: now(), tool });
        if live.asks.is_empty() {
            live.thread.state = State::Working;
        }
        self.changed(live);
    }

    fn new_live(&self, cwd: &str, model: Option<String>, mode: Option<String>) -> Result<Live> {
        crate::ssh::check_folder(cwd)?;
        check_choice(model.as_deref(), mode.as_deref())?;
        let ts = now();
        Ok(Live::new(Thread {
            id: uuid::Uuid::now_v7().to_string(),
            title: String::new(),
            cwd: cwd.into(),
            model,
            mode,
            model_now: None,
            mode_now: None,
            session: None,
            state: State::Idle,
            activity: None,
            created: ts,
            updated: ts,
            archived: false,
            unread: false,
            wants: None,
            question: None,
            asked: false,
            unsent: 0,
            branch: None,
            pr: None,
        }))
    }

    /// The thread started ahead, when it is for this folder and these choices. Any other one is ended.
    async fn take_spare(&self, cwd: &str, model: &Option<String>, mode: &Option<String>) -> Option<Arc<Mutex<Live>>> {
        let id = held(&self.spare).take()?;
        let found = self.get(&id).ok()?;
        let mut live = found.lock().await;
        if live.proc.is_some() && live.thread.cwd == cwd && live.thread.model == *model && live.thread.mode == *mode {
            drop(live);
            return Some(found);
        }
        self.drop_engine(&mut live);
        held(&self.lives).remove(&id);
        None
    }

    /// Starts the engine for a thread that is still being written, so the first answer comes as fast as the next ones.
    pub async fn prepare(self: &Arc<Self>, cwd: &str, model: Option<String>, mode: Option<String>) -> Result<()> {
        if crate::ssh::parse(cwd)?.is_some() {
            return Ok(());
        }
        if let Some(ready) = self.take_spare(cwd, &model, &mode).await {
            let id = ready.lock().await.thread.id.clone();
            *held(&self.spare) = Some(id);
            return Ok(());
        }
        let mut live = self.new_live(cwd, model, mode)?;
        live.spare = true;
        let id = live.thread.id.clone();
        let live = Arc::new(Mutex::new(live));
        // Listed first: the engine's first words look it up.
        held(&self.lives).insert(id.clone(), live.clone());
        self.ensure(&mut *live.lock().await)?;
        *held(&self.spare) = Some(id);
        Ok(())
    }

    pub async fn create(self: &Arc<Self>, cwd: &str, model: Option<String>, mode: Option<String>, title: &str) -> Result<Thread> {
        let live = match self.take_spare(cwd, &model, &mode).await {
            Some(ready) => ready,
            None => Arc::new(Mutex::new(self.new_live(cwd, model, mode)?)),
        };
        let mut l = live.lock().await;
        l.spare = false;
        l.thread.title = title_of(title);
        l.thread.created = now();
        l.thread.updated = now();
        held(&self.lives).insert(l.thread.id.clone(), live.clone());
        self.changed(&mut l);
        Ok(l.thread.clone())
    }

    /// Starts the engine when it is not running, so it is ready when the message comes.
    pub async fn warm(self: &Arc<Self>, id: &str) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        if crate::ssh::parse(&live.thread.cwd)?.is_some() {
            return Ok(());
        }
        self.ensure(&mut live)
    }

    fn ensure(self: &Arc<Self>, live: &mut Live) -> Result<()> {
        live.used = now();
        if live.proc.is_some() {
            return Ok(());
        }
        let t = &live.thread;
        crate::ssh::check_folder(&t.cwd)?;
        let run = self.runs.fetch_add(1, Ordering::Relaxed) + 1;
        let (hub, id) = (Arc::downgrade(self), t.id.clone());
        let start = Start { cwd: &t.cwd, model: t.model.as_deref(), mode: t.mode.as_deref(), resume: t.session.as_deref() };
        let proc = claude::start(&start, move |out| {
            let (hub, id) = (hub.clone(), id.clone());
            Box::pin(async move {
                let Some(hub) = hub.upgrade() else { return };
                let Ok(live) = hub.get(&id) else { return };
                let mut live = live.lock().await;
                if live.run != run {
                    return;
                }
                match out {
                    Out::Line(line) => hub.on_line(&mut live, &line),
                    Out::Gone(code, said) => hub.on_gone(&mut live, code, &said),
                }
            })
        })?;
        live.run = run;
        live.proc = Some(proc);
        Ok(())
    }

    pub async fn send(self: &Arc<Self>, id: &str, uuid: &str, text: &str, images: Vec<Image>) -> Result<()> {
        uuid::Uuid::parse_str(uuid).context("Meddelandet saknar ett riktigt id")?;
        if text.trim().is_empty() && images.is_empty() {
            bail!("Meddelandet är tomt");
        }
        let live = self.get(id)?;
        let mut live = live.lock().await;
        let Some(item) = self.store.accept(id, uuid, text, &images)? else { return Ok(()) };
        self.announce(&mut live, &item);
        let mut content = vec![];
        for image in &images {
            use base64::Engine;
            let data = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
            content.push(json!({ "type": "image", "source": { "type": "base64", "media_type": image.media, "data": data } }));
        }
        if !text.trim().is_empty() {
            content.push(json!({ "type": "text", "text": text }));
        }
        let item_id = item.id;
        live.open.insert(item_id, item);
        live.thread.updated = now();
        live.thread.question = None;
        live.thread.asked = false;
        live.thread.archived = false;
        let cold = live.proc.is_none();
        if let Err(e) = self.ensure(&mut live) {
            self.edit(&mut live, item_id, false, |b| set_status(b, "failed"));
            self.add(&mut live, Body::Turn { ms: 0, result: "failed".into(), error: Some(format!("{e:#}")) });
            live.thread.state = State::Failed;
            live.thread.activity = None;
            self.changed(&mut live);
            return Ok(());
        }
        live.sent.insert(uuid.into(), item_id);
        if live.turn.is_none() {
            live.turn = Some(now());
            live.first = item_id;
            live.thread.activity = None;
            self.doing(&mut live, if cold { "starting" } else { "waiting" }, None);
        } else {
            self.changed(&mut live);
        }
        if let Some(proc) = &live.proc {
            proc.send(claude::user(uuid, content));
        }
        Ok(())
    }

    /// Takes back a message the agent has not read.
    pub async fn withdraw(&self, id: &str, uuid: &str) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        if live.sent.contains_key(uuid) {
            // It goes when the engine says it let go of it. If it was read in the meantime, it stays.
            live.withdrawn.insert(uuid.into());
            cancel(&live, uuid);
            return Ok(());
        }
        let (item, _) = self.unread(&live.thread.id, uuid)?;
        self.remove(&mut live, item);
        live.thread.unsent = live.thread.unsent.saturating_sub(1);
        self.changed(&mut live);
        Ok(())
    }

    /// Sends a message the agent never read once more, with its pictures.
    pub async fn again(self: &Arc<Self>, id: &str, uuid: &str) -> Result<()> {
        let live = self.get(id)?;
        let (text, images) = {
            let mut live = live.lock().await;
            let (item, body) = self.unread(&live.thread.id, uuid)?;
            let Body::User { text, images, .. } = body else { bail!("Meddelandet finns inte") };
            let mut pictures = vec![];
            for image in images {
                let (media, bytes) = self.store.image(image)?.context("Bilden finns inte längre")?;
                pictures.push(Image { media, bytes });
            }
            self.remove(&mut live, item);
            live.thread.unsent = live.thread.unsent.saturating_sub(1);
            (text, pictures)
        };
        self.send(id, &uuid::Uuid::new_v4().to_string(), &text, images).await
    }

    fn unread(&self, thread: &str, uuid: &str) -> Result<(i64, Body)> {
        let mine = |b: &Body| matches!(b, Body::User { uuid: u, status, .. } if u == uuid && status == "failed");
        let found = self.store.items(thread)?.into_iter().find(|i| mine(&i.body));
        found.map(|i| (i.id, i.body)).context("Agenten har redan läst meddelandet")
    }

    /// Stops the turn. Messages it has not read are given back, or with `read` it goes on with them at once.
    pub async fn stop(self: &Arc<Self>, id: &str, read: bool, one: Option<&str>) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        if live.turn.is_none() || live.stopping {
            return Ok(());
        }
        self.doing(&mut live, "stopping", None);
        live.stopping = true;
        live.read_now = read && !live.sent.is_empty();
        let run = live.run;
        for (uuid, item) in &live.sent {
            let waits = !matches!(live.open.get(item).map(|i| &i.body), Some(Body::User { status, .. }) if status == "read");
            if waits && !read && Some(uuid.as_str()) != one {
                cancel(&live, uuid);
            }
        }
        if let Some(proc) = &live.proc {
            proc.send(claude::control("stop", json!({ "subtype": "interrupt" })));
        }
        let hub = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(STOP_GRACE).await;
            let Ok(live) = hub.get(&id) else { return };
            let mut live = live.lock().await;
            if live.run == run && live.stopping {
                hub.drop_engine(&mut live);
                hub.end_turn(&mut live, "stopped", None);
            }
        });
        Ok(())
    }

    /// Ends the engine now. What it still says is ignored.
    fn drop_engine(&self, live: &mut Live) {
        if let Some(proc) = live.proc.take() {
            proc.kill();
        }
        live.run = 0;
        live.background.clear();
    }

    pub async fn answer(&self, id: &str, request: &str, choice: &str, message: Option<String>, answers: Option<Value>) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        let Some(&item_id) = live.asks.get(request) else { bail!("Frågan är inte öppen längre") };
        let Some(Body::Ask { what, input, rules, .. }) = live.open.get(&item_id).map(|i| i.body.clone()) else {
            bail!("Frågan är inte öppen längre")
        };
        let mut input = input;
        let (status, response) = match (what.as_str(), choice) {
            ("question", "allow") => {
                input["answers"] = answers.clone().filter(Value::is_object).context("Svaret saknas")?;
                ("answered", json!({ "behavior": "allow", "updatedInput": input }))
            }
            (_, "allow") => ("allowed", json!({ "behavior": "allow", "updatedInput": input })),
            ("permission", "allow_thread") if !rules.is_empty() => {
                ("allowed", json!({ "behavior": "allow", "updatedInput": input, "updatedPermissions": rules }))
            }
            (_, "deny") => {
                let why = message.clone().filter(|m| !m.trim().is_empty());
                let said = why.unwrap_or_else(|| "The user said no to this. Do not try it another way; ask what they want instead.".into());
                ("denied", json!({ "behavior": "deny", "message": said }))
            }
            _ => bail!("Okänt svar"),
        };
        if let Some(proc) = &live.proc {
            proc.send(claude::answer(request, response));
        }
        live.asks.remove(request);
        let given = json!({ "choice": choice, "message": message, "answers": answers });
        self.edit(&mut live, item_id, false, |b| {
            if let Body::Ask { status: s, answer, .. } = b {
                *s = status.into();
                *answer = Some(given);
            }
        });
        self.after_ask(&mut live);
        Ok(())
    }

    fn after_ask(&self, live: &mut Live) {
        live.thread.wants = wants(live);
        if live.asks.is_empty() {
            live.waited += live.asked_at.take().map_or(0, |t| now() - t);
        } else {
            self.changed(live);
        }
        if live.asks.is_empty() && live.turn.is_some() {
            live.thread.state = State::Working;
            live.thread.activity = None;
            self.doing(live, "waiting", None);
        }
    }

    /// Title, archive, read, model and mode.
    pub async fn patch(self: &Arc<Self>, id: &str, patch: &Value) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        let choice = |key: &str| patch.get(key).map(|v| v.as_str().map(String::from));
        let (model, mode) = (choice("model"), choice("mode"));
        check_choice(model.as_ref().and_then(|m| m.as_deref()), mode.as_ref().and_then(|m| m.as_deref()))?;
        if let Some(title) = patch["title"].as_str().filter(|t| !t.trim().is_empty()) {
            live.thread.title = title_of(title);
        }
        if patch["seen"] == true {
            live.thread.unread = false;
        }
        if let Some(model) = model {
            if let Some(proc) = &live.proc {
                proc.send(claude::control("model", json!({ "subtype": "set_model", "model": model })));
            }
            live.thread.model = model;
        }
        if let Some(mode) = mode {
            if let (Some(proc), Some(mode)) = (&live.proc, &mode) {
                proc.send(claude::control("mode", json!({ "subtype": "set_permission_mode", "mode": mode })));
                live.thread.mode_now = Some(mode.clone());
            }
            live.thread.mode = mode;
        }
        if let Some(archived) = patch["archived"].as_bool() {
            if archived && live.turn.is_some() {
                if live.asks.is_empty() {
                    bail!("Agenten arbetar. Stoppa den först.");
                }
                // It only waits for an answer that will not come.
                self.drop_engine(&mut live);
                self.end_turn(&mut live, "stopped", None);
            }
            live.thread.archived = archived;
            if archived {
                live.thread.unread = false;
                self.drop_engine(&mut live);
            }
        }
        self.changed(&mut live);
        Ok(())
    }

    pub async fn stop_idle(&self, after: i64) {
        let all: Vec<_> = held(&self.lives).values().cloned().collect();
        for live in all {
            let mut live = live.lock().await;
            if live.proc.is_some() && live.turn.is_none() && live.background.is_empty() && now() - live.used > after {
                // Closing its input lets it end by itself.
                live.proc = None;
                live.run = 0;
                if live.spare {
                    held(&self.lives).remove(&live.thread.id);
                }
            }
        }
    }

    pub async fn shut_down(&self) {
        let all: Vec<_> = held(&self.lives).values().cloned().collect();
        for live in all {
            self.drop_engine(&mut *live.lock().await);
        }
    }

    // ---- What the engine says ----

    fn on_line(self: &Arc<Self>, live: &mut Live, m: &Value) {
        live.used = now();
        if let Some(helper) = m["parent_tool_use_id"].as_str() {
            return self.on_helper(live, helper, m);
        }
        match m["type"].as_str().unwrap_or("") {
            "control_response" if m["response"]["request_id"] == "init" => {
                let r = &m["response"]["response"];
                let about = json!({ "models": r["models"], "commands": r["commands"], "mode": r["current_permission_mode"] });
                *held(&self.engine) = about.clone();
                self.say(json!({ "t": "engine", "data": about }));
            }
            "control_response" if m["response"]["subtype"] == "error" => {
                let text = format!("Claude Code sa nej till en ändring: {}", m["response"]["error"].as_str().unwrap_or("okänt fel"));
                self.add(live, Body::Note { text });
            }
            "command_lifecycle" => self.on_message_state(live, m),
            "system" => self.on_system(live, m),
            "stream_event" => self.on_stream(live, &m["event"]),
            "assistant" => self.on_assistant(live, &m["message"]),
            "user" => self.on_results(live, &m["message"]["content"]),
            "control_request" => self.on_ask(live, m),
            "control_cancel_request" => {
                if let Some(item) = m["request_id"].as_str().and_then(|r| live.asks.remove(r)) {
                    let how = if live.stopping { "stopped" } else { "gone" };
                    self.edit(live, item, false, |b| {
                        close(b, how);
                    });
                    self.after_ask(live);
                }
            }
            "rate_limit_event" => {
                *held(&self.limit) = m["rate_limit_info"].clone();
                self.say(json!({ "t": "limit", "data": m["rate_limit_info"] }));
            }
            "result" => {
                let stopped = live.stopping;
                let failed = m["is_error"] == true || m["subtype"].as_str().is_some_and(|s| s.starts_with("error"));
                let error = m["result"].as_str().map(String::from).or_else(|| {
                    let all: Vec<&str> = m["errors"].as_array()?.iter().filter_map(Value::as_str).collect();
                    (!all.is_empty()).then(|| all.join("\n"))
                });
                match (stopped, failed) {
                    (true, _) => self.end_turn(live, "stopped", None),
                    (_, true) => {
                        self.end_turn(live, "failed", Some(error.unwrap_or_else(|| "Claude Code avbröt utan att säga varför.".into())))
                    }
                    _ => self.end_turn(live, "done", None),
                }
            }
            _ => {}
        }
    }

    fn on_message_state(&self, live: &mut Live, m: &Value) {
        let Some(uuid) = m["command_uuid"].as_str() else { return };
        let Some(&item) = live.sent.get(uuid) else { return };
        let read = matches!(live.open.get(&item).map(|i| &i.body), Some(Body::User { status, .. }) if status == "read");
        match m["state"].as_str() {
            Some("queued") if !read => self.edit(live, item, true, |b| set_status(b, "queued")),
            Some("started") if !read => {
                self.edit(live, item, true, |b| set_status(b, "read"));
                if live.turn.is_none() {
                    live.turn = Some(now());
                    live.first = item;
                    self.doing(live, "waiting", None);
                } else if live.first != item && live.last != item {
                    let Some(read) = live.open.get(&item).cloned() else { return };
                    let read = self.move_down(live, read);
                    live.sent.insert(uuid.into(), read.id);
                    live.open.insert(read.id, read);
                }
            }
            Some("completed" | "cancelled") => {
                live.sent.remove(uuid);
                let taken_back = live.withdrawn.remove(uuid);
                if read {
                    live.open.remove(&item);
                } else if taken_back {
                    live.open.remove(&item);
                    self.remove(live, item);
                } else if let Some(mut unread) = live.open.remove(&item) {
                    set_status(&mut unread.body, "failed");
                    self.put(live, &unread);
                    if live.turn.is_some() && live.first != item {
                        live.left.push(unread);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_system(&self, live: &mut Live, m: &Value) {
        match m["subtype"].as_str().unwrap_or("") {
            "init" => {
                let text = |k: &str| m[k].as_str().map(String::from);
                live.thread.session = text("session_id").or(live.thread.session.take());
                live.thread.model_now = text("model");
                live.thread.mode_now = text("permissionMode");
                // The engine can start a turn of its own, when something it left running is done.
                live.turn.get_or_insert(now());
                live.thread.activity = None;
                self.doing(live, "waiting", None);
            }
            "status" => {
                if let Some(mode) = m["permissionMode"].as_str() {
                    live.thread.mode_now = Some(mode.into());
                    self.changed(live);
                }
                match m["status"].as_str() {
                    Some("compacting") => self.doing(live, "compacting", None),
                    Some("requesting") if live.turn.is_some() => self.doing(live, "waiting", None),
                    _ => {}
                }
            }
            "compact_boundary" => {
                self.add(live, Body::Note { text: "Samtalet blev långt, så agenten har kortat ner det den minns.".into() });
            }
            "api_retry" => {
                let try_again = json!({ "attempt": m["attempt"], "of": m["max_retries"], "status": m["error_status"] });
                self.doing(live, "retrying", Some(try_again));
            }
            "task_started" if m["is_backgrounded"] == true => {
                live.background.extend(m["task_id"].as_str().map(String::from));
            }
            "task_notification" => {
                if let Some(id) = m["task_id"].as_str() {
                    live.background.remove(id);
                }
            }
            _ => {}
        }
    }

    fn on_stream(&self, live: &mut Live, e: &Value) {
        match e["type"].as_str().unwrap_or("") {
            "content_block_start" => match e["content_block"]["type"].as_str() {
                Some("thinking" | "redacted_thinking") => self.doing(live, "thinking", None),
                Some("text") => {
                    self.finish_text(live);
                    let item = self.add(live, Body::Text { text: String::new(), done: false });
                    live.writing = Some((item.id, now()));
                    live.open.insert(item.id, item);
                    self.doing(live, "writing", None);
                }
                Some("tool_use") => {
                    let name = e["content_block"]["name"].clone();
                    self.doing(live, "tool", Some(json!({ "name": name })));
                }
                _ => {}
            },
            "content_block_delta" => {
                let Some(more) = e["delta"]["text"].as_str() else { return };
                let Some((id, last)) = live.writing else { return };
                let Some(item) = live.open.get_mut(&id) else { return };
                if let Body::Text { text, .. } = &mut item.body {
                    text.push_str(more);
                }
                if now() - last > 1000 {
                    saved(self.store.save_item(item));
                    live.writing = Some((id, now()));
                }
                self.say_in(live, json!({ "t": "more", "id": id, "text": more }));
            }
            "content_block_stop" => self.finish_text(live),
            _ => {}
        }
    }

    fn finish_text(&self, live: &mut Live) {
        let Some((id, _)) = live.writing.take() else { return };
        let mut said = String::new();
        self.edit(live, id, false, |b| {
            if let Body::Text { done, text } = b {
                *done = true;
                said.clone_from(text);
            }
        });
        if !said.trim().is_empty() {
            live.said = said;
        }
    }

    /// A whole message. Its text has been streamed already; its tools show now, with what they were asked.
    fn on_assistant(&self, live: &mut Live, message: &Value) {
        for block in message["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_use") => {
                    let (Some(tool_id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else { continue };
                    // Questions and plans show as a card of their own.
                    if matches!(name, "AskUserQuestion" | "ExitPlanMode") || live.tools.contains_key(tool_id) {
                        continue;
                    }
                    let input = clip(&block["input"], LONG_TEXT);
                    let body = Body::Tool {
                        tool_id: tool_id.into(),
                        name: name.into(),
                        input: input.clone(),
                        output: String::new(),
                        status: "running".into(),
                        ended: None,
                        inside: None,
                        steps: 0,
                        images: vec![],
                    };
                    let item = self.add(live, body);
                    live.tools.insert(tool_id.into(), item.id);
                    live.open.insert(item.id, item);
                    self.doing(live, "tool", Some(json!({ "name": name, "input": clip(&input, 300) })));
                }
                // Text that never streamed: an error Claude Code writes itself.
                Some("text") if message["model"] == "<synthetic>" => {
                    let text = block["text"].as_str().unwrap_or("").to_string();
                    self.add(live, Body::Text { text, done: true });
                }
                _ => {}
            }
        }
    }

    fn on_results(&self, live: &mut Live, content: &Value) {
        for block in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
            let Some(item) = block["tool_use_id"].as_str().and_then(|id| live.tools.remove(id)) else { continue };
            let said = match &block["content"] {
                Value::String(s) => s.clone(),
                Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            };
            let mut pictures = vec![];
            for part in block["content"].as_array().into_iter().flatten().filter(|p| p["type"] == "image") {
                match self.keep_picture(&part["source"]) {
                    Ok(id) => pictures.push(id),
                    Err(e) => eprintln!("styrd: en bild gick inte att spara: {e:#}"),
                }
            }
            if let Some(url) = opened_pull_request(live.open.get(&item).map(|i| &i.body), &said) {
                live.thread.pr = Some(json!({ "url": url }));
            }
            let status = match (block["is_error"] == true, live.stopping) {
                (true, true) => "stopped",
                (true, false) => "failed",
                _ => "ok",
            };
            self.edit(live, item, false, |b| {
                if let Body::Tool { output, status: s, ended, inside, images, .. } = b {
                    *images = pictures;
                    *output = clip_str(&said, LONG_OUTPUT);
                    *s = status.into();
                    *ended = Some(now());
                    *inside = None;
                }
            });
        }
    }

    fn keep_picture(&self, source: &Value) -> Result<i64> {
        use base64::Engine;
        let media = source["media_type"].as_str().filter(|m| PICTURES.contains(m)).context("okänd bildtyp")?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(source["data"].as_str().context("ingen bild")?)?;
        self.store.add_image(media, &bytes)
    }

    /// A helper agent's own steps show on the line of the tool that started it.
    fn on_helper(&self, live: &mut Live, tool: &str, m: &Value) {
        if m["type"] == "control_request" {
            return self.on_ask(live, m);
        }
        let Some(&item) = live.tools.get(tool) else { return };
        for block in m["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
            let now_doing = json!({ "name": block["name"], "input": clip(&block["input"], 300) });
            self.edit(live, item, true, |b| {
                if let Body::Tool { inside, steps, .. } = b {
                    *inside = Some(now_doing);
                    *steps += 1;
                }
            });
        }
    }

    fn on_ask(&self, live: &mut Live, m: &Value) {
        let Some(request) = m["request_id"].as_str() else { return };
        let q = &m["request"];
        if q["subtype"] != "can_use_tool" {
            if let Some(proc) = &live.proc {
                proc.send(claude::refuse(request, "Styr cannot answer this"));
            }
            return;
        }
        let tool = q["tool_name"].as_str().unwrap_or("").to_string();
        let what = match tool.as_str() {
            "AskUserQuestion" => "question",
            "ExitPlanMode" => "plan",
            _ => "permission",
        };
        let body = Body::Ask {
            request: request.into(),
            tool_id: q["tool_use_id"].as_str().map(String::from),
            what: what.into(),
            tool,
            // Whole, not clipped: this is what goes back to the engine when the answer is yes.
            input: q["input"].clone(),
            rules: claude::for_this_thread(&q["permission_suggestions"]),
            reason: q["decision_reason"].as_str().map(String::from),
            status: "open".into(),
            answer: None,
        };
        let item = self.add(live, body);
        live.asks.insert(request.into(), item.id);
        live.open.insert(item.id, item);
        live.asked_at.get_or_insert(now());
        live.thread.wants = wants(live);
        live.thread.state = State::NeedsYou;
        live.thread.activity = None;
        live.thread.unread = true;
        live.thread.updated = now();
        self.changed(live);
    }

    fn end_turn(self: &Arc<Self>, live: &mut Live, result: &str, error: Option<String>) {
        self.finish_text(live);
        let waited = std::mem::take(&mut live.waited) + live.asked_at.take().map_or(0, |t| now() - t);
        let ms = live.turn.take().map_or(0, |t| (now() - t - waited).max(0));
        live.stopping = false;
        let result = if std::mem::take(&mut live.read_now) && result == "stopped" { "interrupted" } else { result };
        live.tools.clear();
        live.asks.clear();
        // Messages it has not read yet start the next turn, or are given back when there is no engine to read them.
        let engine = live.proc.is_some();
        let waiting: HashSet<i64> = live.sent.values().copied().collect();
        let open: Vec<i64> = live.open.keys().copied().collect();
        for id in open {
            if engine && waiting.contains(&id) {
                continue;
            }
            self.edit(live, id, false, |b| {
                close(b, if matches!(result, "stopped" | "interrupted") { "stopped" } else { "gone" });
            });
            if waiting.contains(&id) && id != live.first {
                live.left.extend(self.store.items(&live.thread.id).unwrap_or_default().into_iter().find(|i| i.id == id));
            }
        }
        if !engine {
            live.sent.clear();
            live.withdrawn.clear();
        }
        self.add(live, Body::Turn { ms, result: result.into(), error });
        let first = live.first;
        let unread = |i: &&Item| matches!(&i.body, Body::User { status, .. } if status != "read") && i.id != first;
        let mut late: Vec<Item> = std::mem::take(&mut live.left);
        late.extend(live.open.values().filter(unread).cloned());
        late.sort_by_key(|i| i.id);
        for item in late {
            let waits = live.open.contains_key(&item.id);
            let moved = self.move_down(live, item);
            if let (true, Body::User { uuid, .. }) = (waits, &moved.body) {
                live.sent.insert(uuid.clone(), moved.id);
                live.open.insert(moved.id, moved);
            } else {
                live.thread.unsent += 1;
            }
        }
        live.thread.wants = None;
        live.thread.question = last_question(&std::mem::take(&mut live.said)).filter(|_| result == "done");
        live.thread.asked = live.thread.question.is_some();
        live.thread.state = if result == "failed" { State::Failed } else { State::Idle };
        live.thread.activity = None;
        // Whoever stopped it knows already.
        live.thread.unread = !matches!(result, "stopped" | "interrupted");
        live.thread.updated = now();
        self.changed(live);
        // A failed SSH startup must not immediately trigger another connection.
        if engine || !live.thread.cwd.starts_with("ssh://") {
            self.look_at_git(live);
        }
    }

    fn on_gone(self: &Arc<Self>, live: &mut Live, code: Option<i32>, said: &str) {
        live.proc = None;
        live.run = 0;
        live.background.clear();
        if said.contains("No conversation found") {
            // Its memory of the talk is gone from disk; the next message starts a fresh one.
            live.thread.session = None;
            let text = "Claude Code hittar inte det här samtalet längre. Nästa meddelande börjar om utan minne av det som står ovan.";
            self.add(live, Body::Note { text: text.into() });
            self.changed(live);
        }
        if live.turn.is_some() || !live.sent.is_empty() {
            let stopped = live.stopping;
            let why = if said.trim().is_empty() {
                format!("slutkod {}", code.map_or("okänd".into(), |c| c.to_string()))
            } else {
                said.trim().into()
            };
            let error = (!stopped).then(|| format!("Claude Code stängdes oväntat: {}", clip_str(&why, 800)));
            self.end_turn(live, if stopped { "stopped" } else { "failed" }, error);
        }
    }

    /// The branch and its pull request, read with `gh` after each turn, beside the thread. A pull request the agent opened
    /// itself is followed by its address: agents often work in a copy of the folder, on another branch than the folder's.
    fn look_at_git(self: &Arc<Self>, live: &Live) {
        let (hub, id, cwd) = (self.clone(), live.thread.id.clone(), live.thread.cwd.clone());
        let known = live.thread.pr.as_ref().and_then(|p| p["url"].as_str()).map(String::from);
        tokio::spawn(async move {
            let Some(mut branch) = run(&cwd, "git", &["branch", "--show-current"]).await.filter(|b| !b.is_empty()) else { return };
            let mut ask = vec!["pr", "view"];
            ask.extend(known.as_deref());
            ask.extend(["--json", "number,title,url,state,isDraft,headRefName"]);
            let found = run(&cwd, "gh", &ask).await.and_then(|p| serde_json::from_str::<Value>(&p).ok());
            if let Some(of_pr) = found.as_ref().and_then(|p| p["headRefName"].as_str()) {
                branch = of_pr.into();
            }
            let Ok(live) = hub.get(&id) else { return };
            let mut live = live.lock().await;
            // No answer about a known one means no network, not that it is gone.
            let pr = found.or(live.thread.pr.clone());
            if live.thread.branch.as_ref() != Some(&branch) || live.thread.pr != pr {
                live.thread.branch = Some(branch);
                live.thread.pr = pr;
                hub.changed(&mut live);
            }
        });
    }
}

/// The address `gh pr create` answered with.
fn opened_pull_request(tool: Option<&Body>, said: &str) -> Option<String> {
    let Some(Body::Tool { input, .. }) = tool else { return None };
    if !input["command"].as_str()?.contains("gh pr create") {
        return None;
    }
    let url = said.split_whitespace().rev().find(|w| w.starts_with("https://") && w.contains("/pull/"))?;
    let number = url.rsplit('/').next()?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then(|| url.into())
}

/// What a program answers, or nothing when it fails, is missing or takes too long.
pub async fn run(cwd: &str, program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = match crate::ssh::parse(cwd).ok()? {
        Some(remote) => remote.command(program, args).ok()?,
        None => {
            let mut local = std::process::Command::new(program);
            local.args(args).current_dir(cwd);
            local
        }
    };
    cmd.stdin(std::process::Stdio::null());
    claude::quiet(&mut cmd);
    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    // Windows starts one program at a time, and can take seconds over it. The agents' words must not wait for that.
    let start = tokio::task::spawn_blocking(move || tokio::process::Command::from(cmd).kill_on_drop(true).spawn());
    let child = start.await.ok()?.ok()?;
    let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output()).await.ok()?.ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn check_choice(model: Option<&str>, mode: Option<&str>) -> Result<()> {
    // Both become words on a command line. A leading dash would be read as a flag.
    if model.is_some_and(|m| m.is_empty() || m.starts_with('-') || m.len() > 100) {
        bail!("Okänd modell");
    }
    if mode.is_some_and(|m| !claude::MODES.contains(&m)) {
        bail!("Okänt läge");
    }
    Ok(())
}

fn cancel(live: &Live, uuid: &str) {
    if let Some(proc) = &live.proc {
        proc.send(claude::control("cancel", json!({ "subtype": "cancel_async_message", "message_uuid": uuid })));
    }
}

/// What the oldest open question is about.
fn wants(live: &Live) -> Option<Value> {
    let first = live.asks.values().min()?;
    let Body::Ask { what, tool, input, .. } = &live.open.get(first)?.body else { return None };
    let text = match what.as_str() {
        "question" => &input["questions"][0]["question"],
        "plan" => &Value::Null,
        _ => ["description", "command", "file_path", "url"].iter().map(|k| &input[*k]).find(|v| v.is_string()).unwrap_or(&Value::Null),
    };
    let text = text.as_str().and_then(|t| t.lines().next()).unwrap_or(if what == "permission" { tool } else { "" });
    Some(json!({ "what": what, "tool": tool, "text": clip_str(text, 200) }))
}

fn set_status(body: &mut Body, to: &str) {
    if let Body::User { status, .. } = body {
        *status = to.into();
    }
}

/// Closes what was left open when a turn ended or the server stopped. True when it changed something.
fn close(body: &mut Body, how: &str) -> bool {
    match body {
        Body::User { status, .. } if status != "read" && status != "failed" => *status = "failed".into(),
        Body::Text { done, .. } if !*done => *done = true,
        Body::Tool { status, ended, inside, .. } if status == "running" => {
            *status = "stopped".into();
            *ended = Some(now());
            *inside = None;
        }
        Body::Ask { status, .. } if status == "open" => *status = if how == "stopped" { "denied" } else { "gone" }.into(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_pull_request_the_agent_opened() {
        let tool = |command: &str| Body::Tool {
            tool_id: "t".into(),
            name: "Bash".into(),
            input: json!({ "command": command }),
            output: String::new(),
            status: "running".into(),
            ended: None,
            inside: None,
            steps: 0,
            images: vec![],
        };
        let url = "https://github.com/a/b/pull/12";
        let made = tool("git push && gh pr create --title x");
        assert_eq!(opened_pull_request(Some(&made), &format!("Creating\n{url}\n")).as_deref(), Some(url));
        assert_eq!(opened_pull_request(Some(&made), "https://github.com/a/b/pull/new/gren"), None);
        assert_eq!(opened_pull_request(Some(&tool("cat log")), url), None);
    }

    #[tokio::test]
    async fn failed_insert_can_retry_with_the_same_id() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let threads = Threads::new(Store::open(&path)?)?;
        let folder = tempfile::tempdir()?;
        let thread = threads.create(&folder.path().to_string_lossy(), None, None, "test").await?;
        folder.close()?; // No agent may start, even if a broken implementation gets past the write.
        let db = rusqlite::Connection::open(path)?;
        db.execute_batch("CREATE TRIGGER reject_item BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT, 'full'); END;")?;
        let id = uuid::Uuid::now_v7().to_string();
        let image = || vec![Image { media: "image/png".into(), bytes: vec![1] }];
        assert!(threads.send(&thread.id, &id, "hello", image()).await.is_err());
        assert!(threads.store.items(&thread.id)?.is_empty());
        assert!(threads.store.image(1)?.is_none());
        db.execute_batch("DROP TRIGGER reject_item")?;
        threads.send(&thread.id, &id, "hello", image()).await?;
        threads.send(&thread.id, &id, "hello", image()).await?;
        let items = threads.store.items(&thread.id)?;
        assert_eq!(items.iter().filter(|i| matches!(i.body, Body::User { .. })).count(), 1);
        assert!(threads.store.image(1)?.is_some());
        assert!(threads.store.image(2)?.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn typing_never_starts_ssh() -> Result<()> {
        let threads = Threads::new(Store::open(std::path::Path::new(":memory:"))?)?;
        let cwd = "ssh://example.invalid/tmp";
        let before = threads.runs.load(Ordering::Relaxed);
        threads.prepare(cwd, None, None).await?;
        let thread = threads.create(cwd, None, None, "test").await?;
        threads.warm(&thread.id).await?;
        assert_eq!(threads.runs.load(Ordering::Relaxed), before);
        Ok(())
    }
}
