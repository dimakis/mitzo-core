//! A session's relay asks the daemon's kernel, and what a provider refuses
//! reaches the owner (section 4.3, rows B1 to B3), on every platform and
//! with no model call.
//!
//! The daemon is the real one: its log on disk, its thread, its transport
//! and its event mapping. The relay is the one the daemon builds at each
//! launch ([`relay_setup`] with [`kernel_hosted`]), forwarding to a TLS stub.
//! In place of the launcher and the harness, a fake backend starts the relay
//! and the test makes the harness's requests and reports.
//!
//! Before this wiring each relay counted for itself: a refused sign-in was
//! recorded nowhere, and neither the session's budget nor the daily cap was
//! applied.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mitzo_client_events::{After, HubConfig};
use mitzo_client_transport::ids::{Digest, SessionId as WireSession};
use mitzo_client_transport::state::{SessionStateResult, method};
use mitzo_client_transport::wire::{
    Admitted, CallerName, Command, CommandParams, CommandResult, Mode, ReadParams, SessionConfig,
};
use mitzo_client_transport::{Client, ServerConfig};
use mitzo_crypto_provider::digest::sha256;
use mitzo_harness::HarnessKind;
use mitzo_journal::FailStop;
use mitzo_kernel::Config;
use mitzo_kernel::fake::{FakeBackend, FakeRandom, FakeTransport};
use mitzo_kernel::ids::{InstanceNo, OwnerId, ProviderName, SessionId, ToolName, TurnId};
use mitzo_kernel::policy::ToolSpec;
use mitzo_kernel::ports::{
    Account, Backend, BackendError, Capabilities, ContainOutcome, CredentialBlock, Custodian,
    HarnessEvent, IssueError, IssueRequest, Manifest, Secret, SelfTestReport, StatusError,
};
use mitzo_kernel::record::{Digest as KDigest, LaunchParams};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kerneld::credentials::Store;
use mitzo_kerneld::custodian::ACCOUNT_LABEL;
use mitzo_kerneld::daemon::{Daemon, Diagnostic, DiagnosticSink, Effects, Options, system_clock};
use mitzo_kerneld::relay_host::{KernelRelayHost, kernel_hosted};
use mitzo_kerneld::session::{HarnessSection, RelaySection, relay_setup};
use mitzo_kerneld::sink::HarnessSink;
use mitzo_launcher::RelaySetup;
use mitzo_relay::control::{Answer, Ask, Decision, NoReason, RelayHost, Route};
use mitzo_relay::{MemoryLog, Relay, RelayHandle, StandIn};
use mitzo_session_harness::{StubResponse, StubUpstream};
use serde_json::{Value, json};

const OWNER: &str = "owner";
const HARNESS: &str = "claude-code";
const ACCOUNT: &str = "personal";
const KIND: &str = "anthropic-api-key";
const MODEL: &str = "claude-haiku-5-5";
const I1: InstanceNo = InstanceNo(1);
/// What the provider's refusal says, which no record or diagnostic may hold.
const REFUSAL_TEXT: &str = "stub-says-the-sign-in-is-no-good";

/// The custodian's one credential, made at run time.
fn credential() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("sk-ant-api03-kerneld-relay-host-test-{nanos}")
}

struct OneAccount(String);

impl Custodian for OneAccount {
    fn labels(&mut self) -> Result<BTreeSet<String>, StatusError> {
        Ok(BTreeSet::from([ACCOUNT.to_owned()]))
    }

    fn status(&mut self, label: &str) -> Result<Account, StatusError> {
        Ok(if label == ACCOUNT {
            Account::usable(KIND)
        } else {
            Account::not_enrolled()
        })
    }

    fn issue(&mut self, request: &IssueRequest) -> Result<CredentialBlock, IssueError> {
        Ok(CredentialBlock {
            credential: mitzo_kernel::ids::CredentialRef::None,
            profile: request.profile,
            kind: KIND.into(),
            expiry: None,
            metadata: BTreeMap::from([(ACCOUNT_LABEL.to_owned(), request.label.clone())]),
            value: Secret::new(self.0.clone()),
        })
    }
}

type Launched = Arc<Mutex<Option<(RelayHandle, StandIn)>>>;

/// [`FakeBackend`], but each launch starts its relay as the launcher does.
struct RelayBackend {
    inner: FakeBackend,
    setup: RelaySetup,
    launched: Launched,
}

impl Backend for RelayBackend {
    fn kind(&self) -> &str {
        self.inner.kind()
    }
    fn self_test(&mut self, quarantined: &[String]) -> SelfTestReport {
        self.inner.self_test(quarantined)
    }
    fn reserve(
        &mut self,
        s: SessionId,
        i: InstanceNo,
        quarantined: &[String],
    ) -> Result<LaunchParams, BackendError> {
        self.inner.reserve(s, i, quarantined)
    }
    fn largest_launch(&self) -> LaunchParams {
        self.inner.largest_launch()
    }
    fn unreserve(&mut self, p: &LaunchParams) {
        self.inner.unreserve(p)
    }
    fn launch(
        &mut self,
        s: SessionId,
        i: InstanceNo,
        p: &LaunchParams,
        credentials: &[CredentialBlock],
        roots: &BTreeSet<String>,
        instructions: KDigest,
    ) {
        let stand_in = StandIn::generate().unwrap();
        let config = (self.setup)(s, i, stand_in.clone(), credentials).expect("the relay is built");
        let relay = Relay::bind(config, Arc::new(MemoryLog::default()))
            .and_then(Relay::spawn)
            .expect("the relay runs");
        *self.launched.lock().unwrap() = Some((relay, stand_in));
        self.inner.launch(s, i, p, credentials, roots, instructions)
    }
    fn reenrol(&mut self, s: SessionId, i: InstanceNo, b: &CredentialBlock) {
        self.inner.reenrol(s, i, b)
    }
    fn stop(&mut self, s: SessionId, i: InstanceNo) {
        self.inner.stop(s, i)
    }
    fn recover(&mut self, s: SessionId, i: InstanceNo, p: &LaunchParams) -> ContainOutcome {
        self.inner.recover(s, i, p)
    }
    fn cleanup(&mut self, s: SessionId, i: InstanceNo) -> Result<(), BackendError> {
        self.inner.cleanup(s, i)
    }
    fn release(&mut self, p: &LaunchParams) {
        self.inner.release(p)
    }
    fn kill_all(&mut self) {
        self.inner.kill_all()
    }
}

fn config() -> Config {
    Config {
        owner: OwnerId::new(OWNER),
        capacity: 4 << 20,
        reserve: ReserveConfig::default(),
        network: None,
        manifests: BTreeMap::from([(
            HARNESS.to_owned(),
            Manifest::new(
                KDigest::of(b"manifest"),
                BTreeMap::from([(KIND.to_owned(), BTreeSet::from([MODEL.to_owned()]))]),
                Capabilities {
                    interrupt_stops_tools: true,
                    steering: false,
                    resume_across_accounts: false,
                },
                BTreeMap::from([(ToolName::new("Read"), ToolSpec::NativeRead)]),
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
        approval_expiry_by_tool: BTreeMap::new(),
        max_in_flight: 8,
        max_pending_approvals: 4,
        max_steers_per_turn: 3,
        steer_deadline_ms: 600_000,
        budget_interval: 2,
        utc_offset_minutes: 0,
        writes: Default::default(),
    }
}

/// A daemon with one open session, whose relay runs.
struct Rig {
    _dirs: (tempfile::TempDir, tempfile::TempDir),
    data: PathBuf,
    secret: String,
    status: Arc<AtomicU16>,
    stub: StubUpstream,
    sink: Arc<HarnessSink>,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
    launched: Launched,
    client: Client,
    generation: u64,
    session: WireSession,
    commands: u32,
    // Last: it stops the kernel's thread.
    daemon: Daemon,
}

fn rig(budget: u64) -> Rig {
    let data = tempfile::tempdir().unwrap();
    std::fs::set_permissions(data.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let files = tempfile::tempdir().unwrap();
    let status = Arc::new(AtomicU16::new(200));
    let answer = Arc::clone(&status);
    let secret = credential();
    let quoted = secret.clone();
    let stub = StubUpstream::start(Arc::new(move |_| {
        let body = format!(
            r#"{{"type":"error","error":{{"type":"authentication_error","message":"{REFUSAL_TEXT} {quoted}"}}}}"#
        );
        StubResponse::json(answer.load(Ordering::SeqCst), body)
    }))
    .unwrap();
    let ca = files.path().join("stub-ca.pem");
    std::fs::write(&ca, stub.ca_pem()).unwrap();
    let program = files.path().join("claude");
    std::fs::write(&program, b"not really claude").unwrap();
    let hex: String = sha256(b"not really claude")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let build = relay_setup(
        &HarnessSection {
            kind: HarnessKind::ClaudeCode,
            program,
            digest: format!("sha256:{hex}"),
            model: MODEL.into(),
            exec_roots: Vec::new(),
            read_roots: Vec::new(),
            tools: Vec::new(),
            mitzo_tools: Vec::new(),
            instructions: None,
            instructions_dir: None,
            relay: RelaySection {
                base_url: format!("https://localhost:{}", stub.addr().port()),
                ca_pem: Some(ca),
                budget: None,
            },
        },
        &BTreeMap::new(),
    )
    .unwrap();

    let diags: Arc<Mutex<Vec<Diagnostic>>> = Arc::default();
    let seen = Arc::clone(&diags);
    let diag: DiagnosticSink = Arc::new(move |d| seen.lock().unwrap().push(d));
    let sink = Arc::new(HarnessSink::new(Arc::clone(&diag)));
    let launched = Launched::default();
    let (_, owner_secret) = Store::new(data.path()).add("owner").unwrap();
    let (bound, relays, value) = (Arc::clone(&sink), Arc::clone(&launched), secret.clone());
    let daemon = Daemon::start_unattached(
        Options {
            data_dir: data.path().to_owned(),
            kernel: config(),
            hub: HubConfig::default(),
            server: ServerConfig {
                poll: Duration::from_millis(20),
                ..ServerConfig::default()
            },
            tick: Duration::from_millis(20),
            credential_poll: Duration::from_millis(40),
            latch: FailStop::isolated(),
            clock: system_clock(),
            diagnostics: diag,
        },
        Box::new(move |kernel| {
            bound.bind(kernel);
            Effects {
                backend: Box::new(RelayBackend {
                    inner: FakeBackend::new().0,
                    setup: kernel_hosted(build, bound),
                    launched: relays,
                }),
                transport: Box::new(FakeTransport::new().0),
                random: Box::new(FakeRandom::default()),
                custodian: Box::new(OneAccount(value)),
            }
        }),
    )
    .expect("starts");

    let (ours, theirs) = UnixStream::pair().unwrap();
    daemon.server().attach(theirs).unwrap();
    let client = Client::from_stream(ours).unwrap();
    let generation = client
        .authenticate(CallerName::Owner, &owner_secret)
        .unwrap()
        .generation;
    let opened = client
        .command(&CommandParams {
            id: "open".parse().unwrap(),
            owner: OWNER.parse().unwrap(),
            generation,
            command: Command::SessionOpen {
                config: SessionConfig {
                    harness: HARNESS.into(),
                    account: ACCOUNT.into(),
                    model: MODEL.into(),
                    instructions: Digest([7; 32]),
                    mode: Mode::Agent,
                    overrides: None,
                    budget,
                    grant_expiry: None,
                    write_roots: None,
                },
                opened_for: None,
                serves: Vec::new(),
            },
        })
        .unwrap();
    let CommandResult::Admitted { receipt } = opened else {
        panic!("{opened:?}")
    };
    let Admitted::Opened { session } = receipt.admitted else {
        panic!("{receipt:?}")
    };
    let r = Rig {
        data: data.path().to_owned(),
        _dirs: (data, files),
        secret,
        status,
        stub,
        sink,
        diags,
        launched,
        client,
        generation,
        session,
        commands: 0,
        daemon,
    };
    r.harness(HarnessEvent::Ready);
    r
}

impl Rig {
    fn sid(&self) -> SessionId {
        SessionId(self.session.0)
    }

    /// One report of the harness, on the kernel's thread.
    fn harness(&self, event: HarnessEvent) {
        let sid = self.sid();
        self.daemon
            .kernel()
            .drive(Box::new(move |k, now| {
                k.harness(sid, I1, event, now)
                    .expect("the harness's report");
            }))
            .unwrap();
    }

    fn state(&self) -> SessionStateResult {
        self.client
            .state(method::SESSION_STATE, &json!({"session": self.session}))
            .unwrap()
    }

    fn command(&mut self, command: Command) {
        self.commands += 1;
        let r = self
            .client
            .command(&CommandParams {
                id: format!("c-{}", self.commands).parse().unwrap(),
                owner: OWNER.parse().unwrap(),
                generation: self.generation,
                command,
            })
            .unwrap();
        assert!(matches!(r, CommandResult::Admitted { .. }), "{r:?}");
    }

    /// Submits a turn, which starts, and returns the harness's name for it.
    fn turn(&mut self) -> TurnId {
        let expect = self.state().session.session_revision;
        self.command(Command::SubmitTurn {
            session: self.session,
            expect,
            prompt: "go".into(),
            start: None,
            seed: None,
            operation: None,
            expect_policy: None,
        });
        let (sid, (tx, rx)) = (self.sid(), mpsc::channel());
        self.daemon
            .kernel()
            .drive(Box::new(move |k, _| {
                tx.send(k.state().sessions[&sid].turn).unwrap();
            }))
            .unwrap();
        let input = rx.recv().unwrap().expect("a turn");
        self.harness(HarnessEvent::InputStarted { input });
        input
    }

    /// One model request, as the harness makes it: the relay's status and
    /// what it answered.
    fn request(&self) -> (u16, String) {
        let (at, key) = {
            let l = self.launched.lock().unwrap();
            let (relay, stand_in) = l.as_ref().expect("a relay runs");
            (relay.local_addr(), stand_in.expose().to_owned())
        };
        let body = format!(
            r#"{{"model":"{MODEL}","max_tokens":8,"messages":[{{"role":"user","content":"hi"}}]}}"#
        );
        let mut s = TcpStream::connect(at).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        write!(
            s,
            "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1\r\nx-api-key: {key}\r\nanthropic-version: 2023-06-01\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out.split(' ').nth(1).and_then(|c| c.parse().ok());
        (status.unwrap_or_else(|| panic!("{out:?}")), out)
    }

    /// Stops the session's relay, as the launcher does when a session stops.
    fn stop_relay(&self) {
        let relay = self.launched.lock().unwrap().take();
        relay.expect("a relay runs").0.shutdown();
    }

    /// Every event, as the owner's client reads it.
    fn events(&self) -> Vec<Value> {
        let mut out = Vec::new();
        let mut after = After::Start;
        loop {
            let page = self
                .client
                .read(&ReadParams {
                    after,
                    filter: None,
                    limit: None,
                })
                .unwrap();
            out.extend(page.events.iter().map(|e| serde_json::to_value(e).unwrap()));
            if page.next == page.head {
                return out;
            }
            after = page.next.into();
        }
    }

    fn of_type(&self, ty: &str) -> Vec<Value> {
        let mut e = self.events();
        e.retain(|e| e["type"] == ty);
        e
    }

    fn codes(&self) -> Vec<&'static str> {
        self.diags.lock().unwrap().iter().map(|d| d.code).collect()
    }
}

/// The failure that went unexplained: the provider refuses the sign-in, the
/// harness ends its turn and the session stops at once. The refusal is on
/// record with its reason, before the turn's end, and the owner reads it.
#[test]
fn a_refused_sign_in_is_recorded_with_its_reason_and_reaches_the_owner() {
    for (status, reason) in [(401, "credential_refused"), (403, "permission_refused")] {
        let mut r = rig(100);
        r.status.store(status, Ordering::SeqCst);
        let input = r.turn();
        // The harness tries twice, then reports the turn failed.
        for _ in 0..2 {
            let (got, said) = r.request();
            assert_eq!(got, status);
            // The provider quoted the credential; the harness reads neither.
            for hidden in [r.secret.as_str(), REFUSAL_TEXT] {
                assert!(!said.contains(hidden), "{hidden} reached the harness");
            }
        }
        r.harness(HarnessEvent::InputCancelled { input });
        r.harness(HarnessEvent::TurnResult {
            input,
            is_error: true,
        });
        r.stop_relay();

        let refused = r.of_type("relay.upstream_refused");
        assert_eq!(refused.len(), 1, "once for a reason in a turn: {refused:?}");
        assert_eq!(refused[0]["data"], json!({"reason": reason}));
        assert_eq!(refused[0]["session"], json!(r.session));
        let all = r.events();
        let at = |ty: &str| all.iter().position(|e| e["type"] == ty);
        assert!(at("relay.upstream_refused") < at("turn.ended"), "{all:?}");
        assert_eq!(r.of_type("turn.ended")[0]["data"]["reason"], "failed");

        // Neither the credential nor the provider's words are anywhere.
        let mut kept = format!("{all:?}{:?}", r.diags.lock().unwrap());
        for f in std::fs::read_dir(r.data.join("journal")).unwrap() {
            let bytes = std::fs::read(f.unwrap().path()).unwrap();
            kept.push_str(&String::from_utf8_lossy(&bytes));
        }
        for hidden in [r.secret.as_str(), REFUSAL_TEXT] {
            assert!(!kept.contains(hidden), "{hidden} was kept");
        }
    }
}

/// What the owner reads as spent is what was forwarded, and the session's
/// budget and the daily cap each stop the next request until he raises them.
#[test]
fn the_kernel_counts_every_request_and_applies_the_budget_and_the_cap() {
    let mut r = rig(2);
    r.turn();
    assert_eq!(r.state().session.spent, 0);
    assert_eq!(r.request().0, 200);
    assert_eq!(r.state().session.spent, 1);
    assert_eq!(r.request().0, 200);

    let (status, said) = r.request();
    assert_eq!(status, 429);
    assert!(said.contains("session_budget"), "{said}");
    assert_eq!(r.state().session.spent, 2);
    assert_eq!(
        r.stub.requests().len(),
        2,
        "a refused request went upstream"
    );
    let refused = r.of_type("budget.refused");
    assert_eq!(refused[0]["data"]["reason"], "session_budget");

    let expect = r.state().session.session_revision;
    r.command(Command::SetSessionBudget {
        session: r.session,
        expect,
        value: 10,
    });
    assert_eq!(r.request().0, 200);

    r.command(Command::SetDailyCap { value: Some(3) });
    let (status, said) = r.request();
    assert_eq!(status, 429);
    assert!(said.contains("daily_cap"), "{said}");
    r.command(Command::SetDailyCap { value: None });
    assert_eq!(r.request().0, 200);
    assert_eq!(r.state().session.spent, 4);
    assert_eq!(r.stub.requests().len(), 4);
}

/// On a fail-stop the kernel's own thread stops every relay. It cannot
/// answer an ask meanwhile, so an ask must not hold the relay's stop up.
#[test]
fn the_kernels_thread_can_stop_a_relay_that_is_asking_it() {
    let r = rig(100);
    let (busy_tx, busy) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let launched = Arc::clone(&r.launched);
    std::thread::scope(|scope| {
        let kernel = scope.spawn(|| {
            r.daemon
                .kernel()
                .drive(Box::new(move |_, _| {
                    busy_tx.send(()).unwrap();
                    wait.recv().unwrap();
                    launched.lock().unwrap().take().unwrap().0.shutdown();
                }))
                .unwrap();
        });
        busy.recv().unwrap();
        let request = scope.spawn(|| r.request());
        // Long enough for the ask to be waiting; if it is not yet, it is
        // refused at once instead, and the test still holds.
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        go.send(()).unwrap();
        kernel.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the stop waited for the ask"
        );
        let (status, said) = request.join().unwrap();
        assert_eq!(status, 503, "{said}");
    });
    assert!(r.stub.requests().is_empty());
    assert_eq!(r.state().session.spent, 0, "an ask given up was counted");
}

/// Section 4.3: a kernel that does not answer in time refuses the request.
/// The ask was never put to it, so nothing is counted. Asks that wait
/// together share the time: none waits for another's to run out first.
#[test]
fn an_ask_the_kernel_does_not_answer_in_time_is_refused_and_not_counted() {
    let r = rig(100);
    let bound = Duration::from_millis(500);
    let host = KernelRelayHost::new(Arc::clone(&r.sink), r.sid(), I1, bound);
    let (go, wait) = mpsc::channel::<()>();
    let (busy_tx, busy) = mpsc::channel();
    std::thread::scope(|scope| {
        let kernel = scope.spawn(|| {
            r.daemon
                .kernel()
                .drive(Box::new(move |_, _| {
                    busy_tx.send(()).unwrap();
                    wait.recv().unwrap();
                }))
                .unwrap();
        });
        busy.recv().unwrap();
        let started = Instant::now();
        let waiting: Vec<_> = (1..=5)
            .map(|id| host.begin(&Ask::request(id, Route::Messages)))
            .collect();
        assert!(started.elapsed() < bound, "taking an ask waited");
        for w in waiting {
            assert_eq!(w(), Decision::Unanswered);
        }
        assert!(started.elapsed() < bound * 2, "{:?}", started.elapsed());
        let answer = host.ask(&Ask::request(6, Route::Messages));
        assert_eq!(answer, Answer::No(NoReason::GateClosed));
        go.send(()).unwrap();
        kernel.join().unwrap();
    });
    assert_eq!(r.state().session.spent, 0);
    assert!(
        r.codes().contains(&"relay_ask_unanswered"),
        "{:?}",
        r.codes()
    );
    // Answered in time, the same host's next ask is counted.
    assert_eq!(host.ask(&Ask::request(7, Route::Messages)), Answer::Yes);
    assert_eq!(r.state().session.spent, 1);
    // Once it is closing, nothing more is asked.
    host.closing();
    assert_eq!(
        host.ask(&Ask::request(8, Route::Messages)),
        Answer::No(NoReason::GateClosed)
    );
    assert_eq!(r.state().session.spent, 1);
}
