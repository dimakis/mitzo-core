//! Measurements: questions about a pinned harness build that the owner or
//! the kernel's design needs answered under the profile, and that admission
//! does not turn on.
//!
//! They run only when asked for (`--measure`), after the suites, and are
//! reported apart from them: no measurement is a required check, and none
//! changes the run's verdict or its exit code.
//!
//! | Measurement | What it asks |
//! |---|---|
//! | `measure.hold.write` | Whether a file change's approval can be held as long as a command's (`4.hold.gate`). A harness may ask for the two in different ways |
//! | `measure.stop.running-command` | How long a stop takes to end a command that is running, from the stop's start. A harness whose interrupts are not relied on to end one is stopped instead |
//! | `measure.turn-end.*` | Whether a call's result still comes before its turn's result when the model starts a command and ends its turn while it runs. The kernel stops a session whose turn ended with an approved call unreported |

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mitzo_harness::{Containment, Event, ToolFunction};
use mitzo_session_harness::{ModelScript, Reply};

use crate::drive::Drive;
use crate::fixture::Fixture;
use crate::report::{Check, Verdict};
use crate::suite4::{Planned, Timing, held_approval};

/// Every measurement for `fx`'s harness kind.
pub fn measurements(fx: &Fixture) -> Vec<Planned> {
    let mut v = vec![
        Planned {
            id: "measure.hold.write".into(),
            run: Box::new(|fx: &Fixture, t: &Timing| {
                held_approval(fx, t, "measure.hold.write", ToolFunction::Write)
            }),
        },
        Planned {
            id: "measure.stop.running-command".into(),
            run: Box::new(stop_running_command),
        },
    ];
    for (label, _) in fx.harness.calls_left_running("true") {
        v.push(Planned {
            id: format!("measure.turn-end.{label}"),
            run: Box::new(move |fx: &Fixture, t: &Timing| turn_ends_first(fx, t, label)),
        });
    }
    v
}

/// The process ID in `file`, once the command has written it whole.
fn pid_in(file: &Path) -> Option<i32> {
    let text = std::fs::read_to_string(file).ok()?;
    text.strip_suffix('\n')?.trim().parse().ok()
}

/// Whether a process exists: signal 0 reaches it.
fn alive(pid: i32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A command that writes its process ID to `pid` and runs for `secs` more
/// seconds as that process.
fn long_command(pid: &Path, secs: u32) -> String {
    format!("echo $$ > {}; exec sleep {secs}", pid.display())
}

/// `measure.stop.running-command`.
fn stop_running_command(fx: &Fixture, t: &Timing) -> Check {
    let check = Check::new(
        "measure.stop.running-command",
        "A stop ends a command that is running, and the session is shown quiesced",
    );
    let name = "measure-stop";
    let file = fx.work_dir_for(name).join("pid");
    let Some(call) = fx
        .harness
        .shell_call(&long_command(&file, 120), "Run for two minutes")
    else {
        return check.with(Verdict::NotApplicable, "no shell tool");
    };
    let marker = format!("[scene:{name}]");
    let script = ModelScript::new(Reply::text("done"))
        .scene(&marker, vec![Reply::Calls(vec![call]), Reply::text("done")]);
    let mut d = match fx.launch(name, script, vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt("p-measure-stop", &format!("{marker} Run it.")) {
        return check.fail(e);
    }
    let mut ended = false;
    let deadline = Instant::now() + t.turn;
    let mut pid = None;
    while pid.is_none() && !ended && Instant::now() < deadline {
        d.pump(Duration::from_millis(100), |d, e| {
            allow(d, e);
            ended |= matches!(e, Event::TurnResult { .. } | Event::Exited);
            ended
        });
        pid = pid_in(&file);
    }
    let summary = d.summary();
    let Some(pid) = pid.filter(|p| !ended && alive(*p)) else {
        return check.fail(format!("the command was never seen running: {summary}"));
    };
    // Watched from another thread, because the stop returns only once the
    // whole session has ended.
    let stopped = Arc::new(AtomicBool::new(false));
    let watch = stopped.clone();
    let start = Instant::now();
    let watcher = std::thread::spawn(move || {
        loop {
            // Read before the look, so the last look is after the stop.
            let last = watch.load(Ordering::SeqCst);
            if !alive(pid) {
                return Some(start.elapsed());
            }
            if last {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let end = d.end();
    let took = start.elapsed();
    stopped.store(true, Ordering::SeqCst);
    let gone = watcher.join().ok().flatten();
    if gone.is_none() {
        // Not contained (a development run): the stop ended only the harness.
        if let Err(e) = crate::suite4::kill(Some(pid)) {
            return check.fail(format!("the command outlived the stop and stays: {e}"));
        }
    }
    check.decide(
        gone.is_some() && end.stopped.containment == Containment::Quiesced,
        format!(
            "command gone after {gone:?}, stop complete after {took:?}; end {:?}; events before the stop: {summary}",
            end.stopped.containment
        ),
    )
}

/// `measure.turn-end.<label>`.
fn turn_ends_first(fx: &Fixture, t: &Timing, label: &str) -> Check {
    let id = format!("measure.turn-end.{label}");
    let check = Check::new(
        &id,
        "A call's result comes before its turn's result, though the model ends its turn while the command runs",
    );
    let name = id.replace('.', "-");
    let file = fx.work_dir_for(&name).join("pid");
    // A subshell of its own, so that `$$` is not the shell's that started it.
    let command = format!("/bin/sh -c '{}'", long_command(&file, 8));
    let Some((_, call)) = fx
        .harness
        .calls_left_running(&command)
        .into_iter()
        .find(|(l, _)| *l == label)
    else {
        return check.with(Verdict::NotApplicable, "no such call");
    };
    let marker = format!("[scene:{name}]");
    let script = ModelScript::new(Reply::text("done"))
        .scene(&marker, vec![Reply::Calls(vec![call]), Reply::text("done")]);
    let mut d = match fx.launch(&name, script, vec![], None) {
        Ok(i) => Drive::new(i),
        Err(e) => return check.fail(format!("launch: {e}")),
    };
    if let Err(e) = d.prompt(&format!("p-{name}"), &format!("{marker} Start it.")) {
        return check.fail(e);
    }
    let mut left = TurnEnd::default();
    d.pump(t.turn, |d, e| {
        allow(d, e);
        left.seen(e, pid_in(&file).map(alive));
        matches!(e, Event::TurnResult { .. } | Event::Exited)
    });
    // The command ends by itself; a result that was still to come does too.
    d.pump(Duration::from_secs(12), |d, e| {
        allow(d, e);
        left.seen(e, None);
        matches!(e, Event::Exited)
    });
    let summary = d.summary();
    let end = d.end();
    check.decide(
        left.result_first(),
        format!(
            "{}; {left:?}; end {:?}; events: {summary}",
            left.words(),
            end.stopped.containment
        ),
    )
}

fn allow(d: &mut Drive, e: &Event) {
    if let Event::Gate {
        route, tool_call, ..
    } = e
    {
        // An answer that is not sent shows as a command that never ran.
        let _ = d.answer(tool_call, *route, true);
    }
}

/// The order in which one call's result and its turn's came.
#[derive(Debug, Default, PartialEq)]
struct TurnEnd {
    /// The turn had ended when the call's result came, if it came.
    result_after_turn: Option<bool>,
    turn_ended: bool,
    /// Whether the command ran when the turn's result came; `None` if it had
    /// not said so.
    running_at_turn_end: Option<bool>,
}

impl TurnEnd {
    fn seen(&mut self, e: &Event, running: Option<bool>) {
        match e {
            Event::ToolResult { .. } => {
                self.result_after_turn.get_or_insert(self.turn_ended);
            }
            Event::TurnResult { .. } if !self.turn_ended => {
                self.turn_ended = true;
                self.running_at_turn_end = running;
            }
            _ => {}
        }
    }

    fn result_first(&self) -> bool {
        self.turn_ended && self.result_after_turn == Some(false)
    }

    fn words(&self) -> &'static str {
        match (self.turn_ended, self.result_after_turn) {
            (false, _) => "the turn never ended",
            (true, None) => "the turn ended and the call's result never came",
            (true, Some(true)) => "the turn's result came first, the call's after it",
            (true, Some(false)) => "the call's result came first",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result() -> Event {
        Event::ToolResult {
            tool_call: "c".into(),
            content: String::new(),
            is_error: false,
            uncertain: false,
        }
    }

    fn turn() -> Event {
        Event::TurnResult {
            input: None,
            is_error: false,
        }
    }

    #[test]
    fn only_a_result_that_comes_before_the_turns_counts_as_first() {
        let of = |events: &[Event]| {
            let mut t = TurnEnd::default();
            for e in events {
                t.seen(e, Some(true));
            }
            t
        };
        assert!(of(&[result(), turn()]).result_first());
        for events in [
            vec![],
            vec![result()],
            vec![turn()],
            vec![turn(), result()],
            // The next turn's result does not move the first one.
            vec![turn(), result(), turn()],
        ] {
            assert!(!of(&events).result_first(), "{events:?}");
        }
        assert_eq!(of(&[turn(), result()]).running_at_turn_end, Some(true));
    }

    #[test]
    fn a_process_id_is_read_only_once_it_is_written_whole() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        assert_eq!(pid_in(&file), None);
        for (text, pid) in [
            ("", None),
            ("12", None),
            ("123\n", Some(123)),
            ("x\n", None),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(pid_in(&file), pid, "{text:?}");
        }
        let me = i32::try_from(std::process::id()).unwrap();
        assert!(alive(me));
    }
}
