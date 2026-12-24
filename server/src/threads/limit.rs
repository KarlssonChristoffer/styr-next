//! A thread stopped by the plan's usage limit, and going on with it when the limit opens. Only when the user has asked for it, for that
//! thread, and never with anything but the plan: Styr changes no account, model or setting, and stops where paid usage would begin.
//!
//! What Claude Code tells: https://code.claude.com/docs/en/agent-sdk/typescript (`SDKRateLimitEvent`, `SDKAssistantMessageError`). The
//! time is only taken from `resetsAt`. The clock time in its error text has no day.
use super::handover::For;
use super::{Live, Threads, held, saved, sending, set_status};
use crate::model::{Body, Image, Item, State, Thread, now};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
    /// The user chose that Styr goes on when it opens.
    pub wait: bool,
    /// How many times Styr has gone on by itself and been stopped again.
    pub rounds: u32,
    /// Messages written during the wait, oldest first, by uuid. Until they are sent they are saved as not sent, which older
    /// windows and servers understand.
    pub held: Vec<String>,
}

/// What the engine has said about the limit.
#[derive(Default)]
pub(super) struct Heard {
    /// The latest `rate_limit_info`. It is only told when it changes, so it also counts in later turns.
    info: Value,
    /// In this turn: it said no, a reply was refused, the turn uses paid usage, and the result with its HTTP status and text.
    rejected: bool,
    refused: bool,
    paid: bool,
    result: Option<(Option<u64>, String)>,
    /// Which time in a row Styr has gone on by itself, while that work runs. Otherwise 0.
    round: u32,
}

fn is(value: &Value, any: &[&str]) -> bool {
    value.as_str().is_some_and(|s| any.contains(&s))
}

fn opens(info: &Value, now: i64) -> Option<i64> {
    let at = info["resetsAt"].as_f64()? * 1000.0;
    (at > now as f64 && at <= (now + LONGEST) as f64).then_some(at as i64)
}

/// Whether going on uses more than the plan, by any of the ways Claude Code has of saying so.
fn paid(info: &Value) -> bool {
    info["isUsingOverage"] == true
        || info["overageInUse"] == true
        || info["rateLimitType"] == "overage"
        || info["errorCode"] == "credits_required"
        || info["status"] == "rejected" && is(&info["overageStatus"], &["allowed", "allowed_warning"])
}

impl Heard {
    /// Whether the plan's limit ended the turn. Other errors can have the same HTTP status, as when the service is busy.
    fn hit(&self) -> bool {
        let Some((code, text)) = &self.result else { return false };
        let refused = self.refused || *code == Some(429);
        let named = ["You've hit your", "You've reached your"].iter().any(|start| text.starts_with(start));
        code.is_none_or(|code| code == 429) && (self.rejected || refused && (self.info["status"] == "rejected" || named))
    }
}

impl Live {
    fn due(&self, now: i64) -> Option<i64> {
        let at = self.thread.limit.as_ref().filter(|l| l.wait && !l.paid)?.at?;
        let rests = self.turn.is_none() && !self.stopping && self.asks.is_empty() && self.answering.is_empty();
        // A stopped engine can have left messages that another one is about to get.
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
            ensure!(limit.at.is_some(), "Claude Code did not say when the limit opens, so Styr cannot wait for it.");
            ensure!(limit.at == at, "The time has changed. Check when the limit opens and choose again.");
            ensure!(live.turn.is_none() && !live.thread.archived, "This thread is not waiting for a usage limit now.");
            limit.rounds = 0;
        }
        live.thread.limit = Some(limit);
        if let Err(e) = self.save_thread(&mut live) {
            live.thread.limit = Some(before);
            return Err(e).context("Styr could not save your choice, so nothing has changed. Try again.");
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
        // The marker of a warning that is not saved is only on disk, and must not be written over.
        self.settle_warnings(live).context("Styr could not save the message.")?;
        if self.store.hold_message(&mut thread, &mut item, images)? {
            thread.unsent += live.unsent_waiting();
            live.thread = thread;
            self.announce(live, &item);
            self.changed(live);
        }
        Ok(())
    }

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
            // Somebody who is at it already sends something.
            let Ok(Ok(_door)) = self.door(&id).map(|door| door.try_lock_owned()) else { continue };
            // As for any message: never beside a terminal that has the conversation.
            let mut live = match self.catch_up(&id, For::Message { closed: false }).await {
                Ok(live) => live,
                Err(_) if self.still_open().is_err() => return None,
                Err(e) => {
                    self.stay(&mut *thread.lock().await, now, &e);
                    continue;
                }
            };
            // The user may have taken it back, or another look at the clock been faster.
            if live.due(now).is_none() {
                continue;
            }
            match self.go_on(&mut live).await {
                Ok(()) => return Some(id),
                Err(e) => saved(Err(e)),
            }
        }
        None
    }

    /// Styr could not go on, so that is up to the user. What was written during the wait is shown as not sent.
    fn stay(&self, live: &mut Live, now: i64, why: &anyhow::Error) {
        if live.due(now).is_none() {
            return;
        }
        if let Some(limit) = &mut live.thread.limit {
            limit.wait = false;
        }
        live.thread.unread = true;
        self.add(live, Body::Note { text: format!("The usage limit has opened, but Styr did not go on. {why:#}") });
        self.changed(live);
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
            live.heard.round = limit.rounds + 1;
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
            live.heard = Heard { info: std::mem::take(&mut live.heard.info), ..Heard::default() };
        }
        if live.thread.limit.take().is_some_and(|l| l.wait) {
            let text = "You sent a message now, so this thread no longer waits for the usage limit.";
            self.add(live, Body::Note { text: text.into() });
        }
    }

    pub(super) fn hear_limit(self: &Arc<Self>, live: &mut Live, info: &Value) {
        live.heard.info = info.clone();
        live.heard.rejected |= info["status"] == "rejected";
        if live.heard.round == 0 || live.turn.is_none() || live.stopping || !paid(info) {
            return;
        }
        // Nobody has said yes to that. Messages it has not read are given back.
        live.heard.paid = true;
        let text = "Claude Code said that going on uses paid extra usage, so Styr stopped the agent. Some may already have been used. \
                    Whether to go on is up to you.";
        self.add(live, Body::Note { text: text.into() });
        saved(self.stop_now(live, false, None));
    }

    pub(super) fn hear_refusal(live: &mut Live, message: &Value) {
        live.heard.refused |= message["error"] == "rate_limit";
    }

    pub(super) fn hear_result(live: &mut Live, m: &Value) {
        live.heard.result = Some((m["api_error_status"].as_u64(), m["result"].as_str().unwrap_or("").into()));
    }

    /// At the end of every turn: whether the limit was why, and if Styr is to wait for it once more. Saved with the end of the turn.
    /// True when the turn ended because it used paid usage.
    pub(super) fn limit_at_end(&self, live: &mut Live, result: &str) -> bool {
        let hit = result == "failed" && live.heard.hit();
        let next = Heard { info: live.heard.info.clone(), ..Heard::default() };
        let heard = std::mem::replace(&mut live.heard, next);
        if live.proc.is_some() && live.first_pending_message().is_some() {
            // Written during the wait and sent with the rest, so still a part of the same round.
            live.heard.round = heard.round;
        }
        if !hit && !heard.paid {
            // The agent can take a turn of its own while the thread waits. That is not what the user waits for.
            if live.thread.limit.as_ref().is_some_and(|l| !l.wait) {
                live.thread.limit = None;
            }
            return false;
        }
        let before = live.thread.limit.take();
        let waited = before.as_ref().map_or(heard.round > 0, |l| l.wait);
        let mut limit = Limit {
            at: opens(&heard.info, now()),
            which: heard.info["rateLimitType"].as_str().map(String::from),
            paid: heard.paid || paid(&heard.info),
            wait: false,
            rounds: heard.round.max(before.as_ref().map_or(0, |l| l.rounds)),
            held: before.map(|l| l.held).unwrap_or_default(),
        };
        let why = if heard.paid {
            None // Told already.
        } else if limit.paid {
            Some("Going on now would use paid extra usage, so Styr no longer waits. Whether to go on is up to you.".to_string())
        } else if limit.at.is_none() {
            Some("The usage limit stopped this thread again, and Claude Code did not say when it opens. Styr no longer waits.".into())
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
    use crate::store::Store;
    use serde_json::json;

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
        let at = |resets: Value| opens(&json!({ "resetsAt": resets }), now);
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
}
