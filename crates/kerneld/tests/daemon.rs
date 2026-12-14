//! The daemon end to end: the kernel's log on disk in a temporary data
//! directory, the real clock, the credential store, the transport (over
//! socket pairs) and the event mapping, with the kernel's fake backend in
//! place of a launcher. Brief tests 4 (for a session with no turn) and 8.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mitzo_client_events::{After, Cursor, HubConfig, LoggedEvent};
use mitzo_client_transport::ids::Digest;
use mitzo_client_transport::wire::{
    Admitted, CallerName, Command, CommandParams, CommandResult, Mode, ReadParams, ReadRefusalCode,
    SessionConfig,
};
use mitzo_client_transport::{Client, ClientError, ServerConfig};
use mitzo_journal::FailStop;
use mitzo_kernel::Config;
use mitzo_kernel::fake::{BackendCall, FakeBackend, FakeHandle, FakeRandom, FakeTransport};
use mitzo_kernel::ids::{InstanceNo, OwnerId, ProviderName, SessionId, ToolName};
use mitzo_kernel::policy::ToolSpec;
use mitzo_kernel::ports::{Account, Capabilities, ContainOutcome, HarnessEvent, Manifest};
use mitzo_kernel::record::Digest as KDigest;
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kerneld::credentials::Store;
use mitzo_kerneld::daemon::{Daemon, Diagnostic, Effects, Options, system_clock};

const OWNER: &str = "owner";
const HARNESS: &str = "claude-code";
const ACCOUNT: &str = "acct-a";
const ACCOUNT_KIND: &str = "anthropic-api";
const MODEL: &str = "model-a";
const WAIT: Duration = Duration::from_secs(5);

fn config() -> Config {
    let tools = BTreeMap::from([(ToolName::new("Read"), ToolSpec::NativeRead)]);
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
            ),
        )]),
        accounts: BTreeMap::from([(
            ACCOUNT.to_owned(),
            Account {
                kind: ACCOUNT_KIND.to_owned(),
                expired: false,
            },
        )]),
        services: BTreeMap::new(),
        max_id_draws: 4,
        launch_deadline_ms: 600_000,
        providers: BTreeSet::from([ProviderName::new("mitzo")]),
        provider_deadline_ms: 600_000,
        native_deadline_ms: 600_000,
        cancel_deadline_ms: 600_000,
        approval_expiry_ms: 600_000,
        max_in_flight: 8,
        max_pending_approvals: 4,
        max_steers_per_turn: 3,
        steer_deadline_ms: 600_000,
    }
}

struct Run {
    daemon: Daemon,
    backend: FakeHandle,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
}

fn start(dir: &Path, script: impl FnOnce(&FakeHandle)) -> Run {
    let (backend, handle) = FakeBackend::new();
    script(&handle);
    let diags = Arc::new(Mutex::new(Vec::new()));
    let d = diags.clone();
    let opts = Options {
        data_dir: dir.to_owned(),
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
        diagnostics: Arc::new(move |x| d.lock().unwrap().push(x)),
    };
    let daemon = Daemon::start_unattached(
        opts,
        Box::new(move || {
            let (transport, _) = FakeTransport::new();
            Effects {
                backend: Box::new(backend),
                transport: Box::new(transport),
                random: Box::new(FakeRandom::default()),
            }
        }),
    )
    .expect("starts");
    Run {
        daemon,
        backend: handle,
        diags,
    }
}

impl Run {
    fn connect(&self) -> Client {
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.daemon.server().attach(theirs).unwrap();
        Client::from_stream(ours).unwrap()
    }

    fn owner(&self, secret: &str) -> (Client, u64) {
        let c = self.connect();
        let ok = c.authenticate(CallerName::Owner, secret).unwrap();
        assert_eq!(ok.owner.as_str(), OWNER);
        (c, ok.generation)
    }
}

fn data_dir() -> (tempfile::TempDir, String) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (_, secret) = Store::new(dir.path()).add("owner").unwrap();
    (dir, secret)
}

fn open_cmd(id: &str, generation: u64) -> CommandParams {
    CommandParams {
        id: id.parse().unwrap(),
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
                budget: 100,
                grant_expiry: None,
                write_roots: Some(vec!["/workspace".into()]),
            },
            opened_for: None,
        },
    }
}

fn read_all(c: &Client, after: After) -> Vec<LoggedEvent> {
    let mut out = Vec::new();
    let mut after = after;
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
}

fn types(events: &[LoggedEvent]) -> Vec<String> {
    events
        .iter()
        .map(|e| {
            serde_json::to_value(e).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// Brief test 4, for a session with no turn: a kernel restart keeps the
/// record, the client reads on from its cursor with no gap and no
/// duplicate, nothing is re-run, and the session ends as recovery says.
#[test]
fn a_kernel_restart_keeps_the_record() {
    let (dir, secret) = data_dir();
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    let opened = c.command(&open_cmd("open-1", generation)).unwrap();
    let CommandResult::Admitted { receipt } = opened else {
        panic!("{opened:?}")
    };
    let Admitted::Opened { session } = receipt.admitted else {
        panic!("{receipt:?}")
    };
    // The launch completes: the session is open, with no turn.
    let sid = SessionId(session.0);
    run.daemon
        .kernel()
        .drive(Box::new(move |k, now| {
            k.harness(sid, InstanceNo(1), HarnessEvent::Ready, now)
                .expect("ready");
        }))
        .unwrap();
    let before = read_all(&c, After::Start);
    let t = types(&before);
    assert!(t.contains(&"session.opening".to_owned()), "{t:?}");
    assert!(t.contains(&"session.open".to_owned()), "{t:?}");
    let cursor: Cursor = before.last().unwrap().position.into();

    // The kernel goes away. A stop writes nothing, so from the log's side it
    // is a crash.
    drop(c);
    drop(run);

    let run = start(dir.path(), |_| {});
    let (c, _) = run.owner(&secret);
    // The log is intact: everything before reads the same.
    let again = read_all(&c, After::Start);
    assert_eq!(&again[..before.len()], &before[..]);
    // From the cursor: only what came after, no gap and no duplicate.
    let after = read_all(&c, cursor.into());
    assert_eq!(&again[before.len()..], &after[..]);
    assert!(after.iter().all(|e| Cursor::At(e.position) > cursor));
    let t = types(&after);
    assert_eq!(
        t.first().map(String::as_str),
        Some("kernel.started"),
        "{t:?}"
    );
    // Recovery ended the earlier launch; nothing was launched again.
    assert!(t.contains(&"session.quiesced".to_owned()), "{t:?}");
    let calls = run.backend.calls();
    assert!(calls.contains(&BackendCall::Recover(sid, InstanceNo(1))));
    assert!(!calls.iter().any(|c| matches!(c, BackendCall::Launch(..))));
    assert!(run.diags.lock().unwrap().is_empty(), "{:?}", run.diags);
}

/// Brief test 8: one effect and the original receipt for the same command
/// ID, sent twice, sent again after the connection dropped mid-send, and
/// sent again after a kernel restart.
#[test]
fn once_only_across_drops_and_restarts() {
    let (dir, secret) = data_dir();
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    let first = c.command(&open_cmd("open-8", generation)).unwrap();
    let CommandResult::Admitted { receipt } = first else {
        panic!("{first:?}")
    };
    let again = c.command(&open_cmd("open-8", generation)).unwrap();
    assert_eq!(
        again,
        CommandResult::Duplicate {
            receipt: receipt.clone()
        }
    );

    // Dropped mid-send: half a line, then the connection goes.
    {
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        run.daemon.server().attach(theirs).unwrap();
        let line = format!(
            "{}\n",
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "caller.authenticate",
                "params": {"caller": "owner", "credential": secret}})
        );
        ours.write_all(line.as_bytes()).unwrap();
        let cmd = serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "command",
            "params": serde_json::to_value(open_cmd("open-9", generation)).unwrap()})
        .to_string();
        ours.write_all(&cmd.as_bytes()[..cmd.len() / 2]).unwrap();
    }
    let after_drop = c.command(&open_cmd("open-8", generation)).unwrap();
    assert_eq!(
        after_drop,
        CommandResult::Duplicate {
            receipt: receipt.clone()
        }
    );
    drop(c);
    drop(run);

    // After a restart the same command gets the same receipt.
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    let after_restart = c.command(&open_cmd("open-8", generation)).unwrap();
    assert_eq!(after_restart, CommandResult::Duplicate { receipt });
    // One effect: one session opened by open-8, and none by the half sent.
    let events = read_all(&c, After::Start);
    let openings = types(&events)
        .iter()
        .filter(|t| *t == "session.opening")
        .count();
    assert_eq!(openings, 1);
    let mismatch = c.command(&CommandParams {
        command: Command::SetDailyCap { value: Some(1) },
        ..open_cmd("open-8", generation)
    });
    // Same ID, other payload, other scope check: it is the installation's
    // ID, so refused mismatch.
    match mismatch {
        Err(ClientError::Command(r)) => assert_eq!(r.code.code(), "mismatch"),
        other => panic!("{other:?}"),
    }
}

/// The seat's decision: a step that cannot be mapped stops the events
/// there, reads past it are refused read_failed, a diagnostic names the
/// step, and commands keep running.
///
/// Until the kernel records the marker directory (mitzo-core#66), a
/// session found unavailable at start cannot be mapped, so it serves here
/// as the failing step.
#[test]
fn a_step_that_cannot_be_mapped_fails_closed() {
    let (dir, secret) = data_dir();
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    c.command(&open_cmd("open-1", generation)).unwrap();
    drop(c);
    drop(run);

    let run = start(dir.path(), |h| {
        h.script(|s| s.recover = ContainOutcome::Unavailable("test".into()));
    });
    let (c, generation) = run.owner(&secret);
    match c.read(&ReadParams {
        after: After::Head,
        filter: None,
        limit: None,
    }) {
        Err(ClientError::Read(r)) => assert_eq!(r.code, ReadRefusalCode::ReadFailed),
        other => panic!("{other:?}"),
    }
    let diags = run.diags.lock().unwrap().clone();
    let d = diags
        .iter()
        .find(|d| d.code == "step_not_mapped")
        .expect("a diagnostic");
    assert_eq!(d.stage, "event_map");
    assert!(d.step.is_some());
    // Commands keep running.
    let r = c.command(&CommandParams {
        command: Command::SetDailyCap { value: Some(5) },
        ..open_cmd("cap-1", generation)
    });
    assert!(matches!(r, Ok(CommandResult::Admitted { .. })), "{r:?}");
}

#[test]
fn removing_a_credential_closes_its_connections() {
    let (dir, secret) = data_dir();
    let run = start(dir.path(), |_| {});
    let (c, _) = run.owner(&secret);
    let store = Store::new(dir.path());
    let id = store.list().unwrap()[0].id;
    store.remove(id).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while !c.is_closed() {
        assert!(std::time::Instant::now() < deadline, "still open");
        std::thread::sleep(Duration::from_millis(10));
    }
    let again = run.connect();
    assert!(matches!(
        again.authenticate(CallerName::Owner, &secret),
        Err(ClientError::Caller(_))
    ));
}

#[test]
fn one_kernel_per_data_directory() {
    let (dir, _) = data_dir();
    let _run = start(dir.path(), |_| {});
    let (backend, _) = FakeBackend::new();
    let second = Daemon::start_unattached(
        Options {
            data_dir: dir.path().to_owned(),
            kernel: config(),
            hub: HubConfig::default(),
            server: ServerConfig::default(),
            tick: Duration::from_millis(20),
            credential_poll: Duration::from_millis(40),
            latch: FailStop::isolated(),
            clock: system_clock(),
            diagnostics: Arc::new(|_| {}),
        },
        Box::new(move || {
            let (transport, _) = FakeTransport::new();
            Effects {
                backend: Box::new(backend),
                transport: Box::new(transport),
                random: Box::new(FakeRandom::default()),
            }
        }),
    );
    assert!(matches!(
        second,
        Err(mitzo_kerneld::daemon::DaemonError::Locked)
    ));
}
