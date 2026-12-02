use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use perilune_config::{HistoryConfig, Paths, verify_private_file};
use rusqlite::functions::FunctionFlags;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior, params,
};

use crate::{Entry, Error, NewEntry, RecordOutcome, Result, should_save};

/// Bumped whenever the schema changes; [`HistoryStore::open`] migrates older databases.
const SCHEMA_VERSION: i64 = 1;
/// Several shells record at once, so writers wait for each other instead of failing.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a shell setting up a new database waits before trying again.
const SETUP_RETRY: Duration = Duration::from_millis(20);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    command TEXT NOT NULL,
    cwd BLOB NOT NULL,
    started_at INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    exit_code INTEGER,
    session TEXT,
    host TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS entries_by_recency ON entries (started_at);
CREATE INDEX IF NOT EXISTS entries_by_command ON entries (command, started_at);
CREATE INDEX IF NOT EXISTS entries_by_session ON entries (session);
";

const COLUMNS: &str =
    "e.id, e.command, e.cwd, e.started_at, e.duration_ms, e.exit_code, e.session, e.host";

/// Keeps only the newest run of each command.
const LATEST_OF_ITS_COMMAND: &str = "e.id = (
    SELECT latest.id FROM entries latest WHERE latest.command = e.command
    ORDER BY latest.started_at DESC, latest.id DESC LIMIT 1
)";

pub struct HistoryStore {
    conn: Connection,
}

impl HistoryStore {
    /// Opens the history database in Perilune's data directory, creating that directory
    /// privately when needed.
    pub fn open_in(paths: &Paths) -> Result<Self> {
        paths.private_data_dir()?;
        Self::open(&paths.history_db())
    }

    /// Opens or creates the database at `path`. A new file is created with mode 0600; an
    /// existing one is refused unless it is ours and nobody else can write it.
    pub fn open(path: &Path) -> Result<Self> {
        create_private_file(path)?;
        verify_private_file(path)?;
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.create_scalar_function(
            "fold_case",
            1,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| Ok(ctx.get::<String>(0)?.to_lowercase()),
        )?;
        // Shells meeting a new database at once, as a layout's panes can, find it busy at
        // once, without the busy timeout's wait, so setting it up is tried again a while.
        let deadline = Instant::now() + BUSY_TIMEOUT;
        loop {
            // SQLite's own wait counts against the same deadline, so the whole stays in it.
            conn.busy_timeout(deadline.saturating_duration_since(Instant::now()))?;
            match set_up(&conn, path) {
                Err(Error::Database(err)) if is_busy(&err) && Instant::now() < deadline => {
                    std::thread::sleep(SETUP_RETRY);
                }
                done => {
                    conn.busy_timeout(BUSY_TIMEOUT)?;
                    return done.map(|()| Self { conn });
                }
            }
        }
    }

    /// Saves `entry` unless [`should_save`] rejects it, then drops the oldest entries
    /// beyond `config.max_entries`.
    pub fn record(&self, entry: &NewEntry, config: &HistoryConfig) -> Result<RecordOutcome> {
        if let Err(reason) = should_save(&entry.command, config) {
            return Ok(RecordOutcome::Skipped(reason));
        }
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO entries (command, cwd, started_at, duration_ms, exit_code, session, host)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                entry.command,
                entry.cwd.as_os_str().as_bytes(),
                entry.started_at,
                entry.duration_ms,
                entry.exit_code,
                entry.session,
                entry.host,
            ],
        )?;
        tx.execute(
            "DELETE FROM entries
             WHERE id <= (SELECT id FROM entries ORDER BY id DESC LIMIT 1 OFFSET ?1)",
            [sql_count(config.max_entries)],
        )?;
        tx.commit()?;
        Ok(RecordOutcome::Saved)
    }

    /// One entry per distinct command, most recently started first, each carrying the
    /// directory, exit code and duration of its latest run.
    pub fn recent_unique(&self, limit: usize) -> Result<Vec<Entry>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM entries e WHERE {LATEST_OF_ITS_COMMAND}
             ORDER BY e.started_at DESC, e.id DESC LIMIT ?1"
        );
        self.query(&sql, params![sql_count(limit)])
    }

    /// Like [`Self::recent_unique`], restricted to commands containing `query` in any case.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Entry>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM entries e
             WHERE instr(fold_case(e.command), ?1) > 0 AND {LATEST_OF_ITS_COMMAND}
             ORDER BY e.started_at DESC, e.id DESC LIMIT ?2"
        );
        self.query(&sql, params![query.to_lowercase(), sql_count(limit)])
    }

    /// Removes the entry and every other run of the same command, since listings show one
    /// row per command and an older copy would otherwise take its place. Returns how many
    /// entries were removed.
    pub fn delete(&self, id: i64) -> Result<usize> {
        let removed = self.conn.execute(
            "DELETE FROM entries WHERE command = (SELECT command FROM entries WHERE id = ?1)",
            [id],
        )?;
        self.flush_deleted()?;
        Ok(removed)
    }

    /// Removes the most recently recorded command, in `session` when given, along with every
    /// earlier run of it, and returns it.
    pub fn forget_last(&self, session: Option<&str>) -> Result<Option<Entry>> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let last = tx
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM entries e
                     WHERE ?1 IS NULL OR e.session = ?1 ORDER BY e.id DESC LIMIT 1"
                ),
                [session],
                entry_from_row,
            )
            .optional()?;
        if let Some(entry) = &last {
            tx.execute("DELETE FROM entries WHERE command = ?1", [&entry.command])?;
        }
        tx.commit()?;
        self.flush_deleted()?;
        Ok(last)
    }

    /// `secure_delete` zeroes removed rows in the database file, but the write-ahead log still
    /// holds the pages that contained them until it is checkpointed and truncated.
    fn flush_deleted(&self) -> Result<()> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    fn query(&self, sql: &str, params: impl rusqlite::Params) -> Result<Vec<Entry>> {
        let mut statement = self.conn.prepare_cached(sql)?;
        let entries = statement
            .query_map(params, entry_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(entries)
    }
}

fn create_private_file(path: &Path) -> Result<()> {
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(source) => Err(Error::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// The journal and the tables, as a new database needs them and an existing one keeps them.
fn set_up(conn: &Connection, path: &Path) -> Result<()> {
    // Some network filesystems cannot do WAL; the rollback journal SQLite keeps instead
    // is just as correct, only slower under contention.
    conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "secure_delete", true)?;
    migrate(conn, path)
}

/// Another connection holds the database. A locked one is this connection's own doing,
/// which waiting would not change.
fn is_busy(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == rusqlite::ErrorCode::DatabaseBusy
    )
}

fn migrate(conn: &Connection, path: &Path) -> Result<()> {
    if schema_version(conn)? == SCHEMA_VERSION {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    match schema_version(&tx)? {
        0 => {
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        SCHEMA_VERSION => {}
        found => {
            return Err(Error::NewerSchema {
                path: path.to_path_buf(),
                found,
                supported: SCHEMA_VERSION,
            });
        }
    }
    tx.commit()?;
    Ok(())
}

fn schema_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

fn entry_from_row(row: &Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        command: row.get(1)?,
        cwd: PathBuf::from(OsString::from_vec(row.get(2)?)),
        started_at: row.get(3)?,
        duration_ms: row.get(4)?,
        exit_code: row.get(5)?,
        session: row.get(6)?,
        host: row.get(7)?,
    })
}

fn sql_count(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}
