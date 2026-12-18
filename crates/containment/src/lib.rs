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
//! | 2 | Record the **intent** (marker paths and identities) | `Intent` | Refused; nothing spawned. Markers kept: if the record is absent recovery removes them as an orphan; if a failed write left it present, recovery needs them to show the session empty | Recovery: stage *intent only*; scan finds nothing; quiesced |
//! | 3 | Spawn the trusted gate inside the profile | – | Session ended, outcome recorded | The gate's go pipe closes; it exits without running anything. Recovery ends anything visible |
//! | 4 | Gate reports **ready** (profile applied) | – | Rejected profile, early exit or timeout: session ended | As 3 |
//! | 5 | **Confirm** the gate is a member: our child, token–identity–check–token bracket | – | Not a member or unidentifiable: session ended | As 3 |
//! | 6 | Record the **registration** (PID, PID version, unique ID) | `Registered` | Session ended | Recovery: stage *registered*; as 3 |
//! | 7 | **Release**: write `G`; the gate execs the program and reports the exec result | `Released` | Exec failure or unrecorded release: session ended | Recovery: stage *released*; the session is ended by membership |
//!
//! Untrusted code runs only after step 7's `G`, so only after membership was
//! confirmed and recorded. The kernel must run unsandboxed: a sandboxed process
//! cannot apply a profile.
//!
//! Before step 1 the launch completes the request's profile with what is never
//! left to the caller: every setuid or setgid executable under the exec roots
//! is denied, and the kernel's records (named when the
//! [`Containment`](macos::Containment) is created; a launch is refused without
//! them) and the marker root are protected. The marker root and kernel records
//! must sit outside every session's read and write roots. The gate binary must
//! sit outside every write root; the session itself reads and executes it,
//! because `sandbox-exec` executes it under the profile. The profile builder
//! refuses a profile that breaks either rule.
//!
//! # Ending a session
//!
//! [`terminate`](terminate::terminate), platform independent:
//!
//! 1. **Census.** Verify the markers; take one snapshot of every PID; for each,
//!    read its identity, check membership, read its identity again. A listed
//!    process is *unsettled* if it vanished, changed identity, failed the check
//!    or could not be inspected, was created after the snapshot (its PID was
//!    reused), or is a zombie not seen as a zombie by the previous scan (it may
//!    have exited after the snapshot, having forked). Verify the markers again.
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
//! A failed or possibly truncated listing is retried until the deadline, and
//! breaks a run of consecutive clean scans. A listed process of the kernel's
//! own user that cannot be inspected or checked makes the scan unclean.
//! Processes of *other* effective users refuse full inspection (`EPERM`); a
//! typical Mac has a couple of hundred. For those, the census reads identity
//! and the effective, real and saved user IDs with the queries any user may
//! make, bracketed around the check like any other. Members run as the
//! kernel's user and cannot change it, because every launch denies executing
//! setuid and setgid programs (a tested rule). So such a process is a
//! non-member unless the membership check itself says it is a member, in which
//! case it cannot be signalled and the scan is unclean. When its check fails,
//! it is counted separately and reported with the outcome only if none of its
//! user IDs is the kernel's; otherwise, or if even those queries fail, the scan
//! is unclean. A member that cannot be signalled prevents quiescence.
//!
//! **Process churn.** A clean scan cannot be produced by a process that forks
//! and exits between snapshot and check: it is listed, then vanishes, which is
//! unsettled. A sufficiently fast fork-and-exit chain can therefore prevent a
//! clean scan indefinitely; the outcome is then a bounded `Unavailable`, never
//! a false quiet. The same holds for churn anywhere on the machine: any
//! process that exits, or starts and takes a listed PID, between the snapshot
//! and its check makes that scan unclean, so a busy machine can push a healthy
//! session to `Unavailable`.
//!
//! **Assumptions** (stated, not proven here): one `proc_listallpids` call is a
//! consistent snapshot; no process *outside* the session continues a stopped
//! member. Two things do continue one: a running member (the profile allows
//! signals within the same sandbox), and the kernel itself, which sends
//! SIGHUP and SIGCONT to the stopped members of a process group orphaned by
//! its leader's death. Step 3 kills the frozen set newest first, so a process
//! dies after its descendants and the second does not happen within it (a CI
//! run showed it: a child died of that SIGHUP before its own kill arrived).
//! So closure of the freeze does not by itself prove that no member ran at
//! its snapshot; the clean, empty scans of step 4 carry the guarantee. A PID reused within one scan is detected by the
//! new process's start time, on the monotonic clock (`mach_absolute_time`, so a
//! wall-clock step cannot disturb it), for processes the kernel may inspect;
//! one whose start time cannot be read is unsettled. For another user's
//! process reuse is still assumed not to happen.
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
//! marker, a rejected profile, and termination. The kernel must refuse local
//! sessions unless it passes, and this crate enforces it too:
//! [`Containment::launch`](macos::Containment::launch) refuses, creating
//! nothing, until the instance is [admitted](macos::Containment::admit) with
//! the [proof](macos::SelfTestProof) of a self-test that passed for its gate
//! and apply mode, and holds an exclusive lock on its marker root. Only
//! [`self_test`](macos::self_test) makes a proof. That lock guards launches
//! only. Opening the journal and recovery happen before admission, so the
//! kernel's own lock on its data directory (step R0, taken before it opens
//! anything) is what excludes a second kernel from them; it, and the kernel's
//! refusal to admit `session.open`, are separate and still required.

pub mod host;
pub mod journal;
pub mod markers;
pub mod ports;
pub mod profile;
pub mod recovery;
pub mod session;
pub mod terminate;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(test)]
mod testutil;
