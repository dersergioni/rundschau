//! The SQLite file: how it is opened and migrated, the thread that the
//! store runs on, and the errors of the store. The modules below hold the
//! feeds, the folders, the hide rules, the readers, the sources and the
//! timelines.

mod feeds;
mod folders;
mod hide_rules;
mod readers;
mod sources;
mod timeline;

use std::sync::mpsc;
use std::{fmt, thread};

use rusqlite::{Connection, ErrorCode, OpenFlags, TransactionBehavior, params};
use tokio::sync::{oneshot, watch};

use crate::words;
use feeds::INDEX_HEADLINE;

pub use feeds::{DueFeed, Picture, Validators};
pub use folders::Folder;
pub use hide_rules::HideRule;
pub use readers::{Account, Arrival, Invited, MARK_LASTS, SESSION_LASTS, Session, name_key};
pub use sources::{Added, PanelSource, Source};
pub use timeline::{Bookmark, Card, UnseenCounts, View};

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_schema.sql"),
    include_str!("../migrations/002_whole_words.sql"),
    include_str!("../migrations/003_opened.sql"),
    include_str!("../migrations/004_hide_rules.sql"),
    include_str!("../migrations/005_folder_in_common.sql"),
    include_str!("../migrations/006_devices.sql"),
];

/// The version of the schema that this program writes, kept in the file as
/// its `user_version`.
pub const SCHEMA: u32 = MIGRATIONS.len() as u32;

/// The SQLite file, through one connection. Methods that change the file
/// take `&mut self`.
pub struct Store {
    conn: Connection,
}

/// Why the store did not do what it was asked.
#[derive(Debug)]
pub enum Error {
    /// The reader has nothing with the id: no folder, no source, no entry,
    /// or the entry has no picture. Or no reader has the id, or the token
    /// names no invitation that has not expired.
    NotFound,
    /// Another folder of the reader has the name.
    FolderNameTaken,
    /// The default folder cannot be removed.
    DefaultFolderStays,
    /// A source was sent to a folder that the reader does not have.
    NoSuchFolder,
    /// Another reader has the name.
    ReaderNameTaken,
    /// The owner cannot be removed.
    OwnerStays,
    /// An invitation was taken up without a name by a reader who has none.
    NameNeeded,
    /// The file has seen migrations that this program does not know.
    NewerFile,
    /// The file that another server keeps has the schema of another version.
    OtherSchema,
    /// A migration left rows that point at nothing.
    BrokenMigration(u32),
    /// The thread of the store did not answer.
    Stopped,
    Db(rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Lets `?` turn an error of SQLite into an error of the store.
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Db(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::NotFound => write!(f, "not found"),
            Error::FolderNameTaken => write!(f, "a folder with this name exists"),
            Error::DefaultFolderStays => write!(f, "the default folder stays"),
            Error::NoSuchFolder => write!(f, "no such folder"),
            Error::ReaderNameTaken => write!(f, "this name is taken"),
            Error::OwnerStays => write!(f, "the owner stays"),
            Error::NameNeeded => write!(f, "a name is needed"),
            Error::NewerFile => write!(f, "the file was written by a later rundschau"),
            Error::OtherSchema => write!(f, "this version needs another schema of the database"),
            Error::BrokenMigration(n) => write!(f, "migration {n} left rows that point at nothing"),
            Error::Stopped => write!(f, "the store did not answer"),
            Error::Db(e) => write!(f, "{e}"),
        }
    }
}

/// The store on a thread of its own: SQLite blocks, and the threads that
/// serve requests must not wait for it.
#[derive(Clone)]
pub struct Handle {
    /// The jobs for the thread, and `None` to tell it to end.
    jobs: mpsc::Sender<Option<Job>>,
    closed: watch::Receiver<bool>,
}

type Job = Box<dyn FnOnce(&mut Store) + Send>;

impl Handle {
    /// Moves the store to its thread. The thread ends at `close` and closes
    /// the file.
    pub fn start(mut store: Store) -> Handle {
        let (jobs, queue) = mpsc::channel::<Option<Job>>();
        let (report_closed, closed) = watch::channel(false);
        thread::spawn(move || {
            while let Ok(Some(job)) = queue.recv() {
                job(&mut store);
            }
            drop(store);
            // A job that panics ends the thread before this line.
            let _ = report_closed.send(true);
        });
        Handle { jobs, closed }
    }

    /// Runs `job` on the store. Jobs run one after another, so no other job
    /// of this server changes the store between the calls of one. A job runs on
    /// the store's thread and owns what it uses: a caller that needs a value
    /// afterwards gives the job a clone.
    pub async fn run<T, F>(&self, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> Result<T> + Send + 'static,
    {
        let (reply, answer) = oneshot::channel();
        let boxed: Job = Box::new(move |store| {
            // The asker may have gone away, and then nobody waits for the answer.
            let _ = reply.send(job(store));
        });
        self.jobs.send(Some(boxed)).map_err(|_| Error::Stopped)?;
        match answer.await {
            Ok(result) => result,
            // The thread ended before it ran the job, or the job panicked.
            Err(_) => Err(Error::Stopped),
        }
    }

    /// Tells the thread to end once it has run the jobs sent before. A job
    /// sent after this does not run, and its asker gets `Error::Stopped`.
    pub fn close(&self) {
        let _ = self.jobs.send(None);
    }

    /// Waits for the thread to end. True when it has closed the file, false
    /// when a job has panicked.
    pub async fn ended(&self) -> bool {
        let mut closed = self.closed.clone();
        // Fails when the thread ended without reporting it: a job panicked.
        closed.wait_for(|&closed| closed).await.is_ok()
    }
}

impl Store {
    pub fn open(path: &str) -> Result<Store> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        migrate(&mut conn)?;
        index_headlines(&mut conn)?;
        hide_rules::write_queries(&mut conn)?;
        Store::from_connection(conn)
    }

    /// Opens the file that another server keeps. Its schema stays as it is,
    /// so it has to be the one of this program.
    pub fn open_beside(path: &str) -> Result<Store> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        if schema_of(&conn)? != SCHEMA {
            return Err(Error::OtherSchema);
        }
        Store::from_connection(conn)
    }

    /// Makes a store of the connection to an open file.
    fn from_connection(mut conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "foreign_keys", true)?;
        // A transaction takes the file for writing at its start. One that
        // began with reading would fail when another server has written since.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        Ok(Store { conn })
    }
}

// The helpers of the store return its `Result`. A helper that changes the
// file with more than one statement takes a `Transaction`, or a `&mut
// Connection` to open one, so that the change is made whole or not at all.
// Any other takes a `Connection`. A `&Transaction` passes where a
// `&Connection` is asked for: it derefs to its connection.

/// Gives the index of the search the entries that it lacks: all of them
/// after a migration that emptied the index.
fn index_headlines(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    let indexed: i64 = tx.query_row(
        "SELECT COALESCE(MAX(rowid), 0) FROM headline_index",
        [],
        |row| row.get(0),
    )?;
    // The statements borrow the transaction, and the braces end them before
    // it is committed.
    {
        let mut lacking = tx.prepare("SELECT id, headline FROM entry WHERE id > ?1")?;
        let mut index = tx.prepare(INDEX_HEADLINE)?;
        for row in lacking.query_map([indexed], |row| Ok((row.get(0)?, row.get(1)?)))? {
            let (id, headline): (i64, String) = row?;
            index.execute(params![id, words::of_headline(&headline)])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// The version of the schema that the file has, 0 for an empty one.
pub fn schema_of(conn: &Connection) -> Result<u32> {
    let version = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(version)
}

/// Runs the migrations that the file has not seen. Foreign keys are checked
/// after each one and not during it: a migration that rebuilds a table drops
/// the old one first.
fn migrate(conn: &mut Connection) -> Result<()> {
    let done = schema_of(conn)?;
    if done > SCHEMA {
        return Err(Error::NewerFile);
    }
    conn.pragma_update(None, "foreign_keys", false)?;
    for version in done + 1..=SCHEMA {
        let tx = conn.transaction()?;
        // The first migration brings an empty file to version 1.
        tx.execute_batch(MIGRATIONS[version as usize - 1])?;
        if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
            return Err(Error::BrokenMigration(version));
        }
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    Ok(())
}

/// `NotFound` when a change touched no row, that is, when the id it named
/// does not exist.
fn found(rows: usize) -> Result<()> {
    if rows == 0 {
        Err(Error::NotFound)
    } else {
        Ok(())
    }
}

/// Turns the refusal of a name that another row has into `taken`, and
/// passes any other error of SQLite on.
fn name_taken(e: rusqlite::Error, taken: Error) -> Error {
    match e.sqlite_error_code() {
        Some(ErrorCode::ConstraintViolation) => taken,
        _ => Error::Db(e),
    }
}

/// Counts a change of what the views of the reader hold. See `Store::rev`.
fn count_change(conn: &Connection, reader: i64) -> Result<()> {
    conn.execute("UPDATE reader SET rev = rev + 1 WHERE id = ?1", [reader])?;
    Ok(())
}

/// The helpers that the tests of the modules share, and the tests of opening
/// the file and of the thread of the store.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::{Entry, Feed};
    use crate::store::timeline::FIRST_DAY;

    pub(super) const NOW: i64 = 1_800_000_000;
    pub(super) const HOUR: i64 = 3600;
    pub(super) const ALL: View = View {
        folder: None,
        tag: None,
        source: None,
    };
    /// The owner, whom every file has, and a reader who was invited.
    pub(super) const ME: i64 = 1;
    pub(super) const GUEST: i64 = 2;

    pub(super) fn entry(id: &str, published_at: Option<i64>) -> Entry {
        Entry {
            id_in_feed: id.into(),
            link: Some(format!("https://example.org/{id}")),
            discussion_link: None,
            headline: id.into(),
            description: String::new(),
            picture: None,
            published_at,
        }
    }

    pub(super) fn feed(entries: Vec<Entry>) -> Feed {
        Feed {
            title: "Example".into(),
            site_url: None,
            entries,
        }
    }

    pub(super) fn add(
        s: &mut Store,
        url: &str,
        folder: Option<i64>,
        f: &Feed,
        now: i64,
    ) -> Result<Added> {
        s.add_source(ME, url, folder, (f, &Validators::default()), now, now)
    }

    /// A fetch of the feed 1, that of the source "a", which brings `f`.
    pub(super) fn fetched(s: &mut Store, f: &Feed, now: i64) {
        s.fetched(1, Some((f, &Validators::default())), now, now)
            .unwrap();
    }

    /// A store with one source "a" that has the entries a1, a2, a3, an hour apart.
    pub(super) fn store() -> Store {
        let mut s = Store::open(":memory:").unwrap();
        let f = feed(vec![
            entry("a3", Some(NOW - HOUR)),
            entry("a2", Some(NOW - 2 * HOUR)),
            entry("a1", Some(NOW - 3 * HOUR)),
        ]);
        add(&mut s, "https://example.org/a", None, &f, NOW).unwrap();
        s
    }

    pub(super) fn headlines(cards: &[Card]) -> Vec<&str> {
        cards.iter().map(|c| c.headline.as_str()).collect()
    }

    pub(super) fn unseen(s: &Store, view: View) -> Vec<String> {
        s.unseen(ME, view, (0, 0))
            .unwrap()
            .0
            .into_iter()
            .map(|c| c.headline)
            .collect()
    }

    pub(super) fn seen(s: &Store, view: View) -> Vec<String> {
        s.seen(ME, view, None)
            .unwrap()
            .0
            .into_iter()
            .map(|c| c.headline)
            .collect()
    }

    pub(super) fn id(s: &Store, headline: &str) -> i64 {
        s.conn
            .query_row(
                "SELECT id FROM entry WHERE headline = ?1",
                [headline],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// The seen entries in the common timeline of a reader.
    pub(super) fn seen_of(s: &Store, reader: i64) -> Vec<String> {
        let cards = s.seen(reader, ALL, None).unwrap().0;
        cards.into_iter().map(|c| c.headline).collect()
    }

    /// The unseen entries in the common timeline of a reader.
    pub(super) fn unseen_of(s: &Store, reader: i64) -> Vec<String> {
        let cards = s.unseen(reader, ALL, (0, 0)).unwrap().0;
        cards.into_iter().map(|c| c.headline).collect()
    }

    /// The store of `store` with a second reader, who takes the feed "a" a
    /// day later: a4 is then of its last day, and the others are not.
    pub(super) fn with_guest() -> (Store, i64) {
        let mut s = store();
        assert_eq!(s.invite("invitation", NOW + HOUR).unwrap(), GUEST);
        let later = NOW + FIRST_DAY;
        let f = feed(vec![
            entry("a4", Some(later - HOUR)),
            entry("a3", Some(NOW - HOUR)),
        ]);
        let url = "https://example.org/a";
        let added = s.add_source(GUEST, url, None, (&f, &Validators::default()), later, later);
        assert_eq!(added.unwrap(), Added::New);
        (s, later)
    }

    #[test]
    fn a_file_of_a_later_rundschau_is_refused() {
        let file = std::env::temp_dir().join(format!("rundschau-test-{}.db", std::process::id()));
        let path = file.to_str().unwrap();
        drop(Store::open(path).unwrap());
        {
            let conn = Connection::open(path).unwrap();
            conn.pragma_update(None, "user_version", SCHEMA + 1)
                .unwrap();
        }
        assert!(matches!(Store::open(path), Err(Error::NewerFile)));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path}{suffix}"));
        }
    }

    #[test]
    fn a_second_server_shares_the_file_and_leaves_its_schema() {
        let file = std::env::temp_dir().join(format!("rundschau-beside-{}.db", std::process::id()));
        let path = file.to_str().unwrap();
        assert!(Store::open_beside(path).is_err(), "there is no file yet");
        let mut first = Store::open(path).unwrap();
        let mut second = Store::open_beside(path).unwrap();
        first.add_folder(ME, "Photo").unwrap();
        second.add_folder(ME, "Music").unwrap();
        for store in [&first, &second] {
            let names: Vec<String> = store
                .folders(ME)
                .unwrap()
                .into_iter()
                .map(|f| f.name)
                .collect();
            assert_eq!(names, ["Default", "Photo", "Music"]);
        }

        // Both change the file at once, and each change reads before it writes.
        thread::scope(|both| {
            for (store, name) in [(&mut first, "One"), (&mut second, "Two")] {
                both.spawn(move || {
                    for _ in 0..200 {
                        store.add_folder(ME, name).unwrap();
                        let folders = store.folders(ME).unwrap();
                        let added = folders.iter().find(|f| f.name == name).unwrap();
                        store.remove_folder(ME, added.id).unwrap();
                    }
                });
            }
        });
        assert_eq!(first.rev(ME).unwrap(), 400);

        for other in [SCHEMA - 1, SCHEMA + 1] {
            first
                .conn
                .pragma_update(None, "user_version", other)
                .unwrap();
            assert!(matches!(Store::open_beside(path), Err(Error::OtherSchema)));
            assert_eq!(schema_of(&first.conn).unwrap(), other);
        }
        drop((first, second));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path}{suffix}"));
        }
    }

    #[tokio::test]
    async fn the_handle_runs_jobs_until_it_is_closed() {
        let handle = Handle::start(store());
        assert_eq!(handle.run(|s| Ok(s.sources(ME)?.len())).await.unwrap(), 1);
        handle.close();
        assert!(handle.ended().await);
        assert!(matches!(
            handle.run(|s| s.rev(ME)).await,
            Err(Error::Stopped)
        ));
    }

    #[tokio::test]
    async fn a_job_that_panics_ends_the_store() {
        let handle = Handle::start(store());
        let job = handle.run(|_| -> Result<()> { panic!("a job panics, as this test wants") });
        assert!(matches!(job.await, Err(Error::Stopped)));
        assert!(!handle.ended().await);
    }

    #[test]
    fn the_index_of_an_older_database_is_made_anew() {
        let mut s = Store::open(":memory:").unwrap();
        let titled = Entry {
            headline: "Безопасность".into(),
            ..entry("a", Some(NOW))
        };
        let f = feed(vec![titled]);
        add(&mut s, "https://example.org/a", None, &f, NOW).unwrap();
        // The first schema had the stems alone, and none of the later tables.
        let stems = "UPDATE headline_index SET words = 'безопасн'";
        s.conn.execute_batch(stems).unwrap();
        let sought = words::sought("безопаснос").unwrap();
        let found = |s: &Store| s.search(ME, ALL, &sought, true, None).unwrap().0.len();
        assert_eq!(found(&s), 0);
        let first =
            "DROP TABLE opened; DROP TABLE hide_rule; DROP TABLE session; DROP TABLE device;
            CREATE TABLE session (id INTEGER PRIMARY KEY);
            ALTER TABLE folder DROP COLUMN in_common; PRAGMA user_version = 1;";
        s.conn.execute_batch(first).unwrap();

        migrate(&mut s.conn).unwrap();
        index_headlines(&mut s.conn).unwrap();
        assert_eq!(found(&s), 1);
    }
}
