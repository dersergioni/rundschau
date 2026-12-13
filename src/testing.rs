//! What the tests of several modules share.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;

use crate::address::Address;
use crate::fetch::Http;
use crate::{App, backup, picture, sign_in, store};

pub const FEED: &str = r#"<rss version="2.0"><channel><title>Site</title>
    <item><guid>1</guid><title>One</title><link>https://example.org/1</link></item>
    </channel></rss>"#;

/// A server without its backups.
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
        backups: Arc::new(backup::Backups::new(":memory:", no_backups)),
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
