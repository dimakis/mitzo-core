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

use mitzo_client_events::{After, CredentialRef, Cursor, Event, HubConfig, LoggedEvent, Position};
use mitzo_client_transport::account::{
    AccountCredential, AddKeyParams, AddKeyRefusal, AddKeyRefusalCode, ApiKeyKind,
    ChangeKeyRefusal, ChangeKeyRefusalCode, ChangeMember, KeyValue, Member, RemoveKeyParams,
    ReplaceKeyParams,
};
use mitzo_client_transport::ids::Digest;
use mitzo_client_transport::state::{
    AccountFileReason, AccountReason, AccountStateName, AccountView, AccountsListResult, AddedBy,
    method as state_method,
};
use mitzo_client_transport::wire::{
    Admitted, CallerName, Command, CommandParams, CommandResult, Mode, ReadParams, ReadRefusalCode,
    SessionConfig, SubscribeParams,
};
use mitzo_client_transport::{Client, ClientError, ServerConfig};
use mitzo_journal::FailStop;
use mitzo_kernel::fake::{BackendCall, FakeBackend, FakeHandle, FakeRandom, FakeTransport};
use mitzo_kernel::ids::{InstanceNo, OwnerId, ProviderName, SessionId, ToolName};
use mitzo_kernel::policy::ToolSpec;
use mitzo_kernel::ports::{Account, Capabilities, Custodian, HarnessEvent, Manifest};
use mitzo_kernel::record::Digest as KDigest;
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Caller, Config};
use mitzo_kerneld::credentials::Store;
use mitzo_kerneld::custodian::FileCustodian;
use mitzo_kerneld::daemon::{Daemon, Diagnostic, Effects, Options, system_clock};

const OWNER: &str = "owner";
const HARNESS: &str = "claude-code";
const ACCOUNT: &str = "acct-a";
const ACCOUNT_KIND: &str = "anthropic-api";
const MODEL: &str = "model-a";
const WAIT: Duration = Duration::from_secs(5);

fn config() -> Config {
    config_with(true)
}

/// `interrupt_stops_tools` off is row T4's stopping cancel.
fn config_with(interrupt_stops_tools: bool) -> Config {
    let tools = BTreeMap::from([(ToolName::new("Read"), ToolSpec::NativeRead)]);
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
                    interrupt_stops_tools,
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
        writes: Default::default(),
    }
}

struct Run {
    daemon: Daemon,
    backend: FakeHandle,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
}

/// The custodian has the configured account enrolled and usable.
fn enrol(handle: &FakeHandle) {
    handle.script(|sc| {
        sc.accounts = BTreeMap::from([(ACCOUNT.to_owned(), Account::usable(ACCOUNT_KIND))]);
    });
}

fn start(dir: &Path, script: impl FnOnce(&FakeHandle)) -> Run {
    start_with(dir, config(), script)
}

fn start_with(dir: &Path, kernel: Config, script: impl FnOnce(&FakeHandle)) -> Run {
    start_polling(dir, kernel, Duration::from_millis(40), script)
}

fn start_polling(
    dir: &Path,
    kernel: Config,
    credential_poll: Duration,
    script: impl FnOnce(&FakeHandle),
) -> Run {
    start_asking(dir, kernel, credential_poll, script, |h| {
        Box::new(h.custodian())
    })
}

/// As [`start_polling`], with the custodian `custodian` makes.
fn start_asking(
    dir: &Path,
    kernel: Config,
    credential_poll: Duration,
    script: impl FnOnce(&FakeHandle),
    custodian: impl FnOnce(&FakeHandle) -> Box<dyn Custodian + Send>,
) -> Run {
    let (backend, handle) = FakeBackend::new();
    enrol(&handle);
    script(&handle);
    let custodian = custodian(&handle);
    let diags = Arc::new(Mutex::new(Vec::new()));
    let d = diags.clone();
    let opts = Options {
        data_dir: dir.to_owned(),
        kernel,
        hub: HubConfig::default(),
        server: ServerConfig {
            poll: Duration::from_millis(20),
            ..ServerConfig::default()
        },
        tick: Duration::from_millis(20),
        credential_poll,
        latch: FailStop::isolated(),
        clock: system_clock(),
        diagnostics: Arc::new(move |x| d.lock().unwrap().push(x)),
    };
    let daemon = Daemon::start_unattached(
        opts,
        Box::new(move |_kernel| {
            let (transport, _) = FakeTransport::new();
            Effects {
                backend: Box::new(backend),
                transport: Box::new(transport),
                random: Box::new(FakeRandom::default()),
                custodian,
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
            serves: Vec::new(),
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
/// The failing step: a command admitted by the kernel directly (not over
/// the wire, which checks the form) with an ID the client events' general
/// form refuses. Its step's events would carry that ID (rule
/// `EV-command-id`), so the step cannot be shown. It is written in the
/// first run; the second start replays it to the mapper before it returns,
/// so the failure is in place before the client reads.
#[test]
fn a_step_that_cannot_be_mapped_fails_closed() {
    const BAD_ID: &str = "not a wire id";
    let (dir, secret) = data_dir();
    let run = start(dir.path(), |_| {});
    let (tx, rx) = std::sync::mpsc::channel();
    run.daemon
        .kernel()
        .drive(Box::new(move |k, now| {
            let raw = serde_json::to_vec(&serde_json::json!({
                "id": BAD_ID, "owner": OWNER, "generation": k.generation(),
                "command": {"method": "budget.set_cap", "value": 7},
            }))
            .expect("encodes");
            let _unheard = tx.send(format!("{:?}", k.command(&Caller::Owner, &raw, now)));
        }))
        .unwrap();
    let admitted = rx.recv().unwrap();
    assert!(admitted.starts_with("Ok(Admitted("), "{admitted}");
    drop(run);

    let run = start(dir.path(), |_| {});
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
    assert!(d.detail.contains("budget.cap"), "{}", d.detail);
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

/// A credential added, used and removed between two of the watch's polls
/// still has its connections closed: the watch compares what connections
/// authenticated with against what is valid, not two polls of the store.
#[test]
fn a_credential_removed_within_one_poll_still_closes_its_connections() {
    let (dir, _) = data_dir();
    let run = start_polling(dir.path(), config(), Duration::from_millis(500), |_| {});
    let store = Store::new(dir.path());
    let (id, secret) = store.add("owner").unwrap();
    let (c, _) = run.owner(&secret);
    store.remove(id).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while !c.is_closed() {
        assert!(std::time::Instant::now() < deadline, "still open");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A receipt is returned only once its step's events can be read: the
/// head a client reads right after the receipt includes the step.
#[test]
fn a_commands_events_are_readable_when_its_receipt_returns() {
    let (dir, secret) = data_dir();
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    for n in 0..50 {
        let r = c
            .command(&CommandParams {
                command: Command::SetDailyCap { value: Some(n + 1) },
                ..open_cmd(&format!("cap-{n}"), generation)
            })
            .unwrap();
        let CommandResult::Admitted { receipt } = r else {
            panic!("{r:?}")
        };
        let page = c
            .read(&ReadParams {
                after: After::Head,
                filter: None,
                limit: None,
            })
            .unwrap();
        let Cursor::At(head) = page.head else {
            panic!("no head after a receipt")
        };
        assert!(head.seq >= receipt.step, "{head} before {}", receipt.step);
    }
    // The same for a drive (a backend's or a harness's report): when it
    // returns, the steps it wrote can be read.
    for n in 0..50 {
        let (tx, rx) = std::sync::mpsc::channel();
        run.daemon
            .kernel()
            .drive(Box::new(move |k, now| {
                let raw = serde_json::to_vec(&serde_json::json!({
                    "id": format!("drive-{n}"), "owner": OWNER, "generation": k.generation(),
                    "command": {"method": "budget.set_cap", "value": 100 + n},
                }))
                .expect("encodes");
                let step = match k.command(&Caller::Owner, &raw, now) {
                    Ok(mitzo_kernel::Answer::Admitted(r)) => Some(r.at.0),
                    _ => None,
                };
                let _unheard = tx.send(step);
            }))
            .unwrap();
        let step = rx.recv().unwrap().expect("admitted");
        let page = c
            .read(&ReadParams {
                after: After::Head,
                filter: None,
                limit: None,
            })
            .unwrap();
        let Cursor::At(head) = page.head else {
            panic!("no head after a drive")
        };
        assert!(head.seq >= step, "{head} before {step}");
    }
}

/// Deadlines apply on time while requests keep arriving faster than the
/// tick: here a launch that never reports ready, under steady traffic.
#[test]
fn deadlines_apply_under_steady_traffic() {
    let (dir, secret) = data_dir();
    let mut cfg = config();
    cfg.launch_deadline_ms = 100;
    let run = start_with(dir.path(), cfg, |_| {});
    let (c, generation) = run.owner(&secret);
    let opened = c.command(&open_cmd("open-1", generation)).unwrap();
    let CommandResult::Admitted { receipt } = opened else {
        panic!("{opened:?}")
    };
    let Admitted::Opened { session } = receipt.admitted else {
        panic!("{receipt:?}")
    };
    let sid = SessionId(session.0);
    // A request every 5 ms, four times as often as the 20 ms tick.
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let (tx, rx) = std::sync::mpsc::channel();
        run.daemon
            .kernel()
            .drive(Box::new(move |k, _| {
                let _unheard = tx.send(k.state().sessions[&sid].state.clone());
            }))
            .unwrap();
        if rx.recv().unwrap() != SessionState::Opening {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the launch deadline was never applied"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn one_kernel_per_data_directory() {
    let (dir, _) = data_dir();
    let _run = start(dir.path(), |_| {});
    let (backend, handle) = FakeBackend::new();
    let custodian = handle.custodian();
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
        Box::new(move |_kernel| {
            let (transport, _) = FakeTransport::new();
            Effects {
                backend: Box::new(backend),
                transport: Box::new(transport),
                random: Box::new(FakeRandom::default()),
                custodian: Box::new(custodian),
            }
        }),
    );
    assert!(matches!(
        second,
        Err(mitzo_kerneld::daemon::DaemonError::Locked)
    ));
}

fn fake_effects() -> mitzo_kerneld::daemon::EffectsFactory {
    let (backend, handle) = FakeBackend::new();
    enrol(&handle);
    let custodian = handle.custodian();
    Box::new(move |_kernel| {
        let (transport, _) = FakeTransport::new();
        Effects {
            backend: Box::new(backend),
            transport: Box::new(transport),
            random: Box::new(FakeRandom::default()),
            custodian: Box::new(custodian),
        }
    })
}

fn now() -> u64 {
    (system_clock())()
}

/// The seat's decision: rotation is the owner's local `store rotate`, run
/// with the daemon stopped, never on the client wire.
#[test]
fn store_rotate_is_local_and_needs_the_daemon_stopped() {
    use mitzo_kerneld::admin::{RotateError, Rotated, rotate};

    let (dir, secret) = data_dir();
    // A log with a session that is still open: the kernel refuses.
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    c.command(&open_cmd("open-1", generation)).unwrap();

    // While the daemon holds the directory, nothing is done.
    match rotate(
        dir.path(),
        config(),
        fake_effects(),
        FailStop::isolated(),
        now(),
    ) {
        Err(RotateError::Running) => {}
        other => panic!("{other:?}"),
    }
    drop(c);
    drop(run);

    match rotate(
        dir.path(),
        config(),
        fake_effects(),
        FailStop::isolated(),
        now(),
    ) {
        Err(RotateError::Refused(_)) => {}
        other => panic!("a rotation with a session not closed: {other:?}"),
    }

    // An empty log rotates to a new generation, and the daemon starts on it.
    let (empty, secret) = data_dir();
    let (before, old_head) = {
        let run = start(empty.path(), |_| {});
        let (c, g) = run.owner(&secret);
        let head = c
            .read(&ReadParams {
                after: After::Head,
                filter: None,
                limit: None,
            })
            .unwrap()
            .head;
        (g, head)
    };
    let Cursor::At(old_head) = old_head else {
        panic!("an empty log after a start")
    };
    let Rotated::To(after) = rotate(
        empty.path(),
        config(),
        fake_effects(),
        FailStop::isolated(),
        now(),
    )
    .unwrap() else {
        panic!("no rotation")
    };
    assert!(after > before, "{after} after {before}");
    let run = start(empty.path(), |_| {});
    let (c, g) = run.owner(&secret);
    assert_eq!(g, after);

    // Decision B: the current generation only. Its first event is the
    // rotation.
    let current = read_all(&c, After::Start);
    assert_eq!(
        types(&current).first().map(String::as_str),
        Some("store.rotated")
    );
    let rotated = current[0].position;
    assert!(rotated > old_head);

    // Decision E3, through the seam's first_cursor: the old generation's
    // events are not held, so the earliest cursor served is the fallback
    // just before `store.rotated`, after every event of the old
    // generation's last step. From it the read goes on, with store.rotated
    // first.
    let first_cursor = Position::new(rotated.seq - 1, u32::MAX);
    assert!(old_head < first_cursor);
    let page = c
        .read(&ReadParams {
            after: Cursor::At(first_cursor).into(),
            filter: None,
            limit: None,
        })
        .unwrap();
    assert_eq!(
        types(&page.events).first().map(String::as_str),
        Some("store.rotated")
    );

    // An earlier cursor is refused history_rotated with that first cursor,
    // for a read and a subscription, rather than resumed at the rotation
    // with the rest of the old generation skipped unseen.
    let check = |r: Result<(), ClientError>| match r {
        Err(ClientError::Read(r)) => {
            assert_eq!(r.code, ReadRefusalCode::HistoryRotated);
            assert_eq!(r.first_cursor, Some(first_cursor));
        }
        other => panic!("an earlier generation's cursor: {other:?}"),
    };
    check(
        c.read(&ReadParams {
            after: Cursor::At(old_head).into(),
            filter: None,
            limit: None,
        })
        .map(|_| ()),
    );
    check(
        c.subscribe(&SubscribeParams {
            after: Cursor::At(old_head).into(),
            filter: None,
        })
        .map(|_| ()),
    );
}

/// `store rotate` builds its configuration from `kerneld.json` without
/// admitting a manifest (the launcher's manifest joins only in `serve`), so
/// a configured per-tool approval expiry would name a tool no admitted
/// manifest has. Rotation creates no approvals, so the kernel must start
/// and the rotation must be done, not refused as a configuration error.
#[test]
fn store_rotate_ignores_a_per_tool_approval_expiry() {
    use mitzo_kerneld::admin::{Rotated, rotate};

    // The `store rotate` shape: the daemon ran with its own configuration,
    // and the owner's rotate path builds one from `kerneld.json` that names
    // a tool while admitting no manifest. Without the fix the kernel's
    // start-time check refuses this as a configuration error.
    let (dir, _secret) = data_dir();
    {
        let run = start(dir.path(), |_| {});
        drop(run);
    }
    let mut cfg = config();
    cfg.manifests.clear();
    cfg.approval_expiry_by_tool
        .insert(ToolName::new("Bash"), 30_000);
    let Rotated::To(after) =
        rotate(dir.path(), cfg, fake_effects(), FailStop::isolated(), now()).unwrap()
    else {
        panic!("no rotation");
    };
    assert!(after >= 1);

    // A rotation is not refused either when the per-tool value is valid for
    // the admitted manifest, as `serve` would see it.
    let (empty, _secret) = data_dir();
    let mut cfg = config();
    cfg.approval_expiry_by_tool
        .insert(ToolName::new("Read"), 30_000);
    {
        let run = start_with(empty.path(), cfg.clone(), |_| {});
        drop(run);
    }
    let Rotated::To(after) = rotate(
        empty.path(),
        cfg,
        fake_effects(),
        FailStop::isolated(),
        now(),
    )
    .unwrap() else {
        panic!("no rotation");
    };
    assert!(after >= 1);
}

/// The kernel's view of `label`, read on its thread.
fn view(daemon: &Daemon, label: &str) -> Option<Account> {
    let (tx, rx) = std::sync::mpsc::channel();
    let label = label.to_owned();
    daemon
        .kernel()
        .drive(Box::new(move |k, _now| {
            let _sent = tx.send(k.accounts().get(&label).cloned());
        }))
        .expect("the kernel runs");
    rx.recv().expect("an answer")
}

/// Waits until the kernel's view of `label` satisfies `ok`.
fn view_becomes(daemon: &Daemon, label: &str, ok: impl Fn(Option<&Account>) -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let now = view(daemon, label);
        if ok(now.as_ref()) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "view of {label}: {now:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// R6: an enrolment and a removal at the Mac, while the daemon runs,
/// refresh the kernel's view of that label through the file custodian.
#[test]
fn the_view_follows_enrolments_made_while_the_daemon_runs() {
    use mitzo_kernel::ports::{AccountState, AddedBy as KernelAddedBy};
    use mitzo_kerneld::custodian::{AccountStore, Enrolment, Replacement};

    let (dir, _secret) = data_dir();
    let store = AccountStore::new(dir.path());
    let enrolment = |expiry_ms| Enrolment {
        kind: "anthropic-api-key".into(),
        models: BTreeSet::new(),
        expiry_ms,
        value: KeyValue::new("mitzo-daemon-test-credential-value"),
    };
    // Enrolled before the start: the kernel's start reads it.
    store.enrol("early", &enrolment(None), 1).unwrap();
    let mut kernel = config();
    kernel.accounts = BTreeSet::from(["early".to_owned()]);
    let data = dir.path().to_owned();
    let (backend, _handle) = FakeBackend::new();
    let daemon = Daemon::start_unattached(
        Options {
            data_dir: dir.path().to_owned(),
            kernel,
            hub: HubConfig::default(),
            server: ServerConfig::default(),
            tick: Duration::from_millis(20),
            credential_poll: Duration::from_millis(40),
            latch: FailStop::isolated(),
            clock: system_clock(),
            diagnostics: Arc::new(|_| {}),
        },
        Box::new(move |_kernel| {
            let (transport, _) = FakeTransport::new();
            Effects {
                backend: Box::new(backend),
                transport: Box::new(transport),
                random: Box::new(FakeRandom::default()),
                custodian: Box::new(FileCustodian::system(&data)),
            }
        }),
    )
    .expect("starts");
    view_becomes(&daemon, "early", |a| {
        a.is_some_and(|a| a.state == AccountState::Usable)
    });

    // Enrolled while it runs: the first poll after it refreshes the view.
    assert_eq!(view(&daemon, "late"), None);
    store.enrol("late", &enrolment(None), 1).unwrap();
    view_becomes(&daemon, "late", |a| {
        a.is_some_and(|a| a.kind == "anthropic-api-key" && a.state == AccountState::Usable)
    });

    // Replaced by one with a past expiry: the changed file is seen. The
    // check a launch makes would refuse it now, so it is made as of then.
    let there = view(&daemon, "late").unwrap().credential;
    let short = Replacement {
        models: None,
        expiry_ms: Some(70_000),
        value: KeyValue::new("mitzo-daemon-test-credential-value"),
    };
    let there = store
        .replace("late", there, short, 1, KernelAddedBy::Mac)
        .unwrap();
    view_becomes(&daemon, "late", |a| {
        a.is_some_and(|a| a.state == AccountState::Expired)
    });

    // Removed: the view says not enrolled, never keeps the old entry.
    store.remove("late", there, KernelAddedBy::Mac).unwrap();
    view_becomes(&daemon, "late", |a| {
        a.is_some_and(|a| a.state == AccountState::NotEnrolled)
    });
}

// ---- Adding an API key from a client (revision 24, `ENROL-key`) --------------

const KEY: &str = "sk-ant-api03-mitzo-daemon-test-key-0001";
const KEY_KIND: &str = "anthropic-api-key";

fn add(label: &str, value: &str) -> AddKeyParams {
    AddKeyParams {
        label: label.into(),
        kind: ApiKeyKind::Anthropic,
        models: None,
        value: KeyValue::new(value),
    }
}

fn accounts(c: &Client) -> AccountsListResult {
    c.state(state_method::ACCOUNTS_LIST, &serde_json::json!({}))
        .unwrap()
}

/// A daemon whose custodian is the one it ships with, whose manifest takes
/// an Anthropic API key, and which never polls the account files: what the
/// kernel learns of a key, it learns from the call.
fn start_with_accounts(dir: &Path) -> Run {
    start_with_accounts_polling(dir, Duration::from_secs(3_600))
}

/// The same, which looks at the account files every `poll`.
fn start_with_accounts_polling(dir: &Path, poll: Duration) -> Run {
    let mut kernel = config();
    let old = &kernel.manifests[HARNESS];
    let manifest = Manifest::new(
        KDigest::of(b"manifest"),
        BTreeMap::from([(KEY_KIND.to_owned(), BTreeSet::from([MODEL.to_owned()]))]),
        old.capabilities(),
        old.tools().clone(),
        600_000,
    );
    kernel.manifests.insert(HARNESS.to_owned(), manifest);
    kernel.accounts.clear();
    let data = dir.to_owned();
    start_asking(
        dir,
        kernel,
        poll,
        |_| {},
        move |_| Box::new(FileCustodian::system(&data)),
    )
}

/// Every file under `dir`, with what is in it.
fn contents(dir: &Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            out.extend(contents(&e.path()));
        } else if e.file_type().unwrap().is_file() {
            out.insert(e.path(), std::fs::read(e.path()).unwrap());
        }
    }
    out
}

/// The owner adds a key and opens a session with it, with no restart. It is
/// in one file and nowhere else, and adding it writes nothing in the log.
#[test]
fn a_key_added_by_the_owner_is_used_by_the_next_session() {
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, generation) = run.owner(&secret);
    let open = |id: &str| {
        let mut p = open_cmd(id, generation);
        if let Command::SessionOpen { config, .. } = &mut p.command {
            config.account = "phone".into();
        }
        c.command(&p)
    };
    match open("before") {
        Err(ClientError::Command(r)) => assert_eq!(r.code.code(), "account_missing"),
        other => panic!("{other:?}"),
    }
    let journal = contents(&dir.path().join("journal"));
    let events = read_all(&c, After::Start);

    let before = now();
    let added = c.add_key(&add("phone", KEY)).unwrap();
    assert!(added.ready);
    assert_eq!(contents(&dir.path().join("journal")), journal);
    assert_eq!(read_all(&c, After::Start), events);

    let l = accounts(&c);
    assert!(l.refreshed);
    assert_eq!(l.accounts.len(), 1);
    let a = &l.accounts[0];
    assert_eq!(
        (a.label.as_str(), a.kind.as_deref()),
        ("phone", Some(KEY_KIND))
    );
    assert_eq!(a.state, AccountStateName::Usable);
    assert_eq!(a.added_by, Some(AddedBy::Client));
    assert!((before..=now()).contains(&a.added_at.unwrap()));
    let held = added.credential.map(|id| CredentialRef::Id(id).into());
    assert_eq!(a.credential, held);
    assert!(added.credential.is_some());

    // A second one is refused, and the first stays.
    match c.add_key(&add("phone", "sk-ant-api03-mitzo-daemon-test-key-0002")) {
        Err(ClientError::AddKey(r)) => assert_eq!(r.code, AddKeyRefusalCode::LabelInUse),
        other => panic!("{other:?}"),
    }
    assert!(matches!(open("after"), Ok(CommandResult::Admitted { .. })));

    let holds: Vec<_> = contents(dir.path())
        .into_iter()
        .filter(|(_, b)| b.windows(KEY.len()).any(|w| w == KEY.as_bytes()))
        .map(|(p, _)| p)
        .collect();
    assert_eq!(holds, vec![dir.path().join("accounts").join("phone.json")]);
    let said = format!("{:?} {:?}", run.diags.lock().unwrap(), accounts(&c));
    assert!(!said.contains(KEY), "{said}");
}

/// A value whose known prefix contradicts its kind is refused, as is
/// everyone but the owner, and nothing is saved.
#[test]
fn a_key_that_contradicts_its_kind_or_is_not_the_owners_is_refused() {
    let (dir, secret) = data_dir();
    let (_, service) = Store::new(dir.path()).add("service:flows").unwrap();
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    let mut wrong = add("phone", KEY);
    wrong.kind = ApiKeyKind::OpenAi;
    match c.add_key(&wrong) {
        Err(ClientError::AddKey(r)) => {
            assert_eq!(r, AddKeyRefusal::invalid(Some(Member::Value)));
        }
        other => panic!("{other:?}"),
    }
    let s = run.connect();
    s.authenticate("service:flows".parse().unwrap(), &service)
        .unwrap();
    match s.add_key(&add("phone", KEY)) {
        Err(ClientError::AddKey(r)) => assert_eq!(r.code, AddKeyRefusalCode::Forbidden),
        other => panic!("{other:?}"),
    }
    assert!(accounts(&c).accounts.is_empty());
}

/// The write decides the answer. A key that is saved and that the kernel
/// could not look up is `ready: false`, never a refusal, and the first
/// accounts read that is answered makes it usable.
#[test]
fn a_saved_key_the_kernel_cannot_look_up_is_usable_from_the_next_read() {
    let (dir, secret) = data_dir();
    let run = start_polling(dir.path(), config(), Duration::from_secs(3_600), |_| {});
    run.backend.script(|sc| sc.status_fails = true);
    let (c, _) = run.owner(&secret);
    assert!(!c.add_key(&add("phone", KEY)).unwrap().ready);
    assert!(dir.path().join("accounts").join("phone.json").exists());
    let l = accounts(&c);
    assert!(!l.refreshed);
    let a = l.accounts.iter().find(|a| a.label == "phone").unwrap();
    let why = AccountFileReason::ReadFailed;
    assert_eq!(a.reason, Some(AccountReason::File(why)));
    // The kernel says which account it could not look up, and no more.
    {
        let diags = run.diags.lock().unwrap();
        let said = format!("{diags:?}");
        assert!(
            diags
                .iter()
                .any(|d| d.code == "custodian_unavailable" && d.detail.contains("phone")),
            "{said}"
        );
        assert!(!said.contains(KEY), "{said}");
    }

    run.backend.script(|sc| {
        sc.status_fails = false;
        sc.accounts
            .insert("phone".into(), Account::usable(KEY_KIND));
    });
    let l = accounts(&c);
    assert!(l.refreshed);
    let a = l.accounts.iter().find(|a| a.label == "phone").unwrap();
    assert_eq!(a.state, AccountStateName::Usable);
}

/// The store says that it wrote nothing: `store_failed`, with a diagnostic
/// that has none of the params, and the next try works.
#[test]
fn a_store_that_cannot_be_written_says_that_nothing_was_saved() {
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    let accounts_dir = dir.path().join("accounts");
    std::fs::remove_dir(&accounts_dir).unwrap();
    std::fs::write(&accounts_dir, "").unwrap();
    match c.add_key(&add("a-label-of-mine", KEY)) {
        Err(ClientError::AddKey(r)) => {
            assert_eq!(r, AddKeyRefusal::bare(AddKeyRefusalCode::StoreFailed));
        }
        other => panic!("{other:?}"),
    }
    {
        let diags = run.diags.lock().unwrap();
        let d = diags
            .iter()
            .find(|d| d.stage == "add_key")
            .expect("reported");
        assert_eq!(d.code, "store_failed");
        let said = format!("{diags:?}");
        assert!(
            !said.contains(KEY) && !said.contains("a-label-of-mine"),
            "{said}"
        );
    }
    std::fs::remove_file(&accounts_dir).unwrap();
    assert!(c.add_key(&add("a-label-of-mine", KEY)).unwrap().ready);
}

/// A crash can leave a key in a file that was still being written. The next
/// start removes it, and it was never an account.
#[test]
fn a_start_removes_an_unfinished_account_file() {
    let (dir, secret) = data_dir();
    let accounts_dir = dir.path().join("accounts");
    std::fs::create_dir(&accounts_dir).unwrap();
    let left = accounts_dir.join(".phone.json.new");
    std::fs::write(&left, KEY).unwrap();
    let run = start_with_accounts(dir.path());
    assert!(!left.exists());
    let (c, _) = run.owner(&secret);
    assert!(accounts(&c).accounts.is_empty());
}

// ---- Replacing and removing one (revision 26, `ENROL-change`) ----------------

const NEW_KEY: &str = "sk-ant-api03-mitzo-daemon-test-key-0002";

fn replace(credential: CredentialRef, value: &str) -> ReplaceKeyParams {
    ReplaceKeyParams {
        label: "phone".into(),
        credential,
        models: None,
        value: KeyValue::new(value),
    }
}

fn remove(credential: impl Into<AccountCredential>) -> RemoveKeyParams {
    RemoveKeyParams {
        label: "phone".into(),
        credential: credential.into(),
    }
}

/// Adds the key as `phone`, and returns its credential.
fn added(c: &Client) -> CredentialRef {
    let r = c.add_key(&add("phone", KEY)).unwrap();
    CredentialRef::Id(r.credential.unwrap())
}

fn change_refused<T: std::fmt::Debug>(r: Result<T, ClientError>) -> ChangeKeyRefusal {
    match r {
        Err(ClientError::ChangeKey(r)) => r,
        other => panic!("{other:?}"),
    }
}

/// Opens a session on `phone`, and says its launch is ready.
fn open_on_phone(run: &Run, c: &Client, generation: u64, id: &str) -> SessionId {
    let mut p = open_cmd(id, generation);
    if let Command::SessionOpen { config, .. } = &mut p.command {
        config.account = "phone".into();
    }
    let r = c.command(&p).unwrap();
    let CommandResult::Admitted { receipt } = r else {
        panic!("{r:?}")
    };
    let Admitted::Opened { session } = receipt.admitted else {
        panic!("{receipt:?}")
    };
    let sid = SessionId(session.0);
    on_kernel(run, move |k, now| {
        k.harness(sid, InstanceNo(1), HarnessEvent::Ready, now)
            .expect("ready");
    });
    sid
}

/// Runs `f` on the kernel's thread, and waits for it.
fn on_kernel<T: Send + 'static>(
    run: &Run,
    f: impl FnOnce(&mut mitzo_kernel::Kernel<mitzo_journal::FileStorage>, u64) -> T + Send + 'static,
) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    run.daemon
        .kernel()
        .drive(Box::new(move |k, now| {
            let _unheard = tx.send(f(k, now));
        }))
        .unwrap();
    rx.recv().unwrap()
}

fn state_of(run: &Run, sid: SessionId) -> (SessionState, InstanceNo) {
    on_kernel(run, move |k, _| {
        let s = &k.state().sessions[&sid];
        (s.state.clone(), s.instance)
    })
}

/// Restarts the session's agent, whose first instance ends contained, and
/// submits a turn, which launches the next one. The submit's answer.
fn relaunch(
    run: &Run,
    c: &Client,
    generation: u64,
    sid: SessionId,
) -> Result<CommandResult, ClientError> {
    let session = sid.0.to_string();
    let restart =
        serde_json::json!({"method": "session.restart", "session": session, "instance": 1});
    send(c, generation, "restart-1", restart).unwrap();
    on_kernel(run, move |k, now| {
        k.containment_returned(
            sid,
            InstanceNo(1),
            mitzo_kernel::ports::ContainOutcome::Quiesced,
            now,
        )
        .expect("quiesced");
    });
    submit(run, c, generation, sid, "submit-1")
}

/// Submits a turn to a session whose agent has stopped.
fn submit(
    run: &Run,
    c: &Client,
    generation: u64,
    sid: SessionId,
    id: &str,
) -> Result<CommandResult, ClientError> {
    let expect = on_kernel(run, move |k, _| k.state().sessions[&sid].revision.0);
    let command = serde_json::json!({"method": "turn.submit", "session": sid.0.to_string(),
        "expect": expect, "prompt": "go on"});
    send(c, generation, id, command)
}

fn send(
    c: &Client,
    generation: u64,
    id: &str,
    command: serde_json::Value,
) -> Result<CommandResult, ClientError> {
    c.command(&CommandParams {
        id: id.parse().unwrap(),
        owner: OWNER.parse().unwrap(),
        generation,
        command: serde_json::from_value(command).unwrap(),
    })
}

/// Whether a launch ended because its credential could not be issued.
fn credential_was_unavailable(c: &Client) -> bool {
    read_all(c, After::Start).into_iter().any(|e| {
        let v = serde_json::to_value(&e).unwrap();
        v["type"] == "session.stopping" && v["data"]["cause"] == "credential_unavailable"
    })
}

/// What each launch was given: the credential and its value.
fn launched_with(run: &Run) -> Vec<(CredentialRef, String)> {
    run.backend
        .handed()
        .iter()
        .map(|(_, _, blocks)| {
            assert_eq!(blocks.len(), 1);
            let credential = blocks[0].credential.to_string();
            (
                CredentialRef::new(&credential).unwrap(),
                blocks[0].value.expose().to_owned(),
            )
        })
        .collect()
}

/// The credentials the client's events name, in order.
fn issued(c: &Client) -> Vec<CredentialRef> {
    read_all(c, After::Start)
        .into_iter()
        .filter_map(|e| match e.event {
            Event::RelayCredentialIssued(d) => Some(d.credential.expect("named")),
            _ => None,
        })
        .collect()
}

/// The files under `dir` that hold `value`.
fn holding(dir: &Path, value: &str) -> Vec<std::path::PathBuf> {
    contents(dir)
        .into_iter()
        .filter(|(_, b)| b.windows(value.len()).any(|w| w == value.as_bytes()))
        .map(|(p, _)| p)
        .collect()
}

/// `ENROL-in-use`: a running chat keeps the key it was launched with, and
/// its next launch uses the new one. The change writes nothing in the log,
/// the old value is gone, and the new one is in one file and nowhere else.
#[test]
fn a_replaced_key_is_used_from_the_next_launch() {
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, generation) = run.owner(&secret);
    let old = added(&c);
    let sid = open_on_phone(&run, &c, generation, "open-1");
    let journal = contents(&dir.path().join("journal"));

    let before = now();
    let new = CredentialRef::Id(c.replace_key(&replace(old, NEW_KEY)).unwrap().credential);
    assert_ne!(new, old);
    assert_eq!(contents(&dir.path().join("journal")), journal);
    assert_eq!(state_of(&run, sid), (SessionState::Open, InstanceNo(1)));
    assert_eq!(launched_with(&run), [(old, KEY.to_owned())]);
    let a = accounts(&c).accounts.remove(0);
    assert_eq!(
        (a.credential, a.state),
        (Some(new.into()), AccountStateName::Usable)
    );
    assert_eq!(a.added_by, Some(AddedBy::Client));
    assert!((before..=now()).contains(&a.added_at.unwrap()));

    relaunch(&run, &c, generation, sid).unwrap();
    assert_eq!(state_of(&run, sid).1, InstanceNo(2));
    assert_eq!(
        launched_with(&run),
        [(old, KEY.to_owned()), (new, NEW_KEY.to_owned())]
    );
    assert_eq!(issued(&c), [old, new]);

    // Repeated, or late: refused, and nothing changes.
    let file = dir.path().join("accounts").join("phone.json");
    let held = std::fs::read(&file).unwrap();
    for named in [old, CredentialRef::None] {
        let stale = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Stale);
        assert_eq!(change_refused(c.replace_key(&replace(named, KEY))), stale);
        assert_eq!(change_refused(c.remove_key(&remove(named))), stale);
    }
    let word = change_refused(c.remove_key(&remove(AccountCredential::Unreadable)));
    assert_eq!(word, ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Stale));
    assert_eq!(std::fs::read(&file).unwrap(), held);

    assert_eq!(holding(dir.path(), KEY), Vec::<std::path::PathBuf>::new());
    assert_eq!(holding(dir.path(), NEW_KEY), [file]);
    let said = format!(
        "{:?} {:?} {:?}",
        run.diags.lock().unwrap(),
        accounts(&c),
        read_all(&c, After::Start)
    );
    assert!(!said.contains(KEY) && !said.contains(NEW_KEY), "{said}");
}

/// After a removal a running chat goes on, nothing is launched with the key
/// again, and a new open is refused. A key added under the same label is
/// another credential.
#[test]
fn a_removed_key_launches_nothing_more() {
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, generation) = run.owner(&secret);
    let old = added(&c);
    let sid = open_on_phone(&run, &c, generation, "open-1");
    c.remove_key(&remove(old)).unwrap();
    assert_eq!(holding(dir.path(), KEY), Vec::<std::path::PathBuf>::new());
    assert_eq!(state_of(&run, sid), (SessionState::Open, InstanceNo(1)));
    assert!(
        accounts(&c)
            .accounts
            .iter()
            .all(|a| a.state == AccountStateName::NotEnrolled)
    );
    let mut open = open_cmd("open-2", generation);
    if let Command::SessionOpen { config, .. } = &mut open.command {
        config.account = "phone".into();
    }
    match c.command(&open) {
        Err(ClientError::Command(r)) => assert_eq!(r.code.code(), "account_missing"),
        other => panic!("{other:?}"),
    }

    // The kernel's view has the removal, so the submit is refused before a
    // launch. A launch that finds the account gone is the next test's.
    match relaunch(&run, &c, generation, sid) {
        Err(ClientError::Command(r)) => assert_eq!(r.code.code(), "account_missing"),
        other => panic!("{other:?}"),
    }
    assert_eq!(launched_with(&run).len(), 1, "nothing reached a relay");
    assert_eq!(state_of(&run, sid).0, SessionState::Quiesced);

    let missing = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::AccountMissing);
    assert_eq!(change_refused(c.remove_key(&remove(old))), missing);
    assert_eq!(
        change_refused(c.replace_key(&replace(old, NEW_KEY))),
        missing
    );
    let again = added(&c);
    assert_ne!(again, old);
    let stale = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Stale);
    assert_eq!(change_refused(c.remove_key(&remove(old))), stale);
    assert_eq!(change_refused(c.replace_key(&replace(old, NEW_KEY))), stale);
}

/// The launch takes its key from the custodian, not from the kernel's view:
/// a change at the Mac that the view does not have yet is never passed over.
#[test]
fn a_launch_never_uses_a_credential_changed_before_its_issue() {
    use mitzo_kernel::ports::AddedBy as By;
    use mitzo_kerneld::custodian::{AccountStore, Replacement};
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, generation) = run.owner(&secret);
    let old = added(&c);
    let store = AccountStore::new(dir.path());
    let new = Replacement {
        models: None,
        expiry_ms: None,
        value: KeyValue::new(NEW_KEY),
    };
    let new = store
        .replace(
            "phone",
            old.to_string().parse().unwrap(),
            new,
            now(),
            By::Mac,
        )
        .unwrap();
    let sid = open_on_phone(&run, &c, generation, "open-1");
    let new_ref = CredentialRef::new(&new.to_string()).unwrap();
    assert_eq!(launched_with(&run), [(new_ref, NEW_KEY.to_owned())]);
    // The device still names the one it was shown.
    let r = change_refused(c.replace_key(&replace(old, KEY)));
    assert_eq!(r.code, ChangeKeyRefusalCode::Stale);

    // Removed at the Mac: the running chat's next launch fails, and so does
    // a new chat's, before anything reaches a relay.
    store.remove("phone", new, By::Mac).unwrap();
    assert!(!credential_was_unavailable(&c));
    relaunch(&run, &c, generation, sid).unwrap();
    assert!(credential_was_unavailable(&c));
    assert_eq!(state_of(&run, sid).1, InstanceNo(2));
    assert_eq!(launched_with(&run).len(), 1, "nothing reached a relay");
}

/// Only the owner changes a key, only an API key is changed from a device,
/// and a key of another kind is not taken.
#[test]
fn a_change_that_is_not_allowed_changes_nothing() {
    use mitzo_kerneld::custodian::{AccountStore, Enrolment};
    let (dir, secret) = data_dir();
    let (_, service) = Store::new(dir.path()).add("service:flows").unwrap();
    let sub = Enrolment {
        kind: "anthropic-oauth".into(),
        models: BTreeSet::new(),
        expiry_ms: None,
        value: KeyValue::new("sk-ant-oat01-a-subscription-token"),
    };
    let sub = AccountStore::new(dir.path()).enrol("sub", &sub, 1).unwrap();
    let sub = CredentialRef::new(&sub.to_string()).unwrap();
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    let id = added(&c);
    let held = contents(&dir.path().join("accounts"));

    let s = run.connect();
    s.authenticate("service:flows".parse().unwrap(), &service)
        .unwrap();
    let forbidden = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Forbidden);
    assert_eq!(
        change_refused(s.replace_key(&replace(id, NEW_KEY))),
        forbidden
    );
    assert_eq!(change_refused(s.remove_key(&remove(id))), forbidden);

    let kind = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::KindNotChangeable);
    let mut p = replace(sub, NEW_KEY);
    p.label = "sub".into();
    assert_eq!(change_refused(c.replace_key(&p)), kind);
    let mut p = remove(sub);
    p.label = "sub".into();
    assert_eq!(change_refused(c.remove_key(&p)), kind);

    let r = change_refused(c.replace_key(&replace(id, "sk-ant-oat01-a-subscription-token")));
    assert_eq!(r, ChangeKeyRefusal::invalid(Some(ChangeMember::Value)));
    assert_eq!(contents(&dir.path().join("accounts")), held);
}

/// Two devices name the same credential at once: one wins, and the other is
/// stale, whichever it is.
#[test]
fn of_two_devices_at_once_one_is_stale() {
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    let (other, _) = run.owner(&secret);
    let mut id = added(&c);
    for _ in 0..10 {
        let (one, two) = std::thread::scope(|s| {
            let one = s.spawn(|| c.replace_key(&replace(id, KEY)));
            let two = s.spawn(|| other.replace_key(&replace(id, NEW_KEY)));
            (one.join().unwrap(), two.join().unwrap())
        });
        let (won, lost, value) = match (one, two) {
            (Ok(won), lost) => (won, lost, KEY),
            (lost, Ok(won)) => (won, lost, NEW_KEY),
            both => panic!("{both:?}"),
        };
        assert_eq!(change_refused(lost).code, ChangeKeyRefusalCode::Stale);
        id = CredentialRef::Id(won.credential);
        assert_eq!(accounts(&c).accounts[0].credential, Some(id.into()));
        assert_eq!(holding(dir.path(), value).len(), 1);
    }
}

/// The write decides the answer here too: a store that cannot be written
/// says that nothing was changed, and names nothing that was sent.
#[test]
fn a_change_the_store_cannot_write_says_so() {
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    let id = added(&c);
    let held = contents(&dir.path().join("accounts"));
    // A directory where the unfinished file goes, which nothing removes.
    let blocked = dir.path().join("accounts").join(".phone.json.new");
    std::fs::create_dir(&blocked).unwrap();
    let failed = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::StoreFailed);
    assert_eq!(change_refused(c.replace_key(&replace(id, NEW_KEY))), failed);
    assert_eq!(change_refused(c.remove_key(&remove(id))), failed);
    let said = format!("{:?}", run.diags.lock().unwrap());
    assert!(
        said.contains("replace_key") && said.contains("remove_key"),
        "{said}"
    );
    assert!(
        !said.contains(NEW_KEY) && !said.contains(&id.to_string()),
        "{said}"
    );
    std::fs::remove_dir(&blocked).unwrap();
    assert_eq!(contents(&dir.path().join("accounts")), held);
    c.replace_key(&replace(id, NEW_KEY)).unwrap();
}

// ---- An account whose file cannot be used (revision 27, `ENROL-unreadable`) --

/// Is in every file put here, and may be in nothing the kernel says.
const MARK: &str = "sk-ant-api03-mitzo-daemon-marked-value-0003";

/// Puts `bytes` under `label` as no command does.
fn put_file(dir: &Path, label: &str, bytes: &[u8], mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join("accounts").join(format!("{label}.json"));
    std::fs::write(&file, bytes).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// An account of `kind` as it is saved, with `more` fields after its kind.
fn saved(kind: &str, more: &str) -> Vec<u8> {
    format!("{{\"kind\": \"{kind}\", {more}\"value\": \"{MARK}\"}}").into_bytes()
}

/// One account whose file cannot be used: what the accounts read shows of
/// it, and what a removal by the word is answered (none: removed).
struct Unusable {
    label: String,
    bytes: Vec<u8>,
    mode: u32,
    reason: AccountFileReason,
    kind: Option<&'static str>,
    refusal: Option<ChangeKeyRefusalCode>,
}

/// Every case, for an API key and for a subscription.
fn unusable() -> Vec<Unusable> {
    use AccountFileReason::{Damaged, Exposed, Newer, ReadFailed};
    use ChangeKeyRefusalCode::{KindNotChangeable, Stale, StoreFailed};
    let mut all = Vec::new();
    for kind in [KEY_KIND, "anthropic-oauth"] {
        let mut put = |name: &str, bytes: Vec<u8>, mode, reason, shown: bool| {
            let refusal = match reason {
                ReadFailed => Some(StoreFailed),
                Newer => Some(Stale),
                Exposed | Damaged if shown && kind != KEY_KIND => Some(KindNotChangeable),
                Exposed | Damaged => None,
            };
            all.push(Unusable {
                label: format!("{name}.{kind}"),
                bytes,
                mode,
                reason,
                kind: shown.then_some(kind),
                refusal,
            });
        };
        let whole = saved(kind, "");
        let cut = whole.len() - 3;
        let noise = format!("\u{1}{MARK}\u{2}").into_bytes();
        let later = format!("\"{MARK}\": 1, ");
        put("empty", vec![], 0o600, Damaged, false);
        put("cut-off", whole[..cut].to_vec(), 0o600, Damaged, false);
        put("garbled", noise, 0o600, Damaged, false);
        let no_value = format!("{{\"kind\": \"{kind}\"}}").into_bytes();
        put("no-value", no_value, 0o600, Damaged, true);
        put("exposed", whole.clone(), 0o644, Exposed, true);
        put("new-field", saved(kind, &later), 0o600, Newer, true);
        put("new-kind", saved(MARK, ""), 0o600, Newer, false);
        put("not-read", whole, 0o000, ReadFailed, false);
    }
    all
}

/// Each account is shown as the rule has it, and the ones beside it as they
/// are; the same after a restart. Neither an ID nor `none` names one, and
/// the word removes only what it may. What is in the files is told nowhere.
#[test]
fn an_account_whose_file_cannot_be_used_is_shown_and_removed_by_the_rule() {
    let (dir, secret) = data_dir();
    let mut said = String::new();
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    let good = added(&c);
    let all = unusable();
    for u in &all {
        put_file(dir.path(), &u.label, &u.bytes, u.mode);
    }
    let shown = |c: &Client| {
        let l = accounts(c);
        assert!(!l.refreshed, "one could not be read");
        assert_eq!(l.accounts.len(), all.len() + 1);
        for u in &all {
            let a = l.accounts.iter().find(|a| a.label == u.label).unwrap();
            let want = AccountView {
                label: u.label.clone(),
                kind: u.kind.map(str::to_owned),
                state: u.reason.state(),
                reason: Some(AccountReason::File(u.reason)),
                expiry: None,
                renews: false,
                added_at: None,
                added_by: None,
                credential: (u.reason.state() == AccountStateName::Unreadable)
                    .then_some(AccountCredential::Unreadable),
            };
            assert_eq!(*a, want);
        }
        let a = l.accounts.iter().find(|a| a.label == "phone").unwrap();
        assert_eq!(a.state, AccountStateName::Usable);
        format!("{l:?}")
    };
    said += &shown(&c);
    said += &format!("{:?}", run.diags.lock().unwrap());
    drop((c, run));

    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    said += &shown(&c);
    let there = |u: &Unusable| {
        dir.path()
            .join("accounts")
            .join(format!("{}.json", u.label))
    };
    for u in &all {
        let by_id = match u.reason {
            AccountFileReason::ReadFailed => ChangeKeyRefusalCode::StoreFailed,
            _ => ChangeKeyRefusalCode::Stale,
        };
        for named in [good, CredentialRef::None] {
            let mut p = replace(named, NEW_KEY);
            p.label = u.label.clone();
            let r = change_refused(c.replace_key(&p));
            assert_eq!(r, ChangeKeyRefusal::bare(by_id), "{}", u.label);
            let mut p = remove(named);
            p.label = u.label.clone();
            let r = change_refused(c.remove_key(&p));
            assert_eq!(r, ChangeKeyRefusal::bare(by_id), "{}", u.label);
        }
        if u.reason != AccountFileReason::ReadFailed {
            assert_eq!(std::fs::read(there(u)).unwrap(), u.bytes, "{}", u.label);
        }
        let mut p = remove(AccountCredential::Unreadable);
        p.label = u.label.clone();
        let removed = c.remove_key(&p);
        said += &format!("{removed:?}");
        match u.refusal {
            None => {
                removed.unwrap_or_else(|e| panic!("{}: {e:?}", u.label));
                let again = change_refused(c.remove_key(&p));
                let missing = ChangeKeyRefusalCode::AccountMissing;
                assert_eq!(again, ChangeKeyRefusal::bare(missing), "{}", u.label);
            }
            Some(code) => {
                let r = change_refused(removed);
                assert_eq!(r, ChangeKeyRefusal::bare(code), "{}", u.label);
            }
        }
        assert_eq!(there(u).exists(), u.refusal.is_some(), "{}", u.label);
    }
    said += &format!("{:?}", run.diags.lock().unwrap());
    said += &format!("{:?}", read_all(&c, After::Start));
    drop((c, run));

    // What was removed is gone after a restart too.
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    let l = accounts(&c);
    let left: BTreeSet<&str> = l.accounts.iter().map(|a| a.label.as_str()).collect();
    let kept = all.iter().filter(|u| u.refusal.is_some());
    let want: BTreeSet<&str> = kept.map(|u| u.label.as_str()).chain(["phone"]).collect();
    assert_eq!(left, want);
    said += &format!("{l:?} {:?}", run.diags.lock().unwrap());
    assert!(!said.contains(MARK), "{said}");
}

/// The removal looks again. What was mended, by its permission or by its
/// contents, or put there since is `stale`, and is still there.
#[test]
fn a_file_mended_or_replaced_since_it_was_shown_is_not_removed() {
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    added(&c);
    let file = dir.path().join("accounts").join("phone.json");
    let whole = std::fs::read(&file).unwrap();
    let word = || c.remove_key(&remove(AccountCredential::Unreadable));
    let shown = || accounts(&c).accounts[0].clone();
    let stale = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Stale);

    for (bytes, mode) in [(&whole[..], 0o644), (&whole[..9], 0o600)] {
        put_file(dir.path(), "phone", bytes, mode);
        assert_eq!(shown().state, AccountStateName::Unreadable);
        put_file(dir.path(), "phone", &whole, 0o600);
        assert_eq!(change_refused(word()), stale);
        assert_eq!(std::fs::read(&file).unwrap(), whole);
        assert_eq!(shown().state, AccountStateName::Usable);
    }

    // Removed, and a new key under the name: the late request is stale.
    put_file(dir.path(), "phone", b"", 0o600);
    word().unwrap();
    let missing = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::AccountMissing);
    assert_eq!(change_refused(word()), missing);
    let new = added(&c);
    assert_eq!(change_refused(word()), stale);
    assert_eq!(shown().credential, Some(new.into()));
}

/// A chat on the account goes on, and its next turn is refused: by the
/// kernel's view, or at the launch if that is behind. Removing the account
/// and adding a key under its name gives the chat the new key.
#[test]
fn nothing_starts_on_an_account_whose_file_cannot_be_used() {
    for behind in [false, true] {
        let (dir, secret) = data_dir();
        let run = start_with_accounts(dir.path());
        let (c, generation) = run.owner(&secret);
        let old = added(&c);
        let sid = open_on_phone(&run, &c, generation, "open-1");
        put_file(dir.path(), "phone", &saved(KEY_KIND, ""), 0o644);
        if !behind {
            accounts(&c);
        }
        assert_eq!(state_of(&run, sid), (SessionState::Open, InstanceNo(1)));
        if behind {
            relaunch(&run, &c, generation, sid).unwrap();
            assert!(credential_was_unavailable(&c));
            assert_eq!(launched_with(&run), [(old, KEY.to_owned())]);
            continue;
        }
        match relaunch(&run, &c, generation, sid) {
            Err(ClientError::Command(r)) => assert_eq!(r.code.code(), "account_missing"),
            other => panic!("{other:?}"),
        }
        c.remove_key(&remove(AccountCredential::Unreadable))
            .unwrap();
        let r = c.add_key(&add("phone", NEW_KEY)).unwrap();
        let new = CredentialRef::Id(r.credential.unwrap());
        submit(&run, &c, generation, sid, "submit-2").unwrap();
        assert_eq!(
            launched_with(&run),
            [(old, KEY.to_owned()), (new, NEW_KEY.to_owned())]
        );
    }
}

/// The daemon's watch: a file opened to others, and closed again, is seen
/// without a read; and while one cannot be read, a change at the Mac to
/// another still is.
#[test]
fn the_watch_sees_a_files_permissions_and_is_not_stopped_by_one_it_cannot_read() {
    use mitzo_kernel::ports::{AccountState, FileReason};
    use mitzo_kerneld::custodian::{AccountStore, Enrolment};
    let (dir, _) = data_dir();
    let store = AccountStore::new(dir.path());
    let enrolment = || Enrolment {
        kind: KEY_KIND.into(),
        models: BTreeSet::new(),
        expiry_ms: None,
        value: KeyValue::new(MARK),
    };
    store.enrol("phone", &enrolment(), 1).unwrap();
    let whole = std::fs::read(dir.path().join("accounts").join("phone.json")).unwrap();
    let run = start_with_accounts_polling(dir.path(), Duration::from_millis(40));
    let is = |label: &str, state: AccountState| {
        view_becomes(&run.daemon, label, |a| a.is_some_and(|a| a.state == state));
    };
    is("phone", AccountState::Usable);
    put_file(dir.path(), "phone", &whole, 0o644);
    is("phone", AccountState::Unusable(FileReason::Exposed));
    put_file(dir.path(), "phone", &whole, 0o600);
    is("phone", AccountState::Usable);

    put_file(dir.path(), "phone", &whole, 0o000);
    store.enrol("other", &enrolment(), 1).unwrap();
    is("other", AccountState::Usable);
    // What was known of it serves until the system lets it be read.
    is("phone", AccountState::Usable);
    let said = format!("{:?}", run.diags.lock().unwrap());
    assert!(said.contains("account_unusable"), "{said}");
    assert!(!said.contains(MARK), "{said}");
}

/// The Mac's command and a device remove one damaged account at once: it is
/// removed once, and the other finds none.
#[test]
fn the_mac_and_a_device_remove_a_damaged_account_once() {
    use mitzo_kernel::ports::AddedBy as By;
    use mitzo_kerneld::custodian::{AccountStore, ChangeError, Named};
    let (dir, secret) = data_dir();
    let run = start_with_accounts(dir.path());
    let (c, _) = run.owner(&secret);
    let store = AccountStore::new(dir.path());
    for _ in 0..10 {
        put_file(dir.path(), "phone", MARK.as_bytes(), 0o600);
        let (device, mac) = std::thread::scope(|s| {
            let device = s.spawn(|| c.remove_key(&remove(AccountCredential::Unreadable)));
            let mac = s.spawn(|| store.remove("phone", Named::Unreadable, By::Mac));
            (device.join().unwrap(), mac.join().unwrap())
        });
        if device.is_ok() {
            assert!(matches!(mac, Err(ChangeError::Missing)), "{mac:?}");
        } else {
            mac.unwrap();
            let missing = ChangeKeyRefusal::bare(ChangeKeyRefusalCode::AccountMissing);
            assert_eq!(change_refused(device), missing);
        }
        assert!(holding(dir.path(), MARK).is_empty());
    }
}

// ---- The current-state reads (revision 21, section 3.12) ---------------------

fn opened_session(
    run: &Run,
    c: &Client,
    generation: u64,
) -> mitzo_client_transport::ids::SessionId {
    let opened = c.command(&open_cmd("open-1", generation)).unwrap();
    let CommandResult::Admitted { receipt } = opened else {
        panic!("{opened:?}")
    };
    let Admitted::Opened { session } = receipt.admitted else {
        panic!("{receipt:?}")
    };
    let sid = SessionId(session.0);
    run.daemon
        .kernel()
        .drive(Box::new(move |k, now| {
            k.harness(sid, InstanceNo(1), HarnessEvent::Ready, now)
                .expect("ready");
        }))
        .unwrap();
    session
}

/// A session read over the wire shows the session and names, as its
/// cursor, the newest event the log holds: subscribing after it misses
/// nothing and repeats nothing.
#[test]
fn a_session_read_names_the_newest_event_as_its_cursor() {
    use mitzo_client_transport::state::{
        SessionStateName, SessionStateResult, SessionsListResult, method,
    };
    let (dir, secret) = data_dir();
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    let session = opened_session(&run, &c, generation);

    let r: SessionStateResult = c
        .state(
            method::SESSION_STATE,
            &serde_json::json!({"session": session}),
        )
        .unwrap();
    assert_eq!(r.session.session, session);
    assert_eq!(r.session.state, SessionStateName::Open);
    assert_eq!(r.session.mode, Mode::Agent);
    assert_eq!(r.session.budget, 100);
    let all = read_all(&c, After::Start);
    assert_eq!(r.cursor, Cursor::At(all.last().unwrap().position));
    // After the cursor: nothing yet.
    assert!(read_all(&c, r.cursor.into()).is_empty());

    let l: SessionsListResult = c
        .state(method::SESSIONS_LIST, &serde_json::json!({}))
        .unwrap();
    assert_eq!(l.sessions, vec![r.session.clone()]);
    assert_eq!(l.cursor, r.cursor);

    // An unknown session is unknown to the owner.
    match c.state::<serde_json::Value>(method::SESSION_STATE, &serde_json::json!({"session": "99"}))
    {
        Err(ClientError::Read(e)) => assert_eq!(e.code, ReadRefusalCode::UnknownSession),
        other => panic!("{other:?}"),
    }

    // The submit fence on the policy revision reaches the kernel from the
    // wire: a mode change moves the policy revision, not the session
    // revision, and a submit naming the old one is stale.
    let policy = r.session.policy_revision;
    let changed = c
        .command(&CommandParams {
            command: Command::SetMode {
                session,
                expect_policy: policy,
                mode: Mode::Ask,
            },
            ..open_cmd("mode-1", generation)
        })
        .unwrap();
    assert!(
        matches!(changed, CommandResult::Admitted { .. }),
        "{changed:?}"
    );
    let now: SessionStateResult = c
        .state(
            method::SESSION_STATE,
            &serde_json::json!({"session": session}),
        )
        .unwrap();
    assert_ne!(now.session.policy_revision, policy);
    assert_eq!(now.session.session_revision, r.session.session_revision);
    let submit = |id: &str, expect_policy: u64| {
        c.command(&CommandParams {
            command: Command::SubmitTurn {
                session,
                expect: now.session.session_revision,
                prompt: "go".into(),
                start: None,
                seed: None,
                operation: None,
                expect_policy: Some(expect_policy),
            },
            ..open_cmd(id, generation)
        })
    };
    match submit("submit-old", policy) {
        Err(ClientError::Command(e)) => assert_eq!(e.code.code(), "stale"),
        other => panic!("{other:?}"),
    }
    let ok = submit("submit-now", now.session.policy_revision).unwrap();
    assert!(matches!(ok, CommandResult::Admitted { .. }), "{ok:?}");
}

/// Reads race a stream of commands. Each answer is the state at one step,
/// and its cursor is consistent with it: the newest `budget.cap` event at
/// or before the cursor carries the cap the answer shows.
#[test]
fn a_read_cursor_agrees_with_its_answer_under_concurrent_steps() {
    use mitzo_client_transport::state::{InstallationStateResult, method};
    let (dir, secret) = data_dir();
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    let (writer, _) = run.owner(&secret);
    let caps = std::thread::spawn(move || {
        for n in 0..60u64 {
            let r = writer
                .command(&CommandParams {
                    command: Command::SetDailyCap { value: Some(n + 1) },
                    ..open_cmd(&format!("cap-{n}"), generation)
                })
                .unwrap();
            assert!(matches!(r, CommandResult::Admitted { .. }), "{r:?}");
        }
    });
    let mut seen = 0;
    for _ in 0..60 {
        let r: InstallationStateResult = c
            .state(method::INSTALLATION_STATE, &serde_json::json!({}))
            .unwrap();
        let events = read_all(&c, After::Start);
        let upto: Vec<&LoggedEvent> = events
            .iter()
            .filter(|e| Cursor::At(e.position) <= r.cursor)
            .collect();
        let last_cap = upto.iter().rev().find_map(|e| {
            let v = serde_json::to_value(e).unwrap();
            (v["type"] == "budget.cap").then(|| v["data"]["value"].as_u64())
        });
        assert_eq!(
            last_cap.flatten(),
            r.installation.daily_cap,
            "cursor {} against the answer",
            r.cursor
        );
        seen = seen.max(r.installation.daily_cap.unwrap_or(0));
    }
    caps.join().unwrap();
    let r: InstallationStateResult = c
        .state(method::INSTALLATION_STATE, &serde_json::json!({}))
        .unwrap();
    assert_eq!(r.installation.daily_cap, Some(60));
    assert!(seen <= 60);
}

/// Revision 21, decision E1(a), from the wire: the owner's `serves` on
/// `session.open` and `session.serve` decide where a service's input may go.
/// A service with `deliver` on a session submits there; on a session where
/// it holds none it is refused `forbidden`; and a later `session.serve`
/// grants it.
#[test]
fn a_services_submit_goes_only_where_the_owner_granted_deliver() {
    use mitzo_client_transport::wire::ServeEntry;
    let (dir, secret) = data_dir();
    let (_, service_secret) = Store::new(dir.path()).add("service:mitzo").unwrap();
    let run = start(dir.path(), |_| {});
    let (c, generation) = run.owner(&secret);
    let open = |id: &str, serves: Vec<ServeEntry>| {
        let mut p = open_cmd(id, generation);
        if let Command::SessionOpen { serves: s, .. } = &mut p.command {
            *s = serves;
        }
        let r = c.command(&p).unwrap();
        let CommandResult::Admitted { receipt } = r else {
            panic!("{r:?}")
        };
        let Admitted::Opened { session } = receipt.admitted else {
            panic!("{receipt:?}")
        };
        let sid = SessionId(session.0);
        run.daemon
            .kernel()
            .drive(Box::new(move |k, now| {
                k.harness(sid, InstanceNo(1), HarnessEvent::Ready, now)
                    .expect("ready");
            }))
            .unwrap();
        session
    };
    let granted = open(
        "open-granted",
        vec![ServeEntry {
            name: mitzo_client_events::Name::new("mitzo").unwrap(),
            deliver: true,
            restart: false,
        }],
    );
    let other = open("open-other", Vec::new());
    let rev = |s| {
        run.daemon.kernel().drive(Box::new(|_, _| {})).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        run.daemon
            .kernel()
            .drive(Box::new(move |k, _| {
                let _unheard = tx.send(k.state().sessions[&SessionId(s)].revision.0);
            }))
            .unwrap();
        rx.recv().unwrap()
    };

    let svc = run.connect();
    svc.authenticate("service:mitzo".parse().unwrap(), &service_secret)
        .unwrap();
    let submit = |id: &str, session: mitzo_client_transport::ids::SessionId| {
        svc.command(&CommandParams {
            command: Command::SubmitTurn {
                session,
                expect: rev(session.0),
                prompt: "go".into(),
                start: None,
                seed: None,
                operation: None,
                expect_policy: None,
            },
            ..open_cmd(id, generation)
        })
    };
    let ok = submit("svc-1", granted).unwrap();
    assert!(matches!(ok, CommandResult::Admitted { .. }), "{ok:?}");
    match submit("svc-2", other) {
        Err(ClientError::Command(e)) => assert_eq!(e.code.code(), "forbidden"),
        other => panic!("{other:?}"),
    }

    // The owner grants deliver on the other session; now it is admitted.
    let served = c
        .command(&CommandParams {
            command: Command::Serve {
                session: other,
                name: mitzo_client_events::Name::new("mitzo").unwrap(),
                deliver: true,
                restart: false,
            },
            ..open_cmd("serve-1", generation)
        })
        .unwrap();
    assert!(
        matches!(served, CommandResult::Admitted { .. }),
        "{served:?}"
    );
    let t = types(&read_all(&c, After::Start));
    assert!(t.contains(&"session.served".to_owned()), "{t:?}");
    let ok = submit("svc-3", other).unwrap();
    assert!(matches!(ok, CommandResult::Admitted { .. }), "{ok:?}");

    // A service cannot grant itself.
    match svc.command(&CommandParams {
        command: Command::Serve {
            session: granted,
            name: mitzo_client_events::Name::new("mitzo").unwrap(),
            deliver: true,
            restart: true,
        },
        ..open_cmd("svc-serve", generation)
    }) {
        Err(ClientError::Command(e)) => assert_eq!(e.code.code(), "forbidden"),
        other => panic!("{other:?}"),
    }
}
