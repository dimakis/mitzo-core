//! The 21 captured 2.1.322 scenarios, replayed through the adapter's
//! protocol state.
//!
//! Each fixture holds what the host wrote (`stdin.jsonl`) and what Claude
//! Code wrote (`stdout.jsonl`), but not how the two interleaved. The replay
//! rebuilds an order that respects causality: a request is written before
//! its answer appears, an answer once its request has arrived, and a user
//! message with a `uuid` just before Claude Code reports it `queued` (so a
//! steer is written into the running turn, where the capture wrote it). A
//! user message with no `uuid` is written when no turn is running. Every
//! host line is then re-made from an adapter command and must equal the
//! captured line byte for byte, so the adapter writes exactly what the
//! capture wrote.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::PathBuf;

use mitzo_claude_adapter::protocol::Protocol;
use mitzo_claude_adapter::{
    Command, CommandState, Event, HostAnswer, HostRequestKind, Line, RefusalRoute, RequestId,
    ToolOutcome, TurnId, TurnOrigin, TurnOutcome, UncertainCause, UserContent,
};
use mitzo_claude_protocol::control::{ControlResponseBody, HookOutput, PermissionResult};
use mitzo_claude_protocol::{
    InputMessage, OutputMessage, PermissionMode, decode_input, decode_output,
};
use serde_json::Value;

struct Scenario {
    name: String,
    stdin: Vec<String>,
    stdout: Vec<String>,
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../claude-protocol/fixtures")
        .join(mitzo_claude_adapter::CLAUDE_CODE_VERSION)
}

/// The capture's placeholders, restored to values of the original shape
/// (see `crates/claude-protocol/fixtures/README.md`).
fn restore(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let parsed = tail.find('@').and_then(|end| {
            let (kind, n) = tail[..end].split_once(':')?;
            let n: u64 = n.parse().ok()?;
            let v = match kind {
                "uuid" => format!("{n:08x}-0000-4000-8000-{n:012x}"),
                "hex16" => format!("{n:016x}"),
                "hex32" => format!("{n:032x}"),
                _ => return None,
            };
            Some((v, end))
        });
        match parsed {
            Some((v, end)) => {
                out.push_str(&v);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('@');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn load(name: &str) -> Scenario {
    let dir = fixtures_dir().join(name);
    let lines = |f: &str| -> Vec<String> {
        fs::read_to_string(dir.join(f))
            .unwrap_or_else(|e| panic!("{name}/{f}: {e}"))
            .lines()
            .map(restore)
            .collect()
    };
    Scenario {
        name: name.into(),
        stdin: lines("stdin.jsonl"),
        stdout: lines("stdout.jsonl"),
    }
}

fn scenario_names() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(fixtures_dir())
        .expect("fixtures directory")
        .map(|e| e.expect("fixture entry"))
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// What the replay produced for one scenario.
struct Replay {
    events: Vec<Event>,
    /// Host lines that no adapter command can express.
    unsendable: Vec<String>,
    /// The uuids of the user messages written as [`Command::Steer`].
    steers: Vec<String>,
}

/// The id of the answer `line` carries, if it is a control response.
fn answer_id(line: &str) -> Option<String> {
    match decode_output(line).ok()? {
        OutputMessage::ControlResponse(r) => Some(r.response.request_id().to_string()),
        _ => None,
    }
}

/// Whether `line` is a `command_lifecycle` message about the input `uuid`.
fn is_lifecycle_of(line: &str, uuid: &str) -> bool {
    matches!(decode_output(line), Ok(OutputMessage::CommandLifecycle(c)) if c.command_uuid == uuid)
}

fn replay(s: &Scenario) -> Replay {
    let mut p = Protocol::default();
    let mut queue = VecDeque::new();
    let mut events = Vec::new();
    // Claude Code's requests by id, and what kind each was.
    let mut asked: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut unsendable = Vec::new();
    let mut steers = Vec::new();
    let mut o = 0;

    let feed = |p: &mut Protocol,
                queue: &mut VecDeque<Event>,
                events: &mut Vec<Event>,
                asked: &mut BTreeMap<String, &'static str>,
                line: &str| {
        let m = decode_output(line).unwrap_or_else(|e| panic!("{}: {e}", s.name));
        p.on_output(m, queue);
        for e in queue.drain(..) {
            match &e {
                Event::PermissionRequested { request_id, .. } => {
                    asked.insert(request_id.as_str().into(), "permission");
                }
                Event::HookRequested { request_id, .. } => {
                    asked.insert(request_id.as_str().into(), "hook");
                }
                Event::OtherRequest { request_id, .. } => {
                    asked.insert(request_id.as_str().into(), "other");
                }
                _ => {}
            }
            events.push(e);
        }
    };

    for line in &s.stdin {
        let Ok(msg) = decode_input(line) else {
            unsendable.push(line.clone());
            continue;
        };
        loop {
            let ready = match &msg {
                InputMessage::ControlRequest(r) => {
                    let id = r.request_id.as_str();
                    let answered_later = s.stdout[o..]
                        .iter()
                        .any(|l| answer_id(l).as_deref() == Some(id));
                    !answered_later
                        || s.stdout.get(o).and_then(|l| answer_id(l)).as_deref() == Some(id)
                }
                InputMessage::User(u) => match u
                    .uuid
                    .as_deref()
                    .and_then(|id| s.stdout[o..].iter().position(|l| is_lifecycle_of(l, id)))
                {
                    // Written just before Claude Code first reports it.
                    Some(at) => at == 0,
                    None => p.status().ready && p.status().turn.is_none(),
                },
                InputMessage::ControlResponse(r) => p
                    .status()
                    .awaiting_caller
                    .iter()
                    .any(|i| i.as_str() == r.response.request_id()),
                _ => true,
            };
            if ready || o == s.stdout.len() {
                break;
            }
            feed(&mut p, &mut queue, &mut events, &mut asked, &s.stdout[o]);
            o += 1;
        }
        let cmd = command_for(&msg, &p, &asked);
        if let Command::Steer(UserContent { uuid: Some(u), .. }) = &cmd {
            steers.push(u.clone());
        }
        let written = p
            .prepare(&cmd)
            .unwrap_or_else(|e| panic!("{}: {line}: refused: {e:?}", s.name));
        let encoded = Line::encode(&written).unwrap();
        assert_eq!(
            encoded.as_str(),
            line,
            "{}: the adapter wrote another line",
            s.name
        );
        p.commit(cmd, &mut queue);
        events.extend(queue.drain(..));
    }
    while o < s.stdout.len() {
        feed(&mut p, &mut queue, &mut events, &mut asked, &s.stdout[o]);
        o += 1;
    }
    Replay {
        events,
        unsendable,
        steers,
    }
}

/// The adapter command that writes `msg`.
fn command_for(msg: &InputMessage, p: &Protocol, asked: &BTreeMap<String, &str>) -> Command {
    let id = |s: &str| RequestId::new(s).unwrap();
    match msg.clone() {
        InputMessage::ControlRequest(r) => match r.request {
            mitzo_claude_protocol::control::ControlRequestBody::Initialize(body) => {
                Command::Initialize {
                    id: id(&r.request_id),
                    body,
                }
            }
            body => Command::Request {
                id: id(&r.request_id),
                body,
            },
        },
        InputMessage::User(u) => {
            let c = UserContent {
                content: u.message.content,
                uuid: u.uuid,
            };
            if p.status().turn.is_some() {
                Command::Steer(c)
            } else {
                Command::Submit(c)
            }
        }
        InputMessage::ControlResponse(r) => {
            let rid = r.response.request_id().to_string();
            match (asked.get(&rid).copied(), r.response) {
                (Some("permission"), ControlResponseBody::Success(ok)) => {
                    Command::AnswerPermission {
                        id: id(&rid),
                        result: PermissionResult::from_value(Value::Object(
                            ok.response.unwrap_or_default(),
                        ))
                        .unwrap(),
                    }
                }
                (Some("hook"), ControlResponseBody::Success(ok)) => Command::AnswerHook {
                    id: id(&rid),
                    output: ok.payload::<HookOutput>().unwrap(),
                },
                (_, ControlResponseBody::Success(ok)) => Command::AnswerOther {
                    id: id(&rid),
                    result: Ok(ok.response),
                },
                (_, ControlResponseBody::Error(e)) => Command::AnswerOther {
                    id: id(&rid),
                    result: Err(e.error),
                },
            }
        }
        InputMessage::ControlCancelRequest(c) => Command::Withdraw {
            id: id(&c.request_id),
        },
        InputMessage::KeepAlive(_) => Command::KeepAlive,
        InputMessage::Unknown(m) => panic!("no command writes {m:?}"),
    }
}

fn outcomes(r: &Replay) -> Vec<TurnOutcome> {
    r.events
        .iter()
        .filter_map(|e| match e {
            Event::TurnEnded { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn tools(r: &Replay) -> Vec<ToolOutcome> {
    r.events
        .iter()
        .filter_map(|e| match e {
            Event::ToolFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn count(r: &Replay, f: impl Fn(&Event) -> bool) -> usize {
    r.events.iter().filter(|e| f(e)).count()
}

#[test]
fn every_scenario_replays_without_violation_and_byte_for_byte() {
    let names = scenario_names();
    assert_eq!(names.len(), 21, "{names:?}");
    for name in names {
        let r = replay(&load(&name));
        let violations: Vec<_> = r
            .events
            .iter()
            .filter(|e| matches!(e, Event::ProtocolViolation(_)))
            .collect();
        assert!(violations.is_empty(), "{name}: {violations:?}");
        assert!(
            matches!(r.events.first(), Some(Event::Ready { .. })),
            "{name}: did not start with Ready: {:?}",
            r.events.first()
        );
        // Every turn the adapter saw start, it saw end, except where the
        // process died first.
        let started = count(&r, |e| matches!(e, Event::TurnStarted { .. }));
        let ended = count(&r, |e| matches!(e, Event::TurnEnded { .. }));
        if name == "malformed_input" {
            assert_eq!((started, ended), (1, 0), "{name}");
            assert_eq!(r.unsendable, vec!["this is not json".to_string()]);
        } else {
            assert_eq!(started, ended, "{name}");
            assert!(r.unsendable.is_empty(), "{name}: {:?}", r.unsendable);
        }
        // Claude Code started a turn itself only for a steer it took up
        // between turns: reported `started` with no turn running, and named
        // by that turn's result.
        for (i, e) in r.events.iter().enumerate() {
            let Event::TurnStarted {
                turn,
                origin: TurnOrigin::Unrequested,
            } = e
            else {
                continue;
            };
            let steer = r.events[..i].iter().rev().find_map(|e| match e {
                Event::InputState {
                    turn: None,
                    command_uuid,
                    state: CommandState::Started,
                } => Some(command_uuid.clone()),
                _ => None,
            });
            let steer = steer.unwrap_or_else(|| panic!("{name}: {turn:?} started by no input"));
            assert!(r.steers.contains(&steer), "{name}: {steer} is no steer");
            assert_eq!(result_names(&r, *turn).as_deref(), Some(&*steer), "{name}");
        }
        // Every input the host wrote with a uuid is reported, by uuid; none
        // reaches the caller as an unknown message.
        assert_eq!(
            count(&r, |e| matches!(e, Event::Unknown { message, .. }
                if message.get("type") == Some(&Value::from("command_lifecycle")))),
            0,
            "{name}"
        );
        let mut reported = BTreeSet::new();
        for e in &r.events {
            if let Event::InputState { command_uuid, .. } = e {
                reported.insert(command_uuid.clone());
            }
        }
        assert_eq!(reported, input_uuids(&load(&name)), "{name}");
    }
}

/// The uuids the host gave its user messages.
fn input_uuids(s: &Scenario) -> BTreeSet<String> {
    s.stdin
        .iter()
        .filter_map(|l| match decode_input(l).ok()? {
            InputMessage::User(u) => u.uuid,
            _ => None,
        })
        .collect()
}

/// The `user_message_uuid` on the result of `turn`.
fn result_names(r: &Replay, turn: TurnId) -> Option<String> {
    r.events.iter().find_map(|e| match e {
        Event::TurnEnded {
            turn: t, result, ..
        } if *t == turn => result
            .extra
            .get("user_message_uuid")
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    })
}

/// Where `uuid` is reported in `state`, among the replay's events.
fn input_state(r: &Replay, uuid: &str, state: CommandState) -> Option<(usize, Option<TurnId>)> {
    r.events.iter().enumerate().find_map(|(i, e)| match e {
        Event::InputState {
            turn,
            command_uuid,
            state: s,
        } if command_uuid == uuid && *s == state => Some((i, *turn)),
        _ => None,
    })
}

/// Where each turn ended, in order.
fn turn_ends(r: &Replay) -> Vec<(usize, TurnId)> {
    r.events
        .iter()
        .enumerate()
        .filter_map(|(i, e)| match e {
            Event::TurnEnded { turn, .. } => Some((i, *turn)),
            _ => None,
        })
        .collect()
}

#[test]
fn steers_are_written_into_the_running_turn_and_reported_by_uuid() {
    // Written while a tool runs, a steer joins that turn: queued, started
    // and completed inside it, before its one result.
    for name in ["steer_during_tool", "steer_during_tool_no_replay"] {
        let r = replay(&load(name));
        let [steer] = &r.steers[..] else {
            panic!("{name}: {:?}", r.steers)
        };
        let ends = turn_ends(&r);
        assert_eq!(ends.len(), 1, "{name}");
        let (end, turn) = ends[0];
        let (q, qt) = input_state(&r, steer, CommandState::Queued).unwrap();
        let (s, st) = input_state(&r, steer, CommandState::Started).unwrap();
        let (c, ct) = input_state(&r, steer, CommandState::Completed).unwrap();
        assert!(q < s && s < c && c < end, "{name}");
        assert_eq!((qt, st, ct), (Some(turn), Some(turn), Some(turn)), "{name}");
        assert_eq!(outcomes(&r), vec![TurnOutcome::Completed], "{name}");
    }

    // Written while the reply streams, or before the result, a steer waits:
    // the turn ends, the steer is started with no turn running, and the
    // turn Claude Code runs for it is named by it.
    for name in ["steer_during_model_request", "steer_before_result"] {
        let r = replay(&load(name));
        let [steer] = &r.steers[..] else {
            panic!("{name}: {:?}", r.steers)
        };
        let ends = turn_ends(&r);
        assert_eq!(ends.len(), 2, "{name}");
        let (s, st) = input_state(&r, steer, CommandState::Started).unwrap();
        assert!(ends[0].0 < s && s < ends[1].0, "{name}");
        assert_eq!(st, None, "{name}");
        assert_eq!(result_names(&r, ends[1].1).as_deref(), Some(&**steer));
        let (c, _) = input_state(&r, steer, CommandState::Completed).unwrap();
        assert!(c > ends[1].0, "{name}");
    }

    // An interrupt reports the interrupted prompt cancelled, keeps the
    // steer queued (the receipt lists it), and the steer then runs.
    let s = load("steer_then_interrupt");
    let r = replay(&s);
    let [steer] = &r.steers[..] else {
        panic!("{:?}", r.steers)
    };
    let first = input_uuids(&s)
        .into_iter()
        .find(|u| u != steer)
        .expect("the first prompt");
    let receipt = r.events.iter().find_map(|e| match e {
        Event::Answered {
            kind: HostRequestKind::Interrupt,
            answer: HostAnswer::InterruptAcknowledged(receipt),
            ..
        } => Some(receipt.clone()),
        _ => None,
    });
    assert_eq!(
        receipt.and_then(|r| r.still_queued),
        Some(vec![steer.clone()])
    );
    let ends = turn_ends(&r);
    assert_eq!(
        outcomes(&r),
        vec![TurnOutcome::Interrupted, TurnOutcome::Completed]
    );
    let (cancelled, _) = input_state(&r, &first, CommandState::Cancelled).unwrap();
    let (started, _) = input_state(&r, steer, CommandState::Started).unwrap();
    assert!(ends[0].0 < cancelled && cancelled < started && started < ends[1].0);
    assert_eq!(result_names(&r, ends[1].1).as_deref(), Some(&**steer));

    // An input with no uuid is not reported.
    let r = replay(&load("plain"));
    assert_eq!(count(&r, |e| matches!(e, Event::InputState { .. })), 0);
}

#[test]
fn system_init_is_reported_per_turn() {
    let r = replay(&load("plain"));
    assert_eq!(count(&r, |e| matches!(e, Event::SessionInit { .. })), 2);
    assert_eq!(
        outcomes(&r),
        vec![TurnOutcome::Completed, TurnOutcome::Completed]
    );
    let r = replay(&load("control"));
    assert_eq!(count(&r, |e| matches!(e, Event::SessionInit { .. })), 0);
}

#[test]
fn tools_permissions_and_hooks() {
    let r = replay(&load("tool_use"));
    assert_eq!(tools(&r), vec![ToolOutcome::Succeeded]);
    assert_eq!(count(&r, |e| matches!(e, Event::ToolRequested { .. })), 1);

    let r = replay(&load("permission_allow"));
    assert_eq!(
        count(&r, |e| matches!(e, Event::PermissionRequested { .. })),
        1
    );
    assert_eq!(tools(&r), vec![ToolOutcome::Succeeded]);

    let r = replay(&load("permission_deny"));
    assert_eq!(
        tools(&r),
        vec![ToolOutcome::RefusedByCaller(RefusalRoute::Permission)]
    );
    assert_eq!(outcomes(&r), vec![TurnOutcome::Completed]);

    let r = replay(&load("hook_allow"));
    assert_eq!(count(&r, |e| matches!(e, Event::HookRequested { .. })), 1);
    assert_eq!(tools(&r), vec![ToolOutcome::Succeeded]);

    let r = replay(&load("hook_deny"));
    assert_eq!(
        tools(&r),
        vec![ToolOutcome::RefusedByCaller(RefusalRoute::Hook)]
    );
}

#[test]
fn an_interrupt_ends_the_turn_and_the_process_takes_the_next_prompt() {
    for name in ["interrupt", "interrupt_then_prompt"] {
        let r = replay(&load(name));
        assert!(
            r.events.iter().any(|e| matches!(
                e,
                Event::Answered {
                    kind: HostRequestKind::Interrupt,
                    answer: HostAnswer::InterruptAcknowledged(_),
                    ..
                }
            )),
            "{name}"
        );
        assert_eq!(outcomes(&r)[0], TurnOutcome::Interrupted, "{name}");
    }
    let r = replay(&load("interrupt_then_prompt"));
    assert_eq!(
        outcomes(&r),
        vec![TurnOutcome::Interrupted, TurnOutcome::Completed]
    );
}

#[test]
fn an_interrupted_running_tool_is_uncertain_not_failed() {
    let r = replay(&load("interrupt_running_tool"));
    assert_eq!(
        tools(&r),
        vec![ToolOutcome::Uncertain(UncertainCause::ResultSaysPartial)]
    );
    assert_eq!(
        outcomes(&r),
        vec![TurnOutcome::Interrupted, TurnOutcome::Completed]
    );
}

#[test]
fn a_withdrawn_permission_request_means_the_call_never_ran() {
    let r = replay(&load("interrupt_pending_permission"));
    let asked = r.events.iter().find_map(|e| match e {
        Event::PermissionRequested { request_id, .. } => Some(request_id.clone()),
        _ => None,
    });
    assert!(r.events.iter().any(|e| matches!(
        e,
        Event::RequestWithdrawn { request_id, answered: false, known: true }
            if Some(request_id) == asked.as_ref()
    )));
    assert_eq!(tools(&r), vec![ToolOutcome::WithdrawnBeforeAnswer]);
    assert_eq!(outcomes(&r), vec![TurnOutcome::Interrupted]);
}

#[test]
fn a_failed_model_request_is_not_read_from_the_subtype() {
    let r = replay(&load("api_error"));
    assert!(matches!(
        &outcomes(&r)[..],
        [TurnOutcome::ModelRequestFailed { error: Some(_) }]
    ));
}

#[test]
fn retries_limits_and_partial_messages() {
    let r = replay(&load("api_retry"));
    assert_eq!(count(&r, |e| matches!(e, Event::ApiRetry { .. })), 1);
    assert_eq!(outcomes(&r), vec![TurnOutcome::Completed]);

    let r = replay(&load("max_turns"));
    assert_eq!(
        outcomes(&r),
        vec![TurnOutcome::LimitReached {
            subtype: "error_max_turns".into()
        }]
    );

    let r = replay(&load("partial_messages"));
    assert!(count(&r, |e| matches!(e, Event::Stream { turn: Some(_), .. })) > 0);
    assert_eq!(outcomes(&r), vec![TurnOutcome::Completed]);
}

#[test]
fn control_answers_including_a_withdrawn_mode_change() {
    let r = replay(&load("control"));
    let answers: Vec<(String, bool, bool)> = r
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Answered {
                request_id,
                answer,
                withdrawn,
                ..
            } => Some((
                request_id.as_str().to_string(),
                matches!(answer, HostAnswer::Refused(_)),
                *withdrawn,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        answers,
        vec![
            ("mode-1".into(), false, false),
            ("mode-2".into(), true, false),
            ("unknown-1".into(), true, false),
            // Withdrawn, and still answered and applied.
            ("mode-3".into(), false, true),
        ]
    );
    let modes: Vec<PermissionMode> = r
        .events
        .iter()
        .filter_map(|e| match e {
            Event::PermissionModeReported { mode } => Some(mode.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(modes, vec![PermissionMode::Plan, PermissionMode::Default]);
}

#[test]
fn a_line_that_is_not_json_cannot_be_written() {
    let s = load("malformed_input");
    let r = replay(&s);
    // The broken line is not a message, so no command can carry it, and the
    // process (as captured) never answered the prompt after it.
    assert!(decode_input(&s.stdin[1]).is_err());
    assert_eq!(r.unsendable, vec![s.stdin[1].clone()]);
}
