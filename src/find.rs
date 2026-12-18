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
use crate::fetch::{self, BODY_LIMIT, Fetched};
use crate::http::{self, Failure, Http, is_web_link};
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
const HOUR: i64 = 60 * 60;
const WEEK: i64 = 7 * 24 * HOUR;
/// The entries of a feed are counted over this long at least, in seconds.
const SHORTEST_SPAN: i64 = HOUR;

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
    let downloading = http::whole(&app.http, address, BODY_LIMIT);
    let Ok(downloaded) = timeout(ANSWER_WITHIN, downloading).await else {
        return Err(Failure::new("timed out"));
    };
    let (body, from) = downloaded?;

    // The thread gives the body back, for the feeds that a page declares.
    let base = from.to_string();
    let parsing = tokio::task::spawn_blocking(move || (feed::parse(&body, &base), body));
    let Ok((given, body)) = parsing.await else {
        return Err(Failure::new("the address broke the parser"));
    };
    if let Ok(feed) = given {
        // The feed is offered at its address after the redirects, which may
        // be too long to add.
        if !is_web_link(&from) {
            return Err(Failure::new("the address of the feed is too long"));
        }
        return Ok(vec![describe(from, Origin::Given, &feed, now)]);
    }

    let (origin, candidates) = candidates(&body, &from);
    let feeds = fetch_all(app, candidates).await;
    Ok(without_twins(feeds)
        .into_iter()
        .map(|(url, feed)| describe(url, origin, &feed, now))
        .collect())
}

/// The addresses at which to look for the feeds of a page: the web links
/// that the page declares, each once, else the common ones of its site.
fn candidates(page: &[u8], from: &Url) -> (Origin, Vec<Url>) {
    let mut seen = HashSet::new();
    let mut declared = Vec::new();
    for href in declared_feeds(&String::from_utf8_lossy(page)) {
        if let Ok(url) = from.join(&href)
            && is_web_link(&url)
            && seen.insert(url.clone())
        {
            declared.push(url);
        }
    }
    if !declared.is_empty() {
        return (Origin::Declared, declared);
    }
    let common = COMMON.iter().filter_map(|path| from.join(path).ok());
    (Origin::Common, common.collect())
}

/// The feeds at the first `CANDIDATES` of the addresses, all asked at once,
/// in the order of the addresses.
async fn fetch_all(app: &Arc<App>, candidates: Vec<Url>) -> Vec<(Url, Feed)> {
    let mut asked = JoinSet::new();
    for (place, url) in candidates.into_iter().take(CANDIDATES).enumerate() {
        let app = app.clone();
        asked.spawn(async move { (place, feed_at(&app.http, url).await) });
    }
    // The answers come in the order in which they arrive.
    let mut answers = asked.join_all().await;
    answers.sort_by_key(|(place, _)| *place);
    answers.into_iter().filter_map(|(_, found)| found).collect()
}

/// The feed at `url`, with its address, when it answers in time and has
/// entries.
async fn feed_at(http: &Http, url: Url) -> Option<(Url, Feed)> {
    let unknown = Validators::default();
    let fetching = fetch::fetch(http, url.as_str(), &unknown);
    let Ok(Ok(Fetched::New(feed, _))) = timeout(ANSWER_WITHIN, fetching).await else {
        return None;
    };
    // A feed without entries is one in a form that the parser does not
    // read, or tells nothing to choose it by.
    if feed.entries.is_empty() {
        return None;
    }
    Some((url, feed))
}

/// The feeds, each once. The RSS and the Atom form of one feed are shown as
/// one, the first of them.
fn without_twins(feeds: Vec<(Url, Feed)>) -> Vec<(Url, Feed)> {
    let mut shown = HashSet::new();
    let mut kept = Vec::new();
    for (url, feed) in feeds {
        let entries: Vec<&str> = feed
            .entries
            .iter()
            .take(COMPARED)
            .map(link_or_headline)
            .collect();
        if shown.insert(entries.join("\n")) {
            kept.push((url, feed));
        }
    }
    kept
}

/// What tells an entry from another in every form of its feed.
fn link_or_headline(entry: &feed::Entry) -> &str {
    entry.link.as_deref().unwrap_or(&entry.headline)
}

fn describe(url: Url, origin: Origin, feed: &Feed, now: i64) -> Found {
    let mut times: Vec<i64> = feed.entries.iter().filter_map(|e| e.published_at).collect();
    times.sort_unstable_by_key(|time| std::cmp::Reverse(*time));
    let kind = kind(&url, &feed.title);
    Found {
        feed_url: url.into(),
        title: feed.title.clone(),
        origin,
        kind,
        per_week: per_week(&times, now),
        last_entry_at: times.first().copied(),
        headlines: feed
            .entries
            .iter()
            .take(HEADLINES)
            .map(|e| e.headline.clone())
            .collect(),
    }
}

/// Entries a week, from `times`, the dates of the entries with the newest
/// first. Nothing when no entry has a date.
fn per_week(times: &[i64], now: i64) -> Option<f64> {
    // A feed often keeps an old entry among the new ones, which says nothing
    // of its pace: the oldest fifth is not counted.
    let counted = (times.len() * 4).div_ceil(5);
    if counted == 0 {
        return None;
    }
    let oldest = times[counted - 1];
    let weeks = (now - oldest).max(SHORTEST_SPAN) as f64 / WEEK as f64;
    Some(counted as f64 / weeks)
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
    // The address from its path on. The name of the site is no part of what
    // the feed holds.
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
    use axum::Router;
    use axum::response::Redirect;
    use axum::routing::get;

    use super::*;
    use crate::store::{Handle, Store};
    use crate::testing::{self, FEED, no_pictures, serve};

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
    fn a_declared_feed_is_asked_only_when_it_can_be_added() {
        let from = Url::parse("https://example.org/blog/").unwrap();
        let declares = |href: &str| {
            format!(r#"<link rel="alternate" type="application/rss+xml" href="{href}">"#)
        };
        let too_long = format!("/{}", "a".repeat(http::ADDRESS_BYTES));
        let page = [&too_long, "ftp://example.org/feed", "feed", "/blog/feed"].map(declares);
        let (origin, asked) = candidates(page.concat().as_bytes(), &from);
        assert_eq!(origin, Origin::Declared);
        assert_eq!(asked, [from.join("feed").unwrap()]);

        // A page that declares no such feed leads to the common addresses.
        let (origin, _) = candidates(declares(&too_long).as_bytes(), &from);
        assert_eq!(origin, Origin::Common);
    }

    #[tokio::test]
    async fn a_given_feed_at_an_address_too_long_to_add_is_refused() {
        let too_long = format!("/{}", "a".repeat(http::ADDRESS_BYTES));
        let site = serve(
            Router::new()
                .route(
                    "/feed",
                    get(move || async move { Redirect::temporary(&too_long) }),
                )
                .fallback(|| async { FEED }),
        )
        .await;
        let store = Handle::start(Store::open(":memory:").unwrap());
        let app = testing::app(store, Http::local(), no_pictures(), None);
        let found = find(&app, &format!("{site}/feed"), 0).await;
        assert_eq!(
            found.unwrap_err().message,
            "the address of the feed is too long"
        );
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
