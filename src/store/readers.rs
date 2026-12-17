//! The readers, the devices they are signed in on, and the invitations.
//!
//! A device keeps a token and shows it with every request. The file holds
//! the hash of the token, from which the token cannot be made.

use rusqlite::{Connection, ErrorCode, OptionalExtension, params};
use serde::Serialize;

use super::{DEFAULT_FOLDER, Error, Result, Store, found};

/// A session ends after this many seconds without use.
pub const SESSION_LASTS: i64 = 90 * 24 * 60 * 60;
/// The use of a session is noted once in this many seconds.
const NOTED_EVERY: i64 = 24 * 60 * 60;

/// What tells a name from another: names that differ only in the case of
/// their letters are one name.
pub fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The reader of a request, and the session that it came with.
#[derive(Clone, Copy)]
pub struct Session {
    pub id: i64,
    pub reader: i64,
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

#[derive(Serialize)]
pub struct Device {
    pub id: i64,
    pub device: String,
    pub created_at: i64,
    pub used_at: i64,
    /// The device that asks.
    pub current: bool,
}

#[derive(Serialize)]
pub struct Person {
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
    pub readers: Vec<Person>,
}

impl Store {
    /// The id and the password hash of the reader with the name.
    pub fn password_of(&self, name: &str) -> Result<Option<(i64, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, password FROM reader WHERE name_key = ?1 AND password IS NOT NULL",
                [name_key(name)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// The password hash of a reader who has come.
    pub fn password(&self, reader: i64) -> Result<String> {
        Ok(self
            .conn
            .query_row("SELECT password FROM reader WHERE id = ?1", [reader], |r| {
                r.get(0)
            })?)
    }

    /// Signs a device in.
    pub fn sign_in(&mut self, reader: i64, token_hash: &str, device: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM session WHERE used_at <= ?1",
            [now - SESSION_LASTS],
        )?;
        add_session(&self.conn, reader, token_hash, device, now)?;
        Ok(())
    }

    /// The session of a token, while it lasts.
    pub fn session(&mut self, token_hash: &str, now: i64) -> Result<Option<Session>> {
        let found = self
            .conn
            .prepare_cached(
                "SELECT s.id, s.reader_id, r.is_owner, s.used_at
                 FROM session s JOIN reader r ON r.id = s.reader_id
                 WHERE s.token_hash = ?1 AND s.used_at > ?2",
            )?
            .query_row(params![token_hash, now - SESSION_LASTS], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?))
            })
            .optional()?;
        let Some((id, reader, is_owner, used_at)) = found else {
            return Ok(None);
        };
        let renewed = now - used_at >= NOTED_EVERY;
        if renewed {
            self.conn
                .execute("UPDATE session SET used_at = ?2 WHERE id = ?1", [id, now])?;
        }
        Ok(Some(Session {
            id,
            reader,
            is_owner,
            renewed,
        }))
    }

    /// Signs one device of the reader out.
    pub fn sign_out(&mut self, reader: i64, session: i64) -> Result<()> {
        found(self.conn.execute(
            "DELETE FROM session WHERE reader_id = ?1 AND id = ?2",
            [reader, session],
        )?)
    }

    pub fn sign_out_everywhere(&mut self, reader: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM session WHERE reader_id = ?1", [reader])?;
        Ok(())
    }

    pub fn account(&self, session: Session, now: i64) -> Result<Account> {
        let name = self.conn.query_row(
            "SELECT name FROM reader WHERE id = ?1",
            [session.reader],
            |r| r.get(0),
        )?;
        let devices = self
            .conn
            .prepare_cached(
                "SELECT id, device, created_at, used_at FROM session
                 WHERE reader_id = ?1 AND used_at > ?2 ORDER BY used_at DESC, id DESC",
            )?
            .query_map([session.reader, now - SESSION_LASTS], |r| {
                let id = r.get(0)?;
                Ok(Device {
                    id,
                    device: r.get(1)?,
                    created_at: r.get(2)?,
                    used_at: r.get(3)?,
                    current: id == session.id,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let readers = if session.is_owner {
            self.conn
                .prepare_cached("SELECT id, name, is_owner FROM reader ORDER BY id")?
                .query_map([], |r| {
                    Ok(Person {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        is_owner: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?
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

    /// Gives the reader a new password. The other devices are signed out,
    /// and an invitation that waits is void.
    pub fn set_password(&mut self, session: Session, password: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE reader SET password = ?2 WHERE id = ?1",
            params![session.reader, password],
        )?;
        tx.execute(
            "DELETE FROM session WHERE reader_id = ?1 AND id <> ?2",
            [session.reader, session.id],
        )?;
        tx.execute(
            "DELETE FROM invitation WHERE reader_id = ?1",
            [session.reader],
        )?;
        Ok(tx.commit()?)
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
        found(self.conn.execute(
            "INSERT OR REPLACE INTO invitation (reader_id, token_hash, expires_at)
             SELECT id, ?2, ?3 FROM reader WHERE id = ?1",
            params![reader, token_hash, expires_at],
        )?)
    }

    /// Whom the invitation is for, while it holds.
    pub fn invited(&self, token_hash: &str, now: i64) -> Result<Invited> {
        let (_, name) = invited(&self.conn, token_hash, now)?;
        Ok(Invited { name })
    }

    /// Takes up an invitation, which then is void: the reader gets the
    /// password, and the name when they have none. The device is signed in,
    /// and every other device of the reader is signed out.
    pub fn accept(
        &mut self,
        token_hash: &str,
        name: Option<&str>,
        password: &str,
        session_hash: &str,
        device: &str,
        now: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let (reader, known) = invited(&tx, token_hash, now)?;
        if known.is_none() {
            let name = name.ok_or(Error::NameNeeded)?;
            tx.execute(
                "UPDATE reader SET name = ?2, name_key = ?3 WHERE id = ?1",
                params![reader, name, name_key(name)],
            )
            .map_err(|e| match e.sqlite_error_code() {
                Some(ErrorCode::ConstraintViolation) => Error::ReaderNameTaken,
                _ => Error::Db(e),
            })?;
        }
        tx.execute(
            "UPDATE reader SET password = ?2 WHERE id = ?1",
            params![reader, password],
        )?;
        tx.execute("DELETE FROM invitation WHERE reader_id = ?1", [reader])?;
        tx.execute("DELETE FROM session WHERE reader_id = ?1", [reader])?;
        add_session(&tx, reader, session_hash, device, now)?;
        Ok(tx.commit()?)
    }

    /// Removes a reader with all that is theirs. The feeds and their entries
    /// are common and stay.
    pub fn remove_reader(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let is_owner: Option<bool> = tx
            .query_row("SELECT is_owner FROM reader WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        match is_owner {
            None => return Err(Error::NotFound),
            Some(true) => return Err(Error::Owner),
            Some(false) => {}
        }
        tx.execute(
            "DELETE FROM source_tag WHERE source_id IN (SELECT id FROM source WHERE reader_id = ?1)",
            [id],
        )?;
        for theirs in [
            "session",
            "invitation",
            "bookmark",
            "opened",
            "timeline",
            "source",
            "folder",
        ] {
            tx.execute(&format!("DELETE FROM {theirs} WHERE reader_id = ?1"), [id])?;
        }
        tx.execute("DELETE FROM reader WHERE id = ?1", [id])?;
        Ok(tx.commit()?)
    }

    /// The reader with the name.
    pub fn reader_named(&self, name: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM reader WHERE name_key = ?1",
                [name_key(name)],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The owner, while they have no password.
    pub fn owner_to_come(&self) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM reader WHERE is_owner = 1 AND password IS NULL",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }
}

fn add_session(
    conn: &Connection,
    reader: i64,
    token_hash: &str,
    device: &str,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO session (reader_id, token_hash, device, created_at, used_at)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![reader, token_hash, device, now],
    )
    .map(drop)
}

/// The reader of an invitation that holds, and their name.
fn invited(conn: &Connection, token_hash: &str, now: i64) -> Result<(i64, Option<String>)> {
    conn.query_row(
        "SELECT r.id, r.name FROM invitation i JOIN reader r ON r.id = i.reader_id
         WHERE i.token_hash = ?1 AND i.expires_at > ?2",
        params![token_hash, now],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or(Error::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const SAFARI: &str = "Safari on Mac";

    /// A store whose owner has come as Ben, signed in with the token "mac".
    fn store() -> (Store, i64) {
        let mut s = Store::open(":memory:").unwrap();
        let owner = s.owner_to_come().unwrap().unwrap();
        s.invite_again(owner, "first", NOW + 10).unwrap();
        s.accept("first", Some("Ben"), "hash", "mac", SAFARI, NOW)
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

        let nameless = s.accept("second", None, "hash", "mac", SAFARI, NOW);
        assert!(matches!(nameless, Err(Error::NameNeeded)));
        s.accept("second", Some("Ben"), "hash", "mac", SAFARI, NOW)
            .unwrap();
        assert!(matches!(s.invited("second", NOW), Err(Error::NotFound)));
        assert_eq!(s.owner_to_come().unwrap(), None);
        assert_eq!(s.password_of("ben").unwrap(), Some((owner, "hash".into())));
        assert_eq!(s.reader_named("BEN").unwrap(), Some(owner));
        let session = s.session("mac", NOW).unwrap().unwrap();
        assert!(session.is_owner && session.reader == owner && !session.renewed);
    }

    #[test]
    fn an_invited_reader_has_a_folder_and_a_name_of_their_own() {
        let (mut s, owner) = store();
        let guest = s.invite("guest", NOW + 10).unwrap();
        assert_eq!(s.password_of("Ада").unwrap(), None);
        let taken = s.accept("guest", Some("BEN"), "hash", "phone", SAFARI, NOW);
        assert!(matches!(taken, Err(Error::ReaderNameTaken)));
        s.accept("guest", Some("Ада"), "hers", "phone", SAFARI, NOW)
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
        s.accept("again", Some("Another"), "new", "tablet", SAFARI, NOW)
            .unwrap();
        assert!(s.session("phone", NOW).unwrap().is_none());
        assert_eq!(s.password_of("ада").unwrap(), Some((guest, "new".into())));
        let third = s.invite("third", NOW + 10).unwrap();
        let taken = s.accept("third", Some("АДА"), "hash", "phone", SAFARI, NOW);
        assert!(matches!(taken, Err(Error::ReaderNameTaken)));
        s.remove_reader(third).unwrap();

        let mine = s.session("mac", NOW).unwrap().unwrap();
        let names = |s: &Store, session| -> Vec<Option<String>> {
            let account = s.account(session, NOW).unwrap();
            account.readers.into_iter().map(|r| r.name).collect()
        };
        assert_eq!(names(&s, mine), [Some("Ben".into()), Some("Ада".into())]);
        let hers = s.session("tablet", NOW).unwrap().unwrap();
        assert!(names(&s, hers).is_empty());
        assert_eq!(s.account(hers, NOW).unwrap().name, "Ада");
        assert_eq!(owner, mine.reader);
    }

    #[test]
    fn a_session_lasts_while_it_is_used() {
        let (mut s, _) = store();
        let at = |s: &mut Store, now| s.session("mac", now).unwrap();
        assert!(!at(&mut s, NOW + NOTED_EVERY - 1).unwrap().renewed);
        assert!(at(&mut s, NOW + NOTED_EVERY).unwrap().renewed);
        assert!(!at(&mut s, NOW + NOTED_EVERY + 1).unwrap().renewed);
        let end = NOW + NOTED_EVERY + SESSION_LASTS;
        assert!(at(&mut s, end - 1).is_some());
        assert!(s.session("another", NOW).unwrap().is_none());

        let mut s = store().0;
        assert!(at(&mut s, NOW + SESSION_LASTS).is_none());
    }

    #[test]
    fn devices_are_signed_out_one_by_one_and_by_a_new_password() {
        let (mut s, owner) = store();
        s.sign_in(owner, "phone", "Safari on iPhone", NOW + 1)
            .unwrap();
        s.sign_in(owner, "tablet", "Safari on iPad", NOW + 2)
            .unwrap();
        let mine = s.session("mac", NOW + 3).unwrap().unwrap();
        let devices = |s: &Store| -> Vec<(String, bool)> {
            let account = s.account(mine, NOW + 3).unwrap();
            let devices = account.devices.into_iter();
            devices.map(|d| (d.device, d.current)).collect()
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
            s.sign_out(owner + 1, phone.id),
            Err(Error::NotFound)
        ));
        s.sign_out(owner, phone.id).unwrap();
        assert!(s.session("phone", NOW + 3).unwrap().is_none());

        s.invite_again(owner, "forgotten", NOW + 10).unwrap();
        s.set_password(mine, "new").unwrap();
        assert_eq!(s.password(owner).unwrap(), "new");
        assert_eq!(devices(&s), [(SAFARI.to_string(), true)]);
        assert!(matches!(s.invited("forgotten", NOW), Err(Error::NotFound)));

        s.sign_out_everywhere(owner).unwrap();
        assert!(s.session("mac", NOW + 3).unwrap().is_none());
    }
}
