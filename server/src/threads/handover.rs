//! Moves a conversation between a terminal and Styr. Both can write to it, but neither sees what the other has added since it
//! read it, so only one may have it at a time.
use super::*;
use crate::claude::conversations::{self, Conversation};
use crate::terminal::{self, Command};

const FROM_TERMINAL: &str = "This conversation began outside Styr. What was said before is not shown here, but the agent has it.";
const NEWER: &str = "The conversation has newer messages than Styr has followed, probably from a terminal. They are not shown here, but the \
                     agent has them.";
const MEANWHILE: &str = "Something was written in this conversation from a terminal while the agent worked here. It is not shown here, and the \
                         agent may not have all of it.";
const OPEN: &str = "This conversation is open in a terminal. Close it there first, then send again.";
const UNCHECKED: &str =
    "Styr could not check whether this conversation is still open in a terminal. Send only if you have closed it there.";
const STILL_RUNS: &str = "Something the agent started here still runs in the background. Stop it first, then try again.";
const STAYS: &str = "The agent here has not ended yet. Wait a moment, then try again.";
const STAYS_THERE: &str = "The agent on the other computer has not ended yet, so it may still write in this conversation. Wait a moment, then \
                           try again. Go on only if you have checked on that computer that it has ended.";
const LOST: &str = "Styr lost the connection to an agent on the other computer, or had to cut it, so that agent may still work in this \
                    conversation. Go on only if you have checked on that computer that it has ended.";
const BUSY: &str = "The agent has begun something new, so nothing was stopped.";
const STOPPED: &str = "You stopped what the agent had left running in the background.";
/// Claude Code saves its last words a moment after it has told them.
const SETTLING: i64 = 1000;
/// How long an agent gets to end by itself. Claude Code first ends what it has started.
const ENDING: Duration = Duration::from_secs(10);

/// Styr does not know if someone else has the conversation, and only the user can.
#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Unchecked {
    Terminal,
    /// Styr's own agent on another computer, which has been told to end.
    Agent,
    /// The same, when the connection to it is gone. The window says the same thing back.
    #[serde(rename = "agent")]
    Lost,
}

impl std::fmt::Display for Unchecked {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Terminal => UNCHECKED,
            Self::Agent => STAYS_THERE,
            Self::Lost => LOST,
        })
    }
}
impl std::error::Error for Unchecked {}

/// What Styr is about to do with a conversation.
#[derive(Clone, Copy)]
pub(super) enum For {
    /// Start an agent ahead of the next message.
    Warmth,
    /// `closed`: the user says that no terminal has it, or that the agent Styr told them of has ended.
    Message { closed: bool },
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Elsewhere {
    Open,
    Free,
    Unknown,
}

impl Threads {
    /// Earlier conversations in a folder the user has approved, and the thread each one already has here.
    pub async fn earlier(&self, folder: &str) -> Result<Value> {
        self.may_look(folder)?;
        let folder = folder.to_string();
        let (found, more) = crate::api::while_wanted(move |wanted| {
            let home = conversations::home().context("There is no home folder.")?;
            Ok(conversations::list(&home, &folder, wanted))
        })
        .await?;
        let threads = self.list().await;
        let told = found.into_iter().map(|c: Conversation| {
            let thread = threads.iter().find(|t| t.session.as_deref().is_some_and(|s| conversations::same(s, &c.id)));
            let mut about = json!(c);
            about["thread"] = json!(thread.map(|t| &t.id));
            about
        });
        Ok(json!({ "conversations": told.collect::<Vec<_>>(), "more": more }))
    }

    fn may_look(&self, folder: &str) -> Result<()> {
        if crate::ssh::parse(folder)?.is_some() {
            bail!("Styr can only look for earlier conversations on this computer.");
        }
        if !self.trusts(folder)? {
            bail!("You have not marked this folder as trusted: {folder}");
        }
        Ok(())
    }

    /// Whether a new thread may go on with a conversation. Asked while no other thread can begin.
    pub(super) async fn may_carry_on(&self, folder: &str, copy: bool, conversation: &str) -> Result<()> {
        self.may_look(folder)?;
        if copy {
            bail!("An earlier conversation goes on in the folder it was in, not in a separate copy.");
        }
        let (at, id) = (folder.to_string(), conversation.to_string());
        let here = tokio::task::spawn_blocking(move || conversations::home().is_some_and(|home| conversations::is_in(&home, &at, &id)));
        // Claude Code would look for it in every folder.
        if !here.await? {
            bail!("Styr cannot find this conversation in {folder} any more. Nothing was sent.");
        }
        if let Some(thread) =
            self.list().await.into_iter().find(|t| t.session.as_deref().is_some_and(|s| conversations::same(s, conversation)))
        {
            bail!("This conversation is already in Styr, in the thread \"{}\". Go on there. Nothing was sent.", thread.title);
        }
        Ok(())
    }

    /// Refuses a conversation that is known to be open. Not asked while others wait.
    pub(super) async fn is_free(folder: &str, conversation: &str) -> Result<()> {
        if elsewhere(folder, conversation, None).await == Elsewhere::Open {
            bail!(OPEN);
        }
        Ok(())
    }

    pub(super) fn from_terminal() -> Item {
        Item { id: 0, ts: now(), body: Body::Note { text: FROM_TERMINAL.into() } }
    }

    /// Lets go of the conversation and tells how to go on with it in a terminal, once the agent here has ended. `closed`: the user
    /// says that the one on another computer has.
    pub async fn hand_over(&self, id: &str, closed: bool) -> Result<Vec<Command>> {
        let live = self.get(id)?;
        let _door = self.door(id)?.lock_owned().await;
        let mut live = self.locked(&live).await?;
        let session = live.thread.session.clone().context("There is no conversation to carry on yet. Send a message first.")?;
        if live.turn.is_some() || !live.sent.is_empty() {
            bail!("The agent is not done here. Wait for it or stop it first, so that two do not work at once.");
        }
        if !live.rests() {
            bail!(STILL_RUNS);
        }
        let t = &live.thread;
        // The terminal must never ask less than the thread does. An agent can go to plan mode by itself.
        let plans = t.mode_now.as_deref() == Some("plan");
        let mode = if plans { Some("plan") } else { t.mode.as_deref().or(t.mode_dropped.then_some("default")) };
        let commands = terminal::commands(&t.cwd, &session, mode, t.model.as_deref())?;
        live.returned = false;
        // Asked again, nothing is new, and no window has to hear of it.
        if live.proc.is_some() || !live.thread.terminal {
            live.let_go();
            live.thread.mode_now = plans.then(|| "plan".into());
            live.thread.terminal = true;
            self.changed(&mut live);
        }
        let (remote, leaving) = (live.is_remote(), live.leaving());
        let handle = OwnedMutexGuard::mutex(&live).clone();
        drop(live);
        over(leaving, remote, closed, false).await?;
        let mut live = self.locked(&handle).await?;
        live.leaving();
        if let Some(told) = live.lost
            && !(closed && told)
        {
            live.lost = Some(true);
            return Err(Unchecked::Lost.into());
        }
        live.lost = None;
        Ok(commands)
    }

    /// Stops what an agent at rest has left running. Only its end does that for certain, and its next start remembers the talk.
    pub async fn stop_background(&self, id: &str) -> Result<()> {
        let live = self.get(id)?;
        let mut live = self.locked(&live).await?;
        if live.background.is_empty() {
            return Ok(());
        }
        // A message can be in its input already, though the next turn has not begun.
        if live.turn.is_some() || !live.sent.is_empty() || !live.asks.is_empty() {
            bail!(BUSY);
        }
        live.background.clear();
        live.let_go();
        self.add(&mut live, Body::Note { text: STOPPED.into() });
        self.changed(&mut live);
        if !live.is_remote() {
            // Claude Code ends what it started before it ends itself, so it is killed only if it does not.
            tokio::spawn(over(live.leaving(), false, false, false));
        }
        Ok(())
    }

    /// Before Styr goes on: makes sure nobody else has the conversation, and that its own agent does not go on with an older
    /// memory of it. Gives the thread back locked. Everything slow happens while it is not, so the caller holds its door.
    pub(super) async fn catch_up(&self, id: &str, what: For) -> Result<OwnedMutexGuard<Live>> {
        let handle = self.get(id)?;
        let closed = matches!(what, For::Message { closed: true });
        loop {
            let mut live = self.locked(&handle).await?;
            // What comes in the middle of a turn goes to the agent that is at it.
            let Some(session) = live.thread.session.clone().filter(|_| live.turn.is_none() && live.sent.is_empty()) else {
                return Ok(live);
            };
            let marked = live.thread.terminal;
            if matches!(what, For::Warmth) && marked && live.proc.is_some() {
                // The message replaces it anyway.
                return Ok(live);
            }
            if live.is_remote() {
                // Nobody here can see what a terminal over there adds or has.
                if live.proc.is_some() {
                    if !marked {
                        return Ok(live);
                    }
                    self.replace(live, closed).await?;
                    continue;
                }
                let leaving = live.leaving();
                if leaving.is_empty() {
                    return Ok(live);
                }
                drop(live);
                over(leaving, true, closed, false).await?;
                continue;
            }
            if !self.trusts(&live.thread.cwd).unwrap_or(false) {
                return Ok(live);
            }
            if live.proc.is_none() && !live.leaving().is_empty() {
                // Stopped or let go, it can still write until it has ended.
                let leaving = live.leaving();
                drop(live);
                let Some(last) = leaving.iter().find(|e| e.has_workers()).cloned() else {
                    over(leaving, false, false, false).await?;
                    continue;
                };
                // Never killed for a message. `ensure` refuses to start another, and the message is kept.
                if last.clone().within(copy::ENDING).await {
                    continue;
                }
                last.tell();
                return self.locked(&handle).await;
            }
            let before = live.at();
            let told = live.thread.followed.unwrap_or(live.thread.created);
            let (updated, pid) = (live.thread.updated, live.proc.as_ref().and_then(|p| p.pid));
            let (cwd, known) = (live.thread.cwd.clone(), live.stamp.filter(|_| !marked));
            drop(live);

            let (at, of) = (cwd.clone(), session.clone());
            let look = move |known| conversations::latest(&conversations::home()?, &at, &of, known);
            let again = look.clone();
            let found = tokio::task::spawn_blocking(move || look(known)).await?;
            // By the time, or by who wrote it: what a terminal adds during a turn is older than the end of the turn.
            let after = found.is_some_and(|f| f.said > told.max(updated + SETTLING));
            let typed = found.and_then(|f| f.typed.filter(|at| f.marked && *at > told));
            let grown = after || typed.is_some();
            if !marked && !grown {
                live = self.locked(&handle).await?;
                if live.at() != before {
                    continue;
                }
                live.stamp = found.map(|f| f.stamp).or(live.stamp);
                return Ok(live);
            }

            let mut there = elsewhere(&cwd, &session, pid).await;
            // One can have written and closed while the list was asked for.
            let stamp = found.map(|f| f.stamp);
            let same = tokio::task::spawn_blocking(move || again(stamp)).await?.is_none();
            live = self.locked(&handle).await?;
            if live.at() != before {
                continue;
            }
            // The user has been back once, no terminal has it, and all that was said since came from here. Then the agent knows
            // all of it, and the command no longer matters. Anything less than that leaves the mark.
            let free = there == Elsewhere::Free || there == Elsewhere::Unknown && closed;
            let known = found.is_some_and(|f| f.marked) && same && !grown;
            if matches!(what, For::Message { .. }) && marked && live.returned && free && known {
                live.thread.terminal = false;
                live.stamp = found.map(|f| f.stamp);
                self.changed(&mut live);
                return Ok(live);
            }
            if live.proc.is_some() || !live.leaving().is_empty() {
                if !live.rests() {
                    match there {
                        Elsewhere::Open => bail!(OPEN),
                        Elsewhere::Unknown if marked && !closed => return Err(Unchecked::Terminal.into()),
                        _ => bail!(STILL_RUNS),
                    }
                }
                live = self.replace(live, closed).await?;
                if live.turn.is_some() || !live.sent.is_empty() || live.proc.is_some() || live.thread.cwd != cwd {
                    continue;
                }
                if there == Elsewhere::Open {
                    // It can have been Styr's own, which has now ended. Only a clear no says so, not a missing answer.
                    let before = live.at();
                    drop(live);
                    if elsewhere(&cwd, &session, None).await == Elsewhere::Free {
                        there = Elsewhere::Free;
                    }
                    live = self.locked(&handle).await?;
                    if live.at() != before {
                        continue;
                    }
                }
            }
            match there {
                Elsewhere::Open => bail!(OPEN),
                Elsewhere::Unknown if marked && !closed => return Err(Unchecked::Terminal.into()),
                _ => {}
            }
            if let Some(found) = found.filter(|_| grown) {
                // Remembered as told up to here, also after a restart.
                live.thread.followed = Some(if after { found.said } else { told }.max(typed.unwrap_or(told)));
                let during = typed.is_some_and(|at| at <= updated);
                self.add(&mut live, Body::Note { text: if during { MEANWHILE } else { NEWER }.into() });
                self.changed(&mut live);
            }
            live.stamp = found.map(|f| f.stamp).or(live.stamp);
            if let For::Message { .. } = what {
                live.returned = true;
            }
            return Ok(live);
        }
    }

    async fn locked(&self, live: &Arc<Mutex<Live>>) -> Result<OwnedMutexGuard<Live>> {
        let live = live.clone().lock_owned().await;
        self.still_open()?;
        Ok(live)
    }

    /// Ends the agent at rest and waits for that with the thread unlocked.
    async fn replace(&self, mut live: OwnedMutexGuard<Live>, closed: bool) -> Result<OwnedMutexGuard<Live>> {
        if !live.rests() {
            bail!(STILL_RUNS);
        }
        live.let_go();
        let (remote, leaving) = (live.is_remote(), live.leaving());
        let handle = OwnedMutexGuard::mutex(&live).clone();
        drop(live);
        over(leaving, remote, closed, true).await?;
        self.locked(&handle).await
    }
}

impl Live {
    /// Nothing is going on that the end of the engine would cut off.
    pub(super) fn rests(&self) -> bool {
        self.turn.is_none() && self.sent.is_empty() && self.background.is_empty() && self.asks.is_empty()
    }

    fn is_remote(&self) -> bool {
        self.thread.cwd.starts_with("ssh://")
    }

    /// What must be as it was when the thread is locked again, for what was found meanwhile to count.
    fn at(&self) -> (u64, bool, usize, usize, usize, bool, Option<String>, String) {
        let t = &self.thread;
        let session = t.session.clone();
        (self.run, self.turn.is_some(), self.sent.len(), self.background.len(), self.asks.len(), t.terminal, session, t.cwd.clone())
    }

    /// Those that have been told to end and have not.
    fn leaving(&mut self) -> Vec<claude::Ending> {
        let remote = self.is_remote();
        let gone = self.leaving.extract_if(.., |e| e.is_over());
        if gone.filter(|e| remote && !e.is_clean()).count() > 0 {
            self.lost = Some(false);
        }
        self.leaving.clone()
    }

    /// When Styr itself ends, nobody is left to wait for them.
    pub(super) fn end_leaving(&mut self) {
        if !self.is_remote() {
            self.leaving().iter().for_each(claude::Ending::kill);
        }
    }

    /// Closes the engine's input, which ends it when it has read what is there.
    pub(super) fn close_engine(&mut self) {
        self.leaving();
        self.leaving.extend(self.proc.take().map(Proc::close));
        self.run = 0;
    }

    /// The next message starts one that reads the conversation again.
    pub(super) fn let_go(&mut self) {
        self.close_engine();
        self.stale = false;
        self.thread.answer_unconfirmed = false;
        self.thread.mode_now = None;
    }
}

/// Waits for agents to end, and kills those on this computer that do not. The end of an ssh does not prove the end of an agent over
/// there, so it is killed only when the user has been told of it and says that the agent has ended (`closed`).
/// `spare`: nor is one whose workers a kill would end too.
async fn over(leaving: Vec<claude::Ending>, remote: bool, closed: bool, spare: bool) -> Result<()> {
    let until = tokio::time::Instant::now() + ENDING;
    for mut one in leaving {
        let sure = remote && closed && one.is_told();
        if !sure && one.within(until.saturating_duration_since(tokio::time::Instant::now())).await {
            continue;
        }
        if remote && !sure {
            one.tell();
            return Err(Unchecked::Agent.into());
        }
        if spare && one.has_workers() {
            bail!(STAYS);
        }
        if sure {
            one.vouch();
        }
        one.kill();
        if !one.within(Duration::from_secs(2)).await {
            bail!(STAYS);
        }
    }
    Ok(())
}

/// Whether another Claude Code has the conversation now, by its own documented list. An older one has no such list.
async fn elsewhere(folder: &str, session: &str, ours: Option<u32>) -> Elsewhere {
    let Some(program) = claude::find() else { return Elsewhere::Unknown };
    let Some(said) = run(folder, &program.to_string_lossy(), &claude::WHO).await else { return Elsewhere::Unknown };
    match claude::is_open(&said, session, ours) {
        Some(true) => Elsewhere::Open,
        Some(false) => Elsewhere::Free,
        None => Elsewhere::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nobody here can see what a terminal over there has added.
    #[tokio::test]
    async fn a_remote_agent_does_not_stay_once_the_command_is_out() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let hub = Threads::new(Store::open(&folder.path().join("test.db"))?)?;
        hub.trust("ssh://box/tmp/project")?;
        for (terminal, stays) in [(false, true), (true, false)] {
            let mut live = hub.new_live("ssh://box/tmp/project", None, None)?;
            let (proc, _line) = Proc::never_reads();
            (live.proc, live.thread.session, live.thread.terminal) = (Some(proc), Some("one".into()), terminal);
            live.turn = Some(now());
            hub.renew(&mut live);
            assert!(live.proc.is_some(), "it still works");
            hub.end_turn(&mut live, "done", None);
            assert_eq!(live.proc.is_some(), stays);
            assert_eq!(live.thread.terminal, terminal, "the command can be used again at any time");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_thread_at_work_keeps_its_conversation() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let hub = Threads::new(Store::open(&folder.path().join("test.db"))?)?;
        hub.trust("ssh://box/tmp/project")?;
        let mut live = hub.new_live("ssh://box/tmp/project", None, None)?;
        let (id, (proc, _line)) = (live.thread.id.clone(), Proc::never_reads());
        live.proc = Some(proc);
        let live = Arc::new(Mutex::new(live));
        hub.list_live(&id, &live)?;
        assert!(hub.hand_over(&id, false).await.is_err(), "there is no conversation yet");
        live.lock().await.thread.session = Some("one".into());
        live.lock().await.background.insert("task".into());
        assert!(hub.hand_over(&id, false).await.is_err(), "something still runs in the background");
        assert!(live.lock().await.proc.is_some() && !live.lock().await.thread.terminal);
        live.lock().await.background.clear();
        assert_eq!(hub.hand_over(&id, false).await?.len(), 2);
        assert!(live.lock().await.proc.is_none());
        Ok(())
    }

    /// The choice is only Styr's until an agent has run with it, and must not be lost on the way to a terminal.
    #[tokio::test]
    async fn the_terminal_never_asks_less_than_the_thread() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let hub = Threads::new(Store::open(&folder.path().join("test.db"))?)?;
        hub.trust("ssh://box/tmp/project")?;
        let mut live = hub.new_live("ssh://box/tmp/project", None, Some("acceptEdits".into()))?;
        let id = live.thread.id.clone();
        live.thread.session = Some("one".into());
        let live = Arc::new(Mutex::new(live));
        hub.list_live(&id, &live)?;
        let given = async || -> Result<String> { Ok(hub.hand_over(&id, false).await?[0].command.replace(['\'', '\\'], "")) };
        assert!(given().await?.contains("--permission-mode acceptEdits"));
        // The agent went to plan mode by itself. Also the second time.
        live.lock().await.thread.mode_now = Some("plan".into());
        for _ in 0..2 {
            assert!(given().await?.contains("--permission-mode plan"));
        }
        // Taken back, the conversation still ends in it, and a terminal would restore that.
        hub.patch(&id, &json!({ "mode": null })).await?;
        assert!(given().await?.contains("--permission-mode default"));
        let mut news = hub.listen();
        given().await?;
        assert!(news.try_recv().is_err(), "nothing was new");
        Ok(())
    }

    #[tokio::test]
    async fn stop_ends_what_runs_in_the_background() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let hub = Threads::new(Store::open(&folder.path().join("test.db"))?)?;
        hub.trust("ssh://box/tmp/project")?;
        let mut live = hub.new_live("ssh://box/tmp/project", None, None)?;
        let (id, (proc, _line)) = (live.thread.id.clone(), Proc::never_reads());
        (live.proc, live.thread.session) = (Some(proc), Some("one".into()));
        let live = Arc::new(Mutex::new(live));
        hub.list_live(&id, &live)?;
        let mut held = live.lock().await;
        hub.on_system(&mut held, &json!({ "subtype": "task_started", "is_backgrounded": true, "task_id": "server" }));
        assert!(held.thread.background, "the window can offer to stop it");
        drop(held);
        assert!(hub.hand_over(&id, false).await.is_err());
        hub.stop(&id, false, None, None).await?;
        assert!(live.lock().await.proc.is_some(), "a stop is for a turn, which can have ended meanwhile");
        hub.stop_background(&id).await?;
        assert!(!live.lock().await.thread.background && live.lock().await.proc.is_none());
        assert_eq!(hub.hand_over(&id, false).await?.len(), 2);
        Ok(())
    }
}
