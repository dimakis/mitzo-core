//! Renewing a sign-in at Google. It is the one request this process makes of
//! Google itself: `gws` makes the others.

use axum::body::Bytes;
use axum::http::{self, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use super::sign_in::{Renewed, Renewing, Renews};

/// Where a sign-in is renewed.
const HOST: &str = "oauth2.googleapis.com";

/// The longest answer that is read, in bytes.
const ANSWER_MAX: usize = 64 << 10;

/// Google's sign-in host, over TLS and verified against the public roots. It
/// uses no proxy and follows no redirect.
#[derive(Clone)]
pub struct Https {
    tls: tokio_rustls::TlsConnector,
}

impl Https {
    /// Nothing is connected until something is sent.
    pub(crate) fn new() -> Result<Self, String> {
        let tls = crate::tls::connector().map_err(|e| format!("gws {e}"))?;
        Ok(Https { tls })
    }
}

impl Renews for Https {
    fn renew(&self, form: String) -> Renewing<'_> {
        Box::pin(async move {
            let tcp = TcpStream::connect((HOST, 443))
                .await
                .map_err(|e| format!("connect to {HOST}: {e}"))?;
            let name = rustls::pki_types::ServerName::try_from(HOST)
                .map_err(|e| format!("the name {HOST}: {e}"))?;
            let tls = self
                .tls
                .connect(name, tcp)
                .await
                .map_err(|e| format!("tls with {HOST}: {e}"))?;
            exchange(tls, form).await
        })
    }
}

/// Sends `form` over `io`, which is used for nothing else, and reads the
/// answer. An error has nothing of either in it.
pub(crate) async fn exchange<T>(io: T, form: String) -> Result<Renewed, String>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let lost = |e: &dyn std::fmt::Display| format!("ask {HOST}: {e}");
    let request = http::Request::builder()
        .method(http::Method::POST)
        .uri("/token")
        .header(header::HOST, HOST)
        .header(header::USER_AGENT, "mitzo-services")
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Full::new(Bytes::from(form)))
        .map_err(|e| lost(&e))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| lost(&e))?;
    // It ends with `sender`, also if this future is dropped. What goes wrong
    // on it is what the request below fails with.
    tokio::spawn(connection);
    let (head, body) = sender
        .send_request(request)
        .await
        .map_err(|e| lost(&e))?
        .into_parts();
    let body = Limited::new(body, ANSWER_MAX)
        .collect()
        .await
        .map_err(|e| lost(&e))?
        .to_bytes();
    Ok(Renewed {
        status: head.status.as_u16(),
        body,
    })
}
