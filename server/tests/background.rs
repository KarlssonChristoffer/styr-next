//! What an agent leaves running when its turn is done. The thread has to show it, Stop has to end it, and it is never lost in
//! silence. No listener: the threads are driven directly, with the fake agent.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use styrd::model::{Body, Item, State, Thread};
use styrd::{store::Store, threads::Threads};

struct Styr {
    threads: Arc<Threads>,
    id: String,
    dir: tempfile::TempDir,
}

impl Styr {
    /// A thread whose first turn has left these running.
    async fn with(tasks: &str) -> Result<Self> {
        static SET: std::sync::Once = std::sync::Once::new();
        // Every test uses the same value, set once.
        SET.call_once(|| unsafe { std::env::set_var("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude")) });
        let dir = tempfile::tempdir()?;
        let cwd = dir.path().join("project");
        std::fs::create_dir(&cwd)?;
        let cwd = cwd.to_string_lossy().into_owned();
        let threads = Threads::new(Store::open(&dir.path().join("styr.db"))?)?;
        threads.trust(&cwd)?;
        let id = threads.create(&cwd, None, None, false, "test").await?.id;
        let styr = Self { threads, id, dir };
        styr.send(&format!("background: {tasks}")).await?;
        styr.until("the end of the turn", 10, |t, i| t.state == State::Idle && turns(i) == ["done"]).await?;
        Ok(styr)
    }

    async fn send(&self, text: &str) -> Result<()> {
        self.threads.send(&self.id, &uuid::Uuid::new_v4().to_string(), text, vec![]).await
    }

    async fn stop(&self) -> Result<()> {
        self.threads.stop_background(&self.id).await
    }

    /// What the agent has read of the stops, in order.
    async fn stops(&self, expected: &str) -> Result<()> {
        let since = Instant::now();
        loop {
            let read = std::fs::read_to_string(self.dir.path().join("project").join("stops")).unwrap_or_default();
            if read.lines().collect::<Vec<_>>().join(" ") == expected {
                return Ok(());
            }
            ensure!(since.elapsed() < Duration::from_secs(5), "it read {read:?}, not {expected}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn until(&self, what: &str, within: u64, ok: impl Fn(&Thread, &[Item]) -> bool) -> Result<Thread> {
        let since = Instant::now();
        loop {
            let (thread, items) = (self.threads.list().await.pop().context("no thread")?, self.threads.read(&self.id).await?.1);
            if ok(&thread, &items) {
                return Ok(thread);
            }
            ensure!(since.elapsed() < Duration::from_secs(within), "not within {within} s: {what}\n{thread:?}\n{items:#?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

fn turns(items: &[Item]) -> Vec<&str> {
    items.iter().filter_map(|i| if let Body::Turn { result, .. } = &i.body { Some(result.as_str()) } else { None }).collect()
}

fn notes(items: &[Item]) -> usize {
    items.iter().filter(|i| matches!(i.body, Body::Note { .. })).count()
}

#[tokio::test]
async fn what_it_leaves_running_is_shown_and_a_stop_ends_all_of_it() -> Result<()> {
    let styr = Styr::with("npm run dev,ambient,review").await?;
    // Housekeeping of its own is no work.
    styr.until("both tasks", 5, |t, _| t.background == ["npm run dev", "review"]).await?;
    styr.stop().await?;
    let thread = styr.until("the end of them", 5, |t, i| t.background.is_empty() && turns(i) == ["done"] && notes(i) == 0).await?;
    assert_eq!((thread.state, thread.activity.is_none()), (State::Idle, true));
    styr.stops("interrupt npm run dev ambient review").await?;
    // The same agent goes on.
    styr.send("hello").await?;
    styr.until("the next turn", 5, |t, i| t.state == State::Idle && turns(i) == ["done", "done"]).await?;
    Ok(())
}

/// Older versions only say when each one starts and ends.
#[tokio::test]
async fn an_older_agent_is_understood_too() -> Result<()> {
    let styr = Styr::with("old,npm run dev").await?;
    styr.until("both tasks", 5, |t, _| t.background == ["old", "npm run dev"]).await?;
    styr.stop().await?;
    styr.until("the end of them", 5, |t, _| t.background.is_empty()).await?;
    Ok(())
}

/// It is for the turn, also when it comes just after the end of it, as from the second half of a double click.
#[tokio::test]
async fn a_plain_stop_leaves_them() -> Result<()> {
    let styr = Styr::with("npm run dev").await?;
    styr.threads.stop(&styr.id, false, None, None).await?;
    styr.send("hello").await?;
    let thread = styr.until("the next turn", 5, |t, i| t.state == State::Idle && turns(i) == ["done", "done"]).await?;
    assert_eq!(thread.background, ["npm run dev"]);
    Ok(())
}

/// A helper stopped by its ID wakes the agent, which then goes on by itself.
#[tokio::test]
async fn a_stopped_helper_does_not_wake_the_agent() -> Result<()> {
    let styr = Styr::with("helper,npm run dev").await?;
    styr.stop().await?;
    styr.until("the end of them", 5, |t, _| t.background.is_empty()).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    styr.until("rest", 1, |t, i| t.state == State::Idle && turns(i) == ["done"]).await?;
    Ok(())
}

/// Something ended just before the stop, so the agent begins a turn of its own just after it.
#[tokio::test]
async fn an_agent_that_wakes_right_after_the_stop_is_stopped_too() -> Result<()> {
    let styr = Styr::with("late").await?;
    styr.stop().await?;
    styr.until("the end of its own turn", 5, |t, i| t.state == State::Idle && turns(i) == ["done", "stopped"]).await?;
    Ok(())
}

/// The user has gone on since the stop, so what the new work leads to is wanted.
#[tokio::test]
async fn new_work_after_the_stop_may_wake_the_agent() -> Result<()> {
    let styr = Styr::with("npm run dev").await?;
    styr.stop().await?;
    styr.until("the end of it", 5, |t, _| t.background.is_empty()).await?;
    styr.send("background: brief").await?;
    styr.until("both turns", 5, |t, i| t.state == State::Idle && turns(i) == ["done", "done", "done"]).await?;
    Ok(())
}

#[tokio::test]
async fn a_task_that_does_not_stop_goes_with_its_agent() -> Result<()> {
    let styr = Styr::with("stuck").await?;
    styr.stop().await?;
    styr.until("the stop to show", 5, |t, _| t.activity.as_ref().is_some_and(|a| a.phase == "stopping") && t.background == ["stuck"])
        .await?;
    styr.until("the end of it", 15, |t, i| {
        // It may still run, and nothing in Styr can stop it any more.
        t.background.is_empty() && t.activity.is_none() && t.state == State::Idle && notes(i) == 1
    })
    .await?;
    ensure!(!styr.threads.has_engine(&styr.id).await, "the agent that would not stop it still runs");
    Ok(())
}

/// A message sent after the stop is a wish to go on, so its turn is not ended for the sake of a task that will not stop.
#[tokio::test]
async fn a_message_after_the_stop_is_not_ended_with_a_stuck_task() -> Result<()> {
    let styr = Styr::with("stuck").await?;
    styr.stop().await?;
    styr.send("långsamt").await?;
    styr.until("work", 5, |t, _| t.state == State::Working && t.activity.as_ref().is_some_and(|a| a.phase == "tool")).await?;
    tokio::time::sleep(Duration::from_secs(9)).await;
    std::fs::write(styr.dir.path().join("project").join("go"), "")?;
    let thread = styr.until("its end", 5, |t, i| t.state == State::Idle && turns(i) == ["done", "done"]).await?;
    assert_eq!(thread.background, ["stuck"]);
    Ok(())
}

#[tokio::test]
async fn archiving_stops_it_and_lets_the_agent_go() -> Result<()> {
    let styr = Styr::with("npm run dev").await?;
    styr.threads.patch(&styr.id, &json!({ "archived": true })).await?;
    let thread = styr.until("the archive", 1, |t, _| t.archived).await?;
    ensure!(thread.background.is_empty() && !styr.threads.has_engine(&styr.id).await);
    styr.stops("interrupt npm run dev").await
}

/// The agent waits for an answer that will not come, so archiving ends the turn too.
#[tokio::test]
async fn archiving_with_an_open_question_stops_it_too() -> Result<()> {
    let styr = Styr::with("npm run dev").await?;
    styr.send("lov").await?;
    styr.until("the question", 5, |t, _| t.state == State::NeedsYou).await?;
    styr.threads.patch(&styr.id, &json!({ "archived": true })).await?;
    let thread = styr.until("the archive", 1, |t, i| t.archived && notes(i) == 0).await?;
    ensure!(thread.background.is_empty() && !styr.threads.has_engine(&styr.id).await);
    styr.stops("interrupt npm run dev").await
}

/// The agent hears no stop in the next turn, so it is ended, and what ran with it.
#[tokio::test]
async fn work_lost_with_an_agent_that_does_not_stop_is_told() -> Result<()> {
    let styr = Styr::with("npm run dev").await?;
    styr.send("döv").await?;
    styr.until("work", 5, |t, _| t.state == State::Working).await?;
    styr.threads.stop(&styr.id, false, None, None).await?;
    styr.until("the end of it", 15, |t, i| t.background.is_empty() && turns(i) == ["done", "stopped"] && notes(i) == 1).await?;
    Ok(())
}

/// The server closes, and what ran goes with it. The next start has to say so.
#[tokio::test]
async fn work_lost_in_a_restart_is_told() -> Result<()> {
    let styr = Styr::with("npm run dev").await?;
    styr.until("the task", 5, |t, _| t.background == ["npm run dev"]).await?;
    styr.threads.shut_down().await;
    // A window can still say something before the server has closed.
    styr.threads.patch(&styr.id, &json!({ "seen": true })).await?;
    let again = Threads::new(Store::open(&styr.dir.path().join("styr.db"))?)?;
    let thread = again.list().await.pop().context("no thread")?;
    assert_eq!((thread.state, thread.background.len(), thread.unread), (State::Failed, 0, true));
    let told = |i: &Item| matches!(&i.body, Body::Note { text } if text.contains("may still be running"));
    let items = again.read(&styr.id).await?.1;
    assert_eq!((notes(&items), items.iter().any(told)), (1, true));
    Ok(())
}
