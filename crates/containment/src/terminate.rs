//! Membership census and session termination.
//!
//! See the crate documentation for the algorithm, its clean-scan condition and
//! its failure outcomes. This module is platform independent: it runs against
//! any [`Host`], which is how it is tested against a simulated process table.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use crate::host::{AuditToken, Host, HostError, Pid, RunState, Signal, Verdict};
use crate::markers::{MarkerFault, MarkerPair};

/// A process the census found to be a member, with the identity it had when
/// checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Member {
    /// PID when checked.
    pub pid: Pid,
    /// Kernel-unique ID of the instance that answered the check.
    pub uniqueid: u64,
    /// State read right after the check.
    pub state: RunState,
}

/// A listed process whose membership the census could not settle. Any of these
/// makes the scan unclean, because the process may have been a running member
/// when the snapshot was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsettled {
    /// Listed, then gone before its check completed.
    Vanished(Pid),
    /// The PID named a different process after the check than before.
    IdentityChanged(Pid),
    /// Exited during, or shortly before, this scan: first seen as a zombie now.
    NewZombie(Pid),
    /// The membership check failed with this OS error, and the process was not
    /// shown to belong to another effective user.
    CheckFailed(Pid, i32),
    /// The process could not be inspected, even with the unprivileged queries.
    InfoFailed(Pid, HostError),
    /// A process the kernel may not inspect (another effective user) answered
    /// the membership check as a member: it cannot be identified or signalled.
    ForeignMember(Pid),
    /// The process now holding a listed PID was created after the snapshot, so
    /// the PID was reused: the listed instance is gone and may have forked.
    StartedAfterSnapshot(Pid),
}

/// One scan of every process for a session's members.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    /// PIDs in the snapshot.
    pub listed: usize,
    /// Members found, with the identity checked.
    pub members: Vec<Member>,
    /// Processes whose membership could not be settled.
    pub unsettled: Vec<Unsettled>,
    /// Zombies already seen as zombies by an earlier scan of the same census
    /// memory: they exited before this scan began and cannot act.
    pub old_zombies: usize,
    /// Processes [`Host::info`] may not inspect (`EPERM`, as a rule another
    /// effective user's) that answered the membership check as non-members,
    /// with their identity bracketed by [`Host::foreign_info`].
    pub foreign: usize,
    /// Processes of another effective user whose membership check failed: all
    /// three of their user IDs, read with [`Host::foreign_info`], differ from
    /// the kernel's. Counted as non-members because a member cannot gain
    /// another user ID: every launch denies setuid and setgid executables. An
    /// uninspectable process whose user IDs do not prove that is
    /// [`Unsettled::CheckFailed`].
    pub foreign_unchecked: usize,
}

impl Census {
    /// True when the scan proves the session had no process at its snapshot:
    /// no members, and nothing unsettled.
    pub fn is_clean_and_empty(&self) -> bool {
        self.members.is_empty() && self.unsettled.is_empty()
    }
}

/// A census that could not be taken at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CensusError {
    /// A marker is missing or not as recorded: membership is unknown.
    Marker(MarkerFault),
    /// Process enumeration failed.
    Enumeration(HostError),
}

/// State carried between scans of one census sequence: zombies already seen.
#[derive(Clone, Debug, Default)]
pub struct ScanMemory {
    zombies: BTreeSet<u64>,
}

/// Scan every process for members of the session named by `markers`.
///
/// The markers are verified before and after the scan, so a scan during which a
/// marker changed is never reported. Each listed process is identified before
/// and after its membership check, and the check counts only when both
/// identities match. A process [`Host::info`] refuses (another effective user)
/// is identified with [`Host::foreign_info`] instead, the same way.
pub fn census<H: Host>(
    host: &H,
    markers: &MarkerPair,
    memory: &mut ScanMemory,
) -> Result<Census, CensusError> {
    markers.verify().map_err(CensusError::Marker)?;
    // Read before the listing: a listed PID whose process started after this
    // was reused after the snapshot.
    let snapshot_at = host.clock();
    let pids = host.list_pids().map_err(CensusError::Enumeration)?;
    let me = host.self_pid();
    let my_uid = host.self_uid();
    let mut out = Census {
        listed: pids.len(),
        ..Census::default()
    };
    let mut zombies_now = BTreeSet::new();
    for pid in pids {
        // PID 0 is the kernel itself; the caller is never a member.
        if pid <= 0 || pid == me {
            continue;
        }
        // A process of another effective user refuses `info`; it is read with
        // the queries any user may make, bracketed the same way.
        let mut inspectable = true;
        let first = match host.info(pid) {
            Err(HostError::Denied(_)) => {
                inspectable = false;
                host.foreign_info(pid)
            }
            other => other,
        };
        let read = |pid| {
            if inspectable {
                host.info(pid)
            } else {
                host.foreign_info(pid)
            }
        };
        let before = match first {
            Ok(i) => i,
            Err(HostError::Gone) => {
                out.unsettled.push(Unsettled::Vanished(pid));
                continue;
            }
            Err(e) => {
                out.unsettled.push(Unsettled::InfoFailed(pid, e));
                continue;
            }
        };
        if before.started.is_some_and(|s| s > snapshot_at) {
            out.unsettled.push(Unsettled::StartedAfterSnapshot(pid));
            continue;
        }
        if before.state == RunState::Zombie {
            zombies_now.insert(before.uniqueid);
            if memory.zombies.contains(&before.uniqueid) {
                out.old_zombies += 1;
            } else {
                out.unsettled.push(Unsettled::NewZombie(pid));
            }
            continue;
        }
        let verdict = host.classify(pid, markers);
        let after = match read(pid) {
            Ok(i) => i,
            Err(HostError::Gone) => {
                out.unsettled.push(Unsettled::Vanished(pid));
                continue;
            }
            Err(e) => {
                out.unsettled.push(Unsettled::InfoFailed(pid, e));
                continue;
            }
        };
        if after.uniqueid != before.uniqueid {
            out.unsettled.push(Unsettled::IdentityChanged(pid));
            continue;
        }
        if after.state == RunState::Zombie {
            zombies_now.insert(after.uniqueid);
            out.unsettled.push(Unsettled::NewZombie(pid));
            continue;
        }
        // Another effective user only when no user ID is the kernel's, read
        // for the instance that was checked (`before`, bracketed above).
        let foreign = !inspectable && before.uids.iter().all(|&u| u != my_uid);
        match verdict {
            Verdict::Member if inspectable => out.members.push(Member {
                pid,
                uniqueid: after.uniqueid,
                state: after.state,
            }),
            // It cannot be identified by audit token or signalled.
            Verdict::Member => out.unsettled.push(Unsettled::ForeignMember(pid)),
            Verdict::NotMember if inspectable => {}
            Verdict::NotMember => out.foreign += 1,
            // A member cannot gain another user ID (setid executables are
            // denied at every launch), so a proven foreign process is not one.
            Verdict::Unknown(_) if foreign => out.foreign_unchecked += 1,
            Verdict::Unknown(e) => out.unsettled.push(Unsettled::CheckFailed(pid, e)),
        }
    }
    memory.zombies = zombies_now;
    markers.verify().map_err(CensusError::Marker)?;
    Ok(out)
}

/// Bounds for [`terminate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndPolicy {
    /// Total time allowed before the session is declared unavailable.
    pub deadline: Duration,
    /// How long to wait for one stopped process to show as stopped.
    pub stop_confirm: Duration,
    /// Pause between scans.
    pub round_pause: Duration,
    /// How many times a member unknown to the frozen set may appear after the
    /// kill before giving up.
    pub max_closure_restarts: u32,
    /// Consecutive clean, empty scans required after the kill (at least 1).
    pub clean_scans_required: u32,
    /// Time allowed for the kill-on-sight escalation after stage 1 fails;
    /// zero disables it.
    pub sweep_deadline: Duration,
}

impl Default for EndPolicy {
    fn default() -> Self {
        Self {
            deadline: Duration::from_secs(10),
            stop_confirm: Duration::from_millis(250),
            round_pause: Duration::from_millis(5),
            max_closure_restarts: 16,
            clean_scans_required: 2,
            sweep_deadline: Duration::from_secs(10),
        }
    }
}

/// The phase termination was in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Stopping members until one scan finds every member already stopped.
    Freeze,
    /// Members killed; waiting for a clean, empty scan.
    Confirm,
}

/// The last thing that kept a round from settling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obstacle {
    /// The process list could not be read.
    Enumeration(HostError),
    /// The scan had this many unsettled processes; the first is given.
    Unsettled(usize, Unsettled),
    /// A member could not be identified or signalled.
    Inaccessible(Pid, HostError),
    /// A member did not show as stopped in time.
    NotStopped(Pid),
    /// A member changed identity while being identified.
    Unstable(Pid),
    /// After the kill, a member appeared that had never been frozen.
    ClosureViolated(Pid),
    /// A frozen member could not be killed.
    KillFailed(Pid, HostError),
}

/// Why a session could not be shown quiesced. The session stays unavailable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnavailableReason {
    /// A marker is missing or not as recorded: membership is unknown.
    Marker(MarkerFault),
    /// The deadline passed in this phase; the last obstacle is given.
    Deadline(Phase, Option<Obstacle>),
    /// Members kept appearing after the kill.
    ClosureRestarts(u32),
}

/// Evidence that a session has no processes left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quiesced {
    /// Scans taken.
    pub rounds: u32,
    /// Members killed, each through its audit token.
    pub killed: Vec<AuditToken>,
    /// PIDs listed by the final, clean scan.
    pub final_listed: usize,
    /// Of those, processes of another effective user: checked non-members, and
    /// those whose check failed (see [`Census::foreign_unchecked`]).
    pub final_foreign: (usize, usize),
    /// Time taken.
    pub elapsed: Duration,
    /// Set when stage 1 failed and the kill-on-sight escalation ended it.
    pub sweep: Option<SweepStats>,
}

/// A failed termination: the session must stay unavailable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unavailable {
    /// Why.
    pub reason: UnavailableReason,
    /// Scans taken.
    pub rounds: u32,
    /// Members seen by the last successful scan.
    pub remaining: Vec<Member>,
    /// Members killed before giving up.
    pub killed: Vec<AuditToken>,
    /// Time taken by stage 1.
    pub elapsed: Duration,
    /// What the kill-on-sight escalation did, if it ran.
    pub sweep: Option<SweepStats>,
}

/// Result of ending a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndOutcome {
    /// A clean scan found no member: `session.quiesced` may be recorded.
    Quiesced(Quiesced),
    /// Quiescence was not shown within the policy's bounds.
    Unavailable(Unavailable),
}

impl EndOutcome {
    /// True for [`EndOutcome::Quiesced`].
    pub fn is_quiesced(&self) -> bool {
        matches!(self, Self::Quiesced(_))
    }
}

enum Identify {
    Ok(AuditToken),
    Unstable,
    Host(HostError),
}

/// Identity-safe membership: the audit token, identity and membership are read
/// for the same instance, in the order token, identity, check, token, identity.
/// Equal tokens mean the PID still names the instance that was checked.
fn identify<H: Host>(host: &H, m: &Member, markers: &MarkerPair) -> Identify {
    let t1 = match host.token(m.pid) {
        Ok(t) => t,
        Err(HostError::Gone) => return Identify::Unstable,
        Err(e) => return Identify::Host(e),
    };
    let same = |host: &H| matches!(host.info(m.pid), Ok(i) if i.uniqueid == m.uniqueid);
    if !same(host) || host.classify(m.pid, markers) != Verdict::Member {
        return Identify::Unstable;
    }
    match host.token(m.pid) {
        Ok(t2) if t2 == t1 && t1.pid() == m.pid && same(host) => Identify::Ok(t1),
        Ok(_) | Err(HostError::Gone) => Identify::Unstable,
        Err(e) => Identify::Host(e),
    }
}

enum StopWait {
    Stopped,
    Exited,
    Timeout,
}

fn wait_stopped<H: Host>(host: &H, m: &Member, limit: Duration) -> StopWait {
    let start = Instant::now();
    loop {
        match host.info(m.pid) {
            Ok(i) if i.uniqueid != m.uniqueid => return StopWait::Exited,
            Ok(i) if i.state == RunState::Stopped => return StopWait::Stopped,
            Ok(i) if i.state == RunState::Zombie => return StopWait::Exited,
            Err(HostError::Gone) => return StopWait::Exited,
            _ => {}
        }
        if start.elapsed() >= limit {
            return StopWait::Timeout;
        }
        host.pause(Duration::from_millis(1));
    }
}

/// What the kill-on-sight escalation did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SweepStats {
    /// Listings taken.
    pub rounds: u32,
    /// Members killed through their audit tokens.
    pub killed: usize,
    /// True when three consecutive listings showed no member and nothing in
    /// doubt; quiescence still needs the clean scans that follow.
    pub emptied: bool,
    /// Time taken.
    pub elapsed: Duration,
}

/// End every process of the session named by `markers`.
///
/// `own_child` is the session's root when it is the caller's child, so that it
/// is reaped.
///
/// Stage 1 freezes members until closure, kills the frozen set, and confirms
/// with clean scans, within `policy.deadline`. If it runs out of time or closure
/// keeps failing (a fork-and-exit chain, for example), stage 2 escalates for up
/// to `policy.sweep_deadline`: every member is killed through its audit token
/// the moment it is listed, with non-members remembered so each listing checks
/// only new processes. If that empties the session, the usual consecutive
/// clean, empty scans are still required: a clean, empty scan proves that no
/// member existed at its snapshot, so none can exist after it.
///
/// Returns [`EndOutcome::Quiesced`] only on those clean scans; otherwise
/// [`EndOutcome::Unavailable`], and the caller must keep the session unavailable
/// and escalate to its owner with the session and its markers.
pub fn terminate<H: Host>(
    host: &H,
    markers: &MarkerPair,
    own_child: Option<Pid>,
    policy: &EndPolicy,
) -> EndOutcome {
    let first = freeze_and_kill(host, markers, own_child, policy);
    let EndOutcome::Unavailable(mut u) = first else {
        return first;
    };
    if policy.sweep_deadline.is_zero()
        || !matches!(
            u.reason,
            UnavailableReason::Deadline(..) | UnavailableReason::ClosureRestarts(_)
        )
    {
        return EndOutcome::Unavailable(u);
    }
    let start = Instant::now();
    let stats = match kill_on_sight(host, markers, own_child, policy.sweep_deadline) {
        Ok(s) => s,
        Err(f) => {
            u.reason = UnavailableReason::Marker(f);
            return EndOutcome::Unavailable(u);
        }
    };
    u.sweep = Some(stats);
    if !stats.emptied {
        return EndOutcome::Unavailable(u);
    }
    // Confirm with consecutive clean, empty scans.
    let mut memory = ScanMemory::default();
    let mut streak = 0u32;
    let confirm_deadline = Instant::now() + policy.deadline.min(Duration::from_secs(5));
    while Instant::now() < confirm_deadline {
        if let Some(c) = own_child {
            host.reap_child(c);
        }
        match census(host, markers, &mut memory) {
            Ok(scan) if scan.is_clean_and_empty() => {
                streak += 1;
                if streak >= policy.clean_scans_required.max(1) {
                    return EndOutcome::Quiesced(Quiesced {
                        rounds: u.rounds + stats.rounds,
                        killed: u.killed,
                        final_listed: scan.listed,
                        final_foreign: (scan.foreign, scan.foreign_unchecked),
                        elapsed: u.elapsed + start.elapsed(),
                        sweep: Some(stats),
                    });
                }
            }
            Ok(_) | Err(CensusError::Enumeration(_)) => streak = 0,
            Err(CensusError::Marker(f)) => {
                u.reason = UnavailableReason::Marker(f);
                return EndOutcome::Unavailable(u);
            }
        }
        host.pause(policy.round_pause);
    }
    EndOutcome::Unavailable(u)
}

/// Stage 2: kill every member the moment it is listed. Non-members are
/// remembered by kernel-unique ID, so each listing checks only new processes.
fn kill_on_sight<H: Host>(
    host: &H,
    markers: &MarkerPair,
    own_child: Option<Pid>,
    limit: Duration,
) -> Result<SweepStats, MarkerFault> {
    let start = Instant::now();
    let me = host.self_pid();
    let mut non_members: BTreeSet<u64> = BTreeSet::new();
    let (mut rounds, mut killed, mut quiet) = (0u32, 0usize, 0u32);
    while start.elapsed() < limit {
        markers.verify()?;
        rounds += 1;
        if let Some(c) = own_child {
            host.reap_child(c);
        }
        let Ok(pids) = host.list_pids() else {
            quiet = 0;
            continue;
        };
        let (mut seen, mut doubt) = (0usize, false);
        for pid in pids {
            if pid <= 0 || pid == me {
                continue;
            }
            let i = match host.info(pid) {
                Ok(i) => i,
                // Another effective user (see the census).
                Err(HostError::Denied(_)) => continue,
                Err(_) => {
                    doubt = true;
                    continue;
                }
            };
            if i.state == RunState::Zombie || non_members.contains(&i.uniqueid) {
                continue;
            }
            let same = |host: &H| matches!(host.info(pid), Ok(j) if j.uniqueid == i.uniqueid);
            match host.classify(pid, markers) {
                Verdict::Member => {
                    seen += 1;
                    // Token taken after the check, then identity confirmed: the
                    // token names the instance that answered.
                    if let Ok(t) = host.token(pid)
                        && same(host)
                        && host.signal(&t, Signal::Kill).is_ok()
                    {
                        killed += 1;
                    }
                }
                Verdict::NotMember if same(host) => {
                    non_members.insert(i.uniqueid);
                }
                Verdict::NotMember | Verdict::Unknown(_) => doubt = true,
            }
        }
        if seen == 0 && !doubt {
            quiet += 1;
            if quiet >= 3 {
                return Ok(SweepStats {
                    rounds,
                    killed,
                    emptied: true,
                    elapsed: start.elapsed(),
                });
            }
        } else {
            quiet = 0;
        }
    }
    Ok(SweepStats {
        rounds,
        killed,
        emptied: false,
        elapsed: start.elapsed(),
    })
}

/// Stage 1 of [`terminate`]: freeze until closure, kill, confirm.
fn freeze_and_kill<H: Host>(
    host: &H,
    markers: &MarkerPair,
    own_child: Option<Pid>,
    policy: &EndPolicy,
) -> EndOutcome {
    let start = Instant::now();
    let mut memory = ScanMemory::default();
    // Frozen members, keyed by kernel-unique ID: confirmed stopped, with the
    // audit token used to stop them.
    let mut frozen: BTreeMap<u64, AuditToken> = BTreeMap::new();
    let mut killed: Vec<AuditToken> = Vec::new();
    let mut phase = Phase::Freeze;
    let mut restarts = 0u32;
    let mut rounds = 0u32;
    let mut obstacle: Option<Obstacle> = None;
    let mut remaining: Vec<Member> = Vec::new();
    let mut clean_streak = 0u32;

    // Giving up still kills every frozen member: each was identified by audit
    // token while membership was provable, so the signal cannot reach anything
    // else. The session is not reported quiesced.
    let unavailable = |reason,
                       rounds,
                       remaining: Vec<Member>,
                       mut killed: Vec<AuditToken>,
                       frozen: &BTreeMap<u64, AuditToken>| {
        // Newest first, as at closure.
        for tok in frozen.values().rev() {
            if host.signal(tok, Signal::Kill).is_ok() && !killed.contains(tok) {
                killed.push(*tok);
            }
        }
        EndOutcome::Unavailable(Unavailable {
            reason,
            rounds,
            remaining,
            killed,
            elapsed: start.elapsed(),
            sweep: None,
        })
    };

    loop {
        if let Some(c) = own_child {
            host.reap_child(c);
        }
        if start.elapsed() >= policy.deadline {
            return unavailable(
                UnavailableReason::Deadline(phase, obstacle),
                rounds,
                remaining,
                killed,
                &frozen,
            );
        }
        rounds += 1;
        let scan = match census(host, markers, &mut memory) {
            Ok(c) => c,
            Err(CensusError::Marker(f)) => {
                return unavailable(
                    UnavailableReason::Marker(f),
                    rounds,
                    remaining,
                    killed,
                    &frozen,
                );
            }
            Err(CensusError::Enumeration(e)) => {
                // Clean scans must be consecutive: a failed listing between
                // two of them breaks the streak.
                clean_streak = 0;
                obstacle = Some(Obstacle::Enumeration(e));
                host.pause(policy.round_pause);
                continue;
            }
        };
        remaining.clone_from(&scan.members);
        if let Some(first) = scan.unsettled.first() {
            obstacle = Some(Obstacle::Unsettled(scan.unsettled.len(), *first));
        }

        match phase {
            Phase::Freeze => {
                // The round settles only if every member in this snapshot was
                // already frozen, and stopped, before the snapshot was taken.
                let mut settled = scan.unsettled.is_empty();
                for m in &scan.members {
                    if frozen.contains_key(&m.uniqueid) && m.state == RunState::Stopped {
                        continue;
                    }
                    settled = false;
                    let tok = match identify(host, m, markers) {
                        Identify::Ok(t) => t,
                        Identify::Unstable => {
                            obstacle = Some(Obstacle::Unstable(m.pid));
                            continue;
                        }
                        Identify::Host(e) => {
                            obstacle = Some(Obstacle::Inaccessible(m.pid, e));
                            continue;
                        }
                    };
                    match host.signal(&tok, Signal::Stop) {
                        Ok(()) => match wait_stopped(host, m, policy.stop_confirm) {
                            StopWait::Stopped => {
                                frozen.insert(m.uniqueid, tok);
                            }
                            StopWait::Exited => {}
                            StopWait::Timeout => obstacle = Some(Obstacle::NotStopped(m.pid)),
                        },
                        Err(HostError::Gone) => {}
                        Err(e) => obstacle = Some(Obstacle::Inaccessible(m.pid, e)),
                    }
                }
                if settled {
                    // Closure: no member was running at the snapshot, so none
                    // can have been created since. Kill the frozen set,
                    // newest first (unique IDs grow with creation), so that a
                    // process dies after its descendants. Killing a process
                    // group's leader while other members are stopped orphans
                    // the group, and the kernel then sends those members
                    // SIGHUP and SIGCONT: it would resume frozen members
                    // between our kills.
                    let mut failed = None;
                    for tok in frozen.values().rev() {
                        match host.signal(tok, Signal::Kill) {
                            Ok(()) => killed.push(*tok),
                            Err(HostError::Gone) => {}
                            Err(e) => failed = Some(Obstacle::KillFailed(tok.pid(), e)),
                        }
                    }
                    if failed.is_some() {
                        obstacle = failed;
                    }
                    phase = Phase::Confirm;
                }
            }
            Phase::Confirm => {
                clean_streak = if scan.is_clean_and_empty() {
                    clean_streak + 1
                } else {
                    0
                };
                if clean_streak >= policy.clean_scans_required.max(1) {
                    return EndOutcome::Quiesced(Quiesced {
                        rounds,
                        killed,
                        final_listed: scan.listed,
                        final_foreign: (scan.foreign, scan.foreign_unchecked),
                        elapsed: start.elapsed(),
                        sweep: None,
                    });
                }
                if let Some(m) = scan
                    .members
                    .iter()
                    .find(|m| !frozen.contains_key(&m.uniqueid))
                {
                    restarts += 1;
                    obstacle = Some(Obstacle::ClosureViolated(m.pid));
                    if restarts > policy.max_closure_restarts {
                        return unavailable(
                            UnavailableReason::ClosureRestarts(restarts),
                            rounds,
                            remaining,
                            killed,
                            &frozen,
                        );
                    }
                    phase = Phase::Freeze;
                } else {
                    // Frozen members still visible are dying; repeat the kill.
                    for m in &scan.members {
                        if let Some(tok) = frozen.get(&m.uniqueid) {
                            match host.signal(tok, Signal::Kill) {
                                Ok(()) | Err(HostError::Gone) => {}
                                Err(e) => obstacle = Some(Obstacle::KillFailed(m.pid, e)),
                            }
                        }
                    }
                }
            }
        }
        host.pause(policy.round_pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Behaviour, FakeHost, TempDir, test_markers};

    fn fast() -> EndPolicy {
        EndPolicy {
            deadline: Duration::from_millis(400),
            stop_confirm: Duration::from_millis(5),
            round_pause: Duration::ZERO,
            max_closure_restarts: 16,
            clean_scans_required: 2,
            sweep_deadline: Duration::from_millis(200),
        }
    }

    fn setup() -> (TempDir, MarkerPair) {
        test_markers("term")
    }

    #[test]
    fn no_members_quiesces_after_two_clean_scans() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        h.spawn_outsider(Behaviour::Idle);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Quiesced(q) => {
                // One settled freeze scan, then two clean confirming scans.
                assert_eq!(q.rounds, 3);
                assert!(q.killed.is_empty());
            }
            other => panic!("{other:?}"),
        }
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn frozen_members_are_killed_newest_first() {
        // A parent killed before its stopped children orphans their process
        // group, and the kernel then continues them (SIGHUP, SIGCONT); so
        // descendants, created later, are killed first.
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let r = h.spawn_member(Behaviour::Idle);
        let c = h.fork_from(r, Behaviour::Idle);
        h.fork_from(c, Behaviour::Idle);
        let out = terminate(&h, &m, None, &fast());
        assert!(out.is_quiesced(), "{out:?}");
        let order = h.kill_order();
        assert_eq!(order.len(), 3, "{order:?}");
        let mut newest_first = order.clone();
        newest_first.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(order, newest_first);
    }

    #[test]
    fn idle_tree_is_killed_and_outsiders_survive() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let o = h.spawn_outsider(Behaviour::Idle);
        let r = h.spawn_member(Behaviour::Idle);
        h.fork_from(r, Behaviour::Idle);
        h.fork_from(r, Behaviour::Idle);
        let out = terminate(&h, &m, None, &fast());
        assert!(out.is_quiesced(), "{out:?}");
        assert_eq!(h.live_members(), 0);
        assert!(h.is_alive(o));
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn forking_members_and_in_flight_forks_are_contained() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        h.set_async_stop(true);
        let r = h.spawn_member(Behaviour::Fork { remaining: 40 });
        h.fork_from(r, Behaviour::Fork { remaining: 40 });
        h.spawn_outsider(Behaviour::Churn);
        let out = terminate(&h, &m, None, &fast());
        assert!(out.is_quiesced(), "{out:?}");
        assert_eq!(h.live_members(), 0);
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn pid_reuse_never_signals_an_outsider() {
        let (_t, m) = setup();
        // A tiny PID space forces reuse while members die and outsiders churn.
        let h = FakeHost::new(24);
        h.set_async_stop(true);
        h.spawn_outsider(Behaviour::Churn);
        h.spawn_outsider(Behaviour::Churn);
        let r = h.spawn_member(Behaviour::Fork { remaining: 6 });
        h.fork_from(r, Behaviour::ExitAfter(2));
        let out = terminate(&h, &m, None, &fast());
        assert!(out.is_quiesced(), "{out:?}");
        assert_eq!(h.live_members(), 0);
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn fork_exit_chain_is_never_reported_quiesced_while_alive() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        h.spawn_member(Behaviour::Chain);
        let out = terminate(&h, &m, None, &fast());
        match out {
            EndOutcome::Quiesced(_) => assert_eq!(h.live_members(), 0, "false quiet"),
            EndOutcome::Unavailable(u) => {
                assert!(matches!(u.reason, UnavailableReason::Deadline(..)), "{u:?}");
            }
        }
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn transient_enumeration_failure_is_retried() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        h.spawn_member(Behaviour::Idle);
        h.fail_listings(3);
        assert!(terminate(&h, &m, None, &fast()).is_quiesced());
    }

    #[test]
    fn persistent_enumeration_failure_is_bounded() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        h.spawn_member(Behaviour::Idle);
        h.fail_listings(u32::MAX);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Unavailable(u) => assert!(matches!(
                u.reason,
                UnavailableReason::Deadline(Phase::Freeze, Some(Obstacle::Enumeration(_)))
            )),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unknown_membership_blocks_quiescence() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let o = h.spawn_outsider(Behaviour::Idle);
        h.fail_check(o);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Unavailable(u) => assert!(matches!(
                u.reason,
                UnavailableReason::Deadline(
                    _,
                    Some(Obstacle::Unsettled(_, Unsettled::CheckFailed(..)))
                )
            )),
            other => panic!("{other:?}"),
        }
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn inaccessible_member_blocks_quiescence() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let r = h.spawn_member(Behaviour::Idle);
        h.deny_token(r);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Unavailable(u) => {
                assert!(matches!(
                    u.reason,
                    UnavailableReason::Deadline(Phase::Freeze, Some(Obstacle::Inaccessible(..)))
                ));
                assert_eq!(u.remaining.len(), 1);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unstoppable_member_blocks_stage_one() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let r = h.spawn_member(Behaviour::Idle);
        h.ignore_stop(r);
        let p = EndPolicy {
            sweep_deadline: Duration::ZERO,
            ..fast()
        };
        match terminate(&h, &m, None, &p) {
            EndOutcome::Unavailable(u) => {
                assert!(matches!(
                    u.reason,
                    UnavailableReason::Deadline(Phase::Freeze, Some(Obstacle::NotStopped(_)))
                ));
                assert_eq!(u.sweep, None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn kill_on_sight_ends_what_stage_one_could_not_freeze() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let r = h.spawn_member(Behaviour::Idle);
        h.ignore_stop(r);
        let o = h.spawn_outsider(Behaviour::Idle);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Quiesced(q) => {
                let s = q.sweep.expect("escalation ran");
                assert!(s.emptied && s.killed >= 1, "{s:?}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(h.live_members(), 0);
        assert!(h.is_alive(o));
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn kill_on_sight_cannot_end_an_inaccessible_member() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let r = h.spawn_member(Behaviour::Idle);
        h.deny_token(r);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Unavailable(u) => {
                let s = u.sweep.expect("escalation ran");
                assert!(!s.emptied && s.killed == 0, "{s:?}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn marker_removed_during_termination_is_membership_unknown() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        h.spawn_member(Behaviour::Idle);
        h.remove_on_listing(m.deny().to_path_buf(), 2);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Unavailable(u) => assert!(matches!(u.reason, UnavailableReason::Marker(_))),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn uninspectable_other_user_processes_are_counted_not_blocking() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let a = h.spawn_outsider(Behaviour::Idle);
        let b = h.spawn_outsider(Behaviour::Idle);
        h.make_foreign(a);
        h.make_foreign(b);
        h.fail_check(b);
        h.spawn_member(Behaviour::Idle);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Quiesced(q) => assert_eq!(q.final_foreign, (1, 1)),
            other => panic!("{other:?}"),
        }
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn uninspectable_process_not_proven_foreign_blocks_quiescence() {
        // `info` is refused, but the real user ID is the kernel's: a failed
        // check is not excused as "another user".
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let o = h.spawn_outsider(Behaviour::Idle);
        h.make_uninspectable(o, [0, 501, 0]);
        h.fail_check(o);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Unavailable(u) => assert!(
                matches!(
                    u.reason,
                    UnavailableReason::Deadline(
                        _,
                        Some(Obstacle::Unsettled(_, Unsettled::CheckFailed(..)))
                    )
                ),
                "{u:?}"
            ),
            other => panic!("{other:?}"),
        }
        h.assert_no_outsider_signalled();
    }

    #[test]
    fn uninspectable_process_with_unreadable_user_blocks_quiescence() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let o = h.spawn_outsider(Behaviour::Idle);
        h.make_foreign(o);
        h.fail_foreign_info(o);
        let mut mem = ScanMemory::default();
        let c = census(&h, &m, &mut mem).unwrap();
        assert!(
            matches!(c.unsettled[..], [Unsettled::InfoFailed(p, _)] if p == o),
            "{c:?}"
        );
        assert_eq!((c.foreign, c.foreign_unchecked), (0, 0));
    }

    #[test]
    fn a_failed_listing_breaks_the_clean_streak() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        // Listing 1 settles the freeze, 2 is the first clean confirming scan,
        // 3 fails. Without the reset, listing 4 would quiesce on two
        // non-consecutive clean scans.
        h.fail_listing_number(3);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Quiesced(q) => assert_eq!(q.rounds, 5),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn pid_reused_within_a_scan_is_unsettled() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let r = h.spawn_member(Behaviour::Idle);
        // The member exits right after the snapshot and an outsider takes its
        // PID: without the start time, that PID would check as a non-member.
        h.replace_after_next_listing(r);
        let mut mem = ScanMemory::default();
        let c = census(&h, &m, &mut mem).unwrap();
        assert_eq!(c.unsettled, vec![Unsettled::StartedAfterSnapshot(r)]);
        assert!(c.members.is_empty());
        // The next scan lists the outsider from its own snapshot: clean.
        assert!(census(&h, &m, &mut mem).unwrap().is_clean_and_empty());
    }

    #[test]
    fn an_uninspectable_member_blocks_quiescence() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let r = h.spawn_member(Behaviour::Idle);
        h.make_foreign(r);
        match terminate(&h, &m, None, &fast()) {
            EndOutcome::Unavailable(u) => assert!(matches!(
                u.reason,
                UnavailableReason::Deadline(
                    _,
                    Some(Obstacle::Unsettled(_, Unsettled::ForeignMember(_)))
                )
            )),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn census_brackets_identity_and_flags_new_zombies() {
        let (_t, m) = setup();
        let h = FakeHost::new(1000);
        let z = h.spawn_member(Behaviour::Idle);
        h.make_zombie(z);
        let mut mem = ScanMemory::default();
        let c1 = census(&h, &m, &mut mem).unwrap();
        assert_eq!(c1.unsettled, vec![Unsettled::NewZombie(z)]);
        let c2 = census(&h, &m, &mut mem).unwrap();
        assert!(c2.is_clean_and_empty());
        assert_eq!(c2.old_zombies, 1);
    }
}
