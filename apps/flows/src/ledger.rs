//! The run ledger (docs/flows.md section 6.4; slice 4b of section 11): a
//! durable, append-only record of each run on the `journal` crate, with the
//! orchestration specification's storage rules.
//!
//! - **One writer.** A [`Ledger`] owns its journal; the runner is its only
//!   caller.
//! - **Written and flushed before acting.** [`Ledger::write`] appends one
//!   record and flushes; it returns only once the device acknowledged it,
//!   so an intent is durable before the action it authorises is taken.
//! - **A failed write stops the runner.** The journal's fail-stop latch
//!   trips on the first device error, and every later write is refused
//!   without touching the device; [`LedgerError`] names the stage.
//! - **Damage is refused, not skipped.** [`Ledger::open`] refuses a log the
//!   journal cannot recover, and a record it cannot read
//!   ([`LedgerError::Damaged`]); a torn, unacknowledged tail is the only
//!   thing dropped, as the journal's recovery says.
//!
//! Each record is one journal envelope (version [`ENVELOPE_VERSION`]) whose
//! payload is the JSON of `schemas/flows/v1/record.schema.json`: `seq`,
//! `at`, `run`, `record` and `data`. `seq` is the journal's sequence number.
//! The typed form is [`Record`] and its [`Entry`]. This slice writes the
//! records of starting, handing over, restarting and stopping; the step
//! records that need the context recipes and reports (`report_accepted`,
//! `step_ended`, `gate_read`, `override`, the scorecard and late fields)
//! are written by later slices, and a ledger holding one is read back as
//! [`Entry::Other`], kept and not interpreted here.

use mitzo_journal::{
    AppendError, CreateOptions, Envelope, FailStop, FlushError, Funding, Journal, OpenError,
    StorageDevice,
};
use serde_json::{Map, Value, json};

use crate::lists::{StepKindName, StopRule, TaskClass};

/// The version of the envelope a ledger record is written in.
pub const ENVELOPE_VERSION: u16 = 1;

/// Bytes kept free for records that settle work already started: outcomes,
/// stop intents, cancel answers and run states. A record that creates work
/// (a start, a step intent, a hand-over or a restart intent) is refused
/// before it would leave less than this.
pub const RESERVE: u64 = 64 * 1024;

/// The recorded draw of a trial assignment (section 9): the seed, the block
/// and the draw within it, so the assignment can be checked afterwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrialDraw {
    pub seed: String,
    pub block: u64,
    pub draw: u64,
}

/// How a run was assigned its version (section 9). A trial assignment
/// carries its draw, which `run_started` records (the record schema requires
/// it for `trial_draw`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Assignment {
    Default,
    TrialDraw(TrialDraw),
    Picked,
}

impl Assignment {
    fn as_str(&self) -> &'static str {
        match self {
            Assignment::Default => "default",
            Assignment::TrialDraw(_) => "trial_draw",
            Assignment::Picked => "picked",
        }
    }

    /// Reads the assignment and, for a trial, its draw from `run_started`'s data.
    fn parse(d: &Value) -> Result<Self, String> {
        Ok(match s(d, "assignment")?.as_str() {
            "default" => Assignment::Default,
            "trial_draw" => {
                let t = &d["trial"];
                if !t.is_object() {
                    return Err("trial_draw without its trial".into());
                }
                Assignment::TrialDraw(TrialDraw {
                    seed: s(t, "seed")?,
                    block: u(t, "block")?,
                    draw: u(t, "draw")?,
                })
            }
            "picked" => Assignment::Picked,
            _ => return Err("unknown assignment".into()),
        })
    }
}

/// One role's open and grant at the start, each with its stable ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opens {
    pub role: String,
    pub open_id: String,
    pub grant_id: String,
}

/// The start intent (section 6.2, step 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunStarted {
    pub flow_id: String,
    pub version: u64,
    pub digest: String,
    pub work_item: String,
    pub task_class: TaskClass,
    pub repository: String,
    pub assignment: Assignment,
    pub deadline_at: u64,
    pub opens: Vec<Opens>,
}

/// The gateway's report of one open's or grant's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartOutcome {
    Confirmed { session: Option<String> },
    Refused { reason: String },
    NotReceived,
}

/// What the inbox said of a hand-over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoverOutcome {
    Accepted,
    Refused { reason: String },
    Unknown,
}

/// The kernel's outcome of a fresh start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestartOutcome {
    Done,
    Refused { reason: String },
    NotReceived,
}

/// The inbox's answer to cancelling a hand-over by its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelAnswer {
    Prevented,
    Delivered,
    Unknown,
}

impl CancelAnswer {
    fn as_str(self) -> &'static str {
        match self {
            CancelAnswer::Prevented => "prevented",
            CancelAnswer::Delivered => "delivered",
            CancelAnswer::Unknown => "unknown",
        }
    }

    /// Whether the answer settles the hand-over for a stop.
    pub fn settles(self) -> bool {
        !matches!(self, CancelAnswer::Unknown)
    }
}

/// Why a run is stopping: a stop rule, or the owner's cancel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopCause {
    Rule(StopRule),
    OwnerCancel { command: String },
}

/// Why a run waits on something other than its step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitingReason {
    StartUnconfirmed,
    DeliveryUnknown,
}

impl WaitingReason {
    fn as_str(self) -> &'static str {
        match self {
            WaitingReason::StartUnconfirmed => "start_unconfirmed",
            WaitingReason::DeliveryUnknown => "delivery_unknown",
        }
    }
}

/// A run's state (section 3), as a `run_state` record carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunState {
    Starting,
    Running { step: String },
    Waiting(WaitingReason),
    ReadyToLand,
    Stopped(StopRule),
    Cancelled,
    Failed { step: Option<String>, code: String },
}

impl RunState {
    /// Whether the run has ended.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            RunState::ReadyToLand
                | RunState::Stopped(_)
                | RunState::Cancelled
                | RunState::Failed { .. }
        )
    }
}

/// One record's typed content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    RunStarted(RunStarted),
    StartOutcome {
        id: String,
        outcome: StartOutcome,
    },
    StepIntent {
        execution: String,
        step: String,
        kind: StepKindName,
        round: Option<u64>,
        head: Option<String>,
    },
    HandoverIntent {
        execution: String,
        session: String,
    },
    HandoverOutcome {
        execution: String,
        outcome: HandoverOutcome,
    },
    RestartIntent {
        restart_id: String,
        role: String,
        session: String,
    },
    RestartOutcome {
        restart_id: String,
        outcome: RestartOutcome,
    },
    StopIntent {
        stop_id: String,
        cause: StopCause,
    },
    CancelSettled {
        execution: String,
        answer: CancelAnswer,
    },
    RunState(RunState),
    /// A record of a type a later slice writes, kept as read.
    Other {
        record: String,
        data: Value,
    },
}

impl Entry {
    /// The record's type in the schema.
    pub fn record_type(&self) -> &str {
        match self {
            Entry::RunStarted(_) => "run_started",
            Entry::StartOutcome { .. } => "start_outcome",
            Entry::StepIntent { .. } => "step_intent",
            Entry::HandoverIntent { .. } => "handover_intent",
            Entry::HandoverOutcome { .. } => "handover_outcome",
            Entry::RestartIntent { .. } => "restart_intent",
            Entry::RestartOutcome { .. } => "restart_outcome",
            Entry::StopIntent { .. } => "stop_intent",
            Entry::CancelSettled { .. } => "cancel_settled",
            Entry::RunState(_) => "run_state",
            Entry::Other { record, .. } => record,
        }
    }

    /// Whether the record creates work, and so may not use the reserve.
    fn creates_work(&self) -> bool {
        matches!(
            self,
            Entry::RunStarted(_)
                | Entry::StepIntent { .. }
                | Entry::HandoverIntent { .. }
                | Entry::RestartIntent { .. }
        )
    }

    fn data(&self) -> Value {
        match self {
            Entry::RunStarted(r) => {
                let mut v = json!({
                    "flow_id": r.flow_id,
                    "version": r.version,
                    "digest": r.digest,
                    "work_item": r.work_item,
                    "task_class": r.task_class.as_str(),
                    "repository": r.repository,
                    "assignment": r.assignment.as_str(),
                    "deadline_at": r.deadline_at,
                    "opens": r.opens.iter().map(|o| json!({
                        "role": o.role,
                        "open_id": o.open_id,
                        "grant_id": o.grant_id,
                    })).collect::<Vec<_>>(),
                });
                if let Assignment::TrialDraw(t) = &r.assignment {
                    v["trial"] = json!({"seed": t.seed, "block": t.block, "draw": t.draw});
                }
                v
            }
            Entry::StartOutcome { id, outcome } => {
                let mut m = obj(&[("id", json!(id))]);
                match outcome {
                    StartOutcome::Confirmed { session } => {
                        m.insert("outcome".into(), json!("confirmed"));
                        if let Some(s) = session {
                            m.insert("session".into(), json!(s));
                        }
                    }
                    StartOutcome::Refused { reason } => {
                        m.insert("outcome".into(), json!("refused"));
                        m.insert("reason".into(), json!(reason));
                    }
                    StartOutcome::NotReceived => {
                        m.insert("outcome".into(), json!("not_received"));
                    }
                }
                Value::Object(m)
            }
            Entry::StepIntent {
                execution,
                step,
                kind,
                round,
                head,
            } => {
                let mut m = obj(&[
                    ("execution", json!(execution)),
                    ("step", json!(step)),
                    ("kind", json!(kind.as_str())),
                ]);
                if let Some(r) = round {
                    m.insert("round".into(), json!(r));
                }
                if let Some(h) = head {
                    m.insert("head".into(), json!(h));
                }
                Value::Object(m)
            }
            Entry::HandoverIntent { execution, session } => {
                json!({ "execution": execution, "session": session })
            }
            Entry::HandoverOutcome { execution, outcome } => {
                let mut m = obj(&[("execution", json!(execution))]);
                match outcome {
                    HandoverOutcome::Accepted => {
                        m.insert("outcome".into(), json!("accepted"));
                    }
                    HandoverOutcome::Refused { reason } => {
                        m.insert("outcome".into(), json!("refused"));
                        m.insert("reason".into(), json!(reason));
                    }
                    HandoverOutcome::Unknown => {
                        m.insert("outcome".into(), json!("unknown"));
                    }
                }
                Value::Object(m)
            }
            Entry::RestartIntent {
                restart_id,
                role,
                session,
            } => json!({ "restart_id": restart_id, "role": role, "session": session }),
            Entry::RestartOutcome {
                restart_id,
                outcome,
            } => {
                let mut m = obj(&[("restart_id", json!(restart_id))]);
                match outcome {
                    RestartOutcome::Done => {
                        m.insert("outcome".into(), json!("done"));
                    }
                    RestartOutcome::Refused { reason } => {
                        m.insert("outcome".into(), json!("refused"));
                        m.insert("reason".into(), json!(reason));
                    }
                    RestartOutcome::NotReceived => {
                        m.insert("outcome".into(), json!("not_received"));
                    }
                }
                Value::Object(m)
            }
            Entry::StopIntent { stop_id, cause } => match cause {
                StopCause::Rule(rule) => json!({ "stop_id": stop_id, "rule": rule.as_str() }),
                StopCause::OwnerCancel { command } => {
                    json!({ "stop_id": stop_id, "cancel": "owner", "command": command })
                }
            },
            Entry::CancelSettled { execution, answer } => {
                json!({ "execution": execution, "answer": answer.as_str() })
            }
            Entry::RunState(s) => match s {
                RunState::Starting => json!({ "state": "starting" }),
                RunState::Running { step } => json!({ "state": "running", "step": step }),
                RunState::Waiting(r) => json!({ "state": "waiting", "reason": r.as_str() }),
                RunState::ReadyToLand => json!({ "state": "ready_to_land" }),
                RunState::Stopped(rule) => json!({ "state": "stopped", "rule": rule.as_str() }),
                RunState::Cancelled => json!({ "state": "cancelled", "by": "owner" }),
                RunState::Failed { step, code } => {
                    let mut m = obj(&[("state", json!("failed")), ("code", json!(code))]);
                    if let Some(s) = step {
                        m.insert("step".into(), json!(s));
                    }
                    Value::Object(m)
                }
            },
            Entry::Other { data, .. } => data.clone(),
        }
    }

    fn from_data(record: &str, d: &Value) -> Result<Entry, String> {
        Ok(match record {
            "run_started" => Entry::RunStarted(RunStarted {
                flow_id: s(d, "flow_id")?,
                version: u(d, "version")?,
                digest: s(d, "digest")?,
                work_item: s(d, "work_item")?,
                task_class: TaskClass::parse(&s(d, "task_class")?).ok_or("unknown task_class")?,
                repository: s(d, "repository")?,
                assignment: Assignment::parse(d)?,
                deadline_at: u(d, "deadline_at")?,
                opens: d["opens"]
                    .as_array()
                    .ok_or("opens is not an array")?
                    .iter()
                    .map(|o| {
                        Ok(Opens {
                            role: s(o, "role")?,
                            open_id: s(o, "open_id")?,
                            grant_id: s(o, "grant_id")?,
                        })
                    })
                    .collect::<Result<_, String>>()?,
            }),
            "start_outcome" => Entry::StartOutcome {
                id: s(d, "id")?,
                outcome: match s(d, "outcome")?.as_str() {
                    "confirmed" => StartOutcome::Confirmed {
                        session: opt_s(d, "session")?,
                    },
                    "refused" => StartOutcome::Refused {
                        reason: s(d, "reason")?,
                    },
                    "not_received" => StartOutcome::NotReceived,
                    o => return Err(format!("unknown start outcome {o:?}")),
                },
            },
            "step_intent" => Entry::StepIntent {
                execution: s(d, "execution")?,
                step: s(d, "step")?,
                kind: StepKindName::parse(&s(d, "kind")?).ok_or("unknown step kind")?,
                round: match d.get("round") {
                    None => None,
                    Some(_) => Some(u(d, "round")?),
                },
                head: opt_s(d, "head")?,
            },
            "handover_intent" => Entry::HandoverIntent {
                execution: s(d, "execution")?,
                session: s(d, "session")?,
            },
            "handover_outcome" => Entry::HandoverOutcome {
                execution: s(d, "execution")?,
                outcome: match s(d, "outcome")?.as_str() {
                    "accepted" => HandoverOutcome::Accepted,
                    "refused" => HandoverOutcome::Refused {
                        reason: s(d, "reason")?,
                    },
                    "unknown" => HandoverOutcome::Unknown,
                    o => return Err(format!("unknown hand-over outcome {o:?}")),
                },
            },
            "restart_intent" => Entry::RestartIntent {
                restart_id: s(d, "restart_id")?,
                role: s(d, "role")?,
                session: s(d, "session")?,
            },
            "restart_outcome" => Entry::RestartOutcome {
                restart_id: s(d, "restart_id")?,
                outcome: match s(d, "outcome")?.as_str() {
                    "done" => RestartOutcome::Done,
                    "refused" => RestartOutcome::Refused {
                        reason: s(d, "reason")?,
                    },
                    "not_received" => RestartOutcome::NotReceived,
                    o => return Err(format!("unknown restart outcome {o:?}")),
                },
            },
            "stop_intent" => Entry::StopIntent {
                stop_id: s(d, "stop_id")?,
                cause: match (opt_s(d, "rule")?, opt_s(d, "cancel")?) {
                    (Some(rule), None) => {
                        StopCause::Rule(StopRule::parse(&rule).ok_or("unknown stop rule")?)
                    }
                    (None, Some(c)) if c == "owner" => StopCause::OwnerCancel {
                        command: s(d, "command")?,
                    },
                    _ => return Err("a stop names one rule or the owner's cancel".into()),
                },
            },
            "cancel_settled" => Entry::CancelSettled {
                execution: s(d, "execution")?,
                answer: match s(d, "answer")?.as_str() {
                    "prevented" => CancelAnswer::Prevented,
                    "delivered" => CancelAnswer::Delivered,
                    "unknown" => CancelAnswer::Unknown,
                    a => return Err(format!("unknown cancel answer {a:?}")),
                },
            },
            "run_state" => Entry::RunState(match s(d, "state")?.as_str() {
                "starting" => RunState::Starting,
                "running" => RunState::Running {
                    step: s(d, "step")?,
                },
                "waiting" => RunState::Waiting(match s(d, "reason")?.as_str() {
                    "start_unconfirmed" => WaitingReason::StartUnconfirmed,
                    "delivery_unknown" => WaitingReason::DeliveryUnknown,
                    r => return Err(format!("unknown waiting reason {r:?}")),
                }),
                "ready_to_land" => RunState::ReadyToLand,
                "stopped" => {
                    RunState::Stopped(StopRule::parse(&s(d, "rule")?).ok_or("unknown stop rule")?)
                }
                "cancelled" => RunState::Cancelled,
                "failed" => RunState::Failed {
                    step: opt_s(d, "step")?,
                    code: s(d, "code")?,
                },
                st => return Err(format!("unknown run state {st:?}")),
            }),
            "report_accepted" | "step_ended" | "gate_read" | "override" | "scorecard"
            | "late_field" => Entry::Other {
                record: record.to_owned(),
                data: d.clone(),
            },
            r => return Err(format!("unknown record type {r:?}")),
        })
    }
}

fn obj(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

fn s(d: &Value, k: &str) -> Result<String, String> {
    d.get(k)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{k} is missing or not a string"))
}

fn opt_s(d: &Value, k: &str) -> Result<Option<String>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .map(|x| Some(x.to_owned()))
            .ok_or_else(|| format!("{k} is not a string")),
    }
}

fn u(d: &Value, k: &str) -> Result<u64, String> {
    d.get(k)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{k} is missing or not a whole number"))
}

/// One ledger record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// The journal's sequence number.
    pub seq: u64,
    /// The runner's clock, in milliseconds since the Unix epoch.
    pub at: u64,
    pub run: String,
    pub entry: Entry,
}

impl Record {
    /// The record as `schemas/flows/v1/record.schema.json` writes it.
    pub fn to_json(&self) -> Value {
        json!({
            "seq": self.seq,
            "at": self.at,
            "run": self.run,
            "record": self.entry.record_type(),
            "data": self.entry.data(),
        })
    }

    /// Reads a record written by [`Record::to_json`].
    pub fn from_json(v: &Value) -> Result<Record, String> {
        let record = s(v, "record")?;
        let data = v.get("data").ok_or("data is missing")?;
        if !data.is_object() {
            return Err("data is not an object".into());
        }
        Ok(Record {
            seq: u(v, "seq")?,
            at: u(v, "at")?,
            run: s(v, "run")?,
            entry: Entry::from_data(&record, data)?,
        })
    }
}

/// Why the ledger refused or failed. A device failure trips the journal's
/// latch, and a refused open or a damaged record leaves the ledger unopened:
/// the runner stops on these. A capacity refusal writes nothing and trips
/// nothing: for a record that creates work the runner refuses only that
/// action ([`LedgerError::is_work_capacity`]), so the reserve still funds
/// the records that settle work already started.
#[derive(Debug)]
pub enum LedgerError {
    /// Opening or creating the journal failed.
    Open(OpenError),
    /// The append failed (including a tripped latch).
    Append(AppendError),
    /// The flush failed: the record may be on the device, unacknowledged.
    Flush(FlushError),
    /// A recovered record could not be read. Refused, not skipped.
    Damaged { seq: u64, reason: String },
}

impl LedgerError {
    /// The failing stage, as a stable name for diagnostics.
    pub fn stage(&self) -> &'static str {
        match self {
            LedgerError::Open(_) => "ledger_open",
            LedgerError::Append(AppendError::Capacity { .. }) => "ledger_capacity",
            LedgerError::Append(_) => "ledger_append",
            LedgerError::Flush(_) => "ledger_flush",
            LedgerError::Damaged { .. } => "ledger_damaged",
        }
    }

    /// A capacity refusal of a record that creates work, which keeps the
    /// reserve: nothing was written and the latch is untouched. A record
    /// funded by the reserve that still does not fit is a real failure.
    pub fn is_work_capacity(&self) -> bool {
        matches!(
            self,
            LedgerError::Append(AppendError::Capacity {
                funding: Funding::Admission { .. },
                ..
            })
        )
    }
}

impl std::fmt::Display for LedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LedgerError::Open(e) => write!(f, "{}: {e}", self.stage()),
            LedgerError::Append(e) => write!(f, "{}: {e}", self.stage()),
            LedgerError::Flush(e) => write!(f, "{}: {e}", self.stage()),
            LedgerError::Damaged { seq, reason } => {
                write!(f, "{}: record {seq}: {reason}", self.stage())
            }
        }
    }
}

impl std::error::Error for LedgerError {}

/// A run ledger on one journal.
#[derive(Debug)]
pub struct Ledger<D: StorageDevice> {
    journal: Journal<D>,
}

impl<D: StorageDevice> Ledger<D> {
    /// Creates a ledger on an empty device, preallocating `capacity` bytes.
    pub fn create(
        device: D,
        latch: FailStop,
        capacity: u64,
        salt: u64,
    ) -> Result<Self, LedgerError> {
        let journal = Journal::create(
            device,
            latch,
            CreateOptions {
                generation: 1,
                first_seq: 0,
                capacity,
                salt,
                committed: 0,
            },
        )
        .map_err(LedgerError::Open)?;
        Ok(Ledger { journal })
    }

    /// Recovers the ledger on `device` and returns its records in order.
    /// A record that does not read is refused, with the ledger unopened.
    pub fn open(device: D, latch: FailStop) -> Result<(Self, Vec<Record>), LedgerError> {
        let (journal, recovery) = Journal::open(device, latch).map_err(LedgerError::Open)?;
        let mut records = Vec::with_capacity(recovery.records.len());
        for r in &recovery.records {
            let damaged = |reason: String| LedgerError::Damaged { seq: r.seq, reason };
            if r.envelope.version != ENVELOPE_VERSION {
                return Err(damaged(format!(
                    "envelope version {} is not {ENVELOPE_VERSION}",
                    r.envelope.version
                )));
            }
            let v: Value = serde_json::from_slice(&r.envelope.payload)
                .map_err(|e| damaged(format!("not JSON: {e}")))?;
            let rec = Record::from_json(&v).map_err(damaged)?;
            if rec.seq != r.seq {
                return Err(damaged(format!("names seq {}", rec.seq)));
            }
            records.push(rec);
        }
        Ok((Ledger { journal }, records))
    }

    /// Appends one record and flushes. Returns it once the device has
    /// acknowledged it: only then may the action it authorises be taken.
    pub fn write(&mut self, at: u64, run: &str, entry: Entry) -> Result<Record, LedgerError> {
        let mut records = self.write_all(at, run, vec![entry])?;
        Ok(records.remove(0))
    }

    /// Appends several records and flushes once: they become durable
    /// together, and none is acknowledged before all are written. Used for
    /// intents that authorise one action together (a step's intent and its
    /// hand-over).
    pub fn write_all(
        &mut self,
        at: u64,
        run: &str,
        entries: Vec<Entry>,
    ) -> Result<Vec<Record>, LedgerError> {
        let first = self.journal.next_seq();
        let mut batch = Vec::with_capacity(entries.len());
        for (i, entry) in entries.into_iter().enumerate() {
            let record = Record {
                seq: first + i as u64,
                at,
                run: run.to_owned(),
                entry,
            };
            let payload = record.to_json().to_string().into_bytes();
            batch.push((record, payload));
        }
        // A batch that creates work is admitted whole or not at all: refused
        // before any of it is appended if, after all of it, the reserve
        // would not remain. So a capacity refusal leaves nothing pending.
        if batch.len() > 1 && batch.iter().any(|(r, _)| r.entry.creates_work()) {
            let needed = batch
                .iter()
                .map(|(_, p)| mitzo_journal::record_size(p.len() as u64))
                .fold(RESERVE, u64::saturating_add);
            let free = self.journal.capacity().free;
            if needed > free {
                return Err(LedgerError::Append(AppendError::Capacity {
                    needed,
                    free,
                    funding: Funding::Admission {
                        reserve_after: RESERVE,
                    },
                }));
            }
        }
        let mut records = Vec::with_capacity(batch.len());
        for (record, payload) in batch {
            let funding = if record.entry.creates_work() {
                Funding::Admission {
                    reserve_after: RESERVE,
                }
            } else {
                Funding::Reserve
            };
            let appended = self
                .journal
                .append(&Envelope::new(ENVELOPE_VERSION, payload), funding)
                .map_err(LedgerError::Append)?;
            debug_assert_eq!(appended.seq, record.seq);
            records.push(record);
        }
        self.journal.flush().map_err(LedgerError::Flush)?;
        Ok(records)
    }

    /// The journal's fail-stop latch.
    pub fn latch(&self) -> &FailStop {
        self.journal.latch()
    }

    /// Closes the ledger and returns its device.
    pub fn into_device(self) -> D {
        self.journal.into_device()
    }
}
