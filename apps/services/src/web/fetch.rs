//! Reading one public page: the checks, the request, and what its answer
//! comes to.
//!
//! A read is one `GET`, with nothing in it that says who asks: no cookie, no
//! credential, no referrer. Each redirect is a new read, with every check made
//! again. What goes wrong is an error that says what; an answer with no text
//! is one too.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{self, HeaderMap, StatusCode, header};
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use http_body_util::{BodyExt, Empty, LengthLimitError, Limited};
use hyper::body::{Body, Incoming};
use hyper::client::conn::http1::{SendRequest, handshake};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Url;

use super::address;
use super::text;

/// The longest page that is read, in bytes as it is sent.
pub(crate) const PAGE_MAX: usize = 2 << 20;

/// The most redirects that are followed.
pub(crate) const REDIRECTS_MAX: usize = 5;

/// The most addresses of one host that are tried.
const ADDRESSES_MAX: usize = 4;

/// How long one address has to take a connection.
const CONNECT_WITHIN: Duration = Duration::from_secs(5);

/// A connection on which HTTP is spoken.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// What a step to the internet gives, later.
pub(crate) type Step<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Why there is no connection to an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotOpened {
    /// Nothing answered there, or not as HTTPS.
    Unreachable,
    /// It showed a certificate that is not valid for the host.
    Untrusted,
}

/// The way to the internet: [`Internet`], or a stub in a test. The checks are
/// not its business; it does one step at a time so that they come between.
pub(crate) trait Way: Send + Sync {
    /// Every address of `host`.
    fn resolve<'a>(&'a self, host: &'a str) -> Step<'a, std::io::Result<Vec<IpAddr>>>;
    /// The address this machine would reach `to` from, if it can. Sends
    /// nothing.
    fn from(&self, to: IpAddr) -> Option<IpAddr>;
    /// Connects to `at`, which was checked, as the server of `host`.
    fn open<'a>(
        &'a self,
        host: &'a str,
        at: IpAddr,
    ) -> Step<'a, Result<Box<dyn Stream>, NotOpened>>;
}

/// The internet itself, over TLS verified against the public roots. It uses no
/// proxy.
pub(crate) struct Internet {
    tls: TlsConnector,
}

impl Internet {
    /// Makes it. Nothing is connected until something is read.
    pub(crate) fn new() -> Result<Self, String> {
        Ok(Internet {
            tls: crate::tls::connector()?,
        })
    }

    async fn connected(&self, host: &str, at: IpAddr) -> Result<Box<dyn Stream>, NotOpened> {
        let name = rustls::pki_types::ServerName::try_from(host.to_owned())
            .map_err(|_| NotOpened::Untrusted)?;
        let tcp = TcpStream::connect(SocketAddr::new(at, 443))
            .await
            .map_err(|_| NotOpened::Unreachable)?;
        match self.tls.connect(name, tcp).await {
            Ok(tls) => Ok(Box::new(tls)),
            Err(e) => {
                let why = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>());
                Err(match why {
                    Some(rustls::Error::InvalidCertificate(_)) => NotOpened::Untrusted,
                    _ => NotOpened::Unreachable,
                })
            }
        }
    }
}

impl Way for Internet {
    fn resolve<'a>(&'a self, host: &'a str) -> Step<'a, std::io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            let found = tokio::net::lookup_host((host, 443)).await?;
            Ok(found.map(|at| at.ip()).collect())
        })
    }

    fn from(&self, to: IpAddr) -> Option<IpAddr> {
        let any = SocketAddr::new(
            match to {
                IpAddr::V4(_) => IpAddr::from([0; 4]),
                IpAddr::V6(_) => IpAddr::from([0; 16]),
            },
            0,
        );
        // Connecting a datagram socket only picks a route and an address.
        let socket = UdpSocket::bind(any).ok()?;
        socket.connect(SocketAddr::new(to, 443)).ok()?;
        socket.local_addr().ok().map(|at| at.ip())
    }

    fn open<'a>(
        &'a self,
        host: &'a str,
        at: IpAddr,
    ) -> Step<'a, Result<Box<dyn Stream>, NotOpened>> {
        Box::pin(async move {
            tokio::time::timeout(CONNECT_WITHIN, self.connected(host, at))
                .await
                .unwrap_or(Err(NotOpened::Unreachable))
        })
    }
}

/// A page that was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Page {
    /// Where it was in the end.
    pub(crate) url: Url,
    /// Its text. Never empty.
    pub(crate) text: String,
}

/// What one request came to.
enum Came {
    Page(String),
    Moved(Url),
}

/// Reads the page at `url`, which may send the read on to another. `may` is
/// asked about every address before anything is done with it. The error is told
/// to the agent.
pub(crate) async fn read(
    way: &dyn Way,
    url: Url,
    may: impl Fn(&Url) -> Result<(), String>,
) -> Result<Page, String> {
    let mut url = address::check(url)?;
    may(&url)?;
    for _ in 0..=REDIRECTS_MAX {
        match request(way, &url).await? {
            Came::Page(text) => return Ok(Page { url, text }),
            Came::Moved(to) => {
                // `to` is not repeated if it is refused: it is the page's word.
                url = address::check(to)
                    .and_then(|to| may(&to).map(|()| to))
                    .map_err(|why| format!("{url} sends the reader on to another page. {why}"))?;
            }
        }
    }
    Err(format!(
        "The page sends the reader on more than {REDIRECTS_MAX} times."
    ))
}

/// The addresses of `host` that may be connected to: all of them, or none.
async fn checked(way: &dyn Way, host: &str) -> Result<Vec<IpAddr>, String> {
    let found = way.resolve(host).await.unwrap_or_default();
    if found.is_empty() {
        return Err(format!(
            "{host} could not be looked up. Check the name, or try again."
        ));
    }
    let near = |ip| way.from(ip).is_some_and(|ours| address::is_near(ip, ours));
    if found.iter().any(|ip| !address::is_public(*ip) || near(*ip)) {
        return Err(format!(
            "{host} leads to a private or local address. Only public pages can be read."
        ));
    }
    Ok(found)
}

/// An answer whose body is still to be read.
pub(super) struct Sent<B> {
    pub(super) head: http::response::Parts,
    body: Incoming,
    /// The connection ends with it.
    _sender: SendRequest<B>,
}

/// Sends `asked` to `host`, each of whose addresses is checked first. A
/// redirect is an answer like any other here.
pub(super) async fn send<B>(
    way: &dyn Way,
    host: &str,
    asked: http::Request<B>,
) -> Result<Sent<B>, String>
where
    B: Body<Data = Bytes, Error = std::convert::Infallible> + Send + 'static,
{
    let mut stream = Err(NotOpened::Unreachable);
    for at in checked(way, host).await?.into_iter().take(ADDRESSES_MAX) {
        stream = way.open(host, at).await;
        if stream.is_ok() {
            break;
        }
    }
    let stream = stream.map_err(|why| match why {
        NotOpened::Unreachable => format!("{host} could not be reached over HTTPS."),
        NotOpened::Untrusted => format!("The certificate that {host} shows is not valid."),
    })?;
    let broke = |_| broken_off(host);
    let (mut sender, connection) = handshake(TokioIo::new(stream)).await.map_err(broke)?;
    // It ends with `sender`, also if this future is dropped. What goes wrong
    // on it is what the request below fails with.
    tokio::spawn(connection);
    let (head, body) = sender
        .send_request(asked)
        .await
        .map_err(broke)?
        .into_parts();
    Ok(Sent {
        head,
        body,
        _sender: sender,
    })
}

fn broken_off(host: &str) -> String {
    format!("{host} ended the connection without a whole answer.")
}

/// All of the body of `sent`, which came from `host`. `what` names it if it is
/// too large.
pub(super) async fn whole<B>(host: &str, what: &str, sent: Sent<B>) -> Result<Bytes, String> {
    let Sent { body, _sender, .. } = sent;
    match Limited::new(body, PAGE_MAX).collect().await {
        Ok(body) => Ok(body.to_bytes()),
        Err(e) if e.is::<LengthLimitError>() => {
            Err(format!("{what} is larger than {} MiB.", PAGE_MAX >> 20))
        }
        Err(_) => Err(broken_off(host)),
    }
}

/// Asks for the page at `url`, which was checked as it is written.
async fn request(way: &dyn Way, url: &Url) -> Result<Came, String> {
    let host = url.host_str().unwrap_or_default();
    let asked = http::Request::get(&url[url::Position::BeforePath..])
        .header(header::HOST, host)
        .header(header::USER_AGENT, "mitzo-services")
        .header(
            header::ACCEPT,
            "text/html, text/markdown, text/plain, application/json;q=0.9, */*;q=0.1",
        )
        .header(header::ACCEPT_ENCODING, "identity")
        .body(Empty::<Bytes>::new())
        .map_err(|_| "The URL has a character that cannot be asked for.".to_owned())?;
    let sent = send(way, host, asked).await?;
    let head = &sent.head;
    if let Some(to) = moved(url, head.status, &head.headers)? {
        return Ok(Came::Moved(to));
    }
    if !head.status.is_success() {
        return Err(refusal(host, head.status));
    }
    let form = Form::of(host, &head.headers)?;
    let body = whole(host, "The page", sent).await?;
    let text = text_of(form, body, url.clone()).await?;
    if text.trim().is_empty() {
        return Err(format!(
            "The page at {url} has no text. It may be one that only shows with its scripts run, \
             which this tool does not do."
        ));
    }
    Ok(Came::Page(text))
}

/// Sets its flag when it is dropped.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The text of `body`. It is worked out on a thread of its own: a page may be
/// made to take long, and nothing else is to wait for it. If this future is
/// dropped, as when the read is given up, that ends soon too.
async fn text_of(form: Form, body: Bytes, url: Url) -> Result<String, String> {
    let stop = StopOnDrop(Arc::new(AtomicBool::new(false)));
    let stopped = Arc::clone(&stop.0);
    tokio::task::spawn_blocking(move || form.text(&body, &url, &stopped))
        .await
        .map_err(|_| "This tool failed on the page's text.".to_owned())
}

/// Where the answer sends the reader, if it does.
fn moved(url: &Url, status: StatusCode, headers: &HeaderMap) -> Result<Option<Url>, String> {
    if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        return Ok(None);
    }
    headers
        .get(header::LOCATION)
        .and_then(|to| std::str::from_utf8(to.as_bytes()).ok())
        .and_then(|to| url.join(to).ok())
        .map(Some)
        .ok_or_else(|| format!("{url} sends the reader on, and does not say where to."))
}

/// What the agent is told of an answer that is no page.
fn refusal(host: &str, status: StatusCode) -> String {
    let hint = match status.as_u16() {
        401 | 403 | 407 => " It may need signing in, which this tool cannot do.",
        404 | 410 => " There is no such page.",
        429 => " It wants fewer requests: wait before the next one.",
        500..=599 => " The fault is the site's: try again later.",
        _ => "",
    };
    format!("{host} answered with HTTP status {status}.{hint}")
}

/// How a page's bytes are read as text.
struct Form {
    html: bool,
    encoding: Option<&'static Encoding>,
}

impl Form {
    /// Reads it from the answer's headers.
    fn of(host: &str, headers: &HeaderMap) -> Result<Self, String> {
        let header = |name| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
        };
        let coding = header(header::CONTENT_ENCODING);
        if !matches!(coding, "" | "identity") {
            return Err(format!(
                "{host} sent the page compressed, which this tool does not read."
            ));
        }
        let declared = header(header::CONTENT_TYPE).to_ascii_lowercase();
        let mut parts = declared.split(';').map(str::trim);
        let kind = parts.next().unwrap_or("");
        let is_text = kind.starts_with("text/")
            || kind.ends_with("+json")
            || kind.ends_with("+xml")
            || matches!(
                kind,
                "application/json" | "application/xml" | "application/yaml" | "application/toml"
            );
        if !is_text {
            // At most this much of what the site says.
            let kind: String = kind.chars().take(80).collect();
            return Err(format!("The page is no text: its type is {kind:?}."));
        }
        let charset = parts.find_map(|p| p.strip_prefix("charset="));
        Ok(Form {
            html: matches!(kind, "text/html" | "application/xhtml+xml"),
            encoding: charset.and_then(|c| Encoding::for_label(c.trim_matches('"').as_bytes())),
        })
    }

    /// The text of `body`, which was read from `url`. Once `stop` is set it
    /// ends soon, with only a part.
    fn text(&self, body: &[u8], url: &Url, stop: &AtomicBool) -> String {
        let encoding = self
            .encoding
            .or_else(|| self.html.then(|| declared_in(body)).flatten())
            .unwrap_or(match std::str::from_utf8(body) {
                Ok(_) => UTF_8,
                Err(_) => WINDOWS_1252,
            });
        // A byte-order mark in `body` goes before both.
        let (decoded, _, _) = encoding.decode(body);
        let text = if self.html {
            text::of_html(&decoded, url, stop)
        } else {
            decoded.into_owned()
        };
        text.replace(|c: char| c.is_control() && !matches!(c, '\n' | '\t'), "")
    }
}

/// The encoding that an HTML document names near its start.
fn declared_in(body: &[u8]) -> Option<&'static Encoding> {
    let start = String::from_utf8_lossy(&body[..body.len().min(1024)]).to_ascii_lowercase();
    let (_, rest) = start.split_once("charset=")?;
    let label = rest.trim_start_matches(['"', '\'']);
    let end = label.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'));
    let named = Encoding::for_label(&label.as_bytes()[..end.unwrap_or(label.len())])?;
    // As the HTML standard has it: this was read as ASCII, so it is not UTF-16.
    Some(if named.is_ascii_compatible() {
        named
    } else {
        UTF_8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one step of [`Internet`]'s that needs no internet.
    #[test]
    fn this_machine_knows_where_it_would_reach_an_address_from() {
        let internet = Internet::new().expect("tls");
        let here = IpAddr::from([127, 0, 0, 1]);
        assert_eq!(internet.from(here), Some(here));
    }
}
