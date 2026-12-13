//! Fetches the feeds that the readers have as sources.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, RETRY_AFTER};
use reqwest::{Client, StatusCode, Url, redirect};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::feed::{self, Feed};
use crate::store::{self, Due, Validators};
use crate::{App, now};

/// Seconds between two rounds of a healthy feed.
pub const INTERVAL: i64 = 20 * 60;
/// A failing feed is asked less and less often, up to this many seconds apart.
const LONGEST_PAUSE: i64 = 12 * 60 * 60;
pub const BODY_LIMIT: usize = 10 * 1024 * 1024;
const AT_ONCE: usize = 6;
/// The fetcher looks this often for feeds that are due.
const ROUND_EVERY: Duration = Duration::from_secs(30);
const REDIRECTS: usize = 10;
const NOT_PUBLIC: &str = "not a public address";
const NAME_NOT_FOUND: &str = "the name of the site was not found";

/// The client that asks the sites. A feed address comes from outside, so
/// it asks only hosts of the public internet: nothing on the machine of the
/// server or in its local network.
pub struct Http {
    client: Client,
    public_only: bool,
}

impl Http {
    pub fn new() -> Http {
        Http::with(true, Client::builder())
    }

    /// A client for tests, whose sites run on this machine.
    #[cfg(test)]
    pub fn local() -> Http {
        Http::with(false, Client::builder())
    }

    /// A guarded client for tests that finds the site `name` at `at`, on
    /// this machine, past `PublicOnly`.
    #[cfg(test)]
    fn finding(name: &str, at: SocketAddr) -> Http {
        Http::with(true, Client::builder().resolve(name, at))
    }

    fn with(public_only: bool, builder: reqwest::ClientBuilder) -> Http {
        let mut builder = builder
            .user_agent(concat!(
                "rundschau/",
                env!("CARGO_PKG_VERSION"),
                " (personal feed reader)"
            ))
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            // A proxy would resolve the names itself, past `PublicOnly`.
            .no_proxy()
            .redirect(redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= REDIRECTS {
                    attempt.error("too many redirects")
                } else if public_only && !names_public_host(attempt.url()) {
                    attempt.error(NOT_PUBLIC)
                } else {
                    attempt.follow()
                }
            }));
        if public_only {
            builder = builder.dns_resolver(PublicOnly);
        }
        Http {
            client: builder.build().unwrap(),
            public_only,
        }
    }
}

/// Resolves a host name to its public addresses only.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let public: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await
                .map_err(|_| NAME_NOT_FOUND)?
                .filter(|address| is_public(address.ip()))
                .collect();
            if public.is_empty() {
                return Err(NOT_PUBLIC.into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

/// False for an address written as a number that is not public. A host
/// name passes here and is judged by `PublicOnly` when it is resolved.
fn names_public_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => is_public(ip.into()),
        Some(url::Host::Ipv6(ip)) => is_public(ip.into()),
        Some(url::Host::Domain(_)) => true,
        None => false,
    }
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            let shared = a == 100 && b & 0xc0 == 64;
            !(a == 0
                || shared
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip.is_documentation()
                || is_ours(ip.into(), own_address(Ipv4Addr::new(192, 0, 2, 1).into())))
        }
        IpAddr::V6(ip) => {
            // An address that only wraps an IPv4 address leads where that
            // one leads: mapped, compatible, through NAT64 or through 6to4.
            let wrapped = match ip.segments() {
                [0, 0, 0, 0, 0, 0 | 0xffff, a, b]
                | [0x64, 0xff9b, 0, 0, 0, 0, a, b]
                | [0x2002, a, b, ..] => Some((a, b)),
                _ => None,
            };
            match wrapped {
                Some((a, b)) => is_public(Ipv4Addr::from(u32::from(a) << 16 | u32::from(b)).into()),
                None => {
                    let own = own_address(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into());
                    !(ip.is_multicast()
                        || ip.is_unique_local()
                        || ip.is_unicast_link_local()
                        || is_ours(ip.into(), own))
                }
            }
        }
    }
}

/// The address from which this machine would reach `host`, if it has a way
/// there. Connecting a UDP socket sends nothing: it only chooses the way.
fn own_address(host: IpAddr) -> Option<IpAddr> {
    let any: IpAddr = match host {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect((host, 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Whether `ip` is this machine, whose address towards the internet is
/// `own`. With IPv6 the machines beside it count as well: they share the
/// first half of the address, and a request from here reaches them past the
/// router that shields them from the internet.
fn is_ours(ip: IpAddr, own: Option<IpAddr>) -> bool {
    match (ip, own) {
        (IpAddr::V4(ip), Some(IpAddr::V4(own))) => ip == own,
        (IpAddr::V6(ip), Some(IpAddr::V6(own))) => ip.segments()[..4] == own.segments()[..4],
        _ => false,
    }
}

#[derive(Debug)]
pub struct Failure {
    pub message: String,
    /// The pause that the site asked for, in seconds.
    pub retry_after: Option<i64>,
    /// Whether the address will give nothing at a later try either.
    pub gone: bool,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Failure {
        Failure {
            message: message.into(),
            retry_after: None,
            gone: false,
        }
    }

    fn gone(message: impl Into<String>) -> Failure {
        Failure {
            gone: true,
            ..Failure::new(message)
        }
    }
}

impl From<reqwest::Error> for Failure {
    fn from(e: reqwest::Error) -> Failure {
        if e.is_timeout() {
            return Failure::new("timed out");
        }
        // The first error says only that the request failed. The last one
        // in the chain says why.
        let mut cause: &dyn std::error::Error = &e;
        while let Some(deeper) = cause.source() {
            cause = deeper;
        }
        Failure::new(cause.to_string())
    }
}

/// Downloads and parses a feed. `Ok(None)` means that it has not changed
/// since the answer that gave `known`.
pub async fn fetch(
    http: &Http,
    url: &str,
    known: &Validators,
) -> Result<Option<(Feed, Validators)>, Failure> {
    let Some(answer) = ask(http, url, known, BODY_LIMIT, true).await? else {
        return Ok(None);
    };
    // Parsing takes its time on a large feed and has its own thread for it.
    let feed = tokio::task::spawn_blocking(move || feed::parse(&answer.body, answer.from.as_str()))
        .await
        .map_err(|_| Failure::new("the feed broke the parser"))?
        .map_err(Failure::new)?;
    Ok(Some((feed, answer.validators)))
}

/// Downloads what the address gives, up to `limit` bytes.
pub async fn download(http: &Http, url: &str, limit: usize) -> Result<Vec<u8>, Failure> {
    Ok(followed(http, url, limit).await?.0)
}

/// Downloads what the address gives, up to `limit` bytes, and tells the
/// address that gave it: another one than `url` after a redirect.
pub async fn followed(http: &Http, url: &str, limit: usize) -> Result<(Vec<u8>, Url), Failure> {
    match ask(http, url, &Validators::default(), limit, true).await? {
        Some(answer) => Ok((answer.body, answer.from)),
        None => Err(Failure::new("HTTP 304")),
    }
}

/// The same for the first `limit` bytes of what the address gives, or for
/// all of it when it is shorter.
pub async fn beginning(http: &Http, url: &str, limit: usize) -> Result<(Vec<u8>, Url), Failure> {
    match ask(http, url, &Validators::default(), limit, false).await? {
        Some(answer) => Ok((answer.body, answer.from)),
        None => Err(Failure::new("HTTP 304")),
    }
}

/// What an address has answered.
struct Answer {
    body: Vec<u8>,
    validators: Validators,
    /// The address that gave the body, after the redirects.
    from: Url,
}

/// The answer of an address. `Ok(None)` means that it has not changed since
/// the answer that gave `known`. A body of more than `limit` bytes is
/// refused when it is wanted `whole`, and else cut there.
async fn ask(
    http: &Http,
    url: &str,
    known: &Validators,
    limit: usize,
    whole: bool,
) -> Result<Option<Answer>, Failure> {
    let address = Url::parse(url).map_err(|_| Failure::gone("not an address"))?;
    if http.public_only && !names_public_host(&address) {
        return Err(Failure::gone(NOT_PUBLIC));
    }
    let mut request = http.client.get(address);
    if let Some(etag) = &known.etag {
        request = request.header(IF_NONE_MATCH, etag);
    }
    if let Some(date) = &known.last_modified {
        request = request.header(IF_MODIFIED_SINCE, date);
    }
    let mut response = request.send().await?;

    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    if response.status() == StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
    let status = response.status();
    if !status.is_success() {
        let asks_to_wait = [StatusCode::REQUEST_TIMEOUT, StatusCode::TOO_MANY_REQUESTS];
        return Err(Failure {
            message: format!("HTTP {}", status.as_u16()),
            retry_after: header(RETRY_AFTER).and_then(|s| s.parse().ok()),
            gone: status.is_client_error() && !asks_to_wait.contains(&status),
        });
    }
    let validators = Validators {
        etag: header(ETAG),
        last_modified: header(LAST_MODIFIED),
    };
    let from = response.url().clone();

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            if whole {
                return Err(Failure::gone("the answer is too large"));
            }
            body.extend_from_slice(&chunk[..limit - body.len()]);
            break;
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(Answer {
        body,
        validators,
        from,
    }))
}

/// Runs until the store stops: fetches every feed that is due.
pub async fn run(app: Arc<App>) {
    let turns = Arc::new(Semaphore::new(AT_ONCE));
    loop {
        let now = now();
        let due = match app.store.run(move |store| store.due(now)).await {
            Ok(due) => due,
            Err(store::Error::Stopped) => return,
            Err(e) => {
                eprintln!("fetcher: {e}");
                Vec::new()
            }
        };
        let mut round = JoinSet::new();
        for feed in due {
            let (app, turns) = (app.clone(), turns.clone());
            round.spawn(async move {
                let _turn = turns.acquire().await;
                refresh(&app, feed).await;
            });
        }
        while round.join_next().await.is_some() {}
        tokio::time::sleep(ROUND_EVERY).await;
    }
}

async fn refresh(app: &App, feed: Due) {
    let result = fetch(&app.http, &feed.feed_url, &feed.validators).await;
    let (id, now) = (feed.id, now());
    let recorded = app.store.run(move |store| {
        let failure = match result {
            Ok(news) => {
                let news = news.as_ref().map(|(feed, validators)| (feed, validators));
                match store.fetched(id, news, now + INTERVAL, now) {
                    Ok(()) => return Ok(()),
                    // Recorded as a failed round: the feed then waits its
                    // pause and is not asked again in the next round.
                    Err(e) => Failure::new(format!("the feed could not be saved: {e}")),
                }
            }
            Err(failure) => failure,
        };
        let pause = pause_after(store.failures(id)? + 1, failure.retry_after);
        store.fetch_failed(id, &failure.message, now + pause, now)
    });
    if let Err(e) = recorded.await {
        eprintln!("fetcher: {}: {e}", feed.feed_url);
    }
}

/// The pause doubles with every failed round, and a longer pause that the
/// site asked for is respected.
fn pause_after(failures: i64, retry_after: Option<i64>) -> i64 {
    let doubled = INTERVAL << failures.clamp(1, 10);
    doubled.max(retry_after.unwrap_or(0)).min(LONGEST_PAUSE)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use axum::Router;
    use axum::http::HeaderMap;
    use axum::http::header::HOST;
    use axum::response::{IntoResponse, Redirect};
    use axum::routing::get;

    use super::*;
    use crate::testing::{self, FEED, no_pictures, serve};
    use crate::{opml, words};

    async fn site() -> String {
        let feed = |headers: HeaderMap| async move {
            if headers.get(IF_NONE_MATCH).is_some_and(|v| v == "\"v1\"") {
                StatusCode::NOT_MODIFIED.into_response()
            } else {
                ([(ETAG, "\"v1\"")], FEED).into_response()
            }
        };
        serve(
            Router::new()
                .route("/feed", get(feed))
                .route("/moved", get(|| async { Redirect::temporary("/feed") }))
                // Sends the request on to the same server by the address of
                // this machine.
                .route(
                    "/away",
                    get(|headers: HeaderMap| async move {
                        let host = headers[HOST].to_str().unwrap();
                        let port = host.rsplit(':').next().unwrap();
                        Redirect::temporary(&format!("http://127.0.0.1:{port}/feed"))
                    }),
                )
                .route(
                    "/page",
                    get(|| async { "<html><body>No feed here</body></html>" }),
                )
                .route("/huge", get(|| async { vec![b' '; BODY_LIMIT + 1] }))
                .route(
                    "/busy",
                    get(|| async { (StatusCode::SERVICE_UNAVAILABLE, [(RETRY_AFTER, "7200")]) }),
                ),
        )
        .await
    }

    async fn failure(http: &Http, url: &str) -> Failure {
        fetch(http, url, &Validators::default())
            .await
            .err()
            .expect("the fetch should fail")
    }

    #[test]
    fn pause_grows_and_stops_growing() {
        assert_eq!(pause_after(1, None), 2 * INTERVAL);
        assert_eq!(pause_after(3, None), 8 * INTERVAL);
        assert_eq!(pause_after(40, None), LONGEST_PAUSE);
        assert_eq!(pause_after(1, Some(3 * 60 * 60)), 3 * 60 * 60);
        assert_eq!(pause_after(1, Some(10)), 2 * INTERVAL);
    }

    #[test]
    fn only_addresses_of_the_internet_are_public() {
        let public = |ip: &str| is_public(ip.parse().unwrap());
        for ip in [
            "93.184.215.14",
            "2606:2800:21f:cb07:6820:80da:af6b:8b2c",
            "64:ff9b::5db8:d70e",
        ] {
            assert!(public(ip), "{ip}");
        }
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.0.96",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.0.1",
            "::192.168.0.1",
            "64:ff9b::7f00:1",
            "2002:c0a8:1::1",
        ] {
            assert!(!public(ip), "{ip}");
        }
        let ours = |ip: &str, own: &str| is_ours(ip.parse().unwrap(), own.parse().ok());
        assert!(ours("203.0.113.7", "203.0.113.7"));
        assert!(!ours("203.0.113.8", "203.0.113.7"));
        assert!(ours("2001:db8:1:2:aaaa::1", "2001:db8:1:2:bbbb::2"));
        assert!(!ours("2001:db8:1:3::1", "2001:db8:1:2::1"));
        assert!(!ours("203.0.113.7", "no address"));
        for host in ["192.0.2.1", "2001:db8::1"] {
            if let Some(own) = own_address(host.parse().unwrap()) {
                assert!(!is_public(own), "{own}");
            }
        }

        let names = |url: &str| names_public_host(&Url::parse(url).unwrap());
        assert!(names("https://example.org/feed"));
        assert!(!names("http://192.168.0.1/feed"));
        assert!(!names("http://[::1]:4780/feed"));
    }

    #[tokio::test]
    async fn an_unchanged_feed_is_not_sent_again() {
        let (http, url) = (Http::local(), format!("{}/moved", site().await));
        let (feed, validators) = fetch(&http, &url, &Validators::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(feed.entries[0].headline, "One");
        assert_eq!(validators.etag.as_deref(), Some("\"v1\""));
        assert!(fetch(&http, &url, &validators).await.unwrap().is_none());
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
        let (feed, _) = fetch(&Http::local(), &url, &Validators::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(feed.entries[0].link, Some(format!("{site}/blog/post.html")));
    }

    #[tokio::test]
    async fn a_page_is_read_as_far_as_it_is_wanted() {
        let (http, url) = (Http::local(), format!("{}/page", site().await));
        assert_eq!(beginning(&http, &url, 6).await.unwrap().0, b"<html>");
        let whole = beginning(&http, &url, 1000).await.unwrap().0;
        assert!(whole.ends_with(b"</html>"));
    }

    #[tokio::test]
    async fn a_round_brings_the_news_of_a_feed_and_a_failed_one_is_put_off() {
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
        let all = store::View {
            folder: None,
            tag: None,
        };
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

    #[tokio::test]
    async fn a_failure_says_what_went_wrong() {
        let (http, site) = (Http::local(), site().await);
        assert!(
            failure(&http, &format!("{site}/page"))
                .await
                .message
                .starts_with("not a feed")
        );
        assert_eq!(
            failure(&http, &format!("{site}/huge")).await.message,
            "the answer is too large"
        );
        let busy = failure(&http, &format!("{site}/busy")).await;
        assert_eq!(busy.message, "HTTP 503");
        assert_eq!(busy.retry_after, Some(7200));
        assert_eq!(
            failure(&http, &format!("{site}/nothing")).await.message,
            "HTTP 404"
        );
    }

    #[tokio::test]
    async fn this_machine_is_not_asked() {
        let (http, site) = (Http::new(), site().await);
        assert_eq!(
            failure(&http, &format!("{site}/feed")).await.message,
            NOT_PUBLIC
        );
        let by_name = site.replace("127.0.0.1", "localhost");
        assert_eq!(
            failure(&http, &format!("{by_name}/feed")).await.message,
            NOT_PUBLIC
        );
        // A public site may send the request on to this machine.
        let at: SocketAddr = site.trim_start_matches("http://").parse().unwrap();
        let named = Http::finding("feeds.example", at);
        let away = format!("http://feeds.example:{}/away", at.port());
        assert_eq!(failure(&named, &away).await.message, NOT_PUBLIC);
        // No site has a name that ends in ".invalid".
        assert_eq!(
            failure(&http, "http://rundschau.invalid/feed")
                .await
                .message,
            NAME_NOT_FOUND
        );
    }
}
