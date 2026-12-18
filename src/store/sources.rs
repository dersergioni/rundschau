//! The sources of a reader, with their tags, and the outline of them that
//! an OPML file brings in and takes out.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Transaction, named_params, params};
use serde::Serialize;

use super::feeds::{Validators, feed_id, record_fetch, reset_feed_without_readers};
use super::folders::{check_folder, default_folder, folder_named_or_new};
use super::timeline::{bring_last_day, drop_unseen_of_removed};
use super::{Error, Result, Store, count_change, found};
use crate::feed::Feed;
use crate::opml;

/// What the side panel has of a source.
#[derive(Serialize)]
pub struct PanelSource {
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

#[derive(Debug, PartialEq)]
pub enum Added {
    New,
    /// A source that the reader had removed was taken up again.
    Revived,
    Exists,
}

/// Gives a source a tag, unless it has it.
const ADD_TAG: &str = "INSERT OR IGNORE INTO source_tag (source_id, tag) VALUES (?1, ?2)";

impl Store {
    pub fn sources(&self, reader: i64) -> Result<Vec<Source>> {
        let mut tags = tags_by_source(&self.conn, reader)?;
        let mut query = self.conn.prepare_cached(
            "SELECT s.id AS id,
                    s.title AS title,
                    feed.feed_url AS feed_url,
                    s.folder_id AS folder_id,
                    (SELECT MAX(time) FROM entry WHERE feed_id = feed.id) AS last_entry_at,
                    feed.failing_since AS failing_since,
                    feed.error AS error
             FROM source s JOIN feed ON feed.id = s.feed_id
             WHERE s.reader_id = ?1 AND s.removed = 0
             ORDER BY s.title COLLATE NOCASE",
        )?;
        let rows = query.query_map([reader], |row| {
            let id = row.get("id")?;
            Ok(Source {
                id,
                title: row.get("title")?,
                feed_url: row.get("feed_url")?,
                folder_id: row.get("folder_id")?,
                tags: tags.remove(&id).unwrap_or_default(),
                last_entry_at: row.get("last_entry_at")?,
                failing_since: row.get("failing_since")?,
                error: row.get("error")?,
            })
        })?;
        let sources: Vec<Source> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(sources)
    }

    /// The sources as the side panel has them, in the order of `sources`.
    pub fn panel_sources(&self, reader: i64) -> Result<Vec<PanelSource>> {
        let mut tags = tags_by_source(&self.conn, reader)?;
        let mut query = self.conn.prepare_cached(
            "SELECT id, title, folder_id FROM source
             WHERE reader_id = ?1 AND removed = 0 ORDER BY title COLLATE NOCASE",
        )?;
        let rows = query.query_map([reader], |row| {
            let id = row.get(0)?;
            Ok(PanelSource {
                id,
                title: row.get(1)?,
                folder_id: row.get(2)?,
                tags: tags.remove(&id).unwrap_or_default(),
            })
        })?;
        let sources: Vec<PanelSource> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(sources)
    }

    /// The tags that the reader's sources carry, in the order of their names.
    pub fn tags(&self, reader: i64) -> Result<Vec<String>> {
        let mut query = self.conn.prepare_cached(
            "SELECT DISTINCT source_tag.tag
             FROM source_tag JOIN source s ON s.id = source_tag.source_id
             WHERE s.reader_id = ?1 AND s.removed = 0 ORDER BY source_tag.tag COLLATE NOCASE",
        )?;
        let rows = query.query_map([reader], |row| row.get(0))?;
        let tags: Vec<String> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(tags)
    }

    /// When a feed of the reader's sources was last fetched.
    pub fn fetched_at(&self, reader: i64) -> Result<Option<i64>> {
        let fetched_at = self.conn.query_row(
            "SELECT MAX(feed.fetched_at) FROM source s JOIN feed ON feed.id = s.feed_id
             WHERE s.reader_id = ?1 AND s.removed = 0",
            [reader],
            |row| row.get(0),
        )?;
        Ok(fetched_at)
    }

    /// Whether the reader has a source with this feed address now. A folder
    /// that is named has to be the reader's. The API asks before it downloads
    /// the feed.
    pub fn has_source(&self, reader: i64, feed_url: &str, folder: Option<i64>) -> Result<bool> {
        if let Some(id) = folder {
            check_folder(&self.conn, reader, id)?;
        }
        let has_source = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM source s JOIN feed ON feed.id = s.feed_id
                            WHERE s.reader_id = ?1 AND feed.feed_url = ?2 AND s.removed = 0)",
            params![reader, feed_url],
            |row| row.get(0),
        )?;
        Ok(has_source)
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
            Some(id) => {
                check_folder(&tx, reader, id)?;
                id
            }
            None => default_folder(&tx, reader)?,
        };
        let (parsed, _) = news;
        // The source as a file would list it, which is what `take_source` takes.
        let listed = opml::Source {
            title: parsed.title.clone(),
            feed_url: feed_url.into(),
            site_url: parsed.site_url.clone(),
            tags: Vec::new(),
        };
        let added = take_source(&tx, reader, &listed, folder, Some(news), next_fetch_at, now)?;
        if added != Added::Exists {
            count_change(&tx, reader)?;
        }
        tx.commit()?;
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
                Some(name) => folder_named_or_new(&tx, reader, name)?,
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
            count_change(&tx, reader)?;
        }
        tx.commit()?;
        Ok((added, had))
    }

    /// The folders of the reader in their order, each with its sources and
    /// their tags, as a file lists them. The default folder has no name there.
    pub fn outline(&self, reader: i64) -> Result<Vec<opml::Folder>> {
        let mut tags = tags_by_source(&self.conn, reader)?;
        let mut by_folder: HashMap<i64, Vec<opml::Source>> = HashMap::new();
        let mut query = self.conn.prepare_cached(
            "SELECT s.id AS id, s.folder_id AS folder_id, s.title AS title,
                    feed.feed_url AS feed_url, feed.site_url AS site_url
             FROM source s JOIN feed ON feed.id = s.feed_id
             WHERE s.reader_id = ?1 AND s.removed = 0
             ORDER BY s.title COLLATE NOCASE",
        )?;
        let rows = query.query_map([reader], |row| {
            let id: i64 = row.get("id")?;
            let folder: i64 = row.get("folder_id")?;
            let listed = opml::Source {
                title: row.get("title")?,
                feed_url: row.get("feed_url")?,
                site_url: row.get("site_url")?,
                tags: tags.remove(&id).unwrap_or_default(),
            };
            Ok((folder, listed))
        })?;
        for row in rows {
            let (folder, listed) = row?;
            by_folder.entry(folder).or_default().push(listed);
        }
        let outline = self
            .folders(reader)?
            .into_iter()
            .map(|folder| opml::Folder {
                name: if folder.is_default {
                    None
                } else {
                    Some(folder.name)
                },
                sources: by_folder.remove(&folder.id).unwrap_or_default(),
            })
            .collect();
        Ok(outline)
    }

    /// Gives a source a new title, a new folder, or both. When the folder is
    /// not the reader's, nothing changes.
    pub fn change_source(
        &mut self,
        reader: i64,
        id: i64,
        title: Option<&str>,
        folder: Option<i64>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        check_source(&tx, reader, id)?;
        if let Some(title) = title {
            tx.execute(
                "UPDATE source SET title = ?2 WHERE id = ?1",
                params![id, title],
            )?;
        }
        if let Some(folder) = folder {
            check_folder(&tx, reader, folder)?;
            tx.execute(
                "UPDATE source SET folder_id = ?2 WHERE id = ?1",
                params![id, folder],
            )?;
            // What the views hold changes with the folder.
            count_change(&tx, reader)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Gives a source a tag, or takes it away.
    pub fn tag_source(&mut self, reader: i64, id: i64, tag: &str, carried: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        check_source(&tx, reader, id)?;
        if carried {
            tx.execute(ADD_TAG, params![id, tag])?;
        } else {
            tx.execute(
                "DELETE FROM source_tag WHERE source_id = ?1 AND tag = ?2",
                params![id, tag],
            )?;
        }
        count_change(&tx, reader)?;
        tx.commit()?;
        Ok(())
    }

    /// The reader's seen entries of a removed source stay in the timeline,
    /// and the unseen ones are kept for the search only. A feed that no
    /// reader has as a source is no longer fetched.
    pub fn remove_source(&mut self, reader: i64, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let removed = tx.execute(
            "UPDATE source SET removed = 1 WHERE reader_id = ?1 AND id = ?2 AND removed = 0",
            [reader, id],
        )?;
        found(removed)?;
        drop_unseen_of_removed(&tx, reader)?;
        count_change(&tx, reader)?;
        tx.commit()?;
        Ok(())
    }
}

/// The tags of the reader's sources, by the id of the source, each list in
/// the order of the names.
pub(super) fn tags_by_source(conn: &Connection, reader: i64) -> Result<HashMap<i64, Vec<String>>> {
    let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
    let mut query = conn.prepare_cached(
        "SELECT source_tag.source_id, source_tag.tag
         FROM source_tag JOIN source s ON s.id = source_tag.source_id
         WHERE s.reader_id = ?1 AND s.removed = 0 ORDER BY source_tag.tag COLLATE NOCASE",
    )?;
    let rows = query.query_map([reader], |row| Ok((row.get(0)?, row.get(1)?)))?;
    for row in rows {
        let (source, tag) = row?;
        tags.entry(source).or_default().push(tag);
    }
    Ok(tags)
}

/// Fails with `NotFound` unless the reader has a source with the id now.
fn check_source(conn: &Connection, reader: i64, id: i64) -> Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM source WHERE reader_id = ?1 AND id = ?2 AND removed = 0)",
        [reader, id],
        |row| row.get(0),
    )?;
    if exists { Ok(()) } else { Err(Error::NotFound) }
}

/// Gives the reader a source in a folder, with the tags that are listed
/// and the news of its feed when they were just fetched. The entries of the
/// feed's last day that are stored enter the reader's timeline. The source
/// of a new feed, or of one that no reader had, has its entries from the
/// first fetch of the feed. A source that the reader had removed comes back
/// with its tags of then.
fn take_source(
    tx: &Transaction,
    reader: i64,
    listed: &opml::Source,
    folder: i64,
    news: Option<(&Feed, &Validators)>,
    next_fetch_at: i64,
    now: i64,
) -> Result<Added> {
    let feed = feed_id(
        tx,
        &listed.feed_url,
        listed.site_url.as_deref(),
        next_fetch_at,
    )?;
    let removed: Option<bool> = tx
        .query_row(
            "SELECT removed FROM source WHERE reader_id = ?1 AND feed_id = ?2",
            [reader, feed],
            |row| row.get(0),
        )
        .optional()?;
    // The reader has the source, had it and removed it, or never had it.
    let added = match removed {
        Some(false) => return Ok(Added::Exists),
        Some(true) => Added::Revived,
        None => Added::New,
    };

    // The news is recorded, or the feed reset, before the reader has the
    // source. The readers who had the feed get the news as from any fetch,
    // and this reader gets the last day below. Only a feed that nobody had
    // is reset.
    if news.is_some() {
        record_fetch(tx, feed, news, next_fetch_at, now)?;
    } else {
        reset_feed_without_readers(tx, feed, next_fetch_at)?;
    }

    let source: i64 = if added == Added::Revived {
        tx.query_row(
            "UPDATE source SET removed = 0, folder_id = :folder, added_at = :now
             WHERE reader_id = :reader AND feed_id = :feed
             RETURNING id",
            named_params! {
                ":reader": reader,
                ":feed": feed,
                ":folder": folder,
                ":now": now,
            },
            |row| row.get(0),
        )?
    } else {
        tx.query_row(
            "INSERT INTO source (reader_id, feed_id, title, folder_id, added_at)
             VALUES (:reader, :feed, :title, :folder, :now)
             RETURNING id",
            named_params! {
                ":reader": reader,
                ":feed": feed,
                ":title": listed.title,
                ":folder": folder,
                ":now": now,
            },
            |row| row.get(0),
        )?
    };
    let mut tag = tx.prepare_cached(ADD_TAG)?;
    for name in &listed.tags {
        tag.execute(params![source, name])?;
    }
    bring_last_day(tx, reader, feed, now)?;
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::View;
    use crate::store::tests::{
        ALL, GUEST, HOUR, ME, NOW, add, entry, feed, fetched, id, seen, store, unseen,
    };
    use crate::store::timeline::FIRST_DAY;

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

    /// Tag names as the API passes them on.
    fn tags(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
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
        let future = s.unseen(ME, ALL, (0, 0)).unwrap().0.pop().unwrap();
        assert_eq!(future.time, NOW);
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
        assert!(s.unseen(GUEST, ALL, (0, 0)).unwrap().0.is_empty());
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
        let sources = s.sources(ME).unwrap();
        let placed: Vec<(&str, i64)> = sources
            .iter()
            .map(|source| (source.title.as_str(), source.folder_id))
            .collect();
        assert_eq!(placed, [("B", 2), ("C", 3), ("Example", 1)]);

        // The feed is asked in the next round. Its first fetch brings the same
        // entries as adding the source does, and the later ones bring what is
        // new.
        let b: i64 = s
            .conn
            .query_row(
                "SELECT id FROM feed WHERE feed_url = 'https://example.org/b'",
                [],
                |row| row.get(0),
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
        assert_eq!(
            add(&mut s, "https://example.org/a", None, &f, later).unwrap(),
            Added::Revived
        );
        assert_eq!(unseen(&s, ALL), ["a3", "a5"]);
        assert!(s.has_source(ME, "https://example.org/a", None).unwrap());
        assert_eq!(
            add(&mut s, "https://example.org/a", None, &f, later).unwrap(),
            Added::Exists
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
}
