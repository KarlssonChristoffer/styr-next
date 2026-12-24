//! A thread stopped by the plan's limit, and carrying on with it when the limit opens. The time is the test's own: it says what time it
//! is to `carry_on`, so nothing here waits for a clock. A kill is a copy of the database as it is at that moment, opened by a new server.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use styrd::model::{Body, Image, Item, State, Thread, now};
use styrd::{store::Store, threads::Threads};
use tempfile::TempDir;

mod common;

const HOUR: i64 = 3_600_000;
const GO_ON: &str = "Continue where you left off.";

struct Styr {
    /// Holds the database. The agent's folder is another one, so a copy of the database never moves the project.
    home: TempDir,
    folder: Arc<TempDir>,
    threads: Arc<Threads>,
}

fn fake() {
    // Every test sets the same values, before any agent starts.
    unsafe { std::env::set_var("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude")) };
}

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// What Claude Code tells about a limit that opens at this time, in milliseconds.
fn info(opens: i64) -> Value {
    json!({ "status": "rejected", "rateLimitType": "five_hour", "resetsAt": opens / 1000 })
}

impl Styr {
    fn new() -> Result<Self> {
        fake();
        let home = TempDir::new()?;
        let folder = Arc::new(TempDir::new()?);
        let threads = Threads::new(Store::open(&home.path().join("styr.db"))?)?;
        threads.trust(&folder.path().to_string_lossy())?;
        Ok(Self { home, folder, threads })
    }

    /// Another server on what the disk had at this moment, as after a kill or a power cut.
    fn killed(&self) -> Result<Self> {
        let home = TempDir::new()?;
        let copy = home.path().join("styr.db");
        self.db()?.execute("VACUUM INTO ?1", [copy.to_string_lossy()])?;
        Ok(Self { threads: Threads::new(Store::open(&copy)?)?, home, folder: self.folder.clone() })
    }

    fn db(&self) -> Result<rusqlite::Connection> {
        Ok(rusqlite::Connection::open(self.home.path().join("styr.db"))?)
    }

    fn limit(&self, info: &Value) -> Result<()> {
        Ok(std::fs::write(self.folder.path().join("limit"), info.to_string())?)
    }

    fn open_up(&self) -> Result<()> {
        Ok(std::fs::remove_file(self.folder.path().join("limit"))?)
    }

    async fn begin(&self, text: &str) -> Result<String> {
        self.threads.begin(&self.folder.path().to_string_lossy(), None, None, false, &id(), text, vec![]).await
    }

    async fn send(&self, thread: &str, text: &str) -> Result<()> {
        self.threads.send(thread, &id(), text, vec![]).await
    }

    async fn thread(&self, id: &str) -> Result<Thread> {
        self.threads.list().await.into_iter().find(|t| t.id == id).context("thread")
    }

    async fn items(&self, id: &str) -> Result<Vec<Item>> {
        Ok(self.threads.read(id).await?.1)
    }

    async fn until(&self, id: &str, what: &str, ok: impl Fn(&Thread, &[Item]) -> bool) -> Result<Thread> {
        for _ in 0..400 {
            let (thread, items) = (self.thread(id).await?, self.items(id).await?);
            if ok(&thread, &items) {
                return Ok(thread);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        anyhow::bail!("never: {what}\n{:#?}\n{:#?}", self.thread(id).await?, self.items(id).await?)
    }

    /// A thread that stopped on a limit that opens in an hour, and when that is.
    async fn stopped(&self) -> Result<(String, i64)> {
        let opens = (now() / 1000) * 1000 + HOUR;
        self.limit(&info(opens))?;
        let t = self.begin("build it").await?;
        let thread = self.until(&t, "stopped", |t, _| t.state == State::Failed).await?;
        ensure!(thread.limit.as_ref().is_some_and(|l| l.at == Some(opens) && !l.wait && !l.paid), "{:?}", thread.limit);
        Ok((t, opens))
    }

    async fn waiting(&self) -> Result<(String, i64)> {
        let (t, opens) = self.stopped().await?;
        self.threads.wait_for_limit(&t, true, Some(opens)).await?;
        Ok((t, opens))
    }

    async fn idle(&self, id: &str) -> Result<Thread> {
        self.until(id, "idle", |t, i| t.state == State::Idle && matches!(i.last(), Some(Item { body: Body::Turn { .. }, .. }))).await
    }
}

/// The user's messages in the order of the history, with their status.
fn messages(items: &[Item]) -> Vec<(&str, &str)> {
    items
        .iter()
        .filter_map(|i| match &i.body {
            Body::User { text, status, .. } => Some((text.as_str(), status.as_str())),
            _ => None,
        })
        .collect()
}

fn notes(items: &[Item]) -> String {
    let all = items.iter().filter_map(|i| if let Body::Note { text } = &i.body { Some(text.as_str()) } else { None });
    all.collect::<Vec<_>>().join("\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_carries_on_once_when_the_limit_has_opened_and_never_without_a_yes() -> Result<()> {
    let styr = Styr::new()?;
    let (t, opens) = styr.stopped().await?;
    assert_eq!(styr.threads.carry_on(opens + 9 * HOUR).await, None, "nobody asked for it");
    styr.threads.wait_for_limit(&t, true, Some(opens)).await?;
    assert_eq!(styr.threads.carry_on(opens - 1).await, None);
    assert_eq!(styr.threads.carry_on(opens).await, None, "clocks differ a little, so it waits a moment longer");
    styr.open_up()?;
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, Some(t.clone()));
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, None);
    let thread = styr.idle(&t).await?;
    assert_eq!(thread.limit, None);
    let items = styr.items(&t).await?;
    assert_eq!(messages(&items), [("build it", "read"), (GO_ON, "read")]);
    assert!(notes(&items).contains("continued this thread"));
    assert_eq!(styr.threads.carry_on(opens + 9 * HOUR).await, None);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_choice_can_be_taken_back_and_two_windows_agree() -> Result<()> {
    let styr = Styr::new()?;
    let (t, opens) = styr.stopped().await?;
    assert!(styr.threads.wait_for_limit(&t, true, Some(opens - 1000)).await.is_err(), "a yes to another time than the one that counts");
    assert!(styr.threads.wait_for_limit(&t, true, None).await.is_err());
    // Both windows say yes, then one of them no and the other one the same again.
    let (one, two) = tokio::join!(styr.threads.wait_for_limit(&t, true, Some(opens)), styr.threads.wait_for_limit(&t, true, Some(opens)));
    one.and(two)?;
    styr.threads.wait_for_limit(&t, false, None).await?;
    styr.threads.wait_for_limit(&t, false, None).await?;
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, None);
    assert_eq!(styr.killed()?.threads.carry_on(opens + HOUR).await, None, "a no also holds after a restart");
    styr.threads.wait_for_limit(&t, true, Some(opens)).await?;
    styr.open_up()?;
    // Two clocks that go off at once start it once.
    let (one, two) = tokio::join!(styr.threads.carry_on(opens + HOUR), styr.threads.carry_on(opens + HOUR));
    assert_eq!([one, two].iter().flatten().count(), 1);
    assert!(styr.threads.wait_for_limit(&t, true, Some(opens)).await.is_err(), "it has gone on");
    styr.idle(&t).await?;
    assert_eq!(messages(&styr.items(&t).await?).len(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_time_that_cannot_be_read_is_unknown_and_nothing_can_wait_for_it() -> Result<()> {
    let styr = Styr::new()?;
    let soon = now() / 1000 + 3600;
    let bad =
        [Value::Null, json!("15:45"), json!(-5), json!(soon * 1000), json!(soon - 7200), json!(0), json!(true), json!({ "at": soon })];
    for resets in bad {
        styr.limit(&json!({ "status": "rejected", "rateLimitType": "seven_day", "resetsAt": resets }))?;
        let t = styr.begin("build it").await?;
        let thread = styr.until(&t, "stopped", |t, _| t.state == State::Failed).await?;
        let limit = thread.limit.context("still a limit")?;
        assert_eq!(limit.at, None, "{resets}");
        assert!(styr.threads.wait_for_limit(&t, true, None).await.is_err());
    }
    // Not a word about it, only the error text. Its clock time has no day and no reliable zone.
    styr.limit(&Value::Null)?;
    let t = styr.begin("build it").await?;
    let thread = styr.until(&t, "stopped", |t, _| t.state == State::Failed).await?;
    assert_eq!(thread.limit.context("still a limit")?.at, None);
    assert_eq!(styr.threads.carry_on(i64::MAX).await, None);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_errors_and_warnings_are_not_a_limit() -> Result<()> {
    let styr = Styr::new()?;
    styr.limit(&json!({ "status": "allowed_warning", "rateLimitType": "five_hour", "utilization": 0.9, "resetsAt": now() / 1000 + 60 }))?;
    let t = styr.begin("fel").await?;
    let thread = styr.until(&t, "failed", |t, _| t.state == State::Failed).await?;
    assert_eq!(thread.limit, None);
    assert_eq!(styr.threads.limit.lock().unwrap()["status"], "allowed_warning", "the window hears of the warning");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paid_usage_is_never_started_by_styr() -> Result<()> {
    let styr = Styr::new()?;
    let opens = (now() / 1000) * 1000 + HOUR;
    // Before any yes: every way Claude Code has of saying that going on costs extra.
    for paid in [
        json!({ "overageStatus": "allowed" }),
        json!({ "overageStatus": "allowed_warning" }),
        json!({ "rateLimitType": "overage" }),
        json!({ "overageInUse": true }),
        json!({ "errorCode": "credits_required" }),
    ] {
        let mut told = info(opens);
        told.as_object_mut().unwrap().extend(paid.as_object().unwrap().clone());
        styr.limit(&told)?;
        let t = styr.begin("build it").await?;
        let thread = styr.until(&t, "stopped", |t, _| t.state == State::Failed).await?;
        assert!(thread.limit.context("limit")?.paid, "{paid}");
        assert!(styr.threads.wait_for_limit(&t, true, Some(opens)).await.is_err());
    }
    // Found out only as Styr carries on: the agent is stopped, and what the user wrote is given back.
    let (t, opens) = styr.waiting().await?;
    styr.send(&t, "and the tests").await?;
    styr.limit(&json!({ "status": "allowed", "isUsingOverage": true }))?;
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, Some(t.clone()));
    let thread = styr.until(&t, "stopped", |t, i| t.state == State::Failed && notes(i).contains("paid extra usage")).await?;
    assert!(thread.limit.context("limit")?.paid);
    assert!(thread.unread, "the user has to know");
    assert_eq!(messages(&styr.items(&t).await?).last(), Some(&("and the tests", "failed")));
    assert_eq!(styr.threads.carry_on(opens + 9 * HOUR).await, None);
    // A turn the user starts is the user's own choice.
    let own = styr.begin("långsamt").await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(styr.thread(&own).await?.state, State::Working);
    std::fs::write(styr.folder.path().join("go"), "")?;
    styr.idle(&own).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_waits_for_the_new_time_when_the_limit_is_hit_again_and_gives_up_after_three() -> Result<()> {
    let styr = Styr::new()?;
    let (t, mut opens) = styr.waiting().await?;
    for round in 1..=3 {
        let next = opens + 5 * HOUR;
        styr.limit(&info(next))?;
        assert_eq!(styr.threads.carry_on(opens + HOUR).await, Some(t.clone()), "round {round}");
        let thread = styr.until(&t, "stopped again", |t, _| t.state == State::Failed && t.limit.is_some()).await?;
        let limit = thread.limit.context("limit")?;
        assert_eq!((limit.at, limit.rounds, limit.wait), (Some(next), round, round < 3));
        assert_eq!(styr.threads.carry_on(next - 1).await, None, "the old time no longer counts");
        opens = next;
    }
    assert!(notes(&styr.items(&t).await?).contains("3 times"));
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, None);
    // A new yes from the user starts counting again. The rounds are remembered over a restart until then.
    assert_eq!(styr.killed()?.thread(&t).await?.limit.context("limit")?.rounds, 3);
    styr.threads.wait_for_limit(&t, true, Some(opens)).await?;
    assert_eq!(styr.thread(&t).await?.limit.context("limit")?.rounds, 0);
    // Without a new time it cannot wait on its own.
    styr.limit(&json!({ "status": "rejected" }))?;
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, Some(t.clone()));
    let thread = styr.until(&t, "stopped again", |t, _| t.state == State::Failed && t.limit.is_some()).await?;
    assert!(thread.limit.is_some_and(|l| !l.wait && l.at.is_none()));
    assert!(notes(&styr.items(&t).await?).contains("did not say when"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_user_writes_meanwhile_is_kept_in_order_and_sent_once() -> Result<()> {
    let styr = Styr::new()?;
    let (t, opens) = styr.waiting().await?;
    let first = id();
    let picture = || vec![Image { media: "image/png".into(), bytes: vec![1, 2, 3] }];
    for _ in 0..2 {
        // The answer to the first try was lost, so the window sends the same once more.
        styr.threads.send(&t, &first, "one", picture()).await?;
    }
    assert!(styr.threads.send(&t, &first, "another", picture()).await.is_err());
    styr.send(&t, "two").await?;
    let taken = id();
    styr.threads.send(&t, &taken, "taken back", vec![]).await?;
    styr.threads.withdraw(&t, &taken).await?;
    styr.send(&t, "three").await?;
    let thread = styr.thread(&t).await?;
    assert_eq!((thread.state, thread.unsent, thread.limit.context("limit")?.held.len()), (State::Failed, 3, 3));
    assert_eq!(messages(&styr.items(&t).await?), [("build it", "read"), ("one", "failed"), ("two", "failed"), ("three", "failed")]);

    let later = styr.killed()?;
    styr.threads.shut_down().await;
    styr.open_up()?;
    assert_eq!(later.threads.carry_on(opens + HOUR).await, Some(t.clone()));
    later.until(&t, "all read", |t, i| t.state == State::Idle && messages(i).iter().all(|(_, s)| *s == "read")).await?;
    let items = later.items(&t).await?;
    assert_eq!(messages(&items).iter().map(|m| m.0).collect::<Vec<_>>(), ["build it", GO_ON, "one", "two", "three"]);
    assert!(!notes(&items).contains("You sent a message now"), "the choice is used up before anything is sent");
    let one = items.iter().find_map(|i| match &i.body {
        Body::User { uuid, images, .. } if *uuid == first => Some(images.clone()),
        _ => None,
    });
    let kept = later.threads.store.image(one.context("the same ID as it was sent with")?[0])?;
    assert_eq!(kept, Some(("image/png".into(), vec![1, 2, 3])));
    let said: String =
        items.iter().filter_map(|i| if let Body::Text { text, .. } = &i.body { Some(text.as_str()) } else { None }).collect();
    assert_eq!([said.matches("one").count(), said.matches("two").count(), said.matches("three").count()], [1, 1, 1], "{said}");
    later.threads.send(&t, &first, "one", picture()).await?;
    assert_eq!(messages(&later.items(&t).await?).len(), 5, "a late retry adds nothing");
    assert_eq!(later.thread(&t).await?.unsent, 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_sent_by_hand_ends_the_wait_and_archiving_does_too() -> Result<()> {
    let styr = Styr::new()?;
    let (t, opens) = styr.waiting().await?;
    let uuid = id();
    styr.threads.send(&t, &uuid, "now", vec![]).await?;
    styr.send(&t, "later").await?;
    styr.open_up()?;
    styr.threads.again(&t, &uuid).await?;
    let thread = styr.idle(&t).await?;
    assert_eq!((thread.limit, thread.unsent), (None, 1));
    assert!(notes(&styr.items(&t).await?).contains("no longer waits"));
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, None);

    let (t, opens) = styr.waiting().await?;
    styr.threads.patch(&t, &json!({ "archived": true })).await?;
    styr.threads.patch(&t, &json!({ "archived": false })).await?;
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, None);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kill_at_any_step_never_sends_twice_and_never_hides_it() -> Result<()> {
    let styr = Styr::new()?;
    let (t, opens) = styr.stopped().await?;
    let before = styr.killed()?;
    assert!(before.thread(&t).await?.limit.is_some_and(|l| l.at == Some(opens) && !l.wait));
    assert_eq!(before.threads.carry_on(opens + HOUR).await, None);
    styr.threads.wait_for_limit(&t, true, Some(opens)).await?;
    styr.send(&t, "wait for it").await?;

    // Off past the time: it goes on once when it is back.
    styr.limit(&info(opens + 5 * HOUR))?;
    let back = styr.killed()?;
    assert!(!back.threads.has_engine(&t).await);
    assert_eq!(back.threads.carry_on(opens + 30 * HOUR).await, Some(t.clone()));

    // Killed when it is saved that it goes on, before the agent has done anything. The agent may have read it, or not.
    styr.open_up()?;
    std::fs::write(styr.folder.path().join("limit"), json!({ "status": "allowed", "isUsingOverage": false }).to_string())?;
    let sql = "CREATE TABLE cut (n); CREATE TRIGGER cut BEFORE UPDATE ON items WHEN NEW.data ->> 'status' IN ('queued', 'read')
               BEGIN SELECT RAISE(ABORT, 'the disk stops here'); END;";
    styr.db()?.execute_batch(sql)?;
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, Some(t.clone()));
    let cut = styr.killed()?;
    let thread = cut.thread(&t).await?;
    let items = cut.items(&t).await?;
    assert_eq!((thread.state, thread.limit, thread.unsent), (State::Failed, None, 2));
    assert_eq!(messages(&items)[1..], [(GO_ON, "uncertain"), ("wait for it", "uncertain")]);
    assert!(notes(&items).contains("Styr restarted while the agent was working"));
    assert_eq!(cut.threads.carry_on(opens + 9 * HOUR).await, None, "the user decides from here");
    assert!(!cut.threads.has_engine(&t).await);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_cannot_be_saved_does_not_happen() -> Result<()> {
    let styr = Styr::new()?;
    let (t, opens) = styr.stopped().await?;
    let refuse = "CREATE TRIGGER full BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'full'); END;";
    styr.db()?.execute_batch(refuse)?;
    assert!(styr.threads.wait_for_limit(&t, true, Some(opens)).await.is_err());
    assert!(!styr.thread(&t).await?.limit.context("limit")?.wait, "never shown as chosen when a restart would forget it");
    styr.db()?.execute_batch("DROP TRIGGER full")?;
    styr.threads.wait_for_limit(&t, true, Some(opens)).await?;
    styr.db()?.execute_batch(refuse)?;
    assert!(styr.threads.wait_for_limit(&t, false, None).await.is_err());
    assert!(styr.thread(&t).await?.limit.context("limit")?.wait, "nor as taken back when a restart would go on");
    assert!(styr.send(&t, "held").await.is_err());
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, None);
    assert_eq!(messages(&styr.items(&t).await?), [("build it", "read")], "all or nothing");
    styr.db()?.execute_batch("DROP TRIGGER full")?;
    styr.open_up()?;
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, Some(t.clone()), "and it tries again");
    styr.idle(&t).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn many_threads_start_one_at_a_time() -> Result<()> {
    let styr = Styr::new()?;
    let mut all = std::collections::HashSet::new();
    for _ in 0..5 {
        all.insert(styr.waiting().await?.0);
    }
    styr.open_up()?;
    let later = now() + 9 * HOUR;
    for _ in 0..5 {
        let gone = styr.threads.carry_on(later).await.context("one more")?;
        assert!(all.remove(&gone));
    }
    assert_eq!(styr.threads.carry_on(later).await, None);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_that_is_turned_back_only_waits_longer() -> Result<()> {
    let styr = Styr::new()?;
    let (t, opens) = styr.waiting().await?;
    // The end of daylight saving changes no time here: what counts is the same moment everywhere.
    for clock in [opens - HOUR, 0, opens - 24 * HOUR] {
        assert_eq!(styr.threads.carry_on(clock).await, None);
    }
    // Put forward too early, the agent is asked, says no again and gives a time that is still ahead.
    assert_eq!(styr.threads.carry_on(opens + HOUR).await, Some(t.clone()));
    let thread = styr.until(&t, "stopped again", |t, _| t.state == State::Failed && t.limit.is_some()).await?;
    assert_eq!(thread.limit.map(|l| (l.at, l.wait, l.rounds)), Some((Some(opens), true, 1)));
    Ok(())
}

/// The real program: a limit, a yes over HTTP, a hard kill, a computer that was off past the time, and one start of its own.
#[test]
fn the_whole_program_goes_on_by_itself_after_a_hard_kill() -> Result<()> {
    // One thread, since Linux ends the server with the thread that started it.
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
        let dir = TempDir::new()?;
        let (home, project, receipts): (PathBuf, PathBuf, PathBuf) =
            (dir.path().join("home"), dir.path().join("project"), dir.path().join("receipts"));
        std::fs::create_dir_all(&project)?;
        let http = reqwest::Client::new();
        let start = async |home: &Path| -> Result<(tokio::process::Child, String, String)> {
            std::fs::remove_file(home.join("port")).ok();
            let mut cmd = common::styrd();
            cmd.env("STYR_HOME", home).env("STYR_PORT", "0").env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"));
            let child = cmd.env("FAKE_RECEIPTS", &receipts).spawn()?;
            for _ in 0..400 {
                tokio::time::sleep(Duration::from_millis(25)).await;
                if let Ok(port) = std::fs::read_to_string(home.join("port")) {
                    let base = format!("http://127.0.0.1:{port}/api");
                    let key = std::fs::read_to_string(home.join("token"))?;
                    if !port.is_empty() && http.get(format!("{base}/state")).bearer_auth(&key).send().await.is_ok() {
                        return Ok((child, base, key));
                    }
                }
            }
            anyhow::bail!("styrd did not start")
        };
        let post = async |base: &str, key: &str, path: &str, body: Value| -> Result<Value> {
            let r = http.post(format!("{base}{path}")).bearer_auth(key).json(&body).send().await?;
            let status = r.status();
            let said: Value = r.json().await?;
            ensure!(status == 200, "{path}: {said}");
            Ok(said)
        };
        let until = async |base: &str, key: &str, what: &str, ok: &dyn Fn(&Value) -> bool| -> Result<Value> {
            for _ in 0..800 {
                let state: Value = http.get(format!("{base}/state")).bearer_auth(key).send().await?.json().await?;
                if ok(&state["threads"][0]) {
                    return Ok(state["threads"][0].clone());
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            anyhow::bail!("never: {what}")
        };
        let opens = now() / 1000 + 3600;
        std::fs::write(project.join("limit"), json!({ "status": "rejected", "resetsAt": opens }).to_string())?;
        let (mut child, base, key) = start(&home).await?;
        post(&base, &key, "/trust", json!({ "cwd": project })).await?;
        let t = post(&base, &key, "/threads", json!({ "cwd": project, "text": "build it", "uuid": id() })).await?["id"].clone();
        let t = t.as_str().context("id")?;
        let stopped = until(&base, &key, "stopped", &|t| t["limit"].is_object()).await?;
        post(&base, &key, &format!("/threads/{t}/limit"), json!({ "wait": true, "at": stopped["limit"]["at"] })).await?;
        child.kill().await?;
        // The clock went past it while nothing ran.
        let sql = "UPDATE threads SET data = json_set(data, '$.limit.at', ?1)";
        assert_eq!(rusqlite::Connection::open(home.join("styr.db"))?.execute(sql, [now() - HOUR])?, 1);
        std::fs::remove_file(project.join("limit"))?;
        let (mut child, base, key) = start(&home).await?;
        until(&base, &key, "went on", &|t| t["state"] == "idle" && t["limit"].is_null()).await?;
        child.kill().await?;
        let (mut child, _, _) = start(&home).await?;
        // Past the next look at the clock.
        tokio::time::sleep(Duration::from_secs(6)).await;
        child.kill().await?;
        assert_eq!(std::fs::read_to_string(&receipts)?.matches(GO_ON).count(), 1);
        Ok(())
    })
}
