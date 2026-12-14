mod address;
mod api;
mod backup;
mod feed;
mod fetch;
mod find;
mod opml;
mod picture;
mod sign_in;
mod store;
#[cfg(test)]
mod testing;
mod text;
mod words;

use std::future::IntoFuture;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{env, process};

use tokio::sync::oneshot;

/// How long the requests in progress have to finish when the server stops.
const LAST_REQUESTS: Duration = Duration::from_secs(10);

/// The version and the commit that the program is built from, as `build.rs`
/// names them: "0.1.0 · 4431714", with a "+" after a commit whose files had
/// changes.
const BUILD: &str = env!("RUNDSCHAU_BUILD");

pub struct App {
    pub store: store::Handle,
    pub http: fetch::Http,
    pub pictures: picture::Pictures,
    pub backups: Arc<backup::Backups>,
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

#[tokio::main]
async fn main() {
    let db = env::var("RUNDSCHAU_DB").unwrap_or_else(|_| "rundschau.db".into());
    let listen = env::var("RUNDSCHAU_LISTEN").unwrap_or_else(|_| "0.0.0.0:4780".into());
    let pictures = env::var("RUNDSCHAU_PICTURES").unwrap_or_else(|_| format!("{db}.pictures"));
    let address = env::var("RUNDSCHAU_ADDRESS").ok().map(|text| {
        address::Address::parse(&text).unwrap_or_else(|e| fail(&format!("RUNDSCHAU_ADDRESS: {e}")))
    });
    // A second server, such as one that tries the next version, leaves the
    // file as it is, and the work that nobody asks for to the server that
    // keeps it.
    let second = env::var_os("RUNDSCHAU_SECOND").is_some();
    let mut words = env::args().skip(1);
    let relinked = match (words.next().as_deref(), words.next()) {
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
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .unwrap_or_else(|e| fail(&format!("cannot listen on {listen}: {e}")));
    let local = match listener.local_addr() {
        Ok(at) if at.ip().is_unspecified() => format!("http://localhost:{}", at.port()),
        _ => format!("http://{listen}"),
    };
    // The links that the server prints lead to it from where the readers are.
    let site = address.as_ref().map_or(local.clone(), |a| a.origin.clone());
    let backups = backup::Backups::new(&db, format!("{db}.backups"));
    let opened = if second {
        store::Store::open_beside(&db)
    } else {
        match backups.before_update(store::SCHEMA, now()) {
            Ok(Some(copy)) => println!(
                "rundschau: {db} copied to {} before its schema changes",
                copy.display()
            ),
            Ok(None) => {}
            Err(e) => fail(&format!("cannot copy {db} before its schema changes: {e}")),
        }
        store::Store::open(&db)
    };
    let mut store = opened.unwrap_or_else(|e| fail(&format!("cannot open {db}: {e}")));

    // With the address taken, the server is not running and the file has one writer.
    if let Some(name) = relinked {
        let reader = store.reader_named(&name);
        let Some(reader) = reader.unwrap_or_else(|e| fail(&e.to_string())) else {
            fail(&format!("no reader is named {name}"));
        };
        let link = invitation(&mut store, reader);
        println!("{name} chooses a new password at {site}{link}");
        return;
    }
    let to_come = store.owner_to_come();
    if let Some(owner) = to_come.unwrap_or_else(|e| fail(&e.to_string())) {
        let link = invitation(&mut store, owner);
        println!("rundschau: the owner chooses a name and a password at {site}{link}");
    }

    let store = store::Handle::start(store);
    let app = Arc::new(App {
        store: store.clone(),
        http: fetch::Http::new(),
        pictures: picture::Pictures::new(&pictures),
        backups: Arc::new(backups),
        sign_in_tries: sign_in::Tries::default(),
        password_tries: sign_in::Tries::default(),
        address,
    });
    let work = if second {
        Vec::new()
    } else {
        vec![
            tokio::spawn(fetch::run(app.clone())),
            tokio::spawn(backup::run(app.clone())),
            tokio::spawn(picture::run(app.clone())),
        ]
    };
    println!("rundschau {BUILD}: {local}, database {db}, pictures in {pictures}");

    // The server stops when it is asked to, and when the store has failed.
    let (stopping, stopped) = oneshot::channel();
    let ending = store.clone();
    let server = axum::serve(listener, api::router(app)).with_graceful_shutdown(async move {
        tokio::select! {
            _ = asked_to_stop() => {}
            _ = ending.ended() => {}
        }
        let _ = stopping.send(());
    });
    let served = tokio::select! {
        served = server.into_future() => served,
        // Requests in progress may finish. A connection that takes longer is cut.
        _ = async { let _ = stopped.await; tokio::time::sleep(LAST_REQUESTS).await } => Ok(()),
    };

    // The store finishes the job it has and closes the file.
    for job in work {
        job.abort();
    }
    store.close();
    if !store.ended().await {
        fail("the store has failed");
    }
    if let Err(e) = served {
        fail(&e.to_string());
    }
}

/// Makes an invitation for the reader and gives the path of its page.
fn invitation(store: &mut store::Store, reader: i64) -> String {
    let token = sign_in::new_token();
    let until = now() + sign_in::INVITATION_LASTS;
    store
        .invite_again(reader, &sign_in::token_hash(&token), until)
        .unwrap_or_else(|e| fail(&e.to_string()));
    format!("/join/{token}")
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
