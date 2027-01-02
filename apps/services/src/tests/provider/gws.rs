//! The Google provider against the real daemon, with stubs of `gws` and of
//! Google.

use mitzo_client_transport::ids::{ApprovalId, TurnId as WireTurn};

use super::*;
use crate::gws;
use crate::tests::gws::{Google, Program};

fn rig() -> (Kerneld, Program, Services) {
    rig_on(Kerneld::new())
}

fn rig_on(k: Kerneld) -> (Kerneld, Program, Services) {
    let program = Program::new();
    let services = k.services_of(
        Store::memory(),
        &k.credential,
        None,
        None,
        None,
        Some(config::Gws {
            credential: k.gws.clone(),
            program: program.path(),
            renews: Arc::new(Google::default()),
        }),
    );
    start(&services);
    (k, program, services)
}

fn start(services: &Services) {
    services
        .registry
        .start(&gws::provider_name())
        .expect("starts");
}

/// Waits until the provider answers calls. Reading on asks nobody, and there is
/// nothing to read yet.
fn answers(k: &Kerneld, session: SessionId) {
    static TRIES: AtomicUsize = AtomicUsize::new(0);
    wait_until("the provider to answer", || {
        let call = format!("read-{}", TRIES.fetch_add(1, Ordering::SeqCst));
        k.call(
            session,
            &call,
            "gws_read",
            json!({"result": "g1.1", "from": 0}),
        );
        match k.told(&call) {
            Ok((false, why)) => {
                assert!(why.contains("no such result"), "{why}");
                true
            }
            Err(DenyCode::ProviderUnavailable) => false,
            other => panic!("{other:?}"),
        }
    });
}

fn send() -> Value {
    json!({"args": ["gmail", "+send", "--to", "a@example.com"]})
}

/// The data of every event of this type.
fn all(k: &Kerneld, kind: &str) -> Vec<Value> {
    let events = k.events().into_iter().filter(|e| e.0 == kind);
    events.map(|e| e.1).collect()
}

/// The agent's call of `gws_run`, and the question the owner gets of it.
fn asks(k: &Kerneld, session: SessionId, call: &str, args: Value) -> (OpId, ApprovalId) {
    let before = all(k, "op.awaiting_approval").len();
    k.call(session, call, "gws_run", args);
    wait_until("the owner to be asked", || {
        all(k, "op.awaiting_approval").len() > before
    });
    let question = all(k, "op.awaiting_approval").pop().expect("just seen");
    (
        serde_json::from_value(question["op"].clone()).expect("an operation"),
        serde_json::from_value(question["approval"].clone()).expect("an approval"),
    )
}

fn approve(k: &Kerneld, session: SessionId, (op, approval): (OpId, ApprovalId)) {
    let command = Command::Approve {
        session: WireSession(session.0),
        op,
        approval,
    };
    k.command(format!("approve-{op}"), command);
}

/// No command runs before the owner says yes, whatever the session's mode, and
/// none after a no.
#[test]
fn no_command_runs_in_any_mode_before_the_owner_allows_it() {
    let (k, program, _services) = rig();
    for (n, mode) in [Mode::Ask, Mode::Agent, Mode::Auto].into_iter().enumerate() {
        let session = k.session_in(&format!("s{n}"), mode);
        answers(&k, session);

        let no = format!("no-{n}");
        let (op, approval) = asks(&k, session, &no, send());
        let reject = Command::Reject {
            session: WireSession(session.0),
            op,
            approval,
        };
        k.command(format!("reject-{n}"), reject);
        assert_eq!(k.told(&no), Err(DenyCode::Approver));

        let yes = format!("yes-{n}");
        let question = asks(&k, session, &yes, send());
        assert_eq!(program.ran().len(), n);
        approve(&k, session, question);
        let (ok, text) = k.told(&yes).expect("run");
        assert!(
            ok && text.starts_with("From Google, by gws gmail +send"),
            "{text}"
        );
        assert_eq!(program.ran().len(), n + 1);
    }
}

/// What may not be run is an error of the tool. The sign-in stays closed, also
/// with the owner's yes.
#[test]
fn the_sign_in_is_out_of_reach_also_with_the_owners_yes() {
    let (k, program, _services) = rig();
    let a = k.session("a");
    answers(&k, a);
    let export = json!({"args": ["auth", "export", "--unmasked"]});
    let question = asks(&k, a, "export", export);
    approve(&k, a, question);
    let (ok, why) = k.told("export").expect("an answer");
    assert!(!ok && why.contains("sign-in is the owner's"), "{why}");
    assert_eq!(program.ran(), Vec::<String>::new());
}

/// A change that ends with its connection is not reported as failed. Once its
/// time is over its outcome is unknown, and nobody makes it again.
#[test]
fn a_change_cut_short_is_unknown_and_is_not_made_again() {
    let (k, program, services) = rig_on(Kerneld::with_deadline(tools::configured(), 4_000));
    let a = k.session("a");
    answers(&k, a);
    program.does("exec sleep 60");
    let question = asks(&k, a, "w1", send());
    approve(&k, a, question);
    wait_until("the command to run", || program.ran().len() == 1);
    k.hears_stop_of(&gws::provider_name(), &services);
    program.does("echo '{}'");
    start(&services);
    answers(&k, a);
    let is = |kind: &str| k.events_of(question.0).iter().any(|e| e.0 == kind);
    wait_until("the outcome to be unknown", || is("op.outcome_unknown"));
    assert!(!is("op.failed") && !is("op.completed"));
    assert_eq!(program.ran().len(), 1);
}

/// Cancelling the turn does not stop a change halfway: it goes on to its end,
/// and the kernel hears how it ended.
#[test]
fn a_change_goes_on_to_its_end_when_its_turn_is_cancelled() {
    let (k, program, _services) = rig();
    let a = k.session("a");
    answers(&k, a);
    program.does("sleep 1; echo '{}'; echo >\"$here/ended\"");
    let question = asks(&k, a, "w1", send());
    approve(&k, a, question);
    wait_until("the command to run", || program.ran().len() == 1);
    let turn = k.drive(move |k, _| k.state().sessions[&a].turn.expect("a turn"));
    let cancel = Command::CancelTurn {
        session: WireSession(a.0),
        turn: WireTurn(turn.0),
    };
    k.command("cancel".into(), cancel);
    wait_until("the kernel to hear of its end", || {
        let mut ended = k.events_of(question.0).into_iter();
        ended.any(|e| e.0 == "op.completed")
    });
    let ended = program.path().with_file_name("ended");
    assert!(ended.exists());
}

/// Not for merging: counts how the restart ends, with and without the wait.
#[test]
fn experiment_restarts_under_load() {
    const WORKERS: usize = 16;
    const ROUNDS: usize = 20;
    let over = std::sync::atomic::AtomicBool::new(false);
    let counts: Mutex<BTreeMap<String, usize>> = Mutex::default();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        let workers: Vec<_> = (0..WORKERS)
            .map(|_| {
                scope.spawn(|| {
                    for _ in 0..ROUNDS {
                        for waits in [false, true] {
                            let how = restart(waits);
                            *counts.lock().expect("counts").entry(how).or_default() += 1;
                        }
                    }
                })
            })
            .collect();
        let ended: Vec<_> = workers.into_iter().map(|w| w.join()).collect();
        over.store(true, Ordering::Relaxed);
        assert!(ended.iter().all(Result::is_ok));
    });
    let mut lines = String::from("\n");
    for (how, n) in counts.into_inner().expect("counts") {
        lines += &format!("::notice title=restart experiment::{n} x {how}\n");
    }
    // Past the capture of a passing test's output.
    std::io::Write::write_all(&mut std::io::stderr(), lines.as_bytes()).expect("written");
}

/// The body of the test above. Gives how it ended, and why calls were
/// cancelled.
fn restart(waits: bool) -> String {
    let (k, program, services) = rig_on(Kerneld::with_deadline(tools::configured(), 4_000));
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let a = k.session("a");
        answers(&k, a);
        program.does("exec sleep 60");
        let question = asks(&k, a, "w1", send());
        approve(&k, a, question);
        wait_until("the command to run", || program.ran().len() == 1);
        if waits {
            k.hears_stop_of(&gws::provider_name(), &services);
        } else {
            let name = gws::provider_name();
            services.registry.stop(&name).expect("stops");
        }
        program.does("echo '{}'");
        start(&services);
        answers(&k, a);
        let is = |kind: &str| k.events_of(question.0).iter().any(|e| e.0 == kind);
        wait_until("the outcome to be unknown", || is("op.outcome_unknown"));
        assert!(!is("op.failed") && !is("op.completed"));
        assert_eq!(program.ran().len(), 1);
    }));
    let how = match ended {
        Ok(()) => "passed".to_owned(),
        Err(why) => why
            .downcast_ref::<String>()
            .map_or("another panic", String::as_str)
            .replace('\n', " "),
    };
    let causes: BTreeSet<String> = all(&k, "op.cancelled")
        .iter()
        .map(|e| e["cause"].to_string())
        .collect();
    let way = if waits { "waits" } else { "old way" };
    format!("{way}: {how}; cancelled because {causes:?}")
}
