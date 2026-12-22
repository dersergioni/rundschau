//! The hide rules of a reader. A rule hides the unseen entries whose
//! headlines have its words, when it is made and when they arrive. Which
//! entries the settings hide is told by `hidden_by_settings` in `timeline.rs`.

use rusqlite::{Connection, OptionalExtension, named_params, params};
use serde::Serialize;

use super::timeline::hidden_by_settings;
use super::{Error, Result, Store, count_change};
use crate::words;

#[derive(Serialize)]
pub struct HideRule {
    pub id: i64,
    pub words: String,
}

/// The entries whose headlines the FTS5 query `:query` finds.
const FOUND: &str = "(SELECT rowid FROM headline_index WHERE headline_index MATCH :query)";

impl Store {
    /// The reader's hide rules, in the order in which they were made.
    pub fn hide_rules(&self, reader: i64) -> Result<Vec<HideRule>> {
        let mut query = self
            .conn
            .prepare_cached("SELECT id, words FROM hide_rule WHERE reader_id = ?1 ORDER BY id")?;
        let rows = query.query_map([reader], |row| {
            Ok(HideRule {
                id: row.get(0)?,
                words: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Makes a rule with the words and their FTS5 query, which `words::hidden`
    /// gives, and hides the unseen entries that it finds. A rule with the
    /// query of another one of the reader is that one.
    pub fn add_hide_rule(&mut self, reader: i64, words: &str, query: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let made = tx.execute(
            "INSERT OR IGNORE INTO hide_rule (reader_id, words, query) VALUES (?1, ?2, ?3)",
            params![reader, words, query],
        )?;
        if made > 0 {
            tx.execute(
                &format!(
                    "UPDATE timeline SET hidden = 1
                     WHERE reader_id = :reader AND seen IS NULL AND hidden = 0
                       AND entry_id IN {FOUND}"
                ),
                named_params! {":reader": reader, ":query": query},
            )?;
            count_change(&tx, reader)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes the rule. The entries that it hid come back unseen, unless
    /// another rule or a setting hides them.
    pub fn remove_hide_rule(&mut self, reader: i64, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let query: String = tx
            .query_row(
                "DELETE FROM hide_rule WHERE reader_id = ?1 AND id = ?2 RETURNING query",
                [reader, id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let hidden = hidden_by_settings();
        tx.execute(
            &format!(
                "UPDATE timeline SET hidden = wanted.hidden
                 FROM (SELECT t.entry_id, {hidden} AS hidden
                       FROM timeline t
                       JOIN entry e ON e.id = t.entry_id
                       JOIN reader r ON r.id = t.reader_id
                       WHERE t.reader_id = :reader AND t.seen IS NULL AND t.hidden = 1
                         AND t.entry_id IN {FOUND}) wanted
                 WHERE timeline.reader_id = :reader
                   AND timeline.entry_id = wanted.entry_id
                   AND timeline.hidden <> wanted.hidden"
            ),
            named_params! {":reader": reader, ":query": query},
        )?;
        count_change(&tx, reader)?;
        tx.commit()?;
        Ok(())
    }
}

/// Writes the query of every rule anew from its words, so that the rules
/// find the forms of words as the index of the search has them after a
/// change of `words`. Two rules of a reader that come to one query become
/// one.
pub(super) fn write_queries(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut rules = tx.prepare("SELECT id, words, query FROM hide_rule")?;
        let mut write = tx.prepare("UPDATE OR REPLACE hide_rule SET query = ?2 WHERE id = ?1")?;
        let rows = rules.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        for row in rows.collect::<rusqlite::Result<Vec<(i64, String, String)>>>()? {
            let (id, words, query) = row;
            if let Some(now) = words::hidden(&words).filter(|now| *now != query) {
                write.execute(params![id, now])?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::Entry;
    use crate::store::tests::{ALL, HOUR, ME, NOW, add, entry, feed, fetched, id, seen, unseen};

    fn titled(id: &str, headline: &str, hours_ago: i64) -> Entry {
        Entry {
            headline: headline.into(),
            ..entry(id, Some(NOW - hours_ago * HOUR))
        }
    }

    fn hide(s: &mut Store, words: &str) {
        s.add_hide_rule(ME, words, &words::hidden(words).unwrap())
            .unwrap();
    }

    fn found(s: &Store, words: &str, past: bool) -> usize {
        let sought = words::sought(words).unwrap();
        s.search(ME, ALL, &sought, past, None).unwrap().0.len()
    }

    #[test]
    fn a_rule_hides_the_unseen_headlines_with_its_words_in_any_form() {
        let mut s = Store::open(":memory:").unwrap();
        let f = feed(vec![
            titled("a1", "Итоги выборов", 3),
            titled("a2", "Выборы в Берлине", 2),
            titled("a3", "Wahlen in Berlin", 1),
        ]);
        add(&mut s, "https://example.org/a", None, &f, NOW).unwrap();
        s.mark_seen(ME, &[id(&s, "Итоги выборов")]).unwrap();

        hide(&mut s, "выборы");
        hide(&mut s, "Berlin wahl");
        // The seen entry stays where it was.
        assert_eq!(seen(&s, ALL), ["Итоги выборов"]);
        assert!(unseen(&s, ALL).is_empty());
        let later = feed(vec![
            titled("a4", "На выборах", 0),
            titled("a5", "Wahl in Hamburg", 0),
        ]);
        fetched(&mut s, &later, NOW);
        assert_eq!(unseen(&s, ALL), ["Wahl in Hamburg"]);
        // The search finds the hidden entries among the past ones.
        assert_eq!(found(&s, "выборы", false), 0);
        assert_eq!(found(&s, "выборы", true), 3);
        // A rule with the words of another one in other forms is that one.
        hide(&mut s, "Выборах");
        let rules = s.hide_rules(ME).unwrap();
        let words: Vec<&str> = rules.iter().map(|r| r.words.as_str()).collect();
        assert_eq!(words, ["выборы", "Berlin wahl"]);
        // The settings leave a hidden entry hidden.
        s.show_shorts(ME, true).unwrap();
        assert_eq!(unseen(&s, ALL), ["Wahl in Hamburg"]);

        // What a removed rule hid comes back unseen, unless another rule hides it.
        hide(&mut s, "Берлин");
        s.remove_hide_rule(ME, rules[0].id).unwrap();
        assert_eq!(unseen(&s, ALL), ["Wahl in Hamburg", "На выборах"]);
        assert_eq!(seen(&s, ALL), ["Итоги выборов"]);
        assert!(matches!(
            s.remove_hide_rule(ME, rules[0].id),
            Err(Error::NotFound)
        ));
    }

    #[test]
    fn the_rules_follow_a_change_of_the_forms_of_words() {
        let mut s = Store::open(":memory:").unwrap();
        hide(&mut s, "Выборы");
        // Two rules that older forms of words told apart.
        let older = "UPDATE hide_rule SET query = '\"выборы\"';
            INSERT INTO hide_rule (reader_id, words, query) VALUES (1, 'выборах', '\"выборах\"');";
        s.conn.execute_batch(older).unwrap();
        write_queries(&mut s.conn).unwrap();
        let queries: Vec<String> = s
            .conn
            .prepare("SELECT query FROM hide_rule")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(queries, [words::hidden("выборы").unwrap()]);
    }
}
