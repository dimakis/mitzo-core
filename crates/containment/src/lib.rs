//! Per-session process containment for the Mitzo kernel (macOS, no root).
//!
//! A session's processes are everything its first process starts, however it
//! detaches (double fork, `setsid`, `nohup`, a cleared environment,
//! responsibility disclaim). This crate starts that first process so that
//! membership is provable, ends every member, and says *quiesced* only when a
//! clean scan proves no member is left. Anything it cannot prove is reported as
//! a bounded failure that leaves the session unavailable.
//!
//! # Membership
//!
//! Each session runs under its own Seatbelt profile ([`profile`]). The profile
//! names a [marker pair](markers): two random, existing, read-only sibling
//! files outside every session root. It allows reading one and denies reading
//! the other. A process is a **member** when the (private) `sandbox_check` call
//! says it is sandboxed, may read the allow marker, and may not read the deny
//! marker. A profile cannot be removed, and every descendant inherits it.
//!
//! `sandbox_check` answers "deny" for a path that does not exist, and, for a PID
//! with no process, answers like a sandboxed non-member. Therefore:
//!
//! - both markers are verified (exist, regular, read-only, same device and
//!   inode as recorded) before and after every scan; a failed verification is
//!   *membership unknown*, never "no members";
//! - every check is bracketed by identity reads, and only counts when the same
//!   process instance answered.
//!
//! # The gated launch: the only launch sequence
//!
//! [`Containment::launch`](macos::Containment::launch) (macOS). Each step runs
//! only after the previous one; each durable step's record is synced before the
//! next step. "Crash" means the kernel dies right after the step.
//!
//! | # | Step | Durable record | Failure in the step | Crash after it |
//! |---|---|---|---|---|
//! | 1 | Create the marker pair | marker files | Launch refused; nothing exists | Orphan marker directory; recovery removes it (nothing was spawned) |
//! | 2 | Record the **intent** (marker paths and identities) | `Intent` | Markers removed; refused | Recovery: stage *intent only*; scan finds nothing; quiesced |
//! | 3 | Spawn the trusted gate inside the profile | – | Session ended, outcome recorded | The gate's go pipe closes; it exits without running anything. Recovery ends anything visible |
//! | 4 | Gate reports **ready** (profile applied) | – | Rejected profile, early exit or timeout: session ended | As 3 |
//! | 5 | **Confirm** the gate is a member: our child, token–identity–check–token bracket | – | Not a member or unidentifiable: session ended | As 3 |
//! | 6 | Record the **registration** (PID, PID version, unique ID) | `Registered` | Session ended | Recovery: stage *registered*; as 3 |
//! | 7 | **Release**: write `G`; the gate execs the program and reports the exec result | `Released` | Exec failure or unrecorded release: session ended | Recovery: stage *released*; the session is ended by membership |
//!
//! Untrusted code runs only after step 7's `G`, so only after membership was
//! confirmed and recorded. The kernel must run unsandboxed: a sandboxed process
//! cannot apply a profile. The gate binary, marker root and kernel records must
//! sit outside every session's read and write roots; the profile builder
//! refuses a profile that exposes them.
//!
//! # Ending a session
//!
//! [`terminate`](terminate::terminate), platform independent:
//!
//! 1. **Census.** Verify the markers; take one snapshot of every PID; for each,
//!    read its identity, check membership, read its identity again. A listed
//!    process is *unsettled* if it vanished, changed identity, failed the check
//!    or could not be inspected, or is a zombie not seen as a zombie by the
//!    previous scan (it may have exited after the snapshot, having forked).
//!    Verify the markers again.
//! 2. **Freeze.** For every member not already frozen: obtain its audit token,
//!    confirm identity and membership on that instance (token, identity, check,
//!    token, identity), send `SIGSTOP` through the token, and wait until it shows
//!    as stopped. Repeat the census. The freeze **closes** when one census has
//!    nothing unsettled and every member it lists was frozen and stopped
//!    *before* that census began: at its snapshot no member could run, so none
//!    can have been created since.
//! 3. **Kill** every frozen member through its audit token (`SIGKILL`). A
//!    token cannot reach a later process that reused the PID.
//! 4. **Confirm.** Repeat the census until it is **clean**: no member and
//!    nothing unsettled, with the markers verified around it, for
//!    [`EndPolicy::clean_scans_required`](terminate::EndPolicy) consecutive scans
//!    (default 2). A member that was never frozen restarts the freeze (bounded
//!    by `max_closure_restarts`). Only then is the outcome
//!    [`Quiesced`](terminate::EndOutcome::Quiesced).
//!
//! 5. **Escalation.** If steps 2 to 4 run out of time, or closure keeps
//!    failing, every member is killed through its audit token the moment it is
//!    listed, for up to `sweep_deadline`, remembering non-members so each listing
//!    checks only new processes. If that empties the session, step 4's clean
//!    scans are still required. A clean, empty scan is itself the proof: no
//!    member existed at its snapshot, so none can exist after it. The freeze
//!    exists to reach that state, not to prove it.
//!
//! **Bounded failure.** Both stages have deadlines. On a marker fault, or when
//! escalation also fails, it returns
//! [`Unavailable`](terminate::EndOutcome::Unavailable) with the reason, the
//! last obstacle (enumeration failure, unsettled process, inaccessible member,
//! a member that would not stop, a closure violation) and what escalation did.
//! Frozen members are killed before returning. The session stays unavailable,
//! its markers stay, and recovery retries it. *Unavailable is not a safe end
//! state* when members may still be running: the kernel must tell the owner,
//! naming the session and its marker directory, so that a person can act.
//!
//! **Inaccessible processes and enumeration failures** never count as absent.
//! A failed or possibly truncated listing is retried until the deadline. A
//! listed process of the kernel's own user that cannot be inspected or checked
//! makes the scan unclean. Processes of *other* effective users refuse
//! inspection (`EPERM`); a typical Mac has a couple of hundred. Members run as
//! the kernel's user and cannot change it, because the profile denies executing
//! setuid and setgid programs (a tested rule). So such a process is a
//! non-member unless the membership check itself says it is a member, in which
//! case it cannot be signalled and the scan is unclean. Other-user processes
//! whose check also fails are counted separately and reported with the outcome.
//! A member that cannot be signalled prevents quiescence.
//!
//! **Process churn.** A clean scan cannot be produced by a process that forks
//! and exits between snapshot and check: it is listed, then vanishes, which is
//! unsettled. A sufficiently fast fork-and-exit chain can therefore prevent a
//! clean scan indefinitely; the outcome is then a bounded `Unavailable`, never
//! a false quiet.
//!
//! **Assumptions** (stated, not proven here): one `proc_listallpids` call is a
//! consistent snapshot; no process outside the session continues a stopped
//! member; a PID is not reused within one scan's few milliseconds.
//!
//! # Recovery
//!
//! [`recover`](recovery::recover) runs after a restart, before any launch. It
//! ends every session with a durable intent and no recorded quiescence, by
//! membership, whether or not a process was ever registered, and removes marker
//! directories that no intent names.
//!
//! # Start-up self-test
//!
//! [`self_test`](macos::self_test) (macOS) runs at every kernel start: the
//! positive control, specificity with a decoy and an unused pair, a missing
//! marker, a rejected profile, and termination. The kernel refuses local
//! sessions unless it passes.

pub mod host;
pub mod journal;
pub mod markers;
pub mod profile;
pub mod recovery;
pub mod session;
pub mod terminate;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(test)]
mod testutil;
