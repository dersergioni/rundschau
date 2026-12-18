//! Fetches the feeds that the readers have as sources.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::feed::{self, Feed};
use crate::http::{Answer, Failure, Http, TooLong, ask};
use crate::store::{self, DueFeed, Store, Validators};
use crate::{App, now};

/// Seconds between two fetches of a healthy feed.
pub const INTERVAL: i64 = 20 * 60;
/// A failing feed is asked less and less often, up to this many seconds apart.
const LONGEST_PAUSE: i64 = 12 * 60 * 60;
/// The most bytes that a feed, or a page searched for its feeds, may have.
pub const BODY_LIMIT: usize = 10 * 1024 * 1024;
const FEEDS_AT_ONCE: usize = 6;
/// A round fetches the feeds that are due, and the next round begins this
/// long after it ends.
const BETWEEN_ROUNDS: Duration = Duration::from_secs(30);

/// What a fetch of a feed gives.
pub enum Fetched {
    /// The feed, with the validators of the answer that gave it.
    New(Feed, Validators),
    /// The site answered that the feed has not changed.
    Unchanged,
}

/// Downloads and parses a feed, unless it has not changed since the answer
/// that gave `known`.
pub async fn fetch(http: &Http, url: &str, known: &Validators) -> Result<Fetched, Failure> {
    let Some(answer) = ask(http, url, known, BODY_LIMIT, TooLong::Refuse).await? else {
        return Ok(Fetched::Unchanged);
    };
    let Answer {
        body,
        validators,
        from,
    } = answer;
    // Parsing takes its time on a large feed and has its own thread for it.
    let parsing = tokio::task::spawn_blocking(move || feed::parse(&body, from.as_str()));
    let Ok(parsed) = parsing.await else {
        return Err(Failure::new("the feed broke the parser"));
    };
    let feed = parsed.map_err(Failure::new)?;
    Ok(Fetched::New(feed, validators))
}

/// Runs until the store stops: fetches every feed that is due.
pub async fn run(app: Arc<App>) {
    let turns = Arc::new(Semaphore::new(FEEDS_AT_ONCE));
    loop {
        let now = now();
        let all_due = match app.store.run(move |store| store.due(now)).await {
            Ok(all_due) => all_due,
            Err(store::Error::Stopped) => return,
            Err(e) => {
                eprintln!("fetcher: {e}");
                Vec::new()
            }
        };
        let mut round = JoinSet::new();
        for due in all_due {
            let (app, turns) = (app.clone(), turns.clone());
            round.spawn(async move {
                let _turn = turns.acquire().await;
                refresh(&app, due).await;
            });
        }
        // A task that panics is passed over. `join_all` would pass its panic
        // on, and that would stop the fetching for good.
        while round.join_next().await.is_some() {}
        tokio::time::sleep(BETWEEN_ROUNDS).await;
    }
}

/// Fetches a feed that is due and records what the fetch gave.
async fn refresh(app: &App, due: DueFeed) {
    let result = fetch(&app.http, &due.feed_url, &due.validators).await;
    let (id, now) = (due.id, now());
    let recorded = app.store.run(move |store| record(store, id, result, now));
    if let Err(e) = recorded.await {
        eprintln!("fetcher: {}: {e}", due.feed_url);
    }
}

/// Saves what a fetch of the feed `id` gave.
fn record(
    store: &mut Store,
    id: i64,
    result: Result<Fetched, Failure>,
    now: i64,
) -> store::Result<()> {
    let news = match &result {
        Ok(Fetched::New(feed, validators)) => Some((feed, validators)),
        Ok(Fetched::Unchanged) => None,
        Err(failure) => return record_failure(store, id, failure, now),
    };
    if let Err(e) = store.fetched(id, news, now + INTERVAL, now) {
        // Recorded as a failed fetch: the feed then waits its pause and is
        // not asked again in the next round.
        let failure = Failure::new(format!("the feed could not be saved: {e}"));
        return record_failure(store, id, &failure, now);
    }
    Ok(())
}

/// Notes that a fetch of the feed `id` failed, and puts its next fetch off
/// by a pause.
fn record_failure(store: &mut Store, id: i64, failure: &Failure, now: i64) -> store::Result<()> {
    let pause = pause_after(store.failures(id)? + 1, failure.retry_after);
    store.fetch_failed(id, &failure.message, now + pause, now)
}

/// The pause doubles with every failed fetch. A longer pause that the site
/// asked for is respected, and neither goes past `LONGEST_PAUSE`.
fn pause_after(failures: i64, retry_after: Option<i64>) -> i64 {
    // Ten doublings already go far past the longest pause. Stopping there
    // keeps the shift within the 64 bits of the number.
    let doubled = INTERVAL << failures.clamp(1, 10);
    doubled.max(retry_after.unwrap_or(0)).min(LONGEST_PAUSE)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use axum::Router;
    use axum::response::{IntoResponse, Redirect};
    use axum::routing::get;
    use reqwest::StatusCode;
    use reqwest::header::RETRY_AFTER;

    use super::*;
    use crate::testing::{self, FEED, no_pictures, serve};
    use crate::{opml, words};

    #[test]
    fn pause_grows_and_stops_growing() {
        assert_eq!(pause_after(1, None), 2 * INTERVAL);
        assert_eq!(pause_after(3, None), 8 * INTERVAL);
        assert_eq!(pause_after(40, None), LONGEST_PAUSE);
        assert_eq!(pause_after(1, Some(3 * 60 * 60)), 3 * 60 * 60);
        assert_eq!(pause_after(1, Some(10)), 2 * INTERVAL);
    }

    #[tokio::test]
    async fn a_feed_writes_its_links_from_the_address_that_gives_it() {
        let feed = r#"<rss version="2.0"><channel><title>Blog</title>
            <item><guid>1</guid><title>One</title><link>post.html</link></item></channel></rss>"#;
        let site = serve(
            Router::new()
                .route("/feed", get(|| async { Redirect::temporary("/blog/feed") }))
                .route("/blog/feed", get(move || async move { feed })),
        )
        .await;
        let url = format!("{site}/feed");
        let fetched = fetch(&Http::local(), &url, &Validators::default()).await;
        let Ok(Fetched::New(feed, _)) = fetched else {
            panic!("the feed should come");
        };
        assert_eq!(feed.entries[0].link, Some(format!("{site}/blog/post.html")));
    }

    #[tokio::test]
    async fn a_fetch_brings_the_news_of_a_feed_and_a_failed_one_is_put_off() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let answer = || async {
            if BUSY.load(Ordering::Relaxed) {
                (StatusCode::SERVICE_UNAVAILABLE, [(RETRY_AFTER, "7200")]).into_response()
            } else {
                FEED.into_response()
            }
        };
        let site = serve(Router::new().route("/feed", get(answer))).await;
        let mut store = store::Store::open(":memory:").unwrap();
        let listed = opml::Folder {
            name: None,
            sources: vec![opml::Source {
                title: "Site".into(),
                feed_url: format!("{site}/feed"),
                site_url: None,
                tags: Vec::new(),
            }],
        };
        store.import(1, &[listed], now()).unwrap();
        let store = store::Handle::start(store);
        let app = testing::app(store, Http::local(), no_pictures(), None);
        let due = |after: i64| app.store.run(move |store| store.due(now() + after));

        refresh(&app, due(0).await.unwrap().pop().unwrap()).await;
        let one = words::sought("One").unwrap();
        let all = store::View::default();
        let found = app
            .store
            .run(move |store| store.search(1, all, &one, true, None));
        assert_eq!(found.await.unwrap().0[0].headline, "One");
        assert!(due(INTERVAL - 60).await.unwrap().is_empty());

        BUSY.store(true, Ordering::Relaxed);
        refresh(&app, due(INTERVAL).await.unwrap().pop().unwrap()).await;
        let sources = app.store.run(|store| store.sources(1)).await.unwrap();
        assert_eq!(sources[0].error.as_deref(), Some("HTTP 503"));
        assert!(due(7200 - 60).await.unwrap().is_empty());
        assert_eq!(due(7200).await.unwrap().len(), 1);
    }
}
