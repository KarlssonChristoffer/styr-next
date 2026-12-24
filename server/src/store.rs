//! Threads and what was said in them, in one SQLite file.
use crate::model::{Body, Image, Item, Thread};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashSet;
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
             CREATE TABLE IF NOT EXISTS trusted (folder TEXT PRIMARY KEY);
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
        Self::insert_item(&self.db(), thread, item)
    }

    fn insert_item(db: &Connection, thread: &str, item: &mut Item) -> Result<()> {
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

    /// The newest text in each thread that holds these words, given in small letters, as (thread, text).
    pub fn search(&self, words: &str) -> Result<Vec<(String, String)>> {
        let db = self.db();
        // Compared here and not by SQLite, which only knows that A and a are the same letter, not Å and å.
        let mut q =
            db.prepare_cached("SELECT thread, data ->> 'text' FROM items WHERE data ->> 'kind' IN ('user', 'text') ORDER BY id DESC")?;
        let mut rows = q.query([])?;
        let mut found = vec![];
        let mut seen = HashSet::new();
        while let Some(row) = rows.next()? {
            let (thread, text): (String, String) = (row.get(0)?, row.get(1)?);
            if !seen.contains(&thread) && text.to_lowercase().contains(words) {
                seen.insert(thread.clone());
                found.push((thread, text));
            }
        }
        Ok(found)
    }

    /// Messages in a thread that the agent never read.
    pub fn unsent(&self, thread: &str) -> Result<usize> {
        let count = "SELECT COUNT(*) FROM items WHERE thread = ?1 AND data ->> 'kind' = 'user' AND data ->> 'status' = 'failed'";
        Ok(self.db().prepare_cached(count)?.query_row([thread], |r| r.get::<_, i64>(0))? as usize)
    }

    /// Takes in a message with its pictures, all of it or nothing. False when it is here already: the window sent it twice.
    pub fn take_message(&self, thread: &str, item: &mut Item, pictures: &[Image]) -> Result<bool> {
        let mut db = self.db();
        let all = db.transaction()?;
        let Body::User { uuid, images, .. } = &mut item.body else { return Ok(false) };
        if all.execute("INSERT OR IGNORE INTO sent (uuid, thread) VALUES (?1, ?2)", params![*uuid, thread])? == 0 {
            return Ok(false);
        }
        for p in pictures {
            images.push(Self::insert_image(&all, &p.media, &p.bytes)?);
        }
        Self::insert_item(&all, thread, item)?;
        all.commit()?;
        Ok(true)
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
