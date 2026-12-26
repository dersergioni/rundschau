//! The copies of the database: one a day and one before a change of its
//! schema, the last few kept.

use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::{App, now, store};

/// Seconds between two copies.
const EVERY: i64 = 24 * 60 * 60;
/// So many copies are kept.
const KEPT: usize = 7;
/// The server looks this often whether a copy is due.
const LOOK_EVERY: Duration = Duration::from_secs(10 * 60);

/// The folder of the copies. A copy is a database file of its own, named by
/// the time it was made at, in Unix seconds.
#[derive(Clone)]
pub struct Backups {
    database: PathBuf,
    dir: PathBuf,
}

impl Backups {
    pub fn new(database: impl Into<PathBuf>, dir: impl Into<PathBuf>) -> Backups {
        Backups {
            database: database.into(),
            dir: dir.into(),
        }
    }

    /// The times of the copies, the oldest first.
    fn times(&self) -> Vec<i64> {
        let Ok(files) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut times = Vec::new();
        for file in files {
            let Ok(file) = file else { continue };
            if let Some(time) = time_of(&file.file_name()) {
                times.push(time);
            }
        }
        times.sort_unstable();
        times
    }

    /// When the last copy was made.
    pub fn last(&self) -> Option<i64> {
        self.times().last().copied()
    }

    fn file(&self, time: i64) -> PathBuf {
        self.dir.join(format!("{time}.db"))
    }

    /// Makes a copy when the last one is a day old.
    pub async fn copy_if_due(&self, now: i64) -> Result<(), String> {
        if self.last().is_some_and(|last| now - last < EVERY) {
            return Ok(());
        }
        // The thread that copies needs paths of its own.
        let backups = self.clone();
        match tokio::task::spawn_blocking(move || backups.copy(now)).await {
            Ok(copied) => copied,
            // The thread that copies has panicked.
            Err(e) => Err(e.to_string()),
        }
    }

    /// Makes a copy when the database has an older schema than the given
    /// one, before the store opens and changes it: the owner who goes back
    /// to the version before takes it. Gives the file of the copy.
    pub fn before_update(&self, schema: u32, now: i64) -> Result<Option<PathBuf>, String> {
        if !self.database.exists() {
            return Ok(None);
        }
        let version = store::schema_of(&self.open_read_only()?).map_err(|e| e.to_string())?;
        if version == 0 || version >= schema {
            return Ok(None);
        }
        self.copy(now)?;
        Ok(Some(self.file(now)))
    }

    /// A connection that reads the database beside the store's, so that
    /// the store goes on while a copy is made.
    fn open_read_only(&self) -> Result<Connection, String> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        Connection::open_with_flags(&self.database, flags).map_err(|e| e.to_string())
    }

    /// Copies the database as it is now, and removes the copies beyond the
    /// kept ones.
    fn copy(&self, now: i64) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        // Under another name until it is whole: who fetches the copies
        // takes no half of one.
        let part = self.dir.join("part");
        // VACUUM INTO refuses a file that exists, and a copy that broke off
        // leaves one.
        let _ = fs::remove_file(&part);
        let copied = self
            .open_read_only()?
            .execute("VACUUM INTO ?1", [part.to_string_lossy()]);
        if let Err(e) = copied {
            // On a full disk the half of a copy would keep the last of the room from the store.
            let _ = fs::remove_file(&part);
            return Err(e.to_string());
        }
        fs::rename(&part, self.file(now)).map_err(|e| e.to_string())?;

        let times = self.times();
        let beyond_kept = &times[..times.len().saturating_sub(KEPT)];
        for old in beyond_kept {
            let _ = fs::remove_file(self.file(*old));
        }
        Ok(())
    }
}

/// The time of a copy, from the name of its file, such as "1800000000.db".
/// Another file has none.
fn time_of(name: &OsStr) -> Option<i64> {
    let time = name.to_str()?.strip_suffix(".db")?;
    time.parse().ok()
}

/// Runs until the server stops: keeps the copies.
pub async fn run(app: Arc<App>) {
    loop {
        if let Err(e) = app.backups.copy_if_due(now()).await {
            eprintln!("backup: {e}");
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{SCHEMA, Store};

    const NOW: i64 = 1_800_000_000;

    /// A folder of its own for each test, empty.
    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rundschau-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn a_copy_a_day_is_made_and_the_last_ones_are_kept() {
        let dir = folder("backups");
        let database = dir.join("rundschau.db");
        let backups = Backups::new(&database, dir.join("copies"));
        // The store keeps the file open, as in a running server.
        let mut store = Store::open(database.to_str().unwrap()).unwrap();
        store.add_folder(1, "Photo").unwrap();
        assert_eq!(backups.last(), None);

        backups.copy_if_due(NOW).await.unwrap();
        backups.copy_if_due(NOW + EVERY - 1).await.unwrap();
        assert_eq!(backups.times(), [NOW]);

        // A copy opens as a database and holds what the store held.
        let copy = Store::open(backups.file(NOW).to_str().unwrap()).unwrap();
        let names: Vec<String> = copy
            .folders(1)
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, ["Default", "Photo"]);
        drop(copy);

        for day in 1..=KEPT as i64 {
            backups.copy_if_due(NOW + day * EVERY).await.unwrap();
        }
        let times = backups.times();
        assert_eq!(times.len(), KEPT);
        assert_eq!(times[0], NOW + EVERY);
        assert_eq!(backups.last(), Some(NOW + KEPT as i64 * EVERY));
        assert!(!dir.join("copies/part").exists());
        drop(store);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_is_made_before_the_schema_changes() {
        let dir = folder("update");
        let database = dir.join("rundschau.db");
        let backups = Backups::new(&database, dir.join("copies"));
        assert_eq!(backups.before_update(SCHEMA, NOW), Ok(None));
        drop(Store::open(database.to_str().unwrap()).unwrap());
        assert_eq!(backups.before_update(SCHEMA, NOW), Ok(None));

        let copy = backups.before_update(SCHEMA + 1, NOW).unwrap().unwrap();
        let version: u32 = Connection::open(&copy)
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA);
        assert_eq!(backups.times(), [NOW]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
