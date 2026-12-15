//! Who may read which events (section 3.12, "Who may read"), and the filter a
//! reader can add.
//!
//! - **The owner** reads everything, content included.
//! - **A provider** reads nothing. It learns of its own operations from the
//!   invokes and queries it is sent.
//! - **A service** (`service:<name>`: a timer, a pull-request trigger, a
//!   pipeline) reads the events of the sessions it serves, without content.
//!   A session it serves is one whose `session.opening` names it as the
//!   opener (on by default), or one the installation's configuration names
//!   for it. Installation events are readable by a service only when
//!   configuration allows it.
//! - Agent sessions have no client connection and read nothing.
//!
//! Services and providers share one namespace of configured names, so
//! `service:x` serves the sessions that `provider:x` opened for an approved
//! operation.
//!
//! Content is removed, never summarised: a `turn.content` event is not
//! delivered to a reader without content, and every other event reaches it
//! with its `data.content` member removed.

use std::collections::{BTreeMap, BTreeSet};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::event::{Event, Group, Scope, present};
use crate::ids::{Name, Principal, SessionId};
use crate::logged::LoggedEvent;

/// The authenticated caller of a read or a subscription. The transport sets
/// it from the connection's credential, never from the request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Reader {
    /// The installation's owner.
    Owner,
    /// A configured service.
    Service(Name),
    /// A configured provider.
    Provider(Name),
}

/// What one service may read beyond the sessions it opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceGrant {
    /// Sessions this service serves, named in configuration.
    #[serde(default)]
    pub sessions: BTreeSet<SessionId>,
    /// Whether it may read installation events.
    #[serde(default)]
    pub installation_events: bool,
}

/// The installation's read rules. Part of its configuration; a change applies
/// to the next read or subscribe. A subscription made under the old rules is
/// not widened: its reader resubscribes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadRules {
    /// Whether a service serves the sessions opened under its name. Default true.
    #[serde(default = "default_true")]
    pub opened_by_self: bool,
    /// Per-service grants, by name.
    #[serde(default)]
    pub services: BTreeMap<Name, ServiceGrant>,
}

fn default_true() -> bool {
    true
}

impl Default for ReadRules {
    fn default() -> Self {
        Self {
            opened_by_self: true,
            services: BTreeMap::new(),
        }
    }
}

/// How a reader receives one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// As it is.
    Full,
    /// With its content removed.
    WithoutContent,
    /// Not at all.
    Hidden,
}

/// A served-session question the rules can answer without asking the event
/// source, or the answer that it must ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Serves {
    Yes,
    No,
    /// Depends on who opened the session, which is not known yet.
    NeedOpener,
}

impl ReadRules {
    /// Whether this reader may read at all.
    pub fn may_read(&self, reader: &Reader) -> bool {
        !matches!(reader, Reader::Provider(_))
    }

    pub(crate) fn serves_known(
        &self,
        service: &Name,
        session: &SessionId,
        opener: Option<&Principal>,
    ) -> Serves {
        if self
            .services
            .get(service)
            .is_some_and(|g| g.sessions.contains(session))
        {
            return Serves::Yes;
        }
        if !self.opened_by_self {
            return Serves::No;
        }
        match opener {
            Some(Principal::Provider(n)) if n == service => Serves::Yes,
            Some(_) => Serves::No,
            None => Serves::NeedOpener,
        }
    }

    /// Whether `service` serves `session`, given who opened it (`None`: the
    /// session is not known).
    pub fn serves(&self, service: &Name, session: &SessionId, opener: Option<&Principal>) -> bool {
        self.serves_known(service, session, opener) == Serves::Yes
    }

    fn installation_events(&self, service: &Name) -> bool {
        self.services
            .get(service)
            .is_some_and(|g| g.installation_events)
    }

    /// How `reader` receives `event`. `opener` answers who opened a session.
    pub fn visibility(
        &self,
        reader: &Reader,
        event: &LoggedEvent,
        opener: impl FnOnce(&SessionId) -> Option<Principal>,
    ) -> Visibility {
        match self.visibility_known(reader, event, None) {
            Ok(v) => v,
            Err(session) => {
                let who = opener(session);
                match self.visibility_known(reader, event, Some(who.as_ref())) {
                    Ok(v) => v,
                    // Unreachable: with the opener supplied, the answer is known.
                    Err(_) => Visibility::Hidden,
                }
            }
        }
    }

    /// The visibility if it can be decided now. `opener` is `None` when not
    /// yet looked up, `Some(None)` when the session has no recorded opener.
    /// `Err` names the session whose opener is needed.
    pub(crate) fn visibility_known<'e>(
        &self,
        reader: &Reader,
        event: &'e LoggedEvent,
        opener: Option<Option<&Principal>>,
    ) -> Result<Visibility, &'e SessionId> {
        let service = match reader {
            Reader::Owner => return Ok(Visibility::Full),
            Reader::Provider(_) => return Ok(Visibility::Hidden),
            Reader::Service(name) => name,
        };
        if event.event.group() == Group::Content {
            return Ok(Visibility::Hidden);
        }
        let shown = match (event.event.scope(), &event.session) {
            (Scope::Installation, _) => self.installation_events(service),
            // A session-scoped event without a session is malformed; show it to no service.
            (Scope::Session, None) => false,
            (Scope::Session, Some(session)) => match opener {
                Some(o) => self.serves(service, session, o),
                None => match self.serves_known(service, session, None) {
                    Serves::Yes => true,
                    Serves::No => false,
                    Serves::NeedOpener => return Err(session),
                },
            },
        };
        Ok(if shown {
            Visibility::WithoutContent
        } else {
            Visibility::Hidden
        })
    }
}

/// What a reader asks for, on top of the read rules.
///
/// Decoding refuses what the schema's `filter` refuses: an unknown member, a
/// `null` member, a session not in the session ID's form, and a group named
/// twice.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    /// Only this session's events. Installation events are then left out.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session: Option<SessionId>,
    /// Only these groups. Absent: every group the reader may read.
    #[serde(
        default,
        deserialize_with = "unique_groups",
        skip_serializing_if = "Option::is_none"
    )]
    pub groups: Option<BTreeSet<Group>>,
}

/// A filter's `groups`: present, and with no group twice (`uniqueItems`).
fn unique_groups<'de, D: Deserializer<'de>>(d: D) -> Result<Option<BTreeSet<Group>>, D::Error> {
    let list = Vec::<Group>::deserialize(d)?;
    let n = list.len();
    let set: BTreeSet<Group> = list.into_iter().collect();
    if set.len() != n {
        return Err(D::Error::custom("filter.groups names a group twice"));
    }
    Ok(Some(set))
}

impl Filter {
    /// Every event.
    pub fn all() -> Self {
        Self::default()
    }

    /// Whether `event` passes the filter.
    pub fn matches(&self, event: &LoggedEvent) -> bool {
        if let Some(s) = &self.session
            && event.session.as_ref() != Some(s)
        {
            return false;
        }
        if let Some(groups) = &self.groups
            && !groups.contains(&event.event.group())
        {
            return false;
        }
        true
    }
}

/// Applies a visibility to a copy of the event.
pub(crate) fn shown(event: &LoggedEvent, v: Visibility) -> Option<LoggedEvent> {
    match v {
        Visibility::Hidden => None,
        Visibility::Full => Some(event.clone()),
        Visibility::WithoutContent => {
            let mut e = event.clone();
            e.event.strip_content();
            Some(e)
        }
    }
}

/// Whether an event is content as a whole (used by tests and the reference client).
pub fn is_content_event(e: &Event) -> bool {
    e.group() == Group::Content
}
