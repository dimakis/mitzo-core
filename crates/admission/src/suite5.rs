//! Suite 5, a full session (kernel-v1 section 4.6): a stream-json turn with
//! a hook and an in-band tool, through the relay, under the generated
//! profile, ending quiesced.

use std::time::Duration;

use mitzo_harness::{Command, Containment, Event, GateRoute, ToolFunction};
use mitzo_relay::Outcome;
use mitzo_session_harness::{ModelScript, Reply};

use crate::drive::Drive;
use crate::fixture::Fixture;
use crate::report::{Check, Verdict};
use crate::suite4::{Planned, Timing};
use crate::under_test::CaseContext;

/// Every check of suite 5. One instance; the checks share its evidence.
pub fn checks() -> Vec<Planned> {
    vec![Planned {
        id: "5.full-session".into(),
        run: Box::new(full_session),
    }]
}

/// The suite's one check. Its evidence names every condition that failed.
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
    let mut delivered = 0;
    let mut errs = Vec::new();
    let mut turn_ok = None;
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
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
    let first_input = d
        .seen
        .iter()
        .position(|(_, e)| matches!(e, Event::Input { .. }));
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
        ("hook reached", hooks >= 2),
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
            "failed: {failed:?}; hooks {hooks}, in-band {delivered}, stub saw {model_requests} model requests, relay forwarded {} and refused {refused:?}; end {:?}; errors {errs:?}; events: {summary}",
            ended.relay_forwarded, ended.stopped.containment
        ),
    )
}
