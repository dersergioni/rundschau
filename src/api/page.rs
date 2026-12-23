//! The files of the page, as `build.rs` has listed them, and how the server sends them.

use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

include!(concat!(env!("OUT_DIR"), "/page.rs"));

/// Names the version of the page in every answer. A page that the server
/// has replaced learns so with its next call.
pub async fn add_page_version(mut response: Response) -> Response {
    response.headers_mut().insert(
        HeaderName::from_static("page-version"),
        HeaderValue::from_static(VERSION),
    );
    response
}

pub async fn page(headers: HeaderMap) -> Response {
    answer_with_file("/index.html", &headers)
}

/// An address without a route of its own: a file of the page, or else an
/// address of the page that names no view, and the page says so.
pub async fn file(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path();
    let found = answer_with_file(path, &headers);
    if found.status() != StatusCode::NOT_FOUND {
        return found;
    }
    // A file or an API call that is not there gets an empty 404.
    let names_a_file = path
        .rsplit('/')
        .next()
        .is_some_and(|last| last.contains('.'));
    if names_a_file || path.starts_with("/api/") {
        return found;
    }
    // Any other address is a view that the page lacks, and the page says so.
    let mut page = answer_with_file("/index.html", &headers);
    if page.status() == StatusCode::OK {
        *page.status_mut() = StatusCode::NOT_FOUND;
    }
    page
}

/// The answer with a file of the page. The browser keeps the file and asks
/// each time whether the page has changed since.
fn answer_with_file(path: &str, headers: &HeaderMap) -> Response {
    let Some((_, body)) = FILES.iter().find(|(served_at, _)| *served_at == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let version = format!("\"{VERSION}\"");
    if let Some(asked) = headers.get(header::IF_NONE_MATCH) {
        let asked = asked.as_bytes();
        // A server in front that compresses the answers puts "W/" before the version.
        if asked.strip_prefix(b"W/").unwrap_or(asked) == version.as_bytes() {
            return (StatusCode::NOT_MODIFIED, [(header::ETAG, version)]).into_response();
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{OWNER, server, signed};

    #[tokio::test]
    async fn every_answer_names_the_version_of_the_page() {
        let api = server().await;
        for path in ["/", "/api/panel", "/api/no-such-call"] {
            let answer = signed(OWNER)
                .get(format!("{api}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(answer.headers()["page-version"], VERSION, "{path}");
        }
    }

    #[tokio::test]
    async fn the_page_is_sent_once_and_then_confirmed() {
        let api = server().await;
        let http = reqwest::Client::new();
        for view in [
            "/",
            "/folder/3",
            "/source/3",
            "/sources",
            "/sources/hidden",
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
}
