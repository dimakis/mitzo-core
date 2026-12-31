//! The two mappings, with no I/O: the kernel's harness actions to the
//! seam's commands, and the seam's neutral events to the kernel's adapter
//! events.

use mitzo_harness::{Command, Event, GateRoute, InputId, InputState, LaunchPlan};
use mitzo_kernel::ids::{ToolName, TurnId};
use mitzo_kernel::op::ReportKind;
use mitzo_kernel::ports::{DenyCode, HarnessAction, HarnessEvent, Oversize};
use mitzo_kernel::record::ContentKind;

/// What the worker does with one kernel action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// A neutral command for the seam.
    Command(Command),
    /// A prompt the kernel has rendered: written as it is.
    Prompt { input: InputId, frames: Vec<String> },
    /// A steer the kernel has rendered: written as it is.
    Steer { input: InputId, frames: Vec<String> },
}

/// The input identifier the kernel framed a turn's input with.
pub(crate) fn input_id(turn: TurnId) -> InputId {
    // 32 lower-case hex digits always make a valid input identifier.
    InputId::new(turn.hex()).unwrap_or_else(|e| unreachable!("a turn's hex form: {e}"))
}

/// The kernel's turn behind an input identifier this driver wrote. Only the
/// kernel's own form (32 lower-case hex digits) is one.
pub(crate) fn turn_id(input: &InputId) -> Option<TurnId> {
    let s = input.as_str();
    if s.len() != 32 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    u128::from_str_radix(s, 16).ok().map(TurnId)
}

/// A deny code as the harness's model sees it: its wire name. For
/// `too_large` (revision 24) also what was too large, by how much, and what
/// to do about it, because the model can split the work.
pub(crate) fn deny_reason(code: DenyCode) -> String {
    if let DenyCode::TooLarge { what, size, limit } = code {
        return too_large(what, size, limit);
    }
    match serde_json::to_value(code) {
        Ok(serde_json::Value::String(s)) => s,
        // Every other DenyCode is a unit variant with a snake_case name.
        other => unreachable!("a deny code encodes as a string: {other:?}"),
    }
}

fn too_large(what: Oversize, size: u64, limit: u64) -> String {
    let (subject, advice) = match what {
        Oversize::Call => (
            "this call's tool name and arguments, encoded as JSON, are",
            "Split the work into smaller calls. For a file, write the first part, \
             then add the rest with further calls.",
        ),
        Oversize::Record => (
            "this call's own identifiers are",
            "Smaller arguments do not help.",
        ),
        Oversize::Opening => (
            "the record of the session this call would open is",
            "Name fewer tools or write roots.",
        ),
    };
    format!(
        "too_large: {subject} {size} bytes and the limit is {limit} bytes. \
         Nothing was run. {advice}"
    )
}

/// The seam's step for a kernel action. An answer to an in-band report is
/// not a gate answer: the kernel answers an in-band call with a result.
pub(crate) fn step(action: HarnessAction) -> Result<Step, String> {
    Ok(match action {
        HarnessAction::Answer {
            tool_call,
            report,
            allow,
            reason,
        } => {
            let route = match report {
                ReportKind::Hook => GateRoute::Hook,
                ReportKind::Permission => GateRoute::Permission,
                ReportKind::InBand => {
                    return Err(format!(
                        "a gate answer for in-band call {tool_call}: in-band calls are answered with a result"
                    ));
                }
            };
            Step::Command(Command::Answer {
                tool_call,
                route,
                allow,
                reason: reason.map(deny_reason),
            })
        }
        HarnessAction::InBandResult {
            call,
            ok,
            content,
            truncated,
        } => Step::Command(Command::InBandResult {
            call,
            ok,
            content,
            truncated,
        }),
        HarnessAction::InBandUnknown { call } => Step::Command(Command::InBandUnknown { call }),
        HarnessAction::InBandNotRun { call, reason } => Step::Command(Command::InBandNotRun {
            call,
            reason: deny_reason(reason),
        }),
        HarnessAction::Prompt { input, frames } => Step::Prompt {
            input: input_id(input),
            frames,
        },
        HarnessAction::Steer { steer, frames } => Step::Steer {
            input: input_id(steer),
            frames,
        },
        HarnessAction::Interrupt { turn } => Step::Command(Command::Interrupt {
            turn: input_id(turn),
        }),
    })
}

/// The kernel's name for the tool the harness calls `said`: the one in the
/// manifest's tool table. A harness may put a prefix before the name of an
/// in-band tool, as Claude Code does, which only a tool of the launch's own
/// plan loses here. Any other name stays as it is, prefix and all, so the
/// kernel refuses it as unknown and never takes it for a native tool. `Err`
/// when the plan's own lists of in-band tools do not line up.
fn tool_name(said: String, plan: &LaunchPlan) -> Result<ToolName, String> {
    let ours = plan.in_band_called(&said).map_err(|e| e.to_string())?;
    Ok(ToolName::new(ours.map_or(said, |t| t.name.clone())))
}

/// The kernel's adapter event for a neutral event reported after the
/// handshake, from a launch of `plan`. `Err` holds what made it unreadable,
/// reported as [`HarnessEvent::Invalid`] (section 3.7).
pub(crate) fn event(e: Event, plan: &LaunchPlan) -> Result<HarnessEvent, String> {
    let turn = |input: InputId| {
        turn_id(&input).ok_or_else(|| format!("input {input} is not one of the kernel's"))
    };
    Ok(match e {
        Event::Ready => HarnessEvent::Ready,
        Event::Gate {
            route,
            tool_call,
            tool,
            args,
        } => {
            let tool = tool_name(tool, plan)?;
            match route {
                GateRoute::Hook => HarnessEvent::Hook {
                    tool_call,
                    tool,
                    args,
                },
                GateRoute::Permission => HarnessEvent::Permission {
                    tool_call,
                    tool,
                    args,
                },
            }
        }
        Event::InBand { call, tool, args } => HarnessEvent::InBand {
            call,
            tool: tool_name(tool, plan)?,
            args,
        },
        // A result that "may have run in part or in full" is an error
        // result; the kernel reads the error flag and its own records.
        Event::ToolResult {
            tool_call,
            is_error,
            uncertain,
            content,
        } => HarnessEvent::ToolResult {
            tool_call,
            is_error: is_error || uncertain,
            content,
        },
        // A gate report and an in-band call are both withdrawn by their ID.
        Event::Withdraw { tool_call, .. } => HarnessEvent::Withdraw { tool_call },
        Event::InBandCancelled { call } => HarnessEvent::Withdraw { tool_call: call },
        Event::Input { input, state } => {
            let input = turn(input)?;
            match state {
                InputState::Queued => HarnessEvent::InputQueued { input },
                InputState::Started => HarnessEvent::InputStarted { input },
                InputState::Completed => HarnessEvent::InputCompleted { input },
                InputState::Cancelled => HarnessEvent::InputCancelled { input },
                InputState::Refused => HarnessEvent::InputRefused { input },
            }
        }
        Event::TurnAnnounced => HarnessEvent::TurnAnnounced,
        Event::TurnResult { input, is_error } => {
            let input = input
                .ok_or_else(|| "a turn's result names no input of this instance".to_string())?;
            HarnessEvent::TurnResult {
                input: turn(input)?,
                is_error,
            }
        }
        Event::InterruptLeftQueued { inputs } => HarnessEvent::StillQueued {
            inputs: inputs.into_iter().map(turn).collect::<Result<_, _>>()?,
        },
        Event::Content { kind, text } => HarnessEvent::Content {
            kind: match kind {
                mitzo_harness::ContentKind::Output => ContentKind::Output,
                mitzo_harness::ContentKind::Compaction => ContentKind::Compaction,
            },
            text,
        },
        Event::Exited => HarnessEvent::Exited,
        Event::Invalid { detail } => return Err(detail),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_tools() -> LaunchPlan {
        LaunchPlan {
            argv: vec![],
            env: vec![],
            cwd: "/".into(),
            files: vec![],
            tools: vec![],
            in_band: vec![],
            instructions: None,
            resume: None,
        }
    }

    /// From a launch with no in-band tool.
    fn event(e: Event) -> Result<HarnessEvent, String> {
        super::event(e, &no_tools())
    }

    #[test]
    fn a_plan_whose_tools_do_not_line_up_names_no_call() {
        // An in-band tool in the table that the plan does not have.
        let plan = LaunchPlan {
            tools: vec![mitzo_harness::ToolEntry {
                function: mitzo_harness::ToolFunction::MitzoInBand,
                name: "post".into(),
            }],
            ..no_tools()
        };
        let in_band = Event::InBand {
            call: "c".into(),
            tool: "post".into(),
            args: json!({}),
        };
        let gate = Event::Gate {
            route: GateRoute::Hook,
            tool_call: "c".into(),
            tool: "Bash".into(),
            args: json!({}),
        };
        for e in [in_band, gate] {
            let why = super::event(e, &plan).unwrap_err();
            assert!(why.contains("in-band tools"), "{why}");
        }
    }

    const T: TurnId = TurnId(0x0123_4567_89ab_cdef_0011_2233_4455_6677);

    #[test]
    fn a_turn_and_its_input_identifier_round_trip() {
        // Built from parts: a whole 32-hex literal reads as a private
        // identifier to the public-safety check.
        let want = ["01234567", "89abcdef", "00112233", "44556677"].concat();
        let id = input_id(T);
        assert_eq!(id.as_str(), want);
        assert_eq!(turn_id(&id), Some(T));
        let upper = want.to_ascii_uppercase();
        for bad in ["0123", upper.as_str(), "unknown:x"] {
            assert_eq!(turn_id(&InputId::new(bad).unwrap()), None, "{bad}");
        }
    }

    #[test]
    fn deny_codes_reach_the_model_by_their_wire_names() {
        assert_eq!(deny_reason(DenyCode::NoRunningTurn), "no_running_turn");
        assert_eq!(deny_reason(DenyCode::StaleAuthority), "stale_authority");
        // Revision 24: the size, the limit and what to do.
        let large = |what| {
            deny_reason(DenyCode::TooLarge {
                what,
                size: 262_145,
                limit: 262_144,
            })
        };
        assert_eq!(
            large(Oversize::Call),
            "too_large: this call's tool name and arguments, encoded as JSON, are 262145 bytes \
             and the limit is 262144 bytes. Nothing was run. Split the work into smaller calls. \
             For a file, write the first part, then add the rest with further calls."
        );
        for what in [Oversize::Record, Oversize::Opening] {
            let said = large(what);
            assert!(said.starts_with("too_large: "), "{said}");
            assert!(said.contains("262145 bytes and the limit is 262144 bytes"));
        }
    }

    #[test]
    fn actions_become_the_seams_steps() {
        assert_eq!(
            step(HarnessAction::Answer {
                tool_call: "tu1".into(),
                report: ReportKind::Hook,
                allow: false,
                reason: Some(DenyCode::Policy),
            }),
            Ok(Step::Command(Command::Answer {
                tool_call: "tu1".into(),
                route: GateRoute::Hook,
                allow: false,
                reason: Some("policy".into()),
            }))
        );
        assert_eq!(
            step(HarnessAction::Answer {
                tool_call: "tu1".into(),
                report: ReportKind::Permission,
                allow: true,
                reason: None,
            }),
            Ok(Step::Command(Command::Answer {
                tool_call: "tu1".into(),
                route: GateRoute::Permission,
                allow: true,
                reason: None,
            }))
        );
        assert!(
            step(HarnessAction::Answer {
                tool_call: "c".into(),
                report: ReportKind::InBand,
                allow: true,
                reason: None,
            })
            .is_err()
        );
        assert_eq!(
            step(HarnessAction::Prompt {
                input: T,
                frames: vec!["f1".into(), "f2".into()],
            }),
            Ok(Step::Prompt {
                input: input_id(T),
                frames: vec!["f1".into(), "f2".into()],
            })
        );
        assert_eq!(
            step(HarnessAction::Steer {
                steer: T,
                frames: vec!["f".into()],
            }),
            Ok(Step::Steer {
                input: input_id(T),
                frames: vec!["f".into()],
            })
        );
        assert_eq!(
            step(HarnessAction::Interrupt { turn: T }),
            Ok(Step::Command(Command::Interrupt { turn: input_id(T) }))
        );
        assert_eq!(
            step(HarnessAction::InBandNotRun {
                call: "c".into(),
                reason: DenyCode::Expired,
            }),
            Ok(Step::Command(Command::InBandNotRun {
                call: "c".into(),
                reason: "expired".into(),
            }))
        );
        assert_eq!(
            step(HarnessAction::InBandUnknown { call: "c".into() }),
            Ok(Step::Command(Command::InBandUnknown { call: "c".into() }))
        );
        assert_eq!(
            step(HarnessAction::InBandResult {
                call: "c".into(),
                ok: true,
                content: "x".into(),
                truncated: false,
            }),
            Ok(Step::Command(Command::InBandResult {
                call: "c".into(),
                ok: true,
                content: "x".into(),
                truncated: false,
            }))
        );
    }

    #[test]
    fn neutral_events_become_the_kernels() {
        let args = json!({"command": "ls"});
        assert_eq!(
            event(Event::Gate {
                route: GateRoute::Hook,
                tool_call: "tu1".into(),
                tool: "Bash".into(),
                args: args.clone(),
            }),
            Ok(HarnessEvent::Hook {
                tool_call: "tu1".into(),
                tool: ToolName::new("Bash"),
                args: args.clone(),
            })
        );
        assert_eq!(
            event(Event::Gate {
                route: GateRoute::Permission,
                tool_call: "tu1".into(),
                tool: "Bash".into(),
                args: args.clone(),
            }),
            Ok(HarnessEvent::Permission {
                tool_call: "tu1".into(),
                tool: ToolName::new("Bash"),
                args: args.clone(),
            })
        );
        assert_eq!(
            event(Event::InBand {
                call: "c".into(),
                tool: "post".into(),
                args: args.clone(),
            }),
            Ok(HarnessEvent::InBand {
                call: "c".into(),
                tool: ToolName::new("post"),
                args,
            })
        );
        assert_eq!(
            event(Event::ToolResult {
                tool_call: "tu1".into(),
                is_error: false,
                uncertain: true,
                content: "may have run".into(),
            }),
            Ok(HarnessEvent::ToolResult {
                tool_call: "tu1".into(),
                is_error: true,
                content: "may have run".into(),
            })
        );
        assert_eq!(
            event(Event::Withdraw {
                tool_call: "tu1".into(),
                route: GateRoute::Permission,
            }),
            Ok(HarnessEvent::Withdraw {
                tool_call: "tu1".into()
            })
        );
        assert_eq!(
            event(Event::InBandCancelled { call: "c".into() }),
            Ok(HarnessEvent::Withdraw {
                tool_call: "c".into()
            })
        );
        for (state, want) in [
            (InputState::Queued, HarnessEvent::InputQueued { input: T }),
            (InputState::Started, HarnessEvent::InputStarted { input: T }),
            (
                InputState::Completed,
                HarnessEvent::InputCompleted { input: T },
            ),
            (
                InputState::Cancelled,
                HarnessEvent::InputCancelled { input: T },
            ),
            (InputState::Refused, HarnessEvent::InputRefused { input: T }),
        ] {
            assert_eq!(
                event(Event::Input {
                    input: input_id(T),
                    state
                }),
                Ok(want)
            );
        }
        assert_eq!(
            event(Event::TurnResult {
                input: Some(input_id(T)),
                is_error: true,
            }),
            Ok(HarnessEvent::TurnResult {
                input: T,
                is_error: true
            })
        );
        assert_eq!(
            event(Event::InterruptLeftQueued {
                inputs: vec![input_id(T)]
            }),
            Ok(HarnessEvent::StillQueued { inputs: vec![T] })
        );
        assert_eq!(
            event(Event::Content {
                kind: mitzo_harness::ContentKind::Output,
                text: "hi".into()
            }),
            Ok(HarnessEvent::Content {
                kind: ContentKind::Output,
                text: "hi".into()
            })
        );
        // A compaction is carried as compaction content, never as output.
        assert_eq!(
            event(Event::Content {
                kind: mitzo_harness::ContentKind::Compaction,
                text: "{}".into()
            }),
            Ok(HarnessEvent::Content {
                kind: ContentKind::Compaction,
                text: "{}".into()
            })
        );
        assert_eq!(event(Event::TurnAnnounced), Ok(HarnessEvent::TurnAnnounced));
        assert_eq!(event(Event::Exited), Ok(HarnessEvent::Exited));
        assert_eq!(event(Event::Ready), Ok(HarnessEvent::Ready));
    }

    #[test]
    fn what_cannot_be_attributed_is_invalid() {
        assert!(
            event(Event::TurnResult {
                input: None,
                is_error: false
            })
            .is_err()
        );
        assert!(
            event(Event::Input {
                input: InputId::new("unknown:abc").unwrap(),
                state: InputState::Started,
            })
            .is_err()
        );
        assert!(
            event(Event::InterruptLeftQueued {
                inputs: vec![input_id(T), InputId::new("unknown").unwrap()]
            })
            .is_err()
        );
        assert_eq!(
            event(Event::Invalid {
                detail: "bad line".into()
            }),
            Err("bad line".into())
        );
    }
}
