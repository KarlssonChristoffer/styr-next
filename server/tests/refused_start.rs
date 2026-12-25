//! A start that is refused says why, names the file and changes nothing. One damaged thread refuses nothing.
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use styrd::model::{Body, Item};
use styrd::{store::Store, threads::Threads};

mod common;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Every file in the folder that is the user's, byte for byte.
fn files(home: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    // `port` becomes `used` before anything else, so no window is sent there. Its content stays, and so do both as one here.
    // The locks are empty, the reason is meant to be there and SQLite makes its shared memory again each time.
    let ours = ["lock", "error.txt", "styr.db-shm"];
    std::fs::read_dir(home)?
        .map(|file| {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            Ok((if name == "port" { "used".into() } else { name }, std::fs::read(file.path())?))
        })
        .filter(|file: &Result<(String, _)>| !file.as_ref().is_ok_and(|(name, _)| ours.contains(&name.as_str())))
        .collect()
}

fn server(home: &Path) -> tokio::process::Command {
    let mut cmd = common::styrd();
    cmd.env("STYR_HOME", home).env("STYR_PORT", "0").env("STYR_CLAUDE", home.join("no-agent"));
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    cmd
}

/// Starts the server and gives the reason it leaves for the window, on the disk and in its output.
async fn refused(home: &Path) -> Result<(String, String)> {
    let ended = tokio::time::timeout(Duration::from_secs(20), server(home).output()).await.context("it started")??;
    ensure!(!ended.status.success());
    let note = std::fs::read_to_string(home.join("error.txt")).unwrap_or_default();
    Ok((note, String::from_utf8(ended.stdout)?.trim().into()))
}

/// Starts the server until it has written down its port.
async fn started(home: &Path) -> Result<(tokio::process::Child, u16)> {
    let port = home.join("port");
    std::fs::remove_file(&port).ok();
    let mut child = server(home).spawn()?;
    for _ in 0..1000 {
        if let Some(port) = std::fs::read_to_string(&port).ok().and_then(|p| p.parse().ok()) {
            return Ok((child, port));
        }
        ensure!(child.try_wait()?.is_none(), "refused: {}", std::fs::read_to_string(home.join("error.txt")).unwrap_or_default());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    anyhow::bail!("the server did not start")
}

async fn state(home: &Path, port: u16) -> Result<serde_json::Value> {
    let key = std::fs::read_to_string(home.join("token"))?;
    let client = reqwest::Client::new();
    Ok(client.get(format!("http://127.0.0.1:{port}/api/state")).bearer_auth(key).send().await?.error_for_status()?.json().await?)
}

/// A folder that has been used, with these threads, as a crash leaves it: the latest work is only in the log.
async fn used(home: &Path, names: &[&str]) -> Result<Vec<String>> {
    let db = home.join("styr.db");
    let project = home.to_string_lossy();
    // An open connection keeps the log from being put away.
    let threads = Threads::new(Store::open(&db)?)?;
    threads.trust(&project)?;
    let mut ids = vec![];
    for name in names {
        let id = threads.create(&project, None, None, false, name).await?.id;
        let body = Body::User { uuid: format!("said-{name}"), text: format!("Said in {name}"), images: vec![], status: "read".into() };
        threads.store.add_item(&id, &mut Item { id: 0, ts: 5, body })?;
        ids.push(id);
    }
    let crash = [db.clone(), home.join("styr.db-wal")].map(|file| std::fs::read(&file).map(|bytes| (file, bytes)));
    drop(threads);
    for file in crash {
        let (file, bytes) = file?;
        std::fs::write(file, bytes)?;
    }
    std::fs::write(home.join("token"), KEY)?;
    std::fs::write(home.join("port"), "7979")?;
    Ok(ids)
}

#[tokio::test]
async fn an_emptied_or_missing_database_is_refused_and_nothing_is_touched() -> Result<()> {
    for (harm, with_log) in [("empty", true), ("empty", false), ("missing", true), ("missing", false)] {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        used(home, &["one"]).await?;
        let db = home.join("styr.db");
        if harm == "empty" {
            std::fs::write(&db, "")?
        } else {
            std::fs::remove_file(&db)?
        }
        if !with_log {
            std::fs::remove_file(home.join("styr.db-wal"))?;
        }
        let before = files(home)?;
        assert_eq!(before.get("styr.db-wal").is_some_and(|log| log.len() > 10_000), with_log);
        for _ in 0..2 {
            let (note, said) = refused(home).await?;
            assert!(note.contains(harm) && note.contains(&db.display().to_string()), "{note}");
            assert_eq!(said, note);
            assert_eq!(files(home)?, before, "{harm}, with a log: {with_log}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_new_folder_and_a_first_start_that_was_cut_off_open() -> Result<()> {
    // What the locks, the window's place, a refused port and a first start killed halfway leave.
    for left in [&[][..], &["startup.lock", "lock", "error.txt", "window.json"], &["token", "styr.db", "styr.db-journal"], &["token.new"]] {
        let dir = tempfile::tempdir()?;
        let home = dir.path().join("made by the server");
        if !left.is_empty() {
            std::fs::create_dir(&home)?;
        }
        for name in left {
            std::fs::write(home.join(name), if *name == "token" { KEY } else { "" })?;
        }
        let (_server, port) = started(&home).await?;
        assert_eq!(state(&home, port).await?["new_key"], false, "{left:?}");
        assert!(!home.join("error.txt").exists());
    }
    Ok(())
}

#[tokio::test]
async fn a_damaged_database_is_named_and_left_with_its_log() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    used(home, &["one"]).await?;
    let db = home.join("styr.db");
    std::fs::write(&db, [7; 8192])?;
    // With its log SQLite could still read the pages in it, so cut that off in its header too.
    let log = home.join("styr.db-wal");
    let mut bytes = std::fs::read(&log)?;
    bytes[..32].fill(7);
    std::fs::write(&log, bytes)?;
    let before = files(home)?;
    let (note, _) = refused(home).await?;
    assert!(note.contains(&db.display().to_string()) && note.contains("not a database"), "{note}");
    assert_eq!(files(home)?, before);
    Ok(())
}

/// The last thing a start does to the threads fails. Nothing of what it did before may be left.
#[tokio::test]
async fn a_start_refused_halfway_keeps_nothing_of_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let ids = used(home, &["one", "two"]).await?;
    let db = Connection::open(home.join("styr.db"))?;
    db.execute_batch("UPDATE threads SET data = json_set(data, '$.state', 'working')")?;
    db.execute_batch(&format!(
        "CREATE TRIGGER full BEFORE UPDATE ON threads WHEN (SELECT count(*) FROM items WHERE data ->> 'kind' = 'note') = {}
        BEGIN SELECT RAISE(ABORT, 'no room'); END;",
        ids.len()
    ))?;
    let all = || -> Result<Vec<String>> {
        let rows = "SELECT data FROM threads UNION ALL SELECT data FROM items ORDER BY 1";
        Ok(db.prepare(rows)?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
    };
    let before = all()?;
    let (note, _) = refused(home).await?;
    assert!(note.contains("no room") && note.contains("styr.db"), "{note}");
    assert_eq!(all()?, before);
    db.execute_batch("DROP TRIGGER full")?;
    let (_server, port) = started(home).await?;
    assert_eq!(state(home, port).await?["threads"].as_array().context("threads")?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_damaged_thread_is_named_and_kept_while_the_rest_open() -> Result<()> {
    let whole = r#"{"id":"ID","title":"My \"own\" name","cwd":"/work/project","state":"idle"}"#;
    for (harm, title, cwd) in [
        (r#"{"id":"ID","title":"My own name","cwd":"/work/pro"#, "My own name", ""),
        (whole, "My \"own\" name", "/work/project"),
        ("", "Said in broken", ""),
        ("null", "Said in broken", ""),
    ] {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let ids = used(home, &["broken", "fine"]).await?;
        let (broken, fine) = (&ids[0], &ids[1]);
        let path = home.join("styr.db");
        let db = Connection::open(&path)?;
        let harm = harm.replace("ID", broken);
        db.execute("UPDATE threads SET data = ?1 WHERE id = ?2", [&harm, broken])?;
        // Waiting when the server ended. In a readable thread this row would be settled.
        let waits = r#"{"id":0,"ts":6,"kind":"user","uuid":"waits","text":"later","images":[],"status":"queued"}"#;
        db.execute("INSERT INTO items (thread, data) VALUES (?1, ?2)", [broken, waits])?;
        let rows = || -> Result<Vec<String>> {
            let rows = "SELECT data FROM threads WHERE id = ?1 UNION ALL SELECT data FROM items WHERE thread = ?1";
            Ok(db.prepare(rows)?.query_map([broken], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
        };
        let before = rows()?;
        for _ in 0..2 {
            let threads = Threads::new(Store::open(&path)?)?;
            let list = threads.list().await;
            assert_eq!(list.len(), 2);
            let shown = list.iter().find(|t| t.id == *broken).context("the damaged thread is not shown")?;
            assert_eq!((shown.title.as_str(), shown.cwd.as_str()), (title, cwd));
            assert!(shown.error.as_ref().is_some_and(|why| why.contains("cannot read")));
            for tried in [
                threads.read(broken).await.map(drop),
                threads.patch(broken, &serde_json::json!({"archived": true})).await.map(drop),
                threads.send(broken, "0191d9f0-0000-7000-8000-000000000001", "more", vec![]).await.map(drop),
            ] {
                assert!(tried.expect_err("it is only shown").to_string().contains("cannot read"));
            }
            assert_eq!(threads.read(fine).await?.1.len(), 1);
            threads.patch(fine, &serde_json::json!({"title": "still usable"})).await?;
            drop(threads);
            assert_eq!(rows()?, before);
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_emptied_key_is_replaced_and_told_until_the_folder_goes() -> Result<()> {
    for harm in [Some(vec![]), Some(vec![0; 64]), Some(KEY[..20].into()), None] {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        used(home, &["one"]).await?;
        let (server, port) = started(home).await?;
        assert_eq!(state(home, port).await?["new_key"], false);
        drop(server);
        match &harm {
            Some(bytes) => std::fs::write(home.join("token"), bytes)?,
            None => std::fs::remove_file(home.join("token"))?,
        }
        let mut keys = vec![];
        for _ in 0..2 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let (_server, port) = started(home).await?;
            assert_eq!(state(home, port).await?["new_key"], true);
            keys.push(std::fs::read_to_string(home.join("token"))?);
        }
        assert_eq!(keys[0], keys[1]);
        assert!(keys[0].len() == 64 && keys[0] != KEY);
        assert!(!home.join("token.new").exists());
    }
    Ok(())
}

/// The work that was cut off is only put right by a start that goes through, and the key only counts as replaced by one.
#[tokio::test]
async fn a_new_key_that_cannot_be_saved_stops_the_start_before_the_threads_change() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    used(home, &["one"]).await?;
    Connection::open(home.join("styr.db"))?.execute_batch("UPDATE threads SET data = json_set(data, '$.state', 'working')")?;
    std::fs::remove_file(home.join("token"))?;
    for blocked in ["token.new", "key-replaced"] {
        std::fs::create_dir(home.join(blocked))?;
        let (note, _) = refused(home).await?;
        assert!(note.contains("could not"), "{note}");
        std::fs::remove_dir(home.join(blocked))?;
        for made in ["token", "token.new", "key-replaced"] {
            assert!(!home.join(made).exists(), "{made} is left after {blocked}");
        }
        let state: String = Connection::open(home.join("styr.db"))?.query_row("SELECT data ->> 'state' FROM threads", [], |r| r.get(0))?;
        assert_eq!(state, "working", "{blocked}");
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_key_is_private_also_when_an_open_one_was_left() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let left = dir.path().join("token.new");
    std::fs::write(&left, "")?;
    std::fs::set_permissions(&left, std::fs::Permissions::from_mode(0o644))?;
    let (_server, _) = started(dir.path()).await?;
    assert_eq!(std::fs::metadata(dir.path().join("token"))?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

/// A key that is there but cannot be read now is the user's own, and is not written over.
#[tokio::test]
async fn a_key_that_cannot_be_read_stops_the_start() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    used(home, &["one"]).await?;
    std::fs::remove_file(home.join("token"))?;
    std::fs::create_dir(home.join("token"))?;
    let (note, _) = refused(home).await?;
    assert!(note.contains("key") && note.contains("token"), "{note}");
    assert!(home.join("token").is_dir());
    Ok(())
}

/// error.txt cannot be written, so the reason is in the output alone, and no empty one is left.
#[tokio::test]
async fn the_reason_is_told_without_error_txt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    used(home, &["one"]).await?;
    std::fs::write(home.join("styr.db"), "")?;
    std::fs::create_dir(home.join("error.txt"))?;
    let (_, said) = refused(home).await?;
    assert!(said.contains("styr.db") && said.contains("empty"), "{said}");
    // Still a sign of use, so the next start is refused too.
    let (_, again) = refused(home).await?;
    assert_eq!(again, said);
    Ok(())
}

/// An uncertain message is kept in a form that earlier versions offer to send again.
#[tokio::test]
async fn an_uncertain_message_is_a_failed_one_to_earlier_versions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("styr.db");
    let store = Store::open(&path)?;
    let row = |status: &str| Item {
        id: 0,
        ts: 1,
        body: Body::User { uuid: status.into(), text: "{\"uncertain\":true}".into(), images: vec![], status: status.into() },
    };
    for status in ["uncertain", "failed", "read"] {
        store.add_item("a", &mut row(status))?;
    }
    let raw = Connection::open(&path)?;
    let kept: Vec<String> =
        raw.prepare("SELECT data ->> 'status' FROM items ORDER BY id")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    assert_eq!(kept, ["failed", "failed", "read"]);
    // The later 0.3.0 kept the word itself.
    raw.execute_batch("INSERT INTO items (thread, data) SELECT thread, json_set(json_remove(data, '$.uncertain'), '$.status', 'uncertain') FROM items WHERE id = 1")?;
    let shown = store.items("a")?;
    let shown: Vec<_> = shown.iter().map(|i| if let Body::User { status, .. } = &i.body { status.as_str() } else { "" }).collect();
    assert_eq!(shown, ["uncertain", "failed", "read", "uncertain"]);
    assert_eq!(store.unsent("a")?, 3);
    Ok(())
}

/// A server that stops puts its port away, and so does the next one before it looks at the database. What tells that Styr has
/// been used here has to outlast both.
#[tokio::test]
async fn a_database_that_goes_missing_after_an_orderly_stop_is_refused_every_time() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let (mut first, port) = started(home).await?;
    assert!(!home.join("used").exists(), "nothing has been used yet");
    let key = std::fs::read_to_string(home.join("token"))?;
    let quit = reqwest::Client::new().post(format!("http://127.0.0.1:{port}/api/quit")).bearer_auth(key).json(&serde_json::json!({}));
    quit.send().await?.error_for_status()?;
    ensure!(tokio::time::timeout(Duration::from_secs(20), first.wait()).await??.success());
    assert!(!home.join("port").exists(), "a window could be sent to a port that is free");
    std::fs::remove_file(home.join("styr.db"))?;
    let before = files(home)?;
    for _ in 0..2 {
        let (note, _) = refused(home).await?;
        assert!(note.contains("missing"), "{note}");
        assert_eq!(files(home)?, before);
    }
    Ok(())
}
