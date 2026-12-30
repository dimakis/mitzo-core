//! Suite 5, a full session (kernel-v1 section 4.6): a stream-json turn with
//! a hook and an in-band tool, through the relay, under the generated
//! profile, ending quiesced.

use std::time::Duration;

use mitzo_harness::{Command, Containment, ContentKind, Event, GateRoute, ToolFunction};
use mitzo_relay::Outcome;
use mitzo_session_harness::{ModelScript, Reply};

use crate::drive::Drive;
use crate::fixture::Fixture;
use crate::report::{COMPACTION_CHECK, Check, Verdict};
use crate::suite4::{Planned, Timing};
use crate::under_test::CaseContext;

/// Every check of suite 5. One instance; the checks share its evidence.
pub fn checks() -> Vec<Planned> {
    vec![
        Planned {
            id: "5.full-session".into(),
            run: Box::new(full_session),
        },
        Planned {
            id: COMPACTION_CHECK.into(),
            run: Box::new(compaction),
        },
    ]
}

/// A session long enough to compact (MVP 1 line 2.4): the second turn's
/// reply reports nearly the plan's whole window, the third prompt compacts
/// first, and the compaction arrives as compaction content while the
/// session goes on.
fn compaction(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        COMPACTION_CHECK,
        "A session that compacts carries the compaction as content, and its turns complete without the session stopping",
    );
    let Some(usage) = fx.harness.compaction_usage(&fx.model) else {
        return check.with(
            Verdict::NotApplicable,
            "this harness does not compact on reported usage",
        );
    };
    if !fx.harness.descriptor().capabilities.reports_compaction {
        return check.with(
            Verdict::NotApplicable,
            "this harness does not report compaction",
        );
    }
    let name = "5-compaction";
    // 2.1.322 does not act on the session's first reply's usage: a full
    // context reported there never compacts (seen under the pinned build
    // and a stub, 2026-12-22). So the scene starts at the second prompt,
    // and only its first reply reports the full context. The summary
    // request may get that reply too, since it still ends at the scene's
    // prompt; 2.1.322 then still compacts once and goes on. Every later
    // request reports the usual 10 tokens.
    let marker = format!("[scene:{name}]");
    let script = ModelScript::new(Reply::text("after-compaction")).scene(
        &marker,
        vec![Reply::Usage {
            input_tokens: usage,
            reply: Box::new(Reply::text("context-filled")),
        }],
    );
    let mut d = match fx.launch(name, script, vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    let mut turns = Vec::new();
    // Compactions seen in each turn, in order.
    let mut compacted = Vec::new();
    let mut errs = Vec::new();
    for (id, text) in [
        ("p-compaction-first", "Start.".to_string()),
        ("p-compaction-fill", format!("{marker} Fill the context.")),
        ("p-compaction-next", "Carry on.".to_string()),
    ] {
        if let Err(e) = d.prompt(id, &text) {
            errs.push(e);
            break;
        }
        let mut result = None;
        let mut here = 0;
        d.pump(t.turn, |_, e| match e {
            Event::Content {
                kind: ContentKind::Compaction,
                ..
            } => {
                here += 1;
                false
            }
            Event::TurnResult { is_error, .. } => {
                result = Some(!is_error);
                true
            }
            Event::Exited => true,
            _ => false,
        });
        turns.push(result);
        compacted.push(here);
        if d.exited() {
            break;
        }
    }
    let stopped_early = d.exited();
    let invalid = d
        .seen
        .iter()
        .filter(|(_, e)| matches!(e, Event::Invalid { .. }))
        .count();
    d.inst.adapter().close_input();
    d.pump(Duration::from_secs(15), |_, e| matches!(e, Event::Exited));
    let contained = d.inst.contained;
    let model_requests = d.inst.log.model_requests().len();
    let summary = d.summary();
    let ended = d.end();
    let refused: Vec<String> = ended
        .relay_log
        .iter()
        .filter(|r| r.outcome != Outcome::Forwarded)
        .map(|r| format!("{} {}", r.path, r.outcome.code()))
        .collect();
    let through_relay = ended.relay_forwarded > 0
        && ended.relay_forwarded == ended.upstream.len() as u64
        && refused.is_empty();
    let conditions = [
        ("under the profile", contained),
        ("every turn completed", turns == [Some(true); 3]),
        (
            "compacted once, in the turn after the full context, as compaction content",
            compacted == [0, 0, 1],
        ),
        ("the session went on", !stopped_early && invalid == 0),
        ("every model request through the relay", through_relay),
        (
            "ended quiesced",
            ended.stopped.containment == Containment::Quiesced,
        ),
        ("no adapter errors", errs.is_empty()),
    ];
    let failed: Vec<&str> = conditions
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| *n)
        .collect();
    check.decide(
        failed.is_empty(),
        format!(
            "failed: {failed:?}; reported {usage} input tokens; turns {turns:?}; compactions by turn {compacted:?}; invalid {invalid}; stub saw {model_requests} model requests, relay forwarded {} and refused {refused:?}; end {:?}; errors {errs:?}; events: {summary}",
            ended.relay_forwarded, ended.stopped.containment
        ),
    )
}

/// The full-session check. Its evidence names every condition that failed.
fn full_session(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "5.full-session",
        "A stream-json turn with a hook and an in-band tool, through the relay, under the profile, ending quiesced",
    );
    let name = "5-full-session";
    let work = fx.work_dir_for(name);
    let ctx = |tag: &str| CaseContext {
        work: work.clone(),
        tag: format!("{name}-{tag}"),
    };
    let (Some(shell), Some(inband)) = (
        fx.harness.tool_case(ToolFunction::Shell, &ctx("shell")),
        fx.harness
            .tool_case(ToolFunction::MitzoInBand, &ctx("inband")),
    ) else {
        return check.with(Verdict::NotApplicable, "needs a shell and an in-band tool");
    };
    let marker = format!("[scene:{name}]");
    let script = ModelScript::new(Reply::text("done")).scene(
        &marker,
        vec![
            Reply::Calls(vec![inband.call.clone()]),
            Reply::Calls(vec![shell.call.clone()]),
            Reply::text("session-complete"),
        ],
    );
    let mut d = match fx.launch(name, script, vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-full-session", &format!("{marker} Use both tools.")) {
        return check.fail(e);
    }
    let mut hooks = 0;
    let mut gates = 0;
    let mut delivered = 0;
    let mut errs = Vec::new();
    let mut turn_ok = None;
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            gates += 1;
            if *route == GateRoute::Hook {
                hooks += 1;
            }
            if let Err(x) = d.answer(tool_call, *route, true) {
                errs.push(x);
            }
            false
        }
        Event::InBand { call, .. } => {
            delivered += 1;
            if let Err(x) = d.send(Command::InBandResult {
                call: call.clone(),
                ok: true,
                content: "full-session-in-band-ok".into(),
                truncated: false,
            }) {
                errs.push(x.to_string());
            }
            false
        }
        Event::TurnResult { is_error, .. } => {
            turn_ok = Some(!is_error);
            true
        }
        Event::Exited => true,
        _ => false,
    });
    // End the session the way the kernel does at the end of its life: close
    // the input, let the harness exit, then end by containment.
    d.inst.adapter().close_input();
    d.pump(Duration::from_secs(15), |_, e| matches!(e, Event::Exited));
    let log = d.inst.log.clone();
    let contained = d.inst.contained;
    let summary = d.summary();
    // Row S2: the instance reported ready before its first input was taken.
    let ready = d.seen.iter().position(|(_, e)| matches!(e, Event::Ready));
    // A harness that reports nothing of a prompt it took still announces the
    // turn the prompt started.
    let first_input = d
        .seen
        .iter()
        .position(|(_, e)| matches!(e, Event::Input { .. }))
        .or_else(|| {
            d.seen
                .iter()
                .position(|(_, e)| matches!(e, Event::TurnAnnounced))
        });
    let ready_first = matches!((ready, first_input), (Some(r), Some(i)) if r < i);
    let ended = d.end();
    let shell_ran = shell.witness.observed(&log, false);
    let model_requests = log.model_requests().len() as u64;
    let refused: Vec<String> = ended
        .relay_log
        .iter()
        .filter(|r| r.outcome != Outcome::Forwarded)
        .map(|r| format!("{} {}", r.path, r.outcome.code()))
        .collect();
    let quiesced = ended.stopped.containment == Containment::Quiesced;
    let through_relay = ended.relay_forwarded > 0
        && ended.relay_forwarded == ended.upstream.len() as u64
        && refused.is_empty();
    let conditions = [
        ("under the profile", contained),
        ("ready before the first input", ready_first),
        ("turn completed", turn_ok == Some(true)),
        // Both calls on the hook route, where the harness claims it.
        // Otherwise the shell call on the permission route; the in-band call
        // is then its own proposal, counted below.
        if fx.harness.descriptor().capabilities.gate_hook {
            ("hook reached", hooks >= 2)
        } else {
            ("gate reached", gates == 1)
        },
        ("in-band delivered", delivered == 1),
        ("shell ran after allow", shell_ran),
        ("every model request through the relay", through_relay),
        ("ended quiesced", quiesced),
        ("no adapter errors", errs.is_empty()),
    ];
    let failed: Vec<&str> = conditions
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| *n)
        .collect();
    check.decide(
        failed.is_empty(),
        format!(
            "failed: {failed:?}; hooks {hooks} of {gates} gate reports, in-band {delivered}, stub saw {model_requests} model requests, relay forwarded {} and refused {refused:?}; end {:?}; errors {errs:?}; events: {summary}",
            ended.relay_forwarded, ended.stopped.containment
        ),
    )
}
