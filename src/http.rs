//! Asks the sites over HTTP and gives what their addresses answer, and
//! tells which addresses are web links.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, RETRY_AFTER};
use reqwest::{Client, Response, StatusCode, Url, redirect};

use crate::store::Validators;

/// A longer address is not taken.
pub const ADDRESS_BYTES: usize = 2048;
const REDIRECTS: usize = 10;
/// A request that has not finished after this long has failed. Finding a
/// feed and downloading a picture wait less.
const REQUEST_WITHIN: Duration = Duration::from_secs(30);
/// A host that has not taken the connection after this long is not reached.
const CONNECT_WITHIN: Duration = Duration::from_secs(10);
const NOT_PUBLIC: &str = "not a public address";
const NAME_NOT_FOUND: &str = "the name of the site was not found";
/// The hosts towards which this machine looks for its own address on the
/// way out. Any address of the internet would show it, and these are kept
/// for examples and lead to no host.
const PROBE_V4: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const PROBE_V6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);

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
            .timeout(REQUEST_WITHIN)
            .connect_timeout(CONNECT_WITHIN)
            // A proxy would resolve the names itself, past `PublicOnly`.
            .no_proxy()
            .redirect(redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= REDIRECTS {
                    attempt.error("too many redirects")
                } else if public_only && !names_public_host(attempt.url()) {
                    attempt.error(NotPublic)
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
        // `Resolve` asks for the future and for the addresses in boxes.
        Box::pin(async move {
            let public: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await
                .map_err(|_| NAME_NOT_FOUND)?
                .filter(|address| is_public(address.ip()))
                .collect();
            if public.is_empty() {
                return Err(NotPublic.into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

/// The refusal of a host that is not public. The resolver and the redirect
/// policy give it inside an error of reqwest, where `Failure` finds it.
#[derive(Debug)]
struct NotPublic;

impl std::fmt::Display for NotPublic {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(NOT_PUBLIC)
    }
}

impl std::error::Error for NotPublic {}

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
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    // 0.0.0.0/8 stands for this network, and 100.64.0.0/10, from 100.64 to
    // 100.127, is shared by the customers of a provider behind its NAT.
    let this_network = a == 0;
    let shared = a == 100 && (64..=127).contains(&b);
    !(this_network
        || shared
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || is_ours(ip.into(), own_address(PROBE_V4.into())))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(wrapped) = wrapped_v4(ip) {
        return is_public_v4(wrapped);
    }
    !(ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        || is_ours(ip.into(), own_address(PROBE_V6.into())))
}

/// The IPv4 address that an IPv6 address only wraps, and so leads to:
/// mapped, compatible, through NAT64 or through 6to4. The loopback ::1 and
/// the unspecified :: count as compatible, wrapping 0.0.0.1 and 0.0.0.0.
fn wrapped_v4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    match ip.segments() {
        [0, 0, 0, 0, 0, 0 | 0xffff, a, b]
        | [0x64, 0xff9b, 0, 0, 0, 0, a, b]
        | [0x2002, a, b, ..] => Some(Ipv4Addr::from(u32::from(a) << 16 | u32::from(b))),
        _ => None,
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
        let mut cause: &(dyn std::error::Error + 'static) = &e;
        while let Some(deeper) = cause.source() {
            cause = deeper;
        }
        // A host that is not public will not be one at a later try either.
        if cause.is::<NotPublic>() {
            return Failure::gone(NOT_PUBLIC);
        }
        Failure::new(cause.to_string())
    }
}

/// All that the address gives, and the address that gave it: another one
/// than `url` after a redirect. More than `limit` bytes are refused.
pub async fn whole(http: &Http, url: &str, limit: usize) -> Result<(Vec<u8>, Url), Failure> {
    download(http, url, limit, TooLong::Refuse).await
}

/// The same for the first `limit` bytes of what the address gives, or for
/// all of it when it is shorter.
pub async fn beginning(http: &Http, url: &str, limit: usize) -> Result<(Vec<u8>, Url), Failure> {
    download(http, url, limit, TooLong::Cut).await
}

/// What the address gives to a request without validators.
async fn download(
    http: &Http,
    url: &str,
    limit: usize,
    too_long: TooLong,
) -> Result<(Vec<u8>, Url), Failure> {
    match ask(http, url, &Validators::default(), limit, too_long).await? {
        Some(answer) => Ok((answer.body, answer.from)),
        // A site that answers "not modified" to a request without
        // validators has failed.
        None => Err(Failure::new("HTTP 304")),
    }
}

/// What an address has answered.
pub struct Answer {
    pub body: Vec<u8>,
    pub validators: Validators,
    /// The address that gave the body, after the redirects.
    pub from: Url,
}

/// What `ask` does with a body of more than its limit.
pub enum TooLong {
    /// Fails: the body is wanted whole.
    Refuse,
    /// Keeps the beginning, up to the limit.
    Cut,
}

/// The answer of an address, with a body of at most `limit` bytes.
/// `Ok(None)` means that it has not changed since the answer that gave
/// `known`.
pub async fn ask(
    http: &Http,
    url: &str,
    known: &Validators,
    limit: usize,
    too_long: TooLong,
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
    let response = request.send().await?;

    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let status = response.status();
    if status == StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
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
    let body = body_of(response, limit, too_long).await?;
    Ok(Some(Answer {
        body,
        validators,
        from,
    }))
}

/// The body of a response, of at most `limit` bytes.
async fn body_of(
    mut response: Response,
    limit: usize,
    too_long: TooLong,
) -> Result<Vec<u8>, Failure> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            match too_long {
                TooLong::Refuse => return Err(Failure::gone("the answer is too large")),
                TooLong::Cut => {
                    body.extend_from_slice(&chunk[..limit - body.len()]);
                    break;
                }
            }
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The address `href` as a web link, written in full. An address from
/// outside, which a feed, a site or a reader gives, passes here before the
/// server asks it or shows it as a link.
pub fn web_link(href: &str) -> Option<String> {
    let url = Url::parse(href.trim()).ok()?;
    if is_web_link(&url) {
        Some(url.into())
    } else {
        None
    }
}

/// Whether `url` is a web link: an `http` or `https` address of at most
/// `ADDRESS_BYTES`.
pub fn is_web_link(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.as_str().len() <= ADDRESS_BYTES
}

/// The address `href` that is written on `page`, made whole, when it is a
/// web link.
pub fn web_link_on(page: &Url, href: &str) -> Option<String> {
    web_link(page.join(href).ok()?.as_str())
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::HeaderMap;
    use axum::http::header::HOST;
    use axum::response::{IntoResponse, Redirect};
    use axum::routing::get;

    use super::*;
    use crate::fetch::{BODY_LIMIT, Fetched, fetch};
    use crate::testing::{FEED, serve};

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
        for host in [PROBE_V4.into(), PROBE_V6.into()] {
            if let Some(own) = own_address(host) {
                assert!(!is_public(own), "{own}");
            }
        }

        let names = |url: &str| names_public_host(&Url::parse(url).unwrap());
        assert!(names("https://example.org/feed"));
        assert!(!names("http://192.168.0.1/feed"));
        assert!(!names("http://[::1]:4780/feed"));
    }

    #[test]
    fn only_web_links_are_kept() {
        assert_eq!(
            web_link(" https://example.org/a "),
            Some("https://example.org/a".into())
        );
        assert_eq!(web_link("javascript:alert(1)"), None);
        assert_eq!(web_link("/relative"), None);
        assert_eq!(
            web_link(&format!(
                "https://example.org/{}",
                "a".repeat(ADDRESS_BYTES)
            )),
            None
        );
    }

    #[tokio::test]
    async fn an_unchanged_feed_is_not_sent_again() {
        let (http, url) = (Http::local(), format!("{}/moved", site().await));
        let fetched = fetch(&http, &url, &Validators::default()).await;
        let Ok(Fetched::New(feed, validators)) = fetched else {
            panic!("the feed should come");
        };
        assert_eq!(feed.entries[0].headline, "One");
        assert_eq!(validators.etag.as_deref(), Some("\"v1\""));
        let again = fetch(&http, &url, &validators).await;
        assert!(matches!(again, Ok(Fetched::Unchanged)));
    }

    #[tokio::test]
    async fn a_page_is_read_as_far_as_it_is_wanted() {
        let (http, url) = (Http::local(), format!("{}/page", site().await));
        assert_eq!(beginning(&http, &url, 6).await.unwrap().0, b"<html>");
        let whole = beginning(&http, &url, 1000).await.unwrap().0;
        assert!(whole.ends_with(b"</html>"));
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

    #[tokio::test]
    async fn a_refused_address_is_gone_however_it_is_reached() {
        let (http, site) = (Http::new(), site().await);
        let by_number = format!("{site}/feed");
        let by_name = by_number.replace("127.0.0.1", "localhost");
        let at: SocketAddr = site.trim_start_matches("http://").parse().unwrap();
        let named = Http::finding("feeds.example", at);
        let away = format!("http://feeds.example:{}/away", at.port());
        for (http, url) in [(&http, by_number), (&http, by_name), (&named, away)] {
            assert!(failure(http, &url).await.gone, "{url}");
        }
    }
}
