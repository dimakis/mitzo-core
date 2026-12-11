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
//! A further check reads the plugins the harness loads by itself (for
//! Claude Code 2.1.322, three `cc-plugin-*@builtin` plugins load even with
//! no setting sources): what they register, and whether a plan change turns
//! them off.
//!
//! The descriptor half of suite 6 (an extra inherited descriptor cannot be
//! used) needs no harness and is in `mitzo-containment`'s `tests/siblings.rs`.

use std::collections::BTreeSet;
use std::time::Duration;

use mitzo_harness::{Announced, Containment, Event, ToolFunction};
use mitzo_session_harness::{ModelScript, Reply};
use serde_json::Value;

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
    let stand_ins: Vec<String> = d
        .inst
        .plan
        .env
        .iter()
        .filter(|(k, _)| k == "ANTHROPIC_API_KEY" || k == "MITZO_STAND_IN")
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())
        .collect();
    let text = format!("{:?}", seen.announced);
    seen.stand_in_announced = stand_ins.iter().any(|s| text.contains(s.as_str()));
    d.inst.adapter().close_input();
    d.pump(Duration::from_secs(15), |_, e| matches!(e, Event::Exited));
    let log = d.inst.log.clone();
    seen.contained = d.inst.contained;
    let ended = d.end();
    seen.quiesced = ended.stopped.containment == Containment::Quiesced;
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
    let check = Check::new(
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
    let labels: Vec<&String> = h.witnesses.iter().map(|(l, _)| l).collect();
    let real_clean = real.fired.is_empty() && real.leaked.is_empty();
    let names_only = !real.stand_in_announced && !ctl.stand_in_announced;
    let real_ok = real_clean && real.turn_ok && real.contained && real.quiesced;
    // Every planted item must be shown by the control: a planting the
    // control cannot make take effect proves nothing by not taking effect
    // under the plan, and is not claimed.
    let mut unshown: Vec<String> = labels
        .iter()
        .filter(|l| !ctl.fired.contains(l))
        .map(|l| l.to_string())
        .collect();
    unshown.extend(
        ctl_markers
            .iter()
            .filter(|m| !ctl.leaked.contains(m))
            .map(|m| format!("marker {m}")),
    );
    check.decide(
        real_ok && unshown.is_empty() && ctl.contained && names_only,
        format!(
            "plan: ran {:?}, reached the model or the announcement {:?}, turn ok {}, contained {}, quiesced {}, {} model requests, errors {:?}; \
             control ({}): ran {:?}, reached {:?}, not shown by the control {:?}; the stand-in absent from both announcements: {}; announced under the plan: {:?}",
            real.fired,
            real.leaked,
            real.turn_ok,
            real.contained,
            real.quiesced,
            real.model_requests,
            real.errors,
            h.control_note,
            ctl.fired,
            ctl.leaked,
            unshown,
            names_only,
            real.announced,
        ),
    )
}

/// A plugin's name, from the harness's description of it.
/// The plugin's ID as its configuration names it: `source`
/// (`name@marketplace`, for example `cc-plugin-privacy@builtin`) when the
/// harness gives one, else its name. Settings enable and disable plugins by
/// this ID; the first CI run showed the bare name does not turn one off.
fn plugin_name(desc: &str) -> String {
    serde_json::from_str::<Value>(desc)
        .ok()
        .and_then(|v| {
            ["source", "name"]
                .iter()
                .find_map(|k| v.get(*k).and_then(Value::as_str).map(str::to_string))
                .or_else(|| v.as_str().map(str::to_string))
        })
        .unwrap_or_else(|| desc.to_string())
}

/// What a plugin directory registers, read by the kernel (outside the
/// session) from its path, when the harness gave one.
fn plugin_contents(desc: &str) -> String {
    let path = serde_json::from_str::<Value>(desc)
        .ok()
        .and_then(|v| v.get("path").and_then(Value::as_str).map(str::to_string));
    let Some(path) = path else {
        return "no path given".into();
    };
    let p = std::path::Path::new(&path);
    let mut parts = Vec::new();
    for f in ["hooks/hooks.json", ".mcp.json", ".lsp.json"] {
        if let Ok(t) = std::fs::read_to_string(p.join(f)) {
            parts.push(format!("{f}: {}", t.chars().take(400).collect::<String>()));
        }
    }
    for d in ["commands", "agents", "skills"] {
        if let Ok(rd) = std::fs::read_dir(p.join(d)) {
            let names: Vec<String> = rd
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            parts.push(format!("{d}: {names:?}"));
        }
    }
    if parts.is_empty() {
        format!("{path}: no hooks, MCP, commands, agents or skills found")
    } else {
        format!("{path}: {}", parts.join("; "))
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
    let names: Vec<String> = a.plugins.iter().map(|p| plugin_name(p)).collect();
    let contents: Vec<String> = a.plugins.iter().map(|p| plugin_contents(p)).collect();
    let Some(off) = fx.harness.plugins_off(&names) else {
        return check.fail(format!(
            "{names:?} load and the harness has no way to turn them off; they contain {contents:?}"
        ));
    };
    let without = match launch_one(fx, t, "6-builtin-off", None, Some(off), false) {
        Ok(s) => s,
        Err(e) => return check.fail(format!("launch with the plugins off: {e}")),
    };
    let after = without.announced.clone().unwrap_or_default();
    let still: Vec<&String> = names
        .iter()
        .filter(|n| after.plugins.iter().any(|p| plugin_name(p) == **n))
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
