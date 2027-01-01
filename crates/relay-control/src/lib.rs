//! # mitzo-relay-control: the relay's control channel
//!
//! A relay forwards a model request only when its host has said yes, and
//! afterwards reports what became of it. This crate is that channel: the
//! types that cross it, the [`RelayHost`] trait the host implements, and a
//! line-delimited JSON codec ([`wire`]) for a relay run as its own process.
//!
//! The kernel is the host. Its budget rules (the session's budget, the
//! installation's daily cap, the periodic durable count, the accounting day
//! and the refusal records) live on the host side of this channel; the relay
//! keeps no budget of its own and writes no durable record.
//!
//! ## The protocol, in order
//!
//! 1. For each request that passed every local check, the relay sends an
//!    [`Ask`] and waits for an [`Answer`]. Asks carry an ID that is unique
//!    and increasing within one relay launch, starting at 1. In version 1
//!    every ask is for one unit of [`Unit::Requests`].
//! 2. On [`Answer::Yes`] the relay forwards the request and then sends
//!    exactly one [`Report`] for that ID. On [`Answer::No`] it refuses the
//!    request, tells the caller not to retry, and sends no report.
//! 3. If the host does not answer in time, the relay refuses the request
//!    itself. A yes that arrives later is reported as
//!    [`NotForwarded::AnswerLate`], so the host's count runs ahead of what
//!    was really forwarded, never behind.
//! 4. A credential that has expired is refused before asking, so no count
//!    is spent. The first time in a launch the relay sends a
//!    [`LocalRefusal`], so the owner can be told.
//! 5. When the relay stops it sends one [`FinalReport`]. Nothing follows it.
//!
//! What this crate does not do: decide anything. Which asks get a yes, and
//! which refusals are recorded and how often, is the host's.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

pub mod wire;
pub mod write;

/// What a budget is counted in. Every record on the channel names its unit.
/// Version 1 counts requests; tokens and money come later, on the report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    #[default]
    Requests,
}

/// The kind of request a relay asks to forward. Every route asks and counts
/// one: token counts and model reads are requests run, like messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    /// Anthropic `POST /v1/messages`.
    Messages,
    /// Anthropic `POST /v1/messages/count_tokens`.
    CountTokens,
    /// `GET /v1/models`.
    ModelsList,
    /// `GET /v1/models/{id}`.
    ModelGet,
    /// OpenAI `POST /v1/chat/completions`.
    ChatCompletions,
    /// OpenAI `POST /v1/responses`.
    Responses,
}

/// The relay asks to forward one request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    /// Unique within one relay launch, increasing, from 1.
    pub id: u64,
    pub route: Route,
    pub unit: Unit,
    /// Always 1 for [`Unit::Requests`] in version 1. Anything else is a
    /// protocol violation by the relay.
    pub amount: u64,
}

impl Ask {
    /// An ask for one request, the only kind version 1 sends.
    pub fn request(id: u64, route: Route) -> Self {
        Ask {
            id,
            route,
            unit: Unit::Requests,
            amount: 1,
        }
    }

    /// Whether the ask is one version 1 allows: a nonzero ID and one request.
    pub fn is_valid(&self) -> bool {
        self.id > 0 && self.unit == Unit::Requests && self.amount == 1
    }
}

/// Why the host said no (kernel note, row B2). A closed list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoReason {
    /// The session's budget is spent.
    SessionBudget,
    /// The installation's daily cap is reached.
    DailyCap,
    /// The session's send gate is closed.
    GateClosed,
    /// The host cannot pay for the record this request would need.
    Capacity,
}

impl NoReason {
    pub fn code(self) -> &'static str {
        match self {
            NoReason::SessionBudget => "session_budget",
            NoReason::DailyCap => "daily_cap",
            NoReason::GateClosed => "gate_closed",
            NoReason::Capacity => "capacity",
        }
    }
}

/// The host's answer to an [`Ask`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Answer {
    Yes,
    No(NoReason),
}

/// The upstream refused the credential (kernel note, row B3). A closed list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamRefusal {
    /// The upstream answered 401.
    CredentialRefused,
    /// The upstream answered 403.
    PermissionRefused,
    /// The account has reached its usage limit (kernel note r20, §4.3).
    /// Which upstream response means this is recorded for each request
    /// profile from a capture; until a profile records one, nothing is
    /// reported with it, and a 429 or 5xx is not a refusal.
    LimitReached,
}

impl UpstreamRefusal {
    /// The refusal an upstream status alone means, if any. Rate limits and
    /// server errors are not refusals of the credential, and a status alone
    /// never means [`UpstreamRefusal::LimitReached`].
    pub fn from_status(status: u16) -> Option<Self> {
        match status {
            401 => Some(UpstreamRefusal::CredentialRefused),
            403 => Some(UpstreamRefusal::PermissionRefused),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            UpstreamRefusal::CredentialRefused => "credential_refused",
            UpstreamRefusal::PermissionRefused => "permission_refused",
            UpstreamRefusal::LimitReached => "limit_reached",
        }
    }
}

/// Why a request that was answered yes was not forwarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotForwarded {
    /// The yes arrived after the relay had already refused the request.
    AnswerLate,
}

/// What became of a request the host said yes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    /// The upstream answered and its response reached the caller.
    Completed { upstream_status: u16 },
    /// The upstream refused the credential, or the account has reached its
    /// usage limit.
    UpstreamRefused {
        reason: UpstreamRefusal,
        upstream_status: u16,
        /// For [`UpstreamRefusal::LimitReached`], when the limit resets
        /// (Unix seconds) if the upstream said; otherwise `null`.
        reset_at: Option<u64>,
    },
    /// No usable response: no connection, a failed handshake, a malformed
    /// head, a redirect (never followed), or a stream that broke.
    UpstreamError { upstream_status: Option<u16> },
    /// The upstream did not answer in time. It may have run the request.
    UpstreamTimeout,
    /// The caller went away while the response was streaming.
    ClientGone,
    /// The response passed the relay's size cap and was cut.
    ResponseTooLarge,
    /// The request was not sent upstream.
    NotForwarded { reason: NotForwarded },
}

impl Outcome {
    /// Whether the outcome's fields agree with each other: only
    /// [`UpstreamRefusal::LimitReached`] may carry a `reset_at`.
    pub fn is_consistent(&self) -> bool {
        match self {
            Outcome::UpstreamRefused {
                reason, reset_at, ..
            } => reset_at.is_none() || *reason == UpstreamRefusal::LimitReached,
            _ => true,
        }
    }
}

/// The relay reports what became of a request after a yes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// The [`Ask`] this reports on.
    pub id: u64,
    pub unit: Unit,
    pub amount: u64,
    pub outcome: Outcome,
}

impl Report {
    /// A report on one request.
    pub fn request(id: u64, outcome: Outcome) -> Self {
        Report {
            id,
            unit: Unit::Requests,
            amount: 1,
            outcome,
        }
    }
}

/// Why the relay refused a request itself, without asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalReason {
    /// The enrolled credential's declared expiry has passed. The relay does
    /// no refresh; the owner restarts the session with a new credential.
    CredentialExpired,
}

/// The relay refused a request without asking. Sent once for each reason in
/// a launch, so the owner can be told; later refusals for the same reason
/// are in the access log only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalRefusal {
    pub reason: LocalReason,
}

/// The relay's own totals for its launch, sent once when it stops. For
/// diagnostics: the host's count is authoritative.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinalReport {
    pub unit: Unit,
    /// Asks sent.
    pub asks: u64,
    /// Yes answers received in time.
    pub yes: u64,
    /// No answers received in time.
    pub no: u64,
    /// Asks refused because no answer came in time or the host had gone.
    pub unanswered: u64,
    /// Yes answers that arrived after the relay had refused the request.
    pub late_yes: u64,
    /// Reports sent for yes answers received in time.
    pub reported: u64,
    /// Yes answers received in time whose request had not finished when the
    /// relay stopped, and so were never reported.
    pub in_flight: u64,
}

/// What became of an ask, as the relay sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The host answered in time.
    Answer(Answer),
    /// The host did not answer in time.
    Unanswered,
    /// The host has gone, or the relay is stopping.
    Closed,
}

/// The wait for the answer to an ask its host has taken: see
/// [`RelayHost::begin`].
pub type Waiting = Box<dyn FnOnce() -> Decision + Send>;

/// The host side of one relay launch. The kernel implements it.
///
/// One `RelayHost` serves exactly one relay launch (one session's instance),
/// so an [`Ask`] carries no session: the host knows whose relay it is from
/// how it was started. Calls are blocking and may come from several threads.
///
/// - [`RelayHost::ask`] must return in bounded time. It may make one durable
///   write (a periodic count or a new accounting day) before answering, and
///   a yes and its count are one step. A relay run as its own process
///   refuses a request whose answer does not arrive in time.
/// - [`RelayHost::begin`] takes an ask and returns the wait for its answer.
///   The relay begins asks one at a time, in the order of their IDs, and
///   waits for several at once. A host whose answers take time implements
///   it so that taking an ask waits for nothing: the bound is then each
///   ask's own, however many ask together. Unless implemented, it is
///   [`RelayHost::ask`].
/// - [`RelayHost::report`] is called once for each yes: before any of the
///   response reaches the caller when the upstream refused the credential,
///   and after the request otherwise.
/// - [`RelayHost::refused_locally`] is called once for each reason in a
///   launch.
/// - [`RelayHost::closing`] is called when the relay starts to stop. Its
///   final report waits for asks in progress, so a host whose answers take
///   time ends the wait of those still waiting.
/// - [`RelayHost::finish`] is called once, last, when the relay stops.
pub trait RelayHost: Send + Sync {
    fn ask(&self, ask: &Ask) -> Answer;
    fn begin(&self, ask: &Ask) -> Waiting {
        let answer = self.ask(ask);
        Box::new(move || Decision::Answer(answer))
    }
    fn report(&self, report: &Report);
    fn refused_locally(&self, refusal: &LocalRefusal);
    fn closing(&self) {}
    fn finish(&self, last: &FinalReport);
}

/// A host that keeps a fixed request budget in memory, and records
/// everything it is told. It stands in for the kernel in tests and in the
/// test harness. It is not the kernel's budget: it survives no restart and
/// knows nothing of a daily cap or a send gate.
#[derive(Debug)]
pub struct LocalBudget {
    cap: u64,
    state: Mutex<LocalState>,
}

/// Everything a [`LocalBudget`] has been told.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalState {
    pub asks: Vec<Ask>,
    /// Yes answers given.
    pub yes: u64,
    pub reports: Vec<Report>,
    pub local_refusals: Vec<LocalRefusal>,
    pub finals: Vec<FinalReport>,
}

impl LocalBudget {
    /// Answer yes to at most `cap` asks, then [`NoReason::SessionBudget`].
    pub fn new(cap: u64) -> Self {
        LocalBudget {
            cap,
            state: Mutex::new(LocalState::default()),
        }
    }

    /// A copy of what this host has been told so far.
    pub fn state(&self) -> LocalState {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LocalState> {
        // A poisoned lock still holds consistent counts: every update is a
        // single push or increment.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl RelayHost for LocalBudget {
    fn ask(&self, ask: &Ask) -> Answer {
        let mut s = self.lock();
        s.asks.push(ask.clone());
        if s.yes < self.cap {
            s.yes += 1;
            Answer::Yes
        } else {
            Answer::No(NoReason::SessionBudget)
        }
    }

    fn report(&self, report: &Report) {
        self.lock().reports.push(*report);
    }

    fn refused_locally(&self, refusal: &LocalRefusal) {
        self.lock().local_refusals.push(*refusal);
    }

    fn finish(&self, last: &FinalReport) {
        self.lock().finals.push(*last);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_budget_says_yes_up_to_its_cap() {
        let b = LocalBudget::new(2);
        let a = |id| b.ask(&Ask::request(id, Route::Messages));
        assert_eq!(a(1), Answer::Yes);
        assert_eq!(a(2), Answer::Yes);
        assert_eq!(a(3), Answer::No(NoReason::SessionBudget));
        let s = b.state();
        assert_eq!(s.asks.len(), 3);
        assert_eq!(s.yes, 2);
    }

    #[test]
    fn a_zero_budget_says_no_at_once() {
        let b = LocalBudget::new(0);
        assert_eq!(
            b.ask(&Ask::request(1, Route::ModelsList)),
            Answer::No(NoReason::SessionBudget)
        );
    }

    #[test]
    fn only_one_request_with_a_nonzero_id_is_a_valid_ask() {
        assert!(Ask::request(1, Route::Messages).is_valid());
        assert!(!Ask::request(0, Route::Messages).is_valid());
        let mut two = Ask::request(1, Route::Messages);
        two.amount = 2;
        assert!(!two.is_valid());
    }

    #[test]
    fn upstream_refusals_are_401_and_403_only() {
        assert_eq!(
            UpstreamRefusal::from_status(401),
            Some(UpstreamRefusal::CredentialRefused)
        );
        assert_eq!(
            UpstreamRefusal::from_status(403),
            Some(UpstreamRefusal::PermissionRefused)
        );
        for s in [200, 400, 404, 429, 500, 502, 529] {
            assert_eq!(UpstreamRefusal::from_status(s), None, "{s}");
        }
    }
}
