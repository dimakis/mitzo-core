//! The scenarios' steps, taken with the real kernel.

use mitzo_judge_runner::{Adapter, AdapterError, Observation, Scenario, Step};
use serde_json::{Value, json};
use toml::Table;

use crate::render;
use crate::seam::{Seam, SeamCommand};
use crate::world::{ACCOUNT, ACCOUNT_KIND, World, number, word};

const OWNER: &str = "the-owner";
const HARNESS: &str = "scripted";
const MODEL: &str = "scripted-model";
/// The one directory a session may write, and one it may not.
const INSIDE: &str = "/work/file";
const OUTSIDE: &str = "/elsewhere/file";

/// Large enough that no scenario of a driven family meets the store's bound
/// by accident, and small enough to start quickly.
const CAPACITY: u64 = 2 << 20;
/// A midnight, so that no scenario crosses a day by accident.
const START: u64 = 20_000 * 86_400_000;
/// How often the kernel's driver lets it look at the clock.
const TICK: u64 = 1_000;

/// The actions this adapter takes, each with the inputs it understands. Any
/// other action or input is reported as not driven: a step is never taken
/// with part of what it says left out.
const ACTIONS: &[(&str, &[&str])] = &[
    ("approval.approve", &["call", "other_approval"]),
    ("approval.reject", &["call", "other_approval"]),
    ("clock.advance", &["ms"]),
    ("containment.report", &["session", "result", "reason"]),
    ("grant.revoke", &["session"]),
    ("harness.exit", &["session"]),
    ("harness.reading", &["session", "reading"]),
    (
        "harness.report",
        &["session", "instance", "call", "tool", "args", "via"],
    ),
    (
        "harness.result",
        &["session", "instance", "call", "error", "digest"],
    ),
    ("harness.turn_result", &["session", "error", "input"]),
    ("harness.violation", &["session"]),
    ("harness.withdraw", &["session", "instance", "call"]),
    ("launch.ready", &["session"]),
    ("observe.counter", &["name"]),
    ("observe.log", &[]),
    ("observe.op", &["call"]),
    ("observe.session", &["session"]),
    ("observe.turn", &["turn"]),
    ("op.acknowledge", &["call"]),
    ("provider.connect", &["provider"]),
    ("provider.disconnect", &["provider"]),
    ("provider.query_answer", &["provider", "call", "answer"]),
    ("provider.reading", &["provider", "reading"]),
    (
        "provider.result",
        &["provider", "call", "ok", "not_applied", "digest"],
    ),
    ("provider.violation", &["provider", "call"]),
    ("relay.fail", &["session"]),
    ("session.close", &["session"]),
    ("session.mode", &["session", "mode"]),
    ("session.open", &["session", "mode", "overrides"]),
    ("session.overrides", &["session", "tools"]),
    ("start", &["session", "mode", "overrides", "turn"]),
    ("turn.cancel", &["session", "turn"]),
    ("turn.submit", &["session", "turn"]),
];

/// The settings a `config` step may give, with the kernel's name for each.
const SETTINGS: &[(&str, &str)] = &[
    ("approval_expiry", "approval_expiry_ms"),
    ("cancel_deadline", "cancel_deadline_ms"),
    ("launch_deadline", "launch_deadline_ms"),
    ("max_in_flight", "max_in_flight"),
    ("max_pending_approvals", "max_pending_approvals"),
    ("native_deadline", "native_deadline_ms"),
    ("provider_deadline", "provider_deadline_ms"),
];

/// The reference model's counters, with where the kernel counts the same
/// thing. The contract names no counter, so each pair is the judge's reading.
const COUNTERS: &[(&str, &str, &str)] = &[
    ("cancel_dropped", "gate_close", "cancel_dropped"),
    ("harness_result_for_mitzo_tool", "harness", "k_result_echo"),
    ("late_result", "row_27", "late_result"),
];

/// Drives one kernel for each scenario, in a process of its own.
#[derive(Debug)]
pub struct KernelAdapter {
    name: String,
    command: SeamCommand,
    settings: Value,
    run: Option<Run>,
}

/// A started kernel and what is around it.
#[derive(Debug)]
struct Run {
    seam: Seam,
    world: World,
    now: u64,
    commands: u64,
}

impl KernelAdapter {
    /// An adapter that starts the kernel with `command`.
    pub fn new(name: impl Into<String>, command: SeamCommand) -> Self {
        Self {
            name: name.into(),
            command,
            settings: defaults(),
            run: None,
        }
    }

    fn run(&mut self) -> Result<&mut Run, AdapterError> {
        if self.run.is_none() {
            let started =
                Run::start(&self.command, &self.settings).map_err(AdapterError::Failed)?;
            self.run = Some(started);
        }
        Ok(self.run.as_mut().expect("just started"))
    }

    fn configure(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        if self.run.is_some() {
            return Err(failed(step, "'config' comes before every other step"));
        }
        for (key, value) in &step.input {
            let known = SETTINGS.iter().find(|(name, _)| name == key);
            match key.as_str() {
                "providers" => {
                    self.settings["providers"] = to_json(step, value)?;
                    let count = value.as_array().map_or(0, Vec::len);
                    self.settings["reserve"]["providers"] = json!(count);
                }
                "query_answers" => {
                    self.settings["reserve"]["query_answers"] = to_json(step, value)?;
                }
                "interrupt_stops_tools" => {
                    let manifest = &mut self.settings["manifests"][HARNESS];
                    manifest["capabilities"]["interrupt_stops_tools"] = to_json(step, value)?;
                }
                _ => match known {
                    Some((_, name)) => self.settings[*name] = to_json(step, value)?,
                    None => return Err(unsupported(step, &format!("the setting '{key}'"))),
                },
            }
        }
        // The manifest caps the expiry of an approval (section 3.8), so its
        // hold is never shorter than the expiry a scenario asks for.
        let expiry = self.settings["approval_expiry_ms"].as_u64();
        let hold = &mut self.settings["manifests"][HARNESS]["approval_hold_ms"];
        *hold = json!(hold.as_u64().max(expiry));
        Ok(observed([("ok", true.into())]))
    }
}

impl Adapter for KernelAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn begin(&mut self, _: &Scenario) -> Result<(), AdapterError> {
        self.settings = defaults();
        self.run = None;
        Ok(())
    }

    fn step(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        if step.action == "config" {
            return self.configure(step);
        }
        let Some((_, inputs)) = ACTIONS.iter().find(|(action, _)| *action == step.action) else {
            return Err(unsupported(step, "the action"));
        };
        if let Some(other) = step.input.keys().find(|k| !inputs.contains(&k.as_str())) {
            return Err(unsupported(step, &format!("the input '{other}'")));
        }
        self.run()?.step(step)
    }

    fn end(&mut self) -> Result<(), AdapterError> {
        let Some(mut run) = self.run.take() else {
            return Ok(());
        };
        run.world.read_log().map_err(AdapterError::Failed)?;
        match run.world.broken() {
            [] => Ok(()),
            broken => Err(AdapterError::Failed(format!(
                "sends that broke a rule: {}",
                broken.join("; ")
            ))),
        }
    }
}

/// The reference model's defaults, in the kernel's own names.
fn defaults() -> Value {
    let mitzo = |class: &str| json!({ "class": class, "provider": "mitzo" });
    let marked =
        |mark: &str| json!({ "class": "mitzo_effectful", "provider": "mitzo", "mark": mark });
    json!({
        "owner": OWNER,
        "capacity": CAPACITY,
        "reserve": {
            "result_bound": 4096,
            "content_limit": 65_536,
            "call_limit": 262_144,
            "tool_limit": 16_777_216,
            "query_answers": 3,
            "containment_retries": 3,
            "further_starts": 2,
            "relay_profiles": 1,
            "providers": 1,
        },
        "manifests": { HARNESS: {
            "document": "the judge's scripted harness",
            "accounts": { ACCOUNT_KIND: [MODEL] },
            "capabilities": {
                "interrupt_stops_tools": true,
                "steering": true,
                "resume_across_accounts": false,
            },
            "tools": {
                "Read": { "class": "native_read" },
                "Edit": { "class": "native_edit", "path": "file_path" },
                "Bash": { "class": "native_shell" },
                "Task": { "class": "native_subagent_start" },
                "mitzo.search": mitzo("mitzo_read_only"),
                "mitzo.note": marked("none"),
                "mitzo.post": marked("always_asks"),
                "mitzo.mail": marked("asks_until_allowed"),
                "mitzo.open_session": marked("opens_session"),
            },
            "approval_hold_ms": 150_000,
            "network": [],
        } },
        "accounts": [ACCOUNT],
        "services": {},
        "network": null,
        "max_served_names": 8,
        "max_grant_all_ms": 86_400_000,
        "max_id_draws": 4,
        "launch_deadline_ms": 30_000,
        "providers": ["mitzo"],
        "provider_deadline_ms": 60_000,
        "native_deadline_ms": 600_000,
        "cancel_deadline_ms": 10_000,
        "approval_expiry_ms": 120_000,
        "approval_expiry_by_tool": {},
        "max_in_flight": 16,
        "max_pending_approvals": 8,
        "max_steers_per_turn": 4,
        "steer_deadline_ms": 10_000,
        "budget_interval": 10,
        "utc_offset_minutes": 0,
    })
}

// ---- A step's input and its observation ------------------------------------

fn failed(step: &Step, why: &str) -> AdapterError {
    AdapterError::Failed(format!("action '{}': {why}", step.action))
}

fn unsupported(step: &Step, what: &str) -> AdapterError {
    AdapterError::Unsupported(format!("{what} of '{}' is not driven yet", step.action))
}

fn to_json(step: &Step, value: &toml::Value) -> Result<Value, AdapterError> {
    serde_json::to_value(value).map_err(|e| failed(step, &e.to_string()))
}

fn text<'a>(step: &'a Step, key: &str, default: Option<&'a str>) -> Result<&'a str, AdapterError> {
    match step.input.get(key) {
        None => default.ok_or_else(|| failed(step, &format!("needs the input '{key}'"))),
        Some(value) => value
            .as_str()
            .ok_or_else(|| failed(step, &format!("'{key}' is a text"))),
    }
}

/// A list of tools: empty if the step gives none.
fn tools(step: &Step, key: &str) -> Result<Value, AdapterError> {
    match step.input.get(key) {
        None => Ok(json!([])),
        Some(value) if value.is_array() => to_json(step, value),
        Some(_) => Err(failed(step, &format!("'{key}' is a list"))),
    }
}

fn flag(step: &Step, key: &str, default: bool) -> Result<bool, AdapterError> {
    match step.input.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| failed(step, &format!("'{key}' is true or false"))),
    }
}

fn opt_number(step: &Step, key: &str) -> Result<Option<u64>, AdapterError> {
    step.input
        .get(key)
        .map(|value| {
            let number = value.as_integer().and_then(|n| u64::try_from(n).ok());
            number.ok_or_else(|| failed(step, &format!("'{key}' is a number")))
        })
        .transpose()
}

fn observed<const N: usize>(members: [(&str, toml::Value); N]) -> Observation {
    let members = members.into_iter().map(|(k, v)| (k.to_owned(), v));
    toml::Value::Table(members.collect::<Table>())
}

fn state(state: &str) -> Observation {
    observed([("state", state.into())])
}

// ---- The steps -------------------------------------------------------------

/// What a step gave its caller, if it has one.
type Reply = Result<Option<String>, AdapterError>;

impl Run {
    fn start(command: &SeamCommand, settings: &Value) -> Result<Self, String> {
        let mut run = Self {
            seam: Seam::start(command)?,
            world: World::default(),
            now: START,
            commands: 0,
        };
        let tools = settings["manifests"][HARNESS]["tools"].as_object();
        run.world.mitzo_tools = tools
            .into_iter()
            .flatten()
            .filter(|(_, tool)| tool.get("provider").is_some())
            .map(|(name, _)| name.clone())
            .collect();
        let started = run.raw_call(json!({ "call": "start", "config": settings, "now": START }))?;
        if let Some(why) = started.get("not_started") {
            return Err(format!("the kernel did not start: {why}"));
        }
        for provider in settings["providers"].as_array().into_iter().flatten() {
            run.connect(&word(provider))?;
        }
        Ok(run)
    }

    fn raw_call(&mut self, call: Value) -> Result<Value, String> {
        let world = &mut self.world;
        let returned = self.seam.call(&call, |ask| world.answer(ask))?;
        self.world.returned()?;
        Ok(returned)
    }

    /// A call that the kernel must take: what it returned.
    fn call(&mut self, call: Value) -> Result<Value, String> {
        let name = word(&call["call"]);
        let returned = self.raw_call(call)?;
        match returned.get("ok") {
            Some(value) => Ok(value.clone()),
            None => Err(format!("the kernel refused {name}: {returned}")),
        }
    }

    fn connect(&mut self, provider: &str) -> Result<(), String> {
        let connection = self.world.connect(provider);
        self.provider(provider, connection, json!({ "message": "connected" }))
    }

    fn provider(&mut self, name: &str, connection: u64, message: Value) -> Result<(), String> {
        let call = json!({ "call": "provider", "provider": name, "connection": connection,
            "message": message, "now": self.now });
        self.call(call).map(|_| ())
    }

    fn harness(&mut self, session: u64, instance: u64, event: Value) -> Result<(), String> {
        let call = json!({ "call": "harness", "session": session, "instance": instance,
            "event": event, "now": self.now });
        self.call(call).map(|_| ())
    }

    /// Send the owner's command: the reply its client gets.
    fn command(&mut self, command: Value) -> Result<String, String> {
        self.commands += 1;
        let raw = json!({
            "id": format!("command-{}", self.commands),
            "owner": OWNER,
            "generation": self.world.generation(),
            "command": command,
        });
        let returned = self.raw_call(json!({ "call": "command", "caller": "owner",
            "raw": { "text": raw.to_string() }, "now": self.now }))?;
        if let Some(code) = returned.get("refused") {
            return Ok(word(code));
        }
        Ok(match returned["ok"]["answer"].as_str() {
            Some("admitted" | "duplicate") => "ok".to_owned(),
            _ => word(&returned["ok"]["answer"]),
        })
    }

    /// The same for an input, whose identifier the kernel draws.
    fn input(&mut self, label: &str, command: Value) -> Result<String, String> {
        self.world.drawing = Some(label.to_owned());
        let reply = self.command(command);
        self.world.drawing = None;
        reply
    }

    fn step(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        if step.action.starts_with("observe.") {
            return self.observe(step);
        }
        let reply = self.act(step)?;
        let mut told = Table::new();
        if let Some(reply) = reply {
            told.insert("reply".to_owned(), reply.into());
        }
        let sent = self.world.take_sent();
        if !sent.is_empty() {
            told.insert("sent".to_owned(), sent.into());
        }
        Ok(toml::Value::Table(told))
    }

    fn act(&mut self, step: &Step) -> Reply {
        let action = step.action.as_str();
        let fail = |why: String| failed(step, &why);
        match action {
            "start" => return self.preamble(step).map(|()| None),
            "session.open" => return self.open(step).map(Some),
            "turn.submit" => {
                let turn = text(step, "turn", None)?;
                return self.submit(step, turn).map(Some);
            }
            "clock.advance" => {
                let ms = opt_number(step, "ms")?.ok_or_else(|| failed(step, "needs 'ms'"))?;
                let end = self.now + ms;
                while self.now < end {
                    self.now = (self.now + TICK).min(end);
                    self.call(json!({ "call": "tick", "now": self.now }))
                        .map_err(fail)?;
                }
                return Ok(None);
            }
            _ => {}
        }
        if let Some(event) = action.strip_prefix("provider.") {
            return self.provider_step(step, event).map(|()| None);
        }
        if matches!(
            action,
            "approval.approve" | "approval.reject" | "op.acknowledge"
        ) {
            return self.answer_op(step).map(Some);
        }
        let label = text(step, "session", Some("s1"))?;
        let (id, session) = self
            .world
            .session_named(label)
            .map(|(id, s)| (id, s.clone()))
            .ok_or_else(|| failed(step, &format!("there is no session '{label}'")))?;
        match action {
            "turn.cancel" => {
                let turn = text(step, "turn", None)?;
                let turn = self.input_id(step, turn)?;
                let command = json!({ "method": "turn.cancel", "session": id, "turn": turn });
                self.command(command).map(Some).map_err(fail)
            }
            "session.close" => {
                let seen = self.call(json!({ "call": "session", "session": id }));
                let expect = seen.map_err(fail)?["revision"].take();
                let command = json!({ "method": "session.close", "session": id, "expect": expect });
                self.command(command).map(Some).map_err(fail)
            }
            // A change of the policy names the policy revision it changes.
            "session.mode" | "session.overrides" => {
                let seen = self.call(json!({ "call": "session", "session": id }));
                let mut command = json!({ "session": id,
                    "expect_policy": seen.map_err(fail)?["policy"].take() });
                if action == "session.mode" {
                    command["method"] = json!("session.set_mode");
                    command["mode"] = json!(text(step, "mode", None)?);
                } else {
                    command["method"] = json!("session.set_overrides");
                    command["tools"] = tools(step, "tools")?;
                }
                self.command(command).map(Some).map_err(fail)
            }
            "grant.revoke" => {
                let command = json!({ "method": "session.revoke", "session": id });
                self.command(command).map(Some).map_err(fail)
            }
            "launch.ready" => {
                if session.state != "opening" {
                    return Ok(Some("no_launch".to_owned()));
                }
                self.ready(id).map(|()| None).map_err(fail)
            }
            "containment.report" => {
                if session.state != "stopping" {
                    return Ok(Some("not_stopping".to_owned()));
                }
                let found = "what the judge's containment found";
                let outcome = match (
                    text(step, "result", None)?,
                    text(step, "reason", Some("not_quiesced"))?,
                ) {
                    ("quiesced", _) => json!("quiesced"),
                    ("unavailable", "not_quiesced") => json!({ "unavailable": found }),
                    ("unavailable", "membership_unknown") => json!({ "membership_unknown": found }),
                    _ => return Err(failed(step, "there is no such result")),
                };
                let call = json!({ "call": "containment_returned", "session": id,
                    "instance": session.instance, "outcome": outcome, "now": self.now });
                self.call(call).map(|_| None).map_err(fail)
            }
            "harness.reading" => {
                let reading = flag(step, "reading", true)?;
                if let Some(session) = self.world.sessions.get_mut(&id) {
                    session.not_reading = !reading;
                }
                if reading {
                    self.ready_to_take(id, json!("harness")).map_err(fail)?;
                }
                Ok(None)
            }
            _ => {
                // What the harness says reaches the kernel's driver whether
                // or not the kernel still reads that instance: the kernel is
                // given it all the same, and what it does with it is seen in
                // the log and by the witnesses.
                //
                // A result for an operation whose outcome is unknown counts
                // from any instance (row 27), so "detached" is not the word
                // for it.
                let from_any = action == "harness.result"
                    && self
                        .world
                        .op_named(text(step, "call", None)?)
                        .is_some_and(|op| {
                            op.session == id
                                && matches!(op.state, "outcome_unknown" | "unknown_acknowledged")
                        });
                let detached =
                    (session.attached.is_none() && !from_any).then(|| "detached".to_owned());
                let instance = opt_number(step, "instance")?.unwrap_or(session.instance);
                if action == "relay.fail" {
                    let call = json!({ "call": "relay_failed", "session": id, "now": self.now });
                    self.call(call).map_err(fail)?;
                } else {
                    let event = self.harness_event(step, session.input.as_deref())?;
                    self.harness(id, instance, event).map_err(fail)?;
                }
                Ok(detached)
            }
        }
    }

    /// Open, launch and submit: what most scenarios begin with.
    fn preamble(&mut self, step: &Step) -> Result<(), AdapterError> {
        let must = |reply: String, what: &str| match reply.as_str() {
            "ok" => Ok(()),
            _ => Err(failed(step, &format!("the {what} was refused: {reply}"))),
        };
        must(self.open(step)?, "open")?;
        let label = text(step, "session", Some("s1"))?;
        let id = self.world.session_named(label).map(|(id, _)| id);
        let id = id.ok_or_else(|| failed(step, "the open recorded no session"))?;
        self.ready(id).map_err(|why| failed(step, &why))?;
        must(
            self.submit(step, text(step, "turn", Some("t1"))?)?,
            "submit",
        )
    }

    fn open(&mut self, step: &Step) -> Result<String, AdapterError> {
        let label = text(step, "session", Some("s1"))?;
        if self.world.session_named(label).is_some() {
            return Err(failed(step, &format!("there is a session '{label}'")));
        }
        self.world.opening = Some(label.to_owned());
        let reply = self.command(json!({ "method": "session.open", "config": {
            "harness": HARNESS,
            "account": ACCOUNT,
            "model": MODEL,
            "instructions": "0".repeat(64),
            "mode": text(step, "mode", Some("agent"))?,
            "overrides": tools(step, "overrides")?,
            "budget": 1_000_000,
            "grant_expiry": null,
            "write_roots": ["/work"],
        } }));
        self.world.opening = None;
        reply.map_err(|why| failed(step, &why))
    }

    fn submit(&mut self, step: &Step, turn: &str) -> Result<String, AdapterError> {
        if self.world.input_named(turn).is_some() {
            return Err(failed(step, &format!("there is an input '{turn}'")));
        }
        let label = text(step, "session", Some("s1"))?;
        let (id, _) = self
            .world
            .session_named(label)
            .ok_or_else(|| failed(step, &format!("there is no session '{label}'")))?;
        let fail = |why: String| failed(step, &why);
        let seen = self.call(json!({ "call": "session", "session": id }));
        let expect = seen.map_err(fail)?["revision"].take();
        let command = json!({ "method": "turn.submit", "session": id, "expect": expect,
            "prompt": format!("the prompt of {turn}") });
        self.input(turn, command).map_err(fail)
    }

    /// The launched instance completes its handshake.
    fn ready(&mut self, id: u64) -> Result<(), String> {
        let session = self.world.sessions.get_mut(&id);
        let instance = session.map_or(0, |s| {
            s.attached = Some(s.instance);
            s.instance
        });
        self.harness(id, instance, json!({ "event": "ready" }))
    }

    /// Tell the kernel that a destination can take an action again.
    fn ready_to_take(&mut self, session: u64, dest: Value) -> Result<(), String> {
        self.call(json!({ "call": "transport_ready", "session": session, "dest": dest }))
            .map(|_| ())
    }

    fn input_id(&self, step: &Step, label: &str) -> Result<String, AdapterError> {
        let id = self.world.input_named(label).map(str::to_owned);
        id.ok_or_else(|| failed(step, &format!("there is no input '{label}'")))
    }

    fn harness_event(
        &mut self,
        step: &Step,
        prompted: Option<&str>,
    ) -> Result<Value, AdapterError> {
        Ok(match step.action.as_str() {
            "harness.report" => {
                let call = text(step, "call", None)?;
                let tool = text(step, "tool", None)?;
                let mut args = match step.input.get("args") {
                    Some(args) => to_json(step, args)?,
                    None => json!({}),
                };
                if tool == "Edit" {
                    let outside = args["outside"] == true;
                    args["file_path"] = json!(if outside { OUTSIDE } else { INSIDE });
                }
                self.world.reported.insert(call.to_owned(), tool.to_owned());
                match text(step, "via", Some("hook"))? {
                    "inband" => json!({ "event": "in_band", "call": call, "tool": tool,
                        "args": args }),
                    via @ ("hook" | "permission") => json!({ "event": via, "tool_call": call,
                        "tool": tool, "args": args }),
                    _ => return Err(failed(step, "via is hook, permission or inband")),
                }
            }
            "harness.result" => json!({
                "event": "tool_result",
                "tool_call": text(step, "call", None)?,
                "is_error": flag(step, "error", false)?,
                "content": text(step, "digest", Some("d"))?,
            }),
            "harness.withdraw" => {
                json!({ "event": "withdraw", "tool_call": text(step, "call", None)? })
            }
            "harness.turn_result" => {
                let input = match step.input.get("input") {
                    Some(_) => self.input_id(step, text(step, "input", None)?)?,
                    None => prompted
                        .ok_or_else(|| failed(step, "the harness was given no input"))?
                        .to_owned(),
                };
                json!({ "event": "turn_result", "input": input,
                    "is_error": flag(step, "error", false)? })
            }
            "harness.exit" => json!({ "event": "exited" }),
            "harness.violation" => {
                json!({ "event": "invalid", "detail": "the judge's invalid message" })
            }
            _ => return Err(unsupported(step, "the action")),
        })
    }

    fn provider_step(&mut self, step: &Step, event: &str) -> Result<(), AdapterError> {
        let fail = |why: String| failed(step, &why);
        let name = text(step, "provider", Some("mitzo"))?;
        match event {
            "connect" => return self.connect(name).map_err(fail),
            "disconnect" => {
                // A connection the kernel already dropped has nothing to lose.
                return match self.world.disconnect(name) {
                    None => Ok(()),
                    Some(connection) => self
                        .provider(name, connection, json!({ "message": "lost" }))
                        .map_err(fail),
                };
            }
            "reading" => {
                let reading = flag(step, "reading", true)?;
                self.world.provider_reads(name, reading);
                let sessions: Vec<u64> = self.world.sessions.keys().copied().collect();
                for session in sessions.into_iter().filter(|_| reading) {
                    self.ready_to_take(session, json!({ "provider": name }))
                        .map_err(fail)?;
                }
                return Ok(());
            }
            _ => {}
        }
        let op = match step.input.get("call") {
            None => Value::Null,
            Some(_) => {
                let call = text(step, "call", None)?;
                let op = self.world.op_named(call).map(|op| op.id.clone());
                op.ok_or_else(|| failed(step, &format!("there is no operation '{call}'")))?
            }
        };
        let message = match event {
            "result" => json!({
                "message": "result",
                "op": op,
                "ok": flag(step, "ok", true)?,
                "content": text(step, "digest", Some("d"))?,
                "not_applied": flag(step, "not_applied", false)?,
            }),
            "query_answer" => json!({ "message": "query_answer", "op": op,
                "answer": text(step, "answer", None)? }),
            _ => json!({ "message": "invalid", "op": op,
                "detail": "the judge's invalid message" }),
        };
        let up = self.world.providers.get(name).and_then(|c| c.up);
        let connection = up.ok_or_else(|| failed(step, "the provider is not connected"))?;
        self.provider(name, connection, message).map_err(fail)
    }

    /// The owner's answer to an approval or to an unknown outcome.
    fn answer_op(&mut self, step: &Step) -> Result<String, AdapterError> {
        let call = text(step, "call", None)?;
        let op = self
            .world
            .op_named(call)
            .ok_or_else(|| failed(step, &format!("there is no operation '{call}'")))?;
        let mut command = json!({ "method": step.action.replace("approval.", "op."),
            "session": op.session, "op": op.id });
        if step.action != "op.acknowledge" {
            // An approval that was never raised: for another operation, or
            // for this one when it waits for none.
            let other = flag(step, "other_approval", false)?;
            let raised = op.approval.filter(|_| !other);
            command["approval"] = json!(raised.unwrap_or(u64::from(u32::MAX)));
        }
        self.command(command).map_err(|why| failed(step, &why))
    }

    fn observe(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        let world = &mut self.world;
        Ok(match step.action.as_str() {
            "observe.log" => {
                let steps = world.take_steps().to_vec();
                let shown = steps.iter().filter_map(|durable| {
                    // The order inside one durable step is not specified.
                    let records = durable.records.iter();
                    let mut shown: Vec<String> =
                        records.filter_map(|r| render::record(world, r)).collect();
                    shown.sort();
                    (!shown.is_empty()).then(|| shown.into())
                });
                let shown: Vec<toml::Value> = shown.collect();
                observed([("steps", shown.into())])
            }
            "observe.op" => {
                let op = world.op_named(text(step, "call", None)?);
                state(op.map_or("none", |op| op.state))
            }
            "observe.session" => {
                let session = world.session_named(text(step, "session", Some("s1"))?);
                state(session.map_or("none", |(_, s)| s.state))
            }
            "observe.turn" => match world.turn_named(text(step, "turn", None)?) {
                None => state("none"),
                Some(turn) => match &turn.reason {
                    None => state(turn.state),
                    Some(reason) => observed([
                        ("state", turn.state.into()),
                        ("reason", reason.as_str().into()),
                    ]),
                },
            },
            _ => {
                let name = text(step, "name", None)?;
                let Some((_, stage, code)) = COUNTERS.iter().find(|(n, _, _)| *n == name) else {
                    return Err(unsupported(step, &format!("the counter '{name}'")));
                };
                let counts = self
                    .call(json!({ "call": "counts" }))
                    .map_err(|why| failed(step, &why))?;
                let mut counts = counts.as_array().into_iter().flatten();
                let count = counts.find(|c| c["stage"] == *stage && c["code"] == *code);
                let count = count.map_or(Ok(0), |c| number(c, "count"));
                let count = count.map_err(|why| failed(step, &why))?;
                observed([("count", i64::try_from(count).unwrap_or(i64::MAX).into())])
            }
        })
    }
}
