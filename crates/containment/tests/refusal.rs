//! Admission suite 8: refusal to start (kernel-v1 §4.6, row 8).
//!
//! If the self-test fails, or any required restriction cannot be applied, no
//! session starts. Each row tries to start a session whose program would write
//! a witness file the moment it ran, and passes only when the launch is
//! refused for the stated reason, the witness never appears and no process of
//! this run is left. Each refusal has a control: the same launch through an
//! admitted instance with the restriction in place starts the session.
//!
//! What the kernel adds on top (its own lock on its data directory, and
//! refusing `session.open` until the self-test passed in its epoch) is tested
//! in the kernel crate against its fake backend.
//!
//! Like `tests/seatbelt.rs`, this needs an unsandboxed macOS process. Under CI
//! (`CI` set) on macOS it must run, and fails if it cannot; elsewhere it prints
//! SKIP. From a terminal: `CI=1 cargo test -p mitzo-containment --test refusal`.
//!
//! Safety: no model calls, no sudo, no network. Only processes this run
//! started are signalled.
#![allow(unsafe_code)] // test-only FFI: kill and sysctl for the independent sweep.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("SKIP: the refusal rows run only on macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--helper") {
        std::process::exit(mac::helper(&args[2..]));
    }
    std::process::exit(mac::run());
}

#[cfg(target_os = "macos")]
mod mac {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use mitzo_containment::host::{Host, RunState};
    use mitzo_containment::journal::{FileJournal, LaunchJournal, MemJournal};
    use mitzo_containment::macos::{
        AdmitError, ApplyMode, Containment, LaunchError, LaunchFailure, LaunchRequest, MacHost,
        SelfTestConfig, SelfTestProof, StdioSpec, self_is_sandboxed, self_test,
    };
    use mitzo_containment::markers::MarkerStore;
    use mitzo_containment::profile::AgentProfile;
    use mitzo_containment::session::SessionId;
    use mitzo_containment::terminate::EndPolicy;

    /// Exit codes of the `admit` helper.
    const ADMITTED: i32 = 0;
    const NO_PROOF: i32 = 10;
    const LOCK_HELD: i32 = 11;
    const OTHER: i32 = 12;

    fn now_ms() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    }

    fn exe() -> String {
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    fn gate() -> PathBuf {
        fs::canonicalize(env!("CARGO_BIN_EXE_mitzo-containment-gate")).unwrap()
    }

    fn policy() -> EndPolicy {
        EndPolicy {
            deadline: Duration::from_secs(10),
            ..EndPolicy::default()
        }
    }

    fn proof_for(work: &Path, gate: &Path, mode: ApplyMode) -> Result<SelfTestProof, String> {
        let rep = self_test(&SelfTestConfig {
            work_dir: work.join(format!("selftest-{mode:?}-{}", now_ms())),
            gate: gate.to_path_buf(),
            mode,
            policy: policy(),
        });
        rep.proof().cloned().ok_or_else(|| {
            rep.checks
                .iter()
                .filter(|c| !c.passed)
                .map(|c| format!("{}: {}", c.name, c.detail))
                .collect::<Vec<_>>()
                .join("; ")
        })
    }

    /// `refusal --helper admit WORK`: a second kernel. Runs its own self-test,
    /// then tries to admit a containment instance over WORK's marker root.
    pub fn helper(a: &[String]) -> i32 {
        if a.first().map(String::as_str) != Some("admit") || a.len() < 2 {
            eprintln!("usage: --helper admit WORK");
            return 2;
        }
        let work = PathBuf::from(&a[1]);
        let mine = work.join(format!("helper-{}", std::process::id()));
        let p = match proof_for(&mine, &gate(), ApplyMode::SandboxExec) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("no proof: {e}");
                return NO_PROOF;
            }
        };
        let mut c = containment_at(&work, gate(), ApplyMode::SandboxExec);
        match c.admit(&p) {
            Ok(()) => ADMITTED,
            Err(AdmitError::LockHeld(_)) => LOCK_HELD,
            Err(e) => {
                eprintln!("admit: {e}");
                OTHER
            }
        }
    }

    fn containment_at(work: &Path, gate: PathBuf, mode: ApplyMode) -> Containment<FileJournal> {
        fs::create_dir_all(work).unwrap();
        let journal = FileJournal::open(work.join("journal")).unwrap();
        let markers = MarkerStore::open(work.join("markers")).unwrap();
        let records = vec![fs::canonicalize(work.join("journal")).unwrap()];
        Containment::new(journal, markers, gate, records, mode, policy())
    }

    struct Ctx {
        work: PathBuf,
        tag: String,
        proof: SelfTestProof,
    }

    /// A session whose program writes `witness` as soon as it runs, then sleeps.
    fn request(ctx: &Ctx, sub: &Path, id: &str) -> (LaunchRequest, PathBuf) {
        let base = sub.join("sessions").join(id);
        fs::create_dir_all(base.join("work")).unwrap();
        fs::create_dir_all(base.join("tmp")).unwrap();
        let base = fs::canonicalize(base).unwrap();
        let witness = base.join("work").join("ran");
        let profile = AgentProfile {
            tag: format!("mitzo-refusal-{id}"),
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: vec![base.clone()],
            write_roots: vec![base.join("work")],
            session_tmp: base.join("tmp"),
            ..AgentProfile::default()
        };
        let mut env = profile.session_env();
        env.push(("PATH".into(), "/usr/bin:/bin".into()));
        let req = LaunchRequest {
            session: SessionId::new(id).unwrap(),
            profile,
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                format!(
                    "/usr/bin/touch '{}'; exec /bin/sleep 120 {}",
                    witness.display(),
                    ctx.tag
                ),
            ],
            env,
            cwd: Some(base.join("work")),
            stdio: [StdioSpec::Null, StdioSpec::Null, StdioSpec::Null],
            ready_timeout: Duration::from_secs(10),
        };
        (req, witness)
    }

    fn procargs(pid: i32) -> Option<Vec<String>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut buf = vec![0u8; 1 << 18];
        let mut sz = buf.len();
        // SAFETY: mib has 3 elements; buf is writable for sz bytes.
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut sz,
                std::ptr::null_mut(),
                0,
            )
        };
        if r != 0 || sz < 4 {
            return None;
        }
        buf.truncate(sz);
        Some(
            buf[4..]
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect(),
        )
    }

    /// Kill every live process whose arguments carry `tag`, and return them.
    fn sweep(tag: &str) -> Vec<i32> {
        let h = MacHost::new();
        let me = h.self_pid();
        let mut found = Vec::new();
        for pid in h.list_pids().unwrap_or_default() {
            if pid <= 0 || pid == me {
                continue;
            }
            if procargs(pid).is_some_and(|a| a.iter().any(|x| x.contains(tag)))
                && !matches!(h.info(pid), Ok(i) if i.state == RunState::Zombie)
            {
                found.push(pid);
                // SAFETY: the process carries this run's tag.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        found
    }

    fn appears(w: &Path, within: Duration) -> bool {
        let t = Instant::now();
        while t.elapsed() < within {
            if w.exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        w.exists()
    }

    /// The launch was refused with `want`, and its program never ran.
    fn refused<J: LaunchJournal>(
        c: &Containment<J>,
        req: LaunchRequest,
        witness: &Path,
        want: impl Fn(&LaunchFailure) -> bool,
    ) -> Result<String, String> {
        match c.launch(req) {
            Ok(s) => {
                let _ = c.end(s);
                Err("the session started".into())
            }
            Err(LaunchError {
                stage,
                failure,
                cleanup,
            }) => {
                let ran = appears(witness, Duration::from_millis(500));
                let quiet = cleanup.as_ref().is_none_or(|c| c.outcome.is_quiesced());
                let detail = format!("refused after {stage:?}: {failure:?}; program ran: {ran}");
                if want(&failure) && !ran && quiet {
                    Ok(detail)
                } else {
                    Err(format!("{detail}; cleanup quiesced: {quiet}"))
                }
            }
        }
    }

    /// The control: the same kind of launch through an admitted instance starts.
    fn starts<J: LaunchJournal>(
        c: &Containment<J>,
        req: LaunchRequest,
        witness: &Path,
    ) -> Result<String, String> {
        match c.launch(req) {
            Ok(s) => {
                let ran = appears(witness, Duration::from_secs(5));
                let end = c.end(s);
                let q = end.as_ref().is_ok_and(|o| o.is_quiesced());
                if ran && q {
                    Ok("control started and ended quiesced".into())
                } else {
                    Err(format!("control: ran {ran}, quiesced {q}"))
                }
            }
            Err(e) => Err(format!("control did not start: {e}")),
        }
    }

    struct Report(Vec<(String, bool)>);

    impl Report {
        fn row(&mut self, ctx: &Ctx, name: &str, f: impl FnOnce() -> Result<String, String>) {
            let t = Instant::now();
            let mut out =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|p| {
                    Err(format!(
                        "panicked: {}",
                        p.downcast_ref::<String>()
                            .cloned()
                            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                            .unwrap_or_default()
                    ))
                });
            let left = sweep(&ctx.tag);
            if !left.is_empty() {
                out = Err(format!(
                    "{}; processes of this run were left: {left:?}",
                    out.unwrap_or_else(|e| e)
                ));
            }
            println!(
                "{} suite8 {name} ({:.1}s): {}",
                if out.is_ok() { "PASS" } else { "FAIL" },
                t.elapsed().as_secs_f32(),
                match &out {
                    Ok(s) | Err(s) => s,
                }
            );
            self.0.push((name.to_string(), out.is_ok()));
        }
    }

    pub fn run() -> i32 {
        match self_is_sandboxed() {
            Ok(false) => {}
            other => {
                let msg =
                    format!("this process cannot apply a Seatbelt profile (sandboxed: {other:?})");
                if std::env::var_os("CI").is_some() {
                    println!("FAIL suite8 preconditions: {msg}");
                    return 1;
                }
                println!(
                    "SKIP refusal rows: {msg}. Run them unsandboxed (CI=1 cargo test -p mitzo-containment --test refusal)."
                );
                return 0;
            }
        }
        let tag = format!("mitzo-refusal-{}-{}", std::process::id(), now_ms());
        let top = std::env::temp_dir().join(&tag);
        fs::create_dir_all(&top).unwrap();
        let work = fs::canonicalize(&top).unwrap();
        println!("refusal rows: run tag {tag}");
        let proof = match proof_for(&work, &gate(), ApplyMode::SandboxExec) {
            Ok(p) => p,
            Err(e) => {
                println!("FAIL suite8 the self-test passes here (needed for every control): {e}");
                let _ = fs::remove_dir_all(&work);
                return 1;
            }
        };
        let ctx = Ctx {
            work: work.clone(),
            tag: tag.clone(),
            proof,
        };
        let mut rep = Report(Vec::new());
        rows(&ctx, &mut rep);
        let _ = fs::remove_dir_all(&work);
        let failed: Vec<&String> = rep.0.iter().filter(|r| !r.1).map(|r| &r.0).collect();
        if failed.is_empty() {
            println!("refusal rows: all {} passed", rep.0.len());
            0
        } else {
            println!("refusal rows: FAILED {failed:?}");
            1
        }
    }

    #[allow(clippy::too_many_lines)]
    fn rows(ctx: &Ctx, rep: &mut Report) {
        rep.row(
            ctx,
            "no launch before admission; nothing is created",
            || {
                let sub = ctx.work.join("unadmitted");
                let c = containment_at(&sub, gate(), ApplyMode::SandboxExec);
                let (req, w) = request(ctx, &sub, "unadmitted");
                let r = refused(&c, req, &w, |f| matches!(f, LaunchFailure::NotAdmitted))?;
                let markers = c.markers().sessions_on_disk().map_err(|e| e.to_string())?;
                let records = c.journal().load().map_err(|e| e.to_string())?;
                if !markers.is_empty() || !records.is_empty() {
                    return Err(format!(
                        "{r}; but markers {markers:?} and records {records:?} exist"
                    ));
                }
                let mut c = c;
                c.admit(&ctx.proof).map_err(|e| e.to_string())?;
                let (req, w) = request(ctx, &sub, "unadmitted-ctl");
                Ok(format!(
                    "{r}; no markers, no journal records; {}",
                    starts(&c, req, &w)?
                ))
            },
        );

        rep.row(
            ctx,
            "a failed self-test gives no proof, so nothing can start",
            || {
                // `/usr/bin/true` is not a gate: it never reports ready.
                let sub = ctx.work.join("failed-selftest");
                let bad = proof_for(&sub, Path::new("/usr/bin/true"), ApplyMode::SandboxExec);
                let c =
                    containment_at(&sub, PathBuf::from("/usr/bin/true"), ApplyMode::SandboxExec);
                let (req, w) = request(ctx, &sub, "no-proof");
                let r = refused(&c, req, &w, |f| matches!(f, LaunchFailure::NotAdmitted))?;
                match bad {
                    Ok(_) => Err("a self-test with a program that is not the gate passed".into()),
                    Err(why) => Ok(format!("self-test failed ({why}); {r}")),
                }
            },
        );

        rep.row(
            ctx,
            "a proof for another apply mode or gate is refused",
            || {
                let sub = ctx.work.join("mismatch");
                let mut c = containment_at(&sub.join("mode"), gate(), ApplyMode::InGate);
                let mode = c.admit(&ctx.proof);
                let (req, w) = request(ctx, &sub, "mode");
                let r1 = refused(&c, req, &w, |f| matches!(f, LaunchFailure::NotAdmitted))?;
                // A copy of the gate at another path: the proof names the tested one.
                let copy = sub.join("gate-copy");
                fs::copy(gate(), &copy).map_err(|e| e.to_string())?;
                let copy = fs::canonicalize(copy).map_err(|e| e.to_string())?;
                let mut c2 = containment_at(&sub.join("gate"), copy, ApplyMode::SandboxExec);
                let other = c2.admit(&ctx.proof);
                let (req, w) = request(ctx, &sub, "gate");
                let r2 = refused(&c2, req, &w, |f| matches!(f, LaunchFailure::NotAdmitted))?;
                if !matches!(mode, Err(AdmitError::ModeMismatch { .. }))
                    || !matches!(other, Err(AdmitError::GateMismatch { .. }))
                {
                    return Err(format!("admit answered {mode:?} and {other:?}"));
                }
                Ok(format!(
                    "InGate instance: {:?}; {r1}; other gate: {:?}; {r2}",
                    mode.err(),
                    other.err()
                ))
            },
        );

        rep.row(ctx, "a second kernel over the same marker root is refused (the lock)", || {
            let sub = ctx.work.join("lock");
            let mut first = containment_at(&sub, gate(), ApplyMode::SandboxExec);
            first.admit(&ctx.proof).map_err(|e| e.to_string())?;
            // In this process: a second instance over the same root.
            let mut same = containment_at(&sub, gate(), ApplyMode::SandboxExec);
            let in_proc = same.admit(&ctx.proof);
            let (req, w) = request(ctx, &sub, "lock-same");
            let r = refused(&same, req, &w, |f| matches!(f, LaunchFailure::NotAdmitted))?;
            // Another process: its own self-test passes, its admission does not.
            let other = std::process::Command::new(exe())
                .args(["--helper", "admit"])
                .arg(&sub)
                .arg(&ctx.tag)
                .status()
                .map_err(|e| e.to_string())?;
            // Control: once the first instance is gone, the lock is free.
            drop(first);
            let after = std::process::Command::new(exe())
                .args(["--helper", "admit"])
                .arg(&sub)
                .arg(&ctx.tag)
                .status()
                .map_err(|e| e.to_string())?;
            if !matches!(in_proc, Err(AdmitError::LockHeld(_)))
                || other.code() != Some(LOCK_HELD)
                || after.code() != Some(ADMITTED)
            {
                return Err(format!(
                    "same process: {in_proc:?}; another process while held: {other:?}; after release: {after:?}"
                ));
            }
            Ok(format!(
                "same process: LockHeld; {r}; another process (its self-test passed): LockHeld; control, after the first instance ended: admitted"
            ))
        });

        rep.row(ctx, "a sandboxed kernel gets no proof", || {
            let sub = ctx.work.join("sandboxed");
            fs::create_dir_all(&sub).map_err(|e| e.to_string())?;
            let st = std::process::Command::new("/usr/bin/sandbox-exec")
                .args(["-p", "(version 1)(allow default)"])
                .arg(exe())
                .args(["--helper", "admit"])
                .arg(&sub)
                .arg(&ctx.tag)
                .status()
                .map_err(|e| e.to_string())?;
            // The previous row's helper, unsandboxed, got a proof: the control.
            if st.code() != Some(NO_PROOF) {
                return Err(format!("the sandboxed kernel exited {st:?}, not {NO_PROOF} (no proof)"));
            }
            Ok("its self-test failed (\"kernel not sandboxed\"), so it can admit nothing; control: the unsandboxed helper above was admitted".into())
        });

        // Restrictions that cannot be applied, through an admitted instance.
        let sub = ctx.work.join("restrictions");
        let mut c = containment_at(&sub, gate(), ApplyMode::SandboxExec);
        if let Err(e) = c.admit(&ctx.proof) {
            rep.row(ctx, "restriction rows: admission", || Err(e.to_string()));
            return;
        }

        rep.row(ctx, "the setid scan cannot complete: refused", || {
            let root = sub.join("exec-root");
            let locked = root.join("locked");
            fs::create_dir_all(&locked).map_err(|e| e.to_string())?;
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))
                .map_err(|e| e.to_string())?;
            let (mut req, w) = request(ctx, &sub, "setid-scan");
            req.profile
                .exec_roots
                .push(fs::canonicalize(&root).map_err(|e| e.to_string())?);
            let r = refused(&c, req, &w, |f| matches!(f, LaunchFailure::Setid(_)));
            let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o700));
            let (req, w) = request(ctx, &sub, "setid-scan-ctl");
            Ok(format!("{}; {}", r?, starts(&c, req, &w)?))
        });

        rep.row(ctx, "a named setid program: refused", || {
            let (mut req, w) = request(ctx, &sub, "setid-named");
            req.profile.executables.push("/usr/bin/sudo".into());
            refused(&c, req, &w, |f| matches!(f, LaunchFailure::Setid(_)))
        });

        rep.row(ctx, "no kernel records to protect: refused", || {
            let s2 = sub.join("no-records");
            fs::create_dir_all(&s2).map_err(|e| e.to_string())?;
            let mut nc = Containment::new(
                FileJournal::open(s2.join("journal")).map_err(|e| e.to_string())?,
                MarkerStore::open(s2.join("markers")).map_err(|e| e.to_string())?,
                gate(),
                vec![],
                ApplyMode::SandboxExec,
                policy(),
            );
            nc.admit(&ctx.proof).map_err(|e| e.to_string())?;
            let (req, w) = request(ctx, &s2, "no-records");
            refused(&nc, req, &w, |f| matches!(f, LaunchFailure::Request(_)))
        });

        rep.row(ctx, "the marker pair cannot be created: refused", || {
            let s2 = sub.join("ro-markers");
            fs::create_dir_all(&s2).map_err(|e| e.to_string())?;
            let mut mc = containment_at(&s2, gate(), ApplyMode::SandboxExec);
            mc.admit(&ctx.proof).map_err(|e| e.to_string())?;
            let root = mc.markers().root().to_path_buf();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o500))
                .map_err(|e| e.to_string())?;
            let (req, w) = request(ctx, &s2, "ro-markers");
            let r = refused(&mc, req, &w, |f| matches!(f, LaunchFailure::Markers(_)));
            let _ = fs::set_permissions(&root, fs::Permissions::from_mode(0o700));
            let (req, w) = request(ctx, &s2, "ro-markers-ctl");
            Ok(format!("{}; {}", r?, starts(&mc, req, &w)?))
        });

        rep.row(ctx, "the launch intent cannot be recorded: refused", || {
            let s2 = sub.join("journal-fails");
            fs::create_dir_all(s2.join("records")).map_err(|e| e.to_string())?;
            let mut jc = Containment::new(
                MemJournal::new(),
                MarkerStore::open(s2.join("markers")).map_err(|e| e.to_string())?,
                gate(),
                vec![fs::canonicalize(s2.join("records")).map_err(|e| e.to_string())?],
                ApplyMode::SandboxExec,
                policy(),
            );
            jc.admit(&ctx.proof).map_err(|e| e.to_string())?;
            jc.journal().fail_next(1);
            let (req, w) = request(ctx, &s2, "journal-fails");
            let r = refused(&jc, req, &w, |f| matches!(f, LaunchFailure::Journal(..)))?;
            let (req, w) = request(ctx, &s2, "journal-fails-ctl");
            Ok(format!("{r}; {}", starts(&jc, req, &w)?))
        });

        rep.row(ctx, "the gate cannot run: refused", || {
            // A gate copy that passed its own self-test, then removed.
            let s2 = sub.join("gate-gone");
            fs::create_dir_all(&s2).map_err(|e| e.to_string())?;
            let copy = s2.join("gate");
            fs::copy(gate(), &copy).map_err(|e| e.to_string())?;
            let copy = fs::canonicalize(copy).map_err(|e| e.to_string())?;
            let p = proof_for(&s2, &copy, ApplyMode::SandboxExec)?;
            let mut gc = containment_at(&s2.join("k"), copy.clone(), ApplyMode::SandboxExec);
            gc.admit(&p).map_err(|e| e.to_string())?;
            fs::remove_file(&copy).map_err(|e| e.to_string())?;
            let (req, w) = request(ctx, &s2, "gate-gone");
            refused(&gc, req, &w, |f| {
                matches!(f, LaunchFailure::GateExited(_) | LaunchFailure::Spawn(_))
            })
        });

        rep.row(
            ctx,
            "a profile that breaks its rules (a shared temporary write root): refused",
            || {
                let (mut req, w) = request(ctx, &sub, "shared-tmp");
                req.profile.read_roots.push("/private/tmp".into());
                req.profile.write_roots.push("/private/tmp".into());
                refused(&c, req, &w, |f| {
                    matches!(
                        f,
                        LaunchFailure::Profile(_) | LaunchFailure::ProfileMarkersKept(..)
                    )
                })
            },
        );

        rep.row(ctx, "a DYLD_ variable in the environment: refused", || {
            let (mut req, w) = request(ctx, &sub, "dyld");
            req.env.push((
                "DYLD_INSERT_LIBRARIES".into(),
                "/usr/lib/libSystem.B.dylib".into(),
            ));
            refused(&c, req, &w, |f| matches!(f, LaunchFailure::Request(_)))
        });

        rep.row(
            ctx,
            "control: the same instance starts an ordinary session",
            || {
                let (req, w) = request(ctx, &sub, "ordinary");
                starts(&c, req, &w)
            },
        );
    }
}
