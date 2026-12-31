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
//! [`HarnessUnderTest`]: Claude Code ([`claude::ClaudeCode`]) and Codex ([`codex`]).
//!
//! Run them with the `mitzo-admission` binary. Its output names every check
//! PASS, FAIL, N/A, NEEDS-LIVE or KNOWN-GAP, and ends with the manifest's
//! verdict: ADMIT, ADMIT ONLY WITH STEERING OFF (the resume check failed),
//! REFUSE, NOT ADMITTED: KNOWN GAPS ONLY (every check passed except known
//! gaps, which only a check listed in the code-owned `KNOWN-GAPS` may
//! report), PARTIAL, NOT ADMITTED for a run narrowed by `--suites` or
//! `--only`, or NOT ADMISSION EVIDENCE for a development run without the
//! profile. With `--measure` it also takes the [`measure`]ments, which are no
//! part of the verdict.

pub mod claude;
pub mod codex;
pub mod drive;
mod files;
pub mod fixture;
pub mod measure;
mod proposal;
pub mod report;
pub mod suite4;
pub mod suite5;
pub mod suite6;
pub mod under_test;

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

pub use fixture::{Fixture, Isolation};
pub use report::{Basis, Check, RunVerdict, Verdict};
pub use suite4::{Planned, Timing};
pub use under_test::HarnessUnderTest;

/// The checks of the named suites for `harness`, in order, keeping those
/// whose ID starts with one of `only` (all when empty).
pub fn plan(
    harness: &dyn HarnessUnderTest,
    suites: &[u8],
    only: &[String],
) -> Result<Vec<Planned>, String> {
    let mut v = Vec::new();
    for s in suites {
        match s {
            4 => v.extend(suite4::checks(harness)),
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

/// The ID of every check an admission of `harness` needs: suites 4, 5 and 6
/// in full. A run that leaves any of them out is partial and never admits.
/// The list is the same for every harness, but for the check of a tool that
/// only some have ([`HarnessUnderTest::ungated_reads`]).
pub fn required_checks(harness: &dyn HarnessUnderTest) -> Vec<String> {
    suite4::checks(harness)
        .into_iter()
        .chain(suite5::checks())
        .chain(suite6::checks())
        .map(|p| p.id)
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_harness::HarnessLauncher as _;

    fn digest() -> String {
        format!("sha256:{}", "0".repeat(64))
    }

    fn claude() -> claude::ClaudeCode {
        claude::ClaudeCode::new(digest()).unwrap()
    }

    fn codex() -> mitzo_codex_adapter::Codex {
        mitzo_codex_adapter::Codex::new(digest()).unwrap()
    }

    fn ids(suites: &[u8], only: &[&str]) -> Vec<String> {
        let only: Vec<String> = only.iter().map(|s| s.to_string()).collect();
        plan(&claude(), suites, &only)
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect()
    }

    #[test]
    fn a_harness_with_a_tool_that_reads_unasked_needs_one_check_more() {
        let (claude, codex) = (required_checks(&claude()), required_checks(&codex()));
        assert!(!claude.iter().any(|i| i == suite4::UNGATED_READ));
        let mut rest = codex.clone();
        rest.retain(|i| i != suite4::UNGATED_READ);
        assert_eq!(codex.len(), rest.len() + 1);
        assert_eq!(rest, claude);
    }

    #[test]
    fn only_the_full_plan_is_complete() {
        let required = required_checks(&claude());
        assert_eq!(ids(&[4, 5, 6], &[]), required);
        for narrowed in [
            ids(&[4], &[]),
            ids(&[5], &[]),
            ids(&[6], &[]),
            ids(&[4, 5], &[]),
            ids(&[4, 5, 6], &["4.resume"]),
            ids(&[4, 5, 6], &["6.hostile"]),
        ] {
            assert!(narrowed.len() < required.len());
            assert!(narrowed.iter().all(|i| required.contains(i)));
        }
    }

    #[test]
    fn no_measurement_is_a_required_check() {
        let kinds: [std::sync::Arc<dyn HarnessUnderTest>; 2] =
            [std::sync::Arc::new(claude()), std::sync::Arc::new(codex())];
        for harness in kinds {
            let fx = Fixture {
                harness,
                program: "/nonexistent/harness".into(),
                model: "m".into(),
                work_root: "/nonexistent/work".into(),
                isolation: Isolation::Unsandboxed,
                tools: vec![],
                in_band: vec![],
                in_band_timeout: std::time::Duration::from_secs(1),
                budget: 1,
            };
            let list = measure::measurements(&fx);
            assert!(list.iter().all(|p| p.id.starts_with("measure.")));
            // Each of the turn-end questions a harness raises is asked.
            assert!(
                list.iter()
                    .any(|p| p.id == "measure.turn-end.shell-background")
            );
            let required = required_checks(fx.harness.as_ref());
            assert!(list.iter().all(|p| !required.contains(&p.id)));
        }
    }

    #[test]
    fn suite_6_is_required_and_a_run_without_it_is_partial() {
        let required = required_checks(&claude());
        let six = ids(&[6], &[]);
        assert!(!six.is_empty());
        assert!(six.iter().all(|i| i.starts_with("6.")));
        assert!(six.iter().all(|i| required.contains(i)));
        // Every planned check is unique, so none can stand in for another.
        let mut all = ids(&[4, 5, 6], &[]);
        all.sort();
        all.dedup();
        assert_eq!(all.len(), required.len());

        let basis = Basis {
            under_profile: true,
            required: required.clone(),
            capabilities: claude().descriptor().capabilities,
        };
        let passed = |ids: Vec<String>| -> Vec<Check> {
            ids.into_iter()
                .map(|i| Check::new(&i, "t").pass("e"))
                .collect()
        };
        // Suites 4, 5 and 6 in full, all passing: admits.
        assert_eq!(
            report::run_verdict(&passed(ids(&[4, 5, 6], &[])), &basis),
            RunVerdict::Admit
        );
        // Suites 4 and 5 without suite 6: partial, by every suite 6 check.
        assert_eq!(
            report::run_verdict(&passed(ids(&[4, 5], &[])), &basis),
            RunVerdict::Partial { missing: six.len() }
        );
        // Suite 6 reported not applicable (a harness kind without hostile
        // surroundings) refuses: it is never counted a pass.
        let mut na = passed(ids(&[4, 5, 6], &[]));
        for c in na.iter_mut().filter(|c| c.id.starts_with("6.")) {
            c.verdict = Verdict::NotApplicable;
        }
        assert_eq!(report::run_verdict(&na, &basis), RunVerdict::Refuse);
    }
}
