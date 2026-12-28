//! Slice 12 (docs/app.md section 9): the gateway against the real kernel.
//!
//! The rest of this suite runs the gateway over a fake command service and
//! the client-events fake source. Here the kernel is `mitzo-kerneld`'s own
//! daemon, in this process: the kernel with its log on disk in a temporary
//! data directory, its credential store, its transport and its event
//! mapping, with the kernel's fake backend in place of a launcher, as the
//! daemon's own tests run it. No model is called and nothing is launched:
//! the session's harness reports are driven into the kernel as a harness
//! would send them. The gateway reaches the daemon over socket pairs.
//!
//! The kernel design note's two tests, from the device's side:
//!
//! 1. Every client connection is closed in the middle of a turn: the
//!    device's stream, and the gateway with its subscription and command
//!    connection. While none is open the harness reports more of the turn,
//!    and in one variant its end. On return the turn is still running, or
//!    ended as the harness reported, and the device's stream from its last
//!    cursor holds every event since, with no gap and no duplicate.
//! 2. A login expires in the middle of a turn, with an approval waiting.
//!    That device is refused and its stream ends; nothing else changes: no
//!    event is written, another device's stream goes on with the turn, and
//!    after a new sign-in the same owner answers the approval.
//!
//! This is part of slice 12, not all of it. Its first criterion, "slices 5
//! to 11 against it: their tests pass unchanged", is not covered here: those
//! suites still run against the fake service and the fake source, and the
//! end-to-end smoke stops at `session.open` refused `self_test`. Running
//! them against `Kerneld` is separate work.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_client_events::{After, LoggedEvent};
use mitzo_client_transport::ids::{ApprovalId, Digest as WireDigest, OpId};
use mitzo_client_transport::wire::{Mode as WireMode, ReadParams, SessionConfig};
use mitzo_client_transport::{Client, CredentialKey};
use mitzo_journal::FailStop;
use mitzo_kernel::Config;
use mitzo_kernel::fake::{FakeBackend, FakeHandle, FakeRandom, FakeTransport};
use mitzo_kernel::ids::{
    InstanceNo, OwnerId, ProviderName, SessionId as KSession, ToolName, TurnId as KTurn,
};
use mitzo_kernel::policy::ToolSpec;
use mitzo_kernel::ports::{Account, Capabilities, HarnessEvent, Manifest};
use mitzo_kernel::record::{ContentKind, Digest as KDigest};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kerneld::credentials::Store;
use mitzo_kerneld::daemon::{Daemon, Effects, Options, system_clock};

use super::*;

const OWNER: &str = "owner";
const HARNESS: &str = "claude-code";
const ACCOUNT: &str = "acct-a";
const ACCOUNT_KIND: &str = "anthropic-api";
const MODEL: &str = "model-a";

/// The daemon tests' kernel configuration, with a shell tool: in Agent mode
/// its call waits for the owner's approval.
fn kernel_config() -> Config {
    let tools = BTreeMap::from([
        (ToolName::new("Read"), ToolSpec::NativeRead),
        (ToolName::new("Bash"), ToolSpec::NativeShell),
    ]);
    Config {
        owner: OwnerId::new(OWNER),
        capacity: 4 << 20,
        reserve: ReserveConfig::default(),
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
        providers: BTreeSet::from([ProviderName::new("mitzo")]),
        provider_deadline_ms: 600_000,
        native_deadline_ms: 600_000,
        cancel_deadline_ms: 600_000,
        approval_expiry_ms: 600_000,
        approval_expiry_by_tool: Default::default(),
        max_in_flight: 8,
        max_pending_approvals: 4,
        max_steers_per_turn: 3,
        steer_deadline_ms: 600_000,
        budget_interval: 4,
        utc_offset_minutes: 0,
    }
}

/// The real kernel: `mitzo-kerneld`'s daemon on a temporary data directory,
/// with the owner's credential in its store and the fake backend.
struct Kerneld {
    secret: String,
    key: CredentialKey,
    daemon: Daemon,
    _backend: FakeHandle,
    // Last, so the daemon stops before its directory is removed.
    _dir: tempfile::TempDir,
}

impl Kerneld {
    fn start() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let (id, secret) = Store::new(dir.path()).add(OWNER).unwrap();
        let (backend, handle) = FakeBackend::new();
        handle.script(|sc| {
            sc.accounts = BTreeMap::from([(ACCOUNT.to_owned(), Account::usable(ACCOUNT_KIND))]);
        });
        let custodian = handle.custodian();
        let opts = Options {
            data_dir: dir.path().to_owned(),
            kernel: kernel_config(),
            hub: HubConfig::default(),
            server: ServerConfig {
                poll: Duration::from_millis(20),
                ..ServerConfig::default()
            },
            tick: Duration::from_millis(20),
            credential_poll: Duration::from_millis(40),
            latch: FailStop::isolated(),
            clock: system_clock(),
            diagnostics: Arc::new(|_: mitzo_kerneld::daemon::Diagnostic| {}),
        };
        let daemon = Daemon::start_unattached(
            opts,
            Box::new(move |_kernel| {
                let (transport, _) = FakeTransport::new();
                Effects {
                    backend: Box::new(backend),
                    transport: Box::new(transport),
                    random: Box::new(FakeRandom::default()),
                    custodian: Box::new(custodian),
                }
            }),
        )
        .expect("the daemon starts");
        Self {
            secret,
            key: CredentialKey(id),
            daemon,
            _backend: handle,
            _dir: dir,
        }
    }

    /// A connection of the test's own, as the owner, and its generation.
    fn client(&self) -> (Client, u64) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.daemon.server().attach(theirs).unwrap();
        let c = Client::from_stream(ours).unwrap();
        let ok = c
            .authenticate(CallerName::Owner, self.secret.clone())
            .unwrap();
        (c, ok.generation)
    }

    fn generation(&self) -> u64 {
        tokio::task::block_in_place(|| self.client().1)
    }

    /// The owner's whole log, read from the kernel directly.
    fn log(&self) -> Vec<LoggedEvent> {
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

    /// A report from the session's harness (its first instance).
    fn harness(&self, session: u64, event: HarnessEvent) {
        tokio::task::block_in_place(|| {
            self.daemon
                .kernel()
                .drive(Box::new(move |k, now| {
                    k.harness(KSession(session), InstanceNo(1), event, now)
                        .expect("the harness event is taken");
                }))
                .expect("the kernel is running");
        });
    }

    /// Closes every client connection: they all hold the owner's one
    /// credential, which stays valid for new connections.
    async fn close_every_connection(&self) {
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

/// A gateway over the real kernel, with its logins in memory.
struct Gateway {
    app: Arc<App>,
    pump: Option<Pump>,
}

impl Gateway {
    fn start(kerneld: &Kerneld) -> Self {
        let server = kerneld.daemon.server().clone();
        let diag: DiagnosticSink = Arc::new(|_: Diagnostic| {});
        let kernel = Kernel::with_timing(
            Arc::new(move || {
                let (ours, theirs) = UnixStream::pair()?;
                server.attach(theirs)?;
                Ok(ours)
            }),
            kerneld.secret.clone(),
            diag.clone(),
            TIMING,
        );
        let pump = kernel.start_subscription().unwrap();
        let mut app = App::new(
            kernel,
            Logins::Memory(MemoryLogins::default()),
            PassphraseHash::hash_with(PASSPHRASE, 1_000).unwrap(),
            24,
            diag,
        );
        app.recheck = Duration::from_millis(50);
        app.index_wait = Duration::from_millis(500);
        Self {
            app: Arc::new(app),
            pump: Some(pump),
        }
    }

    /// The gateway goes away: its subscription ends with its thread.
    fn stop(mut self) {
        if let Some(p) = self.pump.take() {
            tokio::task::block_in_place(|| p.stop());
        }
    }

    fn memory(&self) -> &MemoryLogins {
        match &self.app.logins {
            Logins::Memory(m) => m,
            Logins::Postgres(_) => unreachable!(),
        }
    }

    async fn call(&self, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Value) {
        let r = router(self.app.clone()).oneshot(req).await.unwrap();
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
        let cookie = headers[header::SET_COOKIE].to_str().unwrap();
        cookie.split(';').next().unwrap().to_owned()
    }

    async fn command(&self, cookie: &str, cmd: &CommandParams) -> (StatusCode, Value) {
        let (s, _, b) = self
            .call(post(
                "/api/command",
                Some(cookie),
                serde_json::to_value(cmd).unwrap(),
            ))
            .await;
        (s, b)
    }

    async fn events(&self, cookie: &str, after: &str, last: Option<&str>) -> Stream {
        let mut req =
            Request::get(format!("/api/events?after={after}")).header(header::COOKIE, cookie);
        if let Some(l) = last {
            req = req.header("last-event-id", l);
        }
        let r = router(self.app.clone())
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        Stream {
            status: r.status(),
            body: r.into_body(),
            buf: String::new(),
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        if let Some(p) = self.pump.take() {
            tokio::task::block_in_place(|| p.stop());
        }
    }
}

fn cmd(id: &str, generation: u64, command: Command) -> CommandParams {
    CommandParams {
        id: id.parse().unwrap(),
        owner: OWNER.parse().unwrap(),
        generation,
        command,
    }
}

fn output(text: &str) -> HarnessEvent {
    HarnessEvent::Content {
        kind: ContentKind::Output,
        text: text.into(),
    }
}

fn types(events: &[LoggedEvent]) -> Vec<&'static str> {
    events.iter().map(|e| e.event.type_name()).collect()
}

fn ids(events: &[LoggedEvent]) -> Vec<String> {
    events.iter().map(|e| e.position.to_string()).collect()
}

/// The last event of type `ty`, as JSON.
fn last_of(events: &[LoggedEvent], ty: &str) -> Value {
    let e = events
        .iter()
        .rev()
        .find(|e| e.event.type_name() == ty)
        .unwrap_or_else(|| panic!("no {ty} in {:?}", types(events)));
    serde_json::to_value(e).unwrap()
}

/// Opens an Agent-mode session through the gateway, launches it and starts
/// a turn through the gateway: the session and the turn.
async fn open_with_turn(k: &Kerneld, gw: &Gateway, cookie: &str, generation: u64) -> (u64, KTurn) {
    let open = Command::SessionOpen {
        config: SessionConfig {
            harness: HARNESS.into(),
            account: ACCOUNT.into(),
            model: MODEL.into(),
            instructions: WireDigest([7; 32]),
            mode: WireMode::Agent,
            overrides: None,
            budget: 100,
            grant_expiry: None,
            write_roots: Some(vec!["/workspace".into()]),
        },
        opened_for: None,
        serves: Vec::new(),
    };
    let (s, b) = gw.command(cookie, &cmd("open-1", generation, open)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let opening = last_of(&k.log(), "session.opening");
    let session: u64 = opening["session"].as_str().unwrap().parse().unwrap();
    k.harness(session, HarnessEvent::Ready);

    let log = k.log();
    let expect = log
        .iter()
        .rev()
        .filter(|e| {
            e.session.as_ref().map(|s| s.as_str()) == Some(opening["session"].as_str().unwrap())
        })
        .find_map(|e| e.session_revision)
        .expect("the session's revision");
    let submit = Command::SubmitTurn {
        session: SessionId(session),
        expect,
        prompt: "go".into(),
        start: None,
        seed: None,
        operation: None,
        expect_policy: None,
    };
    let (s, b) = gw.command(cookie, &cmd("turn-1", generation, submit)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let started = last_of(&k.log(), "turn.started");
    let turn = u128::from_str_radix(started["data"]["turn"].as_str().unwrap(), 16).unwrap();
    (session, KTurn(turn))
}

/// Reads the device's stream for exactly `expected`, in order. Then, with
/// nothing more written, no event it has already had arrives again.
async fn reads_exactly(stream: &mut Stream, expected: &[LoggedEvent], seen: &[String]) {
    for e in expected {
        let got = stream.next_kernel().await;
        assert_eq!(
            got.id.as_deref(),
            Some(e.position.to_string().as_str()),
            "expected {} ({})",
            e.position,
            e.event.type_name()
        );
    }
    if let Ok(extra) = tokio::time::timeout(Duration::from_millis(300), stream.next_kernel()).await
    {
        let id = extra.id.clone().unwrap_or_default();
        assert!(
            !seen.contains(&id) && !ids(expected).contains(&id),
            "a duplicate: {extra:?}"
        );
    }
}

async fn every_connection_closed_mid_turn(end_while_away: bool) {
    let k = Kerneld::start();
    let generation = k.generation();
    let gw = Gateway::start(&k);
    let cookie = gw.sign_in().await;
    let mut stream = gw.events(&cookie, "start", None).await;
    let (s, turn) = open_with_turn(&k, &gw, &cookie, generation).await;
    k.harness(s, output("before"));

    // The device has the log up to the turn's first output.
    let before = k.log();
    reads_exactly(&mut stream, &before, &[]).await;
    let cursor = before.last().unwrap().position.to_string();

    // Every client connection closes: the device's stream, then the
    // gateway, its subscription and its command connection.
    drop(stream);
    gw.stop();
    k.close_every_connection().await;

    // With no client connected, the harness reports more of the turn.
    k.harness(s, output("while away"));
    if end_while_away {
        k.harness(
            s,
            HarnessEvent::TurnResult {
                input: turn,
                is_error: false,
            },
        );
    }

    // The gateway and the device return. The device signs in again and
    // reads on from its last cursor.
    let gw = Gateway::start(&k);
    let cookie = gw.sign_in().await;
    let mut stream = gw.events(&cookie, "start", Some(&cursor)).await;
    let log = k.log();
    assert_eq!(&log[..before.len()], &before[..], "the record is unchanged");
    let since = &log[before.len()..];
    assert!(!since.is_empty());
    let ended = types(since).iter().filter(|t| **t == "turn.ended").count();
    assert_eq!(ended, usize::from(end_while_away), "{:?}", types(since));
    // Every event since the cursor, in order, with no gap and no duplicate.
    reads_exactly(&mut stream, since, &ids(&before)).await;

    if !end_while_away {
        // The turn is still running: its end, reported now, reaches the
        // device live.
        k.harness(
            s,
            HarnessEvent::TurnResult {
                input: turn,
                is_error: false,
            },
        );
        let after = k.log();
        let rest = &after[log.len()..];
        assert_eq!(
            types(rest).iter().filter(|t| **t == "turn.ended").count(),
            1,
            "{:?}",
            types(rest)
        );
        reads_exactly(&mut stream, rest, &ids(&log)).await;
    }
}

/// Every client connection closes mid-turn; on return the turn is still
/// running and the device has every event since its cursor, once.
#[tokio::test(flavor = "multi_thread")]
async fn every_connection_closed_mid_turn_and_the_turn_still_running_on_return() {
    every_connection_closed_mid_turn(false).await;
}

/// Every client connection closes mid-turn and the turn ends while none is
/// open; on return the device has its end and every event since, once.
#[tokio::test(flavor = "multi_thread")]
async fn every_connection_closed_mid_turn_and_the_turn_ended_while_away() {
    every_connection_closed_mid_turn(true).await;
}

/// A login expires mid-turn with an approval waiting: only that device is
/// affected, and after a new sign-in the owner answers the approval.
#[tokio::test(flavor = "multi_thread")]
async fn a_login_expiring_mid_turn_affects_only_its_device_and_the_approval_waits() {
    let k = Kerneld::start();
    let generation = k.generation();
    let gw = Gateway::start(&k);
    let phone = gw.sign_in().await;
    let laptop = gw.sign_in().await;
    let (s, _) = open_with_turn(&k, &gw, &phone, generation).await;
    k.harness(
        s,
        HarnessEvent::Hook {
            tool_call: "c1".into(),
            tool: ToolName::new("Bash"),
            args: json!({"command": "ls"}),
        },
    );
    let log = k.log();
    let waiting = last_of(&log, "op.awaiting_approval");
    let op: OpId = waiting["data"]["op"].as_str().unwrap().parse().unwrap();
    let approval: ApprovalId = waiting["data"]["approval"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let cursor = log.last().unwrap().position.to_string();
    let mut phone_stream = gw.events(&phone, &cursor, None).await;
    let mut laptop_stream = gw.events(&laptop, &cursor, None).await;

    // The phone's login expires.
    let login = match gw.memory().check(phone.split_once('=').unwrap().1) {
        crate::logins::Check::Live(l) => l,
        other => panic!("{other:?}"),
    };
    gw.memory().expire(login.id);

    // Its answer is refused and its stream ends, saying why.
    let approve = cmd(
        "approve-1",
        generation,
        Command::Approve {
            session: SessionId(s),
            op,
            approval,
        },
    );
    let (st, b) = gw.command(&phone, &approve).await;
    assert_eq!(
        (st, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "login_expired")
    );
    let end = phone_stream.end().await;
    assert_eq!(end.event, "login");
    assert_eq!(end.data, r#"{"code":"login_expired"}"#);

    // Nothing else changed: the kernel wrote nothing, so the session, its
    // turn and the waiting approval are as they were.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(ids(&k.log()), ids(&log));

    // The other device's stream goes on with the turn.
    k.harness(s, output("still running"));
    let now = k.log();
    reads_exactly(&mut laptop_stream, &now[log.len()..], &ids(&log)).await;

    // Signed in again, the phone answers the approval that waited.
    let phone = gw.sign_in().await;
    let (st, b) = gw.command(&phone, &approve).await;
    assert_eq!(st, StatusCode::OK, "{b}");
    let answered = k.log();
    let rest = &answered[now.len()..];
    let dispatching = last_of(rest, "op.dispatching");
    assert_eq!(
        dispatching["data"]["op"].as_str(),
        Some(op.to_string().as_str())
    );
    reads_exactly(&mut laptop_stream, rest, &ids(&now)).await;
}
