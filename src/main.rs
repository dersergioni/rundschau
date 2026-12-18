mod address;
mod api;
mod backup;
mod feed;
mod fetch;
mod find;
mod http;
mod opml;
mod picture;
mod sign_in;
mod store;
#[cfg(test)]
mod testing;
mod text;
mod words;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{env, io, process};

use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// How long the requests in progress have to finish when the server stops.
const LAST_REQUESTS_WITHIN: Duration = Duration::from_secs(10);

/// The version and the commit that the program is built from, as `build.rs`
/// names them: "0.1.0 · 4431714", with a "+" after a commit whose files had
/// changes.
const BUILD: &str = env!("RUNDSCHAU_BUILD");

/// A name, of a reader, a folder, a source or a tag, is at most this many
/// characters.
pub const NAME_CHARS: usize = 100;

pub struct App {
    pub store: store::Handle,
    pub http: http::Http,
    pub pictures: picture::Pictures,
    pub backups: backup::Backups,
    /// The tries of a password at the sign-in, by the name that was typed,
    /// and at a change of the password, by the reader.
    pub sign_in_tries: sign_in::Tries<String>,
    pub password_tries: sign_in::Tries<i64>,
    /// Where the readers open the server from outside, when it has such an address.
    pub address: Option<address::Address>,
}

/// Unix seconds, UTC.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// The bytes as hexadecimal digits, two to a byte, in small letters.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[tokio::main]
async fn main() {
    let db = env::var("RUNDSCHAU_DB").unwrap_or_else(|_| "rundschau.db".into());
    let listen = env::var("RUNDSCHAU_LISTEN").unwrap_or_else(|_| "0.0.0.0:4780".into());
    let pictures = env::var("RUNDSCHAU_PICTURES").unwrap_or_else(|_| format!("{db}.pictures"));
    let address = match env::var("RUNDSCHAU_ADDRESS") {
        Ok(text) => Some(
            address::Address::parse(&text)
                .unwrap_or_else(|e| fail(&format!("RUNDSCHAU_ADDRESS: {e}"))),
        ),
        Err(_) => None,
    };
    // A second server, such as one that tries the next version, runs no
    // migrations and no background work: fetching, backups, the clearing of
    // pictures. The server that keeps the file does those.
    let second = env::var_os("RUNDSCHAU_SECOND").is_some();
    let mut args = env::args().skip(1);
    let link_for = match (args.next().as_deref(), args.next()) {
        (None, _) => None,
        (Some("link"), Some(name)) => Some(name),
        (Some("version"), None) => {
            println!("rundschau {BUILD}");
            return;
        }
        _ => fail("usage: rundschau, rundschau link NAME, or rundschau version"),
    };

    // The address is taken first: a second server stops here, before it
    // changes the file of the one that runs.
    let listener = TcpListener::bind(&listen)
        .await
        .unwrap_or_else(|e| fail(&format!("cannot listen on {listen}: {e}")));
    let local = match listener.local_addr() {
        Ok(at) if at.ip().is_unspecified() => format!("http://localhost:{}", at.port()),
        _ => format!("http://{listen}"),
    };
    // The links that the server prints lead to it from where the readers are.
    let site = match &address {
        Some(address) => address.origin.clone(),
        None => local.clone(),
    };
    let backups = backup::Backups::new(&db, format!("{db}.backups"));
    let mut store = open_store(&db, &backups, second);

    // With the address taken, the server is not running and the file has one writer.
    if let Some(name) = link_for {
        let reader = match store.reader_named(&name) {
            Ok(Some(reader)) => reader,
            Ok(None) => fail(&format!("no reader is named {name}")),
            Err(e) => fail(&e.to_string()),
        };
        let link = invitation(&mut store, reader);
        println!("{name} chooses a new password at {site}{link}");
        return;
    }
    match store.owner_to_come() {
        Ok(Some(owner)) => {
            let link = invitation(&mut store, owner);
            println!("rundschau: the owner chooses a name and a password at {site}{link}");
        }
        Ok(None) => {}
        Err(e) => fail(&e.to_string()),
    }

    let store = store::Handle::start(store);
    let app = Arc::new(App {
        store: store.clone(),
        http: http::Http::new(),
        pictures: picture::Pictures::new(&pictures),
        backups,
        sign_in_tries: sign_in::Tries::default(),
        password_tries: sign_in::Tries::default(),
        address,
    });
    let background = if second {
        Vec::new()
    } else {
        vec![
            tokio::spawn(fetch::run(app.clone())),
            tokio::spawn(backup::run(app.clone())),
            tokio::spawn(picture::run(app.clone())),
        ]
    };
    println!("rundschau {BUILD}: {local}, database {db}, pictures in {pictures}");

    let served = serve(listener, app).await;
    for task in background {
        task.abort();
    }
    // The store finishes the job it has and closes the file.
    store.close();
    if !store.ended().await {
        fail("the store has failed");
    }
    if let Err(e) = served {
        fail(&e.to_string());
    }
}

/// Opens the database. The server that keeps the file first copies it when
/// the schema is about to change. A second server opens it as it is.
fn open_store(db: &str, backups: &backup::Backups, second: bool) -> store::Store {
    let opened = if second {
        store::Store::open_beside(db)
    } else {
        match backups.before_update(store::SCHEMA, now()) {
            Ok(Some(copy)) => println!(
                "rundschau: {db} copied to {} before its schema changes",
                copy.display()
            ),
            Ok(None) => {}
            Err(e) => fail(&format!("cannot copy {db} before its schema changes: {e}")),
        }
        store::Store::open(db)
    };
    opened.unwrap_or_else(|e| fail(&format!("cannot open {db}: {e}")))
}

/// Makes an invitation for the reader and gives the path of its page.
fn invitation(store: &mut store::Store, reader: i64) -> String {
    let token = sign_in::new_token();
    let token_hash = sign_in::token_hash(&token);
    let expires_at = now() + sign_in::INVITATION_LASTS;
    store
        .invite_again(reader, &token_hash, expires_at)
        .unwrap_or_else(|e| fail(&e.to_string()));
    format!("/join/{token}")
}

/// Serves the page and the API until the server is asked to stop or the
/// store fails. The requests in progress then have `LAST_REQUESTS_WITHIN`
/// to finish, and those that take longer are cut.
async fn serve(listener: TcpListener, app: Arc<App>) -> io::Result<()> {
    let store = app.store.clone();
    let (stopping_begins, stopping_began) = oneshot::channel();
    let server = axum::serve(listener, api::router(app)).with_graceful_shutdown(async move {
        tokio::select! {
            _ = asked_to_stop() => {}
            _ = store.ended() => {}
        }
        let _ = stopping_begins.send(());
    });
    let cut_off = async {
        let _ = stopping_began.await;
        tokio::time::sleep(LAST_REQUESTS_WITHIN).await;
    };
    tokio::select! {
        served = server => served,
        () = cut_off => Ok(()),
    }
}

fn fail(message: &str) -> ! {
    eprintln!("rundschau: {message}");
    process::exit(1)
}

/// Ctrl-C in a terminal, or the signal that a service manager sends.
async fn asked_to_stop() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).unwrap();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}
