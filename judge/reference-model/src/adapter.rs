//! The model behind the judge's [`Adapter`] trait.
//!
//! Each scenario step names an action from the vocabulary in the crate
//! README. Commands and harness or provider messages return what the step
//! produced: `reply` (the caller's receipt or refusal code), when the action
//! has a caller, and `sent` (what left the send gate during the step, as the
//! witnesses saw it), when anything did. A key is present only when it has a
//! value, so `expect = {}` means "no reply and nothing sent". `observe.*`
//! actions read the model's state or its log.

mod accounts;

use std::collections::{BTreeMap, BTreeSet};

use mitzo_judge_runner::{Adapter, AdapterError, Observation, Scenario, Step};
use toml::{Table, Value};

use crate::config::{Changed, Config};
use crate::fault::Fault;
use crate::model::{
    After, Answer, ApiWrite, Caller, Data, Effect, Envelope, Extent, GROUPS, Grant, Mode, Model,
    NotSent, Page, Permission, Query, RefCommand, Request, Sender, Standing, StartChoice,
    StartKind, Via, Write, WriteFault,
};
use crate::reserve::{Sizes, Space};

/// Drives the reference model, optionally with planted faults.
#[derive(Debug)]
pub struct ModelAdapter {
    name: String,
    faults: BTreeSet<Fault>,
    sizes: Sizes,
    config: Config,
    model: Option<Model>,
    configurable: bool,
    /// What the judge's clients have sent under a command ID, so that the
    /// same command sent again is the same message, and the session label it
    /// was sent with.
    messages: BTreeMap<MessageKey, (Named, String)>,
    /// The message that last used each label while the label was free: the one
    /// that made what the label names, if anything did. `None` is a message
    /// without a command ID.
    labels: BTreeMap<(Label, String), Option<MessageKey>>,
    /// The cursors the judge's clients have kept, by the scenario's names.
    cursors: BTreeMap<String, Kept>,
    /// The step that first named each credential it makes, so that only the
    /// same step sent again makes it too.
    made: BTreeMap<String, String>,
    early_account_refusal: bool,
}

/// A cursor a client kept from an answer, the revision each session had on
/// the last event about it in that answer, and the policy revision, where the
/// answer tells it.
#[derive(Debug, Clone, Default)]
struct Kept {
    cursor: usize,
    revisions: BTreeMap<String, u64>,
    policies: BTreeMap<String, u64>,
}

/// A command's scope, its ID and its canonical input.
type MessageKey = (Option<String>, String, String);

/// What a message named when it was first sent: a client that sends it again
/// sends the same bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Named {
    generation: u64,
    revision: Option<u64>,
    policy: Option<u64>,
    knew: Option<u64>,
    instance: Option<u32>,
}

/// What a label in a scenario names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Label {
    Session,
    /// A turn or a steer.
    Input,
}

/// A command's message, as the judge's client sends it.
struct Message {
    envelope: Envelope,
    named: Named,
    /// The same command was sent before under this ID.
    repeat: bool,
    key: Option<MessageKey>,
}

impl ModelAdapter {
    /// The correct model.
    pub fn new() -> Self {
        Self {
            name: "reference-model".to_owned(),
            faults: BTreeSet::new(),
            sizes: Sizes::default(),
            config: Config::default(),
            model: None,
            configurable: true,
            messages: BTreeMap::new(),
            labels: BTreeMap::new(),
            cursors: BTreeMap::new(),
            made: BTreeMap::new(),
            early_account_refusal: false,
        }
    }

    /// The model with one planted fault.
    pub fn with_fault(fault: Fault) -> Self {
        let mut adapter = Self::new();
        adapter.name = format!("reference-model with {fault:?}");
        adapter.faults.insert(fault);
        adapter
    }

    /// The correct model with other maximum record sizes, to show that no
    /// scenario depends on them.
    pub fn with_sizes(sizes: Sizes) -> Self {
        let mut adapter = Self::new();
        adapter.name = format!("reference-model with {sizes:?}");
        adapter.sizes = sizes;
        adapter
    }

    /// The correct model of a kernel that refuses a submit to a session whose
    /// account has gone before it tries a launch: no scenario may call that
    /// wrong.
    pub fn with_early_account_refusal() -> Self {
        let mut adapter = Self::new();
        adapter.name = "reference-model with an early account refusal".to_owned();
        adapter.early_account_refusal = true;
        adapter
    }

    fn model(&mut self) -> &mut Model {
        self.configurable = false;
        let (config, faults) = (&self.config, &self.faults);
        self.model
            .get_or_insert_with(|| Model::new(config.clone(), faults.clone()))
    }
}

impl Default for ModelAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn bad(step: &Step, why: &str) -> AdapterError {
    AdapterError::Failed(format!("action '{}': {why}", step.action))
}

fn text<'a>(step: &'a Step, key: &str, default: Option<&'a str>) -> Result<&'a str, AdapterError> {
    match step.input.get(key) {
        Some(Value::String(v)) => Ok(v),
        Some(_) => Err(bad(step, &format!("input '{key}' must be a string"))),
        None => default.ok_or_else(|| bad(step, &format!("needs input '{key}'"))),
    }
}

fn opt_text<'a>(step: &'a Step, key: &str) -> Result<Option<&'a str>, AdapterError> {
    match step.input.get(key) {
        Some(Value::String(v)) => Ok(Some(v)),
        Some(_) => Err(bad(step, &format!("input '{key}' must be a string"))),
        None => Ok(None),
    }
}

fn flag(step: &Step, key: &str, default: bool) -> Result<bool, AdapterError> {
    match step.input.get(key) {
        Some(Value::Boolean(v)) => Ok(*v),
        Some(_) => Err(bad(step, &format!("input '{key}' must be true or false"))),
        None => Ok(default),
    }
}

fn number(step: &Step, key: &str) -> Result<u64, AdapterError> {
    step.input
        .get(key)
        .and_then(Value::as_integer)
        .and_then(|v| u64::try_from(v).ok())
        .ok_or_else(|| bad(step, &format!("needs a non-negative integer '{key}'")))
}

fn opt_number(step: &Step, key: &str) -> Result<Option<u32>, AdapterError> {
    match step.input.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_integer()
            .and_then(|v| u32::try_from(v).ok())
            .map(Some)
            .ok_or_else(|| bad(step, &format!("input '{key}' must be a small integer"))),
    }
}

fn list(step: &Step, key: &str) -> Result<Vec<String>, AdapterError> {
    match step.input.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| bad(step, &format!("'{key}' must list strings")))
            })
            .collect(),
        Some(_) => Err(bad(step, &format!("input '{key}' must be a list"))),
    }
}

fn count(step: &Step, key: &str, default: u64) -> Result<u64, AdapterError> {
    match step.input.get(key) {
        None => Ok(default),
        Some(_) => number(step, key),
    }
}

/// An amount of the store's space: a table of `records`, `receipts`,
/// `results`, `contents` and `bytes`.
fn space(step: &Step, key: &str) -> Result<Space, AdapterError> {
    let mut space = Space::default();
    let table = match step.input.get(key) {
        None => return Ok(space),
        Some(Value::Table(table)) => table,
        Some(_) => return Err(bad(step, &format!("input '{key}' must be a table"))),
    };
    for (name, value) in table {
        let amount = value
            .as_integer()
            .and_then(|v| u64::try_from(v).ok())
            .ok_or_else(|| bad(step, &format!("'{name}' must be a non-negative integer")))?;
        match name.as_str() {
            "records" => space.records = amount,
            "receipts" => space.receipts = amount,
            "results" => space.results = amount,
            "contents" => space.contents = amount,
            "bytes" => space.bytes = amount,
            _ => {
                return Err(bad(
                    step,
                    &format!("'{name}' is not records, receipts, results, contents or bytes"),
                ));
            }
        }
    }
    Ok(space)
}

/// Canonical arguments: the input table `args`, rendered with sorted keys.
fn args(step: &Step) -> Result<String, AdapterError> {
    match step.input.get("args") {
        None => Ok(String::new()),
        Some(Value::Table(table)) => Ok(table
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" ")),
        Some(_) => Err(bad(step, "input 'args' must be a table")),
    }
}

/// How large the reported call is: `size`, `ends` and `long_id`.
fn extent(step: &Step) -> Result<Extent, AdapterError> {
    let size = match step.input.get("size") {
        None => None,
        Some(_) => Some(call_size(step)?),
    };
    let ends = opt_text(step, "ends")?;
    if ends.is_some() && size.is_none() {
        return Err(bad(step, "'ends' goes with a size"));
    }
    Ok(Extent {
        size,
        ends: ends.unwrap_or_default().to_owned(),
        long_id: flag(step, "long_id", false)?,
    })
}

/// The bytes of a call's canonical operation. An adapter makes a call of
/// exactly that size, so there has to be room for its tool and arguments.
fn call_size(step: &Step) -> Result<u64, AdapterError> {
    let size = number(step, "size")?;
    if size < SMALLEST_CALL {
        return Err(bad(
            step,
            &format!("a call's size is at least {SMALLEST_CALL} bytes"),
        ));
    }
    Ok(size)
}

/// The smallest size a scenario may give a call.
const SMALLEST_CALL: u64 = 256;

/// The most calls `harness.calls_until_denied` makes.
const MOST_CALLS: u32 = 200;

/// The limits a restart finds changed in the configuration.
fn changed(step: &Step) -> Result<Changed, AdapterError> {
    let limit = |key: &str| {
        step.input
            .contains_key(key)
            .then(|| number(step, key))
            .transpose()
    };
    Ok(Changed {
        call_limit: limit("call_limit")?,
        page_bytes: limit("page_bytes")?,
        delivery_bytes: limit("delivery_bytes")?,
        buffer_bytes: limit("buffer_bytes")?,
    })
}

fn caller(step: &Step) -> Result<Caller, AdapterError> {
    Caller::parse(text(step, "caller", Some("owner"))?)
        .ok_or_else(|| bad(step, "caller is owner, provider:<name> or service:<name>"))
}

/// What a restart or a submit sets for the next launch: `start` and `seed`.
fn start_choice(step: &Step) -> Result<StartChoice, AdapterError> {
    let start = opt_text(step, "start")?
        .map(|kind| StartKind::parse(kind).ok_or_else(|| bad(step, "start is resume or fresh")))
        .transpose()?;
    let seed = opt_text(step, "seed")?.map(str::to_owned);
    let account = opt_text(step, "account")?.map(str::to_owned);
    if account.is_some() && step.action != "session.restart" {
        return Err(bad(step, "only an open or a restart names an account"));
    }
    Ok(StartChoice {
        start,
        seed,
        account,
    })
}

/// When the session's grant ends by itself, in milliseconds from now.
fn expiry(step: &Step) -> Result<Option<u64>, AdapterError> {
    match step.input.get("grant_expires") {
        None => Ok(None),
        Some(_) => number(step, "grant_expires").map(Some),
    }
}

/// A repository's name, as the judge writes it.
fn repository_name(step: &Step, name: &str) -> Result<String, AdapterError> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if name.is_empty() || !name.chars().all(plain) {
        return Err(bad(step, &format!("'{name}' is not a repository's name")));
    }
    Ok(name.to_owned())
}

/// The repositories the open asks for in its network grant.
fn network_grant(step: &Step) -> Result<Grant, AdapterError> {
    let table = match step.input.get("grant") {
        None => return Ok(Grant::new()),
        Some(Value::Table(table)) => table,
        Some(_) => return Err(bad(step, "input 'grant' must be a table")),
    };
    table
        .iter()
        .map(|(name, permission)| {
            let permission = permission
                .as_str()
                .and_then(Permission::parse)
                .ok_or_else(|| bad(step, "a repository's permission is read or write"))?;
            Ok((repository_name(step, name)?, permission))
        })
        .collect()
}

/// The write the session's relay asks about: a `push`, or the API write named
/// in `operation`.
fn relay_request(step: &Step) -> Result<Request, AdapterError> {
    const INPUTS: &[&str] = &[
        "session",
        "instance",
        "call",
        "repository",
        "size",
        "push",
        "operation",
        "author",
    ];
    if let Some(other) = step.input.keys().find(|k| !INPUTS.contains(&k.as_str())) {
        return Err(bad(step, &format!("a write has no input '{other}'")));
    }
    let author = opt_text(step, "author")?;
    let own = match author {
        None | Some("agent") => true,
        Some("another") => false,
        Some(_) => return Err(bad(step, "author is agent or another")),
    };
    let write = match opt_text(step, "operation")? {
        Some(_) if step.input.contains_key("push") => {
            return Err(bad(step, "a write is a push or an operation, not both"));
        }
        Some(name) => {
            let api = ApiWrite::parse(name, own)
                .ok_or_else(|| bad(step, &format!("there is no operation '{name}'")))?;
            if author.is_some() && !api.has_author() {
                return Err(bad(step, "'author' goes with a write to a pull request"));
            }
            Write::Api(api)
        }
        None => {
            if author.is_some() {
                return Err(bad(step, "'author' goes with a write to a pull request"));
            }
            Write::Push(push_commands(step)?)
        }
    };
    Ok(Request {
        repository: repository_name(step, text(step, "repository", Some("app"))?)?,
        size: count(step, "size", 1)?,
        write,
    })
}

/// The commands of a push: `create`, `update` or `delete`, and a ref.
fn push_commands(step: &Step) -> Result<Vec<RefCommand>, AdapterError> {
    let commands = list(step, "push")?
        .iter()
        .map(|command| {
            RefCommand::parse(command).ok_or_else(|| {
                bad(
                    step,
                    &format!("'{command}' is not create, update or delete and a full ref"),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let refs: BTreeSet<&str> = commands.iter().map(RefCommand::name).collect();
    if commands.is_empty() || refs.len() < commands.len() {
        return Err(bad(step, "a push names at least one ref, and each once"));
    }
    Ok(commands)
}

/// The provider's own answer to the write `call`, as the relay reports it:
/// `refs`, the report on a push; `data` and `errors`, a GraphQL answer; or
/// `status`, the HTTP status of any other.
fn relay_answer(step: &Step, call: &str, model: &Model) -> Result<Answer, AdapterError> {
    const INPUTS: &[&str] = &["call", "refs", "data", "errors", "status"];
    if let Some(other) = step.input.keys().find(|k| !INPUTS.contains(&k.as_str())) {
        return Err(bad(step, &format!("an answer has no input '{other}'")));
    }
    let given = |key: &str| step.input.contains_key(key);
    let kinds = ["refs", "data", "status"];
    if kinds.into_iter().filter(|key| given(key)).count() != 1 {
        return Err(bad(step, "an answer is one of 'refs', 'data' or 'status'"));
    }
    if given("errors") && !given("data") {
        return Err(bad(step, "'errors' goes with 'data'"));
    }
    if given("refs") {
        return ref_results(step, call, model).map(Answer::Report);
    }
    if given("status") {
        return u16::try_from(number(step, "status")?)
            .ok()
            .filter(|status| (200..600).contains(status))
            .map(Answer::Status)
            .ok_or_else(|| bad(step, "'status' is a final HTTP status"));
    }
    let data = Data::parse(text(step, "data", None)?)
        .ok_or_else(|| bad(step, "'data' is result, null_result, null or absent"))?;
    let errors = list(step, "errors")?
        .iter()
        .map(|e| Answer::error(e).ok_or_else(|| bad(step, &format!("there is no error '{e}'"))))
        .collect::<Result<Vec<_>, _>>()?;
    if errors.is_empty() && matches!(data, Data::Null | Data::Absent) {
        return Err(bad(step, "a GraphQL answer without data has an error"));
    }
    Ok(Answer::Graphql(data, errors))
}

/// Git's report on the push `call`: `ok` or `ng` for each of its refs.
fn ref_results(
    step: &Step,
    call: &str,
    model: &Model,
) -> Result<Vec<(String, bool)>, AdapterError> {
    let table = step
        .input
        .get("refs")
        .and_then(Value::as_table)
        .ok_or_else(|| bad(step, "input 'refs' must be a table"))?;
    let refs = model
        .pushed_refs(call)
        .ok_or_else(|| bad(step, "'refs' answers a push"))?;
    if refs.len() != table.len() {
        return Err(bad(
            step,
            "git reports on each ref of the push, and no other",
        ));
    }
    refs.into_iter()
        .map(|name| {
            let ok = match table.get(&name).and_then(Value::as_str) {
                Some("ok") => true,
                Some("ng") => false,
                _ => return Err(bad(step, &format!("'{name}' needs a result, ok or ng"))),
            };
            Ok((name, ok))
        })
        .collect()
}

/// Messages about an operation from the harness or a provider, which never
/// run a relay's write and do not know its request ID.
const NOT_ABOUT_WRITES: &[&str] = &[
    "harness.report",
    "harness.result",
    "harness.echo",
    "harness.withdraw",
    "provider.result",
    "provider.violation",
    "provider.query_answer",
];

/// The size of the seed the command supplies, in units of content.
fn seed_size(step: &Step, choice: &StartChoice) -> Result<u64, AdapterError> {
    if step.input.contains_key("seed_size") && choice.seed.is_none() {
        return Err(bad(step, "'seed_size' goes with a seed"));
    }
    count(step, "seed_size", 0)
}

/// Commands only the owner may send (section 3.5, "Which role may send
/// what"); from any other role they are refused `forbidden` at step 3.
const OWNER_ONLY: &[&str] = &[
    "turn.cancel",
    "session.close",
    "session.restart",
    "grant.revoke",
    "session.mode",
    "session.overrides",
    "session.budget",
    "session.retry",
    "session.abandon",
    "budget.cap",
    "approval.approve",
    "approval.reject",
    "op.acknowledge",
];

/// Commands that name a session. From the owner they must name one the
/// scenario opened: no code in the closed list answers a session that does
/// not exist, so naming one is a malformed scenario. A provider or a service
/// is refused `forbidden` there instead, whether or not it exists.
const NAMES_SESSION: &[&str] = &[
    "turn.submit",
    "turn.steer",
    "turn.cancel",
    "session.close",
    "session.restart",
    "grant.revoke",
    "session.mode",
    "session.overrides",
    "session.budget",
    "session.retry",
    "session.abandon",
];

/// Commands that name the session revision they expect (section 3.6, step
/// 6). A restart names it too, unless it names an instance.
const NAMES_REVISION: &[&str] = &[
    "turn.submit",
    "session.close",
    "session.restart",
    "session.budget",
    "session.retry",
    "session.abandon",
];

/// Commands that change the policy: each names the policy revision it
/// expects, in place of the session revision (section 3.6, step 6; revision
/// 23).
const NAMES_POLICY: &[&str] = &["session.mode", "session.overrides"];

/// Whether the action is a command: it may carry a command ID, and comes on
/// a client's connection.
fn is_command(action: &str) -> bool {
    OWNER_ONLY.contains(&action) || NAMES_SESSION.contains(&action) || action == "session.open"
}

/// Whether the action reads events: it comes on a client's connection, and is
/// no command.
fn is_read(action: &str) -> bool {
    matches!(action, "event.read" | "event.subscribe")
}

/// The owner's local commands on credentials. With a `connection` they are
/// messages on the wire.
const CREDENTIALS: &[&str] = &["credential.add", "credential.remove"];

/// The steps besides a command that take a `connection`.
const TAKES_CONNECTION: &[&str] = &[
    "client.connect",
    "client.disconnect",
    "credential.add",
    "credential.remove",
    "event.read",
    "event.subscribe",
];

/// What a read or a subscribe takes from the inputs below.
const OF_A_READ: &[&str] = &["connection", "malformed"];

/// The members of an event a scenario may ask to see beside its record.
const MEMBERS: &[&str] = &["epoch", "at", "command", "content", "arguments", "launch"];

/// Inputs only a command takes.
const OF_A_MESSAGE: &[&str] = &[
    "id",
    "connection",
    "malformed",
    "for_owner",
    "stale",
    "seen",
    "policy",
];

/// Whether the command names a generation of the store before the current
/// one, as a command first sent before a rotation does (section 3.6, step 6).
/// Only the owner's, and with nothing that step 2 could refuse first.
fn old_generation(step: &Step, who: &Caller) -> Result<bool, AdapterError> {
    if !flag(step, "old_generation", false)? {
        return Ok(false);
    }
    let action = step.action.as_str();
    let command = OWNER_ONLY.contains(&action)
        || matches!(
            action,
            "session.open" | "turn.submit" | "turn.steer" | "store.rotate"
        );
    if !command || *who != Caller::Owner {
        return Err(bad(step, "only an owner's command takes 'old_generation'"));
    }
    if let Some(key) = [
        "opened_for",
        "overrides",
        "serves",
        "tools",
        "start",
        "seed",
    ]
    .iter()
    .find(|key| step.input.contains_key(**key))
    {
        return Err(bad(
            step,
            &format!("'old_generation' does not go with '{key}'"),
        ));
    }
    Ok(true)
}

fn strings(items: Vec<String>) -> Value {
    Value::Array(items.into_iter().map(Value::String).collect())
}

/// The step's observation. The send gate keeps order within a destination
/// and none between destinations (section 3.9), so `sent` is grouped by
/// destination, destinations by name, each in the order it received.
fn effect(e: Effect) -> Observation {
    let mut table = Table::new();
    if let Some(reply) = e.reply {
        table.insert("reply".to_owned(), Value::String(reply));
    }
    if !e.sent.is_empty() {
        let mut sent = e.sent;
        sent.sort_by(|a, b| destination(a).cmp(destination(b)));
        table.insert("sent".to_owned(), strings(sent));
    }
    Value::Table(table)
}

/// The destination of a witness item: its first word.
fn destination(item: &str) -> &str {
    item.split_once(' ').map_or(item, |(dest, _)| dest)
}

fn one(key: &str, value: Value) -> Observation {
    let mut table = Table::new();
    table.insert(key.to_owned(), value);
    Value::Table(table)
}

impl ModelAdapter {
    /// One native call after another, `call.1`, `call.2` and so on, each
    /// ended by its result before the next, until one is denied. `denied` is
    /// the reason, and `recorded` whether the log has the three records of
    /// each admitted call, in order, and no others.
    fn calls_until_denied(&mut self, step: &Step, s: &str) -> Result<Observation, AdapterError> {
        let prefix = text(step, "call", None)?;
        let tool = text(step, "tool", None)?;
        let extent = Extent {
            size: Some(call_size(step)?),
            ..Extent::default()
        };
        if step.input.contains_key("args") {
            return Err(bad(step, "these calls have no 'args' of their own"));
        }
        let model = self.model();
        if !model.unread_log().is_empty() {
            return Err(bad(step, "read the log first: this reads on from there"));
        }
        // A label in use would make its report a repeat, or a contradiction.
        for n in 1..=MOST_CALLS {
            let call = format!("{prefix}.{n}");
            if model.used_call(&call) {
                return Err(bad(
                    step,
                    &format!("the call label '{call}' is already in use"),
                ));
            }
        }
        let mut expected: Vec<Vec<String>> = Vec::new();
        let mut denied = "none".to_owned();
        for n in 1..=MOST_CALLS {
            let call = format!("{prefix}.{n}");
            let sent = model
                .report(s, None, &call, tool, "", &extent, false, Via::Hook)
                .sent;
            if sent != [format!("harness allow {call} hook")] {
                let deny = format!("harness deny {call} hook ");
                if let Some(reason) = sent.iter().find_map(|item| item.strip_prefix(&deny)) {
                    reason.clone_into(&mut denied);
                }
                break;
            }
            model.result(s, None, &call, false, "d", 0);
            expected.extend([
                vec![format!("op.proposed {call} tool={tool}")],
                vec![format!("op.dispatching {call}")],
                vec![format!("op.completed {call}")],
            ]);
        }
        let mut table = Table::new();
        table.insert("admitted".to_owned(), (!expected.is_empty()).into());
        table.insert("denied".to_owned(), denied.into());
        table.insert("recorded".to_owned(), (model.take_log() == expected).into());
        Ok(Value::Table(table))
    }

    /// The message a command arrives in: its ID and scope, its canonical
    /// payload, and what it names. The same command sent again under the
    /// same ID names what it named the first time, and its labels are those
    /// it had then: the last value says whether it is such a repeat.
    fn message(&mut self, step: &Step, s: &str) -> Result<Message, AdapterError> {
        let action = step.action.as_str();
        let id = opt_text(step, "id")?.map(str::to_owned);
        let scope = match action {
            "session.open" | "budget.cap" | "grant.revoke" => None,
            "approval.approve" | "approval.reject" | "op.acknowledge" => {
                self.model().op_session(text(step, "call", None)?)
            }
            _ => Some(s.to_owned()),
        };
        let restart_names_instance =
            action == "session.restart" && step.input.contains_key("instance");
        let names_revision = NAMES_REVISION.contains(&action) && !restart_names_instance;
        let old_revision = flag(step, "stale", false)?;
        if old_revision && !names_revision {
            return Err(bad(step, "'stale' is for a command that names a revision"));
        }
        let changes_policy = NAMES_POLICY.contains(&action);
        // A revocation names neither, and `seen` says only when it was
        // written.
        let names_neither = action == "grant.revoke";
        let mut seen = None;
        let mut seen_policy = None;
        if let Some(name) = opt_text(step, "seen")? {
            let says_which = old_revision || (changes_policy && step.input.contains_key("policy"));
            if !(names_revision || changes_policy || names_neither) || says_which {
                return Err(bad(
                    step,
                    "'seen' is for a command that names a revision or for a revocation, and says which",
                ));
            }
            let kept = self.cursors.get(name);
            seen = Some(
                kept.and_then(|kept| kept.revisions.get(s))
                    .copied()
                    .ok_or_else(|| bad(step, "'seen' names a read with an event of the session"))?,
            );
            if changes_policy {
                let known = kept.and_then(|kept| kept.policies.get(s)).copied();
                seen_policy = Some(known.ok_or_else(|| {
                    bad(
                        step,
                        "that read does not tell the session's policy revision",
                    )
                })?);
            }
        }
        let old_policy = match opt_text(step, "policy")? {
            None => changes_policy.then_some(false),
            Some(_) if !changes_policy && !matches!(action, "turn.submit" | "turn.steer") => {
                return Err(bad(
                    step,
                    "only a submit, a steer or a policy change names a policy revision",
                ));
            }
            Some("current") => Some(false),
            Some("before") => Some(true),
            Some("none") if changes_policy => None,
            Some(_) => {
                return Err(bad(
                    step,
                    "policy is current or before, or none for a policy change",
                ));
            }
        };
        let before = |old: bool, revision: u64| revision.saturating_sub(u64::from(old));
        let m = self.model();
        let now = Named {
            generation: m.generation(),
            revision: m
                .session_revision(s)
                .filter(|_| names_revision)
                .map(|r| seen.unwrap_or(before(old_revision, r))),
            policy: seen_policy.or(old_policy
                .and_then(|old| m.policy_revision(s).map(|revision| before(old, revision)))),
            knew: m
                .session_revision(s)
                .filter(|_| changes_policy || names_neither)
                .map(|r| seen.unwrap_or(r)),
            instance: match opt_number(step, "instance")? {
                None if action == "turn.steer" => m.newest_instance(s),
                named => named,
            },
        };
        let mut input = step.input.clone();
        for key in ["id", "connection", "caller", "session", "seen"] {
            input.remove(key);
        }
        // An open names no session: its label is the judge's handle for the
        // one it makes.
        let names = if action == "session.open" { "" } else { s };
        let input = format!("{action} {names} {input:?}");
        let key = id.clone().map(|id| (scope.clone(), id, input.clone()));
        let earlier = key.as_ref().and_then(|key| self.messages.get(key)).cloned();
        if earlier.as_ref().is_some_and(|(_, label)| label != s) {
            return Err(bad(step, "the same open has the label it had before"));
        }
        let repeat = earlier.is_some();
        let named = earlier.map_or(now, |(named, _)| named);
        if let Some(key) = &key {
            self.messages.insert(key.clone(), (named, s.to_owned()));
        }
        let envelope = Envelope {
            scope,
            id,
            payload: format!("{input} {named:?}"),
            session: Some(s.to_owned()),
            revision: named.revision,
            policy: named.policy,
            knew: named.knew,
        };
        Ok(Message {
            envelope,
            named,
            repeat,
            key,
        })
    }

    /// A label names one thing. The step may use one already in use only if
    /// it is the message that made it, sent again.
    fn claim(
        &mut self,
        step: &Step,
        kind: Label,
        label: &str,
        message: Option<&MessageKey>,
    ) -> Result<(), AdapterError> {
        let m = self.model();
        let (used, what) = match kind {
            Label::Session => (m.used_session(label), "session"),
            Label::Input => (m.knows_input(label), "input"),
        };
        let place = (kind, label.to_owned());
        if !used {
            self.labels.insert(place, message.cloned());
            return Ok(());
        }
        let maker = self.labels.get(&place).and_then(Option::as_ref);
        if message.is_some() && maker == message {
            return Ok(());
        }
        Err(bad(
            step,
            &format!("{what} label '{label}' is already in use"),
        ))
    }

    /// Who sent the step: the caller its connection authenticated as, or the
    /// one it names in `caller`, on a connection the scenario leaves out.
    fn sender(&mut self, step: &Step) -> Result<Sender, AdapterError> {
        let action = step.action.as_str();
        let on_the_wire = is_command(action)
            || CREDENTIALS.contains(&action)
            || is_read(action)
            || accounts::on_the_wire(action);
        if !on_the_wire || !step.input.contains_key("connection") {
            return caller(step).map(Sender::Caller);
        }
        if step.input.contains_key("caller") {
            return Err(bad(step, "a connection says who the caller is"));
        }
        let name = text(step, "connection", None)?;
        self.model()
            .sender(name)
            .ok_or_else(|| bad(step, &format!("there is no connection '{name}'")))
    }

    /// Step 1: the answer to a message from a connection that is closed or
    /// did not authenticate, whatever the message says.
    fn not_authenticated(&mut self, sender: &Sender) -> Option<Effect> {
        match sender {
            Sender::Closed => Some(Effect {
                reply: Some("disconnected".to_owned()),
                sent: Vec::new(),
            }),
            Sender::Unauthenticated => Some(self.model().unauthenticated()),
            Sender::Caller(_) => None,
        }
    }

    /// Step 2 for the commands with a schema rule of their own: whether what
    /// the command carries fits the schema for this caller.
    fn fits(&mut self, step: &Step, s: &str, who: &Caller) -> Result<bool, AdapterError> {
        Ok(match step.action.as_str() {
            "session.open" => {
                let overrides = list(step, "overrides")?;
                let serves = list(step, "serves")?;
                let opened_for = opt_text(step, "opened_for")?;
                self.model().open_fits(who, &overrides, &serves, opened_for)
            }
            "session.overrides" => {
                let tools = list(step, "tools")?;
                self.model().overrides_valid(&tools)
            }
            "turn.submit" | "session.restart" => {
                let choice = start_choice(step)?;
                let instance = match step.action.as_str() {
                    "session.restart" => opt_number(step, "instance")?,
                    _ => None,
                };
                self.model().choice_fits(s, who, instance, &choice)
            }
            _ => true,
        })
    }

    /// Steps 1 to 3 of admission (section 3.6), as far as they do not depend
    /// on the operation the command names: the answer, if they refuse it.
    fn refused_first(
        &mut self,
        step: &Step,
        s: &str,
        sender: &Sender,
        envelope: &Envelope,
    ) -> Result<Option<Effect>, AdapterError> {
        let action = step.action.as_str();
        let connection = opt_text(step, "connection")?.map(str::to_owned);
        let malformed = flag(step, "malformed", false)?;
        let other_owner = match opt_text(step, "for_owner")? {
            None => false,
            Some("another") => true,
            Some(_) => return Err(bad(step, "for_owner is another")),
        };
        let Sender::Caller(who) = sender else {
            return Ok(self.not_authenticated(sender));
        };
        let fits = self.fits(step, s, who)?;
        let m = self.model();
        // A policy change names the policy revision, and must.
        let names_too_little = NAMES_POLICY.contains(&action)
            && opt_text(step, "policy")? == Some("none")
            && !m.policy_may_be_left_out();
        let invalid = malformed
            || !fits
            || names_too_little
            || envelope.id.as_ref().is_some_and(|id| !m.id_fits(id));
        let forbidden = other_owner || !m.may_send(who, action);
        if invalid && !(forbidden && m.role_before_schema()) {
            return Ok(Some(m.invalid(connection.as_deref())));
        }
        if forbidden {
            return Ok(Some(match m.receipt_before_role() {
                Some(receipt) => receipt,
                None => m.forbidden(),
            }));
        }
        Ok(None)
    }
}

/// The members the step asks to see.
fn show(step: &Step) -> Result<Vec<String>, AdapterError> {
    let show = list(step, "show")?;
    match show.iter().find(|x| !MEMBERS.contains(&x.as_str())) {
        Some(other) => Err(bad(step, &format!("an event has no member '{other}'"))),
        None => Ok(show),
    }
}

impl ModelAdapter {
    /// What a read or a subscribe asks for.
    fn query(&self, step: &Step) -> Result<Query, AdapterError> {
        let after = match text(step, "after", None)? {
            "start" => After::Start,
            "head" => After::Head,
            "ahead" => After::Ahead,
            name => After::At(
                self.cursors
                    .get(name)
                    .ok_or_else(|| bad(step, &format!("no answer was kept as '{name}'")))?
                    .cursor,
            ),
        };
        let groups = list(step, "groups")?;
        if let Some(other) = groups.iter().find(|g| !GROUPS.contains(&g.as_str())) {
            return Err(bad(step, &format!("there is no group '{other}'")));
        }
        Ok(Query {
            after,
            session: opt_text(step, "session")?.map(str::to_owned),
            groups,
        })
    }

    /// Keep an answer's cursor under the name in `keep`.
    fn keep(&mut self, step: &Step, page: &Page) -> Result<(), AdapterError> {
        let Some(name) = opt_text(step, "keep")? else {
            return Ok(());
        };
        if matches!(name, "start" | "head" | "ahead") {
            return Err(bad(step, &format!("'{name}' is a place, not a name")));
        }
        // The schema gives a cursor to these two refusals only.
        if let Some(code) = page.refused
            && !matches!(code, "cursor_ahead" | "history_rotated")
        {
            return Err(bad(step, &format!("a refusal '{code}' carries no cursor")));
        }
        let mut kept = Kept {
            cursor: page.cursor,
            ..Kept::default()
        };
        for (session, revision) in page.events().filter_map(|e| e.revision()) {
            kept.revisions.insert(session.to_owned(), revision);
        }
        for (session, policy) in page.events().filter_map(|e| e.policy()) {
            match policy {
                Some(revision) => kept.policies.insert(session.to_owned(), revision),
                None => kept.policies.remove(session),
            };
        }
        self.cursors.insert(name.to_owned(), kept);
        Ok(())
    }

    /// `event.read` and `event.subscribe`.
    fn read(&mut self, step: &Step, sender: &Sender) -> Result<Observation, AdapterError> {
        // The scenario's own mistakes come first, whatever the answer.
        let query = self.query(step)?;
        let members = show(step)?;
        let malformed = flag(step, "malformed", false)?;
        let subscribes = step.action == "event.subscribe";
        let label = if subscribes {
            text(step, "subscription", None)?.to_owned()
        } else {
            String::new()
        };
        let in_pages = flag(step, "pages", false)?;
        if subscribes && step.input.contains_key("pages") {
            return Err(bad(step, "only a read's answer comes in 'pages'"));
        }
        if subscribes && self.model().knows_subscription(&label) {
            return Err(bad(step, "the subscription label is already in use"));
        }
        if (malformed || !matches!(sender, Sender::Caller(_))) && step.input.contains_key("keep") {
            return Err(bad(step, "the answer carries no cursor to keep"));
        }
        let Sender::Caller(who) = sender else {
            let told = self.not_authenticated(sender);
            return Ok(effect(told.unwrap_or_default()));
        };
        if malformed {
            return Ok(effect(self.model().invalid(None)));
        }
        if subscribes {
            let connection = opt_text(step, "connection")?.map(str::to_owned);
            let page = self
                .model()
                .subscribe(&label, who, connection.as_deref(), query);
            self.keep(step, &page)?;
            let reply = page.refused.unwrap_or("ok");
            return Ok(one("reply", Value::String(reply.to_owned())));
        }
        let page = self.model().read_events(who, &query);
        self.keep(step, &page)?;
        if let Some(code) = page.refused {
            return Ok(one("reply", Value::String(code.to_owned())));
        }
        let model = self.model();
        let mut pages: Vec<Vec<String>> = Vec::new();
        for events in &page.pages {
            let shown = events
                .iter()
                .map(|event| model.render_event(event, who, &members));
            pages.push(shown.collect());
        }
        if in_pages {
            let pages = pages.into_iter().map(strings).collect();
            return Ok(one("pages", Value::Array(pages)));
        }
        Ok(one("events", strings(pages.concat())))
    }

    /// The write of the relay's that a step names in `call`.
    fn held_write(&mut self, step: &Step) -> Result<String, AdapterError> {
        let call = text(step, "call", None)?.to_owned();
        if !self.model().is_write(&call) {
            return Err(bad(step, &format!("'{call}' is no write the relay holds")));
        }
        Ok(call)
    }

    /// Refuses a report that only makes sense of a write the relay was given
    /// and has not begun to send.
    fn released(&mut self, step: &Step, call: &str) -> Result<(), AdapterError> {
        if self.model().is_released(call) {
            return Ok(());
        }
        Err(bad(
            step,
            &format!("'{call}' is not a released write that is still to be sent"),
        ))
    }

    /// The label of a subscription the scenario made.
    fn subscription(&mut self, step: &Step) -> Result<String, AdapterError> {
        let label = text(step, "subscription", None)?.to_owned();
        if !self.model().knows_subscription(&label) {
            return Err(bad(step, &format!("there is no subscription '{label}'")));
        }
        Ok(label)
    }

    /// What a subscription's client was delivered; with `read_on`, followed
    /// by what it reads from where it resumes.
    fn delivered(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        let label = self.subscription(step)?;
        let members = show(step)?;
        let mut events = self.model().take_delivered(&label, &members);
        if flag(step, "read_on", false)? {
            events.extend(self.model().read_on(&label, &members));
        }
        Ok(one("events", strings(events)))
    }

    /// How much one delivery to a subscription's client brought, at most.
    fn deliveries(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        let label = self.subscription(step)?;
        let most = self.model().most_calls_delivered(&label);
        let most = i64::try_from(most).expect("a scenario's calls are few");
        Ok(one("most_calls", Value::Integer(most)))
    }

    /// How a subscription stands, as its client was told.
    fn standing(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        let label = self.subscription(step)?;
        let model = self.model();
        if !model.subscriber_reads(&label) {
            return Err(bad(step, "its client is not reading, so it has not heard"));
        }
        let (standing, _) = model.subscription(&label).expect("it is known");
        let mut table = Table::new();
        let state = match standing {
            Standing::Live => "live",
            Standing::Gone => "gone",
            Standing::Ended(reason) => {
                table.insert("reason".to_owned(), Value::String(reason.to_owned()));
                "ended"
            }
        };
        table.insert("state".to_owned(), Value::String(state.to_owned()));
        Ok(Value::Table(table))
    }
}

impl Adapter for ModelAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn begin(&mut self, _scenario: &Scenario) -> Result<(), AdapterError> {
        self.config = Config {
            sizes: self.sizes,
            early_account_refusal: self.early_account_refusal,
            ..Config::default()
        };
        self.model = None;
        self.configurable = true;
        self.messages.clear();
        self.labels.clear();
        self.cursors.clear();
        self.made.clear();
        Ok(())
    }

    fn step(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        let s = text(step, "session", Some("s1"))?.to_owned();
        let provider = text(step, "provider", Some("mitzo"))?.to_owned();
        let action = step.action.as_str();
        if action == "config" {
            // Before anything makes the model.
            if !self.configurable {
                return Err(bad(step, "config must come before every other step"));
            }
            self.config
                .apply(&step.input)
                .map_err(|why| bad(step, &why))?;
            return Ok(one("ok", Value::Boolean(true)));
        }
        let observes =
            action.starts_with("observe.") || is_read(action) || action == "accounts.list";
        if observes && self.model().timers_late() {
            return Err(bad(
                step,
                "the timers are late: only the next step shows what fell due",
            ));
        }
        self.model().set_envelope(None);
        let sender = self.sender(step)?;
        // A caller authenticates as a configured name (section 3.6, step 1);
        // the scenario cannot name any other.
        if let Sender::Caller(who) = &sender
            && who
                .name()
                .is_some_and(|n| !self.config.providers.iter().any(|p| p == n))
        {
            return Err(bad(step, "the caller is not a configured name"));
        }
        let mut named = Named::default();
        let mut repeat = false;
        let mut key = None;
        if is_command(action) {
            let message = self.message(step, &s)?;
            (named, repeat, key) = (message.named, message.repeat, message.key);
            self.model().set_envelope(Some(message.envelope.clone()));
            if let Some(refused) = self.refused_first(step, &s, &sender, &message.envelope)? {
                return Ok(effect(refused));
            }
        } else if let Some(key) = OF_A_MESSAGE
            .iter()
            .filter(|key| **key != "connection" || !TAKES_CONNECTION.contains(&action))
            .filter(|key| {
                !((is_read(action) || accounts::on_the_wire(action)) && OF_A_READ.contains(key))
            })
            .find(|key| step.input.contains_key(**key))
        {
            return Err(bad(step, &format!("only a command takes '{key}'")));
        } else if CREDENTIALS.contains(&action)
            && let Some(connection) = opt_text(step, "connection")?
        {
            // Local commands: nothing on the wire makes, reads or changes a
            // credential, so there is no such message (step 2), once the
            // connection has authenticated (step 1).
            let refused = match self.not_authenticated(&sender) {
                Some(refused) => refused,
                None => self.model().invalid(Some(connection)),
            };
            return Ok(effect(refused));
        }
        if is_read(action) {
            return self.read(step, &sender);
        }
        if accounts::is_account_step(action) {
            return self.account_step(step, &sender);
        }
        let Sender::Caller(who) = sender else {
            return Err(bad(step, "only a command's caller can be refused"));
        };
        // Sent again after a rotation, it names the generation it was for.
        let old = old_generation(step, &who)?
            || (repeat && named.generation != self.model().generation());
        if old
            && action != "store.rotate"
            && let Some(stale) = self.model().old_generation()
        {
            return Ok(effect(stale));
        }
        if NAMES_SESSION.contains(&action)
            && who == Caller::Owner
            && !self.model().knows_session(&s)
        {
            return Err(bad(
                step,
                &format!("names session '{s}', which this generation does not have"),
            ));
        }
        if NOT_ABOUT_WRITES.contains(&action)
            && let Some(call) = opt_text(step, "call")?
            && self.model().is_write(call)
        {
            return Err(bad(step, &format!("'{call}' is a write of the relay's")));
        }
        let e = match action {
            // Owner commands.
            "session.open" => {
                let mode = Mode::parse(text(step, "mode", Some("agent"))?)
                    .ok_or_else(|| bad(step, "mode is ask, agent or auto"))?;
                let overrides = list(step, "overrides")?;
                let serves = list(step, "serves")?;
                let caller = who.clone();
                let opened_for = opt_text(step, "opened_for")?.map(str::to_owned);
                let config = args(step)?;
                let grant_expires = expiry(step)?;
                let grant = network_grant(step)?;
                if !grant.is_empty() && caller != Caller::Owner {
                    return Err(bad(step, "only the owner's open takes a 'grant'"));
                }
                let account = opt_text(step, "account")?;
                if account.is_some() && caller != Caller::Owner {
                    return Err(bad(step, "only the owner's open takes an 'account'"));
                }
                let m = self.model();
                // Session labels are the judge's handles for the sessions
                // the kernel creates; a label already in use names another
                // session, except in rule 3's repeat, which opens nothing.
                if !m.is_repeat_open(&caller, opened_for.as_deref(), &config) {
                    self.claim(step, Label::Session, &s, key.as_ref())?;
                }
                self.model().open(
                    &s,
                    mode,
                    &overrides,
                    &serves,
                    &caller,
                    opened_for.as_deref(),
                    &config,
                    grant_expires,
                    &grant,
                    account,
                )
            }
            "start" => {
                // Open, launch and submit: the common preamble, as one step.
                let mode = Mode::parse(text(step, "mode", Some("agent"))?)
                    .ok_or_else(|| bad(step, "mode is ask, agent or auto"))?;
                let overrides = list(step, "overrides")?;
                let serves = list(step, "serves")?;
                let turn = text(step, "turn", Some("t1"))?.to_owned();
                let grant_expires = expiry(step)?;
                let grant = network_grant(step)?;
                self.claim(step, Label::Session, &s, None)?;
                self.claim(step, Label::Input, &turn, None)?;
                let m = self.model();
                // The preamble needs the session: a refused open is a
                // malformed scenario (`session.open` is for testing one).
                let opened = m.open(
                    &s,
                    mode,
                    &overrides,
                    &serves,
                    &Caller::Owner,
                    None,
                    "",
                    grant_expires,
                    &grant,
                    opt_text(step, "account")?,
                );
                if opened.reply.as_deref() != Some("ok") {
                    let reply = opened.reply.as_deref().unwrap_or("no reply");
                    return Err(bad(step, &format!("the open was not admitted: {reply}")));
                }
                m.launch(&s, true);
                m.submit(&s, &turn, &Caller::Owner, None, &StartChoice::default(), 0)
            }
            "turn.submit" => {
                let turn = text(step, "turn", None)?.to_owned();
                let for_call = opt_text(step, "for_call")?.map(str::to_owned);
                let choice = start_choice(step)?;
                // The prompt and the seed are each bounded by a turn's
                // content limit (section 3.8).
                let size = count(step, "size", 0)?.max(seed_size(step, &choice)?);
                self.claim(step, Label::Input, &turn, key.as_ref())?;
                self.model()
                    .submit(&s, &turn, &who, for_call.as_deref(), &choice, size)
            }
            "turn.steer" => {
                let turn = text(step, "turn", None)?.to_owned();
                let label = text(step, "steer", None)?.to_owned();
                let for_call = opt_text(step, "for_call")?.map(str::to_owned);
                let size = count(step, "size", 0)?;
                self.claim(step, Label::Input, &label, key.as_ref())?;
                self.model().steer(
                    &s,
                    &turn,
                    &label,
                    &who,
                    for_call.as_deref(),
                    named.instance,
                    size,
                )
            }
            "session.retry" => self.model().retry(&s),
            "session.abandon" => self.model().abandon(&s),
            "session.budget" => {
                let value = number(step, "value")?;
                self.model().set_budget(&s, value)
            }
            "budget.cap" => {
                let cap = match step.input.get("value") {
                    None => None,
                    Some(_) => Some(number(step, "value")?),
                };
                self.model().set_cap(cap)
            }
            "store.rotate" => {
                // Daemon-local: no client role reaches it.
                if who != Caller::Owner {
                    return Err(bad(step, "the rotation command is not on the client wire"));
                }
                self.model().rotate(old)
            }
            "relay.ask" => self.model().relay_ask(&s),
            "relay.write" => {
                let call = text(step, "call", None)?.to_owned();
                let instance = opt_number(step, "instance")?;
                let request = relay_request(step)?;
                if self.model().used_call(&call) {
                    return Err(bad(step, &format!("call label '{call}' is already in use")));
                }
                self.model().relay_write(&s, instance, &call, &request)
            }
            "relay.reading" => {
                if !self.model().knows_session(&s) {
                    return Err(bad(step, &format!("there is no session '{s}'")));
                }
                let reading = flag(step, "reading", true)?;
                self.model().relay_reading(&s, reading)
            }
            "relay.client_gone" => {
                let call = self.held_write(step)?;
                self.model().client_gone(&call)
            }
            "relay.not_sent" => {
                let call = self.held_write(step)?;
                let cause = match text(step, "cause", None)? {
                    "gate_closed" => {
                        return Err(bad(
                            step,
                            "the relay's gate closes only when the session stops, and what a \
                             stop makes of a released write is reserved",
                        ));
                    }
                    cause => NotSent::parse(cause).ok_or_else(|| {
                        bad(
                            step,
                            "the cause is client_gone, binding_mismatch, out_of_scope or \
                             credential_expired",
                        )
                    })?,
                };
                self.released(step, &call)?;
                self.model().not_sent(&call, cause)
            }
            "relay.sent" => {
                let call = self.held_write(step)?;
                self.released(step, &call)?;
                self.model().write_begun(&call)
            }
            "relay.upstream_lost" => {
                let call = self.held_write(step)?;
                if !self.model().is_begun(&call) {
                    return Err(bad(
                        step,
                        &format!("'{call}' is not a write that is being sent"),
                    ));
                }
                self.model().upstream_lost(&call)
            }
            "relay.answer" => {
                let call = self.held_write(step)?;
                if !self.model().is_answerable(&call) {
                    return Err(bad(
                        step,
                        &format!(
                            "the relay that holds '{call}' has not begun to send it, or runs no more"
                        ),
                    ));
                }
                let answer = relay_answer(step, &call, self.model())?;
                self.model()
                    .answer_fits(&call, &answer)
                    .map_err(|why| bad(step, why))?;
                self.model().relay_answer(&call, &answer)
            }
            "turn.cancel" => {
                let turn = text(step, "turn", None)?.to_owned();
                self.model().cancel(&s, &turn)
            }
            "session.close" => self.model().close(&s),
            "session.restart" => {
                let choice = start_choice(step)?;
                let size = seed_size(step, &choice)?;
                self.model().restart(&s, named.instance, &choice, size)
            }
            "grant.revoke" => self.model().revoke(&s),
            "session.mode" => {
                let mode = Mode::parse(text(step, "mode", None)?)
                    .ok_or_else(|| bad(step, "mode is ask, agent or auto"))?;
                self.model().set_mode(&s, mode)
            }
            "session.overrides" => {
                let tools = list(step, "tools")?;
                self.model().set_overrides(&s, &tools)
            }
            "approval.approve" | "approval.reject" => {
                let call = text(step, "call", None)?.to_owned();
                // `other_approval` answers with an approval ID that was never
                // raised for this operation.
                let approval = flag(step, "other_approval", false)?.then_some(u32::MAX);
                let approve = step.action == "approval.approve";
                self.model().answer(&call, approve, approval)
            }
            "op.acknowledge" => {
                let call = text(step, "call", None)?.to_owned();
                self.model().acknowledge(&call)
            }
            // Callers' credentials and their connections (section 3.6).
            "credential.add" | "credential.remove" => {
                let credential = text(step, "credential", None)?.to_owned();
                let known = self.model().knows_credential(&credential);
                if step.action == "credential.add" {
                    if known {
                        return Err(bad(step, "the credential label is already in use"));
                    }
                    self.model().credential_add(&credential, &who)
                } else {
                    if !known {
                        return Err(bad(step, "there is no such credential"));
                    }
                    self.model().credential_remove(&credential)
                }
            }
            "client.connect" => {
                let connection = text(step, "connection", None)?.to_owned();
                let credential = text(step, "credential", None)?.to_owned();
                if self.model().sender(&connection).is_some() {
                    return Err(bad(step, "the connection label is already in use"));
                }
                self.model().client_connect(&connection, &credential)
            }
            "client.disconnect" => {
                let connection = text(step, "connection", None)?.to_owned();
                if self.model().sender(&connection).is_none() {
                    return Err(bad(step, "there is no such connection"));
                }
                self.model().client_disconnect(&connection)
            }
            // Seams.
            "launch.ready" => self.model().launch(&s, true),
            "launch.failed" => self.model().launch(&s, false),
            "containment.report" => {
                let result = text(step, "result", None)?;
                let quiesced = match result {
                    "quiesced" => true,
                    "unavailable" => false,
                    _ => return Err(bad(step, "result is quiesced or unavailable")),
                };
                let reason = text(step, "reason", Some("not_quiesced"))?.to_owned();
                if !matches!(reason.as_str(), "not_quiesced" | "membership_unknown") {
                    return Err(bad(step, "reason is not_quiesced or membership_unknown"));
                }
                let cleanup_fails = match step.input.get("cleanup_fails") {
                    None => 0,
                    Some(_) => number(step, "cleanup_fails")?,
                };
                self.model()
                    .containment(&s, quiesced, &reason, cleanup_fails)
            }
            "relay.fail" => self.model().relay_fail(&s),
            "storage.fail_write" => {
                let kind = WriteFault::parse(text(step, "kind", None)?)
                    .ok_or_else(|| bad(step, "kind is absent, torn, kept or ack_lost"))?;
                let pass = match step.input.get("after") {
                    None => 0,
                    Some(_) => u32::try_from(number(step, "after")?)
                        .map_err(|_| bad(step, "'after' is too large"))?,
                };
                self.model().arm_write_fault(pass, kind)
            }
            "storage.fail_read" => self.model().fail_read(),
            "kernel.stop" => self.model().stop_kernel(),
            "rules.change" => {
                let names = list(step, "installation_events")?;
                if names.iter().any(|n| !self.config.providers.contains(n)) {
                    return Err(bad(step, "the rules name a configured name"));
                }
                self.model().change_rules(&names)
            }
            "subscriber.reading" => {
                let label = self.subscription(step)?;
                let reading = flag(step, "reading", true)?;
                self.model().subscriber_reading(&label, reading)
            }
            "storage.fill" => {
                let leave = space(step, "leave")?;
                let short = count(step, "short", 0)?;
                if short > leave.units(&self.config) {
                    return Err(bad(step, "'short' is more than 'leave'"));
                }
                self.model().fill(leave, short)
            }
            "kernel.restart" => {
                let raise = space(step, "raise")?;
                let unavailable = list(step, "unavailable")?;
                let self_test = flag(step, "self_test", true)?;
                let corrupt = flag(step, "corrupt", false)?;
                let changed = changed(step)?;
                self.model()
                    .kernel_restart(&unavailable, self_test, corrupt, raise, &changed)
            }
            "clock.advance" => {
                let ms = number(step, "ms")?;
                if flag(step, "timers_late", false)? {
                    self.model().advance_late(ms)
                } else {
                    self.model().advance(ms)
                }
            }
            // The scripted harness.
            "harness.report" => {
                let call = text(step, "call", None)?.to_owned();
                let tool = text(step, "tool", None)?.to_owned();
                let via = Via::parse(text(step, "via", Some("hook"))?)
                    .ok_or_else(|| bad(step, "via is hook, permission or inband"))?;
                let instance = opt_number(step, "instance")?;
                if self.model().earlier_call(&call) {
                    return Err(bad(
                        step,
                        &format!("call label '{call}' names an earlier generation's operation"),
                    ));
                }
                let args = args(step)?;
                let extent = extent(step)?;
                // A file edit is outside the write roots when its arguments
                // say so with the boolean `outside = true`.
                let outside = step
                    .input
                    .get("args")
                    .and_then(Value::as_table)
                    .and_then(|a| a.get("outside"))
                    == Some(&Value::Boolean(true));
                self.model()
                    .report(&s, instance, &call, &tool, &args, &extent, outside, via)
            }
            "harness.calls_until_denied" => return self.calls_until_denied(step, &s),
            "harness.echo" => {
                let call = text(step, "call", None)?.to_owned();
                let size = number(step, "size")?;
                let result = flag(step, "result", false)?;
                if !self.model().has_turn(&s) {
                    return Err(bad(step, "output belongs to a turn, and there is none"));
                }
                self.model().echo(&s, &call, size, result)
            }
            "harness.result" => {
                let call = text(step, "call", None)?.to_owned();
                let error = flag(step, "error", false)?;
                let digest = text(step, "digest", Some("d"))?.to_owned();
                let instance = opt_number(step, "instance")?;
                let size = count(step, "size", 0)?;
                self.model()
                    .result(&s, instance, &call, error, &digest, size)
            }
            "harness.content" => {
                let size = number(step, "size")?;
                if !self.model().has_turn(&s) {
                    return Err(bad(step, "content belongs to a turn, and there is none"));
                }
                self.model().content(&s, size)
            }
            "harness.withdraw" => {
                let call = text(step, "call", None)?.to_owned();
                let instance = opt_number(step, "instance")?;
                self.model().withdraw(&s, instance, &call)
            }
            "harness.turn_result" => {
                let error = flag(step, "error", false)?;
                let input = opt_text(step, "input")?.map(str::to_owned);
                self.model().turn_result(&s, error, input.as_deref())
            }
            "harness.input" => {
                let input = text(step, "input", None)?.to_owned();
                let event = text(step, "event", None)?.to_owned();
                if !matches!(
                    event.as_str(),
                    "queued" | "started" | "completed" | "cancelled" | "refused"
                ) {
                    return Err(bad(
                        step,
                        "event is queued, started, completed, cancelled or refused",
                    ));
                }
                self.model().input_event(&s, &input, &event)
            }
            "harness.announce" => {
                let input = text(step, "input", None)?.to_owned();
                self.model().announce(&s, &input)
            }
            "harness.exit" => self.model().harness_exit(&s),
            "harness.violation" => self.model().harness_violation(&s),
            "harness.unknown" => {
                let display_only = flag(step, "display_only", false)?;
                self.model().harness_unknown(&s, display_only)
            }
            "harness.reading" => {
                let reading = flag(step, "reading", true)?;
                self.model().harness_reading(&s, reading)
            }
            // A scripted provider.
            "provider.result" => {
                let call = text(step, "call", None)?.to_owned();
                let ok = flag(step, "ok", true)?;
                let not_applied = flag(step, "not_applied", false)?;
                let digest = text(step, "digest", Some("d"))?.to_owned();
                let size = count(step, "size", 0)?;
                self.model()
                    .provider_result(&provider, &call, ok, not_applied, &digest, size)
            }
            "provider.violation" => {
                let call = opt_text(step, "call")?.map(str::to_owned);
                self.model().provider_violation(&provider, call.as_deref())
            }
            "provider.disconnect" => self.model().provider_disconnect(&provider),
            "provider.connect" => {
                let own = format!("provider:{provider}");
                let credential = text(step, "credential", Some(&own))?.to_owned();
                self.model().provider_connect(&provider, &credential)
            }
            "provider.reading" => {
                let reading = flag(step, "reading", true)?;
                self.model().provider_reading(&provider, reading)
            }
            "provider.query_answer" => {
                let call = text(step, "call", None)?.to_owned();
                let answer = text(step, "answer", None)?.to_owned();
                if !matches!(answer.as_str(), "not_found" | "still_running") {
                    return Err(bad(step, "answer is not_found or still_running"));
                }
                self.model().query_answer(&call, &answer)
            }
            // Observation.
            "observe.log" => {
                let steps = self.model().take_log();
                let steps = steps.into_iter().map(strings).collect();
                return Ok(one("steps", Value::Array(steps)));
            }
            "observe.records" => {
                let mut records: Vec<String> =
                    self.model().take_log().into_iter().flatten().collect();
                records.sort();
                return Ok(one("records", strings(records)));
            }
            "observe.receipts" => {
                return Ok(one("receipts", strings(self.model().take_receipts())));
            }
            "observe.op" => {
                let call = text(step, "call", None)?;
                let state = self.model().op_state(call).map_or("none", |s| s.name());
                return Ok(one("state", Value::String(state.to_owned())));
            }
            "observe.call" => {
                let seen = self.model().call_seen(text(step, "call", None)?);
                let count = |n: u64| Value::Integer(i64::try_from(n).unwrap_or(i64::MAX));
                let mut table = Table::new();
                table.insert("recorded".to_owned(), seen.recorded.into());
                table.insert("copies".to_owned(), count(seen.copies));
                table.insert("results".to_owned(), count(seen.results));
                if let Some(invoked) = seen.invoked {
                    table.insert("invoked".to_owned(), invoked.into());
                }
                return Ok(Value::Table(table));
            }
            "observe.session" => {
                let state = self.model().session_state(&s).map_or("none", |x| x.name());
                return Ok(one("state", Value::String(state.to_owned())));
            }
            "observe.session_id" => {
                let new = self
                    .model()
                    .session_id_new(&s)
                    .ok_or_else(|| bad(step, &format!("this generation has no session '{s}'")))?;
                return Ok(one("new", Value::Boolean(new)));
            }
            "observe.turn" => {
                let turn = text(step, "turn", None)?.to_owned();
                let mut table = Table::new();
                match self.model().turn_state(&turn) {
                    None => {
                        table.insert("state".to_owned(), Value::String("none".to_owned()));
                    }
                    Some((state, reason)) => {
                        table.insert("state".to_owned(), Value::String(state.name().to_owned()));
                        if !reason.is_empty() {
                            table.insert("reason".to_owned(), Value::String(reason));
                        }
                    }
                }
                return Ok(Value::Table(table));
            }
            "observe.hold" => return Ok(one("shown", strings(self.model().hold(&s)))),
            "observe.steer" => {
                let label = text(step, "steer", None)?.to_owned();
                let state = self
                    .model()
                    .steer_state(&label)
                    .map_or("none", |x| x.name());
                return Ok(one("state", Value::String(state.to_owned())));
            }
            "observe.delivered" => return self.delivered(step),
            "observe.deliveries" => return self.deliveries(step),
            "observe.relay" => return self.relay_value(step, &s),
            "observe.subscription" => return self.standing(step),
            "observe.needs_owner" => {
                let needs = self
                    .model()
                    .needs_owner()
                    .map_err(|code| bad(step, &format!("the read was refused {code}")))?;
                return Ok(one("needs", strings(needs)));
            }
            "observe.outside_lists" => {
                return Ok(one("events", strings(self.model().outside_lists())));
            }
            "observe.notices" => {
                return Ok(one("notices", strings(self.model().take_notices())));
            }
            "observe.counter" => {
                let name = text(step, "name", None)?.to_owned();
                let count = i64::try_from(self.model().counter(&name)).unwrap_or(i64::MAX);
                return Ok(one("count", Value::Integer(count)));
            }
            other => {
                return Err(AdapterError::Unsupported(format!(
                    "the reference model has no action '{other}'"
                )));
            }
        };
        Ok(effect(e))
    }

    /// The correct model writes no record that nothing paid for and never
    /// goes over the store's bound (section 3.10): the formula is checked
    /// against everything the scenarios make the model write. It also writes
    /// no event type and no value that is on no closed list (section 3.12).
    fn end(&mut self) -> Result<(), AdapterError> {
        let Some(model) = self.model.take() else {
            return Ok(());
        };
        if self.faults.is_empty() && !model.unpaid().is_empty() {
            return Err(AdapterError::Failed(format!(
                "nothing paid for: {}",
                model.unpaid().join("; ")
            )));
        }
        // Check one finds the kernel at odds with its own records (section
        // 4.7.3, items 3 and 7): never in a correct one.
        if self.faults.is_empty() && model.counter("invariant_violation") > 0 {
            return Err(AdapterError::Failed(
                "the kernel contradicted its own records".to_owned(),
            ));
        }
        let outside = model.outside_lists();
        if self.faults.is_empty() && !outside.is_empty() {
            return Err(AdapterError::Failed(format!(
                "on no closed list: {}",
                outside.join("; ")
            )));
        }
        Ok(())
    }
}
