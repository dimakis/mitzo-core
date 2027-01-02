//! The two kernels the gateway's suites run on (slice 12, docs/app.md
//! section 9), and what a test asks of either.
//!
//! - The fake: [`Rig`], a transport server over a fake command service and
//!   the client-events fake source. A test writes the log's events itself.
//! - The real kernel: [`RealRig`], `mitzo-kerneld`'s own daemon in this
//!   process ([`Kerneld`]) with a gateway over it ([`Gateway`]). Its log is on
//!   disk in a temporary data directory, with the kernel's fake backend in
//!   place of a launcher, as the daemon's own tests run it. No model is
//!   called and nothing is launched: a session's harness reports are driven
//!   into the kernel as a harness would send them.
//!
//! A test written against [`TestRig`] runs on both with [`both!`]. It asks
//! for what it needs (a session, a turn, an approval waiting, its answer or
//! expiry, a change of mode) and takes its fixtures (event counts,
//! revisions, session numbers) from [`TestRig::log`], so the same assertions
//! about behaviour hold on both. Sessions are numbered 1, 2, … and turns
//! `TurnId::from_bits(1)`, `(2)`, … on both. The real log also holds
//! `kernel.started`, `kernel.self_test` and each launch's
//! `relay.credential_issued`, which the fake's does not.
//!
//! # Fake-only tests
//!
//! Slices 5 to 11 run on both, but for these, which stay on the fake.
//!
//! They assert on what the fake service was handed
//! (`service.received()` or `state_reads()`): the real kernel offers no
//! record of the commands or reads it was handed, and none is added for
//! tests:
//!
//! - `tests.rs`: `no_login_is_refused_and_nothing_reaches_the_kernel`,
//!   `a_request_from_another_origin_is_refused`,
//!   `an_http2_request_is_judged_by_its_authority`,
//!   `the_wrong_kernel_credential_refuses_every_command`,
//!   `a_login_expiry_is_harmless`, `signing_out_ends_only_that_login`,
//!   `a_device_registers_for_push_and_signing_out_ends_it`,
//!   `devices_are_listed_and_removing_one_ends_only_its_login`,
//!   `a_live_login_is_renewed_with_the_passphrase_and_an_expired_one_is_not`.
//! - `feed.rs`: `the_feed_refuses_every_command_and_forwards_none`.
//! - `outbox.rs`: `bad_requests_are_refused_and_reach_nothing`, and the
//!   tests of who may stop a session with the database down, which the
//!   kernel has no part in, but for the one that stops a turn; and in
//!   `a_message_needs_a_login_and_goes_once_as_a_turn`, which runs on both,
//!   only the check of the command's ID under the gateway's reserved prefix
//!   (the real kernel's log shows the one turn and its text, not the
//!   command's ID).
//! - `state.rs`: `no_login_reads_no_state`.
//!
//! They need what only the fake can do:
//!
//! - A rotation of the log: `the_live_relay_resumes_after_a_rotation`
//!   (`tests.rs`), `a_name_outlives_a_rotation_but_not_another_log`
//!   (`state.rs`), `a_reaction_outlasts_a_rotation_of_the_log`
//!   (`reactions.rs`).
//! - A service that holds a command unanswered (`service.hold`):
//!   `a_kernel_that_does_not_answer_is_cut_off_at_the_deadline`.
//! - The fake's own credential key, revoked to close the gateway's
//!   connections: `the_status_is_connected_again_after_a_reconnect`.
//! - The fake's effects counter, and a close of session 7, which does not
//!   exist: `a_command_passes_through_unchanged_and_a_retry_gets_the_original_receipt`.
//! - Fixed state answers and refusals (sessions 1 to 6 and 10 of
//!   [`super::state::answer`]): `the_current_state_reads_pass_through_unchanged`,
//!   `a_refused_read_is_the_kernels_refusal`,
//!   `an_answer_of_the_wrong_shape_is_not_passed_on`,
//!   `sessions_carry_their_name_and_the_owners_last_input` (`state.rs`).
//! - One step of 20,000 events: `a_sign_out_ends_a_long_filtered_catch_up`.
//! - A source whose reads fail (`fail_reads`):
//!   `a_failed_read_is_tried_again_while_the_kernel_stays_connected`
//!   (`needs_you.rs`).
//!
//! `a_services_run_is_told_from_a_chat` (`state.rs`) runs on the real kernel
//! only: what it checks is how that kernel records who opened a session and
//! who wrote in it. So does `services_know_a_session_as_the_kernel_does`
//! (`services.rs`), which compares the two processes' views of a session, and
//! `a_reaction_is_kept_with_the_account_and_the_model` and
//! `a_reaction_waits_for_the_index_to_know_the_account` (`reactions.rs`),
//! which need its record of a launch's account.
//!
//! Outside slices 5 to 11, these stay on the fake as well: the device tests
//! of slice 2 (`tests.rs`, listed above), slice 3's `work.rs`, slice 13's
//! `working_copies.rs`, `services.rs` but for the tests that need a real log,
//! and `deliver.rs`, which tests the deliverer's rules over its own fake
//! kernel. Slice 14's notification tests in
//! `needs_you.rs` run on both. Its push-device registration test is listed
//! above.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_client_events::event::{
    ArgumentsContent, ContentKind as EvContentKind, DenyReason, DispatchTarget, DisplayContent,
    EffectClass, InputContent, OpAwaitingApproval, OpDenied, OpDispatching, OpFailed, OpKind,
    OpProposed, ResultMeta, SessionModeChanged, TurnContent, TurnEndReason, TurnEnded, TurnStarted,
};
use mitzo_client_events::{
    After, ApprovalId as EvApprovalId, Cursor, LoggedEvent, Name, OperationId, Origin, Position,
    TurnId,
};
use mitzo_client_transport::Client;
use mitzo_client_transport::ids::{ApprovalId, Digest as WireDigest, OpId};
use mitzo_client_transport::state::{SessionStateParams, SessionStateResult, method};
use mitzo_client_transport::wire::{
    Admitted, CommandResult, Mode as WireMode, ReadParams, ServeEntry, SessionConfig,
};
use mitzo_journal::FailStop;
use mitzo_kernel::Config;
use mitzo_kernel::fake::{FakeBackend, FakeHandle, FakeRandom, FakeTransport};
use mitzo_kernel::ids::{InstanceNo, OwnerId, ProviderName, SessionId as KSession, ToolName};
use mitzo_kernel::op::ConnectionId;
use mitzo_kernel::policy::{Mark, ToolSpec};
use mitzo_kernel::ports::{Account, Capabilities, Custodian, HarnessEvent, Manifest, ProviderMsg};
use mitzo_kernel::record::{ContentKind, Digest as KDigest};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kerneld::credentials::Store;
use mitzo_kerneld::custodian::FileCustodian;
use mitzo_kerneld::daemon::{Clock, Daemon, Effects, Options, system_clock};

use super::*;
use crate::kernel::Connector;
use crate::outbox::memory::MemoryOutbox;

/// The test approval's prompt and arguments: content, which no notice and
/// no Needs-you item may carry.
pub(super) const SECRET_PROMPT: &str = "list the files in the private folder";
pub(super) const SECRET_ARGS: &str = "ls private-folder";

/// Runs the generic test body `name::<R>()` on both kernels, as the tests
/// `name::fake` and `name::real_kernel`. The runtime has several threads:
/// the real kernel's helpers block in place, which a current-thread runtime
/// refuses.
macro_rules! both {
    ($name:ident) => {
        mod $name {
            #[tokio::test(flavor = "multi_thread")]
            async fn fake() {
                super::$name::<super::Rig>().await;
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn real_kernel() {
                super::$name::<super::RealRig>().await;
            }
        }
    };
}
pub(super) use both;

/// The gateway's routes, as a device calls them.
pub(super) trait Front {
    fn app(&self) -> &Arc<App>;

    /// Its logins, where they are in memory.
    fn memory(&self) -> &MemoryLogins {
        match &self.app().logins {
            Logins::Memory(m) => m,
            Logins::Postgres(_) => unreachable!("a memory store"),
        }
    }

    /// The live login a cookie carries.
    fn login_of(&self, cookie: &str) -> crate::logins::Login {
        match self.memory().check(cookie.split_once('=').unwrap().1) {
            crate::logins::Check::Live(l) => l,
            other => panic!("{other:?}"),
        }
    }

    async fn call(&self, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Value) {
        let r = router(self.app().clone()).oneshot(req).await.unwrap();
        let status = r.status();
        let headers = r.headers().clone();
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, headers, body)
    }

    async fn sign_in(&self) -> String {
        let (status, headers, _) = self
            .call(post(
                "/api/sign-in",
                None,
                json!({"passphrase": PASSPHRASE, "device": "phone"}),
            ))
            .await;
        assert_eq!(status, StatusCode::OK);
        let cookie = headers
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(cookie.contains("HttpOnly") && cookie.contains("Secure"));
        assert!(cookie.contains("SameSite=Strict"));
        cookie.split(';').next().unwrap().to_owned()
    }

    async fn command(&self, cookie: Option<&str>, cmd: &CommandParams) -> (StatusCode, Value) {
        let (s, _, b) = self
            .call(post(
                "/api/command",
                cookie,
                serde_json::to_value(cmd).unwrap(),
            ))
            .await;
        (s, b)
    }

    async fn events(&self, cookie: Option<&str>, after: &str, last: Option<&str>) -> Stream {
        self.stream(cookie, format!("/api/events?after={after}"), last)
            .await
    }

    /// One session's events.
    async fn events_for(
        &self,
        cookie: &str,
        after: &str,
        session: &str,
        last: Option<&str>,
    ) -> Stream {
        self.stream(
            Some(cookie),
            format!("/api/events?after={after}&session={session}"),
            last,
        )
        .await
    }

    async fn stream(&self, cookie: Option<&str>, path: String, last: Option<&str>) -> Stream {
        let mut req = Request::get(path);
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        if let Some(l) = last {
            req = req.header("last-event-id", l);
        }
        let r = router(self.app().clone())
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        Stream {
            status: r.status(),
            body: r.into_body(),
            buf: String::new(),
        }
    }
}

/// How a rig starts.
#[derive(Default)]
pub(super) struct Setup {
    /// The kernel's hub.
    pub(super) hub: HubConfig,
    /// With the deliverer of the owner's messages, over `outbox`.
    pub(super) deliverer: bool,
    /// Its store, in memory: a test that takes it down keeps a copy.
    pub(super) outbox: Arc<MemoryOutbox>,
    /// A sessions read gives up on the gateway's index after 500 ms on the
    /// real kernel too, as it always does on the fake: for a test that keeps
    /// no index, where the wait can only run out.
    pub(super) short_index_wait: bool,
}

impl Setup {
    fn store(&self) -> Option<Outbox> {
        self.deliverer.then(|| Outbox::Memory(self.outbox.clone()))
    }
}

/// An approval waiting on the owner: operation `op` of `session` (`g1.1` for
/// a rig's first, on both kernels), and the log's head once it waits.
#[derive(Debug, Clone)]
pub(super) struct Waiting {
    pub(super) session: String,
    pub(super) op: String,
    pub(super) at: Position,
}

impl Waiting {
    /// Its Needs-you item while it waits.
    pub(super) fn waiting_item(&self) -> String {
        format!("approval_waiting:{}:{}", self.session, self.op)
    }

    /// Its Needs-you item once it has expired.
    pub(super) fn expired_item(&self) -> String {
        format!("approval_expired:{}:{}", self.session, self.op)
    }
}

/// A kernel with a gateway over it, signed in to by the tests as devices.
pub(super) trait TestRig: Front + Sized {
    fn start(setup: Setup) -> Self;

    /// Every diagnostic the gateway reported.
    fn diags(&self) -> &Arc<Mutex<Vec<Diagnostic>>>;

    /// The owner's whole log.
    fn log(&self) -> Vec<LoggedEvent>;

    /// A new session, open and idle in Agent mode: its ID.
    async fn open_session(&self) -> String;

    /// The owner's input to `session`, as a turn that starts at once and
    /// keeps running: its `turn.started`. On the real kernel a turn still
    /// running in `session` ends first.
    async fn turn(&self, session: &str, prompt: &str) -> LoggedEvent;

    /// The agent's message `text` in `turn`, running in `session`.
    async fn says(&self, session: &str, turn: &TurnId, text: &str) -> LoggedEvent;

    /// A new session whose turn's shell call ([`SECRET_ARGS`]) waits for the
    /// owner's approval.
    async fn approval_waiting(&self) -> Waiting {
        self.call_waiting(
            Mode::Agent,
            OpKind::Native,
            "Bash",
            json!({ "command": SECRET_ARGS }),
        )
        .await
    }

    /// A new session in `mode` whose turn's call of `tool` waits for the
    /// owner's approval. The tools are [`kernel_config`]'s; on the real
    /// kernel the provider of the Mitzo tools is connected.
    async fn call_waiting(&self, mode: Mode, kind: OpKind, tool: &str, args: Value) -> Waiting;

    /// A new session in Auto mode with a recovery hold: its first turn failed
    /// after its shell call `first` did, and its second turn's shell call
    /// `second` waits for the owner's approval, which releases both.
    async fn held_waiting(&self, first: &str, second: &str) -> Waiting;

    /// The owner approves it: the log's head after.
    async fn answer(&self, w: &Waiting) -> Position;

    /// It expires: the log's head after.
    async fn expire(&self, w: &Waiting) -> Position;

    /// `session`'s mode changes to `mode`: the log's head after.
    async fn set_mode(&self, session: &str, mode: Mode) -> Position;

    /// The gateway's live subscription stops.
    fn stop_pump(&mut self);

    /// The kernel's transport server shuts down.
    fn stop_kernel(&self);

    /// Whether the gateway's live subscription is at the kernel's hub.
    fn pump_subscribed(&self) -> bool;

    /// What the fake service was handed; `None` on the real kernel.
    fn received(&self) -> Option<Vec<CommandParams>>;

    /// The fake's current-state answers are as of `e`. The real kernel's
    /// are as of its head, which is `e` when a test asks this.
    fn answers_as_of(&self, e: &LoggedEvent);
}

/// The session's ID on the wire.
fn session_no(session: &str) -> u64 {
    session.parse().expect("a session number")
}

pub(super) fn turn_of(e: &LoggedEvent) -> TurnId {
    match &e.event {
        Event::TurnStarted(t) => t.turn.clone(),
        other => panic!("not a turn.started: {other:?}"),
    }
}

/// The next number of a rig's sessions, turns, commands or policies.
#[derive(Default)]
pub(super) struct Counters {
    sessions: AtomicU64,
    turns: AtomicU64,
    commands: AtomicU64,
    policies: AtomicU64,
}

fn next(c: &AtomicU64) -> u64 {
    c.fetch_add(1, Ordering::SeqCst) + 1
}

impl Waiting {
    fn op(&self) -> OperationId {
        OperationId::new(self.op.clone()).unwrap()
    }
}

/// On the fake, the `n`-th proposal of a session, in `turn`.
pub(super) fn proposed(n: u32, turn: TurnId, kind: OpKind, tool: &str, args: Value) -> Event {
    Event::OpProposed(OpProposed {
        op: OperationId::new(format!("g1.{n}")).unwrap(),
        turn,
        instance: 1,
        tool_call_id: format!("call-{n}"),
        tool: tool.into(),
        kind,
        class: EffectClass::Effectful,
        policy_revision: 1,
        arguments_digest: digest(4),
        content: Some(ArgumentsContent { arguments: args }),
    })
}

/// On the fake, approval 3 of operation `op` starts waiting.
pub(super) fn awaiting(op: &str, shown: &[&str]) -> Event {
    Event::OpAwaitingApproval(OpAwaitingApproval {
        op: OperationId::new(op).unwrap(),
        approval: EvApprovalId::new("3").unwrap(),
        expires_at: 9_999_999_999_999,
        shown: shown
            .iter()
            .map(|o| OperationId::new(*o).unwrap())
            .collect(),
    })
}

impl Rig {
    /// One step of `events` in `session`: its last event's cursor.
    pub(super) fn commit(&self, session: &str, events: Vec<Event>) -> Position {
        let sid = EvSessionId::new(session).unwrap();
        let out = self
            .source
            .commit(
                &self.hub,
                events.into_iter().map(|e| (Some(sid.clone()), e)).collect(),
            )
            .unwrap();
        out.last().unwrap().position
    }
}

impl Front for Rig {
    fn app(&self) -> &Arc<App> {
        &self.app
    }
}

impl TestRig for Rig {
    fn start(setup: Setup) -> Self {
        let outbox = setup.store();
        Rig::build(OWNER_SECRET, setup.hub, memory_logins(), outbox)
    }

    fn diags(&self) -> &Arc<Mutex<Vec<Diagnostic>>> {
        &self.diags
    }

    fn log(&self) -> Vec<LoggedEvent> {
        self.source.all()
    }

    async fn open_session(&self) -> String {
        let s = next(&self.counters.sessions).to_string();
        Rig::open_session(self, &s);
        s
    }

    async fn turn(&self, session: &str, prompt: &str) -> LoggedEvent {
        let turn = TurnId::from_bits(next(&self.counters.turns).into());
        self.commit(
            session,
            vec![Event::TurnStarted(TurnStarted {
                turn,
                origin: Origin::Owner,
                from_steer: None,
                input_digest: digest(3),
                content: Some(InputContent {
                    prompt: prompt.into(),
                    seed: None,
                }),
            })],
        );
        self.source.all().last().unwrap().clone()
    }

    async fn says(&self, session: &str, turn: &TurnId, text: &str) -> LoggedEvent {
        self.commit(
            session,
            vec![Event::TurnContent(TurnContent {
                turn: turn.clone(),
                kind: EvContentKind::Assistant,
                op: None,
                content: Some(DisplayContent { body: json!(text) }),
            })],
        );
        self.source.all().last().unwrap().clone()
    }

    async fn call_waiting(&self, mode: Mode, kind: OpKind, tool: &str, args: Value) -> Waiting {
        let session = TestRig::open_session(self).await;
        if mode != Mode::Agent {
            self.set_mode(&session, mode).await;
        }
        let turn = turn_of(&self.turn(&session, SECRET_PROMPT).await);
        self.commit(&session, vec![proposed(1, turn, kind, tool, args)]);
        let at = self.commit(&session, vec![awaiting("g1.1", &[])]);
        Waiting {
            session,
            op: "g1.1".into(),
            at,
        }
    }

    async fn held_waiting(&self, first: &str, second: &str) -> Waiting {
        let session = TestRig::open_session(self).await;
        self.set_mode(&session, Mode::Auto).await;
        let bash = |n, turn, command: &str| {
            proposed(
                n,
                turn,
                OpKind::Native,
                "Bash",
                json!({ "command": command }),
            )
        };
        let turn = turn_of(&self.turn(&session, SECRET_PROMPT).await);
        self.commit(
            &session,
            vec![
                bash(1, turn.clone(), first),
                Event::OpDispatching(OpDispatching {
                    op: OperationId::new("g1.1").unwrap(),
                    policy_revision: 1,
                    target: DispatchTarget::Instance(1),
                    approval: None,
                    deadline: None,
                }),
            ],
        );
        self.commit(
            &session,
            vec![Event::OpFailed(OpFailed {
                op: OperationId::new("g1.1").unwrap(),
                not_applied: false,
                result: ResultMeta {
                    digest: digest(5),
                    length: 1,
                    truncated: false,
                },
                content: None,
            })],
        );
        self.commit(
            &session,
            vec![Event::TurnEnded(TurnEnded {
                turn,
                reason: TurnEndReason::Failed,
            })],
        );
        let turn = turn_of(&self.turn(&session, SECRET_PROMPT).await);
        let at = self.commit(
            &session,
            vec![bash(2, turn, second), awaiting("g1.2", &["g1.1"])],
        );
        Waiting {
            session,
            op: "g1.2".into(),
            at,
        }
    }

    async fn answer(&self, w: &Waiting) -> Position {
        self.commit(
            &w.session,
            vec![Event::OpDispatching(OpDispatching {
                op: w.op(),
                policy_revision: 1,
                target: DispatchTarget::Instance(1),
                approval: Some(EvApprovalId::new("3").unwrap()),
                deadline: None,
            })],
        )
    }

    async fn expire(&self, w: &Waiting) -> Position {
        self.commit(
            &w.session,
            vec![Event::OpDenied(OpDenied {
                op: w.op(),
                reason: DenyReason::Expired,
                rule: None,
            })],
        )
    }

    async fn set_mode(&self, session: &str, mode: Mode) -> Position {
        let policy_revision = next(&self.counters.policies) + 1;
        self.commit(
            session,
            vec![Event::SessionModeChanged(SessionModeChanged {
                mode,
                policy_revision,
            })],
        )
    }

    fn stop_pump(&mut self) {
        self.pump.take().unwrap().stop();
    }

    fn stop_kernel(&self) {
        self.server.shutdown(Duration::from_millis(100));
    }

    fn pump_subscribed(&self) -> bool {
        self.hub.subscriber_count() > 0
    }

    fn received(&self) -> Option<Vec<CommandParams>> {
        Some(self.service.received())
    }

    fn answers_as_of(&self, e: &LoggedEvent) {
        *self.service.state_cursor.lock().unwrap() = Some(Cursor::At(e.position));
    }
}

// ----- The real kernel -----

pub(super) const OWNER: &str = "owner";
pub(super) const HARNESS: &str = "claude-code";
pub(super) const ACCOUNT: &str = "acct-a";
/// A second enrolled account of the same kind, which no rig opens with.
pub(super) const OTHER_ACCOUNT: &str = "acct-b";
const ACCOUNT_KIND: &str = "anthropic-api";
/// The one configured name: a provider's and a service's.
pub(super) const SERVICE: &str = "mitzo";
pub(super) const MODEL: &str = "model-a";

/// How long an approval waits: long enough for the longest test's steps
/// while it waits (Centaur CEN-00F947262D44), and shorter than every other
/// deadline (600 s), so a clock moved on to an approval's expiry ends
/// nothing else.
const APPROVAL_EXPIRY_MS: u64 = 300_000;

/// [`SERVICE`]'s tools, one of each mark the kernel's policy has: one that
/// asks in Ask and Agent mode, and two that ask in every mode.
pub(super) const MITZO_TOOL: &str = "work_update";
pub(super) const ALWAYS_ASKS: &str = "always_asks";
pub(super) const OPENS_SESSION: &str = "opens_session";

fn mitzo_tool(mark: Mark) -> ToolSpec {
    ToolSpec::MitzoEffectful {
        provider: ProviderName::new(SERVICE),
        mark,
    }
}

/// The daemon tests' kernel configuration, with a tool of every kind that
/// can ask the owner: in Agent mode a shell call waits for his approval.
pub(super) fn kernel_config() -> Config {
    let tools = BTreeMap::from([
        (ToolName::new("Read"), ToolSpec::NativeRead),
        (ToolName::new("Bash"), ToolSpec::NativeShell),
        (
            ToolName::new("Write"),
            ToolSpec::NativeEdit {
                path: "file_path".into(),
            },
        ),
        (ToolName::new(MITZO_TOOL), mitzo_tool(Mark::None)),
        (ToolName::new(ALWAYS_ASKS), mitzo_tool(Mark::AlwaysAsks)),
        (ToolName::new(OPENS_SESSION), mitzo_tool(Mark::OpensSession)),
    ]);
    Config {
        owner: OwnerId::new(OWNER),
        capacity: 4 << 20,
        reserve: ReserveConfig::default(),
        network: None,
        manifests: BTreeMap::from([(
            HARNESS.to_owned(),
            Manifest::new(
                KDigest::of(b"manifest"),
                BTreeMap::from([(ACCOUNT_KIND.to_owned(), BTreeSet::from([MODEL.to_owned()]))]),
                Capabilities {
                    interrupt_stops_tools: true,
                    steering: false,
                    resume_across_accounts: false,
                },
                tools,
                600_000,
            ),
        )]),
        accounts: BTreeSet::from([ACCOUNT.to_owned(), OTHER_ACCOUNT.to_owned()]),
        services: BTreeMap::new(),
        max_id_draws: 4,
        max_served_names: 4,
        max_grant_all_ms: 3_600_000,
        launch_deadline_ms: 600_000,
        providers: BTreeSet::from([ProviderName::new(SERVICE)]),
        provider_deadline_ms: 600_000,
        native_deadline_ms: 600_000,
        cancel_deadline_ms: 600_000,
        approval_expiry_ms: APPROVAL_EXPIRY_MS,
        approval_expiry_by_tool: Default::default(),
        max_in_flight: 8,
        max_pending_approvals: 4,
        max_steers_per_turn: 3,
        steer_deadline_ms: 600_000,
        budget_interval: 4,
        utc_offset_minutes: 0,
        writes: Default::default(),
    }
}

/// The system clock, which a test can move on: it never reads earlier than
/// the last time pinned.
#[derive(Clone, Default)]
pub(super) struct TestClock(Arc<AtomicU64>);

impl TestClock {
    pub(super) fn clock(&self) -> Clock {
        let pinned = self.0.clone();
        let system = system_clock();
        Arc::new(move || system().max(pinned.load(Ordering::SeqCst)))
    }

    /// From now on the clock reads at least `ms`.
    pub(super) fn pin(&self, ms: u64) {
        self.0.fetch_max(ms, Ordering::SeqCst);
    }
}

/// The real kernel: `mitzo-kerneld`'s daemon on a temporary data directory,
/// with the owner's credential in its store and the fake backend.
pub(super) struct Kerneld {
    pub(super) secret: String,
    /// The credential of `service:mitzo`.
    service_secret: String,
    pub(super) key: CredentialKey,
    pub(super) daemon: Daemon,
    /// The kernel's random source: each turn's ID is queued on it.
    random: FakeRandom,
    pub(super) backend: FakeHandle,
    // Last, so the daemon stops before its directory is removed.
    pub(super) dir: tempfile::TempDir,
}

impl Kerneld {
    pub(super) fn start(hub: HubConfig, clock: Clock) -> Self {
        Self::start_with(hub, clock, kernel_config(), None, Arc::new(|_| {}))
    }

    /// With `kernel` as its configuration, and its accounts in files, as the
    /// daemon keeps them, if `files` makes that custodian of the data
    /// directory; the fake's otherwise.
    pub(super) fn start_with(
        hub: HubConfig,
        clock: Clock,
        kernel: Config,
        files: Option<fn(&std::path::Path) -> FileCustodian>,
        diagnostics: Arc<dyn Fn(mitzo_kerneld::daemon::Diagnostic) + Send + Sync>,
    ) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let (id, secret) = Store::new(dir.path()).add(OWNER).unwrap();
        let (_, service_secret) = Store::new(dir.path())
            .add(&format!("service:{SERVICE}"))
            .unwrap();
        let (backend, handle) = FakeBackend::new();
        handle.script(|sc| {
            sc.accounts = [ACCOUNT, OTHER_ACCOUNT]
                .map(|a| (a.to_owned(), Account::usable(ACCOUNT_KIND)))
                .into();
        });
        let custodian: Box<dyn Custodian + Send> = match files {
            Some(f) => Box::new(f(dir.path())),
            None => Box::new(handle.custodian()),
        };
        let random = FakeRandom::default();
        let kernel_random = random.clone();
        let opts = Options {
            data_dir: dir.path().to_owned(),
            kernel,
            hub,
            server: ServerConfig {
                poll: Duration::from_millis(20),
                ..ServerConfig::default()
            },
            tick: Duration::from_millis(20),
            credential_poll: Duration::from_millis(40),
            latch: FailStop::isolated(),
            clock,
            diagnostics,
        };
        let daemon = Daemon::start_unattached(
            opts,
            Box::new(move |_kernel| {
                let (transport, _) = FakeTransport::new();
                Effects {
                    backend: Box::new(backend),
                    transport: Box::new(transport),
                    random: Box::new(kernel_random),
                    custodian,
                }
            }),
        )
        .expect("the daemon starts");
        Self {
            secret,
            service_secret,
            key: CredentialKey(id),
            daemon,
            random,
            backend: handle,
            dir,
        }
    }

    /// A connection of the test's own, as the owner, and its generation.
    pub(super) fn client(&self) -> (Client, u64) {
        self.connect(CallerName::Owner)
    }

    /// The same, as the owner or [`SERVICE`].
    fn connect(&self, caller: CallerName) -> (Client, u64) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.daemon.server().attach(theirs).unwrap();
        let c = Client::from_stream(ours).unwrap();
        let secret = match caller {
            CallerName::Owner => &self.secret,
            _ => &self.service_secret,
        };
        let ok = c.authenticate(caller, secret.clone()).unwrap();
        (c, ok.generation)
    }

    pub(super) fn generation(&self) -> u64 {
        tokio::task::block_in_place(|| self.client().1)
    }

    /// The owner's whole log, read from the kernel directly.
    pub(super) fn log(&self) -> Vec<LoggedEvent> {
        tokio::task::block_in_place(|| {
            let (c, _) = self.client();
            let mut out = Vec::new();
            let mut after = After::Start;
            loop {
                let page = c
                    .read(&ReadParams {
                        after,
                        filter: None,
                        limit: None,
                    })
                    .unwrap();
                out.extend(page.events);
                if page.next == page.head {
                    return out;
                }
                after = page.next.into();
            }
        })
    }

    /// Runs `f` on the kernel's thread, as the backend and a session's
    /// relay reach it: what it returned.
    pub(super) fn drive<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut mitzo_kernel::Kernel<mitzo_journal::FileStorage>, u64) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        tokio::task::block_in_place(|| {
            self.daemon
                .kernel()
                .drive(Box::new(move |k, now| {
                    let _received = tx.send(f(k, now));
                }))
                .expect("the kernel is running");
            rx.recv().expect("it ran")
        })
    }

    /// A report from the session's harness (its first instance).
    pub(super) fn harness(&self, session: u64, event: HarnessEvent) {
        self.drive(move |k, now| {
            k.harness(KSession(session), InstanceNo(1), event, now)
                .expect("the harness event is taken");
        });
    }

    /// Holds the kernel's thread for `time`, and returns at once. That thread
    /// writes the log, so what comes next waits as it would for a slow disk.
    pub(super) fn stall(&self, time: Duration) {
        self.daemon
            .kernel()
            .post(Box::new(move |_, _| std::thread::sleep(time)))
            .expect("the kernel is running");
    }

    /// Closes every client connection: they all hold the owner's one
    /// credential, which stays valid for new connections.
    pub(super) async fn close_every_connection(&self) {
        let server = self.daemon.server();
        server.revoke_credential(self.key);
        let deadline = tokio::time::Instant::now() + WAIT;
        while server.connection_count() > 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{} kernel connections still open",
                server.connection_count()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// How a gateway paces the real kernel: the product's own deadline. This
/// kernel answers only once its log is on disk, and on a busy machine that
/// can outlast [`TIMING`]'s short deadline, which then loses the answer to a
/// command that was admitted. The deadline itself is tested on the fake
/// (`a_kernel_that_does_not_answer_is_cut_off_at_the_deadline`).
const REAL_TIMING: Timing = Timing {
    retry: TIMING.retry,
    deadline: Duration::from_secs(30),
};

/// A gateway over the real kernel, with its logins in memory.
pub(super) struct Gateway {
    pub(super) app: Arc<App>,
    pump: Option<Pump>,
}

impl Gateway {
    /// Prints each diagnostic before handing it to `diag`: a device is told
    /// only `outcome_unknown`, and a failed test's output then says why (the
    /// deadline, or a lost connection).
    pub(super) fn start(kerneld: &Kerneld, outbox: Option<Outbox>, diag: DiagnosticSink) -> Self {
        let diag: DiagnosticSink = Arc::new(move |d: Diagnostic| {
            eprintln!("gateway: {}: {}: {}", d.stage, d.code, d.detail);
            diag(d);
        });
        let server = kerneld.daemon.server().clone();
        let connector: Connector = Arc::new(move || {
            let (ours, theirs) = UnixStream::pair()?;
            server.attach(theirs)?;
            Ok(ours)
        });
        Self::over(kerneld, connector, REAL_TIMING, outbox, diag)
    }

    /// The same, reaching the kernel through `connector`.
    pub(super) fn over(
        kerneld: &Kerneld,
        connector: Connector,
        timing: Timing,
        outbox: Option<Outbox>,
        diag: DiagnosticSink,
    ) -> Self {
        let kernel = Kernel::with_timing(connector, kerneld.secret.clone(), diag.clone(), timing);
        let deliverer = outbox.map(|outbox| {
            crate::deliver::spawn(
                outbox,
                kernel.clone(),
                crate::outbox::HoldFile::new(None),
                None,
                diag.clone(),
                Duration::from_millis(50),
            )
            .expect("no hold file")
        });
        let pump = kernel.start_subscription().unwrap();
        let mut app = App::new(
            kernel,
            memory_logins(),
            PassphraseHash::hash_with(PASSPHRASE, 1_000).unwrap(),
            24,
            diag,
        );
        app.recheck = Duration::from_millis(50);
        app.deliverer = deliverer;
        // `index_wait` stays the product's: the index follows the same log,
        // so what delays one can delay the other.
        Self {
            app: Arc::new(app),
            pump: Some(pump),
        }
    }

    /// The gateway goes away: its subscription ends with its thread.
    pub(super) fn stop(mut self) {
        self.stop_pump();
    }

    fn stop_pump(&mut self) {
        if let Some(p) = self.pump.take() {
            tokio::task::block_in_place(|| p.stop());
        }
    }
}

impl Front for Gateway {
    fn app(&self) -> &Arc<App> {
        &self.app
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop_pump();
    }
}

/// What the rig opens a session with.
fn session_config() -> SessionConfig {
    SessionConfig {
        harness: HARNESS.into(),
        account: ACCOUNT.into(),
        model: MODEL.into(),
        instructions: WireDigest([7; 32]),
        mode: WireMode::Agent,
        overrides: None,
        budget: 100,
        grant_expiry: None,
        write_roots: Some(vec!["/workspace".into()]),
    }
}

/// The real kernel with a gateway over it.
pub(super) struct RealRig {
    // First, so the gateway stops before the kernel.
    gateway: Gateway,
    kerneld: Kerneld,
    clock: TestClock,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
    counters: Counters,
    /// The turn still running in each session, as the rig started it.
    running: Mutex<HashMap<u64, u128>>,
}

impl RealRig {
    /// A command of the rig's own, as the owner, which the kernel admits.
    pub(super) fn admit(&self, command: Command) {
        tokio::task::block_in_place(|| {
            let (c, generation) = self.kerneld.client();
            let params = CommandParams {
                id: format!("rig-{}", next(&self.counters.commands))
                    .parse()
                    .unwrap(),
                owner: OWNER.parse().unwrap(),
                generation,
                command,
            };
            match c.command(&params) {
                Ok(CommandResult::Admitted { .. }) => {}
                other => panic!("{params:?}: {other:?}"),
            }
        });
    }

    /// A session the owner opens with the command ID `id`, where [`SERVICE`]
    /// may deliver: open and idle in Agent mode.
    pub(super) fn open_for_service(&self, id: &str) -> String {
        let session = tokio::task::block_in_place(|| {
            let (c, generation) = self.kerneld.client();
            let params = CommandParams {
                id: id.parse().unwrap(),
                owner: OWNER.parse().unwrap(),
                generation,
                command: Command::SessionOpen {
                    config: session_config(),
                    opened_for: None,
                    serves: vec![ServeEntry {
                        name: Name::new(SERVICE).unwrap(),
                        deliver: true,
                        restart: false,
                    }],
                },
            };
            match c.command(&params) {
                Ok(CommandResult::Admitted { receipt }) => match receipt.admitted {
                    Admitted::Opened { session } => session.0,
                    other => panic!("{other:?}"),
                },
                other => panic!("{params:?}: {other:?}"),
            }
        });
        self.kerneld.harness(session, HarnessEvent::Ready);
        session.to_string()
    }

    /// A session a device opens through the gateway, which it asks twice, as
    /// after a lost answer: open and idle in Agent mode.
    pub(super) async fn open_from_device(&self, cookie: &str) -> String {
        let open = CommandParams {
            id: "a-device-opens".parse().unwrap(),
            owner: OWNER.parse().unwrap(),
            generation: self.kerneld.generation(),
            command: Command::SessionOpen {
                config: session_config(),
                opened_for: None,
                serves: Vec::new(),
            },
        };
        let mut session = Value::Null;
        for answer in ["admitted", "duplicate"] {
            let (s, b) = self.command(Some(cookie), &open).await;
            assert_eq!(s, StatusCode::OK, "{b}");
            assert_eq!(b["result"]["answer"], answer);
            session = b["result"]["receipt"]["admitted"]["session"].clone();
        }
        let session = session.as_str().expect("a session was opened").to_owned();
        self.harness(&session, HarnessEvent::Ready);
        session
    }

    /// [`SERVICE`]'s input to `session`, as a turn that starts at once.
    pub(super) fn service_turn(&self, session: &str, prompt: &str) -> LoggedEvent {
        let s = session_no(session);
        let expect = self.revision(s);
        let turn = u128::from(next(&self.counters.turns));
        self.kerneld.random.queue(&[turn]);
        tokio::task::block_in_place(|| {
            let (c, _) = self
                .kerneld
                .connect(CallerName::Service(Name::new(SERVICE).unwrap()));
            let params = CommandParams {
                id: format!("service-{}", next(&self.counters.commands))
                    .parse()
                    .unwrap(),
                owner: OWNER.parse().unwrap(),
                generation: self.kerneld.client().1,
                command: Command::SubmitTurn {
                    session: SessionId(s),
                    expect,
                    prompt: prompt.into(),
                    start: None,
                    seed: None,
                    operation: None,
                    expect_policy: None,
                },
            };
            match c.command(&params) {
                Ok(CommandResult::Admitted { .. }) => {}
                other => panic!("{params:?}: {other:?}"),
            }
        });
        self.running.lock().unwrap().insert(s, turn);
        self.last_in(session, |e| matches!(e, Event::TurnStarted(_)))
    }

    /// The session's current revision, from the kernel's current state.
    fn revision(&self, session: u64) -> u64 {
        self.state(session).session.session_revision
    }

    /// Its current policy revision, which a change of mode names.
    fn policy_revision(&self, session: u64) -> u64 {
        self.state(session).session.policy_revision
    }

    /// The approval that waits now in `session`.
    fn now_waiting(&self, session: String) -> Waiting {
        let waiting = self.last_in(&session, |e| matches!(e, Event::OpAwaitingApproval(_)));
        let Event::OpAwaitingApproval(a) = &waiting.event else {
            unreachable!()
        };
        Waiting {
            session,
            op: a.op.as_str().to_owned(),
            at: self.head(),
        }
    }

    /// The owner cancels the turn running in `session`.
    pub(super) fn cancel_turn(&self, session: &str) {
        let s = session_no(session);
        let turn = self.running.lock().unwrap().remove(&s).expect("a turn");
        self.admit(Command::CancelTurn {
            session: SessionId(s),
            turn: mitzo_client_transport::ids::TurnId(turn),
        });
    }

    /// A message from [`SERVICE`], as the provider of its tools.
    pub(super) fn provider(&self, msg: ProviderMsg) {
        self.kerneld.drive(move |k, now| {
            k.provider(&ProviderName::new(SERVICE), ConnectionId(1), msg, now)
                .expect("the provider's message is taken");
        });
    }

    /// A report from the harness of `session`.
    pub(super) fn harness(&self, session: &str, event: HarnessEvent) {
        self.kerneld.harness(session_no(session), event);
    }

    /// What the kernel says of the session now.
    pub(super) fn state(&self, session: u64) -> SessionStateResult {
        tokio::task::block_in_place(|| {
            let (c, _) = self.kerneld.client();
            c.state(
                method::SESSION_STATE,
                &SessionStateParams {
                    session: SessionId(session),
                },
            )
            .unwrap()
        })
    }

    /// The log's head, from one read at the head rather than the whole log:
    /// a long loop of steps stays linear.
    fn head(&self) -> Position {
        tokio::task::block_in_place(|| {
            let (c, _) = self.kerneld.client();
            let page = c
                .read(&ReadParams {
                    after: After::Head,
                    filter: None,
                    limit: Some(1),
                })
                .unwrap();
            match page.head {
                Cursor::At(p) => p,
                Cursor::Start => panic!("the log is empty"),
            }
        })
    }

    /// Waits until the log holds an event that `found` accepts.
    async fn written(&self, what: &str, found: impl Fn(&LoggedEvent) -> bool) {
        let deadline = tokio::time::Instant::now() + WAIT;
        while !self.log().iter().any(&found) {
            assert!(tokio::time::Instant::now() < deadline, "no {what} written");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The last event of `session` that `found` accepts.
    fn last_in(&self, session: &str, found: impl Fn(&Event) -> bool) -> LoggedEvent {
        self.log()
            .into_iter()
            .rev()
            .find(|e| {
                e.session.as_ref().map(EvSessionId::as_str) == Some(session) && found(&e.event)
            })
            .unwrap_or_else(|| panic!("not found in session {session}"))
    }
}

impl Front for RealRig {
    fn app(&self) -> &Arc<App> {
        &self.gateway.app
    }
}

impl TestRig for RealRig {
    fn start(setup: Setup) -> Self {
        let clock = TestClock::default();
        let outbox = setup.store();
        let kerneld = Kerneld::start(setup.hub, clock.clock());
        let diags = Arc::new(Mutex::new(Vec::new()));
        let d = diags.clone();
        let diag: DiagnosticSink = Arc::new(move |x| d.lock().unwrap().push(x));
        let mut gateway = Gateway::start(&kerneld, outbox, diag);
        if setup.short_index_wait {
            Arc::get_mut(&mut gateway.app)
                .expect("nothing else holds the app yet")
                .index_wait = Duration::from_millis(500);
        }
        Self {
            gateway,
            kerneld,
            clock,
            diags,
            counters: Counters::default(),
            running: Mutex::new(HashMap::new()),
        }
    }

    fn diags(&self) -> &Arc<Mutex<Vec<Diagnostic>>> {
        &self.diags
    }

    fn log(&self) -> Vec<LoggedEvent> {
        self.kerneld.log()
    }

    async fn open_session(&self) -> String {
        let before = self.log().len();
        self.admit(Command::SessionOpen {
            config: session_config(),
            opened_for: None,
            serves: Vec::new(),
        });
        let opening = self.log()[before..]
            .iter()
            .find(|e| matches!(e.event, Event::SessionOpening(_)))
            .and_then(|e| e.session.clone())
            .expect("the session is opening");
        let session = opening.as_str().to_owned();
        self.kerneld
            .harness(session_no(&session), HarnessEvent::Ready);
        next(&self.counters.sessions);
        session
    }

    async fn turn(&self, session: &str, prompt: &str) -> LoggedEvent {
        let s = session_no(session);
        let running = self.running.lock().unwrap().remove(&s);
        if let Some(turn) = running {
            self.kerneld.harness(
                s,
                HarnessEvent::TurnResult {
                    input: mitzo_kernel::ids::TurnId(turn),
                    is_error: false,
                },
            );
        }
        let turn = u128::from(next(&self.counters.turns));
        self.kerneld.random.queue(&[turn]);
        self.admit(Command::SubmitTurn {
            session: SessionId(s),
            expect: self.revision(s),
            prompt: prompt.into(),
            start: None,
            seed: None,
            operation: None,
            expect_policy: None,
        });
        let started = self.last_in(session, |e| matches!(e, Event::TurnStarted(_)));
        assert_eq!(turn_of(&started), TurnId::from_bits(turn), "the queued ID");
        self.running.lock().unwrap().insert(s, turn);
        started
    }

    async fn says(&self, session: &str, turn: &TurnId, text: &str) -> LoggedEvent {
        self.harness(session, output(text));
        let said = self.last_in(session, |e| matches!(e, Event::TurnContent(_)));
        let Event::TurnContent(c) = &said.event else {
            unreachable!()
        };
        assert_eq!((&c.turn, &c.kind), (turn, &EvContentKind::Assistant));
        said
    }

    async fn call_waiting(&self, mode: Mode, kind: OpKind, tool: &str, args: Value) -> Waiting {
        let session = self.open_session().await;
        if mode != Mode::Agent {
            self.set_mode(&session, mode).await;
        }
        self.turn(&session, SECRET_PROMPT).await;
        let (call, tool) = ("call-1".to_owned(), ToolName::new(tool));
        self.harness(
            &session,
            match kind {
                OpKind::Native => HarnessEvent::Hook {
                    tool_call: call,
                    tool,
                    args,
                },
                OpKind::Kernel => {
                    self.provider(ProviderMsg::Connected);
                    HarnessEvent::InBand { call, tool, args }
                }
            },
        );
        self.now_waiting(session)
    }

    async fn held_waiting(&self, first: &str, second: &str) -> Waiting {
        let session = self.open_session().await;
        self.set_mode(&session, Mode::Auto).await;
        let bash = |call: &str, command: &str| HarnessEvent::Hook {
            tool_call: call.into(),
            tool: ToolName::new("Bash"),
            args: json!({ "command": command }),
        };
        self.turn(&session, SECRET_PROMPT).await;
        self.harness(&session, bash("call-1", first));
        self.harness(
            &session,
            HarnessEvent::ToolResult {
                tool_call: "call-1".into(),
                is_error: true,
                content: "it failed".into(),
            },
        );
        let turn = self
            .running
            .lock()
            .unwrap()
            .remove(&session_no(&session))
            .expect("a turn");
        self.harness(
            &session,
            HarnessEvent::TurnResult {
                input: mitzo_kernel::ids::TurnId(turn),
                is_error: true,
            },
        );
        self.turn(&session, SECRET_PROMPT).await;
        self.harness(&session, bash("call-2", second));
        self.now_waiting(session)
    }

    async fn answer(&self, w: &Waiting) -> Position {
        let waiting = self.last_in(&w.session, |e| matches!(e, Event::OpAwaitingApproval(_)));
        let Event::OpAwaitingApproval(a) = &waiting.event else {
            unreachable!()
        };
        let approval: ApprovalId = a.approval.as_str().parse().unwrap();
        let op: OpId = a.op.as_str().parse().unwrap();
        self.admit(Command::Approve {
            session: SessionId(session_no(&w.session)),
            op,
            approval,
        });
        self.head()
    }

    async fn expire(&self, w: &Waiting) -> Position {
        let waiting = self.last_in(&w.session, |e| matches!(e, Event::OpAwaitingApproval(_)));
        let Event::OpAwaitingApproval(a) = &waiting.event else {
            unreachable!()
        };
        // The daemon's next tick finds it due.
        self.clock.pin(a.expires_at);
        let session = w.session.clone();
        self.written("op.denied", |e| {
            e.session.as_ref().map(EvSessionId::as_str) == Some(session.as_str())
                && matches!(&e.event, Event::OpDenied(d) if d.op == w.op())
        })
        .await;
        self.head()
    }

    async fn set_mode(&self, session: &str, mode: Mode) -> Position {
        let s = session_no(session);
        let mode = match mode {
            Mode::Ask => WireMode::Ask,
            Mode::Agent => WireMode::Agent,
            Mode::Auto => WireMode::Auto,
        };
        self.admit(Command::SetMode {
            session: SessionId(s),
            expect_policy: self.policy_revision(s),
            mode,
        });
        self.head()
    }

    fn stop_pump(&mut self) {
        self.gateway.stop_pump();
    }

    fn stop_kernel(&self) {
        self.kerneld
            .daemon
            .server()
            .shutdown(Duration::from_millis(100));
    }

    fn pump_subscribed(&self) -> bool {
        self.kerneld.daemon.hub().subscriber_count() > 0
    }

    fn received(&self) -> Option<Vec<CommandParams>> {
        None
    }

    fn answers_as_of(&self, e: &LoggedEvent) {
        assert_eq!(
            self.head(),
            e.position,
            "the real kernel answers as of its head"
        );
    }
}

// ----- Fixtures from the log -----

impl Stream {
    /// The next `n` kernel events.
    pub(super) async fn next_kernels(&mut self, n: usize) -> Vec<Sse> {
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.next_kernel().await);
        }
        out
    }
}

/// Each streamed event's ID.
pub(super) fn ids_of(events: &[Sse]) -> Vec<Option<String>> {
    events.iter().map(|e| e.id.clone()).collect()
}

/// Each logged event's cursor, as a streamed event's ID.
pub(super) fn cursors<'a>(
    events: impl IntoIterator<Item = &'a LoggedEvent>,
) -> Vec<Option<String>> {
    events
        .into_iter()
        .map(|e| Some(e.position.to_string()))
        .collect()
}

/// The logged events of `session`.
pub(super) fn in_session<'a>(log: &'a [LoggedEvent], session: &str) -> Vec<&'a LoggedEvent> {
    log.iter()
        .filter(|e| e.session.as_ref().map(EvSessionId::as_str) == Some(session))
        .collect()
}

/// A streamed event's session.
pub(super) fn session_of(e: &Sse) -> String {
    let v: Value = serde_json::from_str(&e.data).unwrap();
    v["session"].as_str().unwrap().to_owned()
}

/// The changes of state of `session` among streamed events: on both
/// kernels an opening is `session.opening` then `session.open`.
pub(super) fn states_of(events: &[Sse], session: &str) -> Vec<String> {
    events
        .iter()
        .filter(|e| serde_json::from_str::<Value>(&e.data).unwrap()["session"] == session)
        .map(event_type)
        .filter(|t| t == "session.opening" || t == "session.open")
        .collect()
}

/// A harness's output in a turn.
pub(super) fn output(text: &str) -> HarnessEvent {
    HarnessEvent::Content {
        kind: ContentKind::Output,
        text: text.into(),
    }
}
