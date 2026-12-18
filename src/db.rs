//! SQLite storage: the shared tunes, the reports about them and the admins'
//! sessions.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::auth::User;

const DAY: i64 = 24 * 3600;

/// A tune nobody has opened for this long is deleted.
pub const UNUSED_DAYS: i64 = 365;
/// A hidden tune is kept this long, for an admin to look at.
pub const HIDDEN_DAYS: i64 = 90;
/// How long a tune is marked with who sent it (a keyed hash, see spam.rs), so
/// a wave of spam can be removed at once.
pub const SENDER_DAYS: i64 = 7;
/// How long an admin stays signed in.
pub const SESSION_SECONDS: i64 = 30 * DAY;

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
             number INTEGER PRIMARY KEY,          -- the search table's rowid
             id TEXT NOT NULL UNIQUE,
             tune TEXT NOT NULL,                  -- JSON, see tune.rs
             hash TEXT NOT NULL UNIQUE,           -- SHA-256 of tune
             delete_key_hash TEXT NOT NULL,       -- SHA-256 of the key the sharer got
             sender TEXT,                         -- keyed hash, for SENDER_DAYS
             listed INTEGER NOT NULL,             -- the pilot wants it to be found
             featured_at INTEGER,                 -- chosen as a pro pilot tune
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
         CREATE TABLE IF NOT EXISTS sessions (
             token_hash TEXT PRIMARY KEY,
             user_id INTEGER NOT NULL,            -- on GitHub
             login TEXT NOT NULL,
             expires_at INTEGER NOT NULL
         );
         -- Every tune, also those that aren't listed, for the admins.
         CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5 (
             model, pilot, parts, prefix = '1 2 3'
         );
         CREATE TRIGGER IF NOT EXISTS tune_deleted AFTER DELETE ON tunes BEGIN
             DELETE FROM search WHERE rowid = old.number;
         END;
         CREATE INDEX IF NOT EXISTS tunes_by_creation ON tunes(created_at);
         CREATE INDEX IF NOT EXISTS tunes_by_sender ON tunes(sender);
         CREATE INDEX IF NOT EXISTS tunes_featured ON tunes(featured_at) WHERE featured_at IS NOT NULL;",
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
    pub listed: bool,
    pub featured: bool,
}

const SELECT: &str = "SELECT id, tune, delete_key_hash, sender, hidden, reviewed, created_at,
    (SELECT COUNT(*) FROM reports WHERE tune_id = id) AS reports,
    (SELECT COALESCE(GROUP_CONCAT(DISTINCT reason), '') FROM reports WHERE tune_id = id) AS reasons,
    listed, featured_at IS NOT NULL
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
        listed: row.get(9)?,
        featured: row.get(10)?,
    })
}

pub struct NewTune<'a> {
    pub id: &'a str,
    pub tune: &'a str,
    pub hash: &'a str,
    pub delete_key_hash: &'a str,
    pub sender: &'a str,
    pub listed: bool,
    /// What the search looks at: model, pilot and everything else.
    pub search: [&'a str; 3],
}

pub fn insert(conn: &Connection, new: &NewTune) -> rusqlite::Result<()> {
    let transaction = conn.unchecked_transaction()?;
    conn.execute(
        "INSERT INTO tunes (id, tune, hash, delete_key_hash, sender, listed, created_at, last_viewed)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        params![
            new.id,
            new.tune,
            new.hash,
            new.delete_key_hash,
            new.sender,
            new.listed,
            now()
        ],
    )?;
    let [model, pilot, parts] = new.search;
    conn.execute(
        "INSERT INTO search (rowid, model, pilot, parts) VALUES (?1, ?2, ?3, ?4)",
        params![conn.last_insert_rowid(), model, pilot, parts],
    )?;
    transaction.commit()
}

/// What someone typed, as an FTS5 query: every word has to be in the tune, at
/// least as the beginning of one. None if there is no word in it.
pub fn search_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(8)
        // Only letters and digits, so nothing can end the quotes.
        .map(|word| format!("\"{}\"*", word.chars().take(40).collect::<String>()))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// Tunes that match, the best first. Visitors only find listed tunes that
/// nobody has reported, unless an admin found them fine.
pub fn search(conn: &Connection, query: &str, everything: bool, limit: i64) -> rusqlite::Result<Vec<Shared>> {
    // The model counts most, then the pilot.
    conn.prepare(&format!(
        "{SELECT} JOIN search ON search.rowid = number WHERE search MATCH ?1
         AND (?2 OR (listed AND NOT hidden AND (reviewed OR NOT EXISTS (SELECT 1 FROM reports WHERE tune_id = id))))
         ORDER BY featured_at IS NULL, bm25(search, 10, 5, 1), created_at DESC LIMIT ?3"
    ))?
    .query_map(params![query, everything, limit], shared)?
    .collect()
}

/// The pro pilot tunes, the latest choice first.
pub fn featured(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<Shared>> {
    conn.prepare(&format!(
        "{SELECT} WHERE featured_at IS NOT NULL AND NOT hidden ORDER BY featured_at DESC, number DESC LIMIT ?1"
    ))?
    .query_map([limit], shared)?
    .collect()
}

/// Puts a tune on the start page or takes it off. That also approves it, so
/// reports can't remove it. Only for tunes that are listed and not hidden.
pub fn set_featured(conn: &Connection, id: &str, featured: bool) -> rusqlite::Result<usize> {
    if featured {
        conn.execute(
            "UPDATE tunes SET featured_at = ?2, reviewed = 1 WHERE id = ?1 AND listed AND NOT hidden",
            params![id, now()],
        )
    } else {
        conn.execute("UPDATE tunes SET featured_at = NULL WHERE id = ?1", [id])
    }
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
pub fn set_hidden(conn: &Connection, id: &str, hidden: bool) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE tunes SET hidden = ?2, reviewed = NOT ?2, last_viewed = ?3,
             featured_at = CASE WHEN ?2 THEN NULL ELSE featured_at END WHERE id = ?1",
        params![id, hidden, now()],
    )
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

pub fn create_session(conn: &Connection, token_hash: &str, user: &User) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO sessions (token_hash, user_id, login, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![token_hash, user.id, user.login, now() + SESSION_SECONDS],
    )?;
    Ok(())
}

pub fn session(conn: &Connection, token_hash: &str) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        "SELECT user_id, login FROM sessions WHERE token_hash = ?1 AND expires_at > ?2",
        params![token_hash, now()],
        |row| {
            Ok(User {
                id: row.get(0)?,
                login: row.get(1)?,
            })
        },
    )
    .optional()
}

pub fn delete_session(conn: &Connection, token_hash: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [token_hash])?;
    Ok(())
}

/// Deletes tunes nobody opens any more (but no pro pilot tunes) and old hidden
/// ones, and forgets senders and expired sessions.
pub fn cleanup(conn: &Connection) -> rusqlite::Result<usize> {
    let now = now();
    let deleted = conn.execute(
        "DELETE FROM tunes WHERE (last_viewed < ?1 AND featured_at IS NULL) OR (hidden AND last_viewed < ?2)",
        [now - UNUSED_DAYS * DAY, now - HIDDEN_DAYS * DAY],
    )?;
    conn.execute(
        "UPDATE tunes SET sender = NULL WHERE sender IS NOT NULL AND created_at < ?1",
        [now - SENDER_DAYS * DAY],
    )?;
    conn.execute("DELETE FROM sessions WHERE expires_at <= ?1", [now])?;
    Ok(deleted)
}
