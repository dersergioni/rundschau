//! Finds the feeds of a site and describes each of them.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use serde::Serialize;
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::App;
use crate::feed::{self, Feed};
use crate::fetch::{self, BODY_LIMIT, Failure};
use crate::store::Validators;
use crate::text::declared_feeds;

/// Where the feed of a site often is. Asked when the page of the site
/// declares no feed.
const COMMON: [&str; 6] = [
    "/feed",
    "/rss",
    "/feed.xml",
    "/rss.xml",
    "/atom.xml",
    "/index.xml",
];
/// This many addresses of one site are asked for a feed at most.
const CANDIDATES: usize = 12;
/// An address that has not answered after this long gives nothing.
const ANSWER_WITHIN: Duration = Duration::from_secs(12);
/// A feed is described with this many of its latest headlines.
const HEADLINES: usize = 3;
/// Two feeds whose first entries are the same, this many of them, are one feed in two forms.
const COMPARED: usize = 5;
/// The entries of a feed are counted over this long at least, in seconds.
const HOUR: i64 = 60 * 60;
const WEEK: i64 = 7 * 24 * HOUR;

/// How the finder came to a feed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// The address that the reader gave is the feed.
    Given,
    /// The page at the address declares it.
    Declared,
    /// It is at one of the common addresses.
    Common,
}

/// What a feed holds, as far as its title and its address tell.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Articles,
    /// The articles of one section, tag or author.
    Section,
    Comments,
}

#[derive(Debug, Serialize)]
pub struct Found {
    pub feed_url: String,
    pub title: String,
    pub origin: Origin,
    pub kind: Kind,
    /// Entries a week, as the dates of the entries tell. Absent when no
    /// entry has a date.
    pub per_week: Option<f64>,
    pub last_entry_at: Option<i64>,
    pub headlines: Vec<String>,
}

/// The feeds at an address: the feed itself when the address gives one, and
/// else those of the page that it gives.
pub async fn find(app: &Arc<App>, address: &str, now: i64) -> Result<Vec<Found>, Failure> {
    let (body, from) = timeout(
        ANSWER_WITHIN,
        fetch::followed(&app.http, address, BODY_LIMIT),
    )
    .await
    .map_err(|_| Failure::new("timed out"))??;
    let base = from.to_string();
    let (given, body) = tokio::task::spawn_blocking(move || (feed::parse(&body, &base), body))
        .await
        .map_err(|_| Failure::new("the address broke the parser"))?;
    if let Ok(feed) = given {
        return Ok(vec![describe(from, Origin::Given, &feed, now)]);
    }

    let declared = unique(
        declared_feeds(&String::from_utf8_lossy(&body))
            .iter()
            .filter_map(|href| from.join(href).ok()),
    );
    let (origin, candidates) = if declared.is_empty() {
        let common = COMMON.iter().filter_map(|path| from.join(path).ok());
        (Origin::Common, common.collect())
    } else {
        (Origin::Declared, declared)
    };

    let mut asked = JoinSet::new();
    for (place, url) in candidates.into_iter().take(CANDIDATES).enumerate() {
        let app = app.clone();
        asked.spawn(async move {
            let unknown = Validators::default();
            let fetched = fetch::fetch(&app.http, url.as_str(), &unknown);
            match timeout(ANSWER_WITHIN, fetched).await {
                // A feed without entries is one in a form that the parser
                // does not read, or tells nothing to choose it by.
                Ok(Ok(Some((feed, _)))) if !feed.entries.is_empty() => Some((place, url, feed)),
                _ => None,
            }
        });
    }
    let mut feeds: Vec<(usize, Url, Feed)> = asked.join_all().await.into_iter().flatten().collect();
    feeds.sort_by_key(|(place, ..)| *place);

    // The RSS and the Atom form of one feed are shown as one, the first of them.
    let mut shown = HashSet::new();
    feeds.retain(|(_, _, feed)| {
        let entries: Vec<&str> = feed.entries.iter().take(COMPARED).map(first_of).collect();
        shown.insert(entries.join("\n"))
    });
    Ok(feeds
        .into_iter()
        .map(|(_, url, feed)| describe(url, origin, &feed, now))
        .collect())
}

/// What tells an entry from another in every form of its feed.
fn first_of(entry: &feed::Entry) -> &str {
    entry.link.as_deref().unwrap_or(&entry.headline)
}

/// The web addresses among `addresses`, each once, in their order.
fn unique(addresses: impl Iterator<Item = Url>) -> Vec<Url> {
    let mut seen = HashSet::new();
    addresses
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .filter(|url| seen.insert(url.clone()))
        .collect()
}

fn describe(url: Url, origin: Origin, feed: &Feed, now: i64) -> Found {
    let mut times: Vec<i64> = feed.entries.iter().filter_map(|e| e.published_at).collect();
    times.sort_unstable_by_key(|time| std::cmp::Reverse(*time));
    // A feed often keeps an old entry among the new ones, which says nothing
    // of its pace: the oldest fifth is not counted.
    let counted = (times.len() * 4).div_ceil(5);
    let per_week = counted.checked_sub(1).map(|last| {
        let weeks = (now - times[last]).max(HOUR) as f64 / WEEK as f64;
        counted as f64 / weeks
    });
    Found {
        kind: kind(&url, &feed.title),
        feed_url: url.into(),
        title: feed.title.clone(),
        origin,
        per_week,
        last_entry_at: times.first().copied(),
        headlines: feed
            .entries
            .iter()
            .take(HEADLINES)
            .map(|e| e.headline.clone())
            .collect(),
    }
}

fn kind(url: &Url, title: &str) -> Kind {
    const SECTIONS: [&str; 10] = [
        "category",
        "categories",
        "tag",
        "tags",
        "topic",
        "topics",
        "section",
        "sections",
        "author",
        "label",
    ];
    let title = title.to_lowercase();
    let address = url[url::Position::BeforePath..].to_lowercase();
    let comments = ["comment", "kommentar", "комментар"];
    if address.contains("comment") || comments.iter().any(|word| title.contains(word)) {
        Kind::Comments
    } else if address
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| SECTIONS.contains(&part))
    {
        Kind::Section
    } else {
        Kind::Articles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(title: &str, times: &[Option<i64>]) -> Feed {
        Feed {
            title: title.to_string(),
            site_url: None,
            entries: times
                .iter()
                .enumerate()
                .map(|(n, time)| feed::Entry {
                    id_in_feed: n.to_string(),
                    link: None,
                    discussion_link: None,
                    headline: format!("Entry {n}"),
                    description: String::new(),
                    picture: None,
                    published_at: *time,
                })
                .collect(),
        }
    }

    #[test]
    fn a_feed_is_described_by_its_dates_and_its_latest_headlines() {
        let (now, day) = (100 * WEEK, 24 * HOUR);
        let url = || Url::parse("https://example.org/feed").unwrap();
        // Four entries, of which three have a date, the oldest two weeks ago.
        let times = [
            Some(now - day),
            None,
            Some(now - 14 * day),
            Some(now - 7 * day),
        ];
        let found = describe(url(), Origin::Declared, &feed("Site", &times), now);
        assert_eq!(found.per_week, Some(1.5));
        assert_eq!(found.last_entry_at, Some(now - day));
        assert_eq!(found.headlines, ["Entry 0", "Entry 1", "Entry 2"]);
        assert_eq!(found.feed_url, "https://example.org/feed");

        // An entry an hour for nine hours, and one that is half a year old.
        let mut hourly: Vec<_> = (1..=9).map(|hours| Some(now - hours * HOUR)).collect();
        hourly.push(Some(now - 180 * day));
        let busy = describe(url(), Origin::Given, &feed("Site", &hourly), now);
        assert_eq!(busy.per_week.unwrap().round(), 168.0);
        // The entry of this minute is counted over an hour.
        let new = describe(url(), Origin::Given, &feed("Site", &[Some(now - 60)]), now);
        assert_eq!(new.per_week.unwrap().round(), 168.0);
        let undated = describe(url(), Origin::Given, &feed("Site", &[None, None]), now);
        assert_eq!((undated.per_week, undated.last_entry_at), (None, None));
    }

    #[test]
    fn the_kind_of_a_feed_comes_from_its_title_and_its_address() {
        let kind = |address: &str, title: &str| kind(&Url::parse(address).unwrap(), title);
        assert_eq!(kind("https://example.org/feed", "Site"), Kind::Articles);
        assert_eq!(
            kind("https://example.org/comments/feed", "Site"),
            Kind::Comments
        );
        assert_eq!(
            kind("https://example.org/feed?x=1", "Site » Kommentar-Feed"),
            Kind::Comments
        );
        assert_eq!(
            kind("https://example.org/category/rust/feed", "Rust"),
            Kind::Section
        );
        assert_eq!(
            kind("https://example.org/feed?tag=rust", "Rust"),
            Kind::Section
        );
        // The name of the site is no part of what the feed holds.
        assert_eq!(
            kind("https://tags.example.org/staging/feed", "Site"),
            Kind::Articles
        );
    }
}
