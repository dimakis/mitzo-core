//! The writes a session's relay holds (section 4.7): operations of kind R.
//!
//! The relay has parsed a request, and the model says what becomes of it: a
//! refusal by the write grammars (section 4.7.2), a refusal by row W1a, or
//! an operation of one of the seven classes (row W1), which the rows of
//! section 3.2 then decide.

use std::collections::BTreeMap;

use super::{Effect, Mode, Model, Op, OpState, Policy, SessionState};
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

/// What an operation of kind R keeps beside what every operation has.
#[derive(Debug, Clone)]
pub(super) struct Held {
    /// The body's length in bytes.
    size: u64,
    proposed_at: u64,
    /// The turn that was running: information only (section 4.7.1).
    pub(super) turn: Option<String>,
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
                size: request.size,
                proposed_at: self.now,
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
        self.ops
            .iter()
            .filter(|o| {
                let live = matches!(
                    o.state,
                    OpState::Proposed | OpState::Awaiting | OpState::Dispatching
                );
                (live || keeps) && of(o)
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
