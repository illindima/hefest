//! Hefest's database: for each folder, the layout it was left with. One SQLite file (WAL,
//! so reads never wait for a write), migrated with `PRAGMA user_version`.
//!
//! A session is a folder (a repository or one of its worktrees) and its layout, stored as
//! opaque JSON: this crate does not know the UI's types.

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

pub use rusqlite::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub i64);

/// What a session restores.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionState {
    /// The layout (tabs, panes, files), as the UI serialized it.
    pub layout: Option<String>,
    pub branch: Option<String>,
}

/// Seconds since the Unix epoch.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Schema changes, in order; `user_version` counts the ones applied. Never edit or remove
/// one: databases out there have run them. (The agents, transcript and workflow_runs
/// tables are left from features since removed, and unused.)
const MIGRATIONS: &[&str] = &[
    // 1: sessions, agents, transcripts and their full-text index.
    "CREATE TABLE sessions (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        workspace TEXT NOT NULL,
        branch TEXT,
        created INTEGER NOT NULL,
        updated INTEGER NOT NULL,
        archived INTEGER NOT NULL DEFAULT 0,
        parent INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
        layout TEXT,
        extra TEXT
    );
    CREATE INDEX sessions_workspace ON sessions(workspace, updated);
    CREATE TABLE agents (
        session INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        pane INTEGER NOT NULL,
        name TEXT NOT NULL,
        agent_session TEXT,
        fork INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (session, pane)
    );
    CREATE TABLE transcript (
        id INTEGER PRIMARY KEY,
        session INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        pane INTEGER NOT NULL,
        role TEXT NOT NULL,
        text TEXT NOT NULL,
        at INTEGER NOT NULL
    );
    CREATE INDEX transcript_pane ON transcript(session, pane, id);
    CREATE VIRTUAL TABLE transcript_fts USING fts5(
        text, content='transcript', content_rowid='id', tokenize='unicode61'
    );
    CREATE TRIGGER transcript_ai AFTER INSERT ON transcript BEGIN
        INSERT INTO transcript_fts(rowid, text) VALUES (new.id, new.text);
    END;
    CREATE TRIGGER transcript_ad AFTER DELETE ON transcript BEGIN
        INSERT INTO transcript_fts(transcript_fts, rowid, text) VALUES ('delete', old.id, old.text);
    END;",
    // 2: workflow runs (their steps as a JSON summary).
    "CREATE TABLE workflow_runs (
        id INTEGER PRIMARY KEY,
        session INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
        workspace TEXT NOT NULL,
        workflow TEXT NOT NULL,
        name TEXT NOT NULL,
        input TEXT NOT NULL,
        status TEXT NOT NULL,
        started INTEGER NOT NULL,
        ended INTEGER,
        cost REAL NOT NULL DEFAULT 0,
        steps TEXT NOT NULL DEFAULT '[]'
    );
    CREATE INDEX workflow_runs_started ON workflow_runs(started);",
];

#[derive(Debug)]
pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    /// Opens (creating and migrating) the database at `path`.
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version.max(0) as usize) {
            conn.execute_batch(&format!("BEGIN; {sql}; COMMIT;"))?;
            conn.pragma_update(None, "user_version", i as i64 + 1)?;
        }
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        f(&conn)
    }

    pub fn create_session(&self, name: &str, workspace: &Path) -> Result<SessionId> {
        let t = now();
        self.with(|c| {
            c.execute(
                "INSERT INTO sessions (name, workspace, created, updated) VALUES (?1, ?2, ?3, ?3)",
                params![name, path_str(workspace), t],
            )?;
            Ok(SessionId(c.last_insert_rowid()))
        })
    }

    /// The most recently used session of `workspace` that is not archived.
    pub fn latest_for(&self, workspace: &Path) -> Result<Option<SessionId>> {
        self.with(|c| {
            c.query_row(
                "SELECT id FROM sessions WHERE workspace = ?1 AND archived = 0
                 ORDER BY updated DESC, id DESC LIMIT 1",
                [path_str(workspace)],
                |r| r.get(0).map(SessionId),
            )
            .optional()
        })
    }

    /// Marks the session as just used (it sorts first).
    pub fn touch(&self, id: SessionId) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE sessions SET updated = ?2 WHERE id = ?1",
                params![id.0, now()],
            )
            .map(drop)
        })
    }

    pub fn save_state(&self, id: SessionId, state: &SessionState) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE sessions SET layout = ?2, branch = COALESCE(?3, branch), updated = ?4
                 WHERE id = ?1",
                params![id.0, state.layout, state.branch, now()],
            )
            .map(drop)
        })
    }

    pub fn load_state(&self, id: SessionId) -> Result<Option<SessionState>> {
        self.with(|c| {
            c.query_row(
                "SELECT layout, branch FROM sessions WHERE id = ?1",
                [id.0],
                |r| {
                    Ok(SessionState {
                        layout: r.get(0)?,
                        branch: r.get(1)?,
                    })
                },
            )
            .optional()
        })
    }
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_folder_keeps_its_latest_layout() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.latest_for(Path::new("/w")).unwrap(), None);
        let a = s.create_session("w", Path::new("/w")).unwrap();
        let other = s.create_session("x", Path::new("/x")).unwrap();
        assert_eq!(s.latest_for(Path::new("/w")).unwrap(), Some(a));
        assert_eq!(s.latest_for(Path::new("/x")).unwrap(), Some(other));

        let state = SessionState {
            layout: Some("{}".into()),
            branch: Some("main".into()),
        };
        s.save_state(a, &state).unwrap();
        assert_eq!(s.load_state(a).unwrap(), Some(state));
        // A save without a branch keeps the known one.
        s.save_state(
            a,
            &SessionState {
                layout: None,
                branch: None,
            },
        )
        .unwrap();
        assert_eq!(
            s.load_state(a).unwrap().unwrap().branch.as_deref(),
            Some("main")
        );
        s.touch(a).unwrap();
        assert_eq!(s.load_state(SessionId(99)).unwrap(), None);
    }

    #[test]
    fn file_database_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hefest.db");
        let id = {
            let s = Store::open(&path).unwrap();
            s.create_session("kept", Path::new("/w")).unwrap()
        };
        let s = Store::open(&path).unwrap();
        assert_eq!(s.latest_for(Path::new("/w")).unwrap(), Some(id));
        let mode: String = s
            .with(|c| c.query_row("PRAGMA journal_mode", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(mode, "wal");
    }
}
