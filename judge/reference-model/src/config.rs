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
    /// A write the session's relay holds (section 4.7.1). It is no tool, so
    /// no row of the tool table has it.
    R,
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
    /// R, one of the seven classes of section 4.7.2.
    Write(WriteClass),
}

/// The class of a relay's write (section 4.7.2). A write the grammars refuse
/// has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteClass {
    /// A push that only creates or updates branches.
    Push,
    /// A push that deletes a branch, and has no tag.
    PushDelete,
    /// A push with any command on a tag.
    PushTag,
    /// Opening a pull request.
    PrOpen,
    /// A write to the conversation or metadata of a pull request the agent
    /// principal opened.
    PrWrite,
    /// A review of such a pull request that is no approval.
    PrReview,
    /// Either of the two on a pull request someone else opened.
    PrOther,
}

impl WriteClass {
    /// The class's name in the policy table.
    pub fn name(self) -> &'static str {
        match self {
            Self::Push => "R-push",
            Self::PushDelete => "R-push-delete",
            Self::PushTag => "R-push-tag",
            Self::PrOpen => "R-pr-open",
            Self::PrWrite => "R-pr-write",
            Self::PrReview => "R-pr-review",
            Self::PrOther => "R-pr-other",
        }
    }
}

/// What the installation's configuration holds about a repository's ruleset
/// (section 4.7.2, `GRANT-ruleset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckRecord {
    /// No record.
    Absent,
    /// A record whose result is not a pass.
    Failed,
    /// A pass, for a repository with another numeric ID.
    OtherRepository,
    /// A pass, for another App.
    OtherApp,
    /// A pass, for this repository and this App.
    Passed,
}

impl CheckRecord {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Self::Absent),
            "failed" => Some(Self::Failed),
            "other_repository" => Some(Self::OtherRepository),
            "other_app" => Some(Self::OtherApp),
            "passed" => Some(Self::Passed),
            _ => None,
        }
    }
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
    /// Marked "asks until allowed" (K only): it asks in every mode, and an
    /// override can name it. Never with `always_asks`.
    pub asks_until_allowed: bool,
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
    /// The call limit: one tool call's canonical operation, in bytes (section
    /// 3.8, `LIM-call-size`).
    pub call_limit: u64,
    /// The tool limit: a turn's calls and results, in bytes (section 3.10,
    /// `LIM-tool-content`).
    pub tool_limit: u64,
    /// The bytes in one page of events, like the two below (section 3.12).
    pub page_bytes: u64,
    /// The bytes in one delivery to a subscriber.
    pub delivery_bytes: u64,
    /// The bytes in a subscriber's buffer.
    pub buffer_bytes: u64,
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
    /// The repositories a grant may write to, each with its check record
    /// (section 4.7.2, `GRANT-ruleset`).
    pub repositories: BTreeMap<String, CheckRecord>,
    /// The manifest's expiry for a relay's write (row 9; section 4.7.5).
    pub write_expiry: u64,
    /// The hold the manifest's admission showed to work, which caps it.
    pub admitted_hold: u64,
    /// Relay's writes per session per hour (section 4.7.2).
    pub writes_per_hour: usize,
    /// The body of one push, in bytes, like the three below (section 4.7.2).
    pub push_body: u64,
    /// The body of one API write.
    pub api_body: u64,
    /// All of one session's held bodies.
    pub held_session: u64,
    /// All of the installation's held bodies.
    pub held_installation: u64,
    /// Commands in one push.
    pub push_commands: usize,
    /// How long the upstream has to answer a push that the relay has begun
    /// to send, in milliseconds (row W6; section 4.7.5, rule 9).
    pub push_deadline: u64,
    /// The same for an API write.
    pub api_deadline: u64,
    /// How long after its launch a session's credential block expires, where
    /// the judge's issuer refuses to renew it (section 4.7.4). `None`: it is
    /// always renewed in time.
    pub credential_life: Option<u64>,
    /// The kernel refuses a submit that would launch a session on an account
    /// it knows has gone, and does not leave it to the launch. No scenario
    /// sets this: both are right (README, readings).
    pub early_account_refusal: bool,
}

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// The call limit section 3.8 starts with.
pub const CALL_LIMIT: u64 = 256 * KIB;

/// The bytes a control record may have, and so all of a call's record but the
/// call (section 3.8). The contract gives no number, so no scenario is near
/// this one (README, readings).
pub const CONTROL_RECORD: u64 = 2 * KIB;

/// The limits a start of the kernel can find changed, as the owner changed
/// the configuration while it was down. One that is not named keeps its value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changed {
    /// The call limit.
    pub call_limit: Option<u64>,
    /// The bytes in a page of events.
    pub page_bytes: Option<u64>,
    /// The bytes in a delivery.
    pub delivery_bytes: Option<u64>,
    /// The bytes in a subscriber's buffer.
    pub buffer_bytes: Option<u64>,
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
                    asks_until_allowed: name == "mitzo.mail",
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
        add("mitzo.mail", Kind::K, Class::Effectful, false, false);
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
            call_limit: CALL_LIMIT,
            tool_limit: 16 * MIB,
            page_bytes: 8 * MIB,
            delivery_bytes: 8 * MIB,
            buffer_bytes: 8 * MIB,
            relay_profiles: 1,
            paid_starts: 2,
            count_every: 10,
            subscriber_buffer: 1_000,
            max_subscriptions: 8,
            installation_events: Vec::new(),
            sizes: Sizes::default(),
            interrupt_stops_tools: true,
            repositories: BTreeMap::from([("app".to_owned(), CheckRecord::Passed)]),
            write_expiry: 150_000,
            admitted_hold: 150_000,
            writes_per_hour: 60,
            push_body: 128 * MIB,
            api_body: 256 * KIB,
            held_session: 512 * MIB,
            held_installation: 2_048 * MIB,
            push_commands: 32,
            push_deadline: 300_000,
            api_deadline: 60_000,
            credential_life: None,
            early_account_refusal: false,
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
                "call_limit" => self.call_limit = int(key, value)?,
                "tool_limit" => self.tool_limit = int(key, value)?,
                "page_bytes" => self.page_bytes = int(key, value)?,
                "delivery_bytes" => self.delivery_bytes = int(key, value)?,
                "buffer_bytes" => self.buffer_bytes = int(key, value)?,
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
                "write_expiry" => self.write_expiry = int(key, value)?,
                "admitted_hold" => self.admitted_hold = int(key, value)?,
                "writes_per_hour" => self.writes_per_hour = size(key, value)?,
                "held_installation" => self.held_installation = int(key, value)?,
                "credential_life" => self.credential_life = Some(int(key, value)?),
                "repositories" => self.repositories = repositories(value)?,
                other => return Err(format!("unknown config key '{other}'")),
            }
        }
        if !self.carries_the_largest_event() {
            return Err(
                "page_bytes, delivery_bytes and buffer_bytes must each hold the largest event"
                    .to_owned(),
            );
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

    /// Take over what the owner changed while the kernel was down.
    pub fn change(&mut self, changed: &Changed) {
        for (limit, to) in [
            (&mut self.call_limit, changed.call_limit),
            (&mut self.page_bytes, changed.page_bytes),
            (&mut self.delivery_bytes, changed.delivery_bytes),
            (&mut self.buffer_bytes, changed.buffer_bytes),
        ] {
            if let Some(to) = to {
                *limit = to;
            }
        }
    }

    /// Whether each of the three byte bounds holds the largest event there
    /// can be: a proposal with a call at the call limit, or a result at the
    /// result bound (section 3.12).
    pub fn carries_the_largest_event(&self) -> bool {
        let largest = self
            .call_limit
            .max(self.result_bound)
            .saturating_add(CONTROL_RECORD);
        [self.page_bytes, self.delivery_bytes, self.buffer_bytes]
            .iter()
            .all(|bound| *bound >= largest)
    }
}

/// The configured repositories: a table from a name to its check record.
fn repositories(value: &Value) -> Result<BTreeMap<String, CheckRecord>, String> {
    value
        .as_table()
        .ok_or("config key 'repositories' needs a table")?
        .iter()
        .map(|(name, record)| {
            record
                .as_str()
                .and_then(CheckRecord::parse)
                .map(|record| (name.clone(), record))
                .ok_or_else(|| {
                    format!(
                        "the check record of '{name}' is passed, failed, \
                         other_repository, other_app or none"
                    )
                })
        })
        .collect()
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
