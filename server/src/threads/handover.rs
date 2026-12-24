//! Moves a conversation between a terminal and Styr. Both can write to it, but neither sees what the other has added since it
//! read it, so only one may have it at a time.
use super::*;
use crate::conversations::{self, Conversation};
use crate::terminal::{self, Command};

const FROM_TERMINAL: &str = "This conversation began outside Styr. What was said before is not shown here, but the agent has it.";
const NEWER: &str = "The conversation has newer messages than Styr has followed, probably from a terminal. They are not shown here, but the \
                     agent has them.";
const OPEN: &str = "Nothing was sent. This conversation is open in a terminal. Close it there first, then send again.";
/// Claude Code saves its last words a moment after it has told them.
const SETTLING: i64 = 1000;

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
            let thread = threads.iter().find(|t| t.session.as_ref() == Some(&c.id));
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
        if let Some(thread) = self.list().await.into_iter().find(|t| t.session.as_deref() == Some(conversation)) {
            bail!("This conversation is already in Styr, in the thread \"{}\". Go on there. Nothing was sent.", thread.title);
        }
        if is_open(folder, conversation, None).await {
            bail!(OPEN);
        }
        Ok(())
    }

    pub(super) fn from_terminal() -> Item {
        Item { id: 0, ts: now(), body: Body::Note { text: FROM_TERMINAL.into() } }
    }

    /// Lets go of the conversation and tells how to go on with it in a terminal.
    pub async fn hand_over(&self, id: &str) -> Result<Vec<Command>> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        self.still_open()?;
        let session = live.thread.session.clone().context("There is no conversation to carry on yet. Send a message first.")?;
        if !live.rests() {
            bail!("The agent is not done here. Wait for it or stop it first, so that two do not work at once.");
        }
        let commands = terminal::commands(&live.thread.cwd, &session)?;
        live.let_go();
        live.thread.terminal = true;
        self.changed(&mut live);
        Ok(commands)
    }

    /// Before Styr goes on: makes sure nobody else has the conversation, and that its own agent does not go on with an older
    /// memory of it. Over SSH neither can be told, so there an agent never stays after a turn once the user has had the command.
    pub(super) async fn catch_up(&self, live: &mut Live) -> Result<()> {
        if !live.rests() || crate::ssh::parse(&live.thread.cwd)?.is_some() || !self.trusts(&live.thread.cwd).unwrap_or(false) {
            return Ok(());
        }
        let Some(session) = live.thread.session.clone() else { return Ok(()) };
        let (at, id, known) = (live.thread.cwd.clone(), session.clone(), live.followed);
        let look = move || conversations::latest(&conversations::home()?, &at, &id, known);
        let found = tokio::task::spawn_blocking(look).await?;
        let grown = found.map(|(at, _)| at).filter(|at| *at > live.thread.updated + SETTLING);
        if !live.thread.terminal && grown.is_none() {
            live.followed = found.map(|(_, stamp)| stamp).or(live.followed);
            return Ok(());
        }
        if is_open(&live.thread.cwd, &session, live.proc.as_ref().and_then(|p| p.pid)).await {
            bail!(OPEN);
        }
        live.followed = found.map(|(_, stamp)| stamp).or(live.followed);
        if grown.is_some() {
            live.let_go();
            // Remembered as followed up to now, also after a restart.
            live.thread.updated = now();
            self.add(live, Body::Note { text: NEWER.into() });
            self.changed(live);
        }
        Ok(())
    }
}

impl Live {
    /// Nothing is going on that the end of the engine would cut off.
    pub(super) fn rests(&self) -> bool {
        self.turn.is_none() && self.sent.is_empty() && self.background.is_empty() && self.asks.is_empty()
    }

    /// Closes the engine's input, which ends it when it has read what is there. The next message starts one that reads the
    /// conversation again.
    pub(super) fn let_go(&mut self) {
        self.stale = false;
        self.proc = None;
        self.run = 0;
        self.thread.answer_unconfirmed = false;
        self.thread.mode_now = None;
    }
}

/// Whether another Claude Code has the conversation now, by its own documented list. No when it cannot tell: an older one has no
/// such list, and must not keep the user from the thread.
async fn is_open(folder: &str, session: &str, ours: Option<u32>) -> bool {
    let Some(program) = claude::find() else { return false };
    let Some(said) = run(folder, &program.to_string_lossy(), &["agents", "--json"]).await else { return false };
    let all: Value = serde_json::from_str(&said).unwrap_or_default();
    all.as_array().into_iter().flatten().any(|a| a["sessionId"] == session && (ours.is_none() || a["pid"].as_u64() != ours.map(u64::from)))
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
        assert!(hub.hand_over(&id).await.is_err(), "there is no conversation yet");
        live.lock().await.thread.session = Some("one".into());
        live.lock().await.background.insert("task".into());
        assert!(hub.hand_over(&id).await.is_err(), "something still runs in the background");
        assert!(live.lock().await.proc.is_some() && !live.lock().await.thread.terminal);
        live.lock().await.background.clear();
        assert_eq!(hub.hand_over(&id).await?.len(), 2);
        assert!(live.lock().await.proc.is_none());
        Ok(())
    }
}
