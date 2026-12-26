//! The fetches of the feeds, the entries that they bring, and where the
//! picture of an entry is to be had.

use std::collections::{HashMap, HashSet};
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OptionalExtension, Transaction, named_params, params};

use super::timeline::bring_new_entry;
use super::{Error, Result, Store};
use crate::feed::{Entry, Feed};
use crate::words;

/// What a feed said about its version. The fetcher sends it back with the
/// next request.
#[derive(Default)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// What the fetcher needs to ask a feed.
pub struct DueFeed {
    pub id: i64,
    pub feed_url: String,
    pub validators: Validators,
}

/// Where the picture of an entry is to be had.
#[derive(Debug, PartialEq)]
pub enum Picture {
    At(String),
    /// The page of the article, which has not been asked for its picture yet.
    OnPage(String),
}

/// True for a feed that a reader has as a source.
const HAS_READERS: &str = "EXISTS (SELECT 1 FROM source WHERE feed_id = feed.id AND removed = 0)";

/// Puts the words of a headline into the index of the search, in the place
/// of those that the entry had there.
pub(super) const INDEX_HEADLINE: &str =
    "INSERT OR REPLACE INTO headline_index (rowid, words) VALUES (?1, ?2)";

impl Store {
    // Fetching

    /// The feeds to ask now: those that a reader has as a source.
    pub fn due(&self, now: i64) -> Result<Vec<DueFeed>> {
        let sql = format!(
            "SELECT id, feed_url, etag, last_modified,
                    (SELECT max(published_at) FROM entry WHERE feed_id = feed.id)
             FROM feed
             WHERE next_fetch_at <= :now AND {HAS_READERS}"
        );
        let mut query = self.conn.prepare_cached(&sql)?;
        let rows = query.query_map(named_params! {":now": now}, |row| {
            let last_modified: Option<String> = row.get(3)?;
            let newest: Option<i64> = row.get(4)?;
            Ok(DueFeed {
                id: row.get(0)?,
                feed_url: row.get(1)?,
                validators: Validators {
                    etag: row.get(2)?,
                    last_modified: last_modified.filter(|date| !is_before(date, newest)),
                },
            })
        })?;
        let due: Vec<DueFeed> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(due)
    }

    /// Records a fetch that succeeded. `news` is absent when the feed
    /// answered that nothing has changed.
    pub fn fetched(
        &mut self,
        feed: i64,
        news: Option<(&Feed, &Validators)>,
        next_fetch_at: i64,
        now: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let has_readers: bool = tx.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM feed WHERE id = :feed AND {HAS_READERS})"),
            named_params! {":feed": feed},
            |row| row.get(0),
        )?;
        // The last reader may have removed the feed while it was fetched.
        // Then the fetch is dropped: a feed that nobody has is not fetched,
        // and `take_source` counts on that when a reader takes it up again.
        if has_readers {
            record_fetch(&tx, feed, news, next_fetch_at, now)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// How many fetches of the feed have failed in a row.
    pub fn failures(&self, feed: i64) -> Result<i64> {
        let failures =
            self.conn
                .query_row("SELECT failures FROM feed WHERE id = ?1", [feed], |row| {
                    row.get(0)
                })?;
        Ok(failures)
    }

    pub fn fetch_failed(
        &mut self,
        feed: i64,
        error: &str,
        next_fetch_at: i64,
        now: i64,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE feed SET failures = failures + 1, failing_since = COALESCE(failing_since, :now),
                    error = :error, next_fetch_at = :next_fetch_at
             WHERE id = :feed",
            named_params! {
                ":feed": feed,
                ":error": error,
                ":now": now,
                ":next_fetch_at": next_fetch_at,
            },
        )?;
        Ok(())
    }

    // Pictures

    /// Where to get the picture of an entry that the reader has a source
    /// for: at the address that its feed gives, unless it has failed, else
    /// at the one that the page of its article names. `CARD_COLUMNS` in the
    /// timelines tells a card the same.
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
                |row| Ok((row.get(0)?, row.get(1)?)),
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
        // Each column changes only when the address is its own.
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
}

/// The id of the feed at the address. A new address is stored first, to be
/// fetched at `next_fetch_at`.
pub(super) fn feed_id(
    conn: &Connection,
    feed_url: &str,
    site_url: Option<&str>,
    next_fetch_at: i64,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO feed (feed_url, site_url, next_fetch_at) VALUES (?1, ?2, ?3)
         ON CONFLICT DO NOTHING",
        params![feed_url, site_url, next_fetch_at],
    )?;
    let id = conn.query_row(
        "SELECT id FROM feed WHERE feed_url = ?1",
        [feed_url],
        |row| row.get(0),
    )?;
    Ok(id)
}

/// When no reader has the feed, forgets its last fetch and its failures and
/// sets its next fetch to `next_fetch_at`, so that the next fetch counts as
/// its first: nothing was fetched while nobody had it. A feed that a reader
/// has is left as it is.
pub(super) fn reset_feed_without_readers(
    conn: &Connection,
    feed: i64,
    next_fetch_at: i64,
) -> Result<()> {
    conn.execute(
        &format!(
            "UPDATE feed SET fetched_at = NULL, next_fetch_at = :next_fetch_at, failures = 0,
                    failing_since = NULL, error = NULL
             WHERE id = :feed AND NOT {HAS_READERS}"
        ),
        named_params! {":feed": feed, ":next_fetch_at": next_fetch_at},
    )?;
    Ok(())
}

/// True when the `Last-Modified` of a feed is before the time of its newest
/// entry. The site does not keep such a date up, and to a request with it
/// would go on answering that nothing has changed.
fn is_before(last_modified: &str, newest: Option<i64>) -> bool {
    let changed = httpdate::parse_http_date(last_modified).ok();
    let changed = changed.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    match (changed, newest) {
        (Some(changed), Some(newest)) => (changed.as_secs() as i64) < newest,
        _ => false,
    }
}

/// Records a fetch that succeeded.
pub(super) fn record_fetch(
    tx: &Transaction,
    feed: i64,
    news: Option<(&Feed, &Validators)>,
    next_fetch_at: i64,
    now: i64,
) -> Result<()> {
    let first: bool = tx.query_row(
        "SELECT fetched_at IS NULL FROM feed WHERE id = ?1",
        [feed],
        |row| row.get(0),
    )?;
    tx.execute(
        "UPDATE feed SET fetched_at = ?2, next_fetch_at = ?3, failures = 0,
                failing_since = NULL, error = NULL
         WHERE id = ?1",
        params![feed, now, next_fetch_at],
    )?;
    if let Some((parsed, validators)) = news {
        tx.execute(
            "UPDATE feed SET etag = ?2, last_modified = ?3 WHERE id = ?1",
            params![feed, validators.etag, validators.last_modified],
        )?;
        put_entries(tx, feed, &parsed.entries, first, now)?;
    }
    Ok(())
}

/// Stores the entries of one fetch, the `first` of the feed or a later one.
/// A known entry takes the new text and keeps its place and its marks. A new
/// one enters the timelines of the readers who have the feed as a source.
fn put_entries(
    tx: &Transaction,
    feed: i64,
    entries: &[Entry],
    first: bool,
    now: i64,
) -> Result<()> {
    // The parser gives the newest entry first, and ids have to grow with
    // time, also among entries with one time or with none. The entries are
    // reversed before the sort, which is stable and so leaves those with one
    // time oldest first.
    let mut entries: Vec<&Entry> = entries.iter().rev().collect();
    entries.sort_by_key(|e| e.published_at.unwrap_or(i64::MAX));

    // How many times the feed lists each link and each time of publication,
    // and the ids that it lists.
    let mut links: HashMap<&str, usize> = HashMap::new();
    let mut times: HashMap<i64, usize> = HashMap::new();
    for e in &entries {
        if let Some(link) = e.link.as_deref() {
            *links.entry(link).or_default() += 1;
        }
        if let Some(time) = e.published_at {
            *times.entry(time).or_default() += 1;
        }
    }
    let listed_ids: HashSet<&str> = entries.iter().map(|e| e.id_in_feed.as_str()).collect();

    let mut stored = tx.prepare("SELECT 1 FROM entry WHERE feed_id = ?1 AND id_in_feed = ?2")?;
    let mut put = tx.prepare(
        "INSERT INTO entry (feed_id, id_in_feed, link, discussion_link, headline, description,
                            published_at, arrived_at, time, picture)
         VALUES (:feed, :id_in_feed, :link, :discussion_link, :headline, :description,
                 :published_at, :now, :time, :picture)
         ON CONFLICT (feed_id, id_in_feed) DO UPDATE
         SET link = excluded.link, discussion_link = excluded.discussion_link,
             headline = excluded.headline, description = excluded.description,
             picture = excluded.picture
         WHERE link IS NOT excluded.link OR discussion_link IS NOT excluded.discussion_link
            OR headline <> excluded.headline OR description <> excluded.description
            OR picture IS NOT excluded.picture
         RETURNING id",
    )?;
    let mut index = tx.prepare(INDEX_HEADLINE)?;
    for e in entries {
        // The checks run in this order and stop at the first that is true.
        // Each of the last two, when true, gives a stored entry the new id.
        let known = stored.exists(params![feed, e.id_in_feed])?
            || took_over_by_link(tx, feed, e, &links)?
            || took_over_by_time(tx, feed, e, &times, &listed_ids)?;
        // The time of publication, or that of the arrival when the feed
        // gives none or one in the future.
        let time = match e.published_at {
            Some(at) if at <= now => at,
            _ => now,
        };
        let entry = named_params! {
            ":feed": feed,
            ":id_in_feed": e.id_in_feed,
            ":link": e.link,
            ":discussion_link": e.discussion_link,
            ":headline": e.headline,
            ":description": e.description,
            ":published_at": e.published_at,
            ":now": now,
            ":time": time,
            ":picture": e.picture,
        };
        // The id of the entry, when it is new or has changed.
        let written: Option<i64> = put.query_row(entry, |row| row.get(0)).optional()?;
        let Some(id) = written else {
            continue;
        };
        index.execute(params![id, words::of_headline(&e.headline)])?;
        if known {
            continue;
        }
        // An entry without a date is as new as its arrival. In the first
        // fetch, which brings the feed's whole past, it stays out of the
        // timelines.
        let published = match e.published_at {
            Some(at) => at,
            None if first => continue,
            None => now,
        };
        bring_new_entry(tx, feed, id, time, published)?;
    }
    Ok(())
}

/// Some sites give an entry a new id when they change it. An entry with an
/// id that is not stored takes over the stored entry with its link and with
/// its time of publication or its headline. A feed that lists one entry at
/// a time under one link, such as a comic of the day, so gives a new entry
/// each time. A link that the feed lists more than once, as a podcast does
/// with the page of the show, tells nothing. Nor does the link of an entry
/// with a discussion: there the id names the discussion, and an article
/// that is discussed again is another entry.
fn took_over_by_link(
    conn: &Connection,
    feed: i64,
    e: &Entry,
    links: &HashMap<&str, usize>,
) -> Result<bool> {
    let Some(link) = e.link.as_deref() else {
        return Ok(false);
    };
    if links[link] > 1 || e.discussion_link.is_some() {
        return Ok(false);
    }
    // Of several stored entries that match, the last to arrive is taken over.
    let mut take_over = conn.prepare_cached(
        "UPDATE entry SET id_in_feed = :id_in_feed
         WHERE id = (SELECT MAX(id) FROM entry
                     WHERE feed_id = :feed AND link = :link
                       AND (published_at = :published_at OR headline = :headline))",
    )?;
    let taken = take_over.execute(named_params! {
        ":feed": feed,
        ":link": link,
        ":id_in_feed": e.id_in_feed,
        ":published_at": e.published_at,
        ":headline": e.headline,
    })?;
    Ok(taken == 1)
}

/// Other sites change the link with the id, and the time of publication
/// stays. An entry with an id that is not stored takes over the stored
/// entry with its time, when that is the only one and the feed has stopped
/// listing it. A time that the feed lists more than once tells nothing.
fn took_over_by_time(
    conn: &Connection,
    feed: i64,
    e: &Entry,
    times: &HashMap<i64, usize>,
    listed_ids: &HashSet<&str>,
) -> Result<bool> {
    let Some(at) = e.published_at else {
        return Ok(false);
    };
    if times[&at] > 1 {
        return Ok(false);
    }
    // Two rows are enough to tell that the time is not the stored entry's alone.
    let mut query = conn.prepare_cached(
        "SELECT id, id_in_feed FROM entry WHERE feed_id = ?1 AND published_at = ?2 LIMIT 2",
    )?;
    let rows = query.query_map(params![feed, at], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let same_time: Vec<(i64, String)> = rows.collect::<rusqlite::Result<_>>()?;
    if same_time.len() != 1 {
        return Ok(false);
    }
    let (id, stored_id_in_feed) = &same_time[0];
    if listed_ids.contains(stored_id_in_feed.as_str()) {
        return Ok(false);
    }
    let mut take_over = conn.prepare_cached("UPDATE entry SET id_in_feed = ?2 WHERE id = ?1")?;
    take_over.execute(params![id, e.id_in_feed])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::View;
    use crate::store::tests::{
        ALL, HOUR, ME, NOW, add, entry, feed, fetched, id, seen, store, unseen,
    };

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
    fn a_picture_of_the_feed_that_fails_gives_way_to_that_of_the_page() {
        let mut s = store();
        let with = |address: &str| {
            let mut e = entry("a3", Some(NOW - HOUR));
            e.picture = Some(address.into());
            feed(vec![e])
        };
        let shown = |s: &Store| s.unseen(ME, ALL, (0, 0)).unwrap().0[2].picture;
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
        let shown = |s: &Store, n: usize| s.unseen(ME, ALL, (0, 0)).unwrap().0[n].picture;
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
    fn a_failed_fetch_is_counted_and_a_good_one_clears_it() {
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
    fn validators_come_back_with_the_next_fetch() {
        let mut s = store();
        let validators = Validators {
            etag: Some("\"v2\"".into()),
            last_modified: None,
        };
        s.fetched(1, Some((&feed(vec![]), &validators)), NOW, NOW)
            .unwrap();
        // A fetch without news keeps them.
        s.fetched(1, None, NOW, NOW).unwrap();
        assert_eq!(
            s.due(NOW).unwrap()[0].validators.etag.as_deref(),
            Some("\"v2\"")
        );
    }

    #[test]
    fn a_date_of_change_before_the_newest_entry_is_not_sent_back() {
        let sent_back = |changed: i64| {
            let mut s = store();
            let at = UNIX_EPOCH + Duration::from_secs(changed as u64);
            let validators = Validators {
                etag: None,
                last_modified: Some(httpdate::fmt_http_date(at)),
            };
            let news = feed(vec![entry("new", Some(NOW))]);
            s.fetched(1, Some((&news, &validators)), NOW, NOW).unwrap();
            s.due(NOW).unwrap()[0].validators.last_modified.is_some()
        };
        assert!(sent_back(NOW));
        assert!(!sent_back(NOW - HOUR));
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
        let b = View {
            source: Some(2),
            ..ALL
        };
        assert!(unseen(&s, b).is_empty());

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
}
