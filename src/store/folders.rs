//! The folders of a reader, in the order that the reader gives them.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::{Error, Result, Store, count_change, found, name_taken};

/// The folder that every reader has from the start.
pub(super) const DEFAULT_FOLDER: &str = "Default";

#[derive(Serialize)]
pub struct Folder {
    pub id: i64,
    pub name: String,
    pub is_default: bool,
    /// Whether the common timeline shows the folder when no tag narrows it.
    pub in_common: bool,
}

const ADD_FOLDER: &str = "INSERT INTO folder (reader_id, name, position)
    VALUES (?1, ?2, (SELECT MAX(position) + 1 FROM folder WHERE reader_id = ?1))";

impl Store {
    pub fn folders(&self, reader: i64) -> Result<Vec<Folder>> {
        let mut query = self.conn.prepare_cached(
            "SELECT id, name, is_default, in_common FROM folder
             WHERE reader_id = ?1 ORDER BY position, id",
        )?;
        let rows = query.query_map([reader], |row| {
            Ok(Folder {
                id: row.get(0)?,
                name: row.get(1)?,
                is_default: row.get(2)?,
                in_common: row.get(3)?,
            })
        })?;
        let folders: Vec<Folder> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(folders)
    }

    /// Adds a folder after the others.
    pub fn add_folder(&mut self, reader: i64, name: &str) -> Result<()> {
        self.conn
            .execute(ADD_FOLDER, params![reader, name])
            .map_err(|e| name_taken(e, Error::FolderNameTaken))?;
        Ok(())
    }

    /// Moves a folder by one place, up or down. The one at the end stays.
    pub fn move_folder(&mut self, reader: i64, id: i64, up: bool) -> Result<()> {
        let mut ids: Vec<i64> = self.folders(reader)?.iter().map(|f| f.id).collect();
        let at = ids
            .iter()
            .position(|&other| other == id)
            .ok_or(Error::NotFound)?;
        if up && at > 0 {
            ids.swap(at, at - 1);
        } else if !up && at + 1 < ids.len() {
            ids.swap(at, at + 1);
        }
        let tx = self.conn.transaction()?;
        for (position, id) in (1..).zip(ids) {
            tx.execute(
                "UPDATE folder SET position = ?2 WHERE id = ?1",
                params![id, position],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn rename_folder(&mut self, reader: i64, id: i64, name: &str) -> Result<()> {
        let renamed = self
            .conn
            .execute(
                "UPDATE folder SET name = ?3 WHERE reader_id = ?1 AND id = ?2",
                params![reader, id, name],
            )
            .map_err(|e| name_taken(e, Error::FolderNameTaken))?;
        found(renamed)
    }

    /// Shows the folder in the common timeline without a tag, or keeps it out.
    pub fn show_in_common(&mut self, reader: i64, id: i64, shown: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE folder SET in_common = ?3 WHERE reader_id = ?1 AND id = ?2",
            params![reader, id, shown],
        )?;
        found(changed)?;
        count_change(&tx, reader)?;
        tx.commit()?;
        Ok(())
    }

    /// Removes a folder and moves its sources to the default one, which stays.
    pub fn remove_folder(&mut self, reader: i64, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let default = default_folder(&tx, reader)?;
        if id == default {
            return Err(Error::DefaultFolderStays);
        }
        tx.execute(
            "UPDATE source SET folder_id = ?3 WHERE reader_id = ?1 AND folder_id = ?2",
            params![reader, id, default],
        )?;
        let removed = tx.execute(
            "DELETE FROM folder WHERE reader_id = ?1 AND id = ?2",
            [reader, id],
        )?;
        found(removed)?;
        count_change(&tx, reader)?;
        tx.commit()?;
        Ok(())
    }
}

/// The reader's folder of this name, made after the others when there is none.
pub(super) fn folder_named_or_new(conn: &Connection, reader: i64, name: &str) -> Result<i64> {
    let id = conn
        .query_row(
            "SELECT id FROM folder WHERE reader_id = ?1 AND name = ?2",
            params![reader, name],
            |row| row.get(0),
        )
        .optional()?;
    match id {
        Some(id) => Ok(id),
        None => {
            conn.execute(ADD_FOLDER, params![reader, name])?;
            Ok(conn.last_insert_rowid())
        }
    }
}

pub(super) fn default_folder(conn: &Connection, reader: i64) -> Result<i64> {
    let id = conn.query_row(
        "SELECT id FROM folder WHERE reader_id = ?1 AND is_default = 1",
        [reader],
        |row| row.get(0),
    )?;
    Ok(id)
}

/// Fails with `NoSuchFolder` unless the reader has a folder with the id.
pub(super) fn check_folder(conn: &Connection, reader: i64, id: i64) -> Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM folder WHERE reader_id = ?1 AND id = ?2)",
        [reader, id],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(Error::NoSuchFolder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::View;
    use crate::store::tests::{ALL, ME, NOW, add, entry, feed, id, seen, store, unseen};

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
        assert!(matches!(
            s.remove_folder(ME, 1),
            Err(Error::DefaultFolderStays)
        ));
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
        assert!(matches!(
            s.add_folder(ME, "Photo"),
            Err(Error::FolderNameTaken)
        ));
        assert!(matches!(
            s.rename_folder(ME, 3, "Photo"),
            Err(Error::FolderNameTaken)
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
}
