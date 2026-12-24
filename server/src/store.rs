//! Threads and what was said in them, in one SQLite file.
use crate::model::{Item, Thread};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

pub struct Store(Mutex<Connection>);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS threads (id TEXT PRIMARY KEY, data TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY AUTOINCREMENT, thread TEXT NOT NULL, data TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS items_by_thread ON items (thread, id);
             CREATE TABLE IF NOT EXISTS sent (uuid TEXT PRIMARY KEY, thread TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS images (id INTEGER PRIMARY KEY AUTOINCREMENT, media TEXT NOT NULL, bytes BLOB NOT NULL);
             PRAGMA user_version = 1;",
        )?;
        Ok(Self(Mutex::new(db)))
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn threads(&self) -> Result<Vec<Thread>> {
        let db = self.db();
        let mut q = db.prepare("SELECT data FROM threads")?;
        let rows = q.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn save_thread(&self, t: &Thread) -> Result<()> {
        self.db().execute(
            "INSERT INTO threads (id, data) VALUES (?1, ?2) ON CONFLICT (id) DO UPDATE SET data = ?2",
            params![t.id, serde_json::to_string(t)?],
        )?;
        Ok(())
    }

    pub fn items(&self, thread: &str) -> Result<Vec<Item>> {
        let db = self.db();
        let mut q = db.prepare_cached("SELECT id, data FROM items WHERE thread = ?1 ORDER BY id")?;
        let rows = q.query_map([thread], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.map(|r| {
            let (id, data) = r?;
            let mut item: Item = serde_json::from_str(&data)?;
            item.id = id;
            Ok(item)
        })
        .collect()
    }

    /// Adds an item and gives it its number.
    pub fn add_item(&self, thread: &str, item: &mut Item) -> Result<()> {
        let db = self.db();
        db.prepare_cached("INSERT INTO items (thread, data) VALUES (?1, ?2)")?.execute(params![thread, serde_json::to_string(item)?])?;
        item.id = db.last_insert_rowid();
        Ok(())
    }

    pub fn save_item(&self, item: &Item) -> Result<()> {
        self.db().prepare_cached("UPDATE items SET data = ?2 WHERE id = ?1")?.execute(params![item.id, serde_json::to_string(item)?])?;
        Ok(())
    }

    pub fn delete_item(&self, id: i64) -> Result<()> {
        self.db().prepare_cached("DELETE FROM items WHERE id = ?1")?.execute([id])?;
        Ok(())
    }

    /// The newest text in each thread that holds these words, as (thread, text).
    pub fn search(&self, words: &str) -> Result<Vec<(String, String)>> {
        let db = self.db();
        let like = format!("%{}%", words.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let mut q = db.prepare_cached(
            "SELECT thread, data ->> 'text', MAX(id) FROM items
             WHERE data ->> 'kind' IN ('user', 'text') AND data ->> 'text' LIKE ?1 ESCAPE '\\' GROUP BY thread LIMIT 100",
        )?;
        let rows = q.query_map([like], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Notes that a message was taken. False when it already was: the window sent it twice.
    pub fn first_time(&self, uuid: &str, thread: &str) -> Result<bool> {
        Ok(self.db().execute("INSERT OR IGNORE INTO sent (uuid, thread) VALUES (?1, ?2)", [uuid, thread])? == 1)
    }

    pub fn add_image(&self, media: &str, bytes: &[u8]) -> Result<i64> {
        let db = self.db();
        db.execute("INSERT INTO images (media, bytes) VALUES (?1, ?2)", params![media, bytes])?;
        Ok(db.last_insert_rowid())
    }

    pub fn image(&self, id: i64) -> Result<Option<(String, Vec<u8>)>> {
        Ok(self.db().query_row("SELECT media, bytes FROM images WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }
}
