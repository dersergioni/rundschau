//! The sources of a reader with their folders and tags, the OPML file in
//! which they leave and come in, and what the timelines hide: the Shorts of
//! YouTube and the hide rules.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use super::{Done, Error, Reply, Shared, bad, checked_name};
use crate::fetch::Fetched;
use crate::find::{self, Found};
use crate::http::web_link;
use crate::store::{Added, Folder, HideRule, PanelSource, Session, Source, Validators};
use crate::{BUILD, NAME_CHARS, fetch, now, opml, words};

#[derive(Serialize)]
pub struct Sources {
    folders: Vec<Folder>,
    sources: Vec<Source>,
    /// Whether the timelines show the Shorts of YouTube.
    shorts: bool,
    hide_rules: Vec<HideRule>,
    /// When a feed of the reader's sources was last fetched, and when the
    /// database was last copied: null when that has not happened yet.
    fetched_at: Option<i64>,
    backup_at: Option<i64>,
}

pub async fn sources(State(app): Shared, me: Session) -> Reply<Sources> {
    let backup_at = app.backups.last();
    let sources = app
        .store
        .run(move |store| {
            Ok(Sources {
                folders: store.folders(me.reader)?,
                sources: store.sources(me.reader)?,
                shorts: store.shorts_shown(me.reader)?,
                hide_rules: store.hide_rules(me.reader)?,
                fetched_at: store.fetched_at(me.reader)?,
                backup_at,
            })
        })
        .await?;
    Ok(Json(sources))
}

#[derive(Deserialize)]
pub struct NewSource {
    feed_url: String,
    folder_id: Option<i64>,
}

pub async fn add_source(State(app): Shared, me: Session, Json(new): Json<NewSource>) -> Done {
    const ADDED: &str = "this source is already added";
    let url = web_link(&new.feed_url).ok_or_else(|| bad("not an http or https address"))?;
    let folder = new.folder_id;

    // Asked first, so that a request that cannot succeed downloads nothing:
    // the reader has the source, or the folder is not the reader's.
    let already = {
        let url = url.clone();
        app.store
            .run(move |store| store.has_source(me.reader, &url, folder))
            .await?
    };
    if already {
        return Err(bad(ADDED));
    }
    let fetched = fetch::fetch(&app.http, &url, &Validators::default()).await?;
    let Fetched::New(feed, validators) = fetched else {
        return Err(bad("the source gave no feed"));
    };

    let now = now();
    let added = app
        .store
        .run(move |store| {
            let news = (&feed, &validators);
            store.add_source(me.reader, &url, folder, news, now + fetch::INTERVAL, now)
        })
        .await?;
    match added {
        Added::Exists => Err(bad(ADDED)),
        Added::New | Added::Revived => Ok(StatusCode::NO_CONTENT),
    }
}

#[derive(Deserialize)]
pub struct Site {
    address: String,
}

/// Finds the feeds at the address of a site, for the reader to choose from.
/// An address without "http://" or "https://" is asked over HTTPS.
pub async fn find_feeds(State(app): Shared, Json(site): Json<Site>) -> Reply<Vec<Found>> {
    let typed = site.address.trim();
    let address = if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    };
    let url = web_link(&address).ok_or_else(|| bad("not an http or https address"))?;
    let found = find::find(&app, &url, now()).await?;
    Ok(Json(found))
}

/// A new title, a new folder, or both.
#[derive(Deserialize)]
pub struct Change {
    title: Option<String>,
    folder_id: Option<i64>,
}

pub async fn change_source(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Change>,
) -> Done {
    let title = match &to.title {
        Some(given) => Some(checked_name(given)?),
        None => None,
    };
    app.store
        .run(move |store| store.change_source(me.reader, id, title.as_deref(), to.folder_id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_source(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    app.store
        .run(move |store| store.remove_source(me.reader, id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A tag that the source carries from now on, or no longer.
#[derive(Deserialize)]
pub struct Tagged {
    tag: String,
    carried: bool,
}

pub async fn tag_source(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Tagged>,
) -> Done {
    let tag = checked_tag(&to.tag)?;
    app.store
        .run(move |store| store.tag_source(me.reader, id, &tag, to.carried))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A tag is a name without a comma: OPML lists the tags of a source apart
/// by commas.
fn checked_tag(typed: &str) -> Result<String, Error> {
    let tag = checked_name(typed)?;
    if tag.contains(',') {
        return Err(bad("a tag has no comma"));
    }
    Ok(tag)
}

/// Whether something is shown or hidden.
#[derive(Deserialize)]
pub struct Shown {
    shown: bool,
}

pub async fn show_shorts(State(app): Shared, me: Session, Json(to): Json<Shown>) -> Done {
    app.store
        .run(move |store| store.show_shorts(me.reader, to.shown))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct NewHideRule {
    words: String,
}

pub async fn add_hide_rule(State(app): Shared, me: Session, Json(new): Json<NewHideRule>) -> Done {
    let words = new.words.trim().to_string();
    if words.chars().count() > NAME_CHARS {
        return Err(bad(format!(
            "a hide rule has at most {NAME_CHARS} characters"
        )));
    }
    let query = words::hidden(&words).ok_or_else(|| bad("a hide rule needs a word"))?;
    app.store
        .run(move |store| store.add_hide_rule(me.reader, &words, &query))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_hide_rule(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    app.store
        .run(move |store| store.remove_hide_rule(me.reader, id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The sources of the reader with their folders, as an OPML file to keep.
pub async fn export(State(app): Shared, me: Session) -> Result<Response, Error> {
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
pub struct Imported {
    /// How many sources of the file the reader did not have.
    added: usize,
    /// How many the reader had already.
    present: usize,
    /// The feed addresses of the file that are not web addresses, or the
    /// titles of the sources without one.
    refused: Vec<String>,
}

/// Takes the sources of an OPML file in, with their folders.
pub async fn import(State(app): Shared, me: Session, file: Bytes) -> Reply<Imported> {
    let text = std::str::from_utf8(&file).map_err(|_| bad("the file is not text in UTF-8"))?;
    let listed = opml::read(text).map_err(bad)?;
    let (folders, refused) = web_sources(listed);
    let now = now();
    let (added, present) = app
        .store
        .run(move |store| store.import(me.reader, &folders, now))
        .await?;
    Ok(Json(Imported {
        added,
        present,
        refused,
    }))
}

/// The folders of a file with the sources that have a web address, and the
/// addresses of those that are left out, or their titles when they have
/// none. Names, titles and tags are cut to the length of a name.
fn web_sources(listed: Vec<opml::Folder>) -> (Vec<opml::Folder>, Vec<String>) {
    let mut folders = Vec::new();
    let mut refused = Vec::new();
    for folder in listed {
        let mut sources = Vec::new();
        for source in &folder.sources {
            let Some(feed_url) = web_link(&source.feed_url) else {
                let named = if source.feed_url.is_empty() {
                    &source.title
                } else {
                    &source.feed_url
                };
                refused.push(named.clone());
                continue;
            };
            let title = if source.title.is_empty() {
                fit(&feed_url)
            } else {
                fit(&source.title)
            };
            sources.push(opml::Source {
                title,
                feed_url,
                site_url: source.site_url.as_deref().and_then(web_link),
                tags: source.tags.iter().map(|tag| fit(tag)).collect(),
            });
        }
        // A folder whose sources are all left out is not made.
        if !folder.sources.is_empty() && sources.is_empty() {
            continue;
        }
        folders.push(opml::Folder {
            name: folder.name.as_deref().map(fit),
            sources,
        });
    }
    (folders, refused)
}

/// The text cut to the length of a name.
fn fit(text: &str) -> String {
    text.chars().take(NAME_CHARS).collect()
}

#[derive(Serialize)]
pub struct Panel {
    folders: Vec<Folder>,
    sources: Vec<PanelSource>,
    tags: Vec<String>,
    /// The version and the commit of the server. The page has them built in, and the app shows them.
    build: &'static str,
}

/// What the side panel of the page leads to.
pub async fn panel(State(app): Shared, me: Session) -> Reply<Panel> {
    let panel = app
        .store
        .run(move |store| {
            Ok(Panel {
                folders: store.folders(me.reader)?,
                sources: store.panel_sources(me.reader)?,
                tags: store.tags(me.reader)?,
                build: BUILD,
            })
        })
        .await?;
    Ok(Json(panel))
}

// Folders

#[derive(Deserialize)]
pub struct Named {
    name: String,
}

pub async fn add_folder(State(app): Shared, me: Session, Json(new): Json<Named>) -> Done {
    let name = checked_name(&new.name)?;
    app.store
        .run(move |store| store.add_folder(me.reader, &name))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn rename_folder(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Named>,
) -> Done {
    let name = checked_name(&to.name)?;
    app.store
        .run(move |store| store.rename_folder(me.reader, id, &name))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_folder(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    app.store
        .run(move |store| store.remove_folder(me.reader, id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn show_in_common(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Shown>,
) -> Done {
    app.store
        .run(move |store| store.show_in_common(me.reader, id, to.shown))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// One place up, or one down.
#[derive(Deserialize)]
pub struct Move {
    up: bool,
}

pub async fn move_folder(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(to): Json<Move>,
) -> Done {
    app.store
        .run(move |store| store.move_folder(me.reader, id, to.up))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::routing::get;
    use reqwest::Method;
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::{
        OWNER, call, guarded_server, refused, serve, server, signed, site_with_feed,
    };

    #[tokio::test]
    async fn a_source_is_added_once_and_changed_in_full_or_not_at_all() {
        let api = server().await;
        let site = site_with_feed().await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        let sources = format!("{api}/api/sources");

        let added = call(Method::POST, sources.clone(), new.clone()).await;
        assert_eq!(added.status, 204);
        refused(
            call(Method::POST, sources.clone(), new).await,
            400,
            "this source is already added",
        );
        let title = || async {
            call(Method::GET, format!("{api}/api/sources"), Value::Null)
                .await
                .json["sources"][0]["title"]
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
        assert_eq!(renamed.await.status, 204);
        assert_eq!(title().await, "Renamed");

        let opened = call(Method::GET, format!("{api}/api/timeline"), Value::Null).await;
        assert_eq!(opened.status, 200);
        assert_eq!(opened.json["unseen"], json!([]));
    }

    #[tokio::test]
    async fn a_source_carries_the_tags_that_the_reader_gives_it() {
        let api = server().await;
        let site = site_with_feed().await;
        let sources = format!("{api}/api/sources");
        let new = json!({ "feed_url": format!("{site}/feed") });
        assert_eq!(call(Method::POST, sources.clone(), new).await.status, 204);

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
            assert_eq!(tag(name, true).await.status, 204);
        }
        assert_eq!(tag("Old", false).await.status, 204);
        let listed = call(Method::GET, sources.clone(), Value::Null).await.json;
        assert_eq!(listed["sources"][0]["tags"], json!(["News", "Video"]));
        let panel = call(Method::GET, format!("{api}/api/panel"), Value::Null).await;
        assert_eq!(panel.json["tags"], json!(["News", "Video"]));
        assert_eq!(panel.json["sources"][0]["tags"], json!(["News", "Video"]));
        assert_eq!(panel.json["build"], BUILD);

        let narrowed = format!("{api}/api/timeline?folder=1&tag=Video");
        assert_eq!(call(Method::GET, narrowed, Value::Null).await.status, 200);
    }

    #[tokio::test]
    async fn the_shorts_of_youtube_are_shown_when_the_reader_says_so() {
        let api = server().await;
        let shorts = || async {
            call(Method::GET, format!("{api}/api/sources"), Value::Null)
                .await
                .json["shorts"]
                .clone()
        };
        assert_eq!(shorts().await, false);
        let shown = json!({ "shown": true });
        let answer = call(Method::PUT, format!("{api}/api/shorts"), shown).await;
        assert_eq!(answer.status, 204);
        assert_eq!(shorts().await, true);
    }

    #[tokio::test]
    async fn a_hide_rule_is_made_and_removed() {
        let api = server().await;
        let rules = || async {
            call(Method::GET, format!("{api}/api/sources"), Value::Null)
                .await
                .json["hide_rules"]
                .clone()
        };
        let add = |words: &str| {
            let body = json!({ "words": words });
            call(Method::POST, format!("{api}/api/hide-rules"), body)
        };
        assert_eq!(add(" Wahlen ").await.status, 204);
        assert_eq!(rules().await, json!([{ "id": 1, "words": "Wahlen" }]));
        refused(add(" «» ").await, 400, "a hide rule needs a word");
        refused(
            add(&"a".repeat(101)).await,
            400,
            "a hide rule has at most 100 characters",
        );

        let remove = |id: i64| {
            call(
                Method::DELETE,
                format!("{api}/api/hide-rules/{id}"),
                Value::Null,
            )
        };
        assert_eq!(remove(1).await.status, 204);
        assert_eq!(remove(1).await.status, 404);
        assert_eq!(rules().await, json!([]));
    }

    #[tokio::test]
    async fn a_source_that_cannot_be_added_says_why() {
        let api = server().await;
        let site = site_with_feed().await;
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

        let guarded = guarded_server().await;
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

        let api = server().await;
        let find = |address: String| {
            call(
                Method::POST,
                format!("{api}/api/find-feeds"),
                json!({ "address": address }),
            )
        };
        let moved = find(format!("{site}/moved")).await;
        assert_eq!(moved.status, 200);
        let found = moved.json;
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
        let found = find(silent.clone()).await.json;
        assert_eq!(found[0]["feed_url"], format!("{silent}/rss.xml"));
        assert_eq!(found[0]["origin"], "common");
        assert_eq!(found.as_array().unwrap().len(), 1);

        // The address of a feed gives that feed.
        let found = find(format!("{site}/atom.xml")).await.json;
        assert_eq!(found[0]["feed_url"], format!("{site}/atom.xml"));
        assert_eq!(found[0]["origin"], "given");
        assert_eq!(found[0]["per_week"], Value::Null);

        let nothing = find(empty).await;
        assert_eq!((nothing.status, nothing.json), (200, json!([])));
        refused(find(format!("{site}/nothing")).await, 400, "HTTP 404");
        refused(
            find("ftp://example.org".into()).await,
            400,
            "not an http or https address",
        );
        let guarded = guarded_server().await;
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
    async fn folders_are_named_once_and_the_default_one_stays() {
        let api = server().await;
        let folders = format!("{api}/api/folders");
        let add = |name: &str| call(Method::POST, folders.clone(), json!({ "name": name }));

        assert_eq!(add("Photo").await.status, 204);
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
        let removed = call(Method::DELETE, format!("{folders}/2"), Value::Null).await;
        assert_eq!(removed.status, 204);
        let panel = call(Method::GET, format!("{api}/api/panel"), Value::Null).await;
        assert_eq!(
            panel.json["folders"],
            json!([{ "id": 1, "name": "Default", "is_default": true, "in_common": true }])
        );
    }

    #[tokio::test]
    async fn a_folder_is_kept_out_of_the_common_timeline_and_shown_in_it_again() {
        let api = server().await;
        let shown = |id: i64, shown: bool| {
            let body = json!({ "shown": shown });
            call(Method::PUT, format!("{api}/api/folders/{id}/common"), body)
        };
        let in_common = || async {
            call(Method::GET, format!("{api}/api/panel"), Value::Null)
                .await
                .json["folders"][0]["in_common"]
                .clone()
        };
        assert_eq!(shown(1, false).await.status, 204);
        assert_eq!(in_common().await, false);
        assert_eq!(shown(1, true).await.status, 204);
        assert_eq!(in_common().await, true);
        refused(shown(9, false).await, 404, "not found");
    }

    #[tokio::test]
    async fn a_folder_moves_by_one_place() {
        let api = server().await;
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

        assert_eq!(place(3).await.status, 204);
        assert_eq!(place(3).await.status, 204);
        refused(place(9).await, 404, "not found");
        let panel = call(Method::GET, format!("{api}/api/panel"), Value::Null)
            .await
            .json;
        let names: Vec<&str> = panel["folders"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Music", "Default", "Photo"]);
    }

    #[tokio::test]
    async fn the_sources_come_in_from_an_opml_file_and_leave_as_one() {
        let api = server().await;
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
}
