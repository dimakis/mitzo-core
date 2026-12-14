//! An event with its place in the log: what a client receives.

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::cursor::Position;
use crate::event::{Event, Scope};
use crate::ids::{CommandId, SessionId};

/// One event as the kernel logged it and a client receives it.
///
/// On the wire:
///
/// ```json
/// {"cursor": "c1.42.0", "epoch": 3, "at": 1796950000000,
///  "session": "s-1", "session_revision": 7,
///  "type": "turn.started", "data": {...}}
/// ```
///
/// Decoding refuses a member it does not know, in the envelope as in
/// `data`: the event list is closed, and so is every shape in it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoggedEvent {
    /// Where it is in the log.
    #[serde(rename = "cursor")]
    pub position: Position,
    /// The epoch of the kernel that wrote it.
    pub epoch: u64,
    /// The kernel's clock when its step was written, in milliseconds since
    /// the Unix epoch. Information only: order is the cursor's.
    pub at: u64,
    /// The session it is about. Present exactly when the event is
    /// session-scoped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The session's revision after the event's step, on session-scoped
    /// events. A command about the session names the revision it expects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_revision: Option<u64>,
    /// The ID of the command whose step wrote it, if a command did. A
    /// caller that lost the kernel's answer learns from this whether its
    /// command was admitted, without sending it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<CommandId>,
    /// The event.
    #[serde(flatten)]
    pub event: Event,
}

/// Why a logged event breaks the envelope's rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidEvent {
    /// A session-scoped event without a session, or the reverse.
    Scope {
        /// The event's type.
        event_type: &'static str,
    },
    /// A session-scoped event without a session revision, or an installation
    /// event with one.
    Revision {
        /// The event's type.
        event_type: &'static str,
    },
    /// The event's data breaks a rule that ties its fields together.
    Data {
        /// The event's type.
        event_type: &'static str,
        /// The rule.
        rule: &'static str,
    },
}

impl fmt::Display for InvalidEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InvalidEvent::Scope { event_type } => {
                write!(
                    f,
                    "{event_type}: 'session' must be present exactly when the event is session-scoped"
                )
            }
            InvalidEvent::Revision { event_type } => write!(
                f,
                "{event_type}: 'session_revision' must be present exactly when the event is session-scoped"
            ),
            InvalidEvent::Data { event_type, rule } => write!(f, "{event_type}: {rule}"),
        }
    }
}

impl std::error::Error for InvalidEvent {}

/// The envelope as it arrives, with no member it does not name. `flatten`
/// cannot be combined with `deny_unknown_fields`, so the event is decoded
/// from `type` and `data` in a second step.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    cursor: Position,
    epoch: u64,
    at: u64,
    #[serde(default)]
    session: Option<SessionId>,
    #[serde(default)]
    session_revision: Option<u64>,
    #[serde(default)]
    command_id: Option<CommandId>,
    #[serde(rename = "type")]
    event_type: String,
    data: serde_json::Value,
}

impl<'de> Deserialize<'de> for LoggedEvent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let e = Envelope::deserialize(deserializer)?;
        let event: Event =
            serde_json::from_value(serde_json::json!({"type": e.event_type, "data": e.data}))
                .map_err(D::Error::custom)?;
        Ok(LoggedEvent {
            position: e.cursor,
            epoch: e.epoch,
            at: e.at,
            session: e.session,
            session_revision: e.session_revision,
            command_id: e.command_id,
            event,
        })
    }
}

impl LoggedEvent {
    /// Checks the envelope's rules. The kernel core runs this on what it
    /// emits; the judge checks the same rules.
    pub fn check(&self) -> Result<(), InvalidEvent> {
        let event_type = self.event.type_name();
        let scoped = self.event.scope() == Scope::Session;
        if scoped != self.session.is_some() {
            return Err(InvalidEvent::Scope { event_type });
        }
        if scoped != self.session_revision.is_some() {
            return Err(InvalidEvent::Revision { event_type });
        }
        self.event
            .check_data()
            .map_err(|rule| InvalidEvent::Data { event_type, rule })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Empty, KernelStarted};
    use serde_json::json;

    #[test]
    fn wire_form_is_flat() {
        let e = LoggedEvent {
            position: Position::new(42, 1),
            epoch: 3,
            at: 1_796_950_000_000,
            session: Some(SessionId::new("s-1").unwrap()),
            session_revision: Some(7),
            command_id: Some(CommandId::new("cmd-9").unwrap()),
            event: Event::SessionClosed(Empty {}),
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(
            v,
            json!({"cursor": "c1.42.1", "epoch": 3, "at": 1_796_950_000_000u64, "session": "s-1",
                   "session_revision": 7, "command_id": "cmd-9", "type": "session.closed", "data": {}})
        );
        assert_eq!(serde_json::from_value::<LoggedEvent>(v).unwrap(), e);
        e.check().unwrap();
    }

    #[test]
    fn check_enforces_scope() {
        let mut e = LoggedEvent {
            position: Position::new(1, 0),
            epoch: 1,
            at: 0,
            session: None,
            session_revision: None,
            command_id: None,
            event: Event::KernelStarted(KernelStarted { epoch: 1 }),
        };
        e.check().unwrap();
        e.session = Some(SessionId::new("s").unwrap());
        assert!(matches!(e.check(), Err(InvalidEvent::Scope { .. })));
        e.session = None;
        e.event = Event::SessionClosed(Empty {});
        assert!(matches!(e.check(), Err(InvalidEvent::Scope { .. })));
        e.session = Some(SessionId::new("s").unwrap());
        assert!(matches!(e.check(), Err(InvalidEvent::Revision { .. })));
        e.session_revision = Some(1);
        e.check().unwrap();
    }

    #[test]
    fn unknown_members_are_refused_at_every_level() {
        let good = json!({"cursor": "c1.0.0", "epoch": 1, "at": 0,
                          "type": "kernel.started", "data": {"epoch": 1}});
        let e: LoggedEvent = serde_json::from_value(good.clone()).unwrap();
        assert_eq!(
            e.position,
            Position::new(0, 0),
            "c1.0.0 is an ordinary position"
        );
        let mut extra = good.clone();
        extra["bogus"] = json!(1);
        assert!(
            serde_json::from_value::<LoggedEvent>(extra).is_err(),
            "envelope"
        );
        let mut data = good.clone();
        data["data"]["bogus"] = json!(1);
        assert!(serde_json::from_value::<LoggedEvent>(data).is_err(), "data");
        let mut missing = good;
        missing.as_object_mut().unwrap().remove("at");
        assert!(
            serde_json::from_value::<LoggedEvent>(missing).is_err(),
            "missing at"
        );
        let bare = json!({"type": "kernel.started", "data": {"epoch": 1}, "bogus": 1});
        assert!(serde_json::from_value::<Event>(bare).is_err(), "bare event");
    }

    #[test]
    fn check_enforces_data_rules() {
        use crate::event::*;
        use crate::ids::OperationId;
        let op = || OperationId::new("op-1").unwrap();
        let mut e = LoggedEvent {
            position: Position::new(1, 0),
            epoch: 1,
            at: 0,
            session: Some(SessionId::new("s").unwrap()),
            session_revision: Some(1),
            command_id: None,
            event: Event::OpCancelled(OpCancelled {
                op: op(),
                not_sent: false,
                reason: Some(CancelledReason::TurnEnded),
                cause: None,
            }),
        };
        e.check().unwrap();
        e.event = Event::OpCancelled(OpCancelled {
            op: op(),
            not_sent: true,
            reason: Some(CancelledReason::TurnEnded),
            cause: None,
        });
        assert!(matches!(e.check(), Err(InvalidEvent::Data { .. })));
        e.event = Event::OpCancelled(OpCancelled {
            op: op(),
            not_sent: true,
            reason: None,
            cause: Some(NotSentCause::GateClosed),
        });
        e.check().unwrap();
        e.event = Event::OpOutcomeUnknown(OpOutcomeUnknown {
            op: op(),
            reason: UnknownReason::Timeout,
            locality: Locality::Local,
        });
        assert!(matches!(e.check(), Err(InvalidEvent::Data { .. })));
        e.event = Event::OpOutcomeUnknown(OpOutcomeUnknown {
            op: op(),
            reason: UnknownReason::KernelRestart,
            locality: Locality::External,
        });
        e.check().unwrap();
        e.event = Event::RelayUpstreamRefused(RelayUpstreamRefused {
            reason: UpstreamRefusal::CredentialRefused,
            resets_at: Some(5),
        });
        assert!(matches!(e.check(), Err(InvalidEvent::Data { .. })));
        e.event = Event::RelayUpstreamRefused(RelayUpstreamRefused {
            reason: UpstreamRefusal::LimitReached,
            resets_at: Some(5),
        });
        e.check().unwrap();
    }
}
