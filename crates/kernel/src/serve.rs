//! Section 3.5, "What a name may do in a session" (revision 21, decision E1;
//! rule `SERVE`): the three powers a configured name holds in a session, and
//! where each comes from.
//!
//! | Power | Allows | Comes from |
//! |---|---|---|
//! | read | the session's events without content, and the current-state reads | only `provider:x` having opened the session (rule 3) |
//! | deliver | `turn.submit` and `turn.steer` there, as `service:x`, or as `provider:x` naming an operation it serves | `provider:x` opened the session, or the owner granted it |
//! | restart | the one restart a service may send (decision D2) | only the owner's grant |
//!
//! The owner's grants are recorded: `serves` on the owner's `session.open`
//! (in `session.opening`), and `session.serve` later (as `session.served`).
//! For each name and each power the state is three-valued: unset (no owner
//! grant recorded), true or false. The owner's grants never remove what the
//! opened-child case gives, and no grant gives read.

use serde::{Deserialize, Serialize};

use crate::ids::ProviderName;
use crate::record::Opener;

/// One entry of `serves` on the owner's `session.open`: the grants it sets
/// for one name, as `session.serve` would.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServeEntry {
    /// A configured name.
    pub name: ProviderName,
    /// Whether the name may deliver input to the session.
    pub deliver: bool,
    /// Whether the name may send the one restart a service may send.
    pub restart: bool,
}

/// The owner's recorded grants for one name in one session. `None` is
/// unset: no owner grant recorded for that power. An explicit `false` is a
/// recorded withdrawal (section 3.5: setting false where the power was unset
/// is a change, recorded).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Served {
    /// The `deliver` grant.
    pub deliver: Option<bool>,
    /// The `restart` grant.
    pub restart: Option<bool>,
}

impl Served {
    /// Whether a command setting exactly these values would change nothing:
    /// only one that sets the values already recorded is `no_effect`.
    pub fn is(&self, deliver: bool, restart: bool) -> bool {
        self.deliver == Some(deliver) && self.restart == Some(restart)
    }
}

/// A power a name may hold in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    /// The session's events without content, and the current-state reads.
    Read,
    /// Submits and steers.
    Deliver,
    /// The one restart a service may send.
    Restart,
}

/// Where an effective power comes from, as the session read shows it
/// (section 3.12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The name's provider side opened the session for an approved operation
    /// (rule 3). Not withdrawable apart from the session.
    Opened,
    /// The owner's grant (`serves` on the open, or `session.serve`).
    Owner,
    /// A live all-sessions grant (`service.grant_all`).
    GrantAll,
}

/// A live all-sessions grant for one name (section 3.5, "A time-boxed grant
/// across all sessions"): the powers it sets, and when it lapses. It never
/// gives read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrantAll {
    /// Whether it gives `deliver`.
    pub deliver: bool,
    /// Whether it gives `restart`.
    pub restart: bool,
    /// When it lapses, in milliseconds since the Unix epoch.
    pub expires_at: u64,
}

/// Which source gives `name` the power `power` in a session opened by
/// `opener` with the owner's grants `served`, given the name's live
/// all-sessions grant `all`, or none. `live` is whether the session is
/// neither closed nor abandoned: an all-sessions grant never reaches a
/// final session. The opened-child case is checked first, so its source is
/// reported even where the owner also granted the power: it is the one the
/// owner cannot withdraw.
pub fn source(
    opener: &Opener,
    served: Option<&Served>,
    all: Option<&GrantAll>,
    live: bool,
    name: &ProviderName,
    power: Power,
) -> Option<Source> {
    let opened = matches!(opener, Opener::Provider { name: by, .. } if by == name);
    let (owner, all_sets) = match power {
        // Read: only the opened-child case. Never from the owner's naming
        // (D1, route (a), which Dimitri did not choose), and never from an
        // all-sessions grant ("Never all", section 3.12).
        Power::Read => return opened.then_some(Source::Opened),
        Power::Deliver if opened => return Some(Source::Opened),
        Power::Deliver => (
            served.and_then(|s| s.deliver),
            all.is_some_and(|g| g.deliver),
        ),
        // Restart: only the owner's grants. Opening a session does not give
        // it, and neither does `deliver`.
        Power::Restart => (
            served.and_then(|s| s.restart),
            all.is_some_and(|g| g.restart),
        ),
    };
    match owner {
        Some(true) => Some(Source::Owner),
        // The owner's latest per-session grant set it false: that session is
        // excluded from the all-sessions grant too.
        Some(false) => None,
        None => (live && all_sets).then_some(Source::GrantAll),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::op::OpId;

    fn name(n: &str) -> ProviderName {
        ProviderName::new(n)
    }

    fn opened_by(n: &str) -> Opener {
        Opener::Provider {
            name: name(n),
            operation: OpId {
                generation: 1,
                n: 1,
            },
        }
    }

    #[test]
    fn the_opened_child_case_gives_read_and_deliver_and_never_restart() {
        let o = opened_by("x");
        let x = name("x");
        assert_eq!(
            source(&o, None, None, true, &x, Power::Read),
            Some(Source::Opened)
        );
        assert_eq!(
            source(&o, None, None, true, &x, Power::Deliver),
            Some(Source::Opened)
        );
        assert_eq!(source(&o, None, None, true, &x, Power::Restart), None);
        // Another name gets nothing from it.
        assert_eq!(
            source(&o, None, None, true, &name("y"), Power::Deliver),
            None
        );
    }

    #[test]
    fn an_owner_withdrawal_does_not_remove_the_opened_child_case() {
        let withdrawn = Served {
            deliver: Some(false),
            restart: Some(false),
        };
        let x = name("x");
        assert_eq!(
            source(
                &opened_by("x"),
                Some(&withdrawn),
                None,
                true,
                &x,
                Power::Deliver
            ),
            Some(Source::Opened)
        );
    }

    #[test]
    fn the_owners_grants_give_deliver_and_restart_separately_and_never_read() {
        let x = name("x");
        let deliver_only = Served {
            deliver: Some(true),
            restart: None,
        };
        assert_eq!(
            source(
                &Opener::Owner,
                Some(&deliver_only),
                None,
                true,
                &x,
                Power::Deliver
            ),
            Some(Source::Owner)
        );
        assert_eq!(
            source(
                &Opener::Owner,
                Some(&deliver_only),
                None,
                true,
                &x,
                Power::Restart
            ),
            None
        );
        let both = Served {
            deliver: Some(true),
            restart: Some(true),
        };
        assert_eq!(
            source(&Opener::Owner, Some(&both), None, true, &x, Power::Read),
            None
        );
        assert_eq!(
            source(&Opener::Owner, Some(&both), None, true, &x, Power::Restart),
            Some(Source::Owner)
        );
    }

    #[test]
    fn only_the_values_already_recorded_are_no_effect() {
        let unset = Served::default();
        // Setting false where unset is a change.
        assert!(!unset.is(false, false));
        let set = Served {
            deliver: Some(true),
            restart: Some(false),
        };
        assert!(set.is(true, false));
        assert!(!set.is(true, true));
    }

    #[test]
    fn an_all_sessions_grant_reaches_live_sessions_unless_the_owner_set_the_power_false() {
        let x = name("x");
        let all = GrantAll {
            deliver: true,
            restart: false,
            expires_at: 10,
        };
        let src = |served: Option<&Served>, live: bool, power: Power| {
            source(&Opener::Owner, served, Some(&all), live, &x, power)
        };
        // Unset: the grant reaches a live session, for the powers it sets.
        assert_eq!(src(None, true, Power::Deliver), Some(Source::GrantAll));
        assert_eq!(src(None, true, Power::Restart), None);
        // Never read, and never a closed or abandoned session.
        assert_eq!(src(None, true, Power::Read), None);
        assert_eq!(src(None, false, Power::Deliver), None);
        // An explicit false excludes the session; an owner's true is the
        // owner's.
        let off = Served {
            deliver: Some(false),
            restart: None,
        };
        assert_eq!(src(Some(&off), true, Power::Deliver), None);
        let on = Served {
            deliver: Some(true),
            restart: None,
        };
        assert_eq!(src(Some(&on), true, Power::Deliver), Some(Source::Owner));
        // A recorded grant for the other power only leaves this one unset.
        let restart_only = Served {
            deliver: None,
            restart: Some(false),
        };
        assert_eq!(
            src(Some(&restart_only), true, Power::Deliver),
            Some(Source::GrantAll)
        );
    }
}
