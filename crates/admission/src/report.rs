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

/// The code-owned list of checks allowed to report a known gap
/// (`crates/admission/KNOWN-GAPS`), compiled in.
pub const KNOWN_GAPS: &str = include_str!("../KNOWN-GAPS");

/// One listed known gap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownGapEntry {
    pub check: String,
    pub harness: String,
    pub gap: String,
    /// What removes it: a PR or decision ID, or "none yet: ..." naming the
    /// proposal, so a stale entry is easy to see.
    pub fix: String,
}

/// Parse a known-gap list: tab-separated `check harness gap fix` lines; `#`
/// comments and blank lines skipped. A malformed line is an error, so the
/// list cannot silently say less than it seems to.
pub fn parse_known_gaps(text: &str) -> Result<Vec<KnownGapEntry>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            [check, harness, gap, fix] if f.iter().all(|x| !x.is_empty()) => {
                out.push(KnownGapEntry {
                    check: check.to_string(),
                    harness: harness.to_string(),
                    gap: gap.to_string(),
                    fix: fix.to_string(),
                })
            }
            _ => return Err(format!("known-gap list line {}: {line:?}", i + 1)),
        }
    }
    Ok(out)
}

/// The repository's code-owner rules, compiled in, so the run can tell
/// whether the known-gap list is under review.
pub const CODEOWNERS: &str = include_str!("../../../.github/CODEOWNERS");

/// Where the known-gap list sits, as CODEOWNERS patterns name paths.
const KNOWN_GAPS_PATH: &str = "/crates/admission/KNOWN-GAPS";

/// Whether `codeowners` gives the known-gap list an owner: a rule for the
/// file itself, a directory above it, or every file. Only then does a listed
/// known gap count; otherwise any pull request could add a line and turn its
/// own failure into a known gap with no owner review.
pub fn known_gaps_code_owned(codeowners: &str) -> bool {
    codeowners.lines().any(|line| {
        let mut f = line.split_whitespace();
        let (Some(pattern), Some(_owner)) = (f.next(), f.next()) else {
            return false;
        };
        !pattern.starts_with('#')
            && (pattern == "*"
                || pattern == KNOWN_GAPS_PATH
                || (pattern.ends_with('/') && KNOWN_GAPS_PATH.starts_with(pattern)))
    })
}

/// A check may report [`Verdict::KnownGap`] only if `list` names it for
/// `harness` and the list is code-owned (`owned`); any other known gap
/// becomes a failure, saying why. A listed one has the gap and fix the list
/// cites added to its evidence. An unreadable or unowned list lists nothing.
pub fn enforce_known_gaps(checks: &mut [Check], harness: &str, list: &str, owned: bool) {
    let entries = if owned {
        parse_known_gaps(list)
    } else {
        Err("KNOWN-GAPS has no code owner in .github/CODEOWNERS, so nothing in it counts".into())
    };
    for c in checks.iter_mut().filter(|c| c.verdict == Verdict::KnownGap) {
        let listed = entries.as_ref().ok().and_then(|e| {
            e.iter()
                .find(|g| g.check == c.id && g.harness == harness)
                .cloned()
        });
        match listed {
            Some(g) => {
                c.evidence = format!(
                    "[listed known gap: {}; fix: {}] {}",
                    g.gap, g.fix, c.evidence
                )
            }
            None => {
                c.verdict = Verdict::Fail;
                c.evidence = format!(
                    "reported a known gap that KNOWN-GAPS does not list for {harness}{}: {}",
                    match &entries {
                        Err(e) => format!(" (the list does not count: {e})"),
                        Ok(_) => String::new(),
                    },
                    c.evidence
                );
            }
        }
    }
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
        // "Nothing else failed" must hold for the resume check too: a known
        // gap never hides it.
        let resume_ok = checks
            .iter()
            .find(|c| c.id == RESUME_CHECK)
            .is_none_or(|c| c.verdict == Verdict::Pass);
        return if resume_ok {
            RunVerdict::KnownGapsOnly
        } else {
            RunVerdict::Refuse
        };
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
    fn the_shipped_known_gap_list_parses_and_names_real_kinds() {
        let list = parse_known_gaps(KNOWN_GAPS).unwrap();
        assert!(!list.is_empty());
        for g in &list {
            assert!(
                ["claude-code", "codex"].contains(&g.harness.as_str()),
                "{g:?}"
            );
            assert!(g.gap.contains("kernel-v1"), "{g:?} cites no design section");
        }
        assert!(parse_known_gaps("6.x\tclaude-code\tr20 4.6\n").is_err());
        assert!(!list.iter().any(|g| g.fix.is_empty()));
        assert!(parse_known_gaps("# c\n\n6.x\tcodex\tr20 4.6\tPR 99\n").is_ok());
    }

    #[test]
    fn only_a_listed_check_may_report_a_known_gap() {
        let list = "6.x\tclaude-code\tkernel-v1 r20 4.6\tPR 99\n";
        let mut checks = vec![
            c("6.x", Verdict::KnownGap),
            c("6.y", Verdict::KnownGap),
            c("6.z", Verdict::Pass),
        ];
        enforce_known_gaps(&mut checks, "claude-code", list, true);
        assert_eq!(checks[0].verdict, Verdict::KnownGap);
        assert!(checks[0].evidence.contains("kernel-v1 r20 4.6; fix: PR 99"));
        assert_eq!(checks[1].verdict, Verdict::Fail);
        assert!(checks[1].evidence.contains("does not list"));
        assert_eq!(checks[2].verdict, Verdict::Pass);
        // Listed for another harness kind only: a failure.
        let mut other = vec![c("6.x", Verdict::KnownGap)];
        enforce_known_gaps(&mut other, "codex", list, true);
        assert_eq!(other[0].verdict, Verdict::Fail);
        // An unreadable list lists nothing.
        let mut bad = vec![c("6.x", Verdict::KnownGap)];
        enforce_known_gaps(&mut bad, "claude-code", "6.x\tclaude-code\n", true);
        assert_eq!(bad[0].verdict, Verdict::Fail);
        // A list with no code owner lists nothing.
        let mut unowned = vec![c("6.x", Verdict::KnownGap)];
        enforce_known_gaps(&mut unowned, "claude-code", list, false);
        assert_eq!(unowned[0].verdict, Verdict::Fail);
        assert!(unowned[0].evidence.contains("no code owner"));
    }

    #[test]
    fn the_known_gap_list_counts_only_with_a_code_owner() {
        assert!(!known_gaps_code_owned(
            "/contract/ @o\n/schemas/ @o\n/judge/ @o\n/.github/ @o\n"
        ));
        for owned in [
            "/crates/admission/ @o\n",
            "/crates/admission/KNOWN-GAPS @o\n",
            "/crates/ @o\n",
            "* @o\n",
        ] {
            assert!(known_gaps_code_owned(owned), "{owned}");
        }
        // A pattern with no owner, a comment, or a sibling path is not.
        for not in [
            "/crates/admission/\n",
            "# /crates/admission/ @o\n",
            "/crates/admissions/ @o\n",
            "/crates/admission/src/ @o\n",
        ] {
            assert!(!known_gaps_code_owned(not), "{not}");
        }
    }

    #[test]
    fn a_known_gap_never_hides_a_failed_resume_check() {
        let checks = vec![
            c("4.a", Verdict::Pass),
            c("6.x", Verdict::KnownGap),
            c(RESUME_CHECK, Verdict::Fail),
        ];
        assert_eq!(run_verdict(&checks, true), RunVerdict::Refuse);
        let no_resume = vec![c("4.a", Verdict::Pass), c("6.x", Verdict::KnownGap)];
        assert_eq!(run_verdict(&no_resume, true), RunVerdict::KnownGapsOnly);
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
