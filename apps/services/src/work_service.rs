//! The work-item service, as the tools of [`crate::work`] reach it, and the
//! rule for when a call to it has an answer (application spec, section 3.6).
//!
//! It is on this machine, over plain HTTP on loopback, with a credential of
//! this process's own in `X-Internal-Token`. Nothing here knows where its
//! store is or opens it. (The gateway forwards the owner's own requests to the
//! same operations, with another credential:
//! `apps/gateway/src/work_items.rs`.)
//!
//! **When a change has an answer** ([`answer`]). "Nothing was changed" is said
//! only if it is known:
//!
//! - The first time a change is asked, if the request never left, or if the
//!   service refused it.
//! - After an attempt whose answer was lost, or which may have been sent by a
//!   process that died, only if the service refuses it twice in a row, and
//!   each time after it looked for a receipt. Once is not enough: the lost
//!   request may still be waiting at the service, and may be read right after
//!   the one that was refused. By the time a second request is answered it has
//!   been read, and had it been done, the second would have got its receipt.
//!
//! In every other case there is no answer yet, and the same request is sent
//! again later. The service does it once, whatever the number of times.

use std::net::SocketAddr;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, Uri};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use tokio::task::JoinSet;

use crate::operations::Answer;
use crate::work::{Ask, Heard, Operation, Refused};

/// How long one request may take. Calls of every tool wait for it, so it is
/// short: a change that got no answer in it is asked again.
pub const TIMEOUT: Duration = Duration::from_secs(3);

/// The longest answer taken, in bytes. The service gives no longer one.
const MAX_ANSWER: usize = 4 << 20;

/// How this process reaches the service.
#[derive(Clone)]
pub struct WorkService {
    addr: SocketAddr,
    /// The path the operations are under, without a trailing `/`.
    base: String,
    credential: HeaderValue,
}

impl std::fmt::Debug for WorkService {
    /// The credential is never shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkService")
            .field("addr", &self.addr)
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

/// A request that got no answer.
#[derive(Debug)]
struct Lost {
    /// Whether any of it may have reached the service.
    sent: bool,
    why: String,
}

impl WorkService {
    /// The service at `url` (`http://LOOPBACK_IP:PORT/PATH`), with this
    /// process's credential there.
    pub fn new(url: &str, credential: &str) -> Result<Self, String> {
        let bad = |why: &str| format!("work_items: url {url:?} {why}");
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| bad("must start with http://"))?;
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let addr: SocketAddr = authority
            .parse()
            .map_err(|_| bad("must name an IP address and a port, such as 127.0.0.1:3103"))?;
        if !addr.ip().is_loopback() {
            return Err(bad(
                "is not loopback: the service is reached on this machine only",
            ));
        }
        let base = path.trim_end_matches('/').to_owned();
        // Every path is made from this one, so one that no request can carry
        // is refused here. A query would end up inside the path.
        if path.contains(['?', '#']) || format!("{base}/items/get").parse::<Uri>().is_err() {
            return Err(bad("has a path that a request cannot have"));
        }
        let credential = HeaderValue::from_str(credential)
            .map_err(|_| "work_items: the credential cannot be sent in a header".to_owned())?;
        Ok(WorkService {
            addr,
            base,
            credential,
        })
    }

    /// Sends one request, and gives the status and the body of its answer.
    async fn post(&self, operation: Operation, body: String) -> Result<(u16, Bytes), Lost> {
        let mut sent = false;
        let exchange = async {
            let stream = TcpStream::connect(self.addr)
                .await
                .map_err(|e| format!("connect: {e}"))?;
            let (mut sender, connection) =
                hyper::client::conn::http1::handshake(TokioIo::new(stream))
                    .await
                    .map_err(|e| format!("handshake: {e}"))?;
            // Ends with this exchange, however that ends.
            let mut driver = JoinSet::new();
            driver.spawn(connection);
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("{}/{}", self.base, operation.path()))
                .header(header::HOST, self.addr.to_string())
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-internal-token", self.credential.clone())
                .body(Full::new(Bytes::from(body)))
                .map_err(|e| format!("request: {e}"))?;
            sent = true;
            let response = sender
                .send_request(request)
                .await
                .map_err(|e| format!("send: {e}"))?;
            let status = response.status().as_u16();
            let body = Limited::new(response.into_body(), MAX_ANSWER)
                .collect()
                .await
                .map_err(|e| format!("answer: {e}"))?;
            Ok::<_, String>((status, body.to_bytes()))
        };
        let result = tokio::time::timeout(TIMEOUT, exchange)
            .await
            .unwrap_or_else(|_| Err(format!("no answer within {TIMEOUT:?}")));
        result.map_err(|why| Lost { sent, why })
    }
}

/// What came of asking, and what the operator should know of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The call's answer, or `None` while it is not known whether the change
    /// was made.
    pub answer: Option<Answer>,
    /// A failure of the service or of the way to it: a stable code, and what
    /// happened. It has no content of an item.
    pub trouble: Option<(&'static str, String)>,
}

/// Asks `service` for `ask`. `earlier` says that it may have been asked
/// before, with an answer that nobody has.
pub async fn answer(service: Option<&WorkService>, ask: &Ask, earlier: bool) -> Asked {
    // What was sent before matters only if it may have changed something.
    let earlier = earlier && ask.changes();
    let refused = |r: &Refused| Some(Answer::refused(r.told(ask)));
    let Some(service) = service else {
        return Asked {
            answer: (!earlier).then(|| Answer::refused(Refused::unavailable().told(ask))),
            trouble: Some((
                "work_items_not_configured",
                "provider.work_items is not set".into(),
            )),
        };
    };
    let body = serde_json::Value::Object(ask.body.clone()).to_string();
    let mut refusals = 0;
    loop {
        let (status, bytes) = match service.post(ask.operation, body.clone()).await {
            Ok(answered) => answered,
            Err(lost) => {
                let unknown = ask.changes() && (lost.sent || earlier);
                return Asked {
                    answer: if unknown {
                        None
                    } else {
                        refused(&Refused::unavailable())
                    },
                    trouble: Some((
                        if lost.sent {
                            "work_items_answer_lost"
                        } else {
                            "work_items_unreachable"
                        },
                        format!("{}: {}", ask.operation.path(), lost.why),
                    )),
                };
            }
        };
        match ask.read(status, &bytes) {
            Heard::Done(reply) => {
                return Asked {
                    answer: Some(Answer::done(ask.operation.tool().result(reply))),
                    trouble: None,
                };
            }
            Heard::Refused(r) => {
                refusals += 1;
                if earlier && r.settles && refusals < 2 {
                    continue;
                }
                return Asked {
                    answer: if earlier && !r.settles {
                        None
                    } else {
                        refused(&r)
                    },
                    trouble: matches!(status, 401 | 403).then(|| {
                        (
                            "work_items_credential_refused",
                            format!("{}: HTTP {status}", ask.operation.path()),
                        )
                    }),
                };
            }
            Heard::Unclear(why) => {
                return Asked {
                    answer: if ask.changes() {
                        None
                    } else {
                        refused(&Refused::unavailable())
                    },
                    trouble: Some((
                        "work_items_unclear_answer",
                        format!("{}: {why}", ask.operation.path()),
                    )),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_http_url_is_taken() {
        let at = |url: &str| WorkService::new(url, "secret");
        let w = at("http://127.0.0.1:3103/work-items/").expect("taken");
        assert_eq!(w.addr, "127.0.0.1:3103".parse().expect("an address"));
        assert_eq!(w.base, "/work-items");
        assert_eq!(at("http://[::1]:9").expect("taken").base, "");
        for bad in [
            "https://127.0.0.1:3103",
            "http://10.0.0.2:3103/x",
            "http://localhost:3103/x",
            "http://127.0.0.1/x",
            "http://127.0.0.1:3103/x?y=1",
            "http://127.0.0.1:3103/a b",
            "/tmp/work-items.db",
        ] {
            at(bad).expect_err(bad);
        }
        WorkService::new("http://127.0.0.1:1", "a\nb").expect_err("no header");
        assert!(!format!("{w:?}").contains("secret"));
    }
}
