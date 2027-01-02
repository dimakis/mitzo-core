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
    /// Nothing that ran refused the manifest, but the run left out checks an
    /// admission needs (`--suites` or `--only` narrowed it), so it is not
    /// admission evidence. `missing` counts the required checks that did not
    /// run.
    Partial { missing: usize },
    /// Not admitted, and nothing unexpected: every required check ran and
    /// held except those that showed a known gap ([`Verdict::KnownGap`]).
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

/// Whether `codeowners` gives the known-gap list an owner. As on GitHub, the
/// last rule whose pattern matches the list decides: a rule for the file
/// itself, a directory above it, or every file. It owns the list only if it
/// names an owner; a matching rule with none leaves the list unowned, even
/// after an earlier rule that owned it. Only an owned list counts; otherwise
/// any pull request could add a line and turn its own failure into a known
/// gap with no owner review.
pub fn known_gaps_code_owned(codeowners: &str) -> bool {
    let mut owned = false;
    for line in codeowners.lines() {
        let mut f = line.split_whitespace();
        let Some(pattern) = f.next() else { continue };
        if pattern.starts_with('#') {
            continue;
        }
        let matches = pattern == "*"
            || pattern == KNOWN_GAPS_PATH
            || (pattern.ends_with('/') && KNOWN_GAPS_PATH.starts_with(pattern));
        if matches {
            // An inline comment is not an owner.
            owned = f.next().is_some_and(|owner| !owner.starts_with('#'));
        }
    }
    owned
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

/// The ID of the check behind the `interrupt_stops_tools` capability. It
/// runs only where the descriptor claims the capability. Otherwise it is
/// reported not applicable, and the kernel stops the instance to cancel a
/// turn with a native tool running.
pub const CANCEL_CHECK: &str = "4.cancel.stops-running-tool";

/// The ID of the check behind the `reports_compaction` capability. A
/// harness whose descriptor turns compaction off reports it not applicable,
/// and its sessions run into the model's context limit instead.
pub const COMPACTION_CHECK: &str = "5.compaction";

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

/// The IDs of the checks behind the `sub_agents` capability start so: a
/// sub-agent's start at the gate, and its own calls.
pub const SUB_AGENT_CHECKS: [&str; 2] = ["4.gate.sub-agent.", "4.sub-agent."];

/// The IDs of the checks behind the `steer` capability start so.
pub const STEER_CHECKS: &str = "4.steer.";

/// Whether a not-applicable check is for a capability the descriptor turns
/// off, which admission accepts. Every other not-applicable check refuses.
fn turned_off(c: &Check, caps: &Capabilities) -> bool {
    c.verdict == Verdict::NotApplicable
        && ((c.id == CANCEL_CHECK && !caps.interrupt_stops_tools)
            || (c.id == COMPACTION_CHECK && !caps.reports_compaction)
            || (SUB_AGENT_CHECKS.iter().any(|p| c.id.starts_with(p)) && !caps.sub_agents)
            || (c.id.starts_with(STEER_CHECKS) && !caps.steer))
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
    let other_fail = checks.iter().any(|c| {
        c.id != RESUME_CHECK && c.verdict != Verdict::KnownGap && !holds(c, &basis.capabilities)
    });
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

fn lines(out: &mut String, checks: &[Check]) {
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
}

/// The measurements as text, to follow the report: each says whether what its
/// title claims holds, and none is part of the verdict above it.
pub fn render_measurements(measured: &[Check]) -> String {
    let mut out = "\nMeasurements (no part of the verdict):\n\n".to_string();
    lines(&mut out, measured);
    out
}

/// The report as text: a header, one line per check, the verdict.
pub fn render(header: &[(String, String)], checks: &[Check], verdict: &RunVerdict) -> String {
    let mut out = String::new();
    for (k, v) in header {
        let _ = writeln!(out, "{k}: {v}");
    }
    let _ = writeln!(out);
    lines(&mut out, checks);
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
            RunVerdict::Admit => "ADMIT".to_string(),
            RunVerdict::AdmitWithoutSteering => "ADMIT ONLY WITH STEERING OFF".to_string(),
            RunVerdict::Refuse => "REFUSE".to_string(),
            RunVerdict::Partial { missing } => format!(
                "PARTIAL, NOT ADMITTED ({missing} required checks did not run; a narrowed run is not admission evidence)"
            ),
            RunVerdict::KnownGapsOnly =>
                "NOT ADMITTED: KNOWN GAPS ONLY (each failed as expected; nothing else did)"
                    .to_string(),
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
    fn sub_agent_and_steer_checks_are_waived_only_where_the_capability_is_off() {
        let caps = |sub_agents, steer| Capabilities {
            sub_agents,
            steer,
            ..Capabilities::default()
        };
        let sub = [
            "4.gate.sub-agent.allow",
            "4.gate.sub-agent.kill",
            "4.sub-agent.inner-call",
        ];
        let steer = ["4.steer.during-tool", "4.steer.interrupt-lists-queued"];
        // Every check named so in the plan is one of these capabilities'.
        let harness = crate::claude::ClaudeCode::new(format!("sha256:{}", "0".repeat(64)));
        let planned = crate::required_checks(&harness.unwrap());
        for id in sub.iter().chain(&steer) {
            assert!(planned.iter().any(|p| p == id), "{id}");
        }
        for (ids, off, on) in [
            (&sub[..], caps(false, true), caps(true, false)),
            (&steer[..], caps(true, false), caps(false, true)),
        ] {
            for id in ids {
                let na = c(id, Verdict::NotApplicable);
                assert!(holds(&na, &off), "{id}");
                assert!(!holds(&na, &on), "{id}");
                // Off or not, a check that ran and failed still refuses.
                assert!(!holds(&c(id, Verdict::Fail), &off), "{id}");
            }
        }
        for id in ["4.gate.shell.allow", RESUME_CHECK] {
            let na = c(id, Verdict::NotApplicable);
            assert!(!holds(&na, &caps(false, false)), "{id}");
        }
    }

    #[test]
    fn measurements_are_listed_with_no_verdict_of_their_own() {
        let text = render_measurements(&[c("measure.x", Verdict::Fail)]);
        assert!(text.contains("no part of the verdict"), "{text}");
        assert!(text.contains("FAIL       measure.x"), "{text}");
        assert!(!text.contains("VERDICT"), "{text}");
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
    fn the_compaction_check_is_waived_only_where_compaction_is_off() {
        let checks = vec![
            c(COMPACTION_CHECK, Verdict::NotApplicable),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        let with = |reports_compaction| Basis {
            capabilities: Capabilities {
                reports_compaction,
                ..Capabilities::default()
            },
            ..basis(&[COMPACTION_CHECK, RESUME_CHECK], false)
        };
        // Off in the descriptor: not in the way.
        assert_eq!(run_verdict(&checks, &with(false)), RunVerdict::Admit);
        // Claimed: the harness must show a session that compacts.
        assert_eq!(run_verdict(&checks, &with(true)), RunVerdict::Refuse);
        let failed = vec![
            c(COMPACTION_CHECK, Verdict::Fail),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        assert_eq!(run_verdict(&failed, &with(false)), RunVerdict::Refuse);
    }

    #[test]
    fn the_shipped_known_gap_list_parses_and_names_real_kinds() {
        // It may be empty: then no check may report a known gap.
        let list = parse_known_gaps(KNOWN_GAPS).unwrap();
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
        // The repository's own rules give the list an owner (#52); losing
        // that rule would silently turn every listed known gap into a FAIL.
        assert!(known_gaps_code_owned(CODEOWNERS));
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
            "/crates/admission/ # @o\n",
        ] {
            assert!(!known_gaps_code_owned(not), "{not}");
        }
    }

    #[test]
    fn the_last_matching_code_owner_rule_decides() {
        // GitHub's rule: the last matching pattern wins, and one with no
        // owner leaves the file unowned.
        assert!(!known_gaps_code_owned(
            "/crates/admission/ @o\n/crates/admission/KNOWN-GAPS\n"
        ));
        assert!(!known_gaps_code_owned("* @o\n/crates/\n"));
        // A later owned rule takes it back; a later rule for another path
        // changes nothing.
        assert!(known_gaps_code_owned(
            "/crates/admission/KNOWN-GAPS\n/crates/ @o\n"
        ));
        assert!(known_gaps_code_owned(
            "/crates/admission/ @o\n/crates/admission/src/\n"
        ));
    }

    #[test]
    fn a_known_gap_never_hides_a_failed_resume_check() {
        let checks = vec![
            c("4.a", Verdict::Pass),
            c("6.x", Verdict::KnownGap),
            c(RESUME_CHECK, Verdict::Fail),
        ];
        let b = basis(&["4.a", "6.x", RESUME_CHECK], false);
        assert_eq!(run_verdict(&checks, &b), RunVerdict::Refuse);
        // A plan with no resume check to hide.
        let no_resume = vec![c("4.a", Verdict::Pass), c("6.x", Verdict::KnownGap)];
        let b = basis(&["4.a", "6.x"], false);
        assert_eq!(run_verdict(&no_resume, &b), RunVerdict::KnownGapsOnly);
    }

    #[test]
    fn a_narrowed_run_with_a_known_gap_is_partial() {
        // `--only 6.x`: the known gap is all that ran, so the run is not
        // evidence of anything else holding.
        let b = basis(&["4.a", "6.x", RESUME_CHECK], false);
        let only = vec![c("6.x", Verdict::KnownGap)];
        assert_eq!(run_verdict(&only, &b), RunVerdict::Partial { missing: 2 });
        // A failure that ran still refuses.
        let failed = vec![c("4.a", Verdict::Fail), c("6.x", Verdict::KnownGap)];
        assert_eq!(run_verdict(&failed, &b), RunVerdict::Refuse);
    }

    #[test]
    fn a_known_gap_is_never_admission_and_never_hides_a_failure() {
        let gap = vec![
            c("4.a", Verdict::Pass),
            c("6.x", Verdict::KnownGap),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        let b = basis(&["4.a", "6.x", RESUME_CHECK], false);
        assert_eq!(run_verdict(&gap, &b), RunVerdict::KnownGapsOnly);
        let gap_and_fail = vec![
            c("4.a", Verdict::Fail),
            c("6.x", Verdict::KnownGap),
            c(RESUME_CHECK, Verdict::Pass),
        ];
        assert_eq!(run_verdict(&gap_and_fail, &b), RunVerdict::Refuse);
        let dev = Basis {
            under_profile: false,
            ..b.clone()
        };
        assert_eq!(run_verdict(&gap, &dev), RunVerdict::NotAdmissionEvidence);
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
