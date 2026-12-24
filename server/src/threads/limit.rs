//! A thread stopped by the plan's usage limit, and going on with it when the limit opens. Only when the user has asked for it, for that
//! thread, and never with anything but the plan: Styr changes no account, model or setting, and stops where paid usage would begin.
//!
//! How the agent tells of its limits is in `claude.rs`.
use super::{Live, Threads, held, last_question, saved, sending, set_status};
use crate::claude::{PlanLimit, TurnError};
use crate::model::{Body, Image, Item, State, Thread, now};
use crate::store::Store;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

/// How often the clock is read. Never one long sleep, since the computer can sleep and its clock can be set. At most one thread starts
/// each time, so many that waited for the same limit do not start at once.
const LOOK: Duration = Duration::from_secs(5);
/// Goes on this long after the time that was told, as two clocks are never quite the same.
const MARGIN: i64 = 30_000;
/// How many times in a row Styr goes on by itself with a thread that the limit stops again.
const ROUNDS: u32 = 3;
/// The longest limit known is a week. A time further away than this is not a time in seconds.
const LONGEST: i64 = 32 * 24 * 3_600_000;
/// How many limits are kept apart, and how long a name may be. The names come from the agent. The rest share one, which is never
/// taken for the same limit twice.
const NAMES: usize = 32;
const NAME: usize = 100;
const OTHER: &str = "other";
/// What the agent is told. `app/src/lib/words.ts` has the same words.
const GO_ON: &str = "Continue where you left off.";

/// The limit that stopped a thread's last turn.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Limit {
    /// When it opens, in milliseconds. None when Claude Code did not say, or said something that cannot be read.
    pub at: Option<i64>,
    /// Claude Code's name for it, such as `five_hour`.
    pub which: Option<String>,
    /// Going on would use paid extra usage. That is always left to the user.
    pub paid: bool,
    /// Claude Code has not said whether going on could use paid extra usage.
    pub unsure: bool,
    /// The agent's last reply ends with a question. "Continue" could be read as a yes to it, so that is left to the user.
    pub question: bool,
    /// The user chose that Styr goes on when it opens.
    pub wait: bool,
    /// How many times Styr has gone on by itself and been stopped again.
    pub rounds: u32,
    /// Messages written during the wait, oldest first, by uuid. Until they are sent they are saved as not sent, which older
    /// windows and servers understand.
    pub held: Vec<String>,
}

/// What the engine has said about the limits.
#[derive(Default)]
pub(super) struct Heard {
    /// The latest about each limit, by its name. It is only told when it changes, so it also counts in later turns.
    told: BTreeMap<String, PlanLimit>,
    /// In this turn: the limit that last said no and has not taken it back, whether the last reply was refused, whether the turn uses
    /// paid usage, and the error it ended with.
    no: Option<String>,
    refused: bool,
    paid: bool,
    error: Option<TurnError>,
    /// A question closed without an answer in this turn, or in one before it that Styr went on with in the same go.
    unanswered: bool,
    /// Which time in a row Styr has gone on by itself, while that work runs, and the limit the user said yes for. Otherwise 0.
    round: u32,
    chosen: Option<String>,
}

/// What has been said about paid usage, for each limit by its name.
#[derive(Default)]
pub(super) struct Paid {
    /// Until when, and whether that time was told, as in `Store::paid_usage`.
    until: HashMap<String, (i64, bool)>,
    /// Those the disk has an older word about, since SQLite refused the last one.
    unsaved: HashSet<String>,
}

impl Paid {
    pub(super) fn new(until: HashMap<String, (i64, bool)>) -> Self {
        Self { until, unsaved: HashSet::new() }
    }

    fn save(&mut self, store: &Store) {
        let mut all = false;
        self.unsaved.retain(|which| {
            if all {
                return true;
            }
            let result = store.save_paid_usage(which, self.until.get(which).copied());
            let refused = result.is_err();
            // A disk that refuses everything is asked once.
            all = result.as_ref().is_err_and(|e| !Store::refused_only_this(e));
            saved(result);
            refused
        });
    }
}

fn opens(told: &PlanLimit, now: i64) -> Option<i64> {
    let at = told.resets?;
    (at > now as f64 && at <= (now + LONGEST) as f64).then_some(at as i64)
}

/// Whether a limit said no and is not known to have opened since.
fn closed(told: &PlanLimit, now: i64) -> bool {
    told.refused && told.resets.is_none_or(|at| at > now as f64)
}

impl Heard {
    /// Nothing of what Styr went on with is left to run, or the user is about to send something else.
    pub(super) fn forget_turn(&mut self) {
        *self = Self { told: std::mem::take(&mut self.told), ..Self::default() };
    }

    /// Whether the plan's limit ended the turn. Other errors can look much the same, as when the service is busy.
    fn hit(&self, now: i64) -> bool {
        let Some(error) = &self.error else { return false };
        let shut = self.told.values().any(|told| closed(told, now));
        error.can_be_limit() && (self.no.is_some() || (self.refused || error.refused()) && (shut || error.names_limit()))
    }

    /// The limit that ended the turn: the one that said no in it, or else the only one it can be.
    fn by(&self, now: i64) -> Option<&PlanLimit> {
        if let Some(no) = &self.no {
            return self.told.get(no);
        }
        let another = |which: &str| self.error.as_ref().is_some_and(|error| error.names_another(which));
        let mut can = self.told.iter().filter(|(which, told)| closed(told, now) && !another(which));
        can.next().filter(|_| can.next().is_none()).map(|(_, told)| told)
    }
}

impl Live {
    fn due(&self, now: i64) -> Option<i64> {
        let at = self.thread.limit.as_ref().filter(|l| l.wait && !l.paid)?.at?;
        let rests = self.turn.is_none() && !self.stopping && self.asks.is_empty() && self.answering.is_empty();
        // An ended engine can have left messages that the next one is about to get.
        let rests = rests && self.next.is_empty() && self.halted.is_empty();
        let ready = rests && !self.thread.archived && !self.spare && self.first_pending_message().is_none();
        (ready && now >= at.saturating_add(MARGIN)).then_some(at)
    }
}

impl Threads {
    pub(super) fn watch(hub: &Arc<Self>) {
        let hub = Arc::downgrade(hub);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(LOOK).await;
                let Some(hub) = hub.upgrade() else { return };
                hub.save_paid();
                hub.carry_on(now()).await;
            }
        });
    }

    /// The user's choice to go on when the limit opens, or to take that back. `at` is the time the user saw, so a yes never counts for
    /// another one. It is saved before it is shown.
    pub async fn wait_for_limit(&self, id: &str, wait: bool, at: Option<i64>) -> Result<()> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        self.still_open()?;
        let before = live.thread.limit.clone().context("This thread no longer waits for a usage limit.")?;
        if before.wait == wait && (!wait || before.at == at) {
            return Ok(());
        }
        let mut limit = before.clone();
        limit.wait = wait;
        if wait {
            ensure!(!limit.paid, "Continuing would use paid extra usage, so Styr leaves that to you.");
            ensure!(
                !limit.question && last_question(&live.said).is_none(),
                "The agent's last reply ends with a question, so Styr leaves the answer to you."
            );
            ensure!(limit.at.is_some(), "Claude Code did not say when the limit opens, so Styr cannot wait for it.");
            ensure!(limit.at == at, "The time has changed. Check when the limit opens and choose again.");
            ensure!(live.turn.is_none() && !live.thread.archived, "This thread is not waiting for a usage limit now.");
            let paid = self.paid_after(limit.at.unwrap_or_default().max(now()));
            ensure!(paid.is_none(), "Claude Code has said that you use paid extra usage, so Styr leaves it to you to continue.");
            limit.rounds = 0;
        }
        live.thread.limit = Some(limit);
        if let Err(e) = self.save_thread(&mut live) {
            live.thread.limit = Some(before);
            return Err(e).context("Styr could not save your choice, so nothing has changed. Try again.");
        }
        if wait {
            live.said.clear(); // Only what is said from here on is new.
        }
        self.changed(&mut live);
        Ok(())
    }

    /// Keeps a message until the limit opens, saved together with its place in line.
    pub(super) fn hold(&self, live: &mut Live, mut item: Item, images: &[Image]) -> Result<()> {
        let Body::User { uuid, .. } = &item.body else { bail!("Message not found.") };
        let mut thread = live.thread.clone();
        thread.limit.get_or_insert_default().held.push(uuid.clone());
        thread.updated = now();
        set_status(&mut item.body, "failed");
        self.settle_warnings(live).context("Styr could not save the message.")?;
        if self.store.hold_message(&mut thread, &mut item, images)? {
            thread.unsent += live.unsent_waiting();
            live.thread = thread;
            self.announce(live, &item);
            self.changed(live);
        }
        Ok(())
    }

    /// The marker of a warning that is not saved yet is only on disk, and must not be written over.
    fn settle_warnings(&self, live: &mut Live) -> Result<()> {
        let waits = |live: &Live| live.waiting.values().any(|row| row.warning);
        if waits(live) {
            self.save_thread(live)?;
            ensure!(!waits(live), "The thread could not be saved.");
        }
        Ok(())
    }

    /// Goes on with the first thread whose limit has opened, if any, and tells which.
    pub async fn carry_on(self: &Arc<Self>, now: i64) -> Option<String> {
        let all: Vec<_> = held(&self.lives).values().cloned().collect();
        let mut due = vec![];
        for thread in all {
            // One that is in use is looked at next time. In line for it, the clock would stop for all the others.
            let Ok(live) = thread.try_lock() else { continue };
            if let Some(at) = live.due(now) {
                due.push((at, live.thread.id.clone(), thread.clone()));
            }
        }
        due.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        for (_, id, thread) in due {
            let Ok(mut live) = thread.try_lock() else { continue };
            if self.still_open().is_err() {
                return None;
            }
            // The user may have taken it back, or another look at the clock been faster.
            if live.due(now).is_none() {
                continue;
            }
            if self.leave_to_user(&mut live, now) {
                continue;
            }
            match self.go_on(&mut live).await {
                Ok(()) => return Some(id),
                Err(e) => saved(Err(e)),
            }
        }
        None
    }

    /// Whether usage is paid later than this, by what any thread was last told about each limit, and whether the end of it was told.
    /// Another limit saying that all is well takes nothing back.
    fn paid_after(&self, time: i64) -> Option<bool> {
        held(&self.paid).until.values().filter(|(until, _)| *until > time).map(|(_, told)| *told).min()
    }

    /// Ends the wait when its time has come but going on is no longer Styr's to do.
    fn leave_to_user(&self, live: &mut Live, now: i64) -> bool {
        let paid = self.paid_after(now);
        let text = match paid {
            Some(true) => "The usage limit opened, but Claude Code has said that you use paid extra usage until later than this.",
            Some(false) => "The usage limit opened, but Claude Code has said that you use paid extra usage. It did not say until when.",
            None if !live.said.trim().is_empty() => "The agent has said something new since you chose to wait.",
            None => return false,
        };
        let Some(before) = live.thread.limit.clone() else { return false };
        let question = before.question || last_question(&live.said).is_some();
        live.thread.limit = Some(Limit { wait: false, paid: paid.is_some(), question, ..before.clone() });
        let unread = std::mem::replace(&mut live.thread.unread, true);
        if let Err(e) = self.save_thread(live) {
            (live.thread.limit, live.thread.unread) = (Some(before), unread);
            saved(Err(e));
            return true; // Tried again at the next look.
        }
        self.add(live, Body::Note { text: format!("{text} Styr no longer waits. Whether to go on is up to you.") });
        self.changed(live);
        true
    }

    /// The choice is used up in the same save as the messages are written. After that nothing starts it again, so a crash leaves
    /// messages for the user to review and never sends them twice.
    async fn go_on(self: &Arc<Self>, live: &mut Live) -> Result<()> {
        let limit = live.thread.limit.clone().context("No limit.")?;
        self.can_save(live)?;
        self.settle_warnings(live)?;
        let mut thread = Thread { limit: None, state: State::Working, error: None, updated: now(), ..live.thread.clone() };
        let text = "The usage limit opened again, so Styr continued this thread as you chose.";
        let mut note = Item { id: 0, ts: now(), body: Body::Note { text: text.into() } };
        let first = sending(&uuid::Uuid::new_v4().to_string(), GO_ON);
        let messages = self.store.carry_on(&mut thread, &mut note, first, &limit.held)?;
        live.thread = thread;
        live.thread.unsent += live.unsent_waiting();
        self.announce(live, &note);
        for (old, ..) in &messages {
            if let Some(old) = old {
                live.waiting.remove(old);
                self.say_in(live, serde_json::json!({ "t": "drop", "id": old }));
            }
        }
        let mut messages = messages.into_iter();
        for (_, item, images) in messages.by_ref() {
            let Body::User { uuid, text, .. } = item.body.clone() else { continue };
            let sent = self.deliver(live, &uuid, &text, &images, item).await;
            if sent.is_err() || live.proc.is_none() {
                saved(sent);
                break;
            }
        }
        // The agent did not start, so these never left.
        for (_, mut item, _) in messages {
            set_status(&mut item.body, "failed");
            self.put(live, &item);
        }
        if live.proc.is_some() {
            (live.limits.round, live.limits.chosen) = (limit.rounds + 1, limit.which);
        } else {
            live.thread.unsent = self.unsent(live);
            live.thread.unread = true;
            self.changed(live);
        }
        Ok(())
    }

    /// The user sends something at once, so there is nothing more to wait for.
    pub(super) fn forget_limit(&self, live: &mut Live) {
        if live.turn.is_none() {
            live.limits.forget_turn();
        }
        if live.thread.limit.take().is_some_and(|l| l.wait) {
            let text = "You sent a message now, so this thread no longer waits for the usage limit.";
            self.add(live, Body::Note { text: text.into() });
        }
    }

    pub(super) fn hear_limit(self: &Arc<Self>, live: &mut Live, mut told: PlanLimit) {
        if told.name.len() > NAME || !live.limits.told.contains_key(&told.name) && live.limits.told.len() >= NAMES {
            told.name = OTHER.into();
        }
        let (which, paid) = (told.name.clone(), told.paid);
        if told.refused {
            live.limits.no = Some(which.clone());
        } else if live.limits.no.as_ref() == Some(&which) {
            live.limits.no = None;
        }
        let until = paid.then(|| opens(&told, now()).map_or((now() + LONGEST, false), |at| (at, true)));
        live.limits.told.insert(which.clone(), told);
        self.hear_paid(which, until);
        // Between two turns there is a round only while a message of it is still to be read.
        if live.limits.round == 0 || live.limits.paid || !paid {
            return;
        }
        // Nobody has said yes to that. Messages it has not read are given back.
        live.limits.paid = true;
        let text = "Claude Code said that going on uses paid extra usage, so Styr stopped the agent. Some may already have been used. \
                    Whether to go on is up to you.";
        self.add(live, Body::Note { text: text.into() });
        if live.stopping {
            // What the stop was to have read next would be paid too.
            live.read_now = false;
            return self.halt_waiting(live, None);
        }
        saved(self.stop_now(live, false, None));
    }

    /// Tries again to save what SQLite refused. Until then a restart would forget it, so also at an orderly shutdown.
    pub(super) fn save_paid(&self) {
        held(&self.paid).save(&self.store);
    }

    /// Remembers until when usage is paid past this limit, or that it is not.
    fn hear_paid(&self, mut which: String, mut until: Option<(i64, bool)>) {
        let mut paid = held(&self.paid);
        if !paid.until.contains_key(&which) && paid.until.len() >= NAMES {
            which = OTHER.into();
        }
        let before = paid.until.get(&which).copied();
        if which == OTHER || which.is_empty() {
            // It can be any of several, so none of them takes back what another said.
            until = until.max(before);
        }
        if before == until {
            return;
        }
        match until {
            Some(until) => paid.until.insert(which.clone(), until),
            None => paid.until.remove(&which),
        };
        paid.unsaved.insert(which);
        // Still under the lock, so the disk never ends up with an older word than this.
        paid.save(&self.store);
    }

    /// A question from the agent closed and it got no answer. "Continue" could be read as a yes to it.
    pub(super) fn left_unanswered(&self, live: &mut Live) {
        // Between two turns there is a round only while a message of it is still to be read.
        live.limits.unanswered |= live.turn.is_some() || live.limits.round > 0;
        let Some(limit) = &mut live.thread.limit else { return };
        limit.question = true;
        if std::mem::take(&mut limit.wait) {
            live.thread.unread = true;
            let text = "A question from the agent closed without an answer, so Styr no longer waits. Whether to go on is up to you.";
            self.add(live, Body::Note { text: text.into() });
        }
    }

    pub(super) fn hear_refusal(live: &mut Live, refused: bool) {
        live.limits.refused = refused;
    }

    pub(super) fn hear_result(live: &mut Live, error: TurnError) {
        live.limits.error = Some(error);
    }

    /// At the end of every turn: whether the limit was why, and if Styr is to wait for it once more. Saved with the end of the turn.
    /// True when the turn ended because it used paid usage.
    pub(super) fn limit_at_end(&self, live: &mut Live, result: &str) -> bool {
        let hit = result == "failed" && live.limits.hit(now());
        let next = Heard { told: live.limits.told.clone(), ..Heard::default() };
        let heard = std::mem::replace(&mut live.limits, next);
        if live.proc.is_some() && live.first_pending_message().is_some() {
            // Written during the wait and sent with the rest, so still a part of the same round.
            (live.limits.round, live.limits.chosen) = (heard.round, heard.chosen.clone());
            live.limits.unanswered = heard.round > 0 && heard.unanswered;
        }
        let new = !live.said.trim().is_empty();
        let question = if new { last_question(&live.said).is_some() } else { live.thread.question.is_some() };
        let news = "The agent has said something new since you chose to wait, so Styr no longer waits. Whether to go on is up to you.";
        if !hit && !heard.paid {
            // The agent can take a turn of its own while the thread waits. That is not what the user waits for, but "Continue" could be
            // read as a yes to what it said.
            match &mut live.thread.limit {
                Some(limit) if limit.wait && new => (limit.wait, limit.question) = (false, question),
                Some(limit) if limit.wait => return false,
                limit => {
                    *limit = None;
                    return false;
                }
            }
            self.add(live, Body::Note { text: news.into() });
            return false;
        }
        let before = live.thread.limit.take();
        let waited = before.as_ref().map_or(heard.round > 0, |l| l.wait);
        let chosen = before.as_ref().map_or(heard.chosen.clone(), |l| l.which.clone());
        let by = heard.by(now());
        let at = by.and_then(|told| opens(told, now()));
        let known = self.paid_after(at.unwrap_or_default().max(now()));
        let mut limit = Limit {
            at,
            which: by.map(|told| told.name.clone()).filter(|name| !name.is_empty() && name != OTHER),
            paid: heard.paid || by.is_some_and(|told| told.paid) || known.is_some(),
            unsure: !by.is_some_and(|told| told.free),
            question: question || heard.unanswered || !new && before.as_ref().is_some_and(|l| l.question),
            wait: false,
            rounds: heard.round.max(before.as_ref().map_or(0, |l| l.rounds)),
            held: before.as_ref().map(|l| l.held.clone()).unwrap_or_default(),
        };
        let why = if heard.paid {
            None // Told already.
        } else if limit.paid {
            Some("Going on now would use paid extra usage, so Styr no longer waits. Whether to go on is up to you.".to_string())
        } else if before.is_some() && new {
            Some(news.into())
        } else if limit.question {
            Some(
                "The usage limit stopped this thread after a question from the agent, so Styr no longer waits. The answer is up to you."
                    .into(),
            )
        } else if limit.at.is_none() {
            Some("The usage limit stopped this thread again, and Claude Code did not say when it opens. Styr no longer waits.".into())
        } else if limit.which.is_none() {
            Some("The usage limit stopped this thread again, and Claude Code did not say which limit. Styr no longer waits. Choose again if you want it to.".into())
        } else if limit.which != chosen {
            Some("Another usage limit than the one you chose to wait for stopped this thread, so Styr no longer waits. Choose again if you want it to.".into())
        } else if limit.rounds >= ROUNDS {
            Some(format!("Styr continued this thread {ROUNDS} times and the usage limit stopped it each time. Styr no longer waits."))
        } else {
            limit.wait = waited;
            None
        };
        if let Some(text) = why.filter(|_| waited) {
            self.add(live, Body::Note { text });
        }
        live.thread.limit = Some(limit);
        heard.paid
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::Proc;
    use serde_json::{Value, json};

    const HOUR: i64 = 3_600_000;

    /// A thread in a turn, with an engine that says only what the test makes it say.
    async fn working() -> Result<(Arc<Threads>, Arc<tokio::sync::Mutex<Live>>, String, impl Send)> {
        let hub = Threads::new(Store::open(std::path::Path::new(":memory:"))?)?;
        let folder = tempfile::tempdir()?;
        let cwd = folder.path().to_string_lossy().to_string();
        hub.trust(&cwd)?;
        let id = hub.create(&cwd, None, None, false, "test").await?.id;
        folder.close()?; // Nothing may start there.
        let handle = hub.get(&id)?;
        let (proc, line) = Proc::never_reads();
        {
            let mut live = handle.lock().await;
            (live.run, live.proc, live.turn) = (7, Some(proc), Some(now()));
        }
        Ok((hub, handle, id, line))
    }

    fn event(info: &Value) -> Value {
        json!({ "type": "rate_limit_event", "rate_limit_info": info })
    }

    #[test]
    fn a_time_counts_only_when_it_is_ahead_and_near() {
        // The last hour of daylight saving in Stockholm, which is two hours long on the wall and one moment here.
        let now = 1_792_889_400_000;
        let at = |resets: Value| opens(&PlanLimit::of(&json!({ "resetsAt": resets })), now);
        assert_eq!(at(json!(1_792_893_000)), Some(now + HOUR));
        assert_eq!(at(json!(1_792_893_000.5)), Some(now + HOUR + 500));
        for bad in [json!(now / 1000), json!(now), json!(1e300), json!("1792893000"), json!(null), json!(true)] {
            assert_eq!(at(bad.clone()), None, "{bad}");
        }
    }

    /// Which ends of a turn are the plan's limit. Any 429 is not: the service also says so when it is busy.
    #[tokio::test]
    async fn only_the_plans_limit_is_a_limit() -> Result<()> {
        let no = json!({ "status": "rejected", "resetsAt": now() / 1000 + 60 });
        let warning = json!({ "status": "allowed_warning", "resetsAt": now() / 1000 + 60 });
        let text = "You've hit your session limit · resets 3:45pm";
        let busy = "API Error: Request rejected (429)";
        for (info, refused, code, said, limit, time) in [
            (Some(&no), true, json!(429), text, true, true),
            (Some(&no), false, json!(null), "stopped", true, true),
            (None, true, json!(null), text, true, false),
            (None, false, json!(429), "You've reached your Opus limit", true, false),
            (None, true, json!(429), busy, false, false),
            (Some(&warning), true, json!(429), busy, false, false),
            (Some(&no), true, json!(500), "API Error: 500", false, false),
            (None, false, json!(null), text, false, false),
        ] {
            let (hub, handle, ..) = working().await?;
            let mut live = handle.lock().await;
            if let Some(info) = info {
                hub.on_line(&mut live, &event(info));
            }
            if refused {
                hub.on_line(&mut live, &json!({ "type": "assistant", "error": "rate_limit", "message": { "content": [] } }));
            }
            hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": code, "result": said }));
            let found = live.thread.limit.clone();
            assert_eq!((found.is_some(), found.is_some_and(|l| l.at.is_some())), (limit, time), "{info:?} {refused} {code} {said}");
            assert_eq!(live.thread.state, State::Failed);
            // The next turn ends well, so nothing is left of it.
            live.turn = Some(now());
            hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" }));
            assert_eq!(live.thread.limit, None);
        }
        Ok(())
    }

    /// Claude Code only tells of the limit when something changed, so the second time can come without a word about it.
    #[tokio::test]
    async fn what_was_told_before_still_counts() -> Result<()> {
        let (hub, handle, ..) = working().await?;
        let mut live = handle.lock().await;
        let at = now() / 1000 + 60;
        hub.on_line(&mut live, &event(&json!({ "status": "rejected", "resetsAt": at })));
        for _ in 0..2 {
            live.turn = Some(now());
            hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "no" }));
            assert_eq!(live.thread.limit.take().and_then(|l| l.at), Some(at * 1000));
        }
        Ok(())
    }

    /// A thread that is in use for long, as when its agent is replaced, holds up nothing but itself.
    #[tokio::test]
    async fn a_busy_thread_does_not_stop_the_clock_for_others() -> Result<()> {
        let (hub, handle, ..) = working().await?;
        let _busy = handle.lock().await;
        let look = tokio::time::timeout(Duration::from_secs(5), hub.carry_on(now()));
        assert_eq!(look.await.context("it waited for the thread")?, None);
        Ok(())
    }

    /// Something left in the background can ask after the limit stopped the turn, and take a turn of its own.
    #[tokio::test]
    async fn a_waiting_thread_leaves_questions_and_other_work_alone() -> Result<()> {
        let (hub, handle, id, _line) = working().await?;
        let at = (now() / 1000 + 60) * 1000;
        let late = at + HOUR;
        {
            let mut live = handle.lock().await;
            hub.on_line(&mut live, &event(&json!({ "status": "rejected", "resetsAt": at / 1000 })));
            hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "result": "limit" }));
        }
        hub.wait_for_limit(&id, true, Some(at)).await?;
        assert_eq!(handle.lock().await.due(late), Some(at));
        let asked = json!({ "subtype": "can_use_tool", "tool_name": "Bash", "input": {} });
        hub.on_line(&mut *handle.lock().await, &json!({ "type": "control_request", "request_id": "one", "request": asked }));
        assert_eq!(hub.carry_on(late).await, None);
        assert_eq!(handle.lock().await.asks.len(), 1, "still the user's to answer");
        hub.stop(&id, false, None, None).await?;
        let mut live = handle.lock().await;
        assert_eq!(live.due(late), Some(at));
        hub.on_line(&mut live, &json!({ "type": "system", "subtype": "init" }));
        assert_eq!(live.due(late), None, "it works");
        hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" }));
        assert_eq!(live.due(late), Some(at), "the user's choice still holds");
        Ok(())
    }

    /// A thread that waits for a limit, with its agent still running.
    async fn waiting() -> Result<(Arc<Threads>, Arc<tokio::sync::Mutex<Live>>, i64, impl Send)> {
        let (hub, handle, id, line) = working().await?;
        let at = (now() / 1000 + 60) * 1000;
        {
            let mut live = handle.lock().await;
            hub.on_line(&mut live, &event(&json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": at / 1000 })));
            hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
        }
        hub.wait_for_limit(&id, true, Some(at)).await?;
        Ok((hub, handle, at, line))
    }

    /// The week is used up and paid usage has begun. Claude Code says so only when it changes, so not again when Styr goes on.
    #[tokio::test]
    async fn paid_usage_told_during_the_wait_is_not_forgotten() -> Result<()> {
        let (hub, handle, at, _line) = waiting().await?;
        let week = at / 1000 + 5 * 86_400;
        let paid = json!({ "status": "allowed", "rateLimitType": "seven_day", "isUsingOverage": true, "resetsAt": week });
        {
            // Something left in the background takes a turn of its own.
            let mut live = handle.lock().await;
            hub.on_line(&mut live, &json!({ "type": "system", "subtype": "init" }));
            hub.on_line(&mut live, &event(&paid));
            hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" }));
        }
        assert_eq!(hub.carry_on(at + HOUR).await, None, "Styr had been told that usage is paid until later than this");
        Ok(())
    }

    /// The limits are the account's, so what another thread was told counts too.
    #[tokio::test]
    async fn paid_usage_told_in_another_thread_is_not_forgotten() -> Result<()> {
        let (hub, _handle, at, _line) = waiting().await?;
        let folder = tempfile::tempdir()?;
        let cwd = folder.path().to_string_lossy().to_string();
        hub.trust(&cwd)?;
        let other = hub.get(&hub.create(&cwd, None, None, false, "other").await?.id)?;
        let week = at / 1000 + 5 * 86_400;
        let paid = json!({ "status": "allowed", "rateLimitType": "seven_day", "isUsingOverage": true, "resetsAt": week });
        hub.on_line(&mut *other.lock().await, &event(&paid));
        assert_eq!(hub.carry_on(at + HOUR).await, None, "Styr had been told that usage is paid until later than this");
        Ok(())
    }

    /// A reply can end with a question. "Continue where you left off." would be taken as the answer.
    #[tokio::test]
    async fn a_question_at_the_end_of_a_reply_is_left_to_the_user() -> Result<()> {
        let (hub, handle, at, _line) = waiting().await?;
        {
            let mut live = handle.lock().await;
            hub.on_line(&mut live, &json!({ "type": "system", "subtype": "init" }));
            for said in [
                json!({ "type": "content_block_start", "content_block": { "type": "text" } }),
                json!({ "type": "content_block_delta", "delta": { "type": "text_delta", "text": "Done. Should I delete the old table?" } }),
                json!({ "type": "content_block_stop" }),
            ] {
                hub.on_line(&mut live, &json!({ "type": "stream_event", "event": said }));
            }
            hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" }));
            assert!(live.thread.question.is_some(), "the window shows it as a question");
        }
        assert_eq!(hub.carry_on(at + HOUR).await, None, "Styr answered it");
        Ok(())
    }

    /// The limit said no, then opened, and the turn ended on something else.
    #[tokio::test]
    async fn a_no_that_was_taken_back_did_not_end_the_turn() -> Result<()> {
        let (hub, handle, ..) = working().await?;
        let mut live = handle.lock().await;
        let at = now() / 1000 + 60;
        hub.on_line(&mut live, &event(&json!({ "status": "rejected", "resetsAt": at })));
        hub.on_line(&mut live, &event(&json!({ "status": "allowed", "resetsAt": at })));
        hub.on_line(&mut live, &json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "errors": ["Crashed"] }));
        assert_eq!(live.thread.limit, None);
        Ok(())
    }

    /// The last word was a warning about the week. The session limit that stopped the turn opens at another time.
    #[tokio::test]
    async fn the_time_of_another_limit_is_not_used() -> Result<()> {
        let (hub, handle, ..) = working().await?;
        let mut live = handle.lock().await;
        let week = now() / 1000 + 5 * 86_400;
        hub.on_line(&mut live, &event(&json!({ "status": "allowed_warning", "rateLimitType": "seven_day", "resetsAt": week })));
        hub.on_line(&mut live, &json!({ "type": "assistant", "error": "rate_limit", "message": { "content": [] } }));
        let said = "You've hit your session limit · resets 3:45pm";
        hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": said }));
        assert_eq!(live.thread.limit.as_ref().context("limit")?.at, None);
        Ok(())
    }

    /// What it says in a turn, as it streams.
    fn says(hub: &Arc<Threads>, live: &mut Live, text: &str) {
        for said in [
            json!({ "type": "content_block_start", "content_block": { "type": "text" } }),
            json!({ "type": "content_block_delta", "delta": { "type": "text_delta", "text": text } }),
            json!({ "type": "content_block_stop" }),
        ] {
            hub.on_line(live, &json!({ "type": "stream_event", "event": said }));
        }
    }

    fn notes(hub: &Threads, id: &str) -> Result<String> {
        let all = hub.store.items(id)?.into_iter().filter_map(|i| if let Body::Note { text } = i.body { Some(text) } else { None });
        Ok(all.collect::<Vec<_>>().join("\n"))
    }

    /// Only the same limit takes it back, or its own time. What was told is there after a restart.
    #[tokio::test]
    async fn paid_usage_counts_until_its_own_limit_says_otherwise() -> Result<()> {
        let home = tempfile::tempdir()?;
        let hub = Threads::new(Store::open(&home.path().join("styr.db"))?)?;
        let folder = tempfile::tempdir()?;
        let cwd = folder.path().to_string_lossy().to_string();
        hub.trust(&cwd)?;
        let handle = hub.get(&hub.create(&cwd, None, None, false, "test").await?.id)?;
        let week = now() / 1000 + 5 * 86_400;
        let tell = async |info: Value| hub.on_line(&mut *handle.lock().await, &event(&info));
        tell(json!({ "status": "allowed", "rateLimitType": "seven_day", "overageInUse": true, "resetsAt": week })).await;
        tell(json!({ "status": "allowed", "rateLimitType": "five_hour", "isUsingOverage": false, "resetsAt": week })).await;
        assert_eq!(hub.paid_after(now()), Some(true));
        assert_eq!(hub.paid_after(week * 1000), None);
        let again = Threads::new(Store::open(&home.path().join("styr.db"))?)?;
        assert_eq!((again.paid_after(now()), again.paid_after(week * 1000)), (Some(true), None));
        tell(json!({ "status": "allowed", "rateLimitType": "seven_day", "overageInUse": true })).await;
        assert_eq!(hub.paid_after(week * 1000), Some(false), "nobody said until when");
        tell(json!({ "status": "allowed", "rateLimitType": "seven_day", "resetsAt": week })).await;
        assert_eq!(hub.paid_after(now()), None);
        assert_eq!(Threads::new(Store::open(&home.path().join("styr.db"))?)?.paid_after(now()), None);
        Ok(())
    }

    /// The wait ends in words the user can act on, once, and what was written is still there to send.
    #[tokio::test]
    async fn a_wait_that_would_cost_ends_and_says_so() -> Result<()> {
        for (until, said) in [(Some(5 * 86_400), "until later than this"), (None, "did not say until when")] {
            let (hub, handle, at, _line) = waiting().await?;
            let id = handle.lock().await.thread.id.clone();
            hub.send(&id, &uuid::Uuid::new_v4().to_string(), "and the tests", vec![]).await?;
            let info = json!({ "status": "allowed", "rateLimitType": "seven_day", "isUsingOverage": true,
                "resetsAt": until.map(|s| at / 1000 + s) });
            hub.on_line(&mut *handle.lock().await, &event(&info));
            for _ in 0..2 {
                assert_eq!(hub.carry_on(at + HOUR).await, None);
            }
            assert_eq!(notes(&hub, &id)?.matches(said).count(), 1);
            let live = handle.lock().await;
            let limit = live.thread.limit.clone().context("limit")?;
            assert!(limit.paid && !limit.wait && live.thread.unread);
            assert_eq!(live.thread.unsent, 1);
            drop(live);
            assert!(hub.wait_for_limit(&id, true, Some(at)).await.is_err());
        }
        Ok(())
    }

    /// The agent asked, went on working and met the limit. Nobody has answered it.
    #[tokio::test]
    async fn a_question_before_the_limit_is_left_to_the_user() -> Result<()> {
        let (hub, handle, id, _line) = working().await?;
        let at = (now() / 1000 + 60) * 1000;
        {
            let mut live = handle.lock().await;
            says(&hub, &mut live, "Should I delete the old table?");
            hub.on_line(&mut live, &event(&json!({ "status": "rejected", "resetsAt": at / 1000 })));
            let refused = json!({ "model": "<synthetic>", "content": [{ "type": "text", "text": "You've hit your session limit" }] });
            hub.on_line(&mut live, &json!({ "type": "assistant", "error": "rate_limit", "message": refused }));
            hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
            assert!(live.thread.limit.as_ref().context("limit")?.question);
        }
        assert!(hub.wait_for_limit(&id, true, Some(at)).await.is_err());
        assert_eq!(hub.carry_on(at + HOUR).await, None);
        Ok(())
    }

    /// The same in work that Styr went on with. What it says there is only the work, but a question still ends it.
    #[tokio::test]
    async fn a_question_in_work_that_styr_continued_ends_the_wait() -> Result<()> {
        for (text, waits) in [("Now the tests.", true), ("Should I delete the old table?", false)] {
            let (hub, handle, at, _line) = waiting().await?;
            let mut live = handle.lock().await;
            live.thread.limit = None;
            (live.turn, live.limits.round, live.limits.chosen) = (Some(now()), 1, Some("five_hour".into()));
            says(&hub, &mut live, text);
            hub.on_line(&mut live, &event(&json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": at / 1000 + 3600 })));
            hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
            assert_eq!(live.thread.limit.as_ref().context("limit")?.wait, waits, "{text}");
        }
        Ok(())
    }

    /// Anything new, question or not, in a turn of its own, between turns or before the limit stops that too. A new yes covers it.
    #[tokio::test]
    async fn anything_new_ends_the_wait_until_the_user_has_seen_it() -> Result<()> {
        for how in ["turn", "between", "limit"] {
            let (hub, handle, at, _line) = waiting().await?;
            let id = handle.lock().await.thread.id.clone();
            {
                let mut live = handle.lock().await;
                if how != "between" {
                    hub.on_line(&mut live, &json!({ "type": "system", "subtype": "init" }));
                }
                says(&hub, &mut live, "The build is broken, tell me what to do.");
                match how {
                    "turn" => hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" })),
                    "limit" => {
                        hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }))
                    }
                    _ => {}
                }
            }
            assert_eq!(hub.carry_on(at + HOUR).await, None, "{how}");
            assert_eq!(notes(&hub, &id)?.matches("something new").count(), 1, "{how}");
            hub.wait_for_limit(&id, true, Some(at)).await?;
            let mut live = handle.lock().await;
            assert_eq!(live.due(at + HOUR), Some(at), "{how}");
            assert!(!hub.leave_to_user(&mut live, at + HOUR), "{how}");
        }
        Ok(())
    }

    /// One yes is for one kind of limit, also when the new one stops a turn of the agent's own.
    #[tokio::test]
    async fn another_kind_of_limit_needs_a_new_yes() -> Result<()> {
        for (kind, waits) in [("five_hour", true), ("seven_day", false)] {
            for own in [true, false] {
                let (hub, handle, at, _line) = waiting().await?;
                let mut live = handle.lock().await;
                if !own {
                    // As when Styr has gone on.
                    live.thread.limit = None;
                    (live.limits.round, live.limits.chosen) = (1, Some("five_hour".into()));
                }
                live.turn = Some(now());
                let next = at / 1000 + 3600;
                hub.on_line(&mut live, &event(&json!({ "status": "rejected", "rateLimitType": kind, "resetsAt": next })));
                hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
                let limit = live.thread.limit.clone().context("limit")?;
                assert_eq!((limit.wait, limit.at, limit.which.as_deref()), (waits, Some(next * 1000), Some(kind)));
                assert_eq!(notes(&hub, &live.thread.id)?.contains("Another usage limit"), !waits);
            }
        }
        Ok(())
    }

    /// Told of two limits, the one that said no in this turn counts. Without that, only one that can be told apart.
    #[tokio::test]
    async fn the_limit_that_stopped_the_turn_gives_the_time() -> Result<()> {
        let soon = now() / 1000 + 60;
        let week = soon + 5 * 86_400;
        let no = |kind: &str, at: i64| event(&json!({ "status": "rejected", "rateLimitType": kind, "resetsAt": at }));
        let warns = event(&json!({ "status": "allowed_warning", "rateLimitType": "seven_day", "resetsAt": week }));
        for (before, during, said, time) in [
            (vec![], vec![no("five_hour", soon), warns.clone()], "limit", Some(soon)),
            (vec![no("five_hour", soon), warns], vec![], "You've hit your session limit", Some(soon)),
            (vec![no("five_hour", soon)], vec![], "You've hit your weekly limit", None),
            (vec![no("five_hour", soon), no("seven_day", week)], vec![], "You've hit your limit", None),
            (vec![no("five_hour", soon), no("seven_day", week)], vec![], "You've hit your weekly limit", Some(week)),
        ] {
            let (hub, handle, ..) = working().await?;
            let mut live = handle.lock().await;
            for line in &before {
                hub.on_line(&mut live, line);
            }
            hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" }));
            live.turn = Some(now());
            for line in &during {
                hub.on_line(&mut live, line);
            }
            hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": said }));
            assert_eq!(live.thread.limit.as_ref().context("limit")?.at, time.map(|t| t * 1000), "{before:?} {during:?} {said}");
        }
        Ok(())
    }

    /// Stop ends a turn, not the choice: a stopped turn of the agent's own leaves the wait, and one Styr went on with has none left.
    #[tokio::test]
    async fn stop_does_not_take_the_choice_back() -> Result<()> {
        let (hub, handle, at, _line) = waiting().await?;
        let id = handle.lock().await.thread.id.clone();
        hub.stop(&id, false, None, None).await?;
        hub.on_line(&mut *handle.lock().await, &json!({ "type": "system", "subtype": "init" }));
        hub.stop(&id, false, None, None).await?;
        let mut live = handle.lock().await;
        hub.on_line(&mut live, &json!({ "type": "result", "subtype": "error_during_execution", "is_error": true }));
        assert_eq!(live.due(at + HOUR), Some(at));
        live.thread.limit = None;
        (live.turn, live.limits.round, live.stopping) = (Some(now()), 1, true);
        hub.on_line(&mut live, &event(&json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": at / 1000 })));
        hub.on_line(&mut live, &json!({ "type": "result", "subtype": "error_during_execution", "is_error": true }));
        assert_eq!(live.thread.limit, None);
        Ok(())
    }
    /// One yes is for one kind of limit. Two without a name may be different ones.
    #[tokio::test]
    async fn a_limit_without_a_name_is_never_the_same_as_another() -> Result<()> {
        for own in [true, false] {
            let (hub, handle, id, _line) = working().await?;
            let at = (now() / 1000 + 60) * 1000;
            let stops = |at: i64| {
                [
                    event(&json!({ "status": "rejected", "resetsAt": at / 1000 })),
                    json!({ "type": "result", "is_error": true, "result": "limit" }),
                ]
            };
            for line in stops(at) {
                hub.on_line(&mut *handle.lock().await, &line);
            }
            hub.wait_for_limit(&id, true, Some(at)).await?;
            let mut live = handle.lock().await;
            if !own {
                // As when Styr has gone on.
                live.thread.limit = None;
                (live.limits.round, live.limits.chosen) = (1, None);
            }
            live.turn = Some(now());
            for line in stops(at + HOUR) {
                hub.on_line(&mut live, &line);
            }
            assert!(!live.thread.limit.as_ref().context("limit")?.wait, "own turn: {own}");
            assert_eq!(notes(&hub, &id)?.matches("which limit").count(), 1);
        }
        Ok(())
    }

    /// A question card that closes without an answer is still a question, and "Continue" could be read as a yes to it.
    #[tokio::test]
    async fn a_question_that_closes_unanswered_ends_the_wait() -> Result<()> {
        for how in ["cancelled", "ended", "limit"] {
            let (hub, handle, at, _line) = waiting().await?;
            let id = handle.lock().await.thread.id.clone();
            let asked = json!({ "subtype": "can_use_tool", "tool_name": "Bash", "input": {} });
            {
                let mut live = handle.lock().await;
                if how == "limit" {
                    hub.on_line(&mut live, &json!({ "type": "system", "subtype": "init" }));
                }
                hub.on_line(&mut live, &json!({ "type": "control_request", "request_id": "one", "request": asked }));
                match how {
                    "cancelled" => hub.on_line(&mut live, &json!({ "type": "control_cancel_request", "request_id": "one" })),
                    "ended" => hub.on_gone(&mut live, Some(0), crate::claude::Why::Silent),
                    _ => hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" })),
                }
                assert!(live.asks.is_empty());
                assert_eq!(live.due(at + HOUR), None, "{how}");
            }
            assert_eq!(hub.carry_on(at + HOUR).await, None, "{how}");
            assert_eq!(notes(&hub, &id)?.matches("closed without an answer").count(), 1, "{how}");
            assert!(hub.wait_for_limit(&id, true, Some(at)).await.is_err(), "{how}");
        }
        Ok(())
    }

    /// What an agent says is not kept without end, and paid usage counts also when there are too many names to keep.
    #[tokio::test]
    async fn an_agent_cannot_fill_the_memory_with_limits() -> Result<()> {
        let (hub, handle, ..) = working().await?;
        let mut live = handle.lock().await;
        let week = now() / 1000 + 5 * 86_400;
        for n in 0..200 {
            let info = json!({ "status": "allowed", "rateLimitType": format!("{n}{}", "x".repeat(n * 10)), "isUsingOverage": true,
                "resetsAt": week, "more": "x".repeat(10_000) });
            hub.on_line(&mut live, &event(&info));
        }
        let told: usize = live.limits.told.iter().map(|(name, told)| name.len() + told.name.len()).sum();
        assert!(told < 20_000, "{told}");
        assert!(held(&hub.paid).until.len() < 50 && hub.store.paid_usage()?.len() < 50);
        for n in 0..200 {
            let info = json!({ "status": "allowed", "rateLimitType": n.to_string(), "resetsAt": week });
            hub.on_line(&mut live, &event(&info));
        }
        assert_eq!(hub.paid_after(now()), Some(true), "one of those that had no room may still be paid");
        Ok(())
    }

    /// An ended engine left a message that the next one is about to read, so the thread is not at rest.
    #[tokio::test]
    async fn a_message_on_its_way_to_the_next_engine_comes_first() -> Result<()> {
        let (_hub, handle, at, _line) = waiting().await?;
        let mut live = handle.lock().await;
        assert_eq!(live.due(at + HOUR), Some(at));
        live.next.push_back("one".into());
        assert_eq!(live.due(at + HOUR), None);
        live.next.clear();
        live.halted.insert("one".into());
        assert_eq!(live.due(at + HOUR), None);
        Ok(())
    }

    async fn reopen(home: &std::path::Path) -> Result<Arc<Threads>> {
        Threads::new(Store::open(&home.join("styr.db"))?)
    }

    /// SQLite refuses the word about paid usage once. Then the disk is well again and the server restarts.
    #[tokio::test]
    async fn paid_word_refused_once_survives_a_restart() -> Result<()> {
        let home = tempfile::tempdir()?;
        let hub = reopen(home.path()).await?;
        let folder = tempfile::tempdir()?;
        let cwd = folder.path().to_string_lossy().to_string();
        hub.trust(&cwd)?;
        let id = hub.create(&cwd, None, None, false, "test").await?.id;
        folder.close()?;
        let handle = hub.get(&id)?;
        let (proc, _line) = Proc::never_reads();
        {
            let mut l = handle.lock().await;
            (l.run, l.proc, l.turn) = (7, Some(proc), Some(now()));
        }
        let at = (now() / 1000 + 60) * 1000;
        {
            let mut l = handle.lock().await;
            hub.on_line(&mut l, &event(&json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": at / 1000 })));
            hub.on_line(&mut l, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
        }
        hub.wait_for_limit(&id, true, Some(at)).await?;
        let db = rusqlite::Connection::open(home.path().join("styr.db"))?;
        db.execute_batch("CREATE TRIGGER full BEFORE INSERT ON paid_usage BEGIN SELECT RAISE(ABORT, 'full'); END;")?;
        let paid = json!({ "status": "allowed", "rateLimitType": "seven_day", "isUsingOverage": true, "resetsAt": at / 1000 + 5 * 86_400 });
        hub.on_line(&mut *handle.lock().await, &event(&paid));
        db.execute_batch("DROP TRIGGER full")?;
        // Told once more, and every save of the thread and the once-a-minute look have had their chance.
        hub.on_line(&mut *handle.lock().await, &event(&paid));
        hub.stop_idle(i64::MAX).await;
        assert_eq!(hub.paid_after(at + HOUR), Some(true));
        hub.shut_down().await;
        let again = reopen(home.path()).await?;
        assert!(again.get(&id)?.lock().await.thread.limit.as_ref().is_some_and(|l| l.wait));
        assert_eq!(again.carry_on(at + HOUR).await, None, "Styr started paid usage");
        Ok(())
    }

    /// Two limits without a name may be different ones, so one does not take back what the other said.
    #[tokio::test]
    async fn unnamed_limit_does_not_take_back_paid_usage() -> Result<()> {
        let (hub, handle, at, _line) = waiting().await?;
        let mut l = handle.lock().await;
        hub.on_line(&mut l, &event(&json!({ "status": "allowed", "isUsingOverage": true, "resetsAt": at / 1000 + 5 * 86_400 })));
        assert_eq!(hub.paid_after(at + HOUR), Some(true));
        hub.on_line(&mut l, &event(&json!({ "status": "allowed", "resetsAt": at / 1000 })));
        drop(l);
        assert_eq!(hub.carry_on(at + HOUR).await, None);
        Ok(())
    }

    fn user(l: &mut Live, hub: &Arc<Threads>, text: &str) -> Result<String> {
        let uuid = uuid::Uuid::new_v4().to_string();
        let mut item = sending(&uuid, text);
        hub.store.take_message(&l.thread.id, &mut item, &[])?;
        l.sent.insert(uuid.clone(), item.id);
        l.open.insert(item.id, item);
        Ok(uuid)
    }

    /// Styr went on with two messages. Between the turns of the first and the second it hears that usage is paid.
    #[tokio::test]
    async fn paid_between_two_turns_of_a_round_stops_the_next() -> Result<()> {
        let (hub, handle, at, _line) = waiting().await?;
        let mut l = handle.lock().await;
        l.thread.limit = None;
        let a = user(&mut l, &hub, "a")?;
        let b = user(&mut l, &hub, "b")?;
        (l.turn, l.limits.round, l.limits.chosen) = (Some(now()), 1, Some("five_hour".into()));
        let state = |u: &str, s: &str| json!({ "type": "command_lifecycle", "command_uuid": u, "state": s });
        hub.on_line(&mut l, &state(&a, "started"));
        hub.on_line(&mut l, &state(&a, "completed"));
        hub.on_line(&mut l, &json!({ "type": "result", "subtype": "success" }));
        assert_eq!(l.limits.round, 1);
        hub.on_line(
            &mut l,
            &event(&json!({ "status": "allowed", "rateLimitType": "seven_day", "isUsingOverage": true, "resetsAt": at / 1000 + 86_400 })),
        );
        hub.on_line(&mut l, &state(&b, "started"));
        assert!(
            l.stopping || l.limits.paid || !l.sent.contains_key(&b),
            "the next message of the round runs on paid usage and nobody stops it"
        );
        Ok(())
    }

    /// In work that Styr went on with, the agent asks, the question closes as the limit is met, and nobody answered it.
    #[tokio::test]
    async fn question_cancelled_in_a_round_before_the_limit() -> Result<()> {
        for cancel in [false, true] {
            let (hub, handle, at, _line) = waiting().await?;
            let mut l = handle.lock().await;
            l.thread.limit = None;
            (l.turn, l.limits.round, l.limits.chosen) = (Some(now()), 1, Some("five_hour".into()));
            let asked = json!({ "subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {} });
            hub.on_line(&mut l, &json!({ "type": "control_request", "request_id": "one", "request": asked }));
            if cancel {
                hub.on_line(&mut l, &json!({ "type": "control_cancel_request", "request_id": "one" }));
            }
            hub.on_line(&mut l, &event(&json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": at / 1000 + 3600 })));
            hub.on_line(&mut l, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
            let limit = l.thread.limit.clone().context("limit")?;
            drop(l);
            let started = hub.carry_on(at + 9 * HOUR).await;
            assert!(started.is_none() && !limit.wait && limit.question, "cancel {cancel}: started {started:?} {limit:?}");
        }
        Ok(())
    }

    /// Stop before the agent has begun with "Continue". Later, work of its own meets the limit.
    #[tokio::test]
    async fn stop_before_it_began_leaves_no_yes_behind() -> Result<()> {
        let (hub, handle, at, _line) = waiting().await?;
        let id = handle.lock().await.thread.id.clone();
        let a = {
            let mut l = handle.lock().await;
            l.thread.limit = None;
            let a = user(&mut l, &hub, "Continue")?;
            l.first = l.sent[&a];
            (l.turn, l.limits.round, l.limits.chosen) = (Some(now()), 1, Some("five_hour".into()));
            a
        };
        hub.stop(&id, false, None, None).await?;
        let mut l = handle.lock().await;
        hub.on_line(&mut l, &json!({ "type": "command_lifecycle", "command_uuid": a, "state": "cancelled" }));
        assert!(l.turn.is_none(), "stopped");
        hub.on_line(&mut l, &json!({ "type": "system", "subtype": "init" }));
        hub.on_line(&mut l, &event(&json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": at / 1000 + 3600 })));
        hub.on_line(&mut l, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
        assert!(!l.thread.limit.clone().context("limit")?.wait, "it waits and will go on although the user stopped it");
        Ok(())
    }

    /// Interrupt and read in a round, and paid usage is told before the interrupt has ended the turn.
    #[tokio::test]
    async fn paid_while_interrupting() -> Result<()> {
        let (hub, handle, at, _line) = waiting().await?;
        let id = handle.lock().await.thread.id.clone();
        let b = {
            let mut l = handle.lock().await;
            l.thread.limit = None;
            let b = user(&mut l, &hub, "b")?;
            (l.turn, l.limits.round, l.limits.chosen, l.engine_started) = (Some(now()), 1, Some("five_hour".into()), true);
            b
        };
        hub.stop(&id, true, None, None).await?;
        let mut l = handle.lock().await;
        hub.on_line(
            &mut l,
            &event(&json!({ "status": "allowed", "rateLimitType": "seven_day", "isUsingOverage": true, "resetsAt": at / 1000 + 86_400 })),
        );
        hub.on_line(&mut l, &json!({ "type": "result", "subtype": "error_during_execution", "is_error": true }));
        hub.on_line(&mut l, &json!({ "type": "command_lifecycle", "command_uuid": b, "state": "started" }));
        assert!(l.stopping, "goes on on paid usage");
        Ok(())
    }

    /// Rows SQLite refused before and during the wait keep their place, and held messages come after, once, in order.
    #[tokio::test]
    async fn waiting_rows_and_held_messages_keep_order() -> Result<()> {
        let home = tempfile::tempdir()?;
        let hub = reopen(home.path()).await?;
        let folder = tempfile::tempdir()?;
        let cwd = folder.path().to_string_lossy().to_string();
        hub.trust(&cwd)?;
        let id = hub.create(&cwd, None, None, false, "test").await?.id;
        folder.close()?;
        let handle = hub.get(&id)?;
        let (proc, _line) = Proc::never_reads();
        {
            let mut l = handle.lock().await;
            (l.run, l.proc, l.turn) = (7, Some(proc), Some(now()));
        }
        let at = (now() / 1000 + 60) * 1000;
        let db = rusqlite::Connection::open(home.path().join("styr.db"))?;
        db.execute_batch("CREATE TRIGGER full BEFORE INSERT ON items WHEN NEW.data ->> 'kind' IN ('text','turn') BEGIN SELECT RAISE(ABORT, 'full'); END;")?;
        {
            let mut l = handle.lock().await;
            says(&hub, &mut l, "Working.");
            hub.on_line(&mut l, &event(&json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": at / 1000 })));
            hub.on_line(&mut l, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
            assert!(!l.waiting.is_empty());
        }
        hub.wait_for_limit(&id, true, Some(at)).await?;
        for t in ["one", "two", "three"] {
            hub.send(&id, &uuid::Uuid::new_v4().to_string(), t, vec![]).await?;
        }
        assert_eq!(hub.carry_on(at + HOUR).await, Some(id.clone()));
        let kinds = |items: Vec<Item>| {
            items
                .into_iter()
                .map(|i| match i.body {
                    Body::User { text, status, .. } => format!("{text}:{status}"),
                    Body::Text { text, .. } => format!("T:{text}"),
                    Body::Turn { result, .. } => format!("turn {result}"),
                    Body::Note { .. } => "note".into(),
                    _ => "?".into(),
                })
                .collect::<Vec<_>>()
        };
        db.execute_batch("DROP TRIGGER full")?;
        hub.stop_idle(i64::MAX).await;
        let now_shown = kinds(hub.read(&id).await?.1);
        assert_eq!(now_shown[0], "T:Working.");
        assert_eq!(
            now_shown
                .iter()
                .filter(|k| k.contains(':') && !k.starts_with("T:"))
                .map(|k| k.split(':').next().unwrap_or(""))
                .collect::<Vec<_>>(),
            [GO_ON, "one", "two", "three"]
        );
        hub.shut_down().await;
        assert_eq!(kinds(reopen(home.path()).await?.read(&id).await?.1).len(), now_shown.len() + 1);
        Ok(())
    }

    /// It is kept as failed with a mark, for older versions. The agent may have read it, so sending it on is the user's to say.
    #[tokio::test]
    async fn a_held_message_that_became_uncertain_is_not_sent_on() -> Result<()> {
        let (hub, handle, at, _line) = waiting().await?;
        let id = handle.lock().await.thread.id.clone();
        hub.send(&id, &uuid::Uuid::new_v4().to_string(), "one", vec![]).await?;
        hub.store.db().execute("UPDATE items SET data = json_set(data, '$.uncertain', json('true')) WHERE data ->> 'text' = 'one'", [])?;
        assert_eq!(hub.carry_on(at + HOUR).await, Some(id.clone()));
        let one = hub.read(&id).await?.1.into_iter().find_map(|i| match i.body {
            Body::User { text, status, .. } if text == "one" => Some(status),
            _ => None,
        });
        assert_eq!(one.as_deref(), Some("uncertain"));
        Ok(())
    }

    /// The round goes on with a message written before the question was asked, so that is no answer to it.
    #[tokio::test]
    async fn a_question_from_an_earlier_turn_of_the_round_ends_the_wait() -> Result<()> {
        let state = |uuid: &str, state: &str| json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": state });
        for how in ["error", "between"] {
            let (hub, handle, at, _line) = waiting().await?;
            let mut live = handle.lock().await;
            live.thread.limit = None;
            let a = user(&mut live, &hub, "a")?;
            let b = user(&mut live, &hub, "b")?;
            (live.turn, live.limits.round, live.limits.chosen) = (Some(now()), 1, Some("five_hour".into()));
            hub.on_line(&mut live, &state(&a, "started"));
            let asked = json!({ "subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {} });
            hub.on_line(&mut live, &json!({ "type": "control_request", "request_id": "one", "request": asked }));
            hub.on_line(&mut live, &state(&a, "completed"));
            if how == "error" {
                hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 529, "result": "overloaded" }));
            } else {
                hub.on_line(&mut live, &json!({ "type": "result", "subtype": "success" }));
                hub.on_line(&mut live, &json!({ "type": "control_cancel_request", "request_id": "one" }));
            }
            assert!(live.asks.is_empty());
            hub.on_line(&mut live, &state(&b, "started"));
            hub.on_line(&mut live, &event(&json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": at / 1000 + 3600 })));
            hub.on_line(&mut live, &state(&b, "completed"));
            hub.on_line(&mut live, &json!({ "type": "result", "is_error": true, "api_error_status": 429, "result": "limit" }));
            drop(live);
            assert_eq!(hub.carry_on(at + 9 * HOUR).await, None, "{how}");
        }
        Ok(())
    }
}
