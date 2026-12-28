//! The timelines, with the pictures of their entries, the search and the
//! bookmarks.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use super::{Done, Error, Reply, Shared, bad};
use crate::picture::Missing;
use crate::store::{Bookmark, Card, Picture, Session, UnseenCounts, View};
use crate::{now, words};

/// The view that a page shows. A GET names it in its query string beside
/// other values, and the handler takes it in a `Query` of its own: a field
/// with `#[serde(flatten)]` gets the values of a query string as text and
/// refuses a number. A JSON body keeps its numbers, so `SkipToNewest` and
/// `Top` flatten it.
#[derive(Deserialize)]
pub struct ShownView {
    folder: Option<i64>,
    tag: Option<String>,
    source: Option<i64>,
}

impl ShownView {
    fn view(&self) -> View<'_> {
        View {
            folder: self.folder,
            tag: self.tag.as_deref(),
            source: self.source,
        }
    }
}

/// What a page needs to open a view at the reading position.
#[derive(Serialize)]
pub struct Opened {
    /// The count of changes of what the reader's views hold, `Store::rev`.
    /// The page sends it back with its reports.
    rev: i64,
    /// The id of the last entry that has arrived.
    head: i64,
    /// Whether the last skip to newest can be undone.
    undo: bool,
    seen: Vec<Card>,
    /// Whether seen entries older than these exist.
    older: bool,
    unseen: Vec<Card>,
    /// Whether unseen entries after these exist.
    more: bool,
}

pub async fn timeline(
    State(app): Shared,
    me: Session,
    Query(shown): Query<ShownView>,
) -> Reply<Opened> {
    let opened = app
        .store
        .run(move |store| {
            let view = shown.view();
            let (seen, older) = store.seen(me.reader, view, None)?;
            // (0, 0) comes before every entry: the page starts at the first unseen one.
            let (unseen, more) = store.unseen(me.reader, view, (0, 0))?;
            Ok(Opened {
                rev: store.rev(me.reader)?,
                head: store.head()?,
                undo: store.can_undo(me.reader)?,
                seen,
                older,
                unseen,
                more,
            })
        })
        .await?;
    Ok(Json(opened))
}

#[derive(Deserialize)]
pub struct Before {
    before: i64,
}

#[derive(Serialize)]
pub struct Older {
    cards: Vec<Card>,
    older: bool,
}

pub async fn older(
    State(app): Shared,
    me: Session,
    Query(shown): Query<ShownView>,
    Query(asked): Query<Before>,
) -> Reply<Older> {
    let (cards, older) = app
        .store
        .run(move |store| store.seen(me.reader, shown.view(), Some(asked.before)))
        .await?;
    Ok(Json(Older { cards, older }))
}

/// The page shows the unseen entries up to `(time, id)` and knew `head` as
/// the last arrival.
#[derive(Deserialize)]
pub struct After {
    time: i64,
    id: i64,
    head: i64,
}

#[derive(Serialize)]
pub struct More {
    rev: i64,
    head: i64,
    cards: Vec<Card>,
    more: bool,
}

pub async fn more(
    State(app): Shared,
    me: Session,
    Query(shown): Query<ShownView>,
    Query(asked): Query<After>,
) -> Reply<More> {
    let answer = app
        .store
        .run(move |store| {
            let view = shown.view();
            let shown_up_to = (asked.time, asked.id);
            let mut cards = store.late(me.reader, view, shown_up_to, asked.head)?;
            let (next, more) = store.unseen(me.reader, view, shown_up_to)?;
            cards.extend(next);
            Ok(More {
                rev: store.rev(me.reader)?,
                head: store.head()?,
                cards,
                more,
            })
        })
        .await?;
    Ok(Json(answer))
}

/// How many unseen entries wait behind the links of the side panel of a page
/// that shows this view.
pub async fn unseen(
    State(app): Shared,
    me: Session,
    Query(shown): Query<ShownView>,
) -> Reply<UnseenCounts> {
    let counted = app
        .store
        .run(move |store| store.count_unseen(me.reader, shown.view()))
        .await?;
    Ok(Json(counted))
}

#[derive(Deserialize)]
pub struct Report {
    ids: Vec<i64>,
    /// The rev that the page knew before this report.
    rev: i64,
}

#[derive(Serialize)]
pub struct Marked {
    rev: i64,
    head: i64,
    /// The views have changed since the page last asked: another device
    /// has moved the reading position or changed what they hold.
    stale: bool,
}

pub async fn mark_seen(
    State(app): Shared,
    me: Session,
    Json(report): Json<Report>,
) -> Reply<Marked> {
    let marked = app
        .store
        .run(move |store| {
            let stale = store.rev(me.reader)? != report.rev;
            store.mark_seen(me.reader, &report.ids)?;
            Ok(Marked {
                rev: store.rev(me.reader)?,
                head: store.head()?,
                stale,
            })
        })
        .await?;
    Ok(Json(marked))
}

#[derive(Deserialize)]
pub struct SkipToNewest {
    #[serde(flatten)]
    shown: ShownView,
    head: i64,
    rev: i64,
}

/// Marks what the view holds as seen. A page that has missed a change may
/// not have shown all of it, and is refused.
pub async fn skip_to_newest(
    State(app): Shared,
    me: Session,
    Json(asked): Json<SkipToNewest>,
) -> Done {
    let skipped = app
        .store
        .run(move |store| {
            if store.rev(me.reader)? != asked.rev {
                return Ok(false);
            }
            store.skip_to_newest(me.reader, asked.shown.view(), asked.head)?;
            Ok(true)
        })
        .await?;
    if skipped {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error(StatusCode::CONFLICT, "the view has changed".into()))
    }
}

pub async fn undo(State(app): Shared, me: Session) -> Done {
    let undone = app.store.run(move |store| store.undo(me.reader)).await?;
    if undone {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error(StatusCode::CONFLICT, "nothing to undo".into()))
    }
}

/// The entry at the top edge of the page.
#[derive(Deserialize)]
pub struct Top {
    #[serde(flatten)]
    shown: ShownView,
    id: i64,
}

pub async fn read_from(State(app): Shared, me: Session, Json(asked): Json<Top>) -> Done {
    app.store
        .run(move |store| store.read_from(me.reader, asked.shown.view(), asked.id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn mark_opened(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    app.store
        .run(move |store| store.mark_opened(me.reader, id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// Pictures

/// The picture of an entry, small. A browser keeps it for a week.
pub async fn picture(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
) -> Result<Response, Error> {
    let later = || {
        Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "the picture did not come".into(),
        )
    };
    // An address that gives no picture is noted, and the store names the
    // next place to look at, until it has none.
    let jpeg = loop {
        let place = app
            .store
            .run(move |store| store.picture(me.reader, id))
            .await?;
        match place {
            Picture::OnPage(link) => {
                let named = app
                    .pictures
                    .on_page(&app.http, &link)
                    .await
                    .map_err(|_| later())?;
                app.store
                    .run(move |store| store.page_asked(id, named.as_deref()))
                    .await?;
            }
            Picture::At(address) => match app.pictures.get(&app.http, &address).await {
                Ok(jpeg) => break jpeg,
                Err(Missing::Gone) => {
                    app.store
                        .run(move |store| store.picture_failed(id, &address))
                        .await?;
                }
                Err(Missing::Later) => return Err(later()),
            },
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=604800"),
        ],
        jpeg,
    )
        .into_response())
}

// Search

/// A search is at most this long, in bytes.
const SEARCH_BYTES: usize = 200;

#[derive(Deserialize)]
pub struct Sought {
    q: String,
    /// Whether the entries that the reader has seen or never had in the
    /// timeline are searched as well as the unseen ones.
    past: bool,
    /// The time and the id of the last entry that the page has of this
    /// search, when it asks for those that follow.
    time: Option<i64>,
    id: Option<i64>,
}

#[derive(Serialize)]
pub struct FoundEntries {
    cards: Vec<Card>,
    more: bool,
}

/// The entries of a view whose headlines have every word of the search, in
/// any of its forms, the newest first.
pub async fn search(
    State(app): Shared,
    me: Session,
    Query(shown): Query<ShownView>,
    Query(asked): Query<Sought>,
) -> Reply<FoundEntries> {
    if asked.q.len() > SEARCH_BYTES {
        return Err(bad("the search is too long"));
    }
    let before = asked.time.zip(asked.id);
    let (cards, more) = match words::sought(&asked.q) {
        Some(sought) => {
            app.store
                .run(move |store| {
                    store.search(me.reader, shown.view(), &sought, asked.past, before)
                })
                .await?
        }
        None => (Vec::new(), false),
    };
    Ok(Json(FoundEntries { cards, more }))
}

// Bookmarks

/// The tag that narrows the list of bookmarks, if one does.
#[derive(Deserialize)]
pub struct Narrowed {
    tag: Option<String>,
}

pub async fn bookmarks(
    State(app): Shared,
    me: Session,
    Query(narrowed): Query<Narrowed>,
) -> Reply<Vec<Card>> {
    let bookmarks = app
        .store
        .run(move |store| store.bookmarks(me.reader, narrowed.tag.as_deref()))
        .await?;
    Ok(Json(bookmarks))
}

pub async fn bookmark(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    let now = now();
    app.store
        .run(move |store| store.bookmark(me.reader, id, now))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unbookmark(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    app.store
        .run(move |store| store.unbookmark(me.reader, id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Takes away the bookmarks of the entries whose articles the reader has
/// opened, and gives them, for the page to put back on "Undo".
pub async fn unbookmark_opened(
    State(app): Shared,
    me: Session,
    Query(narrowed): Query<Narrowed>,
) -> Reply<Vec<Bookmark>> {
    let taken = app
        .store
        .run(move |store| store.unbookmark_opened(me.reader, narrowed.tag.as_deref()))
        .await?;
    Ok(Json(taken))
}

pub async fn put_back_bookmarks(
    State(app): Shared,
    me: Session,
    Json(bookmarks): Json<Vec<Bookmark>>,
) -> Done {
    app.store
        .run(move |store| store.put_back_bookmarks(me.reader, &bookmarks))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use axum::Router;
    use axum::routing::get;
    use reqwest::Method;
    use serde_json::{Value, json};

    use crate::testing::{
        OWNER, call, refused, serve, server, server_with, signed, site_with_feed,
    };

    #[tokio::test]
    async fn the_headlines_are_searched_by_the_forms_of_their_words() {
        let api = server().await;
        let site = site_with_feed().await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;
        let search = |q: &str| {
            let address = format!("{api}/api/search?past=true&q={q}");
            call(Method::GET, address, Value::Null)
        };

        let found = search("ones").await;
        assert_eq!(found.status, 200);
        assert_eq!(found.json["cards"][0]["headline"], "One");
        assert_eq!(found.json["more"], false);
        assert_eq!(
            search("two").await.json,
            json!({ "cards": [], "more": false })
        );
        assert_eq!(
            search("one&tag=Photo").await.json,
            json!({ "cards": [], "more": false })
        );
        assert_eq!(
            search("%20").await.json,
            json!({ "cards": [], "more": false })
        );
        refused(
            search(&"a".repeat(201)).await,
            400,
            "the search is too long",
        );
    }

    #[tokio::test]
    async fn an_entry_is_bookmarked_and_listed_until_the_bookmark_goes() {
        let api = server().await;
        let site = site_with_feed().await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;
        let mark = |method: Method, id: u32| {
            call(
                method,
                format!("{api}/api/entries/{id}/bookmark"),
                Value::Null,
            )
        };
        let listed = || async {
            call(Method::GET, format!("{api}/api/bookmarks"), Value::Null)
                .await
                .json
        };

        assert_eq!(mark(Method::PUT, 1).await.status, 204);
        refused(mark(Method::PUT, 9).await, 404, "not found");
        assert_eq!(listed().await[0]["headline"], "One");
        assert_eq!(listed().await[0]["bookmarked"], true);
        assert_eq!(mark(Method::DELETE, 1).await.status, 204);
        assert_eq!(listed().await, json!([]));
    }

    #[tokio::test]
    async fn the_bookmarks_of_opened_entries_go_at_once_and_come_back() {
        let api = server().await;
        let site = site_with_feed().await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;
        let entry = |end: &str| format!("{api}/api/entries/1/{end}");
        call(Method::PUT, entry("bookmark"), Value::Null).await;
        call(Method::PUT, entry("opened"), Value::Null).await;
        let bookmarks = format!("{api}/api/bookmarks");

        // The source has no such tag, so its bookmark is out of the narrowed list.
        let narrowed = format!("{bookmarks}?tag=News");
        assert_eq!(
            call(Method::GET, narrowed, Value::Null).await.json,
            json!([])
        );
        let none = format!("{bookmarks}/opened?tag=News");
        assert_eq!(
            call(Method::DELETE, none, Value::Null).await.json,
            json!([])
        );

        let taken = call(Method::DELETE, format!("{bookmarks}/opened"), Value::Null).await;
        assert_eq!(taken.status, 200);
        assert_eq!(taken.json[0]["id"], 1);
        assert_eq!(
            call(Method::GET, bookmarks.clone(), Value::Null).await.json,
            json!([])
        );
        let put_back = call(Method::POST, bookmarks.clone(), taken.json).await;
        assert_eq!(put_back.status, 204);
        let listed = call(Method::GET, bookmarks, Value::Null).await.json;
        assert_eq!(listed[0]["headline"], "One");
    }

    #[tokio::test]
    async fn the_picture_of_an_entry_comes_small_and_an_address_without_one_is_noted() {
        use axum::http::StatusCode;
        use image::{ImageFormat, RgbImage};

        let png = |width, height| {
            let mut bytes = std::io::Cursor::new(Vec::new());
            RgbImage::new(width, height)
                .write_to(&mut bytes, ImageFormat::Png)
                .unwrap();
            bytes.into_inner()
        };
        let (wide, sign) = (png(1600, 400), png(16, 16));
        let feed = r#"<rss version="2.0"><channel><title>Site</title>
            <item><guid>4</guid><title>busy</title><description>&lt;img src="/busy.png"&gt;</description></item>
            <item><guid>3</guid><title>absent</title><description>&lt;img src="/absent.png"&gt;</description></item>
            <item><guid>2</guid><title>sign</title><description>&lt;img src="/sign.png"&gt;</description></item>
            <item><guid>1</guid><title>wide</title><description>&lt;img src="/wide.png"&gt;</description></item>
            </channel></rss>"#;
        static ASKED: AtomicU32 = AtomicU32::new(0);
        fn asked<T>(answer: T) -> T {
            ASKED.fetch_add(1, Ordering::Relaxed);
            answer
        }
        let routes = Router::new()
            .route("/feed", get(move || async move { feed }))
            .route("/wide.png", get(move || async move { asked(wide) }))
            .route("/sign.png", get(move || async move { sign }))
            .route(
                "/busy.png",
                get(move || async move { asked(StatusCode::BAD_GATEWAY) }),
            );
        let kept = std::env::temp_dir().join(format!("rundschau-test-{}", std::process::id()));
        let (api, _) = server_with(kept.clone(), None).await;
        let site = serve(routes).await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;

        let picture = |id: u32| {
            let address = format!("{api}/api/entries/{id}/picture");
            signed(OWNER).get(address).send()
        };
        // Entries without a time stay out of the timeline, and bookmarks list them.
        for id in 1..=4 {
            let bookmark = format!("{api}/api/entries/{id}/bookmark");
            call(Method::PUT, bookmark, Value::Null).await;
        }
        let shown = || async {
            let listed = call(Method::GET, format!("{api}/api/bookmarks"), Value::Null);
            let cards = listed.await.json.as_array().unwrap().clone();
            let with_picture = cards.iter().filter(|c| c["picture"] == true);
            with_picture
                .map(|c| c["headline"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(shown().await, ["busy", "absent", "sign", "wide"]);

        let got = picture(1).await.unwrap();
        assert_eq!(got.status(), 200);
        assert_eq!(got.headers()["content-type"], "image/jpeg");
        let small = image::load_from_memory(&got.bytes().await.unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (800, 200));

        assert_eq!(picture(2).await.unwrap().status(), 404);
        assert_eq!(picture(3).await.unwrap().status(), 404);
        assert_eq!(picture(4).await.unwrap().status(), 503);
        assert_eq!(picture(9).await.unwrap().status(), 404);
        assert_eq!(shown().await, ["busy", "wide"]);

        // A picture is kept, and one that did not come is not asked for again at once.
        assert_eq!(picture(1).await.unwrap().status(), 200);
        assert_eq!(picture(4).await.unwrap().status(), 503);
        assert_eq!(ASKED.load(Ordering::Relaxed), 2);
        assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 1);
        std::fs::remove_dir_all(kept).unwrap();
    }

    #[tokio::test]
    async fn an_entry_without_a_picture_takes_the_one_that_its_page_names() {
        use axum::http::StatusCode;
        use image::{ImageFormat, RgbImage};

        let mut png = std::io::Cursor::new(Vec::new());
        RgbImage::new(400, 300)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        static ASKED: AtomicU32 = AtomicU32::new(0);
        fn asked<T>(answer: T) -> T {
            ASKED.fetch_add(1, Ordering::Relaxed);
            answer
        }
        let page = |head: &'static str| {
            get(move || async move { asked(axum::response::Html(format!("<head>{head}</head>"))) })
        };
        let routes = Router::new()
            .route(
                "/named",
                get(|| async { axum::response::Redirect::temporary("/blog/named") }),
            )
            .route(
                "/blog/named",
                page(r#"<meta property="og:image" content="picture.png">"#),
            )
            .route("/plain", page("<title>No picture</title>"))
            .route("/busy", get(|| async { asked(StatusCode::BAD_GATEWAY) }))
            .route("/blog/picture.png", get(move || async move { png }));
        let site = serve(routes).await;
        let item = |id: u32, path: &str| {
            format!("<item><guid>{id}</guid><title>{path}</title><link>{site}/{path}</link></item>")
        };
        let feed = format!(
            r#"<rss version="2.0"><channel><title>Site</title>
            <item><guid>5</guid><title>signed</title><link>{site}/blog/named</link>
            <description>&lt;img src="/absent.png"&gt;</description></item>{}{}{}{}</channel></rss>"#,
            item(4, "busy"),
            item(3, "refused"),
            item(2, "plain"),
            item(1, "named"),
        );
        let feeds = serve(Router::new().route("/feed", get(move || async move { feed }))).await;
        let kept = std::env::temp_dir().join(format!("rundschau-test-page-{}", std::process::id()));
        let (api, _) = server_with(kept.clone(), None).await;
        let new = json!({ "feed_url": format!("{feeds}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;

        let picture = |id: u32| {
            let address = format!("{api}/api/entries/{id}/picture");
            signed(OWNER).get(address).send()
        };
        for id in 1..=5 {
            let bookmark = format!("{api}/api/entries/{id}/bookmark");
            call(Method::PUT, bookmark, Value::Null).await;
        }
        let shown = || async {
            let listed = call(Method::GET, format!("{api}/api/bookmarks"), Value::Null);
            let cards = listed.await.json.as_array().unwrap().clone();
            let with_picture = cards.iter().filter(|c| c["picture"] == true);
            with_picture
                .map(|c| c["headline"].clone())
                .collect::<Vec<_>>()
        };
        // Until its page is asked, an entry may have a picture.
        assert_eq!(
            shown().await,
            ["signed", "busy", "refused", "plain", "named"]
        );

        let got = picture(1).await.unwrap();
        assert_eq!(got.status(), 200);
        let small = image::load_from_memory(&got.bytes().await.unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (400, 300));
        assert_eq!(picture(2).await.unwrap().status(), 404);
        assert_eq!(picture(3).await.unwrap().status(), 404);
        assert_eq!(picture(4).await.unwrap().status(), 503);
        // The picture that the feed gives is not there, and that of the page is.
        assert_eq!(picture(5).await.unwrap().status(), 200);
        assert_eq!(shown().await, ["signed", "busy", "named"]);

        // A page is asked once, and one that did not answer not again at once.
        let pages = ASKED.load(Ordering::Relaxed);
        assert_eq!(pages, 4);
        for id in 1..=5 {
            picture(id).await.unwrap();
        }
        assert_eq!(ASKED.load(Ordering::Relaxed), pages);
        std::fs::remove_dir_all(kept).unwrap();
    }

    #[tokio::test]
    async fn a_report_tells_a_page_that_its_view_is_old() {
        let api = server().await;
        let site = site_with_feed().await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;
        let opened = call(Method::GET, format!("{api}/api/timeline"), Value::Null);
        let rev = opened.await.json["rev"].clone();

        let report = |ids: Value| {
            let seen = json!({ "ids": ids, "rev": rev });
            call(Method::POST, format!("{api}/api/seen"), seen)
        };
        assert_eq!(report(json!([])).await.json["stale"], false);
        call(Method::DELETE, format!("{api}/api/sources/1"), Value::Null).await;
        assert_eq!(report(json!([])).await.json["stale"], true);
    }

    #[tokio::test]
    async fn a_page_that_has_missed_a_change_skips_nothing() {
        // A date to come makes the entry new to the timeline.
        let dated = r#"<rss version="2.0"><channel><title>Site</title>
            <item><guid>1</guid><title>One</title><link>https://example.org/1</link>
                <pubDate>Fri, 01 Jan 2100 00:00:00 GMT</pubDate></item></channel></rss>"#;
        let site = serve(Router::new().route("/feed", get(move || async move { dated }))).await;
        let api = server().await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;
        let open = || call(Method::GET, format!("{api}/api/timeline"), Value::Null);
        let opened = open().await.json;
        let unseen = opened["unseen"].as_array().unwrap().len();
        assert!(unseen > 0);
        let skip = |rev: &Value| {
            let to = json!({ "head": opened["head"], "rev": rev });
            call(Method::POST, format!("{api}/api/to-newest"), to)
        };

        let shown = json!({ "shown": true });
        call(Method::PUT, format!("{api}/api/shorts"), shown).await;
        assert_eq!(skip(&opened["rev"]).await.status, 409);
        let reopened = open().await.json;
        assert_eq!(reopened["unseen"].as_array().unwrap().len(), unseen);
        assert_eq!(skip(&reopened["rev"]).await.status, 204);
        assert!(open().await.json["unseen"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn every_call_of_a_timeline_keeps_to_the_source_that_it_names() {
        // A date to come makes the entries new to the timeline.
        let feed = |title: &str, ids: &[&str]| {
            let items: String = ids
                .iter()
                .map(|id| {
                    format!(
                        "<item><guid>{id}</guid><title>{id}</title>
                            <pubDate>Fri, 01 Jan 2100 00:00:00 GMT</pubDate></item>"
                    )
                })
                .collect();
            format!("<rss version=\"2.0\"><channel><title>{title}</title>{items}</channel></rss>")
        };
        let (a, b) = (feed("A", &["a1"]), feed("B", &["b1", "b2"]));
        let routes = Router::new()
            .route("/a", get(move || async move { a }))
            .route("/b", get(move || async move { b }));
        let api = server().await;
        let site = serve(routes).await;
        for feed in ["a", "b"] {
            let new = json!({ "feed_url": format!("{site}/{feed}") });
            let added = call(Method::POST, format!("{api}/api/sources"), new).await;
            assert_eq!(added.status, 204);
        }
        let ask = |path: &str| call(Method::GET, format!("{api}/api/{path}"), Value::Null);
        let count = |cards: &Value| cards.as_array().unwrap().len();

        assert_eq!(count(&ask("timeline").await.json["unseen"]), 3);
        let opened = ask("timeline?source=2").await.json;
        assert_eq!(count(&opened["unseen"]), 2);
        assert_eq!(opened["unseen"][0]["source_id"], 2);
        let unseen = ask("unseen?source=2").await.json;
        assert_eq!(unseen["sources"], json!({ "1": 1, "2": 2 }));
        let more = ask("timeline/more?source=2&time=0&id=0&head=0").await.json;
        assert!(count(&more["cards"]) > 0);
        assert!(
            more["cards"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| c["source_id"] == 2)
        );

        let skip = json!({ "folder": null, "tag": null, "source": 2, "head": opened["head"], "rev": opened["rev"] });
        let skipped = call(Method::POST, format!("{api}/api/to-newest"), skip).await;
        assert_eq!(skipped.status, 204);
        assert_eq!(count(&ask("timeline").await.json["unseen"]), 1);
        let older = ask("timeline/older?source=2&before=99").await.json;
        assert_eq!(count(&older["cards"]), 2);
        let top = json!({ "source": 2, "id": opened["unseen"][0]["id"] });
        let returned = call(Method::POST, format!("{api}/api/read-from"), top).await;
        assert_eq!(returned.status, 204);
        assert_eq!(count(&ask("timeline").await.json["unseen"]), 3);

        let (a, b) = (
            json!({ "id": 1, "title": "A", "folder_id": 1, "tags": [] }),
            json!({ "id": 2, "title": "B", "folder_id": 1, "tags": [] }),
        );
        assert_eq!(ask("panel").await.json["sources"], json!([a, b]));
        call(Method::DELETE, format!("{api}/api/sources/2"), Value::Null).await;
        assert_eq!(ask("panel").await.json["sources"], json!([a]));
    }
}
