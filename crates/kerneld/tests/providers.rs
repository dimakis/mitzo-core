//! Provider connections end to end: a stub provider and an owner over the
//! real transport, the real daemon with its log on disk, and the kernel's
//! fake backend and harness in place of a launcher (kernel note revision
//! 21, sections 3.2, 3.7 and 3.9).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mitzo_client_events::{After, HubConfig, Name};
use mitzo_client_transport::ids::{Digest, OpId};
use mitzo_client_transport::provider::{
    Invoke, ProviderQueryAnswer, ProviderRequest, ProviderResult, QueryAnswer,
};
use mitzo_client_transport::wire::{
    Admitted, CallerName, CallerRefusalCode, Command, CommandParams, CommandResult, Mode,
    ReadParams, SessionConfig,
};
use mitzo_client_transport::{
    Client, ClientError, ProviderInbound, ProviderRequests, ServerConfig,
};
use mitzo_journal::sim::{SimStorage, WriteFault};
use mitzo_journal::{FailStop, FileStorage, Store as JournalStore};
use mitzo_kernel::fake::{FakeBackend, FakeRandom, FakeTransport, TransportHandle};
use mitzo_kernel::ids::{InstanceNo, OwnerId, ProviderName, SessionId, ToolName};
use mitzo_kernel::op::TurnState;
use mitzo_kernel::policy::{Mark, ToolSpec};
use mitzo_kernel::ports::{
    Account, Capabilities, DenyCode, HarnessAction, HarnessEvent, Manifest, Outbound,
};
use mitzo_kernel::record::Digest as KDigest;
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::{Config, Kernel};
use mitzo_kerneld::credentials::Store;
use mitzo_kerneld::daemon::{Daemon, Diagnostic, Effects, Options, system_clock};
use serde_json::{Value, json};

const OWNER: &str = "owner";
const HARNESS: &str = "claude-code";
const ACCOUNT: &str = "acct-a";
const ACCOUNT_KIND: &str = "anthropic-api";
const MODEL: &str = "model-a";
const WAIT: Duration = Duration::from_secs(20);
/// Far longer than a whole test takes. The client's calls and the daemon's
/// stop have no limit of their own.
const STALLED: Duration = Duration::from_secs(120);
/// How often the kernel applies what is due, with nothing else to do.
const TICK: Duration = Duration::from_millis(20);
/// A provider's time to answer, from when its call is dispatched.
const PROVIDER_DEADLINE_MS: u64 = 600_000;
/// Long enough for something that should not happen to happen.
const QUIET: Duration = Duration::from_millis(150);

fn mitzo() -> ProviderName {
    ProviderName::new("mitzo")
}

/// `post` is run by the provider `mitzo`, the one that is configured.
fn config() -> Config {
    let tools = BTreeMap::from([
        (ToolName::new("Read"), ToolSpec::NativeRead),
        (
            ToolName::new("post"),
            ToolSpec::MitzoEffectful {
                provider: mitzo(),
                mark: Mark::None,
            },
        ),
    ]);
    Config {
        owner: OwnerId::new(OWNER),
        capacity: 32 << 20,
        // A small result bound, so that many operations fit the log.
        reserve: ReserveConfig {
            result_bound: 1024,
            ..ReserveConfig::default()
        },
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
        accounts: BTreeSet::from([ACCOUNT.to_owned()]),
        services: BTreeMap::new(),
        max_id_draws: 4,
        max_served_names: 4,
        max_grant_all_ms: 3_600_000,
        launch_deadline_ms: 600_000,
        providers: BTreeSet::from([mitzo()]),
        provider_deadline_ms: PROVIDER_DEADLINE_MS,
        native_deadline_ms: 600_000,
        cancel_deadline_ms: 600_000,
        approval_expiry_ms: 600_000,
        approval_expiry_by_tool: BTreeMap::new(),
        max_in_flight: 1_000,
        max_pending_approvals: 4,
        max_steers_per_turn: 3,
        steer_deadline_ms: 600_000,
        budget_interval: 4,
        utc_offset_minutes: 0,
    }
}

/// A data directory with an owner's and two providers' credentials, and the
/// daemon that runs on it. Only `mitzo` is a configured provider.
/// Fields are dropped in order: the daemon stops before its directory goes,
/// and the watchdog sees both.
struct Rig {
    owner: String,
    provider: String,
    unconfigured: String,
    time: Time,
    run: Option<Run>,
    dir: tempfile::TempDir,
    watchdog: Watchdog,
}

/// Ends the process, naming the step, when a test stalls. Without it a stall
/// says nothing about where until the whole run is killed.
struct Watchdog {
    step: Arc<Mutex<&'static str>>,
    /// Dropped with the rig, which ends the wait.
    _running: mpsc::Sender<()>,
}

impl Watchdog {
    fn new() -> Self {
        let test = std::thread::current().name().unwrap_or("?").to_owned();
        let step = Arc::new(Mutex::new("the first start"));
        let (running, ended) = mpsc::channel::<()>();
        let at = step.clone();
        std::thread::spawn(move || {
            if ended.recv_timeout(STALLED) == Err(mpsc::RecvTimeoutError::Timeout) {
                let at = *at.lock().unwrap();
                // Not `eprintln`, which the test runner captures and an abort
                // then loses.
                let _written = writeln!(std::io::stderr(), "{test} stalled after: {at}");
                std::process::abort();
            }
        });
        Self {
            step,
            _running: running,
        }
    }

    fn at(&self, step: &'static str) {
        *self.step.lock().unwrap() = step;
    }
}

/// The daemon's time: how often it ticks, and how many milliseconds its
/// clock is ahead of the system's.
#[derive(Clone)]
struct Time {
    tick: Duration,
    ahead: Arc<AtomicU64>,
}

impl Time {
    fn now(&self) -> u64 {
        system_clock()() + self.ahead.load(Ordering::SeqCst)
    }
}

struct Run {
    daemon: Daemon,
    harness: TransportHandle,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
    latch: FailStop,
}

fn start(dir: &Path, time: &Time) -> Run {
    let (backend, handle) = FakeBackend::new();
    handle.script(|sc| {
        sc.accounts = BTreeMap::from([(ACCOUNT.to_owned(), Account::usable(ACCOUNT_KIND))]);
    });
    let custodian = handle.custodian();
    let (transport, harness) = FakeTransport::new();
    let diags = Arc::new(Mutex::new(Vec::new()));
    let d = diags.clone();
    let clock = time.clone();
    let latch = FailStop::isolated();
    let opts = Options {
        data_dir: dir.to_owned(),
        kernel: config(),
        hub: HubConfig::default(),
        server: ServerConfig {
            poll: Duration::from_millis(20),
            ..ServerConfig::default()
        },
        tick: time.tick,
        credential_poll: Duration::from_millis(40),
        latch: latch.clone(),
        clock: Arc::new(move || clock.now()),
        diagnostics: Arc::new(move |x| d.lock().unwrap().push(x)),
    };
    let daemon = Daemon::start_unattached(
        opts,
        Box::new(move |_kernel| Effects {
            backend: Box::new(backend),
            transport: Box::new(transport),
            random: Box::new(FakeRandom::default()),
            custodian: Box::new(custodian),
        }),
    )
    .expect("starts");
    Run {
        daemon,
        harness,
        diags,
        latch,
    }
}

impl Rig {
    fn new() -> Self {
        Self::ticking(TICK)
    }

    fn ticking(tick: Duration) -> Self {
        let time = Time {
            tick,
            ahead: Arc::default(),
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = Store::new(dir.path());
        let secret = |caller| store.add(caller).unwrap().1;
        Self {
            watchdog: Watchdog::new(),
            owner: secret("owner"),
            provider: secret("provider:mitzo"),
            unconfigured: secret("provider:notes"),
            run: Some(start(dir.path(), &time)),
            time,
            dir,
        }
    }

    fn run(&self) -> &Run {
        self.run.as_ref().expect("running")
    }

    /// The kernel goes away and starts again. A stop writes nothing, so from
    /// the log's side it is a crash.
    fn restart(&mut self) {
        self.watchdog.at("the daemon was told to stop");
        drop(self.run.take());
        self.watchdog.at("the daemon was started again");
        self.run = Some(start(self.dir.path(), &self.time));
    }

    fn connect(&self) -> Client {
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.run().daemon.server().attach(theirs).unwrap();
        Client::from_stream(ours).unwrap()
    }

    /// The stub provider's connection.
    fn provider(&self) -> (Client, ProviderRequests) {
        self.watchdog.at("the provider began to connect");
        let c = self.connect();
        let (_, requests) = c
            .authenticate_provider(Name::new("mitzo").unwrap(), self.provider.as_str())
            .unwrap();
        (c, requests)
    }

    /// Runs `f` on the kernel's thread.
    fn drive<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Kernel<FileStorage>, u64) -> T + Send + 'static,
    ) -> T {
        self.watchdog.at("a drive of the kernel began");
        let (tx, rx) = mpsc::channel();
        self.run()
            .daemon
            .kernel()
            .drive(Box::new(move |k, now| tx.send(f(k, now)).expect("heard")))
            .unwrap();
        rx.recv().unwrap()
    }

    /// An open session with a running turn, in Auto mode, where `post` is
    /// allowed without asking.
    fn session(&self, id: &str) -> SessionId {
        self.session_until(id, None)
    }

    /// The same, under a grant that expires at `grant_expiry`.
    fn session_until(&self, id: &str, grant_expiry: Option<u64>) -> SessionId {
        let c = self.connect();
        let generation = c
            .authenticate(CallerName::Owner, self.owner.as_str())
            .unwrap()
            .generation;
        let send = |id: String, command| {
            let params = CommandParams {
                id: id.parse().unwrap(),
                owner: OWNER.parse().unwrap(),
                generation,
                command,
            };
            match c.command(&params).unwrap() {
                CommandResult::Admitted { receipt } => receipt.admitted,
                other => panic!("{other:?}"),
            }
        };
        let open = Command::SessionOpen {
            config: SessionConfig {
                harness: HARNESS.into(),
                account: ACCOUNT.into(),
                model: MODEL.into(),
                instructions: Digest([7; 32]),
                mode: Mode::Auto,
                overrides: None,
                budget: 100,
                grant_expiry,
                write_roots: Some(vec!["/workspace".into()]),
            },
            opened_for: None,
            serves: Vec::new(),
        };
        let Admitted::Opened { session } = send(format!("open-{id}"), open) else {
            panic!("not opened")
        };
        let sid = SessionId(session.0);
        self.harness(sid, vec![HarnessEvent::Ready]);
        let expect = self.drive(move |k, _| k.state().sessions[&sid].revision.0);
        send(
            format!("turn-{id}"),
            Command::SubmitTurn {
                session,
                expect,
                prompt: "go".into(),
                start: None,
                seed: None,
                operation: None,
                expect_policy: None,
            },
        );
        assert!(self.turn_runs(sid));
        sid
    }

    fn harness(&self, sid: SessionId, events: Vec<HarnessEvent>) {
        self.drive(move |k, now| {
            for e in events {
                k.harness(sid, InstanceNo(1), e, now).expect("taken");
            }
        });
    }

    /// The harness calls `tool` in band.
    fn call(&self, sid: SessionId, call: &str, tool: &str) {
        self.harness(sid, vec![in_band(call, tool, json!({"text": call}))]);
    }

    fn turn_runs(&self, sid: SessionId) -> bool {
        self.drive(move |k, _| {
            let s = &k.state().sessions[&sid];
            s.turn
                .is_some_and(|t| k.state().turns[&t].state == TurnState::Running)
        })
    }

    /// What the harness was told of its in-band calls.
    fn told(&self) -> Vec<HarnessAction> {
        let in_band = |a: &HarnessAction| {
            matches!(
                a,
                HarnessAction::InBandResult { .. }
                    | HarnessAction::InBandUnknown { .. }
                    | HarnessAction::InBandNotRun { .. }
            )
        };
        self.run()
            .harness
            .sent()
            .into_iter()
            .filter_map(|s| match s.action {
                Outbound::Harness(a) if in_band(&a) => Some(a),
                _ => None,
            })
            .collect()
    }

    /// Every operation event in the log, as `(type, data)`.
    fn op_events(&self) -> Vec<(String, Value)> {
        self.watchdog.at("a read of the events began");
        let c = self.connect();
        c.authenticate(CallerName::Owner, self.owner.as_str())
            .unwrap();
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
            for e in &page.events {
                let v = serde_json::to_value(e).unwrap();
                let kind = v["type"].as_str().unwrap().to_owned();
                if kind.starts_with("op.") {
                    out.push((kind, v["data"].clone()));
                }
            }
            if page.next == page.head {
                return out;
            }
            after = page.next.into();
        }
    }

    fn events_of(&self, op: OpId) -> Vec<String> {
        self.op_events()
            .into_iter()
            .filter(|(_, d)| d["op"] == json!(op))
            .map(|(k, _)| k)
            .collect()
    }

    fn diagnosed(&self, code: &str) -> usize {
        let diags = self.run().diags.lock().unwrap();
        diags.iter().filter(|d| d.code == code).count()
    }

    /// Every connection has ended. The kernel has then heard that the
    /// provider's is gone: the server tells it first.
    fn all_gone(&self) {
        let deadline = Instant::now() + WAIT;
        while self.run().daemon.server().connection_count() > 0 {
            assert!(Instant::now() < deadline, "a connection is still open");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn in_band(call: &str, tool: &str, args: Value) -> HarnessEvent {
    HarnessEvent::InBand {
        call: call.into(),
        tool: ToolName::new(tool),
        args,
    }
}

fn next(requests: &ProviderRequests) -> ProviderRequest {
    match requests.recv_timeout(WAIT) {
        Some(ProviderInbound::Request(r)) => r,
        other => panic!("{other:?}"),
    }
}

fn next_invoke(requests: &ProviderRequests) -> Invoke {
    match next(requests) {
        ProviderRequest::Invoke(i) => i,
        other => panic!("{other:?}"),
    }
}

fn done(op: OpId) -> ProviderResult {
    ProviderResult {
        op,
        ok: true,
        content: "posted".into(),
        not_applied: false,
    }
}

/// Rows 4 and 12: one invoke, named by its operation. The provider's answer
/// comes once the result is in the log, and an identical repeat gets the
/// same answer and changes nothing.
#[test]
fn a_call_is_dispatched_once_and_its_result_is_answered_once_it_is_recorded() {
    let rig = Rig::new();
    let (c, requests) = rig.provider();
    let sid = rig.session("a");
    rig.call(sid, "k1", "post");

    let i = next_invoke(&requests);
    assert_eq!(i.session.0, sid.0);
    assert_eq!(i.tool, "post");
    assert_eq!(i.args, json!({"text": "k1"}));
    assert_eq!(rig.events_of(i.op), ["op.proposed", "op.dispatching"]);
    let events = rig.op_events();
    assert_eq!(events[1].1["deadline"], json!(i.deadline));
    assert_eq!(rig.told(), []);

    c.provider_result(&done(i.op)).unwrap();
    let recorded = ["op.proposed", "op.dispatching", "op.completed"];
    assert_eq!(rig.events_of(i.op), recorded);
    let result = HarnessAction::InBandResult {
        call: "k1".into(),
        ok: true,
        content: "posted".into(),
        truncated: false,
    };
    assert_eq!(rig.told(), std::slice::from_ref(&result));

    c.provider_result(&done(i.op)).unwrap();
    assert_eq!(rig.events_of(i.op), recorded);
    assert_eq!(rig.told(), [result]);
    assert_eq!(requests.recv_timeout(QUIET), None, "sent once");
    assert!(rig.turn_runs(sid));
}

/// A result whose record cannot be written gets no answer: the provider
/// keeps it, and the kernel, started again, takes it.
#[test]
fn a_result_that_cannot_be_recorded_is_not_answered() {
    let mut rig = Rig::new();
    let (c, requests) = rig.provider();
    let sid = rig.session("a");
    rig.call(sid, "k1", "post");
    let op = next_invoke(&requests).op;

    // Another journal's disk fails, which stops every journal that shares
    // its latch, the kernel's here.
    let failing = SimStorage::new();
    failing.arm_next_disk(Some(WriteFault::BeforeWrite), None);
    let latch = rig.run().latch.clone();
    assert!(JournalStore::create(failing, latch.clone(), 1 << 16).is_err());
    assert!(latch.is_tripped());

    rig.watchdog.at("the result was sent, with the log failing");
    let r = c.provider_result(&done(op));
    assert!(matches!(r, Err(ClientError::Disconnected)), "{r:?}");
    rig.watchdog.at("the refused provider began to close");
    drop((c, requests));

    rig.restart();
    assert!(!rig.events_of(op).contains(&"op.completed".to_owned()));
    let (c, requests) = rig.provider();
    assert_eq!(next(&requests), ProviderRequest::Query(op));
    rig.watchdog.at("the result was sent again");
    c.provider_result(&done(op)).unwrap();
    assert_eq!(rig.events_of(op).last().unwrap(), "op.reconciled");
    rig.watchdog.at("the test's end");
}

/// Row 5: with the provider down the call is denied, the turn goes on, and a
/// call after the provider is back is run.
#[test]
fn with_the_provider_down_a_call_is_denied_and_the_turn_goes_on() {
    let rig = Rig::new();
    let sid = rig.session("a");
    let denied = |call: &str| HarnessAction::InBandNotRun {
        call: call.into(),
        reason: DenyCode::ProviderUnavailable,
    };
    rig.call(sid, "k1", "post");
    assert_eq!(rig.told(), [denied("k1")]);
    let (kind, data) = rig.op_events().pop().unwrap();
    assert_eq!(kind, "op.denied");
    assert_eq!(data["reason"], json!("provider_unavailable"));
    assert!(rig.turn_runs(sid));

    let (c, requests) = rig.provider();
    rig.call(sid, "k2", "post");
    let i = next_invoke(&requests);
    assert_eq!(
        i.args,
        json!({"text": "k2"}),
        "the denied call stays denied"
    );
    c.provider_result(&done(i.op)).unwrap();

    // It goes away again.
    c.close();
    rig.all_gone();
    rig.call(sid, "k3", "post");
    assert_eq!(rig.told().last(), Some(&denied("k3")));
    assert!(rig.turn_runs(sid));
}

/// Step R4 and row 28: a restarted kernel sends no invoke again. It asks,
/// and the provider's answer is recorded.
#[test]
fn after_a_restart_no_call_is_dispatched_twice() {
    let mut rig = Rig::new();
    let (c, requests) = rig.provider();
    let sid = rig.session("a");
    rig.call(sid, "k1", "post");
    rig.call(sid, "k2", "post");
    let ran = next_invoke(&requests).op;
    let lost = next_invoke(&requests).op;
    drop((c, requests));

    rig.restart();
    let (c, requests) = rig.provider();
    let asked = [next(&requests), next(&requests)];
    assert_eq!(
        asked,
        [ProviderRequest::Query(ran), ProviderRequest::Query(lost)]
    );
    c.provider_result(&done(ran)).unwrap();
    c.provider_query_answer(&ProviderQueryAnswer {
        op: lost,
        answer: QueryAnswer::NotFound,
    })
    .unwrap();
    assert_eq!(
        rig.events_of(ran),
        [
            "op.proposed",
            "op.dispatching",
            "op.outcome_unknown",
            "op.reconciled"
        ]
    );
    // Finding nothing does not prove that nothing happened.
    assert_eq!(
        rig.events_of(lost),
        [
            "op.proposed",
            "op.dispatching",
            "op.outcome_unknown",
            "op.query_answer"
        ]
    );
    assert_eq!(requests.recv_timeout(QUIET), None, "nothing is sent again");
}

/// A provider that reconnects is asked about what it was sent, and not sent
/// it again.
#[test]
fn a_provider_that_reconnects_is_asked_and_not_sent_a_call_again() {
    let rig = Rig::new();
    let (c, requests) = rig.provider();
    let sid = rig.session("a");
    rig.call(sid, "k1", "post");
    let op = next_invoke(&requests).op;
    c.close();

    let (c, requests) = rig.provider();
    assert_eq!(next(&requests), ProviderRequest::Query(op));
    c.provider_result(&done(op)).unwrap();
    assert_eq!(rig.events_of(op).last().unwrap(), "op.completed");
    assert_eq!(requests.recv_timeout(QUIET), None);
}

/// The last connection to authenticate is the provider's. Losing an earlier
/// one takes nothing from it.
#[test]
fn a_newer_connection_takes_over_and_outlives_the_older() {
    let rig = Rig::new();
    let (older, before) = rig.provider();
    let (newer, requests) = rig.provider();
    let sid = rig.session("a");
    rig.call(sid, "k1", "post");
    let first = next_invoke(&requests).op;
    assert_eq!(before.recv_timeout(QUIET), None);
    older.close();
    rig.call(sid, "k2", "post");
    let second = next_invoke(&requests).op;
    for op in [first, second] {
        newer.provider_result(&done(op)).unwrap();
    }
}

#[test]
fn a_tool_that_is_not_in_the_table_is_not_called() {
    let rig = Rig::new();
    let (_c, requests) = rig.provider();
    let sid = rig.session("a");
    rig.call(sid, "k1", "publish");
    assert_eq!(
        rig.told(),
        [HarnessAction::InBandNotRun {
            call: "k1".into(),
            reason: DenyCode::UnknownTool,
        }]
    );
    assert_eq!(rig.op_events(), []);
    assert_eq!(requests.recv_timeout(QUIET), None);
    assert!(rig.turn_runs(sid));
}

/// A credential is not enough: `kerneld.json` must name the provider.
#[test]
fn a_provider_that_is_not_configured_does_not_authenticate() {
    let rig = Rig::new();
    let c = rig.connect();
    let r = c.authenticate_provider(Name::new("notes").unwrap(), rig.unconfigured.as_str());
    match r {
        Err(ClientError::Caller(r)) => assert_eq!(r.code, CallerRefusalCode::Unauthenticated),
        other => panic!("{other:?}"),
    }
    assert_eq!(rig.diagnosed("provider_not_configured"), 1);
}

/// Section 3.7: a violation is recorded, reported and drops the connection.
/// The turn goes on, and a new connection is served.
#[test]
fn a_providers_violation_drops_its_connection_and_no_session() {
    let rig = Rig::new();
    let (c, requests) = rig.provider();
    let sid = rig.session("a");
    rig.call(sid, "k1", "post");
    let i = next_invoke(&requests);
    // Row 20a: a result that names no operation of this provider.
    let stray = OpId {
        generation: i.op.generation,
        n: i.op.n + 1_000,
    };
    let r = c.provider_result(&done(stray));
    assert!(matches!(r, Err(ClientError::Disconnected)), "{r:?}");
    assert!(rig.turn_runs(sid));
    // The connection closes before the violation is reported. The kernel's
    // thread has finished with both once it has answered the line above.
    assert_eq!(rig.diagnosed("protocol_violation"), 1);

    let (c, requests) = rig.provider();
    assert_eq!(next(&requests), ProviderRequest::Query(i.op));
    c.provider_result(&done(i.op)).unwrap();
    assert_eq!(rig.events_of(i.op).last().unwrap(), "op.completed");
}

/// Calls enough to pass what a socket holds, so that the last of them are
/// still at the send gate while the provider does not read.
const MANY: usize = 200;

/// `MANY` calls in session `sid`, each close to the bound of a call's record.
fn many(rig: &Rig, sid: SessionId) {
    let text = "x".repeat(1_400);
    rig.harness(
        sid,
        (0..MANY)
            .map(|n| in_band(&format!("m{n}"), "post", json!({"text": text})))
            .collect(),
    );
}

/// A provider connection that reads only when told to.
struct Slow {
    stream: UnixStream,
    reader: std::io::BufReader<UnixStream>,
}

impl Slow {
    fn connect(rig: &Rig) -> Self {
        let (stream, theirs) = UnixStream::pair().unwrap();
        rig.run().daemon.server().attach(theirs).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let reader = std::io::BufReader::new(stream.try_clone().unwrap());
        let mut slow = Self { stream, reader };
        slow.send(
            "caller.authenticate",
            json!({"caller": "provider:mitzo", "credential": rig.provider}),
        );
        let v = slow.recv().expect("an answer");
        assert_eq!(v["result"]["caller"], json!("provider:mitzo"), "{v}");
        slow
    }

    fn send(&mut self, method: &str, params: Value) {
        use std::io::Write;
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.stream, "{line}").unwrap();
    }

    /// The next whole line, or `None` once the connection has closed.
    fn recv(&mut self) -> Option<Value> {
        use std::io::{BufRead, ErrorKind};
        let mut l = String::new();
        match self.reader.read_line(&mut l) {
            Ok(_) => l
                .ends_with('\n')
                .then(|| serde_json::from_str(&l).expect("JSON")),
            Err(e) if e.kind() == ErrorKind::ConnectionReset => None,
            Err(e) => panic!("{e}"),
        }
    }
}

/// Section 3.9: a provider that does not read holds up neither the kernel
/// nor the sessions, and when it reads again they take turns: one session's
/// long queue does not keep another's call waiting to the end.
#[test]
fn sessions_take_turns_at_a_slow_provider_and_each_call_is_sent_once() {
    let rig = Rig::new();
    let mut slow = Slow::connect(&rig);
    let (a, b) = (rig.session("a"), rig.session("b"));
    many(&rig, a);
    rig.call(b, "k1", "post");
    assert!(rig.turn_runs(a) && rig.turn_runs(b));

    let mut ops = BTreeSet::new();
    let mut from_b = None;
    for n in 0..=MANY {
        let v = slow.recv().expect("an invoke");
        assert_eq!(v["method"], json!("provider.invoke"), "{v}");
        let op = v["params"]["op"].as_str().unwrap().to_owned();
        assert!(ops.insert(op), "sent twice: {v}");
        if v["params"]["session"] == json!(b.0.to_string()) {
            from_b = Some(n);
        }
    }
    let from_b = from_b.expect("b's call was sent");
    assert!(from_b < MANY, "b waited for all of a's calls");
}

/// Row 29: a result for an invoke still at the send gate. The invoke never
/// leaves, and the connection is dropped.
#[test]
fn a_result_for_a_call_still_at_the_gate_drops_the_connection() {
    let rig = Rig::new();
    let mut slow = Slow::connect(&rig);
    let sid = rig.session("a");
    many(&rig, sid);
    let last = rig.drive(|k, _| k.state().ops.keys().max().copied().expect("operations"));
    let last = OpId {
        generation: last.generation,
        n: last.n,
    };
    slow.send("provider.result", json!(done(last)));
    rig.all_gone();
    // What had left is still readable; the last call is not among it.
    let mut sent = 0;
    while let Some(v) = slow.recv() {
        assert_eq!(v["method"], json!("provider.invoke"), "not answered: {v}");
        assert_ne!(v["params"]["op"], json!(last));
        sent += 1;
    }
    assert!(sent < MANY);
    let cancelled: Vec<Value> = rig
        .op_events()
        .into_iter()
        .filter(|(k, d)| k == "op.cancelled" && d["op"] == json!(last))
        .map(|(_, d)| d)
        .collect();
    assert_eq!(
        cancelled,
        [json!({"op": last, "not_sent": true, "cause": "result_before_send"})]
    );
    assert_eq!(rig.diagnosed("protocol_violation"), 1);
    assert!(rig.turn_runs(sid));
}

/// What became of `MANY` calls, each once in `sent` or in `cancelled`.
struct Late {
    /// The operation of each invoke the provider read.
    sent: Vec<Value>,
    /// The operation of each `provider.cancel` it read.
    withdrawn: Vec<Value>,
    /// The data of each `op.cancelled`.
    cancelled: Vec<Value>,
}

/// Section 3.9: what is due goes before anything else. `MANY` calls are
/// dispatched to a provider that does not read, `ms` pass, and the provider
/// reads again before the kernel has ticked. Some calls were still at the
/// gate then, and none of those is sent. `withdrawn`: whether the provider is
/// to be told to cancel each call it was sent.
fn read_again_after(rig: &Rig, mut slow: Slow, sid: SessionId, ms: u64, withdrawn: bool) -> Late {
    many(rig, sid);
    rig.time.ahead.fetch_add(ms, Ordering::SeqCst);
    let stream = slow.stream.try_clone().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        while let Some(v) = slow.recv() {
            tx.send(v).expect("heard until the connection ends");
        }
    });

    let mut late = Late {
        sent: Vec::new(),
        withdrawn: Vec::new(),
        cancelled: Vec::new(),
    };
    let hear = |late: &mut Late| {
        for v in rx.try_iter() {
            match v["method"].as_str() {
                Some("provider.invoke") => late.sent.push(v["params"]["op"].clone()),
                Some("provider.cancel") => late.withdrawn.push(v["params"]["op"].clone()),
                _ => panic!("neither an invoke nor a cancel: {v}"),
            }
        }
    };
    let deadline = Instant::now() + WAIT;
    loop {
        hear(&mut late);
        assert!(late.sent.len() < MANY, "every call was sent, however late");
        late.cancelled = rig
            .op_events()
            .into_iter()
            .filter(|(k, _)| k == "op.cancelled")
            .map(|(_, d)| d)
            .collect();
        let expected = if withdrawn { late.sent.len() } else { 0 };
        if late.sent.len() + late.cancelled.len() >= MANY && late.withdrawn.len() >= expected {
            break;
        }
        let (sent, told) = (late.sent.len(), late.withdrawn.len());
        assert!(!reader.is_finished(), "the connection ended");
        assert!(Instant::now() < deadline, "{sent} sent, {told} withdrawn");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Nothing more comes.
    std::thread::sleep(QUIET);
    hear(&mut late);
    stream.shutdown(std::net::Shutdown::Both).unwrap();
    reader.join().expect("the provider read whole messages");

    assert_eq!(late.sent.len() + late.cancelled.len(), MANY);
    for c in &late.cancelled {
        assert!(!late.sent.contains(&c["op"]), "sent and cancelled: {c}");
    }
    late
}

/// A tick that no test waits for.
const NO_TICK: Duration = Duration::from_secs(3_600);

/// Row 29: a call whose deadline passes at the send gate is cancelled when
/// the provider can take it, and is not sent. The turn goes on.
#[test]
fn a_call_past_its_deadline_is_not_sent_when_the_provider_reads_again() {
    let rig = Rig::ticking(NO_TICK);
    let slow = Slow::connect(&rig);
    let sid = rig.session("a");
    let late = read_again_after(&rig, slow, sid, PROVIDER_DEADLINE_MS, false);
    for c in late.cancelled {
        let expected = json!({"op": c["op"], "not_sent": true, "cause": "deadline"});
        assert_eq!(c, expected);
    }
    // Row 13: a call that was sent is not withdrawn, its outcome is unknown.
    assert_eq!(late.withdrawn, Vec::<Value>::new());
    assert!(rig.turn_runs(sid));
}

/// Rows 14, 24 and 29: the same for a call whose session's grant has expired,
/// well before the call's own deadline. The provider is told to cancel
/// exactly the calls it was sent.
#[test]
fn a_call_under_an_expired_grant_is_not_sent_when_the_provider_reads_again() {
    let rig = Rig::ticking(NO_TICK);
    let slow = Slow::connect(&rig);
    let lasts = PROVIDER_DEADLINE_MS / 2;
    let sid = rig.session_until("a", Some(rig.time.now() + lasts));
    let late = read_again_after(&rig, slow, sid, lasts, true);
    for c in late.cancelled {
        let expected = json!({"op": c["op"], "not_sent": true, "cause": "gate_closed"});
        assert_eq!(c, expected);
    }
    assert_eq!(late.withdrawn, late.sent);
    assert!(!rig.turn_runs(sid));
}
