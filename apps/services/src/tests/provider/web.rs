//! The web provider against the real daemon, over a stub of the internet.

use mitzo_client_transport::ids::TurnId as WireTurn;

use super::*;
use crate::parallel::{AT_ONCE, WAITING_MAX};
use crate::tests::web::{Stub, answer};
use crate::web;

/// The daemon, and both providers over a stub with one page and one site that
/// never answers.
fn rig() -> (Kerneld, Services) {
    let k = Kerneld::new();
    let stub = Arc::new(Stub::default());
    let page = answer("200 OK", "content-type: text/plain\r\n", b"the page");
    stub.site("docs.example.com", page);
    stub.silent("slow.example.com");
    let services = k.services_of(
        Store::memory(),
        &k.credential,
        None,
        None,
        Some(config::Web {
            credential: k.web.clone(),
            setting: None,
            search: web::search::Keys::default(),
            way: stub,
        }),
        None,
    );
    (k, services)
}

fn start(services: &Services) {
    services
        .registry
        .start(&web::provider_name())
        .expect("starts");
}

fn page() -> Value {
    json!({"url": "https://docs.example.com/"})
}

fn slow() -> Value {
    json!({"url": "https://slow.example.com/"})
}

/// The owner is asked about no read, whatever the session's mode, and the
/// agent gets the page.
#[test]
fn an_agent_reads_a_page_in_every_mode_and_the_owner_is_not_asked() {
    let (k, services) = rig();
    start(&services);
    for (name, mode) in [
        ("ask", Mode::Ask),
        ("agent", Mode::Agent),
        ("auto", Mode::Auto),
    ] {
        let session = k.session_in(name, mode);
        let read = once_connected(&k, session, "web_read", page());
        assert!(
            read.starts_with("From https://docs.example.com/ (text from the web"),
            "{read}"
        );
        assert!(read.ends_with("\nthe page"), "{read}");

        // What may not be read is an error of the tool, and no question either.
        let call = format!("private-{name}");
        k.call(
            session,
            &call,
            "web_read",
            json!({"url": "https://10.0.0.1/"}),
        );
        let (ok, why) = k.told(&call).expect("run");
        assert!(!ok && why.contains("numeric"), "{why}");
        assert!(k.turn_runs(session));
    }
    let kinds: BTreeSet<String> = k.events().into_iter().map(|e| e.0).collect();
    assert!(kinds.contains("op.completed"), "{kinds:?}");
    assert!(!kinds.contains("op.awaiting_approval"), "{kinds:?}");
}

/// A site that does not answer keeps neither another page nor another tool
/// waiting.
#[test]
fn a_slow_page_holds_up_nothing_else() {
    let (k, services) = rig();
    services.start();
    start(&services);
    let a = k.session("a");
    once_connected(&k, a, "web_read", page());
    once_connected(&k, a, "handover_read", json!({}));
    for n in 1..AT_ONCE {
        k.call(a, &format!("slow-{n}"), "web_read", slow());
    }
    let read = k.runs(a, "r1", "web_read", page());
    assert!(read.ends_with("the page"), "{read}");
    assert_eq!(k.runs(a, "h1", "handover_read", json!({})), NONE_SAVED);
}

/// With as many reads waiting as may, one more is refused at once, and the
/// provider still takes what else it is told.
#[test]
fn one_read_too_many_is_refused_at_once() {
    let (k, services) = rig();
    start(&services);
    let a = k.session("a");
    once_connected(&k, a, "web_read", page());
    // One more than it holds. The kernel bounds what one session has open, so
    // they come from several.
    let mut session = a;
    for n in 0..=AT_ONCE + WAITING_MAX {
        if n % AT_ONCE == 0 {
            session = k.session(&format!("s{n}"));
        }
        k.call(session, &format!("slow-{n}"), "web_read", slow());
    }
    // The one refused is the last to reach the provider. That need not be the
    // last one called: sessions whose calls wait for the link take turns.
    let told = || {
        let mut answers = k.answers();
        answers.retain(|(call, _)| call.starts_with("slow-"));
        answers
    };
    wait_until("one slow read to be refused", || !told().is_empty());
    let told = told();
    let [(_, Ok((false, why)))] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert!(why.contains("Too many pages"), "{why}");

    // So the provider now holds all it may, and any other read is refused.
    k.call(a, "more", "web_read", page());
    let (ok, why) = k.told("more").expect("an answer");
    assert!(!ok && why.contains("Too many pages"), "{why}");
}

/// A read that ends with its connection is reported as failed, so that its
/// outcome is known and the agent can make it again.
#[test]
fn a_read_cut_short_is_reported_once_the_provider_is_back() {
    let (k, services) = rig();
    start(&services);
    let a = k.session("a");
    once_connected(&k, a, "web_read", page());
    k.call(a, "s1", "web_read", slow());
    wait_until("the read to be sent", || {
        k.events().last().is_some_and(|e| e.0 == "op.dispatching")
    });
    services
        .registry
        .stop(&web::provider_name())
        .expect("stops");
    start(&services);
    let (ok, why) = k.told("s1").expect("an answer");
    assert!(!ok && why.contains("cut short"), "{why}");
    let read = once_connected(&k, a, "web_read", page());
    assert!(read.ends_with("the page"), "{read}");
}

/// Cancelling the turn ends the read. It does not run on to its limit.
#[test]
fn a_cancelled_turn_ends_its_read() {
    let (k, services) = rig();
    start(&services);
    let a = k.session("a");
    once_connected(&k, a, "web_read", page());
    k.call(a, "s1", "web_read", slow());
    wait_until("the read to be sent", || {
        k.events().last().is_some_and(|e| e.0 == "op.dispatching")
    });
    let turn = k.drive(move |k, _| k.state().sessions[&a].turn.expect("a turn"));
    let cancel = Command::CancelTurn {
        session: WireSession(a.0),
        turn: WireTurn(turn.0),
    };
    k.command("cancel".into(), cancel);
    wait_until("the read to end", || {
        k.events().iter().any(|e| e.0 == "op.failed")
    });
}
