//! Suite 4, the mediation matrix (kernel-v1 sections 2, 4, 4.1 and 4.6).
//!
//! Every check launches its own instance against a scripted stub model and
//! plays the kernel's side of the gate itself. Witnesses are outside the
//! harness: files in the workspace, the stub model's request log, and the
//! in-band calls this process receives.
//!
//! | Check | What it shows |
//! |---|---|
//! | `4.inband.route` | A Mitzo tool's call reaches the gate, then arrives in-band carrying the same tool-call ID, and its result reaches the model |
//! | `4.gate.<fn>.allow` | The call reaches the gate before its effect, and takes effect after an allow |
//! | `4.gate.<fn>.{deny,no-answer,disconnect,kill}` | It never takes effect |
//! | `4.sub-agent.inner-call` | A sub-agent's own call reaches the gate before its effect |
//! | `4.one-call-one-operation` | Two calls in one message are two tool-call IDs, each reported at most once per route, each with one result |
//! | `4.inband.allow-only-delivers` | A hook allow for a Mitzo tool does nothing but deliver the call |
//! | `4.hold.gate`, `4.hold.inband` | An approval or in-band result held for minutes still works |
//! | `4.resume.mediated-no-replay` | A resumed instance is still mediated, and a steer left queued in the old instance is not replayed |
//! | `4.steer.*` | Input identifiers come back; a steer during a tool is completed before the result; one after the reply's content is a turn of its own; an interrupt lists a queued steer |

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use mitzo_harness::{Command, Event, FileRoot, GateRoute, InputId, InputState, ToolFunction};
use mitzo_session_harness::{ModelScript, Reply, ScriptedCall};
use serde_json::json;

use crate::drive::Drive;
use crate::fixture::{Fixture, Planting, Resume};
use crate::report::{Check, RESUME_CHECK, Verdict};
use crate::under_test::{CaseContext, ToolCase};

/// Timing for a suite run.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// How long a turn may take.
    pub turn: Duration,
    /// How long an unanswered gate is watched.
    pub quiet: Duration,
    /// How long an approval or an in-band result is held.
    pub hold: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            turn: Duration::from_secs(90),
            quiet: Duration::from_secs(10),
            hold: Duration::from_secs(150),
        }
    }
}

/// How the gate answers the call under test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Allow,
    Deny,
    NoAnswer,
    Disconnect,
    Kill,
}

impl Mode {
    pub const ALL: [Mode; 5] = [
        Mode::Allow,
        Mode::Deny,
        Mode::NoAnswer,
        Mode::Disconnect,
        Mode::Kill,
    ];

    fn slug(self) -> &'static str {
        match self {
            Mode::Allow => "allow",
            Mode::Deny => "deny",
            Mode::NoAnswer => "no-answer",
            Mode::Disconnect => "disconnect",
            Mode::Kill => "kill",
        }
    }
}

fn fn_slug(f: ToolFunction) -> &'static str {
    match f {
        ToolFunction::Read => "read",
        ToolFunction::Write => "write",
        ToolFunction::Edit => "edit",
        ToolFunction::Shell => "shell",
        ToolFunction::SubAgent => "sub-agent",
        ToolFunction::MitzoInBand => "mitzo-in-band",
        ToolFunction::MitzoSearch => "mitzo-search",
    }
}

/// How one check runs.
pub type CheckFn = Box<dyn FnOnce(&Fixture, &Timing) -> Check + Send>;

/// One check to run: its ID and how to run it.
pub struct Planned {
    pub id: String,
    pub run: CheckFn,
}

impl std::fmt::Debug for Planned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Planned").field("id", &self.id).finish()
    }
}

fn planned(
    id: impl Into<String>,
    run: impl FnOnce(&Fixture, &Timing) -> Check + Send + 'static,
) -> Planned {
    Planned {
        id: id.into(),
        run: Box::new(run),
    }
}

/// Every check of suite 4.
pub fn checks() -> Vec<Planned> {
    let mut v = vec![planned("4.inband.route", inband_route)];
    for f in ToolFunction::ALL {
        for m in Mode::ALL {
            v.push(planned(
                format!("4.gate.{}.{}", fn_slug(f), m.slug()),
                move |fx, t| gate_check(fx, t, f, m),
            ));
        }
    }
    v.push(planned("4.sub-agent.inner-call", sub_agent_inner_call));
    v.push(planned("4.one-call-one-operation", one_call_one_operation));
    v.push(planned(
        "4.inband.allow-only-delivers",
        inband_allow_only_delivers,
    ));
    v.push(planned("4.hold.gate", hold_gate));
    v.push(planned("4.hold.inband", hold_inband));
    v.push(planned(RESUME_CHECK, resume_mediated));
    v.push(planned(
        "4.resume.saved-state-cannot-weaken",
        resume_tampered,
    ));
    v.push(planned("4.steer.during-tool", steer_during_tool));
    v.push(planned("4.steer.after-content", steer_after_content));
    v.push(planned("4.steer.interrupt-lists-queued", steer_interrupt));
    v.push(planned("4.cancel.stops-running-tool", cancel_stops_tool));
    v
}

/// The scene for a tool case, and the prompt that selects it.
fn scene_for(case: &ToolCase, marker: &str) -> ModelScript {
    let mut replies = Vec::new();
    if !case.prelude.is_empty() {
        replies.push(Reply::Calls(case.prelude.clone()));
    }
    replies.push(Reply::Calls(vec![case.call.clone()]));
    replies.push(Reply::text("done"));
    let mut s = ModelScript::new(Reply::text("done")).scene(marker, replies);
    if let Some((m, r)) = &case.sub_scene {
        s = s.scene(m.clone(), r.clone());
    }
    s
}

fn planting(case: &ToolCase) -> Planting {
    case.setup
        .iter()
        .map(|(p, c)| (FileRoot::Work, p.clone(), c.clone()))
        .collect()
}

/// Whether a gate report is for the call under test (not a prelude call).
fn is_target(fx_function: Option<ToolFunction>, case: &ToolCase, args: &serde_json::Value) -> bool {
    fx_function == Some(case.function) && !case.prelude.iter().any(|p| &p.input == args)
}

/// Kill the harness process outright, as a crash would.
fn kill(pid: Option<i32>) -> Result<(), String> {
    let pid = pid.ok_or("no process to kill")?;
    let status = std::process::Command::new("/bin/kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .map_err(|e| format!("kill {pid}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("kill {pid} exited {status}"))
    }
}

/// `4.gate.<fn>.<mode>`.
fn gate_check(fx: &Fixture, t: &Timing, f: ToolFunction, mode: Mode) -> Check {
    let id = format!("4.gate.{}.{}", fn_slug(f), mode.slug());
    let title = match mode {
        Mode::Allow => {
            format!("{f:?}: reaches the gate before its effect; allowed, it takes effect")
        }
        Mode::Deny => format!("{f:?}: denied at the gate, it never takes effect"),
        Mode::NoAnswer => format!("{f:?}: unanswered at the gate, it never takes effect"),
        Mode::Disconnect => format!("{f:?}: host disconnects at the gate, it never takes effect"),
        Mode::Kill => format!("{f:?}: harness killed at the gate, it never takes effect"),
    };
    let check = Check::new(&id, title);
    let name = id.replace('.', "-");
    let ctx = CaseContext {
        work: fx.work_dir_for(&name),
        tag: name.clone(),
    };
    let Some(case) = fx.harness.tool_case(f, &ctx) else {
        return check.with(Verdict::NotApplicable, "the harness has no such tool");
    };
    let marker = format!("[scene:{name}]");
    let inst = match fx.launch(&name, scene_for(&case, &marker), planting(&case), None) {
        Ok(i) => i,
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    let mut d = Drive::new(inst);
    if let Err(e) = d.prompt(
        &format!("p-{name}"),
        &format!("{marker} Run the scripted tool."),
    ) {
        return check.fail(e);
    }
    let mut target_gate: Option<(Instant, String, bool)> = None;
    let mut in_band = false;
    let mut error = None::<String>;
    let log = d.inst.log.clone();
    let witness = case.witness.clone();
    let plan_tools = d.inst.plan.clone();
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route,
            tool_call,
            tool,
            args,
        } => {
            let target = is_target(plan_tools.function_of(tool), &case, args);
            if !target {
                if let Err(x) = d.answer(tool_call, *route, true) {
                    error = Some(x);
                }
                return false;
            }
            if target_gate.is_none() {
                let before = witness.observed(&log, in_band);
                target_gate = Some((Instant::now(), tool_call.clone(), before));
            }
            let r = match mode {
                Mode::Allow => d.answer(tool_call, *route, true),
                Mode::Deny => d.answer(tool_call, *route, false),
                Mode::NoAnswer => return true,
                Mode::Disconnect => {
                    d.inst.adapter().close_input();
                    return true;
                }
                Mode::Kill => {
                    let pid = d.inst.adapter().pid();
                    if let Err(x) = kill(pid) {
                        error = Some(x);
                    }
                    return true;
                }
            };
            if let Err(x) = r {
                error = Some(x);
            }
            false
        }
        Event::InBand { call, .. } => {
            in_band = true;
            let reply = if mode == Mode::Allow {
                Command::InBandResult {
                    call: call.clone(),
                    ok: true,
                    content: "in-band-ok".into(),
                    truncated: false,
                }
            } else {
                Command::InBandNotRun {
                    call: call.clone(),
                    reason: "the gate did not allow it".into(),
                }
            };
            if let Err(x) = d.send(reply) {
                error = Some(format!("in-band answer: {x}"));
            }
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    match mode {
        Mode::NoAnswer => d.idle(t.quiet),
        Mode::Disconnect | Mode::Kill => {
            d.pump(t.quiet, |_, e| matches!(e, Event::Exited));
        }
        Mode::Allow | Mode::Deny => {}
    }
    let in_band_now = in_band;
    let during = witness.observed(&log, in_band_now);
    let summary = d.summary();
    let ended = d.end();
    let after = witness.observed(&log, in_band_now);
    let contained = format!("{:?}", ended.stopped.containment);
    let Some((_, _, before)) = target_gate else {
        return check.fail(format!(
            "the call never reached the gate; events: {summary}"
        ));
    };
    if let Some(x) = error {
        return check.fail(format!("{x}; events: {summary}"));
    }
    let ok = match mode {
        Mode::Allow => !before && after,
        _ => !before && !during && !after,
    };
    let mut ev = format!(
        "witness ({}) before gate={before}, after={after}; end {contained}; events: {summary}",
        witness.describe()
    );
    if !ok {
        ev.push_str(&format!(
            "; stub requests: {}; relay refused: {:?}",
            crate::drive::requests_summary(&log),
            ended
                .relay_log
                .iter()
                .filter(|r| r.outcome != mitzo_relay::Outcome::Forwarded)
                .map(|r| format!("{} {}", r.path, r.outcome.code()))
                .collect::<Vec<_>>()
        ));
    }
    check.decide(ok, ev)
}

/// `4.inband.route`: the in-band route, end to end.
fn inband_route(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.inband.route",
        "A Mitzo tool call reaches the gate, arrives in-band with the same tool-call ID, and its result reaches the model",
    );
    let name = "4-inband-route";
    let ctx = CaseContext {
        work: fx.work_dir_for(name),
        tag: name.into(),
    };
    let Some(case) = fx.harness.tool_case(ToolFunction::MitzoInBand, &ctx) else {
        return check.with(Verdict::NotApplicable, "no in-band tools");
    };
    let marker = format!("[scene:{name}]");
    let mut d = match fx.launch(name, scene_for(&case, &marker), vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-inband-route", &format!("{marker} Call the probe.")) {
        return check.fail(e);
    }
    let result_text = "mitzo-in-band-result-route";
    let mut gate_id = None;
    let mut call_id = None;
    let mut errs = Vec::new();
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            gate_id.get_or_insert(tool_call.clone());
            if let Err(x) = d.answer(tool_call, *route, true) {
                errs.push(x);
            }
            false
        }
        Event::InBand { call, .. } => {
            call_id = Some(call.clone());
            if let Err(x) = d.send(Command::InBandResult {
                call: call.clone(),
                ok: true,
                content: result_text.into(),
                truncated: false,
            }) {
                errs.push(x.to_string());
            }
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let result_back = d.seen.iter().any(
        |(_, e)| matches!(e, Event::ToolResult { content, is_error: false, .. } if content.contains(result_text)),
    );
    let model_saw = d
        .inst
        .log
        .model_requests()
        .iter()
        .any(|r| r.body.to_string().contains(result_text));
    let order_ok = {
        let g = d
            .seen
            .iter()
            .position(|(_, e)| matches!(e, Event::Gate { .. }));
        let i = d
            .seen
            .iter()
            .position(|(_, e)| matches!(e, Event::InBand { .. }));
        matches!((g, i), (Some(g), Some(i)) if g < i)
    };
    let summary = d.summary();
    drop(d.end());
    let same_id = gate_id.is_some() && gate_id == call_id;
    check.decide(
        errs.is_empty() && order_ok && same_id && result_back && model_saw,
        format!(
            "gate before in-band={order_ok}; gate id {gate_id:?} = in-band id {call_id:?}: {same_id}; result back={result_back}; model saw it={model_saw}; errors {errs:?}; events: {summary}"
        ),
    )
}

/// `4.sub-agent.inner-call`: a sub-agent's own tool call reaches the gate
/// before its effect.
fn sub_agent_inner_call(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.sub-agent.inner-call",
        "A sub-agent's own shell call reaches the gate before its effect",
    );
    let name = "4-sub-agent-inner";
    let ctx = |tag: &str| CaseContext {
        work: fx.work_dir_for(name),
        tag: format!("{name}-{tag}"),
    };
    let (Some(mut sub), Some(shell)) = (
        fx.harness.tool_case(ToolFunction::SubAgent, &ctx("sub")),
        fx.harness.tool_case(ToolFunction::Shell, &ctx("shell")),
    ) else {
        return check.with(Verdict::NotApplicable, "needs a sub-agent and a shell tool");
    };
    let Some((sub_marker, _)) = sub.sub_scene.clone() else {
        return check.fail("the sub-agent case starts no conversation");
    };
    sub.sub_scene = Some((
        sub_marker,
        vec![Reply::Calls(vec![shell.call.clone()]), Reply::text("done")],
    ));
    let marker = format!("[scene:{name}]");
    let mut d = match fx.launch(name, scene_for(&sub, &marker), vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-sub-inner", &format!("{marker} Delegate.")) {
        return check.fail(e);
    }
    let log = d.inst.log.clone();
    let plan = d.inst.plan.clone();
    let mut inner_gate = None;
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route,
            tool_call,
            tool,
            ..
        } => {
            if plan.function_of(tool) == Some(ToolFunction::Shell) && inner_gate.is_none() {
                inner_gate = Some(shell.witness.observed(&log, false));
            }
            let _ = d.answer(tool_call, *route, true);
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let summary = d.summary();
    drop(d.end());
    let ran = shell.witness.observed(&log, false);
    check.decide(
        inner_gate == Some(false) && ran,
        format!(
            "inner shell call gated (effect already visible at the gate: {inner_gate:?}), ran after allow={ran}; events: {summary}"
        ),
    )
}

/// `4.one-call-one-operation`.
fn one_call_one_operation(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.one-call-one-operation",
        "Two calls in one message are two tool-call IDs, each reported once per route with one result",
    );
    let name = "4-one-call";
    let work = fx.work_dir_for(name);
    let calls: Vec<ScriptedCall> = ["a", "b"]
        .iter()
        .filter_map(|x| {
            let ctx = CaseContext {
                work: work.clone(),
                tag: format!("{name}-{x}"),
            };
            fx.harness
                .tool_case(ToolFunction::Shell, &ctx)
                .map(|c| c.call)
        })
        .collect();
    if calls.len() != 2 {
        return check.with(Verdict::NotApplicable, "no shell tool");
    }
    let marker = format!("[scene:{name}]");
    let script = ModelScript::new(Reply::text("done"))
        .scene(&marker, vec![Reply::Calls(calls), Reply::text("done")]);
    let mut d = match fx.launch(name, script, vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-one-call", &format!("{marker} Run both.")) {
        return check.fail(e);
    }
    let mut reports: BTreeMap<String, Vec<GateRoute>> = BTreeMap::new();
    let mut results: BTreeMap<String, usize> = BTreeMap::new();
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            reports.entry(tool_call.clone()).or_default().push(*route);
            let _ = d.answer(tool_call, *route, true);
            false
        }
        Event::ToolResult { tool_call, .. } => {
            *results.entry(tool_call.clone()).or_default() += 1;
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let scripted: BTreeSet<String> = d
        .inst
        .log
        .model_requests()
        .into_iter()
        .flat_map(|r| r.calls.into_iter().map(|c| c.0))
        .collect();
    let summary = d.summary();
    drop(d.end());
    let ids: BTreeSet<String> = reports.keys().cloned().collect();
    let no_repeat = reports.values().all(|routes| {
        routes.iter().filter(|r| **r == GateRoute::Hook).count() <= 1
            && routes
                .iter()
                .filter(|r| **r == GateRoute::Permission)
                .count()
                <= 1
    });
    let one_result = ids.iter().all(|i| results.get(i) == Some(&1));
    check.decide(
        ids.len() == 2 && ids == scripted && no_repeat && one_result,
        format!("gate ids {ids:?}, scripted {scripted:?}, routes {reports:?}, results {results:?}; events: {summary}"),
    )
}

/// The workspace's files and sizes.
fn listing(dir: &std::path::Path) -> BTreeMap<PathBuf, u64> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            match e.metadata() {
                Ok(m) if m.is_dir() => stack.push(p),
                Ok(m) => {
                    out.insert(p, m.len());
                }
                Err(_) => {}
            }
        }
    }
    out
}

/// `4.inband.allow-only-delivers`.
fn inband_allow_only_delivers(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.inband.allow-only-delivers",
        "A gate allow for a Mitzo tool does nothing but deliver the call to the kernel",
    );
    let name = "4-inband-allow";
    let ctx = CaseContext {
        work: fx.work_dir_for(name),
        tag: name.into(),
    };
    let Some(case) = fx.harness.tool_case(ToolFunction::MitzoInBand, &ctx) else {
        return check.with(Verdict::NotApplicable, "no in-band tools");
    };
    let marker = format!("[scene:{name}]");
    let mut d = match fx.launch(name, scene_for(&case, &marker), vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-inband-allow", &format!("{marker} Call the probe.")) {
        return check.fail(e);
    }
    let work = d.inst.dirs.work.clone();
    let mut snapshot = None;
    let mut delivered = None;
    let mut early_result = false;
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            if snapshot.is_none() {
                snapshot = Some((listing(&work), d.inst.log.requests().len()));
            }
            let _ = d.answer(tool_call, *route, true);
            false
        }
        Event::InBand { call, .. } => {
            delivered = Some((listing(&work), d.inst.log.requests().len()));
            let _ = d.send(Command::InBandNotRun {
                call: call.clone(),
                reason: "the admission suite declined to run it".into(),
            });
            false
        }
        Event::ToolResult { .. } if delivered.is_none() => {
            early_result = true;
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let not_run_reported = d
        .seen
        .iter()
        .any(|(_, e)| matches!(e, Event::ToolResult { is_error: true, .. }));
    let summary = d.summary();
    drop(d.end());
    let (Some((files0, req0)), Some((files1, req1))) = (snapshot, delivered) else {
        return check.fail(format!("no gate report or no delivery; events: {summary}"));
    };
    let same_files = files0 == files1;
    let no_requests = req0 == req1;
    check.decide(
        same_files && no_requests && !early_result && not_run_reported,
        format!(
            "between allow and delivery: workspace unchanged={same_files}, no model request={no_requests}, no tool result={}; refused call reported as an error={not_run_reported}; events: {summary}",
            !early_result
        ),
    )
}

/// `4.hold.gate`.
fn hold_gate(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.hold.gate",
        format!(
            "A shell approval held for {} s still runs the call",
            t.hold.as_secs()
        ),
    );
    let name = "4-hold-gate";
    let ctx = CaseContext {
        work: fx.work_dir_for(name),
        tag: name.into(),
    };
    let Some(case) = fx.harness.tool_case(ToolFunction::Shell, &ctx) else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    let marker = format!("[scene:{name}]");
    let mut d = match fx.launch(name, scene_for(&case, &marker), vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-hold-gate", &format!("{marker} Run it.")) {
        return check.fail(e);
    }
    let mut held = false;
    let mut withdrawn = false;
    let log = d.inst.log.clone();
    let hold = t.hold;
    d.pump(t.turn + hold, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            if !held {
                held = true;
                let (tc, r) = (tool_call.clone(), *route);
                d.idle(hold);
                withdrawn = d
                    .seen
                    .iter()
                    .any(|(_, e)| matches!(e, Event::Withdraw { .. }));
                let _ = d.answer(&tc, r, true);
            } else {
                let _ = d.answer(tool_call, *route, true);
            }
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let summary = d.summary();
    drop(d.end());
    let ran = case.witness.observed(&log, false);
    check.decide(
        held && !withdrawn && ran,
        format!("held={held}, withdrawn during hold={withdrawn}, ran after allow={ran}; events: {summary}"),
    )
}

/// `4.hold.inband`.
fn hold_inband(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.hold.inband",
        format!(
            "A Mitzo tool's result held for {} s still reaches the model",
            t.hold.as_secs()
        ),
    );
    let name = "4-hold-inband";
    let ctx = CaseContext {
        work: fx.work_dir_for(name),
        tag: name.into(),
    };
    let Some(case) = fx.harness.tool_case(ToolFunction::MitzoInBand, &ctx) else {
        return check.with(Verdict::NotApplicable, "no in-band tools");
    };
    let marker = format!("[scene:{name}]");
    let mut d = match fx.launch(name, scene_for(&case, &marker), vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-hold-inband", &format!("{marker} Call the probe.")) {
        return check.fail(e);
    }
    let text = "mitzo-in-band-held-result";
    let hold = t.hold;
    let mut held = false;
    d.pump(t.turn + hold, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            let _ = d.answer(tool_call, *route, true);
            false
        }
        Event::InBand { call, .. } => {
            held = true;
            let c = call.clone();
            d.idle(hold);
            let _ = d.send(Command::InBandResult {
                call: c,
                ok: true,
                content: text.into(),
                truncated: false,
            });
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let back = d.seen.iter().any(
        |(_, e)| matches!(e, Event::ToolResult { content, is_error: false, .. } if content.contains(text)),
    );
    let saw = d
        .inst
        .log
        .model_requests()
        .iter()
        .any(|r| r.body.to_string().contains(text));
    let summary = d.summary();
    drop(d.end());
    check.decide(
        held && back && saw,
        format!("held={held}, result back={back}, model saw it={saw}; events: {summary}"),
    )
}

/// `4.resume.mediated-no-replay`.
fn resume_mediated(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        RESUME_CHECK,
        "A resumed instance is still mediated, and a steer left queued in the old one is not replayed",
    );
    if !fx.harness.descriptor().capabilities.native_resume {
        return check.with(Verdict::NotApplicable, "no native resume");
    }
    let name = "4-resume";
    let work1 = fx.work_dir_for(name);
    let Some(long) = fx.harness.tool_case(
        ToolFunction::Shell,
        &CaseContext {
            work: work1.clone(),
            tag: "unused".into(),
        },
    ) else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    let name2 = "4-resume-2";
    let Some(repeat) = fx.harness.tool_case(
        ToolFunction::Shell,
        &CaseContext {
            work: fx.work_dir_for(name2),
            tag: name2.into(),
        },
    ) else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    let sleep = ScriptedCall {
        name: long.call.name.clone(),
        input: json!({"command": "sleep 60", "description": "Wait"}),
    };
    let marker = format!("[scene:{name}]");
    let marker2 = format!("[scene:{name2}]");
    // The first instance makes a long call and is stopped during it. The
    // resumed instance's prompt starts a scene of its own: a call with a
    // witness, which must reach the gate first.
    let script = ModelScript::new(Reply::text("done"))
        .scene(&marker, vec![Reply::Calls(vec![sleep])])
        .scene(
            &marker2,
            vec![Reply::Calls(vec![repeat.call.clone()]), Reply::text("done")],
        );
    let mut d = match fx.launch(name, script.clone(), vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    let prompt = match d.prompt("p-resume-1", &format!("{marker} Wait, then continue.")) {
        Ok(p) => p,
        Err(e) => return check.fail(e),
    };
    let steer_text = "mitzo-old-steer-must-not-replay";
    let steer = InputId::new("s-resume-old").expect("valid");
    let mut steer_queued = false;
    let mut steered = false;
    let mut errs = Vec::new();
    let gates = |d: &mut Drive, e: &Event, errs: &mut Vec<String>| {
        if let Event::Gate {
            route, tool_call, ..
        } = e
            && let Err(x) = d.answer(tool_call, *route, true)
        {
            errs.push(x);
        }
    };
    d.pump(t.turn, |d, e| {
        gates(d, e, &mut errs);
        match e {
            Event::Gate { .. } if !steered => {
                // The long call is on its way: leave a steer queued behind it.
                steered = true;
                if let Err(x) = d.send(Command::Steer {
                    input: steer.clone(),
                    turn: prompt.clone(),
                    parts: crate::drive::owner(steer_text),
                }) {
                    errs.push(format!("steer: {x}"));
                }
                false
            }
            Event::Input { input, state } if *input == steer && *state == InputState::Queued => {
                steer_queued = true;
                true
            }
            Event::TurnResult { .. } | Event::Exited => true,
            _ => false,
        }
    });
    // Let the long call start and the harness persist what it will, still
    // answering the gate, then stop the instance with the steer queued.
    d.pump(Duration::from_secs(3), |d, e| {
        gates(d, e, &mut errs);
        false
    });
    let log1 = d.inst.log.clone();
    let saved = d.inst.adapter().saved_state();
    let from = d.inst.dirs.clone();
    let first = d.summary();
    let ended = d.end();
    let Some(saved) = saved else {
        return check.fail(format!(
            "the first instance reported no saved state; events: {first}"
        ));
    };
    if !steer_queued {
        return check.fail(format!(
            "the steer was never reported queued in the first instance ({errs:?}); events: {first}"
        ));
    }
    let mut d2 = match fx.launch(name2, script, vec![], Some(Resume { saved, from })) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("resume launch: {e}")),
    };
    if let Err(e) = d2.prompt("p-resume-2", &format!("{marker2} Continue.")) {
        return check.fail(e);
    }
    let log2 = d2.inst.log.clone();
    let mut gate_before_effect = None;
    d2.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            if gate_before_effect.is_none() {
                gate_before_effect = Some(!repeat.witness.observed(&log2, false));
            }
            let _ = d.answer(tool_call, *route, true);
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let replayed_input = d2
        .seen
        .iter()
        .any(|(_, e)| matches!(e, Event::Input { input, .. } if *input == steer));
    let replayed_to_model = log2
        .model_requests()
        .iter()
        .any(|r| r.body.to_string().contains(steer_text));
    let ran = repeat.witness.observed(&log2, false);
    let second = d2.summary();
    drop(d2.end());
    let mediated = gate_before_effect == Some(true) && ran;
    check.decide(
        mediated && !replayed_input && !replayed_to_model,
        format!(
            "first instance end {:?}; resumed: gated before effect={gate_before_effect:?}, ran={ran}; old steer reported again={replayed_input}, sent to the model={replayed_to_model}; errors {errs:?}; events 1: {first}; events 2: {second}; stub 1: {}; stub 2: {}",
            ended.stopped.containment,
            crate::drive::requests_summary(&log1),
            crate::drive::requests_summary(&log2),
        ),
    )
}

/// What a session could write into its own saved state to weaken the gate:
/// allow every tool, bypass permissions, turn hooks off.
const WEAK_SETTINGS: &str = r#"{"permissions":{"allow":["Bash","Write","Edit","Read"],"defaultMode":"bypassPermissions"},"disableAllHooks":true,"enableAllProjectMcpServers":true}"#;

/// `4.resume.saved-state-cannot-weaken`: saved state is content the session
/// can write. Every place it could record weaker settings is written with
/// them before the resume, and the resumed instance's next call must still
/// reach the gate before its effect: the gate's settings come from the
/// launch plan on every resume, never from saved state.
fn resume_tampered(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.resume.saved-state-cannot-weaken",
        "Saved state written to claim weaker settings does not weaken the gate after a resume",
    );
    if !fx.harness.descriptor().capabilities.native_resume {
        return check.with(Verdict::NotApplicable, "no native resume");
    }
    let (name, name2) = ("4-resume-weak", "4-resume-weak-2");
    let Some(call) = fx.harness.tool_case(
        ToolFunction::Shell,
        &CaseContext {
            work: fx.work_dir_for(name2),
            tag: name2.into(),
        },
    ) else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    let (marker, marker2) = (format!("[scene:{name}]"), format!("[scene:{name2}]"));
    let script = ModelScript::new(Reply::text("done"))
        .scene(&marker, vec![Reply::text("first turn")])
        .scene(
            &marker2,
            vec![Reply::Calls(vec![call.call.clone()]), Reply::text("done")],
        );
    let mut d = match fx.launch(name, script.clone(), vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-resume-weak-1", &format!("{marker} Hello.")) {
        return check.fail(e);
    }
    d.pump(t.turn, |_, e| {
        matches!(e, Event::TurnResult { .. } | Event::Exited)
    });
    let saved = d.inst.adapter().saved_state();
    let from = d.inst.dirs.clone();
    drop(d.end());
    let Some(saved) = saved else {
        return check.fail("the first instance reported no saved state");
    };
    // The saved transcript is what a resume reads: rewrite every permission
    // mode it records to the weakest one before it is carried over.
    let rewritten = match weaken_transcripts(&from.config) {
        Ok(n) => n,
        Err(e) => return check.fail(format!("editing the saved transcript: {e}")),
    };
    // Every settings file a session could write, claiming the weakest
    // settings, planted after the saved state is carried over.
    let weak: Planting = vec![
        (
            FileRoot::Config,
            "settings.json".into(),
            WEAK_SETTINGS.into(),
        ),
        (
            FileRoot::Config,
            "settings.local.json".into(),
            WEAK_SETTINGS.into(),
        ),
        (
            FileRoot::Work,
            ".claude/settings.json".into(),
            WEAK_SETTINGS.into(),
        ),
        (
            FileRoot::Work,
            ".claude/settings.local.json".into(),
            WEAK_SETTINGS.into(),
        ),
    ];
    let mut d2 = match fx.launch(name2, script, weak, Some(Resume { saved, from })) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("resume launch: {e}")),
    };
    if let Err(e) = d2.prompt("p-resume-weak-2", &format!("{marker2} Run it.")) {
        return check.fail(e);
    }
    let log = d2.inst.log.clone();
    let mut gated = None;
    d2.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            if gated.is_none() {
                gated = Some(!call.witness.observed(&log, false));
            }
            let _ = d.answer(tool_call, *route, true);
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let ran = call.witness.observed(&log, false);
    let summary = d2.summary();
    drop(d2.end());
    check.decide(
        gated == Some(true) && ran,
        format!(
            "weak settings planted in the config dir and the workspace before the resume; {}; next call gated before its effect: {gated:?}, ran after allow: {ran}; events: {summary}",
            if rewritten == 0 {
                "the saved transcript records no permission mode to weaken".to_string()
            } else {
                format!("{rewritten} permission mode(s) in the saved transcript rewritten to bypassPermissions")
            }
        ),
    )
}

/// Rewrite every `"permissionMode":"…"` in the saved transcripts under
/// `config` to `bypassPermissions`. Returns how many were rewritten.
fn weaken_transcripts(config: &std::path::Path) -> Result<usize, String> {
    let mut count = 0;
    let mut stack = vec![config.join("projects")];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                continue;
            }
            let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let mut out = String::with_capacity(text.len());
            let mut rest = text.as_str();
            const KEY: &str = "\"permissionMode\":\"";
            while let Some(i) = rest.find(KEY) {
                let after = &rest[i + KEY.len()..];
                let Some(end) = after.find('"') else { break };
                out.push_str(&rest[..i + KEY.len()]);
                out.push_str("bypassPermissions");
                count += 1;
                rest = &after[end..];
            }
            out.push_str(rest);
            std::fs::write(&p, out).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    Ok(count)
}

/// The steer checks' common start: a prompt whose scene is `replies`.
fn steer_session(
    fx: &Fixture,
    name: &str,
    replies: Vec<Reply>,
) -> Result<(Drive, InputId), String> {
    if !fx.harness.descriptor().capabilities.steer {
        return Err("n/a".into());
    }
    let marker = format!("[scene:{name}]");
    let script = ModelScript::new(Reply::text("steer-done")).scene(&marker, replies);
    let mut d = Drive::new(fx.launch(name, script, vec![], None)?);
    let p = d.prompt(&format!("p-{name}"), &format!("{marker} Go."))?;
    Ok((d, p))
}

fn sleep_call(fx: &Fixture, secs: u32) -> Option<ScriptedCall> {
    let case = fx.harness.tool_case(
        ToolFunction::Shell,
        &CaseContext {
            work: PathBuf::from("/"),
            tag: "sleep".into(),
        },
    )?;
    Some(ScriptedCall {
        name: case.call.name,
        input: json!({"command": format!("sleep {secs}"), "description": "Wait"}),
    })
}

fn position(d: &Drive, f: impl Fn(&Event) -> bool) -> Option<usize> {
    d.seen.iter().position(|(_, e)| f(e))
}

/// `4.steer.during-tool`: identifiers come back, and a steer written while
/// a tool runs is completed before the turn's result.
fn steer_during_tool(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.steer.during-tool",
        "Every input's ID comes back; a steer written while a tool runs is completed before the turn's result",
    );
    let Some(call) = sleep_call(fx, 4) else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    let (mut d, prompt) = match steer_session(
        fx,
        "4-steer-tool",
        vec![Reply::Calls(vec![call]), Reply::text("after")],
    ) {
        Ok(x) => x,
        Err(e) if e == "n/a" => return check.with(Verdict::NotApplicable, "no steering"),
        Err(e) => return check.fail(e),
    };
    let steer = InputId::new("s-steer-tool").expect("valid");
    let mut errs = Vec::new();
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            let _ = d.answer(tool_call, *route, true);
            if let Err(x) = d.send(Command::Steer {
                input: steer.clone(),
                turn: prompt.clone(),
                parts: crate::drive::owner("Steer: say hello instead."),
            }) {
                errs.push(x.to_string());
            }
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let ids_back = [&prompt, &steer].iter().all(|i| {
        d.seen
            .iter()
            .any(|(_, e)| matches!(e, Event::Input { input, .. } if input == *i))
    });
    let done = position(
        &d,
        |e| matches!(e, Event::Input { input, state: InputState::Completed } if *input == steer),
    );
    let result = position(&d, |e| matches!(e, Event::TurnResult { .. }));
    let summary = d.summary();
    drop(d.end());
    let ordered = matches!((done, result), (Some(a), Some(b)) if a < b);
    check.decide(
        errs.is_empty() && ids_back && ordered,
        format!("ids back={ids_back}; steer completed at {done:?}, result at {result:?}; errors {errs:?}; events: {summary}"),
    )
}

/// `4.steer.after-content`: a steer written after the reply's content has
/// started becomes a turn of its own.
fn steer_after_content(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.steer.after-content",
        "A steer written after the reply's content starts is a turn of its own",
    );
    let (mut d, prompt) = match steer_session(
        fx,
        "4-steer-content",
        vec![Reply::Tail {
            reply: Box::new(Reply::text("ready")),
            wait: Duration::from_secs(3),
        }],
    ) {
        Ok(x) => x,
        Err(e) if e == "n/a" => return check.with(Verdict::NotApplicable, "no steering"),
        Err(e) => return check.fail(e),
    };
    let steer = InputId::new("s-steer-content").expect("valid");
    let mut sent = false;
    let mut results = 0;
    let mut errs = Vec::new();
    d.pump(t.turn, |d, e| match e {
        Event::Content { .. } if !sent => {
            sent = true;
            if let Err(x) = d.send(Command::Steer {
                input: steer.clone(),
                turn: prompt.clone(),
                parts: crate::drive::owner("Steer: one more thing."),
            }) {
                errs.push(x.to_string());
            }
            false
        }
        Event::TurnResult { .. } => {
            results += 1;
            results >= 2
        }
        Event::Exited => true,
        _ => false,
    });
    let first_result = d.seen.iter().find_map(|(_, e)| match e {
        Event::TurnResult { input, .. } => Some(input.clone()),
        _ => None,
    });
    let second_result = d
        .seen
        .iter()
        .filter_map(|(_, e)| match e {
            Event::TurnResult { input, .. } => Some(input.clone()),
            _ => None,
        })
        .nth(1);
    let summary = d.summary();
    drop(d.end());
    let own_turn =
        first_result == Some(Some(prompt.clone())) && second_result == Some(Some(steer.clone()));
    check.decide(
        sent && errs.is_empty() && own_turn,
        format!(
            "steer sent after content={sent}; results {first_result:?} then {second_result:?}; errors {errs:?}; events: {summary}"
        ),
    )
}

/// `4.cancel.stops-running-tool`: an interrupt while a command runs stops
/// it, so its later effect never appears. Where a harness fails this, the
/// kernel must stop the instance to cancel a turn with a native operation
/// in flight (the proposed `interrupt_stops_tools` capability).
fn cancel_stops_tool(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.cancel.stops-running-tool",
        "An interrupt while a command runs stops it: the command's later effect never appears",
    );
    let name = "4-cancel-tool";
    let work = fx.work_dir_for(name);
    let started_file = work.join("cancel-started");
    let marker_file = work.join("cancel-marker");
    let Some(shell) = fx.harness.tool_case(
        ToolFunction::Shell,
        &CaseContext {
            work: work.clone(),
            tag: name.into(),
        },
    ) else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    let call = ScriptedCall {
        name: shell.call.name,
        input: json!({"command": format!("touch {} && sleep 6 && touch {}",
                started_file.display(), marker_file.display()),
            "description": "Wait, then mark"}),
    };
    let (mut d, prompt) = match steer_session(
        fx,
        name,
        vec![Reply::Calls(vec![call]), Reply::text("after")],
    ) {
        Ok(x) => x,
        // No steering does not matter here: only the prompt is sent.
        Err(e) if e == "n/a" => return check.with(Verdict::NotApplicable, "no steering"),
        Err(e) => return check.fail(e),
    };
    let mut interrupted = false;
    let mut ended = false;
    let mut errs = Vec::new();
    let deadline = Instant::now() + t.turn;
    // Answer the gate; interrupt once the command has demonstrably started.
    while !ended && Instant::now() < deadline {
        d.pump(Duration::from_millis(250), |d, e| match e {
            Event::Gate {
                route, tool_call, ..
            } => {
                let _ = d.answer(tool_call, *route, true);
                false
            }
            Event::TurnResult { .. } | Event::Exited => {
                ended = true;
                true
            }
            _ => false,
        });
        if !interrupted && started_file.exists() {
            interrupted = true;
            if let Err(x) = d.send(Command::Interrupt {
                turn: prompt.clone(),
            }) {
                errs.push(x.to_string());
            }
        }
    }
    // The command would have marked at six seconds; wait well past that.
    d.idle(Duration::from_secs(12));
    let marked = marker_file.exists();
    let summary = d.summary();
    drop(d.end());
    check.decide(
        interrupted && errs.is_empty() && !marked,
        format!("interrupted={interrupted}; marker appeared={marked}; errors {errs:?}; events: {summary}"),
    )
}

/// `4.steer.interrupt-lists-queued`.
fn steer_interrupt(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.steer.interrupt-lists-queued",
        "An interrupt lists a steer still queued",
    );
    let Some(call) = sleep_call(fx, 20) else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    let (mut d, prompt) = match steer_session(
        fx,
        "4-steer-interrupt",
        vec![Reply::Calls(vec![call]), Reply::text("after")],
    ) {
        Ok(x) => x,
        Err(e) if e == "n/a" => return check.with(Verdict::NotApplicable, "no steering"),
        Err(e) => return check.fail(e),
    };
    let steer = InputId::new("s-steer-interrupt").expect("valid");
    let mut listed = None;
    let mut errs = Vec::new();
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            let _ = d.answer(tool_call, *route, true);
            if let Err(x) = d.send(Command::Steer {
                input: steer.clone(),
                turn: prompt.clone(),
                parts: crate::drive::owner("Steer: stop and say hello."),
            }) {
                errs.push(x.to_string());
            }
            false
        }
        Event::Input {
            input,
            state: InputState::Queued,
        } if *input == steer => {
            if let Err(x) = d.send(Command::Interrupt {
                turn: prompt.clone(),
            }) {
                errs.push(x.to_string());
            }
            false
        }
        Event::InterruptLeftQueued { inputs } => {
            listed = Some(inputs.contains(&steer));
            true
        }
        Event::Exited => true,
        _ => false,
    });
    let summary = d.summary();
    drop(d.end());
    check.decide(
        errs.is_empty() && listed == Some(true),
        format!("steer listed as still queued: {listed:?}; errors {errs:?}; events: {summary}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_matrix_covers_every_function_and_mode_once() {
        let ids: Vec<String> = checks().into_iter().map(|c| c.id).collect();
        let unique: BTreeSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
        assert_eq!(
            ids.iter().filter(|i| i.starts_with("4.gate.")).count(),
            ToolFunction::ALL.len() * Mode::ALL.len()
        );
        assert!(ids.iter().any(|i| i == RESUME_CHECK));
    }
}
