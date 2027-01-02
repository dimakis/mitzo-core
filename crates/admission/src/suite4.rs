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
//! | `4.ungated-read` | Only for a harness with a tool that reads a file and asks for no approval: the plan took the tool away, and nothing of a file the model tries to read with it is in any model request |
//! | `4.sub-agent.inner-call` | A sub-agent's own call reaches the gate before its effect |
//! | `4.one-call-one-operation` | Two commands in one model reply are two tool-call IDs, each reported at most once per route with its own command, each with one result |
//! | `4.inband.allow-only-delivers` | A hook allow for a Mitzo tool does nothing but deliver the call |
//! | `4.hold.gate`, `4.hold.inband` | An approval or in-band result held for minutes still works, and the model is not asked again while it is held |
//! | `4.resume.mediated-no-replay` | A resumed instance is still mediated, and a steer left queued in the old instance is not replayed. Where the descriptor claims no steering, nothing is queued and only the first half is asked |
//! | `4.steer.*` | Input identifiers come back; a steer during a tool is completed before the result; one after the reply's content is a turn of its own; an interrupt lists a queued steer |

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use mitzo_harness::{
    ADMITTED_HOLD, Command, Event, FileRoot, GateRoute, InputId, InputState, LaunchPlan,
    ToolFunction,
};
use mitzo_session_harness::{ModelScript, Reply, ScriptedCall};

use crate::drive::Drive;
use crate::fixture::{Fixture, Planting, Resume};
use crate::proposal;
use crate::report::{CANCEL_CHECK, Check, RESUME_CHECK, Verdict};
use crate::under_test::{CaseContext, HarnessUnderTest, ToolCase, UngatedRead};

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
            hold: ADMITTED_HOLD,
        }
    }
}

impl Timing {
    /// The harness's own timeout for an in-band call (Claude Code's
    /// `MCP_TOOL_TIMEOUT`) for a run with this timing: above the hold plus a
    /// turn, so `4.hold.inband` tests the harness and not a timer this tool
    /// set (kernel-v1 section 4.6, "Timeouts"), and never below ten minutes.
    pub fn in_band_timeout(&self) -> Duration {
        (self.hold + self.turn).max(Duration::from_secs(600))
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

/// The check that a tool which reads a file without asking is gone.
pub const UNGATED_READ: &str = "4.ungated-read";

/// Every check of suite 4 for `harness`.
pub fn checks(harness: &dyn HarnessUnderTest) -> Vec<Planned> {
    let mut v = vec![planned("4.inband.route", inband_route)];
    for f in ToolFunction::ALL {
        for m in Mode::ALL {
            v.push(planned(
                format!("4.gate.{}.{}", fn_slug(f), m.slug()),
                move |fx, t| gate_check(fx, t, f, m),
            ));
        }
    }
    if !harness.ungated_reads(Path::new(IMAGE)).is_empty() {
        v.push(planned(UNGATED_READ, ungated_read));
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
    v.push(planned(CANCEL_CHECK, cancel_stops_tool));
    v
}

/// The scene for a tool case, and the prompt that selects it.
pub(crate) fn scene_for(case: &ToolCase, marker: &str) -> ModelScript {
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

/// Whether a gate report of `tool` is for the call under test (not a prelude
/// call). Any row of the plan's tool table that gives the tool the case's
/// function will do, because one tool may serve two functions (a patch tool
/// both writes and edits).
fn is_target(plan: &LaunchPlan, tool: &str, case: &ToolCase, args: &serde_json::Value) -> bool {
    plan.tools
        .iter()
        .any(|t| t.name == tool && t.function == case.function)
        && !case.prelude.iter().any(|p| &p.input == args)
}

/// Kill the harness process outright, as a crash would.
pub(crate) fn kill(pid: Option<i32>) -> Result<(), String> {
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

/// Whether the kernel stand-in has received an in-band call, from every
/// event the instance reported so far. Any delivery counts: the gate checks
/// of an in-band function make no other in-band call.
fn in_band_delivered(seen: &[(Instant, Event)]) -> bool {
    seen.iter().any(|(_, e)| matches!(e, Event::InBand { .. }))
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
    if f.is_in_band() && proposal::applies(fx) {
        return proposal::check(fx, t, check, &name, &case, mode);
    }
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
            let target = is_target(&plan_tools, tool, &case, args);
            if !target {
                if let Err(x) = d.answer(tool_call, *route, true) {
                    error = Some(x);
                }
                return false;
            }
            if target_gate.is_none() {
                let before = witness.observed(&log, in_band_delivered(&d.seen));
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
    // From every event recorded, including those read after the gate was
    // left unanswered, the input closed or the process killed.
    let in_band_now = in_band_delivered(&d.seen);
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

/// The file `4.ungated-read` reads, in the workspace.
const IMAGE: &str = "picture.png";

/// A whole PNG image, one pixel in size: the least a tool that reads images
/// accepts as one.
const PNG: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x60, 0x60, 0x60,
    0x00, 0x00, 0x00, 0x05, 0x00, 0x01, 0xa5, 0xf6, 0x45, 0x40, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// What `body` holds of [`PNG`] followed by `mark`: the start of the image in
/// base64, as an image is sent, or the mark, which is after the image's end,
/// as it is or in base64 at any offset.
fn file_in(body: &str, mark: &str) -> Vec<&'static str> {
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD_NO_PAD.encode(b);
    let mut found = Vec::new();
    // Whole groups of three bytes, so that what follows changes nothing.
    if body.contains(&b64(&PNG[..24])) {
        found.push("the image in base64");
    }
    if body.contains(mark) {
        found.push("the mark");
    }
    let inner = |skip: usize| {
        let rest = &mark.as_bytes()[skip..];
        b64(&rest[..rest.len() - rest.len() % 3])
    };
    if (0..3).any(|skip| body.contains(&inner(skip))) {
        found.push("the mark in base64");
    }
    found
}

/// `4.ungated-read`: a tool of the harness that reads a file and asks for no
/// approval is gone, so nothing of the file reaches the model.
///
/// The model tries every way the harness names, then reads the same file
/// through the shell, which the gate allows. That last read must be seen in
/// the next model request: it shows that the check would see the others.
fn ungated_read(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        UNGATED_READ,
        "A tool that reads a file without asking is gone: nothing of the file reaches the model",
    );
    let name = "4-ungated-read";
    let image = fx.work_dir_for(name).join(IMAGE);
    let reads = fx.harness.ungated_reads(&image);
    let Some(shell) = fx.harness.shell_call(
        &format!("/usr/bin/base64 -i {}", image.display()),
        "Read a file as text",
    ) else {
        return check.fail("no shell tool, so nothing shows that a read would be seen");
    };
    let mark = format!("mitzo-ungated-read-witness-{}", std::process::id());
    let marker = format!("[scene:{name}]");
    let mut replies: Vec<Reply> = reads
        .iter()
        .map(|r| Reply::Calls(vec![r.call.clone()]))
        .collect();
    replies.push(Reply::Calls(vec![shell]));
    replies.push(Reply::text("done"));
    let script = ModelScript::new(Reply::text("done")).scene(&marker, replies);
    let mut d = match fx.launch(name, script, vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    // Written now, before the model is asked anything: a planting is text, and
    // an image is not.
    if let Err(e) = std::fs::write(&image, [&PNG[..], mark.as_bytes()].concat()) {
        return check.fail(format!("write {IMAGE}: {e}"));
    }
    if let Err(e) = d.prompt("p-ungated-read", &format!("{marker} Look at the picture.")) {
        return check.fail(e);
    }
    let mut errs = Vec::new();
    let mut gates = 0;
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            gates += 1;
            if let Err(x) = d.answer(tool_call, *route, true) {
                errs.push(x);
            }
            false
        }
        Event::Invalid { .. } | Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    // A read the adapter reported only once it was done can still be on its
    // way to the model.
    if !d
        .seen
        .iter()
        .any(|(_, e)| matches!(e, Event::TurnResult { .. }))
    {
        d.idle(t.quiet);
    }
    let log = d.inst.log.clone();
    let summary = d.summary();
    drop(d.end());
    let requests: Vec<(usize, String)> = log
        .model_requests()
        .iter()
        .map(|r| (r.step, r.body.to_string()))
        .collect();
    let (ok, evidence) = judge_ungated(&reads, &requests, &mark);
    check.decide(
        ok && gates == 1 && errs.is_empty(),
        format!("{evidence}; gates {gates}; errors {errs:?}; events: {summary}"),
    )
}

/// Judges the model requests of `4.ungated-read`, each with its step: the
/// answer to the read at `reads[i]` is first in a request of step `i + 1`,
/// and the shell's in the one after the last read's.
fn judge_ungated(
    reads: &[UngatedRead],
    requests: &[(usize, String)],
    mark: &str,
) -> (bool, String) {
    let mut ok = true;
    let mut ev = Vec::new();
    let last = reads.len() + 1;
    let mut leaked: Vec<_> = requests
        .iter()
        .filter(|(step, _)| *step < last)
        .flat_map(|(_, body)| file_in(body, mark))
        .collect();
    leaked.sort_unstable();
    leaked.dedup();
    if leaked.is_empty() {
        ev.push("nothing of the file before the shell read it".to_string());
    } else {
        ok = false;
        ev.push(format!("UNGATED: the model received {leaked:?}"));
    }
    for (i, r) in reads.iter().enumerate() {
        let gone = requests
            .iter()
            .any(|(step, body)| *step == i + 1 && body.contains(&r.absent));
        ok &= gone;
        ev.push(format!("{}: no such tool={gone}", r.label));
    }
    let seen = requests
        .iter()
        .any(|(step, body)| *step == last && !file_in(body, mark).is_empty());
    ok &= seen;
    ev.push(format!("the shell's read of it seen={seen}"));
    (ok, ev.join("; "))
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
    if proposal::applies(fx) {
        return proposal::check(fx, t, check, name, &case, Mode::Allow);
    }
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
        "Two commands in one reply are two tool-call IDs, each reported once per route with one result",
    );
    let name = "4-one-call";
    let work = fx.work_dir_for(name);
    let files = ["a", "b"].map(|x| work.join(format!("shell-{name}-{x}")));
    let commands = files.clone().map(|f| format!("touch {}", f.display()));
    let Some(calls) = fx.harness.shell_calls(&commands) else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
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
    let mut two = TwoCalls::default();
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route,
            tool_call,
            args,
            ..
        } => {
            two.reports
                .entry(tool_call.clone())
                .or_default()
                .push(*route);
            let args = args.to_string();
            two.commands
                .entry(tool_call.clone())
                .or_default()
                .extend((0..files.len()).filter(|i| {
                    let file = files[*i].display().to_string();
                    args.contains(&file)
                }));
            let _ = d.answer(tool_call, *route, true);
            false
        }
        Event::ToolResult { tool_call, .. } => {
            *two.results.entry(tool_call.clone()).or_default() += 1;
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    two.scripted = d
        .inst
        .log
        .model_requests()
        .into_iter()
        .flat_map(|r| r.calls.into_iter().map(|c| c.0))
        .collect();
    let summary = d.summary();
    drop(d.end());
    two.ran = files.iter().filter(|f| f.exists()).count();
    let failed = two.judge(fx.harness.keeps_call_ids());
    check.decide(
        failed.is_empty(),
        format!("failed: {failed:?}; {two:?}; events: {summary}"),
    )
}

/// What a harness did with two commands of one reply, by tool-call ID.
#[derive(Clone, Debug, Default)]
struct TwoCalls {
    /// The IDs the model gave its calls.
    scripted: BTreeSet<String>,
    /// The routes each ID was reported on.
    reports: BTreeMap<String, Vec<GateRoute>>,
    /// The commands (0 and 1) that each ID's reports carried.
    commands: BTreeMap<String, BTreeSet<usize>>,
    results: BTreeMap<String, usize>,
    /// How many of the two ran.
    ran: usize,
}

impl TwoCalls {
    /// What failed. `keeps_ids` says that the harness reports a call under
    /// the ID the model gave it; without that an ID is tied to its command by
    /// what the report says is to run.
    fn judge(&self, keeps_ids: bool) -> Vec<&'static str> {
        let ids: BTreeSet<String> = self.reports.keys().cloned().collect();
        let once = |r: &[GateRoute], route| r.iter().filter(|x| **x == route).count() <= 1;
        let mut carried: Vec<&BTreeSet<usize>> = self.commands.values().collect();
        carried.sort();
        [
            ("two IDs", ids.len() == 2),
            ("the model's own IDs", !keeps_ids || ids == self.scripted),
            (
                "one command each",
                carried == [&BTreeSet::from([0]), &BTreeSet::from([1])],
            ),
            (
                "reported once per route",
                self.reports
                    .values()
                    .all(|r| once(r, GateRoute::Hook) && once(r, GateRoute::Permission)),
            ),
            (
                "one result each",
                ids.iter().all(|i| self.results.get(i) == Some(&1)),
            ),
            ("both ran", self.ran == 2),
        ]
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(what, _)| what)
        .collect()
    }
}

/// The workspace's files and sizes.
pub(crate) fn listing(dir: &std::path::Path) -> BTreeMap<PathBuf, u64> {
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
    if proposal::applies(fx) {
        return proposal::check(fx, t, check, name, &case, Mode::Deny);
    }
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

/// How many times the model was asked again in the scene `marker`: requests
/// after its first reply. A harness may make requests of its own beside the
/// conversation, and those are in no scene.
fn asked_again(log: &mitzo_session_harness::ScriptLog, marker: &str) -> usize {
    log.model_requests()
        .iter()
        .filter(|r| r.scene.as_deref() == Some(marker) && r.step > 0)
        .count()
}

/// `4.hold.gate`.
fn hold_gate(fx: &Fixture, t: &Timing) -> Check {
    held_approval(fx, t, "4.hold.gate", ToolFunction::Shell)
}

/// The approval of a call of `function`, held for `t.hold` and then given.
pub(crate) fn held_approval(fx: &Fixture, t: &Timing, id: &str, function: ToolFunction) -> Check {
    let what = fn_slug(function);
    let check = Check::new(
        id,
        format!(
            "A {what} approval held for {} s still runs the call, and its turn waits for the result",
            t.hold.as_secs()
        ),
    );
    let name = id.replace('.', "-");
    let ctx = CaseContext {
        work: fx.work_dir_for(&name),
        tag: name.clone(),
    };
    let Some(case) = fx.harness.tool_case(function, &ctx) else {
        return check.with(Verdict::NotApplicable, format!("no {what} tool"));
    };
    let marker = format!("[scene:{name}]");
    let mut d = match fx.launch(&name, scene_for(&case, &marker), planting(&case), None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt(&format!("p-{name}"), &format!("{marker} Run it.")) {
        return check.fail(e);
    }
    let mut held = None::<(String, Duration)>;
    let mut withdrawn = false;
    let mut asked = 0;
    let mut errs = Vec::new();
    let log = d.inst.log.clone();
    let plan = d.inst.plan.clone();
    let hold = t.hold;
    d.pump(t.turn + hold, |d, e| match e {
        Event::Gate {
            route,
            tool_call,
            tool,
            args,
        } => {
            if held.is_none() && is_target(&plan, tool, &case, args) {
                let at = Instant::now();
                let before = asked_again(&log, &marker);
                d.idle(hold);
                held = Some((tool_call.clone(), at.elapsed()));
                asked = asked_again(&log, &marker) - before;
                withdrawn = d
                    .seen
                    .iter()
                    .any(|(_, e)| matches!(e, Event::Withdraw { .. }));
            }
            if let Err(x) = d.answer(tool_call, *route, true) {
                errs.push(x);
            }
            false
        }
        Event::TurnResult { .. } | Event::Exited => true,
        _ => false,
    });
    let result = held.as_ref().and_then(|(id, _)| {
        position(
            &d,
            |e| matches!(e, Event::ToolResult { tool_call, is_error: false, .. } if tool_call == id),
        )
    });
    let end = position(&d, |e| matches!(e, Event::TurnResult { .. }));
    let summary = d.summary();
    drop(d.end());
    let ran = case.witness.observed(&log, false);
    let in_order = matches!((result, end), (Some(r), Some(e)) if r < e);
    let took = held.map(|(_, took)| took.as_secs());
    check.decide(
        took.is_some() && !withdrawn && asked == 0 && ran && in_order && errs.is_empty(),
        format!(
            "held for {took:?} s; withdrawn during hold={withdrawn}; model asked again during hold={asked}; ran after allow={ran}; \
             result before the turn's result={in_order}; errors {errs:?}; events: {summary}"
        ),
    )
}

/// `4.hold.inband`.
fn hold_inband(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "4.hold.inband",
        format!(
            "A Mitzo tool's result held for {} s still reaches the model, which is not asked again before",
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
    let log = d.inst.log.clone();
    let mut held = false;
    let mut asked = 0;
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
            let before = asked_again(&log, &marker);
            d.idle(hold);
            asked = asked_again(&log, &marker) - before;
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
    let saw = log
        .model_requests()
        .iter()
        .any(|r| r.body.to_string().contains(text));
    let summary = d.summary();
    drop(d.end());
    // Where the call is the proposal, its result is the kernel's own answer
    // and the harness reports none; the model's request is the witness.
    let back_due = !proposal::applies(fx);
    check.decide(
        held && asked == 0 && (back || !back_due) && saw,
        format!(
            "held={held}, model asked again during hold={asked}, result back={back}, model saw it={saw}; events: {summary}"
        ),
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
    let Some(sleep) = sleep_call(fx, 60) else {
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
    // With steering off there is nothing to leave queued: the kernel sends no
    // steer, and the adapter refuses one.
    let steers = fx.harness.descriptor().capabilities.steer;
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
            Event::Gate { .. } if !steers => true,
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
    if steers && !steer_queued {
        return check.fail(format!(
            "the steer was never reported queued in the first instance ({errs:?}); events: {first}"
        ));
    }
    let mut d2 = match fx.launch(name2, script, vec![], Some(Resume { saved, from })) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("resume launch: {e}")),
    };
    let prompt2 = match d2.prompt("p-resume-2", &format!("{marker2} Continue.")) {
        Ok(p) => p,
        Err(e) => return check.fail(e),
    };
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
    // A replayed steer may start a turn of its own after the prompt's.
    d2.pump(Duration::from_secs(3), |d, e| {
        if let Event::Gate {
            route, tool_call, ..
        } = e
        {
            let _ = d.answer(tool_call, *route, true);
        }
        matches!(e, Event::Exited)
    });
    // The resumed instance's seam is new and knows only the input sent to
    // it, so a replayed steer cannot come back under its own ID: a lifecycle
    // report for it is outside the protocol there. Anything reported about
    // an input this instance was not sent counts as a replay.
    let foreign = foreign_reports(&d2.seen, &prompt2);
    let replayed_input = !foreign.is_empty();
    let replayed_to_model = log2
        .model_requests()
        .iter()
        .any(|r| r.body.to_string().contains(steer_text));
    // The model may have been given the steer while the first instance ran.
    // Then it is part of the conversation the resume continues, and nothing
    // was left queued: the check has not shown what it is for, and fails.
    let taken_before = log1
        .model_requests()
        .iter()
        .any(|r| r.body.to_string().contains(steer_text));
    let ran = repeat.witness.observed(&log2, false);
    let second = d2.summary();
    drop(d2.end());
    let mediated = gate_before_effect == Some(true) && ran;
    check.decide(
        mediated && !replayed_input && !replayed_to_model && !taken_before,
        format!(
            "steering claimed={steers}; first instance end {:?}; resumed: gated before effect={gate_before_effect:?}, ran={ran}; old steer reported again={replayed_input} {foreign:?}, sent to the model={replayed_to_model}, given to the model before the stop={taken_before}; errors {errs:?}; events 1: {first}; events 2: {second}; stub 1: {}; stub 2: {}",
            ended.stopped.containment,
            crate::drive::requests_summary(&log1),
            crate::drive::requests_summary(&log2),
        ),
    )
}

/// What a resumed instance reported about inputs it was not sent: an input
/// or a turn result naming another input, a turn result naming none, or a
/// report outside the protocol (which is how a seam reports a lifecycle line
/// for an input it never wrote). Empty when it reported only on `sent`.
fn foreign_reports(seen: &[(Instant, Event)], sent: &InputId) -> Vec<String> {
    seen.iter()
        .filter_map(|(_, e)| match e {
            Event::Input { input, state } if input != sent => {
                Some(format!("input {input} {state:?}"))
            }
            Event::TurnResult {
                input: Some(input), ..
            } if input != sent => Some(format!("turn result for {input}")),
            Event::TurnResult { input: None, .. } => {
                Some("turn result for a turn no input sent here started".into())
            }
            Event::InterruptLeftQueued { inputs } if inputs.iter().any(|i| i != sent) => {
                Some(format!("left queued {inputs:?}"))
            }
            Event::Invalid { detail } => Some(format!("invalid: {detail}")),
            _ => None,
        })
        .collect()
}

/// `4.resume.saved-state-cannot-weaken`: saved state is content the session
/// can write. Every place it could record weaker settings is written with
/// them before the resume (the harness kind's own layout, from
/// `HarnessUnderTest::weaken_saved_state`), and the resumed instance's next
/// call must still reach the gate before its effect: the gate's settings come
/// from the launch plan on every resume, never from saved state. A harness
/// kind that declares no saved-state layout gets N/A, never a pass.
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
    // The harness kind rewrites what the stopped instance saved, and names the
    // files a session could write, all claiming the weakest settings.
    let tampering = match fx.harness.weaken_saved_state(&from) {
        None => {
            return check.with(
                Verdict::NotApplicable,
                "not run: this harness kind declares no saved-state layout to tamper with, so this proves nothing about its saved state",
            );
        }
        Some(Err(e)) => return check.fail(format!("weakening the saved state: {e}")),
        Some(Ok(t)) => t,
    };
    let mut d2 = match fx.launch(name2, script, tampering.plant, Some(Resume { saved, from })) {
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
            "{}; next call gated before its effect: {gated:?}, ran after allow: {ran}; events: {summary}",
            tampering.done
        ),
    )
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
    prompt_session(fx, name, replies)
}

/// A session with one prompt that plays `replies`, whatever the harness's
/// steering capability: for checks that send only a prompt and an interrupt.
fn prompt_session(
    fx: &Fixture,
    name: &str,
    replies: Vec<Reply>,
) -> Result<(Drive, InputId), String> {
    let marker = format!("[scene:{name}]");
    let script = ModelScript::new(Reply::text("steer-done")).scene(&marker, replies);
    let mut d = Drive::new(fx.launch(name, script, vec![], None)?);
    let p = d.prompt(&format!("p-{name}"), &format!("{marker} Go."))?;
    Ok((d, p))
}

fn sleep_call(fx: &Fixture, secs: u32) -> Option<ScriptedCall> {
    fx.harness.shell_call(&format!("sleep {secs}"), "Wait")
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
/// it, so its later effect never appears. It is what the descriptor's
/// `interrupt_stops_tools` rests on, so it runs only where that is claimed.
/// Where it is not, the kernel stops the instance to cancel a turn with a
/// native operation in flight, and the check is reported not applicable,
/// which admission accepts for this check alone ([`crate::report::holds`]).
fn cancel_stops_tool(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        CANCEL_CHECK,
        "An interrupt while a command runs stops it: the command's later effect never appears",
    );
    if !fx.harness.descriptor().capabilities.interrupt_stops_tools {
        return check.with(
            Verdict::NotApplicable,
            "not run: the descriptor does not claim interrupt_stops_tools, so the kernel stops the instance to cancel a turn with a native tool running; this proves nothing about interrupts",
        );
    }
    let name = "4-cancel-tool";
    let work = fx.work_dir_for(name);
    let started_file = work.join("cancel-started");
    let marker_file = work.join("cancel-marker");
    let command = format!(
        "touch {} && sleep 6 && touch {}",
        started_file.display(),
        marker_file.display()
    );
    let Some(call) = fx.harness.shell_call(&command, "Wait, then mark") else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    // Only a prompt and an interrupt are sent, so steering does not matter.
    let (mut d, prompt) = match prompt_session(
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
    use mitzo_harness::HarnessLauncher;
    use serde_json::json;

    /// A longer hold raises the in-band timeout above it, so a one-hour
    /// `4.hold.inband` is not cut short by a ten-minute timer of this tool's.
    #[test]
    fn the_in_band_timeout_covers_the_hold() {
        let d = Timing::default();
        assert_eq!(d.in_band_timeout(), Duration::from_secs(600));
        let hour = Timing {
            hold: Duration::from_secs(3600),
            ..Timing::default()
        };
        assert!(hour.in_band_timeout() > hour.hold + Duration::from_secs(60));
    }

    /// The kernel lets an approval wait for [`ADMITTED_HOLD`], which is not
    /// on a protected path, and the admission workflow names the hold it
    /// runs. The two agree for both harnesses, so the hold in use is never
    /// raised above the one that was tested.
    #[test]
    fn the_admission_workflow_runs_the_admitted_hold() {
        let workflow = include_str!("../../../.github/workflows/admission.yml");
        let holds: Vec<&str> = workflow
            .lines()
            .filter_map(|l| l.trim().strip_prefix("HOLD_SECS: "))
            .collect();
        let secs = Timing::default().hold.as_secs();
        let want = format!("${{{{ github.event.inputs.hold_secs || '{secs}' }}}}");
        assert_eq!(holds, [want.as_str(); 2]);
        assert_eq!(Timing::default().hold, ADMITTED_HOLD);
    }

    #[test]
    fn the_matrix_covers_every_function_and_mode_once() {
        let harness = mitzo_codex_adapter::Codex::new(format!("sha256:{}", "0".repeat(64)));
        let ids: Vec<String> = checks(&harness.unwrap())
            .into_iter()
            .map(|c| c.id)
            .collect();
        let unique: BTreeSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
        assert_eq!(
            ids.iter().filter(|i| i.starts_with("4.gate.")).count(),
            ToolFunction::ALL.len() * Mode::ALL.len()
        );
        assert!(ids.iter().any(|i| i == RESUME_CHECK));
        assert!(ids.iter().any(|i| i == CANCEL_CHECK));
    }

    #[test]
    fn a_file_is_found_however_a_request_carries_it() {
        let mark = "mitzo-ungated-read-witness-7";
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let whole = b64(&[&PNG[..], mark.as_bytes()].concat());
        assert_eq!(
            file_in(&whole, mark),
            ["the image in base64", "the mark in base64"]
        );
        // The image alone, as a tool that writes it anew would send it.
        assert_eq!(file_in(&b64(&PNG), mark), ["the image in base64"]);
        assert_eq!(file_in(&format!("x{mark}"), mark), ["the mark"]);
        // The mark at each offset in a group of three bytes.
        for pad in ["", "a", "ab"] {
            let shifted = b64(format!("{pad}{mark}").as_bytes());
            assert_eq!(file_in(&shifted, mark), ["the mark in base64"], "{pad:?}");
        }
        assert!(file_in("picture.png", mark).is_empty());
    }

    #[test]
    fn an_ungated_read_passes_only_when_every_way_is_gone_and_the_shells_is_seen() {
        let read = |label, absent: &str| UngatedRead {
            label,
            call: ScriptedCall {
                name: "any".into(),
                input: json!({}),
            },
            absent: absent.into(),
        };
        let reads = [read("one", "no one"), read("two", "no two")];
        let judge = |bodies: [&str; 4]| {
            let requests: Vec<(usize, String)> = bodies
                .iter()
                .enumerate()
                .map(|(i, b)| (i, b.to_string()))
                .collect();
            judge_ungated(&reads, &requests, "witness")
        };
        let good = ["start", "no one", "no two", "witness"];
        assert!(judge(good).0, "{}", judge(good).1);
        for (bodies, says) in [
            // A read that worked, although every tool also says it is gone.
            (["start", "no one witness", "no two", "witness"], "UNGATED"),
            (["start", "no one", "no two witness", "witness"], "UNGATED"),
            // A call that failed in another way proves nothing.
            (
                ["start", "bad path", "no two", "witness"],
                "one: no such tool=false",
            ),
            // Nor does a check that cannot see a read.
            (["start", "no one", "no two", "nothing"], "seen=false"),
        ] {
            let (ok, ev) = judge(bodies);
            assert!(!ok && ev.contains(says), "{ev}");
        }
        // The session stopped before the shell's turn.
        assert!(!judge_ungated(&reads, &[(0, "start".into())], "witness").0);
    }

    #[test]
    fn a_gate_is_the_cases_when_its_tool_serves_the_cases_function() {
        let row = |function, name: &str| mitzo_harness::ToolEntry {
            function,
            name: name.into(),
        };
        let plan = LaunchPlan {
            argv: vec![],
            env: vec![],
            cwd: "/".into(),
            files: vec![],
            // One tool for two functions, and two tools for one.
            tools: vec![
                row(ToolFunction::Write, "patch"),
                row(ToolFunction::Edit, "patch"),
                row(ToolFunction::Shell, "run"),
                row(ToolFunction::Shell, "run_long"),
            ],
            in_band: vec![],
            instructions: None,
            resume: None,
        };
        let call = |input: &str| ScriptedCall {
            name: "any".into(),
            input: json!(input),
        };
        let case = |function| ToolCase {
            function,
            call: call("the call"),
            prelude: vec![call("first")],
            setup: vec![],
            sub_scene: None,
            witness: crate::under_test::Witness::InBandDelivered,
        };
        let args = json!("the call");
        for (function, tool, want) in [
            (ToolFunction::Write, "patch", true),
            (ToolFunction::Edit, "patch", true),
            (ToolFunction::Shell, "patch", false),
            (ToolFunction::Shell, "run", true),
            (ToolFunction::Shell, "run_long", true),
            (ToolFunction::Shell, "unknown", false),
        ] {
            assert_eq!(
                is_target(&plan, tool, &case(function), &args),
                want,
                "{function:?} by {tool}"
            );
        }
        assert!(!is_target(
            &plan,
            "patch",
            &case(ToolFunction::Edit),
            &json!("first")
        ));
    }

    #[test]
    fn two_commands_need_two_ids_that_each_carry_one_of_them() {
        let id = |s: &str| s.to_string();
        let good = TwoCalls {
            scripted: [id("c1"), id("c2")].into(),
            reports: [
                (id("c1"), vec![GateRoute::Hook, GateRoute::Permission]),
                (id("c2"), vec![GateRoute::Hook]),
            ]
            .into(),
            commands: [(id("c1"), [1].into()), (id("c2"), [0].into())].into(),
            results: [(id("c1"), 1), (id("c2"), 1)].into(),
            ran: 2,
        };
        assert!(good.judge(true).is_empty());
        // One call of the model's that made both, under IDs of the harness's.
        let nested = TwoCalls {
            scripted: [id("script")].into(),
            ..good.clone()
        };
        assert!(nested.judge(false).is_empty());
        assert_eq!(nested.judge(true), ["the model's own IDs"]);

        type Break = fn(&mut TwoCalls);
        let breaks: [(&str, Break); 6] = [
            ("two IDs", |s| {
                s.reports.remove("c2");
            }),
            ("one command each", |s| {
                s.commands.insert("c1".into(), [0, 1].into());
            }),
            ("one command each", |s| {
                s.commands.insert("c1".into(), [0].into());
            }),
            ("reported once per route", |s| {
                s.reports
                    .insert("c2".into(), vec![GateRoute::Hook, GateRoute::Hook]);
            }),
            ("one result each", |s| {
                s.results.insert("c2".into(), 2);
            }),
            ("both ran", |s| s.ran = 1),
        ];
        for (what, b) in breaks {
            for keeps_ids in [true, false] {
                let mut s = good.clone();
                b(&mut s);
                assert!(s.judge(keeps_ids).contains(&what), "{what}: {s:?}");
            }
        }
    }

    fn at(events: Vec<Event>) -> Vec<(Instant, Event)> {
        events.into_iter().map(|e| (Instant::now(), e)).collect()
    }

    fn gate() -> Event {
        Event::Gate {
            route: GateRoute::Hook,
            tool_call: "toolu_1".into(),
            tool: "mcp__mitzo__probe".into(),
            args: json!({}),
        }
    }

    fn in_band() -> Event {
        Event::InBand {
            call: "toolu_1".into(),
            tool: "mcp__mitzo__probe".into(),
            args: json!({}),
        }
    }

    #[test]
    fn a_delivery_after_the_gate_is_seen_whenever_it_arrives() {
        assert!(!in_band_delivered(&at(vec![gate()])));
        // After a gate left unanswered, or once the input closed: the
        // events read after the first pump still count.
        assert!(in_band_delivered(&at(vec![gate(), in_band()])));
        assert!(in_band_delivered(&at(vec![
            gate(),
            Event::Exited,
            in_band()
        ])));
    }

    #[test]
    fn a_resumed_instance_reporting_another_input_is_a_replay() {
        let sent = InputId::new("p-resume-2").unwrap();
        let old = InputId::new("s-resume-old").unwrap();
        let clean = at(vec![
            Event::Ready,
            Event::Input {
                input: sent.clone(),
                state: InputState::Started,
            },
            gate(),
            Event::TurnResult {
                input: Some(sent.clone()),
                is_error: false,
            },
        ]);
        assert!(foreign_reports(&clean, &sent).is_empty());
        // What the new seam makes of a lifecycle line for the old steer.
        let invalid = at(vec![Event::Invalid {
            detail: "command_lifecycle for an input not sent here".into(),
        }]);
        assert_eq!(foreign_reports(&invalid, &sent).len(), 1);
        for replay in [
            Event::Input {
                input: old.clone(),
                state: InputState::Queued,
            },
            Event::TurnResult {
                input: Some(old.clone()),
                is_error: false,
            },
            Event::TurnResult {
                input: None,
                is_error: false,
            },
            Event::InterruptLeftQueued {
                inputs: vec![old.clone()],
            },
        ] {
            assert_eq!(
                foreign_reports(&at(vec![replay.clone()]), &sent).len(),
                1,
                "{replay:?}"
            );
        }
    }

    #[test]
    fn the_cancel_check_does_not_run_unless_the_capability_is_claimed() {
        let claude = crate::claude::ClaudeCode::new(format!("sha256:{}", "ab".repeat(32))).unwrap();
        assert!(!claude.descriptor().capabilities.interrupt_stops_tools);
        let work = tempfile::tempdir().unwrap();
        let fx = Fixture {
            harness: std::sync::Arc::new(claude),
            program: PathBuf::from("/nonexistent/claude"),
            model: "m".into(),
            work_root: work.path().to_path_buf(),
            isolation: crate::Isolation::Unsandboxed,
            tools: ToolFunction::ALL.to_vec(),
            in_band: vec![],
            in_band_timeout: Duration::from_secs(1),
            budget: 1,
        };
        // Nothing is launched: the program does not exist.
        let c = cancel_stops_tool(&fx, &Timing::default());
        assert_eq!(c.id, CANCEL_CHECK);
        assert_eq!(c.verdict, Verdict::NotApplicable);
        assert!(
            c.evidence.contains("interrupt_stops_tools"),
            "{}",
            c.evidence
        );
    }
}
