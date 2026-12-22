//! The words of a headline, as the search compares them.
//!
//! The index of the search keeps the words of each headline as these rules
//! gave them when it arrived. A change of the rules comes with a migration
//! that empties `headline_index`, which the store then fills anew.

use rust_stemmers::{Algorithm, Stemmer};

/// A search has this many words at most.
const SOUGHT: usize = 16;
/// A word of up to this many letters is its own stem: the stem of "ИИ"
/// would be the word "и".
const SHORT: usize = 3;

/// The words of a headline for the index of the search: each word as it
/// stands, which a search finds by its beginning, and its stems, which its
/// other forms share.
pub fn of_headline(headline: &str) -> String {
    let mut all = Vec::new();
    for word in words_of(headline) {
        let stems = stems_of(&word);
        let is_own_stem = stems.contains(&word);
        all.extend(stems);
        if !is_own_stem {
            all.push(word);
        }
    }
    all.join(" ")
}

/// The FTS5 query for the words that a reader has typed: the headlines that
/// have every one of them, in any of its forms. The last word may still be
/// under way, until something follows it, and is also asked as `"word" *`,
/// which finds every word that begins so. Nothing when no word was typed.
pub fn sought(typed: &str) -> Option<String> {
    query(typed, typed.ends_with(char::is_alphanumeric))
}

/// The FTS5 query of a hide rule: the headlines that have every word of the
/// rule, in any of its forms. Nothing when the rule has no word.
pub fn hidden(rule: &str) -> Option<String> {
    query(rule, false)
}

/// The FTS5 query for the headlines with every word of `typed`, the last one
/// also by its beginning when it is `under_way`.
fn query(typed: &str, under_way: bool) -> Option<String> {
    let words: Vec<String> = words_of(typed).take(SOUGHT).collect();
    if words.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for (n, word) in words.iter().enumerate() {
        let mut asked: Vec<String> = stems_of(word)
            .iter()
            .map(|stem| format!("\"{stem}\""))
            .collect();
        if under_way && n + 1 == words.len() {
            asked.push(format!("\"{word}\" *"));
        }
        parts.push(format!("({})", asked.join(" OR ")));
    }
    Some(parts.join(" AND "))
}

/// The words of a text in small letters, with "ё" written as "е". A word is
/// a run of letters and digits, and the unseen signs inside it are no part
/// of it.
fn words_of(text: &str) -> impl Iterator<Item = String> {
    text.split(|c: char| !c.is_alphanumeric() && !is_unseen(c))
        .map(|word| word.replace(is_unseen, "").to_lowercase().replace('ё', "е"))
        .filter(|word| !word.is_empty())
}

/// Whether `c` is the soft hyphen or a sign of zero width. Neither is seen,
/// and sites put them inside words.
fn is_unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200d}' | '\u{2060}')
}

/// The stems of a word, which its other forms share. A short word is its
/// own stem. A word with a Russian letter has its Russian stem, and a word
/// of other letters only is taken for German or English and has the stem of
/// each, one when they are the same. Any other word is its own stem.
fn stems_of(word: &str) -> Vec<String> {
    let stem = |language| Stemmer::create(language).stem(word).into_owned();
    if word.chars().count() <= SHORT {
        vec![word.to_string()]
    } else if word.chars().any(|c| ('а'..='я').contains(&c)) {
        vec![stem(Algorithm::Russian)]
    } else if word.chars().all(char::is_alphabetic) {
        let mut stems = vec![stem(Algorithm::German), stem(Algorithm::English)];
        stems.dedup();
        stems
    } else {
        vec![word.to_string()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_forms_of_a_word_have_one_stem() {
        // Each word is found by the first one.
        let same = |words: &[&str]| {
            let first = of_headline(words[0]);
            for word in words {
                let indexed = of_headline(word);
                let found = first
                    .split(' ')
                    .any(|term| indexed.split(' ').any(|other| other == term));
                assert!(found, "{first} in {indexed}");
            }
        };
        same(&["выборы", "Выборов", "выборах"]);
        same(&["ёлка", "елки"]);
        same(&["Wahl", "Wahlen"]);
        same(&["Häuser", "Häusern"]);
        same(&["release", "releases", "Released"]);
        // A place where a long word may be parted is no end of it.
        same(&["Bundestag", "Bundes\u{ad}tag", "Bundes\u{200b}tag"]);
        // A short word and a number stay as they are.
        assert_eq!(of_headline("ИИ и AI в C++ 26"), "ии и ai в c 26");
        // A longer one is there as it stands as well.
        assert_eq!(of_headline("Wahlen"), "wahl wahlen");
        assert_eq!(of_headline("Выборы"), "выбор выборы");
    }

    #[test]
    fn a_search_asks_for_every_word_in_any_of_its_forms() {
        assert_eq!(sought("выборы "), Some("(\"выбор\")".into()));
        assert_eq!(
            sought(" Wahlen, 2026! "),
            Some("(\"wahl\" OR \"wahlen\") AND (\"2026\")".into())
        );
        // The last word may be no more than begun.
        assert_eq!(
            sought("Wahlen Bund"),
            Some("(\"wahl\" OR \"wahlen\") AND (\"bund\" OR \"bund\" *)".into())
        );
        assert_eq!(sought(" «» "), None);
        assert_eq!(
            sought(&"a ".repeat(40)).unwrap().matches("AND").count(),
            SOUGHT - 1
        );
    }

    #[test]
    fn a_hide_rule_asks_for_whole_words() {
        assert_eq!(hidden("Wahlen Bund"), sought("Wahlen Bund "));
        assert_eq!(hidden(" «» "), None);
    }
}
