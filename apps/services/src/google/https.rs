//! Google over HTTPS. One connection for each request.

use axum::body::Bytes;
use axum::http::{self, HeaderValue, header};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use super::client::{Answer, Answering, NoAnswer, Request, Transport};

/// Where a sign-in is renewed.
const SIGN_IN_HOST: &str = "oauth2.googleapis.com";

/// The longest answer that is read, in bytes.
pub(crate) const ANSWER_MAX: usize = 16 << 20;

/// Google's hosts, over TLS and verified against the public roots. It uses no
/// proxy, and follows no redirect. How long a request may take is its caller's
/// to say.
#[derive(Clone)]
pub struct Https {
    tls: tokio_rustls::TlsConnector,
}

impl std::fmt::Debug for Https {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Https").finish_non_exhaustive()
    }
}

impl Https {
    /// Makes the transport. Nothing is connected until something is sent.
    pub fn new() -> Result<Self, String> {
        let tls = crate::tls::connector().map_err(|e| format!("google {e}"))?;
        Ok(Https { tls })
    }
}

impl Request {
    fn host(&self) -> &'static str {
        match self {
            Request::Get { host, .. } => host,
            Request::Renew { .. } => SIGN_IN_HOST,
        }
    }
}

impl Transport for Https {
    fn send<'a>(&'a self, request: &'a Request) -> Answering<'a> {
        Box::pin(async move {
            let host = request.host();
            let lost = |what: &str, e: &dyn std::fmt::Display| {
                NoAnswer::Unreachable(format!("{what} {host}: {e}"))
            };
            let tcp = TcpStream::connect((host, 443))
                .await
                .map_err(|e| lost("connect to", &e))?;
            let name =
                rustls::pki_types::ServerName::try_from(host).map_err(|e| lost("the name", &e))?;
            let tls = self
                .tls
                .connect(name, tcp)
                .await
                .map_err(|e| lost("tls with", &e))?;
            exchange(tls, request).await
        })
    }
}

/// One request and its answer over `io`, which is used for nothing else.
pub(crate) async fn exchange<T>(io: T, request: &Request) -> Result<Answer, NoAnswer>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let host = request.host();
    let lost = |what: &str, e: &dyn std::fmt::Display| {
        NoAnswer::Unreachable(format!("{what} {host}: {e}"))
    };
    let asked = http::Request::builder()
        .header(header::HOST, host)
        .header(header::USER_AGENT, "mitzo-services")
        .header(header::ACCEPT_ENCODING, "identity");
    let asked = match request {
        Request::Get { path, token, .. } => {
            let mut bearer = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| lost("ask", &"the token has a character that no token has"))?;
            bearer.set_sensitive(true);
            asked
                .method(http::Method::GET)
                .uri(path)
                .header(header::AUTHORIZATION, bearer)
                .body(Full::default())
        }
        Request::Renew { form } => asked
            .method(http::Method::POST)
            .uri("/token")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Full::new(Bytes::from(form.clone()))),
    }
    .map_err(|e| lost("make a request for", &e))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| lost("http with", &e))?;
    // It ends with `sender`, also if this future is dropped. What goes wrong
    // on it is what the request below fails with.
    tokio::spawn(connection);
    let (head, body) = sender
        .send_request(asked)
        .await
        .map_err(|e| lost("ask", &e))?
        .into_parts();
    let body = Limited::new(body, ANSWER_MAX)
        .collect()
        .await
        .map_err(|e| match e.downcast_ref::<LengthLimitError>() {
            Some(_) => NoAnswer::TooLarge,
            None => lost("read the answer of", &e),
        })?
        .to_bytes();
    Ok(Answer {
        status: head.status.as_u16(),
        body,
    })
}
