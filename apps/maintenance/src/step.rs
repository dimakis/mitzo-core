//! One step: a request in, a reply out.
//!
//! 1. **A reply already there is the answer.** Requests are named by the
//!    SHA-256 of their text, so a reply written by an earlier attempt, even
//!    one whose turn this client never saw end, answers this one, and no
//!    model is used again.
//! 2. **Leave the request** in the exchange directory.
//! 3. **Choose the attempt.** An unfinished attempt younger than the resume
//!    window is carried on, with its command ID and the revision it named.
//!    Otherwise the next attempt is recorded, with a new command ID and the
//!    session's current revision, read from the state feed, before anything
//!    is sent.
//! 4. **Send it** until the kernel gives a receipt. A resend of an admitted
//!    command returns its original receipt (the kernel's duplicate check
//!    comes before its revision check), so a resend never makes a second
//!    turn. `stale` therefore means the command was not admitted: the step
//!    reads the revision again and sends the same ID naming the new one.
//!    `busy` waits. Every other refusal ends the attempt with its code:
//!    `forbidden` means the owner has not granted this service `deliver`
//!    there, and `outcome_unknown` means the owner must acknowledge an
//!    operation after a kernel restart before any turn is admitted.
//! 5. **Wait for the turn to end**, from the state feed. The receipt's step
//!    is where the kernel wrote the turn's start (`turn.started`, or
//!    `turn.waiting` on a quiesced session); its `turn.ended` follows. Then
//!    the reply is read. A turn that ended for another reason (a kernel
//!    restart, say) still answers if its reply is a complete JSON object.
//!    One that left no reply after the session was refused the model (the
//!    provider refused the sign-in, or a budget is spent) fails with that
//!    refusal's code, not as `no_reply`. Only a refusal recorded while the
//!    turn ran counts. The kernel records `credential_expired` once in a
//!    launch, so later steps of that launch still say `no_reply`.
//!
//! A step that runs out of time leaves its attempt as it is; the next step
//! carries it on. Nothing is sent again blindly, and nothing in the session
//! is cancelled.

use std::fmt;
use std::io;
use std::time::Duration;

use mitzo_client_events::{After, Cursor, Event, Filter, LoggedEvent, TurnId};
use mitzo_client_transport::ClientError;
use mitzo_client_transport::ids::{GeneralId, SessionId};
use mitzo_client_transport::wire::{CommandRefusalCode, CommandResult, ReadParams};

use crate::exchange::{BadReply, Exchange, Found, RequestKey, instruction};
use crate::journal::{Entry, Journal, JournalError, Seen, State};
use crate::ports::{Clock, Deliver, FeedError, StateFeed};

/// How a step paces itself.
#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// The session the owner opened for this work.
    pub session: SessionId,
    /// The longest one step waits, in all.
    pub deadline: Duration,
    /// An unfinished attempt younger than this is carried on rather than
    /// replaced. Past it, the next step makes a new attempt.
    pub resume_window: Duration,
    /// The wait between two reads of the feed, or two sends while `busy`.
    pub poll: Duration,
    /// The most `stale` answers one step takes before it gives up.
    pub stale_retries: u32,
}

/// What a step returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The request's key.
    pub key: RequestKey,
    /// The attempt that answered, or the latest one recorded if the reply
    /// was already there (0 if none was).
    pub attempt: u32,
    /// The reply: one JSON object, as the model wrote it.
    pub reply: String,
    /// Whether the reply was already there when the step began.
    pub reused: bool,
}

/// Why a step gave no reply. Each has a stable [`code`](Self::code).
#[derive(Debug)]
pub enum StepError {
    /// The journal could not be used.
    Journal(JournalError),
    /// The exchange directory could not be read or written.
    Exchange(io::Error),
    /// The state feed refused the read.
    FeedRefused(String),
    /// The state feed could not be read before the deadline.
    FeedUnavailable(String),
    /// The feed shows no event of the session, so there is no revision to
    /// name: the session is unknown, or the gateway does not forward it to
    /// this service.
    SessionStateUnknown,
    /// The kernel could not be reached, or the connection dropped; the
    /// attempt stays as it is and the next step sends it again.
    KernelUnreachable(String),
    /// The kernel refused the caller (its name or credential).
    CallerRefused(String),
    /// The owner has not granted this service `deliver` on the session.
    NotGranted,
    /// The owner must act before a turn is admitted: `outcome_unknown`
    /// after a kernel restart needs the owner's acknowledgement.
    OwnerActionRequired {
        /// The kernel's code.
        code: &'static str,
    },
    /// Another refusal, with the kernel's code.
    Refused {
        /// The kernel's code.
        code: &'static str,
    },
    /// The session was refused the model during the turn, which left no
    /// reply: the provider refused the account's sign-in, or a budget is
    /// spent.
    ModelRefused {
        /// The kernel's reason, as its event names it.
        reason: &'static str,
    },
    /// The turn ended and left no reply.
    NoReply {
        /// Why the turn ended.
        reason: String,
    },
    /// The turn ended and left something that is not a usable reply.
    BadReply(BadReply),
    /// The deadline passed. The attempt is carried on by the next step.
    TimedOut,
    /// The kernel's answers do not fit what this client knows.
    Protocol(String),
    /// No turn is found at the attempt's receipt step in the session's
    /// events. The attempt is ended.
    TurnNotFound {
        /// The receipt's step.
        step: u64,
    },
}

impl StepError {
    /// A stable code, for logs and for whoever runs the step.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Journal(JournalError::Busy) => "journal_busy",
            Self::Journal(JournalError::OtherSession) => "journal_other_session",
            Self::Journal(JournalError::Unreadable(_)) => "journal_unreadable",
            Self::Journal(JournalError::Io(_)) => "journal_io",
            Self::Exchange(_) => "exchange_io",
            Self::FeedRefused(_) => "feed_refused",
            Self::FeedUnavailable(_) => "feed_unavailable",
            Self::SessionStateUnknown => "session_state_unknown",
            Self::KernelUnreachable(_) => "kernel_unreachable",
            Self::CallerRefused(_) => "caller_refused",
            Self::NotGranted => "not_granted",
            Self::OwnerActionRequired { .. } => "owner_action_required",
            Self::Refused { .. } => "refused",
            Self::ModelRefused { reason } => reason,
            Self::NoReply { .. } => "no_reply",
            Self::BadReply(b) => b.code(),
            Self::TimedOut => "timed_out",
            Self::Protocol(_) => "protocol",
            Self::TurnNotFound { .. } => "turn_not_found",
        }
    }
}

impl fmt::Display for StepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Journal(e) => write!(f, "{}: {e:?}", self.code()),
            Self::Exchange(e) => write!(f, "{}: {e}", self.code()),
            Self::FeedRefused(c) | Self::FeedUnavailable(c) => write!(f, "{}: {c}", self.code()),
            Self::KernelUnreachable(w) | Self::CallerRefused(w) | Self::Protocol(w) => {
                write!(f, "{}: {w}", self.code())
            }
            Self::OwnerActionRequired { code } | Self::Refused { code } => {
                write!(f, "{}: {code}", self.code())
            }
            Self::ModelRefused { .. } => write!(
                f,
                "{}: the session was refused the model, so there is no reply",
                self.code()
            ),
            Self::NoReply { reason } => write!(f, "{}: the turn ended {reason}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for StepError {}

impl From<JournalError> for StepError {
    fn from(e: JournalError) -> Self {
        Self::Journal(e)
    }
}

/// What one step needs.
#[derive(Debug)]
pub struct Step<'a, D, F, C> {
    /// How it paces itself.
    pub settings: Settings,
    /// Where requests and replies are.
    pub exchange: &'a Exchange,
    /// Delivers the turn.
    pub deliver: &'a mut D,
    /// Reads the session's state.
    pub feed: &'a mut F,
    /// The time.
    pub clock: &'a C,
}

const PAGE: u64 = 500;

/// How a turn ended.
struct End {
    /// Why it ended.
    reason: String,
    /// The last refusal of the model while it ran, if there was one.
    refused: Option<&'static str>,
}

impl<D: Deliver, F: StateFeed, C: Clock> Step<'_, D, F, C> {
    /// Runs the step for `request` under `journal`.
    pub fn run(&mut self, journal: &mut Journal, request: &str) -> Result<Outcome, StepError> {
        let start = self.clock.now_ms();
        let deadline = start.saturating_add(ms(self.settings.deadline));
        let key = RequestKey::of(request);
        journal.prune(start).map_err(JournalError::Io)?;

        // 1.
        if let Found::Reply(reply) = self.exchange.reply(&key).map_err(StepError::Exchange)? {
            let attempt = match journal.get(&key) {
                Some(e) => {
                    let mut e = e.clone();
                    let attempt = e.attempt;
                    if e.state != State::Answered {
                        e.state = State::Answered;
                        e.at = start;
                        journal.put(&key, e).map_err(JournalError::Io)?;
                    }
                    attempt
                }
                None => 0,
            };
            return Ok(Outcome {
                key,
                attempt,
                reply,
                reused: true,
            });
        }

        // 2.
        self.exchange
            .write_request(&key, request)
            .map_err(StepError::Exchange)?;
        let prompt = instruction(self.exchange, &key);

        // 3.
        let resume = ms(self.settings.resume_window);
        let mut entry = match journal.get(&key) {
            Some(e) if !e.state.is_final() && start.saturating_sub(e.since) < resume => e.clone(),
            previous => {
                let attempt = previous.map_or(1, |e| e.attempt + 1);
                let seen = self.advance(journal, deadline)?;
                let expect = seen.revision.ok_or(StepError::SessionStateUnknown)?;
                let entry = Entry {
                    attempt,
                    command: command_id(&key, attempt, fresh_nonce()?),
                    expect,
                    from: seen.cursor,
                    since: start,
                    at: start,
                    state: State::Sending,
                };
                journal.put(&key, entry.clone()).map_err(JournalError::Io)?;
                entry
            }
        };

        // 4.
        if entry.state == State::Sending
            && let Some(reply) = self.send(journal, &key, &mut entry, &prompt, deadline)?
        {
            // An earlier attempt's turn answered while this one waited.
            return Ok(Outcome {
                key,
                attempt: entry.attempt,
                reply,
                reused: true,
            });
        }
        let State::Admitted { step } = entry.state else {
            return Err(StepError::Protocol(format!(
                "attempt {} is {:?} after sending",
                entry.attempt, entry.state
            )));
        };

        // 5.
        let End { reason, refused } = match self.wait_for_end(journal, entry.from, step, deadline) {
            Ok(end) => end,
            // The attempt's turn can no longer be found (its history was
            // rotated away, say): end the attempt, so the next step makes a
            // new one rather than waiting on it until the resume window.
            Err(e @ StepError::TurnNotFound { .. }) => {
                entry.state = State::Failed {
                    code: e.code().to_owned(),
                };
                entry.at = self.clock.now_ms();
                journal.put(&key, entry).map_err(JournalError::Io)?;
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        let now = self.clock.now_ms();
        let found = self.exchange.reply(&key).map_err(StepError::Exchange)?;
        let (state, result) = match found {
            Found::Reply(reply) => (
                State::Answered,
                Ok(Outcome {
                    key: key.clone(),
                    attempt: entry.attempt,
                    reply,
                    reused: false,
                }),
            ),
            Found::Bad(b) => (
                State::Failed {
                    code: b.code().to_owned(),
                },
                Err(StepError::BadReply(b)),
            ),
            Found::Nothing => match refused {
                Some(reason) => (
                    State::Failed {
                        code: reason.to_owned(),
                    },
                    Err(StepError::ModelRefused { reason }),
                ),
                None => (
                    State::Failed {
                        code: format!("no_reply_{reason}"),
                    },
                    Err(StepError::NoReply { reason }),
                ),
            },
        };
        entry.state = state;
        entry.at = now;
        journal.put(&key, entry).map_err(JournalError::Io)?;
        result
    }

    /// Sends the attempt until it has a receipt, or fails it. Before every
    /// resend the reply is looked for: an earlier attempt's turn still
    /// running (it made this one `busy`, or moved the revision so this one
    /// was `stale`) may have answered, and a resend would then be a second
    /// turn for the same request. Such a reply is returned, and the attempt
    /// is recorded answered without being sent again.
    fn send(
        &mut self,
        journal: &mut Journal,
        key: &RequestKey,
        entry: &mut Entry,
        prompt: &str,
        deadline: u64,
    ) -> Result<Option<String>, StepError> {
        let id: GeneralId = entry
            .command
            .parse()
            .map_err(|_| StepError::Protocol(format!("bad command ID {}", entry.command)))?;
        let mut stale = 0;
        let mut first = true;
        loop {
            if !first
                && let Found::Reply(reply) =
                    self.exchange.reply(key).map_err(StepError::Exchange)?
            {
                entry.state = State::Answered;
                entry.at = self.clock.now_ms();
                journal.put(key, entry.clone()).map_err(JournalError::Io)?;
                return Ok(Some(reply));
            }
            first = false;
            let answer = self
                .deliver
                .submit(&id, self.settings.session, entry.expect, prompt);
            let code = match answer {
                Ok(CommandResult::Admitted { receipt } | CommandResult::Duplicate { receipt }) => {
                    entry.state = State::Admitted { step: receipt.step };
                    entry.at = self.clock.now_ms();
                    journal.put(key, entry.clone()).map_err(JournalError::Io)?;
                    return Ok(None);
                }
                Ok(CommandResult::NoEffect) => {
                    return self.fail(journal, key, entry, "no_effect", |_| {
                        StepError::Protocol("turn.submit had no effect".into())
                    });
                }
                Err(ClientError::Disconnected) => {
                    return Err(StepError::KernelUnreachable(
                        "the connection closed before the answer".into(),
                    ));
                }
                Err(ClientError::Io(e)) => return Err(StepError::KernelUnreachable(e.to_string())),
                Err(ClientError::Caller(r)) => {
                    return Err(StepError::CallerRefused(format!("{:?}", r.code)));
                }
                Err(ClientError::Read(r)) => {
                    return Err(StepError::Protocol(format!(
                        "a read refusal for a command: {}",
                        r.code.code()
                    )));
                }
                Err(ClientError::AddKey(r)) => {
                    return Err(StepError::Protocol(format!(
                        "a refusal to add a key, for a command: {:?}",
                        r.code
                    )));
                }
                Err(ClientError::ChangeKey(r)) => {
                    return Err(StepError::Protocol(format!(
                        "a refusal to change a key, for a command: {:?}",
                        r.code
                    )));
                }
                Err(ClientError::Protocol(why)) => return Err(StepError::Protocol(why)),
                Err(ClientError::Command(r)) => r.code,
            };
            match code {
                CommandRefusalCode::Stale => {
                    stale += 1;
                    if stale > self.settings.stale_retries {
                        return Err(StepError::Refused { code: code.code() });
                    }
                    // Not admitted: the same ID may name the new revision.
                    // The feed can lag the kernel: until it shows a newer
                    // revision, wait rather than resend the same one.
                    let mut seen = self.advance(journal, deadline)?;
                    while seen.revision == Some(entry.expect) {
                        if self.clock.now_ms() >= deadline {
                            return Err(StepError::TimedOut);
                        }
                        self.clock.sleep(self.settings.poll);
                        seen = self.advance(journal, deadline)?;
                    }
                    entry.expect = seen.revision.ok_or(StepError::SessionStateUnknown)?;
                    entry.from = seen.cursor;
                    entry.at = self.clock.now_ms();
                    journal.put(key, entry.clone()).map_err(JournalError::Io)?;
                }
                CommandRefusalCode::Busy => {
                    if self.clock.now_ms() >= deadline {
                        return Err(StepError::TimedOut);
                    }
                    self.clock.sleep(self.settings.poll);
                }
                CommandRefusalCode::Forbidden => {
                    return self.fail(journal, key, entry, code.code(), |_| StepError::NotGranted);
                }
                CommandRefusalCode::OutcomeUnknown => {
                    return self.fail(journal, key, entry, code.code(), |c| {
                        StepError::OwnerActionRequired { code: c }
                    });
                }
                other => {
                    return self.fail(journal, key, entry, other.code(), |c| StepError::Refused {
                        code: c,
                    });
                }
            }
        }
    }

    fn fail<T>(
        &self,
        journal: &mut Journal,
        key: &RequestKey,
        entry: &mut Entry,
        code: &'static str,
        error: impl FnOnce(&'static str) -> StepError,
    ) -> Result<T, StepError> {
        entry.state = State::Failed {
            code: code.to_owned(),
        };
        entry.at = self.clock.now_ms();
        journal.put(key, entry.clone()).map_err(JournalError::Io)?;
        Err(error(code))
    }

    fn filter(&self) -> Filter {
        Filter {
            session: Some(mitzo_client_events::SessionId::from_number(
                self.settings.session.0,
            )),
            groups: None,
        }
    }

    /// Reads one page, waiting out an unavailable feed until the deadline.
    fn page(
        &mut self,
        after: Cursor,
        deadline: u64,
    ) -> Result<mitzo_client_transport::wire::ReadResult, StepError> {
        let mut params = ReadParams {
            after: After::from(after),
            filter: Some(self.filter()),
            limit: Some(PAGE),
        };
        loop {
            match self.feed.read(&params) {
                Ok(page) => return Ok(page),
                // A cursor from before a rotation (decision E3), or from a
                // feed that was reset: read the session again from the
                // start of what is served. Every reader here tolerates
                // events it has seen before.
                Err(FeedError::Refused(code))
                    if (code == "history_rotated" || code == "cursor_ahead")
                        && params.after != After::Start =>
                {
                    params.after = After::Start;
                }
                Err(FeedError::Refused(code)) => return Err(StepError::FeedRefused(code)),
                Err(FeedError::Unavailable(why)) => {
                    if self.clock.now_ms() >= deadline {
                        return Err(StepError::FeedUnavailable(why));
                    }
                    self.clock.sleep(self.settings.poll);
                }
            }
        }
    }

    /// Reads to the head and records the latest revision seen.
    fn advance(&mut self, journal: &mut Journal, deadline: u64) -> Result<Seen, StepError> {
        let mut seen = journal.seen();
        loop {
            let page = self.page(seen.cursor, deadline)?;
            for e in &page.events {
                note(&mut seen, e);
            }
            let done = caught_up(seen.cursor, &page);
            seen.cursor = page.next;
            if done {
                break;
            }
        }
        journal.set_seen(seen).map_err(JournalError::Io)?;
        Ok(seen)
    }

    /// Follows the session from `from` until the turn the receipt's step
    /// started has ended, and says how it ended.
    fn wait_for_end(
        &mut self,
        journal: &mut Journal,
        from: Cursor,
        step: u64,
        deadline: u64,
    ) -> Result<End, StepError> {
        let mut cursor = from;
        let mut seen = journal.seen();
        let mut turn: Option<TurnId> = None;
        let mut refused = None;
        loop {
            let page = self.page(cursor, deadline)?;
            for e in &page.events {
                if seen.cursor < Cursor::At(e.position) {
                    note(&mut seen, e);
                    seen.cursor = Cursor::At(e.position);
                }
                match (&e.event, &turn) {
                    (Event::TurnStarted(t), None) if e.position.seq == step => {
                        turn = Some(t.turn.clone());
                    }
                    (Event::TurnWaiting(t), None) if e.position.seq == step => {
                        turn = Some(t.turn.clone());
                    }
                    (Event::RelayUpstreamRefused(r), Some(_)) => {
                        refused = Some(r.reason.as_str());
                    }
                    (Event::BudgetRefused(r), Some(_)) => refused = Some(r.reason.as_str()),
                    (Event::TurnEnded(t), Some(ours)) if &t.turn == ours => {
                        journal.set_seen(seen).map_err(JournalError::Io)?;
                        return Ok(End {
                            reason: t.reason.as_str().to_owned(),
                            refused,
                        });
                    }
                    _ => {}
                }
                if turn.is_none() && e.position.seq > step {
                    return Err(StepError::TurnNotFound { step });
                }
            }
            let done = caught_up(cursor, &page);
            cursor = page.next;
            if done {
                journal.set_seen(seen).map_err(JournalError::Io)?;
                if self.clock.now_ms() >= deadline {
                    return Err(StepError::TimedOut);
                }
                self.clock.sleep(self.settings.poll);
            }
        }
    }
}

/// Whether a read has reached the head. An empty page is not enough: the
/// feed scans a bounded number of the installation's events per read, and
/// returns an empty page with `next` below the head when none of them were
/// this session's. Such a page is read on from at once. A page that made no
/// progress at all is treated as caught up, so a feed that never advances
/// cannot spin the step.
fn caught_up(after: Cursor, page: &mitzo_client_transport::wire::ReadResult) -> bool {
    page.next == page.head || (page.events.is_empty() && page.next <= after)
}

fn note(seen: &mut Seen, e: &LoggedEvent) {
    if let Some(r) = e.session_revision {
        seen.revision = Some(r);
    }
}

/// The command ID of a request's attempt: a prefix, the key's first 32
/// hexadecimal digits, the attempt's number and a random nonce.
///
/// The kernel keeps every admitted command ID for good, but this journal
/// forgets final entries after a while and can be lost. Without the nonce,
/// a request that came back afterwards would reuse an admitted ID with a
/// different revision, and be refused `mismatch`.
pub fn command_id(key: &RequestKey, attempt: u32, nonce: u64) -> String {
    format!("maint-{}-{attempt}-{nonce:016x}", &key.as_str()[..32])
}

fn fresh_nonce() -> Result<u64, StepError> {
    let b: [u8; 8] = mitzo_crypto_provider::rand::array()
        .map_err(|_| StepError::Protocol("no random nonce for a command ID".into()))?;
    Ok(u64::from_be_bytes(b))
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}
