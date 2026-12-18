//! SQLite storage: the shared tunes and the reports about them.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};

const DAY: i64 = 24 * 3600;

/// A tune nobody has opened for this long is deleted.
pub const UNUSED_DAYS: i64 = 365;
/// A hidden tune is kept this long, for an admin to look at.
pub const HIDDEN_DAYS: i64 = 90;
/// How long a tune is marked with who sent it (a keyed hash, see spam.rs), so
/// a wave of spam can be removed at once.
pub const SENDER_DAYS: i64 = 7;

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A random string of `len` characters from [0-9A-Za-z].
pub fn random_token(len: usize) -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    (0..len)
        .map(|_| {
            // Rejection sampling keeps the distribution uniform.
            loop {
                let b = rand::random::<u8>();
                if b < 248 {
                    return ALPHABET[(b % 62) as usize] as char;
                }
            }
        })
        .collect()
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         CREATE TABLE IF NOT EXISTS settings (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS tunes (
             id TEXT PRIMARY KEY,
             tune TEXT NOT NULL,                  -- JSON, see tune.rs
             hash TEXT NOT NULL UNIQUE,           -- SHA-256 of tune
             delete_key_hash TEXT NOT NULL,       -- SHA-256 of the key the sharer got
             sender TEXT,                         -- keyed hash, for SENDER_DAYS
             hidden INTEGER NOT NULL DEFAULT 0,
             reviewed INTEGER NOT NULL DEFAULT 0, -- an admin found it fine: reports don't hide it
             created_at INTEGER NOT NULL,
             last_viewed INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS reports (
             tune_id TEXT NOT NULL REFERENCES tunes(id) ON DELETE CASCADE,
             reporter TEXT NOT NULL,              -- keyed hash, different for every tune
             reason TEXT NOT NULL,
             created_at INTEGER NOT NULL,
             PRIMARY KEY (tune_id, reporter)
         );
         CREATE INDEX IF NOT EXISTS tunes_by_creation ON tunes(created_at);
         CREATE INDEX IF NOT EXISTS tunes_by_sender ON tunes(sender);",
    )?;
    Ok(conn)
}

/// The server's secret for signatures and keyed hashes, made on first use.
pub fn secret(conn: &Connection) -> rusqlite::Result<String> {
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value) VALUES ('secret', ?1)",
        [random_token(43)],
    )?;
    conn.query_row("SELECT value FROM settings WHERE key = 'secret'", [], |r| r.get(0))
}

pub struct Shared {
    pub id: String,
    pub tune: String,
    pub delete_key_hash: String,
    pub sender: Option<String>,
    pub hidden: bool,
    pub reviewed: bool,
    pub created_at: i64,
    pub reports: i64,
    pub reasons: String,
}

const SELECT: &str = "SELECT id, tune, delete_key_hash, sender, hidden, reviewed, created_at,
    (SELECT COUNT(*) FROM reports WHERE tune_id = id) AS reports,
    (SELECT COALESCE(GROUP_CONCAT(DISTINCT reason), '') FROM reports WHERE tune_id = id) AS reasons
    FROM tunes";

fn shared(row: &Row) -> rusqlite::Result<Shared> {
    Ok(Shared {
        id: row.get(0)?,
        tune: row.get(1)?,
        delete_key_hash: row.get(2)?,
        sender: row.get(3)?,
        hidden: row.get(4)?,
        reviewed: row.get(5)?,
        created_at: row.get(6)?,
        reports: row.get(7)?,
        reasons: row.get(8)?,
    })
}

pub fn insert(
    conn: &Connection,
    id: &str,
    tune: &str,
    hash: &str,
    delete_key_hash: &str,
    sender: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO tunes (id, tune, hash, delete_key_hash, sender, created_at, last_viewed)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![id, tune, hash, delete_key_hash, sender, now()],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Option<Shared>> {
    conn.query_row(&format!("{SELECT} WHERE id = ?1"), [id], shared)
        .optional()
}

pub fn get_by_hash(conn: &Connection, hash: &str) -> rusqlite::Result<Option<Shared>> {
    conn.query_row(&format!("{SELECT} WHERE hash = ?1"), [hash], shared)
        .optional()
}

/// Notes that a tune was opened. Written at most once a day per tune.
pub fn touch(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE tunes SET last_viewed = ?1 WHERE id = ?2 AND last_viewed < ?1 - ?3",
        params![now(), id, DAY],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM tunes WHERE id = ?1", [id])? > 0)
}

/// Deletes everything a sender shared (within SENDER_DAYS).
pub fn delete_from_sender(conn: &Connection, sender: &str) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM tunes WHERE sender = ?1", [sender])
}

/// An admin's decision about a tune.
pub fn set_hidden(conn: &Connection, id: &str, hidden: bool) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE tunes SET hidden = ?2, reviewed = NOT ?2, last_viewed = ?3 WHERE id = ?1",
        params![id, hidden, now()],
    )?;
    Ok(changed > 0)
}

/// Files a report, one per visitor and tune. Hides the tune once `hide_at`
/// visitors have reported it, unless an admin found it fine; true if it did.
pub fn report(conn: &Connection, id: &str, reporter: &str, reason: &str, hide_at: i64) -> rusqlite::Result<bool> {
    conn.execute(
        "INSERT OR IGNORE INTO reports (tune_id, reporter, reason, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![id, reporter, reason, now()],
    )?;
    let hidden = conn.execute(
        "UPDATE tunes SET hidden = 1, last_viewed = ?3 WHERE id = ?1 AND hidden = 0 AND reviewed = 0
         AND (SELECT COUNT(*) FROM reports WHERE tune_id = ?1) >= ?2",
        params![id, hide_at, now()],
    )?;
    Ok(hidden > 0)
}

/// For the admin page: undecided reported tunes first, then the newest.
pub fn list(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<Shared>> {
    conn.prepare(&format!(
        "{SELECT} ORDER BY (reports > 0 AND reviewed = 0) DESC, created_at DESC LIMIT ?1"
    ))?
    .query_map([limit], shared)?
    .collect()
}

pub struct Totals {
    pub tunes: i64,
    pub hidden: i64,
    pub reported: i64,
    pub last_day: i64,
}

pub fn totals(conn: &Connection) -> rusqlite::Result<Totals> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(hidden), 0),
             COALESCE(SUM(reviewed = 0 AND EXISTS (SELECT 1 FROM reports WHERE tune_id = id)), 0),
             COALESCE(SUM(created_at > ?1), 0) FROM tunes",
        [now() - DAY],
        |row| {
            Ok(Totals {
                tunes: row.get(0)?,
                hidden: row.get(1)?,
                reported: row.get(2)?,
                last_day: row.get(3)?,
            })
        },
    )
}

/// Deletes tunes nobody opens any more and old hidden ones, and forgets senders.
pub fn cleanup(conn: &Connection) -> rusqlite::Result<usize> {
    let now = now();
    let deleted = conn.execute(
        "DELETE FROM tunes WHERE last_viewed < ?1 OR (hidden AND last_viewed < ?2)",
        [now - UNUSED_DAYS * DAY, now - HIDDEN_DAYS * DAY],
    )?;
    conn.execute(
        "UPDATE tunes SET sender = NULL WHERE sender IS NOT NULL AND created_at < ?1",
        [now - SENDER_DAYS * DAY],
    )?;
    Ok(deleted)
}
