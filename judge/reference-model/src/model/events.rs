//! Events (section 3.12): what a client reads from the log and is delivered
//! as it grows, who may read what, and what the owner finds there.
//!
//! Every record of the log is an event, except those the contract keeps
//! inside the kernel. An event keeps what the note says it carries beside
//! its record: the epoch, the clock, the session's revision after the step
//! and the ID of the command whose step it is.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::{Caller, Effect, Model, Step};
use crate::fault::Fault;

/// One record of the log, as the event interface sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The record, in the judge's words. Its first word is the event's type.
    text: String,
    epoch: u64,
    at: u64,
    /// The session it is about; `None` for the installation.
    session: Option<String>,
    revision: Option<u64>,
    /// The policy revision, on the two events that record a change of the
    /// mode or of the overrides.
    policy: Option<u64>,
    /// The ID of the command whose step wrote it.
    command: Option<String>,
    /// What its `content` member holds, if it has one.
    content: Option<&'static str>,
    /// When the approval it raises expires.
    expires: Option<u64>,
    /// For a proposal: its turn, and whether the operation is effectful.
    proposes: Option<(String, bool)>,
    /// It is about a relay's write.
    write: bool,
    /// The bytes of the tool call it carries.
    bytes: u64,
    /// Kernel-internal: no client is shown it.
    internal: bool,
}

impl Event {
    /// The event's type.
    fn kind(&self) -> &str {
        self.text.split(' ').next().unwrap_or_default()
    }

    /// What the event is about: its second word.
    fn subject(&self) -> &str {
        self.text.split(' ').nth(1).unwrap_or_default()
    }

    fn field(&self, key: &str) -> Option<&str> {
        field(&self.text, key)
    }

    /// The bytes of the tool call it carries: 0 for any other event, which
    /// is small beside one.
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The session it is about, with the session's revision after its step.
    pub fn revision(&self) -> Option<(&str, u64)> {
        self.session.as_deref().zip(self.revision)
    }

    /// What the event tells a reader of its session's policy revision: the
    /// revision itself, or, for a revocation or a grant's expiry, only that
    /// what the reader knew is old. `None` if it tells nothing.
    pub fn policy(&self) -> Option<(&str, Option<u64>)> {
        let session = self.session.as_deref()?;
        match self.policy {
            Some(revision) => Some((session, Some(revision))),
            None => (self.kind() == "grant.revoked").then_some((session, None)),
        }
    }
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.split(' ')
        .find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
}

/// The groups of section 3.12's table.
pub const GROUPS: &[&str] = &[
    "session",
    "turn",
    "operation",
    "budget",
    "recovery",
    "content",
    "installation",
];

/// The group of an event type.
fn group(kind: &str) -> &'static str {
    match kind {
        "session.recovery_released" => "recovery",
        "turn.content" => "content",
        "grant.revoked" => "session",
        "adapter.protocol_violation" => "installation",
        _ => match kind.split('.').next().unwrap_or_default() {
            "session" => "session",
            "turn" | "steer" => "turn",
            "op" => "operation",
            "budget" | "relay" => "budget",
            _ => "installation",
        },
    }
}

/// Where a read or a subscription starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// The first event of the current generation.
    Start,
    /// The end of the log.
    Head,
    /// A position past the end: a cursor of some other log.
    Ahead,
    /// After so many records of the log.
    At(usize),
}

/// What a reader asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// Where it starts.
    pub after: After,
    /// Only this session's events.
    pub session: Option<String>,
    /// Only these groups; none named is all of them.
    pub groups: Vec<String>,
}

/// The answer to a read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The refusal, if it was refused.
    pub refused: Option<&'static str>,
    /// The events the reader may see, in the log's order, page by page. No
    /// page is empty.
    pub pages: Vec<Vec<Event>>,
    /// Where to read on: past everything examined; or, for a refusal that
    /// carries a cursor, that cursor.
    pub cursor: usize,
}

impl Page {
    fn refused(code: &'static str, cursor: usize) -> Self {
        Self {
            refused: Some(code),
            pages: Vec::new(),
            cursor,
        }
    }

    /// The events of all the pages.
    pub fn events(&self) -> impl Iterator<Item = &Event> {
        self.pages.iter().flatten()
    }
}

/// `events` in parts of at most `bound` bytes each. A part ends only before
/// an event that no longer fits, and an event is never split.
fn in_parts(events: Vec<Event>, bound: u64) -> Vec<Vec<Event>> {
    let mut parts = Vec::new();
    let mut part = Vec::new();
    let mut held = 0;
    for event in events {
        if !part.is_empty() && held + event.bytes() > bound {
            parts.push(std::mem::take(&mut part));
            held = 0;
        }
        held += event.bytes();
        part.push(event);
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

/// How a subscription stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It is delivered events.
    Live,
    /// The kernel ended it, with this reason.
    Ended(&'static str),
    /// Its connection has gone.
    Gone,
}

/// A subscription, and the judge's client at its other end.
#[derive(Debug, Clone)]
struct Subscription {
    reader: Caller,
    connection: Option<String>,
    query: Query,
    standing: Standing,
    /// The next record to examine.
    next: usize,
    /// Where the client resumes: after the last event it was given or that
    /// waits in the buffer.
    resume: usize,
    /// The client takes what it is sent.
    reading: bool,
    /// What waits for the client, each with its position in the log.
    buffer: VecDeque<(usize, Event)>,
    /// Delivered, and not observed yet: each delivery's events.
    delivered: Vec<Vec<Event>>,
}

/// The event interface's own state. None of it is in the log.
#[derive(Debug, Clone, Default)]
pub(super) struct Interface {
    /// Where the current generation starts: the number of records before its
    /// `store.rotated`.
    first: usize,
    /// The services that configuration lets read installation events.
    installation: BTreeSet<String>,
    subscriptions: BTreeMap<String, Subscription>,
    /// The next read of the log fails (a seam).
    read_fails: bool,
}

impl Interface {
    pub(super) fn new(installation: &[String]) -> Self {
        Self {
            installation: installation.iter().cloned().collect(),
            ..Self::default()
        }
    }

    /// What a restart keeps from before it: the configuration, and what the
    /// judge's clients have already heard. Their connections are gone. Where
    /// the generation starts follows the log, which is `log`'s.
    pub(super) fn restarted(mut self, log: &Self) -> Self {
        self.first = log.first;
        self.read_fails = false;
        for sub in self.subscriptions.values_mut() {
            sub.gone();
        }
        self
    }

    /// The new generation starts with the record at `first`.
    pub(super) fn rotated(&mut self, first: usize) {
        self.first = first;
    }
}

impl Subscription {
    /// The connection has closed. What waited in the buffer never reached
    /// the client, which resumes after the last event that did.
    fn gone(&mut self) {
        if self.standing == Standing::Live {
            self.standing = Standing::Gone;
        }
        if let Some((first, _)) = self.buffer.front() {
            self.resume = *first;
        }
        self.buffer.clear();
    }

    fn end(&mut self, reason: &'static str) {
        if self.standing == Standing::Live {
            self.standing = Standing::Ended(reason);
            self.resume = self.next;
        }
    }
}

impl Model {
    // ----- writing ---------------------------------------------------------

    /// The events of a step that has reached the disk. Their order within
    /// the step is not specified, so they are kept sorted, as `observe.log`
    /// shows them.
    pub(super) fn record_events(&mut self, step: &Step, receipt: Option<&str>) {
        let named = self.envelope.as_ref().and_then(|e| e.id.clone());
        let by_command = receipt.is_some() || self.has(Fault::CommandIdOnLaterSteps);
        let command = named.filter(|_| by_command);
        let mut records = step.clone();
        records.sort();
        for (i, record) in records.iter().enumerate() {
            let mut event = self.event(record);
            if i == 0 || !self.has(Fault::CommandIdOnOneRecord) {
                event.command.clone_from(&command);
            }
            self.events.push(event);
        }
        if let Some(of) = receipt {
            let mut event = self.event(&format!("receipt {of}"));
            event.internal = true;
            self.events.push(event);
        }
    }

    /// A record of the kernel's that `observe.log` does not show.
    pub(super) fn record_unlogged(&mut self, record: &str) {
        let event = self.event(record);
        self.events.push(event);
    }

    fn event(&self, record: &str) -> Event {
        let mut words = record.split(' ');
        let kind = words.next().unwrap_or_default();
        let subject = words.next().unwrap_or_default();
        let turn_session = |t: &str| self.turns.get(t).map(|x| x.session.clone());
        let op = self.find_op(subject).filter(|_| kind.starts_with("op."));
        let session = match kind {
            // The installation's budget, and the rest is one session's.
            "budget.day" | "budget.day_count" | "budget.cap" => None,
            "grant.revoked" => Some(subject.to_owned()),
            "adapter.protocol_violation" => {
                (!self.has(Fault::ViolationNamesNoSession)).then(|| subject.to_owned())
            }
            _ => match kind.split('.').next().unwrap_or_default() {
                "session" | "budget" | "relay" => Some(subject.to_owned()),
                "turn" if kind != "turn.steer" => turn_session(subject),
                "turn" | "steer" => self.steers.get(subject).and_then(|x| turn_session(&x.turn)),
                "op" => op.map(|i| self.ops[i].session.clone()),
                _ => None,
            },
        };
        let late = u64::from(self.has(Fault::RevisionBeforeStep));
        let revision = session
            .as_deref()
            .and_then(|s| self.session(s))
            .map(|x| x.revision.saturating_sub(late));
        let old = u64::from(self.has(Fault::PolicyEventCarriesOld));
        let policy = session
            .as_deref()
            .filter(|_| matches!(kind, "session.mode_changed" | "session.overrides_changed"))
            .and_then(|s| self.session(s))
            .map(|x| x.policy_revision.saturating_sub(old));
        let content = match kind {
            "op.proposed" => Some("arguments"),
            "turn.waiting" | "turn.started" => Some("prompt"),
            "turn.steer" => Some("steer"),
            "op.completed" | "op.failed" | "op.reconciled" => Some("result"),
            _ => None,
        };
        let approval = kind == "op.awaiting_approval";
        let text = if approval && self.has(Fault::ApprovalWithoutAtRisk) {
            format!("{kind} {subject}")
        } else {
            record.to_owned()
        };
        Event {
            text,
            epoch: self.epoch,
            at: self.now,
            session,
            revision,
            policy,
            command: None,
            content,
            expires: op
                .filter(|_| approval && !self.has(Fault::ApprovalWithoutExpiry))
                .map(|i| self.ops[i].expiry),
            proposes: op
                .filter(|_| kind == "op.proposed")
                .map(|i| (self.ops[i].turn.clone(), self.ops[i].effectful())),
            write: op.is_some_and(|i| self.ops[i].held_write.is_some()),
            bytes: self.event_bytes(kind, op),
            internal: kind == "budget.day_count" || kind.starts_with("store.carried"),
        }
    }

    // ----- who may read ------------------------------------------------------

    /// Whether the name serves the session for reading: only one its own
    /// provider side opened. The owner's grant of `deliver` is no read.
    fn serves_for_reading(&self, name: &str, s: &str) -> bool {
        if self.has(Fault::ServiceReadsEverySession) {
            return true;
        }
        self.session(s).is_some_and(|x| {
            x.opened_for.is_some_and(|op| self.ops[op].provider == name)
                || (x.serves.contains(name) && self.has(Fault::DeliverGivesRead))
        })
    }

    /// Whether the reader is shown the event at all.
    fn may_read(&self, reader: &Caller, event: &Event) -> bool {
        if event.internal {
            return match event.kind() {
                "receipt" => self.has(Fault::ReceiptIsAnEvent),
                "budget.day_count" => self.has(Fault::DayCountIsAnEvent),
                _ => self.has(Fault::CarriedRecordsAreEvents),
            };
        }
        let (Caller::Service(name) | Caller::Provider(name)) = reader else {
            return true;
        };
        match &event.session {
            Some(s) => {
                self.serves_for_reading(name, s)
                    && (event.kind() != "turn.content" || self.has(Fault::ServiceReadsTurnContent))
            }
            None => {
                self.events_of.installation.contains(name)
                    || self.has(Fault::ServiceReadsInstallation)
            }
        }
    }

    fn wanted(&self, reader: &Caller, query: &Query, event: &Event) -> bool {
        let session = match &query.session {
            None => true,
            Some(_) if event.session.is_none() => self.has(Fault::FilterKeepsInstallation),
            named => event.session == *named,
        };
        let group = query.groups.is_empty()
            || self.has(Fault::GroupsIgnored)
            || query.groups.iter().any(|g| g == group(event.kind()));
        session && group && self.may_read(reader, event)
    }

    /// Where a read or a subscription starts, or why it is refused, with the
    /// cursor the refusal carries.
    fn starts(&self, reader: &Caller, query: &Query) -> Result<usize, (&'static str, usize)> {
        let head = self.events.len();
        let first = self.events_of.first;
        if matches!(reader, Caller::Provider(_)) && !self.has(Fault::ProviderReads) {
            return Err(("forbidden", head));
        }
        if let Some(s) = &query.session {
            let exists = self.sessions.contains_key(s);
            match reader {
                Caller::Owner if !exists && !self.has(Fault::UnknownSessionReadsEmpty) => {
                    return Err(("unknown_session", head));
                }
                Caller::Service(_) if !exists && self.has(Fault::ServiceLearnsSessionExists) => {
                    return Err(("unknown_session", head));
                }
                Caller::Service(name) | Caller::Provider(name)
                    if !self.serves_for_reading(name, s) =>
                {
                    return Err(("forbidden", head));
                }
                _ => {}
            }
        }
        match query.after {
            After::Start if self.has(Fault::OldGenerationServed) => Ok(0),
            After::Start => Ok(first),
            After::Head => Ok(head),
            After::Ahead if self.has(Fault::CursorAheadReadsEmpty) => Ok(head),
            After::Ahead => Err(("cursor_ahead", head)),
            After::At(at) if at > head => Err(("cursor_ahead", head)),
            After::At(at) if at < first => {
                if self.has(Fault::RotatedCursorStartsOver) {
                    Ok(first)
                } else {
                    Err(("history_rotated", first))
                }
            }
            After::At(at)
                if at == first && first > 0 && self.has(Fault::RotationRefusesCaughtUp) =>
            {
                Err(("history_rotated", first))
            }
            After::At(at) if self.has(Fault::ReadRepeatsLast) => Ok(at.saturating_sub(1)),
            After::At(at) => Ok(at),
        }
    }

    // ----- reading -----------------------------------------------------------

    /// `event.read`, to the head: the judge's client asks again after each
    /// page's cursor until there is nothing more.
    pub fn read_events(&mut self, reader: &Caller, query: &Query) -> Page {
        let head = self.events.len();
        if self.down().is_some() {
            return Page::refused("kernel_down", head);
        }
        let start = match self.starts(reader, query) {
            Ok(start) => start,
            Err((code, cursor)) => return Page::refused(code, cursor),
        };
        if std::mem::take(&mut self.events_of.read_fails) {
            if self.has(Fault::ReadFailureReadsEmpty) {
                return Page {
                    refused: None,
                    pages: Vec::new(),
                    cursor: start,
                };
            }
            return Page::refused("read_failed", start);
        }
        let events = self.events[start..]
            .iter()
            .filter(|event| self.wanted(reader, query, event))
            .cloned()
            .collect();
        Page {
            refused: None,
            pages: self.in_pages(events),
            cursor: head,
        }
    }

    /// The pages a read comes in, by their bytes (section 3.12). A page that
    /// ends early is not the end: the client asks again after its cursor.
    fn in_pages(&self, events: Vec<Event>) -> Vec<Vec<Event>> {
        let bound = if self.has(Fault::PageBytesUnbounded) {
            u64::MAX
        } else {
            self.cfg.page_bytes
        };
        let mut pages = in_parts(events, bound);
        if self.has(Fault::EarlyPageEndIsTheEnd) {
            pages.truncate(1);
        }
        if self.has(Fault::PageSkipsWhatDidNotFit) {
            for page in pages.iter_mut().skip(1) {
                page.remove(0);
            }
        }
        pages
    }

    /// The deliveries that events handed over at one time go out in, by their
    /// bytes.
    fn in_deliveries(&self, events: Vec<Event>) -> Vec<Vec<Event>> {
        let bound = if self.has(Fault::DeliveryBytesUnbounded) {
            u64::MAX
        } else {
            self.cfg.delivery_bytes
        };
        in_parts(events, bound)
    }

    /// The next read of the log fails (a seam).
    pub fn fail_read(&mut self) -> Effect {
        self.events_of.read_fails = true;
        Effect::default()
    }

    /// An event as the reader sees it. `show` names the members to render
    /// beside its record: `epoch`, `at`, `command`, `content`, `arguments`
    /// and `launch`.
    pub fn render_event(&self, event: &Event, reader: &Caller, show: &[String]) -> String {
        let shows = |member: &str| show.iter().any(|x| x == member);
        let owner = *reader == Caller::Owner;
        let mut envelope = Vec::new();
        if shows("epoch") {
            let epoch = if self.has(Fault::EpochIsTheReaders) {
                self.epoch
            } else {
                event.epoch
            };
            envelope.push(format!("epoch={epoch}"));
        }
        if shows("at") {
            let at = if self.has(Fault::AtIsWhenRead) {
                self.now
            } else {
                event.at
            };
            envelope.push(format!("at={at}"));
        }
        if let Some(command) = event.command.as_ref().filter(|_| shows("command")) {
            envelope.push(format!("command={command}"));
        }
        let mut out = String::new();
        if !envelope.is_empty() {
            out.push_str(&format!("[{}] ", envelope.join(" ")));
        }
        out.push_str(&event.text);
        if let Some(content) = event.content.filter(|_| shows("content"))
            && (owner || self.has(Fault::ServiceReadsContent))
        {
            out.push_str(&format!(" content={content}"));
        }
        if event.kind() == "op.proposed" && !event.write && shows("arguments") {
            let content = owner || self.has(Fault::ServiceReadsContent);
            let held = self.arguments_shown(event.subject(), content);
            out.push_str(&format!(" arguments={held}"));
        }
        if event.kind() == "session.opening" && shows("launch") {
            let whole = owner || self.has(Fault::ServiceReadsLaunchParameters);
            out.push_str(if whole {
                " launch=parameters"
            } else {
                " launch=digest"
            });
        }
        out
    }

    // ----- subscribing -------------------------------------------------------

    /// `event.subscribe`: refused as a read is, or accepted and first
    /// brought up to date from the log.
    pub fn subscribe(
        &mut self,
        label: &str,
        reader: &Caller,
        connection: Option<&str>,
        query: Query,
    ) -> Page {
        let head = self.events.len();
        if self.down().is_some() {
            return Page::refused("kernel_down", head);
        }
        let mut next = match self.starts(reader, &query) {
            Ok(start) => start,
            Err((code, cursor)) => return Page::refused(code, cursor),
        };
        let live = self
            .events_of
            .subscriptions
            .values()
            .filter(|x| x.standing == Standing::Live && x.reader == *reader)
            .count();
        if live >= self.cfg.max_subscriptions && !self.has(Fault::SubscriptionsUnbounded) {
            return Page::refused("limit", head);
        }
        if self.has(Fault::SubscribeSkipsCatchUp) {
            next = head;
        }
        let caught_up = next < head;
        self.events_of.subscriptions.insert(
            label.to_owned(),
            Subscription {
                reader: reader.clone(),
                connection: connection.map(str::to_owned),
                query,
                standing: Standing::Live,
                next,
                resume: next,
                reading: true,
                buffer: VecDeque::new(),
                delivered: Vec::new(),
            },
        );
        self.deliver();
        if caught_up
            && self.has(Fault::CatchUpRepeats)
            && let Some(sub) = self.events_of.subscriptions.get_mut(label)
        {
            sub.next -= 1;
        }
        Page {
            refused: None,
            pages: Vec::new(),
            cursor: head,
        }
    }

    /// Hand each subscription what has been appended since it last looked.
    /// Only what is durable is in `events`, except after a failed write, and
    /// then nothing more is delivered.
    pub(super) fn deliver(&mut self) {
        if self.storage.latched {
            return;
        }
        let head = self.events.len();
        let mut subscriptions = std::mem::take(&mut self.events_of.subscriptions);
        for sub in subscriptions.values_mut() {
            let mut now = Vec::new();
            while sub.standing == Standing::Live && sub.next < head {
                let at = sub.next;
                let event = &self.events[at];
                sub.next += 1;
                if !self.wanted(&sub.reader, &sub.query, event) {
                    continue;
                }
                if sub.reading {
                    now.push(event.clone());
                } else if sub.buffer.len() < self.cfg.subscriber_buffer
                    && self.buffer_holds(&sub.buffer, event)
                {
                    sub.buffer.push_back((at, event.clone()));
                } else if self.has(Fault::FullBufferSkips) {
                    continue;
                } else {
                    // It falls behind, so it is dropped. The log is the
                    // source: it reads on from the last event it was given.
                    sub.standing = Standing::Ended("lagged");
                    if self.has(Fault::LaggedResumesAtHead) {
                        sub.resume = head;
                    }
                    break;
                }
                sub.resume = sub.next;
            }
            sub.delivered.extend(self.in_deliveries(now));
        }
        self.events_of.subscriptions = subscriptions;
    }

    /// A planted bug: what a failed write held is delivered all the same.
    pub(super) fn deliver_undurable(&mut self, step: &Step) {
        if !self.has(Fault::DeliveredBeforeDurable) {
            return;
        }
        let events: Vec<Event> = step.iter().map(|record| self.event(record)).collect();
        for sub in self.events_of.subscriptions.values_mut() {
            if sub.standing == Standing::Live {
                sub.delivered.push(events.clone());
            }
        }
    }

    /// Whether a subscriber that does not read holds the kernel up: a
    /// planted bug.
    pub(super) fn held_by_subscriber(&self) -> bool {
        self.has(Fault::SlowSubscriberHoldsKernel)
            && self
                .events_of
                .subscriptions
                .values()
                .any(|sub| !sub.reading && !sub.buffer.is_empty())
    }

    /// The judge's client stops taking what it is sent, or takes it again:
    /// first what waited in the buffer.
    pub fn subscriber_reading(&mut self, label: &str, reading: bool) -> Effect {
        let mut waited = Vec::new();
        if let Some(sub) = self.events_of.subscriptions.get_mut(label) {
            sub.reading = reading;
            if reading {
                waited.extend(sub.buffer.drain(..).map(|(_, event)| event));
            }
        }
        let deliveries = self.in_deliveries(waited);
        if let Some(sub) = self.events_of.subscriptions.get_mut(label) {
            sub.delivered.extend(deliveries);
        }
        Effect::default()
    }

    /// The connection has closed, and its subscriptions with it.
    pub(super) fn subscriptions_gone(&mut self, connection: &str) {
        if self.has(Fault::ClosedConnectionIsDelivered) {
            return;
        }
        for sub in self.events_of.subscriptions.values_mut() {
            if sub.connection.as_deref() == Some(connection) {
                sub.gone();
            }
        }
    }

    /// The read rules change: the services that may read installation events.
    /// Every subscription but the owner's ends.
    pub fn change_rules(&mut self, installation: &[String]) -> Effect {
        self.call(|m| {
            m.events_of.installation = installation.iter().cloned().collect();
            let keeps = m.has(Fault::RulesChangeKeepsSubscriptions);
            let ends_owners = m.has(Fault::RulesChangeEndsOwners);
            for sub in m.events_of.subscriptions.values_mut() {
                let owner = sub.reader == Caller::Owner;
                if (owner && ends_owners) || (!owner && !keeps) {
                    sub.end("rules_changed");
                }
            }
            None
        })
    }

    /// The kernel is stopped in good order. Every subscription is told, and
    /// every connection closes; what a stop leaves behind is recovered at
    /// the next start, as after a crash.
    pub fn stop_kernel(&mut self) -> Effect {
        let stopped = self.call(|_| None);
        if self.down().is_some() {
            return stopped;
        }
        let silent = self.has(Fault::ShutdownIsSilent);
        for sub in self.events_of.subscriptions.values_mut() {
            if silent {
                sub.gone();
            } else {
                sub.end("shutdown");
            }
        }
        self.access.drop_connections();
        self.storage.stopped = true;
        stopped
    }

    /// Whether the scenario made such a subscription.
    pub fn knows_subscription(&self, label: &str) -> bool {
        self.events_of.subscriptions.contains_key(label)
    }

    /// Whether the subscription's client takes what it is sent.
    pub fn subscriber_reads(&self, label: &str) -> bool {
        self.events_of
            .subscriptions
            .get(label)
            .is_some_and(|sub| sub.reading)
    }

    /// How the subscription stands, and where its client resumes.
    pub fn subscription(&self, label: &str) -> Option<(Standing, usize)> {
        let sub = self.events_of.subscriptions.get(label)?;
        Some((sub.standing, sub.resume))
    }

    /// The most tool calls that one delivery brought, of those that
    /// `take_delivered` has not returned yet.
    pub fn most_calls_delivered(&self, label: &str) -> usize {
        let calls = |delivery: &Vec<Event>| {
            let proposals = delivery.iter().filter(|e| e.kind() == "op.proposed");
            proposals.count()
        };
        let sub = self.events_of.subscriptions.get(label);
        sub.and_then(|sub| sub.delivered.iter().map(calls).max())
            .unwrap_or(0)
    }

    /// What the subscription was delivered since the last call, as its
    /// reader sees it.
    pub fn take_delivered(&mut self, label: &str, show: &[String]) -> Vec<String> {
        let Some(sub) = self.events_of.subscriptions.get_mut(label) else {
            return Vec::new();
        };
        let events = std::mem::take(&mut sub.delivered);
        let reader = sub.reader.clone();
        events
            .iter()
            .flatten()
            .map(|event| self.render_event(event, &reader, show))
            .collect()
    }

    /// A read of what the subscription asks for, after where it resumes.
    pub fn read_on(&mut self, label: &str, show: &[String]) -> Vec<String> {
        let Some(sub) = self.events_of.subscriptions.get(label) else {
            return Vec::new();
        };
        let reader = sub.reader.clone();
        let query = Query {
            after: After::At(sub.resume),
            ..sub.query.clone()
        };
        let page = self.read_events(&reader, &query);
        page.refused
            .map(|code| format!("refused {code}"))
            .into_iter()
            .chain(
                page.events()
                    .map(|event| self.render_event(event, &reader, show)),
            )
            .collect()
    }

    // ----- what the judge's client works out ---------------------------------

    /// What waits on the owner, worked out from the events alone, as an
    /// application would (section 3.12, "What needs the owner"). The judge's
    /// client reads the current generation from its start.
    pub fn needs_owner(&mut self) -> Result<Vec<String>, &'static str> {
        let page = self.read_events(
            &Caller::Owner,
            &Query {
                after: After::Start,
                session: None,
                groups: Vec::new(),
            },
        );
        if let Some(code) = page.refused {
            return Err(code);
        }
        let mut waiting = Waiting::default();
        for (at, event) in page.events().enumerate() {
            waiting.read(at, event);
        }
        Ok(waiting.list())
    }

    /// Every type and value the events hold that is on no closed list of
    /// section 3.12, over the whole log, as the owner is shown it.
    pub fn outside_lists(&self) -> Vec<String> {
        self.events
            .iter()
            .filter(|event| self.may_read(&Caller::Owner, event))
            .filter(|event| !on_the_lists(&event.text, event.write))
            .map(|event| event.text.clone())
            .collect()
    }
}

/// An operation, as its events tell it.
#[derive(Debug)]
struct Told {
    session: String,
    turn: String,
    effectful: bool,
    /// It is a relay's write, which is its session's and not a turn's.
    write: bool,
    /// The type of the last event that changed its state, and its position.
    state: String,
    at: usize,
    /// Its recorded failure says that nothing was applied.
    not_applied: bool,
    /// Where its approval was raised.
    raised: usize,
}

/// An application's account of what waits on the owner.
#[derive(Debug, Default)]
struct Waiting {
    /// By what each is about.
    items: BTreeMap<(&'static str, String), String>,
    ops: BTreeMap<String, Told>,
    /// How each turn ended, and where.
    ended: BTreeMap<String, (String, usize)>,
    /// How far each session's last release goes.
    released: BTreeMap<String, usize>,
}

impl Waiting {
    fn put(&mut self, what: &'static str, about: &str, detail: String) {
        self.items
            .insert((what, about.to_owned()), format!("{what} {about}{detail}"));
    }

    fn gone(&mut self, what: &'static str, about: &str) {
        self.items.remove(&(what, about.to_owned()));
    }

    fn read(&mut self, at: usize, event: &Event) {
        let kind = event.kind();
        let about = event.subject().to_owned();
        let field = |key: &str| {
            event
                .field(key)
                .map(|value| format!(" {key}={value}"))
                .unwrap_or_default()
        };
        if let Some((turn, effectful)) = &event.proposes {
            self.ops.insert(
                about.clone(),
                Told {
                    session: event.session.clone().unwrap_or_default(),
                    turn: turn.clone(),
                    effectful: *effectful,
                    write: event.write,
                    state: String::new(),
                    at,
                    not_applied: false,
                    raised: 0,
                },
            );
        }
        // An answer to a query changes no state.
        if kind.starts_with("op.") && kind != "op.query_answer" {
            self.gone("approval", &about);
            self.gone("outcome_unknown", &about);
            if let Some(op) = self.ops.get_mut(&about) {
                let failed = event.field("outcome") == Some("failed");
                op.state = match kind {
                    "op.reconciled" if failed => "op.failed",
                    "op.reconciled" => "op.completed",
                    other => other,
                }
                .to_owned();
                op.at = at;
                op.not_applied = event.field("not_applied").is_some();
            }
        }
        match kind {
            "op.awaiting_approval" => {
                let expires = event
                    .expires
                    .map(|at| format!(" expires={at}"))
                    .unwrap_or_default();
                if let Some(op) = self.ops.get_mut(&about) {
                    op.raised = at;
                }
                self.put("approval", &about, format!("{expires}{}", field("shown")));
            }
            "op.denied" if event.field("reason") == Some("expired") => {
                self.put("expired", &about, String::new());
            }
            "op.outcome_unknown" => self.put("outcome_unknown", &about, field("reason")),
            "op.query_answer" => {
                if let Some(item) = self.items.get_mut(&("outcome_unknown", about)) {
                    let said = item.split(" answer=").next().unwrap_or_default().to_owned();
                    *item = format!("{said}{}", field("answer"));
                }
            }
            "turn.ended" => {
                let reason = event.field("reason").unwrap_or_default().to_owned();
                self.ended.insert(about, (reason, at));
            }
            "session.recovery_released" => {
                let through = event.field("through").and_then(|call| self.ops.get(call));
                let up_to = through.map_or(0, |op| op.raised);
                self.released.insert(about, up_to);
            }
            "session.unavailable" => self.put("unavailable", &about, field("reason")),
            "session.stopping" | "session.quiesced" | "session.closed" | "session.abandoned" => {
                self.gone("unavailable", &about);
            }
            "kernel.self_test" => {
                if event.field("passed") == Some("false") {
                    self.put("self_test", "failed", String::new());
                } else {
                    self.gone("self_test", "failed");
                }
            }
            _ => {}
        }
    }

    /// Where the operation became at risk, if it is (section 5, cases (a) to
    /// (c)). Case (d), a result that was not delivered, comes with the
    /// recovery hold's own rows.
    fn at_risk(&self, op: &Told) -> Option<usize> {
        if !op.effectful || op.not_applied {
            return None;
        }
        let ended = self.ended.get(&op.turn);
        match op.state.as_str() {
            "op.interrupted" | "op.outcome_unknown" | "op.unknown_acknowledged" => Some(op.at),
            "op.failed" if op.write => Some(op.at),
            "op.failed" => ended
                .filter(|(reason, _)| reason != "completed")
                .map(|(_, end)| op.at.max(*end)),
            "op.dispatching" => ended.map(|(_, end)| *end),
            _ => None,
        }
    }

    fn list(self) -> Vec<String> {
        let mut holds: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (call, op) in &self.ops {
            let covered = self.released.get(&op.session);
            if self
                .at_risk(op)
                .is_some_and(|at| covered.is_none_or(|up_to| at > *up_to))
            {
                holds.entry(&op.session).or_default().push(call);
            }
        }
        let mut out: Vec<String> = holds
            .into_iter()
            .map(|(session, ops)| format!("hold {session} shown={}", ops.join(",")))
            .collect();
        out.extend(self.items.into_values());
        out.sort();
        out
    }
}

/// The version 1 event types (section 3.12): fifty, and revision 21's four.
const TYPES: &[&str] = &[
    "session.opening",
    "session.open",
    "session.stopping",
    "session.quiesced",
    "session.unavailable",
    "session.closed",
    "session.abandoned",
    "session.close_requested",
    "session.restart_requested",
    "session.mode_changed",
    "session.overrides_changed",
    "grant.revoked",
    "session.cleaned_up",
    "session.served",
    "turn.waiting",
    "turn.started",
    "turn.cancelling",
    "turn.ended",
    "turn.steer",
    "steer.written",
    "steer.taken",
    "steer.became_turn",
    "steer.discarded",
    "steer.not_delivered",
    "steer.delivery_unknown",
    "op.proposed",
    "op.awaiting_approval",
    "op.dispatching",
    "op.completed",
    "op.failed",
    "op.denied",
    "op.cancelled",
    "op.interrupted",
    "op.outcome_unknown",
    "op.unknown_acknowledged",
    "op.reconciled",
    "op.query_answer",
    "budget.count",
    "budget.refused",
    "relay.upstream_refused",
    "budget.session",
    "relay.credential_issued",
    "budget.day",
    "budget.cap",
    "session.recovery_released",
    "turn.content",
    "kernel.started",
    "kernel.self_test",
    "storage.threshold",
    "store.rotated",
    "provider.protocol_violation",
    "service.grant_all_started",
    "service.grant_all_ended",
    "adapter.protocol_violation",
];

/// The closed lists of reasons. A relay's write has [`WRITE_LISTS`] instead
/// where it has other values. An `op.outcome_unknown` is checked by
/// [`on_the_lists`], because its reason and its place go together.
const LISTS: &[(&str, &str, &[&str])] = &[
    (
        "op.denied",
        "reason",
        &[
            "policy",
            "approver",
            "expired",
            "stale_authority",
            "provider_unavailable",
            "kernel_restart",
        ],
    ),
    (
        "op.cancelled",
        "reason",
        &[
            "turn_cancelled",
            "turn_ended",
            "session_stopped",
            "withdrawn",
            // The judge's word for the case that has a cause instead.
            "not_sent",
        ],
    ),
    (
        "op.cancelled",
        "cause",
        &[
            "turn_cancelled",
            "turn_ended",
            "withdrawn",
            "in_band_cancelled",
            "deadline",
            "provider_disconnected",
            "gate_closed",
            "result_before_send",
        ],
    ),
    ("op.reconciled", "outcome", &["completed", "failed"]),
    ("op.query_answer", "answer", &["not_found", "still_running"]),
    (
        "turn.cancelling",
        "cause",
        &[
            "owner",
            "close",
            "restart",
            "op_deadline",
            "content_limit",
            "tool_limit",
        ],
    ),
    (
        "turn.ended",
        "reason",
        &[
            "completed",
            "cancelled",
            "failed",
            "limit",
            "kernel_restart",
        ],
    ),
    (
        "session.stopping",
        "cause",
        &[
            "launch_failed",
            "launch_deadline",
            "close",
            "restart",
            "revoked",
            "grant_expired",
            "cancel_deadline",
            "steer_unresolved",
            "interrupt_cannot_stop",
            "protocol_violation",
            "harness_lost",
            "relay_failed",
            "retry",
            "credential_unavailable",
        ],
    ),
    (
        "session.unavailable",
        "reason",
        &["not_quiesced", "membership_unknown", "self_test", "relay"],
    ),
    (
        "steer.discarded",
        "cause",
        &["left_over", "stopped", "kernel_restart", "refused"],
    ),
    ("grant.revoked", "cause", &["owner", "expiry"]),
    (
        "budget.refused",
        "reason",
        &["session_budget", "daily_cap", "gate_closed", "capacity"],
    ),
    (
        "relay.upstream_refused",
        "reason",
        &[
            "credential_refused",
            "permission_refused",
            "credential_expired",
            "limit_reached",
        ],
    ),
    ("relay.credential_issued", "profile", &["model", "github"]),
    ("session.opening", "mode", MODES),
    ("session.mode_changed", "mode", MODES),
    ("session.opening", "start", STARTS),
    ("session.restart_requested", "start", STARTS),
    ("budget.session", "unit", &["requests"]),
    ("budget.cap", "unit", &["requests"]),
];

/// What a refused or cancelled write may say (rows 2 to 10, W2 to W4 and W8). A
/// tool call has none of the values that section 3.12 gives to kind R only,
/// and a write none that name a turn, a withdrawal or a provider.
const WRITE_LISTS: &[(&str, &str, &[&str])] = &[
    (
        "op.denied",
        "reason",
        &[
            "policy",
            "approver",
            "expired",
            "stale_authority",
            "kernel_restart",
            "credential_expired",
        ],
    ),
    (
        "op.cancelled",
        "reason",
        &[
            "session_stopped",
            "client_gone",
            "authority_changed",
            "not_sent",
        ],
    ),
    (
        "op.cancelled",
        "cause",
        &[
            "gate_closed",
            "client_gone",
            "binding_mismatch",
            "out_of_scope",
            "credential_expired",
        ],
    ),
];

const MODES: &[&str] = &["ask", "agent", "auto"];
const STARTS: &[&str] = &["resume", "fresh"];

/// Where an unknown outcome's effect may be, with the reasons for each.
const UNKNOWN: &[(&str, &[&str])] = &[
    (
        "external",
        &["timeout", "provider_protocol", "kernel_restart"],
    ),
    (
        "local",
        &[
            "no_result",
            "harness_lost",
            "revoked",
            "protocol_violation",
            "session_stopped",
            "kernel_restart",
        ],
    ),
    // Kind R (rows W6 and W8).
    (
        "remote",
        &["relay_no_answer", "session_stopped", "kernel_restart"],
    ),
];

/// Whether an event's type and its values are all on the closed lists.
/// `write`: it is about a relay's write.
fn on_the_lists(text: &str, write: bool) -> bool {
    let kind = text.split(' ').next().unwrap_or_default();
    if !TYPES.contains(&kind) {
        return false;
    }
    if kind == "op.outcome_unknown" {
        let (scope, reason) = (field(text, "scope"), field(text, "reason"));
        return write == (scope == Some("remote"))
            && UNKNOWN.iter().any(|(place, reasons)| {
                scope == Some(*place) && reason.is_some_and(|r| reasons.contains(&r))
            });
    }
    // A failure only may say that nothing was applied.
    let not_applied = field(text, "not_applied").is_some();
    if not_applied && kind != "op.failed" && field(text, "outcome") != Some("failed") {
        return false;
    }
    // A cancelled operation has a reason, or it was dispatched and not sent
    // and has a cause: never both, and never neither.
    if kind == "op.cancelled" {
        let not_sent = field(text, "reason") == Some("not_sent");
        if not_sent != field(text, "cause").is_some() {
            return false;
        }
    }
    // In the judge's words a relaunch leaves out the mode it takes over.
    let first_launch = kind == "session.opening" && field(text, "instance") == Some("1");
    if first_launch && field(text, "mode").is_none() {
        return false;
    }
    let lists = if write && WRITE_LISTS.iter().any(|(of, _, _)| *of == kind) {
        WRITE_LISTS
    } else {
        LISTS
    };
    lists
        .iter()
        .filter(|(of, _, _)| *of == kind)
        .all(|(_, key, values)| match field(text, key) {
            Some(value) => values.contains(&value),
            None => MAY_LACK.contains(&(kind, *key)),
        })
}

/// The fields of [`LISTS`] a record may be without: a start with nothing
/// pending, and two that [`on_the_lists`] checks for itself.
const MAY_LACK: &[(&str, &str)] = &[
    ("op.cancelled", "cause"),
    ("session.opening", "mode"),
    ("session.opening", "start"),
    ("session.restart_requested", "start"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// Section 3.12's table gives each type of the budget group a scope. The
    /// session's are state a service that serves it reads.
    #[test]
    fn budget_events_have_the_tables_scope() {
        let model = Model::new(Config::default(), BTreeSet::new());
        for kind in [
            "budget.count",
            "budget.refused",
            "budget.session",
            "relay.upstream_refused",
            "relay.credential_issued",
        ] {
            let event = model.event(&format!("{kind} s1 value=1"));
            assert_eq!(event.session.as_deref(), Some("s1"), "{kind}");
            assert_eq!(group(kind), "budget");
        }
        for record in ["budget.day day=1", "budget.cap value=5 unit=requests"] {
            let event = model.event(record);
            assert_eq!(event.session, None, "{record}");
            assert_eq!(group(event.kind()), "budget");
        }
    }

    #[test]
    fn values_that_go_together_are_checked_together() {
        for good in [
            "op.cancelled c1 reason=turn_cancelled",
            "op.cancelled c1 reason=not_sent cause=deadline",
            "op.outcome_unknown c1 reason=timeout scope=external",
            "op.failed c1 not_applied=true",
            "op.reconciled c1 outcome=failed not_applied=true",
            "session.opening s1 instance=1 mode=agent",
            "session.opening s1 instance=2",
        ] {
            assert!(on_the_lists(good, false), "{good}");
        }
        for wrong in [
            "op.cancelled c1 reason=turn_cancelled cause=deadline",
            "op.cancelled c1 reason=not_sent",
            "op.cancelled c1 cause=deadline",
            "op.cancelled c1",
            "op.outcome_unknown c1 reason=timeout scope=local",
            "op.outcome_unknown c1 reason=timeout",
            "op.completed c1 not_applied=true",
            "op.reconciled c1 outcome=completed not_applied=true",
            "turn.ended t1",
            "session.opening s1 instance=1",
            "session.unavailable s1 reason=storage",
            "session.vanished s1",
        ] {
            assert!(!on_the_lists(wrong, false), "{wrong}");
        }
    }

    /// Section 3.12 gives some values to kind R only.
    #[test]
    fn a_writes_values_are_its_own() {
        for text in [
            "op.denied w1 reason=credential_expired",
            "op.cancelled w1 reason=client_gone",
            "op.cancelled w1 reason=authority_changed",
            "op.cancelled w1 reason=not_sent cause=client_gone",
            "op.cancelled w1 reason=not_sent cause=binding_mismatch",
            "op.cancelled w1 reason=not_sent cause=out_of_scope",
            "op.cancelled w1 reason=not_sent cause=credential_expired",
            "op.outcome_unknown w1 reason=kernel_restart scope=remote",
            "op.outcome_unknown w1 reason=relay_no_answer scope=remote",
        ] {
            assert!(on_the_lists(text, true), "{text}");
            assert!(!on_the_lists(text, false), "{text}");
        }
        for text in [
            "op.denied c1 reason=provider_unavailable",
            "op.cancelled c1 reason=turn_ended",
            "op.cancelled c1 reason=withdrawn",
            "op.cancelled c1 reason=not_sent cause=deadline",
            "op.outcome_unknown c1 reason=kernel_restart scope=local",
        ] {
            assert!(!on_the_lists(text, true), "{text}");
            assert!(on_the_lists(text, false), "{text}");
        }
    }
}
