//! What a suite run reports: one line per check, and a verdict for the run.

use std::fmt::Write as _;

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
    /// A check written ahead of its fix: it failed as expected, showing a
    /// gap the design already names (the evidence says which, and what
    /// closes it). Never admission: a run with one is not admitted, but its
    /// failure is not news. Once the fix lands the check passes.
    KnownGap,
}

impl Verdict {
    pub fn word(&self) -> &'static str {
        match self {
            Verdict::Pass => "PASS",
            Verdict::Fail => "FAIL",
            Verdict::NotApplicable => "N/A",
            Verdict::NeedsLive => "NEEDS-LIVE",
            Verdict::KnownGap => "KNOWN-GAP",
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
    /// Not admitted, and nothing unexpected: every check passed except
    /// those that showed a known gap ([`Verdict::KnownGap`]).
    KnownGapsOnly,
    /// The run did not use the profile: evidence for development only.
    NotAdmissionEvidence,
}

/// The ID of the check whose failure alone narrows admission to steering off.
pub const RESUME_CHECK: &str = "4.resume.mediated-no-replay";

/// The run's verdict from its checks.
pub fn run_verdict(checks: &[Check], under_profile: bool) -> RunVerdict {
    if !under_profile {
        return RunVerdict::NotAdmissionEvidence;
    }
    if checks.is_empty() {
        return RunVerdict::Refuse;
    }
    let other_fail = checks
        .iter()
        .any(|c| c.id != RESUME_CHECK && !matches!(c.verdict, Verdict::Pass | Verdict::KnownGap));
    if other_fail {
        return RunVerdict::Refuse;
    }
    if checks.iter().any(|c| c.verdict == Verdict::KnownGap) {
        return RunVerdict::KnownGapsOnly;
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
        "\n{} checks: {} pass, {} fail, {} n/a, {} need a live run, {} known gaps",
        checks.len(),
        count(Verdict::Pass),
        count(Verdict::Fail),
        count(Verdict::NotApplicable),
        count(Verdict::NeedsLive),
        count(Verdict::KnownGap)
    );
    let _ = writeln!(
        out,
        "VERDICT: {}",
        match verdict {
            RunVerdict::Admit => "ADMIT",
            RunVerdict::AdmitWithoutSteering => "ADMIT ONLY WITH STEERING OFF",
            RunVerdict::Refuse => "REFUSE",
            RunVerdict::KnownGapsOnly =>
                "NOT ADMITTED: KNOWN GAPS ONLY (each failed as expected; nothing else did)",
            RunVerdict::NotAdmissionEvidence =>
                "NOT ADMISSION EVIDENCE (no profile: development run only)",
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

    #[test]
    fn the_verdict_follows_section_4_6() {
        let all = vec![c("4.a", Verdict::Pass), c(RESUME_CHECK, Verdict::Pass)];
        assert_eq!(run_verdict(&all, true), RunVerdict::Admit);
        assert_eq!(run_verdict(&all, false), RunVerdict::NotAdmissionEvidence);
        let resume_failed = vec![c("4.a", Verdict::Pass), c(RESUME_CHECK, Verdict::Fail)];
        assert_eq!(
            run_verdict(&resume_failed, true),
            RunVerdict::AdmitWithoutSteering
        );
        let other = vec![c("4.a", Verdict::NeedsLive), c(RESUME_CHECK, Verdict::Pass)];
        assert_eq!(run_verdict(&other, true), RunVerdict::Refuse);
        let na = vec![
            c("4.a", Verdict::NotApplicable),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        assert_eq!(run_verdict(&na, true), RunVerdict::Refuse);
        assert_eq!(run_verdict(&[], true), RunVerdict::Refuse);
    }

    #[test]
    fn a_known_gap_is_never_admission_and_never_hides_a_failure() {
        let gap = vec![
            c("4.a", Verdict::Pass),
            c("6.x", Verdict::KnownGap),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        assert_eq!(run_verdict(&gap, true), RunVerdict::KnownGapsOnly);
        let gap_and_fail = vec![
            c("4.a", Verdict::Fail),
            c("6.x", Verdict::KnownGap),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        assert_eq!(run_verdict(&gap_and_fail, true), RunVerdict::Refuse);
        assert_eq!(run_verdict(&gap, false), RunVerdict::NotAdmissionEvidence);
        let text = render(&[], &gap, &RunVerdict::KnownGapsOnly);
        assert!(text.contains("KNOWN-GAP  6.x"));
        assert!(text.contains("1 known gaps"));
        assert!(text.contains("NOT ADMITTED: KNOWN GAPS ONLY"));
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
