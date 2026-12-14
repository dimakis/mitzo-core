//! The start-up self-test. The kernel runs it at every start and refuses local
//! sessions unless it passes, because the membership check and `sandbox-exec`
//! are private or deprecated interfaces that a macOS update could change.
//!
//! It exercises, with real gated sessions running `/bin/sh` and `/bin/sleep`:
//!
//! 1. the kernel is not sandboxed;
//! 2. failure handling: a profile the sandbox rejects starts nothing and leaves
//!    nothing;
//! 3. the positive control: a gated session is recognised, with exactly its two
//!    processes;
//! 4. specificity: with a decoy session running, each session's pair matches
//!    only its own processes, and a fresh unused pair matches none;
//! 5. failure handling: a pair with a missing marker reports membership
//!    unknown, never "no members";
//! 6. termination: ending the session quiesces it, its processes are gone, and
//!    the decoy survives until it is ended in turn.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::launch::{ApplyMode, Containment, LaunchRequest, Session, StdioSpec};
use super::sys::self_is_sandboxed;
use crate::host::{Host, RunState};
use crate::journal::FileJournal;
use crate::markers::{MarkerFault, MarkerStore, Which};
use crate::profile::AgentProfile;
use crate::recovery::recover;
use crate::session::SessionId;
use crate::terminate::{CensusError, EndPolicy, ScanMemory, census};

/// Self-test configuration.
#[derive(Clone, Debug)]
pub struct SelfTestConfig {
    /// A private directory for the test's markers, journal and session roots.
    /// It must not be inside a shared temporary directory.
    pub work_dir: PathBuf,
    /// The gate executable.
    pub gate: PathBuf,
    /// How the profile is applied.
    pub mode: ApplyMode,
    /// Termination bounds.
    pub policy: EndPolicy,
}

/// One check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// Name.
    pub name: &'static str,
    /// Passed.
    pub passed: bool,
    /// What was observed.
    pub detail: String,
}

/// Proof that the self-test passed in this process, for one gate and one
/// apply mode. Only [`self_test`] makes one, so holding it shows the test ran
/// and passed; [`Containment::admit`](super::Containment::admit) requires it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfTestProof {
    gate: PathBuf,
    mode: ApplyMode,
}

impl SelfTestProof {
    /// The gate executable the self-test ran.
    pub fn gate(&self) -> &Path {
        &self.gate
    }

    /// How the profile was applied.
    pub fn mode(&self) -> ApplyMode {
        self.mode
    }
}

/// The self-test result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelfTestReport {
    /// Checks in order. A check that could not run because an earlier one failed
    /// is absent.
    pub checks: Vec<Check>,
    proof: Option<SelfTestProof>,
}

impl SelfTestReport {
    /// True when every check ran and passed.
    pub fn passed(&self) -> bool {
        self.checks.len() == CHECKS && self.checks.iter().all(|c| c.passed)
    }

    /// The proof that admits a containment instance, present only when the
    /// test ran and passed.
    pub fn proof(&self) -> Option<&SelfTestProof> {
        self.proof.as_ref().filter(|_| self.passed())
    }

    fn push(&mut self, name: &'static str, passed: bool, detail: String) -> bool {
        self.checks.push(Check {
            name,
            passed,
            detail,
        });
        passed
    }
}

const CHECKS: usize = 7;

fn session_profile(root: &Path, id: &str) -> std::io::Result<AgentProfile> {
    let base = root.join("sessions").join(id);
    let work = base.join("work");
    let tmp = base.join("tmp");
    fs::create_dir_all(&work)?;
    fs::create_dir_all(&tmp)?;
    let base = fs::canonicalize(base)?;
    // The launch adds the journal and marker root to the protected paths, and
    // the setid denials; neither is the caller's to remember.
    Ok(AgentProfile {
        tag: format!("mitzo-selftest-{id}"),
        exec_roots: vec!["/bin".into()],
        read_roots: vec![base.clone()],
        write_roots: vec![base.join("work")],
        session_tmp: base.join("tmp"),
        ..AgentProfile::default()
    })
}

fn request(root: &Path, id: &str) -> std::io::Result<LaunchRequest> {
    let profile = session_profile(root, id)?;
    let cwd = profile.write_roots.first().cloned();
    let mut env = profile.session_env();
    env.push(("PATH".into(), "/bin:/usr/bin".into()));
    Ok(LaunchRequest {
        session: SessionId::new(id).map_err(|e| std::io::Error::other(e.to_string()))?,
        profile,
        argv: vec![
            "/bin/sh".into(),
            "-c".into(),
            "/bin/sleep 120 & exec /bin/sleep 120".into(),
        ],
        env,
        cwd,
        stdio: [StdioSpec::Null, StdioSpec::Null, StdioSpec::Null],
        ready_timeout: Duration::from_secs(5),
    })
}

/// Wait until a session's census shows exactly `n` members.
fn members_of<J: crate::journal::LaunchJournal>(
    c: &Containment<J>,
    s: &Session,
    n: usize,
) -> Result<Vec<(i32, u64)>, String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut last = String::new();
    while Instant::now() < deadline {
        let mut mem = ScanMemory::default();
        match census(c.host(), s.markers(), &mut mem) {
            Ok(cen) if cen.members.len() == n => {
                // Sorted: the census lists members in the system's PID listing
                // order, which is not stable between scans, and the checks
                // below compare sets of members.
                let mut m: Vec<(i32, u64)> =
                    cen.members.iter().map(|m| (m.pid, m.uniqueid)).collect();
                m.sort_unstable();
                return Ok(m);
            }
            Ok(cen) => {
                last = format!(
                    "{} members, {} unsettled",
                    cen.members.len(),
                    cen.unsettled.len()
                )
            }
            Err(e) => last = format!("{e:?}"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(last)
}

/// Run the self-test. Every session it starts is ended before it returns, and
/// a self-test interrupted by a crash is recovered by the next one.
pub fn self_test(cfg: &SelfTestConfig) -> SelfTestReport {
    let mut r = SelfTestReport::default();
    match self_is_sandboxed() {
        Ok(false) => r.push(
            "kernel not sandboxed",
            true,
            "sandbox_check(self) = 0".into(),
        ),
        Ok(true) => {
            return fail(
                r,
                "kernel not sandboxed",
                "the kernel runs inside a sandbox; it cannot apply profiles".into(),
            );
        }
        Err(e) => {
            return fail(
                r,
                "kernel not sandboxed",
                format!("sandbox_check(self) failed: errno {e}"),
            );
        }
    };

    let setup = (|| -> Result<Containment<FileJournal>, String> {
        fs::create_dir_all(&cfg.work_dir).map_err(|e| e.to_string())?;
        let root = fs::canonicalize(&cfg.work_dir).map_err(|e| e.to_string())?;
        let journal = FileJournal::open(root.join("journal")).map_err(|e| e.to_string())?;
        let markers = MarkerStore::open(root.join("markers")).map_err(|e| e.to_string())?;
        let records = vec![fs::canonicalize(root.join("journal")).map_err(|e| e.to_string())?];
        let c = Containment::new(
            journal,
            markers,
            cfg.gate.clone(),
            records,
            cfg.mode,
            cfg.policy.clone(),
        );
        let rec =
            recover(c.host(), c.journal(), c.markers(), c.policy()).map_err(|e| e.to_string())?;
        if !rec.all_quiesced() {
            return Err(format!(
                "an earlier self-test could not be recovered: {rec:?}"
            ));
        }
        let _ = fs::remove_dir_all(root.join("sessions"));
        Ok(c)
    })();
    let c = match setup {
        Ok(c) => c,
        Err(e) => return fail(r, "setup and recovery", e),
    };
    r.push(
        "setup and recovery",
        true,
        "earlier self-test sessions recovered".into(),
    );
    let root = c
        .markers()
        .root()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stamp = format!("{}-{nanos}", std::process::id());

    // Failure handling: a profile the sandbox must reject.
    let rej = (|| -> Result<String, String> {
        let id = SessionId::new(format!("st-reject-{stamp}")).map_err(|e| e.to_string())?;
        let pair = c.markers().create(&id).map_err(|e| e.to_string())?;
        let argv = vec![c"/bin/sleep".into(), c"120".into()];
        match c.launch_text(
            id,
            pair,
            "(version 1)(not-a-rule)".into(),
            argv,
            vec![],
            None,
            [StdioSpec::Null, StdioSpec::Null, StdioSpec::Null],
            Duration::from_secs(5),
        ) {
            Ok(s) => {
                let _ = c.end(s);
                Err("a profile the sandbox must reject was accepted".into())
            }
            Err(e) => match e.cleanup {
                Some(cl) if cl.outcome.is_quiesced() && cl.record_error.is_none() => {
                    Ok(format!("refused: {}", e.failure))
                }
                other => Err(format!("refused, but cleanup did not quiesce: {other:?}")),
            },
        }
    })();
    if !r.push(
        "rejected profile starts nothing",
        rej.is_ok(),
        rej.unwrap_or_else(|e| e),
    ) {
        return r;
    }

    // Positive control.
    let pid = format!("st-pos-{stamp}");
    let p = match request(&root, &pid)
        .map_err(|e| e.to_string())
        .and_then(|q| c.launch_unadmitted(q).map_err(|e| e.to_string()))
    {
        Ok(s) => s,
        Err(e) => return fail(r, "positive control", e),
    };
    let p_members = match members_of(&c, &p, 2) {
        Ok(m) => m,
        Err(e) => {
            let _ = c.end(p);
            return fail(
                r,
                "positive control",
                format!("expected exactly 2 members: {e}"),
            );
        }
    };
    r.push(
        "positive control",
        true,
        format!("gated session recognised at ready; members {p_members:?}"),
    );

    // Specificity, with a decoy session running.
    let did = format!("st-decoy-{stamp}");
    let d = match request(&root, &did)
        .map_err(|e| e.to_string())
        .and_then(|q| c.launch_unadmitted(q).map_err(|e| e.to_string()))
    {
        Ok(s) => s,
        Err(e) => {
            let _ = c.end(p);
            return fail(r, "specificity", format!("decoy launch failed: {e}"));
        }
    };
    let spec = (|| -> Result<String, String> {
        let d_members = members_of(&c, &d, 2)?;
        if d_members.iter().any(|m| p_members.contains(m)) {
            return Err(format!("pairs overlap: {p_members:?} / {d_members:?}"));
        }
        let again = members_of(&c, &p, 2)?;
        if again != p_members {
            return Err(format!(
                "session's own members changed: {p_members:?} -> {again:?}"
            ));
        }
        let fresh_id = SessionId::new(format!("st-fresh-{stamp}")).map_err(|e| e.to_string())?;
        let fresh = c.markers().create(&fresh_id).map_err(|e| e.to_string())?;
        let mut mem = ScanMemory::default();
        let n = census(c.host(), &fresh, &mut mem)
            .map_err(|e| format!("{e:?}"))?
            .members
            .len();
        // Missing-marker handling on the same unused pair.
        fs::remove_file(fresh.allow()).map_err(|e| e.to_string())?;
        let missing = census(c.host(), &fresh, &mut ScanMemory::default());
        let _ = c.markers().remove(&fresh_id);
        if n != 0 {
            return Err(format!("an unused pair matched {n} processes"));
        }
        match missing {
            Err(CensusError::Marker(MarkerFault::Missing(Which::Allow))) => {}
            other => {
                return Err(format!(
                    "a missing marker did not report membership unknown: {other:?}"
                ));
            }
        }
        Ok(format!(
            "decoy {d_members:?} disjoint; unused pair matched 0; missing marker reported unknown"
        ))
    })();
    let spec_ok = spec.is_ok();
    let (spec_detail, missing_detail) = match &spec {
        Ok(s) => (
            s.clone(),
            "census refused with MarkerFault::Missing(Allow)".to_string(),
        ),
        Err(e) => (e.clone(), e.clone()),
    };
    r.push("specificity", spec_ok, spec_detail);
    r.push(
        "missing marker is membership unknown",
        spec_ok,
        missing_detail,
    );
    if !spec_ok {
        let _ = c.end(p);
        let _ = c.end(d);
        return r;
    }

    // Termination; the decoy survives it.
    let host = *c.host();
    let ended = c.end(p);
    let gone = p_members.iter().all(|(pid, u)| !matches!(host.info(*pid), Ok(i) if i.uniqueid == *u && i.state != RunState::Zombie));
    let decoy_alive = members_of(&c, &d, 2).is_ok();
    let d_end = c.end(d);
    let ok = matches!(&ended, Ok(o) if o.is_quiesced())
        && gone
        && decoy_alive
        && matches!(&d_end, Ok(o) if o.is_quiesced());
    r.push(
        "termination",
        ok,
        format!(
            "session quiesced={:?} processes gone={gone} decoy survived={decoy_alive} decoy quiesced={:?}",
            ended.as_ref().map(|o| o.is_quiesced()).map_err(|e| e.error.clone()),
            d_end.as_ref().map(|o| o.is_quiesced()).map_err(|e| e.error.clone()),
        ),
    );
    if r.passed() {
        r.proof = Some(SelfTestProof {
            gate: cfg.gate.clone(),
            mode: cfg.mode,
        });
    }
    r
}

fn fail(mut r: SelfTestReport, name: &'static str, detail: String) -> SelfTestReport {
    r.push(name, false, detail);
    r
}
