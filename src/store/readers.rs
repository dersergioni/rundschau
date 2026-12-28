//! The readers, the devices they are signed in on, and the invitations.
//!
//! A device keeps a token and shows it with every request, and a mark by which
//! it is known again at its next sign-in. The file holds the hashes of both,
//! from which they cannot be made.

use rusqlite::{Connection, OptionalExtension, Transaction, named_params, params};
use serde::Serialize;

use super::folders::DEFAULT_FOLDER;
use super::{Error, Result, Store, found, name_taken};

/// A session ends after this many seconds without use.
pub const SESSION_LASTS: i64 = 90 * 24 * 60 * 60;
/// The use of a session is noted once in this many seconds.
const NOTED_EVERY: i64 = 60 * 60;
/// A device keeps its mark for this many seconds after its last use, the
/// longest that browsers keep a cookie, and the file the name that the reader
/// has given it.
pub const MARK_LASTS: i64 = 400 * 24 * 60 * 60;

/// What tells a name from another: names that differ only in the case of
/// their letters are one name.
pub fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The reader of a request, and the session that it came with.
#[derive(Clone, Copy)]
pub struct Session {
    pub reader: i64,
    pub device: i64,
    pub is_owner: bool,
    /// The use was noted just now, and the session lasts its full time
    /// again: the device has to keep its token as long.
    pub renewed: bool,
}

/// Whom an invitation is for: a reader with a name, or one who has yet to
/// choose it.
#[derive(Serialize)]
pub struct Invited {
    pub name: Option<String>,
}

/// What a device brings to a sign-in: the hashes of the token that it is
/// about to keep and of its mark, and what it is, such as "Safari on Mac".
pub struct Arrival {
    pub token_hash: String,
    pub mark_hash: String,
    pub kind: String,
}

#[derive(Serialize)]
pub struct Device {
    pub id: i64,
    pub kind: String,
    /// What the reader calls it, when they have named it.
    pub name: Option<String>,
    pub used_at: i64,
    /// The device that asks.
    pub current: bool,
}

/// A reader in the list that the owner sees.
#[derive(Serialize)]
pub struct Reader {
    pub id: i64,
    /// Absent until the reader takes up the invitation.
    pub name: Option<String>,
    pub is_owner: bool,
}

#[derive(Serialize)]
pub struct Account {
    pub name: String,
    pub is_owner: bool,
    pub devices: Vec<Device>,
    /// All readers, for the owner.
    pub readers: Vec<Reader>,
}

impl Store {
    /// The id and the password hash of the reader with the name.
    pub fn reader_and_password(&self, name: &str) -> Result<Option<(i64, String)>> {
        let found = self
            .conn
            .query_row(
                "SELECT id, password FROM reader WHERE name_key = ?1 AND password IS NOT NULL",
                [name_key(name)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(found)
    }

    /// The password hash of a reader who has come.
    pub fn password(&self, reader: i64) -> Result<String> {
        let password = self.conn.query_row(
            "SELECT password FROM reader WHERE id = ?1",
            [reader],
            |row| row.get(0),
        )?;
        Ok(password)
    }

    /// Signs a device in.
    pub fn sign_in(&mut self, reader: i64, arrival: &Arrival, now: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        // What has expired goes, of every reader.
        tx.execute(
            "DELETE FROM session WHERE used_at <= ?1",
            [now - SESSION_LASTS],
        )?;
        tx.execute(
            "DELETE FROM device WHERE used_at <= ?1
             AND NOT EXISTS (SELECT 1 FROM session WHERE device_id = device.id)",
            [now - MARK_LASTS],
        )?;
        add_session(&tx, reader, arrival, now)?;
        tx.commit()?;
        Ok(())
    }

    /// The session of a token, when it has not expired.
    pub fn session(&mut self, token_hash: &str, now: i64) -> Result<Option<Session>> {
        let mut query = self.conn.prepare_cached(
            "SELECT s.id, d.reader_id, d.id, r.is_owner, s.used_at
             FROM session s JOIN device d ON d.id = s.device_id
             JOIN reader r ON r.id = d.reader_id
             WHERE s.token_hash = ?1 AND s.used_at > ?2",
        )?;
        let found: Option<(i64, i64, i64, bool, i64)> = query
            .query_row(params![token_hash, now - SESSION_LASTS], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .optional()?;
        let Some((id, reader, device, is_owner, used_at)) = found else {
            return Ok(None);
        };
        let renewed = now - used_at >= NOTED_EVERY;
        if renewed {
            self.conn
                .execute("UPDATE session SET used_at = ?2 WHERE id = ?1", [id, now])?;
            self.conn.execute(
                "UPDATE device SET used_at = ?2 WHERE id = ?1",
                [device, now],
            )?;
        }
        Ok(Some(Session {
            reader,
            device,
            is_owner,
            renewed,
        }))
    }

    /// Signs one device of the reader out, at every address of the server.
    pub fn sign_out(&mut self, reader: i64, device: i64) -> Result<()> {
        let removed = self.conn.execute(
            "DELETE FROM session
             WHERE device_id = (SELECT id FROM device WHERE id = ?2 AND reader_id = ?1)",
            [reader, device],
        )?;
        found(removed)
    }

    pub fn sign_out_everywhere(&mut self, reader: i64) -> Result<()> {
        end_sessions(&self.conn, reader, None)
    }

    /// Gives a device the name by which the reader knows it. Without one it is
    /// called by its kind.
    pub fn name_device(&mut self, reader: i64, device: i64, name: Option<&str>) -> Result<()> {
        let named = self.conn.execute(
            "UPDATE device SET name = ?3 WHERE reader_id = ?1 AND id = ?2",
            params![reader, device, name],
        )?;
        found(named)
    }

    pub fn account(&self, session: Session, now: i64) -> Result<Account> {
        let name = self.conn.query_row(
            "SELECT name FROM reader WHERE id = ?1",
            [session.reader],
            |row| row.get(0),
        )?;
        let devices = self.devices(session, now)?;
        let readers = if session.is_owner {
            self.readers()?
        } else {
            Vec::new()
        };
        Ok(Account {
            name,
            is_owner: session.is_owner,
            devices,
            readers,
        })
    }

    /// The devices that the reader of the session is signed in on, the last
    /// used first.
    fn devices(&self, session: Session, now: i64) -> Result<Vec<Device>> {
        let mut query = self.conn.prepare_cached(
            "SELECT id, kind, name, used_at FROM device
             WHERE reader_id = ?1 AND EXISTS (
                 SELECT 1 FROM session WHERE device_id = device.id AND used_at > ?2
             )
             ORDER BY used_at DESC, id DESC",
        )?;
        let rows = query.query_map([session.reader, now - SESSION_LASTS], |row| {
            let id = row.get(0)?;
            Ok(Device {
                id,
                kind: row.get(1)?,
                name: row.get(2)?,
                used_at: row.get(3)?,
                current: id == session.device,
            })
        })?;
        let devices: Vec<Device> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(devices)
    }

    /// Every reader, in the order in which they were added.
    fn readers(&self) -> Result<Vec<Reader>> {
        let mut query = self
            .conn
            .prepare_cached("SELECT id, name, is_owner FROM reader ORDER BY id")?;
        let rows = query.query_map([], |row| {
            Ok(Reader {
                id: row.get(0)?,
                name: row.get(1)?,
                is_owner: row.get(2)?,
            })
        })?;
        let readers: Vec<Reader> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(readers)
    }

    /// Gives the reader a new password. The other devices are signed out,
    /// and an invitation that waits is void.
    pub fn set_password(&mut self, session: Session, password_hash: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE reader SET password = ?2 WHERE id = ?1",
            params![session.reader, password_hash],
        )?;
        end_sessions(&tx, session.reader, Some(session.device))?;
        tx.execute(
            "DELETE FROM invitation WHERE reader_id = ?1",
            [session.reader],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Adds a reader who has yet to come, with an invitation.
    pub fn invite(&mut self, token_hash: &str, expires_at: i64) -> Result<i64> {
        let tx = self.conn.transaction()?;
        tx.execute("INSERT INTO reader DEFAULT VALUES", [])?;
        let reader = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO folder (reader_id, name, is_default, position) VALUES (?1, ?2, 1, 1)",
            params![reader, DEFAULT_FOLDER],
        )?;
        tx.execute(
            "INSERT INTO invitation (reader_id, token_hash, expires_at) VALUES (?1, ?2, ?3)",
            params![reader, token_hash, expires_at],
        )?;
        tx.commit()?;
        Ok(reader)
    }

    /// Gives a reader a new invitation, in place of an earlier one. It lets
    /// a reader who has come choose a new password.
    pub fn invite_again(&mut self, reader: i64, token_hash: &str, expires_at: i64) -> Result<()> {
        // An unknown reader gives the SELECT no row, and so `NotFound`.
        let invited = self.conn.execute(
            "INSERT OR REPLACE INTO invitation (reader_id, token_hash, expires_at)
             SELECT id, ?2, ?3 FROM reader WHERE id = ?1",
            params![reader, token_hash, expires_at],
        )?;
        found(invited)
    }

    /// Whom the invitation is for, when it has not expired.
    pub fn invited(&self, token_hash: &str, now: i64) -> Result<Invited> {
        let (_, name) = invited_reader(&self.conn, token_hash, now)?;
        Ok(Invited { name })
    }

    /// Takes up an invitation, which then is void: the reader gets the
    /// password, and the name when they have none. The device is signed in,
    /// and every other device of the reader is signed out.
    pub fn accept(
        &mut self,
        token_hash: &str,
        name: Option<&str>,
        password_hash: &str,
        arrival: &Arrival,
        now: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let (reader, current_name) = invited_reader(&tx, token_hash, now)?;
        if current_name.is_none() {
            let name = name.ok_or(Error::NameNeeded)?;
            tx.execute(
                "UPDATE reader SET name = ?2, name_key = ?3 WHERE id = ?1",
                params![reader, name, name_key(name)],
            )
            .map_err(|e| name_taken(e, Error::ReaderNameTaken))?;
        }
        tx.execute(
            "UPDATE reader SET password = ?2 WHERE id = ?1",
            params![reader, password_hash],
        )?;
        tx.execute("DELETE FROM invitation WHERE reader_id = ?1", [reader])?;
        end_sessions(&tx, reader, None)?;
        add_session(&tx, reader, arrival, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Removes a reader with all that is theirs. The feeds and their entries
    /// are common and stay.
    pub fn remove_reader(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let is_owner: Option<bool> = tx
            .query_row("SELECT is_owner FROM reader WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        match is_owner {
            None => return Err(Error::NotFound),
            Some(true) => return Err(Error::OwnerStays),
            Some(false) => {}
        }
        // SQLite refuses to delete a row that another row points at, so the
        // rows that point go first: the tags before the sources, the sources
        // before the folders, and all of them before the reader.
        tx.execute(
            "DELETE FROM source_tag WHERE source_id IN (SELECT id FROM source WHERE reader_id = ?1)",
            [id],
        )?;
        end_sessions(&tx, id, None)?;
        for theirs in [
            "device",
            "invitation",
            "bookmark",
            "opened",
            "hide_rule",
            "timeline",
            "source",
            "folder",
        ] {
            tx.execute(&format!("DELETE FROM {theirs} WHERE reader_id = ?1"), [id])?;
        }
        tx.execute("DELETE FROM reader WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// The reader with the name.
    pub fn reader_named(&self, name: &str) -> Result<Option<i64>> {
        let found = self
            .conn
            .query_row(
                "SELECT id FROM reader WHERE name_key = ?1",
                [name_key(name)],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found)
    }

    /// The owner, while they have no password.
    pub fn owner_to_come(&self) -> Result<Option<i64>> {
        let found = self
            .conn
            .query_row(
                "SELECT id FROM reader WHERE is_owner = 1 AND password IS NULL",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found)
    }
}

/// Signs the device in: the one with the mark, or a new one.
fn add_session(tx: &Transaction, reader: i64, arrival: &Arrival, now: i64) -> Result<()> {
    let device: i64 = tx.query_row(
        "INSERT INTO device (reader_id, mark_hash, kind, used_at)
         VALUES (:reader, :mark_hash, :kind, :now)
         ON CONFLICT (reader_id, mark_hash)
         DO UPDATE SET kind = excluded.kind, used_at = excluded.used_at
         RETURNING id",
        named_params! {
            ":reader": reader,
            ":mark_hash": arrival.mark_hash,
            ":kind": arrival.kind,
            ":now": now,
        },
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO session (device_id, token_hash, used_at) VALUES (?1, ?2, ?3)",
        params![device, arrival.token_hash, now],
    )?;
    Ok(())
}

/// Signs the reader out on every device, or on every one but `kept`.
fn end_sessions(conn: &Connection, reader: i64, kept: Option<i64>) -> Result<()> {
    conn.execute(
        "DELETE FROM session WHERE device_id IN (
             SELECT id FROM device WHERE reader_id = ?1 AND id IS NOT ?2
         )",
        params![reader, kept],
    )?;
    Ok(())
}

/// The reader of an invitation that has not expired, and their name.
fn invited_reader(conn: &Connection, token_hash: &str, now: i64) -> Result<(i64, Option<String>)> {
    let found = conn
        .query_row(
            "SELECT r.id, r.name FROM invitation i JOIN reader r ON r.id = i.reader_id
             WHERE i.token_hash = ?1 AND i.expires_at > ?2",
            params![token_hash, now],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    found.ok_or(Error::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::View;
    use crate::store::tests::{
        ALL, GUEST, ME, NOW, add, entry, feed, fetched, headlines, id, seen_of, unseen_of,
        with_guest,
    };

    const SAFARI: &str = "Safari on Mac";

    /// A sign-in with the token on a device whose mark is the token too.
    fn on(token: &str) -> Arrival {
        again_on(token, token, SAFARI)
    }

    fn again_on(mark: &str, token: &str, kind: &str) -> Arrival {
        Arrival {
            token_hash: token.into(),
            mark_hash: mark.into(),
            kind: kind.into(),
        }
    }

    /// A store without sources whose owner has come as Ben, signed in with
    /// the token "mac".
    fn signed_in_owner() -> (Store, i64) {
        let mut s = Store::open(":memory:").unwrap();
        let owner = s.owner_to_come().unwrap().unwrap();
        s.invite_again(owner, "first", NOW + 10).unwrap();
        s.accept("first", Some("Ben"), "hash", &on("mac"), NOW)
            .unwrap();
        (s, owner)
    }

    #[test]
    fn an_invitation_is_taken_up_once_and_signs_the_device_in() {
        let mut s = Store::open(":memory:").unwrap();
        let owner = s.owner_to_come().unwrap().unwrap();
        s.invite_again(owner, "first", NOW + 10).unwrap();
        s.invite_again(owner, "second", NOW + 10).unwrap();
        assert!(matches!(s.invited("first", NOW), Err(Error::NotFound)));
        assert!(matches!(
            s.invited("second", NOW + 10),
            Err(Error::NotFound)
        ));
        assert_eq!(s.invited("second", NOW).unwrap().name, None);
        assert!(matches!(
            s.invite_again(9, "third", NOW),
            Err(Error::NotFound)
        ));

        let nameless = s.accept("second", None, "hash", &on("mac"), NOW);
        assert!(matches!(nameless, Err(Error::NameNeeded)));
        s.accept("second", Some("Ben"), "hash", &on("mac"), NOW)
            .unwrap();
        assert!(matches!(s.invited("second", NOW), Err(Error::NotFound)));
        assert_eq!(s.owner_to_come().unwrap(), None);
        assert_eq!(
            s.reader_and_password("ben").unwrap(),
            Some((owner, "hash".into()))
        );
        assert_eq!(s.reader_named("BEN").unwrap(), Some(owner));
        let session = s.session("mac", NOW).unwrap().unwrap();
        assert!(session.is_owner && session.reader == owner && !session.renewed);
    }

    #[test]
    fn an_invited_reader_has_a_folder_and_a_name_of_their_own() {
        let (mut s, owner) = signed_in_owner();
        let guest = s.invite("guest", NOW + 10).unwrap();
        assert_eq!(s.reader_and_password("Ада").unwrap(), None);
        let taken = s.accept("guest", Some("BEN"), "hash", &on("phone"), NOW);
        assert!(matches!(taken, Err(Error::ReaderNameTaken)));
        s.accept("guest", Some("Ада"), "hers", &on("phone"), NOW)
            .unwrap();
        assert!(!s.session("phone", NOW).unwrap().unwrap().is_owner);
        let folders = s.folders(guest).unwrap();
        assert_eq!((folders.len(), folders[0].is_default), (1, true));

        // A new invitation keeps the name, gives a new password and signs the devices out.
        s.invite_again(guest, "again", NOW + 10).unwrap();
        assert_eq!(
            s.invited("again", NOW).unwrap().name.as_deref(),
            Some("Ада")
        );
        s.accept("again", Some("Another"), "new", &on("tablet"), NOW)
            .unwrap();
        assert!(s.session("phone", NOW).unwrap().is_none());
        assert_eq!(
            s.reader_and_password("ада").unwrap(),
            Some((guest, "new".into()))
        );
        let third = s.invite("third", NOW + 10).unwrap();
        let taken = s.accept("third", Some("АДА"), "hash", &on("phone"), NOW);
        assert!(matches!(taken, Err(Error::ReaderNameTaken)));
        s.remove_reader(third).unwrap();

        let mine = s.session("mac", NOW).unwrap().unwrap();
        let names = |s: &Store, session| -> Vec<Option<String>> {
            let account = s.account(session, NOW).unwrap();
            account
                .readers
                .into_iter()
                .map(|reader| reader.name)
                .collect()
        };
        assert_eq!(names(&s, mine), [Some("Ben".into()), Some("Ада".into())]);
        let hers = s.session("tablet", NOW).unwrap().unwrap();
        assert!(names(&s, hers).is_empty());
        assert_eq!(s.account(hers, NOW).unwrap().name, "Ада");
        assert_eq!(owner, mine.reader);
    }

    #[test]
    fn a_session_lasts_while_it_is_used() {
        let (mut s, _) = signed_in_owner();
        let at = |s: &mut Store, now| s.session("mac", now).unwrap();
        assert!(!at(&mut s, NOW + NOTED_EVERY - 1).unwrap().renewed);
        assert!(at(&mut s, NOW + NOTED_EVERY).unwrap().renewed);
        assert!(!at(&mut s, NOW + NOTED_EVERY + 1).unwrap().renewed);
        let end = NOW + NOTED_EVERY + SESSION_LASTS;
        assert!(at(&mut s, end - 1).is_some());
        assert!(s.session("another", NOW).unwrap().is_none());

        let mut s = signed_in_owner().0;
        assert!(at(&mut s, NOW + SESSION_LASTS).is_none());
    }

    #[test]
    fn devices_are_signed_out_one_by_one_and_by_a_new_password() {
        let (mut s, owner) = signed_in_owner();
        let phone = again_on("phone", "phone", "Safari on iPhone");
        s.sign_in(owner, &phone, NOW + 1).unwrap();
        let tablet = again_on("tablet", "tablet", "Safari on iPad");
        s.sign_in(owner, &tablet, NOW + 2).unwrap();
        let mine = s.session("mac", NOW + 3).unwrap().unwrap();
        let devices = |s: &Store| -> Vec<(String, bool)> {
            let account = s.account(mine, NOW + 3).unwrap();
            let devices = account.devices.into_iter();
            devices.map(|d| (d.kind, d.current)).collect()
        };
        assert_eq!(
            devices(&s),
            [
                ("Safari on iPad".to_string(), false),
                ("Safari on iPhone".to_string(), false),
                (SAFARI.to_string(), true)
            ]
        );

        let phone = s.session("phone", NOW + 3).unwrap().unwrap();
        assert!(matches!(
            s.sign_out(owner + 1, phone.device),
            Err(Error::NotFound)
        ));
        s.sign_out(owner, phone.device).unwrap();
        assert!(s.session("phone", NOW + 3).unwrap().is_none());

        s.invite_again(owner, "forgotten", NOW + 10).unwrap();
        s.set_password(mine, "new").unwrap();
        assert_eq!(s.password(owner).unwrap(), "new");
        assert_eq!(devices(&s), [(SAFARI.to_string(), true)]);
        assert!(matches!(s.invited("forgotten", NOW), Err(Error::NotFound)));

        s.sign_out_everywhere(owner).unwrap();
        assert!(s.session("mac", NOW + 3).unwrap().is_none());
    }

    #[test]
    fn a_device_is_known_again_by_its_mark_and_keeps_its_name() {
        let (mut s, owner) = signed_in_owner();
        let devices = |s: &mut Store, token: &str, now| -> Vec<(String, Option<String>, i64)> {
            let session = s.session(token, now).unwrap().unwrap();
            let devices = s.account(session, now).unwrap().devices.into_iter();
            devices.map(|d| (d.kind, d.name, d.used_at)).collect()
        };
        // Another computer with the same browser is another device.
        s.sign_in(owner, &on("work"), NOW + 1).unwrap();
        assert_eq!(devices(&mut s, "mac", NOW + 1).len(), 2);
        let work = s.session("work", NOW + 1).unwrap().unwrap().device;
        assert!(matches!(
            s.name_device(owner + 1, work, Some("Work")),
            Err(Error::NotFound)
        ));
        s.name_device(owner, work, Some("Work")).unwrap();

        // A second sign-in there adds no device, and a sign-out ends both.
        let again = again_on("work", "beta", "Chrome on Mac");
        s.sign_in(owner, &again, NOW + 2).unwrap();
        let named = ("Chrome on Mac".to_string(), Some("Work".into()), NOW + 2);
        let mac = (SAFARI.to_string(), None, NOW);
        assert_eq!(devices(&mut s, "mac", NOW + 2), [named, mac.clone()]);
        s.sign_out(owner, work).unwrap();
        for token in ["work", "beta"] {
            assert!(s.session(token, NOW + 2).unwrap().is_none());
        }
        assert_eq!(devices(&mut s, "mac", NOW + 2), [mac]);

        // Its name waits for it as long as its mark lasts.
        let last = NOW + 2 + MARK_LASTS;
        s.sign_in(owner, &again_on("work", "late", SAFARI), last - 1)
            .unwrap();
        assert_eq!(devices(&mut s, "late", last - 1)[0].1, Some("Work".into()));
        s.name_device(owner, work, None).unwrap();
        assert_eq!(devices(&mut s, "late", last - 1)[0].1, None);
        s.name_device(owner, work, Some("Work")).unwrap();
        s.sign_out(owner, work).unwrap();
        let later = last - 1 + MARK_LASTS;
        s.sign_in(owner, &on("work"), later).unwrap();
        assert_eq!(devices(&mut s, "work", later)[0].1, None);
    }

    #[test]
    fn readers_share_a_feed_and_each_has_a_timeline() {
        let (mut s, later) = with_guest();
        // The reader who had the feed got a4 as from any fetch.
        assert_eq!(unseen_of(&s, ME), ["a1", "a2", "a3", "a4"]);
        assert_eq!(unseen_of(&s, GUEST), ["a4"]);
        assert_eq!(s.due(later).unwrap().len(), 1);

        // a1 is not in the timeline of the guest and gets no mark there.
        s.mark_seen(GUEST, &[id(&s, "a4"), id(&s, "a1")]).unwrap();
        assert_eq!(seen_of(&s, GUEST), ["a4"]);
        assert!(unseen_of(&s, GUEST).is_empty());
        assert!(seen_of(&s, ME).is_empty());
        assert_eq!(unseen_of(&s, ME), ["a1", "a2", "a3", "a4"]);
        s.skip_to_newest(ME, ALL, s.head().unwrap()).unwrap();
        assert!(s.can_undo(ME).unwrap());
        assert!(!s.can_undo(GUEST).unwrap());
        assert!(!s.undo(GUEST).unwrap());
        assert!(unseen_of(&s, ME).is_empty());

        s.bookmark(GUEST, id(&s, "a4"), later).unwrap();
        assert_eq!(headlines(&s.bookmarks(GUEST, None).unwrap()), ["a4"]);
        assert!(s.bookmarks(ME, None).unwrap().is_empty());

        // The guest drops the source, and the feed is asked on for the other reader.
        s.remove_source(GUEST, 2).unwrap();
        assert_eq!(s.due(later).unwrap().len(), 1);
        fetched(&mut s, &feed(vec![entry("a5", Some(later))]), later);
        assert_eq!(unseen_of(&s, ME), ["a5"]);
        assert_eq!(seen_of(&s, GUEST), ["a4"]);
        assert!(unseen_of(&s, GUEST).is_empty());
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
        assert_eq!(unseen_of(&s, ME), ["a1", "a2", "a3", "a4", "b1"]);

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
        let owners_folder = View {
            folder: Some(1),
            ..ALL
        };
        assert!(s.unseen(GUEST, owners_folder, (0, 0)).unwrap().0.is_empty());
        assert_eq!(s.sources(GUEST).unwrap().len(), 1);
        assert_eq!(s.sources(ME).unwrap().len(), 2);
    }

    #[test]
    fn a_removed_reader_leaves_the_feeds_and_nothing_of_their_own() {
        let (mut s, later) = with_guest();
        s.mark_seen(GUEST, &[id(&s, "a4")]).unwrap();
        s.bookmark(GUEST, id(&s, "a4"), later).unwrap();
        s.mark_opened(GUEST, id(&s, "a4")).unwrap();
        s.sign_in(GUEST, &on("token"), later).unwrap();
        s.tag_source(GUEST, 2, "Video", true).unwrap();
        let rule = crate::words::hidden("a4").unwrap();
        s.add_hide_rule(GUEST, "a4", &rule).unwrap();

        assert!(matches!(s.remove_reader(ME), Err(Error::OwnerStays)));
        s.remove_reader(GUEST).unwrap();
        assert!(matches!(s.remove_reader(GUEST), Err(Error::NotFound)));
        for theirs in [
            "device",
            "invitation",
            "bookmark",
            "opened",
            "hide_rule",
            "timeline",
            "source",
            "folder",
        ] {
            let left: i64 = s
                .conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM {theirs} WHERE reader_id = ?1"),
                    [GUEST],
                    |row| row.get(0),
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
            .query_row("SELECT COUNT(*) FROM source_tag", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tagged, 0);
        assert_eq!(unseen_of(&s, ME), ["a1", "a2", "a3", "a4"]);
        assert_eq!(s.due(later).unwrap().len(), 1);
    }
}
