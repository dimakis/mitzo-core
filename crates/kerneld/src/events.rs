//! The kernel's durable records as client events (kernel design note,
//! section 3.12; `schemas/client/v1`).
//!
//! The kernel writes [`Step`]s; a client reads [`LoggedEvent`]s. A
//! [`Mapper`] turns each durable step into the events it holds, in order:
//!
//! - **Cursor.** An event's cursor is `c1.<position>.<index>`, where
//!   `<position>` is the step's journal position and `<index>` is the
//!   record's index in `step.records`. A record that is not a client event
//!   leaves its index unused, so the cursors of one step can have gaps.
//! - **Envelope.** `epoch` and `at` are the step's. `session` and
//!   `session_revision` are present exactly on session-scoped events, and
//!   the revision is the session's after the whole step, read from the
//!   mapper's own [`State`], which applies every step with the kernel's own
//!   function ([`State::apply_step`]), as `Kernel::commit` does.
//! - **Identifiers** take the forms of `common.schema.json`: a session and
//!   an approval in decimal, an operation as `g<generation>.<n>`, a turn and
//!   a steer as 32 lower-case hex digits, a digest as `sha256:` and 64 hex
//!   digits.
//! - **Content.** The kernel stores a prompt, a steer's text and a seed as
//!   content records of their own; a client reads them in `data.content` of
//!   the event that carries them (`turn.started`, `turn.waiting`,
//!   `turn.steer`).
//! - **Recorded values.** Where the kernel records a value, the mapper uses
//!   it and never computes it: an input's digest, a launch's digest, an
//!   operation's arguments digest and effect class, a marker directory. The
//!   values it still
//!   computes are marked interim where they are computed.
//! - **Rotation.** A step that begins with `store.rotated` starts a new
//!   generation: the mapper's state starts again from it, as the kernel's
//!   does (section 3.10), so it is the same whether the mapper saw the old
//!   generation or starts from the new one.
//!
//! A record that cannot be represented honestly is a [`MapError`] naming its
//! kind and why; no record that should be an event is ever dropped.
//!
//! - **Command ID** (rule `EV-command-id`): every event of a step a command
//!   caused carries that command's ID, as the step records it.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use mitzo_client_events::event::{self as ce, Event, Scope};
use mitzo_client_events::ids::{
    ApprovalId, CommandId, Day, Digest, GitObject, InvalidValue, Name, OperationId, Origin,
    Principal, SessionId, SteerId, TurnId,
};
use mitzo_client_events::{InvalidEvent, LoggedEvent, Position};
use mitzo_kernel::ids::{self as kid, InstanceNo, OwnerId, ProviderName};
use mitzo_kernel::op::{self as kop, OpId};
use mitzo_kernel::ports::{CredentialProfile, Manifest};
use mitzo_kernel::record::{self as krec, Opener, Record, Step};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::state::{Session, State};
use mitzo_relay_control::write::{BoundCommand, NO_OBJECT, WireBinding};

/// Why a record could not be made into a client event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapFailure {
    /// An identifier, name or digest does not fit its wire form.
    Identifier(InvalidValue),
    /// A number does not fit the wire's type.
    TooLarge {
        /// The member.
        field: &'static str,
        /// The value.
        value: u64,
    },
    /// The record names something the mapper's state does not hold: the
    /// mapper was not given every step from the start of the log.
    Unknown {
        /// What it names: `session`, `turn`, `steer`, `approval` or
        /// `repository`.
        what: &'static str,
        /// Its identifier, in the kernel's form.
        id: String,
    },
    /// The client event needs a value the kernel does not record.
    NotRecorded {
        /// The client event's member.
        field: &'static str,
    },
    /// The kernel's value has no member in the client's closed list.
    NoClientValue {
        /// The client event's member.
        field: &'static str,
        /// The kernel's value.
        value: &'static str,
    },
    /// A content record without, in its step, the record it is content of.
    NoCarrier,
    /// The event built breaks the envelope's rules.
    Envelope(InvalidEvent),
}

impl fmt::Display for MapFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identifier(e) => e.fmt(f),
            Self::TooLarge { field, value } => {
                write!(f, "'{field}' {value} does not fit the wire's type")
            }
            Self::Unknown { what, id } => write!(f, "{what} {id} is not in the mapper's state"),
            Self::NotRecorded { field } => {
                write!(f, "the kernel does not record what '{field}' needs")
            }
            Self::NoClientValue { field, value } => {
                write!(
                    f,
                    "'{field}' has no client value for the kernel's '{value}'"
                )
            }
            Self::NoCarrier => f.write_str("its step holds no record it is content of"),
            Self::Envelope(e) => e.fmt(f),
        }
    }
}

/// The kernel-internal record kinds, which are never client events (the
/// seat's decision D). The list is closed: any other record that cannot be
/// made into a client event is a [`MapError`], never dropped.
///
/// - `budget.day_count`: the day's resumed count, written at start step R1
///   with each session's resumed `budget.count`;
/// - `store.carried_epoch`, `store.carried_abandoned`,
///   `store.carried_budget`: section 3.10's carried list, the state a new
///   generation starts from, handed over by a rotation and not a change of
///   their own;
/// - `serve.list_converted`: a start has converted revision 20's configured
///   serve list once; the grants themselves are its `session.served`
///   records, which are events.
///
/// Not on it, though they have no event of their own: `command.admitted`,
/// which a client gets as the command's receipt, and the content records,
/// which a client reads inside the event that carries them.
pub const NOT_PUBLISHED: [&str; 5] = [
    "budget.day_count",
    "store.carried_epoch",
    "store.carried_abandoned",
    "store.carried_budget",
    "serve.list_converted",
];

/// A step that could not be mapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapError {
    /// One of its records cannot be represented as a client event.
    Record {
        /// The step's journal position.
        position: u64,
        /// The record's index in the step.
        index: usize,
        /// The record's kind, as the kernel names it (`session.opening`).
        kind: &'static str,
        /// Why.
        why: MapFailure,
    },
    /// The step is not after the last step mapped. Nothing was applied.
    OutOfOrder {
        /// The step's journal position.
        position: u64,
        /// The last position mapped.
        last: u64,
    },
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record {
                position,
                index,
                kind,
                why,
            } => write!(f, "{kind} at step {position}, record {index}: {why}"),
            Self::OutOfOrder { position, last } => {
                write!(f, "step {position} is not after step {last}")
            }
        }
    }
}

impl std::error::Error for MapError {}

/// Maps the kernel's durable steps to client events.
///
/// It keeps its own [`State`], applied with the kernel's own function, so a
/// session's revision after each step is exactly the kernel's. It must be
/// given every step of the log from the start, in order: on a kernel start,
/// the steps the kernel replays, then each step as it becomes durable.
#[derive(Debug)]
pub struct Mapper {
    owner: OwnerId,
    state: State,
    reserve: ReserveConfig,
    manifests: BTreeMap<String, Manifest>,
    /// The cursor of each `op.awaiting_approval` event whose operation is
    /// not yet terminal, so a `session.recovery_released` can name it.
    approvals: HashMap<OpId, Position>,
    last: Option<kid::Position>,
}

impl Mapper {
    /// A mapper for `owner`'s installation.
    ///
    /// `reserve` must be the reserve configuration **as the kernel uses
    /// it**: `Kernel::start` sets `reserve.step_framing` to
    /// `Step::framing(owner)` before its first step, and the caller must do
    /// the same, or [`State::apply_step`] charges content differently from
    /// the kernel. `manifests` are the kernel's admitted launch manifests;
    /// they are read only for the start kind of a restart whose record does
    /// not name one (`session.restart_requested`), which the kernel does
    /// not record.
    pub fn new(
        owner: OwnerId,
        reserve: ReserveConfig,
        manifests: BTreeMap<String, Manifest>,
    ) -> Self {
        Self {
            state: State::new(owner.clone()),
            owner,
            reserve,
            manifests,
            approvals: HashMap::new(),
            last: None,
        }
    }

    /// The state after the last step mapped.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The events of one durable step, in record order.
    ///
    /// The step is applied to the mapper's state first, as the kernel
    /// applies it, so every event carries its session's revision after the
    /// step. If a record cannot be represented, the error names it and no
    /// event of the step is returned; the step stays applied, because it is
    /// durable whatever a client can be shown of it.
    pub fn map(
        &mut self,
        position: kid::Position,
        step: &Step,
    ) -> Result<Vec<LoggedEvent>, MapError> {
        if let Some(last) = self.last
            && position <= last
        {
            return Err(MapError::OutOfOrder {
                position: position.0,
                last: last.0,
            });
        }
        // Section 3.10: a new generation's state is its carried records'
        // and nothing else, as `Kernel::rotate_store` and a start over the
        // new generation both build it. Every operation was terminal, so no
        // approval is left to release.
        if matches!(step.records.first(), Some(Record::StoreRotated { .. })) {
            self.state = State::new(self.owner.clone());
            self.approvals.clear();
        }
        self.state.apply_step(&self.reserve, position, step);
        self.last = Some(position);
        let out = self.events(position, step);
        // An operation that has ended can be released by no later step.
        for op in step.records.iter().filter_map(Record::op) {
            if self
                .state
                .ops
                .get(&op)
                .is_none_or(|o| o.state.is_terminal())
            {
                self.approvals.remove(&op);
            }
        }
        out
    }

    fn events(
        &mut self,
        position: kid::Position,
        step: &Step,
    ) -> Result<Vec<LoggedEvent>, MapError> {
        let mut out = Vec::new();
        // Revision 21 (section 3.5): the owner's grants on an open are
        // recorded in `session.opening`, whose client event has no member for
        // them. They reach clients as `session.served`, one for each name,
        // after the step's own events: at indices past the step's last
        // record, so no other event's cursor moves. Only a step that records
        // grants on an open has them.
        let mut granted: Vec<(usize, Event)> = Vec::new();
        for (index, record) in step.records.iter().enumerate() {
            if let Record::SessionOpening { serves, .. } = record {
                for e in serves {
                    let name = name_of(&e.name).map_err(|why| MapError::Record {
                        position: position.0,
                        index,
                        kind: kind(record),
                        why,
                    })?;
                    granted.push((
                        index,
                        Event::SessionServed(ce::SessionServed {
                            name,
                            deliver: e.deliver,
                            restart: e.restart,
                        }),
                    ));
                }
            }
        }
        let records = step.records.iter().enumerate();
        let mapped: Vec<(usize, usize, Option<Event>)> = records
            .map(|(index, record)| {
                self.event(step, record)
                    .map(|e| (index, index, e))
                    .map_err(|why| MapError::Record {
                        position: position.0,
                        index,
                        kind: kind(record),
                        why,
                    })
            })
            .collect::<Result<_, _>>()?;
        let past = step.records.len();
        let extra = granted
            .into_iter()
            .enumerate()
            .map(|(j, (index, e))| (past + j, index, Some(e)));
        for (slot, index, event) in mapped.into_iter().chain(extra) {
            let record = &step.records[index];
            let fail = |why| MapError::Record {
                position: position.0,
                index,
                kind: kind(record),
                why,
            };
            let Some(event) = event else {
                continue;
            };
            let command_id = step
                .command
                .as_ref()
                .map(|c| CommandId::new(c.0.clone()))
                .transpose()
                .map_err(|e| fail(MapFailure::Identifier(e)))?;
            let cursor = Position::new(
                position.0,
                u32::try_from(slot).map_err(|_| {
                    fail(MapFailure::TooLarge {
                        field: "cursor",
                        value: slot as u64,
                    })
                })?,
            );
            let (session, session_revision) = match event.scope() {
                Scope::Installation => (None, None),
                Scope::Session => {
                    let sid = record
                        .session()
                        .ok_or_else(|| fail(MapFailure::NotRecorded { field: "session" }))?;
                    let revision = self.session(sid).map_err(fail)?.revision.0;
                    (Some(session_id(sid).map_err(fail)?), Some(revision))
                }
            };
            let logged = LoggedEvent {
                position: cursor,
                epoch: step.epoch.0,
                at: step.at,
                session,
                session_revision,
                command_id,
                event,
            };
            logged.check().map_err(|e| fail(MapFailure::Envelope(e)))?;
            match record {
                Record::OpAwaitingApproval { op, .. } => {
                    self.approvals.insert(*op, cursor);
                }
                Record::RecoveryReleased { op, .. } => {
                    self.approvals.remove(op);
                }
                _ => {}
            }
            out.push(logged);
        }
        Ok(out)
    }

    fn session(&self, sid: kid::SessionId) -> Result<&Session, MapFailure> {
        self.state
            .sessions
            .get(&sid)
            .ok_or_else(|| MapFailure::Unknown {
                what: "session",
                id: sid.0.to_string(),
            })
    }

    fn steer_turn(&self, steer: kid::TurnId) -> Result<kid::TurnId, MapFailure> {
        self.state
            .steers
            .get(&steer)
            .map(|st| st.turn)
            .ok_or_else(|| MapFailure::Unknown {
                what: "steer",
                id: steer.hex(),
            })
    }

    fn steer_ref(&self, steer: kid::TurnId) -> Result<ce::SteerRef, MapFailure> {
        Ok(ce::SteerRef {
            steer: steer_id(steer)?,
            turn: turn_id(self.steer_turn(steer)?)?,
        })
    }

    /// A turn's input as content: its prompt (for a turn begun by a steer,
    /// the steer's text), with the seed delivered in front of it, if any.
    /// Its digest is the one the record carries.
    fn input(
        &self,
        sid: kid::SessionId,
        turn: kid::TurnId,
        from_steer: bool,
    ) -> Result<ce::InputContent, MapFailure> {
        let prompt = if from_steer {
            self.state.steers.get(&turn).map(|st| st.text.clone())
        } else {
            self.state.turns.get(&turn).and_then(|t| t.prompt.clone())
        }
        .ok_or(MapFailure::NotRecorded { field: "content" })?;
        let seed = match self.state.turns.get(&turn).and_then(|t| t.seed.as_ref()) {
            None => None,
            Some(p) => Some(
                self.session(sid)?
                    .seeds
                    .get(&p.digest)
                    .cloned()
                    .ok_or(MapFailure::NotRecorded { field: "seed" })?,
            ),
        };
        Ok(ce::InputContent { prompt, seed })
    }

    /// Rule `START-kind`: how the next instance starts, as the launch will
    /// decide it from the pending configuration (`reopen`): named, or fresh
    /// when the account changes and the manifest cannot resume across
    /// accounts, or resume.
    ///
    /// Interim: the kernel does not record the start kind a restart that
    /// names none will get, so it is computed here from the manifest, as
    /// the kernel's launch decides it.
    fn pending_start(
        &self,
        sid: kid::SessionId,
        pending: &krec::PendingLaunch,
    ) -> Result<ce::StartKind, MapFailure> {
        if let Some((kind, _)) = &pending.start {
            return Ok(start_kind(*kind));
        }
        let s = self.session(sid)?;
        let changed = pending.account.as_ref().is_some_and(|a| *a != s.account);
        let across = self
            .manifests
            .get(&s.harness)
            .is_some_and(|m| m.capabilities().resume_across_accounts);
        Ok(if changed && !across {
            ce::StartKind::Fresh
        } else {
            ce::StartKind::Resume
        })
    }

    /// Whether an operation is a write (kind R). Its dispatch and its
    /// unknown outcome are recorded as any operation's, and only its kind
    /// says that they are about the relay and GitHub.
    fn is_write(&self, op: OpId) -> bool {
        self.state
            .ops
            .get(&op)
            .is_some_and(|o| o.kind == kop::OpKind::R)
    }

    /// What a write does, for the owner to read before answering (section
    /// 4.7.3, "What the owner sees"): read from the wire binding, which is
    /// what an approval binds, with the repository's name from the session's
    /// grant.
    fn write_content(
        &self,
        sid: kid::SessionId,
        write: &krec::WriteProposal,
    ) -> Result<ce::WriteContent, MapFailure> {
        // The kernel records no write whose binding it could not read.
        let binding = WireBinding::parse(&write.binding)
            .map_err(|_| MapFailure::NotRecorded { field: "write" })?;
        let repository = self
            .session(sid)?
            .network
            .as_ref()
            .and_then(|grant| grant.repository(write.repository))
            .ok_or_else(|| MapFailure::Unknown {
                what: "repository",
                id: write.repository.0.to_string(),
            })?;
        let request = match (binding.commands, binding.operation) {
            (Some(commands), None) => ce::WriteRequest::Push(ce::PushRequest {
                commands: commands
                    .into_iter()
                    .map(push_command)
                    .collect::<Result<_, _>>()?,
            }),
            (None, Some(operation)) => ce::WriteRequest::Api(ce::ApiRequest {
                operation,
                // Each is in the write's own repository, or the binding is
                // refused (`BIND-repo-fence`).
                targets: binding
                    .targets
                    .into_iter()
                    .flatten()
                    .map(|t| ce::WriteTarget {
                        kind: t.kind,
                        number: t.number,
                        author: t.author,
                    })
                    .collect(),
            }),
            _ => return Err(MapFailure::NotRecorded { field: "write" }),
        };
        Ok(ce::WriteContent {
            repository: ce::WriteRepository {
                id: repository.id.0,
                owner: repository.owner.clone(),
                name: repository.name.clone(),
            },
            body_bytes: write.body_len,
            request,
        })
    }

    /// The client event a record is, if it is one.
    fn event(&self, step: &Step, record: &Record) -> Result<Option<Event>, MapFailure> {
        use Record as R;
        let event = match record {
            R::KernelStarted { epoch } => {
                Event::KernelStarted(ce::KernelStarted { epoch: epoch.0 })
            }
            R::SelfTest { passed, unbound } => {
                // A reservation that is a port is an unbound port; anything
                // else (another backend's reservation, or the kernel's
                // "... and N more" when the list was cut) is a failure line.
                let mut unbound_ports = Vec::new();
                let mut failures = Vec::new();
                for u in unbound {
                    match port(u) {
                        Some(p) => unbound_ports.push(p),
                        None => failures.push(format!("unbound reservation: {u}")),
                    }
                }
                Event::KernelSelfTest(ce::KernelSelfTest {
                    passed: *passed,
                    failures,
                    unbound_ports,
                })
            }
            // Not a client event: the receipt is the command's answer
            // (section 3.6, step 10), returned on the wire as `receipt`, and
            // the schema's event list has no type for it.
            R::CommandAdmitted { .. } => return Ok(None),
            R::SessionOpening {
                session,
                instance,
                backend,
                manifest,
                // The launch parameters stay in the kernel: a client sees
                // only their digest, which the kernel records.
                launch: _,
                launch_digest,
                instructions,
                opener,
                config: _,
                launched,
                // Published as `session.served` events after the step's own
                // (see `events`).
                serves: _,
                // The client protocol has no field for it yet.
                network: _,
            } => {
                let s = self.session(*session)?;
                // The same on every instance: the record names it on the
                // first, the state keeps it.
                let (opened_by, opened_for) = match opener.as_ref().unwrap_or(&s.opener) {
                    Opener::Owner => (Principal::Owner, None),
                    Opener::Provider { name, operation } => (
                        Principal::Provider(name_of(name)?),
                        Some(op_id(*operation)?),
                    ),
                };
                let start_kind = match launched {
                    Some(l) => start_kind(l.start),
                    // The first instance has no saved state to resume.
                    None if instance.0 == 1 => ce::StartKind::Fresh,
                    None => {
                        return Err(MapFailure::NotRecorded {
                            field: "start_kind",
                        });
                    }
                };
                Event::SessionOpening(ce::SessionOpening {
                    instance: instance_no(*instance)?,
                    backend: backend.clone(),
                    manifest_digest: digest(manifest)?,
                    launch_digest: digest(launch_digest)?,
                    instructions_digest: Some(digest(instructions)?),
                    mode: mode(s.mode),
                    overrides: s.overrides.iter().map(|t| t.0.clone()).collect(),
                    opened_by,
                    opened_for,
                    start_kind,
                })
            }
            R::SessionOpen { instance, .. } => Event::SessionOpen(ce::SessionOpen {
                instance: instance_no(*instance)?,
            }),
            R::SessionStopping { cause, .. } => Event::SessionStopping(ce::SessionStopping {
                cause: stop_cause(*cause)?,
            }),
            R::SessionQuiesced { reboot, .. } => {
                Event::SessionQuiesced(ce::SessionQuiesced { reboot: *reboot })
            }
            // The client events require the marker directory; the kernel
            // records none only when the backend named none.
            R::SessionUnavailable {
                reason, marker_dir, ..
            } => Event::SessionUnavailable(ce::SessionUnavailable {
                reason: unavailable_reason(reason),
                marker_dir: recorded_marker_dir(marker_dir.as_deref())?,
            }),
            R::SessionAbandoned { marker_dir, .. } => {
                Event::SessionAbandoned(ce::SessionAbandoned {
                    marker_dir: recorded_marker_dir(marker_dir.as_deref())?,
                })
            }
            R::SessionCleanup { .. } => Event::SessionCleanedUp(ce::Empty {}),
            R::SessionClosed { .. } => Event::SessionClosed(ce::Empty {}),
            R::CloseRequested { .. } => Event::SessionCloseRequested(ce::Empty {}),
            R::RestartRequested { session, pending } => {
                Event::SessionRestartRequested(ce::SessionRestartRequested {
                    start_kind: self.pending_start(*session, pending)?,
                })
            }
            // Not a client event: a seed's text is content of the first
            // turn of the fresh launch that delivers it, in that turn's
            // `data.content.seed` (`turn.waiting`, `turn.started`).
            R::ContentSeed { .. } => return Ok(None),
            R::ModeChanged {
                mode: m, policy, ..
            } => Event::SessionModeChanged(ce::SessionModeChanged {
                mode: mode(*m),
                policy_revision: policy.0,
            }),
            // Revision 21 (section 3.5): a name's grants in the session.
            R::SessionServed {
                name,
                deliver,
                restart,
                ..
            } => Event::SessionServed(ce::SessionServed {
                name: name_of(name)?,
                deliver: *deliver,
                restart: *restart,
            }),
            // Revision 21 (section 3.5): the installation's all-sessions
            // grants. Installation events: no session.
            R::GrantAllStarted {
                name,
                deliver,
                restart,
                expires_at,
            } => Event::ServiceGrantAllStarted(ce::ServiceGrantAllStarted {
                name: name_of(name)?,
                deliver: *deliver,
                restart: *restart,
                expires_at: *expires_at,
            }),
            R::GrantAllEnded { name, cause } => {
                Event::ServiceGrantAllEnded(ce::ServiceGrantAllEnded {
                    name: name_of(name)?,
                    cause: match cause {
                        krec::GrantAllEndCause::Expired => ce::GrantAllEndCause::Expired,
                        krec::GrantAllEndCause::Revoked => ce::GrantAllEndCause::Revoked,
                        krec::GrantAllEndCause::Replaced => ce::GrantAllEndCause::Replaced,
                    },
                })
            }
            R::OverridesChanged { tools, policy, .. } => {
                Event::SessionOverridesChanged(ce::SessionOverridesChanged {
                    tools: tools.iter().map(|t| t.0.clone()).collect(),
                    policy_revision: policy.0,
                })
            }
            R::GrantRevoked { expired, .. } => Event::GrantRevoked(ce::GrantRevoked {
                cause: if *expired {
                    ce::RevokeCause::Expiry
                } else {
                    ce::RevokeCause::Owner
                },
            }),
            R::BudgetCap { value, unit: u } => Event::BudgetCap(ce::BudgetCap {
                value: *value,
                unit: unit(*u),
            }),
            R::BudgetSession { value, unit: u, .. } => Event::BudgetSession(ce::BudgetSession {
                value: *value,
                unit: unit(*u),
            }),
            // Row B1. `budget.count` is a session's event; the kernel always
            // records its session and the session's count. The day's
            // resumed count at step R1 is the kernel-internal
            // `budget.day_count`, never published.
            R::BudgetCount {
                session: _,
                day,
                session_count,
                day_count,
                unit: u,
                resumed: _,
            } => Event::BudgetCount(ce::BudgetCount {
                day: accounting_day(day)?,
                unit: unit(*u),
                session_count: *session_count,
                day_count: *day_count,
            }),
            R::BudgetDay {
                day,
                previous_count,
                unit: _,
            } => Event::BudgetDay(ce::BudgetDay {
                day: accounting_day(day)?,
                previous_count: *previous_count,
            }),
            // Row B2. The launch and the turn it was refused in are the
            // kernel's deduplication scope; the event has no member for
            // them.
            R::BudgetRefused { reason, .. } => {
                // The reason's type is the relay channel's, which this
                // crate does not depend on; it is matched by its wire name
                // against the client's closed list, and a name not on it
                // is an error.
                let code = reason.code();
                let reason = ce::BudgetRefusal::ALL
                    .iter()
                    .copied()
                    .find(|r| r.as_str() == code)
                    .ok_or(MapFailure::NoClientValue {
                        field: "reason",
                        value: code,
                    })?;
                Event::BudgetRefused(ce::BudgetRefused { reason })
            }
            // Row B3. `resets_at` is recorded only with `limit_reached`.
            R::UpstreamRefused {
                reason, resets_at, ..
            } => Event::RelayUpstreamRefused(ce::RelayUpstreamRefused {
                reason: upstream_reason(*reason),
                resets_at: *resets_at,
            }),
            // Section 4.3 (revision 21): the record names the credential by
            // its label and kind and never holds its value, so neither does
            // the event.
            R::CredentialIssued {
                label,
                credential_kind,
                profile,
                expiry,
                reenrolment,
                credential,
                ..
            } => Event::RelayCredentialIssued(ce::RelayCredentialIssued {
                label: label.clone(),
                kind: credential_kind.clone(),
                profile: credential_profile(*profile),
                expiry: *expiry,
                reenrolment: *reenrolment,
                credential: Some(crate::state::credential_ref(*credential)),
            }),
            // Section 3.10: the first record of a new generation.
            R::StoreRotated {
                generation,
                previous_digest,
            } => Event::StoreRotated(ce::StoreRotated {
                generation: *generation,
                previous_digest: digest(previous_digest)?,
            }),
            // Kernel-internal records, never client events: exactly the
            // kinds of [`NOT_PUBLISHED`]. They are applied to the mapper's
            // state like any record, so an abandoned session keeps its
            // revisions across a rotation.
            R::BudgetDayCount { .. }
            | R::ServeListConverted {}
            | R::CarriedEpoch { .. }
            | R::CarriedAbandoned { .. }
            | R::CarriedBudget { .. } => {
                debug_assert!(NOT_PUBLISHED.contains(&kind(record)));
                return Ok(None);
            }
            R::OpProposed {
                op,
                session,
                instance,
                turn,
                op_kind,
                tool,
                tool_call,
                args,
                digest: _,
                args_digest,
                class,
                policy,
                held: _,
                write,
            } => {
                let turn = turn.map(turn_id).transpose()?;
                let missing = |field| MapFailure::NotRecorded { field };
                let (kind, tool_call_id, write) = match op_kind {
                    kop::OpKind::K | kop::OpKind::N => {
                        if turn.is_none() {
                            return Err(missing("turn"));
                        }
                        let kind = match op_kind {
                            kop::OpKind::K => ce::OpKind::Kernel,
                            _ => ce::OpKind::Native,
                        };
                        (kind, Some(tool_call.clone()), None)
                    }
                    // Row W1. The turn is the one that was running, if one
                    // was, and no tool call made it.
                    kop::OpKind::R => {
                        let write = write.as_deref().ok_or_else(|| missing("write"))?;
                        (ce::OpKind::Relay, None, Some(write))
                    }
                };
                Event::OpProposed(ce::OpProposed {
                    op: op_id(*op)?,
                    turn,
                    instance: instance_no(*instance)?,
                    tool_call_id,
                    tool: tool.0.clone(),
                    kind,
                    class: match class {
                        kop::EffectClass::ReadOnly => ce::EffectClass::ReadOnly,
                        kop::EffectClass::Effectful => ce::EffectClass::Effectful,
                    },
                    policy_revision: policy.0,
                    arguments_digest: digest(args_digest)?,
                    binding_digest: write.map(|w| digest(&w.binding_digest)).transpose()?,
                    content: Some(ce::ArgumentsContent {
                        arguments: args.clone(),
                        write: write.map(|w| self.write_content(*session, w)).transpose()?,
                    }),
                })
            }
            R::OpAwaitingApproval {
                op,
                approval,
                expiry,
                shown,
                more: _,
                ..
            } => Event::OpAwaitingApproval(ce::OpAwaitingApproval {
                op: op_id(*op)?,
                approval: approval_id(*approval)?,
                expires_at: *expiry,
                shown: shown.iter().map(|o| op_id(*o)).collect::<Result<_, _>>()?,
            }),
            R::OpDispatching {
                op,
                policy,
                provider,
                instance,
                deadline,
                approval,
                ..
            } => Event::OpDispatching(ce::OpDispatching {
                op: op_id(*op)?,
                policy_revision: policy.0,
                target: match provider {
                    Some(p) => ce::DispatchTarget::Provider(name_of(p)?),
                    // Row W2: a relay's launch is its session's instance.
                    None if self.is_write(*op) => {
                        ce::DispatchTarget::Relay(instance_no(*instance)?)
                    }
                    None => ce::DispatchTarget::Instance(instance_no(*instance)?),
                },
                approval: approval.map(approval_id).transpose()?,
                deadline: *deadline,
            }),
            R::OpDenied {
                op, reason, rule, ..
            } => Event::OpDenied(ce::OpDenied {
                op: op_id(*op)?,
                reason: deny_reason(*reason),
                rule: rule.clone(),
            }),
            R::OpCancelled {
                op,
                reason,
                not_sent,
                ..
            } => Event::OpCancelled(ce::OpCancelled {
                op: op_id(*op)?,
                cancellation: cancellation(*reason, *not_sent)?,
            }),
            R::OpCompleted { op, result, .. } => Event::OpCompleted(op_result(*op, result)?),
            R::OpFailed {
                op,
                result,
                not_applied,
                ..
            } => {
                let r = op_result(*op, result)?;
                Event::OpFailed(ce::OpFailed {
                    op: r.op,
                    not_applied: *not_applied,
                    result: r.result,
                    content: r.content,
                })
            }
            R::OpInterrupted { op, .. } => Event::OpInterrupted(ce::OpRef { op: op_id(*op)? }),
            R::OpOutcomeUnknown {
                op, reason, local, ..
            } => Event::OpOutcomeUnknown(ce::OpOutcomeUnknown {
                op: op_id(*op)?,
                reason: unknown_reason(*reason),
                // Rows W6 and W8: a write's effect is at GitHub, and the
                // record says only that it is not in the session.
                locality: if self.is_write(*op) {
                    ce::Locality::Remote
                } else if *local {
                    ce::Locality::Local
                } else {
                    ce::Locality::External
                },
            }),
            R::OpReconciled {
                op,
                ok,
                result,
                not_applied,
                ..
            } => {
                // Row 18: the result arrived at or after the deadline its
                // dispatch recorded. Interim until kernel note r21 settles
                // it: the kernel does not record `late`, so it is computed
                // here from the dispatch's deadline and the step's time.
                let late = self
                    .state
                    .ops
                    .get(op)
                    .and_then(|o| o.deadline)
                    .is_some_and(|d| step.at >= d);
                let r = op_result(*op, result)?;
                Event::OpReconciled(ce::OpReconciled {
                    op: r.op,
                    outcome: if *ok {
                        ce::Outcome::Completed
                    } else {
                        ce::Outcome::Failed
                    },
                    late,
                    not_applied: *not_applied,
                    result: r.result,
                    content: r.content,
                })
            }
            R::OpAcknowledged { op, .. } => {
                Event::OpUnknownAcknowledged(ce::OpRef { op: op_id(*op)? })
            }
            R::OpQueryAnswer { op, answer, .. } => Event::OpQueryAnswer(ce::OpQueryAnswer {
                op: op_id(*op)?,
                answer: match answer {
                    kop::QueryAnswer::NotFound => ce::QueryAnswer::NotFound,
                    kop::QueryAnswer::StillRunning => ce::QueryAnswer::StillRunning,
                },
            }),
            R::RecoveryReleased { op, up_to, .. } => {
                // `up_to` is the step the approval was raised at; on the
                // wire it is that approval's own cursor.
                let up_to = self
                    .approvals
                    .get(op)
                    .copied()
                    .filter(|p| p.seq == up_to.0)
                    .ok_or_else(|| MapFailure::Unknown {
                        what: "approval",
                        id: op.to_string(),
                    })?;
                Event::SessionRecoveryReleased(ce::SessionRecoveryReleased {
                    op: op_id(*op)?,
                    up_to,
                })
            }
            R::AdapterViolation { instance, .. } => {
                Event::AdapterProtocolViolation(ce::AdapterProtocolViolation {
                    instance: instance_no(*instance)?,
                })
            }
            R::ProviderViolation { provider, .. } => {
                Event::ProviderProtocolViolation(ce::ProviderProtocolViolation {
                    provider: name_of(provider)?,
                })
            }
            R::TurnStarted {
                session,
                turn,
                origin: o,
                digest: d,
                from_steer,
            } => Event::TurnStarted(ce::TurnStarted {
                turn: turn_id(*turn)?,
                origin: origin(o)?,
                // Row T10: the turn's ID is the steer's.
                from_steer: if *from_steer {
                    Some(steer_id(*turn)?)
                } else {
                    None
                },
                input_digest: digest(d)?,
                content: Some(self.input(*session, *turn, *from_steer)?),
            }),
            R::TurnWaiting {
                session,
                turn,
                origin: o,
                digest: d,
            } => Event::TurnWaiting(ce::TurnWaiting {
                turn: turn_id(*turn)?,
                origin: origin(o)?,
                input_digest: digest(d)?,
                content: Some(self.input(*session, *turn, false)?),
            }),
            R::TurnSteer {
                turn,
                steer,
                origin: o,
                digest: d,
                ..
            } => {
                let text = step
                    .records
                    .iter()
                    .find_map(|r| match r {
                        R::ContentSteer { steer: s, text, .. } if s == steer => Some(text.clone()),
                        _ => None,
                    })
                    .ok_or(MapFailure::NotRecorded { field: "content" })?;
                Event::TurnSteer(ce::TurnSteer {
                    steer: steer_id(*steer)?,
                    turn: turn_id(*turn)?,
                    origin: origin(o)?,
                    content_digest: digest(d)?,
                    content: Some(ce::SteerContent { text }),
                })
            }
            // Not a client event: a steer's text is `turn.steer`'s
            // `data.content`, written in the same step.
            R::ContentSteer { steer, .. } => {
                let carried = step
                    .records
                    .iter()
                    .any(|r| matches!(r, R::TurnSteer { steer: s, .. } if s == steer));
                return if carried {
                    Ok(None)
                } else {
                    Err(MapFailure::NoCarrier)
                };
            }
            R::SteerWritten { steer, .. } => Event::SteerWritten(self.steer_ref(*steer)?),
            R::SteerTaken { steer, .. } => Event::SteerTaken(self.steer_ref(*steer)?),
            R::SteerBecameTurn { steer, .. } => Event::SteerBecameTurn(ce::SteerBecameTurn {
                steer: steer_id(*steer)?,
                turn: turn_id(self.steer_turn(*steer)?)?,
                // Row T10: the turn it became has the steer's ID.
                new_turn: turn_id(*steer)?,
            }),
            R::SteerDiscarded { steer, cause, .. } => {
                let r = self.steer_ref(*steer)?;
                Event::SteerDiscarded(ce::SteerDiscarded {
                    steer: r.steer,
                    turn: r.turn,
                    cause: discard_cause(*cause),
                })
            }
            R::SteerNotDelivered { steer, .. } => Event::SteerNotDelivered(self.steer_ref(*steer)?),
            R::SteerDeliveryUnknown { steer, .. } => {
                Event::SteerDeliveryUnknown(self.steer_ref(*steer)?)
            }
            R::ContentOutput {
                turn,
                kind: k,
                text,
                ..
            } => Event::TurnContent(ce::TurnContent {
                turn: turn_id(*turn)?,
                kind: match k {
                    krec::ContentKind::Output => ce::ContentKind::Assistant,
                    krec::ContentKind::Usage => ce::ContentKind::Usage,
                    krec::ContentKind::Compaction => ce::ContentKind::Compaction,
                },
                op: None,
                content: Some(ce::DisplayContent {
                    body: serde_json::Value::String(text.clone()),
                }),
            }),
            R::TurnCancelling {
                turn,
                cause,
                deadline,
                ..
            } => Event::TurnCancelling(ce::TurnCancelling {
                turn: turn_id(*turn)?,
                cause: match cause {
                    kop::TurnCancelCause::Owner => ce::CancelCause::Owner,
                    kop::TurnCancelCause::Close => ce::CancelCause::Close,
                    kop::TurnCancelCause::Restart => ce::CancelCause::Restart,
                    kop::TurnCancelCause::OpDeadline => ce::CancelCause::OpDeadline,
                    kop::TurnCancelCause::Limit => ce::CancelCause::ContentLimit,
                    kop::TurnCancelCause::ToolLimit => ce::CancelCause::ToolLimit,
                },
                deadline: *deadline,
            }),
            R::TurnEnded { turn, reason, .. } => Event::TurnEnded(ce::TurnEnded {
                turn: turn_id(*turn)?,
                reason: match reason {
                    kop::TurnEndReason::Completed => ce::TurnEndReason::Completed,
                    kop::TurnEndReason::Cancelled => ce::TurnEndReason::Cancelled,
                    kop::TurnEndReason::Failed => ce::TurnEndReason::Failed,
                    kop::TurnEndReason::Limit => ce::TurnEndReason::Limit,
                    kop::TurnEndReason::KernelRestart => ce::TurnEndReason::KernelRestart,
                },
            }),
            // Not a client event: a prompt is `data.content.prompt` of the
            // `turn.started` or `turn.waiting` written in the same step.
            R::ContentInput { turn, .. } => {
                let carried = step.records.iter().any(|r| {
                    matches!(r, R::TurnStarted { turn: t, .. } | R::TurnWaiting { turn: t, .. } if t == turn)
                });
                return if carried {
                    Ok(None)
                } else {
                    Err(MapFailure::NoCarrier)
                };
            }
        };
        Ok(Some(event))
    }
}

/// A record's kind, as the kernel names it on disk.
fn kind(record: &Record) -> &'static str {
    use Record as R;
    match record {
        R::KernelStarted { .. } => "kernel.started",
        R::SelfTest { .. } => "kernel.self_test",
        R::CommandAdmitted { .. } => "command.admitted",
        R::SessionOpening { .. } => "session.opening",
        R::SessionOpen { .. } => "session.open",
        R::SessionStopping { .. } => "session.stopping",
        R::SessionQuiesced { .. } => "session.quiesced",
        R::SessionUnavailable { .. } => "session.unavailable",
        R::SessionCleanup { .. } => "session.cleanup",
        R::SessionClosed { .. } => "session.closed",
        R::SessionAbandoned { .. } => "session.abandoned",
        R::CloseRequested { .. } => "session.close_requested",
        R::RestartRequested { .. } => "session.restart_requested",
        R::ContentSeed { .. } => "content.seed",
        R::ModeChanged { .. } => "session.mode_changed",
        R::OverridesChanged { .. } => "session.overrides_changed",
        R::SessionServed { .. } => "session.served",
        R::ServeListConverted {} => "serve.list_converted",
        R::GrantAllStarted { .. } => "service.grant_all_started",
        R::GrantAllEnded { .. } => "service.grant_all_ended",
        R::GrantRevoked { .. } => "grant.revoked",
        R::BudgetCap { .. } => "budget.cap",
        R::BudgetSession { .. } => "budget.session",
        R::BudgetCount { .. } => "budget.count",
        R::BudgetDayCount { .. } => "budget.day_count",
        R::BudgetDay { .. } => "budget.day",
        R::BudgetRefused { .. } => "budget.refused",
        R::UpstreamRefused { .. } => "relay.upstream_refused",
        R::CredentialIssued { .. } => "relay.credential_issued",
        R::StoreRotated { .. } => "store.rotated",
        R::CarriedEpoch { .. } => "store.carried_epoch",
        R::CarriedAbandoned { .. } => "store.carried_abandoned",
        R::CarriedBudget { .. } => "store.carried_budget",
        R::OpProposed { .. } => "op.proposed",
        R::OpAwaitingApproval { .. } => "op.awaiting_approval",
        R::OpDispatching { .. } => "op.dispatching",
        R::OpDenied { .. } => "op.denied",
        R::OpCancelled { .. } => "op.cancelled",
        R::OpCompleted { .. } => "op.completed",
        R::OpFailed { .. } => "op.failed",
        R::OpInterrupted { .. } => "op.interrupted",
        R::OpOutcomeUnknown { .. } => "op.outcome_unknown",
        R::OpReconciled { .. } => "op.reconciled",
        R::OpAcknowledged { .. } => "op.unknown_acknowledged",
        R::OpQueryAnswer { .. } => "op.query_answer",
        R::RecoveryReleased { .. } => "session.recovery_released",
        R::AdapterViolation { .. } => "adapter.protocol_violation",
        R::ProviderViolation { .. } => "provider.protocol_violation",
        R::TurnStarted { .. } => "turn.started",
        R::TurnWaiting { .. } => "turn.waiting",
        R::TurnSteer { .. } => "turn.steer",
        R::ContentSteer { .. } => "content.steer",
        R::SteerWritten { .. } => "steer.written",
        R::SteerTaken { .. } => "steer.taken",
        R::SteerBecameTurn { .. } => "steer.became_turn",
        R::SteerDiscarded { .. } => "steer.discarded",
        R::SteerNotDelivered { .. } => "steer.not_delivered",
        R::SteerDeliveryUnknown { .. } => "steer.delivery_unknown",
        R::ContentOutput { .. } => "content.output",
        R::TurnCancelling { .. } => "turn.cancelling",
        R::TurnEnded { .. } => "turn.ended",
        R::ContentInput { .. } => "content.input",
    }
}

// ---- Identifiers and digests ------------------------------------------------

fn session_id(s: kid::SessionId) -> Result<SessionId, MapFailure> {
    SessionId::new(s.0.to_string()).map_err(MapFailure::Identifier)
}

fn op_id(op: OpId) -> Result<OperationId, MapFailure> {
    OperationId::new(op.to_string()).map_err(MapFailure::Identifier)
}

fn approval_id(a: kop::ApprovalId) -> Result<ApprovalId, MapFailure> {
    ApprovalId::new(a.0.to_string()).map_err(MapFailure::Identifier)
}

fn turn_id(t: kid::TurnId) -> Result<TurnId, MapFailure> {
    TurnId::new(t.hex()).map_err(MapFailure::Identifier)
}

fn steer_id(t: kid::TurnId) -> Result<SteerId, MapFailure> {
    SteerId::new(t.hex()).map_err(MapFailure::Identifier)
}

fn name_of(n: &ProviderName) -> Result<Name, MapFailure> {
    Name::new(n.0.clone()).map_err(MapFailure::Identifier)
}

fn digest(d: &krec::Digest) -> Result<Digest, MapFailure> {
    let mut s = String::with_capacity(7 + 64);
    s.push_str("sha256:");
    for b in d.0 {
        s.push_str(&format!("{b:02x}"));
    }
    Digest::new(s).map_err(MapFailure::Identifier)
}

fn instance_no(i: InstanceNo) -> Result<u32, MapFailure> {
    u32::try_from(i.0).map_err(|_| MapFailure::TooLarge {
        field: "instance",
        value: i.0,
    })
}

/// A reservation that is a port, in canonical decimal.
fn port(s: &str) -> Option<u16> {
    let canonical =
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    if canonical { s.parse().ok() } else { None }
}

fn origin(o: &kop::Origin) -> Result<Origin, MapFailure> {
    Ok(match o {
        kop::Origin::Owner => Origin::Owner,
        kop::Origin::Agent { session } => Origin::Agent(session_id(*session)?),
        kop::Origin::Service { name } => Origin::Service(name_of(name)?),
    })
}

// ---- Closed lists -----------------------------------------------------------

fn mode(m: krec::Mode) -> ce::Mode {
    match m {
        krec::Mode::Ask => ce::Mode::Ask,
        krec::Mode::Agent => ce::Mode::Agent,
        krec::Mode::Auto => ce::Mode::Auto,
    }
}

fn start_kind(k: krec::StartKind) -> ce::StartKind {
    match k {
        krec::StartKind::Resume => ce::StartKind::Resume,
        krec::StartKind::Fresh => ce::StartKind::Fresh,
    }
}

fn unit(u: krec::Unit) -> ce::BudgetUnit {
    match u {
        krec::Unit::Requests => ce::BudgetUnit::Requests,
    }
}

fn stop_cause(c: krec::StopCause) -> Result<ce::StopCause, MapFailure> {
    use krec::StopCause as K;
    Ok(match c {
        K::Close => ce::StopCause::Close,
        K::Restart => ce::StopCause::Restart,
        K::Revoked => ce::StopCause::Revoked,
        K::GrantExpired => ce::StopCause::GrantExpired,
        K::LaunchFailed => ce::StopCause::LaunchFailed,
        K::LaunchDeadline => ce::StopCause::LaunchDeadline,
        K::HarnessLost => ce::StopCause::HarnessLost,
        K::ProtocolViolation => ce::StopCause::ProtocolViolation,
        K::SteerUnresolved => ce::StopCause::SteerUnresolved,
        K::CancelDeadline => ce::StopCause::CancelDeadline,
        K::RelayFailed => ce::StopCause::RelayFailed,
        K::Retry => ce::StopCause::Retry,
        K::InterruptCannotStop => ce::StopCause::InterruptCannotStop,
        K::CredentialUnavailable => ce::StopCause::CredentialUnavailable,
    })
}

fn credential_profile(p: CredentialProfile) -> ce::CredentialProfile {
    match p {
        CredentialProfile::Model => ce::CredentialProfile::Model,
        CredentialProfile::Github => ce::CredentialProfile::Github,
    }
}

pub(crate) fn unavailable_reason(r: &krec::UnavailableReason) -> ce::UnavailableReason {
    use krec::UnavailableReason as K;
    match r {
        K::NotQuiesced => ce::UnavailableReason::NotQuiesced,
        K::MembershipUnknown => ce::UnavailableReason::MembershipUnknown,
        K::SelfTest => ce::UnavailableReason::SelfTest,
        K::Relay => ce::UnavailableReason::Relay,
    }
}

/// Rows S6 and S11: the marker directory the record carries. The client
/// events require one; the kernel records none only when the backend named
/// none.
fn recorded_marker_dir(d: Option<&str>) -> Result<String, MapFailure> {
    d.map(str::to_owned).ok_or(MapFailure::NotRecorded {
        field: "marker_dir",
    })
}

pub(crate) fn upstream_reason(r: krec::UpstreamReason) -> ce::UpstreamRefusal {
    use krec::UpstreamReason as K;
    match r {
        K::CredentialRefused => ce::UpstreamRefusal::CredentialRefused,
        K::CredentialExpired => ce::UpstreamRefusal::CredentialExpired,
        K::PermissionRefused => ce::UpstreamRefusal::PermissionRefused,
        K::LimitReached => ce::UpstreamRefusal::LimitReached,
    }
}

/// The accounting day, `YYYY-MM-DD`, in its checked wire form.
fn accounting_day(d: &str) -> Result<Day, MapFailure> {
    Day::new(d).map_err(MapFailure::Identifier)
}

fn discard_cause(c: kop::DiscardCause) -> ce::DiscardCause {
    use kop::DiscardCause as K;
    match c {
        K::LeftOver => ce::DiscardCause::LeftOver,
        K::Stopped => ce::DiscardCause::Stopped,
        K::KernelRestart => ce::DiscardCause::KernelRestart,
        K::Refused => ce::DiscardCause::Refused,
    }
}

fn deny_reason(r: kop::DenyReason) -> ce::DenyReason {
    use kop::DenyReason as K;
    match r {
        K::Policy => ce::DenyReason::Policy,
        K::Approver => ce::DenyReason::Approver,
        K::Expired => ce::DenyReason::Expired,
        K::StaleAuthority => ce::DenyReason::StaleAuthority,
        K::ProviderUnavailable => ce::DenyReason::ProviderUnavailable,
        K::KernelRestart => ce::DenyReason::KernelRestart,
    }
}

/// `op.cancelled`: before dispatch (row 10) with a reason, or taken back by
/// the send gate (row 29) with a cause. The kernel records one cause for
/// both; a cause the row's closed list does not have is an error.
fn cancellation(c: kop::CancelCause, not_sent: bool) -> Result<ce::Cancellation, MapFailure> {
    use kop::CancelCause as K;
    let no_value = |field, value| MapFailure::NoClientValue { field, value };
    if not_sent {
        return Ok(ce::Cancellation::NotSent(match c {
            K::TurnCancelled => ce::NotSentCause::TurnCancelled,
            K::TurnEnded => ce::NotSentCause::TurnEnded,
            K::Withdrawn => ce::NotSentCause::Withdrawn,
            K::InBandCancelled => ce::NotSentCause::InBandCancelled,
            K::Deadline => ce::NotSentCause::Deadline,
            K::ProviderDisconnected => ce::NotSentCause::ProviderDisconnected,
            K::GateClosed => ce::NotSentCause::GateClosed,
            K::ResultBeforeSend => ce::NotSentCause::ResultBeforeSend,
            K::SessionStopped => return Err(no_value("cause", "session_stopped")),
        }));
    }
    Ok(ce::Cancellation::BeforeDispatch(match c {
        K::TurnCancelled => ce::CancelledReason::TurnCancelled,
        K::TurnEnded => ce::CancelledReason::TurnEnded,
        K::SessionStopped => ce::CancelledReason::SessionStopped,
        K::Withdrawn => ce::CancelledReason::Withdrawn,
        K::InBandCancelled => return Err(no_value("reason", "in_band_cancelled")),
        K::Deadline => return Err(no_value("reason", "deadline")),
        K::ProviderDisconnected => return Err(no_value("reason", "provider_disconnected")),
        K::GateClosed => return Err(no_value("reason", "gate_closed")),
        K::ResultBeforeSend => return Err(no_value("reason", "result_before_send")),
    }))
}

fn unknown_reason(r: kop::UnknownReason) -> ce::UnknownReason {
    use kop::UnknownReason as K;
    match r {
        K::Timeout => ce::UnknownReason::Timeout,
        K::ProviderProtocol => ce::UnknownReason::ProviderProtocol,
        K::NoResult => ce::UnknownReason::NoResult,
        K::HarnessLost => ce::UnknownReason::HarnessLost,
        K::Revoked => ce::UnknownReason::Revoked,
        K::ProtocolViolation => ce::UnknownReason::ProtocolViolation,
        K::SessionStopped => ce::UnknownReason::SessionStopped,
        K::KernelRestart => ce::UnknownReason::KernelRestart,
    }
}

/// One command of a push. Git names "no object" by an all-zero ID, and the
/// client wire leaves the member out.
fn push_command(c: BoundCommand) -> Result<ce::PushCommand, MapFailure> {
    let object = |id: String| {
        (id != NO_OBJECT)
            .then(|| GitObject::new(id))
            .transpose()
            .map_err(MapFailure::Identifier)
    };
    Ok(ce::PushCommand {
        name: c.name,
        old: object(c.old)?,
        new: object(c.new)?,
    })
}

/// A bounded result: what is known of it, and its stored text as content.
fn op_result(op: OpId, r: &kop::BoundedResult) -> Result<ce::OpResult, MapFailure> {
    Ok(ce::OpResult {
        op: op_id(op)?,
        result: ce::ResultMeta {
            digest: digest(&r.digest)?,
            length: r.len,
            truncated: r.truncated,
        },
        content: Some(ce::ResultContent {
            result: serde_json::Value::String(r.content.clone()),
        }),
    })
}
