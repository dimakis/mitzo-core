//! The access log. See the crate policy, section 5: every field is either a
//! number or a fixed string chosen by the relay, never agent or upstream text.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// What the relay did with a request. Each variant is a fixed code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Forwarded,
    ConnectRefused,
    NotOriginForm,
    BadRequest,
    Unauthenticated,
    NotAllowlisted,
    ModelNotAllowed,
    FieldNotAllowed,
    ToolNotAllowed,
    BlockNotAllowed,
    SourceNotAllowed,
    ValueNotAllowed,
    BetaNotAllowed,
    HeaderNotAllowed,
    RequestTooLarge,
    CredentialExpired,
    SessionBudget,
    DailyCap,
    GateClosed,
    Capacity,
    HostUnanswered,
    HostUnavailable,
    ProxyAuthRequired,
    HostNotAllowed,
    HostMismatch,
    TlsHandshake,
    RepositoryNotGranted,
    WritesNotEnabled,
    Busy,
    ClientTimeout,
    ClientError,
    UpstreamRedirectRefused,
    UpstreamError,
    UpstreamTimeout,
    ResponseTooLarge,
    /// The provider answered 401; the relay answered in its place.
    CredentialRefused,
    /// The provider answered with an error the relay could not show to be
    /// free of the credential, so the agent got its status and no more.
    AnswerWithheld,
}

impl Outcome {
    pub fn code(self) -> &'static str {
        match self {
            Outcome::Forwarded => "forwarded",
            Outcome::ConnectRefused => "connect_refused",
            Outcome::NotOriginForm => "not_origin_form",
            Outcome::BadRequest => "bad_request",
            Outcome::Unauthenticated => "unauthenticated",
            Outcome::NotAllowlisted => "not_allowlisted",
            Outcome::ModelNotAllowed => "model_not_allowed",
            Outcome::FieldNotAllowed => "field_not_allowed",
            Outcome::ToolNotAllowed => "tool_not_allowed",
            Outcome::BlockNotAllowed => "block_type_not_allowed",
            Outcome::SourceNotAllowed => "source_type_not_allowed",
            Outcome::ValueNotAllowed => "value_not_allowed",
            Outcome::BetaNotAllowed => "beta_not_allowed",
            Outcome::HeaderNotAllowed => "header_not_allowed",
            Outcome::RequestTooLarge => "request_too_large",
            Outcome::CredentialExpired => "credential_expired",
            Outcome::SessionBudget => "session_budget",
            Outcome::DailyCap => "daily_cap",
            Outcome::GateClosed => "gate_closed",
            Outcome::Capacity => "capacity",
            Outcome::HostUnanswered => "host_unanswered",
            Outcome::HostUnavailable => "host_unavailable",
            Outcome::ProxyAuthRequired => "proxy_auth_required",
            Outcome::HostNotAllowed => "host_not_allowed",
            Outcome::HostMismatch => "host_mismatch",
            Outcome::TlsHandshake => "tls_handshake_failed",
            Outcome::RepositoryNotGranted => "repository_not_granted",
            Outcome::WritesNotEnabled => "writes_not_enabled",
            Outcome::Busy => "busy",
            Outcome::ClientTimeout => "client_timeout",
            Outcome::ClientError => "client_error",
            Outcome::UpstreamRedirectRefused => "upstream_redirect_refused",
            Outcome::UpstreamError => "upstream_error",
            Outcome::UpstreamTimeout => "upstream_timeout",
            Outcome::ResponseTooLarge => "response_too_large",
            Outcome::CredentialRefused => "credential_refused",
            Outcome::AnswerWithheld => "answer_withheld",
        }
    }
}

/// One access-log entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessRecord {
    pub ts_ms: u64,
    /// A standard method name, or `OTHER`, or `-` if no request line was read.
    pub method: &'static str,
    /// The matched [`crate::Route`] label, or `-`.
    pub path: &'static str,
    /// Status sent to the agent (0 if nothing could be sent).
    pub status: u16,
    /// Status the upstream sent, if a request was forwarded and a head read.
    pub upstream_status: Option<u16>,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub outcome: Outcome,
    /// The client sent an `authorization` header to a host the relay has no
    /// credential for, and the relay dropped it (kernel note §4.7.6, rule 3).
    /// The JSON form has it only when it is true.
    pub authorization_dropped: bool,
}

impl AccessRecord {
    pub(crate) fn new() -> Self {
        AccessRecord {
            ts_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            method: "-",
            path: "-",
            status: 0,
            upstream_status: None,
            request_bytes: 0,
            response_bytes: 0,
            outcome: Outcome::ClientError,
            authorization_dropped: false,
        }
    }

    /// The JSON form, with the relay's name.
    pub fn to_json(&self, relay: &str) -> serde_json::Value {
        let mut json = serde_json::json!({
            "ts_ms": self.ts_ms,
            "relay": relay,
            "method": self.method,
            "path": self.path,
            "status": self.status,
            "upstream_status": self.upstream_status,
            "request_bytes": self.request_bytes,
            "response_bytes": self.response_bytes,
            "outcome": self.outcome.code(),
        });
        if self.authorization_dropped {
            json["authorization_dropped"] = true.into();
        }
        json
    }
}

/// Map a method to a fixed label, so agent text never reaches the log.
pub(crate) fn method_label(m: &str) -> &'static str {
    match m {
        "GET" => "GET",
        "POST" => "POST",
        "PUT" => "PUT",
        "DELETE" => "DELETE",
        "PATCH" => "PATCH",
        "HEAD" => "HEAD",
        "OPTIONS" => "OPTIONS",
        "CONNECT" => "CONNECT",
        "TRACE" => "TRACE",
        _ => "OTHER",
    }
}

/// Where access records go.
pub trait AccessLog: Send + Sync {
    fn record(&self, relay: &str, r: &AccessRecord);
}

/// Append JSON lines to a file created with mode 0600.
#[derive(Debug)]
pub struct JsonLinesLog {
    file: Mutex<File>,
}

impl JsonLinesLog {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?;
        Ok(JsonLinesLog {
            file: Mutex::new(file),
        })
    }
}

impl AccessLog for JsonLinesLog {
    fn record(&self, relay: &str, r: &AccessRecord) {
        let mut line = r.to_json(relay).to_string();
        line.push('\n');
        // A poisoned lock still holds a usable file handle.
        let mut f = self.file.lock().unwrap_or_else(|p| p.into_inner());
        // The log is best-effort with respect to the request; a write failure
        // is reported on stderr with a fixed message and never carries data.
        if f.write_all(line.as_bytes()).is_err() {
            eprintln!("mitzo-relay: access log write failed (access_log_write_failed)");
        }
    }
}

/// Keep records in memory (tests and embedding).
#[derive(Debug, Default)]
pub struct MemoryLog {
    records: Mutex<Vec<AccessRecord>>,
}

impl MemoryLog {
    pub fn records(&self) -> Vec<AccessRecord> {
        self.records
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl AccessLog for MemoryLog {
    fn record(&self, _relay: &str, r: &AccessRecord) {
        self.records
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(r.clone());
    }
}
