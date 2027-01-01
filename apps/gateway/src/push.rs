//! Notifications to the owner's phone: the seam between what is notified
//! (the Needs-you list, slice 14) and how it is delivered (application spec,
//! section 5.3: notifications are the gateway's).
//!
//! A [`Notice`] carries the item's key, its kind, its chat's name and the
//! client route to open, and **no content**: nothing a session wrote, and no
//! input text. [`Push::notify`] and [`Push::withdraw`] queue and return at
//! once; delivery happens elsewhere, and its failures are reported to the
//! gateway's diagnostics, never to the caller, so a slow or unreachable
//! push service never holds the Needs-you index.
//!
//! [`NoPush`] is the push when the gateway has none configured, and
//! [`RecordingPush`] records calls for tests.

use std::sync::{Mutex, PoisonError};

/// One item to notify. Content-free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The Needs-you item's key, stable while the item stands. It is also the
    /// delivered notification's identity, so notifying the same key again
    /// replaces it rather than adding a second one.
    pub key: String,
    /// The item's kind, by its wire name, for example `approval_waiting`.
    pub kind: String,
    /// The chat's name, as the gateway knows it; or an account's name and
    /// the device it was added from. Never input text.
    pub chat: String,
    /// The client route a tap opens, for example `/needs-you?item=…`.
    pub path: String,
    /// The count to show on the application's icon, if it changed.
    pub badge: Option<u32>,
}

/// Delivers notices to the owner's devices.
pub trait Push: Send + Sync {
    /// Shows `notice` on every device with push. Returns at once.
    fn notify(&self, notice: Notice);
    /// Shows `notice` on every device with push but the one of login `login`:
    /// something done there, which the owner's other devices tell him of.
    /// Returns at once.
    fn notify_others(&self, notice: Notice, login: i64);
    /// Removes the notice with `key` from every device, where it is still
    /// shown, and sets the icon's count to `badge` if given. Returns at once.
    fn withdraw(&self, key: &str, badge: Option<u32>);
    /// Sets the icon's count on every device, and nothing else: for a
    /// change of the Needs-you count that no notice or withdrawal carries.
    /// Content-free. Returns at once.
    fn badge(&self, count: u32);
}

/// No push configured: every call is dropped.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoPush;

impl Push for NoPush {
    fn notify(&self, _notice: Notice) {}
    fn notify_others(&self, _notice: Notice, _login: i64) {}
    fn withdraw(&self, _key: &str, _badge: Option<u32>) {}
    fn badge(&self, _count: u32) {}
}

/// One call to a [`RecordingPush`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recorded {
    /// [`Push::notify`].
    Notify(Notice),
    /// [`Push::notify_others`]: the notice and the login left out.
    NotifyOthers(Notice, i64),
    /// [`Push::withdraw`]: the key and the badge.
    Withdraw(String, Option<u32>),
    /// [`Push::badge`]: the count.
    Badge(u32),
}

/// Records every call, in order, for tests.
#[derive(Debug, Default)]
pub struct RecordingPush {
    calls: Mutex<Vec<Recorded>>,
}

impl RecordingPush {
    /// A recorder with no calls.
    pub fn new() -> Self {
        Self::default()
    }

    /// The calls so far, in order.
    pub fn calls(&self) -> Vec<Recorded> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Takes the calls so far, leaving none.
    pub fn take(&self) -> Vec<Recorded> {
        std::mem::take(&mut *self.calls.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn record(&self, call: Recorded) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }
}

impl Push for RecordingPush {
    fn notify(&self, notice: Notice) {
        self.record(Recorded::Notify(notice));
    }
    fn notify_others(&self, notice: Notice, login: i64) {
        self.record(Recorded::NotifyOthers(notice, login));
    }
    fn withdraw(&self, key: &str, badge: Option<u32>) {
        self.record(Recorded::Withdraw(key.to_owned(), badge));
    }
    fn badge(&self, count: u32) {
        self.record(Recorded::Badge(count));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn notice(key: &str) -> Notice {
        Notice {
            key: key.into(),
            kind: "approval_waiting".into(),
            chat: "Chat 7".into(),
            path: "/needs-you?item=x".into(),
            badge: Some(1),
        }
    }

    #[test]
    fn the_recorder_keeps_calls_in_order_behind_the_trait() {
        let rec = Arc::new(RecordingPush::new());
        let push: Arc<dyn Push> = rec.clone();
        push.notify(notice("a"));
        push.withdraw("a", Some(0));
        push.badge(2);
        assert_eq!(
            rec.take(),
            [
                Recorded::Notify(notice("a")),
                Recorded::Withdraw("a".into(), Some(0)),
                Recorded::Badge(2),
            ]
        );
        assert!(rec.calls().is_empty());
    }

    #[test]
    fn no_push_drops_everything() {
        let push: Arc<dyn Push> = Arc::new(NoPush);
        push.notify(notice("a"));
        push.withdraw("a", None);
        push.badge(0);
    }
}
