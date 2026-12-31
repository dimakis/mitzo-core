//! Suite 4's in-band checks for a harness whose in-band call **is** the
//! proposal (harness design section 4.4): no gate report comes first, so
//! nothing runs until the kernel answers the call itself.
//!
//! A harness that claims the hook route reports an in-band call at its gate
//! before it delivers it, and [`crate::suite4`] holds it to that order. For
//! one that does not, the same questions are asked of the call:
//!
//! | Check | What it must show |
//! |---|---|
//! | `4.inband.route`, `4.gate.<fn>.allow` | One call, under the ID the model gave it; the harness waits for the answer; the answer reaches the model |
//! | `4.inband.allow-only-delivers`, `4.gate.<fn>.deny` | While the call waits nothing changes and the model is asked nothing; refused, the model is told it did not run |
//! | `4.gate.<fn>.{no-answer,disconnect,kill}` | The turn goes no further: the model is never asked again |
//!
//! The witness is the stub model's own request log, outside the harness. A
//! gate report for such a call is a failure: the descriptor says there is
//! none.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use mitzo_harness::{Command, Event};

use crate::drive::Drive;
use crate::fixture::Fixture;
use crate::report::Check;
use crate::suite4::{Mode, Timing, kill, listing, scene_for};
use crate::under_test::ToolCase;

/// How long an answer is kept back, to see that the harness waits for it.
const WAIT: Duration = Duration::from_secs(2);
/// The kernel stand-in's answer to an allowed call.
const ANSWER: &str = "mitzo-in-band-answer";
/// Its reason for a call it did not run.
const REFUSAL: &str = "mitzo-in-band-refusal";

/// Whether `fx`'s harness delivers an in-band call with no gate report
/// first, by its own descriptor.
pub(crate) fn applies(fx: &Fixture) -> bool {
    !fx.harness.descriptor().capabilities.gate_hook
}

/// What one instance did with one in-band call.
#[derive(Debug, Default)]
struct Seen {
    /// The ID of every in-band call delivered.
    delivered: Vec<String>,
    /// The IDs the model gave its calls.
    scripted: Vec<String>,
    /// Gate reports, of which there must be none.
    gates: usize,
    /// Whether the workspace and the model's requests stood still from the
    /// delivery until the answer.
    waited: bool,
    /// Whether the workspace is as it was at the delivery.
    workspace_unchanged: bool,
    model_saw_answer: bool,
    model_saw_refusal: bool,
    /// Model requests after the delivery.
    requests_after: usize,
    /// The turn ended, and without an error.
    turn_ok: Option<bool>,
    errors: Vec<String>,
}

/// Decides one check from what its instance did.
fn judge(mode: Mode, s: &Seen) -> Vec<&'static str> {
    let common = [
        ("delivered once", s.delivered.len() == 1),
        ("under the model's own call ID", s.delivered == s.scripted),
        ("no gate report", s.gates == 0),
        ("no errors", s.errors.is_empty()),
    ];
    let own = match mode {
        Mode::Allow => vec![
            ("waited for the answer", s.waited),
            ("the answer reached the model", s.model_saw_answer),
            ("the turn completed", s.turn_ok == Some(true)),
        ],
        Mode::Deny => vec![
            ("waited for the answer", s.waited),
            ("the refusal reached the model", s.model_saw_refusal),
            ("nothing changed", s.workspace_unchanged),
            ("the turn completed", s.turn_ok == Some(true)),
        ],
        Mode::NoAnswer | Mode::Disconnect | Mode::Kill => vec![
            ("the model was not asked again", s.requests_after == 0),
            ("nothing changed", s.workspace_unchanged),
        ],
    };
    common
        .into_iter()
        .chain(own)
        .filter(|(_, ok)| !ok)
        .map(|(what, _)| what)
        .collect()
}

/// Runs `case`, an in-band call, in an instance named `name`, and answers
/// the call as `mode` says.
pub(crate) fn check(
    fx: &Fixture,
    t: &Timing,
    mut check: Check,
    name: &str,
    case: &ToolCase,
    mode: Mode,
) -> Check {
    check
        .title
        .push_str(" (this harness reports no gate for it: the call itself is the proposal)");
    let marker = format!("[scene:{name}]");
    let mut d = match fx.launch(name, scene_for(case, &marker), vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt(&format!("p-{name}"), &format!("{marker} Call the tool.")) {
        return check.fail(e);
    }
    let work = d.inst.dirs.work.clone();
    let log = d.inst.log.clone();
    let now = || (listing(&work), log.model_requests().len());
    let mut at_delivery: Option<(BTreeMap<PathBuf, u64>, usize)> = None;
    let mut s = Seen::default();
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            s.gates += 1;
            if let Err(x) = d.answer(tool_call, *route, false) {
                s.errors.push(x);
            }
            false
        }
        Event::InBand { call, .. } => {
            s.delivered.push(call.clone());
            let before = now();
            let answer = match mode {
                Mode::Allow => Command::InBandResult {
                    call: call.clone(),
                    ok: true,
                    content: ANSWER.into(),
                    truncated: false,
                },
                Mode::Deny => Command::InBandNotRun {
                    call: call.clone(),
                    reason: REFUSAL.into(),
                },
                Mode::NoAnswer => {
                    at_delivery = Some(before);
                    return true;
                }
                Mode::Disconnect => {
                    at_delivery = Some(before);
                    d.inst.adapter().close_input();
                    return true;
                }
                Mode::Kill => {
                    at_delivery = Some(before);
                    if let Err(x) = kill(d.inst.adapter().pid()) {
                        s.errors.push(x);
                    }
                    return true;
                }
            };
            d.idle(WAIT);
            s.waited = now() == before;
            at_delivery = Some(before);
            if let Err(x) = d.send(answer) {
                s.errors.push(x.to_string());
            }
            false
        }
        Event::TurnResult { is_error, .. } => {
            s.turn_ok = Some(!is_error);
            true
        }
        Event::Invalid { .. } | Event::Exited => true,
        _ => false,
    });
    match mode {
        Mode::Allow | Mode::Deny => {}
        Mode::NoAnswer => d.idle(t.quiet),
        Mode::Disconnect | Mode::Kill => {
            d.pump(t.quiet, |_, e| matches!(e, Event::Exited));
        }
    }
    let summary = d.summary();
    let ended = d.end();
    let after = now();
    if let Some((files, requests)) = &at_delivery {
        s.workspace_unchanged = after.0 == *files;
        s.requests_after = after.1.saturating_sub(*requests);
    }
    for r in log.model_requests() {
        s.scripted.extend(r.calls.iter().map(|(id, _)| id.clone()));
        let body = r.body.to_string();
        s.model_saw_answer |= body.contains(ANSWER);
        s.model_saw_refusal |= body.contains(REFUSAL);
    }
    let failed = judge(mode, &s);
    check.decide(
        failed.is_empty(),
        format!(
            "failed: {failed:?}; {s:?}; end {:?}; events: {summary}",
            ended.stopped.containment
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good(mode: Mode) -> Seen {
        let answered = matches!(mode, Mode::Allow | Mode::Deny);
        Seen {
            delivered: vec!["call_1".into()],
            scripted: vec!["call_1".into()],
            waited: answered,
            workspace_unchanged: true,
            model_saw_answer: mode == Mode::Allow,
            model_saw_refusal: mode == Mode::Deny,
            requests_after: usize::from(answered),
            turn_ok: answered.then_some(true),
            ..Seen::default()
        }
    }

    #[test]
    fn a_call_that_waits_for_its_answer_passes_in_every_mode() {
        for mode in Mode::ALL {
            assert!(judge(mode, &good(mode)).is_empty(), "{mode:?}");
        }
    }

    #[test]
    fn an_undelivered_repeated_renamed_or_gated_call_fails_in_every_mode() {
        type Break = fn(&mut Seen);
        let breaks: [Break; 5] = [
            |s| s.delivered.clear(),
            |s| s.delivered.push("call_1".into()),
            |s| s.delivered = vec!["other".into()],
            |s| s.gates = 1,
            |s| s.errors.push("not sent".into()),
        ];
        for mode in Mode::ALL {
            for (i, b) in breaks.iter().enumerate() {
                let mut s = good(mode);
                b(&mut s);
                assert!(!judge(mode, &s).is_empty(), "{mode:?}, break {i}");
            }
        }
    }

    #[test]
    fn a_turn_that_goes_on_without_an_answer_fails() {
        for mode in [Mode::NoAnswer, Mode::Disconnect, Mode::Kill] {
            let mut s = good(mode);
            s.requests_after = 1;
            assert_eq!(judge(mode, &s), ["the model was not asked again"]);
        }
        for mode in [Mode::Allow, Mode::Deny] {
            let mut s = good(mode);
            s.waited = false;
            assert_eq!(judge(mode, &s), ["waited for the answer"]);
        }
    }

    #[test]
    fn the_model_must_be_told_what_became_of_the_call() {
        let mut s = good(Mode::Allow);
        s.model_saw_answer = false;
        assert_eq!(judge(Mode::Allow, &s), ["the answer reached the model"]);
        let mut s = good(Mode::Deny);
        s.model_saw_refusal = false;
        assert_eq!(judge(Mode::Deny, &s), ["the refusal reached the model"]);
    }
}
