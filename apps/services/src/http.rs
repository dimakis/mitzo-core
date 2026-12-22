//! The process's own control surface: one loopback listener, plain HTTP.
//!
//! `GET /health` reports whether the process answers, whether its store
//! answers, and each named service's state (running, its cursor, its last
//! failure). `POST /services/<name>/start` and `/stop` start and stop one
//! named service.
//!
//! This is for the operator of this machine, not a phone or the network:
//! `config.rs` refuses any listener that is not loopback. It carries no
//! credential, answers no request that changes a session, and is not one
//! of the application's two authenticated callers (the gateway's channel
//! and the orchestrator's hand-over interface), which arrive with the
//! slices that own them.

use std::sync::{Arc, Mutex, PoisonError};

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

use mitzo_client_events::Name;

use crate::feed::Status;
use crate::service::Registry;
use crate::store::Store;

/// The shared state the handlers see: the registry behind a mutex (a start
/// or stop reconfigures it) and the store for its health.
#[derive(Clone)]
pub struct AppState {
    registry: Arc<Mutex<Registry>>,
    store: Store,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState").finish_non_exhaustive()
    }
}

/// The process's router.
pub fn router(registry: Arc<Mutex<Registry>>, store: Store) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/services/{name}/start", post(start))
        .route("/services/{name}/stop", post(stop))
        .with_state(AppState { registry, store })
}

/// `GET /health`.
async fn health(State(state): State<AppState>) -> Json<HealthReport> {
    // The registry lock is dropped before the store is asked, so the
    // handler's future stays Send.
    let services = {
        let registry = state
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        registry.statuses()
    };
    let store_healthy = state.store.healthy().await;
    Json(HealthReport {
        ok: store_healthy,
        store: store_healthy,
        services: services
            .into_iter()
            .map(|(name, s)| ServiceReport {
                name: name.to_string(),
                running: s.running,
                cursor: s.cursor.map(|c| c.to_string()),
                last_error: s.last_error,
            })
            .collect(),
    })
}

/// `POST /services/<name>/start`.
async fn start(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<ServiceReport>, (axum::http::StatusCode, String)> {
    let name = Name::new(&name).map_err(|e| bad_request(e.to_string()))?;
    let mut registry = state
        .registry
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    registry.start(&name).map_err(not_found)?;
    let s = registry.status(&name).map_err(not_found)?;
    Ok(Json(report(name, s)))
}

/// `POST /services/<name>/stop`.
async fn stop(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<ServiceReport>, (axum::http::StatusCode, String)> {
    let name = Name::new(&name).map_err(|e| bad_request(e.to_string()))?;
    let mut registry = state
        .registry
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    registry.stop(&name).map_err(not_found)?;
    let s = registry.status(&name).map_err(not_found)?;
    Ok(Json(report(name, s)))
}

/// The whole process, for `GET /health`.
#[derive(Debug, Serialize)]
pub struct HealthReport {
    /// Whether the process is up: always true while it answers.
    pub ok: bool,
    /// Whether its store answers.
    pub store: bool,
    /// Each named service's state.
    pub services: Vec<ServiceReport>,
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

/// A malformed service name.
fn bad_request(e: String) -> (axum::http::StatusCode, String) {
    (axum::http::StatusCode::BAD_REQUEST, e)
}

/// An unknown service name, or a failure to act on a known one.
fn not_found(e: String) -> (axum::http::StatusCode, String) {
    (axum::http::StatusCode::NOT_FOUND, e)
}
