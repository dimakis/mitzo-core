//! The model's configuration: the launch manifest's tool table, the providers
//! and the limits of section 3.8.
//!
//! Every value has a default, so most scenarios need no `config` step. A
//! scenario that needs another value sets it with a `config` step before its
//! first other step.

use std::collections::BTreeMap;

use toml::{Table, Value};

use crate::reserve::Sizes;

/// Who runs a tool (section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Native: a tool built into the harness. The kernel answers allow or deny.
    N,
    /// Kernel-executed: a Mitzo tool, called in-band and run by a provider.
    K,
}

/// A tool's class in the version 1 policy (section 3.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// N, read-only.
    Read,
    /// N, file edit. Inside or outside the write roots is decided per call,
    /// from the call's `outside` argument.
    Edit,
    /// N, shell. Always effectful.
    Shell,
    /// N, start of a sub-agent.
    Subagent,
    /// K, read-only.
    ReadOnly,
    /// K, effectful.
    Effectful,
}

/// One row of the manifest's tool table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    /// N or K.
    pub kind: Kind,
    /// Policy class.
    pub class: Class,
    /// Marked "always asks" (K only).
    pub always_asks: bool,
    /// Opens a session (K only). Always marked "always asks".
    pub opens_session: bool,
    /// The provider that runs it (K only).
    pub provider: String,
}

/// The configuration the model runs under.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The fixed set of providers, by name.
    pub providers: Vec<String>,
    /// The manifest's tool table, by exact name.
    pub tools: BTreeMap<String, Tool>,
    /// How long an approval waits, in milliseconds (row 9).
    pub approval_expiry: u64,
    /// The provider deadline (rows 13 and 29).
    pub provider_deadline: u64,
    /// The native deadline (row 23).
    pub native_deadline: u64,
    /// The cancel deadline (rows 16, 16a, T5 and T6).
    pub cancel_deadline: u64,
    /// The launch deadline (row S3).
    pub launch_deadline: u64,
    /// The steer deadline (row T10a).
    pub steer_deadline: u64,
    /// Pending approvals per session (row 1).
    pub max_pending_approvals: usize,
    /// Operations in flight per session (row 1).
    pub max_in_flight: usize,
    /// Steers per turn (row T9).
    pub steers_per_turn: usize,
    /// Query answers recorded per operation (row 28).
    pub query_answers: usize,
    /// Containment retries per session (row S7).
    pub containment_retries: u64,
    /// The result bound, in units (section 3.10, bounded records).
    pub result_bound: u64,
    /// Content per turn, in units (section 3.10).
    pub content_limit: u64,
    /// The profiles each session's relay serves (section 4.3): one
    /// credential record each in a launch's allowance.
    pub relay_profiles: u64,
    /// How many further kernel starts are kept paid for (section 3.10).
    pub paid_starts: u64,
    /// N of section 4.3: the kernel writes a budget count every N requests.
    /// Never 0.
    pub count_every: u64,
    /// A subscriber's buffer, in events (sections 3.8 and 3.12).
    pub subscriber_buffer: usize,
    /// Live subscriptions a caller may hold (section 3.12, `limit`).
    pub max_subscriptions: usize,
    /// The services that may read installation events (section 3.12).
    pub installation_events: Vec<String>,
    /// The maximum sizes of a record and a receipt. Not a scenario's to
    /// set: no scenario may depend on them.
    pub sizes: Sizes,
    /// The manifest's `interrupt_stops_tools` capability (section 4.6; rows
    /// T4, T7, 30 and S4): whether the harness's interrupt stops a tool that
    /// is already running. On by default here, so that most scenarios see
    /// the ordinary row T4; the note's manifests declare it off until an
    /// admission shows otherwise, and a scenario sets it off to test that.
    pub interrupt_stops_tools: bool,
}

impl Default for Config {
    fn default() -> Self {
        let mut tools = BTreeMap::new();
        let mut add = |name: &str, kind, class, always_asks, opens_session| {
            tools.insert(
                name.to_owned(),
                Tool {
                    kind,
                    class,
                    always_asks: always_asks || opens_session,
                    opens_session,
                    provider: if kind == Kind::K {
                        "mitzo".to_owned()
                    } else {
                        String::new()
                    },
                },
            );
        };
        add("Read", Kind::N, Class::Read, false, false);
        add("Edit", Kind::N, Class::Edit, false, false);
        add("Bash", Kind::N, Class::Shell, false, false);
        add("Task", Kind::N, Class::Subagent, false, false);
        add("mitzo.search", Kind::K, Class::ReadOnly, false, false);
        add("mitzo.note", Kind::K, Class::Effectful, false, false);
        add("mitzo.post", Kind::K, Class::Effectful, true, false);
        add("mitzo.open_session", Kind::K, Class::Effectful, true, true);
        Self {
            providers: vec!["mitzo".to_owned()],
            tools,
            approval_expiry: 120_000,
            provider_deadline: 60_000,
            native_deadline: 600_000,
            cancel_deadline: 10_000,
            launch_deadline: 30_000,
            steer_deadline: 10_000,
            max_pending_approvals: 8,
            max_in_flight: 16,
            steers_per_turn: 4,
            query_answers: 3,
            containment_retries: 3,
            result_bound: 100,
            content_limit: 1_000,
            relay_profiles: 1,
            paid_starts: 2,
            count_every: 10,
            subscriber_buffer: 1_000,
            max_subscriptions: 8,
            installation_events: Vec::new(),
            sizes: Sizes::default(),
            interrupt_stops_tools: true,
        }
    }
}

impl Config {
    /// Apply a `config` step's input. Unknown keys are an error, so a typo
    /// cannot leave a default in force silently.
    pub fn apply(&mut self, input: &Table) -> Result<(), String> {
        for (key, value) in input {
            match key.as_str() {
                "approval_expiry" => self.approval_expiry = int(key, value)?,
                "provider_deadline" => self.provider_deadline = int(key, value)?,
                "native_deadline" => self.native_deadline = int(key, value)?,
                "cancel_deadline" => self.cancel_deadline = int(key, value)?,
                "launch_deadline" => self.launch_deadline = int(key, value)?,
                "steer_deadline" => self.steer_deadline = int(key, value)?,
                "max_pending_approvals" => self.max_pending_approvals = size(key, value)?,
                "max_in_flight" => self.max_in_flight = size(key, value)?,
                "steers_per_turn" => self.steers_per_turn = size(key, value)?,
                "query_answers" => self.query_answers = size(key, value)?,
                "containment_retries" => self.containment_retries = int(key, value)?,
                "result_bound" => self.result_bound = int(key, value)?,
                "content_limit" => self.content_limit = int(key, value)?,
                "relay_profiles" => self.relay_profiles = int(key, value)?,
                "paid_starts" => self.paid_starts = int(key, value)?,
                "count_every" => {
                    self.count_every = int(key, value)?;
                    if self.count_every == 0 {
                        return Err("config key 'count_every' must be at least 1".to_owned());
                    }
                }
                "subscriber_buffer" => self.subscriber_buffer = size(key, value)?,
                "max_subscriptions" => self.max_subscriptions = size(key, value)?,
                "installation_events" => {
                    self.installation_events = names(key, value)?;
                }
                "interrupt_stops_tools" => {
                    self.interrupt_stops_tools = value
                        .as_bool()
                        .ok_or("config key 'interrupt_stops_tools' needs true or false")?;
                }
                "providers" => {
                    let names = names(key, value)?;
                    if !names.iter().any(|name| name == "mitzo") {
                        return Err("the providers must include 'mitzo', which runs the default Mitzo tools".to_owned());
                    }
                    self.providers = names;
                }
                other => return Err(format!("unknown config key '{other}'")),
            }
        }
        match self
            .installation_events
            .iter()
            .find(|name| !self.providers.contains(name))
        {
            Some(name) => Err(format!("'{name}' is not one of the providers")),
            None => Ok(()),
        }
    }
}

fn names(key: &str, value: &Value) -> Result<Vec<String>, String> {
    value
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .ok_or_else(|| format!("config key '{key}' needs a list of names"))
}

fn int(key: &str, value: &Value) -> Result<u64, String> {
    value
        .as_integer()
        .and_then(|v| u64::try_from(v).ok())
        .ok_or_else(|| format!("config key '{key}' needs a non-negative integer"))
}

fn size(key: &str, value: &Value) -> Result<usize, String> {
    int(key, value).and_then(|v| usize::try_from(v).map_err(|e| format!("{key}: {e}")))
}
