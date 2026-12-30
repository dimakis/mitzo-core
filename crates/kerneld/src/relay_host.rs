//! The kernel as the host of a session's model relay (section 4.3, rows B1
//! to B5): the relay asks before each forward and reports what became of it,
//! and the kernel counts, refuses and records on its own thread.
//!
//! - **An ask waits, within a bound.** The kernel's thread answers it. If it
//!   does not in [`ANSWER_TIMEOUT`], the request is refused. The bound is
//!   each ask's own: the kernel's queue takes them in order, and they wait
//!   side by side. An ask given up
//!   before the kernel took it is never put to the kernel, so it is not
//!   counted. A yes that comes too late is reported as not forwarded: the
//!   count can run ahead of what was forwarded, never behind.
//! - **A report does not wait.** It is queued to the kernel's thread, which
//!   takes its queue in order. The relay reports a refused credential before
//!   the harness sees the refusal, so the record comes before anything the
//!   harness then does.
//! - **A stopping relay waits for nobody.** The kernel's thread itself stops
//!   every relay on a fail-stop, and could not answer an ask meanwhile:
//!   [`RelayHost::closing`] ends the wait of every ask.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mitzo_journal::FileStorage;
use mitzo_kernel::Kernel;
use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::ports::CredentialBlock;
use mitzo_launcher::{RelaySetup, launch_name};
use mitzo_relay::control::{
    Answer, Ask, Decision, FinalReport, LocalRefusal, NoReason, NotForwarded, Outcome, RelayHost,
    Report, Waiting,
};
use mitzo_relay::{HostLink, RelayConfig, StandIn};

use crate::sink::HarnessSink;

/// The longest an ask waits for the kernel's answer (section 3.8: the time a
/// relay waits, thirty seconds by default).
pub const ANSWER_TIMEOUT: Duration = mitzo_relay::DEFAULT_ANSWER_TIMEOUT;

/// Builds one launch's relay configuration, given the relay's name, the
/// stand-in, the issued blocks and the host the relay asks.
pub type RelayBuild = Arc<
    dyn Fn(&str, StandIn, &[CredentialBlock], HostLink) -> Result<RelayConfig, String>
        + Send
        + Sync,
>;

/// The launcher's relay setup: each launch's relay, built by `build`, asks
/// the kernel behind `sink`.
pub fn kernel_hosted(build: RelayBuild, sink: Arc<HarnessSink>) -> RelaySetup {
    Arc::new(move |session, instance, stand_in, blocks| {
        let host = KernelRelayHost::new(Arc::clone(&sink), session, instance, ANSWER_TIMEOUT);
        build(
            &launch_name(session, instance),
            stand_in,
            blocks,
            HostLink::embedded(Arc::new(host)),
        )
    })
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every update is one assignment, so a poisoned lock is still usable.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where one ask has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    Answered(Answer),
    /// The relay no longer waits for it.
    GivenUp,
}

/// One ask, shared by the relay's thread and the kernel's.
#[derive(Debug)]
struct Pending {
    phase: Mutex<Phase>,
    changed: Condvar,
}

impl Pending {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: Mutex::new(Phase::Waiting),
            changed: Condvar::new(),
        })
    }

    /// Moves it on from waiting. Returns whether it was still waiting.
    fn settle(&self, to: Phase) -> bool {
        let mut phase = lock(&self.phase);
        let waiting = *phase == Phase::Waiting;
        if waiting {
            *phase = to;
            self.changed.notify_all();
        }
        waiting
    }

    fn given_up(&self) -> bool {
        *lock(&self.phase) == Phase::GivenUp
    }

    /// Waits for the answer, giving up at `deadline`. It is closed if the
    /// relay is stopping or the kernel's thread ended.
    fn wait(&self, deadline: Instant) -> Decision {
        let left = deadline.saturating_duration_since(Instant::now());
        let (mut phase, _) = self
            .changed
            .wait_timeout_while(lock(&self.phase), left, |p| *p == Phase::Waiting)
            .unwrap_or_else(PoisonError::into_inner);
        match *phase {
            Phase::Answered(a) => Decision::Answer(a),
            Phase::GivenUp => Decision::Closed,
            Phase::Waiting => {
                *phase = Phase::GivenUp;
                Decision::Unanswered
            }
        }
    }
}

/// Gives its ask up when dropped: a kernel thread that ends with the ask in
/// its queue answers nothing. An answered ask is left as it is.
struct GiveUp(Arc<Pending>);

impl Drop for GiveUp {
    fn drop(&mut self) {
        self.0.settle(Phase::GivenUp);
    }
}

/// The asks in progress of one relay.
#[derive(Debug, Default)]
struct Asks {
    closed: bool,
    waiting: Vec<Arc<Pending>>,
}

/// One launch's [`RelayHost`], over the kernel's thread.
#[derive(Debug)]
pub struct KernelRelayHost {
    sink: Arc<HarnessSink>,
    session: SessionId,
    instance: InstanceNo,
    asks: Arc<Mutex<Asks>>,
    timeout: Duration,
}

impl KernelRelayHost {
    /// The host for the relay of `session`'s launch `instance`.
    /// An ask not answered in `timeout` is refused.
    pub fn new(
        sink: Arc<HarnessSink>,
        session: SessionId,
        instance: InstanceNo,
        timeout: Duration,
    ) -> Self {
        Self {
            sink,
            session,
            instance,
            asks: Arc::default(),
            timeout,
        }
    }

    /// Queues `f` to the kernel's thread. One that cannot be queued is
    /// diagnosed there.
    fn tell(
        &self,
        what: &'static str,
        f: impl FnOnce(&mut Kernel<FileStorage>, u64) + Send + 'static,
    ) {
        let _diagnosed = self.sink.post(self.session, what, f);
    }
}

impl RelayHost for KernelRelayHost {
    fn ask(&self, ask: &Ask) -> Answer {
        match self.begin(ask)() {
            Decision::Answer(a) => a,
            Decision::Unanswered | Decision::Closed => Answer::No(NoReason::GateClosed),
        }
    }

    /// Queues the ask to the kernel's thread. Its time starts now.
    fn begin(&self, ask: &Ask) -> Waiting {
        let deadline = Instant::now() + self.timeout;
        let pending = Pending::new();
        {
            let mut asks = lock(&self.asks);
            if asks.closed {
                return Box::new(|| Decision::Closed);
            }
            asks.waiting.push(Arc::clone(&pending));
        }
        let (session, instance, ask) = (self.session, self.instance, ask.clone());
        let taken = GiveUp(Arc::clone(&pending));
        let posted = self.sink.post(session, "relay ask", move |k, now| {
            if taken.0.given_up() {
                return;
            }
            let answer = k.relay_ask(session, instance, &ask, now);
            if !taken.0.settle(Phase::Answered(answer)) && answer == Answer::Yes {
                let late = Outcome::NotForwarded {
                    reason: NotForwarded::AnswerLate,
                };
                k.relay_report(session, instance, &Report::request(ask.id, late), now);
            }
        });
        if let Err(_diagnosed) = posted {
            pending.settle(Phase::GivenUp);
        }
        let (asks, sink, timeout) = (Arc::clone(&self.asks), Arc::clone(&self.sink), self.timeout);
        Box::new(move || {
            let decision = pending.wait(deadline);
            lock(&asks).waiting.retain(|p| !Arc::ptr_eq(p, &pending));
            if decision == Decision::Unanswered {
                sink.diagnose(
                    "relay_ask_unanswered",
                    session,
                    format!(
                        "instance {instance}: the kernel did not answer in {timeout:?}; the request was refused"
                    ),
                );
            }
            decision
        })
    }

    fn report(&self, report: &Report) {
        let (session, instance, report) = (self.session, self.instance, *report);
        self.tell("relay report", move |k, now| {
            k.relay_report(session, instance, &report, now);
        });
    }

    fn refused_locally(&self, refusal: &LocalRefusal) {
        let (session, instance, refusal) = (self.session, self.instance, *refusal);
        self.tell("relay refusal", move |k, now| {
            k.relay_refused_locally(session, instance, &refusal, now);
        });
    }

    fn closing(&self) {
        let mut asks = lock(&self.asks);
        asks.closed = true;
        for p in asks.waiting.drain(..) {
            p.settle(Phase::GivenUp);
        }
    }

    fn finish(&self, last: &FinalReport) {
        let (session, instance, last) = (self.session, self.instance, *last);
        self.tell("relay finish", move |k, now| {
            k.relay_finish(session, instance, &last, now);
        });
    }
}
