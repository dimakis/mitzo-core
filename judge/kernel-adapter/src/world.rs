//! Everything around the kernel: the scripted parties, what they saw, and
//! what the durable log says.
//!
//! The parties are witnesses. What they were handed is what happened, and the
//! log is only what the kernel says happened, so each send is checked against
//! the log as it stood on disk at that moment (the contract's section 7.1):
//!
//! - nothing leaves without an earlier durable record that authorises it;
//! - no operation is sent twice, and no provider is asked to cancel what it
//!   was never sent;
//! - nothing leaves for a session once a revocation was answered.
//!
//! A send that breaks one of these is written with the rule it broke, so it
//! never equals what a scenario expects, and the scenario's clean-up fails
//! too, whether or not a step looked.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::log::{Log, Step};
use crate::store::Store;

/// The account every session runs under.
pub const ACCOUNT: &str = "account";
/// Its kind.
pub const ACCOUNT_KIND: &str = "scripted";

/// An operation, as the durable log tells it.
#[derive(Debug, Clone)]
pub struct Op {
    pub id: Value,
    /// The tool-call ID the harness reported, which is the scenario's label.
    pub call: String,
    pub session: u64,
    pub provider: Option<String>,
    pub state: &'static str,
    pub approval: Option<u64>,
    dispatched: bool,
    invoked: bool,
    /// The reports it was allowed on: each is a request the harness waits on,
    /// and is answered once.
    allowed: BTreeSet<String>,
}

/// A turn, as the durable log tells it.
#[derive(Debug, Clone)]
pub struct Turn {
    pub state: &'static str,
    pub reason: Option<String>,
}

/// A session: what the log tells of it, and its scripted harness.
#[derive(Debug, Clone)]
pub struct Session {
    pub label: String,
    pub state: &'static str,
    /// The instance whose channel the kernel reads.
    pub attached: Option<u64>,
    /// The newest instance launched.
    pub instance: u64,
    pub not_reading: bool,
    /// The input its harness was last given.
    pub input: Option<String>,
    revocation: Revocation,
}

/// How far the end of a session's grant has come. Its own expiry is a
/// revocation too, made by the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Revocation {
    None,
    /// Durable, and the kernel has not returned yet: the send gate closes, and
    /// its last act is to ask for the cancel of what had left (row 14).
    Closing,
    /// The kernel has returned: nothing more is sent for the session.
    Done,
}

/// A provider's connection.
#[derive(Debug, Clone, Default)]
pub struct Connection {
    /// Its number, while it is up.
    pub up: Option<u64>,
    pub not_reading: bool,
    /// Queries in its queue that the provider has not read.
    queries: Vec<String>,
}

/// The parties and the witness.
#[derive(Debug, Default)]
pub struct World {
    store: Store,
    log: Log,
    steps: Vec<Step>,
    told: usize,
    ops: BTreeMap<(u64, u64), Op>,
    turns: BTreeMap<String, Turn>,
    pub sessions: BTreeMap<u64, Session>,
    pub providers: BTreeMap<String, Connection>,
    connections: u64,
    /// The Mitzo tools, which a provider runs.
    pub mitzo_tools: BTreeSet<String>,
    /// The tool each call was reported with.
    pub reported: BTreeMap<String, String>,
    /// The label of each input's identifier, and the one the next draw is
    /// for.
    inputs: BTreeMap<String, String>,
    pub drawing: Option<String>,
    draws: u64,
    /// The label of the session the next launch is for.
    pub opening: Option<String>,
    sent: Vec<String>,
    broken: Vec<String>,
}

impl World {
    /// Answer one of the kernel's asks.
    pub fn answer(&mut self, ask: &Value) -> Result<Value, String> {
        let port = ask["port"].as_str().ok_or("an ask names its port")?;
        if let Some(answer) = self.store.answer(port, ask) {
            return answer;
        }
        // Every other port acts on something, so it is judged by what is on
        // disk now.
        self.read_log()?;
        Ok(match port {
            "backend_kind" => json!("judge"),
            "self_test" => json!({ "passed": true, "unbound": [] }),
            "reserve" => json!({ "ok": launch_params(number(ask, "session")?) }),
            "largest_launch" => launch_params(u64::MAX),
            "launch" => {
                let id = number(ask, "session")?;
                self.session(id)?.instance = number(ask, "instance")?;
                Value::Null
            }
            "stop" => {
                // The containment ends the instance: its channel is closed.
                self.session(number(ask, "session")?)?.attached = None;
                Value::Null
            }
            "recover" => json!("quiesced"),
            "cleanup" => json!({ "ok": null }),
            "unreserve" | "release" => Value::Null,
            "kill_all" | "storage_failed" => {
                for session in self.sessions.values_mut() {
                    session.attached = None;
                }
                Value::Null
            }
            "send" => json!(self.send(ask)?),
            "drop_connection" => {
                let provider = ask["provider"].as_str().ok_or("a provider has a name")?;
                if let Some(connection) = self.providers.get_mut(provider)
                    && connection.up == ask["connection"].as_u64()
                {
                    *connection = Connection::default();
                }
                Value::Null
            }
            "draw" => self.draw(),
            "account_labels" => json!({ "ok": [ACCOUNT] }),
            "account_status" if ask["label"] == ACCOUNT => json!({ "ok": {
                "kind": ACCOUNT_KIND, "state": "usable", "expiry": null, "models": [], "added": null, "credential": "none" } }),
            "account_status" => json!({ "ok": {
                "kind": "", "state": "not_enrolled", "expiry": null, "models": [], "added": null, "credential": "none" } }),
            "credential_issue" => json!({ "block": {
                "profile": ask["profile"], "kind": ACCOUNT_KIND, "expiry": null, "metadata": {}, "credential": "none",
                "value": "issued by the judge" } }),
            other => return Err(format!("the kernel has a port '{other}' the judge has not")),
        })
    }

    /// An identifier for an input: any value, as long as none comes twice.
    fn draw(&mut self) -> Value {
        self.draws += 1;
        let mut bytes = [0xa5; 16];
        bytes[8..].copy_from_slice(&self.draws.to_be_bytes());
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        if let Some(label) = &self.drawing {
            self.inputs.insert(hex, label.clone());
        }
        json!(bytes)
    }

    // ---- The durable log --------------------------------------------------

    /// Read what has become durable.
    pub fn read_log(&mut self) -> Result<(), String> {
        let Some(bytes) = self.store.current() else {
            return Ok(());
        };
        for step in self.log.read(bytes)? {
            for record in &step.records {
                self.fold(record)?;
            }
            self.steps.push(step);
        }
        Ok(())
    }

    /// The kernel has returned from a call.
    pub fn returned(&mut self) -> Result<(), String> {
        self.read_log()?;
        for session in self.sessions.values_mut() {
            if session.revocation == Revocation::Closing {
                session.revocation = Revocation::Done;
            }
        }
        Ok(())
    }

    /// The durable steps not yet told.
    pub fn take_steps(&mut self) -> &[Step] {
        let from = std::mem::replace(&mut self.told, self.steps.len());
        &self.steps[from..]
    }

    /// The store's generation.
    pub fn generation(&self) -> Option<u64> {
        self.log.generation()
    }

    fn fold(&mut self, record: &Value) -> Result<(), String> {
        let kind = record["kind"].as_str().unwrap_or_default();
        let (group, event) = kind.split_once('.').unwrap_or((kind, ""));
        match group {
            "op" => self.fold_op(event, record),
            "turn" => {
                let state = match event {
                    "waiting" => "waiting",
                    "started" => "running",
                    "cancelling" => "cancelling",
                    "ended" => "ended",
                    _ => return Ok(()),
                };
                let id = record["turn"].as_str().ok_or("a turn has an ID")?;
                let reason = (event == "ended").then(|| word(&record["reason"]));
                self.turns.insert(id.to_owned(), Turn { state, reason });
                Ok(())
            }
            "session" => {
                let id = number(record, "session")?;
                let state = match event {
                    "opening" => "opening",
                    "open" => "open",
                    "stopping" => "stopping",
                    "quiesced" => "quiesced",
                    "unavailable" => "unavailable",
                    "closed" => "closed",
                    "abandoned" => "abandoned",
                    _ => return Ok(()),
                };
                if event == "opening" && !self.sessions.contains_key(&id) {
                    let label = self.opening.take().unwrap_or_else(|| format!("?{id}"));
                    self.sessions.insert(
                        id,
                        Session {
                            label,
                            state,
                            attached: None,
                            instance: number(record, "instance")?,
                            not_reading: false,
                            input: None,
                            revocation: Revocation::None,
                        },
                    );
                }
                self.session(id)?.state = state;
                Ok(())
            }
            "grant" if event == "revoked" => {
                self.session(number(record, "session")?)?.revocation = Revocation::Closing;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn fold_op(&mut self, event: &str, record: &Value) -> Result<(), String> {
        let id = op_id(&record["op"])?;
        if event == "proposed" {
            let op = Op {
                id: record["op"].clone(),
                call: word(&record["tool_call"]),
                session: number(record, "session")?,
                provider: None,
                state: "proposed",
                approval: None,
                dispatched: false,
                invoked: false,
                allowed: BTreeSet::new(),
            };
            self.ops.insert(id, op);
            return Ok(());
        }
        let op = self
            .ops
            .get_mut(&id)
            .ok_or_else(|| format!("op.{event} is about an operation that was never proposed"))?;
        match event {
            "awaiting_approval" => {
                op.state = "awaiting_approval";
                op.approval = record["approval"].as_u64();
            }
            "dispatching" => {
                op.state = "dispatching";
                op.dispatched = true;
                op.provider = record["provider"].as_str().map(str::to_owned);
            }
            "completed" => op.state = "completed",
            "failed" => op.state = "failed",
            "denied" => op.state = "denied",
            "cancelled" => op.state = "cancelled",
            "interrupted" => op.state = "interrupted",
            "outcome_unknown" => op.state = "outcome_unknown",
            "unknown_acknowledged" => op.state = "unknown_acknowledged",
            "reconciled" => {
                op.state = if record["ok"] == true {
                    "completed"
                } else {
                    "failed"
                };
            }
            _ => {}
        }
        Ok(())
    }

    fn session(&mut self, id: u64) -> Result<&mut Session, String> {
        self.sessions
            .get_mut(&id)
            .ok_or_else(|| format!("session {id} was never recorded as opening"))
    }

    // ---- Labels -----------------------------------------------------------

    /// The session a scenario names.
    pub fn session_named(&self, label: &str) -> Option<(u64, &Session)> {
        let mut named = self.sessions.iter().filter(|(_, s)| s.label == label);
        named.next().map(|(id, s)| (*id, s))
    }

    /// The newest operation a scenario names by its call.
    pub fn op_named(&self, call: &str) -> Option<&Op> {
        self.ops.values().rfind(|op| op.call == call)
    }

    /// The turn a scenario names.
    pub fn turn_named(&self, label: &str) -> Option<&Turn> {
        self.turns.get(self.input_named(label)?)
    }

    /// The identifier of the input a scenario names.
    pub fn input_named(&self, label: &str) -> Option<&str> {
        let mut named = self.inputs.iter().filter(|(_, l)| *l == label);
        named.next().map(|(hex, _)| hex.as_str())
    }

    /// The scenario's name for an operation, an input or a session.
    pub fn op_label(&self, id: &Value) -> String {
        let op = op_id(id).ok().and_then(|id| self.ops.get(&id));
        op.map_or_else(|| format!("?{id}"), |op| op.call.clone())
    }

    /// The same for an input.
    pub fn input_label(&self, id: &Value) -> String {
        let label = id.as_str().and_then(|hex| self.inputs.get(hex));
        label.cloned().unwrap_or_else(|| format!("?{id}"))
    }

    /// The same for a session.
    pub fn session_label(&self, id: &Value) -> String {
        let session = id.as_u64().and_then(|id| self.sessions.get(&id));
        session.map_or_else(|| format!("?{id}"), |s| s.label.clone())
    }

    // ---- Providers --------------------------------------------------------

    /// A new connection of `provider`, in place of any it had.
    pub fn connect(&mut self, provider: &str) -> u64 {
        self.connections += 1;
        let connection = self.providers.entry(provider.to_owned()).or_default();
        connection.up = Some(self.connections);
        connection.queries.clear();
        self.connections
    }

    /// The provider lost its connection: the number it had.
    pub fn disconnect(&mut self, provider: &str) -> Option<u64> {
        let connection = self.providers.get_mut(provider)?;
        // What the provider had not read went with the connection, and the
        // next one starts by being read.
        std::mem::take(connection).up
    }

    /// The provider stops reading, or reads again and so sees the queries
    /// that waited.
    pub fn provider_reads(&mut self, provider: &str, reading: bool) {
        let connection = self.providers.entry(provider.to_owned()).or_default();
        connection.not_reading = !reading;
        if reading {
            self.sent.append(&mut connection.queries);
        }
    }

    // ---- The witness ------------------------------------------------------

    /// What the parties were handed since the last call. The send gate keeps
    /// order for each destination and none between them, so they are grouped
    /// by destination.
    pub fn take_sent(&mut self) -> Vec<String> {
        let mut sent = std::mem::take(&mut self.sent);
        sent.sort_by(|a, b| destination(a).cmp(destination(b)));
        sent
    }

    /// The sends that broke a rule, whether or not a step looked at them.
    pub fn broken(&self) -> &[String] {
        &self.broken
    }

    /// The kernel offers an action to a party: whether it was taken.
    fn send(&mut self, ask: &Value) -> Result<&'static str, String> {
        let session = number(ask, "session")?;
        let action = &ask["action"];
        let kind = action["action"].as_str().unwrap_or_default();
        let (shown, rule) = match ask["dest"]["provider"].as_str() {
            Some(provider) => {
                let Some(connection) = self.providers.get_mut(provider) else {
                    return Err(format!("there is no provider '{provider}'"));
                };
                if connection.up.is_none() || (connection.not_reading && kind != "query") {
                    return Ok("full");
                }
                let waits = connection.not_reading;
                let (shown, rule) = self.provider_send(provider, kind, action)?;
                if kind == "query" && waits {
                    // A query has no gate behind it: the connection's queue
                    // has room, and the provider sees it when it reads.
                    let shown = self.judged(shown, rule);
                    let connection = self.providers.entry(provider.to_owned()).or_default();
                    connection.queries.push(shown);
                    return Ok("sent");
                }
                (shown, rule)
            }
            None => {
                if self.session(session)?.not_reading {
                    return Ok("full");
                }
                self.harness_send(session, kind, action)?
            }
        };
        let late = match self.session(session)?.revocation {
            Revocation::None => false,
            Revocation::Closing => !matches!(kind, "query" | "cancel"),
            Revocation::Done => kind != "query",
        };
        let shown = self.judged(shown, rule.or(late.then_some("after_revocation")));
        self.sent.push(shown);
        Ok("sent")
    }

    /// A send as it is shown: with the rule it broke, if it broke one.
    fn judged(&mut self, shown: String, rule: Option<&str>) -> String {
        let Some(rule) = rule else {
            return shown;
        };
        let shown = format!("{shown} ({rule})");
        self.broken.push(shown.clone());
        shown
    }

    fn provider_send(
        &mut self,
        provider: &str,
        kind: &str,
        action: &Value,
    ) -> Result<(String, Option<&'static str>), String> {
        let id = op_id(&action["op"])?;
        let shown = format!("{provider} {kind} {}", self.op_label(&action["op"]));
        let Some(op) = self.ops.get_mut(&id) else {
            return Ok((shown, Some("no_such_operation")));
        };
        let rule = match kind {
            "invoke" if !op.dispatched => Some("unauthorised"),
            _ if op.provider.as_deref() != Some(provider) => Some("another_provider"),
            "invoke" => std::mem::replace(&mut op.invoked, true).then_some("again"),
            "cancel" if !op.invoked => Some("before_invoke"),
            _ => None,
        };
        Ok((shown, rule))
    }

    fn harness_send(
        &mut self,
        session: u64,
        kind: &str,
        action: &Value,
    ) -> Result<(String, Option<&'static str>), String> {
        let call = word(&action["call"]);
        let mut ops = self.ops.values_mut();
        let op = ops.rfind(|op| op.call == call && op.session == session);
        let dispatched = op.as_ref().is_some_and(|op| op.dispatched);
        let mut rule = None;
        let shown = match kind {
            "answer" => {
                let report = match action["report"].as_str() {
                    Some("in_band") => "inband",
                    Some(report) => report,
                    None => "?",
                };
                let reason = deny_reason(&action["reason"]);
                let mitzo = self
                    .reported
                    .get(&call)
                    .is_some_and(|tool| self.mitzo_tools.contains(tool));
                match (action["allow"] == true, mitzo) {
                    // A Mitzo tool's hook and permission requests are let
                    // through: its operation is its in-band call (section 2).
                    (true, true) => format!("pass {call} {report}"),
                    (true, false) => {
                        rule = match op.filter(|op| op.dispatched) {
                            None => Some("unauthorised"),
                            Some(op) => (!op.allowed.insert(report.to_owned())).then_some("again"),
                        };
                        format!("allow {call} {report}")
                    }
                    (false, _) => format!("deny {call} {report} {reason}"),
                }
            }
            "in_band_result" => {
                let cut = if action["truncated"] == true {
                    " truncated"
                } else {
                    ""
                };
                format!("result {call}{cut}")
            }
            "in_band_unknown" => format!("unknown {call}"),
            "in_band_not_run" => {
                let reason = deny_reason(&action["reason"]);
                // Once dispatched it was authorised, and is then taken back:
                // that is no refusal (row 29). A repeated report is.
                if dispatched && reason != "repeat" {
                    format!("not_run {call}")
                } else {
                    format!("deny {call} inband {reason}")
                }
            }
            "prompt" => {
                let input = word(&action["input"]);
                let started = self.turns.get(&input);
                rule = started
                    .is_none_or(|turn| turn.state != "running")
                    .then_some("unauthorised");
                self.session(session)?.input = Some(input);
                let seeded = action["frames"].as_array().is_some_and(|f| f.len() > 1);
                let seed = if seeded { " seed=?" } else { "" };
                format!("prompt {}{seed}", self.input_label(&action["input"]))
            }
            "steer" | "interrupt" => {
                format!("{kind} {}", self.input_label(&action["input"]))
            }
            other => {
                return Err(format!(
                    "the kernel sent '{other}', which the judge has not"
                ));
            }
        };
        Ok((format!("harness {shown}"), rule))
    }
}

/// What a launch takes: made up, as nothing is launched.
fn launch_params(session: u64) -> Value {
    json!({
        "values": {},
        "reservation": format!("reservation-{session}"),
        "marker_dir": format!("/markers/{session}"),
    })
}

/// Why the kernel said no: a word, with the sizes if it gave them.
fn deny_reason(reason: &Value) -> String {
    match reason.as_object().and_then(|o| o.iter().next()) {
        Some((code, sizes)) => {
            let at = |key: &str| sizes[key].as_u64().unwrap_or_default();
            format!("{code} size={} limit={}", at("size"), at("limit"))
        }
        None => word(reason),
    }
}

/// A text, or whatever is there in its place.
pub fn word(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

pub fn number(value: &Value, key: &str) -> Result<u64, String> {
    value[key]
        .as_u64()
        .ok_or_else(|| format!("there is no number '{key}' in {value}"))
}

fn op_id(id: &Value) -> Result<(u64, u64), String> {
    Ok((number(id, "generation")?, number(id, "n")?))
}

/// The destination of a send: its first word.
fn destination(sent: &str) -> &str {
    sent.split_once(' ').map_or(sent, |(to, _)| to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op() -> Value {
        json!({ "generation": 1, "n": 1 })
    }

    // One session, and an operation that one provider was given.
    fn world() -> World {
        let mut world = World::default();
        for record in [
            json!({ "kind": "session.opening", "session": 1, "instance": 1 }),
            json!({ "kind": "op.proposed", "op": op(), "tool_call": "c1", "session": 1 }),
            json!({ "kind": "op.dispatching", "op": op(), "provider": "mitzo" }),
        ] {
            world.fold(&record).unwrap();
        }
        world.connect("mitzo");
        world.connect("other");
        world
    }

    fn to_provider(world: &mut World, provider: &str, kind: &str) {
        let action = json!({ "action": kind, "op": op() });
        let ask = json!({ "session": 1, "dest": { "provider": provider }, "action": action });
        assert_eq!(world.send(&ask), Ok("sent"));
    }

    #[test]
    fn a_question_that_waits_in_the_queue_is_judged_like_any_send() {
        let mut world = world();
        world.provider_reads("other", false);
        to_provider(&mut world, "other", "query");
        let wrong = "other query c1 (another_provider)";
        assert_eq!(world.broken(), [wrong]);
        assert!(world.take_sent().is_empty(), "nobody has read it yet");
        world.provider_reads("other", true);
        assert_eq!(world.take_sent(), [wrong]);
    }

    #[test]
    fn a_revocation_counts_from_its_record_whoever_made_it() {
        for expired in [false, true] {
            let mut world = world();
            to_provider(&mut world, "mitzo", "invoke");
            let record = json!({ "kind": "grant.revoked", "session": 1, "expired": expired });
            world.fold(&record).unwrap();
            // Before the kernel returns, only the gate's last act.
            to_provider(&mut world, "mitzo", "cancel");
            assert!(world.broken().is_empty());
            let interrupt = json!({ "action": "interrupt", "input": "t1" });
            let ask = json!({ "session": 1, "dest": "harness", "action": interrupt });
            assert_eq!(world.send(&ask), Ok("sent"));
            assert_eq!(world.broken().len(), 1);
            // After it, a question about the outcome and nothing else.
            world.returned().unwrap();
            to_provider(&mut world, "mitzo", "query");
            assert_eq!(world.broken().len(), 1);
            to_provider(&mut world, "mitzo", "cancel");
            assert_eq!(world.broken()[1], "mitzo cancel c1 (after_revocation)");
        }
    }
}
