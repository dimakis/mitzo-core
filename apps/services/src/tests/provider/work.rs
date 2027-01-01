//! The tools for work items (slice 16), through the real daemon and against a
//! stub of the work-item service. The stub keeps the service's rules: a
//! change names the revision it expects, a request ID seen before gets its
//! first receipt, and the receipt is looked for before anything else. It can
//! also lose a request or an answer.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};

use super::*;
use crate::tools::RESULT_LIMIT_MAX;
use crate::work::Ask;
use crate::work_service::{Asked, WorkService, answer};

const SECRET: &str = "services-secret";

/// What goes wrong with one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// It is lost before the service does it.
    LosesRequest,
    /// It is done, and the answer is lost.
    LosesAnswer,
    /// It is done, and the service then fails.
    FailsAfter,
    /// It is refused, and an earlier copy of it, which was lost, is done
    /// right after.
    OvertakesEarlier,
}

#[derive(Debug, Clone)]
struct StubItem {
    title: String,
    goal: String,
    status: String,
    revision: u64,
    /// Each update's request ID, note and the two states.
    updates: Vec<[String; 4]>,
}

#[derive(Default)]
struct State {
    items: BTreeMap<String, StubItem>,
    /// Each document's revisions, oldest first.
    documents: BTreeMap<String, Vec<Vec<u8>>>,
    receipts: BTreeMap<String, (Value, Value)>,
    /// Every request that came, with its body.
    requests: Vec<(String, Value)>,
    /// What goes wrong with the next requests, one each.
    faults: VecDeque<Fault>,
    /// Every request is lost once the faults are used up.
    gone: bool,
    revisions: u64,
}

fn refuse(status: u16, error: &str) -> (u16, Value) {
    (status, json!({"ok": false, "error": error}))
}

impl State {
    fn item(&self, id: &str) -> Value {
        let i = &self.items[id];
        let updates: Vec<_> = i
            .updates
            .iter()
            .rev()
            .map(|[request, note, old, new]| {
                json!({
                    "sessionId": "writer", "requestId": request, "note": note,
                    "oldStatus": old, "status": new, "createdAt": "2027-01-01T00:00:00Z",
                })
            })
            .collect();
        json!({
            "id": id, "workLevel": "slice", "summary": i.title, "status": i.status,
            "parentId": null, "intent": i.goal, "rationale": "", "acceptanceCriteria": ["It works"],
            "updatedAt": "2027-01-01T00:00:00Z", "revision": format!("{:064x}", i.revision),
            "children": [], "updates": updates,
        })
    }

    /// A change, by the service's rules.
    fn change(&mut self, body: &Value) -> (u16, Value) {
        let request = body["requestId"].as_str().expect("a request ID").to_owned();
        if let Some((first, receipt)) = self.receipts.get(&request) {
            if first != body {
                return refuse(409, "Update request identity reused with different input");
            }
            return (200, receipt.clone());
        }
        let id = body["itemId"].as_str().expect("an item").to_owned();
        let Some(item) = self.items.get_mut(&id) else {
            return refuse(404, "Work item not found");
        };
        if body["expectedRevision"] != json!(format!("{:064x}", item.revision)) {
            return refuse(409, "Work item changed; read it again before updating");
        }
        let text = |field: &str| body[field].as_str().map(str::to_owned);
        let old = item.status.clone();
        item.status = text("status").unwrap_or(old.clone());
        item.title = text("summary").unwrap_or(item.title.clone());
        let note = text("note").expect("a note");
        let update = [request.clone(), note, old, item.status.clone()];
        item.updates.push(update);
        self.revisions += 1;
        item.revision = self.revisions;
        let receipt = json!({"ok": true, "item": self.item(&id), "update": {}});
        self.receipts
            .insert(request, (body.clone(), receipt.clone()));
        (200, receipt)
    }

    fn range(&self, body: &Value) -> (u16, Value) {
        let id = body["id"].as_str().expect("a document");
        let Some(revisions) = self.documents.get(id) else {
            return refuse(404, "Artifact not found");
        };
        let number = |field: &str| body[field].as_u64().map(|n| n as usize);
        let revision = number("revision").unwrap_or(revisions.len());
        let bytes = &revisions[revision - 1];
        let offset = number("offset").expect("an offset");
        let end = bytes.len().min(offset + number("limit").expect("a limit"));
        let (encoding, content) = match std::str::from_utf8(&bytes[offset..end]) {
            Ok(text) => ("utf8", text.to_owned()),
            Err(_) => {
                use base64::Engine as _;
                let engine = base64::engine::general_purpose::STANDARD;
                ("base64", engine.encode(&bytes[offset..end]))
            }
        };
        let artifact = json!({
            "id": id, "itemId": "a1", "filename": "plan.md", "title": "The plan",
            "revision": revision, "sha256": "", "size": bytes.len(), "createdAt": "",
            "encoding": encoding, "content": content, "offset": offset,
            "nextOffset": (end < bytes.len()).then_some(end),
        });
        (200, json!({"ok": true, "artifact": artifact}))
    }

    fn answer(&mut self, operation: &str, body: &Value) -> (u16, Value) {
        match operation {
            "items/list" => {
                let words = body["query"].as_str().unwrap_or_default();
                let items: Vec<_> = self
                    .items
                    .iter()
                    .filter(|(_, i)| i.title.contains(words))
                    .map(|(id, i)| {
                        json!({
                            "id": id, "summary": i.title, "summaryTruncated": false,
                            "status": i.status, "parentId": null, "updatedAt": null,
                            "effectiveDisposition": "active", "workLevel": "slice", "childCount": 0,
                        })
                    })
                    .collect();
                (200, json!({"ok": true, "items": items, "nextCursor": null}))
            }
            "items/get" => {
                let id = body["itemId"].as_str().expect("an item");
                if !self.items.contains_key(id) {
                    return refuse(404, "Work item not found");
                }
                (200, json!({"ok": true, "item": self.item(id)}))
            }
            "items/edit" | "items/update" => self.change(body),
            "artifacts/find" => {
                let all: Vec<_> = self
                    .documents
                    .iter()
                    .map(|(id, revisions)| {
                        json!({
                            "id": id, "itemId": "a1", "filename": "plan.md", "title": "The plan",
                            "revision": revisions.len(), "sha256": "", "createdAt": "",
                            "size": revisions.last().map_or(0, Vec::len),
                        })
                    })
                    .collect();
                (200, json!({"ok": true, "artifacts": all}))
            }
            "artifacts/read" => self.range(body),
            _ => refuse(404, "Not found"),
        }
    }

    /// The same, with the next fault. `None`: no answer is sent.
    fn handle(&mut self, operation: &str, token: &str, body: &Value) -> Option<(u16, Value)> {
        self.requests.push((operation.to_owned(), body.clone()));
        if token != SECRET {
            return Some(refuse(401, "Internal token required"));
        }
        match self.faults.pop_front() {
            Some(Fault::LosesRequest) => None,
            Some(Fault::LosesAnswer) => {
                self.answer(operation, body);
                None
            }
            Some(Fault::FailsAfter) => {
                self.answer(operation, body);
                Some(refuse(503, "Work item service unavailable"))
            }
            Some(Fault::OvertakesEarlier) => {
                self.answer(operation, body);
                Some(refuse(409, "Unfinished milestones; complete them first"))
            }
            None if self.gone => None,
            None => Some(self.answer(operation, body)),
        }
    }
}

/// The service, on a port of its own, until it is dropped.
struct Stub {
    state: Arc<Mutex<State>>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Stub {
    /// One item, `a1`, with one document, `d1`.
    fn new() -> Self {
        let stub = Self::empty();
        {
            let mut s = stub.state();
            let item = StubItem {
                title: "Build the tools".into(),
                goal: "Agents change items".into(),
                status: "active".into(),
                revision: 0,
                updates: Vec::new(),
            };
            s.items.insert("a1".into(), item);
            s.documents.insert("d1".into(), vec![b"The plan.".to_vec()]);
        }
        stub
    }

    fn empty() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let addr = listener.local_addr().expect("an address");
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (theirs, stopping) = (Arc::clone(&state), Arc::clone(&stop));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::SeqCst) {
                    return;
                }
                serve(stream.expect("a connection"), &theirs);
            }
        });
        Stub { state, addr, stop }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("unpoisoned")
    }

    fn service(&self) -> WorkService {
        self.service_as(SECRET)
    }

    fn service_as(&self, credential: &str) -> WorkService {
        WorkService::new(&format!("http://{}/work-items", self.addr), credential).expect("a URL")
    }

    fn faults(&self, faults: &[Fault]) {
        self.state().faults = faults.iter().copied().collect();
    }

    fn revision(&self) -> String {
        format!("{:064x}", self.state().items["a1"].revision)
    }

    /// Today's app, or anybody else, changes the item.
    fn another_writes(&self, note: &str) {
        let body = json!({
            "itemId": "a1", "requestId": format!("other-{note}"), "note": note,
            "expectedRevision": self.revision(),
        });
        let (status, _) = self.state().change(&body);
        assert_eq!(status, 200);
    }

    /// The notes of the item's updates, oldest first: each change made, once.
    fn notes(&self) -> Vec<String> {
        let s = self.state();
        s.items["a1"].updates.iter().map(|u| u[1].clone()).collect()
    }

    /// The changes that were asked for, each time.
    fn changes(&self) -> Vec<Value> {
        let s = self.state();
        let asked = s.requests.iter();
        asked
            .filter(|(operation, _)| operation == "items/update" || operation == "items/edit")
            .map(|(_, body)| body.clone())
            .collect()
    }

    /// The operation that asked for the last change.
    fn last_op(&self) -> OpId {
        let changes = self.changes();
        let id = changes.last().expect("a change")["requestId"].clone();
        let id = id.as_str().expect("an ID");
        let op = id.split('-').nth(1).expect("session, operation, deadline");
        op.parse().expect("an operation")
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the listener, which then sees that it is to stop.
        let _woken = TcpStream::connect(self.addr);
    }
}

/// Reads one request, and answers it or closes the connection.
fn serve(mut stream: TcpStream, state: &Mutex<State>) {
    let mut read = Vec::new();
    let mut chunk = [0; 4096];
    let mut more = |read: &mut Vec<u8>| {
        let n = stream.read(&mut chunk).unwrap_or(0);
        read.extend_from_slice(&chunk[..n]);
        n > 0
    };
    let head = loop {
        if let Some(at) = read.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if !more(&mut read) {
            return;
        }
    };
    let lines = String::from_utf8(read[..head].to_vec()).expect("a head");
    let header = |name: &str| {
        lines.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
        })
    };
    let length: usize = header("content-length")
        .and_then(|n| n.parse().ok())
        .expect("a length");
    while read.len() < head + length {
        if !more(&mut read) {
            return;
        }
    }
    let path = lines.split(' ').nth(1).expect("a path");
    let operation = path.strip_prefix("/work-items/").expect("the base path");
    let token = header("x-internal-token").unwrap_or_default();
    let body = serde_json::from_slice(&read[head..]).expect("JSON");
    let answer = state
        .lock()
        .expect("unpoisoned")
        .handle(operation, &token, &body);
    if let Some((status, body)) = answer {
        let body = body.to_string();
        let text = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
             connection: close\r\n\r\n{body}",
            body.len()
        );
        // A caller that has gone hears nothing.
        let _sent = stream.write_all(text.as_bytes());
    }
}

/// What the tool gives for `args`.
fn change(stub: &Stub, note: &str) -> Value {
    json!({"item": "a1", "revision": stub.revision(), "note": note})
}

fn with_work(k: &Kerneld, store: Store, stub: &Stub) -> Services {
    k.services_with(store, &k.credential, Some(stub.service()))
}

/// The kernel, the provider and the stub, with a turn running and the provider
/// connected.
fn running() -> (Stub, Kerneld, Services, SessionId) {
    let (stub, k) = (Stub::new(), Kerneld::new());
    let services = with_work(&k, Store::memory(), &stub);
    services.start();
    let a = k.session("a");
    once_connected(&k, a, "work_search", json!({}));
    (stub, k, services, a)
}

#[test]
fn an_agent_finds_reads_and_changes_an_item() {
    let (stub, k, _services, a) = running();
    let found = k.runs(a, "s1", "work_search", json!({"words": "tools"}));
    assert_eq!(found, "- a1 (slice, active): Build the tools");
    let none = k.runs(a, "s2", "work_search", json!({"words": "x"}));
    assert_eq!(none, "No item was found.");

    let revision = stub.revision();
    assert_eq!(
        k.runs(a, "r1", "work_read", json!({"item": "a1"})),
        format!(
            "Work item a1, revision {revision}\nTitle: Build the tools\nLevel: slice\nStatus: \
             active\nGoal: Agents change items\nCriteria:\n- It works"
        )
    );

    let mut done = change(&stub, "Tested.");
    done["status"] = json!("completed");
    let saved = k.runs(a, "u1", "work_update", done);
    let revision = stub.revision();
    assert_eq!(
        saved,
        format!("Saved. Item a1 is completed, at revision {revision}.")
    );
    // The next change goes on from the revision that this one gave.
    let brief = json!({"item": "a1", "revision": revision, "note": "Renamed.", "title": "Tools"});
    k.runs(a, "u2", "work_update", brief);
    assert_eq!(stub.notes(), ["Tested.", "Renamed."]);
    let read = k.runs(a, "r2", "work_read", json!({"item": "a1"}));
    assert!(read.contains("\nTitle: Tools\n"), "{read}");
    assert!(read.contains(", active to completed: Tested."), "{read}");
    // The item's history names the session.
    let changes = stub.changes();
    let id = changes[0]["requestId"].as_str().expect("an ID");
    assert!(id.starts_with(&format!("s{}-g", a.0)), "{id}");

    let listed = k.runs(a, "d1", "document_read", json!({"item": "a1"}));
    assert_eq!(
        listed,
        "1 document\n- d1, revision 1, plan.md (9 bytes): The plan"
    );
    let read = k.runs(a, "d2", "document_read", json!({"document": "d1"}));
    assert_eq!(read, "Document d1, revision 1, plan.md, 9 bytes\nThe plan.");

    k.call(a, "r3", "work_read", json!({"item": "zz"}));
    let (ok, why) = k.told("r3").expect("run");
    assert!(!ok && why.starts_with("not_found: "), "{why}");
    assert!(k.turn_runs(a));
}

/// Row 16: a change against a stale revision returns a typed conflict, and a
/// write made by today's app in between is not overwritten.
#[test]
fn a_change_against_a_stale_revision_is_a_conflict_and_overwrites_nothing() {
    let (stub, k, _services, a) = running();
    let mut stale = change(&stub, "From the agent.");
    stale["title"] = json!("The agent's title");
    stub.another_writes("From today's app.");

    k.call(a, "u1", "work_update", stale);
    let (ok, why) = k.told("u1").expect("run");
    assert!(!ok);
    assert!(why.starts_with("conflict: Nothing was changed. "), "{why}");
    assert!(why.contains("work_read"), "it says what to do: {why}");
    assert_eq!(stub.notes(), ["From today's app."]);
    assert_eq!(stub.state().items["a1"].title, "Build the tools");
    let (kind, data) = k.events_of(stub.last_op()).pop().expect("its last event");
    assert_eq!(kind, "op.failed");
    assert_eq!(data["not_applied"], json!(true), "{data}");

    // Read again and made again, it holds both.
    k.runs(a, "u2", "work_update", change(&stub, "From the agent."));
    assert_eq!(stub.notes(), ["From today's app.", "From the agent."]);
}

/// Reads to the end, from where each cut result says.
fn read_on(k: &Kerneld, a: SessionId, tool: &str, first: Value, revision: &Value) -> String {
    let (mut whole, mut args) = (String::new(), first);
    for n in 0.. {
        let part = k.runs(a, &format!("{tool}-{n}"), tool, args.clone());
        assert!(part.len() <= RESULT_LIMIT_MAX);
        let (head, text) = part.split_once('\n').expect("the revision's line");
        assert!(head.contains(", revision "), "{head}");
        let Some((shown, line)) = text.rsplit_once("\n[Cut here.") else {
            assert!(n > 0, "nothing was cut");
            return whole + text;
        };
        whole += shown;
        let digits = |c: &char| c.is_ascii_digit();
        let from = line.split_once("from=").expect("where to read on").1;
        let from: String = from.chars().take_while(digits).collect();
        args["from"] = json!(from.parse::<usize>().expect("a number"));
        args["revision"] = revision.clone();
    }
    unreachable!("the loop returns")
}

/// Row 16: a result over the bound is cut, and a ranged read returns the rest.
#[test]
fn a_result_over_the_limit_is_cut_and_read_on_to_its_end() {
    let (stub, k, _services, a) = running();
    let long = "\u{20ac}uro ".repeat(3_000);
    {
        let mut s = stub.state();
        s.items.get_mut("a1").expect("there").goal = long.clone();
        let revisions = s.documents.get_mut("d1").expect("there");
        *revisions = vec![format!("x{long}").into_bytes(), b"Shorter now.".to_vec()];
    }

    let revision = json!(stub.revision());
    let item = read_on(&k, a, "work_read", json!({"item": "a1"}), &revision);
    assert!(item.starts_with("Title: Build the tools\n"));
    assert!(item.contains(&format!("\nGoal: {long}\nCriteria:\n- It works")));

    // The first revision, whose latest is another.
    let first = json!({"document": "d1", "revision": 1});
    let document = read_on(&k, a, "document_read", first, &json!(1));
    assert_eq!(document, format!("x{long}"));

    // An item that has changed is not read on as if it had not.
    stub.another_writes("In between.");
    let rest = json!({"item": "a1", "from": 7_000, "revision": revision});
    k.call(a, "r1", "work_read", rest);
    let (ok, why) = k.told("r1").expect("run");
    assert!(!ok && why.starts_with("conflict: "), "{why}");
}

/// A change whose answer was lost is asked again with the same request, and is
/// made once. The agent gets the result of the first.
#[test]
fn a_change_whose_answer_was_lost_is_made_once() {
    let (stub, k, _services, a) = running();
    for (n, fault) in [Fault::LosesRequest, Fault::LosesAnswer, Fault::FailsAfter]
        .into_iter()
        .enumerate()
    {
        let (call, note) = (format!("u{n}"), format!("{fault:?}"));
        stub.faults(&[fault]);
        k.runs(a, &call, "work_update", change(&stub, &note));
        assert_eq!(stub.notes().len(), n + 1, "{note}");
        assert_eq!(stub.notes()[n], note);
        let changes = stub.changes();
        let [.., first, second] = &changes[..] else {
            panic!("{note}: {} request(s)", changes.len());
        };
        assert_eq!(first, second, "{note}");
        let events = k.events_of(stub.last_op());
        let kinds: Vec<_> = events.iter().map(|e| &*e.0).collect();
        assert_eq!(kinds, ["op.proposed", "op.dispatching", "op.completed"]);
    }
}

/// While it is not known whether a change was made, the kernel is told
/// nothing, and the provider goes on with other calls. A services process
/// started later finds out, also when somebody else has changed the item.
#[test]
fn a_change_of_unknown_outcome_is_never_reported_as_not_applied() {
    let (stub, k) = (Stub::new(), Kerneld::new());
    let store = Store::memory();
    let services = with_work(&k, store.clone(), &stub);
    services.start();
    let a = k.session("a");
    once_connected(&k, a, "handover_read", json!({}));

    stub.state().gone = true;
    stub.faults(&[Fault::LosesAnswer]);
    k.call(a, "u1", "work_update", change(&stub, "Once."));
    wait_until("it is asked again and again", || stub.changes().len() > 3);
    let kinds = || -> Vec<String> {
        let events = k.events_of(stub.last_op());
        events.into_iter().map(|e| e.0).collect()
    };
    assert_eq!(kinds(), ["op.proposed", "op.dispatching"]);
    let handover = k.runs(a, "h1", "handover_read", json!({}));
    assert_eq!(handover, NONE_SAVED);
    k.hears_it_stop(&services);
    assert_eq!(kinds(), ["op.proposed", "op.dispatching"]);

    stub.another_writes("From today's app.");
    stub.state().gone = false;
    let services = with_work(&k, store.clone(), &stub);
    services.start();
    let (ok, text) = k.told("u1").expect("an answer");
    assert!(ok && text.starts_with("Saved."), "{text}");
    assert_eq!(kinds(), ["op.proposed", "op.dispatching", "op.completed"]);
    assert_eq!(stub.notes(), ["Once.", "From today's app."]);
    wait_until("its row is dropped", || {
        directly(store.outside()).is_empty()
    });
}

/// Asks the service once, with no provider.
fn ask(service: Option<&WorkService>, ask: &Ask, earlier: bool) -> Asked {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(answer(service, ask, earlier))
}

/// The process dies after it recorded that a change is begun: before it asked
/// for it, or after the change was made. Either way it is made once, and the
/// agent gets its result.
#[test]
fn a_process_killed_around_its_request_changes_the_item_once() {
    for asks in [false, true] {
        let (stub, k) = (Stub::new(), Kerneld::new());
        let store = Store::memory();
        let a = k.session("a");
        let args = change(&stub, "Once.");
        k.taken_by_one_that_dies(
            || k.call(a, "u1", "work_update", args),
            |i| {
                let begun = directly(store.run(i, 0, &no_knowledge()));
                let Outcome::Begun {
                    ask: request,
                    earlier: false,
                } = begun
                else {
                    panic!("{begun:?}");
                };
                if asks {
                    let asked = ask(Some(&stub.service()), &request, false);
                    assert!(asked.answer.expect("answered").ok);
                }
            },
        );
        assert_eq!(stub.notes().len(), usize::from(asks));

        let services = with_work(&k, store, &stub);
        services.start();
        let (ok, text) = k.told("u1").expect("an answer");
        assert!(ok && text.starts_with("Saved."), "{text}");
        assert_eq!(stub.notes(), ["Once."]);
    }
}

/// A change that never left is known not to be made, so the agent hears it at
/// once.
#[test]
fn a_service_that_is_not_there_is_said_to_be_so_at_once() {
    let gone = {
        let port = TcpListener::bind("127.0.0.1:0").expect("a port");
        let addr = port.local_addr().expect("an address");
        WorkService::new(&format!("http://{addr}"), SECRET).expect("a URL")
    };
    for service in [None, Some(gone)] {
        let (k, stub) = (Kerneld::new(), Stub::new());
        let services = k.services_with(Store::memory(), &k.credential, service);
        services.start();
        let a = k.session("a");
        once_connected(&k, a, "handover_read", json!({}));
        k.call(a, "u1", "work_update", change(&stub, "x"));
        let (ok, why) = k.told("u1").expect("run");
        assert!(!ok);
        assert!(
            why.starts_with("unavailable: Nothing was changed. "),
            "{why}"
        );
        k.call(a, "r1", "work_read", json!({"item": "a1"}));
        let (ok, why) = k.told("r1").expect("run");
        assert!(!ok && why.starts_with("unavailable: "), "{why}");
        assert!(k.turn_runs(a));
    }
}

/// When a change that may have been sent before has an answer.
#[test]
fn what_settles_a_change_that_may_have_been_sent_before() {
    let stub = Stub::new();
    let update = |n: u64, revision: &str| {
        let args = json!({"item": "a1", "revision": revision, "note": "n"});
        let i = invoke(n, 2_000, "work_update", args);
        match directly(Store::memory().run(&i, 0, &no_knowledge())) {
            Outcome::Begun { ask, .. } => ask,
            other => panic!("{other:?}"),
        }
    };
    let asked = |request: &Ask, earlier: bool| {
        let before = stub.changes().len();
        let asked = ask(Some(&stub.service()), request, earlier);
        (asked.answer, stub.changes().len() - before)
    };
    let conflict = |a: Option<Answer>| {
        let a = a.expect("an answer");
        assert!(!a.ok && a.content.starts_with("conflict: "), "{a:?}");
    };

    // A refusal settles the first request, and needs a second one after it
    // if there was an earlier.
    let stale = update(1, &"f".repeat(64));
    let (answer, requests) = asked(&stale, false);
    conflict(answer);
    assert_eq!(requests, 1);
    let (answer, requests) = asked(&stale, true);
    conflict(answer);
    assert_eq!(requests, 2);

    // The earlier one is done right after the refusal. It is not said to be
    // not done.
    let overtaken = update(2, &stub.revision());
    stub.faults(&[Fault::OvertakesEarlier]);
    let (answer, requests) = asked(&overtaken, true);
    assert!(answer.expect("an answer").ok);
    assert_eq!((requests, stub.notes().len()), (2, 1));

    // A refused credential settles the first request only: the service did
    // not look for a receipt. The operator hears of it both times.
    let other = stub.service_as("another");
    for earlier in [false, true] {
        let got = ask(Some(&other), &stale, earlier);
        assert_eq!(got.answer.is_none(), earlier);
        assert_eq!(
            got.trouble.expect("told").0,
            "work_items_credential_refused"
        );
    }
    // So does a service that is not configured any more.
    for earlier in [false, true] {
        assert_eq!(ask(None, &stale, earlier).answer.is_none(), earlier);
    }
}

/// The rules of `operations` for a call outside the store, on either store.
pub(in crate::tests) async fn a_call_outside_is_recorded_before_it_is_made(store: Store) {
    let args = json!({"item": "a1", "revision": "0".repeat(64), "note": "n"});
    let call = invoke(1, 2_000, "work_update", args.clone());
    let run = async |i: &Invoke| {
        let outcome = store.run(i, 1_000, &no_knowledge()).await;
        outcome.expect("the store answers")
    };
    let outside = async || store.outside().await.expect("the store answers");
    let settle = async || store.settle(call.op).await.expect("the store answers");

    let Outcome::Begun {
        ask,
        earlier: false,
    } = run(&call).await
    else {
        panic!("not begun");
    };
    let id = format!("s{}-g1.1-2000", u64::MAX);
    assert_eq!(ask.body["requestId"], json!(id));
    // From here on it may have been asked, and it is the same each time.
    let begun = Outcome::Begun { ask, earlier: true };
    assert_eq!(run(&call).await, begun);
    assert_eq!(settle().await, begun);
    assert_eq!(outside().await, [call.op]);
    // Another call under its ID is refused, and takes nothing from it.
    let other = answered(run(&invoke(1, 3_000, "work_update", args)).await);
    assert!(!other.ok && other.content.contains("Another call is recorded"));
    store.forget(call.op).await.expect("the store answers");
    assert_eq!(settle().await, begun);

    // Its answer is recorded once, and kept until the kernel has it.
    let saved = Answer::done("Saved.");
    for answer in [&saved, &Answer::refused("later")] {
        let finished = store.finish(call.op, answer).await;
        finished.expect("the store answers");
    }
    assert_eq!(answered(settle().await), saved);
    assert_eq!(answered(run(&call).await), saved);
    assert_eq!(outside().await, [call.op]);
    store.forget(call.op).await.expect("the store answers");
    assert!(outside().await.is_empty());

    // One that is refused here is never begun.
    let late = invoke(2, 1_000, "work_read", json!({"item": "a1"}));
    assert!(!answered(run(&late).await).ok);
    assert!(outside().await.is_empty());
}

#[tokio::test]
async fn a_call_outside_is_recorded_before_it_is_made_in_memory() {
    a_call_outside_is_recorded_before_it_is_made(Store::memory()).await;
}

/// Row 16: neither process opens the service's store, which is a SQLite file.
/// Nothing in this workspace can.
#[test]
fn nothing_here_can_open_the_services_store() {
    let locked = include_str!("../../../../../Cargo.lock");
    let opens: Vec<_> = locked
        .lines()
        .filter(|l| l.starts_with("name = ") && l.contains("sqlite"))
        .collect();
    assert_eq!(opens, Vec::<&str>::new());
}
