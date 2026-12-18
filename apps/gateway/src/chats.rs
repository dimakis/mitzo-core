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

use std::collections::BTreeMap;

use mitzo_client_events::event::Event;
use mitzo_client_events::{LoggedEvent, Origin, SessionId};
use serde::{Deserialize, Serialize};

/// The longest name, in characters. A longer first line is cut and ends
/// with `…`.
pub const NAME_MAX: usize = 80;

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
    ///   `turn.steer` moves the last input time to the event's.
    ///
    /// `true` when it named a chat: a change worth writing at once, since
    /// the input may later be rotated out of the log.
    pub fn apply(&mut self, e: &LoggedEvent) -> bool {
        let Some(session) = &e.session else {
            return false;
        };
        let (origin, prompt, counts) = match &e.event {
            Event::TurnWaiting(t) => (&t.origin, t.content.as_ref().map(|c| &*c.prompt), true),
            Event::TurnStarted(t) => (
                &t.origin,
                t.content.as_ref().map(|c| &*c.prompt),
                t.from_steer.is_none(),
            ),
            Event::TurnSteer(s) => (&s.origin, None, true),
            _ => return false,
        };
        let chat = self.sessions.entry(session.clone()).or_default();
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
    /// names the chat; the later of the two last input times stays.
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
        c.apply(&logged(
            1,
            10,
            "7",
            waiting(Origin::Owner, "\n  \n  Fix the build  \nmore"),
        ));
        c.apply(&logged(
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
        c.apply(&logged(
            1,
            10,
            "7",
            started(service.clone(), "Nightly run", false),
        ));
        assert_eq!(c.name(&sid("7")).0, "Nightly run");
        assert_eq!(c.last_input_at(&sid("7")), None, "not the owner's");
        c.apply(&logged(2, 30, "7", steer(Origin::Owner)));
        assert_eq!(c.last_input_at(&sid("7")), Some(30));
        // A turn begun as a steer was dated when the steer was written.
        c.apply(&logged(3, 50, "7", started(Origin::Owner, "x", true)));
        assert_eq!(c.last_input_at(&sid("7")), Some(30));
        c.apply(&logged(4, 60, "7", steer(service)));
        assert_eq!(c.last_input_at(&sid("7")), Some(30));
        c.apply(&logged(5, 70, "7", waiting(Origin::Owner, "y")));
        assert_eq!(c.last_input_at(&sid("7")), Some(70));
    }

    #[test]
    fn a_blank_first_input_leaves_the_name_to_the_next() {
        let mut c = Chats::default();
        c.apply(&logged(1, 10, "7", waiting(Origin::Owner, " \n\t ")));
        assert_eq!(c.name(&sid("7")).1, NameSource::Number);
        c.apply(&logged(2, 20, "7", waiting(Origin::Owner, "Second")));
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
        older.apply(&logged(1, 10, "7", waiting(Origin::Owner, "Before")));
        older.apply(&logged(2, 15, "8", waiting(Origin::Owner, "Only older")));
        let mut now = Chats::default();
        now.apply(&logged(5, 50, "7", waiting(Origin::Owner, "After")));
        now.apply(&logged(6, 60, "9", waiting(Origin::Owner, "Only now")));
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
            c.apply(e);
        }
        let once = c.clone();
        for e in &events {
            c.apply(e);
        }
        assert_eq!(c, once);
        // Through the stored form, too.
        let back: Chats = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, once);
    }
}
