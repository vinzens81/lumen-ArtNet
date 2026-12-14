//! Keeps Lumen's documents, settings and files in one SQLite database and backs it up with `VACUUM INTO`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use lumen_application::backup::{Backup, DatabaseBackups};
use lumen_application::store::{Blob, Kind, Record, Store};
use lumen_application::{AppError, AppResult};
use lumen_domain::time::Instant;
use rusqlite::{params, Connection, OptionalExtension};

/// Schema versions, applied in order; never change one that was released, add a new one.
const MIGRATIONS: &[&str] = &[
    // 1: documents, settings and files
    "CREATE TABLE records (
        kind TEXT NOT NULL,
        id INTEGER NOT NULL,
        owner INTEGER NOT NULL,
        data TEXT NOT NULL,
        PRIMARY KEY (kind, id)
    );
    CREATE INDEX records_owner ON records (kind, owner);
    CREATE TABLE sequences (kind TEXT PRIMARY KEY, last_id INTEGER NOT NULL);
    CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE blobs (key TEXT PRIMARY KEY, content_type TEXT NOT NULL, data BLOB NOT NULL);",
];

fn internal(e: impl std::fmt::Display) -> AppError {
    AppError::Internal(format!("Database error: {e}"))
}

/// The database. One connection, used by one thread at a time; SQLite is fast enough for a lighting desk.
pub struct SqliteStore {
    connection: Mutex<Connection>,
    path: Option<PathBuf>,
}

impl SqliteStore {
    /// Opens (or creates) the database file and brings its schema up to date.
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(internal)?;
        }
        let connection = Connection::open(path).map_err(internal)?;
        connection
            .execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")
            .map_err(internal)?;
        Self::with(connection, Some(path.to_path_buf()))
    }

    /// A database only in memory, for tests and trying things out.
    pub fn in_memory() -> AppResult<Self> {
        Self::with(Connection::open_in_memory().map_err(internal)?, None)
    }

    fn with(connection: Connection, path: Option<PathBuf>) -> AppResult<Self> {
        migrate(&connection)?;
        Ok(Self { connection: Mutex::new(connection), path })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn migrate(connection: &Connection) -> AppResult<()> {
    let version: usize = connection.query_row("PRAGMA user_version", [], |row| row.get(0)).map_err(internal)?;
    if version == 0 {
        let foreign: i64 = connection
            .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'", [], |row| row.get(0))
            .map_err(internal)?;
        if foreign > 0 {
            return Err(AppError::Internal(
                "This database belongs to another program (e.g. the Java version of Lumen) – choose another file; \
                 projects move over with export and import"
                    .into(),
            ));
        }
    }
    if version > MIGRATIONS.len() {
        return Err(AppError::Internal(format!(
            "The database has schema version {version}, this Lumen knows only up to {} – use a newer Lumen",
            MIGRATIONS.len()
        )));
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(version) {
        let script = format!("BEGIN; {sql}; PRAGMA user_version = {}; COMMIT;", index + 1);
        connection.execute_batch(&script).map_err(|e| {
            let _ = connection.execute_batch("ROLLBACK");
            internal(e)
        })?;
        log::info!("Database schema updated to version {}", index + 1);
    }
    Ok(())
}

impl Store for SqliteStore {
    fn insert(&self, kind: Kind, owner: i64, data: &dyn Fn(i64) -> String) -> AppResult<i64> {
        let mut connection = self.connection();
        let tx = connection.transaction().map_err(internal)?;
        let last: Option<i64> = tx
            .query_row("SELECT last_id FROM sequences WHERE kind = ?1", [kind.name()], |row| row.get(0))
            .optional()
            .map_err(internal)?;
        let highest: Option<i64> = tx
            .query_row("SELECT MAX(id) FROM records WHERE kind = ?1", [kind.name()], |row| row.get(0))
            .map_err(internal)?;
        let id = last.unwrap_or(0).max(highest.unwrap_or(0)) + 1;
        tx.execute(
            "INSERT INTO sequences (kind, last_id) VALUES (?1, ?2) ON CONFLICT (kind) DO UPDATE SET last_id = ?2",
            params![kind.name(), id],
        )
        .map_err(internal)?;
        tx.execute(
            "INSERT INTO records (kind, id, owner, data) VALUES (?1, ?2, ?3, ?4)",
            params![kind.name(), id, owner, data(id)],
        )
        .map_err(internal)?;
        tx.commit().map_err(internal)?;
        Ok(id)
    }

    fn put(&self, kind: Kind, id: i64, owner: i64, data: &str) -> AppResult<()> {
        self.connection()
            .execute(
                "INSERT INTO records (kind, id, owner, data) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (kind, id) DO UPDATE SET owner = ?3, data = ?4",
                params![kind.name(), id, owner, data],
            )
            .map_err(internal)?;
        Ok(())
    }

    fn get(&self, kind: Kind, id: i64) -> AppResult<Option<Record>> {
        self.connection()
            .query_row(
                "SELECT id, owner, data FROM records WHERE kind = ?1 AND id = ?2",
                params![kind.name(), id],
                |row| Ok(Record { id: row.get(0)?, owner: row.get(1)?, data: row.get(2)? }),
            )
            .optional()
            .map_err(internal)
    }

    fn list(&self, kind: Kind, owner: Option<i64>) -> AppResult<Vec<Record>> {
        let connection = self.connection();
        let map = |row: &rusqlite::Row<'_>| Ok(Record { id: row.get(0)?, owner: row.get(1)?, data: row.get(2)? });
        let rows = match owner {
            Some(owner) => connection
                .prepare_cached("SELECT id, owner, data FROM records WHERE kind = ?1 AND owner = ?2 ORDER BY id")
                .and_then(|mut s| s.query_map(params![kind.name(), owner], map)?.collect::<Result<Vec<_>, _>>()),
            None => connection
                .prepare_cached("SELECT id, owner, data FROM records WHERE kind = ?1 ORDER BY id")
                .and_then(|mut s| s.query_map(params![kind.name()], map)?.collect::<Result<Vec<_>, _>>()),
        };
        rows.map_err(internal)
    }

    fn delete(&self, kind: Kind, id: i64) -> AppResult<()> {
        self.connection()
            .execute("DELETE FROM records WHERE kind = ?1 AND id = ?2", params![kind.name(), id])
            .map_err(internal)?;
        Ok(())
    }

    fn delete_owned(&self, kind: Kind, owner: i64) -> AppResult<()> {
        self.connection()
            .execute("DELETE FROM records WHERE kind = ?1 AND owner = ?2", params![kind.name(), owner])
            .map_err(internal)?;
        Ok(())
    }

    fn setting(&self, key: &str) -> AppResult<Option<String>> {
        self.connection()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| row.get(0))
            .optional()
            .map_err(internal)
    }

    fn put_setting(&self, key: &str, value: Option<&str>) -> AppResult<()> {
        let connection = self.connection();
        match value {
            Some(value) => connection.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = ?2",
                params![key, value],
            ),
            None => connection.execute("DELETE FROM settings WHERE key = ?1", [key]),
        }
        .map_err(internal)?;
        Ok(())
    }

    fn blob(&self, key: &str) -> AppResult<Option<Blob>> {
        self.connection()
            .query_row("SELECT content_type, data FROM blobs WHERE key = ?1", [key], |row| {
                Ok(Blob { content_type: row.get(0)?, data: row.get(1)? })
            })
            .optional()
            .map_err(internal)
    }

    fn put_blob(&self, key: &str, blob: Option<&Blob>) -> AppResult<()> {
        let connection = self.connection();
        match blob {
            Some(blob) => connection.execute(
                "INSERT INTO blobs (key, content_type, data) VALUES (?1, ?2, ?3)
                 ON CONFLICT (key) DO UPDATE SET content_type = ?2, data = ?3",
                params![key, blob.content_type, blob.data],
            ),
            None => connection.execute("DELETE FROM blobs WHERE key = ?1", [key]),
        }
        .map_err(internal)?;
        Ok(())
    }
}

/// Backs the database up with `VACUUM INTO`, which writes a consistent copy while Lumen keeps running. Only the
/// newest `keep` backups are kept. File names carry the local time.
pub struct SqliteBackups {
    store: std::sync::Arc<SqliteStore>,
    directory: PathBuf,
    keep: usize,
}

impl SqliteBackups {
    pub fn new(store: std::sync::Arc<SqliteStore>, directory: PathBuf, keep: usize) -> Self {
        Self { store, directory, keep: keep.max(1) }
    }

    fn files(&self) -> Vec<(PathBuf, std::fs::Metadata)> {
        let Ok(entries) = std::fs::read_dir(&self.directory) else { return vec![] };
        let mut files: Vec<(PathBuf, std::fs::Metadata)> = entries
            .filter_map(Result::ok)
            .filter(|e| is_backup_name(&e.file_name().to_string_lossy()))
            .filter_map(|e| e.metadata().ok().map(|m| (e.path(), m)))
            .collect();
        // names start with the time, so newest first is by name descending
        files.sort_by_key(|(path, _)| std::cmp::Reverse(order(path)));
        files
    }
}

/// `lumen-20261214-153000-123-show.sqlite` or with a counter, `lumen-20261214-153000-123-2-show.sqlite`. Backups of
/// the Java version (`*.db`) in the same folder are never counted or deleted.
/// Newest last: time stamp, then the counter of backups made in the same millisecond (none = 1).
fn order(path: &Path) -> (String, u32) {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let parts: Vec<&str> = name.trim_start_matches("lumen-").split('-').collect();
    let stamp = parts.iter().take(3).copied().collect::<Vec<_>>().join("-");
    let counter = parts.get(3).and_then(|p| p.parse().ok()).unwrap_or(1);
    (stamp, counter)
}

fn is_backup_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("lumen-").and_then(|r| r.strip_suffix(".sqlite")) else { return false };
    let parts: Vec<&str> = rest.split('-').collect();
    parts.len() >= 4
        && parts[0].len() == 8
        && parts[1].len() == 6
        && parts[2].len() == 3
        && parts[..3].iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
        && parts[3..].iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
}

fn backup_of(path: &Path, metadata: &std::fs::Metadata) -> Backup {
    let created = metadata.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    Backup {
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        created_at: Instant::from_millis(created.map(|d| d.as_millis() as i64).unwrap_or(0)),
        size_bytes: metadata.len(),
    }
}

impl DatabaseBackups for SqliteBackups {
    fn create(&self, reason: &str) -> AppResult<Backup> {
        let reason: String = reason
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '-' })
            .collect();
        let reason = reason.trim_matches('-');
        let reason = if reason.is_empty() { "manual" } else { reason };
        std::fs::create_dir_all(&self.directory).map_err(internal)?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
        // backups of the same millisecond are numbered, whatever their reason, so their order stays clear
        let same_time = std::fs::read_dir(&self.directory)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("lumen-{stamp}-")))
                    .count()
            })
            .unwrap_or(0);
        let file = if same_time == 0 {
            self.directory.join(format!("lumen-{stamp}-{reason}.sqlite"))
        } else {
            self.directory.join(format!("lumen-{stamp}-{}-{reason}.sqlite", same_time + 1))
        };
        self.store
            .connection()
            .execute("VACUUM INTO ?1", [file.to_string_lossy().as_ref()])
            .map_err(internal)?;
        for (old, _) in self.files().into_iter().skip(self.keep) {
            if let Err(e) = std::fs::remove_file(&old) {
                log::warn!("Old backup {} could not be removed: {e}", old.display());
            }
        }
        let metadata = std::fs::metadata(&file).map_err(internal)?;
        Ok(backup_of(&file, &metadata))
    }

    fn list(&self) -> AppResult<Vec<Backup>> {
        Ok(self.files().iter().map(|(p, m)| backup_of(p, m)).collect())
    }

    fn location(&self) -> String {
        std::path::absolute(&self.directory).unwrap_or_else(|_| self.directory.clone()).display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn documents_settings_and_files() {
        let store = SqliteStore::in_memory().unwrap();
        let id = store.insert(Kind::Fixture, 7, &|id| format!("{{\"id\":{id}}}")).unwrap();
        assert_eq!(id, 1);
        assert_eq!(store.insert(Kind::Fixture, 8, &|id| id.to_string()).unwrap(), 2);
        assert_eq!(store.insert(Kind::Group, 7, &|id| id.to_string()).unwrap(), 1);
        assert_eq!(store.get(Kind::Fixture, 1).unwrap().unwrap().data, "{\"id\":1}");
        assert_eq!(store.list(Kind::Fixture, Some(7)).unwrap().len(), 1);
        assert_eq!(store.list(Kind::Fixture, None).unwrap().len(), 2);
        store.delete(Kind::Fixture, 2).unwrap();
        // ids are not reused
        assert_eq!(store.insert(Kind::Fixture, 8, &|id| id.to_string()).unwrap(), 3);
        store.delete_owned(Kind::Fixture, 8).unwrap();
        assert_eq!(store.list(Kind::Fixture, None).unwrap().len(), 1);
        store.put(Kind::Faders, 7, 7, "[]").unwrap();
        store.put(Kind::Faders, 7, 7, "[1]").unwrap();
        assert_eq!(store.get(Kind::Faders, 7).unwrap().unwrap().data, "[1]");

        store.put_setting("a", Some("1")).unwrap();
        assert_eq!(store.setting("a").unwrap().as_deref(), Some("1"));
        store.put_setting("a", None).unwrap();
        assert_eq!(store.setting("a").unwrap(), None);

        let blob = Blob { content_type: "image/png".into(), data: vec![1, 2, 3] };
        store.put_blob("plan", Some(&blob)).unwrap();
        assert_eq!(store.blob("plan").unwrap(), Some(blob));
    }

    #[test]
    fn backups_keep_only_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteStore::open(&dir.path().join("lumen.sqlite")).unwrap());
        store.put_setting("x", Some("y")).unwrap();
        let backups = SqliteBackups::new(store, dir.path().join("backups"), 2);
        for reason in ["one", "two", "three"] {
            backups.create(reason).unwrap();
        }
        let list = backups.list().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].name.ends_with("-three.sqlite"), "{}", list[0].name);
        let copy = SqliteStore::open(&dir.path().join("backups").join(&list[0].name)).unwrap();
        assert_eq!(copy.setting("x").unwrap().as_deref(), Some("y"));
    }

    #[test]
    fn foreign_databases_are_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lumen.db");
        Connection::open(&file).unwrap().execute_batch("CREATE TABLE flyway_schema_history (id INTEGER)").unwrap();
        let error = SqliteStore::open(&file).err().unwrap();
        assert!(error.message().contains("another program"), "{}", error.message());
        let tables: i64 = Connection::open(&file)
            .unwrap()
            .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tables, 1);
    }

    #[test]
    fn backup_names() {
        assert!(is_backup_name("lumen-20261214-153000-123-show.sqlite"));
        assert!(is_backup_name("lumen-20261214-153000-123-2-project-change.sqlite"));
        assert!(!is_backup_name("lumen.sqlite"));
        assert!(!is_backup_name("lumen-20261214-153000-123-show.db"), "backups of the Java version stay");
    }
}
