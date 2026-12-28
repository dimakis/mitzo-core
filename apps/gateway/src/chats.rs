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

use std::collections::BTreeMap;

use mitzo_client_events::event::Event;
use mitzo_client_events::{Cursor, LoggedEvent, Origin, Position, SessionId, TurnId};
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
}

impl Chat {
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
    /// Applies one event. Only an input changes anything:
    /// - the first `turn.waiting` or `turn.started` of any origin with a
    ///   non-empty line names the chat, once;
    /// - an owner's `turn.waiting`, `turn.started` not begun as a steer, or
    ///   `turn.steer` moves the last input time to the event's;
    /// - a `turn.waiting`, or a `turn.started` not begun as a steer, starts a
    ///   turn ([`TurnStart`]); `after` is the cursor of the event before `e`
    ///   in the log, as the follower read it.
    ///
    /// `true` when it named a chat: a change worth writing at once, since
    /// the input may later be rotated out of the log.
    pub fn apply(&mut self, e: &LoggedEvent, after: Cursor) -> bool {
        let Some(session) = &e.session else {
            return false;
        };
        let (origin, prompt, counts, turn) = match &e.event {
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
        let mut named = false;
        if chat.first_input.is_none() {
            chat.first_input = prompt.and_then(first_line);
            named = chat.first_input.is_some();
        }
        if counts && *origin == Origin::Owner {
            chat.last_input_at = Some(chat.last_input_at.map_or(e.at, |t| t.max(e.at)));
        }
        named
    }

    /// Whether [`Chats::apply`] can change anything for `e`: an input to a
    /// session. The rest (most events, and all streamed content) are passed
    /// over without touching the chats.
    pub fn concerns(e: &LoggedEvent) -> bool {
        e.session.is_some()
            && matches!(
                e.event,
                Event::TurnWaiting(_) | Event::TurnStarted(_) | Event::TurnSteer(_)
            )
    }

    /// Takes in what an older copy knew: its first input came first, so it
    /// names the chat; the later of the two last input times stays; and the
    /// turn starts are the two lists together, in order, each turn once,
    /// the older copy's taken for a start both know (it read the log before
    /// any rotation, so its `after` is the event before the turn).
    pub fn absorb(&mut self, older: Chats) {
        for (session, old) in older.sessions {
            let chat = self.sessions.entry(session).or_default();
            if old.first_input.is_some() {
                chat.first_input = old.first_input;
            }
            chat.last_input_at = match (chat.last_input_at, old.last_input_at) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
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
        }
    }

    /// The chat's part, if it has had an input.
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
        InputContent, SteerContent, TurnStarted, TurnSteer, TurnWaiting,
    };
    use mitzo_client_events::{Digest, Name, Position, SteerId, TurnId};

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

    #[test]
    fn only_inputs_concern_the_chats() {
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
