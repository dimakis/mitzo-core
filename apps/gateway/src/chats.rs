//! Each chat's name and when the owner last wrote in it (application spec,
//! section 4.4), for the sessions list.
//!
//! The kernel's current-state read carries neither, and folding the log on
//! every request would cost a read from the start. So the gateway keeps them
//! in its derived index: [`Chats`] is applied by the Needs-you follower
//! (`needs_you::follow`) to the same events, stored in the same write and
//! with the same cursor (section 3.3: the kernel-derived indexes advance
//! together).
//!
//! Applying is idempotent: a first input is kept once set, and the last
//! input time only grows. So when the follower starts again from the start
//! of the log the kernel still serves (after a rotation, or a new format of
//! the Needs-you fold), these are kept and the events are applied again over
//! them: a name whose first input is no longer in the log survives. Only a
//! log that is not the one they were built from drops them.
//!
//! **The naming function** (section 4.4, one function on every surface): the
//! name the owner gave the chat, then its work item's title, then the first
//! line of its first input. The gateway has no source yet for the first two,
//! so a name is the first line of the first input, or `Chat <session>`.
//!
//! **Where each turn starts** (sections 3.3 and 4.5): the kernel reads its
//! log only forwards from a cursor, so a phone opening a long chat at its end
//! needs to know where its last turns begin. Each chat keeps its turn starts,
//! oldest first ([`TurnStart`]): a turn with its own input begins at its
//! `turn.waiting`, or at its `turn.started` when it never waited. A turn made
//! from a leftover steer (`turn.started` with `from_steer`) is no page
//! boundary: its input is the steer, already shown in the turn before. Each
//! start carries the cursor of the event just before it in the log, as the
//! follower read it, so a read of the session's events after that cursor
//! begins exactly at the turn: no gap and no duplicate. A start is added only
//! after the last one known, so applying the log again adds nothing; and the
//! list is kept to [`TURNS_MAX`] by dropping every other one of its older
//! half, so pages of older turns grow and no turn is ever split.
//!
//! **Which sessions are background runs** (section 4.8, slice 4a): the
//! Pipelines tab lists them, and the chat list leaves them out. The kernel
//! records who opened a session, but a service cannot open one: the owner's
//! own tools do, and grant the service `deliver`. So [`Chats::run`] is a
//! stand-in until the kernel records a run's origin. A session is a run of
//! service `x` when all of this is known from the log:
//! - the owner opened it, but not from the application
//!   ([`opened_in_app`]);
//! - its first input came from `x`;
//! - the owner has never written in it.
//!
//! What the index does not know makes a session a chat, so a chat is never
//! hidden: one whose opening the log no longer held when it was read is a
//! chat, and any input of the owner's makes a run a chat for good.

use std::collections::BTreeMap;

use mitzo_client_events::event::{CredentialProfile, Event};
use mitzo_client_events::{
    Cursor, LoggedEvent, Name, Origin, Position, Principal, SessionId, TurnId,
};
use serde::{Deserialize, Serialize};

/// The longest name, in characters. A longer first line is cut and ends
/// with `…`.
pub const NAME_MAX: usize = 80;

/// The most turn starts kept for one chat. Past it, every other one of the
/// older half is dropped: older pages hold more turns, and every turn still
/// begins a page or lies whole inside one.
pub const TURNS_MAX: usize = 512;

/// Where one turn begins in the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnStart {
    /// The turn's first event: its `turn.waiting`, or its `turn.started`.
    pub at: Position,
    /// The event just before it in the log (or the start of the log): read
    /// the session's events after this to begin at the turn.
    pub after: Cursor,
    /// The turn, so that its `turn.started` after a `turn.waiting` adds
    /// nothing.
    pub turn: TurnId,
}

/// The model account a chat writes with, from one place in the log on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountFrom {
    /// Where its credential was issued to a launch.
    pub at: Position,
    /// The account's label.
    pub account: String,
}

/// Where a chat's name comes from, in the order the naming function tries
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameSource {
    /// The name the owner gave it. Not produced yet.
    Owner,
    /// Its work item's title. Not produced yet.
    WorkItem,
    /// The first line of its first input.
    FirstInput,
    /// No input yet, or none still known: `Chat <session>`.
    Number,
}

/// One chat's part of the index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    /// The name from its first input, already cut to [`NAME_MAX`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_input: Option<String>,
    /// The kernel's clock at the owner's latest input, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_input_at: Option<u64>,
    /// Where its turns start, oldest first, at most [`TURNS_MAX`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<TurnStart>,
    /// Its first launch was read, and the owner opened it with something
    /// other than the application. `false` also when that is not known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opened_outside_app: bool,
    /// Who its first input came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_from: Option<Origin>,
    /// The kernel's clock at its latest input, whoever wrote it, or turn's
    /// end, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<u64>,
    /// Its model accounts, oldest first: one entry for each change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<AccountFrom>,
}

/// Whether a `session.open` with this command ID was made in the
/// application: its client names every command it makes with a bare UUID
/// (`apps/client/src/data/open/store.ts`), and always has. Any other tool of
/// the owner's names its commands some other way, as the memory-maintenance
/// set-up does (`shadow-…`, `scripts/shadow-run/kernel_owner.py`); one that
/// used bare UUIDs would only have its sessions listed as chats.
pub fn opened_in_app(command_id: &str) -> bool {
    let b = command_id.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

impl Chat {
    /// Something happened in it at `at`: its last activity only grows.
    fn active_at(&mut self, at: u64) {
        self.last_activity_at = self.last_activity_at.max(Some(at));
    }

    /// Adds the account of a launch at `at`, if it is not the one in force.
    /// One at or before the last known (the log applied again) adds nothing.
    /// `true` if it added one.
    fn add_account(&mut self, at: Position, account: &str) -> bool {
        let new = self
            .accounts
            .last()
            .is_none_or(|last| at > last.at && account != last.account);
        if new {
            self.accounts.push(AccountFrom {
                at,
                account: account.to_owned(),
            });
        }
        new
    }

    /// Adds a turn start after the last one known; one at or before it (the
    /// log applied again) or the same turn again (its `turn.started` after
    /// its `turn.waiting`) adds nothing.
    fn add_turn(&mut self, start: TurnStart) {
        if let Some(last) = self.turns.last()
            && (start.at <= last.at || start.turn == last.turn)
        {
            return;
        }
        self.turns.push(start);
        thin(&mut self.turns);
    }
}

/// Keeps `turns` to [`TURNS_MAX`]: drops every other start of the older
/// half, keeping the newer half whole.
fn thin(turns: &mut Vec<TurnStart>) {
    if turns.len() <= TURNS_MAX {
        return;
    }
    let older = turns.len() / 2;
    let mut i: usize = 0;
    turns.retain(|_| {
        let keep = i >= older || i.is_multiple_of(2);
        i += 1;
        keep
    });
}

/// Every chat's name and last owner input, as of the index's cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chats {
    #[serde(default)]
    sessions: BTreeMap<SessionId, Chat>,
}

impl Chats {
    /// Applies one event. An input, a session's first launch and a turn's end
    /// change something:
    /// - the first `turn.waiting` or `turn.started` of any origin with a
    ///   non-empty line names the chat, once;
    /// - an owner's `turn.waiting`, `turn.started` not begun as a steer, or
    ///   `turn.steer` moves the last input time to the event's;
    /// - a `turn.waiting`, or a `turn.started` not begun as a steer, starts a
    ///   turn ([`TurnStart`]); `after` is the cursor of the event before `e`
    ///   in the log, as the follower read it;
    /// - the first launch says whether the application opened the session,
    ///   and the first input who wrote it (what [`Chats::run`] is made of);
    /// - any input and a turn's end move the last activity to the event's
    ///   time;
    /// - a model credential issued to a launch says which account writes from
    ///   there on ([`Chats::account_at`]).
    ///
    /// `true` when it learned something the log gives once (a name, how the
    /// session was opened, who wrote first, a change of account): a change worth writing at once,
    /// since the event may later be rotated out of the log.
    pub fn apply(&mut self, e: &LoggedEvent, after: Cursor) -> bool {
        let Some(session) = &e.session else {
            return false;
        };
        let (origin, prompt, counts, turn) = match &e.event {
            Event::SessionOpening(o) => {
                // Later launches carry the command that made them, not the
                // one that opened the session.
                let outside = o.instance == 1
                    && o.opened_by == Principal::Owner
                    && e.command_id
                        .as_ref()
                        .is_some_and(|c| !opened_in_app(c.as_str()));
                if !outside {
                    return false;
                }
                let chat = self.sessions.entry(session.clone()).or_default();
                return !std::mem::replace(&mut chat.opened_outside_app, true);
            }
            Event::RelayCredentialIssued(c) => {
                return c.profile == CredentialProfile::Model
                    && self
                        .sessions
                        .entry(session.clone())
                        .or_default()
                        .add_account(e.position, &c.label);
            }
            Event::TurnEnded(_) => {
                self.sessions
                    .entry(session.clone())
                    .or_default()
                    .active_at(e.at);
                return false;
            }
            Event::TurnWaiting(t) => (
                &t.origin,
                t.content.as_ref().map(|c| &*c.prompt),
                true,
                Some(&t.turn),
            ),
            Event::TurnStarted(t) => (
                &t.origin,
                t.content.as_ref().map(|c| &*c.prompt),
                t.from_steer.is_none(),
                t.from_steer.is_none().then_some(&t.turn),
            ),
            Event::TurnSteer(s) => (&s.origin, None, true, None),
            _ => return false,
        };
        let chat = self.sessions.entry(session.clone()).or_default();
        if let Some(turn) = turn {
            chat.add_turn(TurnStart {
                at: e.position,
                after,
                turn: turn.clone(),
            });
        }
        chat.active_at(e.at);
        let mut learned = false;
        if chat.first_from.is_none() {
            chat.first_from = Some(origin.clone());
            learned = true;
        }
        if chat.first_input.is_none() {
            chat.first_input = prompt.and_then(first_line);
            learned |= chat.first_input.is_some();
        }
        if counts && *origin == Origin::Owner {
            chat.last_input_at = Some(chat.last_input_at.map_or(e.at, |t| t.max(e.at)));
        }
        learned
    }

    /// Whether [`Chats::apply`] can change anything for `e`: a launch of a
    /// session or its credential, an input to it or a turn's end. The rest (most events, and
    /// all streamed content) are passed over without touching the chats.
    pub fn concerns(e: &LoggedEvent) -> bool {
        e.session.is_some()
            && matches!(
                e.event,
                Event::SessionOpening(_)
                    | Event::RelayCredentialIssued(_)
                    | Event::TurnWaiting(_)
                    | Event::TurnStarted(_)
                    | Event::TurnSteer(_)
                    | Event::TurnEnded(_)
            )
    }

    /// Takes in what an older copy knew: its first input came first, so it
    /// names the chat and says who wrote first; the later of the two last
    /// input times, and of the last activity times, stays; and the
    /// turn starts are the two lists together, in order, each turn once,
    /// the older copy's taken for a start both know (it read the log before
    /// any rotation, so its `after` is the event before the turn).
    pub fn absorb(&mut self, older: Chats) {
        for (session, old) in older.sessions {
            let chat = self.sessions.entry(session).or_default();
            if old.first_input.is_some() {
                chat.first_input = old.first_input;
            }
            if old.first_from.is_some() {
                chat.first_from = old.first_from;
            }
            chat.opened_outside_app |= old.opened_outside_app;
            // `None` is less than any time.
            chat.last_input_at = chat.last_input_at.max(old.last_input_at);
            chat.last_activity_at = chat.last_activity_at.max(old.last_activity_at);
            if !old.turns.is_empty() {
                let mut turns = old.turns;
                turns.append(&mut chat.turns);
                // Stable: of two starts at one position, the older copy's
                // comes first and is the one kept.
                turns.sort_by_key(|t| t.at);
                let mut seen = std::collections::BTreeSet::new();
                turns.retain(|t| seen.insert(t.turn.clone()));
                while turns.len() > TURNS_MAX {
                    thin(&mut turns);
                }
                chat.turns = turns;
            }
            // In order, each change once, whichever copy knew it.
            let mut accounts = old.accounts;
            accounts.append(&mut chat.accounts);
            accounts.sort_by_key(|a| a.at);
            accounts.dedup_by(|later, first| later.account == first.account);
            chat.accounts = accounts;
        }
    }

    /// The service whose background run the session is, or `None` for a
    /// chat (the module's documentation has the rule).
    pub fn run(&self, session: &SessionId) -> Option<&Name> {
        let c = self.get(session)?;
        match &c.first_from {
            Some(Origin::Service(name)) if c.opened_outside_app && c.last_input_at.is_none() => {
                Some(name)
            }
            _ => None,
        }
    }

    /// When the session last had an input, whoever wrote it, or a turn's
    /// end, if the index knows.
    pub fn last_activity_at(&self, session: &SessionId) -> Option<u64> {
        self.get(session).and_then(|c| c.last_activity_at)
    }

    /// The model account that wrote what the session wrote at `at`, if the
    /// index knows.
    pub fn account_at(&self, session: &SessionId, at: Position) -> Option<&str> {
        let accounts = &self.get(session)?.accounts;
        let from = accounts.iter().rev().find(|a| a.at <= at)?;
        Some(&from.account)
    }

    /// The chat's part, if the index knows anything of it.
    pub fn get(&self, session: &SessionId) -> Option<&Chat> {
        self.sessions.get(session)
    }

    /// The naming function.
    pub fn name(&self, session: &SessionId) -> (String, NameSource) {
        match self.get(session).and_then(|c| c.first_input.clone()) {
            Some(name) => (name, NameSource::FirstInput),
            None => (format!("Chat {}", session.as_str()), NameSource::Number),
        }
    }

    /// When the owner last wrote in the chat, if the index knows.
    pub fn last_input_at(&self, session: &SessionId) -> Option<u64> {
        self.get(session).and_then(|c| c.last_input_at)
    }

    /// Where the chat's turns start, oldest first; none for a chat with no
    /// input yet, or one the index has not seen.
    pub fn turns(&self, session: &SessionId) -> &[TurnStart] {
        match self.get(session) {
            Some(c) => &c.turns,
            None => &[],
        }
    }
}

/// The first non-empty line, trimmed, at most [`NAME_MAX`] characters.
fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.chars().count() <= NAME_MAX {
        return Some(line.to_owned());
    }
    let mut cut: String = line.chars().take(NAME_MAX - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    Some(cut)
}

#[cfg(test)]
mod tests {
    use mitzo_client_events::event::{
        InputContent, Mode, RelayCredentialIssued, SessionOpening, StartKind, SteerContent,
        TurnEndReason, TurnEnded, TurnStarted, TurnSteer, TurnWaiting,
    };
    use mitzo_client_events::{CommandId, Digest, Name, Position, SteerId, TurnId};

    use super::*;

    /// Applies one event as the first of the log, for the tests that are
    /// about names and input times.
    trait ApplyFirst {
        fn apply1(&mut self, e: &LoggedEvent) -> bool;
    }

    impl ApplyFirst for Chats {
        fn apply1(&mut self, e: &LoggedEvent) -> bool {
            self.apply(e, Cursor::Start)
        }
    }

    /// A turn's `turn.waiting` (or `turn.started`) for turn `t`.
    fn turn_event(t: u128, waits: bool, from_steer: bool) -> Event {
        if waits {
            Event::TurnWaiting(TurnWaiting {
                turn: TurnId::from_bits(t),
                origin: Origin::Owner,
                input_digest: digest(),
                content: content("go on"),
            })
        } else {
            Event::TurnStarted(TurnStarted {
                turn: TurnId::from_bits(t),
                origin: Origin::Owner,
                from_steer: from_steer.then(|| SteerId::from_bits(t)),
                input_digest: digest(),
                content: content("go on"),
            })
        }
    }

    fn after(n: u64) -> Cursor {
        Cursor::At(Position::new(n, 0))
    }

    #[test]
    fn each_turn_with_its_own_input_starts_once_after_the_event_before_it() {
        let mut c = Chats::default();
        let seven = sid("7");
        // Turn 1 waits (3), then starts (5): it begins at its waiting.
        c.apply(&logged(3, 1, "7", turn_event(1, true, false)), after(2));
        c.apply(&logged(5, 2, "7", turn_event(1, false, false)), after(4));
        // Turn 2 starts without waiting (9), after another session's event (8).
        c.apply(&logged(9, 3, "7", turn_event(2, false, false)), after(8));
        // Turn 3 is made from a leftover steer: no page boundary.
        c.apply(&logged(12, 4, "7", turn_event(3, false, true)), after(11));
        // Another session's turn is its own.
        c.apply(&logged(13, 5, "8", turn_event(4, false, false)), after(12));
        let turns = c.turns(&seven);
        assert_eq!(
            turns
                .iter()
                .map(|t| (t.at, t.after, t.turn.clone()))
                .collect::<Vec<_>>(),
            vec![
                (Position::new(3, 0), after(2), TurnId::from_bits(1)),
                (Position::new(9, 0), after(8), TurnId::from_bits(2)),
            ]
        );
        assert_eq!(c.turns(&sid("8")).len(), 1);
        assert!(c.turns(&sid("9")).is_empty(), "a chat never seen has none");
        // The first event of the log reads after the start.
        let mut first = Chats::default();
        first.apply(
            &logged(0, 1, "7", turn_event(1, true, false)),
            Cursor::Start,
        );
        assert_eq!(first.turns(&seven)[0].after, Cursor::Start);
    }

    #[test]
    fn applying_the_log_again_adds_no_turn() {
        let events: Vec<(LoggedEvent, Cursor)> = (1..=4)
            .map(|t| {
                (
                    logged(t * 10, t, "7", turn_event(u128::from(t), true, false)),
                    after(t * 10 - 1),
                )
            })
            .collect();
        let mut c = Chats::default();
        for (e, a) in &events {
            c.apply(e, *a);
        }
        let once = c.clone();
        // After a rotation the follower reads again from the start: the
        // first event it sees reads after the start, and changes nothing.
        for (i, (e, a)) in events.iter().enumerate() {
            c.apply(e, if i == 0 { Cursor::Start } else { *a });
        }
        assert_eq!(c, once);
        let back: Chats = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, once);
    }

    #[test]
    fn a_long_chat_keeps_its_newer_turns_and_every_other_older_one() {
        let mut c = Chats::default();
        let n = TURNS_MAX as u64 + 1;
        for t in 1..=n {
            c.apply(
                &logged(t * 2, t, "7", turn_event(u128::from(t), false, false)),
                after(t * 2 - 1),
            );
        }
        let turns = c.turns(&sid("7"));
        assert!(turns.len() <= TURNS_MAX);
        // In order, and the newer half whole.
        assert!(turns.windows(2).all(|w| w[0].at < w[1].at));
        let newest: Vec<u64> = turns
            .iter()
            .rev()
            .take(TURNS_MAX / 2)
            .map(|t| t.at.seq)
            .collect();
        let want: Vec<u64> = (0..TURNS_MAX as u64 / 2).map(|i| (n - i) * 2).collect();
        assert_eq!(newest, want);
        // The first turn still begins a page.
        assert_eq!(turns[0].at, Position::new(2, 0));
    }

    #[test]
    fn absorbing_an_older_copy_joins_the_turns_and_keeps_its_cursor() {
        let mut older = Chats::default();
        older.apply(&logged(3, 1, "7", turn_event(1, true, false)), after(2));
        older.apply(&logged(6, 2, "7", turn_event(2, true, false)), after(5));
        // The same log read again after a rotation: turn 2's waiting is the
        // first event left, so it reads after the start; turn 3 is new.
        let mut now = Chats::default();
        now.apply(
            &logged(6, 2, "7", turn_event(2, true, false)),
            Cursor::Start,
        );
        now.apply(&logged(9, 3, "7", turn_event(3, true, false)), after(8));
        now.absorb(older);
        let turns = now.turns(&sid("7"));
        assert_eq!(
            turns
                .iter()
                .map(|t| (t.at.seq, t.after))
                .collect::<Vec<_>>(),
            vec![(3, after(2)), (6, after(5)), (9, after(8))]
        );
    }

    fn digest() -> Digest {
        Digest::new(format!("sha256:{}", "ab".repeat(32))).unwrap()
    }

    fn logged(n: u64, at: u64, session: &str, event: Event) -> LoggedEvent {
        LoggedEvent {
            position: Position::new(n, 0),
            epoch: 1,
            at,
            session: Some(SessionId::new(session).unwrap()),
            session_revision: Some(n),
            command_id: None,
            event,
        }
    }

    fn content(prompt: &str) -> Option<InputContent> {
        Some(InputContent {
            prompt: prompt.into(),
            seed: None,
        })
    }

    fn waiting(origin: Origin, prompt: &str) -> Event {
        Event::TurnWaiting(TurnWaiting {
            turn: TurnId::from_bits(1),
            origin,
            input_digest: digest(),
            content: content(prompt),
        })
    }

    fn started(origin: Origin, prompt: &str, from_steer: bool) -> Event {
        Event::TurnStarted(TurnStarted {
            turn: TurnId::from_bits(2),
            origin,
            from_steer: from_steer.then(|| SteerId::from_bits(3)),
            input_digest: digest(),
            content: content(prompt),
        })
    }

    fn steer(origin: Origin) -> Event {
        Event::TurnSteer(TurnSteer {
            steer: SteerId::from_bits(4),
            turn: TurnId::from_bits(2),
            origin,
            content_digest: digest(),
            content: Some(SteerContent {
                text: "a steer is never a name".into(),
            }),
        })
    }

    fn sid(s: &str) -> SessionId {
        SessionId::new(s).unwrap()
    }

    #[test]
    fn the_first_line_of_the_first_input_names_the_chat() {
        let mut c = Chats::default();
        assert_eq!(c.name(&sid("7")), ("Chat 7".into(), NameSource::Number));
        c.apply1(&logged(
            1,
            10,
            "7",
            waiting(Origin::Owner, "\n  \n  Fix the build  \nmore"),
        ));
        c.apply1(&logged(
            2,
            20,
            "7",
            started(Origin::Owner, "Something else", false),
        ));
        assert_eq!(
            c.name(&sid("7")),
            ("Fix the build".into(), NameSource::FirstInput)
        );
        // Another chat is untouched.
        assert_eq!(c.name(&sid("8")).1, NameSource::Number);
    }

    #[test]
    fn an_input_from_anyone_names_but_only_the_owners_dates() {
        let service = Origin::Service(Name::new("pipeline").unwrap());
        let mut c = Chats::default();
        c.apply1(&logged(
            1,
            10,
            "7",
            started(service.clone(), "Nightly run", false),
        ));
        assert_eq!(c.name(&sid("7")).0, "Nightly run");
        assert_eq!(c.last_input_at(&sid("7")), None, "not the owner's");
        c.apply1(&logged(2, 30, "7", steer(Origin::Owner)));
        assert_eq!(c.last_input_at(&sid("7")), Some(30));
        // A turn begun as a steer was dated when the steer was written.
        c.apply1(&logged(3, 50, "7", started(Origin::Owner, "x", true)));
        assert_eq!(c.last_input_at(&sid("7")), Some(30));
        c.apply1(&logged(4, 60, "7", steer(service)));
        assert_eq!(c.last_input_at(&sid("7")), Some(30));
        c.apply1(&logged(5, 70, "7", waiting(Origin::Owner, "y")));
        assert_eq!(c.last_input_at(&sid("7")), Some(70));
    }

    #[test]
    fn a_blank_first_input_leaves_the_name_to_the_next() {
        let mut c = Chats::default();
        c.apply1(&logged(1, 10, "7", waiting(Origin::Owner, " \n\t ")));
        assert_eq!(c.name(&sid("7")).1, NameSource::Number);
        c.apply1(&logged(2, 20, "7", waiting(Origin::Owner, "Second")));
        assert_eq!(c.name(&sid("7")).0, "Second");
    }

    #[test]
    fn a_long_line_is_cut_at_eighty_characters() {
        let long = "é".repeat(200);
        let name = first_line(&long).unwrap();
        assert_eq!(name.chars().count(), NAME_MAX);
        assert!(name.ends_with('…'));
        let exact = "x".repeat(NAME_MAX);
        assert_eq!(first_line(&exact).unwrap(), exact);
        // A cut does not leave a space before the ellipsis.
        let spaced = format!("{} {}", "a".repeat(78), "b".repeat(10));
        assert_eq!(first_line(&spaced).unwrap(), format!("{}…", "a".repeat(78)));
    }

    #[test]
    fn an_older_copy_names_first_and_the_later_input_time_stays() {
        let mut older = Chats::default();
        older.apply1(&logged(1, 10, "7", waiting(Origin::Owner, "Before")));
        older.apply1(&logged(2, 15, "8", waiting(Origin::Owner, "Only older")));
        let mut now = Chats::default();
        now.apply1(&logged(5, 50, "7", waiting(Origin::Owner, "After")));
        now.apply1(&logged(6, 60, "9", waiting(Origin::Owner, "Only now")));
        now.absorb(older);
        assert_eq!(now.name(&sid("7")).0, "Before");
        assert_eq!(now.last_input_at(&sid("7")), Some(50));
        assert_eq!(now.name(&sid("8")).0, "Only older");
        assert_eq!(now.last_input_at(&sid("8")), Some(15));
        assert_eq!(now.name(&sid("9")).0, "Only now");
    }

    /// The command IDs of the two openers there are today: the application's
    /// bare UUID (made up, and in two parts so that no scan takes it for a
    /// real one), and the maintenance setup's.
    const APP: &str = concat!("00000000-0000-4000-8000", "-000000000001");
    const SETUP: &str = "shadow-0123456789abcdef01234567";

    /// A launch of session 7: its `instance`, opened by `by` with `command`.
    fn launch(n: u64, instance: u32, by: Principal, command: Option<&str>) -> LoggedEvent {
        let mut e = logged(
            n,
            n * 10,
            "7",
            Event::SessionOpening(SessionOpening {
                instance,
                backend: "macos-local".into(),
                manifest_digest: digest(),
                launch_digest: digest(),
                instructions_digest: None,
                mode: Mode::Agent,
                overrides: vec![],
                opened_by: by,
                opened_for: None,
                start_kind: StartKind::Fresh,
            }),
        );
        e.command_id = command.map(|c| CommandId::new(c).unwrap());
        e
    }

    fn maintenance() -> Origin {
        Origin::Service(Name::new("maintenance").unwrap())
    }

    /// Session 7 after `events`.
    fn after_all(events: &[LoggedEvent]) -> Chats {
        let mut c = Chats::default();
        for e in events {
            c.apply1(e);
        }
        c
    }

    #[test]
    fn a_session_the_owners_tool_opened_for_a_service_is_that_services_run() {
        let opened = launch(1, 1, Principal::Owner, Some(SETUP));
        let mut c = after_all(std::slice::from_ref(&opened));
        assert_eq!(c.run(&sid("7")), None, "no input yet");
        assert!(
            c.apply1(&logged(
                2,
                20,
                "7",
                waiting(maintenance(), "Read the request")
            )),
            "written at once"
        );
        assert_eq!(c.run(&sid("7")).unwrap().as_str(), "maintenance");
        // It stays one through later turns and launches.
        c.apply1(&logged(3, 30, "7", started(maintenance(), "Again", false)));
        c.apply1(&launch(4, 2, Principal::Owner, Some(APP)));
        assert_eq!(c.run(&sid("7")).unwrap().as_str(), "maintenance");
        assert_eq!(c.run(&sid("8")), None, "a session never seen");
    }

    #[test]
    fn a_chat_opened_in_the_application_is_never_a_run() {
        // Opened and left empty; a service then writes first.
        let c = after_all(&[
            launch(1, 1, Principal::Owner, Some(APP)),
            logged(2, 20, "7", waiting(maintenance(), "Reminder")),
            // A later launch by another tool does not change who opened it.
            launch(3, 2, Principal::Owner, Some(SETUP)),
        ]);
        assert_eq!(c.run(&sid("7")), None);
        assert!(opened_in_app(APP));
        for other in [
            SETUP,
            "",
            "rig-1",
            &APP[1..],
            "0b9e7f0c_5a53-4a5e-9f0e-6f3f2d1c4b7a",
        ] {
            assert!(!opened_in_app(other), "{other}");
        }
    }

    #[test]
    fn any_input_of_the_owners_makes_it_a_chat() {
        for (n, input) in [
            waiting(Origin::Owner, "Me"),
            started(Origin::Owner, "Me", false),
            steer(Origin::Owner),
        ]
        .into_iter()
        .enumerate()
        {
            let mut c = after_all(&[
                launch(1, 1, Principal::Owner, Some(SETUP)),
                logged(2, 20, "7", waiting(maintenance(), "First")),
            ]);
            assert!(c.run(&sid("7")).is_some());
            c.apply1(&logged(3, 30, "7", input));
            assert_eq!(c.run(&sid("7")), None, "input {n}");
            // For good, whoever writes next.
            c.apply1(&logged(4, 40, "7", waiting(maintenance(), "Next")));
            assert_eq!(c.run(&sid("7")), None, "input {n}");
        }
    }

    #[test]
    fn what_the_index_does_not_know_is_a_chat() {
        let first = logged(2, 20, "7", waiting(maintenance(), "First"));
        // The opening was never read, or does not say what opened it.
        assert_eq!(after_all(std::slice::from_ref(&first)).run(&sid("7")), None);
        let unnamed = launch(1, 1, Principal::Owner, None);
        assert_eq!(after_all(&[unnamed, first.clone()]).run(&sid("7")), None);
        // Only a later launch was read.
        let later = launch(1, 2, Principal::Owner, Some(SETUP));
        assert_eq!(after_all(&[later, first.clone()]).run(&sid("7")), None);
        // Another chat's session, through a provider, is that chat's.
        let mitzo = Principal::Provider(Name::new("mitzo").unwrap());
        let nested = launch(1, 1, mitzo, Some(SETUP));
        assert_eq!(after_all(&[nested, first]).run(&sid("7")), None);
        // Another chat wrote first.
        let agent = Origin::Agent(sid("3"));
        let c = after_all(&[
            launch(1, 1, Principal::Owner, Some(SETUP)),
            logged(2, 20, "7", waiting(agent, "From a chat")),
            logged(3, 30, "7", waiting(maintenance(), "Then a service")),
        ]);
        assert_eq!(c.run(&sid("7")), None);
    }

    #[test]
    fn a_run_outlives_a_rotation_and_an_unreadable_start() {
        let older = after_all(&[
            launch(1, 1, Principal::Owner, Some(SETUP)),
            logged(2, 20, "7", waiting(maintenance(), "First")),
        ]);
        let text = serde_json::to_string(&older).unwrap();
        let back: Chats = serde_json::from_str(&text).unwrap();
        assert_eq!(back, older);
        // Started without the stored copy, on a log that no longer holds the
        // session's beginning; then the stored copy is read.
        let mut now = after_all(&[logged(9, 90, "7", waiting(maintenance(), "Ninth"))]);
        assert_eq!(now.run(&sid("7")), None);
        now.absorb(back);
        assert_eq!(now.run(&sid("7")).unwrap().as_str(), "maintenance");
        assert_eq!(now.last_activity_at(&sid("7")), Some(90));
        // The owner's input is remembered from either copy.
        let mut wrote = older.clone();
        wrote.apply1(&logged(3, 30, "7", steer(Origin::Owner)));
        now.absorb(wrote);
        assert_eq!(now.run(&sid("7")), None);
    }

    #[test]
    fn the_last_activity_is_the_latest_input_or_turns_end() {
        let ended = Event::TurnEnded(TurnEnded {
            turn: TurnId::from_bits(1),
            reason: TurnEndReason::Completed,
        });
        let mut c = after_all(&[launch(1, 1, Principal::Owner, Some(SETUP))]);
        assert_eq!(c.last_activity_at(&sid("7")), None, "a launch is not one");
        c.apply1(&logged(2, 20, "7", waiting(maintenance(), "First")));
        assert_eq!(c.last_activity_at(&sid("7")), Some(20));
        c.apply1(&logged(3, 35, "7", ended));
        assert_eq!(c.last_activity_at(&sid("7")), Some(35));
        // Applied again, it does not go back.
        c.apply1(&logged(2, 20, "7", waiting(maintenance(), "First")));
        assert_eq!(c.last_activity_at(&sid("7")), Some(35));
        assert_eq!(c.last_input_at(&sid("7")), None, "not the owner's");
    }

    /// A credential issued to session 7 at `n`, for the model or not.
    fn credential(n: u64, label: &str, profile: CredentialProfile) -> LoggedEvent {
        logged(
            n,
            n * 10,
            "7",
            Event::RelayCredentialIssued(RelayCredentialIssued {
                label: label.into(),
                kind: "a-kind".into(),
                profile,
                expiry: None,
                reenrolment: false,
                credential: None,
            }),
        )
    }

    #[test]
    fn each_message_has_the_account_in_force_when_it_was_written() {
        let model = |n, label| credential(n, label, CredentialProfile::Model);
        let events = [
            model(3, "work"),
            credential(4, "an app", CredentialProfile::Github),
            model(8, "work"),
            model(12, "home"),
            model(20, "work"),
        ];
        assert!(events.iter().all(Chats::concerns));
        let mut c = Chats::default();
        let learned: Vec<bool> = events.iter().map(|e| c.apply1(e)).collect();
        assert_eq!(learned, [true, false, false, true, true]);
        let at = |c: &Chats, n| {
            c.account_at(&sid("7"), Position::new(n, 0))
                .map(str::to_owned)
        };
        for (n, account) in [
            (2, None),
            (3, Some("work")),
            (11, Some("work")),
            (12, Some("home")),
            (19, Some("home")),
            (30, Some("work")),
        ] {
            assert_eq!(at(&c, n).as_deref(), account, "at {n}");
        }
        assert_eq!(c.account_at(&sid("8"), Position::new(9, 0)), None);

        // The log applied again changes nothing.
        let once = c.clone();
        for e in &events {
            assert!(!c.apply1(e));
        }
        assert_eq!(c, once);
        // Read after a rotation, the older copy's are kept.
        let mut now = after_all(&events[4..]);
        assert_eq!(at(&now, 12), None);
        now.absorb(once.clone());
        assert_eq!(now, once);
    }

    #[test]
    fn only_launches_inputs_and_turn_ends_concern_the_chats() {
        assert!(Chats::concerns(&launch(1, 1, Principal::Owner, None)));
        assert!(!Chats::concerns(&logged(
            1,
            1,
            "7",
            Event::SessionOpen(mitzo_client_events::event::SessionOpen { instance: 1 })
        )));
        assert!(Chats::concerns(&logged(1, 1, "7", steer(Origin::Owner))));
        assert!(Chats::concerns(&logged(
            1,
            1,
            "7",
            waiting(Origin::Owner, "x")
        )));
        let mut no_session = logged(1, 1, "7", waiting(Origin::Owner, "x"));
        no_session.session = None;
        assert!(!Chats::concerns(&no_session));
    }

    #[test]
    fn applying_again_changes_nothing() {
        let events = [
            logged(1, 10, "7", waiting(Origin::Owner, "First")),
            logged(2, 20, "7", steer(Origin::Owner)),
        ];
        let mut c = Chats::default();
        for e in &events {
            c.apply1(e);
        }
        let once = c.clone();
        for e in &events {
            c.apply1(e);
        }
        assert_eq!(c, once);
        // Through the stored form, too.
        let back: Chats = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, once);
    }
}
