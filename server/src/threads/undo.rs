//! Undo from a message, for a thread in a separate copy of its own. `snapshot.rs` does the work with the files. Here is when it
//! may be done, and what the windows are told.
use super::{Live, Threads, saved};
use crate::copy;
use crate::model::{Body, clip_str, now};
use crate::snapshot::{Copy, Point};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{oneshot, watch};

/// How long a message waits for its snapshot. Most take a small part of this.
const LIMIT: Duration = Duration::from_secs(2);
/// How long the first message waits for the engine to have started. It reads nothing before that, but one that never tells
/// must not hold up the message for long.
const START: Duration = Duration::from_secs(10);
/// How long after that for the copy to be whole.
const WHOLE: Duration = Duration::from_secs(1);

const OWN_FOLDER: &str = "Undo needs a separate copy. In your own folder, other programs and threads may be changing files too.";
const REMOTE: &str = "Undo is not available for folders on another computer.";
const MIDWAY: &str = "You wrote this while the agent was working. Use an earlier message.";

impl Threads {
    /// Saves the files for a message that is about to start the agent. The message waits for what this gives, in the line to the
    /// engine and not under the thread's lock.
    pub(super) fn remember_files(self: &Arc<Self>, live: &Live, uuid: &str) -> Option<oneshot::Receiver<()>> {
        let ready = live.proc.as_ref()?.ready.clone();
        let place = own_place(live)?;
        let midway = live.turn.is_some() || !live.sent.is_empty() || !live.asks.is_empty();
        let first = live.thread.copy;
        let (go, after) = oneshot::channel();
        let (hub, id, uuid) = (Arc::downgrade(self), live.thread.id.clone(), uuid.to_string());
        tokio::spawn(async move {
            let about = Point { uuid: Some(uuid.clone()), at: now(), ..Point::default() };
            let taken = if midway { Err(MIDWAY.into()) } else { take(&id, &place, first.then_some(ready), about.clone()).await };
            // Nobody waits for an engine that is gone.
            let Some(hub) = hub.upgrade() else { return };
            let Ok(live) = hub.get(&id) else { return };
            let mut live = live.lock().await;
            if live.sent.contains_key(&uuid) {
                hub.keep_point(&mut live, &place, about, taken);
            }
            drop(live);
            // Only now: what the agent does next must not be able to come before the snapshot counts.
            go.send(()).ok();
            if let Some(copy) = Copy::of(&id, &place) {
                aside(move || log(copy.tidy())).ok();
            }
        });
        // A message in the middle of work has nothing to wait for.
        (!midway).then_some(after)
    }

    fn keep_point(&self, live: &mut Live, place: &Path, about: Point, taken: Result<crate::snapshot::Taken, String>) {
        let copy = Copy::of(&live.thread.id, place);
        let kept = match (&copy, taken) {
            (Some(copy), Ok(taken)) => copy.commit(taken).map_err(|e| format!("Styr could not save the files. {e:#}")),
            (None, Ok(_)) => Err("The separate copy is no longer there.".into()),
            (_, Err(why)) => Err(why),
        };
        let mut points = json!(copy.as_ref().and_then(|copy| copy.points().ok()).unwrap_or_default());
        if let Err(why) = kept {
            let missing = Point { missing: Some(clip_str(&why, 400)), ..about };
            let saved = copy.as_ref().map(|copy| copy.missing(&missing).and_then(|taken| copy.commit(taken)));
            match (saved, &copy) {
                (Some(Ok(_)), Some(copy)) => points = json!(copy.points().unwrap_or_default()),
                // The disk may be full. The window hears why all the same, for as long as it is open.
                _ => points.as_array_mut().into_iter().for_each(|all| all.push(json!(missing))),
            }
        }
        self.tell_points(live, points);
    }

    /// On an ordinary message about the thread, since older windows count the numbers but skip what they do not know.
    fn tell_points(&self, live: &mut Live, points: Value) {
        let thread = json!(live.thread);
        self.say_in(live, json!({ "t": "thread", "data": thread, "undo": { "offered": true, "why": null, "points": points } }));
    }

    pub async fn undo_points(&self, id: &str) -> Result<Value> {
        let live = self.get(id)?;
        let live = live.lock().await;
        if live.thread.cwd.starts_with("ssh://") {
            return Ok(json!({ "offered": false, "why": REMOTE, "points": [] }));
        }
        let Some(place) = own_place(&live) else {
            return Ok(json!({ "offered": false, "why": OWN_FOLDER, "points": [] }));
        };
        // While the first message is on its way there is no copy yet.
        let points = Copy::of(id, &place).map(|copy| copy.points()).transpose()?.unwrap_or_default();
        Ok(json!({ "offered": true, "why": null, "points": points }))
    }

    /// What going back to a point would change.
    pub async fn undo_look(&self, id: &str, point: &str) -> Result<Value> {
        let live = self.get(id)?;
        let live = live.lock().await;
        let copy = self.at_rest(&live)?;
        // Reading everything can take a while, and changes nothing. The yes is checked again.
        drop(live);
        let point = point.to_string();
        Ok(json!(aside(move || copy.look(&point))?.await??))
    }

    /// Puts the files back. The thread is locked until it is done, so no message can start the agent meanwhile and a closing
    /// server waits.
    pub async fn undo(&self, id: &str, point: &str, seen: &str) -> Result<usize> {
        let live = self.get(id)?;
        let mut live = live.lock().await;
        self.still_open()?;
        let copy = self.at_rest(&live)?;
        let to = copy.points()?.into_iter().find(|p| p.id == point);
        let to = to.context("This undo point is no longer there. Styr keeps the newest ones.")?;
        // The files are not as they were, whatever comes of this. A window reads what the thread changed again when this moves.
        live.thread.updated = now();
        saved(self.save_thread(&mut live));
        let (work, wanted, saw) = (copy.clone(), point.to_string(), seen.to_string());
        let done = tokio::task::spawn_blocking(move || work.back(&wanted, &saw, now())).await?;
        if done.is_err() {
            // Unless all could be moved back, there is now a point that says it was cut off.
            self.tell_points(&mut live, json!(copy.points().unwrap_or_default()));
        }
        let (before, changes) = done?;
        let files = if changes == 1 { "1 file".into() } else { format!("{changes} files") };
        let text = if to.back {
            format!("You undid that. {files} changed.")
        } else {
            format!("You put {files} back to before {}", self.quote(id, &to))
        };
        let note = self.add(&mut live, Body::Note { text });
        let work = copy.clone();
        log(tokio::task::spawn_blocking(move || work.finish(&before, note.id)).await?);
        self.tell_points(&mut live, json!(copy.points().unwrap_or_default()));
        Ok(changes)
    }

    fn quote(&self, id: &str, point: &Point) -> String {
        let items = self.store.items(id).unwrap_or_default();
        let text = items.into_iter().find_map(|item| match item.body {
            Body::User { uuid, text, .. } if Some(&uuid) == point.uuid.as_ref() => Some(text),
            _ => None,
        });
        let line = text.as_deref().and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty())).unwrap_or("a message").to_string();
        let short: String = line.chars().take(80).collect();
        format!("\u{201c}{}{}\u{201d}.", short.trim_end(), if short.len() < line.len() { "…" } else { "" })
    }

    /// The thread's copy, when nothing of ours is working in it and Git may run there.
    fn at_rest(&self, live: &Live) -> Result<Copy> {
        let t = &live.thread;
        ensure!(!t.cwd.starts_with("ssh://"), REMOTE);
        let place = own_place(live).context(OWN_FOLDER)?;
        if live.turn.is_some() || live.stopping || !live.sent.is_empty() {
            bail!("The agent is working. Wait until it is done, or stop it first.");
        }
        ensure!(live.asks.is_empty(), "The agent waits for your answer. Answer it first.");
        ensure!(live.background.is_empty(), "The agent has something running in the background. Wait until it is done, or stop it first.");
        copy::stays_inside(&t.cwd, false)?;
        ensure!(self.trusts(&t.cwd)?, "Approve the folder in New thread before continuing.");
        let copy = Copy::of(&t.id, &place).context("The separate copy is no longer there, or no longer belongs to its project.")?;
        let others = self.store.threads()?;
        let other = others.iter().find(|o| o.id != t.id && !o.archived && copy::inside(&o.cwd, &place) && !nested(&o.id, &o.cwd));
        if let Some(other) = other {
            bail!("Another thread works in the same copy: {}. Archive it first.", other.title);
        }
        Ok(copy)
    }
}

/// A thread in a copy of its own inside this one shares no files with it.
fn nested(id: &str, cwd: &str) -> bool {
    Copy::of(id, Path::new(cwd)).is_some()
}

/// Where the thread's own copy is, or will be once the engine has made it.
fn own_place(live: &Live) -> Option<PathBuf> {
    let t = &live.thread;
    if live.spare || t.cwd.starts_with("ssh://") {
        return None;
    }
    let (cwd, name) = (PathBuf::from(&t.cwd), copy::name(&t.id));
    if t.copy {
        return Some(cwd.join(".claude").join("worktrees").join(name));
    }
    let same = cwd.file_name()?.to_str()?;
    let same = if cfg!(windows) { same.eq_ignore_ascii_case(&name) } else { same == name };
    (same && copy::copy_root(cwd.parent()?)).then_some(cwd)
}

/// A snapshot that is on disk but does not count yet, or why there is none.
async fn take(id: &str, place: &Path, starting: Option<watch::Receiver<bool>>, about: Point) -> Result<crate::snapshot::Taken, String> {
    if let Some(mut ready) = starting {
        // The copy is made before this answer, and what the engine itself puts in it.
        match tokio::time::timeout(START, ready.wait_for(|ready| *ready)).await {
            Ok(Ok(_)) => {}
            Ok(Err(_)) => return Err("The agent ended before it had started.".into()),
            Err(_) => return Err("The agent took too long to start.".into()),
        }
        let since = std::time::Instant::now();
        while !Copy::of(id, place).is_some_and(|copy| copy.whole()) {
            if since.elapsed() > WHOLE {
                return Err("The separate copy was not ready in time.".into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    let copy = Copy::of(id, place).ok_or("The separate copy is no longer there, or no longer belongs to its project.")?;
    // It goes on past the limit, so that the next one has less to read. What it then gives is thrown away.
    let work = aside(move || copy.take(&about)).map_err(|e| format!("Styr could not save the files. {e:#}"))?;
    match tokio::time::timeout(LIMIT, work).await {
        Ok(Ok(taken)) => taken.map_err(|e| format!("Styr could not save the files. {e:#}")),
        Ok(Err(_)) => Err("Styr could not save the files.".into()),
        Err(_) => Err("Saving the files took too long, and the agent did not wait.".into()),
    }
}

/// Work that changes nothing the user has. It gets a thread of its own, since closing Styr waits for Tokio's, and Git may never answer.
fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<oneshot::Receiver<T>> {
    let (done, said) = oneshot::channel();
    std::thread::Builder::new().name("undo".into()).spawn(move || done.send(work()).ok())?;
    Ok(said)
}

fn log(result: Result<()>) {
    if let Err(e) = result {
        eprintln!("styrd: undo: {e:#}");
    }
}
