//! Durable records and the step that carries them.
//!
//! A **step** is one row's durable write: every record the row writes "in one
//! durable step" (section 3.10). A step is encoded as one journal envelope, so
//! it has one frame and one checksum, and a tear discards the whole step and
//! never part of it.
//!
//! Record kinds use the note's names (`op.proposed`, `session.opening`, ...).
//! Every durable record is an event (section 3.12); the client event mapping
//! is done above this module.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use mitzo_relay_control::write::WriteClass;
use serde::{Deserialize, Serialize};

use crate::ids::{
    CommandId, Epoch, InstanceNo, OwnerId, PolicyRevision, Position, ProviderName, SessionId,
    SessionRevision, ToolName, TurnId,
};
use crate::network::{InstallationId, RepositoryId};
use crate::op::{
    ApprovalId, BoundedResult, CancelCause, DenyReason, DiscardCause, EffectClass, OpId, OpKind,
    Origin, QueryAnswer, TurnCancelCause, TurnEndReason, UnknownReason,
};
use crate::reserve::ReserveConfig;

/// The envelope version of an encoded [`Step`].
pub const STEP_VERSION: u16 = 1;

/// What `op.proposed` holds of a write beside what every operation has (row
/// W1 and section 4.7.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteProposal {
    /// Its class.
    pub class: WriteClass,
    /// The relay's ID for the request, which keys the operation within its
    /// launch.
    pub request: u64,
    /// The target repository, from the wire binding.
    pub repository: RepositoryId,
    /// The App installation whose token would send it.
    pub installation: InstallationId,
    /// The digest of the session's network grant as `session.opening`
    /// records it. Nothing changes a grant within a session.
    pub grant: Digest,
    /// The held body's length in bytes, from the wire binding.
    pub body_len: u64,
    /// The wire binding, exactly as the relay sent it.
    pub binding: String,
    /// The SHA-256 of `binding`.
    pub binding_digest: Digest,
}

/// One durable step: the records a row writes together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// The installation's owner. Every record carries it (section 1).
    pub owner: OwnerId,
    /// The epoch of the kernel instance that wrote the step.
    pub epoch: Epoch,
    /// The kernel's clock when the step was written, in milliseconds since
    /// the Unix epoch.
    pub at: u64,
    /// Rule `EV-command-id` (revision 20): the ID of the command that caused
    /// this step, if a command did. A step has one trigger, so every record
    /// of it is that command's, and every event it yields carries the ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandId>,
    /// The records, in order.
    pub records: Vec<Record>,
}

/// The longest command ID admitted (section 3.6, step 2). Bounded so that a
/// step's framing, which carries the ID, is bounded too (section 3.10).
/// Interim, see r21 question: the note bounds records, not command IDs.
pub const COMMAND_ID_BOUND: usize = 256;

/// Step 2: a command ID the kernel accepts: at most [`COMMAND_ID_BOUND`]
/// bytes of printable ASCII other than `"` and `\`. Such an ID encodes to
/// exactly its own length, which is what [`Step::framing`] charges for, so
/// no step a command causes can carry more than the reserve paid for.
pub fn command_id_valid(id: &str) -> bool {
    id.len() <= COMMAND_ID_BOUND
        && id
            .bytes()
            .all(|b| (0x20..=0x7e).contains(&b) && b != b'"' && b != b'\\')
}

/// Step 4: who sent a command, as authenticated, so that one caller's
/// command IDs never collide with another's (section 3.6).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallerId {
    /// The owner.
    #[default]
    Owner,
    /// A configured service, by name.
    Service(ProviderName),
    /// A configured provider, by name.
    Provider(ProviderName),
}

impl CallerId {
    /// Whether it is the owner (the default, not written out).
    pub fn is_owner(&self) -> bool {
        *self == Self::Owner
    }
}

impl Step {
    /// Encode as a journal payload.
    pub fn encode(&self) -> Vec<u8> {
        // Serialising plain data with string keys cannot fail.
        serde_json::to_vec(self).unwrap_or_else(|e| unreachable!("step encodes: {e}"))
    }

    /// The bytes a step adds around its records, at most, for `owner`: the
    /// header fields at their longest, the list's brackets, and one separator
    /// per record. The reserve charges this to every record, so the charges
    /// of a step's records always cover the whole step.
    pub fn framing(owner: &OwnerId) -> u64 {
        let empty = Self {
            owner: owner.clone(),
            epoch: Epoch(u64::MAX),
            at: u64::MAX,
            command: Some(CommandId::new("x".repeat(COMMAND_ID_BOUND))),
            records: Vec::new(),
        };
        empty.encode().len() as u64 + 1
    }

    /// Decode a journal payload.
    pub fn decode(payload: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(payload)
    }
}

/// A SHA-256 digest, written as lowercase hex.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Digest(pub [u8; 32]);

impl Digest {
    /// The digest of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(mitzo_crypto_provider::digest::sha256(bytes))
    }

    fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Digest({})", self.hex())
    }
}

impl Serialize for Digest {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        // Bytes, never string slices: a multibyte character must be refused,
        // not split. Only lowercase hex digits are accepted.
        let bytes = s.as_bytes();
        if bytes.len() != 64 {
            return Err(serde::de::Error::custom("digest is not 64 hex digits"));
        }
        let digit = |b: u8| match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            _ => Err(serde::de::Error::custom("digest is not lowercase hex")),
        };
        let mut out = [0u8; 32];
        for (byte, pair) in out.iter_mut().zip(bytes.chunks_exact(2)) {
            *byte = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Ok(Self(out))
    }
}

/// Where a command ID is unique (section 3.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// `session.open`, grants and other installation commands.
    Installation,
    /// Commands about one session.
    Session(SessionId),
}

/// A permission mode (section 3.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Anything with an effect asks the owner.
    Ask,
    /// File edits inside the write roots are allowed; shell and effectful
    /// Mitzo tools ask.
    Agent,
    /// Everything not marked "always asks" is allowed.
    Auto,
}

/// Section 3.12, `turn.content`: the kinds of a turn's display-only content
/// that the harness reports outside an operation. Tool calls and tool
/// results, the other named kinds, are the operation records themselves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    /// The model's output.
    #[default]
    Output,
    /// Usage: the tokens and context the harness reports.
    Usage,
    /// A compaction report.
    Compaction,
}

impl ContentKind {
    /// Whether it is the model's output (the default, not written out).
    pub fn is_output(&self) -> bool {
        *self == Self::Output
    }
}

/// Row B3 and section 3.12: why `relay.upstream_refused` was written. A
/// closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamReason {
    /// The upstream answered that the credential is not valid (HTTP 401).
    CredentialRefused,
    /// Valid, and not allowed this (HTTP 403).
    PermissionRefused,
    /// The account's usage limit, with when it resets if the upstream said.
    LimitReached,
    /// The relay's own expiry check; nothing was sent. Once in a launch.
    CredentialExpired,
}

/// Rows B2 and B3: what a refusal record is deduplicated by: the turn that
/// was running, or, outside a turn, the launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RefusalScope {
    /// Once for each reason in this turn.
    Turn(TurnId),
    /// Once for each reason in this launch.
    Launch(InstanceNo),
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The unit a budget counts in (section 4.3). Version 1 has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// Model requests run.
    Requests,
}

/// Who opened a session. Read by the event interface's service read rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "by")]
pub enum Opener {
    /// The owner, directly.
    Owner,
    /// A provider serving an approved operation (section 3.5, rule 3): the
    /// opener, and the operation it was opened for (`opened_for`), which
    /// records the child against the operation.
    Provider {
        /// The provider's configured name.
        name: ProviderName,
        /// The operation it was opened for.
        operation: OpId,
    },
}

/// The backend's launch parameters, as it rendered them (section 2). On
/// macOS: the profile's digest and parameters, the relay's port and the boot
/// identity. The kernel records them and never interprets them, except the
/// reservation, which it keeps quarantined (section 3.5), and the session's
/// working directory ([`LaunchParams::WORK_DIR`]), which its policy treats as
/// a write root (section 4: the write roots are the workspace and the
/// session's own directories).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchParams {
    /// The backend's named parameters.
    pub values: BTreeMap<String, String>,
    /// The backend's reservation (on macOS: the relay's port).
    pub reservation: Option<String>,
    /// The launch's marker directory, which rows S6 and S11 name to the
    /// owner (on macOS: the marker pair's directory).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker_dir: Option<String>,
}

impl LaunchParams {
    /// The named parameter a backend sets to the session's working
    /// directory, the workspace its sandbox lets it write, resolved.
    pub const WORK_DIR: &'static str = "work_dir";

    /// The session's working directory, if the backend named one that the
    /// policy can compare paths with ([`crate::policy::write_root_valid`]).
    /// One that is not is ignored: it widens nothing.
    pub fn work_dir(&self) -> Option<&str> {
        self.values
            .get(Self::WORK_DIR)
            .map(String::as_str)
            .filter(|d| crate::policy::write_root_valid(d))
    }

    /// Revision 21 (I2): `launch_digest`, the SHA-256 of these parameters
    /// in the manifest digest's canonical encoding: fields in a fixed order
    /// and maps sorted, serialised as JSON.
    pub fn digest(&self) -> Digest {
        let bytes = serde_json::to_vec(self)
            .unwrap_or_else(|e| unreachable!("launch parameters encode: {e}"));
        Digest::of(&bytes)
    }
}

/// Why a session is stopping (rows S3, S4 and S7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopCause {
    /// The owner closed it.
    Close,
    /// The owner restarted its instance.
    Restart,
    /// Its grant was revoked.
    Revoked,
    /// Its grant reached its own expiry: a revocation by the clock.
    GrantExpired,
    /// A launch step failed.
    LaunchFailed,
    /// The launch deadline passed.
    LaunchDeadline,
    /// Row 22: the instance exited or its channel closed (section 3.12:
    /// `harness_lost`).
    HarnessLost,
    /// The instance broke the protocol.
    ProtocolViolation,
    /// A steer was left over that no row made into a turn.
    SteerUnresolved,
    /// The cancel deadline passed (row T6).
    CancelDeadline,
    /// The relay failed.
    RelayFailed,
    /// The owner asked for containment again (row S7).
    Retry,
    /// Row T4 (revision 20): a cancel with a native operation in flight, on
    /// a harness whose manifest declares `interrupt_stops_tools` off.
    InterruptCannotStop,
    /// Row S3 (revision 21, section 4.3): the custodian issued no
    /// credential for the launch, so nothing reached the relay.
    CredentialUnavailable,
}

/// Why a session is unavailable (row S6; section 3.12's closed list,
/// revision 20). The backend's own text is a diagnostic, never recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    /// Containment ended what it found and could not show a clean scan.
    NotQuiesced,
    /// Containment could not tell which processes belong to the session.
    MembershipUnknown,
    /// The start-up self-test failed (step R1).
    SelfTest,
    /// A relay of an earlier epoch could not be shown gone (step R1).
    Relay,
}

/// What a command's receipt says it did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "result")]
pub enum Admitted {
    /// A session was opened.
    Opened {
        /// The new session.
        session: SessionId,
    },
    /// The command was applied, or recorded to apply later (the command
    /// table in section 3.5 says which).
    Applied,
}

/// The receipt returned for an admitted command, and again for any
/// duplicate of it (section 3.6, step 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    /// The command it answers.
    pub command: CommandId,
    /// The step that admitted it.
    pub at: Position,
    /// What it did.
    pub admitted: Admitted,
}

/// One durable record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Record {
    /// Step R0: a kernel instance started with this epoch.
    #[serde(rename = "kernel.started")]
    KernelStarted {
        /// Higher than any epoch in the log.
        epoch: Epoch,
    },
    /// Step R1: the start-up self-test's result.
    #[serde(rename = "kernel.self_test")]
    SelfTest {
        /// Whether it passed.
        passed: bool,
        /// Quarantined reservations that could not be bound again.
        unbound: Vec<String>,
    },
    /// Section 3.6, step 10: a command was admitted. Written in the same
    /// step as the command's effect, so a duplicate finds its receipt.
    #[serde(rename = "command.admitted")]
    CommandAdmitted {
        /// Who sent it (step 4 keys duplicates by it).
        #[serde(default, skip_serializing_if = "CallerId::is_owner")]
        caller: CallerId,
        /// Its scope.
        scope: Scope,
        /// What it was, for the reserve's accounting.
        method: Method,
        /// The digest of its canonical payload.
        digest: Digest,
        /// The receipt returned.
        receipt: Receipt,
        /// The operation or turn the command acts on, if any. The reserve
        /// charges its receipt to that thing's allowance.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<Subject>,
    },
    /// Rows S1 and S8: a harness instance is being launched.
    #[serde(rename = "session.opening")]
    SessionOpening {
        /// The session.
        session: SessionId,
        /// The instance being launched.
        instance: InstanceNo,
        /// The backend that runs it.
        backend: String,
        /// The launch manifest's digest.
        manifest: Digest,
        /// The backend's launch parameters.
        launch: LaunchParams,
        /// Revision 21 (I2): the SHA-256 of `launch`, in the manifest
        /// digest's canonical encoding. A service reads only this, because
        /// the parameters name the relay port and the boot identity.
        ///
        /// Required, with no default and no step-version bump
        /// (CEN-5746CB7A389B): the kernel has not shipped, so no log
        /// written before revision 21 exists to be read. Once version 1
        /// ships, a change like this needs a default or a new step version.
        launch_digest: Digest,
        /// The session instructions' digest.
        instructions: Digest,
        /// Who opened it. Present on instance 1 only.
        opener: Option<Opener>,
        /// The session's configuration. Present on instance 1 only.
        config: Option<Box<SessionConfig>>,
        /// Row S8 (rule `START-kind`): what this launch was given, from the
        /// pending launch configuration, which this record empties.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launched: Option<LaunchStart>,
        /// Revision 21 (section 3.5): the owner's grants from `serves` on
        /// the open. Instance 1 only, and only on the owner's open.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        serves: Vec<crate::serve::ServeEntry>,
        /// Sections 4.7 and 4.7.2: the session's network grant, with each
        /// repository's numeric ID and its **reduced** permission
        /// (`GRANT-ruleset`). Every later check reads this record. Instance
        /// 1 only, and absent for a session with no network.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network: Option<Box<crate::network::NetworkGrant>>,
    },
    /// Row S2: the instance answered `initialize`.
    #[serde(rename = "session.open")]
    SessionOpen {
        /// The session.
        session: SessionId,
        /// Its current instance.
        instance: InstanceNo,
    },
    /// Rows S3, S4 and S7.
    #[serde(rename = "session.stopping")]
    SessionStopping {
        /// The session.
        session: SessionId,
        /// Why.
        cause: StopCause,
    },
    /// Rows S5 and S10, and step R5a.
    #[serde(rename = "session.quiesced")]
    SessionQuiesced {
        /// The session.
        session: SessionId,
        /// Recorded from the backend's restart evidence (row S10).
        reboot: bool,
    },
    /// Row S6, and step R1.
    #[serde(rename = "session.unavailable")]
    SessionUnavailable {
        /// The session.
        session: SessionId,
        /// Why.
        reason: UnavailableReason,
        /// Row S6 and section 3.12: its marker directory, from its launch's
        /// parameters, if the backend named one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker_dir: Option<String>,
    },
    /// Row S5: the backend's clean-up for an instance (on macOS: its markers
    /// removed).
    #[serde(rename = "session.cleanup")]
    SessionCleanup {
        /// The session.
        session: SessionId,
        /// The instance whose launch was cleaned up.
        instance: InstanceNo,
    },
    /// Row S9.
    #[serde(rename = "session.closed")]
    SessionClosed {
        /// The session.
        session: SessionId,
    },
    /// Row S11. Its processes may still be running.
    #[serde(rename = "session.abandoned")]
    SessionAbandoned {
        /// The session.
        session: SessionId,
        /// Row S11: the marker directory the owner keeps being told of,
        /// from its launch's parameters, if the backend named one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker_dir: Option<String>,
    },
    /// A close was admitted (section 3.5): it is never lost.
    #[serde(rename = "session.close_requested")]
    CloseRequested {
        /// The session.
        session: SessionId,
    },
    /// A restart was admitted.
    #[serde(rename = "session.restart_requested")]
    RestartRequested {
        /// The session.
        session: SessionId,
        /// Rule `START-kind` (revision 20): the whole pending launch
        /// configuration as it stands after this command's patch, so the
        /// newest such record since the last `session.opening` is complete.
        #[serde(default)]
        pending: PendingLaunch,
    },
    /// Rule `START-kind` (revision 20): a seed's text, stored once, as
    /// content of the step of the command that supplied it. Later patches
    /// repeat its digest, not its text.
    #[serde(rename = "content.seed")]
    ContentSeed {
        /// The session.
        session: SessionId,
        /// The text's digest.
        digest: Digest,
        /// The seed.
        text: String,
    },
    /// A mode change (section 3.9).
    #[serde(rename = "session.mode_changed")]
    ModeChanged {
        /// The session.
        session: SessionId,
        /// The new mode.
        mode: Mode,
        /// The new policy revision.
        policy: PolicyRevision,
    },
    /// Revision 21 (section 3.5): the owner set both of a name's grants in
    /// a session, by `session.serve`, or a start converted revision 20's
    /// configured list into this record. A session event.
    #[serde(rename = "session.served")]
    SessionServed {
        /// The session.
        session: SessionId,
        /// The configured name.
        name: ProviderName,
        /// The `deliver` grant.
        deliver: bool,
        /// The `restart` grant.
        restart: bool,
    },
    /// Revision 21 (section 3.5): an all-sessions grant began, admitted by
    /// `service.grant_all`. An installation event.
    #[serde(rename = "service.grant_all_started")]
    GrantAllStarted {
        /// The configured name.
        name: ProviderName,
        /// Whether it gives `deliver`.
        deliver: bool,
        /// Whether it gives `restart`.
        restart: bool,
        /// When it lapses, in milliseconds since the Unix epoch.
        expires_at: u64,
    },
    /// Revision 21 (section 3.5): an all-sessions grant ended. An
    /// installation event, paid for when the grant was admitted.
    #[serde(rename = "service.grant_all_ended")]
    GrantAllEnded {
        /// The configured name.
        name: ProviderName,
        /// Why.
        cause: GrantAllEndCause,
    },
    /// A change to the grant's named-tool overrides (section 3.11).
    #[serde(rename = "session.overrides_changed")]
    OverridesChanged {
        /// The session.
        session: SessionId,
        /// The full new list.
        tools: BTreeSet<ToolName>,
        /// The new policy revision.
        policy: PolicyRevision,
    },
    /// The session's grant was revoked, by the owner or by its own expiry.
    /// Named as section 3.12's event list names it.
    #[serde(rename = "grant.revoked")]
    GrantRevoked {
        /// The session.
        session: SessionId,
        /// True when the clock revoked it.
        expired: bool,
        /// The new policy revision.
        policy: PolicyRevision,
    },
    /// Row B5: the installation's daily cap was set, changed or removed.
    #[serde(rename = "budget.cap")]
    BudgetCap {
        /// The cap, or none.
        value: Option<u64>,
        /// Its unit.
        unit: Unit,
    },
    /// Row B5: a session's budget changed.
    #[serde(rename = "budget.session")]
    BudgetSession {
        /// The session.
        session: SessionId,
        /// The budget. Revision 20: always a number.
        value: u64,
        /// Its unit.
        unit: Unit,
    },
    /// Section 4.3 (revision 21): the custodian issued a credential for a
    /// launch's relay; the client event `relay.credential_issued`, in the
    /// Budget group. Never the value or a digest of it. Durable **before**
    /// the block is passed to the relay. The first issue for each profile
    /// of a launch is paid by the launch's allowance.
    #[serde(rename = "relay.credential_issued")]
    CredentialIssued {
        /// The session.
        session: SessionId,
        /// The launch the block is for.
        instance: InstanceNo,
        /// The enrolled credential, by its label.
        label: String,
        /// Its kind; the event's `kind` (`kind` is this log's record tag,
        /// as for `op_kind`).
        credential_kind: String,
        /// The profile the block is for.
        profile: crate::ports::CredentialProfile,
        /// When it expires, in the kernel's milliseconds, if it does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expiry: Option<u64>,
        /// Whether it is a re-enrolment: a second issue for the same launch
        /// (`github-app-token` only).
        reenrolment: bool,
        /// Which credential it was (revision 26, `ENROL-in-use`). A record
        /// from before that revision has no such member, and is read as
        /// `none`.
        #[serde(default)]
        credential: crate::ids::CredentialRef,
    },

    /// Row B1 and step R1: a session's written budget count, with the day's
    /// count as of the same step; the client event `budget.count`. Row B1
    /// writes one when the session's or the day's count reaches a multiple
    /// of the configured interval; step R1 writes each session's resumed
    /// count.
    #[serde(rename = "budget.count")]
    BudgetCount {
        /// The session.
        session: SessionId,
        /// The accounting day, `YYYY-MM-DD`.
        day: String,
        /// The session's count.
        session_count: u64,
        /// The day's count.
        day_count: u64,
        /// Its unit.
        unit: Unit,
        /// Step R1: a resumed count, paid for by the start's reserve.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        resumed: bool,
    },
    /// Step R1: the accounting day's resumed count for the installation,
    /// written before any ask is answered, in the same step as each
    /// session's resumed `budget.count`. Kernel-internal: it is not a
    /// client event (a client sees the day's count on each session's
    /// `budget.count`). Interim, see r21 question.
    #[serde(rename = "budget.day_count")]
    BudgetDayCount {
        /// The accounting day, `YYYY-MM-DD`.
        day: String,
        /// The day's resumed count.
        day_count: u64,
        /// Its unit.
        unit: Unit,
    },
    /// Revision 21 (section 3.5): revision 20's configured session list was
    /// converted into `session.served` records, once; no later start
    /// converts it again. Kernel-internal: not a client event.
    #[serde(rename = "serve.list_converted")]
    ServeListConverted {},
    /// Section 3.10: the new generation's first record, and an
    /// installation event (section 3.12): the chain from the old generation.
    #[serde(rename = "store.rotated")]
    StoreRotated {
        /// The new generation.
        generation: u64,
        /// The digest of the old generation's last record.
        previous_digest: Digest,
    },
    /// Section 3.10's carried list: the epoch in force, so step R0 takes a
    /// higher one. Interim, see r21 question: the note names no record for
    /// it, and also carries no next session ID; without one a session ID
    /// of the old generation would be used again, so it is carried here.
    #[serde(rename = "store.carried_epoch")]
    CarriedEpoch {
        /// The epoch in force.
        epoch: Epoch,
        /// The lowest session ID not yet used.
        next_session: SessionId,
    },
    /// Section 3.10's carried list: an abandoned session whose markers are
    /// not recorded removed: its ID, its launch (the marker directory, the
    /// boot identity if recorded, and the reservation are its launch
    /// parameters), which step R1 still owes after a reboot.
    #[serde(rename = "store.carried_abandoned")]
    CarriedAbandoned {
        /// The session.
        session: SessionId,
        /// Its last launch.
        instance: InstanceNo,
        /// That launch's parameters, as the backend rendered them.
        launch: LaunchParams,
        /// Its session revision, so revisions a client has seen never go
        /// back across a rotation (CEN-9B4CE78DA399). Interim, see r21
        /// question: the note's carried list names neither revision.
        revision: SessionRevision,
        /// Its policy revision, for the same reason.
        policy: PolicyRevision,
    },
    /// Section 3.10's carried list: the daily cap in force, the accounting
    /// day and the requests charged to it (section 4.3).
    #[serde(rename = "store.carried_budget")]
    CarriedBudget {
        /// The cap, if the owner set one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap: Option<u64>,
        /// The accounting day, `YYYY-MM-DD`, if one was recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        day: Option<String>,
        /// The requests charged to that day.
        day_count: u64,
        /// Their unit.
        unit: Unit,
    },
    /// Row B4: a new accounting day, with the day before's last count.
    #[serde(rename = "budget.day")]
    BudgetDay {
        /// The new day, `YYYY-MM-DD`.
        day: String,
        /// The day before's last count.
        previous_count: u64,
        /// Its unit.
        unit: Unit,
    },
    /// Row B2: a relay request refused, once for each reason in a turn, and
    /// outside a turn once for each reason in a launch.
    #[serde(rename = "budget.refused")]
    BudgetRefused {
        /// The session.
        session: SessionId,
        /// The launch whose relay asked.
        instance: InstanceNo,
        /// The turn running when it asked, if one was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<TurnId>,
        /// Why.
        reason: mitzo_relay_control::NoReason,
        /// Its unit.
        unit: Unit,
    },
    /// Row B3: the upstream refused the model credential, the account's
    /// limit was reached, or the relay found the credential expired. Once
    /// for each reason in a turn, and outside a turn once for each reason
    /// in a launch; `credential_expired` once in a launch.
    #[serde(rename = "relay.upstream_refused")]
    UpstreamRefused {
        /// The session.
        session: SessionId,
        /// The launch whose relay reported it.
        instance: InstanceNo,
        /// The turn running when it was reported, if one was and the reason
        /// is counted by turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<TurnId>,
        /// Why.
        reason: UpstreamReason,
        /// Section 3.12: when the limit resets, only with `limit_reached`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets_at: Option<u64>,
    },

    /// Row 1: a proposal was recorded.
    #[serde(rename = "op.proposed")]
    OpProposed {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// The harness instance that proposed it.
        instance: InstanceNo,
        /// The turn it belongs to. R (row W1): the turn that was running, if
        /// any, as information only; the operation belongs to its session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<TurnId>,
        /// K, N or R.
        op_kind: OpKind,
        /// The tool's exact name. R: its class, which is no tool of any
        /// manifest's table and is never looked up in one.
        tool: ToolName,
        /// The harness's tool-call ID (for K, the in-band request's ID).
        /// Empty for R, whose key is the relay's request ID.
        tool_call: String,
        /// The canonical arguments. R: the text the owner is shown.
        args: serde_json::Value,
        /// The canonical operation's digest (section 2), over its tool and
        /// its arguments. R: over what section 4.7.3 says it binds.
        digest: Digest,
        /// Section 3.12: the digest of its canonical arguments alone, which
        /// a client is shown in place of the arguments.
        args_digest: Digest,
        /// Section 3.12: its tool's effect class, by the manifest in force
        /// when it was proposed.
        class: EffectClass,
        /// The policy revision it is decided under.
        policy: PolicyRevision,
        /// Section 5: whether its tool is effectful for the recovery hold,
        /// by the manifest in force when it was proposed, so a later
        /// manifest cannot change whether it can be at risk.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        held: Option<bool>,
        /// Row W1, for R and only for R.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        write: Option<Box<WriteProposal>>,
    },
    /// Rows 3 and 3a.
    #[serde(rename = "op.awaiting_approval")]
    OpAwaitingApproval {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// The approval's ID.
        approval: ApprovalId,
        /// When it expires (row 9).
        expiry: u64,
        /// The at-risk operations shown with it (row 3a; section 5): the
        /// newest that fit the record bound.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shown: Vec<OpId>,
        /// Row 3a: how many more at-risk operations are not yet covered than
        /// are shown. An approval releases them all (section 5).
        #[serde(default, skip_serializing_if = "is_zero")]
        more: u64,
    },
    /// Rows 4 and 6: the durable dispatch record.
    #[serde(rename = "op.dispatching")]
    OpDispatching {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// The epoch that dispatched it.
        epoch: Epoch,
        /// The policy revision it was decided under.
        policy: PolicyRevision,
        /// K: the provider identity it is sent to.
        provider: Option<ProviderName>,
        /// The harness instance it answers (N) or serves (K).
        instance: InstanceNo,
        /// K: the provider deadline.
        deadline: Option<u64>,
        /// The approval it was dispatched on (row 6).
        approval: Option<ApprovalId>,
    },
    /// Rows 2, 5, 7, 8, 9 and step R2.
    #[serde(rename = "op.denied")]
    OpDenied {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// Why.
        reason: DenyReason,
        /// The policy rule, for row 2.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<String>,
    },
    /// Rows 10 and 29.
    #[serde(rename = "op.cancelled")]
    OpCancelled {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// Why.
        reason: CancelCause,
        /// Row 29: its dispatch was recorded and its action never left.
        not_sent: bool,
    },
    /// Rows 12 and 15.
    #[serde(rename = "op.completed")]
    OpCompleted {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// The result, bounded.
        result: BoundedResult,
        /// Row 12: the result was returned on the calling instance's open
        /// in-band call. Without it the result was recorded only, and was
        /// never delivered to the harness (section 5, case (d)).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        returned: bool,
    },
    /// Rows 12 and 15.
    #[serde(rename = "op.failed")]
    OpFailed {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// The result, bounded.
        result: BoundedResult,
        /// Row 12: as for `op.completed`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        returned: bool,
        /// Row 12 (revision 20): the provider said it never applied the
        /// operation, on the strength of a durable no-apply record.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        not_applied: bool,
    },
    /// Row 16.
    #[serde(rename = "op.interrupted")]
    OpInterrupted {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// The error result, bounded.
        result: BoundedResult,
    },
    /// Rows 13, 16a, 17, 22, 24, 26, 30 and steps R3 and R4.
    #[serde(rename = "op.outcome_unknown")]
    OpOutcomeUnknown {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// Why.
        reason: UnknownReason,
        /// `local` (a native tool, inside the session) or `external` (at a
        /// provider).
        local: bool,
    },
    /// Row 18.
    #[serde(rename = "op.reconciled")]
    OpReconciled {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// Whether the provider reported success.
        ok: bool,
        /// The result, bounded.
        result: BoundedResult,
        /// Row 18 (revision 20): a failure the provider never applied.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        not_applied: bool,
    },
    /// Row 19.
    #[serde(rename = "op.unknown_acknowledged")]
    OpAcknowledged {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
    },
    /// Row 28.
    #[serde(rename = "op.query_answer")]
    OpQueryAnswer {
        /// The operation.
        op: OpId,
        /// Its session.
        session: SessionId,
        /// The provider's answer.
        answer: QueryAnswer,
    },
    /// Section 5 and row 6: a release of the recovery hold, written in the
    /// same durable step as the dispatch of the approved operation. It covers
    /// every at-risk operation whose at-risk position is at or before
    /// `up_to`, the position the approval was raised at (section 3.12,
    /// `session.recovery_released {op, up_to}`).
    #[serde(rename = "session.recovery_released")]
    RecoveryReleased {
        /// The session.
        session: SessionId,
        /// The operation whose approval released it.
        op: OpId,
        /// The position the approval was raised at.
        up_to: Position,
    },
    /// Section 3.7: a harness instance broke the protocol. Once per
    /// instance; later ones are counted in memory.
    #[serde(rename = "adapter.protocol_violation")]
    AdapterViolation {
        /// The session.
        session: SessionId,
        /// The instance.
        instance: InstanceNo,
        /// What it did, bounded.
        detail: String,
    },
    /// Section 3.7 and row 20: a provider broke the protocol. Once per
    /// provider in an epoch.
    #[serde(rename = "provider.protocol_violation")]
    ProviderViolation {
        /// The provider.
        provider: ProviderName,
        /// What it did, bounded.
        detail: String,
    },
    /// Rows T1, S2 and T10.
    #[serde(rename = "turn.started")]
    TurnStarted {
        /// The session.
        session: SessionId,
        /// The turn: the identifier of its input (section 2, "Turn ID").
        turn: TurnId,
        /// Where its input came from.
        origin: Origin,
        /// Section 3.12: its input's digest (for a steer that became this
        /// turn, the steer's).
        digest: Digest,
        /// Row T10: its input is the steer of the same ID.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        from_steer: bool,
    },
    /// Rows T1 and S8: a turn submitted to a quiesced session waits for the
    /// launch's handshake.
    #[serde(rename = "turn.waiting")]
    TurnWaiting {
        /// The session.
        session: SessionId,
        /// The turn: the identifier of its input.
        turn: TurnId,
        /// Where its prompt came from.
        origin: Origin,
        /// Section 3.12: its prompt's digest.
        digest: Digest,
    },
    /// Row T9: a steer is accepted.
    #[serde(rename = "turn.steer")]
    TurnSteer {
        /// The session.
        session: SessionId,
        /// The turn it was written for.
        turn: TurnId,
        /// The steer: the identifier of its input.
        steer: TurnId,
        /// Where it came from.
        origin: Origin,
        /// Its content's digest.
        digest: Digest,
    },
    /// Row T9: a steer's text, as content of its admission's step.
    #[serde(rename = "content.steer")]
    ContentSteer {
        /// The session.
        session: SessionId,
        /// The steer.
        steer: TurnId,
        /// Its text.
        text: String,
    },
    /// Row T9: the steer left the send gate.
    #[serde(rename = "steer.written")]
    SteerWritten {
        /// The session.
        session: SessionId,
        /// The steer.
        steer: TurnId,
    },
    /// Row T9a.
    #[serde(rename = "steer.taken")]
    SteerTaken {
        /// The session.
        session: SessionId,
        /// The steer.
        steer: TurnId,
    },
    /// Row T10.
    #[serde(rename = "steer.became_turn")]
    SteerBecameTurn {
        /// The session.
        session: SessionId,
        /// The steer.
        steer: TurnId,
    },
    /// Rows S4, T9b and step R5.
    #[serde(rename = "steer.discarded")]
    SteerDiscarded {
        /// The session.
        session: SessionId,
        /// The steer.
        steer: TurnId,
        /// Why.
        cause: DiscardCause,
    },
    /// Row T9: taken back before it was written.
    #[serde(rename = "steer.not_delivered")]
    SteerNotDelivered {
        /// The session.
        session: SessionId,
        /// The steer.
        steer: TurnId,
    },
    /// Step R5.
    #[serde(rename = "steer.delivery_unknown")]
    SteerDeliveryUnknown {
        /// The session.
        session: SessionId,
        /// The steer.
        steer: TurnId,
    },
    /// Section 3.12: content of its turn reported by the harness that is
    /// not an operation (the model's output, usage, compaction), counted
    /// against the turn's content limit (section 3.10).
    #[serde(rename = "content.output")]
    ContentOutput {
        /// The session.
        session: SessionId,
        /// The turn.
        turn: TurnId,
        /// Which kind of content (`kind` is the record's own tag, so it is
        /// written as `content`).
        #[serde(
            rename = "content",
            default,
            skip_serializing_if = "ContentKind::is_output"
        )]
        kind: ContentKind,
        /// The text.
        text: String,
    },
    /// Row T4.
    #[serde(rename = "turn.cancelling")]
    TurnCancelling {
        /// The session.
        session: SessionId,
        /// The turn.
        turn: TurnId,
        /// Why.
        cause: TurnCancelCause,
        /// The cancel deadline.
        deadline: u64,
    },
    /// Rows T2, T3, T5, T6, T7 and step R5.
    #[serde(rename = "turn.ended")]
    TurnEnded {
        /// The session.
        session: SessionId,
        /// The turn.
        turn: TurnId,
        /// Why.
        reason: TurnEndReason,
    },
    /// A turn's input, as content (section 3.12): counted against the
    /// turn's content limit.
    #[serde(rename = "content.input")]
    ContentInput {
        /// The session.
        session: SessionId,
        /// The turn.
        turn: TurnId,
        /// The prompt.
        text: String,
    },
}

/// Why an all-sessions grant ended (section 3.5). A closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantAllEndCause {
    /// Its expiry passed, by the rule that the clock goes first, including
    /// while the kernel was down.
    Expired,
    /// The owner's `service.revoke_all`.
    Revoked,
    /// A new `service.grant_all` for the same name, in the same step.
    Replaced,
}

/// A session's configuration: exactly the payload of `session.open`
/// (section 3.5, rule 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionConfig {
    /// The harness kind (revision 20, "What an open names"). It selects the
    /// admitted launch manifest.
    pub harness: String,
    /// The account, by its label.
    pub account: String,
    /// The model, on the manifest's list for the account's kind.
    pub model: String,
    /// The session instructions' digest.
    pub instructions: Digest,
    /// The initial mode.
    pub mode: Mode,
    /// Named Mitzo tools allowed in every mode (section 3.11).
    #[serde(default)]
    pub overrides: BTreeSet<ToolName>,
    /// The session's request budget (section 4.3). Revision 20: every
    /// session has one, always a number.
    pub budget: u64,
    /// The grant's own expiry, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub grant_expiry: Option<u64>,
    /// The grant's write roots, resolved (section 4.6, "Roots"): a file edit
    /// inside them is `POL-N-edit-inside`, outside them `POL-N-edit-outside`
    /// (section 3.11). None means every edit is outside.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub write_roots: BTreeSet<String>,
}

impl SessionConfig {
    /// Section 3.5, rule 3: the digest of a configuration, from its
    /// canonical encoding, so that an open and the arguments of the
    /// operation it was opened for compare equal exactly when they name the
    /// same configuration.
    pub fn digest(&self) -> Digest {
        let value =
            serde_json::to_value(self).unwrap_or_else(|e| unreachable!("a config encodes: {e}"));
        Digest::of(value.to_string().as_bytes())
    }

    /// Rule 1: an operation's arguments, read as the configuration they
    /// are. Arguments that are not a configuration have no digest, and match
    /// no open.
    pub fn digest_of_args(args: &serde_json::Value) -> Option<Digest> {
        serde_json::from_value::<Self>(args.clone())
            .ok()
            .map(|c| c.digest())
    }
}

/// Rule `START-kind`: how the next instance starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartKind {
    /// Resume the harness's saved state of the newest instance.
    Resume,
    /// Start with no saved state, and the seed, if any, before the first
    /// input.
    Fresh,
}

/// Who set part of a pending launch configuration: the owner, or the one
/// restart a service may send (decision D2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "by")]
pub enum Setter {
    /// The owner.
    Owner,
    /// A named service.
    Service {
        /// Its name.
        name: ProviderName,
    },
}

/// Row S8: what a launch was given (rule `START-kind`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchStart {
    /// Resume or fresh.
    pub start: StartKind,
    /// A fresh start's seed, if any, with its supplier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<PendingSeed>,
    /// The account the instance runs under.
    pub account: String,
}

/// A pending seed: its digest and its supplier as authenticated. Its text is
/// in the `content.seed` record of the command that supplied it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSeed {
    /// The text's digest.
    pub digest: Digest,
    /// Who supplied it.
    pub supplier: Setter,
}

/// Rule `START-kind`: a session's pending launch configuration. Durable,
/// patched by commands, and emptied by every `session.opening`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingLaunch {
    /// The start kind, and who set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<(StartKind, Setter)>,
    /// The seed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<PendingSeed>,
    /// The account, by its label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

impl PendingLaunch {
    /// Whether nothing is pending.
    pub fn is_empty(&self) -> bool {
        self.start.is_none() && self.seed.is_none() && self.account.is_none()
    }
}

/// A command method. The reserve's accounting and the role check key on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// `session.open`.
    SessionOpen,
    /// Revision 21: `session.serve`.
    Serve,
    /// Revision 21: `service.grant_all`.
    GrantAll,
    /// Revision 21: `service.revoke_all`.
    RevokeAll,
    /// A mode change.
    SetMode,
    /// A change to the named-tool overrides.
    SetOverrides,
    /// A close.
    Close,
    /// A revocation of the session's grant.
    Revoke,
    /// A restart of the instance.
    Restart,
    /// A retry of containment.
    RetryContainment,
    /// Abandon an unavailable session.
    Abandon,
    /// Set, change or remove the daily cap.
    SetDailyCap,
    /// Rotate the log to a new generation (section 3.10).
    Rotate,
    /// Change a session's budget.
    SetSessionBudget,
    /// Submit a turn (row T1).
    SubmitTurn,
    /// Cancel a turn (rows T4 and T8).
    CancelTurn,
    /// Approve an operation (rows 6, 7 and 11).
    Approve,
    /// Reject an operation (rows 8 and 11).
    Reject,
    /// Acknowledge an unknown outcome (row 19).
    Acknowledge,
    /// Steer a running turn (row T9).
    Steer,
}

/// The operation or turn a command acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    /// An operation.
    Op(OpId),
    /// A turn.
    Turn(TurnId),
}

impl Record {
    /// The session a record is about, if any.
    pub fn session(&self) -> Option<SessionId> {
        use Record::*;
        match self {
            KernelStarted { .. }
            | SelfTest { .. }
            | BudgetCap { .. }
            | BudgetDay { .. }
            | BudgetDayCount { .. }
            | ServeListConverted {}
            | StoreRotated { .. }
            | GrantAllStarted { .. }
            | GrantAllEnded { .. }
            | CarriedEpoch { .. }
            | CarriedBudget { .. }
            | ProviderViolation { .. } => None,
            CarriedAbandoned { session, .. } => Some(*session),
            BudgetCount { session, .. } => Some(*session),
            CommandAdmitted { scope, .. } => match scope {
                Scope::Installation => None,
                Scope::Session(s) => Some(*s),
            },
            SessionOpening { session, .. }
            | SessionOpen { session, .. }
            | SessionStopping { session, .. }
            | SessionQuiesced { session, .. }
            | SessionUnavailable { session, .. }
            | SessionCleanup { session, .. }
            | SessionClosed { session }
            | SessionAbandoned { session, .. }
            | CloseRequested { session }
            | RestartRequested { session, .. }
            | ContentSeed { session, .. }
            | ModeChanged { session, .. }
            | SessionServed { session, .. }
            | OverridesChanged { session, .. }
            | GrantRevoked { session, .. }
            | BudgetSession { session, .. }
            | CredentialIssued { session, .. }
            | BudgetRefused { session, .. }
            | UpstreamRefused { session, .. }
            | OpProposed { session, .. }
            | OpAwaitingApproval { session, .. }
            | OpDispatching { session, .. }
            | OpDenied { session, .. }
            | OpCancelled { session, .. }
            | OpCompleted { session, .. }
            | OpFailed { session, .. }
            | OpInterrupted { session, .. }
            | OpOutcomeUnknown { session, .. }
            | OpReconciled { session, .. }
            | OpAcknowledged { session, .. }
            | OpQueryAnswer { session, .. }
            | RecoveryReleased { session, .. }
            | AdapterViolation { session, .. }
            | TurnStarted { session, .. }
            | TurnCancelling { session, .. }
            | TurnEnded { session, .. }
            | ContentInput { session, .. }
            | TurnWaiting { session, .. }
            | TurnSteer { session, .. }
            | ContentSteer { session, .. }
            | SteerWritten { session, .. }
            | SteerTaken { session, .. }
            | SteerBecameTurn { session, .. }
            | SteerDiscarded { session, .. }
            | SteerNotDelivered { session, .. }
            | SteerDeliveryUnknown { session, .. }
            | ContentOutput { session, .. } => Some(*session),
        }
    }

    /// The operation a record is about, if any.
    pub fn op(&self) -> Option<OpId> {
        use Record::*;
        match self {
            OpProposed { op, .. }
            | OpAwaitingApproval { op, .. }
            | OpDispatching { op, .. }
            | OpDenied { op, .. }
            | OpCancelled { op, .. }
            | OpCompleted { op, .. }
            | OpFailed { op, .. }
            | OpInterrupted { op, .. }
            | OpOutcomeUnknown { op, .. }
            | OpReconciled { op, .. }
            | OpAcknowledged { op, .. }
            | OpQueryAnswer { op, .. } => Some(*op),
            _ => None,
        }
    }

    /// Sections 3.10 and 3.12: whether this record carries content of a
    /// turn: its input, a seed, a steer, the harness's display-only content,
    /// a tool call (its canonical operation) or a tool result. Each is
    /// counted against the turn's content limit at its charged size.
    pub fn carries_content(&self) -> bool {
        use Record::*;
        matches!(
            self,
            ContentInput { .. }
                | ContentSeed { .. }
                | ContentSteer { .. }
                | ContentOutput { .. }
                | OpProposed { .. }
                | OpCompleted { .. }
                | OpFailed { .. }
                | OpInterrupted { .. }
                | OpReconciled { .. }
        )
    }

    /// The largest encoded size this record may have (section 3.10,
    /// "Bounded records"): a result-bearing record may hold a result at the
    /// result bound, a turn's input up to the content limit, a tool call up
    /// to the call limit (revision 24), and every other record the record
    /// bound. A bound on what is written, never applied at replay.
    pub fn bound(&self, cfg: &ReserveConfig) -> u64 {
        use Record::*;
        match self {
            OpCompleted { .. } | OpFailed { .. } | OpInterrupted { .. } | OpReconciled { .. } => {
                cfg.result_bound + cfg.record_bound
            }
            ContentInput { .. }
            | ContentSeed { .. }
            | ContentSteer { .. }
            | ContentOutput { .. } => cfg.content_limit + cfg.record_bound,
            OpProposed { .. } => cfg.call_limit.saturating_add(cfg.record_bound),
            _ => cfg.record_bound,
        }
    }

    /// The encoded length of this record alone. The reserve charges each
    /// record as if it were its own journal record, which is never less than
    /// its share of the step that holds it.
    pub fn encoded_len(&self) -> u64 {
        serde_json::to_vec(self)
            .map(|v| v.len() as u64)
            .unwrap_or_else(|e| unreachable!("record encodes: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::CredentialRef;
    use crate::ports::CredentialProfile;

    #[test]
    fn a_step_round_trips_through_its_encoding() {
        let step = Step {
            owner: OwnerId::new("owner"),
            epoch: Epoch(3),
            at: 1_000,
            command: None,
            records: vec![
                Record::KernelStarted { epoch: Epoch(3) },
                Record::ModeChanged {
                    session: SessionId(1),
                    mode: Mode::Auto,
                    policy: PolicyRevision(2),
                },
            ],
        };
        let back = Step::decode(&step.encode()).expect("decodes");
        assert_eq!(back, step);
    }

    /// Revision 26: the record names the credential, whichever it is. One
    /// from before it has no such field, and is read as `none`.
    #[test]
    fn a_credential_record_names_the_credential_and_an_older_one_reads_as_none() {
        let issued = |credential| Record::CredentialIssued {
            session: SessionId(u64::MAX),
            instance: InstanceNo(u64::MAX),
            label: "l".repeat(64),
            credential_kind: "anthropic-api-key".into(),
            profile: CredentialProfile::Model,
            expiry: Some(u64::MAX),
            reenrolment: false,
            credential,
        };
        for (credential, written) in [
            (CredentialRef::None, "none".to_owned()),
            (CredentialRef::Id(10), format!("{:032x}", 10)),
        ] {
            let record = issued(credential);
            let mut v = serde_json::to_value(&record).expect("encodes");
            assert_eq!(v["credential"], written);
            assert_eq!(serde_json::from_value::<Record>(v.clone()).unwrap(), record);

            v.as_object_mut().unwrap().remove("credential");
            assert_eq!(
                serde_json::from_value::<Record>(v).unwrap(),
                issued(CredentialRef::None)
            );
        }
        // Within the bound the launch's allowance pays for (section 3.10).
        let longest = issued(CredentialRef::Id(u128::MAX)).encoded_len();
        assert!(longest <= crate::reserve::ReserveConfig::default().record_bound);
    }

    #[test]
    fn digests_are_stable_hex() {
        let d = Digest::of(b"abc");
        let json = serde_json::to_string(&d).expect("encodes");
        assert_eq!(
            json,
            "\"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\""
        );
        let back: Digest = serde_json::from_str(&json).expect("decodes");
        assert_eq!(back, d);
    }

    #[test]
    fn a_malformed_digest_is_refused_and_never_panics() {
        let mut multibyte = String::from("a\u{e9}");
        multibyte.push_str(&"a".repeat(61));
        assert_eq!(multibyte.len(), 64);
        let plus = format!("+{}", "a".repeat(63));
        let upper = "A".repeat(64);
        for bad in [multibyte, plus, upper, "a".repeat(63), "g".repeat(64)] {
            let json = serde_json::to_string(&bad).expect("encodes");
            assert!(serde_json::from_str::<Digest>(&json).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_steps_framing_covers_its_header_and_separators() {
        let owner = OwnerId::new("o".repeat(500));
        let records: Vec<Record> = (0..3)
            .map(|i| Record::KernelStarted { epoch: Epoch(i) })
            .collect();
        let step = Step {
            owner: owner.clone(),
            epoch: Epoch(u64::MAX),
            at: u64::MAX,
            command: Some(CommandId::new("x".repeat(COMMAND_ID_BOUND))),
            records: records.clone(),
        };
        let charged: u64 = records
            .iter()
            .map(|r| r.encoded_len() + Step::framing(&owner))
            .sum();
        assert!(charged >= step.encode().len() as u64);
    }

    #[test]
    fn record_kinds_use_the_tables_names() {
        let r = Record::SessionOpen {
            session: SessionId(1),
            instance: InstanceNo(1),
        };
        let v: serde_json::Value = serde_json::to_value(&r).expect("encodes");
        assert_eq!(v["kind"], "session.open");
    }
}
