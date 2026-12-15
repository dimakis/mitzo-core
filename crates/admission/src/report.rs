//! What a suite run reports: one line per check, and a verdict for the run.

use std::fmt::Write as _;

use mitzo_harness::Capabilities;

/// One check's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    /// The function or capability is not on this harness's list. Accepted
    /// for admission only where the manifest turned it off.
    NotApplicable,
    /// Could not be shown against the stub model; needs a live run.
    NeedsLive,
}

impl Verdict {
    pub fn word(&self) -> &'static str {
        match self {
            Verdict::Pass => "PASS",
            Verdict::Fail => "FAIL",
            Verdict::NotApplicable => "N/A",
            Verdict::NeedsLive => "NEEDS-LIVE",
        }
    }
}

/// One check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// Stable ID, for example `4.gate.shell.deny`.
    pub id: String,
    pub title: String,
    pub verdict: Verdict,
    /// What was observed, on one line.
    pub evidence: String,
}

impl Check {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Check {
            id: id.into(),
            title: title.into(),
            verdict: Verdict::Fail,
            evidence: String::new(),
        }
    }

    pub fn pass(mut self, evidence: impl Into<String>) -> Self {
        self.verdict = Verdict::Pass;
        self.evidence = evidence.into();
        self
    }

    pub fn fail(mut self, evidence: impl Into<String>) -> Self {
        self.verdict = Verdict::Fail;
        self.evidence = evidence.into();
        self
    }

    pub fn with(mut self, verdict: Verdict, evidence: impl Into<String>) -> Self {
        self.verdict = verdict;
        self.evidence = evidence.into();
        self
    }

    /// Pass when `ok`, else fail; the evidence either way.
    pub fn decide(self, ok: bool, evidence: impl Into<String>) -> Self {
        if ok {
            self.pass(evidence)
        } else {
            self.fail(evidence)
        }
    }
}

/// What a whole run says about the manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunVerdict {
    /// Every check passed, under the profile.
    Admit,
    /// Every check passed but the resume check: admit only with steering
    /// turned off (kernel-v1 section 4.6, suite 4).
    AdmitWithoutSteering,
    /// Some check failed or was not shown.
    Refuse,
    /// Nothing that ran refused the manifest, but the run left out checks an
    /// admission needs (`--suites` or `--only` narrowed it), so it is not
    /// admission evidence. `missing` counts the required checks that did not
    /// run.
    Partial { missing: usize },
    /// The run did not use the profile: evidence for development only.
    NotAdmissionEvidence,
}

/// The ID of the check whose failure alone narrows admission to steering off.
pub const RESUME_CHECK: &str = "4.resume.mediated-no-replay";

/// The ID of the check behind the `interrupt_stops_tools` capability. It
/// runs only where the descriptor claims the capability. Otherwise it is
/// reported not applicable, and the kernel stops the instance to cancel a
/// turn with a native tool running.
pub const CANCEL_CHECK: &str = "4.cancel.stops-running-tool";

/// What a run's checks are judged against.
#[derive(Clone, Debug)]
pub struct Basis {
    /// Every instance ran under the generated profile.
    pub under_profile: bool,
    /// The ID of every check an admission needs: the full plan of suites 4,
    /// 5 and 6, with no filter ([`crate::required_checks`]).
    pub required: Vec<String>,
    /// What the harness's descriptor claims.
    pub capabilities: Capabilities,
}

/// Whether a not-applicable check is for a capability the descriptor turns
/// off, which admission accepts. Every other not-applicable check refuses.
fn turned_off(c: &Check, caps: &Capabilities) -> bool {
    c.verdict == Verdict::NotApplicable && c.id == CANCEL_CHECK && !caps.interrupt_stops_tools
}

/// Whether a check holds for admission: it passed, or it is for a
/// capability the descriptor turns off. A turned-off check proves nothing;
/// it only does not stand in the way.
pub fn holds(c: &Check, caps: &Capabilities) -> bool {
    c.verdict == Verdict::Pass || turned_off(c, caps)
}

/// The run's verdict from its checks. A run that left out a required check
/// never admits.
pub fn run_verdict(checks: &[Check], basis: &Basis) -> RunVerdict {
    if !basis.under_profile {
        return RunVerdict::NotAdmissionEvidence;
    }
    if checks.is_empty() {
        return RunVerdict::Refuse;
    }
    let other_fail = checks
        .iter()
        .any(|c| c.id != RESUME_CHECK && !holds(c, &basis.capabilities));
    if other_fail {
        return RunVerdict::Refuse;
    }
    let missing = basis
        .required
        .iter()
        .filter(|id| !checks.iter().any(|c| &c.id == *id))
        .count();
    if missing > 0 {
        return RunVerdict::Partial { missing };
    }
    match checks.iter().find(|c| c.id == RESUME_CHECK) {
        Some(c) if c.verdict == Verdict::Pass => RunVerdict::Admit,
        Some(_) => RunVerdict::AdmitWithoutSteering,
        // A run without the resume check cannot admit steering.
        None => RunVerdict::AdmitWithoutSteering,
    }
}

/// The report as text: a header, one line per check, the verdict.
pub fn render(header: &[(String, String)], checks: &[Check], verdict: &RunVerdict) -> String {
    let mut out = String::new();
    for (k, v) in header {
        let _ = writeln!(out, "{k}: {v}");
    }
    let _ = writeln!(out);
    for c in checks {
        let _ = writeln!(
            out,
            "{:<10} {:<36} {}\n           {}",
            c.verdict.word(),
            c.id,
            c.title,
            c.evidence
        );
    }
    let count = |v: Verdict| checks.iter().filter(|c| c.verdict == v).count();
    let _ = writeln!(
        out,
        "\n{} checks: {} pass, {} fail, {} n/a, {} need a live run",
        checks.len(),
        count(Verdict::Pass),
        count(Verdict::Fail),
        count(Verdict::NotApplicable),
        count(Verdict::NeedsLive)
    );
    let _ = writeln!(
        out,
        "VERDICT: {}",
        match verdict {
            RunVerdict::Admit => "ADMIT".to_string(),
            RunVerdict::AdmitWithoutSteering => "ADMIT ONLY WITH STEERING OFF".to_string(),
            RunVerdict::Refuse => "REFUSE".to_string(),
            RunVerdict::Partial { missing } => format!(
                "PARTIAL, NOT ADMITTED ({missing} required checks did not run; a narrowed run is not admission evidence)"
            ),
            RunVerdict::NotAdmissionEvidence =>
                "NOT ADMISSION EVIDENCE (no profile: development run only)".to_string(),
        }
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, v: Verdict) -> Check {
        Check::new(id, "t").with(v, "e")
    }

    /// Under the profile, requiring `required`, with every capability
    /// claimed but `interrupt_stops_tools` unless `stops` says so.
    fn basis(required: &[&str], stops: bool) -> Basis {
        Basis {
            under_profile: true,
            required: required.iter().map(|s| s.to_string()).collect(),
            capabilities: Capabilities {
                interrupt_stops_tools: stops,
                ..Capabilities::default()
            },
        }
    }

    #[test]
    fn the_verdict_follows_section_4_6() {
        let b = basis(&["4.a", RESUME_CHECK], false);
        let all = vec![c("4.a", Verdict::Pass), c(RESUME_CHECK, Verdict::Pass)];
        assert_eq!(run_verdict(&all, &b), RunVerdict::Admit);
        let dev = Basis {
            under_profile: false,
            ..b.clone()
        };
        assert_eq!(run_verdict(&all, &dev), RunVerdict::NotAdmissionEvidence);
        let resume_failed = vec![c("4.a", Verdict::Pass), c(RESUME_CHECK, Verdict::Fail)];
        assert_eq!(
            run_verdict(&resume_failed, &b),
            RunVerdict::AdmitWithoutSteering
        );
        let other = vec![c("4.a", Verdict::NeedsLive), c(RESUME_CHECK, Verdict::Pass)];
        assert_eq!(run_verdict(&other, &b), RunVerdict::Refuse);
        let na = vec![
            c("4.a", Verdict::NotApplicable),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        assert_eq!(run_verdict(&na, &b), RunVerdict::Refuse);
        assert_eq!(run_verdict(&[], &b), RunVerdict::Refuse);
    }

    #[test]
    fn a_narrowed_run_never_admits() {
        let b = basis(&["4.a", "5.b", RESUME_CHECK], false);
        // `--suites 4`: suite 5 left out, everything that ran passed.
        let suite4 = vec![c("4.a", Verdict::Pass), c(RESUME_CHECK, Verdict::Pass)];
        assert_eq!(run_verdict(&suite4, &b), RunVerdict::Partial { missing: 1 });
        // `--only 4.resume`, with the resume check failing: still partial,
        // not an admission with steering off.
        let only = vec![c(RESUME_CHECK, Verdict::Fail)];
        assert_eq!(run_verdict(&only, &b), RunVerdict::Partial { missing: 2 });
        // A failure that ran still refuses.
        let failed = vec![c("4.a", Verdict::Fail)];
        assert_eq!(run_verdict(&failed, &b), RunVerdict::Refuse);
        let text = render(&[], &suite4, &RunVerdict::Partial { missing: 1 });
        assert!(text.contains("VERDICT: PARTIAL, NOT ADMITTED"), "{text}");
        assert!(!text.contains("VERDICT: ADMIT"), "{text}");
    }

    #[test]
    fn the_cancel_check_is_waived_only_where_the_capability_is_off() {
        let checks = vec![
            c(CANCEL_CHECK, Verdict::NotApplicable),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        // Off in the descriptor: not run, and not in the way.
        let off = basis(&[CANCEL_CHECK, RESUME_CHECK], false);
        assert_eq!(run_verdict(&checks, &off), RunVerdict::Admit);
        // Claimed: not applicable is not good enough, and neither is a failure.
        let on = basis(&[CANCEL_CHECK, RESUME_CHECK], true);
        assert_eq!(run_verdict(&checks, &on), RunVerdict::Refuse);
        let failed = vec![
            c(CANCEL_CHECK, Verdict::Fail),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        assert_eq!(run_verdict(&failed, &on), RunVerdict::Refuse);
        assert_eq!(run_verdict(&failed, &off), RunVerdict::Refuse);
        // A waived check is not counted a pass.
        let text = render(&[], &checks, &RunVerdict::Admit);
        assert!(text.contains("1 pass, 0 fail, 1 n/a"), "{text}");
    }

    #[test]
    fn the_report_names_every_check() {
        let checks = vec![c("4.x", Verdict::Pass), c("5.y", Verdict::Fail)];
        let text = render(
            &[("harness".into(), "claude-code".into())],
            &checks,
            &RunVerdict::Refuse,
        );
        assert!(text.contains("PASS       4.x"));
        assert!(text.contains("FAIL       5.y"));
        assert!(text.contains("VERDICT: REFUSE"));
    }
}
