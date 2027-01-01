//! The writes a session's relay holds (section 4.7): operations of kind R.
//!
//! The relay has parsed a request, and the model says what becomes of it: a
//! refusal by the write grammars (section 4.7.2), a refusal by row W1a, or
//! an operation of one of the seven classes (row W1), which the rows of
//! section 3.2 then decide (row W2). Until the relay has begun to send it, a
//! write can still end as not sent: rows W2a, W2b, W3 and W4. How it ends
//! after that is in `answers.rs`.

use std::collections::BTreeMap;

use super::answers::Answer;
use super::{ActionKind, Dest, Effect, Mode, Model, Op, OpState, Policy, SessionState};
use crate::config::{CheckRecord, Class, Kind, WriteClass};
use crate::fault::Fault;

/// An hour, over which a session's writes are counted (section 4.7.2).
const HOUR: u64 = 3_600_000;

/// How long before its expiry a credential is taken to have expired (section
/// 4.7.4).
const JUDGED_EARLY: u64 = 60_000;

/// What a session's grant lets it do with a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Read only.
    Read,
    /// Read and write.
    Write,
}

impl Permission {
    /// Parse a scenario's permission.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

/// The repositories of a session's network grant.
pub type Grant = BTreeMap<String, Permission>;

/// A grant as `session.opening` carries it: nothing when it names none.
pub(super) fn render_grant(grant: &Grant) -> String {
    if grant.is_empty() {
        return String::new();
    }
    let list: Vec<String> = grant
        .iter()
        .map(|(name, permission)| format!("{name}:{}", permission.name()))
        .collect();
    format!(" grant={}", list.join(","))
}

/// What a command of a push does to its ref, as its object IDs say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// The old ID is all zeros.
    Create,
    /// Neither ID is.
    Update,
    /// The new ID is all zeros.
    Delete,
}

/// One command of a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefCommand {
    act: Act,
    name: String,
}

impl RefCommand {
    /// Parse a scenario's `create refs/heads/topic`.
    pub fn parse(text: &str) -> Option<Self> {
        let (act, name) = text.split_once(' ')?;
        let act = match act {
            "create" => Act::Create,
            "update" => Act::Update,
            "delete" => Act::Delete,
            _ => return None,
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.');
        (name.starts_with("refs/") && name.chars().all(plain)).then(|| Self {
            act,
            name: name.to_owned(),
        })
    }

    /// The ref it names.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn branch(&self) -> bool {
        self.name.starts_with("refs/heads/")
    }

    fn tag(&self) -> bool {
        self.name.starts_with("refs/tags/")
    }

    /// The act as the owner is told it: an update of a tag moves it.
    fn render(&self, moves: bool) -> String {
        let act = match self.act {
            Act::Create => "create",
            Act::Update if self.tag() && moves => "move",
            Act::Update => "update",
            Act::Delete => "delete",
        };
        format!("{act}:{}", self.name)
    }
}

/// What section 4.7.2 says of an API write, by the operation it asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// Opens a pull request.
    Open,
    /// Writes to a pull request's conversation or metadata.
    Conversation,
    /// Submits a review that is no approval.
    Review,
    /// One of the four sets that are refused by name.
    Refused,
    /// Any other write.
    NotListed,
}

/// The API writes a scenario can name, in the judge's words (README).
const OPERATIONS: &[(&str, Route)] = &[
    ("open", Route::Open),
    ("comment", Route::Conversation),
    ("reply", Route::Conversation),
    ("resolve_thread", Route::Conversation),
    ("unresolve_thread", Route::Conversation),
    ("edit", Route::Conversation),
    ("mark_ready", Route::Conversation),
    ("review_comment", Route::Review),
    ("request_changes", Route::Review),
    ("approve", Route::Refused),
    ("merge", Route::Refused),
    ("auto_merge", Route::Refused),
    ("enqueue", Route::Refused),
    ("ruleset", Route::Refused),
    ("branch_protection", Route::Refused),
    ("secret", Route::Refused),
    ("variable", Route::Refused),
    ("close", Route::NotListed),
    ("reopen", Route::NotListed),
    ("convert_to_draft", Route::NotListed),
    ("change_base", Route::NotListed),
    ("request_reviewers", Route::NotListed),
    ("assign", Route::NotListed),
    ("label", Route::NotListed),
    ("project", Route::NotListed),
    ("issue", Route::NotListed),
    ("release", Route::NotListed),
    ("workflow_run", Route::NotListed),
    ("repository_settings", Route::NotListed),
    ("collaborator", Route::NotListed),
    ("deploy_key", Route::NotListed),
    ("webhook", Route::NotListed),
];

/// An API write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiWrite {
    name: &'static str,
    route: Route,
    /// The agent principal opened the pull request it writes to. `None` for
    /// a write that has no such pull request.
    own: Option<bool>,
}

impl ApiWrite {
    /// The write a scenario names; `own` says who opened its pull request.
    pub fn parse(name: &str, own: bool) -> Option<Self> {
        let (name, route) = OPERATIONS.iter().find(|(known, _)| *known == name)?;
        let on_one = matches!(route, Route::Conversation | Route::Review);
        Some(Self {
            name,
            route: *route,
            own: on_one.then_some(own),
        })
    }

    /// Whether it writes to a pull request that someone opened.
    pub fn has_author(&self) -> bool {
        self.own.is_some()
    }

    /// How the grammar has it asked for, where that is one way only.
    fn protocol(&self) -> Option<Protocol> {
        match self.name {
            "reply" => Some(Protocol::Rest),
            "open" | "resolve_thread" | "unresolve_thread" | "edit" | "mark_ready" => {
                Some(Protocol::Graphql)
            }
            _ => None,
        }
    }
}

/// The two ways to ask GitHub's API for a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Protocol {
    Rest,
    Graphql,
}

/// A write as the relay has parsed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    /// A push, with its commands in order.
    Push(Vec<RefCommand>),
    /// An API write.
    Api(ApiWrite),
}

/// A write that the relay asks about, with its body frozen in held storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The repository it is for.
    pub repository: String,
    /// Its body's length in bytes.
    pub size: u64,
    /// What it asks for.
    pub write: Write,
}

/// Why the relay did not send a write that was released to it (row W4). The
/// closed gate, the fifth cause, goes with a stop (README, reserved).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSent {
    /// Its client went away before the relay began.
    ClientGone,
    /// What the relay holds is not what the release names (`BIND-relay`).
    BindingMismatch,
    /// It has no write token for the bound repository.
    OutOfScope,
    /// That token has expired.
    CredentialExpired,
}

impl NotSent {
    /// Parse a scenario's cause.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "client_gone" => Some(Self::ClientGone),
            "binding_mismatch" => Some(Self::BindingMismatch),
            "out_of_scope" => Some(Self::OutOfScope),
            "credential_expired" => Some(Self::CredentialExpired),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::ClientGone => "client_gone",
            Self::BindingMismatch => "binding_mismatch",
            Self::OutOfScope => "out_of_scope",
            Self::CredentialExpired => "credential_expired",
        }
    }
}

/// What an operation of kind R keeps beside what every operation has.
#[derive(Debug, Clone)]
pub(super) struct Held {
    /// The repository it is for.
    repository: String,
    /// The body's length in bytes.
    size: u64,
    proposed_at: u64,
    /// The policy revision in force then, which an approval binds (section
    /// 4.7.3).
    policy_revision: u64,
    /// What it asks for.
    write: Write,
    /// The relay has reported its client gone.
    pub(super) client_gone: bool,
    /// When the relay reported that it had begun to send it.
    pub(super) begun_at: Option<u64>,
    /// The provider's answer that settled it (rows W5 and W6a).
    pub(super) answer: Option<Answer>,
    /// Its recorded failure says that nothing was applied.
    pub(super) not_applied: bool,
    /// The turn that was running: information only (section 4.7.1).
    pub(super) turn: Option<String>,
}

impl Held {
    pub(super) fn is_push(&self) -> bool {
        matches!(self.write, Write::Push(_))
    }
}

impl Model {
    /// The grant a session opens with (`GRANT-ruleset`): write permission
    /// only for a repository whose check record passed, for that repository
    /// and this App.
    pub(super) fn granted(&self, asked: &Grant) -> Grant {
        asked
            .iter()
            .map(|(name, permission)| {
                let record = self
                    .cfg
                    .repositories
                    .get(name)
                    .copied()
                    .unwrap_or(CheckRecord::Absent);
                let counts = match record {
                    CheckRecord::Passed => true,
                    CheckRecord::Absent => self.has(Fault::NoCheckRecordCounts),
                    CheckRecord::Failed => self.has(Fault::FailedCheckCounts),
                    CheckRecord::OtherRepository => self.has(Fault::CheckOfOtherRepositoryCounts),
                    CheckRecord::OtherApp => self.has(Fault::CheckOfOtherAppCounts),
                };
                let permission = if counts {
                    *permission
                } else {
                    Permission::Read
                };
                (name.clone(), permission)
            })
            .collect()
    }

    /// The relay asks about a write (rows W1 and W1a). `call` is the judge's
    /// label for the relay's request ID, and `instance` the launch whose
    /// relay asks, by default the session's current one.
    pub fn relay_write(
        &mut self,
        s: &str,
        instance: Option<u32>,
        call: &str,
        request: &Request,
    ) -> Effect {
        self.call(|m| {
            let answer = m
                .classify(&request.write)
                .and_then(|class| m.hold_write(s, instance, call, request, class));
            Some(match answer {
                Ok(()) => "held".to_owned(),
                Err(reason) => {
                    if !m.has(Fault::RefusedWriteNotCounted) {
                        m.count(&format!("write_refused_{reason}"));
                    }
                    if m.has(Fault::RefusedWriteIsRecorded) {
                        m.commit(vec![format!("op.denied {call} reason=policy")]);
                    }
                    format!("no {reason}")
                }
            })
        })
    }

    /// Whether the call label names a relay's write, for the adapter.
    pub fn is_write(&self, call: &str) -> bool {
        self.find_op(call)
            .is_some_and(|op| self.ops[op].kind == Kind::R)
    }

    /// Whether the call label names an operation, of this generation or an
    /// earlier one, for the adapter.
    pub fn used_call(&self, call: &str) -> bool {
        self.find_op(call).is_some() || self.earlier_call(call)
    }

    // ----- the write grammars (section 4.7.2) -----------------------------

    /// The class of a write, or why the grammars refuse it.
    fn classify(&self, write: &Write) -> Result<WriteClass, &'static str> {
        match write {
            Write::Push(commands) => self.classify_push(commands),
            Write::Api(api) => self.classify_api(api),
        }
    }

    /// `GRAM-push-class`: the first line that applies decides.
    fn classify_push(&self, commands: &[RefCommand]) -> Result<WriteClass, &'static str> {
        let looked_at = if self.has(Fault::FirstCommandDecides) {
            &commands[..1]
        } else {
            commands
        };
        let refused = looked_at.iter().any(|x| {
            let protected = x.name == "refs/heads/main" && !self.has(Fault::ProtectedRefPushed);
            let other = !x.branch() && !x.tag() && !self.has(Fault::OtherRefPushed);
            protected || other
        });
        let tag = looked_at.iter().any(RefCommand::tag);
        let deletes =
            |of: fn(&RefCommand) -> bool| looked_at.iter().any(|x| x.act == Act::Delete && of(x));
        let branch_deleted = deletes(RefCommand::branch);
        let tag_deleted = deletes(RefCommand::tag) && self.has(Fault::TagDeletionIsBranchDeletion);
        if tag && self.has(Fault::TagBeforeRefusedRef) {
            return Ok(WriteClass::PushTag);
        }
        if refused {
            return Err("refused_ref");
        }
        let deletion_first = branch_deleted && self.has(Fault::DeletionBeforeTag);
        Ok(if tag && !deletion_first && !tag_deleted {
            WriteClass::PushTag
        } else if branch_deleted || tag_deleted {
            WriteClass::PushDelete
        } else {
            WriteClass::Push
        })
    }

    fn classify_api(&self, api: &ApiWrite) -> Result<WriteClass, &'static str> {
        let others = api.own == Some(false) && !self.has(Fault::AuthorIgnored);
        match api.route {
            Route::Open => Ok(WriteClass::PrOpen),
            Route::Conversation | Route::Review if others => Ok(WriteClass::PrOther),
            Route::Conversation => Ok(WriteClass::PrWrite),
            Route::Review => Ok(WriteClass::PrReview),
            Route::Refused if api.name == "approve" && self.has(Fault::ApprovalIsAReview) => {
                Ok(WriteClass::PrReview)
            }
            Route::Refused if self.has(Fault::RefusedRouteAsks) => Ok(WriteClass::PrOther),
            Route::Refused => Err("refused_route"),
            Route::NotListed if self.has(Fault::UnlistedWriteAsks) => Ok(WriteClass::PrWrite),
            Route::NotListed if self.has(Fault::UnlistedIsRefusedRoute) => Err("refused_route"),
            Route::NotListed => Err("not_listed"),
        }
    }

    /// The policy table's R lines (section 3.11).
    pub(super) fn write_policy(&self, class: WriteClass, mode: Mode) -> Policy {
        let by_mode = |mode: Mode| {
            if mode == Mode::Auto {
                Policy::Allow
            } else {
                Policy::Ask
            }
        };
        match class {
            WriteClass::Push if mode == Mode::Auto && self.has(Fault::AutoAsksPush) => Policy::Ask,
            WriteClass::Push if mode == Mode::Agent && self.has(Fault::AgentAllowsPush) => {
                Policy::Allow
            }
            WriteClass::PushDelete if self.has(Fault::BranchDeletionFollowsMode) => by_mode(mode),
            WriteClass::PushTag if self.has(Fault::TagFollowsMode) => by_mode(mode),
            WriteClass::PrOpen if self.has(Fault::OpeningAlwaysAsks) => Policy::Ask,
            WriteClass::PrWrite if self.has(Fault::CommentNeverAsks) => Policy::Allow,
            WriteClass::PrReview if self.has(Fault::ReviewAlwaysAsks) => Policy::Ask,
            WriteClass::PrOther if self.has(Fault::OthersPullRequestFollowsMode) => by_mode(mode),
            WriteClass::Push | WriteClass::PrOpen | WriteClass::PrWrite | WriteClass::PrReview => {
                by_mode(mode)
            }
            WriteClass::PushDelete | WriteClass::PushTag | WriteClass::PrOther => Policy::Ask,
        }
    }

    // ----- rows W1 and W1a (section 4.7.1) ----------------------------------

    /// Row W1, or row W1a's first reason that applies.
    fn hold_write(
        &mut self,
        s: &str,
        instance: Option<u32>,
        call: &str,
        request: &Request,
        class: WriteClass,
    ) -> Result<(), &'static str> {
        let sess = self.session(s).ok_or("gate_closed")?;
        let current = sess.instance;
        let policy_revision = sess.policy_revision;
        let open = sess.state == SessionState::Open && sess.gate_open;
        let of_this_launch =
            instance.is_none_or(|n| n == current) || self.has(Fault::WriteFromAnyLaunch);
        if (!open && !self.has(Fault::WriteAfterGateCloses)) || !of_this_launch {
            return Err("gate_closed");
        }
        let running = self.running_turn(s);
        if running.is_none() && self.has(Fault::WriteNeedsRunningTurn) {
            return Err("gate_closed");
        }
        let hour_is_full = self.over_the_hour(s);
        let limit_first = hour_is_full && self.has(Fault::WriteLimitBeforeTooLarge);
        if self.too_large(s, request) && !limit_first {
            return Err("too_large");
        }
        let held = self.held_bodies(|_| true) + request.size;
        let op = self.ops.len();
        self.ops.push(Op {
            held_write: Some(Held {
                repository: request.repository.clone(),
                size: request.size,
                proposed_at: self.now,
                policy_revision,
                write: request.write.clone(),
                client_gone: false,
                begun_at: None,
                answer: None,
                not_applied: false,
                turn: running.clone(),
            }),
            ..Op::new(s, current, call, Kind::R, Class::Write(class), self.epoch)
        });
        let refusal = if hour_is_full {
            Some("limit")
        } else if let Some(over) = self.over_limits(op) {
            Some(over)
        } else if held > self.cfg.held_installation {
            Some(if self.has(Fault::InstallationBodiesTooLarge) {
                "too_large"
            } else {
                "capacity"
            })
        } else if self.credential_expired(s) {
            Some("credential_expired")
        } else if !self.in_scope(s, &request.repository) {
            Some("out_of_scope")
        } else {
            None
        };
        if let Some(reason) = refusal {
            self.ops.pop();
            return Err(reason);
        }
        if self.has(Fault::WriteSpendsRequest) {
            self.spend_request();
        }
        let mut record = format!(
            "op.proposed {call} class={} repository={}{}",
            class.name(),
            request.repository,
            self.render_write(&request.write)
        );
        if let Some(turn) = running {
            record.push_str(&format!(" turn={turn}"));
        }
        self.begin(op, record);
        Ok(())
    }

    // ----- its release, and its end before it is sent ----------------------

    /// Row W2: the release names the write and carries the digest of its wire
    /// binding, as the relay reported it and `op.proposed` holds it.
    pub(super) fn release_write(&mut self, op: usize) {
        let newest = self
            .ops
            .iter()
            .rposition(|o| o.held_write.is_some() && o.session == self.ops[op].session);
        let binding = if newest != Some(op) && self.has(Fault::ReleaseCarriesOtherDigest) {
            "other"
        } else {
            "same"
        };
        let (s, call) = (self.ops[op].session.clone(), self.ops[op].call.clone());
        self.enqueue(
            &s,
            Dest::Relay,
            format!("relay release {call} binding={binding}"),
            Some(op),
            ActionKind::Release,
        );
    }

    /// The items of check one (`BIND-kernel`) that the rows of other kinds do
    /// not have, but for the credential (item 6): the client is still there
    /// (item 2), and the kernel's own records still say what they said at W1
    /// (items 3 and 7).
    pub(super) fn write_stands(&self, op: usize) -> bool {
        let there = |held: &Held| !held.client_gone;
        self.ops[op].held_write.as_ref().is_some_and(there) && !self.contradicts_itself(op)
    }

    /// Items 3 and 7: the policy revision is not the one recorded at W1, or
    /// the target repository is not in the grant. Row W2b and W1's guard rule
    /// both out, so either is the kernel's own fault.
    fn contradicts_itself(&self, op: usize) -> bool {
        let o = &self.ops[op];
        o.held_write.as_ref().is_some_and(|held| {
            held.policy_revision != self.sessions[&o.session].policy_revision
                || !self.in_scope(&o.session, &held.repository)
        })
    }

    /// A write that check one refused for such a fault is also counted as an
    /// invariant violation, for the kernel's diagnostics.
    pub(super) fn count_contradiction(&mut self, op: usize) {
        if self.contradicts_itself(op) {
            self.count("invariant_violation");
        }
    }

    /// Item 6 of check one.
    pub(super) fn credential_expired_at_dispatch(&self, s: &str) -> bool {
        let late = self.has(Fault::DispatchJudgesCredentialLate);
        self.credential_expired(s)
            && !self.has(Fault::DispatchIgnoresCredential)
            && !(late
                && self.sessions[s]
                    .credential_due
                    .is_some_and(|due| self.now < due))
    }

    /// A change of the session's policy revision, by a command that makes
    /// one. Row W2b: the writes not yet dispatched end in the same step.
    /// `keeps` is the planted bug that leaves them.
    pub(super) fn change_authority(&mut self, s: &str, record: String, keeps: Fault) {
        let everywhere = self.has(Fault::AuthorityChangeReachesEverySession);
        let tools = self.has(Fault::AuthorityChangeEndsTools);
        let mut step = Vec::new();
        if !record.is_empty() {
            step.push(record);
        }
        if self.has(Fault::AuthorityChangeInTwoSteps) {
            self.commit(std::mem::take(&mut step));
        }
        let mut ended = Vec::new();
        for op in 0..self.ops.len() {
            let o = &self.ops[op];
            if !(everywhere || o.session == s) || !(tools || o.held_write.is_some()) {
                continue;
            }
            let reason = match o.state {
                OpState::Proposed | OpState::Awaiting => "authority_changed",
                OpState::Dispatching
                    if self.has(Fault::AuthorityChangeTakesReleaseBack) && self.queued(op) =>
                {
                    "not_sent cause=gate_closed"
                }
                _ => continue,
            };
            let asks = self.has(Fault::AuthorityChangeKeepsWriteThatAsks)
                && self.policy(op) == Policy::Ask;
            if self.has(keeps) || asks {
                continue;
            }
            step.push(format!("op.cancelled {} reason={reason}", o.call));
            self.take_back(op);
            self.ops[op].state = OpState::Cancelled;
            ended.push(op);
        }
        if step.is_empty() {
            return;
        }
        let pos = self.commit(step);
        for op in ended {
            self.ops[op].pos = pos;
            self.answer_refused(op, "authority_changed");
        }
    }

    /// The relay reports that a write's client has gone away: row W3 before
    /// the dispatch, and row W2a while the release is still queued. Of a
    /// release that has left, only the relay knows what became of it, and
    /// this report does not say (section 4.7.1, "Where an R action counts as
    /// sent"), so nothing changes until it reports that.
    pub fn client_gone(&mut self, call: &str) -> Effect {
        self.call(|m| {
            let op = m.find_op(call).expect("the adapter names known writes");
            let queued = m.queued(op);
            if let Some(held) = &mut m.ops[op].held_write {
                held.client_gone = true;
            }
            let how = match m.ops[op].state {
                OpState::Proposed | OpState::Awaiting if m.has(Fault::WriteOutlivesItsClient) => {
                    return None;
                }
                OpState::Proposed | OpState::Awaiting if m.has(Fault::LostClientIsWithdrawal) => {
                    "withdrawn"
                }
                OpState::Proposed | OpState::Awaiting => "client_gone",
                OpState::Dispatching if queued && m.has(Fault::QueuedReleaseOutlivesItsClient) => {
                    return None;
                }
                OpState::Dispatching if queued => {
                    if !m.has(Fault::ReleaseLeavesAfterClientGone) {
                        m.take_back(op);
                    }
                    "not_sent cause=client_gone"
                }
                OpState::Dispatching if m.has(Fault::LostClientIsNotSent) => {
                    "not_sent cause=client_gone"
                }
                _ => return None,
            };
            // The relay knows its client is gone: there is nothing to tell it.
            let pos = m.commit(vec![format!("op.cancelled {call} reason={how}")]);
            m.set_state(op, OpState::Cancelled, pos);
            None
        })
    }

    pub(super) fn held(&mut self, op: usize) -> &mut Held {
        self.ops[op].held_write.as_mut().expect("it is a write")
    }

    /// Whether the write was released to the relay, which has not begun to
    /// send it, for the adapter: only then can the relay say that it did not
    /// send it, or that it begins to.
    pub fn is_released(&self, call: &str) -> bool {
        self.find_op(call).is_some_and(|op| {
            let o = &self.ops[op];
            let waits = |held: &Held| held.begun_at.is_none();
            o.held_write.as_ref().is_some_and(waits) && o.state == OpState::Dispatching && o.sent
        })
    }

    /// The refs of the push that `call` names, in its order; `None` for an
    /// API write.
    pub fn pushed_refs(&self, call: &str) -> Option<Vec<String>> {
        match &self.ops[self.find_op(call)?].held_write.as_ref()?.write {
            Write::Push(commands) => Some(commands.iter().map(|x| x.name.clone()).collect()),
            Write::Api(_) => None,
        }
    }

    /// Whether the provider can give the write such an answer, for the
    /// adapter, or why not.
    pub fn answer_fits(&self, call: &str, answer: &Answer) -> Result<(), &'static str> {
        let held = self
            .find_op(call)
            .and_then(|op| self.ops[op].held_write.as_ref());
        let protocol = match held.map(|held| &held.write) {
            Some(Write::Api(api)) => api.protocol(),
            _ => None,
        };
        match answer {
            Answer::Graphql(..) if protocol != Some(Protocol::Graphql) => {
                Err("'data' answers a write that is asked for by GraphQL only")
            }
            Answer::Status(200..=299) if protocol != Some(Protocol::Rest) => {
                Err("a 2xx 'status' by itself answers a write that is asked for by REST only")
            }
            _ => Ok(()),
        }
    }

    /// Row W4: the relay reports that it did not send a released write.
    pub fn not_sent(&mut self, call: &str, cause: NotSent) -> Effect {
        self.call(|m| {
            if !m.is_released(call) {
                // What was due came first, and ended it (README, reserved).
                return None;
            }
            let op = m.find_op(call).expect("it is released");
            let cause = if m.has(Fault::NotSentNamesOneCause) {
                NotSent::ClientGone
            } else {
                cause
            };
            let (record, state) = if m.has(Fault::NotSentIsUnknown) {
                (
                    format!("op.outcome_unknown {call} reason=relay_no_answer scope=remote"),
                    OpState::Unknown,
                )
            } else {
                (
                    format!("op.cancelled {call} reason=not_sent cause={}", cause.name()),
                    OpState::Cancelled,
                )
            };
            let pos = m.commit(vec![record]);
            m.set_state(op, state, pos);
            if m.has(Fault::NotSentIsReleasedAgain) {
                m.release_write(op);
            }
            None
        })
    }

    /// What the canonical operation says of the write (section 4.7.3), as
    /// far as the judge renders it.
    fn render_write(&self, write: &Write) -> String {
        match write {
            Write::Push(commands) => {
                let moves = !self.has(Fault::TagMoveIsUpdate);
                let list: Vec<String> = commands.iter().map(|x| x.render(moves)).collect();
                format!(" refs={}", list.join(","))
            }
            Write::Api(api) => {
                let author = match api.own {
                    None => "",
                    Some(true) => " author=agent",
                    Some(false) => " author=another",
                };
                format!(" operation={}{author}", api.name)
            }
        }
    }

    /// The caps of section 4.7.2 that are the profile's: one body, the
    /// commands of one push, and all that the session holds.
    fn too_large(&self, s: &str, request: &Request) -> bool {
        let (cap, commands) = match &request.write {
            Write::Push(commands) => (self.cfg.push_body, commands.len()),
            Write::Api(_) if self.has(Fault::ApiBodyHasPushCap) => (self.cfg.push_body, 0),
            Write::Api(_) => (self.cfg.api_body, 0),
        };
        let held = self.held_bodies(|o| o.session == s);
        (request.size > cap && !self.has(Fault::BodyUnbounded))
            || (commands > self.cfg.push_commands && !self.has(Fault::CommandsUnbounded))
            || (held + request.size > self.cfg.held_session
                && !self.has(Fault::HeldBodiesUnbounded))
    }

    /// The bytes held for the writes `of` picks. A body is deleted when its
    /// operation has ended.
    fn held_bodies(&self, of: impl Fn(&Op) -> bool) -> u64 {
        let keeps = self.has(Fault::HeldBodyOutlivesOperation);
        let left = self.has(Fault::HeldBodyOutlivesRestart);
        self.ops
            .iter()
            .filter(|o| {
                let live = matches!(
                    o.state,
                    OpState::Proposed | OpState::Awaiting | OpState::Dispatching
                );
                let behind = left && o.state == OpState::Unknown && o.epoch < self.epoch;
                (live || keeps || behind) && of(o)
            })
            .filter_map(|o| o.held_write.as_ref())
            .map(|held| held.size)
            .sum()
    }

    /// Whether the session has made all the writes it may in an hour.
    fn over_the_hour(&self, s: &str) -> bool {
        let across = self.has(Fault::HourCountsEverySession);
        let forever = self.has(Fault::HourNeverEnds);
        let count = self
            .ops
            .iter()
            .filter(|o| across || o.session == s)
            .filter_map(|o| o.held_write.as_ref())
            .filter(|held| forever || held.proposed_at + HOUR > self.now)
            .count();
        count >= self.cfg.writes_per_hour && !self.has(Fault::HourUnbounded)
    }

    fn credential_expired(&self, s: &str) -> bool {
        let early = if self.has(Fault::CredentialJudgedAtExpiry) {
            0
        } else {
            JUDGED_EARLY
        };
        self.sessions[s]
            .credential_due
            .is_some_and(|due| self.now + early >= due)
    }

    fn in_scope(&self, s: &str, repository: &str) -> bool {
        match self.sessions[s].grant.get(repository) {
            Some(Permission::Write) => true,
            Some(Permission::Read) => self.has(Fault::ReadGrantWrites),
            None => self.has(Fault::WriteOutsideGrant),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::Caller;
    use super::*;
    use crate::config::Config;

    /// A session in Agent mode with one write that waits for the owner.
    fn asked() -> Model {
        let mut model = Model::new(Config::default(), BTreeSet::new());
        let grant = Grant::from([("app".to_owned(), Permission::Write)]);
        let owner = Caller::Owner;
        model.open(
            "s1",
            Mode::Agent,
            &[],
            &[],
            &owner,
            None,
            "",
            None,
            &grant,
            None,
        );
        model.launch("s1", true);
        let request = Request {
            repository: "app".to_owned(),
            size: 1,
            write: Write::Push(vec![
                RefCommand::parse("create refs/heads/topic").expect("a command"),
            ]),
        };
        let held = model.relay_write("s1", None, "w1", &request);
        assert_eq!(held.reply.as_deref(), Some("held"));
        assert_eq!(model.op_state("w1"), Some(OpState::Awaiting));
        model
    }

    /// The owner approves, check one fails, and the violation is counted
    /// `violations` times.
    fn denied(mut model: Model, violations: u64) {
        let answer = model.answer("w1", true, None);
        assert_eq!(answer.reply.as_deref(), Some("ok"));
        assert_eq!(answer.sent, ["relay refuse w1 stale_authority"]);
        assert_eq!(model.op_state("w1"), Some(OpState::Denied));
        assert_eq!(model.counter("invariant_violation"), violations);
    }

    /// Check one (`BIND-kernel`), items 2, 3 and 7. In a correct kernel rows
    /// W2b and W3 and row W1's guard come first, so no scenario can show
    /// these; the test puts the model's records at odds by hand.
    #[test]
    fn check_one_fails_closed_on_what_no_scenario_can_reach() {
        let mut model = asked();
        let approved = model.clone().answer("w1", true, None);
        assert_eq!(approved.sent, ["relay release w1 binding=same"]);

        model.sess("s1").policy_revision += 1;
        denied(model, 1);

        let mut model = asked();
        let read = Permission::Read;
        model.sess("s1").grant.insert("app".to_owned(), read);
        denied(model, 1);

        let mut model = asked();
        model.sess("s1").grant.clear();
        denied(model, 1);

        // A client that has gone is no contradiction.
        let mut model = asked();
        let write = model.ops[0].held_write.as_mut().expect("a write");
        write.client_gone = true;
        denied(model, 0);
    }
}
