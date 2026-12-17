//! HTTP with JSON for the page, and the files of the page itself.

mod account;

use std::sync::Arc;

use std::net::IpAddr;

use axum::body::Bytes;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::find::{self, Found};
use crate::picture::Missing;
use crate::store::{
    self, Added, Card, Folder, Picture, Session, Source, Titled, Unseen, Validators, View,
};
use crate::text::NAME_CHARS;
use crate::{App, feed, fetch, now, opml, words};

type Shared = State<Arc<App>>;

/// The files of the page, as `build.rs` has listed them.
mod page {
    include!(concat!(env!("OUT_DIR"), "/page.rs"));
}

pub fn router(app: Arc<App>) -> Router {
    // What a reader asks, and only one who is signed in.
    let own = Router::new()
        .route("/api/timeline", get(timeline))
        .route("/api/timeline/older", get(older))
        .route("/api/timeline/more", get(more))
        .route("/api/unseen", get(unseen))
        .route("/api/seen", post(seen))
        .route("/api/to-newest", post(to_newest))
        .route("/api/undo", post(undo))
        .route("/api/read-from", post(read_from))
        .route("/api/entries/{id}/picture", get(picture))
        .route("/api/bookmarks", get(bookmarks))
        .route("/api/search", get(search))
        .route(
            "/api/entries/{id}/bookmark",
            put(bookmark).delete(unbookmark),
        )
        .route("/api/entries/{id}/opened", put(opened))
        .route("/api/panel", get(panel))
        .route("/api/sources", get(sources).post(add_source))
        .route("/api/shorts", put(show_shorts))
        .route("/api/find-feeds", post(find_feeds))
        .route("/api/opml", get(export).post(import))
        .route(
            "/api/sources/{id}",
            patch(change_source).delete(remove_source),
        )
        .route("/api/sources/{id}/tags", put(tag_source))
        .route("/api/folders", post(add_folder))
        .route(
            "/api/folders/{id}",
            patch(rename_folder).delete(remove_folder),
        )
        .route("/api/folders/{id}/place", put(move_folder))
        .merge(account::own())
        .layer(middleware::from_fn_with_state(
            app.clone(),
            account::signed_in,
        ));
    Router::new()
        // The page shows every view at an address of its own.
        .route("/", get(page))
        .route("/folder/{id}", get(page))
        .route("/source/{id}", get(page))
        .route("/sources", get(page))
        .route("/bookmarks", get(page))
        .route("/account", get(page))
        .route("/join/{token}", get(page))
        .merge(account::open())
        .merge(own)
        .fallback(get(file))
        .layer(middleware::map_response(name_page))
        .layer(middleware::from_fn_with_state(app.clone(), same_site))
        .with_state(app)
}

/// Names the version of the page in every answer. A page that the server
/// has replaced learns so with its next call.
async fn name_page(mut response: Response) -> Response {
    response.headers_mut().insert(
        HeaderName::from_static("page-version"),
        HeaderValue::from_static(page::VERSION),
    );
    response
}

/// Lets a request through when it names the server by an address of the
/// server and, for the API, comes from the page of the server. Without this
/// a site open in the reader's browser could ask and change everything here:
/// with a form, or under a name of its own that it has pointed at the server.
async fn same_site(State(app): Shared, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let host = text("host").unwrap_or_default();
    let name = name_of(host);
    let public = app.address.as_ref().is_some_and(|a| a.name == name);
    // A browser says where a request comes from: in full to a server that it
    // trusts, and else with the address of the page for every request that changes.
    let from_own_page = match (text("sec-fetch-site"), text("origin")) {
        (Some(site), _) => site == "same-origin" || site == "none",
        (None, Some(origin)) => origin.split_once("://").is_some_and(|(_, at)| at == host),
        (None, None) => true,
    };
    let api = request.uri().path().starts_with("/api/");
    if (public || names_own_address(&name)) && (from_own_page || !api) {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    }
}

/// The name in a `Host` header, without its port, in small letters.
fn name_of(host: &str) -> String {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.rsplit_once(':').map_or(host, |(name, _port)| name),
    };
    name.to_ascii_lowercase()
}

/// True for a number, `localhost` and a name of the local network. Another
/// name can belong to anyone, unless it is the public address of the server.
fn names_own_address(name: &str) -> bool {
    name.parse::<IpAddr>().is_ok() || name == "localhost" || name.ends_with(".local")
}

async fn page(headers: HeaderMap) -> Response {
    serve("/index.html", &headers)
}

/// An address without a route of its own: a file of the page, or else an
/// address of the page that names no view, and the page says so.
async fn file(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path();
    let found = serve(path, &headers);
    let names_a_file = path
        .rsplit('/')
        .next()
        .is_some_and(|last| last.contains('.'));
    if found.status() != StatusCode::NOT_FOUND || names_a_file || path.starts_with("/api/") {
        return found;
    }
    let mut page = serve("/index.html", &headers);
    if page.status() == StatusCode::OK {
        *page.status_mut() = StatusCode::NOT_FOUND;
    }
    page
}

/// A file of the page. The browser keeps it and asks each time whether the
/// page has changed since.
fn serve(path: &str, headers: &HeaderMap) -> Response {
    let Some((_, body)) = page::FILES.iter().find(|(served_at, _)| *served_at == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let version = format!("\"{}\"", page::VERSION);
    // A server in front that compresses the answers puts "W/" before the version.
    let known = headers.get(header::IF_NONE_MATCH);
    let known = known.map(|known| known.as_bytes());
    if known.is_some_and(|known| known.strip_prefix(b"W/").unwrap_or(known) == version.as_bytes()) {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, version)]).into_response();
    }
    let kind = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("txt") => "text/plain; charset=utf-8",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    };
    // A font never changes under its name, and the browser keeps it without
    // asking: WebKit, asked whether a font it preloads has changed, may never
    // finish loading the page.
    let caching = if path.starts_with("/fonts/") {
        "max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, kind.to_string()),
            (header::CACHE_CONTROL, caching.to_string()),
            (header::ETAG, version),
        ],
        *body,
    )
        .into_response()
}

struct Error(StatusCode, String);

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: String,
        }
        (self.0, Json(Body { error: self.1 })).into_response()
    }
}

impl From<store::Error> for Error {
    fn from(e: store::Error) -> Error {
        use store::Error::*;
        match e {
            NotFound => Error(StatusCode::NOT_FOUND, e.to_string()),
            NameTaken | DefaultFolder | NoSuchFolder | ReaderNameTaken | Owner | NameNeeded => {
                bad(e.to_string())
            }
            // What went wrong inside is for the log and not for the page.
            NewerFile | OtherSchema | BrokenMigration(_) | Stopped | Db(_) => {
                eprintln!("api: {e}");
                Error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "the server failed".into(),
                )
            }
        }
    }
}

fn bad(message: impl Into<String>) -> Error {
    Error(StatusCode::BAD_REQUEST, message.into())
}

/// A name as the reader typed it, without the spaces around it.
fn name(typed: &str) -> Result<String, Error> {
    let name = typed.trim();
    if name.is_empty() {
        Err(bad("a name is needed"))
    } else if name.chars().count() > NAME_CHARS {
        Err(bad(format!("a name has at most {NAME_CHARS} characters")))
    } else {
        Ok(name.to_string())
    }
}

type Reply<T> = Result<Json<T>, Error>;
type Done = Result<StatusCode, Error>;

fn done(result: store::Result<()>) -> Done {
    result?;
    Ok(StatusCode::NO_CONTENT)
}

// Timeline

/// The view that a page shows.
#[derive(Deserialize)]
struct InView {
    folder: Option<i64>,
    tag: Option<String>,
    source: Option<i64>,
}

impl InView {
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
struct Opened {
    rev: i64,
    head: i64,
    undo: bool,
    seen: Vec<Card>,
    /// Whether seen entries older than these exist.
    older: bool,
    unseen: Vec<Card>,
    /// Whether unseen entries after these exist.
    more: bool,
}

async fn timeline(State(app): Shared, me: Session, Query(shown): Query<InView>) -> Reply<Opened> {
    let opened = app.store.run(move |store| {
        let view = shown.view();
        let (seen, older) = store.seen(me.reader, view, None)?;
        let (unseen, more) = store.unseen(me.reader, view, 0, 0)?;
        Ok(Opened {
            rev: store.rev(me.reader)?,
            head: store.head()?,
            undo: store.can_undo(me.reader)?,
            seen,
            older,
            unseen,
            more,
        })
    });
    Ok(Json(opened.await?))
}

#[derive(Deserialize)]
struct Before {
    before: i64,
}

#[derive(Serialize)]
struct Older {
    cards: Vec<Card>,
    older: bool,
}

async fn older(
    State(app): Shared,
    me: Session,
    Query(shown): Query<InView>,
    Query(q): Query<Before>,
) -> Reply<Older> {
    let (cards, older) = app
        .store
        .run(move |store| store.seen(me.reader, shown.view(), Some(q.before)))
        .await?;
    Ok(Json(Older { cards, older }))
}

/// The page shows the unseen entries up to `(time, id)` and knew `head` as
/// the last arrival.
#[derive(Deserialize)]
struct After {
    time: i64,
    id: i64,
    head: i64,
}

#[derive(Serialize)]
struct More {
    rev: i64,
    head: i64,
    cards: Vec<Card>,
    more: bool,
}

async fn more(
    State(app): Shared,
    me: Session,
    Query(shown): Query<InView>,
    Query(q): Query<After>,
) -> Reply<More> {
    let more = app.store.run(move |store| {
        let view = shown.view();
        let mut cards = store.late(me.reader, view, q.time, q.id, q.head)?;
        let (next, more) = store.unseen(me.reader, view, q.time, q.id)?;
        cards.extend(next);
        Ok(More {
            rev: store.rev(me.reader)?,
            head: store.head()?,
            cards,
            more,
        })
    });
    Ok(Json(more.await?))
}

/// How many unseen entries wait behind the links of the side panel of a page
/// that shows this view.
async fn unseen(State(app): Shared, me: Session, Query(shown): Query<InView>) -> Reply<Unseen> {
    let counted = app
        .store
        .run(move |store| store.count_unseen(me.reader, shown.view()));
    Ok(Json(counted.await?))
}

#[derive(Deserialize)]
struct Report {
    ids: Vec<i64>,
    /// The rev that the page knew before this report.
    rev: i64,
}

#[derive(Serialize)]
struct Marked {
    rev: i64,
    head: i64,
    /// The views have changed since the page last asked: another device
    /// has moved the reading position, or a folder or a source has changed.
    stale: bool,
}

async fn seen(State(app): Shared, me: Session, Json(report): Json<Report>) -> Reply<Marked> {
    let marked = app.store.run(move |store| {
        let stale = store.rev(me.reader)? != report.rev;
        store.mark_seen(me.reader, &report.ids)?;
        Ok(Marked {
            rev: store.rev(me.reader)?,
            head: store.head()?,
            stale,
        })
    });
    Ok(Json(marked.await?))
}

#[derive(Deserialize)]
struct ToNewest {
    #[serde(flatten)]
    shown: InView,
    head: i64,
    rev: i64,
}

/// Marks what the view holds as seen. A page that has missed a change may
/// not have shown all of it, and is refused.
async fn to_newest(State(app): Shared, me: Session, Json(q): Json<ToNewest>) -> Done {
    let skipped = app.store.run(move |store| {
        if store.rev(me.reader)? != q.rev {
            return Ok(false);
        }
        store.skip_to_newest(me.reader, q.shown.view(), q.head)?;
        Ok(true)
    });
    if skipped.await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error(StatusCode::CONFLICT, "the view has changed".into()))
    }
}

async fn undo(State(app): Shared, me: Session) -> Done {
    if app.store.run(move |store| store.undo(me.reader)).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error(StatusCode::CONFLICT, "nothing to undo".into()))
    }
}

/// The entry at the top edge of the page.
#[derive(Deserialize)]
struct Top {
    #[serde(flatten)]
    shown: InView,
    id: i64,
}

async fn read_from(State(app): Shared, me: Session, Json(q): Json<Top>) -> Done {
    done(
        app.store
            .run(move |store| store.read_from(me.reader, q.shown.view(), q.id))
            .await,
    )
}

// Pictures

/// The picture of an entry, small. A browser keeps it for a week.
async fn picture(State(app): Shared, me: Session, Path(id): Path<i64>) -> Result<Response, Error> {
    let later = || {
        Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "the picture did not come".into(),
        )
    };
    // An address that gives no picture is noted, and the store names the
    // next place to look at, until it has none.
    let jpeg = loop {
        let place = app.store.run(move |store| store.picture(me.reader, id));
        match place.await? {
            Picture::OnPage(link) => {
                let named = app.pictures.on_page(&app.http, &link).await;
                let named = named.map_err(|_| later())?;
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
struct Sought {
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
struct FoundEntries {
    cards: Vec<Card>,
    more: bool,
}

/// The entries of a view whose headlines have every word of the search, in
/// any of its forms, the newest first.
async fn search(
    State(app): Shared,
    me: Session,
    Query(shown): Query<InView>,
    Query(q): Query<Sought>,
) -> Reply<FoundEntries> {
    if q.q.len() > SEARCH_BYTES {
        return Err(bad("the search is too long"));
    }
    let before = q.time.zip(q.id);
    let (cards, more) = match words::sought(&q.q) {
        Some(sought) => {
            let found = app
                .store
                .run(move |store| store.search(me.reader, shown.view(), &sought, q.past, before));
            found.await?
        }
        None => (Vec::new(), false),
    };
    Ok(Json(FoundEntries { cards, more }))
}

// Bookmarks

async fn bookmarks(State(app): Shared, me: Session) -> Reply<Vec<Card>> {
    Ok(Json(
        app.store
            .run(move |store| store.bookmarks(me.reader))
            .await?,
    ))
}

async fn bookmark(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    let now = now();
    done(
        app.store
            .run(move |store| store.bookmark(me.reader, id, now))
            .await,
    )
}

async fn unbookmark(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    done(
        app.store
            .run(move |store| store.unbookmark(me.reader, id))
            .await,
    )
}

async fn opened(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    done(
        app.store
            .run(move |store| store.mark_opened(me.reader, id))
            .await,
    )
}

// Sources and folders

#[derive(Serialize)]
struct Sources {
    folders: Vec<Folder>,
    sources: Vec<Source>,
    /// Whether the timelines show the Shorts of YouTube.
    shorts: bool,
    /// When a feed of the reader's sources was last fetched, and when the
    /// database was last copied: null when that has not happened yet.
    fetched_at: Option<i64>,
    backup_at: Option<i64>,
}

async fn sources(State(app): Shared, me: Session) -> Reply<Sources> {
    let backup_at = app.backups.last();
    let sources = app.store.run(move |store| {
        Ok(Sources {
            folders: store.folders(me.reader)?,
            sources: store.sources(me.reader)?,
            shorts: store.shorts_shown(me.reader)?,
            fetched_at: store.fetched_at(me.reader)?,
            backup_at,
        })
    });
    Ok(Json(sources.await?))
}

#[derive(Deserialize)]
struct NewSource {
    feed_url: String,
    folder_id: Option<i64>,
}

async fn add_source(State(app): Shared, me: Session, Json(new): Json<NewSource>) -> Done {
    const ADDED: &str = "this source is already added";
    let url = feed::web_link(&new.feed_url).ok_or_else(|| bad("not an http or https address"))?;
    let folder = new.folder_id;

    // Asked first, so that a request that cannot succeed downloads nothing.
    let address = url.clone();
    if app
        .store
        .run(move |store| store.has_source(me.reader, &address, folder))
        .await?
    {
        return Err(bad(ADDED));
    }
    let (feed, validators) = fetch::fetch(&app.http, &url, &Validators::default())
        .await
        .map_err(|f| bad(f.message))?
        .ok_or_else(|| bad("the source gave no feed"))?;

    let now = now();
    let added = app.store.run(move |store| {
        let news = (&feed, &validators);
        store.add_source(me.reader, &url, folder, news, now + fetch::INTERVAL, now)
    });
    match added.await? {
        Added::Exists => Err(bad(ADDED)),
        Added::New | Added::Revived => Ok(StatusCode::NO_CONTENT),
    }
}

#[derive(Deserialize)]
struct Site {
    address: String,
}

/// Finds the feeds at the address of a site, for the reader to choose from.
/// An address without "http://" or "https://" is asked over HTTPS.
async fn find_feeds(State(app): Shared, _: Session, Json(site): Json<Site>) -> Reply<Vec<Found>> {
    let typed = site.address.trim();
    let address = if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    };
    let url = feed::web_link(&address).ok_or_else(|| bad("not an http or https address"))?;
    let found = find::find(&app, &url, now()).await;
    Ok(Json(found.map_err(|f| bad(f.message))?))
}

/// A new title, a new folder, or both.
#[derive(Deserialize)]
struct Change {
    title: Option<String>,
    folder_id: Option<i64>,
}

async fn change_source(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Change>,
) -> Done {
    let title = to.title.as_deref().map(name).transpose()?;
    done(
        app.store
            .run(move |store| store.change_source(me.reader, id, title.as_deref(), to.folder_id))
            .await,
    )
}

/// A tag that the source carries from now on, or no longer.
#[derive(Deserialize)]
struct Tagged {
    tag: String,
    carried: bool,
}

async fn tag_source(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Tagged>,
) -> Done {
    let tag = tag(&to.tag)?;
    done(
        app.store
            .run(move |store| store.tag_source(me.reader, id, &tag, to.carried))
            .await,
    )
}

/// A tag is a name without a comma: OPML lists the tags of a source apart
/// by commas.
fn tag(typed: &str) -> Result<String, Error> {
    let tag = name(typed)?;
    if tag.contains(',') {
        return Err(bad("a tag has no comma"));
    }
    Ok(tag)
}

#[derive(Deserialize)]
struct Shorts {
    shown: bool,
}

async fn show_shorts(State(app): Shared, me: Session, Json(to): Json<Shorts>) -> Done {
    done(
        app.store
            .run(move |store| store.show_shorts(me.reader, to.shown))
            .await,
    )
}

async fn remove_source(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    done(
        app.store
            .run(move |store| store.remove_source(me.reader, id))
            .await,
    )
}

/// The sources of the reader with their folders, as an OPML file to keep.
async fn export(State(app): Shared, me: Session) -> Result<Response, Error> {
    let folders = app.store.run(move |store| store.outline(me.reader)).await?;
    let headers = [
        (header::CONTENT_TYPE, "text/x-opml; charset=utf-8"),
        (
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"rundschau.opml\"",
        ),
    ];
    Ok((headers, opml::write(&folders)).into_response())
}

#[derive(Serialize)]
struct Imported {
    /// How many sources of the file the reader did not have.
    added: usize,
    /// How many the reader had already.
    present: usize,
    /// The feed addresses of the file that are not web addresses, or the
    /// titles of the sources without one.
    refused: Vec<String>,
}

/// Takes the sources of an OPML file in, with their folders.
async fn import(State(app): Shared, me: Session, file: Bytes) -> Reply<Imported> {
    let text = std::str::from_utf8(&file).map_err(|_| bad("the file is not text in UTF-8"))?;
    let mut folders = opml::read(text).map_err(bad)?;
    let fit = |text: &str| text.chars().take(NAME_CHARS).collect::<String>();
    let mut refused = Vec::new();
    folders.retain_mut(|folder| {
        folder.name = folder.name.as_deref().map(fit);
        let listed = folder.sources.len();
        folder.sources.retain_mut(|s| {
            let Some(url) = feed::web_link(&s.feed_url) else {
                let named = if s.feed_url.is_empty() {
                    &s.title
                } else {
                    &s.feed_url
                };
                refused.push(named.clone());
                return false;
            };
            s.title = fit(if s.title.is_empty() { &url } else { &s.title });
            s.feed_url = url;
            s.site_url = s.site_url.as_deref().and_then(feed::web_link);
            for tag in &mut s.tags {
                *tag = fit(tag);
            }
            true
        });
        // A folder whose sources are all left out is not made.
        listed == 0 || !folder.sources.is_empty()
    });
    let now = now();
    let imported = app
        .store
        .run(move |store| store.import(me.reader, &folders, now));
    let (added, present) = imported.await?;
    Ok(Json(Imported {
        added,
        present,
        refused,
    }))
}

#[derive(Serialize)]
struct Panel {
    folders: Vec<Folder>,
    sources: Vec<Titled>,
    tags: Vec<String>,
}

/// What the side panel of the page leads to.
async fn panel(State(app): Shared, me: Session) -> Reply<Panel> {
    let panel = app.store.run(move |store| {
        Ok(Panel {
            folders: store.folders(me.reader)?,
            sources: store.titles(me.reader)?,
            tags: store.tags(me.reader)?,
        })
    });
    Ok(Json(panel.await?))
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

async fn add_folder(State(app): Shared, me: Session, Json(new): Json<Named>) -> Done {
    let name = name(&new.name)?;
    done(
        app.store
            .run(move |store| store.add_folder(me.reader, &name))
            .await,
    )
}

async fn rename_folder(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Named>,
) -> Done {
    let name = name(&to.name)?;
    done(
        app.store
            .run(move |store| store.rename_folder(me.reader, id, &name))
            .await,
    )
}

async fn remove_folder(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    done(
        app.store
            .run(move |store| store.remove_folder(me.reader, id))
            .await,
    )
}

/// One place up, or one down.
#[derive(Deserialize)]
struct Move {
    up: bool,
}

async fn move_folder(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Move>,
) -> Done {
    done(
        app.store
            .run(move |store| store.move_folder(me.reader, id, to.up))
            .await,
    )
}

#[cfg(test)]
mod tests {
    use axum::routing::get;
    use reqwest::Method;
    use serde_json::{Value, json};

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::address::Address;
    use crate::sign_in;
    use crate::testing::{self, FEED, no_pictures, serve};

    /// The token of the owner's session on a server of these tests.
    const OWNER: &str = "owner";

    /// A server with an empty store, whose owner is signed in. With
    /// `guarded`, it asks only public addresses for feeds, like the real one.
    async fn server(guarded: bool) -> String {
        server_with(guarded, no_pictures(), None).await.0
    }

    /// The same, with the folder for its pictures and the public address of
    /// the server, and its store.
    async fn server_with(
        guarded: bool,
        pictures: PathBuf,
        address: Option<Address>,
    ) -> (String, store::Handle) {
        let mut store = store::Store::open(":memory:").unwrap();
        let session = sign_in::token_hash(OWNER);
        store.invite_again(1, "invitation", i64::MAX).unwrap();
        store
            .accept("invitation", Some("Owner"), "", &session, "Tests", now())
            .unwrap();
        let store = store::Handle::start(store);
        let http = if guarded {
            fetch::Http::new()
        } else {
            fetch::Http::local()
        };
        let app = testing::app(store.clone(), http, pictures, address);
        (serve(router(app)).await, store)
    }

    async fn site() -> String {
        serve(Router::new().route("/feed", get(|| async { FEED }))).await
    }

    /// What the owner gets: the status of the answer and its JSON, or null
    /// for an answer without a body.
    async fn call(method: Method, url: String, body: Value) -> (u16, Value) {
        let (status, json, _) = call_as(OWNER, method, url, body).await;
        (status, json)
    }

    /// What a device with the token gets, and the token that the answer
    /// tells it to keep.
    fn call_as(
        token: &str,
        method: Method,
        url: String,
        body: Value,
    ) -> impl Future<Output = (u16, Value, Option<String>)> + use<> {
        let mut request = signed(token).request(method.clone(), url);
        if method != Method::GET {
            request = request
                .header("content-type", "application/json")
                .body(body.to_string());
        }
        async move {
            let answer = request.send().await.unwrap();
            let status = answer.status().as_u16();
            let kept = answer.headers().get("set-cookie").map(|cookie| {
                let cookie = cookie.to_str().unwrap();
                assert!(
                    cookie.ends_with("; Path=/; HttpOnly; SameSite=Lax"),
                    "{cookie}"
                );
                let token = cookie.strip_prefix("session=").unwrap();
                token.split(';').next().unwrap().to_string()
            });
            let text = answer.text().await.unwrap();
            let json = serde_json::from_str(&text).unwrap_or(Value::Null);
            (status, json, kept)
        }
    }

    /// A client that shows the token with every request.
    fn signed(token: &str) -> reqwest::Client {
        let mut headers = HeaderMap::new();
        let cookie = format!("theme=dark; session={token}");
        headers.insert("cookie", cookie.parse().unwrap());
        let client = reqwest::Client::builder().default_headers(headers);
        client.build().unwrap()
    }

    fn refused(answer: (u16, Value), status: u16, error: &str) {
        assert_eq!(answer, (status, json!({ "error": error })));
    }

    #[tokio::test]
    async fn a_source_is_added_once_and_changed_in_full_or_not_at_all() {
        let (api, site) = (server(false).await, site().await);
        let new = json!({ "feed_url": format!("{site}/feed") });
        let sources = format!("{api}/api/sources");

        assert_eq!(
            call(Method::POST, sources.clone(), new.clone()).await.0,
            204
        );
        refused(
            call(Method::POST, sources.clone(), new).await,
            400,
            "this source is already added",
        );
        let title = || async {
            call(Method::GET, format!("{api}/api/sources"), Value::Null)
                .await
                .1["sources"][0]["title"]
                .clone()
        };
        assert_eq!(title().await, "Site");

        refused(
            call(
                Method::PATCH,
                format!("{sources}/1"),
                json!({ "title": "Renamed", "folder_id": 99 }),
            )
            .await,
            400,
            "no such folder",
        );
        assert_eq!(title().await, "Site");
        refused(
            call(
                Method::PATCH,
                format!("{sources}/7"),
                json!({ "title": "Renamed" }),
            )
            .await,
            404,
            "not found",
        );
        let renamed = call(
            Method::PATCH,
            format!("{sources}/1"),
            json!({ "title": " Renamed " }),
        );
        assert_eq!(renamed.await.0, 204);
        assert_eq!(title().await, "Renamed");

        let opened = call(Method::GET, format!("{api}/api/timeline"), Value::Null).await;
        assert_eq!(opened.0, 200);
        assert_eq!(opened.1["unseen"], json!([]));
    }

    #[tokio::test]
    async fn a_source_carries_the_tags_that_the_reader_gives_it() {
        let (api, site) = (server(false).await, site().await);
        let sources = format!("{api}/api/sources");
        let new = json!({ "feed_url": format!("{site}/feed") });
        assert_eq!(call(Method::POST, sources.clone(), new).await.0, 204);

        let tag = |tag: &str, carried: bool| {
            call(
                Method::PUT,
                format!("{sources}/1/tags"),
                json!({ "tag": tag, "carried": carried }),
            )
        };
        refused(tag("a, b", true).await, 400, "a tag has no comma");
        refused(tag(" ", true).await, 400, "a name is needed");
        for name in [" Video ", "News", "Old"] {
            assert_eq!(tag(name, true).await.0, 204);
        }
        assert_eq!(tag("Old", false).await.0, 204);
        let listed = call(Method::GET, sources.clone(), Value::Null).await.1;
        assert_eq!(listed["sources"][0]["tags"], json!(["News", "Video"]));
        let panel = call(Method::GET, format!("{api}/api/panel"), Value::Null).await;
        assert_eq!(panel.1["tags"], json!(["News", "Video"]));
        assert_eq!(panel.1["sources"][0]["tags"], json!(["News", "Video"]));

        let narrowed = format!("{api}/api/timeline?folder=1&tag=Video");
        assert_eq!(call(Method::GET, narrowed, Value::Null).await.0, 200);
    }

    #[tokio::test]
    async fn the_shorts_of_youtube_are_shown_when_the_reader_says_so() {
        let api = server(false).await;
        let shorts = || async {
            call(Method::GET, format!("{api}/api/sources"), Value::Null)
                .await
                .1["shorts"]
                .clone()
        };
        assert_eq!(shorts().await, false);
        let shown = json!({ "shown": true });
        let answer = call(Method::PUT, format!("{api}/api/shorts"), shown).await;
        assert_eq!(answer.0, 204);
        assert_eq!(shorts().await, true);
    }

    #[tokio::test]
    async fn a_source_that_cannot_be_added_says_why() {
        let (api, site) = (server(false).await, site().await);
        let add = |body: Value| call(Method::POST, format!("{api}/api/sources"), body);

        refused(
            add(json!({ "feed_url": "ftp://example.org/feed" })).await,
            400,
            "not an http or https address",
        );
        refused(
            add(json!({ "feed_url": format!("{site}/feed"), "folder_id": 9 })).await,
            400,
            "no such folder",
        );
        refused(
            add(json!({ "feed_url": format!("{site}/nothing") })).await,
            400,
            "HTTP 404",
        );

        let guarded = server(true).await;
        refused(
            call(
                Method::POST,
                format!("{guarded}/api/sources"),
                json!({ "feed_url": format!("{site}/feed") }),
            )
            .await,
            400,
            "not a public address",
        );
    }

    #[tokio::test]
    async fn the_feeds_of_a_site_are_found_and_described() {
        let rss = |title: &str, guid: &str| {
            format!(
                r#"<rss version="2.0"><channel><title>{title}</title>
                <item><guid>{guid}1</guid><title>One</title><link>https://example.org/{guid}1</link>
                    <pubDate>Mon, 07 Dec 2026 10:00:00 GMT</pubDate></item>
                <item><guid>{guid}2</guid><title>Two</title><link>https://example.org/{guid}2</link>
                    <pubDate>Mon, 30 Nov 2026 10:00:00 GMT</pubDate></item>
                </channel></rss>"#
            )
        };
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Site in Atom</title>
            <entry><id>a1</id><title>One</title><link href="https://example.org/a1"/></entry>
            <entry><id>a2</id><title>Two</title><link href="https://example.org/a2"/></entry></feed>"#;
        let declaring = r#"<html><head>
            <link rel="alternate" type="application/rss+xml" href="/feed">
            <link rel="alternate" type="application/atom+xml" href="atom.xml">
            <link rel="alternate" type="application/rss+xml" href="/comments/feed">
            <link rel="alternate" type="application/rss+xml" href="/gone">
            <link rel="alternate" type="application/rss+xml" href="/empty">
            </head></html>"#;
        let text = |body: String| get(move || async move { body });
        let site = serve(
            Router::new()
                .route("/", text(declaring.into()))
                .route("/feed", text(rss("Site", "a")))
                .route("/atom.xml", text(atom.into()))
                .route("/comments/feed", text(rss("Comments on Site", "c")))
                .route(
                    "/empty",
                    text(
                        r#"<rss version="2.0"><channel><title>Empty</title></channel></rss>"#
                            .into(),
                    ),
                )
                .route(
                    "/moved",
                    get(|| async { axum::response::Redirect::temporary("/") }),
                ),
        )
        .await;
        let silent = serve(
            Router::new()
                .route("/", text("<html><body>A site</body></html>".into()))
                .route("/rss.xml", text(rss("Silent site", "s"))),
        )
        .await;
        let empty = serve(Router::new().route("/", text("<html></html>".into()))).await;

        let api = server(false).await;
        let find = |address: String| {
            call(
                Method::POST,
                format!("{api}/api/find-feeds"),
                json!({ "address": address }),
            )
        };
        let (status, found) = find(format!("{site}/moved")).await;
        assert_eq!(status, 200);
        let told = |key: &str| -> Vec<Value> {
            let feeds = found.as_array().unwrap();
            feeds.iter().map(|feed| feed[key].clone()).collect()
        };
        // The Atom form of the first feed, the address that gives nothing and the feed without entries are left out.
        assert_eq!(
            told("feed_url"),
            [format!("{site}/feed"), format!("{site}/comments/feed")]
        );
        assert_eq!(told("title"), ["Site", "Comments on Site"]);
        assert_eq!(told("origin"), ["declared", "declared"]);
        assert_eq!(told("kind"), ["articles", "comments"]);
        assert_eq!(found[0]["headlines"], json!(["One", "Two"]));
        assert_eq!(found[0]["last_entry_at"], 1_796_637_600);
        assert!(found[0]["per_week"].as_f64().unwrap() > 0.0);

        // A site that declares none has its feed at a common address.
        let (_, found) = find(silent.clone()).await;
        assert_eq!(found[0]["feed_url"], format!("{silent}/rss.xml"));
        assert_eq!(found[0]["origin"], "common");
        assert_eq!(found.as_array().unwrap().len(), 1);

        // The address of a feed gives that feed.
        let (_, found) = find(format!("{site}/atom.xml")).await;
        assert_eq!(found[0]["feed_url"], format!("{site}/atom.xml"));
        assert_eq!(found[0]["origin"], "given");
        assert_eq!(found[0]["per_week"], Value::Null);

        assert_eq!(find(empty).await, (200, json!([])));
        refused(find(format!("{site}/nothing")).await, 400, "HTTP 404");
        refused(
            find("ftp://example.org".into()).await,
            400,
            "not an http or https address",
        );
        let guarded = server(true).await;
        refused(
            call(
                Method::POST,
                format!("{guarded}/api/find-feeds"),
                json!({ "address": site }),
            )
            .await,
            400,
            "not a public address",
        );
    }

    #[tokio::test]
    async fn the_headlines_are_searched_by_the_forms_of_their_words() {
        let (api, site) = (server(false).await, site().await);
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;
        let search = |q: &str| {
            let address = format!("{api}/api/search?past=true&q={q}");
            call(Method::GET, address, Value::Null)
        };

        let (status, found) = search("ones").await;
        assert_eq!(status, 200);
        assert_eq!(found["cards"][0]["headline"], "One");
        assert_eq!(found["more"], false);
        assert_eq!(search("two").await.1, json!({ "cards": [], "more": false }));
        assert_eq!(
            search("one&tag=Photo").await.1,
            json!({ "cards": [], "more": false })
        );
        assert_eq!(search("%20").await.1, json!({ "cards": [], "more": false }));
        refused(
            search(&"a".repeat(201)).await,
            400,
            "the search is too long",
        );
    }

    #[tokio::test]
    async fn folders_are_named_once_and_the_default_one_stays() {
        let api = server(false).await;
        let folders = format!("{api}/api/folders");
        let add = |name: &str| call(Method::POST, folders.clone(), json!({ "name": name }));

        assert_eq!(add("Photo").await.0, 204);
        refused(add(" Photo ").await, 400, "a folder with this name exists");
        refused(add("  ").await, 400, "a name is needed");
        refused(
            add(&"x".repeat(NAME_CHARS + 1)).await,
            400,
            "a name has at most 100 characters",
        );
        refused(
            call(
                Method::PATCH,
                format!("{folders}/9"),
                json!({ "name": "Work" }),
            )
            .await,
            404,
            "not found",
        );
        refused(
            call(Method::DELETE, format!("{folders}/1"), Value::Null).await,
            400,
            "the default folder stays",
        );
        assert_eq!(
            call(Method::DELETE, format!("{folders}/2"), Value::Null)
                .await
                .0,
            204
        );
        let panel = call(Method::GET, format!("{api}/api/panel"), Value::Null).await;
        assert_eq!(
            panel.1["folders"],
            json!([{ "id": 1, "name": "Default", "is_default": true }])
        );
    }

    #[tokio::test]
    async fn an_entry_is_bookmarked_and_listed_until_the_bookmark_goes() {
        let (api, site) = (server(false).await, site().await);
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
                .1
        };

        assert_eq!(mark(Method::PUT, 1).await.0, 204);
        refused(mark(Method::PUT, 9).await, 404, "not found");
        assert_eq!(listed().await[0]["headline"], "One");
        assert_eq!(listed().await[0]["bookmarked"], true);
        assert_eq!(mark(Method::DELETE, 1).await.0, 204);
        assert_eq!(listed().await, json!([]));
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
        let site = Router::new()
            .route("/feed", get(move || async move { feed }))
            .route("/wide.png", get(move || async move { asked(wide) }))
            .route("/sign.png", get(move || async move { sign }))
            .route(
                "/busy.png",
                get(move || async move { asked(StatusCode::BAD_GATEWAY) }),
            );
        let kept = std::env::temp_dir().join(format!("rundschau-test-{}", std::process::id()));
        let api = server_with(false, kept.clone(), None).await.0;
        let site = serve(site).await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;

        let picture = |id: u32| {
            let picture = format!("{api}/api/entries/{id}/picture");
            signed(OWNER).get(picture).send()
        };
        // Entries without a time stay out of the timeline, and bookmarks list them.
        for id in 1..=4 {
            let bookmark = format!("{api}/api/entries/{id}/bookmark");
            call(Method::PUT, bookmark, Value::Null).await;
        }
        let shown = || async {
            let listed = call(Method::GET, format!("{api}/api/bookmarks"), Value::Null);
            let cards = listed.await.1.as_array().unwrap().clone();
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
        let site = Router::new()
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
        let site = serve(site).await;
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
        let api = server_with(false, kept.clone(), None).await.0;
        let new = json!({ "feed_url": format!("{feeds}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;

        let picture = |id: u32| {
            let picture = format!("{api}/api/entries/{id}/picture");
            signed(OWNER).get(picture).send()
        };
        for id in 1..=5 {
            let bookmark = format!("{api}/api/entries/{id}/bookmark");
            call(Method::PUT, bookmark, Value::Null).await;
        }
        let shown = || async {
            let listed = call(Method::GET, format!("{api}/api/bookmarks"), Value::Null);
            let cards = listed.await.1.as_array().unwrap().clone();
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
    async fn a_folder_moves_by_one_place() {
        let api = server(false).await;
        let folders = format!("{api}/api/folders");
        for name in ["Photo", "Music"] {
            call(Method::POST, folders.clone(), json!({ "name": name })).await;
        }
        let place = |id: i64| {
            call(
                Method::PUT,
                format!("{folders}/{id}/place"),
                json!({ "up": true }),
            )
        };

        assert_eq!(place(3).await.0, 204);
        assert_eq!(place(3).await.0, 204);
        refused(place(9).await, 404, "not found");
        let panel = call(Method::GET, format!("{api}/api/panel"), Value::Null)
            .await
            .1;
        let names: Vec<&str> = panel["folders"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Music", "Default", "Photo"]);
    }

    #[tokio::test]
    async fn a_request_from_another_site_is_refused() {
        let api = server(false).await;
        let own = api.strip_prefix("http://").unwrap();
        let http = signed(OWNER);
        let status = |request: reqwest::RequestBuilder| async {
            request.send().await.unwrap().status().as_u16()
        };
        let panel = format!("{api}/api/panel");

        assert_eq!(status(http.get(&panel)).await, 200);
        let named = http.get(&panel).header("host", "reader.example:4780");
        assert_eq!(status(named).await, 403);
        let home = http.get(&panel).header("host", "mac.local:4780");
        assert_eq!(status(home).await, 200);

        // Nothing is there to undo: 409 is the answer of the server to its own page.
        let undo = format!("{api}/api/undo");
        let form = http.post(&undo).header("origin", "http://other.example");
        assert_eq!(status(form).await, 403);
        let page = http.post(&undo).header("origin", format!("http://{own}"));
        assert_eq!(status(page).await, 409);
        let across = http.get(&panel).header("sec-fetch-site", "cross-site");
        assert_eq!(status(across).await, 403);
        let within = http.post(&undo).header("sec-fetch-site", "same-origin");
        assert_eq!(status(within).await, 409);

        // A link on another site may lead to the page itself.
        let link = http.get(&api).header("sec-fetch-site", "cross-site");
        assert_eq!(status(link).await, 200);
    }

    #[tokio::test]
    async fn the_sources_come_in_from_an_opml_file_and_leave_as_one() {
        let api = server(false).await;
        let file = r#"<?xml version="1.0"?>
            <opml version="2.0"><body>
              <outline text="Loose" xmlUrl="https://a.example/feed"/>
              <outline text="Photo">
                <outline text="B &amp; C" xmlUrl="https://b.example/rss" htmlUrl="https://b.example/"/>
                <outline text="Old style" xmlUrl="feed://c.example/rss"/>
              </outline>
              <outline text="Gone">
                <outline text="Files" xmlUrl="ftp://d.example/rss"/>
              </outline>
            </body></opml>"#;
        let opml = format!("{api}/api/opml");
        let import = |body: &str| signed(OWNER).post(&opml).body(body.to_string()).send();
        let json = |text: String| serde_json::from_str::<Value>(&text).unwrap();

        let first = json(import(file).await.unwrap().text().await.unwrap());
        let refused = ["feed://c.example/rss", "ftp://d.example/rss"];
        let told = json!({ "added": 2, "present": 0, "refused": refused });
        assert_eq!(first, told);
        let again = json(import(file).await.unwrap().text().await.unwrap());
        assert_eq!(again["present"], 2);

        let export = signed(OWNER).get(&opml).send().await.unwrap();
        let headers = export.headers();
        assert_eq!(headers["content-type"], "text/x-opml; charset=utf-8");
        let keep = "attachment; filename=\"rundschau.opml\"";
        assert_eq!(headers["content-disposition"], keep);
        let folders = opml::read(&export.text().await.unwrap()).unwrap();
        let names: Vec<_> = folders.iter().map(|f| f.name.as_deref()).collect();
        assert_eq!(names, [None, Some("Photo")]);
        let [loose, photo] = &folders[..] else {
            unreachable!()
        };
        assert_eq!(loose.sources[0].title, "Loose");
        assert_eq!(photo.sources[0].title, "B & C");
        assert_eq!(photo.sources[0].feed_url, "https://b.example/rss");
        let site = photo.sources[0].site_url.as_deref();
        assert_eq!(site, Some("https://b.example/"));

        let html = import("<html></html>").await.unwrap();
        assert_eq!(html.status(), 400);
        assert_eq!(
            json(html.text().await.unwrap())["error"],
            "the file is not OPML"
        );
    }

    #[tokio::test]
    async fn a_server_with_a_public_address_answers_to_its_name_and_keeps_the_token_to_https() {
        let address = Address::parse("https://reader.example").unwrap();
        let api = server_with(false, no_pictures(), Some(address)).await.0;
        let http = signed(OWNER);
        let status = |request: reqwest::RequestBuilder| async {
            request.send().await.unwrap().status().as_u16()
        };
        let panel = format!("{api}/api/panel");

        let named = http.get(&panel).header("host", "Reader.Example");
        assert_eq!(status(named).await, 200);
        let page = http
            .get(&panel)
            .header("host", "reader.example")
            .header("origin", "https://reader.example");
        assert_eq!(status(page).await, 200);
        let other = http.get(&panel).header("host", "other.example");
        assert_eq!(status(other).await, 403);

        let out = http
            .post(format!("{api}/api/sign-out"))
            .send()
            .await
            .unwrap();
        let cookie = out.headers()["set-cookie"].to_str().unwrap();
        assert!(
            cookie.ends_with("; HttpOnly; SameSite=Lax; Secure"),
            "{cookie}"
        );
    }

    #[tokio::test]
    async fn a_report_tells_a_page_that_its_view_is_old() {
        let (api, site) = (server(false).await, site().await);
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;
        let opened = call(Method::GET, format!("{api}/api/timeline"), Value::Null);
        let rev = opened.await.1["rev"].clone();

        let report = |ids: Value| {
            let seen = json!({ "ids": ids, "rev": rev });
            call(Method::POST, format!("{api}/api/seen"), seen)
        };
        assert_eq!(report(json!([])).await.1["stale"], false);
        call(Method::DELETE, format!("{api}/api/sources/1"), Value::Null).await;
        assert_eq!(report(json!([])).await.1["stale"], true);
    }

    #[tokio::test]
    async fn every_answer_names_the_version_of_the_page() {
        let api = server(false).await;
        for path in ["/", "/api/panel", "/api/no-such-call"] {
            let answer = signed(OWNER)
                .get(format!("{api}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(answer.headers()["page-version"], page::VERSION, "{path}");
        }
    }

    #[tokio::test]
    async fn a_page_that_has_missed_a_change_skips_nothing() {
        // A date to come makes the entry new to the timeline.
        let dated = r#"<rss version="2.0"><channel><title>Site</title>
            <item><guid>1</guid><title>One</title><link>https://example.org/1</link>
                <pubDate>Fri, 01 Jan 2100 00:00:00 GMT</pubDate></item></channel></rss>"#;
        let site = serve(Router::new().route("/feed", get(move || async move { dated }))).await;
        let api = server(false).await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new).await;
        let open = || call(Method::GET, format!("{api}/api/timeline"), Value::Null);
        let opened = open().await.1;
        let unseen = opened["unseen"].as_array().unwrap().len();
        assert!(unseen > 0);
        let skip = |rev: &Value| {
            let to = json!({ "head": opened["head"], "rev": rev });
            call(Method::POST, format!("{api}/api/to-newest"), to)
        };

        let shown = json!({ "shown": true });
        call(Method::PUT, format!("{api}/api/shorts"), shown).await;
        assert_eq!(skip(&opened["rev"]).await.0, 409);
        let reopened = open().await.1;
        assert_eq!(reopened["unseen"].as_array().unwrap().len(), unseen);
        assert_eq!(skip(&reopened["rev"]).await.0, 204);
        assert!(open().await.1["unseen"].as_array().unwrap().is_empty());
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
        let site = Router::new()
            .route("/a", get(move || async move { a }))
            .route("/b", get(move || async move { b }));
        let (api, site) = (server(false).await, serve(site).await);
        for feed in ["a", "b"] {
            let new = json!({ "feed_url": format!("{site}/{feed}") });
            let added = call(Method::POST, format!("{api}/api/sources"), new).await;
            assert_eq!(added.0, 204);
        }
        let ask = |path: &str| call(Method::GET, format!("{api}/api/{path}"), Value::Null);
        let count = |cards: &Value| cards.as_array().unwrap().len();

        assert_eq!(count(&ask("timeline").await.1["unseen"]), 3);
        let opened = ask("timeline?source=2").await.1;
        assert_eq!(count(&opened["unseen"]), 2);
        assert_eq!(opened["unseen"][0]["source_id"], 2);
        let unseen = ask("unseen?source=2").await.1;
        assert_eq!(unseen["sources"], json!({ "1": 1, "2": 2 }));
        let more = ask("timeline/more?source=2&time=0&id=0&head=0").await.1;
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
        assert_eq!(skipped.0, 204);
        assert_eq!(count(&ask("timeline").await.1["unseen"]), 1);
        let older = ask("timeline/older?source=2&before=99").await.1;
        assert_eq!(count(&older["cards"]), 2);
        let top = json!({ "source": 2, "id": opened["unseen"][0]["id"] });
        let returned = call(Method::POST, format!("{api}/api/read-from"), top).await;
        assert_eq!(returned.0, 204);
        assert_eq!(count(&ask("timeline").await.1["unseen"]), 3);

        let (a, b) = (
            json!({ "id": 1, "title": "A", "folder_id": 1, "tags": [] }),
            json!({ "id": 2, "title": "B", "folder_id": 1, "tags": [] }),
        );
        assert_eq!(ask("panel").await.1["sources"], json!([a, b]));
        call(Method::DELETE, format!("{api}/api/sources/2"), Value::Null).await;
        assert_eq!(ask("panel").await.1["sources"], json!([a]));
    }

    #[tokio::test]
    async fn the_page_is_sent_once_and_then_confirmed() {
        let api = server(false).await;
        let http = reqwest::Client::new();
        for view in [
            "/",
            "/folder/3",
            "/source/3",
            "/sources",
            "/bookmarks",
            "/account",
            "/join/x",
        ] {
            let page = http.get(format!("{api}{view}")).send().await.unwrap();
            assert_eq!(page.status(), 200);
            assert!(
                page.text()
                    .await
                    .unwrap()
                    .contains("<title>rundschau</title>")
            );
        }
        let script = http.get(format!("{api}/main.js")).send().await.unwrap();
        assert_eq!(script.headers()["content-type"], "text/javascript");
        assert_eq!(script.headers()["cache-control"], "no-cache");
        let version = script.headers()["etag"].clone();
        let font = http
            .get(format!("{api}/fonts/JetBrainsMono-Bold.woff2"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            font.headers()["cache-control"],
            "max-age=31536000, immutable"
        );

        let again = http
            .get(format!("{api}/main.js"))
            .header("if-none-match", &version)
            .send()
            .await
            .unwrap();
        assert_eq!(again.status(), 304);
        // A server in front that compresses the answer marks its version so.
        let compressed = format!("W/{}", version.to_str().unwrap());
        let again = http
            .get(format!("{api}/main.js"))
            .header("if-none-match", compressed)
            .send()
            .await
            .unwrap();
        assert_eq!(again.status(), 304);
        let nothing = http.get(format!("{api}/nothing.js")).send().await.unwrap();
        assert_eq!(nothing.status(), 404);
        assert_eq!(nothing.text().await.unwrap(), "");
        // The page says itself that it has no such view.
        let no_view = http.get(format!("{api}/sources/")).send().await.unwrap();
        assert_eq!(no_view.status(), 404);
        assert!(
            no_view
                .text()
                .await
                .unwrap()
                .contains("<title>rundschau</title>")
        );
    }

    #[tokio::test]
    async fn only_a_device_that_is_signed_in_is_answered() {
        let (api, store) = server_with(false, PathBuf::new(), None).await;
        let panel = |token: &'static str| {
            call_as(token, Method::GET, format!("{api}/api/panel"), Value::Null)
        };
        assert_eq!(panel(OWNER).await.0, 200);
        let stranger = panel("stranger").await;
        assert_eq!(
            (stranger.0, stranger.1),
            (401, json!({ "error": "not signed in" }))
        );
        let none = reqwest::get(format!("{api}/api/panel")).await.unwrap();
        assert_eq!(none.status(), 401);

        // A session that was used a while ago lasts its full time again,
        // and one that was not used for long is over.
        const DAY: i64 = 24 * 60 * 60;
        let (used, left) = (now() - 2 * DAY, now() - store::SESSION_LASTS);
        let signed_in = store.run(move |store| {
            store.sign_in(1, &sign_in::token_hash("used"), "Tests", used)?;
            store.sign_in(1, &sign_in::token_hash("left"), "Tests", left)
        });
        signed_in.await.unwrap();
        assert_eq!(panel(OWNER).await.2, None);
        assert_eq!(panel("used").await.2.as_deref(), Some("used"));
        assert_eq!(panel("used").await.2, None);
        assert_eq!(panel("left").await.0, 401);
    }

    /// Invites a reader as the owner and gives the token of the invitation.
    async fn invite(api: &str) -> String {
        let invited = call(Method::POST, format!("{api}/api/readers"), Value::Null).await;
        assert_eq!(invited.0, 200);
        invited.1["token"].as_str().unwrap().to_string()
    }

    /// Takes up an invitation as Ada and gives the token of her session.
    async fn ada(api: &str) -> String {
        let invitation = format!("{api}/api/invitations/{}", invite(api).await);
        let hers = json!({ "name": "Ada", "password": "a long password" });
        let (status, _, token) = call_as("", Method::POST, invitation, hers).await;
        assert_eq!(status, 204);
        token.unwrap()
    }

    #[tokio::test]
    async fn a_reader_comes_by_an_invitation_that_holds_once() {
        let api = server(false).await;
        let invitation = format!("{api}/api/invitations/{}", invite(&api).await);
        let accept = |body: Value| call_as("", Method::POST, invitation.clone(), body);
        let asked = call_as("", Method::GET, invitation.clone(), Value::Null).await;
        assert_eq!((asked.0, asked.1), (200, json!({ "name": null })));

        let short = accept(json!({ "name": "Ada", "password": "short" })).await;
        let error = json!({ "error": "a password has at least 8 characters" });
        assert_eq!((short.0, short.1), (400, error));
        let nameless = accept(json!({ "password": "a long password" })).await;
        assert_eq!(nameless.1, json!({ "error": "a name is needed" }));
        let taken = accept(json!({ "name": "owner", "password": "a long password" })).await;
        assert_eq!(taken.1, json!({ "error": "this name is taken" }));

        let came = accept(json!({ "name": " Ada ", "password": "a long password" })).await;
        assert_eq!(came.0, 204);
        let hers = came.2.unwrap();
        let again = accept(json!({ "name": "Ada", "password": "a long password" })).await;
        let error = json!({ "error": "this invitation does not hold" });
        assert_eq!((again.0, again.1), (404, error));

        let account = call_as(
            &hers,
            Method::GET,
            format!("{api}/api/account"),
            Value::Null,
        )
        .await;
        assert_eq!(account.1["name"], "Ada");
        assert_eq!(account.1["is_owner"], false);
        assert_eq!(account.1["readers"], json!([]));
        assert_eq!(account.1["devices"][0]["current"], true);
        let owners = call(Method::GET, format!("{api}/api/account"), Value::Null).await;
        let names: Vec<&Value> = owners.1["readers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|reader| &reader["name"])
            .collect();
        assert_eq!(names, ["Owner", "Ada"]);
    }

    #[tokio::test]
    async fn a_reader_has_their_own_and_reaches_nothing_of_another() {
        let (api, site) = (server(false).await, site().await);
        let hers = ada(&api).await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new.clone()).await;
        let as_ada = |method: Method, path: &str, body: Value| {
            let url = format!("{api}{path}");
            let hers = hers.clone();
            async move {
                let (status, json, _) = call_as(&hers, method, url, body).await;
                (status, json)
            }
        };

        let sources = as_ada(Method::GET, "/api/sources", Value::Null).await.1;
        assert_eq!(sources["sources"], json!([]));
        assert_eq!(sources["folders"][0]["name"], "Default");
        assert_ne!(sources["folders"][0]["id"], 1);
        for (method, path) in [
            (Method::PUT, "/api/entries/1/bookmark"),
            (Method::GET, "/api/entries/1/picture"),
            (Method::DELETE, "/api/sources/1"),
            (Method::DELETE, "/api/folders/1"),
        ] {
            assert_eq!(as_ada(method, path, Value::Null).await.0, 404, "{path}");
        }
        for (method, path) in [
            (Method::POST, "/api/readers"),
            (Method::POST, "/api/readers/1/invitation"),
            (Method::DELETE, "/api/readers/1"),
        ] {
            refused(
                as_ada(method, path, Value::Null).await,
                403,
                "only the owner does this",
            );
        }

        // The same feed is a source of her own, with marks of her own.
        assert_eq!(as_ada(Method::POST, "/api/sources", new).await.0, 204);
        assert_eq!(
            as_ada(Method::PUT, "/api/entries/1/bookmark", Value::Null)
                .await
                .0,
            204
        );
        let hers = as_ada(Method::GET, "/api/bookmarks", Value::Null).await.1;
        assert_eq!(hers[0]["headline"], "One");
        let mine = call(Method::GET, format!("{api}/api/bookmarks"), Value::Null).await;
        assert_eq!(mine.1, json!([]));
    }

    #[tokio::test]
    async fn a_reader_signs_in_with_the_name_and_the_password() {
        let api = server(false).await;
        let hers = ada(&api).await;
        let sign_in = |name: &'static str, password: &'static str| {
            let typed = json!({ "name": name, "password": password });
            call_as("", Method::POST, format!("{api}/api/sign-in"), typed)
        };
        let panel =
            |token: String| call_as(&token, Method::GET, format!("{api}/api/panel"), Value::Null);

        let wrong = sign_in("Ada", "a wrong password").await;
        assert_eq!(
            (wrong.0, wrong.1),
            (400, json!({ "error": "wrong name or password" }))
        );
        let nobody = sign_in("Nobody", "a long password").await;
        assert_eq!(
            (nobody.0, nobody.1),
            (400, json!({ "error": "wrong name or password" }))
        );
        let right = sign_in(" ada ", "a long password").await;
        assert_eq!(right.0, 204);

        // Names in other letters are one name in either case, too.
        let invitation = format!("{api}/api/invitations/{}", invite(&api).await);
        let typed = json!({ "name": "Юля", "password": "a long password" });
        assert_eq!(call_as("", Method::POST, invitation, typed).await.0, 204);
        assert_eq!(sign_in("юля", "a long password").await.0, 204);
        let phone = right.2.unwrap();
        assert_ne!(phone, hers);
        assert_eq!(panel(phone.clone()).await.0, 200);

        let out = call_as(
            &phone,
            Method::POST,
            format!("{api}/api/sign-out"),
            Value::Null,
        )
        .await;
        assert_eq!((out.0, out.2.as_deref()), (204, Some("")));
        assert_eq!(panel(phone).await.0, 401);
        assert_eq!(panel(hers).await.0, 200);
    }

    #[tokio::test]
    async fn a_name_waits_after_five_wrong_passwords() {
        let api = server(false).await;
        let hers = ada(&api).await;
        let sign_in = |name: String, password: &'static str| {
            let typed = json!({ "name": name, "password": password });
            call_as("", Method::POST, format!("{api}/api/sign-in"), typed)
        };
        // A name that nobody can have is refused, and not counted.
        for _ in 0..6 {
            assert_eq!(sign_in("x".repeat(101), "a long password").await.0, 400);
        }
        for name in ["Ada", "ADA", " ada ", "Ada", "ada"] {
            assert_eq!(sign_in(name.into(), "a wrong password").await.0, 400);
        }
        let late = sign_in("Ada".into(), "a long password").await;
        let error = json!({ "error": "too many tries, wait a quarter of an hour" });
        assert_eq!((late.0, late.1), (429, error));

        // On a device that is signed in she changes the password all the same.
        let typed = json!({ "old": "a long password", "new": "another password" });
        let password = format!("{api}/api/account/password");
        assert_eq!(call_as(&hers, Method::PUT, password, typed).await.0, 204);
    }

    #[tokio::test]
    async fn a_change_of_the_password_waits_after_five_wrong_old_ones() {
        let api = server(false).await;
        let hers = ada(&api).await;
        let change = |old: &'static str| {
            let typed = json!({ "old": old, "new": "another password" });
            let password = format!("{api}/api/account/password");
            call_as(&hers, Method::PUT, password, typed)
        };
        for _ in 0..5 {
            assert_eq!(change("a wrong password").await.0, 400);
        }
        assert_eq!(change("a long password").await.0, 429);
    }

    #[tokio::test]
    async fn a_new_password_signs_the_other_devices_out() {
        let api = server(false).await;
        let mac = ada(&api).await;
        let typed = json!({ "name": "Ada", "password": "a long password" });
        let phone = call_as(
            "",
            Method::POST,
            format!("{api}/api/sign-in"),
            typed.clone(),
        );
        let phone = phone.await.2.unwrap();
        let change = |old: &'static str, new: &'static str| {
            let typed = json!({ "old": old, "new": new });
            call_as(
                &mac,
                Method::PUT,
                format!("{api}/api/account/password"),
                typed,
            )
        };
        let account = |token: String| {
            call_as(
                &token,
                Method::GET,
                format!("{api}/api/account"),
                Value::Null,
            )
        };

        let wrong = change("a wrong password", "another password").await;
        assert_eq!(wrong.1, json!({ "error": "the current password is wrong" }));
        assert_eq!(change("a long password", "short").await.0, 400);
        assert_eq!(
            account(phone.clone()).await.1["devices"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(change("a long password", "another password").await.0, 204);
        assert_eq!(account(phone).await.0, 401);
        assert_eq!(
            account(mac.clone()).await.1["devices"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let old = call_as("", Method::POST, format!("{api}/api/sign-in"), typed).await;
        assert_eq!(old.0, 400);
        let typed = json!({ "name": "Ada", "password": "another password" });
        let new = call_as("", Method::POST, format!("{api}/api/sign-in"), typed).await;
        assert_eq!(new.0, 204);

        // One device is signed out from another, and all of them at once.
        let tablet = new.2.unwrap();
        let listed = account(mac.clone()).await.1;
        let other = listed["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|device| device["current"] == false)
            .unwrap();
        let device = format!("{api}/api/devices/{}", other["id"]);
        assert_eq!(
            call_as(&mac, Method::DELETE, device, Value::Null).await.0,
            204
        );
        assert_eq!(account(tablet).await.0, 401);
        let everywhere = format!("{api}/api/devices");
        assert_eq!(
            call_as(&mac, Method::DELETE, everywhere, Value::Null)
                .await
                .0,
            204
        );
        assert_eq!(account(mac).await.0, 401);
    }

    #[tokio::test]
    async fn the_owner_gives_a_new_invitation_and_removes_a_reader() {
        let api = server(false).await;
        let hers = ada(&api).await;
        let account = |token: String| {
            call_as(
                &token,
                Method::GET,
                format!("{api}/api/account"),
                Value::Null,
            )
        };
        let readers = account(OWNER.to_string()).await.1["readers"].clone();
        let id = readers[1]["id"].as_i64().unwrap();

        // With a new invitation she keeps the name and chooses a new password.
        let again = format!("{api}/api/readers/{id}/invitation");
        let token = call(Method::POST, again, Value::Null).await.1["token"].clone();
        let invitation = format!("{api}/api/invitations/{}", token.as_str().unwrap());
        let asked = call_as("", Method::GET, invitation.clone(), Value::Null).await;
        assert_eq!(asked.1, json!({ "name": "Ada" }));
        let typed = json!({ "password": "another password" });
        let came = call_as("", Method::POST, invitation, typed).await;
        assert_eq!(came.0, 204);
        assert_eq!(account(hers).await.0, 401);
        let hers = came.2.unwrap();
        assert_eq!(account(hers.clone()).await.1["name"], "Ada");

        refused(
            call(Method::DELETE, format!("{api}/api/readers/1"), Value::Null).await,
            400,
            "the owner stays",
        );
        let reader = format!("{api}/api/readers/{id}");
        assert_eq!(
            call(Method::DELETE, reader.clone(), Value::Null).await.0,
            204
        );
        assert_eq!(call(Method::DELETE, reader, Value::Null).await.0, 404);
        assert_eq!(account(hers).await.0, 401);
    }
}
