//! The tool provider against the real daemon: `mitzo-kerneld`'s own, in this
//! process, with its log on disk and the kernel's fake backend and harness in
//! place of a launcher. Its tool table is the one `mitzo-services tools`
//! prints. No model is called.

use std::collections::BTreeMap;

use mitzo_client_events::After;
use mitzo_client_transport::ids::{Digest as WireDigest, OpId, SessionId as WireSession};
use mitzo_client_transport::provider::{Invoke, ProviderRequest};
use mitzo_client_transport::wire::{
    Admitted, Command, Mode, ReadParams, ServeEntry, SessionConfig,
};
use mitzo_client_transport::{Client, ProviderInbound};
use mitzo_journal::FailStop;
use mitzo_kernel::fake::{FakeBackend, FakeRandom, FakeTransport, TransportHandle};
use mitzo_kernel::ids::{InstanceNo, OwnerId, ProviderName, SessionId, ToolName};
use mitzo_kernel::op::TurnState;
use mitzo_kernel::ports::{Account, DenyCode, HarnessAction, HarnessEvent, Outbound};
use mitzo_kernel::{Config as KernelConfig, Kernel};
use mitzo_kerneld::credentials;
use mitzo_kerneld::daemon::{Daemon, Effects, Options, system_clock};
use mitzo_kerneld::session::{self, HarnessSection};
use serde_json::{Value, json};

use super::knowledge::{DOCUMENTS, PATIENCE, Publisher, no_knowledge, revision};
use super::*;
use crate::knowledge::{Library, Source};
use crate::operations::{Answer, Outcome};
use crate::tools;
use crate::work_service::WorkService;

mod gws;
mod inbox;
mod search;
mod web;
pub(super) mod work;

const OWNER: &str = "owner";
const ACCOUNT: &str = "acct-a";
const MODEL: &str = "model-a";
const DEADLINE_MS: u64 = 600_000;

/// What the agent was told of a call: whether it succeeded and its text, or
/// why the kernel did not run it.
type Told = Result<(bool, String), DenyCode>;

/// The daemon, on a tool table and with one session whose turn is running.
struct Kerneld {
    owner: String,
    credential: String,
    /// The web provider's.
    web: String,
    /// The Google provider's.
    gws: String,
    /// The inbox's service's.
    service: String,
    harness: TransportHandle,
    daemon: Daemon,
    _dir: tempfile::TempDir,
}

impl Kerneld {
    fn new() -> Self {
        Self::with(tools::configured())
    }

    fn with(mitzo_tools: Value) -> Self {
        Self::with_deadline(mitzo_tools, DEADLINE_MS)
    }

    /// The same, where a provider has `provider_deadline_ms` for a call.
    fn with_deadline(mitzo_tools: Value, provider_deadline_ms: u64) -> Self {
        let section: HarnessSection = serde_json::from_value(json!({
            "kind": "claude-code",
            "program": "/opt/claude",
            "digest": format!("sha256:{}", "0".repeat(64)),
            "model": MODEL,
            "tools": ["read"],
            "mitzo_tools": mitzo_tools,
            "relay": {"base_url": "https://provider.example"},
        }))
        .expect("the harness section");
        let providers = [tools::PROVIDER, crate::web::PROVIDER, crate::gws::PROVIDER];
        let providers = providers.map(ProviderName::new);
        let providers = BTreeSet::from(providers);
        session::check_mitzo_tools(&section.mitzo_tools, &providers).expect("taken");
        let plan = session::plan(&section, DEADLINE_MS).expect("a plan");
        let manifest = session::manifest(&plan, &section).expect("a manifest");
        let kernel = KernelConfig {
            owner: OwnerId::new(OWNER),
            capacity: 32 << 20,
            reserve: Default::default(),
            network: None,
            manifests: BTreeMap::from([(session::HARNESS.to_owned(), manifest)]),
            accounts: BTreeSet::from([ACCOUNT.to_owned()]),
            services: BTreeMap::new(),
            max_id_draws: 4,
            max_served_names: 4,
            max_grant_all_ms: 3_600_000,
            launch_deadline_ms: DEADLINE_MS,
            providers,
            provider_deadline_ms,
            native_deadline_ms: DEADLINE_MS,
            cancel_deadline_ms: DEADLINE_MS,
            approval_expiry_ms: DEADLINE_MS,
            approval_expiry_by_tool: BTreeMap::new(),
            max_in_flight: 16,
            max_pending_approvals: 4,
            max_steers_per_turn: 3,
            steer_deadline_ms: DEADLINE_MS,
            budget_interval: 4,
            utc_offset_minutes: 0,
            writes: Default::default(),
        };

        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).expect("mode");
        let callers = credentials::Store::new(dir.path());
        let secret = |caller: &str| callers.add(caller).expect("added").1;
        let (owner, credential) = (secret("owner"), secret("provider:mitzo"));
        let (web, gws) = (secret("provider:web"), secret("provider:gws"));
        let service = secret("service:mitzo");
        let (backend, fake) = FakeBackend::new();
        fake.script(|s| {
            let usable = Account::usable(session::ANTHROPIC_KINDS[0]);
            s.accounts = BTreeMap::from([(ACCOUNT.to_owned(), usable)]);
        });
        let custodian = fake.custodian();
        let (transport, harness) = FakeTransport::new();
        let options = Options {
            data_dir: dir.path().to_owned(),
            kernel,
            hub: HubConfig::default(),
            server: ServerConfig {
                poll: Duration::from_millis(20),
                ..ServerConfig::default()
            },
            tick: Duration::from_millis(20),
            credential_poll: Duration::from_millis(40),
            latch: FailStop::isolated(),
            clock: system_clock(),
            diagnostics: Arc::new(|_| {}),
        };
        let daemon = Daemon::start_unattached(
            options,
            Box::new(move |_| Effects {
                backend: Box::new(backend),
                transport: Box::new(transport),
                random: Box::new(FakeRandom::default()),
                custodian: Box::new(custodian),
            }),
        )
        .expect("the daemon starts");
        Kerneld {
            owner: owner.to_string(),
            credential: credential.to_string(),
            web: web.to_string(),
            gws: gws.to_string(),
            service: service.to_string(),
            harness,
            daemon,
            _dir: dir,
        }
    }

    /// How a client reaches it, and how often one has.
    fn connector(&self) -> (crate::feed::Connect, Arc<AtomicUsize>) {
        let (server, opened) = (self.daemon.server().clone(), Arc::new(AtomicUsize::new(0)));
        let count = Arc::clone(&opened);
        let connect: crate::feed::Connect = Arc::new(move || {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
            server.attach(theirs)?;
            count.fetch_add(1, Ordering::SeqCst);
            Ok(ours)
        });
        (connect, opened)
    }

    fn client(&self) -> Client {
        let stream = (self.connector().0)().expect("connects");
        Client::from_stream(stream).expect("a client")
    }

    /// The provider `mitzo`, on `store`. Not started.
    fn services(&self, store: Store) -> Services {
        self.services_as(store, &self.credential)
    }

    fn services_as(&self, store: Store, credential: &str) -> Services {
        self.services_with(store, credential, None)
    }

    fn services_with(
        &self,
        store: Store,
        credential: &str,
        work_items: Option<WorkService>,
    ) -> Services {
        self.services_of(store, credential, work_items, None, None, None)
    }

    fn services_of(
        &self,
        store: Store,
        credential: &str,
        work_items: Option<WorkService>,
        knowledge: Option<Source>,
        web: Option<config::Web>,
        gws: Option<config::Gws>,
    ) -> Services {
        let provider = config::Provider {
            work_items,
            web,
            gws,
            ..self.provider(credential)
        };
        self.services_from(store, provider, knowledge)
    }

    /// The provider `mitzo`, and what sends the inbox's rows.
    fn services_sending(&self, store: Store) -> Services {
        let provider = config::Provider {
            inbox: Some(self.service.clone()),
            ..self.provider(&self.credential)
        };
        self.services_from(store, provider, None)
    }

    /// The provider `mitzo` alone, as it is configured.
    fn provider(&self, credential: &str) -> config::Provider {
        config::Provider {
            kernel_socket: PathBuf::new(),
            credential: credential.to_owned(),
            work_items: None,
            web: None,
            gws: None,
            inbox: None,
        }
    }

    fn services_from(
        &self,
        store: Store,
        provider: config::Provider,
        knowledge: Option<Source>,
    ) -> Services {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("runtime");
        let mut config = test_config(Path::new("/nonexistent/feed.sock"), &[]);
        config.provider = Some(provider);
        config.knowledge = knowledge;
        let (connect, opened) = self.connector();
        let registry = Registry::over_connectors(
            &config,
            Timing::test(),
            store,
            runtime.handle().clone(),
            Arc::new(|_| {}),
            nowhere(),
            connect,
        );
        Services {
            registry,
            opened,
            runtime,
        }
    }

    /// Stops `services`, and waits until the kernel knows.
    fn hears_it_stop(&self, services: &Services) {
        self.hears_stop_of(&tools::provider_name(), services);
    }

    /// Stops the provider `name`, the only one connected, and waits until the
    /// kernel knows. The daemon tells it before it forgets a connection. A call
    /// made sooner may be queued for the old connection, and is then taken back
    /// as `cancelled` (row 29), or be sent on it and get no answer.
    fn hears_stop_of(&self, name: &Name, services: &Services) {
        services.registry.stop(name).expect("stops");
        wait_until("the kernel to hear that it stopped", || {
            self.daemon.server().connection_count() == 0
        });
    }

    /// Runs `f` on the kernel's thread.
    fn drive<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Kernel<mitzo_journal::FileStorage>, u64) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        self.daemon
            .kernel()
            .drive(Box::new(move |k, now| tx.send(f(k, now)).expect("heard")))
            .expect("the kernel runs");
        rx.recv().expect("it ran")
    }

    fn harness(&self, session: SessionId, event: HarnessEvent) {
        self.drive(move |k, now| {
            k.harness(session, InstanceNo(1), event, now)
                .expect("taken");
        });
    }

    fn command(&self, id: String, command: Command) -> Admitted {
        let c = self.client();
        let generation = c
            .authenticate(CallerName::Owner, self.owner.as_str())
            .expect("the owner")
            .generation;
        let params = CommandParams {
            id: id.parse().expect("an ID"),
            owner: OWNER.parse().expect("an owner"),
            generation,
            command,
        };
        match c.command(&params).expect("answered") {
            CommandResult::Admitted { receipt } => receipt.admitted,
            other => panic!("{other:?}"),
        }
    }

    /// An open session in Auto mode with a running turn.
    fn session(&self, id: &str) -> SessionId {
        self.session_in(id, Mode::Auto)
    }

    /// An open session in `mode` with no turn, where the owner gave the grants
    /// `serves`.
    fn open(&self, id: &str, mode: Mode, serves: Vec<ServeEntry>) -> SessionId {
        let open = Command::SessionOpen {
            config: SessionConfig {
                harness: session::HARNESS.into(),
                account: ACCOUNT.into(),
                model: MODEL.into(),
                instructions: WireDigest([7; 32]),
                mode,
                overrides: None,
                budget: 100,
                grant_expiry: None,
                write_roots: Some(vec!["/workspace".into()]),
            },
            opened_for: None,
            serves,
        };
        let Admitted::Opened { session } = self.command(format!("open-{id}"), open) else {
            panic!("not opened");
        };
        let sid = SessionId(session.0);
        self.harness(sid, HarnessEvent::Ready);
        sid
    }

    /// The same as [`Self::session`], in `mode`.
    fn session_in(&self, id: &str, mode: Mode) -> SessionId {
        let sid = self.open(id, mode, Vec::new());
        let expect = self.drive(move |k, _| k.state().sessions[&sid].revision.0);
        let submit = Command::SubmitTurn {
            session: WireSession(sid.0),
            expect,
            prompt: "go".into(),
            start: None,
            seed: None,
            operation: None,
            expect_policy: None,
        };
        self.command(format!("turn-{id}"), submit);
        assert!(self.turn_runs(sid));
        sid
    }

    fn turn_runs(&self, session: SessionId) -> bool {
        self.drive(move |k, _| {
            let turn = k.state().sessions[&session].turn;
            turn.is_some_and(|t| k.state().turns[&t].state == TurnState::Running)
        })
    }

    /// The agent's call of `tool`, named `call`.
    fn call(&self, session: SessionId, call: &str, tool: &str, args: Value) {
        let event = HarnessEvent::InBand {
            call: call.into(),
            tool: ToolName::new(tool),
            args,
        };
        self.harness(session, event);
    }

    /// What the agent was told of `call`, once it was.
    fn told(&self, call: &str) -> Told {
        let find = || self.answers().into_iter().find(|(c, _)| c == call);
        wait_until(call, || find().is_some());
        find().expect("just seen").1
    }

    /// Each call the agent was given an answer to so far, and that answer.
    fn answers(&self) -> Vec<(String, Told)> {
        let answer = |action| match action {
            Outbound::Harness(HarnessAction::InBandResult {
                call, ok, content, ..
            }) => Some((call, Ok((ok, content)))),
            Outbound::Harness(HarnessAction::InBandNotRun { call, reason }) => {
                Some((call, Err(reason)))
            }
            _ => None,
        };
        let sent = self.harness.sent().into_iter();
        sent.filter_map(|s| answer(s.action)).collect()
    }

    /// The agent's call and its successful result.
    fn runs(&self, session: SessionId, call: &str, tool: &str, args: Value) -> String {
        self.call(session, call, tool, args);
        match self.told(call) {
            Ok((true, text)) => text,
            other => panic!("{call}: {other:?}"),
        }
    }

    /// The type and data of each event of `op`.
    fn events_of(&self, op: OpId) -> Vec<(String, Value)> {
        let mut events = self.events();
        events.retain(|e| e.1["op"] == json!(op));
        events
    }

    /// The type and data of every event, up to what the agent was last told.
    fn events(&self) -> Vec<(String, Value)> {
        // The agent is told before the event of it can be read. A drive
        // returns once every step before it can be.
        self.drive(|_, _| ());
        let c = self.client();
        c.authenticate(CallerName::Owner, self.owner.as_str())
            .expect("the owner");
        let page = c
            .read(&ReadParams {
                after: After::Start,
                filter: None,
                limit: None,
            })
            .expect("a page");
        assert_eq!(page.next, page.head, "one page holds the log");
        page.events
            .iter()
            .map(|e| serde_json::to_value(e).expect("encodes"))
            .map(|e| {
                let kind = e["type"].as_str().expect("a type").to_owned();
                (kind, e["data"].clone())
            })
            .collect()
    }

    /// A services process that takes the agent's next call and dies: it runs
    /// `dying` on the invoke, sends nothing, and its connection ends.
    fn taken_by_one_that_dies(&self, call: impl FnOnce(), dying: impl FnOnce(&Invoke)) -> Invoke {
        let c = self.client();
        let name = tools::provider_name();
        let (_, requests) = c
            .authenticate_provider(name, self.credential.as_str())
            .expect("the provider");
        call();
        let invoke = match requests.recv_timeout(Duration::from_secs(5)) {
            Some(ProviderInbound::Request(ProviderRequest::Invoke(i))) => i,
            other => panic!("{other:?}"),
        };
        dying(&invoke);
        c.close();
        invoke
    }
}

/// The services process's part that is under test.
struct Services {
    registry: Registry,
    opened: Arc<AtomicUsize>,
    runtime: tokio::runtime::Runtime,
}

impl Services {
    fn start(&self) {
        self.registry
            .start(&tools::provider_name())
            .expect("starts");
    }

    fn stop(&self) {
        self.registry.stop(&tools::provider_name()).expect("stops");
    }

    fn failed_with(&self, code: &str) {
        wait_until(code, || {
            let status = self.registry.status(&tools::provider_name());
            let error = status.expect("status").last_error;
            error.is_some_and(|e| e.starts_with(code))
        });
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        self.registry.stop_all();
    }
}

/// Runs a store's operation to its end, with no provider.
fn directly<T>(operation: impl Future<Output = Result<T, String>>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime")
        .block_on(operation)
        .expect("the store answers")
}

/// The answer of an operation that has ended.
pub(super) fn answered(outcome: Outcome) -> Answer {
    match outcome {
        Outcome::Answer(answer) => answer,
        begun => panic!("{begun:?}"),
    }
}

/// Waits until the kernel takes a call of `mitzo`'s, as it does once the
/// provider has connected, and gives the call's result.
fn once_connected(k: &Kerneld, session: SessionId, tool: &str, args: Value) -> String {
    static TRIES: AtomicUsize = AtomicUsize::new(0);
    let done = Mutex::new(None);
    wait_until("the provider to connect", || {
        let call = format!("try-{}", TRIES.fetch_add(1, Ordering::SeqCst));
        k.call(session, &call, tool, args.clone());
        match k.told(&call) {
            Ok((true, text)) => {
                *done.lock().expect("unpoisoned") = Some(text);
                true
            }
            Err(DenyCode::ProviderUnavailable) => false,
            other => panic!("{other:?}"),
        }
    });
    done.into_inner().expect("unpoisoned").expect("a result")
}

const NONE_SAVED: &str = "This session has saved no handover.";

/// The whole path: an agent's calls, through the kernel, to their effects and
/// back. A session gets its own handover and no other's.
#[test]
fn an_agent_saves_its_handover_and_reads_it_back() {
    let k = Kerneld::new();
    let services = k.services(Store::memory());
    services.start();
    let (a, b) = (k.session("a"), k.session("b"));
    assert_eq!(
        once_connected(&k, a, "handover_read", json!({})),
        NONE_SAVED
    );

    let saved = k.runs(a, "w1", "handover_write", json!({"text": "next: tests"}));
    assert!(saved.starts_with("Saved as revision 1."), "{saved}");
    let saved = k.runs(a, "w2", "handover_write", json!({"text": "next: docs"}));
    assert!(saved.starts_with("Saved as revision 2."), "{saved}");
    assert_eq!(k.runs(a, "r1", "handover_read", json!({})), "next: docs");
    assert_eq!(k.runs(a, "r2", "handover_read", json!({"from": 6})), "docs");
    assert_eq!(k.runs(b, "r3", "handover_read", json!({})), NONE_SAVED);

    // Arguments that do not fit change nothing, and the agent hears why.
    k.call(a, "w3", "handover_write", json!({"txt": "x"}));
    let (ok, why) = k.told("w3").expect("run");
    assert!(!ok && why.contains("unknown field `txt`"), "{why}");
    assert_eq!(k.runs(a, "r4", "handover_read", json!({})), "next: docs");
    assert!(k.turn_runs(a));
}

/// Slice 15's first test. The process dies after a call's effect and before
/// its answer. The call has one effect, whether it is made again or the
/// kernel asks, and the agent gets the result of the first.
#[test]
fn a_handler_killed_after_its_effect_and_called_again_has_one_effect() {
    let k = Kerneld::new();
    let store = Store::memory();
    let a = k.session("a");
    let invoke = k.taken_by_one_that_dies(
        || k.call(a, "w1", "handover_write", json!({"text": "one"})),
        |i| {
            let first = answered(directly(store.run(i, 0, &no_knowledge())));
            assert!(first.ok, "{first:?}");
            let again = answered(directly(store.run(i, 0, &no_knowledge())));
            assert_eq!(again, first, "called again");
        },
    );

    let services = k.services(store);
    services.start();
    let (ok, text) = k.told("w1").expect("run");
    assert!(ok && text.starts_with("Saved as revision 1."), "{text}");
    let kinds: Vec<_> = k.events_of(invoke.op).into_iter().map(|e| e.0).collect();
    assert_eq!(kinds, ["op.proposed", "op.dispatching", "op.completed"]);
    let saved = k.runs(a, "w2", "handover_write", json!({"text": "two"}));
    assert!(saved.starts_with("Saved as revision 2."), "{saved}");
}

/// The process dies before a call's effect. The kernel is told that the call
/// was not applied, so its outcome is known, and the call can no longer run.
#[test]
fn a_call_that_never_ran_is_reported_so_and_cannot_run_later() {
    let k = Kerneld::new();
    let store = Store::memory();
    let a = k.session("a");
    let invoke = k.taken_by_one_that_dies(
        || k.call(a, "w1", "handover_write", json!({"text": "one"})),
        |_| {},
    );

    let services = k.services(store.clone());
    services.start();
    let (ok, text) = k.told("w1").expect("an answer");
    assert!(!ok && text.contains("never ran"), "{text}");
    let (kind, data) = k.events_of(invoke.op).pop().expect("its last event");
    assert_eq!(kind, "op.failed");
    assert_eq!(data["not_applied"], json!(true), "{data}");

    let late = answered(directly(store.run(&invoke, 0, &no_knowledge())));
    assert_eq!((late.ok, late.content), (false, text));
    assert_eq!(k.runs(a, "r1", "handover_read", json!({})), NONE_SAVED);
}

/// While services are down the kernel denies the call and the turn goes on.
/// Once they are back, the next call runs.
#[test]
fn while_services_are_down_a_call_is_denied_and_the_turn_goes_on() {
    let k = Kerneld::new();
    let services = k.services(Store::memory());
    let a = k.session("a");
    let write = json!({"text": "x"});
    k.call(a, "w1", "handover_write", write.clone());
    assert_eq!(k.told("w1"), Err(DenyCode::ProviderUnavailable));
    assert!(k.turn_runs(a));

    services.start();
    let saved = once_connected(&k, a, "handover_write", write.clone());
    assert!(saved.starts_with("Saved as revision 1."), "{saved}");

    k.hears_it_stop(&services);
    k.call(a, "w2", "handover_write", write);
    assert_eq!(k.told("w2"), Err(DenyCode::ProviderUnavailable));
    assert!(k.turn_runs(a));
}

/// A new kernel data directory numbers its sessions from the start again. Its
/// first session has the old first one's number, and must not read what that
/// one saved. No tool runs until the owner has emptied the tables.
#[test]
fn a_replaced_data_directory_gets_nothing_of_the_old_ones() {
    let store = Store::memory();
    let old = Kerneld::new();
    let first = old.session("a");
    let services = old.services(store.clone());
    services.start();
    let secret = json!({"text": "the old one's"});
    once_connected(&old, first, "handover_write", secret);
    // The same directory's provider comes back as often as it likes.
    old.hears_it_stop(&services);
    services.start();
    let read = once_connected(&old, first, "handover_read", json!({}));
    assert_eq!(read, "the old one's");
    services.stop();

    let new = Kerneld::new();
    let again = new.session("a");
    assert_eq!(first, again, "the numbers start again");
    // The old credential is not one of its own.
    let services = new.services_as(store.clone(), &old.credential);
    services.start();
    services.failed_with("caller_refused");
    services.stop();
    // With its own, the services process does not connect, and says why.
    let services = new.services(store.clone());
    services.start();
    services.failed_with("kernel_store_changed");
    new.call(again, "r1", "handover_read", json!({}));
    assert_eq!(new.told("r1"), Err(DenyCode::ProviderUnavailable));
    assert!(new.turn_runs(again));
    assert_eq!(services.opened.load(Ordering::SeqCst), 0);
    services.stop();

    // With the tables emptied, it runs.
    let services = new.services(Store::memory());
    services.start();
    let read = once_connected(&new, again, "handover_read", json!({}));
    assert_eq!(read, NONE_SAVED);
}

/// A name in neither table is refused by the kernel. One that `kerneld.json`
/// still has and this build does not is refused here.
#[test]
fn a_tool_missing_from_the_table_cannot_be_called() {
    let mut table = tools::configured();
    let mut stale = table[1].clone();
    stale["name"] = json!("handover_burn");
    table.as_array_mut().expect("a list").push(stale);
    let k = Kerneld::with(table);
    let services = k.services(Store::memory());
    services.start();
    let a = k.session("a");
    once_connected(&k, a, "handover_read", json!({}));

    k.call(a, "c1", "handover_burn", json!({"text": "x"}));
    let (ok, why) = k.told("c1").expect("reached the provider");
    assert!(!ok);
    assert_eq!(why, "There is no tool named \"handover_burn\".");
    k.call(a, "c2", "work_burn", json!({}));
    assert_eq!(k.told("c2"), Err(DenyCode::UnknownTool));
    assert_eq!(k.runs(a, "r1", "handover_read", json!({})), NONE_SAVED);
    assert!(k.turn_runs(a));
}

/// With its store down the provider does not connect, so a call is denied at
/// once instead of waiting for its deadline.
#[test]
fn a_provider_whose_store_is_down_does_not_connect() {
    let k = Kerneld::new();
    let nowhere = crate::store::local_database("host=/nonexistent user=mitzo_services dbname=x")
        .expect("a local database");
    let services = k.services(Store::postgres(nowhere, Arc::new(|_| {})));
    services.start();
    services.failed_with("store_unavailable");
    let a = k.session("a");
    k.call(a, "r1", "handover_read", json!({}));
    assert_eq!(k.told("r1"), Err(DenyCode::ProviderUnavailable));
    assert_eq!(services.opened.load(Ordering::SeqCst), 0);
}

/// The owner's credential does not work as the provider's.
#[test]
fn a_credential_that_is_not_the_providers_is_refused_and_reported() {
    let k = Kerneld::new();
    let services = k.services_as(Store::memory(), &k.owner);
    services.start();
    services.failed_with("caller_refused");
}

/// A call as the kernel sends one.
fn invoke(n: u64, deadline: u64, tool: &str, args: Value) -> Invoke {
    Invoke {
        op: OpId { generation: 1, n },
        session: WireSession(u64::MAX),
        tool: tool.into(),
        args,
        deadline,
    }
}

fn write(n: u64, deadline: u64, text: &str) -> Invoke {
    invoke(n, deadline, "handover_write", json!({"text": text}))
}

/// The rules of `operations`, on either store.
pub(super) async fn each_operation_has_one_effect(store: Store) {
    let run = async |i: &Invoke| {
        let outcome = store.run(i, 1_000, &no_knowledge()).await;
        answered(outcome.expect("the store answers"))
    };
    let settle = async |i: &Invoke| answered(store.settle(i.op).await.expect("the store answers"));
    let saved = async || {
        let read = invoke(99, 2_000, "handover_read", json!({}));
        let text = run(&read).await.content;
        store.forget(read.op).await.expect("the store answers");
        text
    };
    let refused = |a: &Answer, why: &str| !a.ok && a.content.contains(why);

    // Once, however often it is called or asked about.
    let first = write(1, 2_000, "one \u{20ac}");
    let answer = run(&first).await;
    assert!(answer.ok && answer.content.starts_with("Saved as revision 1."));
    assert_eq!(run(&first).await, answer);
    assert_eq!(settle(&first).await, answer);
    assert_eq!(saved().await, "one \u{20ac}");

    // The same ID on another call is not the same call.
    let other = write(1, 3_000, "another");
    assert!(refused(&run(&other).await, "Another call is recorded"));
    assert!(refused(&run(&other).await, "Another call is recorded"));
    assert_eq!(saved().await, "one \u{20ac}");

    // Settled first: it never runs, also after the kernel has the answer.
    let never = write(2, 2_000, "never");
    assert!(refused(&settle(&never).await, "never ran"));
    store.forget(never.op).await.expect("the store answers");
    assert!(refused(&run(&never).await, "never ran"));

    // At its deadline it is too late, and it stays so.
    let late = write(3, 1_000, "late");
    assert!(refused(&run(&late).await, "time ran out"));
    let earlier = store.run(&late, 0, &no_knowledge()).await;
    let earlier = answered(earlier.expect("the store answers"));
    assert!(refused(&earlier, "time ran out"));

    // A refusal is recorded whatever the agent sent.
    let odd = invoke(5, 2_000, "handover_write", json!({"a\0b": 1}));
    assert!(refused(&run(&odd).await, "unknown field `a\u{fffd}b`"));

    // Nothing above but the first call changed anything.
    let next = run(&write(4, 2_000, "two")).await;
    assert!(next.content.starts_with("Saved as revision 2."), "{next:?}");
    assert_eq!(saved().await, "two");
}

/// The first credential taken is the one the tables are for.
pub(super) async fn the_tables_belong_to_the_first_credential(store: Store) {
    let is_for = async |c: &str| store.is_for(c).await.expect("the store answers");
    let claim = async |c: &str| store.claim(c).await.expect("the store answers");
    assert!(is_for("one").await && is_for("two").await);
    assert!(claim("one").await && claim("one").await);
    assert!(!claim("two").await && !is_for("two").await);
    assert!(is_for("one").await);
}

#[tokio::test]
async fn the_tables_belong_to_the_first_credential_in_memory() {
    the_tables_belong_to_the_first_credential(Store::memory()).await;
}

#[tokio::test]
async fn each_operation_has_one_effect_in_memory() {
    each_operation_has_one_effect(Store::memory()).await;
}

/// A handover longer than one result, saved and read on to its end.
pub(super) async fn a_long_handover_is_read_in_parts(store: Store) {
    let whole = "\u{20ac}uro ".repeat(4_000);
    let run = async |i: Invoke| {
        let outcome = store.run(&i, 0, &no_knowledge()).await;
        answered(outcome.expect("the store answers"))
    };
    assert!(run(write(1, 2_000, &whole)).await.ok);
    let limit = tools::find("handover_read").expect("there").result_limit;
    let (mut read, mut n) = (String::new(), 1);
    loop {
        n += 1;
        let args = json!({"from": read.len()});
        let part = run(invoke(n, 2_000, "handover_read", args)).await.content;
        assert!(part.len() <= limit);
        match part.split_once("\n[Cut here.") {
            Some((shown, _)) => read += shown,
            None => {
                read += &part;
                break;
            }
        }
    }
    assert_eq!(read, whole);
    let past = json!({"from": whole.len()});
    let end = run(invoke(n + 1, 2_000, "handover_read", past)).await;
    assert_eq!(
        end.content,
        format!("The handover ends at byte {}.", whole.len())
    );
    // Inside the first character.
    let inside = run(invoke(n + 2, 2_000, "handover_read", json!({"from": 1}))).await;
    assert!(inside.content.starts_with("\u{20ac}uro"));
}

#[tokio::test]
async fn a_long_handover_is_read_in_parts_in_memory() {
    a_long_handover_is_read_in_parts(Store::memory()).await;
}

/// Slice 17: the read tool answers from the latest publication and names its
/// revision, also in the turn in which a new one is published. Without one it
/// says so, and the turn goes on.
#[test]
fn an_agent_reads_the_owners_knowledge_from_the_latest_publication() {
    let k = Kerneld::new();
    let publisher = Publisher::new();
    let knowledge = Some(publisher.source());
    let services = k.services_of(Store::memory(), &k.credential, None, knowledge, None, None);
    services.start();
    let a = k.session("a");
    once_connected(&k, a, "handover_read", json!({}));

    k.call(a, "k1", "knowledge_read", json!({}));
    let (ok, why) = k.told("k1").expect("run");
    assert!(!ok && why.contains("no verified publication"), "{why}");
    assert!(k.turn_runs(a));

    let lamp = json!({"path": "guides/lamp.md"});
    publisher.publish('a', DOCUMENTS);
    let read = k.runs(a, "k2", "knowledge_read", lamp.clone());
    assert!(read.starts_with(&format!("Revision {} of", revision('a'))));
    assert!(read.contains("Light it at dusk."), "{read}");

    publisher.publish(
        'b',
        &[("guides/lamp.md", "# The lamp\n\nIt is electric now.\n")],
    );
    let read = k.runs(a, "k3", "knowledge_read", lamp);
    assert!(read.starts_with(&format!("Revision {} of", revision('b'))));
    assert!(read.contains("It is electric now."), "{read}");
}

/// An answer is recorded as any other: called again, it is the first one,
/// whatever was published since. A refusal is kept too.
pub(super) async fn a_read_of_knowledge_is_recorded(store: Store) {
    let publisher = Publisher::new();
    let library = Library::new(Some(publisher.source()), Arc::new(|_| {}), PATIENCE);
    let library = Arc::new(library);
    let run = async |n| {
        let call = invoke(n, 2_000, "knowledge_read", json!({"find": "dusk"}));
        let outcome = store.run(&call, 0, &library).await;
        answered(outcome.expect("the store answers"))
    };
    let none = run(1).await;
    assert!(!none.ok && none.content.contains("no verified publication"));
    publisher.publish('a', DOCUMENTS);
    assert_eq!(run(1).await, none);
    let found = run(2).await;
    assert!(found.ok && found.content.contains("Light it at dusk."));
    publisher.publish('b', DOCUMENTS);
    assert_eq!(run(2).await, found);
    assert!(run(3).await.content.contains(&revision('b')));
}

#[tokio::test]
async fn a_read_of_knowledge_is_recorded_in_memory() {
    a_read_of_knowledge_is_recorded(Store::memory()).await;
}
