//! The owner's reads and edits of work items, passed through to the
//! work-item service (application spec, sections 3.1 and 3.6: "gateway ──►
//! work-item service, the owner's own reads and edits").
//!
//! `POST /api/work/{operation}` from a signed-in device is forwarded as
//! `POST {url}/{operation}` with the body unchanged, and the service's status
//! and JSON answer come back unchanged. The gateway keeps nothing: work items
//! are read on demand and are not a feed (section 3.3), and every write
//! carries the revision it expects and a request ID, which the service checks
//! (section 3.6). The operations are a closed list, those of today's service
//! that the Work tab uses (`apps/client/src/data/work/types.ts`):
//!
//! | Operation | Today's service |
//! |---|---|
//! | `items/list` | list and search |
//! | `items/get` | read an item |
//! | `items/edit` | edit the brief against a revision |
//! | `items/update` | add an update, and change the state, against a revision |
//! | `artifacts/find` | list an item's artifacts |
//! | `artifacts/read` | read an artifact, by range |
//!
//! The service is on the same machine, reached over plain HTTP on loopback
//! with the gateway's own credential in `X-Internal-Token` (today's service's
//! header for internal callers). No cookie or other header of the device's is
//! forwarded.
//!
//! Refusals: `work_items_unavailable` when no service is configured or it
//! cannot be reached (nothing was sent), and when a read's answer is lost or
//! is not JSON. A write that was sent and whose answer is lost or is not JSON
//! is `outcome_unknown`: it may have been applied, and the device sends it
//! again with the same request ID, which the service applies once.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use crate::http::{App, json_body, refusal, same_origin, signed_in};
use crate::kernel::GatewayCode;

/// The operations a device may ask for. The list is closed.
pub const OPERATIONS: &[&str] = &[
    "items/list",
    "items/get",
    "items/edit",
    "items/update",
    "artifacts/find",
    "artifacts/read",
];

/// The operations that write.
const WRITES: &[&str] = &["items/edit", "items/update"];

/// The longest answer taken from the service, in bytes. A ranged artifact read
/// is far smaller; an item's read is bounded by the service.
pub const MAX_ANSWER: usize = 4 << 20;

/// How long one request to the service may take.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The work-item service the gateway forwards to.
#[derive(Clone)]
pub struct WorkItems {
    addr: SocketAddr,
    /// The path the operations are under, without a trailing `/`.
    base: String,
    credential: HeaderValue,
}

impl std::fmt::Debug for WorkItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkItems")
            .field("addr", &self.addr)
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl WorkItems {
    /// The service at `url` (`http://LOOPBACK_IP:PORT/PATH`), with the
    /// gateway's credential at it.
    pub fn new(url: &str, credential: &str) -> Result<Self, String> {
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| format!("work_items.url {url:?} must start with http://"))?;
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let addr: SocketAddr = authority.parse().map_err(|_| {
            format!(
                "work_items.url {url:?} must name an IP address and a port, such as 127.0.0.1:3100"
            )
        })?;
        if !addr.ip().is_loopback() {
            return Err(format!(
                "work_items.url {url:?} is not loopback: the service is reached on this machine only"
            ));
        }
        if path.contains(['?', '#']) || path.chars().any(char::is_whitespace) {
            return Err(format!(
                "work_items.url {url:?} has a query, fragment or space"
            ));
        }
        let base = path.trim_end_matches('/').to_owned();
        // Every request's path is built from this; one that no request could
        // carry is refused here, when the configuration loads.
        for op in OPERATIONS {
            if format!("{base}/{op}").parse::<Uri>().is_err() {
                return Err(format!(
                    "work_items.url {url:?} has a path a request cannot carry"
                ));
            }
        }
        let credential = HeaderValue::from_str(credential)
            .map_err(|_| "work_items credential is not a header value".to_owned())?;
        Ok(Self {
            addr,
            base,
            credential,
        })
    }

    /// Sends one request. `Err(false)`: nothing reached the service.
    /// `Err(true)`: it was sent and the answer was lost.
    async fn post(&self, op: &str, body: Bytes) -> Result<(StatusCode, Bytes), (bool, String)> {
        let stream = TcpStream::connect(self.addr)
            .await
            .map_err(|e| (false, format!("connect: {e}")))?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| (false, format!("handshake: {e}")))?;
        let driver = tokio::spawn(conn);
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("{}/{op}", self.base))
            .header(header::HOST, self.addr.to_string())
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-internal-token", self.credential.clone())
            .body(Full::new(body))
            .map_err(|e| (false, format!("request: {e}")))?;
        let answer = async {
            let res = sender
                .send_request(req)
                .await
                .map_err(|e| format!("send: {e}"))?;
            let status = res.status();
            let bytes = Limited::new(res.into_body(), MAX_ANSWER)
                .collect()
                .await
                .map_err(|e| format!("answer: {e}"))?
                .to_bytes();
            Ok::<_, String>((status, bytes))
        };
        let out = match tokio::time::timeout(TIMEOUT, answer).await {
            Ok(Ok(a)) => Ok(a),
            Ok(Err(e)) => Err((true, e)),
            Err(_) => Err((true, "timed out".into())),
        };
        driver.abort();
        out
    }
}

fn pass_through(status: StatusCode, body: Bytes) -> Response {
    let mut r = (status, body).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// `POST /api/work/{*op}`.
pub async fn forward(
    State(app): State<Arc<App>>,
    Path(op): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    if !OPERATIONS.contains(&op.as_str()) {
        return refusal(GatewayCode::BadRequest);
    }
    let Some(serde_json::Value::Object(_)) = json_body::<serde_json::Value>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let Some(service) = app.work_items.clone() else {
        return refusal(GatewayCode::WorkItemsUnavailable);
    };
    match service.post(&op, body).await {
        Ok((status, answer)) => {
            if serde_json::from_slice::<serde_json::Value>(&answer).is_err() {
                app.report(
                    "work_items",
                    "unreadable_answer",
                    format!("{op}: HTTP {status}, not JSON"),
                );
                // The service had the request: a write may have been applied.
                return refusal(if WRITES.contains(&op.as_str()) {
                    GatewayCode::OutcomeUnknown
                } else {
                    GatewayCode::WorkItemsUnavailable
                });
            }
            pass_through(status, answer)
        }
        Err((sent, detail)) => {
            let write = WRITES.contains(&op.as_str());
            let code = if sent && write {
                GatewayCode::OutcomeUnknown
            } else {
                GatewayCode::WorkItemsUnavailable
            };
            app.report(
                "work_items",
                if sent { "answer_lost" } else { "unreachable" },
                format!("{op}: {detail}"),
            );
            refusal(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_http_url_is_taken() {
        let w = WorkItems::new("http://127.0.0.1:3100/api/internal/work/", "s").unwrap();
        assert_eq!(w.addr, "127.0.0.1:3100".parse().unwrap());
        assert_eq!(w.base, "/api/internal/work");
        assert_eq!(WorkItems::new("http://[::1]:9", "s").unwrap().base, "");
        for bad in [
            "https://127.0.0.1:3100",
            "http://10.0.0.2:3100/x",
            "http://localhost:3100/x",
            "http://127.0.0.1/x",
            "http://127.0.0.1:3100/x?y=1",
            "http://127.0.0.1:3100/a<b",
            "http://127.0.0.1:3100/a\x01b",
        ] {
            assert!(WorkItems::new(bad, "s").is_err(), "{bad} was taken");
        }
        assert!(WorkItems::new("http://127.0.0.1:1", "a\nb").is_err());
    }

    #[test]
    fn the_credential_is_not_in_debug_output() {
        let w = WorkItems::new("http://127.0.0.1:3100", "very-secret").unwrap();
        assert!(!format!("{w:?}").contains("very-secret"));
    }
}
