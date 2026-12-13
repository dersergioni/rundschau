//! The words of a headline, as the search compares them.
//!
//! The index of the search keeps the words of each headline as these rules
//! gave them when it arrived. A change of the rules comes with a migration
//! that empties `headline_index`, which the store then fills anew.

use rust_stemmers::{Algorithm, Stemmer};

/// A search has this many words at most.
const SOUGHT: usize = 16;
/// A word of up to this many letters has no other forms: the stem of "ИИ"
/// would be the word "и".
const SHORT: usize = 3;

/// The words of a headline for the index of the search: each as it stands,
/// which is found by its beginning, and in the forms that it shares with
/// its other forms.
pub fn of_headline(headline: &str) -> String {
    let mut all = Vec::new();
    for word in words(headline) {
        let mut forms = forms(&word);
        if !forms.contains(&word) {
            forms.push(word);
        }
        all.append(&mut forms);
    }
    all.join(" ")
}

/// What the index is asked for the words that a reader has typed: the
/// headlines that have every one of them, in any of its forms. The last
/// word may still be under way, until something follows it, and finds every
/// word that begins so. Nothing when no word was typed.
pub fn sought(typed: &str) -> Option<String> {
    let words: Vec<String> = words(typed).take(SOUGHT).collect();
    let under_way = typed.ends_with(char::is_alphanumeric);
    let each: Vec<String> = words
        .iter()
        .enumerate()
        .map(|(n, word)| {
            let mut asked: Vec<String> = forms(word)
                .iter()
                .map(|form| format!("\"{form}\""))
                .collect();
            if under_way && n + 1 == words.len() {
                asked.push(format!("\"{word}\" *"));
            }
            format!("({})", asked.join(" OR "))
        })
        .collect();
    (!each.is_empty()).then(|| each.join(" AND "))
}

/// The words of a text in small letters. A word is a run of letters and
/// digits, and the unseen signs that let a line break inside it are no part
/// of it.
fn words(text: &str) -> impl Iterator<Item = String> {
    let unseen = |c: char| matches!(c, '\u{ad}' | '\u{200b}'..='\u{200d}' | '\u{2060}');
    text.split(move |c: char| !c.is_alphanumeric() && !unseen(c))
        .map(move |word| word.replace(unseen, "").to_lowercase().replace('ё', "е"))
        .filter(|word| !word.is_empty())
}

/// The stem of a word, by which its other forms are found as well. A word
/// in Latin letters is German or English, and has the stem of each.
fn forms(word: &str) -> Vec<String> {
    let stem = |language| Stemmer::create(language).stem(word).into_owned();
    if word.chars().count() <= SHORT {
        vec![word.to_string()]
    } else if word.chars().any(|c| ('а'..='я').contains(&c)) {
        vec![stem(Algorithm::Russian)]
    } else if word.chars().all(char::is_alphabetic) {
        let mut forms = vec![stem(Algorithm::German), stem(Algorithm::English)];
        forms.dedup();
        forms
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
                    .any(|form| indexed.split(' ').any(|i| i == form));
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
}
