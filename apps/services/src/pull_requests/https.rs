//! GitHub over HTTPS. One connection for each request: there are a few in a
//! minute at most.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{self, HeaderValue, Method, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use super::{Answer, Answering, Request, Transport};

/// Where GitHub's API is.
const HOST: &str = "api.github.com";

/// The longest one request may take, its connection included.
const LIMIT: Duration = Duration::from_secs(30);

/// The longest answer that is read, in bytes.
pub(crate) const ANSWER_MAX: usize = 16 << 20;

/// GitHub's API, over TLS and verified against the public roots.
#[derive(Clone)]
pub struct Https {
    tls: tokio_rustls::TlsConnector,
}

impl std::fmt::Debug for Https {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Https")
            .field("host", &HOST)
            .finish_non_exhaustive()
    }
}

impl Https {
    /// Makes the transport. Nothing is connected until something is sent.
    pub fn new() -> Result<Self, String> {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            mitzo_crypto_provider::tls_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("github tls: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Https {
            tls: tokio_rustls::TlsConnector::from(Arc::new(config)),
        })
    }

    async fn connected(&self, request: &Request, credential: &str) -> Result<Answer, String> {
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
        exchange(tls, request, credential).await
    }
}

impl Transport for Https {
    fn send<'a>(&'a self, request: &'a Request, credential: &'a str) -> Answering<'a> {
        Box::pin(async move {
            tokio::time::timeout(LIMIT, self.connected(request, credential))
                .await
                .unwrap_or_else(|_| Err(format!("{HOST} did not answer within {LIMIT:?}")))
        })
    }
}

/// One request and its answer over `io`, which is used for nothing else.
pub(crate) async fn exchange<T>(
    io: T,
    request: &Request,
    credential: &str,
) -> Result<Answer, String>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut bearer = HeaderValue::from_str(&format!("Bearer {credential}"))
        .map_err(|_| "the credential has a character that no credential has".to_owned())?;
    bearer.set_sensitive(true);
    let asked = http::Request::builder()
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, bearer)
        // GitHub refuses a request without one.
        .header(header::USER_AGENT, "mitzo-services")
        .header("x-github-api-version", "2022-11-28");
    let asked = match request {
        Request::Get { path, etag } => {
            let mut asked = asked
                .method(Method::GET)
                .uri(path)
                .header(header::ACCEPT, "application/vnd.github+json");
            if let Some(etag) = etag {
                asked = asked.header(header::IF_NONE_MATCH, etag);
            }
            asked.body(Full::default())
        }
        Request::Query(document) => {
            let body = serde_json::json!({ "query": document }).to_string();
            asked
                .method(Method::POST)
                .uri("/graphql")
                .header(header::ACCEPT, "application/json")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Full::new(Bytes::from(body)))
        }
    }
    .map_err(|e| format!("make the request: {e}"))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| format!("http with {HOST}: {e}"))?;
    // It ends with `sender`, also if this future is dropped. What goes wrong
    // on it is what the request below fails with.
    tokio::spawn(connection);
    let answer = sender
        .send_request(asked)
        .await
        .map_err(|e| format!("ask {HOST}: {e}"))?;
    let (head, body) = answer.into_parts();
    let body = Limited::new(body, ANSWER_MAX)
        .collect()
        .await
        .map_err(|e| format!("read the answer of {HOST}: {e}"))?
        .to_bytes();
    Ok(Answer {
        status: head.status.as_u16(),
        headers: head.headers,
        body,
    })
}
