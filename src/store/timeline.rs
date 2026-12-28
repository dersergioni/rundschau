//! What a timeline holds: the entries that enter and leave it, the views of
//! a reader, the marks of seeing, the bookmarks and the search.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction, named_params, params};
use serde::{Deserialize, Serialize};

use super::sources::tags_by_source;
use super::{Error, Result, Store, count_change};

/// A page of a view has this many entries at most.
const SEEN_PAGE: i64 = 50;
const UNSEEN_PAGE: i64 = 100;
const FOUND_PAGE: i64 = 50;

/// A new source brings into the timeline the entries of this many seconds
/// before it was added.
pub(super) const FIRST_DAY: i64 = 24 * 60 * 60;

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
    /// Whether the entry is a short video.
    pub short: bool,
    /// The tags of the source, in the order of their names. A removed source has none.
    pub tags: Vec<String>,
}

/// A bookmark of the reader: the entry and the time it was bookmarked.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub struct Bookmark {
    pub id: i64,
    pub at: i64,
}

/// How many unseen entries wait behind the links of the side panel, and in
/// each source. What has none is left out.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct UnseenCounts {
    /// Those of the common timeline.
    pub all: i64,
    pub folders: BTreeMap<i64, i64>,
    pub tags: BTreeMap<String, i64>,
    pub sources: BTreeMap<i64, i64>,
}

// The statements of this module call the tables by one letter: `e` is an
// entry, `s` the reader's source of it, `r` the reader, `t` the row of the
// entry in the reader's timeline, `b` the reader's bookmark of it and `o` the
// mark that the reader has opened its article. The fragments below take these
// names from the statements that they go into.

/// What a card shows of an entry. `cards` reads each column by its name,
/// which SQLite promises only where `AS` gives it. `IS TRUE` makes `unseen`
/// false, not NULL, for an entry outside the timeline. `picture` is true
/// when `Store::picture` has somewhere to get one.
fn card_columns() -> String {
    format!(
        "e.id AS id,
         e.headline AS headline,
         e.link AS link,
         s.title AS source,
         CASE WHEN s.removed = 0 THEN s.id END AS source_id,
         e.time AS time,
         t.seen AS place,
         (t.seen IS NULL AND t.hidden = 0) IS TRUE AS unseen,
         b.at IS NOT NULL AS bookmarked,
         o.entry_id IS NOT NULL AS opened,
         e.description AS description,
         ((e.picture IS NOT NULL AND e.picture IS NOT e.picture_failed)
             OR e.page_picture IS NOT NULL
             OR (e.page_asked = 0 AND e.link IS NOT NULL)) AS picture,
         e.discussion_link AS discussion,
         {SHORT} AS short"
    )
}

/// The rows of the timelines, each with its entry and the reader's source of it.
const FROM_TIMELINE: &str = "FROM timeline t
    JOIN entry e ON e.id = t.entry_id
    JOIN source s ON s.reader_id = t.reader_id AND s.feed_id = e.feed_id";

/// The rows of the reader's timeline that the views show: a view leaves out
/// the hidden entries.
const WHERE_SHOWN: &str = "WHERE t.reader_id = :reader AND t.hidden = 0";

/// Narrows the sources `s` to the folder, the tag and the source of a view.
const IN_VIEW: &str = "AND (:folder IS NULL OR s.folder_id = :folder)
    AND (:tag IS NULL OR EXISTS (SELECT 1 FROM source_tag WHERE source_id = s.id AND tag = :tag))
    AND (:source IS NULL OR s.id = :source)";

/// Whether the source `s` carries the tag that narrows the bookmarks, if one
/// does. A removed source carries none.
const HAS_TAG: &str = "(:tag IS NULL OR (s.removed = 0
    AND EXISTS (SELECT 1 FROM source_tag WHERE source_id = s.id AND tag = :tag)))";

/// Leaves out of the common timeline without a tag the sources `s` of the
/// folders that the reader keeps out of it. The search finds them there.
const IN_COMMON: &str = "AND (:folder IS NOT NULL OR :tag IS NOT NULL OR :source IS NOT NULL
    OR (SELECT in_common FROM folder WHERE id = s.folder_id))";

/// Whether the entry `e` is a Short of YouTube.
const SHORT: &str = "COALESCE(e.link, '') LIKE 'https://www.youtube.com/shorts/%'";

/// Whether a hide rule of the reader `r` finds the headline of the entry `e`.
const HIDDEN_BY_RULE: &str = "EXISTS (SELECT 1 FROM hide_rule h
    WHERE h.reader_id = r.id
      AND EXISTS (SELECT 1 FROM headline_index WHERE headline_index MATCH h.query AND rowid = e.id))";

/// The mark in `timeline.hidden` of an entry that the settings hide.
pub(super) const BY_SETTINGS: i64 = 1;

/// The mark in `timeline.hidden` of an article that another source of the
/// reader brought before. The settings leave it as it is.
const COPY: i64 = 2;

/// Whether the link of the entry `e` tells which article it is. A link that
/// the feed gives to several entries, as a podcast does with the page of the
/// show, tells nothing. On a discussion site they are discussions of one
/// article.
const LINK_TELLS: &str = "(e.discussion_link IS NOT NULL OR NOT EXISTS
    (SELECT 1 FROM entry again
     WHERE again.feed_id = e.feed_id AND again.link = e.link AND again.id <> e.id))";

/// The entries in the timeline of the reader `r` that bring the article of
/// the entry `e` from another source of the reader, a removed one too.
/// SQLite never reorders the tables of a CROSS JOIN, so the query starts from
/// the reader's other sources. With plain joins it would choose to read the
/// reader's whole timeline.
const TWINS: &str = "FROM source other
    CROSS JOIN entry twin ON twin.feed_id = other.feed_id AND twin.link = e.link
    CROSS JOIN timeline twin_row
        ON twin_row.reader_id = other.reader_id AND twin_row.entry_id = twin.id
    WHERE other.reader_id = r.id AND other.feed_id <> e.feed_id";

// A fragment that splices in other constants is a function: `format!`
// cannot make a constant.

/// The FROM and WHERE part of a query that finds a twin of the entry `e` to
/// stand for it in the search: an entry of another source of the reader of
/// `s`, a removed one too, that brings the article of `e`. The twin is in the
/// timeline and not a copy, or it is outside the timeline too and arrived
/// before `e`.
fn found_twin() -> String {
    format!(
        "FROM source other
         CROSS JOIN entry twin ON twin.feed_id = other.feed_id AND twin.link = e.link
         LEFT JOIN timeline twin_row
             ON twin_row.reader_id = other.reader_id AND twin_row.entry_id = twin.id
         WHERE other.reader_id = s.reader_id
           AND other.feed_id <> e.feed_id
           AND ((twin_row.entry_id IS NOT NULL AND twin_row.hidden <> {COPY})
                OR (twin_row.entry_id IS NULL AND twin.id < e.id))"
    )
}

/// Whether the row `t` of the timeline of the reader `r`, with the entry `e`,
/// is hidden by the settings: a Short of YouTube while the reader hides the
/// Shorts, or an unseen entry that a hide rule finds. A seen entry stays in
/// sight.
fn hidden_by_settings() -> String {
    format!("(({SHORT} AND NOT r.shorts) OR (t.seen IS NULL AND {HIDDEN_BY_RULE}))")
}

/// Gives the rows `t` of the timeline of `:reader`, with the entries `e`, that
/// `which` chooses the mark that the settings give them.
pub(super) fn mark_by_settings(
    tx: &Transaction,
    which: &str,
    params: &[(&str, &dyn ToSql)],
) -> Result<()> {
    let hidden = hidden_by_settings();
    tx.execute(
        &format!(
            "UPDATE timeline SET hidden = wanted.hidden
             FROM (SELECT t.entry_id, {hidden} AS hidden
                   FROM timeline t
                   JOIN entry e ON e.id = t.entry_id
                   JOIN reader r ON r.id = t.reader_id
                   WHERE t.reader_id = :reader AND {which}) wanted
             WHERE timeline.reader_id = :reader
               AND timeline.entry_id = wanted.entry_id
               AND timeline.hidden <> wanted.hidden"
        ),
        params,
    )?;
    Ok(())
}

/// How the entry `e` comes into the timeline of the reader `r`: as a copy when
/// another source has brought its article, else as the settings have it.
fn hidden_on_arrival() -> String {
    format!(
        "CASE WHEN {LINK_TELLS} AND EXISTS (SELECT 1 {TWINS}) THEN {COPY}
         ELSE (({SHORT} AND NOT r.shorts) OR {HIDDEN_BY_RULE}) END"
    )
}

/// The cards of a view. `which` adds which of them, and in what order.
fn cards_in_view(which: &str) -> String {
    let columns = card_columns();
    format!(
        "SELECT {columns}
         {FROM_TIMELINE}
         LEFT JOIN bookmark b ON b.reader_id = t.reader_id AND b.entry_id = t.entry_id
         LEFT JOIN opened o ON o.reader_id = t.reader_id AND o.entry_id = t.entry_id
         {WHERE_SHOWN} {IN_VIEW} {IN_COMMON}
         {which}"
    )
}

/// The `which` of `unseen`. It has a name so that a test can check its plan.
const UNSEEN_AFTER: &str = "AND t.seen IS NULL
    AND (t.time, t.entry_id) > (:time, :id)
    ORDER BY t.time, t.entry_id
    LIMIT :limit";

impl Store {
    // Timeline

    /// Counts the changes of what the views of the reader hold: the seen
    /// marks, the sources with their folders and tags, and what the
    /// timelines hide. A page that knows an older count may show a view that
    /// has changed since.
    pub fn rev(&self, reader: i64) -> Result<i64> {
        let rev = self
            .conn
            .query_row("SELECT rev FROM reader WHERE id = ?1", [reader], |row| {
                row.get(0)
            })?;
        Ok(rev)
    }

    /// The id of the last entry that has arrived.
    pub fn head(&self) -> Result<i64> {
        let head = self
            .conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM entry", [], |row| {
                row.get(0)
            })?;
        Ok(head)
    }

    /// The last seen entries of a view, oldest first, and whether older ones exist.
    /// `before` is the place of the oldest entry that the page already shows.
    pub fn seen(
        &self,
        reader: i64,
        view: View<'_>,
        before: Option<i64>,
    ) -> Result<(Vec<Card>, bool)> {
        let sql = cards_in_view(
            "AND t.seen < :before
             ORDER BY t.seen DESC
             LIMIT :limit",
        );
        let before = before.unwrap_or(i64::MAX);
        let cards = self.cards(
            reader,
            &sql,
            named_params! {
                ":reader": reader,
                ":folder": view.folder,
                ":tag": view.tag,
                ":source": view.source,
                ":before": before,
                ":limit": SEEN_PAGE + 1,
            },
        )?;
        let (mut cards, older) = cut_to_page(cards, SEEN_PAGE);
        cards.reverse();
        Ok((cards, older))
    }

    /// The unseen entries of a view that follow `after`, a time and an id,
    /// in the order of their time, and whether more follow.
    pub fn unseen(
        &self,
        reader: i64,
        view: View<'_>,
        after: (i64, i64),
    ) -> Result<(Vec<Card>, bool)> {
        let sql = cards_in_view(UNSEEN_AFTER);
        let (time, id) = after;
        let cards = self.cards(
            reader,
            &sql,
            named_params! {
                ":reader": reader,
                ":folder": view.folder,
                ":tag": view.tag,
                ":source": view.source,
                ":time": time,
                ":id": id,
                ":limit": UNSEEN_PAGE + 1,
            },
        )?;
        Ok(cut_to_page(cards, UNSEEN_PAGE))
    }

    /// Counts the unseen entries for the page that shows `view`. A link to a
    /// folder keeps the tag of the view, and a link to a tag its folder, so
    /// each is counted as the view that it opens.
    pub fn count_unseen(&self, reader: i64, view: View<'_>) -> Result<UnseenCounts> {
        let sql = format!(
            "SELECT s.id, s.folder_id, f.in_common, COUNT(*)
             {FROM_TIMELINE}
             JOIN folder f ON f.id = s.folder_id
             {WHERE_SHOWN} AND t.seen IS NULL
             GROUP BY s.id"
        );
        let tags = tags_by_source(&self.conn, reader)?;
        let mut counts = UnseenCounts::default();
        let mut query = self.conn.prepare_cached(&sql)?;
        let rows = query.query_map(named_params! {":reader": reader}, |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        for row in rows {
            let (id, folder, in_common, count): (i64, i64, bool, i64) = row?;
            counts.sources.insert(id, count);
            let carried: &[String] = match tags.get(&id) {
                Some(carried) => carried,
                None => &[],
            };
            let has_tag_of_view = match view.tag {
                Some(tag) => carried.iter().any(|t| t == tag),
                None => true,
            };
            let in_folder_of_view = match view.folder {
                Some(shown) => folder == shown,
                None => true,
            };
            if has_tag_of_view {
                if in_common || view.tag.is_some() {
                    counts.all += count;
                }
                *counts.folders.entry(folder).or_default() += count;
            }
            if in_folder_of_view {
                for tag in carried {
                    *counts.tags.entry(tag.clone()).or_default() += count;
                }
            }
        }
        Ok(counts)
    }

    /// The unseen entries that arrived after `head` with a time not later than
    /// `up_to`, a time and an id: those that a page showing entries up to
    /// there has missed.
    pub fn late(
        &self,
        reader: i64,
        view: View<'_>,
        up_to: (i64, i64),
        head: i64,
    ) -> Result<Vec<Card>> {
        let (time, id) = up_to;
        let sql = cards_in_view(
            "AND t.seen IS NULL
             AND t.entry_id > :head
             AND (t.time, t.entry_id) <= (:time, :id)
             ORDER BY t.time, t.entry_id",
        );
        self.cards(
            reader,
            &sql,
            named_params! {
                ":reader": reader,
                ":folder": view.folder,
                ":tag": view.tag,
                ":source": view.source,
                ":time": time,
                ":id": id,
                ":head": head,
            },
        )
    }

    fn cards(&self, reader: i64, sql: &str, params: impl rusqlite::Params) -> Result<Vec<Card>> {
        let tags = tags_by_source(&self.conn, reader)?;
        let mut query = self.conn.prepare_cached(sql)?;
        let rows = query.query_map(params, |row| {
            let source: Option<i64> = row.get("source_id")?;
            Ok(Card {
                id: row.get("id")?,
                headline: row.get("headline")?,
                link: row.get("link")?,
                source: row.get("source")?,
                source_id: source,
                time: row.get("time")?,
                place: row.get("place")?,
                unseen: row.get("unseen")?,
                bookmarked: row.get("bookmarked")?,
                opened: row.get("opened")?,
                description: row.get("description")?,
                picture: row.get("picture")?,
                discussion: row.get("discussion")?,
                short: row.get("short")?,
                tags: source
                    .and_then(|id| tags.get(&id))
                    .cloned()
                    .unwrap_or_default(),
            })
        })?;
        let cards: Vec<Card> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(cards)
    }

    /// Whether the timelines of the reader show the Shorts of YouTube.
    pub fn shorts_shown(&self, reader: i64) -> Result<bool> {
        let shown =
            self.conn
                .query_row("SELECT shorts FROM reader WHERE id = ?1", [reader], |row| {
                    row.get(0)
                })?;
        Ok(shown)
    }

    /// Shows the Shorts of YouTube in the reader's timelines, or hides them.
    /// Their seen marks stay as they are, and a hide rule keeps hiding the
    /// unseen ones that it finds.
    pub fn show_shorts(&mut self, reader: i64, shown: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE reader SET shorts = ?2 WHERE id = ?1",
            params![reader, shown],
        )?;
        count_change(&tx, reader)?;
        mark_by_settings(
            &tx,
            &format!("t.hidden <> {COPY} AND {SHORT}"),
            named_params! {":reader": reader},
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Gives each entry the next place in the reader's order of seeing. An
    /// entry that is already seen keeps its place.
    pub fn mark_seen(&mut self, reader: i64, ids: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        let first = last_place(&tx, reader)? + 1;
        let next = give_places(&tx, reader, ids, first)?;
        if next > first {
            count_change(&tx, reader)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Marks as seen every unseen entry of the view that had arrived by
    /// `head`, in the order of their time.
    pub fn skip_to_newest(&mut self, reader: i64, view: View<'_>, head: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        // The unary `+` makes `t.entry_id` an expression that no index serves,
        // so SQLite does not pick the primary key for this range of ids. It
        // reads the index of unseen entries instead of every entry of the
        // reader.
        let sql = format!(
            "SELECT t.entry_id
             {FROM_TIMELINE}
             {WHERE_SHOWN} {IN_VIEW} {IN_COMMON}
               AND t.seen IS NULL
               AND +t.entry_id <= :head
             ORDER BY t.time, t.entry_id"
        );
        let ids: Vec<i64> = {
            let mut query = tx.prepare(&sql)?;
            let rows = query.query_map(
                named_params! {
                    ":reader": reader,
                    ":folder": view.folder,
                    ":tag": view.tag,
                    ":source": view.source,
                    ":head": head,
                },
                |row| row.get(0),
            )?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if ids.is_empty() {
            return Ok(());
        }
        let first = last_place(&tx, reader)? + 1;
        let next = give_places(&tx, reader, &ids, first)?;
        tx.execute(
            "UPDATE reader SET undo_first = ?2, undo_last = ?3 WHERE id = ?1",
            params![reader, first, next - 1],
        )?;
        count_change(&tx, reader)?;
        tx.commit()?;
        Ok(())
    }

    /// Whether the reader's last press of "skip to newest" can still be
    /// undone: no entry has been seen after it.
    pub fn can_undo(&self, reader: i64) -> Result<bool> {
        let skip = last_skip(&self.conn, reader)?;
        Ok(skip.is_some())
    }

    /// Returns the entries of the last press of "skip to newest" to unseen,
    /// and says whether there was such a press to undo.
    pub fn undo(&mut self, reader: i64) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let Some((first, last)) = last_skip(&tx, reader)? else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE timeline SET seen = NULL WHERE reader_id = ?1 AND seen BETWEEN ?2 AND ?3",
            params![reader, first, last],
        )?;
        finish_return_to_unseen(&tx, reader)?;
        tx.commit()?;
        Ok(true)
    }

    /// Returns to unseen the entry and every entry of the view that was seen
    /// after it. An earlier press of "skip to newest" can no longer be undone.
    pub fn read_from(&mut self, reader: i64, view: View<'_>, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let place: Option<i64> = tx
            .query_row(
                "SELECT seen FROM timeline
                 WHERE reader_id = ?1 AND entry_id = ?2 AND seen IS NOT NULL",
                [reader, id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(place) = place else {
            return Ok(());
        };
        tx.execute(
            &format!(
                "UPDATE timeline SET seen = NULL
                 WHERE reader_id = :reader
                   AND entry_id IN (SELECT t.entry_id
                                    {FROM_TIMELINE}
                                    {WHERE_SHOWN} {IN_VIEW} {IN_COMMON} AND t.seen >= :place)"
            ),
            named_params! {
                ":reader": reader,
                ":folder": view.folder,
                ":tag": view.tag,
                ":source": view.source,
                ":place": place,
            },
        )?;
        finish_return_to_unseen(&tx, reader)?;
        tx.commit()?;
        Ok(())
    }

    /// Marks the entry as one whose article the reader has opened. The mark stays.
    pub fn mark_opened(&mut self, reader: i64, id: i64) -> Result<()> {
        check_entry(&self.conn, reader, id)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO opened (reader_id, entry_id) VALUES (?1, ?2)",
            [reader, id],
        )?;
        Ok(())
    }

    // Bookmarks

    /// Bookmarks an entry. A bookmark that is there keeps its time.
    pub fn bookmark(&mut self, reader: i64, id: i64, now: i64) -> Result<()> {
        add_bookmark(&self.conn, reader, &Bookmark { id, at: now })
    }

    /// Puts back the bookmarks that were taken away, each with its time,
    /// all of them or none.
    pub fn put_back_bookmarks(&mut self, reader: i64, bookmarks: &[Bookmark]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for bookmark in bookmarks {
            add_bookmark(&tx, reader, bookmark)?;
        }
        tx.commit()?;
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

    /// Takes away the bookmarks of the entries whose articles the reader has
    /// opened, only those with the tag when one is named, and gives them, so
    /// that they can be put back.
    pub fn unbookmark_opened(&mut self, reader: i64, tag: Option<&str>) -> Result<Vec<Bookmark>> {
        let mut taken = self.conn.prepare(&format!(
            "DELETE FROM bookmark
             WHERE reader_id = :reader
               AND entry_id IN (SELECT entry_id FROM opened WHERE reader_id = :reader)
               AND EXISTS (SELECT 1 FROM entry e
                           JOIN source s ON s.reader_id = :reader AND s.feed_id = e.feed_id
                           WHERE e.id = bookmark.entry_id AND {HAS_TAG})
             RETURNING entry_id, at"
        ))?;
        let taken = taken.query_map(named_params! {":reader": reader, ":tag": tag}, |row| {
            Ok(Bookmark {
                id: row.get(0)?,
                at: row.get(1)?,
            })
        })?;
        Ok(taken.collect::<rusqlite::Result<_>>()?)
    }

    /// The bookmarked entries, only those with the tag when one is named, the
    /// last bookmarked first. An entry stays here when its source is removed.
    pub fn bookmarks(&self, reader: i64, tag: Option<&str>) -> Result<Vec<Card>> {
        let columns = card_columns();
        let sql = format!(
            "SELECT {columns}
             FROM bookmark b
             JOIN entry e ON e.id = b.entry_id
             JOIN source s ON s.reader_id = b.reader_id AND s.feed_id = e.feed_id
             LEFT JOIN timeline t ON t.reader_id = b.reader_id AND t.entry_id = b.entry_id
             LEFT JOIN opened o ON o.reader_id = b.reader_id AND o.entry_id = b.entry_id
             WHERE b.reader_id = :reader AND {HAS_TAG}
             ORDER BY b.at DESC, b.entry_id DESC"
        );
        self.cards(reader, &sql, named_params! {":reader": reader, ":tag": tag})
    }

    // Search

    /// The entries whose headlines the index of the search gives for
    /// `sought`, from the feeds that the reader has or had as sources in the
    /// view. A page of them comes the newest first, from before `before`, a
    /// time and an id, with whether more follow. Without `past` only the
    /// entries that wait unseen are found.
    pub fn search(
        &self,
        reader: i64,
        view: View<'_>,
        sought: &str,
        past: bool,
        before: Option<(i64, i64)>,
    ) -> Result<(Vec<Card>, bool)> {
        let columns = card_columns();
        let twin = found_twin();
        // A copy is never found, and an entry outside the timeline only when no
        // twin stands for it.
        let sql = format!(
            "SELECT {columns}
             FROM headline_index
             JOIN entry e ON e.id = headline_index.rowid
             JOIN source s ON s.reader_id = :reader AND s.feed_id = e.feed_id
             LEFT JOIN timeline t ON t.reader_id = s.reader_id AND t.entry_id = e.id
             LEFT JOIN bookmark b ON b.reader_id = s.reader_id AND b.entry_id = e.id
             LEFT JOIN opened o ON o.reader_id = s.reader_id AND o.entry_id = e.id
             WHERE headline_index MATCH :sought {IN_VIEW}
               AND (:past OR (t.seen IS NULL AND t.hidden = 0))
               AND t.hidden IS NOT {COPY}
               AND (t.entry_id IS NOT NULL OR NOT ({LINK_TELLS} AND EXISTS (SELECT 1 {twin})))
               AND (e.time, e.id) < (:time, :id)
             ORDER BY e.time DESC, e.id DESC
             LIMIT :limit"
        );
        let (time, id) = before.unwrap_or((i64::MAX, i64::MAX));
        let cards = self.cards(
            reader,
            &sql,
            named_params! {
                ":reader": reader,
                ":folder": view.folder,
                ":tag": view.tag,
                ":source": view.source,
                ":sought": sought,
                ":past": past,
                ":time": time,
                ":id": id,
                ":limit": FOUND_PAGE + 1,
            },
        )?;
        Ok(cut_to_page(cards, FOUND_PAGE))
    }
}

/// The first `size` cards, and whether more follow them. The query of a page
/// asks for one card more than the page holds to learn this.
fn cut_to_page(mut cards: Vec<Card>, size: i64) -> (Vec<Card>, bool) {
    let more = cards.len() as i64 > size;
    cards.truncate(size as usize);
    (cards, more)
}

/// Fails with `NotFound` unless the entry comes from a feed that the reader
/// has or had as a source.
fn check_entry(conn: &Connection, reader: i64, id: i64) -> Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM entry e JOIN source s ON s.feed_id = e.feed_id
                        WHERE s.reader_id = ?1 AND e.id = ?2)",
        [reader, id],
        |row| row.get(0),
    )?;
    if exists { Ok(()) } else { Err(Error::NotFound) }
}

/// Adds the bookmark unless the entry has one already, which keeps its time.
fn add_bookmark(conn: &Connection, reader: i64, bookmark: &Bookmark) -> Result<()> {
    check_entry(conn, reader, bookmark.id)?;
    conn.execute(
        "INSERT OR IGNORE INTO bookmark (reader_id, entry_id, at) VALUES (?1, ?2, ?3)",
        [reader, bookmark.id, bookmark.at],
    )?;
    Ok(())
}

/// Brings a new entry of the feed into the timeline of every reader who has
/// the feed as a source, unless it was published more than a day before the
/// source was added.
pub(super) fn bring_new_entry(
    conn: &Connection,
    feed: i64,
    entry: i64,
    time: i64,
    published: i64,
) -> Result<()> {
    let hidden = hidden_on_arrival();
    let sql = format!(
        "INSERT INTO timeline (reader_id, entry_id, time, hidden)
         SELECT s.reader_id, e.id, :time, {hidden}
         FROM source s
         JOIN reader r ON r.id = s.reader_id
         JOIN entry e ON e.id = :entry
         WHERE s.feed_id = :feed AND s.removed = 0 AND :published >= s.added_at - :first_day"
    );
    let mut bring = conn.prepare_cached(&sql)?;
    bring.execute(named_params! {
        ":feed": feed,
        ":entry": entry,
        ":time": time,
        ":published": published,
        ":first_day": FIRST_DAY,
    })?;
    Ok(())
}

/// Brings the stored entries of the feed's last day into the reader's timeline.
pub(super) fn bring_last_day(conn: &Connection, reader: i64, feed: i64, now: i64) -> Result<()> {
    let hidden = hidden_on_arrival();
    conn.execute(
        &format!(
            "INSERT INTO timeline (reader_id, entry_id, time, hidden)
             SELECT r.id, e.id, e.time, {hidden}
             FROM entry e
             JOIN reader r ON r.id = :reader
             WHERE e.feed_id = :feed AND e.published_at IS NOT NULL AND e.time >= :since
             ON CONFLICT DO NOTHING"
        ),
        named_params! {
            ":reader": reader,
            ":feed": feed,
            ":since": now - FIRST_DAY,
        },
    )?;
    Ok(())
}

/// Takes the unseen entries of the reader's removed sources out of the
/// timeline. An article whose first entry is among them then shows under the
/// next source that brought it.
pub(super) fn drop_unseen_of_removed(tx: &Transaction, reader: i64) -> Result<()> {
    let dropped = tx.execute(
        &format!(
            "DELETE FROM timeline
             WHERE reader_id = :reader
               AND entry_id IN (SELECT t.entry_id
                                {FROM_TIMELINE}
                                WHERE t.reader_id = :reader AND t.seen IS NULL AND s.removed = 1)"
        ),
        named_params! {":reader": reader},
    )?;
    if dropped > 0 {
        // An unseen copy becomes the entry that shows its article when the
        // timeline holds no other entry of it except later copies. It then
        // takes the mark that the settings give it.
        mark_by_settings(
            tx,
            &format!(
                "t.seen IS NULL AND t.hidden = {COPY}
                 AND NOT EXISTS (SELECT 1 {TWINS}
                                 AND (twin_row.hidden <> {COPY} OR twin_row.entry_id < t.entry_id))"
            ),
            named_params! {":reader": reader},
        )?;
    }
    Ok(())
}

/// Gives each entry of `ids` that waits unseen in the reader's timeline the
/// next place in the order of seeing, from `first` on. Returns the place
/// after the last one given.
fn give_places(tx: &Transaction, reader: i64, ids: &[i64], first: i64) -> Result<i64> {
    let mut mark = tx.prepare_cached(
        "UPDATE timeline SET seen = ?3 WHERE reader_id = ?1 AND entry_id = ?2 AND seen IS NULL",
    )?;
    let mut place = first;
    for id in ids {
        // The place is taken only when the entry was unseen.
        if mark.execute(params![reader, id, place])? == 1 {
            place += 1;
        }
    }
    Ok(place)
}

/// Finishes a return of entries to unseen: those of a removed source leave,
/// and a press of "skip to newest" can no longer be undone.
fn finish_return_to_unseen(tx: &Transaction, reader: i64) -> Result<()> {
    drop_unseen_of_removed(tx, reader)?;
    tx.execute("UPDATE reader SET undo_last = 0 WHERE id = ?1", [reader])?;
    count_change(tx, reader)?;
    Ok(())
}

/// The query of `last_place`. It has a name so that a test can check its plan.
const LAST_PLACE: &str = "SELECT seen FROM timeline
    WHERE reader_id = ?1 AND seen IS NOT NULL ORDER BY seen DESC LIMIT 1";

/// The last place given out in the reader's order of seeing. The query is
/// written so that it reads one row of the index of seen entries.
fn last_place(conn: &Connection, reader: i64) -> Result<i64> {
    let last = conn
        .query_row(LAST_PLACE, [reader], |row| row.get(0))
        .optional()?;
    Ok(last.unwrap_or(0))
}

/// The first and the last place that the reader's last press of "skip to
/// newest" gave out, while no entry has been seen after it.
fn last_skip(conn: &Connection, reader: i64) -> Result<Option<(i64, i64)>> {
    let (first, last): (i64, i64) = conn.query_row(
        "SELECT undo_first, undo_last FROM reader WHERE id = ?1",
        [reader],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    // `undo_last` is 0 once the press can no longer be undone.
    if last > 0 && last == last_place(conn, reader)? {
        Ok(Some((first, last)))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::Entry;
    use crate::store::tests::{
        ALL, GUEST, HOUR, ME, NOW, add, entry, feed, fetched, headlines, id, seen, store, unseen,
        unseen_of, with_guest,
    };
    use crate::store::{Validators, index_headlines};
    use crate::words;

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
        // a3 takes again the place that the press of "skip to newest" gave it.
        s.mark_seen(ME, &[id(&s, "a3")]).unwrap();
        assert!(!s.undo(ME).unwrap());
        assert_eq!(seen(&s, ALL), ["a1", "a2", "a3"]);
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

        // Seen marks are one for all views, and "skip to newest" keeps to the source.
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
        assert!(s.panel_sources(ME).unwrap().iter().all(|s| s.id != 2));
        let (cards, _) = s.search(ME, ALL, &sought, true, None).unwrap();
        assert_eq!(cards[0].source_id, None);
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

        let counted =
            |s: &Store, folder, tag| s.count_unseen(ME, View { folder, tag, ..ALL }).unwrap();
        let tags = |counts: &[(&str, i64)]| -> BTreeMap<String, i64> {
            counts
                .iter()
                .map(|&(tag, n)| (tag.to_string(), n))
                .collect()
        };
        // The Short is hidden, and the views leave it out.
        assert_eq!(
            counted(&s, None, None),
            UnseenCounts {
                all: 4,
                folders: BTreeMap::from([(1, 3), (2, 1)]),
                tags: tags(&[("News", 3), ("Video", 4)]),
                sources: BTreeMap::from([(1, 3), (2, 1)]),
            }
        );
        // A folder keeps the tag of the view, and a tag its folder.
        assert_eq!(
            counted(&s, None, Some("News")),
            UnseenCounts {
                all: 3,
                folders: BTreeMap::from([(1, 3)]),
                tags: tags(&[("News", 3), ("Video", 4)]),
                sources: BTreeMap::from([(1, 3), (2, 1)]),
            }
        );
        assert_eq!(
            counted(&s, Some(2), None),
            UnseenCounts {
                all: 4,
                folders: BTreeMap::from([(1, 3), (2, 1)]),
                tags: tags(&[("Video", 1)]),
                sources: BTreeMap::from([(1, 3), (2, 1)]),
            }
        );

        s.mark_seen(ME, &[id(&s, "a1")]).unwrap();
        s.show_shorts(ME, true).unwrap();
        assert_eq!(
            counted(&s, None, None),
            UnseenCounts {
                all: 4,
                folders: BTreeMap::from([(1, 2), (2, 2)]),
                tags: tags(&[("News", 2), ("Video", 4)]),
                sources: BTreeMap::from([(1, 2), (2, 2)]),
            }
        );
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
        // a4 is the article b2 again, and comes with a later fetch of a.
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
    fn a_link_that_a_feed_gives_to_every_entry_makes_no_copies() {
        let mut s = store();
        // Every episode has the link of the show, and so has a2 of another source.
        let episode = |name: &str, time: i64| {
            let mut e = entry(name, Some(time));
            e.link = Some("https://example.org/a2".into());
            e
        };
        let show = "https://example.org/show";
        let old = [1, 2].map(|n| episode(&format!("past{n}"), NOW - (70 + n) * HOUR));
        let mut listed = feed(old.into());
        listed.entries.push(episode("e1", NOW));
        add(&mut s, show, None, &listed, NOW).unwrap();
        assert!(unseen(&s, ALL).contains(&"e1".into()));
        let past = words::sought("past2").unwrap();
        assert_eq!(
            headlines(&s.search(ME, ALL, &past, true, None).unwrap().0),
            ["past2"]
        );

        // The entries of a discussion site with one link discuss one article.
        let discussed = |name: &str| {
            let mut e = episode(name, NOW);
            e.discussion_link = Some(format!("https://example.org/{name}"));
            e
        };
        let site = feed(vec![discussed("d1"), discussed("d2")]);
        add(&mut s, "https://example.org/site", None, &site, NOW).unwrap();
        assert_eq!(
            unseen(&s, ALL)
                .iter()
                .filter(|h| h.starts_with('d'))
                .count(),
            0
        );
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
        assert!(unseen_of(&s, GUEST).is_empty());
        s.show_shorts(GUEST, true).unwrap();
        assert_eq!(unseen_of(&s, GUEST), ["short"]);
    }

    #[test]
    fn open_page_gets_late_arrivals_and_the_next_page() {
        let mut s = store();
        // The page shows a1 and a2 and knows the head of that moment.
        let head = s.head().unwrap();
        let shown_up_to = (NOW - 2 * HOUR, id(&s, "a2"));

        let f = feed(vec![
            entry("early", Some(NOW - 4 * HOUR)),
            entry("a4", Some(NOW)),
        ]);
        fetched(&mut s, &f, NOW);

        assert_eq!(
            headlines(&s.late(ME, ALL, shown_up_to, head).unwrap()),
            ["early"]
        );
        assert_eq!(
            headlines(&s.unseen(ME, ALL, shown_up_to).unwrap().0),
            ["a3", "a4"]
        );
    }

    #[test]
    fn bookmarks_list_the_last_bookmarked_first() {
        let mut s = store();
        s.bookmark(ME, 3, NOW).unwrap();
        s.bookmark(ME, 1, NOW + 1).unwrap();
        s.bookmark(ME, 3, NOW + 2).unwrap();
        assert_eq!(headlines(&s.bookmarks(ME, None).unwrap()), ["a1", "a3"]);
        assert!(matches!(s.bookmark(ME, 9, NOW), Err(Error::NotFound)));

        let shown = s.unseen(ME, ALL, (0, 0)).unwrap().0;
        let marked: Vec<bool> = shown.iter().map(|c| c.bookmarked).collect();
        assert_eq!(headlines(&shown), ["a1", "a2", "a3"]);
        assert_eq!(marked, [true, false, true]);

        // A bookmark outlives its source.
        s.remove_source(ME, 1).unwrap();
        s.unbookmark(ME, 1).unwrap();
        assert_eq!(headlines(&s.bookmarks(ME, None).unwrap()), ["a3"]);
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
            opened(&s.unseen(ME, ALL, (0, 0)).unwrap().0),
            [false, true, false]
        );
        s.bookmark(ME, 2, NOW).unwrap();
        assert_eq!(opened(&s.bookmarks(ME, None).unwrap()), [true]);
        assert_eq!(
            opened(&s.search(ME, ALL, "a2", true, None).unwrap().0),
            [true]
        );
    }

    #[test]
    fn a_tag_narrows_the_bookmarks_to_the_sources_that_carry_it() {
        let mut s = store();
        let f = feed(vec![
            entry("b1", Some(NOW - HOUR)),
            entry("b2", Some(NOW - HOUR)),
        ]);
        add(&mut s, "https://example.org/b", None, &f, NOW).unwrap();
        s.tag_source(ME, 2, "Video", true).unwrap();
        s.tag_source(ME, 2, "German", true).unwrap();
        let (b1, b2) = (id(&s, "b1"), id(&s, "b2"));
        for (id, at) in [(1, NOW), (b1, NOW + 1), (b2, NOW + 2)] {
            s.bookmark(ME, id, at).unwrap();
        }
        let video = Some("Video");
        let listed = s.bookmarks(ME, None).unwrap();
        assert_eq!(headlines(&listed), ["b2", "b1", "a1"]);
        assert_eq!(listed[0].tags, ["German", "Video"]);
        assert!(listed[2].tags.is_empty());
        assert_eq!(headlines(&s.bookmarks(ME, video).unwrap()), ["b2", "b1"]);
        assert!(s.bookmarks(ME, Some("News")).unwrap().is_empty());

        // The bookmarks that the tag leaves out keep their places.
        s.mark_opened(ME, 1).unwrap();
        s.mark_opened(ME, b1).unwrap();
        let taken = s.unbookmark_opened(ME, video).unwrap();
        assert_eq!(
            taken,
            [Bookmark {
                id: b1,
                at: NOW + 1
            }]
        );
        assert_eq!(headlines(&s.bookmarks(ME, None).unwrap()), ["b2", "a1"]);

        // A removed source has no tags.
        s.remove_source(ME, 2).unwrap();
        assert!(s.bookmarks(ME, video).unwrap().is_empty());
        let listed = s.bookmarks(ME, None).unwrap();
        assert_eq!(headlines(&listed), ["b2", "a1"]);
        assert!(listed[0].tags.is_empty());
    }

    #[test]
    fn the_bookmarks_of_opened_entries_go_at_once_and_come_back_to_their_places() {
        let mut s = store();
        for (id, at) in [(1, NOW), (2, NOW + 1), (3, NOW + 2)] {
            s.bookmark(ME, id, at).unwrap();
        }
        s.mark_opened(ME, 1).unwrap();
        s.mark_opened(ME, 3).unwrap();
        let mut taken = s.unbookmark_opened(ME, None).unwrap();
        taken.sort_by_key(|b| b.id);
        let had = |id, at| Bookmark { id, at };
        assert_eq!(taken, [had(1, NOW), had(3, NOW + 2)]);
        assert_eq!(headlines(&s.bookmarks(ME, None).unwrap()), ["a2"]);
        assert!(s.unbookmark_opened(ME, None).unwrap().is_empty());

        // An entry that the reader cannot reach keeps the others from coming back.
        let foreign = [had(1, NOW), had(9, NOW)];
        assert!(matches!(
            s.put_back_bookmarks(ME, &foreign),
            Err(Error::NotFound)
        ));
        assert_eq!(headlines(&s.bookmarks(ME, None).unwrap()), ["a2"]);
        s.put_back_bookmarks(ME, &taken).unwrap();
        assert_eq!(
            headlines(&s.bookmarks(ME, None).unwrap()),
            ["a3", "a2", "a1"]
        );
    }

    #[test]
    fn the_last_place_is_read_from_the_index() {
        let s = store();
        let plan: String = s
            .conn
            .query_row(&format!("EXPLAIN QUERY PLAN {LAST_PLACE}"), [ME], |row| {
                row.get(3)
            })
            .unwrap();
        assert!(plan.contains("timeline_seen"), "{plan}");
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
            // Each page is older than the ones before it and goes in front of them.
            let page: Vec<String> = page.into_iter().map(|c| c.headline).collect();
            shown = [page, shown].concat();
            if !older {
                break;
            }
        }
        let mut after = (0, 0);
        loop {
            let (page, more) = s.unseen(ME, ALL, after).unwrap();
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
    fn a_folder_kept_out_of_the_common_timeline_waits_in_its_own() {
        let mut s = store();
        s.add_folder(ME, "News").unwrap();
        let b = feed(vec![entry("b1", Some(NOW))]);
        add(&mut s, "https://example.org/b", Some(2), &b, NOW).unwrap();
        s.tag_source(ME, 2, "Daily", true).unwrap();
        s.show_in_common(ME, 2, false).unwrap();
        let news = View {
            folder: Some(2),
            ..ALL
        };
        let daily = View {
            tag: Some("Daily"),
            ..ALL
        };

        assert_eq!(unseen(&s, ALL), ["a1", "a2", "a3"]);
        assert_eq!(unseen(&s, news), ["b1"]);
        assert_eq!(unseen(&s, daily), ["b1"]);
        let counts = s.count_unseen(ME, ALL).unwrap();
        assert_eq!(counts.all, 3);
        assert_eq!(counts.folders, BTreeMap::from([(1, 3), (2, 1)]));
        assert_eq!(s.count_unseen(ME, daily).unwrap().all, 1);
        // A press of "skip to newest" in the common timeline leaves the folder
        // as it is, and the search there finds it.
        let head = s.head().unwrap();
        s.skip_to_newest(ME, ALL, head).unwrap();
        assert_eq!(unseen(&s, news), ["b1"]);
        let sought = words::sought("b1").unwrap();
        assert_eq!(s.search(ME, ALL, &sought, false, None).unwrap().0.len(), 1);

        s.show_in_common(ME, 2, true).unwrap();
        assert_eq!(unseen(&s, ALL), ["b1"]);
        assert!(matches!(
            s.show_in_common(ME, 9, true),
            Err(Error::NotFound)
        ));
    }

    #[test]
    fn the_unseen_entries_are_read_in_order_from_the_index() {
        let s = store();
        let sql = format!("EXPLAIN QUERY PLAN {}", cards_in_view(UNSEEN_AFTER));
        let mut query = s.conn.prepare(&sql).unwrap();
        let rows = query
            .query_map(
                named_params! {
                    ":reader": ME,
                    ":folder": None::<i64>,
                    ":tag": None::<&str>,
                    ":source": None::<i64>,
                    ":time": 0,
                    ":id": 0,
                    ":limit": 10,
                },
                |row| row.get(3),
            )
            .unwrap();
        let plan: Vec<String> = rows.collect::<rusqlite::Result<_>>().unwrap();
        let plan = plan.join("; ");
        assert!(plan.contains("timeline_unseen"), "{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    }
}
