//! Sends the inbox's rows to the kernel (application spec, section 5.1).
//!
//! What may go, and what an answer means, is decided by [`super::attempts`].
//! Here is only when a session is looked at, and the order of one look.
//!
//! - **It is driven by what happens, and by no clock.** A session is looked at
//!   when the gateway's channel marks it ([`Channel::look_at`] says for what),
//!   and every session when a connection to the kernel is made. So a refusal
//!   that waits needs no timer: what has to change first brings a look. Only a
//!   store that does not answer is asked again after a while.
//! - **A look takes one step**: the command whose answer was lost, if it may
//!   go again, or else the next one. If more may go at once, the session is
//!   marked again, so one with many rows does not hold up the others.
//! - **The owner's stop comes first.** A command goes only under a [`Pass`],
//!   which is kept until the kernel has answered: a hold that the gateway sends
//!   meanwhile is confirmed after that, and the stop's own commands follow it.
//!   Everything done under a pass is bounded in time.
//!
//! [`Pass`]: crate::channel::Pass

use std::sync::Arc;

use mitzo_client_transport::ids::SessionId;
use mitzo_client_transport::wire::{CommandParams, CommandRefusalCode, CommandResult};
use tokio::sync::watch;

use super::attempts::{Checks, HandedOver, Senders};
use super::tables::Tables;
use crate::channel::{Channel, Looks};
use crate::provider::{now, within};
use crate::service::Timing;
use crate::store::Store;
use crate::{Diagnostic, DiagnosticSink};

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
        }
    }

    /// Delivers until the returned future is dropped, or the port is gone.
    /// There is one of these for a store. It may be dropped at any moment: the
    /// next one goes on from what is stored.
    pub async fn run(mut self) {
        let mut failing = None;
        loop {
            tokio::select! {
                changed = self.senders.changed() => match changed {
                    Ok(()) => self.channel.look_at_all(),
                    Err(_) => return,
                },
                looks = self.channel.looks() => {
                    let failed = self.look(&looks).await.err();
                    // One that goes on is reported once.
                    if let Some(e) = &failed {
                        if failing.as_ref() != Some(e) {
                            self.report("store_unavailable", e.clone());
                        }
                        tokio::time::sleep(self.timing.retry_delay).await;
                    }
                    failing = failed;
                }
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

    /// Takes a step for each session that `looks` names and something waits
    /// for. After a failure the session is marked again, and the others are not
    /// held up.
    async fn look(&self, looks: &Looks) -> Result<(), String> {
        let waited_for = async {
            let tables = Tables::read(&self.store).await?;
            tables.sessions_of_undelivered().await
        };
        let sessions = within(self.timing.call_timeout, waited_for)
            .await
            .inspect_err(|_| self.channel.look_at_all())?;
        let mut done = Ok(());
        for session in sessions.into_iter().filter(|s| looks.name(*s)) {
            match self.step(session).await {
                Ok(false) => continue,
                Ok(true) => {}
                Err(e) => done = Err(e),
            }
            self.channel.look_at(session);
        }
        done
    }

    /// Sends at most one command to `session`. Says whether another may go at
    /// once. After an error it is not known how far this came, and the next
    /// step finds out from the store.
    async fn step(&self, session: SessionId) -> Result<bool, String> {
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
                    .attempt_next(session, now(), &senders, &self.checks);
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
        let answer = tokio::task::spawn_blocking(move || port.command(&params))
            .await
            .unwrap_or_else(|e| Err(format!("the task that sent it: {e}")));
        drop(pass);
        match answer {
            Ok(answer) => within(limit, self.store.attempt_answered(&id, &answer)).await,
            Err(why) => {
                self.report("answer_lost", format!("{}: {why}", id.command()));
                Ok(false)
            }
        }
    }
}
