//! Runs the threads. One lock per thread: everything that changes a thread happens under it, is saved, and goes to the
//! window as a numbered message, so a window that missed one notices and reads the thread again.
use crate::claude::{self, Answer, Background, Out, Proc, Stage, Start, Why};
use crate::copy::{self, Copying};
use crate::identity;
use crate::model::{Activity, Body, Image, Item, State, Thread, clip, clip_str, last_question, now, title_of};
use crate::repository::own_pull_request;
use crate::store::Store;
use crate::trust;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard as StdGuard};
use std::time::Duration;
use tokio::sync::{Mutex, OwnedMutexGuard, broadcast, oneshot, watch};

const FOLLOW_CHECKS: i64 = 6 * 60 * 60 * 1000;
/// An engine nobody has used for this long is stopped; the next message starts it again.
const IDLE_STOP: i64 = 30 * 60_000;
/// How long Stop waits for the agent to stop by itself.
const STOP_GRACE: Duration = Duration::from_secs(8);
/// How long an engine that is let go has to end what it runs in the background.
const RETIRE_GRACE: Duration = Duration::from_secs(2);
/// How long an answer keeps the thread to itself. Getting it to the engine takes far less, unless the engine is not reading.
const ANSWER_HOLD: Duration = Duration::from_millis(250);
const BACKGROUND_LOST: &str = "The agent ended while it had work running in the background. Commands it started may still be running.";
const REFUSED: &str = "The user said no to this. Do not try it another way; ask what they want instead.";
const UNCONFIRMED: &str = "Styr could not confirm delivery of your answer.";
/// Kinds of pictures that go both ways.
pub const PICTURES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const LONG_NAME: usize = 4096;
const LONG_TEXT: usize = 20_000;
const LONG_OUTPUT: usize = 12_000;
/// Finished messages still remembered while the engine is not known to have read a reply sent before them.
const FINISHED_KEPT: usize = 32;
/// Tool IDs remembered because a turn ended before their result. Far more than one engine leaves behind.
const OWED_KEPT: usize = 4096;
/// Rows of one thread that may wait for a disk that refuses them, and their bytes. Beyond either the agent is stopped.
const WAITING_ROWS: usize = 1000;
const WAITING_BYTES: usize = 32 * 1024 * 1024;
/// How many of them an ordinary save of the thread finds refused before it leaves the rest for `save_again`.
const REFUSED_IN_PASSING: usize = 4;

/// The latest reply under one request ID, from the user or from Styr itself. Only the engine knows when it has read it.
struct Reply {
    /// The engine cancelled something under this ID after a reply, so it may never have taken that reply as read.
    cancelled: bool,
    /// Its place among the replies to this engine.
    number: u64,
}

/// Tools running under one engine ID. Normally one. A result names only the ID, so once a second has joined, nobody can say
/// whose any of the results is.
#[derive(Default)]
struct ToolUse {
    /// The rows shown for them. A question or a plan has a card instead.
    rows: Vec<i64>,
    /// Results still to come.
    waiting: usize,
    /// A result under this ID can belong to another command: one of these, or an earlier one whose result never came.
    shared: bool,
}

/// Results the engine still owes, by its tool ID. A turn can end without them, and one that comes late names only the ID, so it could
/// pass for the result of the next command. Only hashes of the IDs are kept, and at most `OWED_KEPT`.
#[derive(Default)]
struct Owed {
    results: HashMap<u64, usize>,
    /// Some had no room. From then on no result of this engine proves anything.
    full: bool,
}

impl Owed {
    fn stamp(&self, tool: &str) -> u64 {
        self.results.hasher().hash_one(tool)
    }

    fn has(&self, tool: &str) -> bool {
        self.results.contains_key(&self.stamp(tool))
    }

    fn add(&mut self, tool: &str, results: usize) {
        let stamp = self.stamp(tool);
        if results == 0 {
            return;
        }
        if self.results.len() >= OWED_KEPT && !self.results.contains_key(&stamp) {
            self.full = true;
            return;
        }
        *self.results.entry(stamp).or_default() += results;
    }

    /// One of them came.
    fn settle(&mut self, tool: &str) {
        let stamp = self.stamp(tool);
        if let Some(left) = self.results.get_mut(&stamp) {
            *left -= 1;
            if *left == 0 {
                self.results.remove(&stamp);
            }
        }
    }
}

/// A row SQLite refused, as the windows have it. It is saved in its right place as soon as SQLite takes it again.
struct Waiting {
    item: Item,
    /// Not on disk at all. Otherwise the disk has an older one.
    new: bool,
    /// Tells of an answer that may be unread. The thread keeps its marker on disk until this is saved.
    warning: bool,
    bytes: usize,
}

/// One thread while the server runs.
pub struct Live {
    pub thread: Thread,
    /// Counts the messages about this thread.
    rev: u64,
    proc: Option<Proc>,
    // Outlives the agent if it leaves a worker in the copy.
    #[cfg(windows)]
    copy_job: Option<Arc<crate::copy_job::CopyJob>>,
    /// Which start of the engine this is; what an older one still says is ignored.
    run: u64,
    /// Items still changing. Newer here than on disk and in `waiting`.
    open: HashMap<i64, Item>,
    /// The text now being written, and when it was last saved.
    writing: Option<(i64, i64)>,
    /// By the engine's tool ID. Rows have an ID of their own, since the engine can use one again.
    tools: HashMap<String, ToolUse>,
    /// Fingerprints only. The same engine can replay output across turns, even after a later use of the ID.
    results: HashSet<u64>,
    /// What this engine still owes from before the tools above.
    owed: Owed,
    /// Open item IDs by engine request ID. Only Styr decision IDs go to windows.
    asks: HashMap<String, i64>,
    /// Those of them with an answer on its way to the engine.
    answering: HashMap<i64, Arc<Answer>>,
    /// What this engine has been told under each request ID. Kept when the ID is used again: without a receipt from the
    /// engine, a later cancellation can still mean that an earlier reply is unread.
    replies: HashMap<String, Reply>,
    /// The number of the latest reply.
    replied: u64,
    /// The number of the latest answer given between two turns that the engine is not known to have, or 0.
    /// A nonzero value is also recorded on disk as `Thread::answer_unconfirmed`.
    unconfirmed: u64,
    /// Messages the engine is not known to have, by uuid, with the latest reply sent before each. It reads in order, so
    /// having the message means having those replies.
    after_reply: HashMap<String, u64>,
    /// Those of them the engine has finished with all the same, oldest first. See `forget_finished`.
    finished: VecDeque<String>,
    /// Messages the engine has not finished with, by uuid.
    sent: HashMap<String, i64>,
    /// Every row whose last save was refused, by its number. See `save_waiting`.
    waiting: BTreeMap<i64, Waiting>,
    /// The last save of `thread` failed, so the disk has an older one. `save_again` tries again.
    thread_unsaved: bool,
    /// Do not forward these to a replacement engine. Only withdraw can delete them.
    withdrawn: HashSet<String>,
    /// Messages that a stop gives back although the engine may already have begun with them. Then that turn is stopped too.
    halted: HashSet<String>,
    /// The interrupt for those was held back, since it could have hit the message the user chose to have read.
    interrupt_later: bool,
    /// Messages for the next engine, since this one had to be ended before it read them. A stop empties this.
    next: VecDeque<String>,
    background: Background,
    /// A turn the agent begins by itself before this is stopped at once: the user has just stopped all it had running.
    quiet_until: i64,
    /// An engine let go of, for as long as it may take to end what it runs. Dropping this ends it now.
    retiring: Option<oneshot::Sender<()>>,
    /// The last thing Claude Code wanted the user to know. It can say the same at every attempt.
    told: String,
    turn: Option<i64>,
    /// An engine turn outlives individual command completions until its result arrives.
    engine_started: bool,
    /// The message that started the turn, and the newest item.
    first: i64,
    last: i64,
    /// Messages the agent never read, to be shown after the turn that left them.
    left: Vec<Item>,
    /// Since when it waits for the user, and how long it did before in this turn.
    asked_at: Option<i64>,
    waited: i64,
    /// The last whole text it wrote.
    said: String,
    stopping: bool,
    /// Counts the stops, so the clock of one never ends a later one.
    stops: u64,
    /// The engine runs with a choice the user took back. It is started anew as soon as it rests.
    stale: bool,
    /// Stopped only to read what the user wrote meanwhile.
    read_now: bool,
    /// The way the engine ended proves which messages it read. Over SSH it seldom does.
    certain: bool,
    /// Uncertain messages sent again with a yes, by uuid, until they are read. An earlier one may have been read, so they are never just unread.
    repeats: HashSet<String>,
    /// How much the engine has said since `unfinished` was last measured.
    heard: usize,
    /// Last sign of use, for `IDLE_STOP`.
    used: i64,
    /// Started ahead of its first message. Nobody sees it and nothing is saved until then.
    spare: bool,
}

impl Live {
    /// A failed spawn also leaves a planned copy. Never adopt the project now at that path.
    fn copy_project(&self) -> Result<&str> {
        self.thread.project.as_deref().context(
            "Nothing was sent. Styr cannot be sure this is the original project. Check the folder and any earlier work in \
             .claude/worktrees, then start a new thread.",
        )
    }

    /// Its engine is gone. True when that ended something the user could see.
    fn forget_background(&mut self) -> bool {
        self.background = Background::default();
        self.told.clear();
        self.background_stopped();
        !std::mem::take(&mut self.thread.background).is_empty()
    }

    /// Nothing is left to stop between two turns, so the thread no longer says that it is stopping.
    fn background_stopped(&mut self) -> bool {
        let said = self.turn.is_none() && self.thread.activity.as_ref().is_some_and(|a| a.phase == "stopping");
        if said {
            self.thread.activity = None;
        }
        said
    }

    /// What to call a message that the engine did not get.
    fn unread_status(&mut self, uuid: &str) -> &'static str {
        if self.repeats.remove(uuid) { "uncertain" } else { "failed" }
    }

    /// Resolve a window decision only among this thread's open requests, under the thread lock.
    fn decision(&self, decision: &str) -> Option<(String, i64)> {
        self.asks.iter().find_map(|(engine_id, &id)| {
            let Body::Ask { request, status, .. } = &self.open.get(&id)?.body else { return None };
            (request == decision && status == "open").then(|| (engine_id.clone(), id))
        })
    }

    /// Remembers a row that SQLite refused.
    fn wait(&mut self, item: Item, new: bool, warning: bool) {
        let bytes = serde_json::to_string(&item).map_or(0, |data| data.len());
        self.waiting.insert(item.id, Waiting { item, new, warning, bytes });
    }

    fn too_much_waits(&self) -> bool {
        self.waiting.len() >= WAITING_ROWS || self.waiting.values().map(|row| row.bytes).sum::<usize>() >= WAITING_BYTES
    }

    /// About how much memory everything the engine has not finished takes.
    fn unfinished(&self) -> usize {
        let rows = self.open.values().map(|item| item.body.size());
        let names = self.tools.keys().chain(self.asks.keys()).chain(self.replies.keys()).chain(self.background.ids());
        rows.chain(names.map(|name| name.len() + 200)).sum()
    }

    /// Whether there is room for one more line, this long. Measured seldom, since most of what is said is finished at once.
    fn has_room(&mut self, line: usize) -> bool {
        self.heard += line;
        if self.heard <= UNFINISHED {
            return true;
        }
        self.heard = 0;
        self.unfinished() <= UNFINISHED
    }

    /// Messages to review that the disk does not know as such yet.
    fn unsent_waiting(&self) -> usize {
        let review = |row: &&Waiting| matches!(&row.item.body, Body::User { status, .. } if status == "failed" || status == "uncertain");
        self.waiting.values().filter(review).count()
    }

    /// The engine closed its input. It may finish what it is doing, unless a message was still on its way to it: that one would
    /// wait forever, so then the engine is ended, and `on_gone` gives the message back.
    fn end_if_unheard(&self) {
        let sending = |id| matches!(self.open.get(id).map(|item| &item.body), Some(Body::User { status, .. }) if status == "sending");
        if let Some(proc) = self.proc.as_ref().filter(|_| self.sent.values().any(sending)) {
            proc.kill();
        }
    }

    // A read message may still await its completion event when the turn ends.
    fn first_pending_message(&self) -> Option<i64> {
        self.sent.values().copied().filter(|id| {
            matches!(self.open.get(id).map(|item| &item.body), Some(Body::User { status, .. }) if status == "sending" || status == "queued")
        }).min()
    }

    /// Takes back every answer the engine has not got yet. One already whole in its input is left to `settle`.
    /// True when the engine has the beginning of one, so nothing more can be said to it.
    fn take_back_answers(&mut self) -> bool {
        let mut torn = false;
        self.answering.retain(|_, answer| {
            let was = answer.take_back();
            if self.stopping && was == Stage::Waiting {
                answer.failure.get_or_init(|| "The agent was stopped before it got your answer.");
            }
            torn |= was == Stage::Begun;
            was == Stage::Written
        });
        torn
    }

    fn remember_reply(&mut self, request: &str) {
        self.replied += 1;
        let cancelled = self.replies.get(request).is_some_and(|r| r.cancelled);
        self.replies.insert(request.into(), Reply { cancelled, number: self.replied });
    }

    /// The engine has this message, and so every reply that was sent before it. Their IDs are free again.
    fn has_message(&mut self, uuid: &str) {
        if let Some(read) = self.after_reply.remove(uuid) {
            self.replies.retain(|_, reply| reply.number > read);
            if read >= self.unconfirmed {
                self.unconfirmed = 0;
                self.thread.answer_unconfirmed = false;
            }
            self.forget_finished();
        }
    }

    /// The engine is done with this message. That alone is no receipt for the replies before it, but one can still come late.
    fn finished_message(&mut self, uuid: &str) {
        if self.after_reply.contains_key(uuid) && !self.finished.iter().any(|known| known == uuid) {
            self.finished.push_back(uuid.into());
            self.forget_finished();
        }
    }

    /// Keeps a finished message only while a late receipt for it could free an ID, and only the newest of them, which tell
    /// the most. Forgetting one never frees an ID: the reply stays remembered until the engine has a later message.
    fn forget_finished(&mut self) {
        let oldest = self.replies.values().map(|reply| reply.number).min();
        let after_reply = &mut self.after_reply;
        self.finished.retain(|uuid| {
            let useful = after_reply.get(uuid).is_some_and(|read| oldest.is_some_and(|number| number <= *read));
            if !useful {
                after_reply.remove(uuid);
            }
            useful
        });
        while self.finished.len() > FINISHED_KEPT {
            if let Some(uuid) = self.finished.pop_front() {
                self.after_reply.remove(&uuid);
            }
        }
    }

    /// Styr's own reply to a request nobody will answer. The engine reads it like the user's, so it is remembered like one.
    fn reply(&mut self, request: &str, message: Value) {
        if let Some(proc) = &self.proc {
            proc.send(message);
            self.remember_reply(request);
        }
    }

    fn new(thread: Thread) -> Self {
        Self {
            thread,
            rev: 0,
            proc: None,
            #[cfg(windows)]
            copy_job: None,
            run: 0,
            open: HashMap::new(),
            writing: None,
            tools: HashMap::new(),
            results: HashSet::new(),
            owed: Owed::default(),
            asks: HashMap::new(),
            answering: HashMap::new(),
            replies: HashMap::new(),
            replied: 0,
            unconfirmed: 0,
            after_reply: HashMap::new(),
            finished: VecDeque::new(),
            sent: HashMap::new(),
            waiting: BTreeMap::new(),
            thread_unsaved: false,
            withdrawn: HashSet::new(),
            halted: HashSet::new(),
            interrupt_later: false,
            next: VecDeque::new(),
            background: Background::default(),
            quiet_until: 0,
            retiring: None,
            told: String::new(),
            turn: None,
            engine_started: false,
            first: 0,
            last: 0,
            left: vec![],
            asked_at: None,
            waited: 0,
            said: String::new(),
            stopping: false,
            stops: 0,
            stale: false,
            read_now: false,
            certain: false,
            repeats: HashSet::new(),
            heard: 0,
            used: now(),
            spare: false,
        }
    }
}

/// The output of every tool that shared an ID. The window hides output under 200 characters from a stopped tool.
const SHARED_TOOL: &str = "The agent used the same ID for overlapping tool requests, so Styr cannot tell which result belongs to \
                           which command. This one may have finished, failed, been refused or never run. Check what it did before \
                           relying on it.";
const SHARED_TOOL_NOTE: &str = "The agent used the same ID for overlapping tool requests. Styr \
                                cannot tell which result belongs to which command. Check what ran before continuing.";

/// How much an agent may have unfinished at once: replies, tools and questions. Styr keeps all of it in memory.
const UNFINISHED: usize = 16 * 1024 * 1024;
const TOO_MUCH_UNFINISHED: &str = "The agent left more unfinished than Styr can keep in memory, so Styr stopped the agent.";
/// How much news may wait for a window that does not read it.
const NEWS: usize = 64 * 1024 * 1024;
const UNSAVABLE: &str = "Styr cannot save this thread, so the agent was stopped. Check that the disk has free space and that Styr may write to \
                         it.";

const MISSING_PICTURE: &str = "A tool gave the agent a picture that Styr could not save, so it is not shown here.";

const UNREADABLE: &str = "Styr cannot read the thread history. The thread is still here. Restore its history before continuing.";

const ANSWER_AT_CRASH: &str = "The agent ended. Styr cannot tell if it got your answer and will not send it again. Check what ran before \
                               continuing.";
const INTERRUPTED: &str = "Styr restarted while the agent was working. Type \"continue\" to resume.";
const LOCAL_ANSWER_AT_RESTART: &str = "Styr restarted after you answered the local agent. Styr cannot tell if it got your answer and will not \
                                      send it again. Check what ran before continuing.";
const SSH_ANSWER_AT_STOP: &str = "The SSH connection closed during Stop. Styr cannot tell if the agent got your answer and will not \
                                  send it again. Check what ran on the remote computer before continuing.";
const ANSWER_AT_RESTART: &str = "The SSH connection closed when Styr restarted. Styr cannot tell if the agent got your answer and will not \
                                 send it again. Check what ran on the remote computer before continuing.";

/// Said to the agent, which is the one that can tell the user: a note about it could not be saved either.
const UNSAVED_REQUEST: &str = "Styr could not save this request, so it was refused without asking the user. \
                               Do not try it another way. Tell the user that Styr could not save it.";

pub struct Threads {
    pub store: Store,
    lives: StdMutex<HashMap<String, Arc<Mutex<Live>>>>,
    /// Shutdown has begun, for good. Set under `lives`; see `list_live` and `still_open`.
    closing: AtomicBool,
    /// Listed but never run or modified. Retry normal recovery on the next startup after repair.
    unreadable: HashMap<String, Thread>,
    tx: broadcast::Sender<String>,
    /// How long each message is that some window has not read yet, oldest first.
    unread: StdMutex<VecDeque<usize>>,
    /// Counts the times that was too much. Every window then reads all of it again.
    pub(crate) behind: watch::Sender<u64>,
    runs: AtomicU64,
    /// The thread started ahead, by id.
    spare: StdMutex<Option<String>>,
    /// Held from looking for a first message until it is saved, so the same one at once waits for its answer instead of
    /// taking the agent started ahead or being refused.
    beginning: Mutex<()>,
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
        let mut unreadable = HashMap::new();
        // Older servers saved more than this one does. If it fails, the next start tries again.
        saved(store.tidy());
        let mut threads = store.threads()?;
        let mut interrupted = store.threads_with_open_questions()?;
        let working = |t: &&Thread| matches!(t.state, State::Working | State::NeedsYou) || !t.background.is_empty();
        interrupted.extend(threads.iter().filter(working).map(|t| t.id.clone()));
        // A later message or another open question can interrupt work while a previous answer is still in doubt.
        let mut recover = interrupted.clone();
        recover.extend(threads.iter().filter(|t| t.answer_unconfirmed).map(|t| t.id.clone()));
        store.recover_pending(&mut threads, &recover)?;
        for mut thread in threads {
            if recover.contains(&thread.id) {
                thread.state = State::Failed;
                thread.activity = None;
                let left_running = !std::mem::take(&mut thread.background).is_empty();
                thread.wants = None;
                thread.unread = true;
                if interrupted.contains(&thread.id) {
                    // An error from an earlier turn is not why this work ended.
                    thread.error = None;
                }
                let answered = std::mem::take(&mut thread.answer_unconfirmed);
                let items = match store.items(&thread.id) {
                    Ok(items) => items,
                    Err(error) if error.is::<serde_json::Error>() => {
                        // Keep the interrupted state on disk. A partial history must never be treated as complete.
                        thread.error = Some(UNREADABLE.into());
                        unreadable.insert(thread.id.clone(), thread);
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let closed = items.into_iter().filter_map(|mut item| {
                    if let Body::User { status, .. } = &mut item.body {
                        if !matches!(status.as_str(), "sending" | "queued") {
                            return None;
                        }
                        *status = "uncertain".into();
                        return Some(item);
                    }
                    close(&mut item.body, "gone").then_some(item)
                });
                let also = if left_running { " Commands it started in the background may still be running." } else { "" };
                let text = if answered {
                    let warning = if thread.cwd.starts_with("ssh://") { ANSWER_AT_RESTART } else { LOCAL_ANSWER_AT_RESTART };
                    if interrupted.contains(&thread.id) { format!("Work was interrupted. {warning}{also}") } else { warning.to_string() }
                } else {
                    format!("{INTERRUPTED}{also}")
                };
                store.recover_interrupted(&mut thread, closed, Item { id: 0, ts: now(), body: Body::Note { text } })?;
            }
            lives.insert(thread.id.clone(), Arc::new(Mutex::new(Live::new(thread))));
        }
        let hub = Arc::new(Self {
            store,
            lives: StdMutex::new(lives),
            closing: AtomicBool::new(false),
            unreadable,
            tx: broadcast::channel(4096).0,
            unread: StdMutex::default(),
            behind: watch::channel(0).0,
            runs: AtomicU64::new(0),
            spare: StdMutex::new(None),
            beginning: Mutex::new(()),
            engine: StdMutex::new(Value::Null),
            limit: StdMutex::new(Value::Null),
        });
        let tidy = Arc::downgrade(&hub);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let Some(hub) = tidy.upgrade() else { return };
                hub.stop_idle(IDLE_STOP).await;
                hub.follow_checks().await;
            }
        });
        Ok(hub)
    }

    pub fn listen(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }

    fn say(&self, message: Value) {
        let message = message.to_string();
        let mut unread = held(&self.unread);
        unread.push_back(message.len());
        // Nobody listening is fine: the window reads everything when it opens.
        self.tx.send(message).ok();
        while unread.len() > self.tx.len() {
            unread.pop_front();
        }
        if unread.iter().sum::<usize>() > NEWS {
            // The queue is let go of when the windows that hold it are.
            self.behind.send_modify(|times| *times += 1);
        }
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
        if self.unreadable.contains_key(id) {
            bail!(UNREADABLE);
        }
        held(&self.lives).get(id).cloned().context("Thread not found.")
    }

    /// Lists a thread, unless shutdown has begun. Under the same lock as `shut_down` takes its list, so no thread is missed.
    fn list_live(&self, id: &str, live: &Arc<Mutex<Live>>) -> Result<()> {
        let mut lives = held(&self.lives);
        self.still_open()?;
        lives.insert(id.into(), live.clone());
        Ok(())
    }

    /// Asked with the thread locked, before anything is saved for or sent to an agent. Shutdown takes the same lock later, so
    /// what gets through here is stopped and saved, and what comes after is turned away.
    fn still_open(&self) -> Result<()> {
        if self.closing.load(Ordering::SeqCst) {
            bail!("Styr is closing. Send this again when it has started.");
        }
        Ok(())
    }

    pub async fn list(&self) -> Vec<Thread> {
        let all: Vec<_> = held(&self.lives).values().cloned().collect();
        let mut out = Vec::with_capacity(all.len() + self.unreadable.len());
        out.extend(self.unreadable.values().cloned());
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
        Ok((live.rev, self.items(&live)?))
    }

    /// What was said in a thread, as the windows have been told it. The disk can have less.
    fn items(&self, live: &Live) -> Result<Vec<Item>> {
        let mut items = self.store.items(&live.thread.id)?;
        let newest = |id: &i64| live.open.get(id).or_else(|| live.waiting.get(id).map(|row| &row.item));
        for item in &mut items {
            if let Some(newer) = newest(&item.id) {
                *item = newer.clone();
                continue;
            }
            // Nothing changes it any more. Its end was never saved, since the server ended while SQLite still refused it.
            match &mut item.body {
                Body::Text { done, .. } => *done = true,
                Body::Tool { status, inside, .. } if status == "running" => {
                    *status = "stopped".into();
                    *inside = None;
                }
                _ => {}
            }
        }
        let shown = |id: &&i64| live.waiting[*id].new && !shown_when_saved(&live.waiting[*id].item);
        let new: Vec<_> = live.waiting.keys().filter(shown).filter(|id| items.binary_search_by_key(*id, |i| i.id).is_err()).collect();
        if !new.is_empty() {
            items.extend(new.into_iter().filter_map(newest).cloned());
            items.sort_by_key(|item| item.id);
        }
        Ok(items)
    }

    /// How many messages the user has to review.
    fn unsent(&self, live: &Live) -> usize {
        self.store.unsent(&live.thread.id).map_or(live.thread.unsent, |saved| saved + live.unsent_waiting())
    }

    /// Every save of a listed thread goes through here, so a failed one is remembered and the next takes all that is newer too.
    /// The rows that wait are saved first, so that a disk that works again has all of the thread.
    fn save_thread(&self, live: &mut Live) -> Result<()> {
        self.save_waiting(live, REFUSED_IN_PASSING);
        self.save_only_thread(live)
    }

    fn save_only_thread(&self, live: &mut Live) -> Result<()> {
        let result = if live.waiting.values().any(|row| row.warning) {
            self.store.save_thread(&Thread { answer_unconfirmed: true, ..live.thread.clone() })
        } else {
            self.store.save_thread(&live.thread)
        };
        live.thread_unsaved = result.is_err();
        result
    }

    /// Tries once more to save what SQLite refused, oldest first and as it is now. Each row has had its number all along, so it is
    /// never there twice or in the wrong place, and one that is refused on its own does not hold up the others. When the disk
    /// refuses everything, one attempt is enough. Otherwise it gives up after `refusals`.
    fn save_waiting(&self, live: &mut Live, refusals: usize) {
        let mut refused = 0;
        for id in live.waiting.keys().copied().collect::<Vec<_>>() {
            let Some(row) = live.waiting.remove(&id) else { continue };
            let item = live.open.get(&id).cloned().unwrap_or(row.item);
            let Err(e) = self.save_row(live, &item, row.new, row.warning) else {
                if row.new && shown_when_saved(&item) {
                    if live.last > id {
                        // The windows would put it last. Without a number they notice that they missed something, and read again.
                        live.rev += 1;
                    }
                    self.announce(live, &item);
                }
                continue;
            };
            live.wait(item, row.new, row.warning);
            let only_this = Store::refused_only_this(&e);
            refused += 1;
            if refused == 1 {
                saved(Err(e));
            }
            if !only_this || refused == refusals {
                return;
            }
        }
    }

    fn save_row(&self, live: &Live, item: &Item, new: bool, warning: bool) -> Result<()> {
        match (new, warning) {
            (_, true) => self.store.save_warning(&live.thread.id, item, !live.waiting.values().any(|row| row.warning)),
            (true, false) => self.store.save_numbered(&live.thread.id, item),
            (false, false) => self.store.save_item(item),
        }
    }

    /// Tries again when anything about the thread could not be saved: when the agent is done with a message, when a turn ends, about
    /// once a minute and at an orderly shutdown. The windows know it all already.
    fn save_again(&self, live: &mut Live) {
        if !live.spare && (live.thread_unsaved || !live.waiting.is_empty()) {
            self.save_waiting(live, usize::MAX);
            saved(self.save_only_thread(live));
        }
    }

    /// Saves what has become of a row, or remembers it until SQLite takes it.
    fn keep(&self, live: &mut Live, item: &Item) {
        let (new, warning) = live.waiting.remove(&item.id).map_or((false, false), |row| (row.new, row.warning));
        if let Err(e) = self.save_row(live, item, new, warning) {
            saved(Err(e));
            live.wait(item.clone(), new, warning);
        }
    }

    /// Nothing more is taken in for a thread that has more waiting than Styr can keep in memory.
    fn can_save(&self, live: &mut Live) -> Result<()> {
        if live.too_much_waits() {
            self.save_again(live);
        }
        if live.too_much_waits() {
            bail!("Styr cannot save this thread, so nothing was sent. Check that the disk has free space, then try again.");
        }
        Ok(())
    }

    /// Tells that an answer may not have been read. Until that is on disk, a restart must still be able to tell it.
    fn warn(&self, live: &mut Live, text: &str) {
        let item = Item { id: self.store.number(), ts: now(), body: Body::Note { text: text.into() } };
        if let Err(e) = self.save_row(live, &item, true, true) {
            saved(Err(e));
            live.wait(item.clone(), true, true);
        }
        // From here on the warning stands for it, and is told once.
        live.unconfirmed = 0;
        live.thread.answer_unconfirmed = false;
        self.announce(live, &item);
    }

    fn changed(&self, live: &mut Live) {
        if live.spare {
            return;
        }
        saved(self.save_thread(live));
        let thread = json!(live.thread);
        self.say_in(live, json!({ "t": "thread", "data": thread }));
    }

    /// Saves what has become of a row and tells the windows.
    fn put(&self, live: &mut Live, item: &Item) {
        self.keep(live, item);
        self.say_in(live, json!({ "t": "item", "item": item }));
    }

    /// Adds a row last in the thread. It has its own number also when SQLite refuses it, so nothing is taken for something else.
    fn add(&self, live: &mut Live, body: Body) -> Item {
        let mut item = Item { id: 0, ts: now(), body };
        let result = self.store.add_item(&live.thread.id, &mut item);
        let kept = result.is_ok();
        saved(result);
        if !kept {
            item.id = self.store.number();
            live.wait(item.clone(), true, false);
        }
        if kept || !shown_when_saved(&item) {
            self.announce(live, &item);
        }
        item
    }

    fn announce(&self, live: &mut Live, item: &Item) {
        live.last = live.last.max(item.id);
        self.say_in(live, json!({ "t": "item", "item": item }));
    }

    /// Shows a message where the agent read it, or after the turn that never did, instead of where it was written.
    /// When that cannot be saved it stays where it was: a message in the wrong place is better than none.
    fn move_down(&self, live: &mut Live, item: Item) -> Item {
        live.open.remove(&item.id);
        let moved = match self.store.move_last(&live.thread.id, &Item { ts: now(), ..item.clone() }) {
            Ok(moved) => moved,
            Err(e) => {
                saved(Err(e));
                return item;
            }
        };
        live.waiting.remove(&item.id);
        // Told only now, when both are true on disk.
        self.say_in(live, json!({ "t": "drop", "id": item.id }));
        self.announce(live, &moved);
        moved
    }

    /// Changes an open item, saves it and shows it. It stays open only while `keep`. Otherwise it is given back as it became.
    fn edit(&self, live: &mut Live, id: i64, keep: bool, change: impl FnOnce(&mut Body)) -> Option<Item> {
        let mut item = live.open.remove(&id)?;
        change(&mut item.body);
        self.put(live, &item);
        if keep {
            live.open.insert(id, item);
            return None;
        }
        Some(item)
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

    pub fn trusts(&self, folder: &str) -> Result<bool> {
        if crate::ssh::parse(folder)?.is_some() {
            return Ok(self.store.trusted()?.iter().any(|entry| entry == folder));
        }
        let folder = trust::name(folder).with_context(|| format!("Folder not found: {folder}"))?;
        Ok(trust::covers(&self.store.trusted()?, &folder) || trust::covers(&trust::by_claude(), &folder))
    }

    pub fn trust(&self, folder: &str) -> Result<()> {
        if crate::ssh::parse(folder)?.is_some() {
            return self.store.trust(folder);
        }
        self.store.trust(&trust::name(folder).with_context(|| format!("Folder not found: {folder}"))?)
    }

    fn new_live(&self, cwd: &str, model: Option<String>, mode: Option<String>) -> Result<Live> {
        crate::ssh::check_folder(cwd)?;
        check_choice(model.as_deref(), mode.as_deref())?;
        if !self.trusts(cwd)? {
            bail!("You have not marked this folder as trusted: {cwd}");
        }
        let ts = now();
        Ok(Live::new(Thread {
            id: uuid::Uuid::now_v7().to_string(),
            title: String::new(),
            cwd: cwd.into(),
            copy: false,
            copying: None,
            project: None,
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
            error: None,
            question: None,
            asked: false,
            unsent: 0,
            answer_unconfirmed: false,
            background: vec![],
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
        self.list_live(&id, &live)?;
        let mut l = live.lock().await;
        self.still_open()?;
        self.ensure(&mut l).await?;
        drop(l);
        *held(&self.spare) = Some(id);
        Ok(())
    }

    /// A new thread without a message.
    pub async fn create(
        self: &Arc<Self>,
        cwd: &str,
        model: Option<String>,
        mode: Option<String>,
        copy: bool,
        title: &str,
    ) -> Result<Thread> {
        let mut live = self.new_thread(cwd, model, mode, copy, title).await?;
        self.changed(&mut live);
        Ok(live.thread.clone())
    }

    /// A new thread and its first message, saved together before anyone sees them. Gives the thread's id. The same message
    /// once more gives the thread it already went to, and starts nothing. That holds also when the folder has moved or the
    /// server is closing, since only new work needs either.
    #[allow(clippy::too_many_arguments)]
    pub async fn begin(
        self: &Arc<Self>,
        cwd: &str,
        model: Option<String>,
        mode: Option<String>,
        copy: bool,
        uuid: &str,
        text: &str,
        images: Vec<Image>,
    ) -> Result<String> {
        check_message(uuid, text, &images)?;
        // A saved retry need not wait for an unrelated start. Only contention costs an extra
        // lookup: after waiting, check again in case the previous holder saved this UUID.
        let beginning = match self.beginning.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                if let Some(thread) = self.store.thread_of_message(uuid, text, &images)? {
                    return Ok(thread);
                }
                self.beginning.lock().await
            }
        };
        if let Some(thread) = self.store.thread_of_message(uuid, text, &images)? {
            return Ok(thread);
        }
        let mut live = self.new_thread(cwd, model, mode, copy, text).await?;
        // Locked from here on, so shutdown either comes before all of it or finds the message saved.
        let mut item = sending(uuid, text);
        match self.store.take_first_message(&live.thread, &mut item, &images) {
            Ok(None) => {}
            other => {
                // Nobody has seen this one.
                live.spare = true;
                self.drop_engine(&mut live);
                held(&self.lives).remove(&live.thread.id);
                return other?.context("Thread not found.");
            }
        }
        drop(beginning);
        let thread = json!(live.thread);
        self.say_in(&mut live, json!({ "t": "thread", "data": thread }));
        self.deliver(&mut live, uuid, text, &images, item).await?;
        Ok(live.thread.id.clone())
    }

    /// Lists a new thread and keeps it locked. It is not saved or shown yet. With `copy` it gets a working copy of the
    /// folder, so it never meets another agent's changes.
    async fn new_thread(
        self: &Arc<Self>,
        cwd: &str,
        model: Option<String>,
        mode: Option<String>,
        copy: bool,
        title: &str,
    ) -> Result<OwnedMutexGuard<Live>> {
        if copy && !can_copy(cwd) {
            bail!("Styr cannot make a separate copy of this folder. Choose the root folder of a Git project with at least one commit.");
        }
        // The one started ahead stands in the folder itself.
        let ready = if copy { None } else { self.take_spare(cwd, &model, &mode).await };
        let live = match ready {
            Some(ready) => ready,
            None => Arc::new(Mutex::new(self.new_live(cwd, model, mode)?)),
        };
        let mut l = live.clone().lock_owned().await;
        self.list_live(&l.thread.id, &live)?;
        l.spare = false;
        l.thread.copy = copy;
        l.thread.copying = copy.then_some(Copying::Planned);
        l.thread.project = if copy { identity::of(cwd) } else { None };
        l.thread.title = title_of(title);
        l.thread.created = now();
        l.thread.updated = now();
        Ok(l)
    }

    /// Starts the engine when it is not running, so it is ready when the message comes.
    pub async fn warm(self: &Arc<Self>, id: &str) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        if crate::ssh::parse(&live.thread.cwd)?.is_some() {
            return Ok(());
        }
        self.still_open()?;
        if live.thread.copy {
            // Its start was cut off. Finding the copy again can take a while, and only a message is worth that.
            return Ok(());
        }
        self.can_save(&mut live)?;
        self.ensure(&mut live).await
    }

    async fn ensure(self: &Arc<Self>, live: &mut Live) -> Result<()> {
        live.used = now();
        if live.proc.is_some() {
            return Ok(());
        }
        let t = &live.thread;
        crate::ssh::check_folder(&t.cwd)?;
        copy::stays_inside(&t.cwd, t.copy)?;
        if !self.trusts(&t.cwd)? {
            bail!("Approve the folder in New thread before continuing.");
        }
        #[cfg(windows)]
        if let Some(job) = &live.copy_job {
            if !job.active().context("Styr could not verify that the separate copy is free.")? {
                live.copy_job = None;
            } else if live.thread.copy {
                bail!(
                    "The previous agent or its worker may still be running in the separate copy. Wait until it has ended and send again."
                );
            } else {
                // Keep the job open for its workers, but do not wait for them in a confirmed copy.
                job.wait_for_agent().await?;
            }
        }
        let copy = self.plan_copy(live).await?;
        let t = &live.thread;
        let run = self.runs.fetch_add(1, Ordering::Relaxed) + 1;
        let (hub, id) = (Arc::downgrade(self), t.id.clone());
        let start =
            Start { cwd: &t.cwd, model: t.model.as_deref(), mode: t.mode.as_deref(), resume: t.session.as_deref(), copy: copy.as_deref() };
        live.retiring = None;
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
                    Out::Line(line, length) => {
                        hub.on_line(&mut live, &line);
                        // It may have ended the engine itself.
                        if live.run == run && !live.has_room(length) {
                            hub.too_much(&mut live, TOO_MUCH_UNFINISHED);
                        }
                    }
                    Out::TooMuch(why) => hub.too_much(&mut live, why),
                    Out::Deaf => live.end_if_unheard(),
                    Out::Gone(code, why, certain) => {
                        live.certain = certain;
                        hub.on_gone(&mut live, code, why);
                    }
                }
            })
        });
        if copy.is_some() {
            live.thread.copying = match &proc {
                Ok(proc) => proc.pid.map_or(Some(Copying::Starting), |pid| Some(Copying::Started(pid))),
                Err(_) => Some(Copying::Planned),
            };
            // Unless this is saved, a restart finds only that something was started, and starts nothing.
            saved(self.save_thread(live));
        }
        let proc = proc?;
        #[cfg(windows)]
        if let Some(job) = &proc.copy_job {
            live.copy_job = Some(job.clone());
        }
        live.proc = Some(proc);
        live.results.clear();
        live.owed = Owed::default();
        live.unconfirmed = 0;
        live.thread.answer_unconfirmed = false;
        live.replies.clear();
        live.after_reply.clear();
        live.finished.clear();
        live.run = run;
        live.certain = false;
        live.stale = false;
        Ok(())
    }

    /// The name of the copy the engine is to make, if any. When an earlier start already made it, the thread moves there.
    async fn plan_copy(&self, live: &mut Live) -> Result<Option<String>> {
        if !live.thread.copy {
            return Ok(None);
        }
        let name = copy::name(&live.thread.id);
        if let Some(found) = copy::left(&live.thread.cwd, &name, live.thread.copying, live.copy_project()?).await? {
            // From disk, since their locks may be held. One that is put away has no agent.
            let others = self.store.threads()?;
            if others.iter().any(|t| t.id != live.thread.id && !t.archived && copy::inside(&t.cwd, &found)) {
                bail!(
                    "Nothing was started. Another thread already works in this thread's separate copy: {}. Go on there, or archive \
                     that thread and send again.",
                    found.display()
                );
            }
            live.thread.cwd = found.to_string_lossy().into();
            live.thread.copy = false;
            live.thread.copying = None;
            live.thread.project = None;
            let text = "Styr continues in the separate copy from the interrupted start. The agent may already have worked there.";
            self.add(live, Body::Note { text: text.into() });
            self.changed(live);
            return Ok(None);
        }
        // On disk before anything runs, so a copy never exists that nobody knows was asked for.
        let before = live.thread.copying.replace(Copying::Starting);
        if let Err(e) = self.save_thread(live) {
            live.thread.copying = before;
            return Err(e).context("Styr could not save that a separate copy is being made, so nothing was started.");
        }
        Ok(Some(name))
    }

    pub async fn send(self: &Arc<Self>, id: &str, uuid: &str, text: &str, images: Vec<Image>) -> Result<()> {
        check_message(uuid, text, &images)?;
        let live = self.get(id)?;
        let mut live = live.lock().await;
        self.still_open()?;
        self.can_save(&mut live)?;
        let mut item = sending(uuid, text);
        if !self.store.take_message(&live.thread.id, &mut item, &images)? {
            return Ok(());
        }
        self.deliver(&mut live, uuid, text, &images, item).await
    }

    /// The receipt and item have committed before either the window or the agent sees them.
    async fn deliver(self: &Arc<Self>, live: &mut Live, uuid: &str, text: &str, images: &[Image], item: Item) -> Result<()> {
        let mut content = vec![];
        for image in images {
            use base64::Engine;
            let data = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
            content.push(json!({ "type": "image", "source": { "type": "base64", "media_type": image.media, "data": data } }));
        }
        if !text.trim().is_empty() {
            content.push(json!({ "type": "text", "text": text }));
        }
        let item_id = item.id;
        self.announce(live, &item);
        // The user goes on, so what this leads to is wanted, also when the agent begins the turn.
        live.quiet_until = 0;
        live.open.insert(item_id, item);
        live.thread.updated = now();
        live.thread.question = None;
        live.thread.asked = false;
        live.thread.error = None;
        live.thread.archived = false;
        let cold = live.proc.is_none();
        if let Err(e) = self.ensure(live).await {
            let status = live.unread_status(uuid);
            self.edit(live, item_id, false, |b| set_status(b, status));
            self.add(live, Body::Turn { ms: 0, result: "failed".into(), error: Some(format!("{e:#}")) });
            live.thread.error = Some(clip_str(&format!("{e:#}"), 300));
            live.thread.unsent = self.unsent(live);
            live.thread.state = State::Failed;
            live.thread.activity = None;
            self.changed(live);
            return Ok(());
        }
        live.sent.insert(uuid.into(), item_id);
        if live.turn.is_none() {
            live.turn = Some(now());
            // One that already waited is read before this one.
            live.first = live.first_pending_message().unwrap_or(item_id);
            live.thread.activity = None;
            self.doing(live, if cold { "starting" } else { "waiting" }, None);
        } else {
            self.changed(live);
        }
        if let Some(proc) = &live.proc {
            proc.send(claude::user(uuid, content));
            live.after_reply.insert(uuid.into(), live.replied);
        }
        Ok(())
    }

    /// Restores a pending, failed or uncertain message to the window. This cannot undo work.
    pub async fn withdraw(&self, id: &str, uuid: &str) -> Result<()> {
        let thread = self.get(id)?;
        let mut live = thread.lock().await;
        if live.sent.contains_key(uuid) {
            // The engine reports cancellation first. Only the waiting request may delete
            // the failed message, so a failed DELETE can be returned to the caller.
            live.withdrawn.insert(uuid.into());
            cancel(&live, uuid);
            for _ in 0..60 {
                drop(live);
                tokio::time::sleep(Duration::from_millis(50)).await;
                live = thread.lock().await;
                if !live.sent.contains_key(uuid) {
                    break;
                }
            }
            if live.sent.contains_key(uuid) {
                bail!("The agent is not responding. Try again.");
            }
        }
        let (item, _) = self.recoverable(&live, uuid)?;
        let remaining = self.unsent(&live).saturating_sub(1);
        self.store.withdraw_message(id, uuid, item).context("Styr could not take back the message.")?;
        live.waiting.remove(&item);
        live.left.retain(|pending| pending.id != item);
        self.say_in(&mut live, json!({ "t": "drop", "id": item }));
        live.thread.unsent = remaining;
        self.changed(&mut live);
        Ok(())
    }

    /// Legacy callers have not confirmed a possible duplicate.
    pub async fn again(self: &Arc<Self>, id: &str, uuid: &str) -> Result<()> {
        self.retry(id, uuid, false).await
    }

    pub async fn retry(self: &Arc<Self>, id: &str, uuid: &str, confirm_uncertain: bool) -> Result<()> {
        let live = self.get(id)?;
        self.retry_in(&mut *live.lock().await, uuid, confirm_uncertain).await
    }

    async fn retry_in(self: &Arc<Self>, live: &mut Live, uuid: &str, confirm_uncertain: bool) -> Result<()> {
        let id = live.thread.id.clone();
        self.still_open()?;
        self.can_save(live)?;
        let (item, body) = self.recoverable(live, uuid)?;
        let Body::User { text, images, status, .. } = body else { bail!("Message not found.") };
        if status == "uncertain" && !confirm_uncertain {
            bail!("Delivery uncertain. Check the work before confirming a retry. The agent may already have read this message.");
        }
        if live.thread.copy {
            // Reject before replacing the original message and its receipt.
            copy::is_own(&live.thread.cwd, &copy::name(&id), live.copy_project()?)?;
        }
        let mut pictures = vec![];
        for &image in &images {
            let (media, bytes) = self.store.image(image)?.context("This image is no longer available.")?;
            pictures.push(Image { media, bytes });
        }
        let next = uuid::Uuid::new_v4().to_string();
        let body = Body::User { uuid: next.clone(), text: text.clone(), images, status: "sending".into() };
        let mut replacement = Item { id: 0, ts: now(), body };
        let unsent = self.store.retry_message(&id, item, uuid, &mut replacement)?;
        live.waiting.remove(&item);
        live.thread.unsent = unsent + live.unsent_waiting();
        if status == "uncertain" {
            live.repeats.insert(next.clone());
        }
        live.left.retain(|pending| pending.id != item);
        self.say_in(live, json!({ "t": "drop", "id": item }));
        self.deliver(live, &next, &text, &pictures, replacement).await
    }

    fn recoverable(&self, live: &Live, uuid: &str) -> Result<(i64, Body)> {
        for item in self.items(live)? {
            let Body::User { uuid: u, status, .. } = &item.body else { continue };
            if u == uuid {
                match status.as_str() {
                    "failed" | "uncertain" => return Ok((item.id, item.body)),
                    "read" => bail!("The agent has already read this message."),
                    _ => bail!("This message is still being sent."),
                }
            }
        }
        if self.store.resolution(&live.thread.id, uuid)?.1.is_some() {
            bail!("This message was retried. Check its current status in the thread.");
        }
        bail!("Message not found.")
    }

    /// Stops the turn. Messages it has not read are given back, or with `read` it goes on with them at once.
    /// With `decisions`, only while exactly those wait: a stop denies them all, and the user must have seen each one.
    pub async fn stop(self: &Arc<Self>, id: &str, read: bool, one: Option<&str>, decisions: Option<HashSet<i64>>) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        // Under the lock that adds and closes decisions, and before anything is stopped, denied or taken back.
        if decisions.is_some_and(|seen| seen != live.asks.values().copied().collect()) {
            bail!("The agent's questions have changed. Check what it waits for before you interrupt.");
        }
        self.stop_in(&mut live, read, one)
    }

    fn stop_in(self: &Arc<Self>, live: &mut Live, read: bool, one: Option<&str>) -> Result<()> {
        if !read {
            // An engine was just replaced to read these, and has not got them yet.
            live.next.retain(|uuid| Some(uuid.as_str()) == one);
        }
        if live.turn.is_none() && !live.asks.is_empty() {
            if live.asks.values().any(|item| live.answering.contains_key(item)) {
                // An answer is stuck on its way and could still arrive after a no. Ending the engine takes a moment, in which
                // it could read again.
                live.stopping = true;
                self.stop_engine(live, "stopped", None);
                return Ok(());
            }
            // Something it left running asked. There is no turn to stop, only a question to say no to.
            self.refuse_asks(live, "stopped");
            self.after_ask(live);
            if !read {
                self.halt_waiting(live, one);
            }
            return Ok(());
        }
        if live.turn.is_none() || live.stopping {
            // Already interrupted, or about to begin with what waits. This stop came later, so it counts, also for what was sent since.
            if !read {
                live.read_now = false;
                self.halt_waiting(live, one);
            }
            return Ok(());
        }
        self.begin_stop(live);
        live.read_now = read && !live.sent.is_empty();
        // The engine reads in order, so a yes still in line would run before it hears the stop.
        if live.take_back_answers() {
            self.replace_engine(live);
            tokio::spawn(self.clone().read_next(live.thread.id.clone()));
            return Ok(());
        }
        for (uuid, item) in &live.sent {
            let waits = !matches!(live.open.get(item).map(|i| &i.body), Some(Body::User { status, .. }) if status == "read");
            if waits && !read && Some(uuid.as_str()) != one {
                cancel(live, uuid);
            }
        }
        if let Some(proc) = &live.proc {
            proc.send(claude::control("stop", json!({ "subtype": "interrupt" })));
        }
        Ok(())
    }

    /// Ends what the agent left running, and the turn if it has begun one since. Only a window that shows the background work asks
    /// for this. A plain stop is about the turn and leaves commands running, as in Claude Code itself.
    pub async fn stop_background(self: &Arc<Self>, id: &str) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        self.stop_in(&mut live, false, None)?;
        // One that has just ended can wake the agent, which has then not heard of any turn to stop.
        live.quiet_until = now() + STOP_GRACE.as_millis() as i64;
        let Some(proc) = live.proc.as_ref().filter(|_| !live.background.is_empty()) else { return Ok(()) };
        let asked: Vec<String> = live.background.ids().cloned().collect();
        live.background.stop().for_each(|m| proc.send(m));
        if live.turn.is_none() {
            live.thread.activity = Some(Activity { phase: "stopping".into(), since: now(), tool: None });
            self.changed(&mut live);
        }
        // A message the user sent since then is not stopped for this. What did not stop still shows after it.
        self.replace_unless_done(&live, move |live| live.turn.is_none() && live.background.ids().any(|id| asked.contains(id)));
        Ok(())
    }

    /// Ends an engine that nobody waits for. What it runs in the background is not in its process group on every system, so it
    /// is asked to end that first. The next engine of the thread does not wait for it.
    fn retire_engine(&self, live: &mut Live) {
        if !live.background.is_empty() && !live.take_back_answers() {
            let read = |item: &i64| matches!(live.open.get(item).map(|i| &i.body), Some(Body::User { status, .. }) if status == "read");
            for (uuid, _) in live.sent.iter().filter(|(_, item)| !read(item)) {
                cancel(live, uuid);
            }
            if let Some(proc) = live.proc.take() {
                live.background.stop().for_each(|m| proc.send(m));
                // The user asked for it, so there is nothing to tell.
                live.forget_background();
                let (keep, let_go) = oneshot::channel::<()>();
                live.retiring = Some(keep);
                tokio::spawn(async move {
                    tokio::time::timeout(RETIRE_GRACE, let_go).await.ok();
                    proc.kill();
                });
            }
        }
        self.drop_engine(live);
    }

    /// The turn is to end, by itself or else with its engine.
    fn begin_stop(self: &Arc<Self>, live: &mut Live) {
        self.doing(live, "stopping", None);
        live.stopping = true;
        live.stops += 1;
        let stop = live.stops;
        self.replace_unless_done(live, move |live| live.stopping && live.stops == stop);
    }

    /// Gives back every message the engine has not read, except `one`. It may just have begun with the first of them, and then the
    /// interrupt ends that turn. See `halted`. While `one` is in line it could be the one the interrupt hits, so then it is not
    /// sent until one of the others is known to have begun.
    fn halt_waiting(self: &Arc<Self>, live: &mut Live, one: Option<&str>) {
        let read = |item: &i64| matches!(live.open.get(item).map(|i| &i.body), Some(Body::User { status, .. }) if status == "read");
        let unread = live.sent.iter().filter(|(uuid, item)| !read(item) && Some(uuid.as_str()) != one);
        let unread: Vec<String> = unread.map(|(uuid, _)| uuid.clone()).collect();
        let one_waits = one.and_then(|uuid| live.sent.get(uuid)).is_some_and(|item| !read(item));
        let Some(proc) = live.proc.as_ref().filter(|_| !unread.is_empty()) else { return };
        for uuid in &unread {
            cancel(live, uuid);
        }
        if !one_waits {
            proc.send(claude::control("stop", json!({ "subtype": "interrupt" })));
        }
        live.interrupt_later = one_waits;
        live.halted.extend(unread);
        self.replace_unless_done(live, |live| live.halted.iter().any(|uuid| live.sent.contains_key(uuid)));
    }

    /// Replaces the engine if it still has not stopped after a while.
    fn replace_unless_done(self: &Arc<Self>, live: &Live, waits: impl Fn(&Live) -> bool + Send + 'static) {
        let (hub, id, run) = (self.clone(), live.thread.id.clone(), live.run);
        tokio::spawn(async move {
            tokio::time::sleep(STOP_GRACE).await;
            let Ok(live) = hub.get(&id) else { return };
            let mut live = live.lock().await;
            if live.run != run || !waits(&live) {
                return;
            }
            // It did not stop by itself.
            hub.replace_engine(&mut live);
            drop(live);
            hub.read_next(id).await;
        });
    }

    /// Ends an engine that cannot be stopped, and its turn. What the user wanted read is left in `next`.
    fn replace_engine(self: &Arc<Self>, live: &mut Live) {
        let read = live.read_now;
        // Except what is being taken back. Chosen before the turn ends, which forgets that and lets `withdraw` finish.
        let kept = live.sent.iter().filter(|(uuid, _)| read && !live.withdrawn.contains(*uuid));
        let mut waiting: Vec<_> = kept.map(|(uuid, item)| (*item, uuid.clone())).collect();
        waiting.sort_unstable();
        live.next = waiting.into_iter().map(|(_, uuid)| uuid).collect();
        self.stop_engine(live, "stopped", None);
    }

    fn stop_engine(self: &Arc<Self>, live: &mut Live, result: &str, error: Option<String>) {
        self.drop_engine(live);
        // One that is whole in the input of an ended engine will read as given, although nobody knows if it was read.
        let on_its_way = live.asks.values().any(|item| live.answering.contains_key(item));
        live.thread.answer_unconfirmed |= on_its_way;
        // This stop discards the agent's exit event. Tell the user here if a local answer may still be in the pipe. Over SSH the
        // end of the turn does.
        if (on_its_way || live.unconfirmed > 0) && !live.thread.cwd.starts_with("ssh://") {
            self.warn(live, ANSWER_AT_CRASH);
        }
        self.end_turn(live, result, error);
    }

    async fn read_next(self: Arc<Self>, id: String) {
        let Ok(live) = self.get(&id) else { return };
        loop {
            // Under one lock, so a stop comes either before all of this message or after it.
            let mut live = live.lock().await;
            let Some(uuid) = live.next.pop_front() else { return };
            // Those it did read are not found, and stay as they are. So do those it may have read, until the user says yes.
            self.retry_in(&mut live, &uuid, false).await.ok();
        }
    }

    /// Says no to every open question, so nothing waits for an answer that will not come. `how` is `stopped` when the
    /// user stopped it, `gone` when the engine went away. An answer already on its way to a running engine is left to `settle`.
    fn refuse_asks(&self, live: &mut Live, how: &str) {
        for (request, item) in std::mem::take(&mut live.asks) {
            // Stop can retire the engine while a full write is waiting for settle to regain the lock.
            // Keep only that receipt after a stop. A missing engine alone never proves delivery.
            if live.answering.get(&item).is_some_and(|a| live.proc.is_some() || how == "stopped" && a.take_back() == Stage::Written) {
                live.asks.insert(request, item);
                continue;
            }
            live.reply(&request, claude::answer(&request, json!({ "behavior": "deny", "message": "The user stopped this." })));
            self.edit(live, item, false, |b| {
                close(b, how);
            });
        }
    }

    /// Ends the engine now. What it still says is ignored. Work it had left running is not lost without a word.
    fn drop_engine(&self, live: &mut Live) {
        self.end_engine(live);
        if live.forget_background() && !live.spare {
            self.add(live, Body::Note { text: BACKGROUND_LOST.into() });
        }
    }

    /// The same, but the thread still says what ran, so the next start of the server can tell.
    fn end_engine(&self, live: &mut Live) {
        // Retire queued decisions before the writer can resume while the process exits.
        live.take_back_answers();
        if let Some(proc) = live.proc.take() {
            proc.kill();
        }
        live.run = 0;
        live.background = Background::default();
        live.halted.clear();
    }

    /// Gives the engine the user's answer. It counts only when it is saved and has reached the engine. It is never sent twice.
    pub async fn answer(
        self: &Arc<Self>,
        id: &str,
        request: &str,
        choice: &str,
        message: Option<String>,
        answers: Option<Value>,
    ) -> Result<()> {
        let mut live = self.get(id)?.lock_owned().await;
        self.still_open()?;
        let Some((engine_id, item_id)) = live.decision(request) else { bail!("This question is closed.") };
        if live.stopping {
            // The stop went out first, so a yes would be kept for something that never ran. The end of the stop closes it.
            bail!("The agent is stopping. It no longer takes an answer.");
        }
        if live.answering.contains_key(&item_id) {
            bail!("Another answer is already on its way to the agent.");
        }
        let Some(mut chosen) = live.open.get(&item_id).cloned() else { bail!("This question is closed.") };
        let Body::Ask { what, input, rules, answer, .. } = &mut chosen.body else { bail!("This question is closed.") };
        let Some(proc) = &live.proc else { bail!("The agent is no longer waiting for an answer.") };
        let mut input = input.clone();
        let (status, response) = match (what.as_str(), choice) {
            ("question", "allow") => {
                input["answers"] = answers.clone().filter(Value::is_object).context("The answer is missing.")?;
                ("answered", json!({ "behavior": "allow", "updatedInput": input }))
            }
            (_, "allow") => ("allowed", json!({ "behavior": "allow", "updatedInput": input })),
            ("permission", "allow_thread") if !rules.is_empty() => {
                ("allowed", json!({ "behavior": "allow", "updatedInput": input, "updatedPermissions": rules }))
            }
            (_, "deny") => {
                let why = message.clone().filter(|m| !m.trim().is_empty());
                let said = why.unwrap_or_else(|| REFUSED.into());
                ("denied", json!({ "behavior": "deny", "message": said }))
            }
            _ => bail!("Unknown answer."),
        };
        *answer = Some(json!({ "choice": choice, "message": message, "answers": answers }));
        // Saved as chosen but still open: whatever happens next, a restart never finds a success that nobody confirmed.
        self.store.save_item(&chosen).context("Styr could not save your answer, so the agent has not got it. Try again.")?;
        let (answer, receipt) = proc.deliver(claude::answer(&engine_id, response));
        live.answering.insert(item_id, answer);
        // Whoever closes the question may do it before `settle`, and must not save over the choice with an older copy.
        live.open.insert(item_id, chosen);
        // On its own, so a window that goes away cannot leave the question half answered.
        tokio::spawn(self.clone().settle(live, engine_id, item_id, status, receipt))
            .await
            .context("Styr could not tell whether the agent got your answer.")?
    }

    /// Closes a question when its answer has reached the engine, or when it is known that it never will.
    async fn settle(
        self: Arc<Self>,
        mut live: OwnedMutexGuard<Live>,
        engine_id: String,
        item: i64,
        status: &'static str,
        mut receipt: oneshot::Receiver<()>,
    ) -> Result<()> {
        let run = live.run;
        let mut between = live.turn.is_none();
        let mine = live.answering.get(&item).cloned();
        let arrived = match tokio::time::timeout(ANSWER_HOLD, &mut receipt).await {
            Ok(receipt) => receipt.is_ok(),
            Err(_) => {
                // The engine is not reading. Stop, the list and everything else must get to the thread meanwhile.
                let thread = OwnedMutexGuard::mutex(&live).clone();
                drop(live);
                let arrived = receipt.await.is_ok();
                live = thread.lock_owned().await;
                arrived
            }
        };
        // The thread may already be on another turn. Only report a cause observed for this reply.
        let failure = mine.as_ref().and_then(|a| a.failure.get()).copied().unwrap_or(UNCONFIRMED);
        if !live.answering.get(&item).zip(mine.as_ref()).is_some_and(|(now, mine)| Arc::ptr_eq(now, mine)) {
            bail!(failure);
        }
        live.answering.remove(&item);
        if live.asks.get(&engine_id) != Some(&item) {
            bail!(failure);
        }
        live.asks.remove(&engine_id);
        between |= live.turn.is_none();
        let mut recorded = arrived;
        if arrived && live.run == run {
            // A cancellation may already have seen Written while we waited to regain the lock.
            live.remember_reply(&engine_id);
            if between {
                // In a turn, losing the engine fails the turn. Here nothing else would tell.
                recorded = self.mark_answer_unconfirmed(&mut live);
                if recorded {
                    live.unconfirmed = live.replied;
                }
            }
        }
        self.edit(&mut live, item, false, |b| {
            if let Body::Ask { status: s, .. } = b {
                *s = if recorded { status } else { "gone" }.into();
            }
        });
        self.after_ask(&mut live);
        if arrived {
            anyhow::ensure!(recorded, UNCONFIRMED);
            return Ok(());
        }
        if let Some(proc) = live.proc.as_ref().filter(|_| live.run == run) {
            // It hears nothing more, not even a stop. Ending what is left of it lets `on_gone` close the turn and say why.
            proc.kill();
        }
        bail!(failure)
    }

    /// Persist the warning before showing a completed choice. A pipe write does not prove a read.
    fn mark_answer_unconfirmed(&self, live: &mut Live) -> bool {
        let prior = live.thread.answer_unconfirmed;
        live.thread.answer_unconfirmed = true;
        if let Err(error) = self.save_thread(live) {
            saved(Err(error));
            if let Err(error) = self.store.preserve_answer_warning(&live.thread.id) {
                saved(Err(error));
                live.thread.answer_unconfirmed = prior;
                return false;
            }
        }
        true
    }

    /// Closes what something left in the background asked, when the engine that would hear the answer is gone.
    fn forget_asks(&self, live: &mut Live) {
        if !live.asks.is_empty() {
            self.refuse_asks(live, "gone");
            self.after_ask(live);
        }
    }

    fn after_ask(&self, live: &mut Live) {
        live.thread.wants = wants(live);
        if !live.asks.is_empty() {
            return self.changed(live);
        }
        let waited = live.asked_at.take().map_or(0, |t| now() - t);
        if live.turn.is_some() {
            live.waited += waited;
            live.thread.state = State::Working;
            live.thread.activity = None;
            self.doing(live, if live.stopping { "stopping" } else { "waiting" }, None);
        } else {
            // A turn that failed while an answer was on its way stays failed.
            if live.thread.state != State::Failed {
                live.thread.state = State::Idle;
            }
            self.changed(live);
        }
    }

    /// Title, archive, read, model and mode.
    pub async fn patch(self: &Arc<Self>, id: &str, patch: &Value) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        if patch["archived"] == true && live.first_pending_message().is_some() {
            bail!("A message is waiting. Take it back or wait until the agent has read it.");
        }
        let choice = |key: &str| patch.get(key).map(|v| v.as_str().map(String::from));
        let (model, mode) = (choice("model"), choice("mode"));
        check_choice(model.as_ref().and_then(|m| m.as_deref()), mode.as_ref().and_then(|m| m.as_deref()))?;
        if let Some(title) = patch["title"].as_str().filter(|t| !t.trim().is_empty()) {
            // Only a new thread is named after a part of its text. This name is the user's own.
            live.thread.title = title.trim().into();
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
            live.stale = mode.is_none() && live.proc.is_some();
            if let Some(proc) = &live.proc {
                // Only a new start brings back what the user's own settings say. Until then it asks about everything.
                let mode = mode.as_deref().unwrap_or("default");
                proc.send(claude::control("mode", json!({ "subtype": "set_permission_mode", "mode": mode })));
            }
            live.thread.mode = mode;
            self.renew(&mut live);
        }
        if let Some(archived) = patch["archived"].as_bool() {
            if archived && live.turn.is_some() {
                if live.asks.is_empty() {
                    bail!("The agent is working. Stop it first.");
                }
                // It only waits for an answer that will not come.
                self.retire_engine(&mut live);
                self.end_turn(&mut live, "stopped", None);
            }
            live.thread.archived = archived;
            if archived {
                live.thread.unread = false;
                live.thread.answer_unconfirmed = false;
                live.next.clear();
                for row in live.waiting.values_mut() {
                    row.warning = false;
                }
                self.retire_engine(&mut live);
                self.forget_asks(&mut live);
            }
        }
        self.changed(&mut live);
        Ok(())
    }

    /// Lets go of an engine with a choice that was taken back. The next message starts one that never had it.
    fn renew(&self, live: &mut Live) {
        if live.stale && live.turn.is_none() && live.sent.is_empty() && live.background.is_empty() && live.asks.is_empty() {
            live.stale = false;
            live.proc = None;
            live.run = 0;
            live.thread.answer_unconfirmed = false;
            live.thread.mode_now = None;
        }
    }

    /// Looks again at pull requests whose tests are not done, so the window tells when they are. GitHub needs a moment before it
    /// lists them, and a failed run can be started again, so it goes on for a while after the last turn.
    async fn follow_checks(self: &Arc<Self>) {
        let all: Vec<_> = held(&self.lives).values().cloned().collect();
        for live in all {
            let live = live.lock().await;
            let open = live.thread.pr.as_ref().is_some_and(|p| p["checks"] != "passed" && (p["state"] == "OPEN" || p["state"].is_null()));
            if open && now() - live.thread.updated < FOLLOW_CHECKS && !live.thread.archived && live.turn.is_none() {
                self.look_at_git(&live);
            }
        }
    }

    pub async fn stop_idle(&self, after: i64) {
        let all: Vec<_> = held(&self.lives).values().cloned().collect();
        for live in all {
            let mut live = live.lock().await;
            self.save_again(&mut live);
            if live.proc.is_some()
                && live.turn.is_none()
                && live.background.is_empty()
                && live.asks.is_empty()
                && now() - live.used > after
                && live.first_pending_message().is_none()
            {
                // Closing its input lets it end by itself, after what is already there.
                live.proc = None;
                live.run = 0;
                if std::mem::take(&mut live.thread.answer_unconfirmed) {
                    self.changed(&mut live);
                }
                if live.spare {
                    held(&self.lives).remove(&live.thread.id);
                }
            }
        }
    }

    pub async fn has_engine(&self, id: &str) -> bool {
        let Ok(live) = self.get(id) else { return false };
        live.lock().await.proc.is_some()
    }

    /// Ends every engine and saves the text shown since the last periodic save. The turn stays open on disk, so the next
    /// start tells the user it was interrupted and gives back what the agent never read. From the first moment no agent starts
    /// and no message is accepted, also from connections that were open before.
    pub async fn shut_down(&self) {
        let all: Vec<_> = {
            let lives = held(&self.lives);
            self.closing.store(true, Ordering::SeqCst);
            lives.values().cloned().collect()
        };
        for live in all {
            let mut live = live.lock().await;
            // Under the same lock, so nothing more can be shown after the save.
            self.end_engine(&mut live);
            // end_engine kept only complete writes. A late settle can save the choice, but no longer owns this run.
            if live.asks.values().any(|id| live.answering.contains_key(id)) && !self.mark_answer_unconfirmed(&mut live) {
                // Leave the saved choice open for recovery. A late settle must not report success.
                live.answering.clear();
            }
            if let Some(item) = live.writing.and_then(|(id, _)| live.open.get(&id)).cloned() {
                self.keep(&mut live, &item);
            }
            self.save_again(&mut live);
        }
    }

    // ---- What the engine says ----

    /// Ends an engine that says more than Styr can take in. Only its own thread hears of it.
    fn too_much(self: &Arc<Self>, live: &mut Live, why: &str) {
        if live.spare {
            // Nobody has seen it. The first message starts another.
            return self.drop_engine(live);
        }
        live.stopping = true;
        self.stop_engine(live, "failed", Some(why.into()));
    }

    fn on_line(self: &Arc<Self>, live: &mut Live, m: &Value) {
        live.used = now();
        if live.proc.is_some() && self.can_save(live).is_err() {
            // What more it says could be neither saved nor kept.
            return self.too_much(live, UNSAVABLE);
        }
        if let Some(helper) = m["parent_tool_use_id"].as_str() {
            return self.on_helper(live, helper, m);
        }
        match m["type"].as_str().unwrap_or("") {
            "control_response" if m["response"]["request_id"] == "init" => {
                let r = &m["response"]["response"];
                let mut about = json!({ "models": r["models"], "commands": r["commands"], "mode": r["current_permission_mode"] });
                let mut engine = held(&self.engine);
                if live.thread.mode.is_some() {
                    // Started with a choice of its own, so this says nothing about what is usual.
                    about["mode"] = engine["mode"].clone();
                }
                *engine = about.clone();
                drop(engine);
                self.say(json!({ "t": "engine", "data": about }));
            }
            "control_response" if m["response"]["subtype"] == "error" && m["response"]["request_id"] != claude::STOP_TASK => {
                let why = m["response"]["error"].as_str().unwrap_or("unknown error");
                let text = format!("Claude Code rejected a change: {}", clip_str(why, LONG_OUTPUT));
                self.add(live, Body::Note { text });
            }
            "command_lifecycle" => self.on_message_state(live, m),
            "system" => self.on_system(live, m),
            "stream_event" => self.on_stream(live, &m["event"]),
            "assistant" => self.on_assistant(live, &m["message"]),
            "user" => self.on_results(live, &m["message"]["content"]),
            "control_request" => self.on_ask(live, m),
            "control_cancel_request" => self.cancel_ask(live, m),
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
                let error = error.map(|e| clip_str(&e, LONG_OUTPUT));
                match (stopped, failed) {
                    (true, _) => self.end_turn(live, "stopped", None),
                    (_, true) => {
                        self.end_turn(live, "failed", Some(error.unwrap_or_else(|| "Claude Code stopped without giving a reason.".into())))
                    }
                    _ => self.end_turn(live, "done", None),
                }
            }
            _ => {}
        }
    }

    fn on_message_state(self: &Arc<Self>, live: &mut Live, m: &Value) {
        let Some(uuid) = m["command_uuid"].as_str() else { return };
        match m["state"].as_str() {
            Some("queued" | "started") => {
                let marked = live.thread.answer_unconfirmed;
                live.has_message(uuid);
                // Even a late receipt with no remaining item can settle an answer.
                if marked && !live.thread.answer_unconfirmed {
                    saved(self.save_thread(live));
                }
            }
            Some("completed" | "cancelled") => live.finished_message(uuid),
            _ => {}
        }
        let Some(&item) = live.sent.get(uuid) else { return };
        let read = matches!(live.open.get(&item).map(|i| &i.body), Some(Body::User { status, .. }) if status == "read");
        match m["state"].as_str() {
            Some("queued") if !read => {
                self.edit(live, item, true, |b| set_status(b, "queued"));
            }
            Some("started") if !read => {
                live.engine_started = true;
                live.repeats.remove(uuid);
                if live.turn.is_some() && live.first != item && live.last != item {
                    // Read and moved in one save. A crash between two would leave it above what the agent read before it.
                    let Some(mut read) = live.open.get(&item).cloned() else { return };
                    set_status(&mut read.body, "read");
                    let read = self.move_down(live, read);
                    if read.id == item {
                        self.put(live, &read);
                    }
                    live.sent.insert(uuid.into(), read.id);
                    live.open.insert(read.id, read);
                } else {
                    self.edit(live, item, true, |b| set_status(b, "read"));
                }
                if live.turn.is_none() {
                    live.turn = Some(now());
                    live.first = item;
                    self.doing(live, "waiting", None);
                }
                if live.halted.remove(uuid) && !live.stopping {
                    self.begin_stop(live);
                    if let Some(proc) = live.proc.as_ref().filter(|_| live.interrupt_later) {
                        proc.send(claude::control("stop", json!({ "subtype": "interrupt" })));
                    }
                }
            }
            Some("completed" | "cancelled") => {
                live.sent.remove(uuid);
                live.withdrawn.remove(uuid);
                live.halted.remove(uuid);
                if read {
                    live.open.remove(&item);
                    self.save_again(live);
                } else if let Some(mut unread) = live.open.remove(&item) {
                    set_status(&mut unread.body, live.unread_status(uuid));
                    self.put(live, &unread);
                    if live.turn.is_some() && live.first != item {
                        live.left.push(unread);
                    } else if live.turn.is_some() && !live.engine_started && m["state"] == "cancelled" {
                        // An unread first message can be cancelled without a result. Only the
                        // provisional turn belongs to it. A queued follow-up must not stop work.
                        if let Some(next) = live.first_pending_message() {
                            live.first = next;
                        } else {
                            live.turn = None;
                            live.left.clear();
                            live.stopping = false;
                            live.read_now = false;
                            live.thread.activity = None;
                            if live.asks.is_empty() {
                                live.thread.state = State::Idle;
                            }
                        }
                    }
                    live.thread.unsent = self.unsent(live);
                    self.changed(live);
                }
            }
            _ => {}
        }
    }

    fn on_system(self: &Arc<Self>, live: &mut Live, m: &Value) {
        if live.background.hear(m) {
            return self.show_background(live);
        }
        if let Some(text) = claude::told(m).filter(|_| !live.spare) {
            let text = clip_str(text, LONG_OUTPUT);
            if let Some(model) = claude::fallback(m).filter(|t| t.len() <= LONG_NAME) {
                live.thread.model_now = Some(model.into());
                self.changed(live);
            }
            if live.told != text {
                live.told.clone_from(&text);
                self.add(live, Body::Note { text });
            }
            return;
        }
        match m["subtype"].as_str().unwrap_or("") {
            "init" => {
                // They are kept and sent with the thread each time it changes, so nothing but a name will do.
                let text = |k: &str| m[k].as_str().filter(|t| t.len() <= LONG_NAME).map(String::from);
                live.thread.session = text("session_id").or(live.thread.session.take());
                live.thread.model_now = text("model");
                live.thread.mode_now = text("permissionMode");
                if let (true, Some(cwd)) = (live.thread.copy, text("cwd")) {
                    live.thread.cwd = cwd;
                    live.thread.copy = false;
                    live.thread.copying = None;
                    live.thread.project = None;
                }
                // The engine can start a turn of its own, when something it left running is done.
                let by_itself = live.turn.is_none();
                live.turn.get_or_insert(now());
                live.engine_started = true;
                live.thread.activity = None;
                self.doing(live, "waiting", None);
                if by_itself && now() < live.quiet_until {
                    self.begin_stop(live);
                    if let Some(proc) = &live.proc {
                        proc.send(claude::control("stop", json!({ "subtype": "interrupt" })));
                    }
                }
            }
            "status" => {
                if let Some(mode) = m["permissionMode"].as_str().filter(|t| t.len() <= LONG_NAME) {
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
                self.add(live, Body::Note { text: "The conversation got long, so the agent summarized it.".into() });
            }
            "api_retry" => {
                let try_again = json!({ "attempt": m["attempt"], "of": m["max_retries"], "status": m["error_status"] });
                self.doing(live, "retrying", Some(clip(&try_again, 300)));
            }
            _ => {}
        }
    }

    fn show_background(&self, live: &mut Live) {
        let shown = live.background.shown();
        let stopped = live.background.is_empty() && live.background_stopped();
        if stopped || shown != live.thread.background {
            live.thread.background = shown;
            self.changed(live);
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
                    let item = item.clone();
                    self.keep(live, &item);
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
                    let mut row = None;
                    let owed = live.owed.has(tool_id);
                    // Questions and plans show as a card of their own.
                    if !matches!(name, "AskUserQuestion" | "ExitPlanMode") {
                        let input = clip(&block["input"], LONG_TEXT);
                        let body = Body::Tool {
                            tool_id: uuid::Uuid::new_v4().to_string(),
                            outcome_unknown: owed || live.tools.contains_key(tool_id),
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
                        row = Some(item.id);
                        live.open.insert(item.id, item);
                        self.doing(live, "tool", Some(json!({ "name": name, "input": clip(&input, 300) })));
                    }
                    let used = live.tools.entry(tool_id.into()).or_default();
                    used.waiting += 1;
                    used.rows.extend(row);
                    if owed || used.waiting > 1 {
                        let known = std::mem::replace(&mut used.shared, true);
                        // Saved on the rows at once, so it also holds after a stop or a restart.
                        for row in used.rows.clone() {
                            self.edit(live, row, true, |b| {
                                if let Body::Tool { output, outcome_unknown, .. } = b {
                                    *outcome_unknown = true;
                                    *output = SHARED_TOOL.into();
                                }
                            });
                        }
                        if !known {
                            self.add(live, Body::Note { text: SHARED_TOOL_NOTE.into() });
                        }
                    }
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

    fn on_results(self: &Arc<Self>, live: &mut Live, content: &Value) {
        for block in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
            let Some(id) = block["tool_use_id"].as_str() else { continue };
            let said = match &block["content"] {
                Value::String(s) => s.clone(),
                Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            };
            // The engine gives no occurrence number. Even a genuine repeat is indistinguishable
            // from an old result. A collision or a full set must only hide an outcome, never prove one.
            let stamp = live.results.hasher().hash_one((id, block["is_error"] == true, &said));
            let fresh = !live.owed.full && live.results.len() < 65_536 && live.results.insert(stamp);
            let Some(used) = live.tools.get_mut(id) else {
                // Late, from a turn that has ended. What may be a replay settles nothing.
                if fresh {
                    live.owed.settle(id);
                }
                continue;
            };
            used.waiting -= 1;
            if !fresh {
                // It may be a replay, and then one of theirs is still to come.
                live.owed.add(id, 1);
            }
            if used.waiting > 0 {
                continue;
            }
            let Some(used) = live.tools.remove(id) else { continue };
            if used.shared {
                // All have ended, but how each of them did is not known.
                for row in used.rows {
                    self.edit(live, row, false, |b| {
                        close(b, "gone");
                    });
                }
                continue;
            }
            let Some(&item) = used.rows.first() else { continue };
            if !fresh {
                self.edit(live, item, false, |b| {
                    if let Body::Tool { outcome_unknown, .. } = b {
                        *outcome_unknown = true;
                    }
                    close(b, "gone");
                });
                continue;
            }
            let (mut pictures, mut missing) = (vec![], false);
            for part in block["content"].as_array().into_iter().flatten().filter(|p| p["type"] == "image") {
                match self.keep_picture(&part["source"]) {
                    Ok(id) => pictures.push(id),
                    Err(e) => {
                        eprintln!("styrd: could not save a picture from a tool: {e:#}");
                        missing = true;
                    }
                }
            }
            if let Some(url) = opened_pull_request(live.open.get(&item).map(|i| &i.body), &said) {
                self.adopt_pull_request(live, url);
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
            if missing {
                self.add(live, Body::Note { text: MISSING_PICTURE.into() });
            }
        }
    }

    fn keep_picture(&self, source: &Value) -> Result<i64> {
        use base64::Engine;
        let media = source["media_type"].as_str().filter(|m| PICTURES.contains(m)).context("Unknown image type.")?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(source["data"].as_str().context("Missing image data.")?)?;
        self.store.add_image(media, &bytes)
    }

    /// A helper agent's own steps show on the line of the tool that started it.
    fn on_helper(self: &Arc<Self>, live: &mut Live, tool: &str, m: &Value) {
        if m["type"] == "control_request" {
            return self.on_ask(live, m);
        }
        let Some(&item) = live.tools.get(tool).filter(|u| !u.shared).and_then(|u| u.rows.first()) else { return };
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

    fn cancel_ask(self: &Arc<Self>, live: &mut Live, m: &Value) {
        let Some(request) = m["request_id"].as_str() else { return };
        // Retire only this decision before the engine can reuse its ID. A complete line belongs to settle.
        let item = live.asks.get(request).copied();
        let stage = item.and_then(|item| live.answering.get(&item)).map(|answer| answer.take_back());
        if stage == Some(Stage::Written) {
            live.remember_reply(request);
        }
        // Also when no question is open: the reply that closed it may be unread all the same.
        if let Some(reply) = live.replies.get_mut(request) {
            reply.cancelled = true;
        }
        let Some(item) = item else { return };
        match stage {
            Some(Stage::Written) => return,
            Some(Stage::Begun) => {
                self.drop_engine(live);
                let why = "The agent cancelled a question mid-reply. Styr ended the agent because its input was incomplete.";
                self.end_turn(live, "failed", Some(why.into()));
                return;
            }
            Some(Stage::Waiting | Stage::TakenBack) | None => {}
        }
        live.asks.remove(request);
        let how = if live.stopping { "stopped" } else { "gone" };
        self.edit(live, item, false, |b| {
            close(b, how);
        });
        self.after_ask(live);
    }

    fn on_ask(self: &Arc<Self>, live: &mut Live, m: &Value) {
        let Some(request) = m["request_id"].as_str() else { return };
        // The old reply may still be unread. Do not invite a second answer or claim the tool was stopped in time.
        // That the reply is whole in its input says nothing about that, and neither does any tool result: a tool can run or be
        // refused without the reply. Only a later message the agent has read frees the ID.
        if let Some(reply) = live.replies.get(request) {
            let why = if reply.cancelled {
                "The agent reused a cancelled question ID. Styr requested a stop. Check what ran before continuing."
            } else {
                "The agent reused a request ID, and Styr cannot tell if it had read the last reply. Styr requested a stop. Check what ran before continuing."
            };
            self.drop_engine(live);
            self.end_turn(live, "failed", Some(why.into()));
            return;
        }
        // Two open requests share this ID, whatever kind the new one is. An answer names only the ID, so even a no could
        // settle either of them and leave the other for a later yes. Send none, and end the engine.
        if let Some(item) = live.asks.get(request) {
            let why = if live.answering.contains_key(item) {
                "The agent reused the ID of a question while your answer was on its way. Styr requested a stop. Check what ran before continuing."
            } else {
                "The agent reused the ID of a question that was still open. Styr answered neither request and requested a stop. Check what ran before continuing."
            };
            self.drop_engine(live);
            self.end_turn(live, "failed", Some(why.into()));
            return;
        }
        let q = &m["request"];
        if q["subtype"] != "can_use_tool" {
            live.reply(request, claude::refuse(request, "Styr cannot answer this"));
            return;
        }
        let tool = q["tool_name"].as_str().unwrap_or("").to_string();
        let what = match tool.as_str() {
            "AskUserQuestion" => "question",
            "ExitPlanMode" => "plan",
            _ => "permission",
        };
        // The window puts the decision on the row with this ID, so it names the one it is about or none.
        let tool_id = q["tool_use_id"].as_str().and_then(|id| match live.tools.get(id) {
            Some(used) if used.shared => None,
            Some(ToolUse { rows, .. }) if !rows.is_empty() => {
                let Body::Tool { tool_id, .. } = &live.open.get(&rows[0])?.body else { return None };
                Some(tool_id.clone())
            }
            _ => Some(id.to_string()),
        });
        let body = Body::Ask {
            request: uuid::Uuid::new_v4().to_string(),
            tool_id,
            what: what.into(),
            tool,
            // Whole, not clipped: this is what goes back to the engine when the answer is yes.
            input: q["input"].clone(),
            rules: claude::for_this_thread(&q["permission_suggestions"]),
            reason: q["decision_reason"].as_str().map(String::from),
            status: "open".into(),
            answer: None,
        };
        let mut item = Item { id: 0, ts: now(), body };
        if let Err(e) = self.store.add_item(&live.thread.id, &mut item) {
            // Without a number of its own it would take the place of another request, and a yes to one could run the other.
            saved(Err(e));
            live.reply(request, claude::answer(request, json!({ "behavior": "deny", "message": UNSAVED_REQUEST })));
            return;
        }
        self.announce(live, &item);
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
        // A failed turn cannot leave a pending approval for the next turn. No command can follow a partial line.
        if result == "failed" && live.take_back_answers() {
            self.drop_engine(live);
        }
        self.finish_text(live);
        self.save_again(live);
        let waited = std::mem::take(&mut live.waited) + live.asked_at.take().map_or(0, |t| now() - t);
        live.engine_started = false;
        let ms = live.turn.take().map_or(0, |t| (now() - t - waited).max(0));
        // Stop can close ssh itself or the connection can go while we wait for the interrupt.
        if live.stopping && live.proc.is_none() && live.thread.answer_unconfirmed && live.thread.cwd.starts_with("ssh://") {
            self.warn(live, SSH_ANSWER_AT_STOP);
        }
        live.stopping = false;
        let result = if std::mem::take(&mut live.read_now) && result == "stopped" { "interrupted" } else { result };
        for (id, used) in std::mem::take(&mut live.tools) {
            live.owed.add(&id, used.waiting);
        }
        // Something it left running in the background may still wait for its answer when the turn is done.
        if result != "done" || live.proc.is_none() {
            self.refuse_asks(live, if matches!(result, "stopped" | "interrupted") { "stopped" } else { "gone" });
        }
        // Messages it has not read yet start the next turn, or are given back when there is no engine to read them.
        let engine = live.proc.is_some();
        let waiting: HashSet<i64> = live.sent.values().copied().collect();
        // Without the connection nobody knows whether the agent there read them. It may even still be working on them.
        let unsure = !engine && !live.certain && live.thread.cwd.starts_with("ssh://");
        let repeats = live.repeats.clone();
        let open: Vec<i64> = live.open.keys().copied().collect();
        for id in open {
            if engine && waiting.contains(&id) || live.asks.values().any(|a| *a == id) {
                continue;
            }
            let closed = self.edit(live, id, false, |b| {
                if matches!(b, Body::User { uuid, status, .. }
                    if (unsure || repeats.contains(uuid)) && matches!(status.as_str(), "sending" | "queued"))
                {
                    return set_status(b, "uncertain");
                }
                close(b, if matches!(result, "stopped" | "interrupted") { "stopped" } else { "gone" });
            });
            // One that was read in this turn stays where it was read.
            let read = |item: &Item| matches!(&item.body, Body::User { status, .. } if status == "read");
            if waiting.contains(&id) && id != live.first {
                live.left.extend(closed.filter(|item| !read(item)));
            }
        }
        if !engine {
            live.sent.clear();
            live.repeats.clear();
            live.withdrawn.clear();
            live.thread.answer_unconfirmed = false;
        }
        live.thread.error = error.as_deref().map(|e| clip_str(e, 300));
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
            }
        }
        live.thread.unsent = self.unsent(live);
        live.thread.wants = wants(live);
        live.thread.question = last_question(&std::mem::take(&mut live.said)).filter(|_| result == "done");
        live.thread.asked = live.thread.question.is_some();
        live.thread.state = match result {
            "failed" => State::Failed,
            _ if live.asks.is_empty() => State::Idle,
            _ => State::NeedsYou,
        };
        live.thread.activity = None;
        // Whoever stopped it knows already.
        live.thread.unread = !matches!(result, "stopped" | "interrupted");
        live.thread.updated = now();
        self.renew(live);
        self.changed(live);
        // A failed SSH startup must not immediately trigger another connection.
        if engine || !live.thread.cwd.starts_with("ssh://") {
            self.look_at_git(live);
        }
    }

    fn on_gone(self: &Arc<Self>, live: &mut Live, code: Option<i32>, why: Why) {
        for item in live.asks.values() {
            if let Some(answer) = live.answering.get(item) {
                answer.failure.get_or_init(|| "The agent ended. Styr could not confirm delivery of your answer.");
            }
        }
        // An answer of the user's that the agent may never have got. Its question can already read as answered.
        let ssh = live.thread.cwd.starts_with("ssh://");
        // A local agent that ends by itself without an error is no failure. One still on its way is told by `settle`.
        let crashed = !ssh && code != Some(0) && live.unconfirmed > 0;
        let unheard =
            crashed || ssh && (live.thread.answer_unconfirmed || live.asks.values().any(|item| live.answering.contains_key(item)));
        live.proc = None;
        live.run = 0;
        if live.forget_background() {
            self.add(live, Body::Note { text: BACKGROUND_LOST.into() });
            self.changed(live);
        }
        live.halted.clear();
        if why == Why::Known(claude::NO_CONVERSATION) {
            // Its memory of the talk is gone from disk; the next message starts a fresh one.
            live.thread.session = None;
            let text = "Claude Code can no longer find this conversation. Your next message will start a new conversation without the history above.";
            self.add(live, Body::Note { text: text.into() });
            self.changed(live);
        }
        if crashed {
            self.warn(live, ANSWER_AT_CRASH);
        }
        if live.turn.is_some() || !live.sent.is_empty() || unheard {
            let stopped = live.stopping;
            let error = (!stopped).then(|| {
                let prefix = if live.certain && live.thread.cwd.starts_with("ssh://") {
                    "Claude Code did not start"
                } else {
                    "Claude Code exited unexpectedly"
                };
                format!("{prefix}: {}", why.told(code))
            });
            self.end_turn(live, if stopped { "stopped" } else { "failed" }, error);
        } else {
            // The local agent itself exited successfully. A server shutdown never reaches this path.
            if std::mem::take(&mut live.thread.answer_unconfirmed) {
                live.unconfirmed = 0;
                self.changed(live);
            }
            self.forget_asks(live);
        }
    }

    /// Follows a pull request a command said it opened, once the folder's remotes say that it is in the project. Any program can
    /// print an address, and this one is shown as the thread's own and looked up without asking.
    fn adopt_pull_request(self: &Arc<Self>, live: &Live, url: String) {
        let (hub, id, cwd) = (self.clone(), live.thread.id.clone(), live.thread.cwd.clone());
        tokio::spawn(async move {
            if !hub.trusts(&cwd).unwrap_or(false) {
                return;
            }
            let Some(remotes) = run(&cwd, "git", &["remote", "-v"]).await else { return };
            let Some(url) = own_pull_request(&remotes, &url) else { return };
            let Ok(live) = hub.get(&id) else { return };
            let mut live = live.lock().await;
            live.thread.pr = Some(json!({ "url": url, "mine": true }));
            hub.changed(&mut live);
            if live.turn.is_none() {
                // The look after the turn came before this.
                hub.look_at_git(&live);
            }
        });
    }

    /// The branch and its pull request, read with `gh` after each turn, beside the thread. A pull request the agent opened
    /// itself is followed by its address: agents often work in a copy of the folder, on another branch than the folder's.
    fn look_at_git(self: &Arc<Self>, live: &Live) {
        let (hub, id, cwd) = (self.clone(), live.thread.id.clone(), live.thread.cwd.clone());
        let known = live.thread.pr.as_ref().filter(|p| p["mine"] == true).and_then(|p| p["url"].as_str()).map(String::from);
        tokio::spawn(async move {
            if !hub.trusts(&cwd).unwrap_or(false) {
                return;
            }
            let Some(mut branch) = run(&cwd, "git", &["branch", "--show-current"]).await.filter(|b| !b.is_empty()) else { return };
            // An older version took the address from any command. `gh` would ask whatever server it names.
            let own = match &known {
                Some(url) => match run(&cwd, "git", &["remote", "-v"]).await {
                    Some(remotes) => own_pull_request(&remotes, url),
                    None => return,
                },
                None => None,
            };
            let mut ask = vec!["pr", "view"];
            ask.extend(own.as_deref());
            ask.extend(["--json", "number,title,url,state,isDraft,headRefName,statusCheckRollup"]);
            let mut found = run(&cwd, "gh", &ask).await.and_then(|p| serde_json::from_str::<Value>(&p).ok());
            if let Some(pr) = &mut found {
                pr["checks"] = checks(&pr["statusCheckRollup"]).into();
                pr["statusCheckRollup"].take();
                if own.is_some() {
                    pr["mine"] = true.into();
                }
            }
            if let Some(of_pr) = found.as_ref().and_then(|p| p["headRefName"].as_str()) {
                branch = of_pr.into();
            }
            let Ok(live) = hub.get(&id) else { return };
            let mut live = live.lock().await;
            let old = live.thread.pr.clone();
            // The agent opened one while this was looked up.
            if old.as_ref().is_some_and(|p| p["mine"] == true && p["url"].as_str() != known.as_deref()) {
                return;
            }
            // No answer means no network, not that it is gone, as long as the folder is on the same branch.
            let same = own.is_some() || known.is_none() && live.thread.branch.as_ref() == Some(&branch);
            let pr = found.or(old.filter(|_| same));
            if live.thread.branch.as_ref() != Some(&branch) || live.thread.pr != pr {
                live.thread.branch = Some(branch);
                live.thread.pr = pr;
                hub.changed(&mut live);
            }
        });
    }
}

/// What the tests on a pull request have come to: failed as soon as one has, running, passed, or nothing when it has none.
fn checks(all: &Value) -> Option<&'static str> {
    let all = all.as_array().filter(|a| !a.is_empty())?;
    // A test run says how it went in `conclusion`, other services in `state`.
    let of = |c: &Value| ["conclusion", "state", "status"].iter().find_map(|k| c[*k].as_str().filter(|s| !s.is_empty()).map(String::from));
    let said: Vec<String> = all.iter().filter_map(of).collect();
    let any = |words: &[&str]| said.iter().any(|s| words.contains(&s.as_str()));
    if any(&["FAILURE", "ERROR", "TIMED_OUT", "STARTUP_FAILURE", "CANCELLED", "ACTION_REQUIRED"]) {
        return Some("failed");
    }
    if any(&["PENDING", "QUEUED", "IN_PROGRESS", "WAITING", "REQUESTED", "EXPECTED"]) {
        return Some("running");
    }
    (said.len() == all.len() && any(&["SUCCESS"]) && said.iter().all(|s| ["SUCCESS", "NEUTRAL", "SKIPPED"].contains(&s.as_str())))
        .then_some("passed")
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

/// Whether Claude Code can make a working copy of a folder. It copies the whole project from its last commit, so only a
/// project's own top folder will do: from a folder inside, the agent would stand somewhere else than the user picked.
pub fn can_copy(folder: &str) -> bool {
    if !matches!(crate::ssh::parse(folder), Ok(None)) {
        return false;
    }
    let git = std::path::Path::new(folder).join(".git");
    let any = |d: &str| std::fs::read_dir(git.join(d)).is_ok_and(|mut d| d.next().is_some());
    git.is_dir() && (any("refs/heads") || git.join("packed-refs").is_file())
}

fn check_message(uuid: &str, text: &str, images: &[Image]) -> Result<()> {
    uuid::Uuid::parse_str(uuid).context("The message needs a valid ID.")?;
    if text.trim().is_empty() && images.is_empty() {
        bail!("The message is empty.");
    }
    Ok(())
}

/// A message on its way to the agent. Its pictures get their numbers when it is saved.
fn sending(uuid: &str, text: &str) -> Item {
    let body = Body::User { uuid: uuid.into(), text: text.into(), images: vec![], status: "sending".into() };
    Item { id: 0, ts: now(), body }
}

fn check_choice(model: Option<&str>, mode: Option<&str>) -> Result<()> {
    // Both become words on a command line. A leading dash would be read as a flag.
    if model.is_some_and(|m| m.is_empty() || m.starts_with('-') || m.len() > 100) {
        bail!("Unknown model.");
    }
    if mode.is_some_and(|m| !claude::MODES.contains(&m)) {
        bail!("Unknown mode.");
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

/// The end of a turn is shown only when it is on disk. Until then the thread itself tells how the turn ended.
fn shown_when_saved(item: &Item) -> bool {
    matches!(item.body, Body::Turn { .. })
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
        Body::Ask { status, answer, .. } if status == "open" && how == "stopped" => {
            *status = "denied".into();
            // The stop closed it. With a choice that never counted, it would read as the user's own no or yes.
            *answer = None;
        }
        // Keeps a choice that was on its way. Nobody knows that the agent got it.
        Body::Ask { status, .. } if status == "open" => *status = "gone".into(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_on_a_pull_request_are_told_as_one() {
        let run = |status: &str, conclusion: &str| json!({ "status": status, "conclusion": conclusion });
        let (ok, going, bad) = (run("COMPLETED", "SUCCESS"), run("IN_PROGRESS", ""), run("COMPLETED", "FAILURE"));
        assert_eq!(checks(&json!([])), None);
        assert_eq!(checks(&json!([{}])), None);
        assert_eq!(checks(&json!([ok, {}])), None);
        assert_eq!(checks(&json!([run("COMPLETED", "SKIPPED")])), None);
        assert_eq!(checks(&json!([run("COMPLETED", "NEUTRAL")])), None);
        assert_eq!(checks(&json!([ok, { "state": "SUCCESS" }, run("COMPLETED", "SKIPPED")])), Some("passed"));
        assert_eq!(checks(&json!([ok, going])), Some("running"));
        assert_eq!(checks(&json!([going, bad])), Some("failed"));
        assert_eq!(checks(&json!([{ "state": "PENDING" }])), Some("running"));
    }

    #[test]
    fn finds_the_pull_request_the_agent_opened() {
        let tool = |command: &str| Body::Tool {
            tool_id: "t".into(),
            outcome_unknown: false,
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
    async fn a_saved_first_message_does_not_wait_for_a_locked_spare() -> Result<()> {
        let hub = Threads::new(Store::open(std::path::Path::new(":memory:"))?)?;
        let folder = tempfile::tempdir()?;
        let cwd = folder.path().to_string_lossy().into_owned();
        hub.trust(&cwd)?;
        let saved = hub.new_live(&cwd, None, None)?.thread;
        let uuid = uuid::Uuid::now_v7().to_string();
        hub.store.take_first_message(&saved, &mut sending(&uuid, "saved"), &[])?;

        // Hold the prepared thread before it can be claimed. No process has to start.
        let mut spare = hub.new_live(&cwd, None, None)?;
        spare.spare = true;
        let id = spare.thread.id.clone();
        let spare = Arc::new(Mutex::new(spare));
        hub.list_live(&id, &spare)?;
        *held(&hub.spare) = Some(id);
        let _busy = spare.lock().await;
        let fresh = uuid::Uuid::now_v7().to_string();
        let mut start = std::pin::pin!(hub.begin(&cwd, None, None, false, &fresh, "new", vec![]));
        assert!(futures::poll!(&mut start).is_pending());
        assert!(held(&hub.spare).is_none());
        let retry = hub.begin(&cwd, None, None, false, &uuid, "saved", vec![]);
        assert_eq!(futures::FutureExt::now_or_never(retry).expect("a saved receipt waited for another start")?, saved.id);
        Ok(())
    }

    #[tokio::test]
    async fn failed_insert_can_retry_with_the_same_id() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let threads = Threads::new(Store::open(&path)?)?;
        let folder = tempfile::tempdir()?;
        threads.trust(&folder.path().to_string_lossy())?;
        let thread = threads.create(&folder.path().to_string_lossy(), None, None, false, "test").await?;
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
        threads.trust(cwd)?;
        let thread = threads.create(cwd, None, None, false, "test").await?;
        threads.warm(&thread.id).await?;
        assert_eq!(threads.runs.load(Ordering::Relaxed), before);
        Ok(())
    }

    /// A thread in the middle of a turn, with a message and a picture that the agent has not read.
    async fn with_waiting(path: &std::path::Path) -> Result<(Arc<Threads>, Arc<Mutex<Live>>, String)> {
        let threads = Threads::new(Store::open(path)?)?;
        let folder = tempfile::tempdir()?;
        threads.trust(&folder.path().to_string_lossy())?;
        let thread = threads.create(&folder.path().to_string_lossy(), None, None, false, "test").await?;
        folder.close()?; // Nothing may start there.
        let live = threads.get(&thread.id)?;
        let uuid = uuid::Uuid::now_v7().to_string();
        {
            let mut live = live.lock().await;
            live.turn = Some(now());
            live.first = threads.add(&mut live, Body::Note { text: "first".into() }).id;
            let body = Body::User { uuid: uuid.clone(), text: "keep me".into(), images: vec![], status: "queued".into() };
            let mut item = Item { id: 0, ts: now(), body };
            assert!(threads.store.take_message(&thread.id, &mut item, &[Image { media: "image/png".into(), bytes: vec![7] }])?);
            live.sent.insert(uuid.clone(), item.id);
            live.open.insert(item.id, item);
            threads.add(&mut live, Body::Note { text: "later".into() });
        }
        Ok((threads, live, uuid))
    }

    #[tokio::test]
    async fn only_a_proven_ssh_start_failure_says_the_agent_did_not_start() -> Result<()> {
        for (remote, certain, prefix) in [
            (true, true, "Claude Code did not start"),
            (true, false, "Claude Code exited unexpectedly"),
            (false, true, "Claude Code exited unexpectedly"),
        ] {
            let (threads, live, _) = with_waiting(std::path::Path::new(":memory:")).await?;
            let mut live = live.lock().await;
            if remote {
                live.thread.cwd = "ssh://example.invalid/tmp".into();
            }
            live.certain = certain;
            threads.on_gone(&mut live, Some(125), Why::Known("test reason"));
            let expected = format!("{prefix}: test reason");
            assert_eq!(live.thread.error.as_deref(), Some(expected.as_str()));
            let items = threads.store.items(&live.thread.id)?;
            assert!(items.iter().any(|i| matches!(&i.body, Body::Turn { error: Some(e), .. } if e == &expected)));
        }
        Ok(())
    }

    /// Every message from the user with its place, text, status and picture, as a server that starts now would find them.
    fn kept(path: &std::path::Path, thread: &str) -> Result<Vec<String>> {
        let store = Store::open(path)?;
        let mut found = vec![];
        for (at, item) in store.items(thread)?.into_iter().enumerate() {
            let Body::User { text, images, status, .. } = item.body else { continue };
            let picture = store.image(images[0])?.context("picture")?.1;
            found.push(format!("{at} {text} {status} {picture:?}"));
        }
        Ok(found)
    }

    fn move_it(threads: &Arc<Threads>, live: &mut Live, uuid: &str, read: bool) {
        if read {
            threads.on_line(live, &json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": "started" }));
        } else {
            threads.end_turn(live, "stopped", None);
        }
    }

    #[tokio::test]
    async fn a_message_that_cannot_be_moved_stays_where_it_was() -> Result<()> {
        for (read, status) in [(true, "read"), (false, "failed")] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("test.db");
            let (threads, live, uuid) = with_waiting(&path).await?;
            rusqlite::Connection::open(&path)?.execute_batch(
                "CREATE TRIGGER reject_user BEFORE INSERT ON items WHEN NEW.data ->> 'kind' = 'user'
                 BEGIN SELECT RAISE(ABORT, 'full'); END;",
            )?;
            let mut heard = threads.listen();
            let mut live = live.lock().await;
            move_it(&threads, &mut live, &uuid, read);
            assert_eq!(kept(&path, &live.thread.id)?, [format!("1 keep me {status} [7]")], "read: {read}");
            while let Ok(m) = heard.try_recv() {
                let m: Value = serde_json::from_str(&m)?;
                assert_ne!(m["t"], "drop", "the window must not be told it is gone");
                assert_ne!(m["item"]["id"], 0, "nor shown one that was never saved");
            }
            if read {
                let id = live.sent[&uuid];
                assert!(live.open.contains_key(&id) && threads.store.items(&live.thread.id)?.iter().any(|i| i.id == id));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_moved_message_is_there_once_and_last() -> Result<()> {
        for (read, status) in [(true, "read"), (false, "failed")] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("test.db");
            let (threads, live, uuid) = with_waiting(&path).await?;
            let mut heard = threads.listen();
            let mut live = live.lock().await;
            let old = live.sent[&uuid];
            move_it(&threads, &mut live, &uuid, read);
            let items = threads.store.items(&live.thread.id)?;
            assert_eq!(kept(&path, &live.thread.id)?, [format!("{} keep me {status} [7]", items.len() - 1)]);
            let new = items.last().context("message")?.id;
            let mut told = vec![];
            while let Ok(m) = heard.try_recv() {
                let m: Value = serde_json::from_str(&m)?;
                if m["t"] == "drop" {
                    told.push(("drop", m["id"].as_i64()));
                } else if m["item"]["id"] == new {
                    told.push(("item", Some(new)));
                }
            }
            assert_eq!(told, [("drop", Some(old)), ("item", Some(new))]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn withdrawn_before_turn_end_stays_withdrawn() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let (threads, handle, uuid) = with_waiting(&path).await?;
        let id = {
            let mut live = handle.lock().await;
            let body = Body::User { uuid: "other".into(), text: "keep this".into(), images: vec![], status: "queued".into() };
            let mut other = Item { id: 0, ts: now(), body };
            assert!(threads.store.take_message(&live.thread.id, &mut other, &[])?);
            live.sent.insert("other".into(), other.id);
            live.open.insert(other.id, other);
            for command in [uuid.as_str(), "other"] {
                threads.on_line(&mut live, &json!({"type":"command_lifecycle", "command_uuid":command, "state":"cancelled"}));
            }
            live.thread.id.clone()
        };
        threads.withdraw(&id, &uuid).await?;
        let mut heard = threads.listen();
        let mut live = handle.lock().await;
        assert_eq!(live.thread.unsent, 1);
        threads.end_turn(&mut live, "stopped", None);
        let items = Store::open(&path)?.items(&id)?;
        let users: Vec<_> = items.iter().filter(|i| matches!(i.body, Body::User { .. })).collect();
        assert_eq!(users.len(), 1);
        assert_eq!(items.last().context("remaining message")?.id, users[0].id);
        assert!(matches!(&users[0].body, Body::User { uuid, text, status, .. }
            if uuid == "other" && text == "keep this" && status == "failed"));
        assert_eq!(live.thread.unsent, 1);
        while let Ok(m) = heard.try_recv() {
            let event: Value = serde_json::from_str(&m)?;
            assert_ne!(event["item"]["uuid"], uuid);
        }
        Ok(())
    }

    #[tokio::test]
    async fn failed_withdrawal_keeps_the_message_and_never_announces_removal() -> Result<()> {
        for already_cancelled in [true, false] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("test.db");
            let (hub, handle, uuid) = with_waiting(&path).await?;
            let id = handle.lock().await.thread.id.clone();
            let cancel = async {
                let mut live = handle.lock().await;
                hub.on_line(&mut live, &json!({"type":"command_lifecycle", "command_uuid":uuid, "state":"cancelled"}));
            };
            let db = rusqlite::Connection::open(&path)?;
            db.execute_batch("CREATE TRIGGER reject BEFORE DELETE ON items BEGIN SELECT RAISE(ABORT,'full'); END;")?;
            let mut events = hub.listen();
            let result = if already_cancelled {
                cancel.await;
                hub.withdraw(&id, &uuid).await
            } else {
                tokio::join!(biased; hub.withdraw(&id, &uuid), cancel).0
            };
            assert!(result.is_err(), "a rejected DELETE cannot return success");
            while let Ok(event) = events.try_recv() {
                assert_ne!(serde_json::from_str::<Value>(&event)?["t"], "drop");
            }
            assert_eq!(hub.list().await[0].unsent, 1);
            assert_eq!(kept(&path, &id)?, ["1 keep me failed [7]"]);
            db.execute_batch("DROP TRIGGER reject")?;
            hub.end_turn(&mut *handle.lock().await, "stopped", None);
            drop(handle);
            drop(hub);

            let restarted = Threads::new(Store::open(&path)?)?;
            assert_eq!(restarted.list().await[0].unsent, 1);
            let rows = kept(&path, &id)?;
            assert_eq!(rows.len(), 1);
            assert!(rows[0].ends_with("keep me failed [7]"));
            restarted.withdraw(&id, &uuid).await?;
            assert!(kept(&path, &id)?.is_empty());
            assert_eq!(restarted.list().await[0].unsent, 0);
        }
        Ok(())
    }

    #[tokio::test]
    async fn unsaved_requests_never_open_or_share_an_answer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let hub = Threads::new(Store::open(&path)?)?;
        let cwd = dir.path().to_string_lossy();
        hub.trust(&cwd)?;
        let id = hub.create(&cwd, None, None, false, "test").await?.id;
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch("CREATE TRIGGER cut BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT,'full'); END;")?;
        let ask = |request: &str| json!({ "request_id": request, "request": {"subtype":"can_use_tool","tool_name":"Bash","input":{"command":request}} });
        let handle = hub.get(&id)?;
        {
            let mut live = handle.lock().await;
            live.turn = Some(now());
            live.thread.state = State::Working;
            let rev = live.rev;
            hub.on_ask(&mut live, &ask("first"));
            hub.on_ask(&mut live, &ask("second"));
            assert!(live.asks.is_empty() && live.open.is_empty(), "nothing unsaved may wait for an answer");
            assert_eq!((live.thread.state, live.rev), (State::Working, rev), "no window hears about it");
            assert!(live.thread.wants.is_none() && live.asked_at.is_none());
        }
        for request in ["first", "second"] {
            let refused = hub.answer(&id, request, "allow", None, None).await.expect_err("an unsaved request took an answer");
            assert_eq!(refused.to_string(), "This question is closed.");
        }
        db.execute_batch("DROP TRIGGER cut")?;
        let mut live = handle.lock().await;
        hub.on_ask(&mut live, &ask("third"));
        assert_eq!((live.asks.len(), live.thread.state), (1, State::NeedsYou));
        assert!(live.asks["third"] > 0);
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_one_question_leaves_the_other_answer_in_line() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (hub, handle, _) = with_waiting(&dir.path().join("test.db")).await?;
        let mut live = handle.lock().await;
        for id in ["first", "other"] {
            hub.on_ask(&mut live, &json!({"request_id":id,"request":{"subtype":"can_use_tool","tool_name":"Bash","input":{}}}));
            let item = live.asks[id];
            live.answering.insert(item, Arc::new(Answer::waiting()));
        }
        let first = live.asks["first"];
        let other = live.asks["other"];
        let answer = live.answering[&first].clone();
        hub.on_line(&mut live, &json!({"type":"control_cancel_request","request_id":"first"}));
        assert_eq!(answer.take_back(), Stage::TakenBack);
        assert_eq!(live.asks.len(), 1);
        assert_eq!(live.asks["other"], other);
        assert_eq!(live.answering[&other].take_back(), Stage::Waiting);
        assert_eq!(live.thread.state, State::NeedsYou);
        Ok(())
    }

    /// Retire the engine on overlap. A stop cannot guarantee that an earlier reply was never read.
    #[tokio::test]
    async fn an_overlapping_id_ends_the_engine_and_closes_every_question() -> Result<()> {
        let ask = |id: &str, subtype: &str| json!({ "request_id": id, "request": {"subtype":subtype,"tool_name":"Bash","input":{}} });
        for turn in [true, false] {
            for answered in [true, false] {
                for second in ["can_use_tool", "hook_callback"] {
                    let dir = tempfile::tempdir()?;
                    let hub = Threads::new(Store::open(&dir.path().join("test.db"))?)?;
                    let cwd = dir.path().to_string_lossy();
                    hub.trust(&cwd)?;
                    let id = hub.create(&cwd, None, None, false, "test").await?.id;
                    let handle = hub.get(&id)?;
                    let mut live = handle.lock().await;
                    let (proc, _line) = Proc::never_reads();
                    (live.run, live.proc, live.turn) = (7, Some(proc), turn.then(now));
                    hub.on_ask(&mut live, &ask("other", "can_use_tool"));
                    hub.on_ask(&mut live, &ask("shared", "can_use_tool"));
                    let answer = Arc::new(Answer::waiting());
                    if answered {
                        let first = live.asks["shared"];
                        live.answering.insert(first, answer.clone());
                    }
                    hub.on_ask(&mut live, &ask("shared", second));
                    let why = live.thread.error.clone().context("no reason")?;
                    assert!(why.ends_with("Check what ran before continuing."), "{why}");
                    assert_eq!(why.contains("answered neither"), !answered, "{why}");
                    assert_eq!(answer.take_back(), if answered { Stage::TakenBack } else { Stage::Waiting });
                    assert!(live.proc.is_none());
                    assert_eq!((live.run, live.thread.state), (0, State::Failed), "nothing more is heard from or sent to it");
                    assert!(live.asks.is_empty() && live.open.is_empty() && live.thread.wants.is_none());
                    let asks = hub.store.items(&id)?.into_iter().filter_map(|i| match i.body {
                        Body::Ask { status, .. } => Some(status),
                        _ => None,
                    });
                    assert_eq!(asks.collect::<Vec<_>>(), ["gone", "gone"]);
                }
            }
        }
        Ok(())
    }

    /// Styr has replied by itself. An agent that uses the ID again without having reported a later message may not have
    /// read that, so the new request is never offered. Here the reply never even leaves the line.
    #[tokio::test]
    async fn an_id_styr_replied_to_by_itself_is_not_offered_again() -> Result<()> {
        let ask = |subtype: &str| json!({ "type": "control_request", "request_id": "shared", "request": {"subtype":subtype,"tool_name":"Bash","input":{}} });
        for replied in ["hook", "stop", "failed turn", "unsaved"] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("test.db");
            let hub = Threads::new(Store::open(&path)?)?;
            let cwd = dir.path().to_string_lossy();
            hub.trust(&cwd)?;
            let id = hub.create(&cwd, None, None, false, "test").await?.id;
            let handle = hub.get(&id)?;
            let mut live = handle.lock().await;
            let (proc, _line) = Proc::never_reads();
            (live.run, live.proc) = (7, Some(proc));
            match replied {
                "hook" => hub.on_line(&mut live, &ask("hook_callback")),
                "stop" => {
                    hub.on_line(&mut live, &ask("can_use_tool"));
                    drop(live);
                    hub.stop(&id, false, None, None).await?;
                    live = handle.lock().await;
                }
                "failed turn" => {
                    live.turn = Some(now());
                    hub.on_line(&mut live, &ask("can_use_tool"));
                    hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "result": "failed" }));
                }
                _ => {
                    let db = rusqlite::Connection::open(&path)?;
                    db.execute_batch("CREATE TRIGGER full BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT, 'full'); END;")?;
                    hub.on_line(&mut live, &ask("can_use_tool"));
                    db.execute_batch("DROP TRIGGER full;")?;
                }
            }
            assert!(live.asks.is_empty() && live.proc.is_some(), "{replied}: Styr replied by itself");
            hub.on_line(&mut live, &ask("can_use_tool"));
            assert!(live.asks.is_empty() && live.proc.is_none(), "{replied}: offered though the reply may be unread");
            let why = live.thread.error.clone().context("no reason")?;
            assert!(why.ends_with("Check what ran before continuing."), "{replied}: {why}");
        }
        Ok(())
    }

    /// Only a message sent after a reply shows that the engine has read that reply.
    #[tokio::test]
    async fn a_message_frees_only_the_ids_replied_to_before_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (hub, handle, _) = with_waiting(&dir.path().join("test.db")).await?;
        let mut live = handle.lock().await;
        for (step, name) in ["first", "second"].into_iter().enumerate() {
            live.after_reply.insert(format!("before {name}"), step as u64);
            live.remember_reply(name);
            hub.on_line(&mut live, &json!({ "type": "control_cancel_request", "request_id": name }));
        }
        live.after_reply.insert("last".into(), 2);
        let mut left = |uuid: &str, state: &str| {
            hub.on_line(&mut live, &json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": state }));
            let mut ids: Vec<_> = live.replies.keys().cloned().collect();
            ids.sort();
            ids
        };
        assert_eq!(left("before first", "queued"), ["first", "second"]);
        assert_eq!(left("unknown", "started"), ["first", "second"]);
        assert_eq!(left("before second", "started"), ["second"]);
        assert_eq!(left("last", "cancelled"), ["second"]);
        assert_eq!(left("last", "queued"), [""; 0]);
        Ok(())
    }

    /// A tool ID a helper agent has used says nothing about a later question of the agent's own, even when the result has lost
    /// its helper. Neither a success nor Styr's own refusal can then free the ID.
    #[tokio::test]
    async fn a_helpers_tool_cannot_confirm_an_answer() -> Result<()> {
        for (choice, result) in [("allow", json!({ "content": "ran" })), ("deny", json!({ "is_error": true, "content": REFUSED }))] {
            let dir = tempfile::tempdir()?;
            let (hub, handle, _, _line) = with_silent_engine(&dir.path().join("test.db")).await?;
            let mut live = handle.clone().lock_owned().await;
            let asked = |request: &str| {
                let asked = json!({ "subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "tool", "input": {} });
                json!({ "type": "control_request", "request_id": request, "request": asked })
            };
            let mut helper = json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "tool", "name": "Bash", "input": {} }] } });
            helper["parent_tool_use_id"] = "helper".into();
            hub.on_line(&mut live, &helper);
            if choice == "deny" {
                let mut helper = asked("helper's");
                helper["parent_tool_use_id"] = "helper".into();
                hub.on_line(&mut live, &helper);
            }
            hub.on_line(&mut live, &asked("shared"));
            let item = live.asks["shared"];
            if let Some(Body::Ask { answer, .. }) = live.open.get_mut(&item).map(|i| &mut i.body) {
                *answer = Some(json!({ "choice": choice }));
            }
            live.answering.insert(item, Arc::new(Answer::written()));
            let (written, receipt) = oneshot::channel();
            written.send(()).ok();
            hub.clone().settle(live, "shared".into(), item, "allowed", receipt).await?;
            let mut live = handle.lock().await;
            let mut block = result;
            block["type"] = "tool_result".into();
            block["tool_use_id"] = "tool".into();
            hub.on_line(&mut live, &json!({ "type": "user", "message": { "content": [block] } }));
            assert!(live.replies.contains_key("shared"), "{choice}: a helper's result freed the ID");
            hub.on_line(&mut live, &asked("shared"));
            assert!(live.proc.is_none(), "{choice}: offered though the answer may be unread");
        }
        Ok(())
    }

    #[tokio::test]
    async fn only_the_first_65536_distinct_tool_results_can_show_success() -> Result<()> {
        for prior in [65_535, 65_536] {
            let (hub, handle, _) = with_waiting(std::path::Path::new(":memory:")).await?;
            let mut live = handle.lock().await;
            // Fill the set directly, excluding this result even if the random hash seed changes.
            let stamp = live.results.hasher().hash_one(("tool", false, "passed"));
            live.results.extend((0..).filter(|n| *n != stamp).take(prior));
            hub.on_assistant(&mut live, &json!({"content": [{"type":"tool_use", "name":"Bash", "id":"tool", "input":{}}]}));
            hub.on_results(&mut live, &json!([{"type":"tool_result", "tool_use_id":"tool", "content":"passed"}]));

            let items = hub.store.items(&live.thread.id)?;
            let Body::Tool { status, output, outcome_unknown, .. } = &items.last().context("missing tool")?.body else {
                anyhow::bail!("expected a saved tool row");
            };
            let expected = if prior == 65_535 { ("ok", "passed", false) } else { ("stopped", "", true) };
            assert_eq!((status.as_str(), output.as_str(), *outcome_unknown), expected, "{prior} prior results");
            assert_eq!(live.results.len(), 65_536);
        }
        Ok(())
    }

    /// No result frees the ID, whatever it says. A tool can run, fail or repeat the words of a refusal without the answer.
    #[tokio::test]
    async fn no_result_frees_the_id() -> Result<()> {
        let failed = json!({ "is_error": true, "content": "gave up" });
        let ran = json!({ "content": "gave up" });
        let refused = json!({ "is_error": true, "content": [{ "type": "text", "text": REFUSED }] });
        let reason = json!({ "is_error": true, "content": "not now" });
        let cases = [
            ("allow", None, &ran),
            ("allow_thread", None, &ran),
            ("allow", None, &refused),
            ("allow", None, &failed),
            ("deny", None, &refused),
            ("deny", Some(" "), &refused),
            ("deny", Some("not now"), &reason),
            ("deny", Some("not now"), &refused),
            ("deny", Some("up"), &failed),
            ("deny", None, &failed),
            ("deny", None, &ran),
        ];
        for (choice, why, result) in cases {
            for (tool, cancelled, stage) in [
                ("asked", false, Stage::Written),
                ("other", false, Stage::Written),
                ("asked", true, Stage::Written),
                ("asked", false, Stage::Waiting),
            ] {
                // The result is heard after the receipt, or before it.
                for settled in [true, false] {
                    if settled && stage == Stage::Waiting || !settled && cancelled {
                        continue;
                    }
                    let dir = tempfile::tempdir()?;
                    let (hub, handle, _) = with_waiting(&dir.path().join("test.db")).await?;
                    let mut live = handle.clone().lock_owned().await;
                    let (proc, _line) = Proc::never_reads();
                    (live.run, live.proc) = (7, Some(proc));
                    let asked = json!({ "subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "asked", "input": {} });
                    let asked = json!({ "type": "control_request", "request_id": "shared", "request": asked });
                    hub.on_line(&mut live, &asked);
                    let item = live.asks["shared"];
                    if let Some(Body::Ask { answer, .. }) = live.open.get_mut(&item).map(|i| &mut i.body) {
                        *answer = Some(json!({ "choice": choice, "message": why }));
                    }
                    live.answering.insert(item, Arc::new(if stage == Stage::Written { Answer::written() } else { Answer::waiting() }));
                    let mut block = result.clone();
                    block["type"] = "tool_result".into();
                    block["tool_use_id"] = tool.into();
                    let heard = json!({ "type": "user", "message": { "content": [block] } });
                    if !settled {
                        hub.on_line(&mut live, &heard);
                    }
                    let (written, receipt) = oneshot::channel();
                    written.send(()).ok();
                    hub.clone().settle(live, "shared".into(), item, "allowed", receipt).await?;
                    let mut live = handle.lock().await;
                    if cancelled {
                        hub.on_line(&mut live, &json!({ "type": "control_cancel_request", "request_id": "shared" }));
                    }
                    if settled {
                        hub.on_line(&mut live, &heard);
                    }
                    let case = format!("{choice} {why:?} {result} {tool}, cancelled: {cancelled}, settled: {settled}");
                    assert!(live.replies.contains_key("shared"), "{case}");
                    hub.on_line(&mut live, &asked);
                    assert!(live.asks.is_empty() && live.proc.is_none(), "{case}");
                }
            }
        }
        Ok(())
    }

    /// A thread with an engine that says only what the test makes it say.
    async fn with_silent_engine(path: &std::path::Path) -> Result<(Arc<Threads>, Arc<Mutex<Live>>, String, impl Send + use<>)> {
        let hub = Threads::new(Store::open(path)?)?;
        let folder = tempfile::tempdir()?;
        let cwd = folder.path().to_string_lossy().to_string();
        hub.trust(&cwd)?;
        let id = hub.create(&cwd, None, None, false, "test").await?.id;
        folder.close()?; // Nothing may start there.
        let handle = hub.get(&id)?;
        let (proc, line) = Proc::never_reads();
        {
            let mut live = handle.lock().await;
            (live.run, live.proc) = (7, Some(proc));
        }
        Ok((hub, handle, id, line))
    }

    fn message_state(uuid: &str, state: &str) -> Value {
        json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": state })
    }

    /// Before Styr tracked uncertain answers, marking a thread seen or renaming it rewrote its entire JSON.
    #[tokio::test]
    async fn an_older_server_saving_the_thread_cannot_hide_a_lost_answer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let (hub, handle, id, _line) = with_silent_engine(&path).await?;
        {
            let mut live = handle.lock().await;
            live.thread.cwd = "ssh://example.invalid/tmp".into();
            live.thread.answer_unconfirmed = true;
            hub.changed(&mut live);
        }
        drop(hub);

        let db = rusqlite::Connection::open(&path)?;
        db.execute(
            "UPDATE threads SET data = json_set(json_remove(data, '$.answer_unconfirmed'), '$.title', 'renamed') WHERE id = ?1",
            [&id],
        )?;
        for _ in 0..2 {
            let store = Store::open(&path)?;
            let hub = Threads::new(store)?;
            let (_, items) = hub.read(&id).await?;
            assert_eq!(items.iter().filter(|i| matches!(&i.body, Body::Note { text } if text == ANSWER_AT_RESTART)).count(), 1);
            let thread = hub.get(&id)?.lock().await.thread.clone();
            assert_eq!(thread.title, "renamed");
            assert_eq!(thread.state, State::Failed);
            assert!(!thread.answer_unconfirmed);
        }
        Ok(())
    }

    /// An agent Styr lets go of at rest gets what is already in its input first. A later restart must not call that a lost answer.
    #[tokio::test]
    async fn an_agent_let_go_at_rest_leaves_no_answer_in_doubt() -> Result<()> {
        for archive in [false, true] {
            let dir = tempfile::tempdir()?;
            let (hub, handle, id, _line) = with_silent_engine(&dir.path().join("test.db")).await?;
            {
                let mut live = handle.lock().await;
                hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" }));
                live.thread.cwd = "ssh://example.invalid/tmp".into();
                live.thread.answer_unconfirmed = true;
                hub.changed(&mut live);
            }
            let on_disk = || -> Result<bool> { Ok(hub.store.threads()?.iter().any(|t| t.answer_unconfirmed)) };
            assert!(on_disk()?);
            if archive {
                hub.patch(&id, &json!({ "archived": true })).await?;
            } else {
                hub.stop_idle(-1).await;
            }
            assert!(!hub.has_engine(&id).await);
            assert!(!on_disk()?, "archive: {archive}");
        }
        Ok(())
    }

    /// Eight events under one tool ID. Keep replays even at the last step: a repeated result must never
    /// give a different command a known outcome.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_order_of_results_gives_a_command_the_result_of_another() -> Result<()> {
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        enum Event {
            Start,
            Result(usize),
            End,
        }

        async fn check_orders(group: Vec<(usize, Vec<Event>)>) -> Result<HashSet<String>> {
            let (hub, handle, _) = with_waiting(std::path::Path::new(":memory:")).await?;
            let mut live = handle.lock().await;
            for (case, events) in &group {
                live.tools.clear();
                live.results.clear();
                live.owed = Owed::default();
                let mut started = 0;
                for event in events {
                    match event {
                        Event::Start => {
                            let tool = json!({ "type": "tool_use", "id": "shared", "name": "Bash", "input": { "command": format!("{case}-{started}") } });
                            hub.on_assistant(&mut live, &json!({ "content": [tool] }));
                            started += 1;
                        }
                        Event::Result(n) => {
                            let said = json!([{ "type": "tool_result", "tool_use_id": "shared", "content": format!("{case}-{n}") }]);
                            hub.on_results(&mut live, &said);
                        }
                        Event::End => hub.end_turn(&mut live, "done", None),
                    }
                }
            }
            let mut known = HashSet::new();
            for item in hub.store.items(&live.thread.id)? {
                let Body::Tool { input, output, status, outcome_unknown, .. } = item.body else { continue };
                if status == "ok" && !outcome_unknown {
                    let command = input["command"].as_str().unwrap_or_default().to_string();
                    assert_eq!(output, command, "a command got the result of another");
                    known.insert(command);
                }
            }
            Ok(known)
        }

        let mut all = vec![];
        let mut left: Vec<Vec<Event>> = vec![vec![]];
        while let Some(events) = left.pop() {
            let started = events.iter().filter(|event| **event == Event::Start).count();
            if events.len() < 8 {
                let mut next: Vec<_> = (0..started).map(Event::Result).collect();
                if started < 4 {
                    next.push(Event::Start);
                }
                let owes = (0..started).any(|n| !events.contains(&Event::Result(n)));
                if owes && events.last() != Some(&Event::End) {
                    next.push(Event::End);
                }
                left.extend(next.into_iter().map(|event| [events.clone(), vec![event]].concat()));
            } else if matches!(events.last(), Some(Event::Result(_))) {
                all.push(events);
            }
        }

        assert_eq!(all.len(), 6_786);
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len(), "duplicate event order");

        // Commands one after another, each with its own result, are all as usual.
        let plain: Vec<_> = (0..4).flat_map(|n| [Event::Start, Event::Result(n)]).collect();
        let case = all.iter().position(|events| *events == plain).context("the plain case")?;

        // Distribute whole orders, keeping each command and its replays in one in-memory store.
        let mut groups: [Vec<_>; 4] = std::array::from_fn(|_| Vec::new());
        for (index, events) in all.into_iter().enumerate() {
            let group = index % groups.len();
            groups[group].push((index, events));
        }
        let mut jobs = tokio::task::JoinSet::new();
        for group in groups {
            jobs.spawn(check_orders(group));
        }
        let mut known = HashSet::new();
        while let Some(result) = jobs.join_next().await {
            known.extend(result??);
        }
        assert!((0..4).all(|n| known.contains(&format!("{case}-{n}"))));
        Ok(())
    }

    /// An engine can live for days and leave a result out in every turn. What is remembered of that has a limit, and past it no
    /// result is taken for a success.
    #[tokio::test]
    async fn owed_results_are_bounded_and_never_forgotten_into_a_success() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (hub, handle, _, _line) = with_silent_engine(&dir.path().join("test.db")).await?;
        let mut live = handle.lock().await;
        let starts = |id: &str| json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": id, "name": "Bash", "input": {} }] } });
        let result = |id: &str, said: &str| json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": said }] } });
        let shown = |hub: &Threads, live: &Live| {
            let Ok(items) = hub.store.items(&live.thread.id) else { return None };
            items.into_iter().rev().find_map(|i| match i.body {
                Body::Tool { status, outcome_unknown, .. } => Some((status, outcome_unknown)),
                _ => None,
            })
        };
        for n in 0..OWED_KEPT {
            live.owed.add(&format!("old-{n}"), 1);
        }
        assert!(!live.owed.full);
        // Full, but all are known, so an ordinary command is as before.
        hub.on_line(&mut live, &starts("ordinary"));
        hub.on_line(&mut live, &result("ordinary", "done"));
        assert_eq!(shown(&hub, &live), Some(("ok".into(), false)));
        assert_eq!(live.owed.results.len(), OWED_KEPT);

        // A turn ends without this one, and there is no room to remember it.
        hub.on_line(&mut live, &starts("one more"));
        hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" }));
        assert_eq!((live.owed.results.len(), live.owed.full), (OWED_KEPT, true));
        hub.on_line(&mut live, &starts("one more"));
        hub.on_line(&mut live, &result("one more", "late"));
        assert_eq!(shown(&hub, &live), Some(("stopped".into(), true)));

        // Nothing is left behind by results that do come.
        let mut owed = Owed::default();
        owed.add("a", 2);
        owed.settle("a");
        assert!(owed.has("a"));
        owed.settle("a");
        owed.settle("a");
        assert!(!owed.has("a") && owed.results.is_empty());
        Ok(())
    }

    /// An engine may finish a message without ever saying that it queued or started it. It lives for many turns, so what is
    /// remembered about such messages must not grow with them.
    #[tokio::test]
    async fn finished_messages_are_not_remembered_forever() -> Result<()> {
        for state in ["completed", "cancelled"] {
            for turns in [1, 100] {
                for unread_reply in [false, true] {
                    let case = format!("{state}, {turns} turns, unread reply: {unread_reply}");
                    let dir = tempfile::tempdir()?;
                    let (hub, handle, id, _line) = with_silent_engine(&dir.path().join("test.db")).await?;
                    if unread_reply {
                        handle.lock().await.reply("shared", json!({}));
                    }
                    let mut most = 0;
                    for _ in 0..turns {
                        hub.on_line(&mut *handle.lock().await, &json!({ "type": "system", "subtype": "init" }));
                        for _ in 0..200 / turns {
                            let uuid = uuid::Uuid::new_v4().to_string();
                            hub.send(&id, &uuid, "hello", vec![]).await?;
                            let mut live = handle.lock().await;
                            hub.on_line(&mut live, &message_state(&uuid, state));
                            assert!(live.sent.is_empty(), "{case}");
                            most = most.max(live.after_reply.len());
                        }
                        hub.on_line(&mut *handle.lock().await, &json!({ "type": "result", "subtype": "success" }));
                    }
                    // Without an unread reply there is nothing a late word about them could tell.
                    let room = if unread_reply { FINISHED_KEPT } else { 0 };
                    assert_eq!(most, room, "{case}");
                    assert_eq!(handle.lock().await.replies.len(), usize::from(unread_reply), "{case}: finishing is no receipt");
                }
            }
        }
        Ok(())
    }

    /// The receipt can arrive after the message left the live list. No later thread update need follow.
    #[tokio::test]
    async fn a_late_receipt_clears_the_answer_on_disk() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (hub, handle, id, _line) = with_silent_engine(&dir.path().join("test.db")).await?;
        {
            let mut live = handle.lock().await;
            live.reply("first", json!({}));
            live.unconfirmed = live.replied;
            live.thread.answer_unconfirmed = true;
            hub.changed(&mut live);
        }
        let uuid = uuid::Uuid::new_v4().to_string();
        hub.send(&id, &uuid, "hello", vec![]).await?;
        let mut live = handle.lock().await;
        hub.on_line(&mut live, &message_state(&uuid, "completed"));
        assert!(!live.sent.contains_key(&uuid));
        assert!(hub.store.threads()?[0].answer_unconfirmed);
        hub.on_line(&mut live, &message_state(&uuid, "started"));
        assert!(!hub.store.threads()?[0].answer_unconfirmed);
        Ok(())
    }

    /// The minute's retry keeps trying, saves the newest state and leaves a thread that is already saved alone.
    #[tokio::test]
    async fn a_refused_thread_save_is_tried_again_with_the_newest_state() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let (hub, handle, id, _line) = with_silent_engine(&path).await?;
        let disk = || -> Result<Thread> { hub.store.threads()?.pop().context("thread") };
        let sql = rusqlite::Connection::open(&path)?;
        sql.execute_batch("CREATE TRIGGER refuse BEFORE UPDATE ON threads BEGIN SELECT RAISE(FAIL, 'refused'); END;")?;
        let old = disk()?;
        hub.patch(&id, &json!({ "title": "first" })).await?;
        hub.stop_idle(IDLE_STOP).await;
        hub.patch(&id, &json!({ "title": "second" })).await?;
        hub.stop_idle(IDLE_STOP).await;
        assert_eq!(disk()?.title, old.title);
        assert!(handle.lock().await.thread_unsaved, "a retry that failed was taken for a save");
        sql.execute_batch("DROP TRIGGER refuse")?;
        hub.stop_idle(IDLE_STOP).await;
        assert_eq!(disk()?.title, "second");
        assert!(!handle.lock().await.thread_unsaved);
        sql.execute_batch("UPDATE threads SET data = json_set(data, '$.title', 'untouched')")?;
        hub.stop_idle(IDLE_STOP).await;
        assert_eq!(disk()?.title, "untouched", "saved without a failure to make up for");
        Ok(())
    }

    /// The engine was replaced to have a message read at once. A stop that comes before the next one has it gives it back.
    #[tokio::test]
    async fn a_stop_before_the_next_agent_has_the_message_counts() -> Result<()> {
        for stopped in [true, false] {
            let (hub, handle, uuid) = with_waiting(std::path::Path::new(":memory:")).await?;
            let id = {
                let mut live = handle.lock().await;
                (live.stopping, live.read_now) = (true, true);
                hub.replace_engine(&mut live);
                assert_eq!(live.next.front(), Some(&uuid));
                live.thread.id.clone()
            };
            if stopped {
                hub.stop(&id, false, None, None).await?;
            }
            hub.clone().read_next(id.clone()).await;
            // Sent again it has another ID. Its folder is gone, so it goes no further than that.
            let kept = hub.items(&*handle.lock().await)?.iter().any(|i| matches!(&i.body, Body::User { uuid: u, .. } if *u == uuid));
            assert_eq!(kept, stopped);
        }
        Ok(())
    }

    /// Forgetting a finished message never frees an ID, and a late word about one still remembered counts as before.
    #[tokio::test]
    async fn a_late_word_about_a_finished_message_still_counts() -> Result<()> {
        for state in ["completed", "cancelled"] {
            for late in ["queued", "started"] {
                let dir = tempfile::tempdir()?;
                let (hub, handle, id, _line) = with_silent_engine(&dir.path().join("test.db")).await?;
                handle.lock().await.reply("first", json!({}));
                let mut uuids = vec![];
                for n in 0..FINISHED_KEPT + 2 {
                    if n == FINISHED_KEPT + 1 {
                        handle.lock().await.reply("second", json!({}));
                    }
                    let uuid = uuid::Uuid::new_v4().to_string();
                    hub.send(&id, &uuid, "hello", vec![]).await?;
                    uuids.push(uuid);
                }
                // Not finished, so never forgotten however many others are.
                let waiting = uuid::Uuid::new_v4().to_string();
                hub.send(&id, &waiting, "hello", vec![]).await?;
                handle.lock().await.reply("third", json!({}));
                let mut live = handle.lock().await;
                for uuid in &uuids {
                    // Said twice, it still takes only one place.
                    hub.on_line(&mut live, &message_state(uuid, state));
                    hub.on_line(&mut live, &message_state(uuid, state));
                }
                assert_eq!(live.after_reply.len(), FINISHED_KEPT + 1);
                let mut left = |uuid: &str| {
                    hub.on_line(&mut live, &message_state(uuid, late));
                    let mut ids: Vec<_> = live.replies.keys().cloned().collect();
                    ids.sort();
                    (ids.join(" "), live.after_reply.len())
                };
                // The oldest gives way first. The next word from the agent about a later message frees the ID instead.
                assert_eq!(left(&uuids[0]), ("first second third".into(), FINISHED_KEPT + 1));
                // Sent after the first reply only. The others like it have nothing more to tell.
                assert_eq!(left(&uuids[FINISHED_KEPT]), ("second third".into(), 2));
                assert_eq!(left(&uuids[FINISHED_KEPT + 1]), ("third".into(), 1));
                assert_eq!(left(&waiting), ("third".into(), 0));
            }
        }
        Ok(())
    }

    type Outcome = (String, Option<String>);

    /// The status and the choice of the only request.
    fn outcome(items: Vec<Item>) -> Outcome {
        let mut asks = items.into_iter().filter_map(|i| match i.body {
            Body::Ask { status, answer, .. } => Some((status, answer.and_then(|a| a["choice"].as_str().map(String::from)))),
            _ => None,
        });
        let only = asks.next().expect("a request");
        assert!(asks.next().is_none(), "one request");
        only
    }

    /// A request answered to an agent that never reads. Returns once the thread is let go with the answer on its way.
    async fn answered_unread(path: &std::path::Path, turn: bool, choice: &str) -> Result<OnItsWay<impl Send + use<>>> {
        let hub = Threads::new(Store::open(path)?)?;
        let cwd = path.parent().context("folder")?.to_string_lossy();
        hub.trust(&cwd)?;
        let id = hub.create(&cwd, None, None, false, "test").await?.id;
        let handle = hub.get(&id)?;
        let (proc, line) = Proc::never_reads();
        let request = {
            let mut live = handle.lock().await;
            (live.run, live.proc, live.turn) = (7, Some(proc), turn.then(now));
            let rules = json!([{ "type": "addRules", "behavior": "allow", "rules": [], "destination": "session" }]);
            let input = json!({ "command": "git push" });
            let asked = json!({ "subtype": "can_use_tool", "tool_name": "Bash", "input": input, "permission_suggestions": rules });
            hub.on_ask(&mut live, &json!({ "request_id": "engine", "request": asked }));
            let Body::Ask { request, .. } = &live.open[&live.asks["engine"]].body else { bail!("no request") };
            request.clone()
        };
        let (to, thread, chosen) = (hub.clone(), id.clone(), choice.to_string());
        let answer = tokio::spawn(async move { to.answer(&thread, &request, &chosen, None, None).await });
        while handle.try_lock().map_or(true, |live| live.answering.is_empty()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(outcome(hub.store.items(&id)?), ("open".into(), Some(choice.into())), "saved before it is sent");
        Ok(OnItsWay { hub, id, line, answer })
    }

    struct OnItsWay<L> {
        hub: Arc<Threads>,
        id: String,
        line: L,
        answer: tokio::task::JoinHandle<Result<()>>,
    }

    /// `then` happens before `settle` can know how the answer went. Returns what the windows read and what a server that
    /// starts now finds.
    async fn answer_overtaken(
        turn: bool,
        choice: &str,
        full: bool,
        then: fn(&Arc<Threads>, &mut Live),
    ) -> Result<(Outcome, Outcome, String)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let OnItsWay { hub, id, line, answer } = answered_unread(&path, turn, choice).await?;
        let mut heard = hub.listen();
        let db = rusqlite::Connection::open(&path)?;
        if full {
            db.execute_batch("CREATE TRIGGER full BEFORE UPDATE ON items BEGIN SELECT RAISE(ABORT, 'full'); END;")?;
        }
        let handle = hub.get(&id)?;
        then(&hub, &mut *handle.lock().await);
        drop(line);
        let late = tokio::time::timeout(Duration::from_secs(10), answer).await??;
        let error = late.expect_err("nobody is told that it was delivered");
        while let Ok(m) = heard.try_recv() {
            let m: Value = serde_json::from_str(&m)?;
            assert_ne!(m["item"]["status"], "allowed");
        }
        {
            let live = handle.lock().await;
            assert!(live.answering.is_empty() && live.asks.is_empty() && live.thread.wants.is_none());
        }
        let read = outcome(hub.read(&id).await?.1);
        db.execute_batch("DROP TRIGGER IF EXISTS full")?;
        drop((hub, handle));
        let after = Threads::new(Store::open(&path)?)?;
        Ok((read, outcome(after.read(&id).await?.1), error.to_string()))
    }

    /// The agent ends with an answer on its way, and that is heard before the answer is known to be lost.
    #[tokio::test]
    async fn the_choice_is_kept_when_the_end_of_the_agent_is_heard_first() -> Result<()> {
        for turn in [true, false] {
            for choice in ["allow", "allow_thread", "deny"] {
                for full in [false, true] {
                    let kept: Outcome = ("gone".into(), Some(choice.into()));
                    let (read, saved, error) =
                        answer_overtaken(turn, choice, full, |hub, live| hub.on_gone(live, Some(3), Why::Silent)).await?;
                    assert_eq!(error, "The agent ended. Styr could not confirm delivery of your answer.");
                    assert_eq!((read, saved), (kept.clone(), kept), "turn: {turn}, disk full: {full}");
                }
            }
        }
        Ok(())
    }

    /// A stop took the answer back, and then the agent ended. The request closes as stopped, never as the user's own no or yes.
    #[tokio::test]
    async fn an_answer_a_stop_took_back_is_not_the_users_own_no() -> Result<()> {
        for choice in ["allow", "deny"] {
            let found = answer_overtaken(true, choice, false, |hub, live| {
                live.stopping = true;
                live.take_back_answers();
                hub.on_gone(live, Some(3), Why::Silent);
            });
            let stopped: Outcome = ("denied".into(), None);
            assert_eq!(found.await?, (stopped.clone(), stopped, "The agent was stopped before it got your answer.".into()));
        }
        Ok(())
    }

    /// Styr itself ends with an answer on its way. The next start keeps the choice, and never as something the agent got.
    #[tokio::test]
    async fn a_restart_keeps_a_choice_that_was_on_its_way() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let OnItsWay { hub, id, line, answer } = answered_unread(&path, true, "allow").await?;
        hub.shut_down().await;
        drop(line);
        assert!(tokio::time::timeout(Duration::from_secs(10), answer).await??.is_err());
        drop(hub);
        let after = Threads::new(Store::open(&path)?)?;
        assert_eq!(outcome(after.read(&id).await?.1), ("gone".into(), Some("allow".into())));
        Ok(())
    }

    #[tokio::test]
    async fn background_question_saved_before_thread_status_expires_on_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let hub = Threads::new(Store::open(&path)?)?;
        let cwd = dir.path().to_string_lossy();
        hub.trust(&cwd)?;
        let idle = hub.create(&cwd, None, None, false, "idle").await?.id;
        let broken = hub.create(&cwd, None, None, false, "broken").await?.id;
        let healthy = hub.create(&cwd, None, None, false, "healthy").await?.id;

        // Persist the background request but interrupt the following thread-state write.
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch("CREATE TRIGGER cut BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT,'cut'); END;")?;
        for id in [&idle, &broken] {
            let handle = hub.get(id)?;
            let mut live = handle.lock().await;
            hub.on_ask(
                &mut live,
                &json!({
                    "request_id": "old",
                    "request": {"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo test"}}
                }),
            );
            assert_eq!(live.thread.state, State::NeedsYou);
        }
        drop(hub);
        db.execute_batch("DROP TRIGGER cut; DROP INDEX IF EXISTS open_questions;")?;
        db.execute("INSERT INTO items(thread,data) VALUES (?1,'bad JSON')", [&broken])?;
        let damaged = db.last_insert_rowid();
        let store = Store::open(&path)?;
        assert!(store.threads()?.iter().all(|t| t.state == State::Idle));
        let body = Body::User { uuid: "pending".into(), text: "keep".into(), images: vec![], status: "queued".into() };
        store.add_item(&broken, &mut Item { id: 0, ts: now(), body })?;
        drop(store);
        let history = || -> rusqlite::Result<Vec<String>> {
            db.prepare("SELECT data FROM items WHERE thread = ?1 ORDER BY id")?.query_map([&broken], |row| row.get(0))?.collect()
        };
        let original = history()?;

        for _ in 0..2 {
            let hub = Threads::new(Store::open(&path)?)?;
            let (_, items) = hub.read(&idle).await?;
            assert!(matches!(&items[0].body, Body::Ask { status, answer: None, .. } if status == "gone"));
            assert_eq!(items.len(), 2, "one request and one restart notice");
            for choice in ["allow", "allow_thread", "deny"] {
                assert!(hub.answer(&idle, "old", choice, None, None).await.is_err());
            }
            assert!(hub.read(&broken).await.expect_err("damaged history").to_string().contains("thread history"));
            let raw: String = db.query_row("SELECT data FROM items WHERE id = ?1", [damaged], |r| r.get(0))?;
            assert_eq!(raw, "bad JSON");
            assert_eq!(history()?, original, "unreadable history must stay intact");
            assert!(hub.read(&healthy).await?.1.is_empty());
            hub.patch(&healthy, &json!({"title":"still usable"})).await?;
            assert_eq!(hub.runs.load(Ordering::Relaxed), 0);
        }
        Ok(())
    }

    #[tokio::test]
    async fn damaged_interrupted_history_leaves_other_threads_available() -> Result<()> {
        for state in [State::Working, State::NeedsYou] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("test.db");
            let (hub, handle, _) = with_waiting(&path).await?;
            let mut broken = hub.list().await.remove(0);
            broken.state = state;
            hub.store.save_thread(&broken)?;
            let folder = dir.path().to_string_lossy();
            hub.trust(&folder)?;
            let healthy = hub.create(&folder, None, None, false, "healthy").await?.id;
            let body = Body::Text { text: "find me".into(), done: true };
            hub.store.add_item(&healthy, &mut Item { id: 0, ts: 1, body })?;
            drop(handle);
            drop(hub);

            let db = rusqlite::Connection::open(&path)?;
            db.execute("INSERT INTO items(thread,data) VALUES (?1,'bad JSON')", [&broken.id])?;
            let damaged = db.last_insert_rowid();
            for _ in 0..2 {
                let hub = Threads::new(Store::open(&path)?)?;
                let list = hub.list().await;
                assert_eq!(list.len(), 2);
                let failed = list.iter().find(|t| t.id == broken.id).context("missing thread")?;
                assert_eq!(failed.state, State::Failed);
                assert!(failed.unread && failed.wants.is_none() && failed.activity.is_none());
                let err = hub.read(&broken.id).await.expect_err("must report unreadable history");
                assert!(err.to_string().contains("thread history"));
                assert!(hub.warm(&broken.id).await.is_err());
                assert!(hub.send(&broken.id, &uuid::Uuid::new_v4().to_string(), "no", vec![]).await.is_err());
                assert_eq!(hub.runs.load(Ordering::Relaxed), 0);
                assert_eq!(hub.read(&healthy).await?.1.len(), 1);
                assert_eq!(hub.store.search("find me")?, [(healthy.clone(), "find me".to_string())]);
                hub.patch(&healthy, &json!({"title":"still usable"})).await?;
                let raw: String = db.query_row("SELECT data FROM items WHERE id = ?1", [damaged], |r| r.get(0))?;
                assert_eq!(raw, "bad JSON");
            }
            // Repair only the synthetic row. The original request and picture must still be there.
            db.execute(
                "UPDATE items SET data = ?1 WHERE id = ?2",
                rusqlite::params![r#"{"id":0,"kind":"note","ts":1,"text":"fixed"}"#, damaged],
            )?;
            let hub = Threads::new(Store::open(&path)?)?;
            assert_eq!(hub.read(&broken.id).await?.1.len(), 5);
            assert_eq!(kept(&path, &broken.id)?, ["1 keep me uncertain [7]"]);
            assert!(!hub.has_engine(&broken.id).await);
        }
        Ok(())
    }

    async fn take_back(hub: &Arc<Threads>, handle: &Mutex<Live>, id: &str, uuid: &str) -> Result<()> {
        let cancelled = async {
            let mut live = handle.lock().await;
            hub.on_line(&mut live, &json!({"type":"command_lifecycle", "command_uuid":uuid, "state":"cancelled"}));
        };
        tokio::join!(biased; hub.withdraw(id, uuid), cancelled).0
    }

    #[tokio::test]
    async fn cancellation_without_result_only_releases_an_unread_first_message() -> Result<()> {
        for first in [true, false] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("test.db");
            let (hub, handle, uuid) = with_waiting(&path).await?;
            let id = {
                let mut live = handle.lock().await;
                if first {
                    live.first = live.sent[&uuid];
                }
                hub.doing(&mut live, "waiting", None);
                live.thread.id.clone()
            };
            take_back(&hub, &handle, &id, &uuid).await?;
            let live = handle.lock().await;
            let expected = if first { State::Idle } else { State::Working };
            assert_eq!(live.thread.state, expected);
            assert_eq!(hub.store.threads()?[0].state, expected);
            assert_eq!(live.turn.is_none(), first);
            assert_eq!(live.thread.activity.is_none(), first);
            assert_eq!(live.thread.unsent, 0);
            assert!(kept(&path, &id)?.is_empty());
        }
        Ok(())
    }

    #[tokio::test]
    async fn cancellation_distinguishes_a_previous_read_from_work_awaiting_result() -> Result<()> {
        for previous in [true, false] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("test.db");
            let (hub, handle, first) = with_waiting(&path).await?;
            let id = {
                let mut live = handle.lock().await;
                live.first = live.sent[&first];
                hub.doing(&mut live, "waiting", None);
                // The other command either awaits a late completion from the last turn,
                // or starts and completes during this turn before its result arrives.
                let status = if previous { "read" } else { "queued" };
                let body = Body::User { uuid: "other".into(), text: "B".into(), images: vec![], status: status.into() };
                let other = hub.add(&mut live, body);
                live.sent.insert("other".into(), other.id);
                live.open.insert(other.id, other);
                if !previous {
                    for state in ["started", "completed"] {
                        hub.on_line(&mut live, &json!({"type":"command_lifecycle","command_uuid":"other","state":state}));
                    }
                }
                live.thread.id.clone()
            };
            take_back(&hub, &handle, &id, &first).await?;
            let mut live = handle.lock().await;
            if previous {
                hub.on_line(&mut live, &json!({"type":"command_lifecycle","command_uuid":"other","state":"completed"}));
            } else {
                assert!(live.turn.is_some());
                hub.on_line(&mut live, &json!({"type":"result","subtype":"success"}));
            }
            assert!(live.turn.is_none());
            assert_eq!(live.thread.state, State::Idle);
            let rows = hub.store.items(&id)?;
            assert_eq!(rows.iter().filter(|i| matches!(i.body, Body::User { .. })).count(), 1);
            assert_eq!(rows.iter().filter(|i| matches!(i.body, Body::Turn { .. })).count(), usize::from(!previous));
        }
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_the_first_message_promotes_the_next_until_read_or_withdrawn() -> Result<()> {
        for withdraw_next in [false, true] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("test.db");
            let (hub, handle, first) = with_waiting(&path).await?;
            let next = uuid::Uuid::now_v7().to_string();
            let (id, second) = {
                let mut live = handle.lock().await;
                live.first = live.sent[&first];
                hub.doing(&mut live, "waiting", None);
                let body = Body::User { uuid: next.clone(), text: "B".into(), images: vec![], status: "queued".into() };
                let mut item = Item { id: 0, ts: now(), body };
                assert!(hub.store.take_message(&live.thread.id, &mut item, &[])?);
                let second = item.id;
                live.sent.insert(next.clone(), second);
                live.open.insert(second, item);
                (live.thread.id.clone(), second)
            };
            take_back(&hub, &handle, &id, &first).await?;
            {
                let live = handle.lock().await;
                assert_eq!(live.first, second);
                assert!(live.turn.is_some());
                assert_eq!(live.thread.state, State::Working);
            }
            if withdraw_next {
                take_back(&hub, &handle, &id, &next).await?;
            } else {
                let mut live = handle.lock().await;
                hub.on_line(&mut live, &json!({"type":"command_lifecycle","command_uuid":next,"state":"started"}));
                hub.on_line(&mut live, &json!({"type":"result","subtype":"success"}));
                hub.on_line(&mut live, &json!({"type":"command_lifecycle","command_uuid":next,"state":"completed"}));
            }
            assert!(handle.lock().await.turn.is_none());
            drop(handle);
            for threads in [hub, Threads::new(Store::open(&path)?)?] {
                let t = threads.list().await.remove(0);
                assert_eq!((t.state, t.unsent), (State::Idle, 0));
                let (_, rows) = threads.read(&id).await?;
                let expected = usize::from(!withdraw_next);
                assert_eq!(rows.iter().filter(|i| matches!(i.body, Body::Turn { .. })).count(), expected);
                let users: Vec<_> = rows.iter().filter(|i| matches!(i.body, Body::User { .. })).collect();
                assert_eq!(users.len(), expected);
                if !withdraw_next {
                    assert!(matches!(&users[0].body, Body::User { uuid, text, status, .. }
                        if uuid == &next && text == "B" && status == "read"));
                }
            }
        }
        Ok(())
    }

    async fn interrupted_question_recovery(cut: &str) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let hub = Threads::new(Store::open(&path)?)?;
        let cwd = dir.path().to_string_lossy();
        hub.trust(&cwd)?;
        let id = hub.create(&cwd, None, None, false, "background").await?.id;
        // Two requests reached disk before the thread's idle state could change.
        for request in ["a", "b"] {
            let body = Body::Ask {
                request: request.into(),
                tool_id: None,
                what: "permission".into(),
                tool: "Bash".into(),
                input: json!({}),
                rules: vec![],
                reason: None,
                status: "open".into(),
                answer: None,
            };
            hub.store.add_item(&id, &mut Item { id: 0, ts: now(), body })?;
        }
        let original = serde_json::to_value(hub.store.items(&id)?)?;
        drop(hub);

        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch("UPDATE threads SET data = json_set(data, '$.error', 'from an earlier turn')")?;
        db.execute_batch(cut)?;
        assert!(Threads::new(Store::open(&path)?).is_err());
        db.execute_batch("DROP TRIGGER cut")?;
        let store = Store::open(&path)?;
        assert_eq!(store.threads()?[0].state, State::Idle);
        assert_eq!(serde_json::to_value(store.items(&id)?)?, original, "partial restart committed");
        drop(store);

        for _ in 0..2 {
            let hub = Threads::new(Store::open(&path)?)?;
            let thread = hub.list().await.remove(0);
            assert_eq!(thread.state, State::Failed);
            assert!(thread.unread && thread.activity.is_none() && thread.wants.is_none());
            assert_eq!(thread.error, None, "a restart is no error");
            let (_, items) = hub.read(&id).await?;
            assert_eq!(items.len(), 3);
            assert!(matches!(items[2].body, Body::Note { .. }));
            for item in &items[..2] {
                let Body::Ask { request, status, answer: None, .. } = &item.body else { anyhow::bail!("unexpected decision") };
                assert_eq!(status, "gone");
                for choice in ["allow", "allow_thread", "deny"] {
                    assert!(hub.answer(&id, request, choice, None, None).await.is_err());
                }
            }
            assert_eq!(hub.runs.load(Ordering::Relaxed), 0);
        }
        Ok(())
    }

    #[tokio::test]
    async fn question_recovery_rolls_back_when_notice_fails() -> Result<()> {
        interrupted_question_recovery("CREATE TRIGGER cut BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT,'notice'); END;").await
    }

    #[tokio::test]
    async fn question_recovery_rolls_back_when_status_fails() -> Result<()> {
        interrupted_question_recovery("CREATE TRIGGER cut BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT,'status'); END;").await
    }
}
