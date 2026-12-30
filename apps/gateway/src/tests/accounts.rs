//! Slice 24 (docs/app.md section 9): accounts and usage, through the
//! gateway's routes against the real kernel. No model is called: the relay's
//! asks and reports are driven into the kernel as a session's relay makes
//! them.

use mitzo_client_events::{Cursor, LoggedEvent};
use mitzo_kernel::ids::{InstanceNo, SessionId as KSession};
use mitzo_kernel::ports::{ContainOutcome, HarnessEvent};
use mitzo_kerneld::daemon::system_clock;
use mitzo_relay_control::{Answer, Ask, Outcome, Report, Route, UpstreamRefusal};

use super::backends::{ACCOUNT, Gateway, Kerneld, OTHER_ACCOUNT};
use super::real_kernel::{cmd, last_of, open_with_turn};
use super::*;
use crate::needs_you::{self, IndexStore, Item, Resolve};
use crate::push::NoPush;

const I1: InstanceNo = InstanceNo(1);

/// The real kernel, a gateway with its Needs-you index, and a signed-in
/// device with one chat whose turn is running.
struct Setup {
    k: Kerneld,
    gw: Gateway,
    cookie: String,
    generation: u64,
    session: u64,
    index: tokio::task::JoinHandle<()>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.index.abort();
    }
}

async fn setup() -> (Setup, mitzo_kernel::ids::TurnId) {
    let k = Kerneld::start(HubConfig::default(), system_clock());
    let generation = k.generation();
    let gw = Gateway::start(&k, false, Arc::new(|_| {}));
    let index = tokio::spawn(needs_you::follow(
        gw.app.needs_you.clone(),
        gw.app.kernel.clone(),
        Arc::new(IndexStore::memory()),
        Arc::new(NoPush),
        Arc::new(|_| {}),
    ));
    let cookie = gw.sign_in().await;
    let (session, turn) = open_with_turn(&k, &gw, &cookie, generation).await;
    let s = Setup {
        k,
        gw,
        cookie,
        generation,
        session,
        index,
    };
    (s, turn)
}

impl Setup {
    async fn read(&self, path: &str) -> Value {
        let req = Request::get(path)
            .header(header::COOKIE, &self.cookie)
            .body(Body::empty())
            .unwrap();
        let (status, _, body) = self.gw.call(req).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body["result"].clone()
    }

    /// Sends a command body as a device does: its receipt.
    async fn command(&self, id: &str, body: Value) -> Value {
        let command: Command = serde_json::from_value(body).expect("a kernel command");
        let (status, b) = self
            .gw
            .command(Some(&self.cookie), &cmd(id, self.generation, command))
            .await;
        assert_eq!(status, StatusCode::OK, "{b}");
        b["result"].clone()
    }

    /// The Needs-you list as of the log's head.
    async fn needs_you(&self) -> Vec<Item> {
        let head = self.k.log().last().expect("events").position;
        let v = self
            .gw
            .app
            .needs_you
            .view_after(Cursor::At(head), WAIT)
            .await;
        assert_eq!(v.kernel_cursor(), Cursor::At(head), "caught up");
        v.items.clone()
    }

    /// One model request, as the relay asks for it: the kernel's answer.
    fn ask(&self, id: u64) -> Answer {
        let s = KSession(self.session);
        self.k
            .drive(move |k, now| k.relay_ask(s, I1, &Ask::request(id, Route::Messages), now))
    }

    /// The provider refused request `id`'s credential.
    fn refused(&self, id: u64, reason: UpstreamRefusal, upstream_status: u16) {
        let s = KSession(self.session);
        let outcome = Outcome::UpstreamRefused {
            reason,
            upstream_status,
            reset_at: None,
        };
        self.k
            .drive(move |k, now| k.relay_report(s, I1, &Report::request(id, outcome), now));
    }
}

/// The item's command, with the members it needs filled in by the owner.
fn offered(item: &Item, needs: &str, value: Value) -> Value {
    let mut command = item
        .resolve
        .iter()
        .find_map(|r| match r {
            Resolve::Command { command, needs: n } if n == &[needs.to_owned()] => {
                Some(command.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no command that needs {needs}: {item:?}"));
    command[needs] = value;
    command
}

fn issued(log: &[LoggedEvent]) -> Vec<(String, String)> {
    log.iter()
        .filter_map(|e| match &e.event {
            Event::RelayCredentialIssued(c) => Some((
                e.session.as_ref().unwrap().as_str().to_owned(),
                c.label.clone(),
            )),
            _ => None,
        })
        .collect()
}

/// A refused sign-in appears in Needs you with its reason, its account and
/// both ways on. "Continue on another account" restarts the same session
/// with a fresh context, and the launch's record names the new account.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_credential_is_listed_and_the_chat_continues_on_another_account() {
    let (s, turn) = setup().await;
    assert_eq!(s.ask(1), Answer::Yes);
    s.refused(1, UpstreamRefusal::CredentialRefused, 401);
    s.k.harness(
        s.session,
        HarnessEvent::TurnResult {
            input: turn,
            is_error: true,
        },
    );

    let items = s.needs_you().await;
    assert_eq!(items.len(), 1, "{items:#?}");
    let item = &items[0];
    assert_eq!(item.reason, "credential_refused");
    assert_eq!(item.detail["account"], ACCOUNT);
    assert!(
        item.resolve.contains(&Resolve::Outside {
            action: "sign_in_again".into(),
            until: None
        }),
        "{item:?}"
    );

    let accounts = s.read("/api/accounts").await;
    let labels: Vec<&str> = accounts["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, [ACCOUNT, OTHER_ACCOUNT]);

    let go_on = offered(item, "account", json!(OTHER_ACCOUNT));
    let answer = s.command("continue-1", go_on).await;
    assert_eq!(answer["answer"], "admitted", "{answer}");
    let session = KSession(s.session);
    s.k.drive(move |k, now| {
        k.containment_returned(session, I1, ContainOutcome::Quiesced, now)
            .expect("the instance stopped")
    });

    // The owner's next message starts it.
    let id = s.session.to_string();
    let state = s.read(&format!("/api/sessions/{id}")).await;
    assert_eq!(state["session"]["pending"]["account"], OTHER_ACCOUNT);
    let next = json!({
        "method": "turn.submit", "session": id, "prompt": "go on",
        "expect": state["session"]["session_revision"],
    });
    s.command("turn-2", next).await;

    let log = s.k.log();
    assert_eq!(
        issued(&log),
        [
            (id.clone(), ACCOUNT.to_owned()),
            (id.clone(), OTHER_ACCOUNT.to_owned())
        ],
        "each launch's record names its account, in the same session"
    );
    let opening = last_of(&log, "session.opening");
    assert_eq!(opening["session"], json!(id));
    assert_eq!(opening["data"]["instance"], 2);
    assert_eq!(opening["data"]["start_kind"], "fresh");
    let items = s.needs_you().await;
    assert!(items.is_empty(), "a new launch settles it: {items:#?}");
}

/// The daily cap is set, changed and removed by the owner's commands, each
/// with a receipt that a repeated command gets again. Usage read through
/// the gateway is the kernel's count, and a spent budget and a reached cap
/// are each listed with their own reason.
#[tokio::test(flavor = "multi_thread")]
async fn the_daily_cap_has_receipts_and_usage_is_the_kernels_count() {
    let (s, _) = setup().await;
    let installation = async || s.read("/api/installation").await["installation"].clone();
    let i = installation().await;
    assert!(i.get("daily_cap").is_none(), "no cap until one is set: {i}");
    assert_eq!(i["day_count"], 0);

    let set = json!({"method": "budget.set_cap", "value": 2});
    let first = s.command("cap-1", set.clone()).await;
    assert_eq!(first["answer"], "admitted");
    let again = s.command("cap-1", set).await;
    assert_eq!(again["answer"], "duplicate");
    assert_eq!(again["receipt"], first["receipt"], "one receipt for one ID");
    assert_eq!(installation().await["daily_cap"], 2);

    assert_eq!(s.ask(1), Answer::Yes);
    assert_eq!(s.ask(2), Answer::Yes);
    assert!(matches!(s.ask(3), Answer::No(_)));
    let id = s.session.to_string();
    assert_eq!(installation().await["day_count"], 2);
    let state = s.read(&format!("/api/sessions/{id}")).await;
    assert_eq!(state["session"]["spent"], 2);
    let items = s.needs_you().await;
    assert_eq!(items.len(), 1, "{items:#?}");
    assert_eq!(items[0].reason, "daily_cap");

    let changed = s
        .command("cap-2", offered(&items[0], "value", json!(5)))
        .await;
    assert_eq!(changed["answer"], "admitted");
    assert_eq!(installation().await["daily_cap"], 5);
    assert!(s.needs_you().await.is_empty(), "the cap has room again");

    // The chat's own budget, spent, is another item with its own reason.
    let state = s.read(&format!("/api/sessions/{id}")).await;
    let budget = json!({
        "method": "budget.set_session", "session": id, "value": 2,
        "expect": state["session"]["session_revision"],
    });
    s.command("budget-1", budget).await;
    assert!(matches!(s.ask(4), Answer::No(_)));
    let items = s.needs_you().await;
    assert_eq!(items.len(), 1, "{items:#?}");
    assert_eq!(items[0].reason, "session_budget");
    s.command("budget-2", offered(&items[0], "value", json!(10)))
        .await;
    assert!(s.needs_you().await.is_empty());

    let removed = s
        .command("cap-3", json!({"method": "budget.set_cap", "value": null}))
        .await;
    assert_eq!(removed["answer"], "admitted");
    let i = installation().await;
    assert!(i.get("daily_cap").is_none(), "removed: {i}");
    assert_eq!(s.ask(5), Answer::Yes);
    assert_eq!(installation().await["day_count"], 3);
    assert_eq!(last_of(&s.k.log(), "budget.cap")["data"].get("value"), None);
}
