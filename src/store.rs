//! The SQLite file and every rule about what a timeline holds.

mod readers;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc;
use std::{fmt, thread};

use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::Serialize;
use tokio::sync::{oneshot, watch};

use crate::feed::{Entry, Feed};
use crate::{opml, words};

pub use readers::{Account, Invited, SESSION_LASTS, Session, name_key};

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_schema.sql"),
    include_str!("../migrations/002_whole_words.sql"),
    include_str!("../migrations/003_opened.sql"),
];

/// The version of the schema that this program writes, kept in the file as
/// its `user_version`.
pub const SCHEMA: u32 = MIGRATIONS.len() as u32;

/// A new source brings into the timeline the entries of this many seconds
/// before it was added.
const FIRST_DAY: i64 = 24 * 60 * 60;

/// A page of a view has this many entries at most.
const SEEN_PAGE: i64 = 50;
const UNSEEN_PAGE: i64 = 100;
const FOUND_PAGE: i64 = 50;

/// Puts the words of a headline into the index of the search, in the place
/// of those that the entry had there.
const INDEX: &str = "INSERT OR REPLACE INTO headline_index (rowid, words) VALUES (?1, ?2)";

/// The folder that every reader has from the start.
const DEFAULT_FOLDER: &str = "Default";

pub struct Store {
    conn: Connection,
}

/// Why the store did not do what it was asked.
#[derive(Debug)]
pub enum Error {
    /// The reader has nothing with the id: no folder, no source, no entry,
    /// or the entry has no picture. Or no reader has the id.
    NotFound,
    /// Another folder of the reader has the name.
    NameTaken,
    /// The default folder stays.
    DefaultFolder,
    /// A source was sent to a folder that the reader does not have.
    NoSuchFolder,
    /// Another reader has the name.
    ReaderNameTaken,
    /// The owner stays.
    Owner,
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

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Db(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::NotFound => write!(f, "not found"),
            Error::NameTaken => write!(f, "a folder with this name exists"),
            Error::DefaultFolder => write!(f, "the default folder stays"),
            Error::NoSuchFolder => write!(f, "no such folder"),
            Error::ReaderNameTaken => write!(f, "this name is taken"),
            Error::Owner => write!(f, "the owner stays"),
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
    jobs: mpsc::Sender<Option<Job>>,
    closed: watch::Receiver<bool>,
}

type Job = Box<dyn FnOnce(&mut Store) + Send>;

impl Handle {
    /// Moves the store to its thread. The thread ends at `close` and closes
    /// the file.
    pub fn start(mut store: Store) -> Handle {
        let (jobs, queue) = mpsc::channel::<Option<Job>>();
        let (close, closed) = watch::channel(false);
        thread::spawn(move || {
            while let Ok(Some(job)) = queue.recv() {
                job(&mut store);
            }
            drop(store);
            // A job that panics ends the thread before this line.
            let _ = close.send(true);
        });
        Handle { jobs, closed }
    }

    /// Runs `job` on the store. Jobs run one after another, so a job sees
    /// the store in one state from its first call to its last.
    pub async fn run<T, F>(&self, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> Result<T> + Send + 'static,
    {
        let (reply, answer) = oneshot::channel();
        let job: Job = Box::new(move |store| {
            // The asker may have gone away, and then nobody waits for the answer.
            let _ = reply.send(job(store));
        });
        self.jobs.send(Some(job)).map_err(|_| Error::Stopped)?;
        answer.await.map_err(|_| Error::Stopped)?
    }

    pub fn close(&self) {
        let _ = self.jobs.send(None);
    }

    /// Waits for the thread to end. True when it has closed the file, false
    /// when a job has panicked.
    pub async fn ended(&self) -> bool {
        let mut closed = self.closed.clone();
        while closed.changed().await.is_ok() {}
        *closed.borrow()
    }
}

/// What a feed said about its version. The fetcher sends it back with the
/// next request.
#[derive(Default)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// The common timeline of a reader, the timeline of one folder, each
/// narrowed to the sources with a tag when one is named, or the timeline of
/// one source.
#[derive(Clone, Copy, Default)]
pub struct View<'a> {
    pub folder: Option<i64>,
    pub tag: Option<&'a str>,
    pub source: Option<i64>,
}

#[derive(Serialize)]
pub struct Card {
    pub id: i64,
    pub headline: String,
    pub link: Option<String>,
    pub source: String,
    /// The id of the source, absent when the reader has removed it.
    pub source_id: Option<i64>,
    pub time: i64,
    /// The place in the order of seeing, absent while unseen.
    pub place: Option<i64>,
    /// Whether the entry waits in the timeline of the reader. One that is
    /// kept for the search only has no place there and does not wait.
    pub unseen: bool,
    pub bookmarked: bool,
    /// Whether the reader has opened the article from its card.
    pub opened: bool,
    pub description: String,
    /// Whether the entry has a picture, or may have one on the page of its article.
    pub picture: bool,
    /// Where the entry is discussed, when that is elsewhere than on the page of the article.
    pub discussion: Option<String>,
}

/// Where the picture of an entry is to be had.
#[derive(Debug, PartialEq)]
pub enum Picture {
    At(String),
    /// The page of the article, which has not been asked for its picture yet.
    OnPage(String),
}

#[derive(Serialize)]
pub struct Folder {
    pub id: i64,
    pub name: String,
    pub is_default: bool,
}

/// How many unseen entries wait behind the links of the side panel, and in
/// each source. What has none is left out.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Unseen {
    /// Those of the common timeline.
    pub all: i64,
    pub folders: BTreeMap<i64, i64>,
    pub tags: BTreeMap<String, i64>,
    pub sources: BTreeMap<i64, i64>,
}

/// What the side panel has of a source.
#[derive(Debug, PartialEq, Serialize)]
pub struct Titled {
    pub id: i64,
    pub title: String,
    pub folder_id: i64,
    pub tags: Vec<String>,
}

#[derive(Serialize)]
pub struct Source {
    pub id: i64,
    pub title: String,
    pub feed_url: String,
    pub folder_id: i64,
    pub tags: Vec<String>,
    pub last_entry_at: Option<i64>,
    pub failing_since: Option<i64>,
    pub error: Option<String>,
}

/// What the fetcher needs to ask a feed.
pub struct Due {
    pub id: i64,
    pub feed_url: String,
    pub validators: Validators,
}

pub enum Added {
    New,
    /// A source that the reader had removed was taken up again.
    Revived,
    Exists,
}

/// What a card shows of an entry `e`, with the reader's source `s`, place in
/// the timeline `t` and bookmark `b`.
const CARD: &str = "e.id, e.headline, e.link, s.title,
    CASE WHEN s.removed = 0 THEN s.id END, e.time, t.seen,
    (t.seen IS NULL AND t.hidden = 0) IS TRUE, b.at IS NOT NULL,
    e.description,
    (e.picture IS NOT NULL AND e.picture IS NOT e.picture_failed)
    OR e.page_picture IS NOT NULL OR (e.page_asked = 0 AND e.link IS NOT NULL),
    e.discussion_link, o.entry_id IS NOT NULL";

/// The entries of a view: ?1 is the reader, ?2 the folder, ?3 the tag and ?4
/// the source.
/// A view leaves out the hidden entries.
const VIEW: &str = "FROM timeline t
    JOIN entry e ON e.id = t.entry_id
    JOIN source s ON s.reader_id = t.reader_id AND s.feed_id = e.feed_id";
const IN_VIEW: &str = "WHERE t.reader_id = ?1 AND t.hidden = 0";
/// Narrows the sources `s` to those of a view.
const OF_VIEW: &str = "AND (?2 IS NULL OR s.folder_id = ?2)
    AND (?3 IS NULL OR EXISTS (SELECT 1 FROM source_tag WHERE source_id = s.id AND tag = ?3))
    AND (?4 IS NULL OR s.id = ?4)";

/// Whether the entry `e` is hidden from the reader `r`: a Short of YouTube
/// while the reader hides the Shorts.
const HIDDEN: &str =
    "(COALESCE(e.link, '') LIKE 'https://www.youtube.com/shorts/%' AND NOT r.shorts)";

/// The mark in `timeline.hidden` of an article that another source of the
/// reader brought before. The settings leave it as it is.
const COPY: i64 = 2;

/// The entries `d`, at their places `w` in the timeline of the reader `r`,
/// that bring the article of the entry `e` from another source of the reader,
/// a removed one too. The cross joins keep SQLite on the sources first, where
/// it would read the whole timeline of the reader.
const TWINS: &str = "FROM source o
    CROSS JOIN entry d ON d.feed_id = o.feed_id AND d.link = e.link
    CROSS JOIN timeline w ON w.reader_id = o.reader_id AND w.entry_id = d.id
    WHERE o.reader_id = r.id AND o.feed_id <> e.feed_id";

/// An entry `d` of another source of the reader of `s`, a removed one too, that
/// brings the article of the entry `e` and stands for it in the search: one in
/// the timeline that is not a copy, or, where neither is in the timeline, the
/// one that came first.
fn found_twin() -> String {
    format!(
        "FROM source o
        CROSS JOIN entry d ON d.feed_id = o.feed_id AND d.link = e.link
        LEFT JOIN timeline w ON w.reader_id = o.reader_id AND w.entry_id = d.id
        WHERE o.reader_id = s.reader_id AND o.feed_id <> e.feed_id
            AND (w.hidden IS NOT NULL AND w.hidden <> {COPY} OR w.entry_id IS NULL AND d.id < e.id)"
    )
}

/// How the entry `e` comes into the timeline of the reader `r`: as a copy when
/// another source has brought its article, else as the settings have it.
fn arriving() -> String {
    format!("CASE WHEN EXISTS (SELECT 1 {TWINS}) THEN {COPY} ELSE {HIDDEN} END")
}

/// The cards of a view. `which` adds which of them, and in what order.
fn cards_in_view(which: &str) -> String {
    format!(
        "SELECT {CARD} {VIEW}
         LEFT JOIN bookmark b ON b.reader_id = t.reader_id AND b.entry_id = t.entry_id
         LEFT JOIN opened o ON o.reader_id = t.reader_id AND o.entry_id = t.entry_id
         {IN_VIEW} {OF_VIEW} {which}"
    )
}

impl Store {
    pub fn open(path: &str) -> Result<Store> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        migrate(&mut conn)?;
        index_headlines(&mut conn)?;
        Store::on(conn)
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
        Store::on(conn)
    }

    fn on(mut conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "foreign_keys", true)?;
        // A transaction takes the file for writing at its start. One that
        // began with reading would fail when another server has written since.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        Ok(Store { conn })
    }

    // Timeline

    pub fn rev(&self, reader: i64) -> Result<i64> {
        Ok(rev(&self.conn, reader)?)
    }

    /// The id of the last entry that has arrived.
    pub fn head(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM entry", [], |r| r.get(0))?)
    }

    /// The last seen entries of a view, oldest first, and whether older ones exist.
    /// `before` is the place of the oldest entry that the page already shows.
    pub fn seen(
        &self,
        reader: i64,
        view: View<'_>,
        before: Option<i64>,
    ) -> Result<(Vec<Card>, bool)> {
        let sql = cards_in_view("AND t.seen < ?5 ORDER BY t.seen DESC LIMIT ?6");
        let before = before.unwrap_or(i64::MAX);
        let mut cards = self.cards(
            &sql,
            params![
                reader,
                view.folder,
                view.tag,
                view.source,
                before,
                SEEN_PAGE + 1
            ],
        )?;
        let older = cards.len() as i64 > SEEN_PAGE;
        cards.truncate(SEEN_PAGE as usize);
        cards.reverse();
        Ok((cards, older))
    }

    /// The unseen entries of a view after `(time, id)`, in the order of their
    /// time, and whether more follow.
    pub fn unseen(
        &self,
        reader: i64,
        view: View<'_>,
        time: i64,
        id: i64,
    ) -> Result<(Vec<Card>, bool)> {
        let sql = cards_in_view(UNSEEN_AFTER);
        let mut cards = self.cards(
            &sql,
            params![
                reader,
                view.folder,
                view.tag,
                view.source,
                time,
                id,
                UNSEEN_PAGE + 1
            ],
        )?;
        let more = cards.len() as i64 > UNSEEN_PAGE;
        cards.truncate(UNSEEN_PAGE as usize);
        Ok((cards, more))
    }

    /// Counts the unseen entries for the page that shows `view`. A link to a
    /// folder keeps the tag of the view, and a link to a tag its folder, so
    /// each is counted as the view that it opens.
    pub fn count_unseen(&self, reader: i64, view: View<'_>) -> Result<Unseen> {
        let sql = format!(
            "SELECT s.id, s.folder_id, COUNT(*) {VIEW}
             WHERE t.reader_id = ?1 AND t.hidden = 0 AND t.seen IS NULL GROUP BY s.id"
        );
        let tags = tags_by_source(&self.conn, reader)?;
        let mut unseen = Unseen::default();
        let mut sources = self.conn.prepare_cached(&sql)?;
        for source in sources.query_map([reader], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
            let (id, folder, count): (i64, i64, i64) = source?;
            unseen.sources.insert(id, count);
            let carried = tags.get(&id).map_or(&[][..], Vec::as_slice);
            if view.tag.is_none_or(|tag| carried.iter().any(|t| t == tag)) {
                unseen.all += count;
                *unseen.folders.entry(folder).or_default() += count;
            }
            if view.folder.is_none_or(|shown| shown == folder) {
                for tag in carried {
                    *unseen.tags.entry(tag.clone()).or_default() += count;
                }
            }
        }
        Ok(unseen)
    }

    /// The unseen entries that arrived after `head` with a time not later than
    /// `(time, id)`: those that a page showing entries up to there has missed.
    pub fn late(
        &self,
        reader: i64,
        view: View<'_>,
        time: i64,
        id: i64,
        head: i64,
    ) -> Result<Vec<Card>> {
        let sql = cards_in_view(
            "AND t.seen IS NULL AND t.entry_id > ?7 AND (t.time, t.entry_id) <= (?5, ?6)
             ORDER BY t.time, t.entry_id",
        );
        self.cards(
            &sql,
            params![reader, view.folder, view.tag, view.source, time, id, head],
        )
    }

    fn cards(&self, sql: &str, params: impl rusqlite::Params) -> Result<Vec<Card>> {
        Ok(self
            .conn
            .prepare_cached(sql)?
            .query_map(params, |r| {
                Ok(Card {
                    id: r.get(0)?,
                    headline: r.get(1)?,
                    link: r.get(2)?,
                    source: r.get(3)?,
                    source_id: r.get(4)?,
                    time: r.get(5)?,
                    place: r.get(6)?,
                    unseen: r.get(7)?,
                    bookmarked: r.get(8)?,
                    description: r.get(9)?,
                    picture: r.get(10)?,
                    discussion: r.get(11)?,
                    opened: r.get(12)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Whether the timelines of the reader show the Shorts of YouTube.
    pub fn shorts_shown(&self, reader: i64) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT shorts FROM reader WHERE id = ?1", [reader], |r| {
                r.get(0)
            })?)
    }

    /// Shows the Shorts of YouTube in the reader's timelines, or hides them.
    /// Their seen marks stay as they are.
    pub fn show_shorts(&mut self, reader: i64, shown: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE reader SET shorts = ?2, rev = rev + 1 WHERE id = ?1",
            params![reader, shown],
        )?;
        tx.execute(
            &format!(
                "UPDATE timeline SET hidden = h.hidden
                 FROM (SELECT t.entry_id, {HIDDEN} AS hidden FROM timeline t
                       JOIN entry e ON e.id = t.entry_id JOIN reader r ON r.id = t.reader_id
                       WHERE t.reader_id = ?1 AND t.hidden <> {COPY}) h
                 WHERE timeline.reader_id = ?1 AND timeline.entry_id = h.entry_id
                   AND timeline.hidden <> h.hidden"
            ),
            [reader],
        )?;
        Ok(tx.commit()?)
    }

    /// Gives each entry the next place in the reader's order of seeing. An
    /// entry that is already seen keeps its place.
    pub fn mark_seen(&mut self, reader: i64, ids: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        let first = last_place(&tx, reader)? + 1;
        let mut place = first;
        {
            let mut mark = tx.prepare(
                "UPDATE timeline SET seen = ?3 WHERE reader_id = ?1 AND entry_id = ?2 AND seen IS NULL",
            )?;
            for id in ids {
                place += mark.execute(params![reader, id, place])? as i64;
            }
        }
        if place > first {
            bump_rev(&tx, reader)?;
        }
        Ok(tx.commit()?)
    }

    /// Marks as seen every unseen entry of the view that had arrived by
    /// `head`, in the order of their time.
    pub fn skip_to_newest(&mut self, reader: i64, view: View<'_>, head: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        // The plus keeps SQLite on the index of the unseen entries, where the
        // range of ids would have it read every entry of the reader.
        let ids: Vec<i64> = tx
            .prepare(&format!(
                "SELECT t.entry_id {VIEW} {IN_VIEW} {OF_VIEW} AND t.seen IS NULL AND +t.entry_id <= ?5
                 ORDER BY t.time, t.entry_id"
            ))?
            .query_map(params![reader, view.folder, view.tag, view.source, head], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if ids.is_empty() {
            return Ok(());
        }
        let first = last_place(&tx, reader)? + 1;
        {
            let mut mark =
                tx.prepare("UPDATE timeline SET seen = ?3 WHERE reader_id = ?1 AND entry_id = ?2")?;
            for (n, id) in ids.iter().enumerate() {
                mark.execute(params![reader, id, first + n as i64])?;
            }
        }
        tx.execute(
            "UPDATE reader SET undo_first = ?2, undo_last = ?3, rev = rev + 1 WHERE id = ?1",
            params![reader, first, first + ids.len() as i64 - 1],
        )?;
        Ok(tx.commit()?)
    }

    /// Whether the reader's last press of "to newest" can still be undone: no
    /// entry has been seen after it.
    pub fn can_undo(&self, reader: i64) -> Result<bool> {
        Ok(undo(&self.conn, reader)?.is_some())
    }

    /// Returns the entries of the last press of "to newest" to unseen.
    pub fn undo(&mut self, reader: i64) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let Some((first, last)) = undo(&tx, reader)? else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE timeline SET seen = NULL WHERE reader_id = ?1 AND seen BETWEEN ?2 AND ?3",
            params![reader, first, last],
        )?;
        changed_marks(&tx, reader)?;
        tx.commit()?;
        Ok(true)
    }

    /// Returns to unseen the entry and every entry of the view that was seen
    /// after it. An earlier press of "to newest" can no longer be undone.
    pub fn read_from(&mut self, reader: i64, view: View<'_>, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let place: Option<i64> = tx
            .query_row(
                "SELECT seen FROM timeline WHERE reader_id = ?1 AND entry_id = ?2",
                [reader, id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let Some(place) = place else {
            return Ok(());
        };
        tx.execute(
            &format!(
                "UPDATE timeline SET seen = NULL
                 WHERE reader_id = ?1 AND seen >= ?5
                   AND entry_id IN (SELECT t.entry_id {VIEW} {IN_VIEW} {OF_VIEW} AND t.seen >= ?5)"
            ),
            params![reader, view.folder, view.tag, view.source, place],
        )?;
        changed_marks(&tx, reader)?;
        Ok(tx.commit()?)
    }

    // Bookmarks

    /// Fails unless the entry comes from a feed that the reader has or had as a source.
    fn theirs(&self, reader: i64, id: i64) -> Result<()> {
        let theirs: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM entry e JOIN source s ON s.feed_id = e.feed_id
                            WHERE s.reader_id = ?1 AND e.id = ?2)",
            [reader, id],
            |r| r.get(0),
        )?;
        if theirs { Ok(()) } else { Err(Error::NotFound) }
    }

    /// Bookmarks an entry. A bookmark that is there keeps its time.
    pub fn bookmark(&mut self, reader: i64, id: i64, now: i64) -> Result<()> {
        self.theirs(reader, id)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO bookmark (reader_id, entry_id, at) VALUES (?1, ?2, ?3)",
            [reader, id, now],
        )?;
        Ok(())
    }

    /// Takes the bookmark away, also when it is gone already: another
    /// device of the reader may have taken it away.
    pub fn unbookmark(&mut self, reader: i64, id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM bookmark WHERE reader_id = ?1 AND entry_id = ?2",
            [reader, id],
        )?;
        Ok(())
    }

    /// The bookmarked entries, the last bookmarked first. An entry stays
    /// here when its source is removed.
    pub fn bookmarks(&self, reader: i64) -> Result<Vec<Card>> {
        let sql = format!(
            "SELECT {CARD}
             FROM bookmark b
             JOIN entry e ON e.id = b.entry_id
             JOIN source s ON s.reader_id = b.reader_id AND s.feed_id = e.feed_id
             LEFT JOIN timeline t ON t.reader_id = b.reader_id AND t.entry_id = b.entry_id
             LEFT JOIN opened o ON o.reader_id = b.reader_id AND o.entry_id = b.entry_id
             WHERE b.reader_id = ?1 ORDER BY b.at DESC, b.entry_id DESC"
        );
        self.cards(&sql, [reader])
    }

    /// Marks the entry as one whose article the reader has opened. The mark stays.
    pub fn mark_opened(&mut self, reader: i64, id: i64) -> Result<()> {
        self.theirs(reader, id)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO opened (reader_id, entry_id) VALUES (?1, ?2)",
            [reader, id],
        )?;
        Ok(())
    }

    // Search

    /// The entries whose headlines the index of the search gives for
    /// `sought`, among those of the feeds that the reader has or had as
    /// sources in the folder and with the tag of the view, the newest
    /// first: a page of them from before `before`, a time and an id, and
    /// whether more follow. Without `past` only those that wait unseen.
    pub fn search(
        &self,
        reader: i64,
        view: View<'_>,
        sought: &str,
        past: bool,
        before: Option<(i64, i64)>,
    ) -> Result<(Vec<Card>, bool)> {
        let twin = found_twin();
        let sql = format!(
            "SELECT {CARD}
             FROM headline_index
             JOIN entry e ON e.id = headline_index.rowid
             JOIN source s ON s.reader_id = ?1 AND s.feed_id = e.feed_id
             LEFT JOIN timeline t ON t.reader_id = s.reader_id AND t.entry_id = e.id
             LEFT JOIN bookmark b ON b.reader_id = s.reader_id AND b.entry_id = e.id
             LEFT JOIN opened o ON o.reader_id = s.reader_id AND o.entry_id = e.id
             WHERE headline_index MATCH ?5 {OF_VIEW}
                 AND (?6 OR (t.seen IS NULL AND t.hidden = 0)) AND t.hidden IS NOT {COPY}
                 AND (t.entry_id IS NOT NULL OR NOT EXISTS (SELECT 1 {twin}))
                 AND (e.time, e.id) < (?7, ?8)
             ORDER BY e.time DESC, e.id DESC LIMIT ?9"
        );
        let (time, id) = before.unwrap_or((i64::MAX, i64::MAX));
        let mut cards = self.cards(
            &sql,
            params![
                reader,
                view.folder,
                view.tag,
                view.source,
                sought,
                past,
                time,
                id,
                FOUND_PAGE + 1
            ],
        )?;
        let more = cards.len() as i64 > FOUND_PAGE;
        cards.truncate(FOUND_PAGE as usize);
        Ok((cards, more))
    }

    // Pictures

    /// Where to get the picture of an entry that the reader has a source
    /// for: at the address that its feed gives, unless it has failed, else
    /// at the one that the page of its article names.
    pub fn picture(&self, reader: i64, id: i64) -> Result<Picture> {
        let found: Option<(Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT COALESCE(CASE WHEN e.picture IS NOT e.picture_failed THEN e.picture END,
                                 e.page_picture),
                        CASE WHEN e.page_asked = 0 THEN e.link END
                 FROM entry e JOIN source s ON s.feed_id = e.feed_id
                 WHERE s.reader_id = ?1 AND e.id = ?2",
                [reader, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match found.ok_or(Error::NotFound)? {
            (Some(address), _) => Ok(Picture::At(address)),
            (None, Some(link)) => Ok(Picture::OnPage(link)),
            (None, None) => Err(Error::NotFound),
        }
    }

    /// Notes that the address gives no picture. That of the feed is left
    /// aside until the feed names another one, and that of the page goes.
    pub fn picture_failed(&mut self, id: i64, address: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE entry
             SET picture_failed = CASE WHEN picture = ?2 THEN ?2 ELSE picture_failed END,
                 page_picture = NULLIF(page_picture, ?2)
             WHERE id = ?1",
            params![id, address],
        )?;
        Ok(())
    }

    /// Notes what the page of the article named as its picture. The page
    /// is asked once.
    pub fn page_asked(&mut self, id: i64, picture: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE entry SET page_asked = 1, page_picture = ?2 WHERE id = ?1",
            params![id, picture],
        )?;
        Ok(())
    }

    // Folders

    pub fn folders(&self, reader: i64) -> Result<Vec<Folder>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT id, name, is_default FROM folder WHERE reader_id = ?1 ORDER BY position, id",
            )?
            .query_map([reader], |r| {
                Ok(Folder {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    is_default: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Adds a folder after the others.
    pub fn add_folder(&mut self, reader: i64, name: &str) -> Result<()> {
        self.conn
            .execute(ADD_FOLDER, params![reader, name])
            .map_err(name_taken)?;
        Ok(())
    }

    /// Moves a folder by one place, up or down. The one at the end stays.
    pub fn move_folder(&mut self, reader: i64, id: i64, up: bool) -> Result<()> {
        let mut ids: Vec<i64> = self.folders(reader)?.iter().map(|f| f.id).collect();
        let at = ids.iter().position(|&other| other == id);
        let at = at.ok_or(Error::NotFound)?;
        let to = if up { at.saturating_sub(1) } else { at + 1 };
        if to < ids.len() {
            ids.swap(at, to);
        }
        let tx = self.conn.transaction()?;
        for (position, id) in (1..).zip(ids) {
            tx.execute(
                "UPDATE folder SET position = ?2 WHERE id = ?1",
                params![id, position],
            )?;
        }
        Ok(tx.commit()?)
    }

    pub fn rename_folder(&mut self, reader: i64, id: i64, name: &str) -> Result<()> {
        let renamed = self
            .conn
            .execute(
                "UPDATE folder SET name = ?3 WHERE reader_id = ?1 AND id = ?2",
                params![reader, id, name],
            )
            .map_err(name_taken)?;
        found(renamed)
    }

    /// Removes a folder and moves its sources to the default one, which stays.
    pub fn remove_folder(&mut self, reader: i64, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let default = default_folder(&tx, reader)?;
        if id == default {
            return Err(Error::DefaultFolder);
        }
        tx.execute(
            "UPDATE source SET folder_id = ?3 WHERE reader_id = ?1 AND folder_id = ?2",
            params![reader, id, default],
        )?;
        found(tx.execute(
            "DELETE FROM folder WHERE reader_id = ?1 AND id = ?2",
            [reader, id],
        )?)?;
        bump_rev(&tx, reader)?;
        Ok(tx.commit()?)
    }

    // Sources

    pub fn sources(&self, reader: i64) -> Result<Vec<Source>> {
        let mut tags = tags_by_source(&self.conn, reader)?;
        let mut sources: Vec<Source> = self
            .conn
            .prepare_cached(
                "SELECT s.id, s.title, f.feed_url, s.folder_id, f.failing_since, f.error,
                        (SELECT MAX(time) FROM entry WHERE feed_id = f.id)
                 FROM source s JOIN feed f ON f.id = s.feed_id
                 WHERE s.reader_id = ?1 AND s.removed = 0 ORDER BY s.title COLLATE NOCASE",
            )?
            .query_map([reader], |r| {
                Ok(Source {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    feed_url: r.get(2)?,
                    folder_id: r.get(3)?,
                    tags: Vec::new(),
                    failing_since: r.get(4)?,
                    error: r.get(5)?,
                    last_entry_at: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for s in &mut sources {
            s.tags = tags.remove(&s.id).unwrap_or_default();
        }
        Ok(sources)
    }

    /// The sources by their names, in the order of `sources`.
    pub fn titles(&self, reader: i64) -> Result<Vec<Titled>> {
        let mut tags = tags_by_source(&self.conn, reader)?;
        Ok(self
            .conn
            .prepare_cached(
                "SELECT id, title, folder_id FROM source
                 WHERE reader_id = ?1 AND removed = 0 ORDER BY title COLLATE NOCASE",
            )?
            .query_map([reader], |r| {
                let id = r.get(0)?;
                Ok(Titled {
                    id,
                    title: r.get(1)?,
                    folder_id: r.get(2)?,
                    tags: tags.remove(&id).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The tags that the reader's sources carry, in the order of their names.
    pub fn tags(&self, reader: i64) -> Result<Vec<String>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT DISTINCT g.tag FROM source_tag g JOIN source s ON s.id = g.source_id
                 WHERE s.reader_id = ?1 AND s.removed = 0 ORDER BY g.tag COLLATE NOCASE",
            )?
            .query_map([reader], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// When a feed of the reader's sources was last fetched.
    pub fn fetched_at(&self, reader: i64) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MAX(f.fetched_at) FROM source s JOIN feed f ON f.id = s.feed_id
             WHERE s.reader_id = ?1 AND s.removed = 0",
            [reader],
            |r| r.get(0),
        )?)
    }

    /// Whether the reader has a source with this feed address now. A folder
    /// that is named has to be the reader's. The API asks before it downloads
    /// the feed.
    pub fn has_source(&self, reader: i64, feed_url: &str, folder: Option<i64>) -> Result<bool> {
        if let Some(id) = folder {
            a_folder(&self.conn, reader, id)?;
        }
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM source s JOIN feed f ON f.id = s.feed_id
                            WHERE s.reader_id = ?1 AND f.feed_url = ?2 AND s.removed = 0)",
            params![reader, feed_url],
            |r| r.get(0),
        )?)
    }

    /// Gives the reader a source with the feed that was just fetched from its
    /// address, `news`. Without a folder it goes into the default one.
    pub fn add_source(
        &mut self,
        reader: i64,
        feed_url: &str,
        folder: Option<i64>,
        news: (&Feed, &Validators),
        next_fetch_at: i64,
        now: i64,
    ) -> Result<Added> {
        let tx = self.conn.transaction()?;
        let folder = match folder {
            Some(id) => a_folder(&tx, reader, id)?,
            None => default_folder(&tx, reader)?,
        };
        let listed = opml::Source {
            title: news.0.title.clone(),
            feed_url: feed_url.into(),
            site_url: news.0.site_url.clone(),
            tags: Vec::new(),
        };
        let added = take_source(&tx, reader, &listed, folder, Some(news), next_fetch_at, now)?;
        if !matches!(added, Added::Exists) {
            bump_rev(&tx, reader)?;
            tx.commit()?;
        }
        Ok(added)
    }

    /// Gives the reader the sources of a file, each in the folder of its
    /// name, which is made after the others when the reader has none. A
    /// folder without a name is the default one. The new sources are fetched
    /// in the next round. Says how many sources were new to the reader and
    /// how many the reader had.
    pub fn import(
        &mut self,
        reader: i64,
        folders: &[opml::Folder],
        now: i64,
    ) -> Result<(usize, usize)> {
        let tx = self.conn.transaction()?;
        let (mut added, mut had) = (0, 0);
        for folder in folders {
            let id = match &folder.name {
                Some(name) => folder_named(&tx, reader, name)?,
                None => default_folder(&tx, reader)?,
            };
            for listed in &folder.sources {
                match take_source(&tx, reader, listed, id, None, now, now)? {
                    Added::Exists => had += 1,
                    Added::New | Added::Revived => added += 1,
                }
            }
        }
        if added > 0 {
            bump_rev(&tx, reader)?;
        }
        tx.commit()?;
        Ok((added, had))
    }

    /// The folders of the reader in their order, each with its sources and
    /// their tags, as a file lists them. The default folder has no name there.
    pub fn outline(&self, reader: i64) -> Result<Vec<opml::Folder>> {
        let folders = self.folders(reader)?;
        let mut tags = tags_by_source(&self.conn, reader)?;
        let mut outline: Vec<opml::Folder> = folders
            .iter()
            .map(|f| opml::Folder {
                name: (!f.is_default).then(|| f.name.clone()),
                sources: Vec::new(),
            })
            .collect();
        let mut sources = self.conn.prepare_cached(
            "SELECT s.folder_id, s.title, f.feed_url, f.site_url, s.id
             FROM source s JOIN feed f ON f.id = s.feed_id
             WHERE s.reader_id = ?1 AND s.removed = 0 ORDER BY s.title COLLATE NOCASE",
        )?;
        let rows = sources.query_map([reader], |r| {
            let listed = opml::Source {
                title: r.get(1)?,
                feed_url: r.get(2)?,
                site_url: r.get(3)?,
                tags: tags.remove(&r.get::<_, i64>(4)?).unwrap_or_default(),
            };
            Ok((r.get::<_, i64>(0)?, listed))
        })?;
        for row in rows {
            let (folder, listed) = row?;
            if let Some(at) = folders.iter().position(|f| f.id == folder) {
                outline[at].sources.push(listed);
            }
        }
        Ok(outline)
    }

    /// Gives a source a new title, a new folder, or both, or nothing when one
    /// of them cannot be done.
    pub fn change_source(
        &mut self,
        reader: i64,
        id: i64,
        title: Option<&str>,
        folder: Option<i64>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        found(tx.execute(
            "UPDATE source SET title = COALESCE(?3, title)
             WHERE reader_id = ?1 AND id = ?2 AND removed = 0",
            params![reader, id, title],
        )?)?;
        if let Some(folder) = folder {
            tx.execute(
                "UPDATE source SET folder_id = ?2 WHERE id = ?1",
                params![id, a_folder(&tx, reader, folder)?],
            )?;
            // What the views hold changes with the folder.
            bump_rev(&tx, reader)?;
        }
        Ok(tx.commit()?)
    }

    /// Gives a source a tag, or takes it away.
    pub fn tag_source(&mut self, reader: i64, id: i64, tag: &str, carried: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM source WHERE reader_id = ?1 AND id = ?2 AND removed = 0)",
            [reader, id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(Error::NotFound);
        }
        if carried {
            tx.execute(ADD_TAG, params![id, tag])?;
        } else {
            tx.execute(
                "DELETE FROM source_tag WHERE source_id = ?1 AND tag = ?2",
                params![id, tag],
            )?;
        }
        bump_rev(&tx, reader)?;
        Ok(tx.commit()?)
    }

    /// The reader's seen entries of a removed source stay in the timeline,
    /// and the unseen ones are kept for the search only. A feed that no
    /// reader has as a source is no longer fetched.
    pub fn remove_source(&mut self, reader: i64, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        found(tx.execute(
            "UPDATE source SET removed = 1 WHERE reader_id = ?1 AND id = ?2 AND removed = 0",
            [reader, id],
        )?)?;
        drop_unseen_of_removed(&tx, reader)?;
        bump_rev(&tx, reader)?;
        Ok(tx.commit()?)
    }

    // Fetching

    /// The feeds to ask now: those that a reader has as a source.
    pub fn due(&self, now: i64) -> Result<Vec<Due>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT id, feed_url, etag, last_modified FROM feed
                 WHERE next_fetch_at <= ?1 AND {HAS_READERS}"
            ))?
            .query_map([now], |r| {
                Ok(Due {
                    id: r.get(0)?,
                    feed_url: r.get(1)?,
                    validators: Validators {
                        etag: r.get(2)?,
                        last_modified: r.get(3)?,
                    },
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Records a round that succeeded. `news` is absent when the feed
    /// answered that nothing has changed.
    pub fn fetched(
        &mut self,
        feed: i64,
        news: Option<(&Feed, &Validators)>,
        next_fetch_at: i64,
        now: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let live = tx
            .query_row(
                &format!("SELECT {HAS_READERS} FROM feed WHERE id = ?1"),
                [feed],
                |r| r.get(0),
            )
            .optional()?;
        if live == Some(true) {
            record_round(&tx, feed, news, next_fetch_at, now)?;
        }
        Ok(tx.commit()?)
    }

    /// How many rounds have failed in a row.
    pub fn failures(&self, feed: i64) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT failures FROM feed WHERE id = ?1", [feed], |r| {
                r.get(0)
            })?)
    }

    pub fn fetch_failed(
        &mut self,
        feed: i64,
        error: &str,
        next_fetch_at: i64,
        now: i64,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE feed SET failures = failures + 1, failing_since = COALESCE(failing_since, ?3),
                    error = ?2, next_fetch_at = ?4
             WHERE id = ?1",
            params![feed, error, now, next_fetch_at],
        )?;
        Ok(())
    }
}

/// True for a feed that a reader has as a source.
const HAS_READERS: &str = "EXISTS (SELECT 1 FROM source WHERE feed_id = feed.id AND removed = 0)";

const UNSEEN_AFTER: &str = "AND t.seen IS NULL AND (t.time, t.entry_id) > (?5, ?6)
    ORDER BY t.time, t.entry_id LIMIT ?7";

const ADD_FOLDER: &str = "INSERT INTO folder (reader_id, name, position)
    VALUES (?1, ?2, (SELECT MAX(position) + 1 FROM folder WHERE reader_id = ?1))";

/// Gives the source ?1 the tag ?2, unless it has it.
const ADD_TAG: &str = "INSERT OR IGNORE INTO source_tag (source_id, tag) VALUES (?1, ?2)";

/// The tags of the reader's sources, by the id of the source, each list in
/// the order of the names.
fn tags_by_source(conn: &Connection, reader: i64) -> rusqlite::Result<HashMap<i64, Vec<String>>> {
    let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
    let mut rows = conn.prepare_cached(
        "SELECT g.source_id, g.tag FROM source_tag g JOIN source s ON s.id = g.source_id
         WHERE s.reader_id = ?1 AND s.removed = 0 ORDER BY g.tag COLLATE NOCASE",
    )?;
    for row in rows.query_map([reader], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (source, tag) = row?;
        tags.entry(source).or_default().push(tag);
    }
    Ok(tags)
}

/// The reader's folder of this name, made after the others when there is none.
fn folder_named(tx: &Transaction, reader: i64, name: &str) -> Result<i64> {
    let id = tx
        .query_row(
            "SELECT id FROM folder WHERE reader_id = ?1 AND name = ?2",
            params![reader, name],
            |r| r.get(0),
        )
        .optional()?;
    match id {
        Some(id) => Ok(id),
        None => {
            tx.execute(ADD_FOLDER, params![reader, name])?;
            Ok(tx.last_insert_rowid())
        }
    }
}

/// Gives the reader a source in a folder, with the tags that are listed
/// and the news of its feed when they were just fetched. The entries of the
/// feed's last day that are stored enter the reader's timeline. The source
/// of a new feed, or of one that no reader had, has its entries from the
/// first round. A source that the reader had removed comes back with its
/// tags of then.
fn take_source(
    tx: &Transaction,
    reader: i64,
    listed: &opml::Source,
    folder: i64,
    news: Option<(&Feed, &Validators)>,
    next_fetch_at: i64,
    now: i64,
) -> Result<Added> {
    tx.execute(
        "INSERT INTO feed (feed_url, site_url, next_fetch_at) VALUES (?1, ?2, ?3)
         ON CONFLICT DO NOTHING",
        params![listed.feed_url, listed.site_url, next_fetch_at],
    )?;
    let id: i64 = tx.query_row(
        "SELECT id FROM feed WHERE feed_url = ?1",
        [&listed.feed_url],
        |r| r.get(0),
    )?;
    let removed: Option<bool> = tx
        .query_row(
            "SELECT removed FROM source WHERE reader_id = ?1 AND feed_id = ?2",
            [reader, id],
            |r| r.get(0),
        )
        .optional()?;

    if removed == Some(false) {
        return Ok(Added::Exists);
    }
    // The readers who have the feed get its news as from any round.
    if news.is_some() {
        record_round(tx, id, news, next_fetch_at, now)?;
    } else {
        // The feed has not been fetched while nobody had it. Its next round
        // is a first one again, and comes now, also when the last ones failed.
        tx.execute(
            &format!(
                "UPDATE feed SET fetched_at = NULL, next_fetch_at = ?2, failures = 0,
                        failing_since = NULL, error = NULL
                 WHERE id = ?1 AND NOT {HAS_READERS}"
            ),
            [id, next_fetch_at],
        )?;
    }
    let added = match removed {
        Some(_) => {
            tx.execute(
                "UPDATE source SET removed = 0, folder_id = ?3, added_at = ?4
                 WHERE reader_id = ?1 AND feed_id = ?2",
                params![reader, id, folder, now],
            )?;
            Added::Revived
        }
        None => {
            tx.execute(
                "INSERT INTO source (reader_id, feed_id, title, folder_id, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![reader, id, listed.title, folder, now],
            )?;
            Added::New
        }
    };
    let source: i64 = tx.query_row(
        "SELECT id FROM source WHERE reader_id = ?1 AND feed_id = ?2",
        [reader, id],
        |r| r.get(0),
    )?;
    let mut tag = tx.prepare_cached(ADD_TAG)?;
    for name in &listed.tags {
        tag.execute(params![source, name])?;
    }
    tx.execute(
        &format!(
            "INSERT INTO timeline (reader_id, entry_id, time, hidden)
             SELECT r.id, e.id, e.time, {} FROM entry e JOIN reader r ON r.id = ?1
             WHERE e.feed_id = ?2 AND e.published_at IS NOT NULL AND e.time >= ?3
             ON CONFLICT DO NOTHING",
            arriving()
        ),
        params![reader, id, now - FIRST_DAY],
    )?;
    Ok(added)
}

/// Records a round that succeeded.
fn record_round(
    tx: &Transaction,
    feed: i64,
    news: Option<(&Feed, &Validators)>,
    next_fetch_at: i64,
    now: i64,
) -> Result<()> {
    let first: bool = tx.query_row(
        "SELECT fetched_at IS NULL FROM feed WHERE id = ?1",
        [feed],
        |r| r.get(0),
    )?;
    tx.execute(
        "UPDATE feed SET fetched_at = ?2, next_fetch_at = ?3, failures = 0,
                failing_since = NULL, error = NULL
         WHERE id = ?1",
        params![feed, now, next_fetch_at],
    )?;
    if let Some((news, validators)) = news {
        tx.execute(
            "UPDATE feed SET etag = ?2, last_modified = ?3 WHERE id = ?1",
            params![feed, validators.etag, validators.last_modified],
        )?;
        put_entries(tx, feed, &news.entries, first, now)?;
    }
    Ok(())
}

/// Stores the entries of one fetch, the `first` of the feed or a later one.
/// A known entry takes the new text and keeps its place and its marks. A new
/// one enters the timeline of every reader who has the feed as a source,
/// unless it was published more than a day before the source was added.
fn put_entries(
    tx: &Transaction,
    feed: i64,
    entries: &[Entry],
    first: bool,
    now: i64,
) -> Result<()> {
    // The parser gives the newest entry first, and ids have to grow with
    // time, also among entries with one time or with none.
    let mut entries: Vec<&Entry> = entries.iter().rev().collect();
    entries.sort_by_key(|e| e.published_at.unwrap_or(i64::MAX));

    // Some sites give an entry a new id when they change it. An entry with
    // an id that is not stored takes over the stored entry with its link and
    // with its time of publication or its headline. A feed that lists one
    // entry at a time under one link, such as a comic of the day, so gives a
    // new entry each time. A link that the feed lists more than once, as a
    // podcast does with the page of the show, tells nothing. Nor does the
    // link of an entry with a discussion: there the id names the discussion,
    // and an article that is discussed again is another entry.
    let mut listed: HashMap<&str, usize> = HashMap::new();
    for link in entries.iter().filter_map(|e| e.link.as_deref()) {
        *listed.entry(link).or_default() += 1;
    }
    let mut stored = tx.prepare("SELECT 1 FROM entry WHERE feed_id = ?1 AND id_in_feed = ?2")?;
    let mut take_over = tx.prepare(
        "UPDATE entry SET id_in_feed = ?3
         WHERE id = (SELECT MAX(id) FROM entry WHERE feed_id = ?1 AND link = ?2
                     AND (published_at = ?4 OR headline = ?5))",
    )?;

    // Other sites change the link with the id, and the time of publication
    // stays. An entry with an id that is not stored takes over the stored
    // entry with its time, when that is the only one and the feed has
    // stopped listing it. A time that the feed lists more than once tells
    // nothing.
    let ids: HashSet<&str> = entries.iter().map(|e| e.id_in_feed.as_str()).collect();
    let mut timed: HashMap<i64, usize> = HashMap::new();
    for time in entries.iter().filter_map(|e| e.published_at) {
        *timed.entry(time).or_default() += 1;
    }
    let mut published = tx.prepare(
        "SELECT id, id_in_feed FROM entry WHERE feed_id = ?1 AND published_at = ?2 LIMIT 2",
    )?;
    let mut rename = tx.prepare("UPDATE entry SET id_in_feed = ?2 WHERE id = ?1")?;

    let mut put = tx.prepare(
        "INSERT INTO entry (feed_id, id_in_feed, link, discussion_link, headline, description,
                            published_at, arrived_at, time, picture)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (feed_id, id_in_feed) DO UPDATE
         SET link = excluded.link, discussion_link = excluded.discussion_link,
             headline = excluded.headline, description = excluded.description,
             picture = excluded.picture
         WHERE link IS NOT excluded.link OR discussion_link IS NOT excluded.discussion_link
            OR headline <> excluded.headline OR description <> excluded.description
            OR picture IS NOT excluded.picture
         RETURNING id",
    )?;
    let mut index = tx.prepare(INDEX)?;
    let mut show = tx.prepare(&format!(
        "INSERT INTO timeline (reader_id, entry_id, time, hidden)
         SELECT s.reader_id, e.id, ?3, {}
         FROM source s JOIN reader r ON r.id = s.reader_id JOIN entry e ON e.id = ?2
         WHERE s.feed_id = ?1 AND s.removed = 0 AND ?4 >= s.added_at - ?5",
        arriving()
    ))?;
    for e in entries {
        let mut known = stored.exists(params![feed, e.id_in_feed])?;
        if !known
            && let Some(link) = e.link.as_deref().filter(|&link| listed[link] == 1)
            && e.discussion_link.is_none()
        {
            let same = params![feed, link, e.id_in_feed, e.published_at, e.headline];
            known = take_over.execute(same)? == 1;
        }
        if !known && let Some(at) = e.published_at.filter(|at| timed[at] == 1) {
            let then: Vec<(i64, String)> = published
                .query_map(params![feed, at], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            if let [(id, old)] = then.as_slice()
                && !ids.contains(old.as_str())
            {
                rename.execute(params![id, e.id_in_feed])?;
                known = true;
            }
        }
        let time = e.published_at.filter(|&t| t <= now).unwrap_or(now);
        let entry = params![
            feed,
            e.id_in_feed,
            e.link,
            e.discussion_link,
            e.headline,
            e.description,
            e.published_at,
            now,
            time,
            e.picture
        ];
        // The id of the entry, when it is new or has changed.
        let written: Option<i64> = put.query_row(entry, |r| r.get(0)).optional()?;
        if let Some(id) = written {
            index.execute(params![id, words::of_headline(&e.headline)])?;
            // An entry without a date is as new as its arrival, except in
            // the first round, which brings entries of any age.
            let published = e.published_at.or((!first).then_some(now));
            if !known {
                show.execute(params![feed, id, time, published, FIRST_DAY])?;
            }
        }
    }
    Ok(())
}

/// What a removed source left unseen leaves the timeline of the reader. An
/// article that it had brought first shows under the next source that has
/// brought it.
fn drop_unseen_of_removed(conn: &Connection, reader: i64) -> rusqlite::Result<()> {
    let dropped = conn.execute(
        "DELETE FROM timeline
         WHERE reader_id = ?1 AND seen IS NULL
           AND entry_id IN (SELECT t.entry_id FROM timeline t
                            JOIN entry e ON e.id = t.entry_id
                            JOIN source s ON s.reader_id = t.reader_id AND s.feed_id = e.feed_id
                            WHERE t.reader_id = ?1 AND t.seen IS NULL AND s.removed = 1)",
        [reader],
    )?;
    if dropped > 0 {
        conn.execute(
            &format!(
                "UPDATE timeline SET hidden = h.hidden
                 FROM (SELECT t.entry_id, {HIDDEN} AS hidden FROM timeline t
                       JOIN entry e ON e.id = t.entry_id JOIN reader r ON r.id = t.reader_id
                       WHERE t.reader_id = ?1 AND t.seen IS NULL AND t.hidden = {COPY}
                         AND NOT EXISTS (SELECT 1 {TWINS}
                                         AND (w.hidden <> {COPY} OR w.entry_id < t.entry_id))) h
                 WHERE timeline.reader_id = ?1 AND timeline.entry_id = h.entry_id"
            ),
            [reader],
        )?;
    }
    Ok(())
}

/// After entries have returned to unseen: those of a removed source leave,
/// and a press of "to newest" can no longer be undone.
fn changed_marks(conn: &Connection, reader: i64) -> rusqlite::Result<()> {
    drop_unseen_of_removed(conn, reader)?;
    conn.execute(
        "UPDATE reader SET undo_last = 0, rev = rev + 1 WHERE id = ?1",
        [reader],
    )
    .map(drop)
}

fn default_folder(conn: &Connection, reader: i64) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT id FROM folder WHERE reader_id = ?1 AND is_default = 1",
        [reader],
        |r| r.get(0),
    )
}

/// The last place given out in the reader's order of seeing. The query is
/// written so that it reads one row of the index of seen entries.
fn last_place(conn: &Connection, reader: i64) -> rusqlite::Result<i64> {
    let last = conn
        .query_row(LAST_PLACE, [reader], |r| r.get(0))
        .optional()?;
    Ok(last.unwrap_or(0))
}

const LAST_PLACE: &str = "SELECT seen FROM timeline
    WHERE reader_id = ?1 AND seen IS NOT NULL ORDER BY seen DESC LIMIT 1";

/// The places that the reader's last press of "to newest" gave out, while
/// no entry has been seen after it.
fn undo(conn: &Connection, reader: i64) -> rusqlite::Result<Option<(i64, i64)>> {
    let (first, last): (i64, i64) = conn.query_row(
        "SELECT undo_first, undo_last FROM reader WHERE id = ?1",
        [reader],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((last > 0 && last == last_place(conn, reader)?).then_some((first, last)))
}

/// Gives the index of the search the entries that it lacks: all of them
/// after a migration that emptied the index.
fn index_headlines(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    let indexed: i64 = tx.query_row(
        "SELECT COALESCE(MAX(rowid), 0) FROM headline_index",
        [],
        |r| r.get(0),
    )?;
    {
        let mut lacking = tx.prepare("SELECT id, headline FROM entry WHERE id > ?1")?;
        let mut index = tx.prepare(INDEX)?;
        let mut entries = lacking.query([indexed])?;
        while let Some(entry) = entries.next()? {
            let headline: String = entry.get(1)?;
            index.execute(params![
                entry.get::<_, i64>(0)?,
                words::of_headline(&headline)
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// The version of the schema that the file has, 0 for an empty one.
pub fn schema_of(conn: &Connection) -> rusqlite::Result<u32> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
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
    for (n, sql) in (1u32..).zip(MIGRATIONS).skip(done as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
            return Err(Error::BrokenMigration(n));
        }
        tx.pragma_update(None, "user_version", n)?;
        tx.commit()?;
    }
    Ok(())
}

fn name_taken(e: rusqlite::Error) -> Error {
    match e.sqlite_error_code() {
        Some(ErrorCode::ConstraintViolation) => Error::NameTaken,
        _ => Error::Db(e),
    }
}

/// A change that touched no row named something that is not there.
fn found(rows: usize) -> Result<()> {
    if rows == 0 {
        Err(Error::NotFound)
    } else {
        Ok(())
    }
}

/// The id, when the reader has a folder with it.
fn a_folder(conn: &Connection, reader: i64, id: i64) -> Result<i64> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM folder WHERE reader_id = ?1 AND id = ?2)",
        [reader, id],
        |r| r.get(0),
    )?;
    if exists {
        Ok(id)
    } else {
        Err(Error::NoSuchFolder)
    }
}

fn rev(conn: &Connection, reader: i64) -> rusqlite::Result<i64> {
    conn.query_row("SELECT rev FROM reader WHERE id = ?1", [reader], |r| {
        r.get(0)
    })
}

fn bump_rev(conn: &Connection, reader: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE reader SET rev = rev + 1 WHERE id = ?1", [reader])
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const HOUR: i64 = 3600;
    const ALL: View = View {
        folder: None,
        tag: None,
        source: None,
    };
    /// The owner, whom every file has, and a reader who was invited.
    const ME: i64 = 1;
    const GUEST: i64 = 2;

    fn entry(id: &str, published_at: Option<i64>) -> Entry {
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

    fn feed(entries: Vec<Entry>) -> Feed {
        Feed {
            title: "Example".into(),
            site_url: None,
            entries,
        }
    }

    fn add(s: &mut Store, url: &str, folder: Option<i64>, f: &Feed, now: i64) -> Result<Added> {
        s.add_source(ME, url, folder, (f, &Validators::default()), now, now)
    }

    fn fetched(s: &mut Store, f: &Feed, now: i64) {
        s.fetched(1, Some((f, &Validators::default())), now, now)
            .unwrap();
    }

    /// A store with one source "a" that has the entries a1, a2, a3, an hour apart.
    fn store() -> Store {
        let mut s = Store::open(":memory:").unwrap();
        let f = feed(vec![
            entry("a3", Some(NOW - HOUR)),
            entry("a2", Some(NOW - 2 * HOUR)),
            entry("a1", Some(NOW - 3 * HOUR)),
        ]);
        add(&mut s, "https://example.org/a", None, &f, NOW).unwrap();
        s
    }

    fn headlines(cards: &[Card]) -> Vec<&str> {
        cards.iter().map(|c| c.headline.as_str()).collect()
    }

    fn unseen(s: &Store, view: View) -> Vec<String> {
        s.unseen(ME, view, 0, 0)
            .unwrap()
            .0
            .into_iter()
            .map(|c| c.headline)
            .collect()
    }

    fn seen(s: &Store, view: View) -> Vec<String> {
        s.seen(ME, view, None)
            .unwrap()
            .0
            .into_iter()
            .map(|c| c.headline)
            .collect()
    }

    fn id(s: &Store, headline: &str) -> i64 {
        s.conn
            .query_row(
                "SELECT id FROM entry WHERE headline = ?1",
                [headline],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn the_last_fetch_is_the_last_one_that_succeeded() {
        let mut s = store();
        assert_eq!(s.fetched_at(ME).unwrap(), Some(NOW));
        s.fetch_failed(1, "down", NOW + 2 * HOUR, NOW + HOUR)
            .unwrap();
        assert_eq!(s.fetched_at(ME).unwrap(), Some(NOW));
        s.fetched(1, None, NOW + 3 * HOUR, NOW + 2 * HOUR).unwrap();
        assert_eq!(s.fetched_at(ME).unwrap(), Some(NOW + 2 * HOUR));
        s.remove_source(ME, 1).unwrap();
        assert_eq!(s.fetched_at(ME).unwrap(), None);
    }

    #[test]
    fn new_source_brings_its_last_day() {
        let mut s = Store::open(":memory:").unwrap();
        let f = feed(vec![
            entry("fresh", Some(NOW - HOUR)),
            entry("edge", Some(NOW - FIRST_DAY)),
            entry("old", Some(NOW - FIRST_DAY - 1)),
            entry("timeless", None),
            entry("future", Some(NOW + HOUR)),
        ]);
        add(&mut s, "https://example.org/a", None, &f, NOW).unwrap();
        assert_eq!(unseen(&s, ALL), ["edge", "fresh", "future"]);
        // A time in the future gives way to the time of arrival.
        let future = s.unseen(ME, ALL, 0, 0).unwrap().0.pop().unwrap();
        assert_eq!(future.time, NOW);
    }

    /// Gives the owner a source from a file.
    fn import(s: &mut Store, feed_url: &str, now: i64) {
        let listed = opml::Source {
            title: "A".into(),
            feed_url: feed_url.into(),
            site_url: None,
            tags: Vec::new(),
        };
        let folder = opml::Folder {
            name: None,
            sources: vec![listed],
        };
        s.import(ME, &[folder], now).unwrap();
    }

    #[test]
    fn a_feed_that_nobody_had_comes_back_as_a_new_one() {
        let mut s = store();
        s.remove_source(ME, 1).unwrap();
        let later = NOW + 90 * FIRST_DAY;
        import(&mut s, "https://example.org/a", later);
        fetched(&mut s, &feed(vec![entry("timeless", None)]), later);
        assert!(!unseen(&s, ALL).contains(&"timeless".to_string()));
    }

    #[test]
    fn a_feed_that_failed_before_nobody_had_it_is_asked_anew() {
        let mut s = store();
        s.fetch_failed(1, "HTTP 404", NOW + 12 * HOUR, NOW).unwrap();
        s.remove_source(ME, 1).unwrap();
        import(&mut s, "https://example.org/a", NOW + HOUR);
        assert_eq!(s.due(NOW + HOUR).unwrap().len(), 1);
        assert_eq!(s.failures(1).unwrap(), 0);
        let source = &s.sources(ME).unwrap()[0];
        assert_eq!((source.failing_since, &source.error), (None, &None));
    }

    #[test]
    fn an_old_entry_with_a_time_ahead_does_not_come_with_a_new_source() {
        let mut s = store();
        assert_eq!(s.invite("invitation", NOW + HOUR).unwrap(), GUEST);
        let f = feed(vec![entry("a4", Some(NOW + 90 * FIRST_DAY))]);
        fetched(&mut s, &f, NOW);
        let later = NOW + 60 * FIRST_DAY;
        let news = (&feed(vec![]), &Validators::default());
        s.add_source(GUEST, "https://example.org/a", None, news, later, later)
            .unwrap();
        assert!(s.unseen(GUEST, ALL, 0, 0).unwrap().0.is_empty());
    }

    #[test]
    fn imported_sources_go_into_their_folders_and_bring_their_last_day() {
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        let listed = |title: &str, feed_url: &str| opml::Source {
            title: title.into(),
            feed_url: feed_url.into(),
            site_url: None,
            tags: Vec::new(),
        };
        let folders = [
            opml::Folder {
                name: None,
                sources: vec![listed("A again", "https://example.org/a")],
            },
            opml::Folder {
                name: Some("Photo".into()),
                sources: vec![listed("B", "https://example.org/b")],
            },
            opml::Folder {
                name: Some("Music".into()),
                sources: vec![listed("C", "https://example.org/c")],
            },
        ];
        assert_eq!(s.import(ME, &folders, NOW).unwrap(), (2, 1));
        let folders: Vec<String> = s.folders(ME).unwrap().into_iter().map(|f| f.name).collect();
        assert_eq!(folders, ["Default", "Photo", "Music"]);
        let sources: Vec<(String, i64)> = (s.sources(ME).unwrap().into_iter())
            .map(|source| (source.title, source.folder_id))
            .collect();
        let sources: Vec<(&str, i64)> = sources.iter().map(|(t, f)| (t.as_str(), *f)).collect();
        assert_eq!(sources, [("B", 2), ("C", 3), ("Example", 1)]);

        // The feed is asked in the next round, which brings the same entries
        // as adding the source does. The later rounds bring what is new.
        let b: i64 = s
            .conn
            .query_row(
                "SELECT id FROM feed WHERE feed_url = 'https://example.org/b'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let photo = View {
            folder: Some(2),
            ..ALL
        };
        let mut f = feed(vec![
            entry("fresh", Some(NOW - HOUR)),
            entry("old", Some(NOW - FIRST_DAY - 1)),
            entry("timeless", None),
        ]);
        let none = Validators::default();
        s.fetched(b, Some((&f, &none)), NOW + HOUR, NOW + HOUR)
            .unwrap();
        assert_eq!(unseen(&s, photo), ["fresh"]);
        f.entries.push(entry("later", None));
        f.entries.push(entry("long ago", Some(NOW - 2 * FIRST_DAY)));
        s.fetched(b, Some((&f, &none)), NOW + 2 * HOUR, NOW + 2 * HOUR)
            .unwrap();
        assert_eq!(unseen(&s, photo), ["fresh", "later"]);
    }

    #[test]
    fn later_fetches_bring_everything_and_keep_known_entries() {
        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        let mut changed = entry("a1", Some(NOW - 3 * HOUR));
        changed.headline = "a1 changed".into();
        let f = feed(vec![
            changed,
            entry("a4", None),
            entry("a0", Some(NOW - 5 * HOUR)),
        ]);
        fetched(&mut s, &f, NOW);

        assert_eq!(seen(&s, ALL), ["a1 changed"]);
        // a0 arrived late with an early time and comes first among the unseen.
        // a4 has no time and takes the time of its arrival.
        assert_eq!(unseen(&s, ALL), ["a0", "a2", "a3", "a4"]);
    }

    #[test]
    fn seen_entries_keep_the_order_of_seeing() {
        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a2"), id(&s, "a1")]).unwrap();
        s.mark_seen(ME, &[id(&s, "a1"), 999]).unwrap();
        assert_eq!(seen(&s, ALL), ["a2", "a1"]);
        assert_eq!(unseen(&s, ALL), ["a3"]);
    }

    #[test]
    fn rev_grows_only_when_a_mark_changes() {
        let mut s = store();
        let before = s.rev(ME).unwrap();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        assert_eq!(s.rev(ME).unwrap(), before + 1);
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        assert_eq!(s.rev(ME).unwrap(), before + 1);
    }

    #[test]
    fn to_newest_marks_what_had_arrived_and_can_be_undone() {
        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        let head = s.head().unwrap();
        fetched(&mut s, &feed(vec![entry("a4", Some(NOW))]), NOW);

        s.skip_to_newest(ME, ALL, head).unwrap();
        assert_eq!(seen(&s, ALL), ["a1", "a2", "a3"]);
        assert_eq!(unseen(&s, ALL), ["a4"]);

        assert!(s.can_undo(ME).unwrap());
        assert!(s.undo(ME).unwrap());
        assert_eq!(seen(&s, ALL), ["a1"]);
        assert_eq!(unseen(&s, ALL), ["a2", "a3", "a4"]);
        assert!(!s.undo(ME).unwrap());
    }

    #[test]
    fn undo_is_refused_once_another_entry_is_seen() {
        let mut s = store();
        let head = s.head().unwrap();
        fetched(&mut s, &feed(vec![entry("a4", Some(NOW))]), NOW);
        s.skip_to_newest(ME, ALL, head).unwrap();
        s.mark_seen(ME, &[id(&s, "a4")]).unwrap();
        assert!(!s.undo(ME).unwrap());
        assert_eq!(seen(&s, ALL), ["a1", "a2", "a3", "a4"]);
    }

    #[test]
    fn read_from_returns_the_entry_and_the_later_ones_of_the_view() {
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        let photo = View {
            folder: Some(2),
            ..ALL
        };
        let f = feed(vec![
            entry("b1", Some(NOW - 150 * 60)),
            entry("b2", Some(NOW - 90 * 60)),
        ]);
        add(&mut s, "https://example.org/b", Some(2), &f, NOW).unwrap();
        let ids = ["a1", "b1", "a2", "b2", "a3"].map(|h| id(&s, h));

        s.mark_seen(ME, &ids).unwrap();
        s.read_from(ME, photo, id(&s, "a2")).unwrap();
        assert_eq!(seen(&s, ALL), ["a1", "b1", "a2", "a3"]);
        assert_eq!(unseen(&s, ALL), ["b2"]);

        s.read_from(ME, ALL, id(&s, "b1")).unwrap();
        assert_eq!(seen(&s, ALL), ["a1"]);
        assert_eq!(unseen(&s, ALL), ["b1", "a2", "b2", "a3"]);

        // An unseen entry names no place, and nothing changes.
        let rev = s.rev(ME).unwrap();
        s.read_from(ME, ALL, id(&s, "a3")).unwrap();
        assert_eq!(s.rev(ME).unwrap(), rev);
    }

    #[test]
    fn read_from_ends_the_undo_of_to_newest() {
        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        s.skip_to_newest(ME, ALL, s.head().unwrap()).unwrap();
        s.read_from(ME, ALL, id(&s, "a3")).unwrap();
        // a3 takes again the place that the press of "to newest" gave it.
        s.mark_seen(ME, &[id(&s, "a3")]).unwrap();
        assert!(!s.undo(ME).unwrap());
        assert_eq!(seen(&s, ALL), ["a1", "a2", "a3"]);
    }

    #[test]
    fn folder_shows_the_sources_that_are_in_it_now() {
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        let photo = View {
            folder: Some(2),
            ..ALL
        };
        let f = feed(vec![entry("b1", Some(NOW - 90 * 60))]);
        add(&mut s, "https://example.org/b", Some(2), &f, NOW).unwrap();

        assert_eq!(unseen(&s, photo), ["b1"]);
        assert_eq!(unseen(&s, ALL), ["a1", "a2", "b1", "a3"]);

        // Seen marks are one for all views.
        s.mark_seen(ME, &[id(&s, "b1")]).unwrap();
        assert_eq!(seen(&s, ALL), ["b1"]);

        s.skip_to_newest(ME, photo, s.head().unwrap()).unwrap();
        assert_eq!(unseen(&s, ALL), ["a1", "a2", "a3"]);

        s.change_source(ME, 1, None, Some(2)).unwrap();
        assert_eq!(unseen(&s, photo), ["a1", "a2", "a3"]);

        s.remove_folder(ME, 2).unwrap();
        assert!(matches!(s.remove_folder(ME, 1), Err(Error::DefaultFolder)));
        assert!(matches!(s.remove_folder(ME, 2), Err(Error::NotFound)));
        assert_eq!(
            s.sources(ME)
                .unwrap()
                .iter()
                .map(|s| s.folder_id)
                .collect::<Vec<_>>(),
            [1, 1]
        );
    }

    #[test]
    fn a_source_has_a_timeline_of_its_own() {
        let mut s = store();
        let f = feed(vec![
            entry("b1", Some(NOW - 90 * 60)),
            entry("b2", Some(NOW - 60)),
        ]);
        add(&mut s, "https://example.org/b", None, &f, NOW).unwrap();
        let b = View {
            source: Some(2),
            ..ALL
        };
        assert_eq!(unseen(&s, b), ["b1", "b2"]);
        assert_eq!(s.count_unseen(ME, b).unwrap().sources[&2], 2);

        // Seen marks are one for all views, and "to newest" keeps to the source.
        s.mark_seen(ME, &[id(&s, "a1"), id(&s, "b1")]).unwrap();
        assert_eq!(seen(&s, b), ["b1"]);
        s.skip_to_newest(ME, b, s.head().unwrap()).unwrap();
        assert_eq!(seen(&s, ALL), ["a1", "b1", "b2"]);
        assert_eq!(unseen(&s, ALL), ["a2", "a3"]);
        s.read_from(ME, b, id(&s, "b1")).unwrap();
        assert_eq!(seen(&s, ALL), ["a1"]);
        assert_eq!(unseen(&s, b), ["b1", "b2"]);

        let sought = words::sought("b2").unwrap();
        let (cards, _) = s.search(ME, b, &sought, true, None).unwrap();
        assert_eq!(cards[0].source_id, Some(2));
        let a = View {
            source: Some(1),
            ..ALL
        };
        assert!(s.search(ME, a, &sought, true, None).unwrap().0.is_empty());

        // A removed source has no timeline to go to, and its entries say so.
        s.remove_source(ME, 2).unwrap();
        assert!(s.titles(ME).unwrap().iter().all(|s| s.id != 2));
        let (cards, _) = s.search(ME, ALL, &sought, true, None).unwrap();
        assert_eq!(cards[0].source_id, None);
    }

    /// Tag names as the API passes them on.
    fn tags(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn unseen_entries_are_counted_as_the_views_behind_the_links_hold_them() {
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        let mut f = feed(vec![entry("b1", Some(NOW)), entry("b2", Some(NOW))]);
        f.entries[1].link = Some("https://www.youtube.com/shorts/b2".into());
        add(&mut s, "https://example.org/b", Some(2), &f, NOW).unwrap();
        s.tag_source(ME, 1, "News", true).unwrap();
        for source in [1, 2] {
            s.tag_source(ME, source, "Video", true).unwrap();
        }

        let counted = |s: &Store, folder, tag| {
            let unseen = s.count_unseen(ME, View { folder, tag, ..ALL }).unwrap();
            let tags: Vec<_> = unseen.tags.into_iter().collect();
            (unseen.all, Vec::from_iter(unseen.folders), tags)
        };
        let named = |names: &[(&str, i64)]| -> Vec<(String, i64)> {
            names.iter().map(|(n, c)| (n.to_string(), *c)).collect()
        };
        // The Short is hidden, and the views leave it out.
        let both = named(&[("News", 3), ("Video", 4)]);
        assert_eq!(counted(&s, None, None), (4, vec![(1, 3), (2, 1)], both));
        // A folder keeps the tag of the view, and a tag its folder.
        let (all, folders, _) = counted(&s, None, Some("News"));
        assert_eq!((all, folders), (3, vec![(1, 3)]));
        let (all, _, tags) = counted(&s, Some(2), None);
        assert_eq!((all, tags), (4, named(&[("Video", 1)])));

        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        s.show_shorts(ME, true).unwrap();
        let both = named(&[("News", 2), ("Video", 4)]);
        assert_eq!(counted(&s, None, None), (4, vec![(1, 2), (2, 2)], both));
    }

    #[test]
    fn an_article_that_two_sources_bring_shows_once_under_the_first() {
        let mut s = store();
        let sorted = |mut names: Vec<String>| {
            names.sort();
            names
        };
        // b1 is the article a2 again, and comes when the source b is added.
        let mut b = feed(vec![entry("b1", Some(NOW)), entry("b2", Some(NOW))]);
        b.entries[0].link = Some("https://example.org/a2".into());
        add(&mut s, "https://example.org/b", None, &b, NOW).unwrap();
        assert_eq!(sorted(unseen(&s, ALL)), ["a1", "a2", "a3", "b2"]);
        // a4 is the article b2 again, and comes with a later round of a.
        let mut a = feed(vec![entry("a4", Some(NOW + HOUR))]);
        a.entries[0].link = Some("https://example.org/b2".into());
        fetched(&mut s, &a, NOW + HOUR);
        assert_eq!(sorted(unseen(&s, ALL)), ["a1", "a2", "a3", "b2"]);
        let sought = words::sought("b1").unwrap();
        assert!(s.search(ME, ALL, &sought, true, None).unwrap().0.is_empty());

        // The settings leave a copy hidden.
        s.show_shorts(ME, true).unwrap();
        assert_eq!(sorted(unseen(&s, ALL)), ["a1", "a2", "a3", "b2"]);
        // An article that a removed source had brought first shows under the
        // next one, unless it has been seen.
        s.mark_seen(ME, &[id(&s, "a2")]).unwrap();
        s.remove_source(ME, 2).unwrap();
        assert_eq!(sorted(unseen(&s, ALL)), ["a1", "a3", "a4"]);

        // The search finds an article once, among the past entries too: the
        // one in the timeline, else the one that came first.
        let found = |s: &Store, words: &str| {
            let sought = words::sought(words).unwrap();
            let cards = s.search(ME, ALL, &sought, true, None).unwrap().0;
            cards.into_iter().map(|c| c.headline).collect::<Vec<_>>()
        };
        assert!(found(&s, "b2").is_empty());
        let old = |name: &str, link: &str| {
            let mut e = entry(name, Some(NOW - 72 * HOUR));
            e.link = Some(format!("https://example.org/{link}"));
            e
        };
        let c = feed(vec![old("c1", "a2"), old("c2", "x")]);
        add(&mut s, "https://example.org/c", None, &c, NOW).unwrap();
        let d = feed(vec![old("d1", "x")]);
        add(&mut s, "https://example.org/d", None, &d, NOW).unwrap();
        assert!(found(&s, "c1").is_empty());
        assert_eq!(found(&s, "c2"), ["c2"]);
        assert!(found(&s, "d1").is_empty());
    }

    #[test]
    fn a_tag_narrows_a_view_to_the_sources_that_carry_it() {
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        let f = feed(vec![entry("b1", Some(NOW - 90 * 60))]);
        add(&mut s, "https://example.org/b", Some(2), &f, NOW).unwrap();
        let view = |folder, tag| View { folder, tag, ..ALL };
        let video = view(None, Some("Video"));
        let photo_video = view(Some(2), Some("Video"));
        assert!(unseen(&s, video).is_empty());

        let rev = s.rev(ME).unwrap();
        s.tag_source(ME, 1, "Video", true).unwrap();
        s.tag_source(ME, 1, "News", true).unwrap();
        s.tag_source(ME, 2, "Video", true).unwrap();
        // The source has it already.
        s.tag_source(ME, 2, "Video", true).unwrap();
        assert!(s.rev(ME).unwrap() > rev);
        assert_eq!(s.tags(ME).unwrap(), ["News", "Video"]);
        assert_eq!(unseen(&s, video), ["a1", "a2", "b1", "a3"]);
        assert_eq!(unseen(&s, photo_video), ["b1"]);
        assert!(unseen(&s, view(None, Some("video"))).is_empty());

        s.skip_to_newest(ME, photo_video, s.head().unwrap())
            .unwrap();
        assert_eq!(seen(&s, ALL), ["b1"]);
        s.read_from(ME, video, id(&s, "b1")).unwrap();
        assert_eq!(unseen(&s, ALL), ["a1", "a2", "b1", "a3"]);

        s.tag_source(ME, 1, "Video", false).unwrap();
        assert_eq!(unseen(&s, video), ["b1"]);
        let carried: Vec<(i64, Vec<String>)> = s
            .sources(ME)
            .unwrap()
            .into_iter()
            .map(|s| (s.id, s.tags))
            .collect();
        assert!(carried.contains(&(1, tags(&["News"]))), "{carried:?}");
        assert!(carried.contains(&(2, tags(&["Video"]))), "{carried:?}");

        // A removed source takes its tags out of the list, and back when it returns.
        s.remove_source(ME, 2).unwrap();
        assert_eq!(s.tags(ME).unwrap(), ["News"]);
        add(&mut s, "https://example.org/b", None, &f, NOW + HOUR).unwrap();
        assert_eq!(s.tags(ME).unwrap(), ["News", "Video"]);
    }

    #[test]
    fn the_shorts_of_youtube_stay_out_of_the_views_until_the_reader_shows_them() {
        let mut s = store();
        let mut short = entry("short", Some(NOW - 90 * 60));
        short.link = Some("https://www.youtube.com/shorts/abc".into());
        let channel = "https://www.youtube.com/feeds/videos.xml?channel_id=x";
        add(&mut s, channel, None, &feed(vec![short]), NOW).unwrap();
        assert!(!s.shorts_shown(ME).unwrap());
        assert_eq!(unseen(&s, ALL), ["a1", "a2", "a3"]);

        // What the reader skips is what the view shows, and the search finds the rest.
        s.skip_to_newest(ME, ALL, s.head().unwrap()).unwrap();
        let sought = words::sought("short").unwrap();
        assert_eq!(
            headlines(&s.search(ME, ALL, &sought, true, None).unwrap().0),
            ["short"]
        );
        assert!(
            s.search(ME, ALL, &sought, false, None)
                .unwrap()
                .0
                .is_empty()
        );

        let rev = s.rev(ME).unwrap();
        s.show_shorts(ME, true).unwrap();
        assert!(s.shorts_shown(ME).unwrap());
        assert!(s.rev(ME).unwrap() > rev);
        assert_eq!(unseen(&s, ALL), ["short"]);
        s.show_shorts(ME, false).unwrap();
        assert!(unseen(&s, ALL).is_empty());
        s.show_shorts(ME, true).unwrap();
        assert_eq!(unseen(&s, ALL), ["short"]);

        // A reader who takes the channel later gets its last day without the Short.
        assert_eq!(s.invite("invitation", NOW + HOUR).unwrap(), GUEST);
        let mut again = entry("short", Some(NOW - 90 * 60));
        again.link = Some("https://www.youtube.com/shorts/abc".into());
        let f = feed(vec![again]);
        s.add_source(GUEST, channel, None, (&f, &Validators::default()), NOW, NOW)
            .unwrap();
        assert!(of(&s, GUEST).1.is_empty());
        s.show_shorts(GUEST, true).unwrap();
        assert_eq!(of(&s, GUEST).1, ["short"]);
    }

    #[test]
    fn imported_sources_bring_their_tags_and_the_outline_gives_them_back() {
        let mut s = store();
        s.tag_source(ME, 1, "Video", true).unwrap();
        let listed = |title: &str, feed_url: &str, names: &[&str]| opml::Source {
            title: title.into(),
            feed_url: feed_url.into(),
            site_url: None,
            tags: tags(names),
        };
        let folder = opml::Folder {
            name: None,
            sources: vec![
                listed("B", "https://example.org/b", &["Video", "Music"]),
                // A source that the reader has stays as it is.
                listed("A", "https://example.org/a", &["Other"]),
            ],
        };
        assert_eq!(s.import(ME, &[folder], NOW).unwrap(), (1, 1));
        assert_eq!(s.tags(ME).unwrap(), ["Music", "Video"]);
        let outline = s.outline(ME).unwrap();
        let written: Vec<String> = outline[0]
            .sources
            .iter()
            .map(|s| format!("{}: {}", s.title, s.tags.join(", ")))
            .collect();
        assert_eq!(written, ["B: Music, Video", "Example: Video"]);
    }

    #[test]
    fn removed_source_keeps_seen_entries_and_comes_back() {
        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        s.remove_source(ME, 1).unwrap();
        assert!(matches!(s.remove_source(ME, 1), Err(Error::NotFound)));
        assert_eq!(seen(&s, ALL), ["a1"]);
        assert!(unseen(&s, ALL).is_empty());
        assert!(s.due(NOW + FIRST_DAY).unwrap().is_empty());

        // Added again 23 hours later: a2 is by then older than a day.
        let later = NOW + 23 * HOUR;
        let f = feed(vec![
            entry("a3", Some(NOW - HOUR)),
            entry("a5", Some(later - HOUR)),
        ]);
        assert!(!s.has_source(ME, "https://example.org/a", None).unwrap());
        assert!(matches!(
            add(&mut s, "https://example.org/a", None, &f, later).unwrap(),
            Added::Revived
        ));
        assert_eq!(unseen(&s, ALL), ["a3", "a5"]);
        assert!(s.has_source(ME, "https://example.org/a", None).unwrap());
        assert!(matches!(
            add(&mut s, "https://example.org/a", None, &f, later).unwrap(),
            Added::Exists
        ));
    }

    #[test]
    fn open_page_gets_late_arrivals_and_the_next_page() {
        let mut s = store();
        // The page shows a1 and a2 and knows the head of that moment.
        let head = s.head().unwrap();
        let (time, last) = (NOW - 2 * HOUR, id(&s, "a2"));

        let f = feed(vec![
            entry("early", Some(NOW - 4 * HOUR)),
            entry("a4", Some(NOW)),
        ]);
        fetched(&mut s, &f, NOW);

        assert_eq!(
            headlines(&s.late(ME, ALL, time, last, head).unwrap()),
            ["early"]
        );
        assert_eq!(
            headlines(&s.unseen(ME, ALL, time, last).unwrap().0),
            ["a3", "a4"]
        );
    }

    #[test]
    fn a_source_changes_in_full_or_not_at_all() {
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        let title = |s: &Store| s.sources(ME).unwrap()[0].title.clone();

        assert!(matches!(
            s.change_source(ME, 1, Some("Renamed"), Some(99)),
            Err(Error::NoSuchFolder)
        ));
        assert_eq!(title(&s), "Example");
        assert!(matches!(
            s.change_source(ME, 7, Some("Renamed"), None),
            Err(Error::NotFound)
        ));

        s.change_source(ME, 1, Some("Renamed"), Some(2)).unwrap();
        assert_eq!(title(&s), "Renamed");
        assert_eq!(s.sources(ME).unwrap()[0].folder_id, 2);
    }

    #[test]
    fn bookmarks_list_the_last_bookmarked_first() {
        let mut s = store();
        s.bookmark(ME, 3, NOW).unwrap();
        s.bookmark(ME, 1, NOW + 1).unwrap();
        s.bookmark(ME, 3, NOW + 2).unwrap();
        assert_eq!(headlines(&s.bookmarks(ME).unwrap()), ["a1", "a3"]);
        assert!(matches!(s.bookmark(ME, 9, NOW), Err(Error::NotFound)));

        let shown = s.unseen(ME, ALL, 0, 0).unwrap().0;
        let marked: Vec<bool> = shown.iter().map(|c| c.bookmarked).collect();
        assert_eq!(headlines(&shown), ["a1", "a2", "a3"]);
        assert_eq!(marked, [true, false, true]);

        // A bookmark outlives its source.
        s.remove_source(ME, 1).unwrap();
        s.unbookmark(ME, 1).unwrap();
        assert_eq!(headlines(&s.bookmarks(ME).unwrap()), ["a3"]);
        // Another device may have taken it away already.
        s.unbookmark(ME, 1).unwrap();
    }

    #[test]
    fn an_entry_whose_article_is_opened_carries_the_mark_on_every_card() {
        let mut s = store();
        s.mark_opened(ME, 2).unwrap();
        s.mark_opened(ME, 2).unwrap();
        assert!(matches!(s.mark_opened(ME, 9), Err(Error::NotFound)));
        let opened = |cards: &[Card]| cards.iter().map(|c| c.opened).collect::<Vec<_>>();
        assert_eq!(
            opened(&s.unseen(ME, ALL, 0, 0).unwrap().0),
            [false, true, false]
        );
        s.bookmark(ME, 2, NOW).unwrap();
        assert_eq!(opened(&s.bookmarks(ME).unwrap()), [true]);
        assert_eq!(
            opened(&s.search(ME, ALL, "a2", true, None).unwrap().0),
            [true]
        );
    }

    #[test]
    fn a_picture_of_the_feed_that_fails_gives_way_to_that_of_the_page() {
        let mut s = store();
        let with = |address: &str| {
            let mut e = entry("a3", Some(NOW - HOUR));
            e.picture = Some(address.into());
            feed(vec![e])
        };
        let shown = |s: &Store| s.unseen(ME, ALL, 0, 0).unwrap().0[2].picture;
        let at = |address: &str| Picture::At(address.into());

        fetched(&mut s, &with("https://example.org/a.jpg"), NOW);
        assert!(shown(&s));
        assert_eq!(s.picture(ME, 3).unwrap(), at("https://example.org/a.jpg"));

        s.picture_failed(3, "https://example.org/a.jpg").unwrap();
        fetched(&mut s, &with("https://example.org/a.jpg"), NOW);
        assert!(shown(&s));
        let page = Picture::OnPage("https://example.org/a3".into());
        assert_eq!(s.picture(ME, 3).unwrap(), page);
        s.page_asked(3, Some("https://example.org/page.jpg"))
            .unwrap();
        assert!(shown(&s));
        assert_eq!(
            s.picture(ME, 3).unwrap(),
            at("https://example.org/page.jpg")
        );

        // With neither of them the entry has no picture, until the feed gives another.
        s.picture_failed(3, "https://example.org/page.jpg").unwrap();
        assert!(!shown(&s));
        assert!(matches!(s.picture(ME, 3), Err(Error::NotFound)));
        fetched(&mut s, &with("https://example.org/b.jpg"), NOW);
        assert!(shown(&s));
        assert_eq!(s.picture(ME, 3).unwrap(), at("https://example.org/b.jpg"));
    }

    #[test]
    fn an_entry_without_a_picture_takes_the_one_of_its_page_which_is_asked_once() {
        let mut s = store();
        let shown = |s: &Store, n: usize| s.unseen(ME, ALL, 0, 0).unwrap().0[n].picture;
        let at = |address: &str| Picture::At(address.into());
        let page = |id: &str| Picture::OnPage(format!("https://example.org/{id}"));

        // Until the page is asked, the entry may have a picture.
        assert!(shown(&s, 0) && shown(&s, 1));
        assert_eq!(s.picture(ME, 1).unwrap(), page("a1"));
        s.page_asked(1, Some("https://example.org/a1.jpg")).unwrap();
        assert!(shown(&s, 0));
        assert_eq!(s.picture(ME, 1).unwrap(), at("https://example.org/a1.jpg"));
        s.picture_failed(1, "https://example.org/a1.jpg").unwrap();
        assert!(!shown(&s, 0));
        assert!(matches!(s.picture(ME, 1), Err(Error::NotFound)));

        // A page that names none is not asked again.
        s.page_asked(2, None).unwrap();
        assert!(!shown(&s, 1));
        assert!(matches!(s.picture(ME, 2), Err(Error::NotFound)));

        // The picture that the feed gives comes first.
        let mut e = entry("a3", Some(NOW - HOUR));
        e.picture = Some("https://example.org/feed.jpg".into());
        s.page_asked(3, Some("https://example.org/a3.jpg")).unwrap();
        fetched(&mut s, &feed(vec![e]), NOW);
        assert_eq!(
            s.picture(ME, 3).unwrap(),
            at("https://example.org/feed.jpg")
        );

        // An entry without a link has no page to ask.
        let mut e = entry("a4", Some(NOW));
        e.link = None;
        fetched(&mut s, &feed(vec![e]), NOW);
        assert!(!shown(&s, 3));
        assert!(matches!(s.picture(ME, 4), Err(Error::NotFound)));
    }

    #[test]
    fn folders_stand_in_the_order_of_the_reader() {
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        s.add_folder(ME, "Music").unwrap();
        let names = |s: &Store| -> Vec<String> {
            s.folders(ME).unwrap().into_iter().map(|f| f.name).collect()
        };
        assert_eq!(names(&s), ["Default", "Photo", "Music"]);

        s.move_folder(ME, 3, true).unwrap();
        s.move_folder(ME, 3, true).unwrap();
        assert_eq!(names(&s), ["Music", "Default", "Photo"]);
        // The first and the last one stay where they are.
        s.move_folder(ME, 3, true).unwrap();
        s.move_folder(ME, 2, false).unwrap();
        assert_eq!(names(&s), ["Music", "Default", "Photo"]);
        s.add_folder(ME, "Work").unwrap();
        s.remove_folder(ME, 2).unwrap();
        assert_eq!(names(&s), ["Music", "Default", "Work"]);

        // A place that a removed folder leaves counts for nothing.
        s.move_folder(ME, 1, false).unwrap();
        assert_eq!(names(&s), ["Music", "Work", "Default"]);
    }

    #[test]
    fn a_folder_name_is_taken_once() {
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        s.add_folder(ME, "Music").unwrap();
        assert!(matches!(s.add_folder(ME, "Photo"), Err(Error::NameTaken)));
        assert!(matches!(
            s.rename_folder(ME, 3, "Photo"),
            Err(Error::NameTaken)
        ));
        assert!(matches!(
            s.rename_folder(ME, 9, "Work"),
            Err(Error::NotFound)
        ));
        s.rename_folder(ME, 3, "Work").unwrap();

        assert!(matches!(
            add(&mut s, "https://example.org/b", Some(9), &feed(vec![]), NOW),
            Err(Error::NoSuchFolder)
        ));
        assert!(matches!(
            s.has_source(ME, "https://example.org/b", Some(9)),
            Err(Error::NoSuchFolder)
        ));
    }

    #[test]
    fn a_failed_round_is_counted_and_a_good_one_clears_it() {
        let mut s = store();
        s.fetch_failed(1, "HTTP 500", NOW + 60, NOW).unwrap();
        s.fetch_failed(1, "timed out", NOW + 120, NOW + 60).unwrap();
        assert_eq!(s.failures(1).unwrap(), 2);
        let source = &s.sources(ME).unwrap()[0];
        assert_eq!(source.failing_since, Some(NOW));
        assert_eq!(source.error.as_deref(), Some("timed out"));
        assert!(s.due(NOW + 119).unwrap().is_empty());
        assert_eq!(s.due(NOW + 120).unwrap().len(), 1);

        s.fetched(1, None, NOW + 300, NOW + 120).unwrap();
        assert_eq!(s.failures(1).unwrap(), 0);
        assert_eq!(s.sources(ME).unwrap()[0].failing_since, None);
    }

    #[test]
    fn validators_come_back_with_the_next_round() {
        let mut s = store();
        let validators = Validators {
            etag: Some("\"v2\"".into()),
            last_modified: None,
        };
        s.fetched(1, Some((&feed(vec![]), &validators)), NOW, NOW)
            .unwrap();
        // A round without news keeps them.
        s.fetched(1, None, NOW, NOW).unwrap();
        assert_eq!(
            s.due(NOW).unwrap()[0].validators.etag.as_deref(),
            Some("\"v2\"")
        );
    }

    #[test]
    fn a_file_of_a_later_rundschau_is_refused() {
        let path = std::env::temp_dir().join(format!("rundschau-test-{}.db", std::process::id()));
        let path = path.to_str().unwrap();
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
        let path = std::env::temp_dir().join(format!("rundschau-beside-{}.db", std::process::id()));
        let path = path.to_str().unwrap();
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

    #[test]
    fn the_last_place_is_read_from_the_index() {
        let s = store();
        let plan: String = s
            .conn
            .query_row(&format!("EXPLAIN QUERY PLAN {LAST_PLACE}"), [ME], |r| {
                r.get(3)
            })
            .unwrap();
        assert!(plan.contains("timeline_seen"), "{plan}");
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
    fn entries_of_one_fetch_without_times_keep_the_order_of_the_feed() {
        let mut s = store();
        // As the parser gives them: the newest first.
        fetched(
            &mut s,
            &feed(vec![
                entry("n3", None),
                entry("n2", None),
                entry("n1", None),
            ]),
            NOW,
        );
        assert_eq!(unseen(&s, ALL), ["a1", "a2", "a3", "n1", "n2", "n3"]);
    }

    #[test]
    fn an_entry_under_a_new_id_is_known_by_its_link() {
        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        // The headline is the same, and the time has changed.
        let mut changed = entry("a1#2", Some(NOW));
        changed.link = Some("https://example.org/a1".into());
        changed.headline = "a1".into();
        changed.description = "changed".into();
        fetched(&mut s, &feed(vec![changed]), NOW);
        assert_eq!(seen(&s, ALL), ["a1"]);
        assert_eq!(unseen(&s, ALL), ["a2", "a3"]);

        // Two entries with one link are two entries, whatever is stored.
        let episode = |id: &str| Entry {
            link: Some("https://example.org/a2".into()),
            ..entry(id, Some(NOW))
        };
        fetched(&mut s, &feed(vec![episode("e2"), episode("e1")]), NOW);
        assert_eq!(unseen(&s, ALL), ["a2", "a3", "e1", "e2"]);

        // On a discussion site an article that is discussed again is another entry.
        let again = Entry {
            link: Some("https://example.org/a3".into()),
            discussion_link: Some("https://example.org/discussion/9".into()),
            ..entry("d9", Some(NOW))
        };
        fetched(&mut s, &feed(vec![again]), NOW);
        assert_eq!(unseen(&s, ALL), ["a2", "a3", "e1", "e2", "d9"]);

        // Another source with the same link takes nothing over, and its entry
        // is a copy of the article that the first one brought.
        let theirs = Entry {
            link: Some("https://example.org/a2".into()),
            ..entry("b1", Some(NOW))
        };
        add(
            &mut s,
            "https://example.org/b",
            None,
            &feed(vec![theirs]),
            NOW,
        )
        .unwrap();
        fetched(&mut s, &feed(vec![entry("a2", Some(NOW - 2 * HOUR))]), NOW);
        assert_eq!(unseen(&s, ALL), ["a2", "a3", "e1", "e2", "d9"]);
        assert_eq!(
            unseen(
                &s,
                View {
                    source: Some(2),
                    ..ALL
                }
            ),
            [] as [&str; 0]
        );

        // An entry with another headline and another time under the same
        // link is another entry, as a comic of the day gives each day.
        let next = Entry {
            link: Some("https://example.org/a1".into()),
            ..entry("n1", Some(NOW))
        };
        fetched(&mut s, &feed(vec![next]), NOW);
        assert_eq!(seen(&s, ALL), ["a1"]);
        assert_eq!(unseen(&s, ALL), ["a2", "a3", "e1", "e2", "d9", "n1"]);
    }

    #[test]
    fn an_entry_under_a_new_id_and_headline_is_known_by_its_link_and_time() {
        let mut s = store();
        let renamed = Entry {
            link: Some("https://example.org/a2".into()),
            ..entry("a2#2", Some(NOW - 2 * HOUR))
        };
        // Another entry of the same time keeps the rule of the time out of it.
        let beside = entry("b", Some(NOW - 2 * HOUR));
        fetched(&mut s, &feed(vec![renamed, beside]), NOW);
        assert_eq!(unseen(&s, ALL), ["a1", "a2#2", "b", "a3"]);
    }

    #[test]
    fn an_entry_under_a_new_id_and_link_is_known_by_its_time() {
        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        let at = |id: &str, hours: i64| entry(id, Some(NOW - hours * HOUR));

        // The feed lists a1 no more, and an entry with its time under another id and link.
        let moved = Entry {
            headline: "a1 moved".into(),
            ..at("a1-moved", 3)
        };
        fetched(&mut s, &feed(vec![at("a3", 1), at("a2", 2), moved]), NOW);
        assert_eq!(seen(&s, ALL), ["a1 moved"]);
        assert_eq!(unseen(&s, ALL), ["a2", "a3"]);

        // An entry that the feed still lists is another one than a new entry with its time.
        fetched(&mut s, &feed(vec![at("b3", 1), at("a3", 1)]), NOW);
        assert_eq!(unseen(&s, ALL), ["a2", "a3", "b3"]);

        // Nor do two new entries with one time take over a stored one.
        fetched(&mut s, &feed(vec![at("d2", 2), at("c2", 2)]), NOW);
        assert_eq!(unseen(&s, ALL), ["a2", "c2", "d2", "a3", "b3"]);
    }

    #[test]
    fn the_pages_of_a_view_join_without_a_gap() {
        let mut s = Store::open(":memory:").unwrap();
        let names: Vec<String> = (1..=350).map(|n| format!("e{n:03}")).collect();
        let newest_first = (0..350).rev().zip(names.iter().rev());
        let f = feed(
            newest_first
                .map(|(n, name)| entry(name, Some(NOW - 400 + n)))
                .collect(),
        );
        add(&mut s, "https://example.org/e", None, &f, NOW).unwrap();
        let passed: Vec<i64> = names[..120].iter().map(|name| id(&s, name)).collect();
        s.mark_seen(ME, &passed).unwrap();

        let (mut shown, mut before) = (Vec::new(), None);
        loop {
            let (page, older) = s.seen(ME, ALL, before).unwrap();
            before = page[0].place;
            shown.splice(0..0, page.into_iter().map(|c| c.headline));
            if !older {
                break;
            }
        }
        let mut after = (0, 0);
        loop {
            let (page, more) = s.unseen(ME, ALL, after.0, after.1).unwrap();
            after = page.last().map(|c| (c.time, c.id)).unwrap();
            shown.extend(page.into_iter().map(|c| c.headline));
            if !more {
                break;
            }
        }
        assert_eq!(shown, names);
    }

    #[test]
    fn what_a_removed_source_left_unseen_does_not_come_back() {
        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        s.skip_to_newest(ME, ALL, s.head().unwrap()).unwrap();
        s.remove_source(ME, 1).unwrap();
        assert!(s.undo(ME).unwrap());
        assert_eq!(seen(&s, ALL), ["a1"]);
        assert!(unseen(&s, ALL).is_empty());

        let mut s = store();
        s.mark_seen(ME, &[id(&s, "a1"), id(&s, "a2")]).unwrap();
        s.remove_source(ME, 1).unwrap();
        s.read_from(ME, ALL, id(&s, "a2")).unwrap();
        assert_eq!(seen(&s, ALL), ["a1"]);
        assert!(unseen(&s, ALL).is_empty());
    }

    #[test]
    fn an_entry_outside_the_timeline_is_not_marked() {
        let mut s = Store::open(":memory:").unwrap();
        let f = feed(vec![entry("old", Some(NOW - 2 * FIRST_DAY))]);
        add(&mut s, "https://example.org/a", None, &f, NOW).unwrap();
        let rev = s.rev(ME).unwrap();
        s.mark_seen(ME, &[id(&s, "old")]).unwrap();
        assert_eq!(s.rev(ME).unwrap(), rev);
    }

    /// What the common timeline of a reader shows: the seen and the unseen entries.
    fn of(s: &Store, reader: i64) -> (Vec<String>, Vec<String>) {
        let names = |cards: Vec<Card>| cards.into_iter().map(|c| c.headline).collect();
        (
            names(s.seen(reader, ALL, None).unwrap().0),
            names(s.unseen(reader, ALL, 0, 0).unwrap().0),
        )
    }

    /// The store of `store` with a second reader, who takes the feed "a" a
    /// day later: a4 is then of its last day, and the others are not.
    fn with_guest() -> (Store, i64) {
        let mut s = store();
        assert_eq!(s.invite("invitation", NOW + HOUR).unwrap(), GUEST);
        let later = NOW + FIRST_DAY;
        let f = feed(vec![
            entry("a4", Some(later - HOUR)),
            entry("a3", Some(NOW - HOUR)),
        ]);
        let url = "https://example.org/a";
        let added = s.add_source(GUEST, url, None, (&f, &Validators::default()), later, later);
        assert!(matches!(added.unwrap(), Added::New));
        (s, later)
    }

    #[test]
    fn a_search_finds_the_forms_of_a_word_among_the_entries_of_the_reader() {
        let titled = |id: &str, headline: &str, time: i64| Entry {
            headline: headline.into(),
            ..entry(id, Some(time))
        };
        let (mut s, later) = with_guest();
        let f = feed(vec![
            titled("b4", "Выборы в бундестаг", later - HOUR),
            titled("b3", "ИИ и выборка данных", later - 2 * HOUR),
            titled("b2", "Итоги выборов", later - 3 * HOUR),
            // Too old for the timeline of a new source.
            titled("b1", "Rust 1.100 released", later - 30 * FIRST_DAY),
        ]);
        let url = "https://example.org/b";
        add(&mut s, url, None, &f, later).unwrap();
        let found = |s: &Store, reader: i64, typed: &str| -> Vec<String> {
            let (cards, more) = s
                .search(reader, ALL, &words::sought(typed).unwrap(), true, None)
                .unwrap();
            assert!(!more);
            cards.into_iter().map(|c| c.headline).collect()
        };

        assert_eq!(
            found(&s, ME, "выборы"),
            ["Выборы в бундестаг", "Итоги выборов"]
        );
        assert_eq!(found(&s, ME, "ии"), ["ИИ и выборка данных"]);
        assert_eq!(found(&s, ME, "release rust"), ["Rust 1.100 released"]);
        // The last word is found by its beginning, wherever its stem ends, until something follows it.
        assert_eq!(found(&s, ME, "rust releas"), ["Rust 1.100 released"]);
        assert_eq!(found(&s, ME, "бундест"), ["Выборы в бундестаг"]);
        assert!(found(&s, ME, "бундест ").is_empty());
        assert!(found(&s, ME, "выборы rust").is_empty());
        // Another reader has no source with this feed.
        assert!(found(&s, GUEST, "выборы").is_empty());

        // A headline that changes is found by its new words, and a removed source by all of its.
        let changed = feed(vec![titled("b4", "Wahlen zum Bundestag", later - HOUR)]);
        s.fetched(2, Some((&changed, &Validators::default())), later, later)
            .unwrap();
        // The feed is the second one, and the source of the owner the third: the guest has the second.
        s.remove_source(ME, 3).unwrap();
        assert_eq!(found(&s, ME, "выборов"), ["Итоги выборов"]);
        assert_eq!(found(&s, ME, "Wahl"), ["Wahlen zum Bundestag"]);

        // An index that a migration emptied is filled when the file is opened.
        s.conn.execute("DELETE FROM headline_index", []).unwrap();
        index_headlines(&mut s.conn).unwrap();
        assert_eq!(found(&s, ME, "Wahl"), ["Wahlen zum Bundestag"]);
    }

    #[test]
    fn a_search_stays_in_its_view_and_leaves_out_the_past_when_asked() {
        // a1 to a3 are in the folder Photo, b1 and b2 in the default one, with a tag.
        let mut s = store();
        s.add_folder(ME, "Photo").unwrap();
        s.change_source(ME, 1, None, Some(2)).unwrap();
        let old = entry("b1", Some(NOW - 30 * FIRST_DAY));
        let f = feed(vec![entry("b2", Some(NOW - HOUR)), old]);
        add(&mut s, "https://example.org/b", None, &f, NOW).unwrap();
        s.tag_source(ME, 2, "Video", true).unwrap();
        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();

        // What is past stands in brackets.
        let found = |folder: Option<i64>, tag: Option<&str>, typed: &str, past: bool| {
            let sought = words::sought(typed).unwrap();
            let view = View { folder, tag, ..ALL };
            let (cards, _) = s.search(ME, view, &sought, past, None).unwrap();
            let told = cards.iter().map(|c| match c.unseen {
                true => c.headline.clone(),
                false => format!("({})", c.headline),
            });
            told.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(found(Some(2), None, "a", true), "a3 a2 (a1)");
        assert_eq!(found(Some(2), None, "a", false), "a3 a2");
        assert_eq!(found(Some(2), None, "b", true), "");
        assert_eq!(found(None, Some("Video"), "b", true), "b2 (b1)");
        assert_eq!(found(None, Some("Video"), "b", false), "b2");
        assert_eq!(found(Some(2), Some("Video"), "b", true), "");
        assert_eq!(found(None, None, "a", false), "a3 a2");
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
        let first = "DROP TABLE opened; PRAGMA user_version = 1;";
        s.conn.execute_batch(first).unwrap();

        migrate(&mut s.conn).unwrap();
        index_headlines(&mut s.conn).unwrap();
        assert_eq!(found(&s), 1);
    }

    #[test]
    fn what_a_search_finds_comes_in_pages() {
        let mut s = Store::open(":memory:").unwrap();
        let entries = (1..=60).rev().map(|n| Entry {
            headline: format!("Paged {n}"),
            ..entry(&n.to_string(), Some(NOW - (61 - n) * HOUR))
        });
        add(
            &mut s,
            "https://example.org/p",
            None,
            &feed(entries.collect()),
            NOW,
        )
        .unwrap();
        let sought = words::sought("paged").unwrap();
        let (first, more) = s.search(ME, ALL, &sought, true, None).unwrap();
        assert!(more);
        assert_eq!(first.len(), 50);
        assert_eq!(first[0].headline, "Paged 60");
        let last = first.last().unwrap();
        let (rest, more) = s
            .search(ME, ALL, &sought, true, Some((last.time, last.id)))
            .unwrap();
        assert!(!more);
        assert_eq!(headlines(&rest)[0], "Paged 10");
        assert_eq!(rest.len(), 10);
    }

    #[test]
    fn readers_share_a_feed_and_each_has_a_timeline() {
        let (mut s, later) = with_guest();
        // The reader who had the feed got a4 as from any round.
        assert_eq!(of(&s, ME).1, ["a1", "a2", "a3", "a4"]);
        assert_eq!(of(&s, GUEST).1, ["a4"]);
        assert_eq!(s.due(later).unwrap().len(), 1);

        // a1 is not in the timeline of the guest and gets no mark there.
        s.mark_seen(GUEST, &[id(&s, "a4"), id(&s, "a1")]).unwrap();
        assert_eq!(of(&s, GUEST), (vec!["a4".to_string()], vec![]));
        assert_eq!(
            of(&s, ME),
            (vec![], ["a1", "a2", "a3", "a4"].map(String::from).to_vec())
        );
        s.skip_to_newest(ME, ALL, s.head().unwrap()).unwrap();
        assert!(s.can_undo(ME).unwrap());
        assert!(!s.can_undo(GUEST).unwrap());
        assert!(!s.undo(GUEST).unwrap());
        assert_eq!(of(&s, ME).1, [""; 0]);

        s.bookmark(GUEST, id(&s, "a4"), later).unwrap();
        assert_eq!(headlines(&s.bookmarks(GUEST).unwrap()), ["a4"]);
        assert!(s.bookmarks(ME).unwrap().is_empty());

        // The guest drops the source, and the feed is asked on for the other reader.
        s.remove_source(GUEST, 2).unwrap();
        assert_eq!(s.due(later).unwrap().len(), 1);
        fetched(&mut s, &feed(vec![entry("a5", Some(later))]), later);
        assert_eq!(of(&s, ME).1, ["a5"]);
        assert_eq!(of(&s, GUEST), (vec!["a4".to_string()], vec![]));
        s.remove_source(ME, 1).unwrap();
        assert!(s.due(later).unwrap().is_empty());
    }

    #[test]
    fn a_reader_reaches_nothing_of_another() {
        let (mut s, later) = with_guest();
        let f = feed(vec![entry("b1", Some(later))]);
        add(&mut s, "https://example.org/b", None, &f, later).unwrap();
        let b1 = id(&s, "b1");
        s.add_folder(ME, "Photo").unwrap();
        // The folders: 1 is the owner's default one, 2 the guest's, 3 the owner's Photo.
        s.add_folder(GUEST, "Photo").unwrap();

        assert!(matches!(s.bookmark(GUEST, b1, later), Err(Error::NotFound)));
        assert!(matches!(s.picture(GUEST, b1), Err(Error::NotFound)));
        s.mark_seen(GUEST, &[b1]).unwrap();
        assert_eq!(of(&s, ME).1, ["a1", "a2", "a3", "a4", "b1"]);

        assert!(matches!(s.remove_source(GUEST, 1), Err(Error::NotFound)));
        assert!(matches!(
            s.change_source(GUEST, 1, Some("Theirs"), None),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            s.tag_source(GUEST, 1, "Theirs", true),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            s.change_source(GUEST, 2, None, Some(3)),
            Err(Error::NoSuchFolder)
        ));
        assert!(matches!(
            s.has_source(GUEST, "https://example.org/a", Some(3)),
            Err(Error::NoSuchFolder)
        ));
        assert!(matches!(
            s.rename_folder(GUEST, 3, "Mine"),
            Err(Error::NotFound)
        ));
        assert!(matches!(s.remove_folder(GUEST, 3), Err(Error::NotFound)));
        assert!(matches!(
            s.move_folder(GUEST, 3, true),
            Err(Error::NotFound)
        ));
        assert!(
            s.unseen(
                GUEST,
                View {
                    folder: Some(1),
                    ..ALL
                },
                0,
                0
            )
            .unwrap()
            .0
            .is_empty()
        );
        assert_eq!(s.sources(GUEST).unwrap().len(), 1);
        assert_eq!(s.sources(ME).unwrap().len(), 2);
    }

    #[test]
    fn a_removed_reader_leaves_the_feeds_and_nothing_of_their_own() {
        let (mut s, later) = with_guest();
        s.mark_seen(GUEST, &[id(&s, "a4")]).unwrap();
        s.bookmark(GUEST, id(&s, "a4"), later).unwrap();
        s.sign_in(GUEST, "token", "Safari on Mac", later).unwrap();
        s.tag_source(GUEST, 2, "Video", true).unwrap();

        assert!(matches!(s.remove_reader(ME), Err(Error::Owner)));
        s.remove_reader(GUEST).unwrap();
        assert!(matches!(s.remove_reader(GUEST), Err(Error::NotFound)));
        for theirs in [
            "session",
            "invitation",
            "bookmark",
            "timeline",
            "source",
            "folder",
        ] {
            let left: i64 = s
                .conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM {theirs} WHERE reader_id = ?1"),
                    [GUEST],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(left, 0, "{theirs}");
        }
        assert!(
            !s.conn
                .prepare("PRAGMA foreign_key_check")
                .unwrap()
                .exists([])
                .unwrap()
        );
        let tagged: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM source_tag", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tagged, 0);
        assert_eq!(of(&s, ME).1, ["a1", "a2", "a3", "a4"]);
        assert_eq!(s.due(later).unwrap().len(), 1);
    }

    #[test]
    fn the_unseen_entries_are_read_in_order_from_the_index() {
        let s = store();
        let sql = format!("EXPLAIN QUERY PLAN {}", cards_in_view(UNSEEN_AFTER));
        let plan: Vec<String> = s
            .conn
            .prepare(&sql)
            .unwrap()
            .query_map(
                params![ME, None::<i64>, None::<&str>, None::<i64>, 0, 0, 10],
                |r| r.get(3),
            )
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let plan = plan.join("; ");
        assert!(plan.contains("timeline_unseen"), "{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    }
}
