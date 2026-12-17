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
//! The application's other sources (the gateway's store, the services'
//! store and the orchestrator) join the list as they are built; each comes
//! with its own cursor. There is no order across sources.

pub mod fold;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pg_tests {
    //! The index's table against a real server, like the login store's
    //! (`cargo test -p mitzo-gateway -- --ignored`), under the same lock.

    use super::{Cursor, Fold, IndexStore, PgIndex, Stored};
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
        };
        index.save(&first).await.unwrap();
        assert_eq!(index.load().await.unwrap(), Some(first));
        let second = Stored {
            cursor: Cursor::At(Position::new(9, 1)),
            fold: Fold::default(),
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
}

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mitzo_client_events::{After, Cursor};
use mitzo_client_transport::wire::{ReadParams, ReadRefusalCode};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use crate::kernel::{Kernel, Live, ReadError, Status, code_str};
use crate::pg::Lazy;
use crate::{Diagnostic, DiagnosticSink};

pub use fold::{Fold, Item, ItemGroup, ItemKind, Resolve};

/// The stored fold's format. A stored index in another format is dropped
/// and rebuilt.
pub const FORMAT: i32 = 1;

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

/// One source as a device sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceView {
    /// Its name: `kernel`.
    pub source: String,
    /// What it has been read up to.
    pub cursor: Cursor,
    /// Whether it could be checked.
    pub health: Health,
    /// Why not, from the gateway's closed list of codes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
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
        self.sources
            .iter()
            .find(|s| s.source == "kernel")
            .map_or(Cursor::Start, |s| s.cursor)
    }
}

/// The index's published view.
#[derive(Debug)]
pub struct NeedsYou {
    view: watch::Sender<Arc<View>>,
}

impl Default for NeedsYou {
    fn default() -> Self {
        Self::new()
    }
}

impl NeedsYou {
    /// Before its first read: no items, and the kernel not checked yet.
    pub fn new() -> Self {
        let (view, _) = watch::channel(Arc::new(View {
            sources: vec![kernel_source(
                Cursor::Start,
                Health::CouldntCheck,
                Some(NOT_STARTED),
            )],
            items: Vec::new(),
        }));
        Self { view }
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
                || v.sources.iter().any(|s| {
                    s.source == "kernel"
                        && s.health == Health::CouldntCheck
                        && s.code.as_deref() != Some(NOT_STARTED)
                })
        };
        match tokio::time::timeout(wait, rx.wait_for(ready)).await {
            Ok(Ok(v)) => v.clone(),
            _ => self.view(),
        }
    }

    fn publish(&self, cursor: Cursor, fold: &Fold, health: Health, code: Option<&str>) {
        let view = View {
            sources: vec![kernel_source(cursor, health, code)],
            items: fold.items(),
        };
        self.view.send_if_modified(|old| {
            if **old == view {
                false
            } else {
                *old = Arc::new(view);
                true
            }
        });
    }
}

fn kernel_source(cursor: Cursor, health: Health, code: Option<&str>) -> SourceView {
    SourceView {
        source: "kernel".into(),
        cursor,
        health,
        code: code.map(str::to_owned),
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

/// The stored index: the fold and its cursor, written together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    /// What the fold has applied.
    pub cursor: Cursor,
    /// The fold.
    pub fold: Fold,
}

/// Where the index is kept.
#[derive(Debug)]
pub enum IndexStore {
    /// `gateway.needs_you_index` (`migrations/0002_needs_you_index.sql`).
    Postgres(PgIndex),
    /// In memory, for tests.
    Memory(Mutex<Option<String>>),
}

impl IndexStore {
    /// An in-memory store, empty.
    pub fn memory() -> Self {
        Self::Memory(Mutex::new(None))
    }

    /// The stored index, if there is one in this format.
    pub async fn load(&self) -> Result<Option<Stored>, StoreError> {
        let text = match self {
            Self::Postgres(p) => p.load().await?,
            Self::Memory(m) => m.lock().unwrap_or_else(PoisonError::into_inner).clone(),
        };
        text.map(|t| serde_json::from_str(&t).map_err(|e| StoreError(format!("decode: {e}"))))
            .transpose()
    }

    /// Writes the fold and its cursor, replacing what was there.
    pub async fn save(&self, stored: &Stored) -> Result<(), StoreError> {
        let text = serde_json::to_string(stored).map_err(|e| StoreError(format!("encode: {e}")))?;
        match self {
            Self::Postgres(p) => p.save(&stored.cursor, &text).await,
            Self::Memory(m) => {
                *m.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
                Ok(())
            }
        }
    }

    /// Drops the index. The next [`follow`] rebuilds it from the log.
    pub async fn drop_index(&self) -> Result<(), StoreError> {
        match self {
            Self::Postgres(p) => p.clear().await,
            Self::Memory(m) => {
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

/// The follower's working state.
struct Follower {
    index: Arc<NeedsYou>,
    kernel: Kernel,
    store: Arc<IndexStore>,
    diag: DiagnosticSink,
    cursor: Cursor,
    fold: Fold,
    store_ok: bool,
}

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
                self.cursor = Cursor::At(e.position);
                moved = true;
            }
        }
        moved
    }

    /// Stores the fold with its cursor. A store that fails is reported once
    /// until it works again; the index goes on in memory, and a restart
    /// rebuilds what was not stored.
    async fn save(&mut self) {
        let stored = Stored {
            cursor: self.cursor,
            fold: self.fold.clone(),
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
        self.index.publish(self.cursor, &self.fold, health, code);
    }

    /// Starts again from an empty fold at the start of the log.
    async fn rebuild(&mut self, why: &str) {
        self.report("needs_you_rebuild", "index_rebuilt", why.to_owned());
        self.cursor = Cursor::Start;
        self.fold = Fold::default();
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
        store_ok: true,
    };
    match f.store.load().await {
        Ok(Some(s)) => {
            f.cursor = s.cursor;
            f.fold = s.fold;
        }
        Ok(None) => {}
        Err(e) => f.report("needs_you_load", "index_unreadable", e.to_string()),
    }
    f.publish(Health::CouldntCheck, Some(NOT_STARTED));
    'catch_up: loop {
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
                    let before = f.cursor;
                    if f.apply(&page.events) {
                        f.save().await;
                    }
                    let done = page.next == page.head || f.cursor == before;
                    f.publish(Health::Ok, None);
                    if done {
                        break;
                    }
                }
                Ok(Err(ReadError::Refused(r)))
                    if matches!(
                        r.code,
                        ReadRefusalCode::HistoryRotated | ReadRefusalCode::CursorAhead
                    ) && f.cursor != Cursor::Start =>
                {
                    // The kernel no longer serves the log from this cursor,
                    // or the log is not the one the index was built from.
                    f.rebuild(&format!("read refused: {:?}", r.code)).await;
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
                    // Wait for the connection to change, then read again.
                    tokio::select! {
                        changed = status.changed() => if changed.is_err() { return; },
                        msg = live.recv() => if matches!(msg, Err(broadcast::error::RecvError::Closed)) { return; },
                    }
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
                            f.save().await;
                            f.publish(Health::Ok, None);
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
