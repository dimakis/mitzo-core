//! Sends the inbox's rows to the kernel (application spec, section 5.1).
//!
//! What may go, and what an answer means, is decided by [`super::attempts`].
//! Here is only when a session is looked at, and the order of one look.
//!
//! - **It is driven by what happens.** A session is looked at when the
//!   gateway's channel marks it ([`Channel::look_at`] says for what), and every
//!   session when a connection to the kernel is made. A refusal is never
//!   repeated on a timer: while nothing changes, the kernel gets no call. The
//!   clock is used for two things only: a row that has a time, when that comes,
//!   and a look that failed here, which is tried again after a while.
//! - **A refusal because of the kernel itself waits for any session.** Room in
//!   its log and a launch's port come back when work ends, wherever that was.
//!   So a session that was refused for that is looked at then. What only a new
//!   start of the kernel can mend comes with a new connection.
//! - **A look takes one step**: the command whose answer was lost, if it may
//!   go again, or else the next one. If more may go at once, the session is
//!   marked again, so one with many rows does not hold up the others.
//! - **The owner's stop comes first.** A command goes only under a [`Pass`],
//!   which is kept until the kernel has answered, also if the deliverer is
//!   dropped before that: a hold that the gateway sends meanwhile is confirmed
//!   after it, and the stop's own commands follow. Everything done under a pass
//!   is bounded in time.
//!
//! [`Pass`]: crate::channel::Pass

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use mitzo_client_transport::ids::SessionId;
use mitzo_client_transport::wire::{CommandParams, CommandRefusalCode, CommandResult};
use tokio::sync::watch;
use tokio::time::Instant;

use super::attempts::{Checks, HandedOver, Senders, of_the_kernel};
use super::tables::Tables;
use crate::channel::{Channel, Looks};
use crate::provider::{LONGEST_WAIT, now, within};
use crate::service::Timing;
use crate::store::Store;
use crate::{Diagnostic, DiagnosticSink};

/// How often the time of day is read while a row waits for its time. A wait
/// on its own would be too long by as long as the machine slept.
const CLOCK_EVERY: Duration = Duration::from_secs(30);

/// The kernel, as the deliverer uses it.
pub trait Port: Send + Sync + 'static {
    /// The connections there are, as they change. Each new one is told, also
    /// if it is like the one before.
    fn senders(&self) -> watch::Receiver<Senders>;

    /// Sends one command and waits for the kernel's answer, for a bounded
    /// time. It blocks. One that names an operation goes over the provider's
    /// connection, and any other over the service's.
    ///
    /// An error says that there is no answer, and that the command may have
    /// arrived. The connection is over then, and [`Port::senders`] tells of
    /// the next. It is an error too if the connection is to another generation
    /// of the kernel's store than the command is for: what that one answers
    /// says nothing of whether the command was admitted before.
    fn command(
        &self,
        params: &CommandParams,
    ) -> Result<Result<CommandResult, CommandRefusalCode>, String>;
}

/// What sends the inbox's rows.
pub struct Deliverer {
    store: Store,
    channel: Channel,
    port: Arc<dyn Port>,
    senders: watch::Receiver<Senders>,
    checks: Checks,
    timing: Timing,
    diag: DiagnosticSink,
    /// The time of day of the last look, in milliseconds since the Unix epoch.
    /// The rows with a time up to then were looked at.
    seen: u64,
    /// When the next row falls due.
    due: Option<u64>,
    /// The sessions whose last command the kernel refused because of itself.
    refused: BTreeSet<SessionId>,
    /// The sessions whose last step failed.
    failed: BTreeMap<SessionId, Failed>,
}

/// A step that failed.
struct Failed {
    /// When the next is taken.
    at: Instant,
    /// How long it waits after the next failure, in retry delays.
    wait: u32,
}

impl std::fmt::Debug for Deliverer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deliverer")
            .field("channel", &self.channel)
            .field("checks", &self.checks)
            .finish_non_exhaustive()
    }
}

impl Deliverer {
    /// One that sends `store`'s rows over `port`, when `channel` lets them go.
    pub fn new(
        store: Store,
        channel: Channel,
        port: Arc<dyn Port>,
        checks: Checks,
        timing: Timing,
        diag: DiagnosticSink,
    ) -> Self {
        Deliverer {
            store,
            channel,
            senders: port.senders(),
            port,
            checks,
            timing,
            diag,
            seen: 0,
            due: None,
            refused: BTreeSet::new(),
            failed: BTreeMap::new(),
        }
    }

    /// Delivers until the returned future is dropped, or the port is gone.
    /// There is one of these for a store. It may be dropped at any moment: the
    /// next one goes on from what is stored.
    pub async fn run(mut self) {
        let mut failing = false;
        loop {
            let again = self.failed.values().map(|f| f.at).min();
            let looks = tokio::select! {
                changed = self.senders.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.channel.look_at_all();
                    continue;
                }
                looks = self.channel.looks() => looks,
                // These name their sessions themselves.
                () = falls_due(self.due) => Looks::default(),
                () = tokio::time::sleep_until(again.unwrap_or_else(Instant::now)),
                    if again.is_some() => Looks::default(),
            };
            let looked = self.look(&looks).await;
            let failed_before = std::mem::replace(&mut failing, looked.is_err());
            if let Err(e) = looked {
                // One that goes on is reported once.
                if !failed_before {
                    self.report("store_unavailable", e);
                }
                tokio::time::sleep(self.timing.retry_delay).await;
            }
        }
    }

    fn report(&self, code: &'static str, detail: String) {
        (self.diag)(Diagnostic {
            stage: "inbox_delivery",
            code,
            detail,
        });
    }

    /// Takes a step for each session that something waits for, if `looks` names
    /// it, a row of its has just fallen due, or its last failure was long
    /// enough ago. An error says that it is not known what waits, and every
    /// session is marked again.
    async fn look(&mut self, looks: &Looks) -> Result<(), String> {
        let waited_for = async {
            let tables = Tables::read(&self.store).await?;
            let timed = tables.due_after(self.seen).await?;
            Ok((tables.sessions_of_undelivered().await?, timed))
        };
        let (undelivered, mut due) = within(self.timing.call_timeout, waited_for)
            .await
            .inspect_err(|_| self.channel.look_at_all())?;
        // Never back, or a row that fell due would not be found again.
        self.seen = now().max(self.seen);
        let later = due.split_off(&(self.seen + 1, SessionId(0)));
        self.due = later.first().map(|(at, _)| *at);
        let due: BTreeSet<SessionId> = due.into_iter().map(|(_, s)| s).collect();
        self.refused.retain(|s| undelivered.contains(s));
        self.failed.retain(|s, _| undelivered.contains(s));
        let begun = Instant::now();
        for session in undelivered {
            let goes = looks.name(session)
                || due.contains(&session)
                || (looks.gave_back() && self.refused.contains(&session))
                || self.failed.get(&session).is_some_and(|f| f.at <= begun);
            if !goes {
                continue;
            }
            match self.step(session).await {
                Ok(more) => {
                    self.failed.remove(&session);
                    if more {
                        self.channel.look_at(session);
                    }
                }
                Err(e) => self.step_failed(session, &e),
            }
        }
        Ok(())
    }

    /// Has the session looked at again after a while, which grows as it goes on
    /// failing. That is reported once, and holds up no other session.
    fn step_failed(&mut self, session: SessionId, why: &str) {
        let before = self.failed.get(&session).map(|f| f.wait);
        if before.is_none() {
            self.report("delivery_failed", format!("session {session}: {why}"));
        }
        let wait = before.unwrap_or(1);
        let failed = Failed {
            at: Instant::now() + self.timing.retry_delay * wait,
            wait: (wait * 2).min(LONGEST_WAIT),
        };
        self.failed.insert(session, failed);
    }

    /// Sends at most one command to `session`. Says whether another may go at
    /// once. After an error it is not known how far this came, and the next
    /// step finds out from the store.
    async fn step(&mut self, session: SessionId) -> Result<bool, String> {
        self.refused.remove(&session);
        let limit = self.timing.call_timeout;
        let senders = self.senders.borrow().clone();
        let Some(mut pass) = self.channel.enter().await else {
            return Ok(false);
        };
        let lost = self
            .store
            .attempt_recover(session, &pass, &senders, &self.checks);
        let (id, params) = match within(limit, lost).await? {
            Some(again) => again,
            None if pass.held(session) => return Ok(false),
            None => {
                // The gateway does not wait while the next one is made.
                drop(pass);
                let next = self
                    .store
                    .attempt_next(session, self.seen, &senders, &self.checks);
                let Some(id) = within(limit, next).await? else {
                    return Ok(false);
                };
                let Some(entered) = self.channel.enter().await else {
                    return Ok(false);
                };
                pass = entered;
                let handed = self
                    .store
                    .attempt_hand_over(&id, &pass, &senders, &self.checks);
                match within(limit, handed).await? {
                    HandedOver::Send(params) => (id, *params),
                    HandedOver::Again => return Ok(true),
                    HandedOver::Stop => return Ok(false),
                }
            }
        };
        let port = Arc::clone(&self.port);
        // The pass goes with the command: this may be dropped before the kernel
        // has answered, and the command is still on its way then.
        let sent = tokio::task::spawn_blocking(move || {
            let answer = port.command(&params);
            drop(pass);
            answer
        });
        let answer = sent
            .await
            .unwrap_or_else(|e| Err(format!("the task that sent it: {e}")));
        match answer {
            Ok(answer) => {
                if answer.as_ref().is_err_and(|code| of_the_kernel(*code)) {
                    self.refused.insert(session);
                }
                within(limit, self.store.attempt_answered(&id, &answer)).await
            }
            Err(why) => {
                self.report("answer_lost", format!("{}: {why}", id.command()));
                Ok(false)
            }
        }
    }
}

/// Waits until the time of day is `due`, or for ever if there is none.
async fn falls_due(due: Option<u64>) {
    let Some(due) = due else {
        return std::future::pending().await;
    };
    loop {
        let left = due.saturating_sub(now());
        if left == 0 {
            return;
        }
        tokio::time::sleep(CLOCK_EVERY.min(Duration::from_millis(left))).await;
    }
}
