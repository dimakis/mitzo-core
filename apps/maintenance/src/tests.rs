//! A step against a fake kernel and feed that keep the kernel's rules a step
//! relies on: the duplicate check before the revision check, refusals that
//! store nothing, and a turn's start written in the receipt's step.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use mitzo_client_events::event::{
    BudgetRefusal, BudgetRefused, RelayUpstreamRefused, TurnEndReason, TurnEnded, TurnStarted,
    UpstreamRefusal,
};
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

fn command_prefix(request: &str, attempt: u32) -> String {
    let id = command_id(&RequestKey::of(request), attempt, 0);
    id[..id.len() - 16].to_owned()
}

const SESSION: u64 = 7;
const REPLY: &str = r#"{"operations":[]}"#;

/// What the session's model does with a turn.
#[derive(Debug, Clone)]
enum Model {
    /// Writes this reply, then the turn completes.
    Reply(String),
    /// The turn ends for this reason, after writing this reply if any.
    End(TurnEndReason, Option<String>),
    /// The session is refused the model, then the turn ends for this reason,
    /// after writing this reply if any.
    Refused(Event, TurnEndReason, Option<String>),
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
    /// As `Bump`, but the feed shows it only after this many more reads.
    BumpUnseen(u32),
    /// Refuse `busy` while the hanging turn of an earlier attempt finishes
    /// and writes its reply.
    BusyThenEarlierAnswers,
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
    /// Events the kernel wrote that the feed does not show yet.
    unseen: Vec<LoggedEvent>,
    reveal_after: u32,
    /// A refusal the feed gives once, for a read after a cursor.
    refuse_cursor: Option<String>,
    /// The most events one read examines, as the hub's `max_scan`.
    scan_cap: Option<usize>,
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
            unseen: Vec::new(),
            reveal_after: 0,
            refuse_cursor: None,
            scan_cap: None,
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

    /// Another session's steps, which a filtered read examines and skips.
    fn noise(&mut self, steps: u64) {
        for r in 1..=steps {
            self.seq += 1;
            self.events.push(LoggedEvent {
                position: Position::new(self.seq, 0),
                epoch: 1,
                at: 0,
                session: Some(mitzo_client_events::SessionId::from_number(SESSION + 1)),
                session_revision: Some(r),
                command_id: None,
                event: Event::TurnEnded(TurnEnded {
                    turn: TurnId::from_bits(1),
                    reason: TurnEndReason::Completed,
                }),
            });
        }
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
            Model::Refused(event, reason, text) => {
                self.push(event, None);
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
            Some(Once::BusyThenEarlierAnswers) => {
                let key = RequestKey::parse(&prompt["Maintenance request ".len()..][..64])
                    .expect("the instruction names its key");
                w.finish_hanging(Some(REPLY), &key);
                return refuse(CommandRefusalCode::Busy);
            }
            Some(Once::AdmitThenDisconnect) => disconnect = true,
            Some(Once::Bump) => {
                let t = w.turn_id();
                w.started(t.clone(), Origin::Owner, None);
                w.ended(t, TurnEndReason::Completed);
            }
            Some(Once::BumpUnseen(reads)) => {
                let t = w.turn_id();
                w.started(t.clone(), Origin::Owner, None);
                w.ended(t, TurnEndReason::Completed);
                let n = w.events.len();
                let moved: Vec<_> = w.events.drain(n - 2..).collect();
                w.unseen = moved;
                w.reveal_after = reads;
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
        if w.reveal_after > 0 {
            w.reveal_after -= 1;
            if w.reveal_after == 0 {
                let unseen = std::mem::take(&mut w.unseen);
                w.events.extend(unseen);
            }
        }
        if params.after != mitzo_client_events::After::Start
            && let Some(code) = w.refuse_cursor.take()
        {
            return Err(FeedError::Refused(code));
        }
        let after = match params.after {
            mitzo_client_events::After::Start => Cursor::Start,
            mitzo_client_events::After::Cursor(p) => Cursor::At(p),
            mitzo_client_events::After::Head => panic!("a step never reads from the head"),
        };
        let limit = usize::try_from(params.limit.unwrap_or(500)).expect("limit");
        let session = params.filter.as_ref().and_then(|f| f.session.clone());
        // As the hub does: examine at most `scan_cap` events after the
        // cursor, return those of the filtered session, and put `next` past
        // everything examined.
        let scanned: Vec<_> = w
            .events
            .iter()
            .filter(|e| Cursor::At(e.position) > after)
            .take(w.scan_cap.unwrap_or(usize::MAX))
            .collect();
        let mut events = Vec::new();
        let mut next = after;
        for e in scanned {
            if events.len() == limit {
                break;
            }
            next = Cursor::At(e.position);
            if session.is_none() || e.session == session {
                events.push(e.clone());
            }
        }
        let head = w
            .events
            .last()
            .map_or(Cursor::Start, |e| Cursor::At(e.position));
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
    assert!(
        e.command.starts_with(&command_prefix("extract these", 1)),
        "{}",
        e.command
    );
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
    assert!(
        e.command.starts_with(&command_prefix("extract these", 1)),
        "{}",
        e.command
    );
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

/// A refused sign-in once came back as `no_reply`, which told nobody what to
/// do. It names the kernel's reason, whatever the turn's own end says.
#[test]
fn a_turn_refused_the_model_says_so_and_not_that_there_is_no_reply() {
    let upstream = |reason| {
        Event::RelayUpstreamRefused(RelayUpstreamRefused {
            reason,
            resets_at: None,
        })
    };
    let budget = Event::BudgetRefused(BudgetRefused {
        reason: BudgetRefusal::SessionBudget,
    });
    for (event, end, code) in [
        (
            upstream(UpstreamRefusal::CredentialRefused),
            TurnEndReason::Failed,
            "credential_refused",
        ),
        (
            upstream(UpstreamRefusal::PermissionRefused),
            TurnEndReason::Completed,
            "permission_refused",
        ),
        (budget, TurnEndReason::Failed, "session_budget"),
    ] {
        let rig = Rig::new();
        rig.world.borrow_mut().model = Model::Refused(event, end, None);
        let err = rig.run("extract these").expect_err("refused");
        assert_eq!(err.code(), code);
        assert!(!err.to_string().contains("no_reply"), "{err}");
        assert_eq!(
            rig.entry("extract these").state,
            State::Failed { code: code.into() }
        );
        // Once the owner has cleared it, the next step makes a new attempt.
        rig.world.borrow_mut().model = Model::Reply(REPLY.into());
        assert_eq!(rig.run("extract these").expect("a reply").attempt, 2);
    }
}

/// The agent can be refused once and still finish, after a limit's reset say.
#[test]
fn a_reply_left_after_a_refusal_is_used() {
    let rig = Rig::new();
    let limit = Event::RelayUpstreamRefused(RelayUpstreamRefused {
        reason: UpstreamRefusal::LimitReached,
        resets_at: None,
    });
    rig.world.borrow_mut().model =
        Model::Refused(limit, TurnEndReason::Completed, Some(REPLY.into()));
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.reply, REPLY);
    assert_eq!(rig.turns(), 1);
}

/// A refusal of an earlier turn is not this turn's.
#[test]
fn a_refusal_before_the_turn_does_not_explain_its_missing_reply() {
    let rig = Rig::new();
    {
        let mut w = rig.world.borrow_mut();
        w.push(
            Event::RelayUpstreamRefused(RelayUpstreamRefused {
                reason: UpstreamRefusal::CredentialRefused,
                resets_at: None,
            }),
            None,
        );
        w.model = Model::End(TurnEndReason::Completed, None);
    }
    let err = rig.run("extract these").expect_err("no reply");
    assert_eq!(err.code(), "no_reply");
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

#[test]
fn a_lost_journal_never_reuses_an_admitted_command_id() {
    let rig = Rig::new();
    rig.run("extract these").expect("a reply");
    let first = rig.entry("extract these").command;
    // The journal is lost and the reply is gone; the same request returns,
    // at a later revision. The kernel still holds the first ID.
    fs::remove_file(rig.state.join("journal.json")).expect("rm journal");
    fs::remove_file(rig.exchange.reply_path(&RequestKey::of("extract these"))).expect("rm");
    rig.world.borrow_mut().once.push_back(Once::Bump);
    let out = rig.run("extract these").expect("a new turn, not mismatch");
    assert_eq!(out.attempt, 1);
    assert_ne!(rig.entry("extract these").command, first);
    assert_eq!(rig.turns(), 2);
}

#[test]
fn pruning_forgets_old_final_entries_and_the_next_attempt_gets_a_fresh_id() {
    let rig = Rig::new();
    rig.run("extract these").expect("a reply");
    let first = rig.entry("extract these").command;
    fs::remove_file(rig.exchange.reply_path(&RequestKey::of("extract these"))).expect("rm");
    rig.clock
        .sleep(Duration::from_millis(crate::journal::KEEP_FINAL_MS + 1));
    rig.run("extract these").expect("a reply");
    let again = rig.entry("extract these");
    assert_eq!(again.attempt, 1, "the old entry was pruned");
    assert_ne!(again.command, first);
}

#[test]
fn stale_waits_for_the_feed_to_show_the_new_revision() {
    let rig = Rig::new();
    rig.world.borrow_mut().once.push_back(Once::BumpUnseen(3));
    let before = rig.clock.now_ms();
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.attempt, 1);
    assert_eq!(rig.turns(), 1);
    assert!(rig.clock.now_ms() > before, "it waited rather than spun");
    assert_eq!(
        rig.world.borrow().submits,
        2,
        "one stale send, one admitted"
    );
}

#[test]
fn a_feed_that_never_shows_the_new_revision_times_out_and_sends_no_more() {
    let rig = Rig::new();
    rig.world
        .borrow_mut()
        .once
        .push_back(Once::BumpUnseen(u32::MAX));
    let err = rig.run("extract these").expect_err("timed out");
    assert!(matches!(err, StepError::TimedOut));
    assert_eq!(rig.world.borrow().submits, 1);
    assert_eq!(rig.entry("extract these").state, State::Sending);
}

#[test]
fn a_rotated_cursor_is_read_again_from_the_start() {
    let rig = Rig::new();
    rig.run("first request").expect("a reply");
    rig.world.borrow_mut().refuse_cursor = Some("history_rotated".into());
    let out = rig.run("second request").expect("a reply");
    assert_eq!(out.reply, REPLY);
    assert_eq!(rig.turns(), 2);
}

#[test]
fn an_exchange_folder_that_is_a_link_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("x");
    fs::create_dir_all(root.join("requests")).expect("mkdir");
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("mkdir");
    std::os::unix::fs::symlink(&elsewhere, root.join("replies")).expect("link");
    assert!(Exchange::open(&root).is_err());
}

#[test]
fn a_planted_scratch_link_is_replaced_not_followed() {
    let rig = Rig::new();
    let key = RequestKey::of("extract these");
    let victim = rig.exchange.root().join("victim");
    fs::write(&victim, "keep me").expect("write");
    let scratch = rig
        .exchange
        .request_path(&key)
        .with_extension("txt.partial");
    std::os::unix::fs::symlink(&victim, &scratch).expect("link");
    rig.exchange
        .write_request(&key, "extract these")
        .expect("written");
    assert_eq!(fs::read_to_string(&victim).expect("read"), "keep me");
    assert_eq!(
        fs::read_to_string(rig.exchange.request_path(&key)).expect("read"),
        "extract these"
    );
}

#[test]
fn an_earlier_turn_that_answers_while_the_next_attempt_is_busy_is_used_not_repeated() {
    let mut rig = Rig::new();
    rig.settings.resume_window = Duration::from_secs(30);
    rig.world.borrow_mut().model = Model::Hang;
    rig.run("extract these").expect_err("timed out");
    // Past the resume window: a new attempt, which the old turn makes busy;
    // the old turn then ends and writes the reply.
    rig.world
        .borrow_mut()
        .once
        .push_back(Once::BusyThenEarlierAnswers);
    let out = rig.run("extract these").expect("the earlier reply");
    assert!(out.reused);
    assert_eq!(out.attempt, 2);
    assert_eq!(out.reply, REPLY);
    assert_eq!(rig.turns(), 1, "no second turn for the same request");
    assert_eq!(rig.world.borrow().submits, 2);
    assert_eq!(rig.entry("extract these").state, State::Answered);
}

#[test]
fn an_empty_page_below_the_head_is_read_on_from_at_once() {
    let rig = Rig::new();
    {
        // Many of another session's events between two of this session's
        // owner turns, and a feed that scans only ten events per read.
        let mut w = rig.world.borrow_mut();
        w.noise(25);
        let t = w.turn_id();
        w.started(t.clone(), Origin::Owner, None);
        w.ended(t, TurnEndReason::Completed);
        w.scan_cap = Some(10);
    }
    let out = rig.run("extract these").expect("a reply");
    assert_eq!(out.attempt, 1);
    assert_eq!(
        rig.world.borrow().submits,
        1,
        "the first send named the current revision"
    );
    assert_eq!(rig.clock.now_ms(), 0, "no poll was slept on an empty page");
}

mod transport {
    //! The real clients over the client wire, against an in-process
    //! transport server: the envelope a submit carries, refusals mapped to
    //! their codes, and a lost connection made again.

    use std::collections::{BTreeMap, BTreeSet};
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use mitzo_client_events::event::{Event, TurnEndReason, TurnEnded};
    use mitzo_client_events::fake::FakeSource;
    use mitzo_client_events::{
        After, Filter, Hub, HubConfig, Name, ReadRules, ServiceGrant, SessionId as EvSessionId,
        TurnId,
    };
    use mitzo_client_transport::ids::{GeneralId, SessionId};
    use mitzo_client_transport::wire::{
        Admitted, CallerName, Command, CommandParams, CommandRefusal, CommandResult, ReadParams,
        Receipt,
    };
    use mitzo_client_transport::{
        Authenticated, ClientError, CredentialKey, Server, ServerConfig, Service,
    };

    use crate::feed::SocketFeed;
    use crate::ports::{Connector, Deliver, FeedError, ServiceConnection, StateFeed};

    const SECRET: &str = "service-secret";

    #[derive(Default)]
    struct Kernel {
        received: Mutex<Vec<CommandParams>>,
    }

    impl Service for Kernel {
        fn state(
            &self,
            _caller: &CallerName,
            _request: mitzo_client_transport::state::StateRequest,
        ) -> Result<
            mitzo_client_transport::state::StateResult,
            mitzo_client_transport::wire::ReadRefusal,
        > {
            // The maintenance client does not use the current-state reads.
            Err(mitzo_client_transport::wire::ReadRefusal::bare(
                mitzo_client_transport::wire::ReadRefusalCode::Forbidden,
            ))
        }

        fn authenticate(&self, caller: &CallerName, credential: &str) -> Option<Authenticated> {
            match caller {
                CallerName::Service(n) if n.as_str() == "maintenance" && credential == SECRET => {
                    Some(Authenticated {
                        credential: CredentialKey(1),
                        owner: "owner-1".parse().ok()?,
                        generation: 3,
                    })
                }
                _ => None,
            }
        }

        fn command(
            &self,
            _caller: &CallerName,
            params: CommandParams,
        ) -> Result<CommandResult, CommandRefusal> {
            let receipt = Receipt {
                command: params.id.clone(),
                step: 9,
                admitted: Admitted::Applied,
            };
            self.received.lock().expect("lock").push(params);
            Ok(CommandResult::Admitted { receipt })
        }
    }

    struct Rig {
        server: Server,
        kernel: Arc<Kernel>,
        connects: Arc<Mutex<u32>>,
        ends: Arc<Mutex<Vec<UnixStream>>>,
    }

    impl Rig {
        fn new() -> Self {
            let source = Arc::new(FakeSource::new(1, 1_000));
            for s in ["7", "8"] {
                source
                    .append(vec![(
                        Some(EvSessionId::new(s).expect("id")),
                        Event::TurnEnded(TurnEnded {
                            turn: TurnId::from_bits(1),
                            reason: TurnEndReason::Completed,
                        }),
                    )])
                    .expect("append");
            }
            let rules = ReadRules {
                opened_by_self: false,
                services: BTreeMap::from([(
                    Name::new("maintenance").expect("name"),
                    ServiceGrant {
                        sessions: BTreeSet::from([EvSessionId::new("7").expect("id")]),
                        installation_events: false,
                    },
                )]),
            };
            let hub = Hub::new(source, rules, HubConfig::default());
            let kernel = Arc::new(Kernel::default());
            let server = Server::new(
                kernel.clone(),
                hub,
                ServerConfig::default(),
                Arc::new(|_| {}),
            );
            Self {
                server,
                kernel,
                connects: Arc::new(Mutex::new(0)),
                ends: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn connector(&self) -> Connector {
            let server = self.server.clone();
            let connects = self.connects.clone();
            let ends = self.ends.clone();
            Box::new(move || {
                *connects.lock().expect("lock") += 1;
                let (ours, theirs) = UnixStream::pair()?;
                ends.lock().expect("lock").push(theirs.try_clone()?);
                server.attach(theirs)?;
                Ok(ours)
            })
        }

        fn connects(&self) -> u32 {
            *self.connects.lock().expect("lock")
        }

        /// Drops every connection made so far, from the server's side.
        fn cut(&self) {
            for end in self.ends.lock().expect("lock").drain(..) {
                end.shutdown(std::net::Shutdown::Both).expect("shutdown");
            }
        }
    }

    fn name() -> Name {
        Name::new("maintenance").expect("name")
    }

    fn read(session: &str) -> ReadParams {
        ReadParams {
            after: After::Start,
            filter: Some(Filter {
                session: Some(EvSessionId::new(session).expect("id")),
                groups: None,
            }),
            limit: Some(10),
        }
    }

    #[test]
    fn a_submit_carries_the_authenticated_envelope_and_connects_only_when_used() {
        let rig = Rig::new();
        let mut k = ServiceConnection::new(
            rig.connector(),
            name(),
            SECRET.into(),
            Duration::from_secs(5),
        );
        assert_eq!(
            rig.connects(),
            0,
            "nothing connected before the first submit"
        );
        let id: GeneralId = "maint-x-1-0".parse().expect("id");
        let answer = k
            .submit(&id, SessionId(7), 4, "read the request")
            .expect("admitted");
        assert!(matches!(answer, CommandResult::Admitted { .. }));
        let got = rig.kernel.received.lock().expect("lock").clone();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].owner.to_string(), "owner-1");
        assert_eq!(got[0].generation, 3);
        assert_eq!(
            got[0].command,
            Command::SubmitTurn {
                session: SessionId(7),
                expect: 4,
                prompt: "read the request".into(),
                start: None,
                seed: None,
                operation: None,
                expect_policy: None,
            }
        );
        k.submit(&id, SessionId(7), 4, "read the request")
            .expect("admitted");
        assert_eq!(rig.connects(), 1, "one connection is reused");
    }

    #[test]
    fn a_wrong_credential_is_a_caller_refusal() {
        let rig = Rig::new();
        let mut k = ServiceConnection::new(
            rig.connector(),
            name(),
            "wrong".into(),
            Duration::from_secs(5),
        );
        let id: GeneralId = "maint-x-1-0".parse().expect("id");
        assert!(matches!(
            k.submit(&id, SessionId(7), 4, "p"),
            Err(ClientError::Caller(_))
        ));
    }

    #[test]
    fn the_feed_reads_its_session_and_maps_a_refusal_to_its_code() {
        let rig = Rig::new();
        let mut f = SocketFeed::new(
            rig.connector(),
            name(),
            SECRET.into(),
            Duration::from_secs(5),
        );
        let page = f.read(&read("7")).expect("a page");
        assert_eq!(page.events.len(), 1);
        assert_eq!(
            f.read(&read("8")),
            Err(FeedError::Refused("forbidden".into()))
        );
        let mut wrong = SocketFeed::new(
            rig.connector(),
            name(),
            "wrong".into(),
            Duration::from_secs(5),
        );
        assert!(matches!(wrong.read(&read("7")), Err(FeedError::Refused(_))));
    }

    #[test]
    fn the_feed_connects_again_after_a_lost_connection() {
        let rig = Rig::new();
        let mut f = SocketFeed::new(
            rig.connector(),
            name(),
            SECRET.into(),
            Duration::from_secs(5),
        );
        f.read(&read("7")).expect("a page");
        rig.cut();
        // The same feed: the lost connection is noticed (closed, or a read
        // that fails once) and a new one is made.
        let ok = (0..3).any(|_| f.read(&read("7")).is_ok());
        assert!(ok, "the feed never read again");
        assert_eq!(rig.connects(), 2);
    }

    #[test]
    fn the_kernel_connection_connects_again_after_a_lost_connection() {
        let rig = Rig::new();
        let mut k = ServiceConnection::new(
            rig.connector(),
            name(),
            SECRET.into(),
            Duration::from_secs(5),
        );
        let id: GeneralId = "maint-x-1-0".parse().expect("id");
        k.submit(&id, SessionId(7), 4, "p").expect("admitted");
        rig.cut();
        let ok = (0..3).any(|_| k.submit(&id, SessionId(7), 4, "p").is_ok());
        assert!(ok, "the connection was never made again");
        assert_eq!(rig.connects(), 2);
    }
}
