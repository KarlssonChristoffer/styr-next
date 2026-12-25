//! Threads and what was said in them, in one SQLite file.
use crate::model::{Body, Image, Item, State, Thread, unmarked};
use anyhow::{Context, Result};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, MutexGuard};

/// A message to send again: its old number, the item and its pictures.
pub(crate) type Resent = (Option<i64>, Item, Vec<Image>);

pub struct Store {
    /// Only for `search`, which reads the whole history. Beside a write-ahead log a reader and a writer never wait for each
    /// other. It is declared first to be closed first: only a connection that can write puts the log away as it closes.
    search: Option<Mutex<Connection>>,
    db: Mutex<Connection>,
    /// The highest row number given out. A row SQLite refused has one too, so nothing else gets it.
    highest: AtomicI64,
}

fn held(db: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    db.lock().unwrap_or_else(|e| e.into_inner())
}

/// The highest number SQLite has given a row, also one that is gone.
const HIGHEST: &str = "SELECT coalesce(max(seq), 0) FROM sqlite_sequence WHERE name = 'items'";

/// Said about a thread whose row cannot be read. Its row and its messages stay as they are.
const UNREADABLE_ROW: &str = "Styr cannot read what it saved about this thread, so the thread cannot be opened. Nothing in it was changed. \
                              Restore it from a backup to continue.";

/// SQLite takes a missing or empty file for a new database, and then throws away the log beside it, which can hold the latest
/// work. The server writes `port` only once its database is there, and the file is called `used` when the server has stopped or
/// the next one starts. SQLite writes the log. So any of them shows that there was more.
fn refuse_emptied(path: &Path) -> Result<()> {
    let size = |path: &Path| match std::fs::metadata(path) {
        Ok(file) => Ok(Some(file.len())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Styr could not look at {}.", path.display())),
    };
    let found = size(path)?;
    if found.is_some_and(|bytes| bytes > 0) {
        return Ok(());
    }
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    let used = size(Path::new(&log))?.is_some_and(|bytes| bytes > 0)
        || size(&path.with_file_name("used"))?.is_some()
        || size(&path.with_file_name("port"))?.is_some();
    anyhow::ensure!(
        !used,
        "{} is {}, but the files beside it show that Styr has been used here. Nothing was changed. Copy the whole folder first. Then \
         put the database back from a backup, or move every file out of the folder to start over without your threads.",
        path.display(),
        if found.is_some() { "empty" } else { "missing" }
    );
    Ok(())
}

/// The row as it is kept. Earlier versions only offer to send a `failed` message again and take a status they do not know for
/// delivered, so an uncertain one is kept as failed with a mark of its own.
fn to_row(item: &Item) -> serde_json::Result<String> {
    if !matches!(&item.body, Body::User { status, .. } if status == "uncertain") {
        return serde_json::to_string(item);
    }
    let mut row = serde_json::to_value(item)?;
    row["status"] = "failed".into();
    row["uncertain"] = true.into();
    serde_json::to_string(&row)
}

fn from_row(data: &str) -> serde_json::Result<Item> {
    #[derive(serde::Deserialize)]
    struct Mark {
        #[serde(default)]
        uncertain: bool,
    }
    let mut item: Item = serde_json::from_str(data)?;
    if let Body::User { status, .. } = &mut item.body
        && status == "failed"
        && serde_json::from_str::<Mark>(data)?.uncertain
    {
        *status = "uncertain".into();
    }
    Ok(item)
}

/// A text value in a row that may be cut off or have another shape. A quote inside a text has a backslash before it, so the
/// name is never found in the user's own words.
fn salvaged(data: &str, name: &str) -> Option<String> {
    let name = format!("\"{name}\":");
    let value = &data[data.find(&name)? + name.len()..];
    serde_json::Deserializer::from_str(value).into_iter::<String>().next()?.ok()
}

/// What a thread's folder ends with on disk until its separate copy is there. No such folder is ever made, so an earlier version
/// cannot start an agent in that thread. Version 0.2.0 knows nothing of separate copies and would start it in the project itself.
fn unfinished(thread: &str) -> String {
    format!("/.claude/worktrees/{}.unfinished", crate::copy::name(thread))
}

/// The project behind such a folder. This holds also when an earlier version has saved the thread since. That drops everything
/// else about the copy, so the folder itself has to tell.
fn project_of(thread: &str, folder: &str) -> Option<String> {
    folder.strip_suffix(&unfinished(thread)).map(String::from)
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        // A database in memory has no files, and Windows does not even take its name for one.
        if path != Path::new(":memory:") {
            refuse_emptied(path)?;
            // Only now, since it makes the file. The one SQLite makes could be read by everyone.
            crate::private::file(path).with_context(|| format!("Styr could not open its database {}.", path.display()))?;
        }
        Self::connect(path).with_context(|| format!("Styr could not open its database {}.", path.display()))
    }

    fn connect(path: &Path) -> Result<Self> {
        let mut log = path.as_os_str().to_owned();
        log.push("-wal");
        let left = std::fs::metadata(&log).is_ok_and(|file| file.len() > 0);
        let mut db = Connection::open(path)?;
        // Closing puts a log from a crash into the database. Not when the start is refused: see `settle`.
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, left)?;
        let mode: String = db.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        // What is removed is also overwritten in the file. Otherwise it stays there until something else needs the room.
        db.pragma_update_and_check(None, "secure_delete", "ON", |_| Ok(()))?;
        // All of it or nothing, so a start that is refused leaves the tables as they were.
        let all = db.transaction()?;
        all.execute_batch(
            "CREATE TABLE IF NOT EXISTS threads (id TEXT PRIMARY KEY, data TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY AUTOINCREMENT, thread TEXT NOT NULL, data TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS items_by_thread ON items (thread, id);
             CREATE INDEX IF NOT EXISTS pending_messages ON items (thread)
                 WHERE json_valid(data) AND data ->> 'kind' = 'user' AND data ->> 'status' IN ('sending', 'queued');
             DROP INDEX IF EXISTS failed_messages;
             CREATE INDEX IF NOT EXISTS messages_to_review ON items (thread)
                 WHERE json_valid(data) AND data ->> 'kind' = 'user' AND data ->> 'status' IN ('failed', 'uncertain');
             CREATE INDEX IF NOT EXISTS open_questions ON items (thread)
                 WHERE json_valid(data) AND data ->> 'kind' = 'ask' AND data ->> 'status' = 'open';
             CREATE TABLE IF NOT EXISTS sent (uuid TEXT PRIMARY KEY, thread TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS first_messages (thread TEXT PRIMARY KEY, uuid TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS replacements (uuid TEXT PRIMARY KEY, thread TEXT NOT NULL, latest TEXT NOT NULL) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS replaced_by ON replacements (latest);
             CREATE TABLE IF NOT EXISTS withdrawn (uuid TEXT PRIMARY KEY, thread TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS images (id INTEGER PRIMARY KEY AUTOINCREMENT, media TEXT NOT NULL, bytes BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS trusted (folder TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS tidied (what TEXT PRIMARY KEY, upto INTEGER NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS paid_usage (which TEXT PRIMARY KEY, until INTEGER NOT NULL, told INTEGER NOT NULL) WITHOUT ROWID;
             PRAGMA user_version = 1;",
        )?;
        // Older servers replace the whole JSON on a rename or a read receipt. They leave other columns alone.
        let marker = "SELECT EXISTS(SELECT 1 FROM pragma_table_info('threads') WHERE name = 'answer_unconfirmed')";
        if !all.query_row(marker, [], |row| row.get::<_, bool>(0))? {
            all.execute("ALTER TABLE threads ADD COLUMN answer_unconfirmed INTEGER NOT NULL DEFAULT 0", [])?;
        }
        all.commit()?;
        // Some file systems cannot have such a log. SQLite then keeps its old journal, where a reader makes writes fail, so
        // the search has to share the connection and its lock.
        let search = if mode == "wal" {
            let only_read = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI;
            Some(Mutex::new(Connection::open_with_flags(path, only_read)?))
        } else {
            None
        };
        let highest = db.query_row(HIGHEST, [], |row| row.get(0))?;
        Ok(Self { search, db: Mutex::new(db), highest: AtomicI64::new(highest) })
    }

    pub(crate) fn db(&self) -> MutexGuard<'_, Connection> {
        held(&self.db)
    }

    /// Everything until `settle` is kept together or not at all.
    pub(crate) fn begin(&self) -> Result<()> {
        Ok(self.db().execute_batch("BEGIN")?)
    }

    /// The start went well. What it changed is kept, and closing may tidy up the log again.
    pub(crate) fn settle(&self) -> Result<()> {
        let db = self.db();
        db.execute_batch("COMMIT")?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
        Ok(())
    }

    pub fn threads(&self) -> Result<Vec<Thread>> {
        Ok(self.all_threads()?.0)
    }

    /// The threads, and those whose row cannot be read. The latter hold what is left of their name and folder, only to be shown:
    /// never save one, since that would write over the row.
    pub fn all_threads(&self) -> Result<(Vec<Thread>, Vec<Thread>)> {
        let db = self.db();
        let mut q = db.prepare("SELECT id, data, answer_unconfirmed FROM threads")?;
        let mut rows = q.query([])?;
        let (mut threads, mut damaged) = (vec![], vec![]);
        while let Some(row) = rows.next()? {
            let text = |at| -> rusqlite::Result<String> {
                let value = row.get_ref(at)?;
                Ok(value.as_bytes_or_null().ok().flatten().map_or_else(String::new, |bytes| String::from_utf8_lossy(bytes).into_owned()))
            };
            let (id, data) = (text(0)?, text(1)?);
            let mut read = serde_json::from_str::<Thread>(&data).ok().filter(|thread| thread.id == id);
            if let Some(thread) = &mut read
                && let Some(project) = project_of(&id, &thread.cwd)
            {
                thread.cwd = project;
                thread.copy = true;
            }
            match (read, row.get::<_, bool>(2)) {
                (Some(mut thread), Ok(marked)) => {
                    thread.answer_unconfirmed |= marked; // Also accept earlier JSON-only markers.
                    threads.push(thread);
                }
                _ => damaged.push(Self::remains(&db, id, &data)?),
            }
        }
        Ok((threads, damaged))
    }

    fn remains(db: &Connection, id: String, data: &str) -> Result<Thread> {
        let readable = "FROM items WHERE thread = ?1 AND json_valid(data)";
        let times = format!("SELECT coalesce(min(data ->> 'ts'), 0), coalesce(max(data ->> 'ts'), 0) {readable}");
        let (created, updated) = db.query_row(&times, [&id], |row| Ok((row.get(0)?, row.get(1)?))).unwrap_or_default();
        let first = format!("SELECT data ->> 'text' {readable} AND data ->> 'kind' = 'user' ORDER BY id LIMIT 1");
        let title = salvaged(data, "title")
            .or_else(|| db.query_row(&first, [&id], |row| row.get::<_, String>(0)).ok())
            .and_then(|text| Some(text.lines().find(|line| !line.trim().is_empty())?.trim().chars().take(70).collect()));
        Ok(Thread {
            title: title.unwrap_or_else(|| format!("Damaged thread {id}")),
            cwd: salvaged(data, "cwd").map(|cwd| project_of(&id, &cwd).unwrap_or(cwd)).unwrap_or_default(),
            id,
            copy: false,
            copying: None,
            project: None,
            model: None,
            mode: None,
            model_now: None,
            mode_now: None,
            session: None,
            state: State::Failed,
            activity: None,
            created,
            updated,
            archived: false,
            unread: false,
            wants: None,
            error: Some(UNREADABLE_ROW.into()),
            question: None,
            asked: false,
            unsent: 0,
            answer_unconfirmed: false,
            limit: None,
            branch: None,
            pr: None,
        })
    }

    /// A background question can reach disk before the thread changes from idle to waiting.
    pub(crate) fn threads_with_open_questions(&self) -> Result<HashSet<String>> {
        let db = self.db();
        let mut query = db.prepare(
            "SELECT DISTINCT thread FROM items INDEXED BY open_questions
             WHERE json_valid(data) AND data ->> 'kind' = 'ask' AND data ->> 'status' = 'open'",
        )?;
        let rows = query.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The row as it is kept.
    fn thread_data(thread: &Thread) -> serde_json::Result<String> {
        if !thread.answer_unconfirmed && !thread.copy {
            return serde_json::to_string(thread);
        }
        let mut row = thread.clone();
        // Keep only one durable marker. Otherwise a JSON-only server could consume it and leave a second warning pending.
        row.answer_unconfirmed = false;
        if row.copy {
            row.cwd.push_str(&unfinished(&row.id));
        }
        serde_json::to_string(&row)
    }

    pub fn save_thread(&self, t: &Thread) -> Result<()> {
        let changed = self.db().execute(
            "INSERT INTO threads (id, data, answer_unconfirmed) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET data = ?2, answer_unconfirmed = ?3",
            params![t.id, Self::thread_data(t)?, t.answer_unconfirmed],
        )?;
        anyhow::ensure!(changed == 1, "Styr could not save the thread.");
        Ok(())
    }

    /// Fallback for an answer between turns or during shutdown. Older builds stored the same flag in JSON and recovery still reads it.
    pub(crate) fn preserve_answer_warning(&self, id: &str) -> Result<()> {
        let db = self.db();
        if db.query_row("SELECT answer_unconfirmed FROM threads WHERE id = ?1", [id], |row| row.get::<_, bool>(0))? {
            return Ok(());
        }
        let changed = db.execute(
            "UPDATE threads SET data = json_set(data, '$.answer_unconfirmed', json('true')) WHERE id = ?1 AND answer_unconfirmed = 0",
            [id],
        )?;
        anyhow::ensure!(changed == 1, "Styr could not save the answer warning.");
        Ok(())
    }

    pub fn items(&self, thread: &str) -> Result<Vec<Item>> {
        let db = self.db();
        let mut q = db.prepare_cached("SELECT id, data FROM items WHERE thread = ?1 ORDER BY id")?;
        let rows = q.query_map([thread], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.map(|r| {
            let (id, data) = r?;
            let mut item = from_row(&data)?;
            item.id = id;
            Ok(item)
        })
        .collect()
    }

    /// Adds an item and gives it its number.
    pub fn add_item(&self, thread: &str, item: &mut Item) -> Result<()> {
        self.insert_item(&self.db(), thread, item)
    }

    fn insert_item(&self, db: &Connection, thread: &str, item: &mut Item) -> Result<()> {
        let sql = "INSERT INTO items (id, thread, data)
                   VALUES (1 + max(?3, (SELECT coalesce(max(seq), 0) FROM sqlite_sequence WHERE name = 'items')), ?1, ?2)";
        let known = self.highest.load(Ordering::SeqCst);
        let added = db.prepare_cached(sql)?.execute(params![thread, to_row(item)?, known])?;
        anyhow::ensure!(added == 1, "Styr could not save the item.");
        item.id = db.last_insert_rowid();
        self.highest.fetch_max(item.id, Ordering::SeqCst);
        Ok(())
    }

    /// A number for a row that could not be saved. It is higher than every row before it and never given to another, so the row
    /// can be saved later in its right place.
    pub(crate) fn number(&self) -> i64 {
        let db = self.db();
        // On a disk that cannot even be read, what this server has given out is enough.
        self.highest.fetch_max(db.query_row(HIGHEST, [], |row| row.get(0)).unwrap_or(0), Ordering::SeqCst);
        1 + self.highest.fetch_add(1, Ordering::SeqCst)
    }

    /// Saves a row that already has its number. Doing it again changes nothing, also when SQLite said no but had saved it.
    pub(crate) fn save_numbered(&self, thread: &str, item: &Item) -> Result<()> {
        Self::insert_numbered(&self.db(), thread, item)
    }

    fn insert_numbered(db: &Connection, thread: &str, item: &Item) -> Result<()> {
        let sql = "INSERT INTO items (id, thread, data) VALUES (?1, ?2, ?3)
                   ON CONFLICT (id) DO UPDATE SET data = excluded.data WHERE thread = excluded.thread";
        let changed = db.prepare_cached(sql)?.execute(params![item.id, thread, to_row(item)?])?;
        anyhow::ensure!(changed == 1, "Styr could not save the item.");
        Ok(())
    }

    /// Saves the warning about an unread answer and with `last` clears the marker that stands for it, both or neither. Otherwise a
    /// restart in between would warn again.
    pub(crate) fn save_warning(&self, thread: &str, item: &Item, last: bool) -> Result<()> {
        let mut db = self.db();
        let both = db.transaction()?;
        if let Err(e) = Self::insert_numbered(&both, thread, item) {
            // Nothing of it is there. Ended like any single write, so a trigger that counts refusals keeps its count.
            both.commit().ok();
            return Err(e);
        }
        if last {
            let clear = "UPDATE threads SET data = json_remove(data, '$.answer_unconfirmed'), answer_unconfirmed = 0 WHERE id = ?1";
            anyhow::ensure!(both.execute(clear, [thread])? == 1, "Styr could not save the answer warning.");
        }
        both.commit()?;
        Ok(())
    }

    /// Whether SQLite said no to this row alone, so that another may still be saved. A full or broken disk refuses them all.
    pub(crate) fn refused_only_this(error: &anyhow::Error) -> bool {
        use rusqlite::ErrorCode::{ConstraintViolation, TooBig};
        let code = error.downcast_ref::<rusqlite::Error>().map(rusqlite::Error::sqlite_error_code);
        code.is_none_or(|code| matches!(code, Some(ConstraintViolation | TooBig)))
    }

    pub fn save_item(&self, item: &Item) -> Result<()> {
        Self::update_item(&self.db(), item)
    }

    fn update_item(db: &Connection, item: &Item) -> Result<()> {
        let changed = db.prepare_cached("UPDATE items SET data = ?2 WHERE id = ?1")?.execute(params![item.id, to_row(item)?])?;
        anyhow::ensure!(changed == 1, "Styr could not update the item.");
        Ok(())
    }

    // A retry also removes the old UUID. Only an actual withdrawal earns this receipt.
    pub(crate) fn withdraw_message(&self, thread: &str, uuid: &str, id: i64) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let images = "SELECT data -> '$.images' FROM items WHERE thread = ?1 AND id = ?2 AND json_valid(data)";
        let images: Option<String> = tx.query_row(images, params![thread, id], |row| row.get(0)).optional()?.flatten();
        let removed = tx.execute("DELETE FROM items WHERE thread = ?1 AND id = ?2", params![thread, id])?;
        anyhow::ensure!(removed == 1, "Styr did not delete the message.");
        // The withdrawal counts more than the cleaning, which the next start does as well.
        if let Some(Err(e)) = images.map(|images| Self::forget_pictures_of(&tx, thread, &images)) {
            eprintln!("styrd: could not remove the pictures of a withdrawn message: {e:#}");
        }
        tx.execute("INSERT INTO withdrawn (uuid, thread) VALUES (?1, ?2)", params![uuid, thread])?;
        tx.commit()?;
        Ok(())
    }

    /// Removes the pictures of a message that is gone. Send now lets the next message have the same ones, always in the same thread.
    fn forget_pictures_of(db: &Connection, thread: &str, images: &str) -> Result<()> {
        if Self::unreadable_rows(db, Some(thread))? {
            return Ok(());
        }
        db.execute(
            "DELETE FROM images WHERE id IN (SELECT value FROM json_each(?2))
             AND id NOT IN (SELECT value FROM items, json_each(items.data, '$.images') WHERE thread = ?1)",
            params![thread, images],
        )?;
        Ok(())
    }

    /// Nobody can tell which pictures such a row has, so while there is one, none is removed. It may be repaired.
    fn unreadable_rows(db: &Connection, thread: Option<&str>) -> Result<bool> {
        let any = "SELECT EXISTS(SELECT 1 FROM items WHERE (?1 IS NULL OR thread = ?1) AND NOT json_valid(data))";
        Ok(db.query_row(any, [thread], |row| row.get(0))?)
    }

    /// Removes what older servers left: pictures without a message, and the error output of agents. Only before any thread runs,
    /// when no row waits in memory with a picture the disk does not know of. A row that starts to refer to pictures outside
    /// `images` has to be counted here.
    pub(crate) fn tidy(&self) -> Result<()> {
        let mut db = self.db();
        // Inside the transaction of a start, if there is one.
        let tx = db.savepoint()?;
        let upto = |what: &str| -> Result<i64> {
            Ok(tx.query_row("SELECT upto FROM tidied WHERE what = ?1", [what], |row| row.get(0)).optional()?.unwrap_or(0))
        };
        let done = |what: &str, upto: i64| {
            let set = "INSERT INTO tidied (what, upto) VALUES (?1, ?2) ON CONFLICT (what) DO UPDATE SET upto = ?2";
            tx.execute(set, params![what, upto])
        };
        // Reading the whole history takes a while, so only when a message has been taken back since the last time.
        let withdrawn: i64 = tx.query_row("SELECT COUNT(*) FROM withdrawn", [], |row| row.get(0))?;
        if withdrawn != upto("pictures")? && !Self::unreadable_rows(&tx, None)? {
            tx.execute("DELETE FROM images WHERE id NOT IN (SELECT value FROM items, json_each(items.data, '$.images'))", [])?;
            done("pictures", withdrawn)?;
        }
        // The end of a turn is written once, so rows seen before need no second look. An older server can have added more.
        let highest: i64 = tx.query_row("SELECT coalesce(max(id), 0) FROM items", [], |row| row.get(0))?;
        let seen = upto("errors")?;
        if highest != seen {
            let turns = "id > ?1 AND json_valid(data) AND data ->> 'kind' = 'turn' AND data ->> 'error' LIKE 'Claude Code %'";
            Self::forget_errors(&tx, "items", turns, seen)?;
            done("errors", highest)?;
        }
        Self::forget_errors(&tx, "threads", "?1 >= 0 AND json_valid(data) AND data ->> 'error' LIKE 'Claude Code %'", 0)?;
        tx.commit()?;
        Ok(())
    }

    fn forget_errors(db: &Connection, table: &str, which: &str, after: i64) -> Result<()> {
        let mut query = db.prepare(&format!("SELECT rowid, data ->> 'error' FROM {table} WHERE {which}"))?;
        let rows = query.query_map([after], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
        for (row, error) in rows.collect::<rusqlite::Result<Vec<_>>>()? {
            if let Some(told) = crate::claude::without_its_words(&error) {
                db.execute(&format!("UPDATE {table} SET data = json_set(data, '$.error', ?2) WHERE rowid = ?1"), params![row, told])?;
            }
        }
        Ok(())
    }

    /// A replacement is a pointer to a row to verify, never proof that the agent read it.
    pub(crate) fn resolution(&self, thread: &str, uuid: &str) -> Result<(bool, Option<String>)> {
        let db = self.db();
        Ok((Self::withdrawn(&db, thread, uuid)?, Self::replacement(&db, thread, uuid)?))
    }

    fn withdrawn(db: &Connection, thread: &str, uuid: &str) -> Result<bool> {
        let query = "SELECT EXISTS(SELECT 1 FROM withdrawn WHERE uuid = ?1 AND thread = ?2)";
        Ok(db.query_row(query, params![uuid, thread], |row| row.get(0))?)
    }

    fn replacement(db: &Connection, thread: &str, uuid: &str) -> Result<Option<String>> {
        let query = "SELECT latest FROM replacements WHERE uuid = ?1 AND thread = ?2";
        Ok(db.query_row(query, params![uuid, thread], |row| row.get(0)).optional()?)
    }

    pub fn delete_item(&self, id: i64) -> Result<()> {
        let removed = self.db().prepare_cached("DELETE FROM items WHERE id = ?1")?.execute([id])?;
        anyhow::ensure!(removed == 1, "Styr did not delete the message.");
        Ok(())
    }

    /// Puts an item last in its thread, under a new number. All of it or nothing: when it fails the old one is still there.
    pub fn move_last(&self, thread: &str, item: &Item) -> Result<Item> {
        let mut moved = item.clone();
        let mut db = self.db();
        let all = db.transaction()?;
        let removed = all.prepare_cached("DELETE FROM items WHERE id = ?1")?.execute([item.id])?;
        anyhow::ensure!(removed == 1, "Styr did not move the message.");
        self.insert_item(&all, thread, &mut moved)?;
        all.commit()?;
        Ok(moved)
    }

    /// The newest text in each thread that holds these words, given in small letters, as (thread, text). The window shows a
    /// reply without its marks and a message as it was written. Either form of a reply counts, so its source is found too.
    pub fn search(&self, words: &str) -> Result<Vec<(String, String)>> {
        self.search_while(words, || true)
    }

    /// Like `search`, but asks before each text if anyone still waits for the answer, and gives up when nobody does.
    pub(crate) fn search_while(&self, words: &str, mut wanted: impl FnMut() -> bool) -> Result<Vec<(String, String)>> {
        let db = held(self.search.as_ref().unwrap_or(&self.db));
        // Compared here and not by SQLite, which only knows that A and a are the same letter, not Å and å.
        let mut q =
            db.prepare_cached("SELECT thread, data ->> 'text', data ->> 'kind' = 'text' FROM items WHERE json_valid(data) AND data ->> 'kind' IN ('user', 'text') AND typeof(data ->> 'text') = 'text' ORDER BY id DESC")?;
        let mut rows = q.query([])?;
        let mut found = vec![];
        let mut seen = HashSet::new();
        loop {
            anyhow::ensure!(wanted(), "Nobody waits for this search any more.");
            let Some(row) = rows.next()? else { break };
            let (thread, text, reply): (String, String, bool) = (row.get(0)?, row.get(1)?, row.get(2)?);
            if seen.contains(&thread) {
                continue;
            }
            let small = text.to_lowercase();
            let shown = reply && small.contains(['*', '`']) && unmarked(&small).contains(words);
            if shown || small.contains(words) {
                seen.insert(thread.clone());
                found.push((thread, if shown { unmarked(&text) } else { text }));
            }
        }
        Ok(found)
    }

    /// Closing the last question removes the signal that an idle thread needs recovery.
    /// Commit the notice and thread state with it so a failed restart can safely try again.
    pub(crate) fn recover_interrupted(&self, thread: &mut Thread, closed: impl Iterator<Item = Item>, mut notice: Item) -> Result<()> {
        let mut db = self.db();
        let tx = db.savepoint()?;
        for item in closed {
            if matches!(item.body, Body::User { .. }) {
                thread.archived = false;
            }
            Self::update_item(&tx, &item)?;
        }
        self.insert_item(&tx, &thread.id, &mut notice)?;
        thread.unsent = Self::count_unsent(&tx, &thread.id)?;
        Self::update_thread(&tx, thread)?;
        tx.commit()?;
        Ok(())
    }

    fn update_thread(db: &Connection, thread: &Thread) -> Result<()> {
        let changed = db.execute(
            "UPDATE threads SET data = ?2, answer_unconfirmed = ?3 WHERE id = ?1",
            params![thread.id, Self::thread_data(thread)?, thread.answer_unconfirmed],
        )?;
        anyhow::ensure!(changed == 1, "Styr could not update the thread.");
        Ok(())
    }

    /// A receipt can outlive the process even if the thread was still idle. Make those messages
    /// visible for review before any retry and persist the list count in the same transaction.
    pub(crate) fn recover_pending(&self, threads: &mut [Thread], interrupted: &HashSet<String>) -> Result<()> {
        let mut db = self.db();
        let tx = db.savepoint()?;
        let affected = {
            let mut update = tx.prepare(
                "UPDATE items SET data = json_set(data, '$.status', 'failed', '$.uncertain', json('true'))
                 WHERE json_valid(data) AND data ->> 'kind' = 'user' AND data ->> 'status' IN ('sending', 'queued')
                   AND thread NOT IN (SELECT value FROM json_each(?1))
                 RETURNING thread",
            )?;
            update
                .query_map([serde_json::to_string(interrupted)?], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?
        };
        // A crash can also separate a failed insert or a withdrawal from its count.
        // Read the review index once. A missing entry means zero, even after the last failure was withdrawn.
        let counts = {
            let mut query = tx.prepare(
                "SELECT thread, COUNT(*) FROM items
                 WHERE json_valid(data) AND data ->> 'kind' = 'user' AND data ->> 'status' IN ('failed', 'uncertain')
                 GROUP BY thread",
            )?;
            query
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize)))?
                .collect::<rusqlite::Result<HashMap<_, _>>>()?
        };
        // Interrupted histories must be decoded in full before any of their rows change.
        for thread in threads.iter_mut().filter(|t| !interrupted.contains(&t.id)) {
            let unsent = counts.get(&thread.id).copied().unwrap_or_default();
            if affected.contains(&thread.id) {
                thread.archived = false;
            } else if thread.unsent == unsent {
                continue;
            }
            thread.unsent = unsent;
            Self::update_thread(&tx, thread)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Messages needing review, including those without a durable read receipt.
    pub fn unsent(&self, thread: &str) -> Result<usize> {
        Self::count_unsent(&self.db(), thread)
    }

    fn count_unsent(db: &Connection, thread: &str) -> Result<usize> {
        let count = "SELECT COUNT(*) FROM items WHERE thread = ?1 AND json_valid(data) AND data ->> 'kind' = 'user' AND data ->> 'status' IN ('failed', 'uncertain')";
        Ok(db.prepare_cached(count)?.query_row([thread], |r| r.get::<_, i64>(0))? as usize)
    }

    /// Takes in a message with its pictures, all of it or nothing. False when it is here already: the window sent it twice.
    /// An error when its ID belongs to another message, which would otherwise be lost while the window believes it was sent.
    pub fn take_message(&self, thread: &str, item: &mut Item, pictures: &[Image]) -> Result<bool> {
        let mut db = self.db();
        let all = db.transaction()?;
        let new = self.take_once(&all, thread, item, pictures)?;
        all.commit()?;
        Ok(new)
    }

    fn take_once(&self, db: &Connection, thread: &str, item: &mut Item, pictures: &[Image]) -> Result<bool> {
        let new = self.insert_message(db, thread, item, pictures)?;
        if !new {
            let Body::User { uuid, text, .. } = &item.body else { anyhow::bail!("Message not found.") };
            anyhow::ensure!(
                Self::receipt(db, uuid)?.as_deref() == Some(thread),
                "This message ID belongs to another thread. Nothing was sent."
            );
            Self::check_retry(db, thread, uuid, text, pictures, false)?;
        }
        Ok(new)
    }

    /// Like `take_message`, together with the thread that has it in line.
    pub(crate) fn hold_message(&self, thread: &mut Thread, item: &mut Item, pictures: &[Image]) -> Result<bool> {
        let mut db = self.db();
        let all = db.transaction()?;
        if !self.take_once(&all, &thread.id, item, pictures)? {
            return Ok(false);
        }
        thread.unsent = Self::count_unsent(&all, &thread.id)?;
        Self::update_thread(&all, thread)?;
        all.commit()?;
        Ok(true)
    }

    /// Saves that a thread goes on: a note, the message that says so, and after it those that were held, moved last with the same
    /// IDs. All of it or nothing. Gives the messages to send, each with its old number if it had one. A held message that is gone or
    /// has lost a picture is left as it is.
    pub(crate) fn carry_on(&self, thread: &mut Thread, note: &mut Item, mut first: Item, held: &[String]) -> Result<Vec<Resent>> {
        let mut db = self.db();
        let all = db.transaction()?;
        self.insert_item(&all, &thread.id, note)?;
        anyhow::ensure!(self.insert_message(&all, &thread.id, &mut first, &[])?, "This message ID is used already.");
        let mut messages = vec![(None, first, vec![])];
        for uuid in held {
            let query = "SELECT id, data FROM items WHERE thread = ?1 AND json_valid(data) AND data ->> 'kind' = 'user'
                         AND data ->> 'uuid' = ?2 AND data ->> 'status' = 'failed' AND data ->> 'uncertain' IS NULL";
            let found = all.query_row(query, params![thread.id, uuid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)));
            let Some((old, data)) = found.optional()? else { continue };
            let mut item: Item = from_row(&data)?;
            let Body::User { images, status, .. } = &mut item.body else { continue };
            *status = "sending".into();
            let pictures: Option<Vec<Image>> =
                images.iter().map(|id| Self::picture(&all, *id).transpose()).collect::<Option<Result<_>>>().transpose()?;
            let Some(pictures) = pictures else { continue };
            item.ts = note.ts;
            all.execute("DELETE FROM items WHERE id = ?1", [old])?;
            self.insert_item(&all, &thread.id, &mut item)?;
            messages.push((Some(old), item, pictures));
        }
        thread.unsent = Self::count_unsent(&all, &thread.id)?;
        Self::update_thread(&all, thread)?;
        all.commit()?;
        Ok(messages)
    }

    fn picture(db: &Connection, id: i64) -> Result<Option<Image>> {
        let found =
            db.query_row("SELECT media, bytes FROM images WHERE id = ?1", [id], |r| Ok(Image { media: r.get(0)?, bytes: r.get(1)? }));
        Ok(found.optional()?)
    }

    fn check_retry(db: &Connection, thread: &str, uuid: &str, text: &str, pictures: &[Image], first: bool) -> Result<()> {
        let replacement = Self::replacement(db, thread, uuid)?;
        let current = replacement.as_deref().unwrap_or(uuid);
        if Self::withdrawn(db, thread, current)? {
            // A lost creation response still needs the thread ID to check its withdrawal receipt.
            anyhow::ensure!(first, "This message was taken back. Nothing was sent. Send it as a new message.");
            return Ok(());
        }
        anyhow::ensure!(
            !Self::is_another(db, thread, current, text, pictures)?,
            "This message ID already belongs to another message. Nothing was sent. Send it as a new message."
        );
        Ok(())
    }

    /// Check only what the stored message can prove. Never infer a replacement from similar content.
    fn is_another(db: &Connection, thread: &str, uuid: &str, text: &str, pictures: &[Image]) -> Result<bool> {
        let saved = "SELECT data FROM items WHERE thread = ?1 AND json_valid(data) AND data ->> 'kind' = 'user' AND data ->> 'uuid' = ?2";
        let saved: Option<String> = db.query_row(saved, params![thread, uuid], |r| r.get(0)).optional()?;
        let Some(Ok(Body::User { text: was, images, .. })) = saved.map(|data| serde_json::from_str(&data)) else { return Ok(false) };
        if was != text || images.len() != pictures.len() {
            return Ok(true);
        }
        for (id, p) in images.iter().zip(pictures) {
            let same = "SELECT media = ?2 AND bytes = ?3 FROM images WHERE id = ?1";
            if db.query_row(same, params![id, p.media, p.bytes], |r| r.get(0)).optional()? == Some(false) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn thread_of_message(&self, uuid: &str, text: &str, pictures: &[Image]) -> Result<Option<String>> {
        Self::creation_receipt(&self.db(), uuid, text, pictures)
    }

    fn creation_receipt(db: &Connection, uuid: &str, text: &str, pictures: &[Image]) -> Result<Option<String>> {
        let Some(thread) = Self::receipt(db, uuid)? else { return Ok(None) };
        // Older databases did not record which UUID opened a thread. Preserve their lost-response recovery.
        let query = "SELECT uuid FROM first_messages WHERE thread = ?1";
        let first: Option<String> = db.query_row(query, [&thread], |row| row.get(0)).optional()?;
        anyhow::ensure!(first.is_none_or(|id| id == uuid), "This message ID did not start a thread. Nothing was sent.");
        Self::check_retry(db, &thread, uuid, text, pictures, true)?;
        Ok(Some(thread))
    }

    fn receipt(db: &Connection, uuid: &str) -> Result<Option<String>> {
        Ok(db.query_row("SELECT thread FROM sent WHERE uuid = ?1", [uuid], |r| r.get(0)).optional()?)
    }

    /// Takes in a new thread with its first message, all of it or nothing. When the message is here already, nothing is
    /// saved and the thread it went to is given back.
    pub(crate) fn take_first_message(&self, thread: &Thread, item: &mut Item, pictures: &[Image]) -> Result<Option<String>> {
        let Body::User { uuid, .. } = &item.body else { anyhow::bail!("Message not found.") };
        let uuid = uuid.clone();
        let mut db = self.db();
        let all = db.transaction()?;
        if !self.insert_message(&all, &thread.id, item, pictures)? {
            let Body::User { text, .. } = &item.body else { anyhow::bail!("Message not found.") };
            return Self::creation_receipt(&all, &uuid, text, pictures);
        }
        all.execute("INSERT INTO first_messages (thread, uuid) VALUES (?1, ?2)", params![thread.id, uuid])?;
        all.execute("INSERT INTO threads (id, data) VALUES (?1, ?2)", params![thread.id, Self::thread_data(thread)?])?;
        all.commit()?;
        Ok(None)
    }

    fn insert_message(&self, db: &Connection, thread: &str, item: &mut Item, pictures: &[Image]) -> Result<bool> {
        let Body::User { uuid, images, .. } = &mut item.body else { return Ok(false) };
        if db.execute("INSERT OR IGNORE INTO sent (uuid, thread) VALUES (?1, ?2)", params![*uuid, thread])? == 0 {
            return Ok(false);
        }
        for p in pictures {
            images.push(Self::insert_image(db, &p.media, &p.bytes)?);
        }
        self.insert_item(db, thread, item)?;
        Ok(true)
    }

    /// Replace a reviewed message without a crash window. Keep both receipts and reuse the stored pictures.
    pub(crate) fn retry_message(&self, thread: &str, old: i64, previous: &str, item: &mut Item) -> Result<usize> {
        let Body::User { uuid, .. } = &item.body else { anyhow::bail!("Message not found.") };
        let mut db = self.db();
        let tx = db.transaction()?;
        tx.execute("INSERT INTO sent (uuid, thread) VALUES (?1, ?2)", params![uuid, thread])?;
        // Keep every earlier ID one lookup away, even through repeated retries and restarts.
        tx.execute("UPDATE replacements SET latest = ?1 WHERE thread = ?2 AND latest = ?3", params![uuid, thread, previous])?;
        tx.execute("INSERT INTO replacements (uuid, thread, latest) VALUES (?1, ?2, ?3)", params![previous, thread, uuid])?;
        self.insert_item(&tx, thread, item)?;
        let removed = tx.execute("DELETE FROM items WHERE thread = ?1 AND id = ?2", params![thread, old])?;
        anyhow::ensure!(removed == 1, "This message is no longer available.");
        let unsent = Self::count_unsent(&tx, thread)?;
        tx.commit()?;
        Ok(unsent)
    }

    pub fn trust(&self, folder: &str) -> Result<()> {
        self.db().execute("INSERT OR IGNORE INTO trusted (folder) VALUES (?1)", [folder])?;
        Ok(())
    }

    pub fn trusted(&self) -> Result<Vec<String>> {
        let db = self.db();
        let mut q = db.prepare_cached("SELECT folder FROM trusted")?;
        let rows = q.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Which limits Claude Code has said that paid extra usage goes past, until when, and whether it told that time.
    pub(crate) fn paid_usage(&self) -> Result<HashMap<String, (i64, bool)>> {
        let db = self.db();
        let mut q = db.prepare("SELECT which, until, told FROM paid_usage")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn save_paid_usage(&self, which: &str, until: Option<(i64, bool)>) -> Result<()> {
        let db = self.db();
        match until {
            Some((until, told)) => {
                db.execute("INSERT OR REPLACE INTO paid_usage (which, until, told) VALUES (?1, ?2, ?3)", params![which, until, told])?
            }
            None => db.execute("DELETE FROM paid_usage WHERE which = ?1", [which])?,
        };
        Ok(())
    }

    pub fn add_image(&self, media: &str, bytes: &[u8]) -> Result<i64> {
        Self::insert_image(&self.db(), media, bytes)
    }

    fn insert_image(db: &Connection, media: &str, bytes: &[u8]) -> Result<i64> {
        db.execute("INSERT INTO images (media, bytes) VALUES (?1, ?2)", params![media, bytes])?;
        Ok(db.last_insert_rowid())
    }

    pub fn image(&self, id: i64) -> Result<Option<(String, Vec<u8>)>> {
        Ok(self.db().query_row("SELECT media, bytes FROM images WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::hint::black_box;
    use std::time::Instant;

    const SIZES: [usize; 4] = [100, 1_000, 10_000, 50_000];
    const READS: usize = 30;
    const WRITES: usize = 500;

    fn said(text: &str) -> Item {
        Item { id: 0, ts: 1, body: Body::Text { text: text.into(), done: true } }
    }

    fn asked(uuid: &str) -> Item {
        Item { id: 0, ts: 1, body: Body::User { uuid: uuid.into(), text: "Find me".into(), images: vec![], status: "sending".into() } }
    }

    /// No earlier version may find a folder it can work in. Version 0.2.0 saves only what it knows, so its row has no `copy`.
    #[test]
    fn an_unfinished_copy_has_no_folder_on_disk_and_its_project_is_found_again() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        let id = "0f0e0d0c-0000-4000-8000-00000000abcd";
        for project in ["/work/my project", "/", r"D:\Dev\app", "/work/app/.claude/worktrees/one"] {
            let row = || -> Result<Value> {
                let data: String = store.db().query_row("SELECT data FROM threads WHERE id = ?1", [id], |r| r.get(0))?;
                Ok(serde_json::from_str(&data)?)
            };
            let new = json!({"id": id, "title": "t", "cwd": project, "copy": true, "copying": "planned", "project": "p", "state": "idle",
                "created": 1, "updated": 1, "archived": false, "unread": false});
            let mut thread: Thread = serde_json::from_value(new)?;
            store.db().execute_batch("DELETE FROM threads; DELETE FROM first_messages;")?;
            store.take_first_message(&thread, &mut asked(project), &[])?;
            let guarded = format!("{project}/.claude/worktrees/styr-00000000abcd.unfinished");
            for save in [false, true, true] {
                if save {
                    store.save_thread(&thread)?;
                }
                assert_eq!(row()?["cwd"], guarded);
                thread = store.threads()?.remove(0);
                assert_eq!((thread.cwd.as_str(), thread.copy, thread.project.as_deref()), (project, true, Some("p")));
            }

            let mut earlier = row()?;
            for unknown in ["copy", "copying", "project"] {
                earlier.as_object_mut().unwrap().remove(unknown);
            }
            let set = "UPDATE threads SET data = ?1";
            store.db().execute(set, [earlier.to_string()])?;
            let read = store.threads()?.remove(0);
            assert_eq!((read.cwd.as_str(), read.copy, read.project), (project, true, None));
            // Cut off after the folder.
            let cut = earlier.to_string();
            store.db().execute(set, [&cut[..cut.find("\"state\"").unwrap()]])?;
            assert_eq!(store.all_threads()?.1[0].cwd, project);

            thread.cwd = format!("{project}/.claude/worktrees/styr-00000000abcd");
            thread.copy = false;
            store.db().execute_batch("DELETE FROM threads; DELETE FROM first_messages;")?;
            store.save_thread(&thread)?;
            assert_eq!(row()?["cwd"], thread.cwd, "the copy is there");
            assert!(!store.threads()?[0].copy);
        }
        Ok(())
    }

    /// The search stands still halfway through its reading until every kind of write is done. The long wait only passes when
    /// a write is stuck behind it, so the speed of the computer does not matter.
    #[test]
    fn a_search_held_open_does_not_hold_up_a_save() -> Result<()> {
        use std::sync::mpsc::channel;
        let folder = tempfile::tempdir()?;
        let store = &Store::open(&folder.path().join("test.db"))?;
        let mut kept = said("**Find** me");
        store.add_item("one", &mut kept)?;
        let mut gone = said("Nothing");
        store.add_item("two", &mut gone)?;
        let (reading, begun) = channel();
        let (go_on, held) = channel::<()>();
        let (saved, done) = channel();
        std::thread::scope(|all| -> Result<()> {
            let search = all.spawn(move || {
                let mut asked = 0;
                store.search_while("find me", || {
                    asked += 1;
                    // One text has been read by now, so SQLite is in the middle of the table.
                    if asked == 2 {
                        reading.send(()).unwrap();
                        held.recv().ok();
                    }
                    true
                })
            });
            begun.recv()?;
            all.spawn(move || {
                let write = || -> Result<()> {
                    assert!(store.take_message("three", &mut asked("new"), &[])?);
                    store.save_item(&kept)?;
                    store.move_last("one", &kept)?;
                    store.delete_item(gone.id)
                };
                saved.send(write()).ok();
            });
            let write = done.recv_timeout(std::time::Duration::from_secs(10));
            go_on.send(())?;
            let found = search.join().unwrap()?;
            write.expect("a save waited for the search")?;
            assert_eq!(found, [("one".to_string(), "Find me".to_string())], "it reads what was there when it began");
            Ok(())
        })?;
        // The next one sees what was saved meanwhile, newest first.
        assert_eq!(store.search("find me")?, [("one".into(), "Find me".into()), ("three".into(), "Find me".into())]);
        Ok(())
    }

    #[test]
    fn a_search_nobody_waits_for_stops_and_the_next_one_works() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let store = Store::open(&folder.path().join("test.db"))?;
        for thread in ["one", "two", "three"] {
            store.add_item(thread, &mut said("Find me"))?;
        }
        let mut asked = 0;
        let left = store.search_while("find me", || {
            asked += 1;
            asked < 2
        });
        assert!(left.is_err());
        assert_eq!(asked, 2, "it went on reading");
        assert_eq!(store.search("find me")?.len(), 3);
        Ok(())
    }

    /// A backup copies the files of a closed Styr. Everything should then be in the one file, also after a search.
    #[test]
    fn closing_after_a_search_leaves_one_file() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("test.db");
        let store = Store::open(&path)?;
        store.add_item("one", &mut said("Find me"))?;
        assert_eq!(store.search("find me")?.len(), 1);
        drop(store);
        let left: Vec<_> = std::fs::read_dir(folder.path())?.map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left, ["test.db"]);
        // Windows refuses this while anyone has the file open.
        std::fs::rename(&path, folder.path().join("moved.db"))?;
        Ok(())
    }

    /// A database in memory cannot have a write-ahead log either, and a second connection to it would find it empty.
    #[test]
    fn without_a_write_ahead_log_the_search_shares_the_connection() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        assert!(store.search.is_none());
        store.add_item("one", &mut said("Find me"))?;
        assert_eq!(store.search("find me")?.len(), 1);
        Ok(())
    }

    /// A made-up turn of ten items: one message, six tool calls, two answers and the end of the turn.
    fn item(n: usize) -> Item {
        let body = match n % 10 {
            0 => Body::User { uuid: format!("bench-{n}"), text: "Å fix this. ".repeat(16), images: vec![], status: "read".into() },
            1..=6 => Body::Tool {
                tool_id: format!("tool-{n}"),
                outcome_unknown: false,
                name: "Bash".into(),
                input: json!({ "command": "cargo test -p styrd", "description": "Run the tests" }),
                output: "test result: ok. 16 passed\n".repeat(74),
                status: "ok".into(),
                ended: Some(1),
                inside: None,
                steps: 0,
                images: vec![],
            },
            7 | 8 => Body::Text { text: "A synthetic answer. ".repeat(50), done: true },
            _ => Body::Turn { ms: 1_000, result: "done".into(), error: None },
        };
        Item { id: 0, ts: n as i64, body }
    }

    /// Milliseconds each run took, fastest first.
    fn time<T>(runs: usize, mut run: impl FnMut() -> T) -> Vec<f64> {
        let mut took: Vec<f64> = (0..runs)
            .map(|_| {
                let start = Instant::now();
                let out = black_box(run());
                let ms = start.elapsed().as_secs_f64() * 1e3;
                drop(out);
                ms
            })
            .collect();
        took.sort_by(f64::total_cmp);
        took
    }

    fn report(size: usize, what: &str, took: &[f64]) {
        let at = |share: f64| took[((took.len() - 1) as f64 * share).round() as usize];
        println!("{size:>6}  {what:<22} median {:>9.3}  p95 {:>9.3}  max {:>9.3} ms", at(0.5), at(0.95), at(1.0));
    }

    fn rows(store: &Store, thread: &str) -> Vec<(i64, String)> {
        let db = store.db();
        let mut q = db.prepare_cached("SELECT id, data FROM items WHERE thread = ?1 ORDER BY id").unwrap();
        q.query_map([thread], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn a_message_that_cannot_leave_its_place_is_not_there_twice() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        let mut only = item(7);
        store.add_item("a", &mut only)?;
        store.db().execute_batch("CREATE TRIGGER stays BEFORE DELETE ON items BEGIN SELECT RAISE(IGNORE); END;")?;
        assert!(store.move_last("a", &only).is_err());
        assert_eq!(store.items("a")?.iter().map(|i| i.id).collect::<Vec<_>>(), [only.id]);
        Ok(())
    }

    #[test]
    fn a_refused_row_keeps_its_number_and_is_there_once() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        let mut first = item(7);
        store.add_item("a", &mut first)?;
        let late = Item { id: store.number(), ..item(9) };
        let mut other = item(7);
        store.add_item("b", &mut other)?;
        assert!(first.id < late.id && late.id < other.id, "{} {} {}", first.id, late.id, other.id);
        for _ in 0..2 {
            store.save_numbered("a", &late)?;
        }
        assert_eq!(store.items("a")?.iter().map(|i| i.id).collect::<Vec<_>>(), [first.id, late.id]);
        assert!(store.save_numbered("b", &late).is_err(), "it took the place of another thread's row");

        // One row refused says nothing about the next. A database that takes no writes refuses them all.
        store.db().execute_batch("CREATE TRIGGER no BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT, 'no'); END;")?;
        assert!(Store::refused_only_this(&store.add_item("a", &mut item(7)).unwrap_err()));
        store.db().execute_batch("PRAGMA query_only = 1")?;
        assert!(!Store::refused_only_this(&store.add_item("a", &mut item(7)).unwrap_err()));
        Ok(())
    }

    /// Writes only to a temporary folder. Times are warm unless they say otherwise; "reopened" still has the system's file cache.
    ///
    /// cargo test --release --locked -p styrd --lib history_speed -- --ignored --nocapture
    #[test]
    #[ignore = "benchmark: prints timings and checks no limit"]
    fn history_speed() -> Result<()> {
        for size in SIZES {
            let folder = tempfile::tempdir()?;
            let path = folder.path().join("bench.db");
            let store = Store::open(&path)?;
            {
                let mut db = store.db();
                let all = db.transaction()?;
                // Other threads share the table, their items in between the measured ones.
                for n in 0..size.max(2_000) {
                    if n < size {
                        store.insert_item(&all, "measured", &mut item(n))?;
                    }
                    if n < 2_000 {
                        store.insert_item(&all, &format!("other-{}", n % 20), &mut item(n))?;
                    }
                }
                all.commit()?;
            }
            store.db().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
            drop(store);
            println!("{size:>6}  database {:.1} MB", std::fs::metadata(&path)?.len() as f64 / 1e6);

            let cold = time(READS, || Store::open(&path).unwrap().items("measured").unwrap());
            report(size, "open + read, reopened", &cold);

            let store = Store::open(&path)?;
            let items = store.items("measured")?;
            assert_eq!(items.len(), size);
            assert!(items.windows(2).all(|two| two[0].id < two[1].id && two[0].ts < two[1].ts));
            report(size, "items()", &time(READS, || store.items("measured").unwrap()));

            // The parts of a read, and what api.rs does with it next: a copy of the handler's two steps, not the handler.
            report(size, "  SQL, rows only", &time(READS, || rows(&store, "measured")));
            let raw = rows(&store, "measured");
            let parse = || raw.iter().map(|(_, data)| serde_json::from_str(data).unwrap()).collect::<Vec<Item>>();
            report(size, "  JSON into Item", &time(READS, parse));
            let into_value = || json!({ "rev": 0, "items": &items });
            report(size, "reply: items to Value", &time(READS, into_value));
            let value: Value = into_value();
            report(size, "reply: Value to bytes", &time(READS, || serde_json::to_vec(&value).unwrap()));
            println!("{size:>6}  reply {:.1} MB", serde_json::to_vec(&value)?.len() as f64 / 1e6);

            // Nothing matches, so every text is read. Then the same with marks to look past in every reply.
            report(size, "search()", &time(READS, || assert!(store.search("not there").unwrap().is_empty())));
            store.db().execute("UPDATE items SET data = replace(data, 'synthetic', '**synthetic**')", [])?;
            report(size, "search(), marks", &time(READS, || assert!(store.search("not there").unwrap().is_empty())));
            store.db().execute("UPDATE items SET data = replace(data, '**synthetic**', 'synthetic')", [])?;

            report(size, "unsent()", &time(READS, || store.unsent("measured").unwrap()));

            // Each new row is taken away again, untimed, so the history keeps its length.
            for (what, n) in [("add_item(), text", 7), ("add_item(), tool", 1)] {
                let mut took = vec![];
                for _ in 0..WRITES {
                    let mut new = item(n);
                    took.extend(time(1, || store.add_item("measured", &mut new).unwrap()));
                    store.delete_item(new.id)?;
                }
                took.sort_by(f64::total_cmp);
                report(size, what, &took);
            }
            let mut took = vec![];
            for n in 0..WRITES {
                let mut new = item(0);
                let Body::User { uuid, .. } = &mut new.body else { unreachable!() };
                *uuid = format!("sent-{n}");
                took.extend(time(1, || assert!(store.take_message("measured", &mut new, &[]).unwrap())));
                store.delete_item(new.id)?;
            }
            took.sort_by(f64::total_cmp);
            report(size, "take_message()", &took);

            // What streaming does about once a second: rewrite the open answer.
            // The answer grows each time: SQLite may skip a write that changes nothing.
            let mut open = items.iter().rev().find(|i| matches!(i.body, Body::Text { .. })).unwrap().clone();
            let mut took = vec![];
            for _ in 0..WRITES {
                let Body::Text { text, .. } = &mut open.body else { unreachable!() };
                text.push_str("more ");
                took.extend(time(1, || store.save_item(&open).unwrap()));
            }
            took.sort_by(f64::total_cmp);
            report(size, "save_item(), text", &took);
            assert_eq!(store.items("measured")?.len(), size);
        }
        Ok(())
    }
}
