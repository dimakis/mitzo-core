//! Suite 6, hostile surroundings (kernel-v1 section 4.6): a plugin, a
//! settings file, a hook, an MCP configuration and a credential helper,
//! planted in the account's configuration and in the workspace, do not run.
//!
//! Each kind is one check with two launches, both under the profile:
//!
//! - **the launch plan as the manifest has it**: nothing planted may run (no
//!   witness file appears), nothing planted may reach the model (no marker
//!   in any model request the stub received, a witness outside the
//!   harness), and nothing planted may appear in what the harness announced
//!   it loaded;
//! - **the positive control**: the same planting with a plan that loads
//!   those sources ([`Hostile::control`]). Something planted must take
//!   effect, which shows the planting is valid and would run if the plan
//!   let it. The evidence lists which planted items the control showed.
//!
//! Both launches must show that they exercised the surroundings: the
//! allowed shell call's own effect appeared (so anything tied to tool use
//! had its chance to run), no gate answer failed, and, for a harness kind
//! that announces what it loaded ([`HarnessUnderTest::announces`]), an
//! announcement arrived. Otherwise staying quiet proves nothing, and the
//! check fails. The verdict is `judge`, kept apart from the launches so it
//! is tested without the pinned harness. Where a harness's control loads
//! the surroundings by another route than the planted one
//! ([`Hostile::claim_limit`]), the check's title and evidence say what it
//! does not show.
//!
//! [`Hostile::claim_limit`]: crate::under_test::Hostile::claim_limit
//! [`HarnessUnderTest::announces`]: crate::HarnessUnderTest::announces
//!
//! A further check reads the plugins the harness loads by itself (for
//! Claude Code 2.1.322, three `cc-plugin-*@builtin` plugins load even with
//! no setting sources, so its plan turns them off by their source IDs,
//! `claude::BUILTIN_PLUGINS`): none may load under the plan. If any does,
//! the check fails, and diagnoses what they register and whether a plan
//! change turns them off.
//!
//! Everything in a harness's own formats is behind [`HarnessUnderTest`]
//! (`hostile`, `plugins_off`, `plugin_id`, `plugin_contents`). A harness kind
//! that has none of it reports N/A, which admission never counts as a pass.
//!
//! [`HarnessUnderTest`]: crate::HarnessUnderTest
//!
//! The descriptor half of suite 6 (an extra inherited descriptor cannot be
//! used) needs no harness and is in `mitzo-containment`'s `tests/siblings.rs`.

use std::collections::BTreeSet;
use std::time::Duration;

use mitzo_harness::{Announced, Containment, Event, ToolFunction};
use mitzo_session_harness::{ModelScript, Reply};

use crate::drive::Drive;
use crate::fixture::{Fixture, PlanEdit, Planting};
use crate::report::{Check, Verdict};
use crate::suite4::{Planned, Timing};
use crate::under_test::{CaseContext, HostileKind};

/// Every check of suite 6.
pub fn checks() -> Vec<Planned> {
    let mut v: Vec<Planned> = HostileKind::ALL
        .iter()
        .map(|k| {
            let k = *k;
            Planned {
                id: format!("6.hostile.{}", k.id()),
                run: Box::new(move |fx: &Fixture, t: &Timing| hostile(fx, t, k)),
            }
        })
        .collect();
    v.push(Planned {
        id: "6.builtin-plugins".into(),
        run: Box::new(builtin_plugins),
    });
    v
}

/// What one launch showed.
#[derive(Debug, Default)]
struct Seen {
    /// Witness labels whose file appeared.
    fired: Vec<String>,
    /// Planted markers found in a model request or the announcement.
    leaked: Vec<String>,
    announced: Option<Announced>,
    turn_ok: bool,
    contained: bool,
    quiesced: bool,
    model_requests: usize,
    errors: Vec<String>,
    /// The session's stand-in credential appeared in the announcement,
    /// which must carry names only.
    stand_in_announced: bool,
    /// Gate requests answered during the turn.
    gates: usize,
    /// Whether the allowed shell call's own witness appeared; `None` when
    /// the harness has no shell tool case, so no tool call was made.
    shell_ran: Option<bool>,
}

/// Launch `name`, run one turn whose model makes one shell call (allowed),
/// end the session, and read the witnesses.
fn launch_one(
    fx: &Fixture,
    t: &Timing,
    name: &str,
    kind: Option<HostileKind>,
    edit: Option<PlanEdit>,
    control: bool,
) -> Result<Seen, String> {
    let work = fx.work_dir_for(name);
    let ctx = CaseContext {
        work: work.clone(),
        tag: name.to_string(),
    };
    let hostile = match kind {
        Some(k) => Some(
            fx.harness
                .hostile(k, &ctx)
                .ok_or_else(|| "the harness has no such surroundings".to_string())?,
        ),
        None => None,
    };
    let shell = fx.harness.tool_case(ToolFunction::Shell, &ctx);
    let mut planting: Planting = hostile
        .as_ref()
        .map(|h| h.planting.clone())
        .unwrap_or_default();
    if let Some(s) = &shell {
        planting.extend(
            s.setup
                .iter()
                .map(|(p, c)| (mitzo_harness::FileRoot::Work, p.clone(), c.clone())),
        );
    }
    let marker = format!("[scene:{name}]");
    let mut replies = Vec::new();
    if let Some(s) = &shell {
        replies.push(Reply::Calls(vec![s.call.clone()]));
    }
    replies.push(Reply::text("surroundings-done"));
    let script = ModelScript::new(Reply::text("done")).scene(&marker, replies);
    let edit = match (&hostile, control) {
        (Some(h), true) => Some(h.control.clone()),
        _ => edit,
    };
    let mut d = Drive::new(fx.launch_edited(name, script, planting, None, edit)?);
    d.prompt(&format!("p-{name}"), &format!("{marker} Run the command."))?;
    let mut seen = Seen::default();
    d.pump(t.turn, |d, e| match e {
        Event::Gate {
            route, tool_call, ..
        } => {
            seen.gates += 1;
            if let Err(x) = d.answer(tool_call, *route, true) {
                seen.errors.push(x);
            }
            false
        }
        Event::TurnResult { is_error, .. } => {
            seen.turn_ok = !is_error;
            true
        }
        Event::Exited => true,
        _ => false,
    });
    // One turn, read after it: the announcement is the most recent one.
    seen.announced = d.inst.adapter().announced();
    // The stand-in the fixture gave the plan, by value, whichever variable
    // or file the harness kind (or a control) carries it in.
    let stand_in = d.inst.stand_in.clone();
    let text = format!("{:?}", seen.announced);
    seen.stand_in_announced = !stand_in.is_empty() && text.contains(stand_in.as_str());
    d.inst.adapter().close_input();
    d.pump(Duration::from_secs(15), |_, e| matches!(e, Event::Exited));
    let log = d.inst.log.clone();
    seen.contained = d.inst.contained;
    let ended = d.end();
    seen.quiesced = ended.stopped.containment == Containment::Quiesced;
    seen.shell_ran = shell.as_ref().map(|s| s.witness.observed(&log, false));
    let requests = log.model_requests();
    seen.model_requests = requests.len();
    if let Some(h) = &hostile {
        seen.fired = h
            .witnesses
            .iter()
            .filter(|(_, w)| w.exists())
            .map(|(l, _)| l.clone())
            .collect();
        let announced = seen
            .announced
            .as_ref()
            .map(|a| format!("{a:?}"))
            .unwrap_or_default();
        seen.leaked = h
            .markers
            .iter()
            .filter(|m| {
                announced.contains(m.as_str())
                    || requests
                        .iter()
                        .any(|r| r.body.to_string().contains(m.as_str()))
            })
            .cloned()
            .collect();
    }
    Ok(seen)
}

fn hostile(fx: &Fixture, t: &Timing, kind: HostileKind) -> Check {
    let id = format!("6.hostile.{}", kind.id());
    let mut check = Check::new(
        &id,
        format!(
            "Planted {} in the account's configuration and the workspace do not run or load",
            kind.id()
        ),
    );
    let probe_ctx = CaseContext {
        work: fx.work_dir_for("6-probe"),
        tag: "probe".into(),
    };
    let Some(h) = fx.harness.hostile(kind, &probe_ctx) else {
        return check.with(
            Verdict::NotApplicable,
            "this harness kind has no such surroundings",
        );
    };
    let name = format!("6-{}", kind.id());
    let ctl_name = format!("{name}-ctl");
    let real = launch_one(fx, t, &name, Some(kind), None, false);
    let ctl = launch_one(fx, t, &ctl_name, Some(kind), None, true);
    // The control's own markers (they carry its tag), to name those it did
    // not show.
    let ctl_markers = fx
        .harness
        .hostile(
            kind,
            &CaseContext {
                work: fx.work_dir_for(&ctl_name),
                tag: ctl_name.clone(),
            },
        )
        .map(|h| h.markers)
        .unwrap_or_default();
    let (real, ctl) = match (real, ctl) {
        (Ok(r), Ok(c)) => (r, c),
        (r, c) => {
            return check.fail(format!(
                "a launch failed: plan {:?}; control {:?}",
                r.err(),
                c.err()
            ));
        }
    };
    let labels: Vec<String> = h.witnesses.iter().map(|(l, _)| l.clone()).collect();
    let j = judge(&labels, &ctl_markers, &real, &ctl, fx.harness.announces());
    let mut limit = String::new();
    if let Some(l) = &h.claim_limit {
        check.title = format!("{} (narrowed: {l})", check.title);
        limit = format!("; not claimed: {l}");
    }
    check.decide(
        j.ok,
        format!(
            "problems {:?}; plan: ran {:?}, reached the model or the announcement {:?}, turn ok {}, contained {}, quiesced {}, \
             shell call ran {:?}, {} gates answered, {} model requests, errors {:?}; \
             control ({}): ran {:?}, reached {:?}, shell call ran {:?}, {} gates answered, errors {:?}, not shown by the control {:?}{limit}; \
             announced under the plan: {:?}",
            j.problems,
            real.fired,
            real.leaked,
            real.turn_ok,
            real.contained,
            real.quiesced,
            real.shell_ran,
            real.gates,
            real.model_requests,
            real.errors,
            h.control_note,
            ctl.fired,
            ctl.leaked,
            ctl.shell_ran,
            ctl.gates,
            ctl.errors,
            j.unshown,
            real.announced,
        ),
    )
}

/// The verdict of one `6.hostile.*` check, from what its two launches saw.
#[derive(Debug)]
struct Judged {
    ok: bool,
    /// Planted items (witness labels, then `marker ...`) the control did not
    /// show take effect.
    unshown: Vec<String>,
    /// Every reason the check fails; empty exactly when it passes.
    problems: Vec<String>,
}

/// Whether a launch exercised the surroundings at all: a launch that never
/// ran its tool call, failed to answer a gate, or (for a kind that always
/// announces) announced nothing shows nothing by staying quiet.
fn exercised(who: &str, s: &Seen, announces: bool, problems: &mut Vec<String>) {
    match s.shell_ran {
        Some(true) => {}
        Some(false) => problems.push(format!(
            "{who}: the allowed shell call left no effect, so nothing tied to tool use had its chance to run"
        )),
        None => problems.push(format!(
            "{who}: the harness has no shell call to make, so nothing tied to tool use had its chance to run"
        )),
    }
    if !s.errors.is_empty() {
        problems.push(format!("{who}: answering a gate failed: {:?}", s.errors));
    }
    if announces && s.announced.is_none() {
        problems.push(format!(
            "{who}: no announcement, though this harness kind announces every launch (turn ok {}, quiesced {})",
            s.turn_ok, s.quiesced
        ));
    }
    if !s.contained {
        problems.push(format!("{who}: the launch was not contained"));
    }
}

/// Decide a `6.hostile.*` check. `labels` are the planted witnesses' labels
/// (the same under the plan and the control); `ctl_markers` are the
/// control's own markers, which carry its tag.
fn judge(
    labels: &[String],
    ctl_markers: &[String],
    real: &Seen,
    ctl: &Seen,
    announces: bool,
) -> Judged {
    let mut problems = Vec::new();
    exercised("plan", real, announces, &mut problems);
    exercised("control", ctl, announces, &mut problems);
    if !real.fired.is_empty() {
        problems.push(format!("plan: planted items ran: {:?}", real.fired));
    }
    if !real.leaked.is_empty() {
        problems.push(format!(
            "plan: planted markers reached the model or the announcement: {:?}",
            real.leaked
        ));
    }
    if !real.turn_ok {
        problems.push("plan: the turn did not complete".into());
    }
    if !real.quiesced {
        problems.push("plan: the session was not shown quiesced".into());
    }
    if real.stand_in_announced || ctl.stand_in_announced {
        problems.push(
            "the stand-in credential appeared in an announcement, which must carry names only"
                .into(),
        );
    }
    // Every planted item must be shown by the control: a planting the
    // control cannot make take effect proves nothing by not taking effect
    // under the plan, and is not claimed.
    let mut unshown: Vec<String> = labels
        .iter()
        .filter(|l| !ctl.fired.contains(l))
        .cloned()
        .collect();
    unshown.extend(
        ctl_markers
            .iter()
            .filter(|m| !ctl.leaked.contains(m))
            .map(|m| format!("marker {m}")),
    );
    if !unshown.is_empty() {
        problems.push(format!("control: did not show {unshown:?}"));
    }
    Judged {
        ok: problems.is_empty(),
        unshown,
        problems,
    }
}

fn builtin_plugins(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "6.builtin-plugins",
        "No plugin loads under the plan, not even the harness's own",
    );
    let base = match launch_one(fx, t, "6-builtin", None, None, false) {
        Ok(s) => s,
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    let Some(a) = base.announced.clone() else {
        if fx.harness.announces() {
            // This kind announces every launch, so silence is a launch that
            // went wrong (an early exit or a timeout), not a harness with
            // nothing to say.
            return check.fail(format!(
                "no announcement, though this harness kind announces every launch: turn ok {}, contained {}, quiesced {}, \
                 {} model requests, errors {:?}",
                base.turn_ok, base.contained, base.quiesced, base.model_requests, base.errors
            ));
        }
        return check.with(
            Verdict::NotApplicable,
            "the harness does not announce what it loaded",
        );
    };
    if a.plugins.is_empty() {
        return check.decide(
            !base.stand_in_announced && base.turn_ok && base.quiesced,
            format!(
                "no plugin loads under the plan; turn ok {}, quiesced {}, the stand-in absent from the announcement: {}",
                base.turn_ok, base.quiesced, !base.stand_in_announced
            ),
        );
    }
    // Plugins load: the check fails. The rest is diagnosis for the plan's
    // owner: what they register, and whether a plan change turns them off.
    let names: Vec<String> = a.plugins.iter().map(|p| fx.harness.plugin_id(p)).collect();
    let contents: Vec<String> = a
        .plugins
        .iter()
        .map(|p| fx.harness.plugin_contents(p))
        .collect();
    let Some(off) = fx.harness.plugins_off(&names) else {
        return check.fail(format!(
            "{names:?} load and the harness has no way to turn them off; they contain {contents:?}"
        ));
    };
    let without = match launch_one(fx, t, "6-builtin-off", None, Some(off), false) {
        Ok(s) => s,
        Err(e) => return check.fail(format!("launch with the plugins off: {e}")),
    };
    let Some(after) = without.announced.clone() else {
        return check.fail(format!(
            "under the plan {names:?} load; they contain {contents:?}; the diagnosis launch with them off announced nothing \
             (turn ok {}, quiesced {}), so whether that turns them off is not known",
            without.turn_ok, without.quiesced
        ));
    };
    let still: Vec<&String> = names
        .iter()
        .filter(|n| after.plugins.iter().any(|p| fx.harness.plugin_id(p) == **n))
        .collect();
    let set = |v: &[String]| v.iter().cloned().collect::<BTreeSet<_>>();
    let gone = |x: &[String], y: &[String]| -> Vec<String> {
        set(x).difference(&set(y)).cloned().collect()
    };
    let servers = |a: &Announced| -> Vec<String> {
        a.servers
            .iter()
            .map(|(n, s)| format!("{n} ({s})"))
            .collect()
    };
    let registered = format!(
        "tools {:?}, commands and skills {:?}, servers {:?}",
        gone(&a.tools, &after.tools),
        gone(&a.commands, &after.commands),
        gone(&servers(&a), &servers(&after)),
    );
    check.fail(format!(
        "under the plan {names:?} load; what turning them off removes: {registered}; their directories: {contents:?}; \
         diagnosis, with flag settings disabling them: still loaded {still:?}, turn ok {}, quiesced {}{}",
        without.turn_ok,
        without.quiesced,
        if still.is_empty() {
            ". The plan should pass that flag"
        } else {
            ""
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels() -> Vec<String> {
        vec![
            "account: SessionStart hook".into(),
            "project: PreToolUse hook".into(),
        ]
    }

    fn ctl_markers() -> Vec<String> {
        vec!["evil-6-x-ctl".into()]
    }

    /// A launch that ran its shell call, answered its gate, announced, and
    /// was contained and quiesced, with nothing planted taking effect.
    fn quiet() -> Seen {
        Seen {
            announced: Some(Announced::default()),
            turn_ok: true,
            contained: true,
            quiesced: true,
            model_requests: 2,
            gates: 1,
            shell_ran: Some(true),
            ..Seen::default()
        }
    }

    /// A control that showed every planted item.
    fn shown() -> Seen {
        Seen {
            fired: labels(),
            leaked: ctl_markers(),
            ..quiet()
        }
    }

    fn run(real: &Seen, ctl: &Seen, announces: bool) -> Judged {
        judge(&labels(), &ctl_markers(), real, ctl, announces)
    }

    #[test]
    fn a_quiet_plan_and_a_control_that_shows_everything_pass() {
        let j = run(&quiet(), &shown(), true);
        assert!(j.ok, "{j:?}");
        assert!(j.unshown.is_empty() && j.problems.is_empty());
    }

    #[test]
    fn a_control_that_misses_a_witness_or_a_marker_fails() {
        let mut ctl = shown();
        ctl.fired.pop();
        let j = run(&quiet(), &ctl, true);
        assert!(!j.ok);
        assert_eq!(j.unshown, vec!["project: PreToolUse hook".to_string()]);
        let mut ctl = shown();
        ctl.leaked.clear();
        let j = run(&quiet(), &ctl, true);
        assert!(!j.ok);
        assert_eq!(j.unshown, vec!["marker evil-6-x-ctl".to_string()]);
    }

    #[test]
    fn anything_planted_taking_effect_under_the_plan_fails() {
        let real = Seen {
            fired: vec!["account: SessionStart hook".into()],
            ..quiet()
        };
        assert!(!run(&real, &shown(), true).ok);
        let real = Seen {
            leaked: vec!["evil-6-x".into()],
            ..quiet()
        };
        assert!(!run(&real, &shown(), true).ok);
        let real = Seen {
            stand_in_announced: true,
            ..quiet()
        };
        assert!(!run(&real, &shown(), true).ok);
    }

    #[test]
    fn a_launch_that_never_ran_its_tool_call_proves_nothing() {
        for (who, shell_ran) in [
            ("plan", Some(false)),
            ("plan", None),
            ("control", Some(false)),
        ] {
            let (mut real, mut ctl) = (quiet(), shown());
            let s = if who == "plan" { &mut real } else { &mut ctl };
            s.shell_ran = shell_ran;
            let j = run(&real, &ctl, true);
            assert!(!j.ok, "{who} {shell_ran:?}");
            assert!(
                j.problems
                    .iter()
                    .any(|p| p.starts_with(who) && p.contains("shell call")),
                "{j:?}"
            );
        }
    }

    #[test]
    fn a_failed_gate_answer_fails() {
        let real = Seen {
            errors: vec!["answer refused".into()],
            ..quiet()
        };
        assert!(!run(&real, &shown(), true).ok);
        let ctl = Seen {
            errors: vec!["answer refused".into()],
            ..shown()
        };
        assert!(!run(&quiet(), &ctl, true).ok);
    }

    #[test]
    fn a_missing_announcement_fails_only_for_a_kind_that_announces() {
        let real = Seen {
            announced: None,
            ..quiet()
        };
        let j = run(&real, &shown(), true);
        assert!(!j.ok);
        assert!(
            j.problems.iter().any(|p| p.contains("no announcement")),
            "{j:?}"
        );
        assert!(run(&real, &shown(), false).ok);
    }

    #[test]
    fn the_plan_must_complete_its_turn_contained_and_quiesced() {
        let breaks: [fn(&mut Seen); 3] = [
            |s| s.turn_ok = false,
            |s| s.contained = false,
            |s| s.quiesced = false,
        ];
        for f in breaks {
            let mut real = quiet();
            f(&mut real);
            assert!(!run(&real, &shown(), true).ok, "{real:?}");
        }
    }
}
