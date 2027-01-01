//! The process's own control surface: one loopback listener, plain HTTP.
//!
//! `GET /health` reports whether the process answers, whether its store
//! answers, the state of the gateway's channel, and each named service's
//! state (running, its cursor, its last failure). `POST
//! /services/<name>/start` and `/stop` start and stop one named service.
//!
//! This is for the operator of this machine, not a phone or the network:
//! `config.rs` refuses any listener that is not loopback. It carries no
//! credential and answers no request that changes a session. The gateway
//! does not call here: it has its own channel (`channel.rs`).
//!
//! Loopback alone does not keep a web page out: a page the owner opens can
//! send a request here from his own browser. So every request must name a
//! loopback host, which a page that rebinds its own name to this address
//! does not, and must carry no `Origin`, which a browser adds to every
//! `POST` a page makes. A program running on this machine is not kept out:
//! what it can do here is read the health report, and start and stop named
//! services.

use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

use mitzo_client_events::Name;

use crate::channel::{self, Channel};
use crate::feed::Status;
use crate::service::{Registry, ServiceError};
use crate::store::Store;

/// The shared state the handlers see: the registry, and the store for its
/// health.
#[derive(Clone)]
pub struct AppState {
    registry: Arc<Registry>,
    store: Store,
    gateway: Channel,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState").finish_non_exhaustive()
    }
}

/// The process's router.
pub fn router(registry: Arc<Registry>, store: Store, gateway: Channel) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/services/{name}/start", post(start))
        .route("/services/{name}/stop", post(stop))
        .layer(from_fn(local_callers_only))
        .with_state(AppState {
            registry,
            store,
            gateway,
        })
}

/// Refuses a request that a web page may have made (see the module docs).
async fn local_callers_only(request: Request, next: Next) -> Response {
    match check_local(request.headers()) {
        Ok(()) => next.run(request).await,
        Err(why) => (StatusCode::FORBIDDEN, why).into_response(),
    }
}

/// Whether the request names a loopback host and comes from no web page.
fn check_local(headers: &HeaderMap) -> Result<(), &'static str> {
    if headers.contains_key(header::ORIGIN) {
        return Err("a web page may not use the control surface");
    }
    let mut hosts = headers.get_all(header::HOST).iter();
    let named = match (hosts.next(), hosts.next()) {
        (Some(host), None) => host.to_str().ok().and_then(|h| h.parse::<Authority>().ok()),
        _ => None,
    };
    if named.is_some_and(|a| is_loopback(a.host())) {
        Ok(())
    } else {
        Err("the control surface answers only on a loopback host name")
    }
}

/// `localhost`, or a loopback address (an IPv6 one is in brackets).
fn is_loopback(host: &str) -> bool {
    let address = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || address.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// `GET /health`: 200 while the process can do its work, and 503 while its
/// store does not answer, with the same report either way.
async fn health(State(state): State<AppState>) -> (StatusCode, Json<HealthReport>) {
    let store = state.store.healthy().await;
    let code = if store {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let services = state
        .registry
        .statuses()
        .into_iter()
        .map(|(name, s)| report(name, s))
        .collect();
    (
        code,
        Json(HealthReport {
            ok: store,
            store,
            gateway: state.gateway.status().into(),
            services,
        }),
    )
}

/// `POST /services/<name>/start`.
async fn start(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<ServiceReport>, (StatusCode, String)> {
    control(state, name, Registry::start).await
}

/// `POST /services/<name>/stop`.
async fn stop(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<ServiceReport>, (StatusCode, String)> {
    control(state, name, Registry::stop).await
}

/// Starts or stops one named service and reports it. Both may wait for the
/// service's thread, which itself needs the runtime to finish a write to
/// the store, so they run on a blocking thread and never on the runtime's.
async fn control(
    state: AppState,
    name: String,
    act: fn(&Registry, &Name) -> Result<(), ServiceError>,
) -> Result<Json<ServiceReport>, (StatusCode, String)> {
    let name = Name::new(&name).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let registry = state.registry;
    let acted = tokio::task::spawn_blocking(move || {
        act(&registry, &name)?;
        let status = registry.status(&name)?;
        Ok(report(name, status))
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    acted.map(Json).map_err(|e: ServiceError| {
        let code = match e {
            ServiceError::Unknown(_) => StatusCode::NOT_FOUND,
            ServiceError::Thread(..) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (code, e.to_string())
    })
}

/// The whole process, for `GET /health`.
#[derive(Debug, Serialize)]
pub struct HealthReport {
    /// Whether the process can do its work: false while its store does not
    /// answer. A named service that is failing shows in its own report, and
    /// does not make the process unhealthy.
    pub ok: bool,
    /// Whether its store answers.
    pub store: bool,
    /// The gateway's channel. While its exchange is not complete the session
    /// inbox delivers nothing; that does not make the process unhealthy.
    pub gateway: ChannelReport,
    /// Each named service's state.
    pub services: Vec<ServiceReport>,
}

/// The gateway's channel, for health.
#[derive(Debug, Serialize)]
pub struct ChannelReport {
    pub connected: bool,
    pub exchanged: bool,
    pub last_error: Option<String>,
}

impl From<channel::Status> for ChannelReport {
    fn from(s: channel::Status) -> Self {
        ChannelReport {
            connected: s.connected,
            exchanged: s.exchanged,
            last_error: s.last_error,
        }
    }
}

/// One named service, for health and for a start or stop answer.
#[derive(Debug, Serialize)]
pub struct ServiceReport {
    pub name: String,
    pub running: bool,
    pub cursor: Option<String>,
    pub last_error: Option<String>,
}

/// One named service's report.
fn report(name: Name, s: Status) -> ServiceReport {
    ServiceReport {
        name: name.to_string(),
        running: s.running,
        cursor: s.cursor.map(|c| c.to_string()),
        last_error: s.last_error,
    }
}
