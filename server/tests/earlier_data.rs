//! Opens what 0.2.0 and the first 0.3.0 wrote: their own tables and rows as they stood on disk when the program was killed.
//! `tests/upgrade-data.test.mjs` does the same with the real programs, and is too slow for every run.
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;
use styrd::{store::Store, threads::Threads};

const TABLES: &str = "
    PRAGMA journal_mode = WAL;
    CREATE TABLE threads (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, thread TEXT NOT NULL, data TEXT NOT NULL);
    CREATE INDEX items_by_thread ON items (thread, id);
    CREATE TABLE sent (uuid TEXT PRIMARY KEY, thread TEXT NOT NULL);
    CREATE TABLE images (id INTEGER PRIMARY KEY AUTOINCREMENT, media TEXT NOT NULL, bytes BLOB NOT NULL);
    PRAGMA user_version = 1;";
const TEXT: &str = "Byt \"namn\" på knappen – Åäö 🐾\n\n\tindragen rad\n<b>inte html</b> \\ ' %";

/// Everything at rest, and with it the ID each row has. The versions gave a new row 0 in its own text.
fn settled() -> Vec<Value> {
    let answer = json!({"choice": "allow", "message": null, "answers": {"Vilken färg?": "Något blått, tack"}});
    vec![
        json!({"id": 0, "ts": 11, "kind": "user", "uuid": "read", "text": TEXT, "images": [1, 2], "status": "read"}),
        json!({"id": 2, "ts": 12, "kind": "text", "text": "Jag tittar på koden först.\n\n", "done": true}),
        json!({"id": 0, "ts": 13, "kind": "ask", "request": "r1", "tool_id": null, "what": "question", "tool": "AskUserQuestion",
            "input": {"questions": []}, "rules": [], "reason": null, "status": "answered", "answer": answer}),
        json!({"id": 4, "ts": 14, "kind": "tool", "tool_id": "t1", "name": "Bash", "input": {"command": "npm run build"},
            "output": "klart", "status": "ok", "ended": 15, "inside": null, "steps": 0, "images": []}),
        json!({"id": 0, "ts": 15, "kind": "user", "uuid": "failed", "text": "Oläst meddelande", "images": [2], "status": "failed"}),
        json!({"id": 0, "ts": 16, "kind": "turn", "ms": 17, "result": "failed", "error": "Claude Code stängdes oväntat"}),
    ]
}

/// What was going on when the program was killed.
fn cut_off() -> Vec<Value> {
    vec![
        json!({"id": 0, "ts": 21, "kind": "tool", "tool_id": "t2", "name": "Bash", "input": {"command": "git push"}, "output": "",
            "status": "running", "ended": null, "inside": null, "steps": 0, "images": []}),
        json!({"id": 0, "ts": 22, "kind": "ask", "request": "r2", "tool_id": "t2", "what": "permission", "tool": "Bash",
            "input": {"command": "git push"}, "rules": [], "reason": "why", "status": "open", "answer": null}),
        json!({"id": 9, "ts": 23, "kind": "user", "uuid": "waiting", "text": "Väntar", "images": [1], "status": "queued"}),
    ]
}

fn thread(id: &str, more: Value) -> Value {
    let mut thread = json!({"id": id, "title": "Mitt eget namn 🐾", "cwd": "scratch", "model": null, "mode": null, "model_now": "claude-fake",
        "mode_now": "auto", "session": "fake-1", "state": "idle", "activity": null, "created": 1, "updated": 2, "archived": false,
        "unread": true, "wants": null, "question": null, "asked": false, "unsent": 1, "branch": null, "pr": null});
    thread.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    thread
}

/// `added` is what every thread of that version also had.
fn write(path: &Path, added: &Value, trusted: bool) -> Result<()> {
    let db = Connection::open(path)?;
    db.execute_batch(TABLES)?;
    if trusted {
        db.execute_batch("CREATE TABLE trusted (folder TEXT PRIMARY KEY); INSERT INTO trusted VALUES ('/work/project');")?;
    }
    for (media, bytes) in [("image/gif", b"first".as_slice()), ("image/png", b"second")] {
        db.execute("INSERT INTO images (media, bytes) VALUES (?1, ?2)", params![media, bytes])?;
    }
    let busy = json!({"state": "needs_you", "wants": {"what": "permission", "tool": "Bash", "text": "git push"}});
    for (id, more, items) in [("busy", busy, [settled(), cut_off()].concat()), ("archived", json!({"archived": true}), settled())] {
        let mut row = thread(id, more);
        row.as_object_mut().unwrap().extend(added.as_object().unwrap().clone());
        db.execute("INSERT INTO threads VALUES (?1, ?2)", params![id, row.to_string()])?;
        for item in items {
            db.execute("INSERT INTO items (thread, data) VALUES (?1, ?2)", params![id, item.to_string()])?;
            if let Some(uuid) = item["uuid"].as_str() {
                db.execute("INSERT INTO sent VALUES (?1, ?2)", params![format!("{id}-{uuid}"), id])?;
            }
        }
    }
    Ok(())
}

/// Every key the old row had, with its old value. New keys may be added. The ID is the row's own.
fn kept(old: &[Value], now: &[Value], first: i64) {
    for (i, (old, now)) in old.iter().zip(now).enumerate() {
        for (key, value) in old.as_object().unwrap() {
            let value = if key == "id" { &json!(first + i as i64) } else { value };
            assert_eq!(&now[key], value, "{key} of {old}");
        }
    }
}

#[tokio::test]
async fn everything_an_earlier_version_wrote_opens_and_only_cut_off_work_changes() -> Result<()> {
    let first_0_3 = json!({"copy": false, "error": null});
    for (version, added, trusted) in [("0.2.0", json!({}), false), ("first 0.3.0", first_0_3, true)] {
        let root = tempfile::tempdir()?;
        let path = root.path().join("styr.db");
        write(&path, &added, trusted)?;
        // The second start finds nothing left to settle.
        for _ in 0..2 {
            let store = Store::open(&path)?;
            assert_eq!(store.image(1)?, Some(("image/gif".into(), b"first".to_vec())));
            assert_eq!(store.image(2)?, Some(("image/png".into(), b"second".to_vec())));
            let hub = Threads::new(store)?;
            let list = hub.list().await;
            assert_eq!(list.len(), 2, "{version}");
            let find = |id: &str| list.iter().find(|t| t.id == id).map(|t| json!(t)).context("a thread is gone");
            for (id, archived, unsent) in [("busy", false, 2), ("archived", true, 1)] {
                let now = find(id)?;
                for (key, value) in [("title", json!("Mitt eget namn 🐾")), ("session", json!("fake-1")), ("cwd", json!("scratch"))] {
                    assert_eq!(now[key], value, "{version}");
                }
                assert_eq!((&now["archived"], &now["unsent"]), (&json!(archived), &json!(unsent)), "{version} {id}");
            }

            let now = json!(hub.read("archived").await?.1);
            let now = now.as_array().context("items")?;
            assert_eq!(now.len(), 6);
            kept(&settled(), now, 10);

            let now = json!(hub.read("busy").await?.1);
            let now = now.as_array().context("items")?;
            kept(&settled(), now, 1);
            assert_eq!(now[6]["status"], "stopped");
            assert_eq!(now[7]["status"], "gone");
            // Nobody knows if the agent read it, so the user is asked. The words and the picture are still there.
            assert_eq!((&now[8]["status"], &now[8]["text"], &now[8]["images"]), (&json!("uncertain"), &json!("Väntar"), &json!([1])));
            assert_eq!(now.len(), 10, "one note about the restart: {now:?}");
            assert_eq!(now[9]["kind"], "note");
        }
        let db = Connection::open(&path)?;
        assert_eq!(db.query_row("SELECT count(*) FROM sent", [], |r| r.get::<_, i64>(0))?, 5);
        let folders: i64 = db.query_row("SELECT count(*) FROM trusted WHERE folder = '/work/project'", [], |r| r.get(0))?;
        assert_eq!(folders, i64::from(trusted));
    }
    Ok(())
}

/// The later 0.3.0 left the project itself as the folder of a thread whose copy never came. 0.2.0 would work there.
#[tokio::test]
async fn an_unfinished_copy_from_an_earlier_version_is_guarded_from_the_first_start() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("styr.db");
    write(&path, &json!({"copy": true, "copying": {"started": 1}, "error": null}), true)?;
    let hub = Threads::new(Store::open(&path)?)?;
    let db = Connection::open(&path)?;
    for thread in hub.list().await {
        assert_eq!((thread.cwd.as_str(), thread.copy), ("scratch", true), "the window is told of the project");
        let saved: String = db.query_row("SELECT data ->> 'cwd' FROM threads WHERE id = ?1", [&thread.id], |r| r.get(0))?;
        assert_eq!(saved, format!("scratch/.claude/worktrees/styr-{}.unfinished", thread.id));
    }
    Ok(())
}
