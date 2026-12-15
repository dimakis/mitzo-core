//! A step against a fake kernel and feed that keep the kernel's rules a step
//! relies on: the duplicate check before the revision check, refusals that
//! store nothing, and a turn's start written in the receipt's step.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use mitzo_client_events::event::{TurnEndReason, TurnEnded, TurnStarted};
use mitzo_client_events::{
    CommandId, Cursor, Digest, Event, LoggedEvent, Name, Origin, Position, TurnId,
};
use mitzo_client_transport::ClientError;
use mitzo_client_transport::ids::{GeneralId, SessionId};
use mitzo_client_transport::wire::{
    Admitted, CommandRefusal, CommandRefusalCode, CommandResult, ReadParams, ReadResult, Receipt,
};

use crate::exchange::{BadReply, Exchange, RequestKey};
use crate::journal::{Journal, JournalError, State};
use crate::ports::{Clock, Deliver, FeedError, StateFeed};
use crate::step::{Settings, Step, StepError, command_id};

const SESSION: u64 = 7;
const REPLY: &str = r#"{"operations":[]}"#;

/// What the session's model does with a turn.
#[derive(Debug, Clone)]
enum Model {
    /// Writes this reply, then the turn completes.
    Reply(String),
    /// The turn ends for this reason, after writing this reply if any.
    End(TurnEndReason, Option<String>),
    /// The turn never ends while the step waits.
    Hang,
}

/// Something the fake does once, instead of answering normally.
#[derive(Debug)]
enum Once {
    /// Refuse with this code; store nothing.
    Refuse(CommandRefusalCode),
    /// Admit the command, then lose the answer.
    AdmitThenDisconnect,
    /// Another caller moves the session's revision first.
    Bump,
}

#[derive(Debug)]
struct World {
    exchange: std::path::PathBuf,
    events: Vec<LoggedEvent>,
    seq: u64,
    revision: u64,
    admitted: HashMap<String, (u64, String, Receipt)>,
    once: VecDeque<Once>,
    model: Model,
    turns: u32,
    submits: u32,
    feed_down: u32,
    next_turn: u128,
}

impl World {
    fn new(exchange: &Path) -> Rc<RefCell<Self>> {
        let mut w = Self {
            exchange: exchange.to_owned(),
            events: Vec::new(),
            seq: 0,
            revision: 0,
            admitted: HashMap::new(),
            once: VecDeque::new(),
            model: Model::Reply(REPLY.into()),
            turns: 0,
            submits: 0,
            feed_down: 0,
            next_turn: 1,
        };
        // The owner's own earlier turn: the session has a revision.
        let t = w.turn_id();
        w.started(t.clone(), Origin::Owner, None);
        w.ended(t, TurnEndReason::Completed);
        Rc::new(RefCell::new(w))
    }

    fn turn_id(&mut self) -> TurnId {
        self.next_turn += 1;
        TurnId::from_bits(self.next_turn)
    }

    fn push(&mut self, event: Event, command: Option<&str>) -> u64 {
        self.seq += 1;
        self.revision += 1;
        self.events.push(LoggedEvent {
            position: Position::new(self.seq, 0),
            epoch: 1,
            at: 0,
            session: Some(mitzo_client_events::SessionId::from_number(SESSION)),
            session_revision: Some(self.revision),
            command_id: command.map(|c| CommandId::new(c).expect("command ID")),
            event,
        });
        self.seq
    }

    fn started(&mut self, turn: TurnId, origin: Origin, command: Option<&str>) -> u64 {
        self.push(
            Event::TurnStarted(TurnStarted {
                turn,
                origin,
                from_steer: None,
                input_digest: Digest::new(format!("sha256:{}", "0".repeat(64))).expect("digest"),
                content: None,
            }),
            command,
        )
    }

    fn ended(&mut self, turn: TurnId, reason: TurnEndReason) {
        self.push(Event::TurnEnded(TurnEnded { turn, reason }), None);
    }

    /// The model's work, as the session would do it.
    fn run_model(&mut self, turn: TurnId, prompt: &str) {
        let key = prompt
            .strip_prefix("Maintenance request ")
            .and_then(|r| r.get(..64))
            .and_then(RequestKey::parse)
            .expect("the instruction names its key");
        let reply = self.exchange.join("replies").join(format!("{key}.json"));
        match self.model.clone() {
            Model::Reply(text) => {
                fs::write(reply, text).expect("write reply");
                self.ended(turn, TurnEndReason::Completed);
            }
            Model::End(reason, text) => {
                if let Some(text) = text {
                    fs::write(reply, text).expect("write reply");
                }
                self.ended(turn, reason);
            }
            Model::Hang => {}
        }
    }

    /// The model finishes a turn that was left hanging.
    fn finish_hanging(&mut self, reply: Option<&str>, key: &RequestKey) {
        let Some(LoggedEvent {
            event: Event::TurnStarted(t),
            ..
        }) = self.events.last().cloned()
        else {
            panic!("no hanging turn");
        };
        if let Some(text) = reply {
            fs::write(
                self.exchange.join("replies").join(format!("{key}.json")),
                text,
            )
            .expect("write reply");
        }
        self.ended(t.turn, TurnEndReason::Completed);
    }
}

#[derive(Debug)]
struct FakeKernel(Rc<RefCell<World>>);

impl Deliver for FakeKernel {
    fn submit(
        &mut self,
        id: &GeneralId,
        session: SessionId,
        expect: u64,
        prompt: &str,
    ) -> Result<CommandResult, ClientError> {
        let mut w = self.0.borrow_mut();
        w.submits += 1;
        assert_eq!(session, SessionId(SESSION));
        let refuse = |c| Err(ClientError::Command(CommandRefusal::new(c)));
        let mut disconnect = false;
        match w.once.pop_front() {
            Some(Once::Refuse(c)) => return refuse(c),
            Some(Once::AdmitThenDisconnect) => disconnect = true,
            Some(Once::Bump) => {
                let t = w.turn_id();
                w.started(t.clone(), Origin::Owner, None);
                w.ended(t, TurnEndReason::Completed);
            }
            None => {}
        }
        // Step 5 before step 6: a duplicate is found whatever the revision.
        if let Some((e, p, receipt)) = w.admitted.get(id.as_str()) {
            return if *e == expect && p == prompt {
                Ok(CommandResult::Duplicate {
                    receipt: receipt.clone(),
                })
            } else {
                refuse(CommandRefusalCode::Mismatch)
            };
        }
        if expect != w.revision {
            return refuse(CommandRefusalCode::Stale);
        }
        let turn = w.turn_id();
        let name = Name::new("maintenance").expect("name");
        let step = w.started(turn.clone(), Origin::Service(name), Some(id.as_str()));
        w.turns += 1;
        let receipt = Receipt {
            command: id.clone(),
            step,
            admitted: Admitted::Applied,
        };
        w.admitted.insert(
            id.as_str().to_owned(),
            (expect, prompt.to_owned(), receipt.clone()),
        );
        w.run_model(turn, prompt);
        if disconnect {
            return Err(ClientError::Disconnected);
        }
        Ok(CommandResult::Admitted { receipt })
    }
}

#[derive(Debug)]
struct FakeFeed(Rc<RefCell<World>>);

impl StateFeed for FakeFeed {
    fn read(&mut self, params: &ReadParams) -> Result<ReadResult, FeedError> {
        let mut w = self.0.borrow_mut();
        if w.feed_down > 0 {
            w.feed_down -= 1;
            return Err(FeedError::Unavailable("down".into()));
        }
        let after = match params.after {
            mitzo_client_events::After::Start => Cursor::Start,
            mitzo_client_events::After::Cursor(p) => Cursor::At(p),
            mitzo_client_events::After::Head => panic!("a step never reads from the head"),
        };
        let limit = usize::try_from(params.limit.unwrap_or(500)).expect("limit");
        let events: Vec<_> = w
            .events
            .iter()
            .filter(|e| Cursor::At(e.position) > after)
            .take(limit)
            .cloned()
            .collect();
        let head = w
            .events
            .last()
            .map_or(Cursor::Start, |e| Cursor::At(e.position));
        let next = events.last().map_or(after, |e| Cursor::At(e.position));
        Ok(ReadResult { events, next, head })
    }
}

#[derive(Debug, Default)]
struct FakeClock(Cell<u64>);

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
    fn sleep(&self, d: Duration) {
        self.0
            .set(self.0.get() + u64::try_from(d.as_millis()).expect("ms"));
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    state: std::path::PathBuf,
    exchange: Exchange,
    world: Rc<RefCell<World>>,
    clock: FakeClock,
    settings: Settings,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let exchange = Exchange::open(dir.path().join("exchange")).expect("exchange");
        let world = World::new(exchange.root());
        Self {
            state: dir.path().join("state"),
            _dir: dir,
            exchange,
            world,
            clock: FakeClock::default(),
            settings: Settings {
                session: SessionId(SESSION),
                deadline: Duration::from_secs(60),
                resume_window: Duration::from_secs(3600),
                poll: Duration::from_secs(1),
                stale_retries: 3,
            },
        }
    }

    fn run(&self, request: &str) -> Result<crate::Outcome, StepError> {
        let mut journal = Journal::open(&self.state, &SESSION.to_string())?;
        let mut deliver = FakeKernel(self.world.clone());
        let mut feed = FakeFeed(self.world.clone());
        Step {
            settings: self.settings,
            exchange: &self.exchange,
            deliver: &mut deliver,
            feed: &mut feed,
            clock: &self.clock,
        }
        .run(&mut journal, request)
    }

    fn entry(&self, request: &str) -> crate::journal::Entry {
        let journal = Journal::open(&self.state, &SESSION.to_string()).expect("journal");
        journal
            .get(&RequestKey::of(request))
            .cloned()
            .expect("an entry")
    }

    fn turns(&self) -> u32 {
        self.world.borrow().turns
    }
}

#[test]
fn a_request_is_answered_by_one_turn() {
    let rig = Rig::new();
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.reply, REPLY);
    assert_eq!(out.attempt, 1);
    assert!(!out.reused);
    assert_eq!(rig.turns(), 1);
    let e = rig.entry("extract these");
    assert_eq!(e.state, State::Answered);
    assert_eq!(e.command, command_id(&RequestKey::of("extract these"), 1));
    let request = fs::read_to_string(rig.exchange.request_path(&RequestKey::of("extract these")))
        .expect("request file");
    assert_eq!(request, "extract these");
}

#[test]
fn the_same_request_again_reuses_its_reply_and_sends_nothing() {
    let rig = Rig::new();
    rig.run("extract these").expect("a reply");
    let submits = rig.world.borrow().submits;
    let out = rig.run("extract these").expect("the same reply");
    assert!(out.reused);
    assert_eq!(out.reply, REPLY);
    assert_eq!(rig.world.borrow().submits, submits);
    assert_eq!(rig.turns(), 1);
}

#[test]
fn a_lost_answer_is_resent_with_the_same_id_and_makes_no_second_turn() {
    let rig = Rig::new();
    rig.world
        .borrow_mut()
        .once
        .push_back(Once::AdmitThenDisconnect);
    rig.world.borrow_mut().model = Model::Hang;
    let err = rig.run("extract these").expect_err("the answer was lost");
    assert_eq!(err.code(), "kernel_unreachable");
    assert_eq!(rig.entry("extract these").state, State::Sending);
    // The next step resends; the kernel finds the duplicate.
    let key = RequestKey::of("extract these");
    rig.world.borrow_mut().finish_hanging(Some(REPLY), &key);
    // The reply is already there, so the step does not even resend.
    let out = rig.run("extract these").expect("a reply");
    assert!(out.reused);
    assert_eq!(rig.turns(), 1);
}

#[test]
fn a_resent_attempt_gets_its_original_receipt() {
    let rig = Rig::new();
    rig.world
        .borrow_mut()
        .once
        .push_back(Once::AdmitThenDisconnect);
    let err = rig.run("extract these").expect_err("the answer was lost");
    assert_eq!(err.code(), "kernel_unreachable");
    // The model's reply is there, but suppose it was removed: the step must
    // still resend the same command and learn the turn from its receipt.
    fs::remove_file(rig.exchange.reply_path(&RequestKey::of("extract these"))).expect("rm");
    let err = rig.run("extract these").expect_err("no reply this time");
    assert_eq!(err.code(), "no_reply");
    assert_eq!(rig.turns(), 1, "the resend found the duplicate");
    let w = rig.world.borrow();
    assert_eq!(w.submits, 2);
}

#[test]
fn stale_means_not_admitted_and_the_same_id_names_the_new_revision() {
    let rig = Rig::new();
    rig.world.borrow_mut().once.push_back(Once::Bump);
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.attempt, 1);
    assert_eq!(rig.turns(), 1);
    let e = rig.entry("extract these");
    assert_eq!(e.command, command_id(&RequestKey::of("extract these"), 1));
}

#[test]
fn busy_waits_and_then_sends() {
    let rig = Rig::new();
    rig.world
        .borrow_mut()
        .once
        .push_back(Once::Refuse(CommandRefusalCode::Busy));
    rig.run("extract these").expect("a reply");
    assert_eq!(rig.turns(), 1);
    assert_eq!(rig.world.borrow().submits, 2);
}

#[test]
fn forbidden_means_no_deliver_grant_and_fails_the_attempt() {
    let rig = Rig::new();
    rig.world
        .borrow_mut()
        .once
        .push_back(Once::Refuse(CommandRefusalCode::Forbidden));
    let err = rig.run("extract these").expect_err("not granted");
    assert!(matches!(err, StepError::NotGranted));
    assert_eq!(
        rig.entry("extract these").state,
        State::Failed {
            code: "forbidden".into()
        }
    );
    // The next step is a new attempt with a new ID.
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.attempt, 2);
    assert_eq!(rig.turns(), 1);
}

#[test]
fn outcome_unknown_asks_for_the_owner_and_is_not_retried_in_the_step() {
    let rig = Rig::new();
    rig.world
        .borrow_mut()
        .once
        .push_back(Once::Refuse(CommandRefusalCode::OutcomeUnknown));
    let err = rig.run("extract these").expect_err("owner must act");
    assert!(matches!(
        err,
        StepError::OwnerActionRequired {
            code: "outcome_unknown"
        }
    ));
    assert_eq!(err.code(), "owner_action_required");
    assert_eq!(rig.world.borrow().submits, 1);
    assert_eq!(rig.turns(), 0);
}

#[test]
fn a_kernel_restart_without_a_reply_fails_and_the_next_attempt_answers() {
    let rig = Rig::new();
    rig.world.borrow_mut().model = Model::End(TurnEndReason::KernelRestart, None);
    let err = rig.run("extract these").expect_err("no reply");
    assert!(matches!(&err, StepError::NoReply { reason } if reason == "kernel_restart"));
    rig.world.borrow_mut().model = Model::Reply(REPLY.into());
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.attempt, 2);
    assert_eq!(rig.turns(), 2);
}

#[test]
fn a_complete_reply_written_before_a_kernel_restart_is_used() {
    let rig = Rig::new();
    rig.world.borrow_mut().model = Model::End(TurnEndReason::KernelRestart, Some(REPLY.into()));
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.reply, REPLY);
    assert_eq!(rig.turns(), 1);
}

#[test]
fn a_half_written_reply_is_refused() {
    let rig = Rig::new();
    rig.world.borrow_mut().model = Model::End(
        TurnEndReason::KernelRestart,
        Some(r#"{"operations": ["#.into()),
    );
    let err = rig.run("extract these").expect_err("not an object");
    assert!(matches!(err, StepError::BadReply(BadReply::NotAnObject)));
}

#[test]
fn a_timed_out_step_is_carried_on_by_the_next_without_a_second_turn() {
    let rig = Rig::new();
    rig.world.borrow_mut().model = Model::Hang;
    let err = rig.run("extract these").expect_err("timed out");
    assert!(matches!(err, StepError::TimedOut));
    assert!(matches!(
        rig.entry("extract these").state,
        State::Admitted { .. }
    ));
    // The turn ends with no reply while nobody watches.
    let key = RequestKey::of("extract these");
    rig.world.borrow_mut().finish_hanging(None, &key);
    let err = rig
        .run("extract these")
        .expect_err("the turn left no reply");
    assert!(matches!(&err, StepError::NoReply { reason } if reason == "completed"));
    assert_eq!(rig.turns(), 1);
    assert_eq!(rig.world.borrow().submits, 1, "the second step only waited");
}

#[test]
fn past_the_resume_window_a_new_attempt_is_made() {
    let mut rig = Rig::new();
    rig.settings.resume_window = Duration::from_secs(30);
    rig.world.borrow_mut().model = Model::Hang;
    rig.run("extract these").expect_err("timed out");
    rig.world.borrow_mut().model = Model::Reply(REPLY.into());
    // The hanging turn holds the session.
    rig.world
        .borrow_mut()
        .once
        .push_back(Once::Refuse(CommandRefusalCode::Busy));
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.attempt, 2);
}

#[test]
fn a_reply_that_is_a_link_is_never_read() {
    let rig = Rig::new();
    let key = RequestKey::of("extract these");
    let secret = rig.exchange.root().join("secret.json");
    fs::write(&secret, REPLY).expect("write");
    std::os::unix::fs::symlink(&secret, rig.exchange.reply_path(&key)).expect("link");
    rig.world.borrow_mut().model = Model::End(TurnEndReason::Completed, None);
    let err = rig.run("extract these").expect_err("a link");
    assert!(matches!(err, StepError::BadReply(BadReply::NotAFile)));
}

#[test]
fn no_state_for_the_session_sends_nothing() {
    let rig = Rig::new();
    rig.world.borrow_mut().events.clear();
    let err = rig.run("extract these").expect_err("no revision");
    assert!(matches!(err, StepError::SessionStateUnknown));
    assert_eq!(rig.world.borrow().submits, 0);
}

#[test]
fn an_unavailable_feed_is_waited_out() {
    let rig = Rig::new();
    rig.world.borrow_mut().feed_down = 3;
    rig.run("extract these").expect("a reply");
}

#[test]
fn a_feed_down_past_the_deadline_sends_nothing() {
    let rig = Rig::new();
    rig.world.borrow_mut().feed_down = u32::MAX;
    let err = rig.run("extract these").expect_err("feed down");
    assert_eq!(err.code(), "feed_unavailable");
    assert_eq!(rig.world.borrow().submits, 0);
}

#[test]
fn one_step_at_a_time() {
    let rig = Rig::new();
    let _held = Journal::open(&rig.state, &SESSION.to_string()).expect("journal");
    let err = rig.run("extract these").expect_err("busy");
    assert!(matches!(err, StepError::Journal(JournalError::Busy)));
}

#[test]
fn a_journal_is_for_one_session() {
    let rig = Rig::new();
    rig.run("extract these").expect("a reply");
    let err = Journal::open(&rig.state, "8").expect_err("another session");
    assert!(matches!(err, JournalError::OtherSession));
}

#[test]
fn the_instruction_names_both_files_by_absolute_path() {
    let rig = Rig::new();
    let key = RequestKey::of("x");
    let text = crate::exchange::instruction(&rig.exchange, &key);
    assert!(text.starts_with(&format!("Maintenance request {key}.")));
    assert!(text.contains(&rig.exchange.request_path(&key).display().to_string()));
    assert!(text.contains(&rig.exchange.reply_path(&key).display().to_string()));
}
