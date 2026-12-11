//! # mitzo-admission: the launch manifest's admission suites
//!
//! kernel-v1 section 4.6: no release that carries real sessions ships until
//! one launch manifest passes every admission suite together, on the pinned
//! harness version, on macOS, with no model calls: a scripted stub answers
//! as the model. This crate holds suites 4 (the mediation matrix), 5 (a
//! full session) and 6 (hostile surroundings), and the session-launch fixture
//! they share.
//!
//! The suites are written once over tool functions and the neutral harness
//! events of [`mitzo_harness`]. Each harness kind implements
//! [`HarnessUnderTest`]; Claude Code is the first ([`claude::ClaudeCode`]).
//!
//! Run them with the `mitzo-admission` binary. Its output names every check
//! PASS, FAIL, N/A, NEEDS-LIVE or KNOWN-GAP, and ends with the manifest's
//! verdict: ADMIT, ADMIT ONLY WITH STEERING OFF (the resume check failed),
//! REFUSE, NOT ADMITTED: KNOWN GAPS ONLY (every check passed except known
//! gaps, which only a check listed in the code-owned `KNOWN-GAPS` may
//! report), or NOT ADMISSION EVIDENCE for a development run without the
//! profile.

pub mod claude;
pub mod drive;
pub mod fixture;
pub mod report;
pub mod suite4;
pub mod suite5;
pub mod suite6;
pub mod under_test;

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

pub use fixture::{Fixture, Isolation};
pub use report::{Check, RunVerdict, Verdict};
pub use suite4::{Planned, Timing};
pub use under_test::HarnessUnderTest;

/// The checks of the named suites, in order, keeping those whose ID starts
/// with one of `only` (all when empty).
pub fn plan(suites: &[u8], only: &[String]) -> Result<Vec<Planned>, String> {
    let mut v = Vec::new();
    for s in suites {
        match s {
            4 => v.extend(suite4::checks()),
            5 => v.extend(suite5::checks()),
            6 => v.extend(suite6::checks()),
            other => return Err(format!("suite {other} is not in this crate")),
        }
    }
    if !only.is_empty() {
        v.retain(|p| only.iter().any(|o| p.id.starts_with(o.as_str())));
    }
    Ok(v)
}

/// Run `checks` on `jobs` workers. Results come back in plan order. A check
/// that panics is reported failed, never skipped.
pub fn run(fx: &Fixture, timing: &Timing, checks: Vec<Planned>, jobs: usize) -> Vec<Check> {
    let ids: Vec<String> = checks.iter().map(|p| p.id.clone()).collect();
    let queue: Mutex<Vec<Option<Planned>>> = Mutex::new(checks.into_iter().map(Some).collect());
    let results: Mutex<Vec<Option<Check>>> = Mutex::new(vec![None; ids.len()]);
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..jobs.max(1) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(p) = queue.lock().ok().and_then(|mut q| q.get_mut(i)?.take()) else {
                        break;
                    };
                    let id = p.id.clone();
                    let run = p.run;
                    let c =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(fx, timing)))
                            .unwrap_or_else(|_| {
                                Check::new(&id, "the check panicked").fail("panicked")
                            });
                    eprintln!("{:<10} {}", c.verdict.word(), c.id);
                    if let Ok(mut r) = results.lock() {
                        r[i] = Some(c);
                    }
                }
            });
        }
    });
    let results = results.into_inner().unwrap_or_default();
    let mut checks: Vec<Check> = ids
        .into_iter()
        .zip(results)
        .map(|(id, r)| {
            r.unwrap_or_else(|| Check::new(&id, "no result").fail("the check did not run"))
        })
        .collect();
    // A known gap counts only where the list names it, and only while the
    // list has a code owner.
    report::enforce_known_gaps(
        &mut checks,
        fx.harness.identity().kind.as_str(),
        report::KNOWN_GAPS,
        report::known_gaps_code_owned(report::CODEOWNERS),
    );
    checks
}
