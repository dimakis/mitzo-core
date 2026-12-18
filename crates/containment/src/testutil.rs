//! Test support: temporary directories and a simulated process table.
//!
//! [`FakeHost`] models processes that act concurrently with the algorithm: every
//! listing, membership check and pause advances the simulation by one tick, in
//! which each running process takes one step of its [`Behaviour`]. Stops and
//! kills can be delivered late (`set_async_stop`), so a process can complete a
//! fork after it was signalled. A small PID space forces PID reuse.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crate::host::{AuditToken, Host, HostError, Pid, ProcInfo, RunState, Signal, Verdict};
use crate::markers::{MarkerPair, MarkerStore};
use crate::session::SessionId;

/// A temporary directory removed on drop.
#[derive(Debug)]
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "mitzo-containment-unit-{}-{}-{tag}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(std::fs::canonicalize(&p).unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fresh marker pair in a temporary directory.
pub fn test_markers(tag: &str) -> (TempDir, MarkerPair) {
    let t = TempDir::new(tag);
    let store = MarkerStore::open(t.path().join("markers")).unwrap();
    let pair = store.create(&SessionId::new("s").unwrap()).unwrap();
    (t, pair)
}

/// What a simulated process does on each tick while running.
#[derive(Clone, Copy, Debug)]
pub enum Behaviour {
    /// Nothing.
    Idle,
    /// Fork an idle child per tick until `remaining` reaches zero.
    Fork { remaining: u32 },
    /// Fork a child with the same behaviour, then exit: a moving target.
    Chain,
    /// Exit after this many ticks.
    ExitAfter(u32),
    /// Every few ticks, fork a short-lived child (background system churn).
    Churn,
}

#[derive(Clone, Debug)]
struct FProc {
    uniqueid: u64,
    ppid: Pid,
    member: bool,
    state: RunState,
    behaviour: Behaviour,
    pending_stop: bool,
    pending_kill: bool,
    zombie_age: u32,
    persistent_zombie: bool,
    uids: [u32; 3],
    /// Tick at creation: the simulated start time.
    started: u64,
}

#[derive(Debug, Default)]
struct State {
    procs: BTreeMap<Pid, FProc>,
    next_pid: Pid,
    max_pid: Pid,
    next_unique: u64,
    tick: u64,
    async_stop: bool,
    fail_listings: u32,
    fail_check: BTreeSet<u64>,
    deny_token: BTreeSet<u64>,
    ignore_stop: BTreeSet<u64>,
    foreign: BTreeSet<u64>,
    fail_foreign_info: BTreeSet<u64>,
    outsider_signals: Vec<(Pid, Signal)>,
    /// The unique IDs of the processes sent SIGKILL, in order.
    kills: Vec<u64>,
    remove_on_listing: Option<(PathBuf, u32)>,
    replace_after_listing: Option<Pid>,
    fail_listing_number: Option<u32>,
    listings: u32,
}

impl State {
    fn alloc_pid(&mut self) -> Option<Pid> {
        for _ in 0..self.max_pid {
            let p = self.next_pid;
            self.next_pid = if self.next_pid >= self.max_pid {
                2
            } else {
                self.next_pid + 1
            };
            if !self.procs.contains_key(&p) {
                return Some(p);
            }
        }
        None
    }

    fn add(&mut self, ppid: Pid, member: bool, behaviour: Behaviour) -> Option<Pid> {
        let pid = self.alloc_pid()?;
        self.next_unique += 1;
        let p = FProc {
            uniqueid: self.next_unique,
            ppid,
            member,
            state: RunState::Running,
            behaviour,
            pending_stop: false,
            pending_kill: false,
            zombie_age: 0,
            persistent_zombie: false,
            uids: [SELF_UID; 3],
            started: self.tick,
        };
        self.procs.insert(pid, p);
        Some(pid)
    }

    fn step(&mut self) {
        self.tick += 1;
        let pids: Vec<Pid> = self.procs.keys().copied().collect();
        for pid in pids {
            let Some(p) = self.procs.get(&pid).cloned() else {
                continue;
            };
            if p.state == RunState::Zombie {
                let age = p.zombie_age + 1;
                if age >= 3 && !p.persistent_zombie {
                    self.procs.remove(&pid);
                } else if let Some(q) = self.procs.get_mut(&pid) {
                    q.zombie_age = age;
                }
                continue;
            }
            if p.pending_kill {
                self.zombify(pid);
                continue;
            }
            if p.state == RunState::Stopped {
                continue;
            }
            // Running: one step of behaviour (this is also the in-flight fork
            // of a process whose stop is pending).
            self.act(pid, p);
            if let Some(q) = self.procs.get_mut(&pid)
                && q.pending_stop
                && q.state == RunState::Running
            {
                q.pending_stop = false;
                q.state = RunState::Stopped;
            }
        }
    }

    fn act(&mut self, pid: Pid, p: FProc) {
        match p.behaviour {
            Behaviour::Idle => {}
            Behaviour::Fork { remaining } if remaining > 0 => {
                self.add(pid, p.member, Behaviour::Idle);
                if let Some(q) = self.procs.get_mut(&pid) {
                    q.behaviour = Behaviour::Fork {
                        remaining: remaining - 1,
                    };
                }
            }
            Behaviour::Fork { .. } => {}
            Behaviour::Chain => {
                self.add(pid, p.member, Behaviour::Chain);
                self.zombify(pid);
            }
            Behaviour::ExitAfter(0) => self.zombify(pid),
            Behaviour::ExitAfter(n) => {
                if let Some(q) = self.procs.get_mut(&pid) {
                    q.behaviour = Behaviour::ExitAfter(n - 1);
                }
            }
            Behaviour::Churn => {
                if self.tick.is_multiple_of(25) {
                    self.add(pid, p.member, Behaviour::ExitAfter(1));
                }
            }
        }
    }

    fn zombify(&mut self, pid: Pid) {
        if let Some(q) = self.procs.get_mut(&pid) {
            q.state = RunState::Zombie;
            q.zombie_age = 0;
            q.pending_kill = false;
            q.pending_stop = false;
        }
    }
}

/// A simulated process table implementing [`Host`].
#[derive(Debug)]
pub struct FakeHost {
    s: RefCell<State>,
}

const SELF_PID: Pid = 1;
const SELF_UID: u32 = 501;

impl FakeHost {
    pub fn new(max_pid: Pid) -> Self {
        let s = State {
            next_pid: 2,
            max_pid,
            ..State::default()
        };
        Self { s: RefCell::new(s) }
    }

    pub fn spawn_member(&self, b: Behaviour) -> Pid {
        self.s.borrow_mut().add(SELF_PID, true, b).unwrap()
    }

    pub fn spawn_outsider(&self, b: Behaviour) -> Pid {
        self.s.borrow_mut().add(SELF_PID, false, b).unwrap()
    }

    pub fn fork_from(&self, parent: Pid, b: Behaviour) -> Pid {
        let mut s = self.s.borrow_mut();
        let member = s.procs[&parent].member;
        s.add(parent, member, b).unwrap()
    }

    pub fn set_async_stop(&self, on: bool) {
        self.s.borrow_mut().async_stop = on;
    }

    pub fn fail_listings(&self, n: u32) {
        self.s.borrow_mut().fail_listings = n;
    }

    /// Fail only the `n`th listing (counting from 1).
    pub fn fail_listing_number(&self, n: u32) {
        self.s.borrow_mut().fail_listing_number = Some(n);
    }

    fn uid_of(&self, pid: Pid) -> u64 {
        self.s.borrow().procs[&pid].uniqueid
    }

    pub fn fail_check(&self, pid: Pid) {
        let u = self.uid_of(pid);
        self.s.borrow_mut().fail_check.insert(u);
    }

    pub fn deny_token(&self, pid: Pid) {
        let u = self.uid_of(pid);
        self.s.borrow_mut().deny_token.insert(u);
    }

    pub fn ignore_stop(&self, pid: Pid) {
        let u = self.uid_of(pid);
        self.s.borrow_mut().ignore_stop.insert(u);
    }

    /// Make `pid` belong to another effective user: `info` is denied, and every
    /// user ID differs from the kernel's.
    pub fn make_foreign(&self, pid: Pid) {
        self.make_uninspectable(pid, [0, 0, 0]);
    }

    /// `info` is denied for `pid`, whose user IDs are `uids` (one of them may
    /// be the kernel's: a process `info` refuses is not proven foreign).
    pub fn make_uninspectable(&self, pid: Pid, uids: [u32; 3]) {
        let u = self.uid_of(pid);
        let mut s = self.s.borrow_mut();
        s.foreign.insert(u);
        s.procs.get_mut(&pid).unwrap().uids = uids;
    }

    /// `foreign_info` fails for `pid` as well.
    pub fn fail_foreign_info(&self, pid: Pid) {
        let u = self.uid_of(pid);
        self.s.borrow_mut().fail_foreign_info.insert(u);
    }

    /// Right after the next listing, `pid`'s process is gone and a new outsider
    /// holds the same PID: a PID reused within one scan.
    pub fn replace_after_next_listing(&self, pid: Pid) {
        self.s.borrow_mut().replace_after_listing = Some(pid);
    }

    pub fn remove_on_listing(&self, path: PathBuf, listing: u32) {
        self.s.borrow_mut().remove_on_listing = Some((path, listing));
    }

    pub fn make_zombie(&self, pid: Pid) {
        let mut s = self.s.borrow_mut();
        s.zombify(pid);
        s.procs.get_mut(&pid).unwrap().persistent_zombie = true;
    }

    pub fn live_members(&self) -> usize {
        self.s
            .borrow()
            .procs
            .values()
            .filter(|p| p.member && p.state != RunState::Zombie)
            .count()
    }

    pub fn is_alive(&self, pid: Pid) -> bool {
        self.s
            .borrow()
            .procs
            .get(&pid)
            .is_some_and(|p| p.state != RunState::Zombie)
    }

    /// The unique IDs of the processes sent SIGKILL, in order.
    pub fn kill_order(&self) -> Vec<u64> {
        self.s.borrow().kills.clone()
    }

    pub fn assert_no_outsider_signalled(&self) {
        let s = self.s.borrow();
        assert!(
            s.outsider_signals.is_empty(),
            "outsiders signalled: {:?}",
            s.outsider_signals
        );
    }
}

impl Host for FakeHost {
    fn self_pid(&self) -> Pid {
        SELF_PID
    }

    fn self_uid(&self) -> u32 {
        SELF_UID
    }

    fn list_pids(&self) -> Result<Vec<Pid>, HostError> {
        let mut s = self.s.borrow_mut();
        s.listings += 1;
        if let Some((path, n)) = s.remove_on_listing.clone()
            && s.listings >= n
        {
            let _ = std::fs::remove_file(path);
        }
        let nth = s.fail_listing_number == Some(s.listings);
        if s.fail_listings > 0 || nth {
            s.fail_listings = s.fail_listings.saturating_sub(u32::from(!nth));
            s.step();
            return Err(HostError::Failed(12));
        }
        let mut pids: Vec<Pid> = s.procs.keys().copied().collect();
        pids.push(SELF_PID);
        s.step();
        if let Some(pid) = s.replace_after_listing.take() {
            // The listed instance exits and is reaped; a new one takes its PID.
            s.procs.remove(&pid);
            s.next_unique += 1;
            let p = FProc {
                uniqueid: s.next_unique,
                ppid: SELF_PID,
                member: false,
                state: RunState::Running,
                behaviour: Behaviour::Idle,
                pending_stop: false,
                pending_kill: false,
                zombie_age: 0,
                persistent_zombie: false,
                uids: [SELF_UID; 3],
                started: s.tick,
            };
            s.procs.insert(pid, p);
        }
        Ok(pids)
    }

    fn info(&self, pid: Pid) -> Result<ProcInfo, HostError> {
        let s = self.s.borrow();
        let p = s.procs.get(&pid).ok_or(HostError::Gone)?;
        if s.foreign.contains(&p.uniqueid) {
            return Err(HostError::Denied(1));
        }
        Ok(ProcInfo {
            pid,
            ppid: p.ppid,
            uniqueid: p.uniqueid,
            state: p.state,
            uids: p.uids,
            started: Some(p.started),
        })
    }

    fn foreign_info(&self, pid: Pid) -> Result<ProcInfo, HostError> {
        let s = self.s.borrow();
        let p = s.procs.get(&pid).ok_or(HostError::Gone)?;
        if s.fail_foreign_info.contains(&p.uniqueid) {
            return Err(HostError::Failed(5));
        }
        Ok(ProcInfo {
            pid,
            ppid: p.ppid,
            uniqueid: p.uniqueid,
            state: p.state,
            uids: p.uids,
            started: None,
        })
    }

    fn clock(&self) -> u64 {
        self.s.borrow().tick
    }

    fn classify(&self, pid: Pid, _markers: &MarkerPair) -> Verdict {
        let mut s = self.s.borrow_mut();
        s.step();
        match s.procs.get(&pid) {
            // As on macOS, a PID with no process answers like a non-member.
            None => Verdict::NotMember,
            Some(p) if s.fail_check.contains(&p.uniqueid) => Verdict::Unknown(5),
            Some(p) if p.state == RunState::Zombie => Verdict::NotMember,
            Some(p) if p.member => Verdict::Member,
            Some(_) => Verdict::NotMember,
        }
    }

    fn token(&self, pid: Pid) -> Result<AuditToken, HostError> {
        let s = self.s.borrow();
        let p = s.procs.get(&pid).ok_or(HostError::Gone)?;
        if p.state == RunState::Zombie {
            return Err(HostError::Gone);
        }
        if s.deny_token.contains(&p.uniqueid) {
            return Err(HostError::Denied(1));
        }
        Ok(AuditToken([
            0,
            0,
            0,
            0,
            0,
            pid as u32,
            0,
            p.uniqueid as u32,
        ]))
    }

    fn signal(&self, token: &AuditToken, sig: Signal) -> Result<(), HostError> {
        let mut s = self.s.borrow_mut();
        let pid = token.pid();
        let (member, uniqueid) = match s.procs.get(&pid) {
            Some(p) if p.uniqueid as u32 == token.pidversion() => (p.member, p.uniqueid),
            _ => return Err(HostError::Gone),
        };
        if !member {
            s.outsider_signals.push((pid, sig));
        }
        if sig == Signal::Kill {
            s.kills.push(uniqueid);
        }
        let async_stop = s.async_stop;
        let ignore = s.ignore_stop.contains(&uniqueid);
        let p = s.procs.get_mut(&pid).unwrap();
        if p.state == RunState::Zombie {
            return Ok(());
        }
        match sig {
            Signal::Stop if ignore => {}
            Signal::Stop if async_stop => p.pending_stop = true,
            Signal::Stop => p.state = RunState::Stopped,
            Signal::Kill if async_stop => p.pending_kill = true,
            Signal::Kill => s.zombify(pid),
        }
        Ok(())
    }

    fn reap_child(&self, _pid: Pid) -> bool {
        true
    }

    fn pause(&self, _d: Duration) {
        self.s.borrow_mut().step();
    }
}
