//! Needs you: everything waiting on the owner (application spec, section
//! 4.2), as one list with each source's own cursor and health.
//!
//! This is the kernel's part: its table of what needs the owner, row for
//! row ([`fold`]). It is a **derived index** (section 3.5): a pure function
//! of the kernel's log up to a cursor, stored with that cursor in one write
//! ([`IndexStore`]), and rebuilt from the log when it is dropped, unreadable
//! or older than the log the kernel still serves.
//!
//! [`follow`] keeps it: it reads the log from the stored cursor to the head,
//! then follows the gateway's one kernel subscription, and catches up again
//! after a resubscription. [`NeedsYou::view`] is what a device gets: the
//! items, and for each source its cursor and whether it could be checked.
//! A source that cannot be read keeps its last items, as of its cursor, and
//! says "couldn't check" with its name and why (rule 3).
//!
//! The gateway's own store is the second source: which finished items the
//! owner dismissed ([`DismissStore`], owned), with its own cursor. The
//! services' store and the orchestrator join as they are built. There is no
//! order across sources.

pub mod fold;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pg_tests {
    //! The index's table against a real server, like the login store's
    //! (`cargo test -p mitzo-gateway -- --ignored`), under the same lock.

    use std::collections::BTreeSet;

    use super::{Cursor, DismissStore, Fold, IndexStore, PgIndex, Stored};
    use crate::logins::pg_tests::{SERIAL, store};
    use mitzo_client_events::Position;

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn the_index_is_stored_with_its_cursor_and_can_be_dropped() {
        let _one = SERIAL.lock().await;
        let logins = store().await;
        let index = IndexStore::Postgres(PgIndex::new(logins.connection()));
        assert!(
            index.load().await.unwrap().is_none(),
            "empty after migration"
        );
        let first = Stored {
            cursor: Cursor::At(Position::new(4, 0)),
            fold: Fold::default(),
            chats: crate::chats::Chats::default(),
        };
        index.save(&first).await.unwrap();
        assert_eq!(index.load().await.unwrap(), Some(first));
        let second = Stored {
            cursor: Cursor::At(Position::new(9, 1)),
            fold: Fold::default(),
            chats: crate::chats::Chats::default(),
        };
        index.save(&second).await.unwrap();
        assert_eq!(
            index.load().await.unwrap(),
            Some(second),
            "one row, replaced"
        );
        index.drop_index().await.unwrap();
        assert!(index.load().await.unwrap().is_none());
    }

    /// A row in an earlier format is not loaded as the index, but its chats
    /// are carried over; a row in an earlier format without chats (before
    /// they were stored) carries none.
    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn the_chats_are_carried_over_a_new_format() {
        let _one = SERIAL.lock().await;
        let logins = store().await;
        let conn = logins.connection();
        let index = IndexStore::Postgres(PgIndex::new(conn.clone()));
        let chats: crate::chats::Chats = serde_json::from_value(serde_json::json!({
            "sessions": {"7": {"first_input": "Named before", "last_input_at": 42}}
        }))
        .unwrap();
        let older = |text: String| {
            let conn = conn.clone();
            async move {
                conn.client()
                    .await
                    .unwrap()
                    .execute(
                        "INSERT INTO gateway.needs_you_index (singleton, format, cursor, fold) \
                         VALUES (true, $1, 'start', $2) \
                         ON CONFLICT (singleton) DO UPDATE SET format = $1, fold = $2",
                        &[&(super::FORMAT - 1), &text],
                    )
                    .await
                    .unwrap();
            }
        };
        older(
            serde_json::json!({"cursor": "start", "fold": {"an": "older shape"}, "chats": chats})
                .to_string(),
        )
        .await;
        assert!(index.load().await.unwrap().is_none(), "not this format");
        assert_eq!(index.carried_chats().await.unwrap(), Some(chats));
        older(serde_json::json!({"cursor": "start", "fold": {}}).to_string()).await;
        assert_eq!(index.carried_chats().await.unwrap(), None);
        index.drop_index().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_dismissal_is_stored_once_with_its_seq() {
        let _one = SERIAL.lock().await;
        let logins = store().await;
        let d = DismissStore::Postgres(logins.connection());
        assert_eq!(d.load().await.unwrap(), (BTreeSet::new(), None));
        let first = d.dismiss("approval_expired:1:g1.1").await.unwrap();
        assert_eq!(
            d.dismiss("approval_expired:1:g1.1").await.unwrap(),
            first,
            "once"
        );
        let second = d.dismiss("approval_expired:2:g1.4").await.unwrap();
        assert!(second > first);
        let (items, seq) = d.load().await.unwrap();
        assert_eq!(
            items,
            BTreeSet::from([
                "approval_expired:1:g1.1".to_owned(),
                "approval_expired:2:g1.4".to_owned()
            ])
        );
        assert_eq!(seq, Some(second));
    }
}

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mitzo_client_events::{After, Cursor};
use mitzo_client_transport::wire::{ReadParams, ReadRefusalCode};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use crate::chats::Chats;
use crate::kernel::{Kernel, Live, ReadError, Status, code_str};
use crate::pg::Lazy;
use crate::push::{Notice, Push};
use crate::{Diagnostic, DiagnosticSink};

pub use fold::{Asked, Earlier, Fold, Item, ItemGroup, ItemKind, Resolve};

/// The stored fold's format. A stored index in another format is dropped
/// and rebuilt, its chats carried over ([`IndexStore::carried_chats`]).
/// 3: the stored index carries the chats; a format-2 index, which has none,
/// is read again from the start so that every chat still in the log is
/// named.
/// 4: each chat also carries where its turns start; a format-3 index is
/// read again from the start, its chats carried over, so that every turn
/// still in the log is found.
/// 5: each chat also carries what says whether it is a background run
/// (who opened it, who wrote first) and its last activity; a format-4 index
/// is read again from the start, its chats carried over.
/// 6: each session also carries its model account; an older index is read
/// again from the start, its chats carried over.
/// 7: each operation also carries where its proposal is, which a phone's
/// notification reads; an older index is read again from the start, its
/// chats carried over.
/// 8: each chat also carries which account wrote from where; an older index
/// is read again from the start, its chats carried over.
pub const FORMAT: i32 = 8;

/// The kernel source's code before the index's first read.
pub const NOT_STARTED: &str = "not_started";

/// The most events one catch-up read asks for.
const READ_PAGE: u64 = 500;

/// Whether a source could be checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// Read up to its cursor, and following.
    Ok,
    /// It could not be read: the items are its last, as of its cursor.
    CouldntCheck,
}

/// The kernel source's name.
pub const KERNEL: &str = "kernel";

/// The gateway's own store, as a source: the items the owner dismissed.
pub const GATEWAY: &str = "gateway";

/// One source as a device sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceView {
    /// Its name: `kernel` or `gateway`.
    pub source: String,
    /// What it has been read up to, in its own form: a kernel cursor, or
    /// `start` or `d<seq>` for the gateway's dismissals. There is no order
    /// across sources.
    pub cursor: String,
    /// Whether it could be checked.
    pub health: Health,
    /// Why not, from the gateway's closed list of codes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl SourceView {
    fn new(source: &str, cursor: String, health: Health, code: Option<&str>) -> Self {
        Self {
            source: source.to_owned(),
            cursor,
            health,
            code: code.map(str::to_owned),
        }
    }
}

/// The list as a device gets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct View {
    /// Each source, with its cursor and health.
    pub sources: Vec<SourceView>,
    /// The items: blocking an agent first, then the owner's decisions.
    pub items: Vec<Item>,
}

impl View {
    /// The kernel source's cursor.
    pub fn kernel_cursor(&self) -> Cursor {
        self.source(KERNEL)
            .and_then(|s| Cursor::try_from(s.cursor.clone()).ok())
            .unwrap_or(Cursor::Start)
    }

    /// A source by name.
    pub fn source(&self, name: &str) -> Option<&SourceView> {
        self.sources.iter().find(|s| s.source == name)
    }
}

/// What the view is made of: each source's last reading.
#[derive(Debug)]
struct Parts {
    kernel: SourceView,
    /// The kernel rows, before dismissals.
    items: Vec<Item>,
    gateway: SourceView,
    dismissed: BTreeSet<String>,
    /// The newest dismissal's `seq` applied: the gateway source's cursor.
    dismissed_seq: Option<i64>,
}

/// The published view: the kernel rows less what the owner dismissed.
#[derive(Debug)]
pub struct NeedsYou {
    view: watch::Sender<Arc<View>>,
    parts: Mutex<Parts>,
    badge: Mutex<BadgeState>,
    /// The chats as of the kernel source's cursor or later: set before
    /// the view moves, so a reader who sees the view at a cursor reads
    /// chats at least as new.
    chats: Mutex<Arc<Chats>>,
}

/// The icon's count: the list's length, pushed whenever it changes, but only
/// while the index is caught up (a catch-up's pages are points in the past).
#[derive(Default)]
struct BadgeState {
    push: Option<Arc<dyn Push>>,
    caught_up: bool,
    last: Option<u32>,
}

impl std::fmt::Debug for BadgeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BadgeState")
            .field("push", &self.push.is_some())
            .field("caught_up", &self.caught_up)
            .field("last", &self.last)
            .finish()
    }
}

impl Default for NeedsYou {
    fn default() -> Self {
        Self::new()
    }
}

impl NeedsYou {
    /// Before the first reads: no items, and no source checked yet.
    pub fn new() -> Self {
        let parts = Parts {
            kernel: SourceView::new(
                KERNEL,
                Cursor::Start.into(),
                Health::CouldntCheck,
                Some(NOT_STARTED),
            ),
            items: Vec::new(),
            gateway: SourceView::new(
                GATEWAY,
                "start".into(),
                Health::CouldntCheck,
                Some(NOT_STARTED),
            ),
            dismissed: BTreeSet::new(),
            dismissed_seq: None,
        };
        let (view, _) = watch::channel(Arc::new(compose(&parts)));
        Self {
            view,
            parts: Mutex::new(parts),
            badge: Mutex::new(BadgeState::default()),
            chats: Mutex::new(Arc::new(Chats::default())),
        }
    }

    /// Where the icon's count goes.
    pub fn set_push(&self, push: Arc<dyn Push>) {
        self.badge
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push = Some(push);
    }

    /// Whether the kernel source is caught up: only then is the count pushed.
    /// Becoming caught up pushes it if it changed meanwhile.
    fn set_caught_up(&self, caught_up: bool) {
        self.badge
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .caught_up = caught_up;
        if caught_up {
            self.push_badge();
        }
    }

    /// Pushes the list's count if it changed since the last push.
    ///
    /// The count is read under the badge lock: every view update calls this
    /// after it publishes, so whichever caller takes the lock last reads the
    /// latest view, and a caller holding an older one cannot push after it
    /// (Centaur CEN-17D7C298E5A8).
    fn push_badge(&self) {
        let mut b = self.badge.lock().unwrap_or_else(PoisonError::into_inner);
        let count = u32::try_from(self.view().items.len()).unwrap_or(u32::MAX);
        if !b.caught_up || b.last == Some(count) {
            return;
        }
        if let Some(push) = &b.push {
            push.badge(count);
            b.last = Some(count);
        }
    }

    /// The current view.
    pub fn view(&self) -> Arc<View> {
        self.view.borrow().clone()
    }

    /// Changes to the view.
    pub fn watch(&self) -> watch::Receiver<Arc<View>> {
        self.view.subscribe()
    }

    /// The view once the kernel source has read past `at`, or a read of it
    /// has failed, or `wait` has passed: whichever is first.
    pub async fn view_after(&self, at: Cursor, wait: Duration) -> Arc<View> {
        let mut rx = self.watch();
        let ready = |v: &Arc<View>| {
            v.kernel_cursor() >= at
                || v.source(KERNEL).is_some_and(|s| {
                    s.health == Health::CouldntCheck && s.code.as_deref() != Some(NOT_STARTED)
                })
        };
        match tokio::time::timeout(wait, rx.wait_for(ready)).await {
            Ok(Ok(v)) => v.clone(),
            _ => self.view(),
        }
    }

    /// The chats as of the kernel source's latest cursor or later.
    pub fn chats(&self) -> Arc<Chats> {
        self.chats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The chats once the kernel source has read past `at`, or `None` if it
    /// has not by then: it could not be read, or `wait` passed. A reader
    /// never gets chats older than `at`.
    pub async fn chats_after(&self, at: Cursor, wait: Duration) -> Option<Arc<Chats>> {
        let view = self.view_after(at, wait).await;
        // The chats were set before this view was published.
        (view.kernel_cursor() >= at).then(|| self.chats())
    }

    /// Sets the chats as of the next published view.
    fn set_chats(&self, chats: Arc<Chats>) {
        *self.chats.lock().unwrap_or_else(PoisonError::into_inner) = chats;
    }

    fn update(&self, f: impl FnOnce(&mut Parts)) {
        {
            let mut parts = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
            f(&mut parts);
            let view = compose(&parts);
            self.view.send_if_modified(|old| {
                if **old == view {
                    false
                } else {
                    *old = Arc::new(view);
                    true
                }
            });
        }
        // Any change of count, from any source (a dismissal included).
        self.push_badge();
    }

    /// Publishes the kernel source's list as of `cursor`.
    pub(crate) fn publish(&self, cursor: Cursor, fold: &Fold, health: Health, code: Option<&str>) {
        let items = fold.items();
        self.update(|p| {
            p.kernel = SourceView::new(KERNEL, cursor.into(), health, code);
            p.items = items;
        });
    }

    /// The gateway's dismissals as stored, up to `seq`.
    ///
    /// Merged with what is applied already: a dismissal made while the load
    /// was being read is kept, and the cursor never moves back.
    pub fn dismissals_loaded(&self, dismissed: BTreeSet<String>, seq: Option<i64>) {
        self.update(|p| {
            p.dismissed.extend(dismissed);
            p.dismissed_seq = p.dismissed_seq.max(seq);
            p.gateway =
                SourceView::new(GATEWAY, dismissal_cursor(p.dismissed_seq), Health::Ok, None);
        });
    }

    /// The gateway's dismissals could not be read: the last are kept.
    pub fn dismissals_unreadable(&self, code: &str) {
        self.update(|p| {
            p.gateway.health = Health::CouldntCheck;
            p.gateway.code = Some(code.to_owned());
        });
    }

    /// One more dismissal, stored as `seq`.
    /// Two dismissals at once may be applied in either order; the cursor is
    /// the newest.
    pub fn dismissed(&self, item: &str, seq: i64) {
        self.update(|p| {
            p.dismissed.insert(item.to_owned());
            p.dismissed_seq = p.dismissed_seq.max(Some(seq));
            p.gateway.cursor = dismissal_cursor(p.dismissed_seq);
        });
    }

    /// Whether `item` is listed now and offers "Not needed": the only items
    /// the owner may dismiss. A dismissed item no longer listed is `Gone`.
    pub fn dismissable(&self, item: &str) -> Dismissable {
        let parts = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
        if parts.dismissed.contains(item) {
            return Dismissable::Already;
        }
        match parts.items.iter().find(|i| i.id == item) {
            None => Dismissable::NotListed,
            Some(i)
                if i.resolve.iter().any(
                    |r| matches!(r, Resolve::Application { action } if action == "not_needed"),
                ) =>
            {
                Dismissable::Yes
            }
            Some(_) => Dismissable::NotFinished,
        }
    }
}

/// Whether an item can be dismissed now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dismissable {
    /// Listed and finished.
    Yes,
    /// Dismissed already: dismissing again changes nothing.
    Already,
    /// Not in the list as of the kernel source's cursor.
    NotListed,
    /// Listed, and still waiting on the owner: it can only be resolved.
    NotFinished,
}

fn dismissal_cursor(seq: Option<i64>) -> String {
    seq.map_or_else(|| "start".to_owned(), |s| format!("d{s}"))
}

fn compose(p: &Parts) -> View {
    View {
        sources: vec![p.kernel.clone(), p.gateway.clone()],
        items: p
            .items
            .iter()
            .filter(|i| !p.dismissed.contains(&i.id))
            .cloned()
            .collect(),
    }
}

/// The index could not be stored or loaded.
#[derive(Debug)]
pub struct StoreError(pub String);

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "needs-you index: {}", self.0)
    }
}

impl std::error::Error for StoreError {}

/// Why the stored index could not be loaded.
#[derive(Debug)]
pub enum LoadError {
    /// The store could not be read (for a while: try again).
    Read(StoreError),
    /// What is stored cannot be decoded (for good: it will not change).
    Decode(StoreError),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(e) | Self::Decode(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LoadError {}

/// The stored index: the fold and its cursor, written together, with each
/// chat's name and last owner input ([`Chats`]) applied to the same events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    /// What the fold has applied.
    pub cursor: Cursor,
    /// The fold.
    pub fold: Fold,
    /// The chats' names and last inputs. Kept when the fold starts again
    /// from the start of the log (applying them again changes nothing), so
    /// a name whose first input the log no longer holds survives.
    #[serde(default)]
    pub chats: Chats,
}

/// Where the index is kept.
#[derive(Debug)]
pub enum IndexStore {
    /// `gateway.needs_you_index` (`migrations/0003_needs_you_index.sql`).
    Postgres(PgIndex),
    /// In memory, for tests. Its reads fail while the flag is set.
    Memory(Mutex<Option<String>>, AtomicBool),
}

impl IndexStore {
    /// An in-memory store, empty.
    pub fn memory() -> Self {
        Self::Memory(Mutex::new(None), AtomicBool::new(false))
    }

    /// An in-memory store's reads fail from now on, or work again. Writes
    /// still work. For tests; a PostgreSQL store is unchanged.
    pub fn set_unreadable(&self, unreadable: bool) {
        if let Self::Memory(_, flag) = self {
            flag.store(unreadable, Ordering::SeqCst);
        }
    }

    /// The stored text, whatever its format, for a memory store.
    fn memory_text(
        m: &Mutex<Option<String>>,
        unreadable: &AtomicBool,
    ) -> Result<Option<String>, StoreError> {
        if unreadable.load(Ordering::SeqCst) {
            return Err(StoreError("load: unreadable (test)".into()));
        }
        Ok(m.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }

    /// The stored index, if there is one in this format.
    pub async fn load(&self) -> Result<Option<Stored>, LoadError> {
        let text = match self {
            Self::Postgres(p) => p.load().await,
            Self::Memory(m, u) => Self::memory_text(m, u),
        }
        .map_err(LoadError::Read)?;
        text.map(|t| {
            serde_json::from_str(&t)
                .map_err(|e| LoadError::Decode(StoreError(format!("decode: {e}"))))
        })
        .transpose()
    }

    /// Writes the fold and its cursor, replacing what was there.
    pub async fn save(&self, stored: &Stored) -> Result<(), StoreError> {
        let text = serde_json::to_string(stored).map_err(|e| StoreError(format!("encode: {e}")))?;
        match self {
            Self::Postgres(p) => p.save(&stored.cursor, &text).await,
            Self::Memory(m, _) => {
                *m.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
                Ok(())
            }
        }
    }

    /// The stored chats, whatever the fold's format: a new format of the
    /// fold drops the fold, and the names are carried over. `None` when
    /// nothing is stored or it holds no chats.
    pub async fn carried_chats(&self) -> Result<Option<Chats>, LoadError> {
        let text = match self {
            Self::Postgres(p) => p.load_any_format().await,
            Self::Memory(m, u) => Self::memory_text(m, u),
        }
        .map_err(LoadError::Read)?;
        let Some(text) = text else {
            return Ok(None);
        };
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| LoadError::Decode(StoreError(format!("decode: {e}"))))?;
        match value.get("chats") {
            None => Ok(None),
            Some(c) => serde_json::from_value(c.clone())
                .map(Some)
                .map_err(|e| LoadError::Decode(StoreError(format!("decode chats: {e}")))),
        }
    }

    /// Drops the index. The next [`follow`] rebuilds it from the log.
    pub async fn drop_index(&self) -> Result<(), StoreError> {
        match self {
            Self::Postgres(p) => p.clear().await,
            Self::Memory(m, _) => {
                *m.lock().unwrap_or_else(PoisonError::into_inner) = None;
                Ok(())
            }
        }
    }
}

/// The PostgreSQL index.
#[derive(Debug)]
pub struct PgIndex {
    conn: Arc<Lazy>,
}

impl PgIndex {
    /// The index over the gateway's connection.
    pub fn new(conn: Arc<Lazy>) -> Self {
        Self { conn }
    }

    async fn client(&self) -> Result<Arc<tokio_postgres::Client>, StoreError> {
        self.conn.client().await.map_err(StoreError)
    }

    async fn load(&self) -> Result<Option<String>, StoreError> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT fold FROM gateway.needs_you_index WHERE format = $1",
                &[&FORMAT],
            )
            .await
            .map_err(|e| StoreError(format!("load: {e}")))?;
        Ok(row.map(|r| r.get(0)))
    }

    async fn load_any_format(&self) -> Result<Option<String>, StoreError> {
        let c = self.client().await?;
        let row = c
            .query_opt("SELECT fold FROM gateway.needs_you_index", &[])
            .await
            .map_err(|e| StoreError(format!("load: {e}")))?;
        Ok(row.map(|r| r.get(0)))
    }

    async fn save(&self, cursor: &Cursor, text: &str) -> Result<(), StoreError> {
        let c = self.client().await?;
        c.execute(
            "INSERT INTO gateway.needs_you_index (singleton, format, cursor, fold) \
             VALUES (true, $1, $2, $3) \
             ON CONFLICT (singleton) DO UPDATE SET format = $1, cursor = $2, fold = $3, \
             written_at = now()",
            &[&FORMAT, &cursor.to_string(), &text],
        )
        .await
        .map_err(|e| StoreError(format!("save: {e}")))?;
        Ok(())
    }

    async fn clear(&self) -> Result<(), StoreError> {
        let c = self.client().await?;
        c.execute("DELETE FROM gateway.needs_you_index", &[])
            .await
            .map_err(|e| StoreError(format!("drop: {e}")))?;
        Ok(())
    }
}

/// Where the owner's dismissals are kept: owned, in the gateway's store.
#[derive(Debug)]
pub enum DismissStore {
    /// `gateway.needs_you_dismissed` (`migrations/0004_needs_you_dismissed.sql`).
    Postgres(Arc<Lazy>),
    /// In memory, for tests; `fail` makes every call fail.
    Memory {
        /// The items, in order.
        items: Mutex<Vec<String>>,
        /// Whether calls fail.
        fail: std::sync::atomic::AtomicBool,
    },
}

impl DismissStore {
    /// An in-memory store, empty.
    pub fn memory() -> Self {
        Self::Memory {
            items: Mutex::new(Vec::new()),
            fail: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn memory_failed(fail: &std::sync::atomic::AtomicBool) -> Result<(), StoreError> {
        if fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(StoreError("unavailable".into()));
        }
        Ok(())
    }

    /// Every dismissed item, and the newest `seq`.
    pub async fn load(&self) -> Result<(BTreeSet<String>, Option<i64>), StoreError> {
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(StoreError)?;
                let rows = c
                    .query(
                        "SELECT item, seq FROM gateway.needs_you_dismissed ORDER BY seq",
                        &[],
                    )
                    .await
                    .map_err(|e| StoreError(format!("load dismissals: {e}")))?;
                let seq = rows.last().map(|r| r.get::<_, i64>(1));
                Ok((rows.into_iter().map(|r| r.get(0)).collect(), seq))
            }
            Self::Memory { items, fail } => {
                Self::memory_failed(fail)?;
                let items = items.lock().unwrap_or_else(PoisonError::into_inner);
                let seq = i64::try_from(items.len()).ok().filter(|n| *n > 0);
                Ok((items.iter().cloned().collect(), seq))
            }
        }
    }

    /// Records a dismissal, once; returns its `seq`.
    pub async fn dismiss(&self, item: &str) -> Result<i64, StoreError> {
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(StoreError)?;
                let row = c
                    .query_one(
                        "WITH added AS (INSERT INTO gateway.needs_you_dismissed (item) VALUES ($1) \
                         ON CONFLICT (item) DO NOTHING RETURNING seq) \
                         SELECT seq FROM added UNION ALL \
                         SELECT seq FROM gateway.needs_you_dismissed WHERE item = $1 LIMIT 1",
                        &[&item],
                    )
                    .await
                    .map_err(|e| StoreError(format!("dismiss: {e}")))?;
                Ok(row.get(0))
            }
            Self::Memory { items, fail } => {
                Self::memory_failed(fail)?;
                let mut items = items.lock().unwrap_or_else(PoisonError::into_inner);
                let at = match items.iter().position(|i| i == item) {
                    Some(at) => at,
                    None => {
                        items.push(item.to_owned());
                        items.len() - 1
                    }
                };
                Ok(i64::try_from(at + 1).unwrap_or(i64::MAX))
            }
        }
    }
}

/// How long the loader waits before reading the dismissals again.
const DISMISSALS_RETRY: Duration = Duration::from_secs(5);

/// Loads the owner's dismissals into the view, reading again until it can.
/// Until then the gateway source says it could not be checked, and nothing
/// is hidden: a failure shows more, never less.
pub async fn load_dismissals(index: Arc<NeedsYou>, store: Arc<DismissStore>, diag: DiagnosticSink) {
    let mut reported = false;
    loop {
        match store.load().await {
            Ok((items, seq)) => {
                index.dismissals_loaded(items, seq);
                return;
            }
            Err(e) => {
                if !reported {
                    diag(Diagnostic {
                        stage: "needs_you_dismissals",
                        code: "store_unavailable",
                        detail: e.to_string(),
                    });
                    reported = true;
                }
                index.dismissals_unreadable("store_unavailable");
                tokio::time::sleep(DISMISSALS_RETRY).await;
            }
        }
    }
}

/// What the follower could use of the stored index.
enum Found {
    /// The index, in this format.
    Index(Box<Stored>),
    /// No usable index; the chats it carried, if any could be decoded.
    Chats(Option<Chats>),
}

/// The follower's working state.
struct Follower {
    index: Arc<NeedsYou>,
    kernel: Kernel,
    store: Arc<IndexStore>,
    diag: DiagnosticSink,
    cursor: Cursor,
    fold: Fold,
    /// Applied to the same events as the fold; see [`Chats`]. Shared with
    /// the published index and copied only when an input changes it.
    chats: Arc<Chats>,
    /// Whether what was stored has been read. Until it has, nothing is
    /// written over it: the chats cannot all be rebuilt from the log.
    loaded: bool,
    store_ok: bool,
    /// The list as last written.
    saved_items: Vec<Item>,
    /// Events applied since the last write.
    unsaved: u64,
    /// When the fold was last written.
    saved_at: std::time::Instant,
    push: Arc<dyn Push>,
    /// The approvals notified and not yet withdrawn.
    notified: BTreeSet<String>,
    /// Something the log gives once (a chat's opening or its first input)
    /// was read since the last write: written at once, since it may later be
    /// rotated out of the log.
    names_unsaved: bool,
}

/// The waiting approvals' IDs.
fn waiting_approvals(items: &[Item]) -> impl Iterator<Item = String> + '_ {
    items
        .iter()
        .filter(|i| i.kind == ItemKind::ApprovalWaiting)
        .map(|i| i.id.clone())
}

/// A waiting approval's notice: its kind and its chat, and no content. The
/// chat is named by its number: the name devices show is the first line of
/// its first input, which is content.
fn notice(item: &Item) -> Notice {
    Notice {
        key: item.id.clone(),
        kind: item.kind.as_str().to_owned(),
        chat: item
            .session
            .as_ref()
            .map_or_else(|| "Mitzo".to_owned(), |s| format!("Chat {s}")),
        path: format!("/needs-you?item={}", query_escape(&item.id)),
        // The icon's count is the index's own push (`NeedsYou::set_push`).
        badge: None,
    }
}

/// Percent-encodes everything but the unreserved characters.
fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The most events applied between two writes of the index.
const SAVE_EVERY_EVENTS: u64 = 1_000;

/// The longest the index goes unwritten while events are applied.
const SAVE_EVERY: Duration = Duration::from_secs(30);

/// The first wait before reading the log again after a failed read; it
/// doubles up to [`READ_RETRY_MAX`], and the connection changing or a live
/// event reads again sooner.
const READ_RETRY: Duration = Duration::from_secs(1);

/// The longest wait between reads after failed reads.
const READ_RETRY_MAX: Duration = Duration::from_secs(30);

impl Follower {
    fn report(&self, stage: &'static str, code: &'static str, detail: String) {
        (self.diag)(Diagnostic {
            stage,
            code,
            detail,
        });
    }

    /// Applies events after the cursor; the rest were applied already.
    fn apply(&mut self, events: &[mitzo_client_events::LoggedEvent]) -> bool {
        let mut moved = false;
        for e in events {
            if Cursor::At(e.position) > self.cursor {
                self.fold.apply(e);
                // The cursor is the event before `e` in the log: the follower
                // reads every event, unfiltered, in order.
                if Chats::concerns(e) && Arc::make_mut(&mut self.chats).apply(e, self.cursor) {
                    self.names_unsaved = true;
                }
                self.cursor = Cursor::At(e.position);
                self.unsaved += 1;
                moved = true;
            }
        }
        moved
    }

    /// Stores the fold if the list changed since the last write, or if
    /// enough events or time have passed. Most batches (streamed content)
    /// change nothing listed, and writing the whole fold for each would hold
    /// the follower behind the database. What is not yet written is replayed
    /// from the log after a restart: the stored fold and its cursor always
    /// agree.
    async fn save_if_due(&mut self) {
        if self.unsaved == 0 {
            return;
        }
        let items = self.fold.items();
        let due = items != self.saved_items
            || self.names_unsaved
            || self.unsaved >= SAVE_EVERY_EVENTS
            || self.saved_at.elapsed() >= SAVE_EVERY;
        if due {
            self.save().await;
            self.saved_items = items;
            self.unsaved = 0;
            self.names_unsaved = false;
            self.saved_at = std::time::Instant::now();
        }
    }

    /// Stores the fold with its cursor. A store that fails is reported once
    /// until it works again; the index goes on in memory, and a restart
    /// rebuilds what was not stored.
    async fn save(&mut self) {
        if !self.loaded {
            // What is stored could not be read at the start. Read it now,
            // and keep its chats, before writing over it; if it still
            // cannot be read, write nothing.
            if !self.reload_chats().await {
                if self.store_ok {
                    self.report(
                        "needs_you_save",
                        "store_unreadable",
                        "the stored index could not be read, so it is not written over".into(),
                    );
                }
                self.store_ok = false;
                return;
            }
            self.loaded = true;
        }
        let stored = Stored {
            cursor: self.cursor,
            fold: self.fold.clone(),
            chats: (*self.chats).clone(),
        };
        match self.store.save(&stored).await {
            Ok(()) => self.store_ok = true,
            Err(e) => {
                if self.store_ok {
                    self.report("needs_you_save", "store_unavailable", e.to_string());
                }
                self.store_ok = false;
            }
        }
    }

    fn publish(&self, health: Health, code: Option<&str>) {
        self.index.set_chats(self.chats.clone());
        self.index.publish(self.cursor, &self.fold, health, code);
    }

    /// Notifies each approval that has started waiting since the last
    /// notify, and withdraws each that has left the list, answered on any
    /// device, expired or cancelled (slice 14). Content-free. Called only
    /// when the fold has caught up with the log's head, and on live events:
    /// a catch-up page is a point in the past, and an approval waiting there
    /// may have been answered long ago.
    fn notify(&mut self) {
        let view = self.index.view();
        let waiting: BTreeSet<String> = waiting_approvals(&view.items).collect();
        for gone in self.notified.difference(&waiting) {
            self.push.withdraw(gone, None);
        }
        for item in view
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::ApprovalWaiting && !self.notified.contains(&i.id))
        {
            self.push.notify(notice(item));
        }
        self.notified = waiting;
    }

    /// What is stored, as far as it can be used: the index in this format,
    /// or only the chats (none when there are none, or they cannot be
    /// decoded and are lost). `None` when the store cannot be read now,
    /// which may pass. A row that cannot be decoded will not change, so it
    /// is not waited for: its chats are taken if they decode, and the rest is
    /// rebuilt from the log and written over it. Reported when `report`.
    async fn read_stored(&mut self, report: bool) -> Option<Found> {
        match self.store.load().await {
            Ok(Some(s)) => return Some(Found::Index(Box::new(s))),
            Ok(None) => {}
            Err(e @ LoadError::Decode(_)) => {
                if report {
                    self.report("needs_you_load", "index_undecodable", e.to_string());
                }
            }
            Err(e @ LoadError::Read(_)) => {
                if report {
                    self.report("needs_you_load", "index_unreadable", e.to_string());
                }
                return None;
            }
        }
        // Nothing usable in this format: a stored index of another format,
        // or one that cannot be decoded, may still carry the chats, which
        // the fold's new start applies again over.
        match self.store.carried_chats().await {
            Ok(chats) => Some(Found::Chats(chats)),
            Err(e @ LoadError::Decode(_)) => {
                if report {
                    self.report("needs_you_load", "chats_undecodable", e.to_string());
                }
                Some(Found::Chats(None))
            }
            Err(e @ LoadError::Read(_)) => {
                if report {
                    self.report("needs_you_load", "chats_unreadable", e.to_string());
                }
                None
            }
        }
    }

    /// Reads what is stored at the start. `false` if it could not be read.
    async fn load_stored(&mut self) -> bool {
        match self.read_stored(true).await {
            Some(Found::Index(s)) => {
                let Stored {
                    cursor,
                    fold,
                    chats,
                } = *s;
                self.cursor = cursor;
                self.fold = fold;
                self.chats = Arc::new(chats);
                true
            }
            Some(Found::Chats(chats)) => {
                if let Some(chats) = chats {
                    self.chats = Arc::new(chats);
                }
                true
            }
            None => false,
        }
    }

    /// Reads the stored chats again, after a start that could not, and takes
    /// in what they knew. The fold goes on from where it is. `false` if they
    /// still cannot be read.
    async fn reload_chats(&mut self) -> bool {
        let older = match self.read_stored(false).await {
            Some(Found::Index(s)) => Some(s.chats),
            Some(Found::Chats(chats)) => chats,
            None => return false,
        };
        if let Some(older) = older {
            Arc::make_mut(&mut self.chats).absorb(older);
        }
        true
    }

    /// Starts again from an empty fold at the start of the log. The chats
    /// are kept when the log is the one they were built from (applying the
    /// events again changes nothing, and names whose first input the log no
    /// longer holds survive), and are stored at once with the new cursor.
    /// Otherwise everything is dropped.
    async fn rebuild(&mut self, why: &str, keep_chats: bool) {
        self.report("needs_you_rebuild", "index_rebuilt", why.to_owned());
        self.cursor = Cursor::Start;
        self.fold = Fold::default();
        if keep_chats {
            self.save().await;
            return;
        }
        self.chats = Arc::new(Chats::default());
        if let Err(e) = self.store.drop_index().await {
            self.report("needs_you_rebuild", "store_unavailable", e.to_string());
        }
    }
}

/// Keeps the index: loads it, reads the log from its cursor to the head,
/// then follows the kernel's subscription. It runs until the subscription
/// is closed.
pub async fn follow(
    index: Arc<NeedsYou>,
    kernel: Kernel,
    store: Arc<IndexStore>,
    push: Arc<dyn Push>,
    diag: DiagnosticSink,
) {
    // Subscribed first: what arrives while the log is read is kept, and
    // applied only past the cursor the read reached.
    let mut live = kernel.live();
    let mut status = kernel.status();
    let mut f = Follower {
        index,
        kernel,
        store,
        diag,
        cursor: Cursor::Start,
        fold: Fold::default(),
        chats: Arc::new(Chats::default()),
        loaded: false,
        store_ok: true,
        saved_items: Vec::new(),
        unsaved: 0,
        saved_at: std::time::Instant::now(),
        push,
        notified: BTreeSet::new(),
        names_unsaved: false,
    };
    f.loaded = f.load_stored().await;
    f.saved_items = f.fold.items();
    // What the stored index already held was notified before a restart:
    // only approvals that start waiting after it are notified now.
    f.notified = waiting_approvals(&f.saved_items).collect();
    f.index.set_push(f.push.clone());
    f.publish(Health::CouldntCheck, Some(NOT_STARTED));
    let mut retry = READ_RETRY;
    'catch_up: loop {
        // Behind the head: nothing is notified, and the count is not pushed.
        f.index.set_caught_up(false);
        loop {
            let params = ReadParams {
                after: After::from(f.cursor),
                filter: None,
                limit: Some(READ_PAGE),
            };
            let kernel = f.kernel.clone();
            let read = tokio::task::spawn_blocking(move || kernel.read(&params)).await;
            match read {
                Ok(Ok(page)) => {
                    retry = READ_RETRY;
                    let before = f.cursor;
                    f.apply(&page.events);
                    let done = page.next == page.head || f.cursor == before;
                    f.save_if_due().await;
                    f.publish(Health::Ok, None);
                    if done {
                        // At the head: now the list is the present. The
                        // count is pushed before the notices, as on a live
                        // event (Centaur CEN-78564805AF9D).
                        f.index.set_caught_up(true);
                        f.notify();
                        break;
                    }
                }
                Ok(Err(ReadError::Refused(r)))
                    if matches!(
                        r.code,
                        ReadRefusalCode::HistoryRotated | ReadRefusalCode::CursorAhead
                    ) && f.cursor != Cursor::Start =>
                {
                    // The kernel no longer serves the log from this cursor
                    // (the chats stay: the same log, rotated), or the log is
                    // not the one the index was built from (they go too:
                    // its sessions are other sessions).
                    let keep = r.code == ReadRefusalCode::HistoryRotated;
                    f.rebuild(&format!("read refused: {:?}", r.code), keep)
                        .await;
                }
                failed => {
                    // The gateway's own code, or the kernel's refusal code.
                    let code: String = match &failed {
                        Ok(Err(ReadError::Gateway(c))) => code_str(*c).to_owned(),
                        Ok(Err(ReadError::Refused(r))) => serde_json::to_value(r.code)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_else(|| "read_failed".to_owned()),
                        Err(_) => "kernel_unreachable".to_owned(),
                        Ok(Ok(_)) => unreachable!("a page is handled above"),
                    };
                    match &failed {
                        Err(e) => f.report("needs_you_read", "read_task_failed", e.to_string()),
                        Ok(Err(ReadError::Refused(_))) => {
                            f.report("needs_you_read", "read_refused", code.clone());
                        }
                        _ => {}
                    }
                    f.publish(Health::CouldntCheck, Some(&code));
                    // Read again when the connection changes, a live event
                    // arrives, or the wait runs out: a kernel that stays
                    // connected and quiet is read again all the same.
                    tokio::select! {
                        changed = status.changed() => if changed.is_err() { return; },
                        msg = live.recv() => if matches!(msg, Err(broadcast::error::RecvError::Closed)) { return; },
                        () = tokio::time::sleep(retry) => {}
                    }
                    retry = (retry * 2).min(READ_RETRY_MAX);
                    continue;
                }
            }
        }
        loop {
            tokio::select! {
                changed = status.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let s = status.borrow_and_update().clone();
                    match s {
                        Status::Connected { .. } => continue 'catch_up,
                        Status::Unreachable { code } => {
                            f.publish(Health::CouldntCheck, Some(code_str(code)));
                        }
                        Status::Connecting => {
                            f.publish(Health::CouldntCheck, Some("kernel_unreachable"));
                        }
                    }
                }
                msg = live.recv() => match msg {
                    Ok(Live::Events(events)) => {
                        if f.apply(&events) {
                            f.save_if_due().await;
                            f.publish(Health::Ok, None);
                            f.notify();
                        }
                    }
                    Ok(Live::Resubscribed) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        continue 'catch_up;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    }
}
