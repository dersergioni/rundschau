//! HTTP with JSON for the page, and the files of the page itself.

// The handlers of these modules are public for the router below, and so
// are the types that they take and give.
mod account;
mod page;
mod sources;
mod timeline;

use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use serde::Serialize;

use crate::http::Failure;
use crate::{App, NAME_CHARS, store};

type Shared = State<Arc<App>>;

pub fn router(app: Arc<App>) -> Router {
    // What a reader asks, and only one who is signed in.
    let own = Router::new()
        .route("/api/timeline", get(timeline::timeline))
        .route("/api/timeline/older", get(timeline::older))
        .route("/api/timeline/more", get(timeline::more))
        .route("/api/unseen", get(timeline::unseen))
        .route("/api/seen", post(timeline::mark_seen))
        .route("/api/to-newest", post(timeline::skip_to_newest))
        .route("/api/undo", post(timeline::undo))
        .route("/api/read-from", post(timeline::read_from))
        .route("/api/entries/{id}/opened", put(timeline::mark_opened))
        .route("/api/entries/{id}/picture", get(timeline::picture))
        .route("/api/search", get(timeline::search))
        .route(
            "/api/bookmarks",
            get(timeline::bookmarks).post(timeline::put_back_bookmarks),
        )
        .route("/api/bookmarks/opened", delete(timeline::unbookmark_opened))
        .route(
            "/api/entries/{id}/bookmark",
            put(timeline::bookmark).delete(timeline::unbookmark),
        )
        .route(
            "/api/sources",
            get(sources::sources).post(sources::add_source),
        )
        .route("/api/find-feeds", post(sources::find_feeds))
        .route(
            "/api/sources/{id}",
            patch(sources::change_source).delete(sources::remove_source),
        )
        .route("/api/sources/{id}/tags", put(sources::tag_source))
        .route("/api/shorts", put(sources::show_shorts))
        .route("/api/hide-rules", post(sources::add_hide_rule))
        .route("/api/hide-rules/{id}", delete(sources::remove_hide_rule))
        .route("/api/opml", get(sources::export).post(sources::import))
        .route("/api/panel", get(sources::panel))
        .route("/api/folders", post(sources::add_folder))
        .route(
            "/api/folders/{id}",
            patch(sources::rename_folder).delete(sources::remove_folder),
        )
        .route("/api/folders/{id}/place", put(sources::move_folder))
        .route("/api/folders/{id}/common", put(sources::show_in_common))
        .route("/api/sign-out", post(account::sign_out))
        .route("/api/account", get(account::account))
        .route("/api/account/password", put(account::change_password))
        .route("/api/devices", delete(account::sign_out_everywhere))
        .route(
            "/api/devices/{id}",
            patch(account::name_device).delete(account::sign_out_device),
        )
        .route("/api/readers", post(account::invite))
        .route("/api/readers/{id}", delete(account::remove_reader))
        .route("/api/readers/{id}/invitation", post(account::invite_again))
        .layer(middleware::from_fn_with_state(
            app.clone(),
            account::signed_in,
        ));
    Router::new()
        // The page shows every view at an address of its own.
        .route("/", get(page::page))
        .route("/folder/{id}", get(page::page))
        .route("/source/{id}", get(page::page))
        .route("/sources", get(page::page))
        .route("/sources/hidden", get(page::page))
        .route("/bookmarks", get(page::page))
        .route("/account", get(page::page))
        .route("/join/{token}", get(page::page))
        // What a device asks before it is signed in.
        .route("/api/sign-in", post(account::sign_in_with_password))
        .route(
            "/api/invitations/{token}",
            get(account::invited).post(account::accept),
        )
        .merge(own)
        .fallback(get(page::file))
        .layer(middleware::map_response(page::add_page_version))
        .layer(middleware::from_fn_with_state(app.clone(), same_site))
        .with_state(app)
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
    let host_is_ours = public || names_own_address(&name);
    // A browser sends Sec-Fetch-Site only to HTTPS and localhost addresses.
    // Elsewhere it sends Origin, with every request that changes something.
    let from_own_page = match (text("sec-fetch-site"), text("origin")) {
        (Some(site), _) => site == "same-origin" || site == "none",
        (None, Some(origin)) => origin.split_once("://").is_some_and(|(_, at)| at == host),
        // Not a browser, or a browser's GET, which changes nothing.
        (None, None) => true,
    };
    let api = request.uri().path().starts_with("/api/");
    if host_is_ours && (from_own_page || !api) {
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

/// A request that failed: its status, and the message that the page shows.
struct Error(StatusCode, String);

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: String,
        }
        let Error(status, message) = self;
        (status, Json(Body { error: message })).into_response()
    }
}

impl From<store::Error> for Error {
    fn from(e: store::Error) -> Error {
        use store::Error::*;
        match e {
            NotFound => Error(StatusCode::NOT_FOUND, e.to_string()),
            FolderNameTaken | DefaultFolderStays | NoSuchFolder | ReaderNameTaken | OwnerStays
            | NameNeeded => bad(e.to_string()),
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

/// A feed or a site that could not be read. The page shows why.
impl From<Failure> for Error {
    fn from(failure: Failure) -> Error {
        bad(failure.message)
    }
}

fn bad(message: impl Into<String>) -> Error {
    Error(StatusCode::BAD_REQUEST, message.into())
}

/// A name as the reader typed it, without the spaces around it.
fn checked_name(typed: &str) -> Result<String, Error> {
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
/// The answer to a change that has nothing to tell: 204 No Content, or why
/// the change was not made.
type Done = Result<StatusCode, Error>;

#[cfg(test)]
mod tests {
    use crate::address::Address;
    use crate::testing::{OWNER, no_pictures, server, server_with, signed};

    #[tokio::test]
    async fn a_request_from_another_site_is_refused() {
        let api = server().await;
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
    async fn a_server_with_a_public_address_answers_to_its_name_and_keeps_the_token_to_https() {
        let address = Address::parse("https://reader.example").unwrap();
        let (api, _) = server_with(no_pictures(), Some(address)).await;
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
}
