//! What the tests of several modules share.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::http::HeaderMap;
use axum::routing::get;
use reqwest::Method;
use serde_json::{Value, json};

use crate::address::Address;
use crate::http::Http;
use crate::{App, api, backup, now, picture, sign_in, store};

pub const FEED: &str = r#"<rss version="2.0"><channel><title>Site</title>
    <item><guid>1</guid><title>One</title><link>https://example.org/1</link></item>
    </channel></rss>"#;

/// The state of a server, without its backups.
pub fn app(
    store: store::Handle,
    http: Http,
    pictures: PathBuf,
    address: Option<Address>,
) -> Arc<App> {
    let no_backups = std::env::temp_dir().join("rundschau-test-no-backups");
    Arc::new(App {
        store,
        http,
        pictures: picture::Pictures::new(pictures),
        backups: backup::Backups::new(":memory:", no_backups),
        sign_in_tries: sign_in::Tries::default(),
        password_tries: sign_in::Tries::default(),
        address,
    })
}

/// A folder for pictures where none is kept.
pub fn no_pictures() -> PathBuf {
    std::env::temp_dir().join("rundschau-test-no-pictures")
}

/// Serves `router` on a free port of this machine and gives its address.
pub async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

/// The token of the owner's session on a server of these tests.
pub const OWNER: &str = "owner";

/// A server with an empty store, whose owner is signed in. It fetches from
/// any address: the sites of the tests run on this machine.
pub async fn server() -> String {
    let (address, _) = start(Http::local(), no_pictures(), None).await;
    address
}

/// The same, fetching from public addresses only, like the real one.
pub async fn guarded_server() -> String {
    let (address, _) = start(Http::new(), no_pictures(), None).await;
    address
}

/// The same as `server`, with the folder for its pictures and the public
/// address of the server, and its store.
pub async fn server_with(pictures: PathBuf, address: Option<Address>) -> (String, store::Handle) {
    start(Http::local(), pictures, address).await
}

/// Starts a server that fetches with `http`, and gives its address and its
/// store.
async fn start(http: Http, pictures: PathBuf, address: Option<Address>) -> (String, store::Handle) {
    let mut store = store::Store::open(":memory:").unwrap();
    store.invite_again(1, "invitation", i64::MAX).unwrap();
    store
        .accept("invitation", Some("Owner"), "", &arrived(OWNER), now())
        .unwrap();
    let store = store::Handle::start(store);
    let app = app(store.clone(), http, pictures, address);
    (serve(api::router(app)).await, store)
}

/// A sign-in with the token, on a device of its own.
pub fn arrived(token: &str) -> store::Arrival {
    store::Arrival {
        token_hash: sign_in::token_hash(token),
        mark_hash: sign_in::token_hash(token),
        kind: "Tests".into(),
    }
}

/// Serves a site whose one feed, `FEED`, is at `/feed`, and gives its address.
pub async fn site_with_feed() -> String {
    serve(Router::new().route("/feed", get(|| async { FEED }))).await
}

/// What a device gets from the server.
pub struct Answered {
    pub status: u16,
    /// Null for an answer without a body.
    pub json: Value,
    /// The token that the answer tells the device to keep.
    pub token: Option<String>,
}

/// What the owner gets.
pub async fn call(method: Method, url: String, body: Value) -> Answered {
    call_as(OWNER, method, url, body).await
}

/// What a device with the token gets.
pub async fn call_as(token: impl AsRef<str>, method: Method, url: String, body: Value) -> Answered {
    let mut request = signed(token.as_ref()).request(method.clone(), url);
    if method != Method::GET {
        request = request
            .header("content-type", "application/json")
            .body(body.to_string());
    }
    let answer = request.send().await.unwrap();
    let status = answer.status().as_u16();
    let kept = answer
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|cookie| {
            let cookie = cookie.to_str().unwrap();
            assert!(
                cookie.contains("; Path=/; HttpOnly; SameSite=Lax"),
                "{cookie}"
            );
            let token = cookie.strip_prefix("session=")?;
            Some(token.split(';').next().unwrap().to_string())
        });
    let text = answer.text().await.unwrap();
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answered {
        status,
        json,
        token: kept,
    }
}

/// A client that shows the token with every request.
pub fn signed(token: &str) -> reqwest::Client {
    let mut headers = HeaderMap::new();
    // Another cookie before the session's, as a browser sends several in one
    // header.
    let cookie = format!("theme=dark; session={token}");
    headers.insert("cookie", cookie.parse().unwrap());
    let client = reqwest::Client::builder().default_headers(headers);
    client.build().unwrap()
}

/// Asserts that the answer has the status and the error that the page shows.
pub fn refused(answer: Answered, status: u16, error: &str) {
    let shown = json!({ "error": error });
    assert_eq!((answer.status, answer.json), (status, shown));
}
