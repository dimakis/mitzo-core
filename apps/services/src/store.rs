//! The services process's PostgreSQL store, and its migrations.
//!
//! One schema, `services`, owned by the role `mitzo_services`
//! (`migrations/provision.sql`), which has no right at all on the gateway's
//! schema; the gateway's role reads this one and cannot write it. The
//! split of the two stores is enforced by the database (application spec,
//! sections 3.4 and 3.5), and the tests that check each role's rights run
//! against PostgreSQL in CI.
//!
//! Every migration is idempotent and only goes forward. The store records
//! the versions it has applied in `services.applied_migrations` (owned: the
//! store's own bookkeeping), and the process refuses to start against a
//! store whose recorded versions it does not know. Each migration file
//! marks every table it creates with its kind — owned, derived or cache —
//! and a test fails the build on an unmarked table.
//!
//! The in-memory store is for tests: same operations, no database. It is
//! the single-file stand-in slice 1 asks for, as the gateway's is.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use mitzo_client_events::{Cursor, Name};
use tokio_postgres::NoTls;

use crate::{Diagnostic, DiagnosticSink};

/// Every migration, in order. Each is idempotent and only goes forward.
pub const MIGRATIONS: &[(&str, &str)] = &[(
    "0001_feed_cursors",
    include_str!("../migrations/0001_feed_cursors.sql"),
)];

/// The longest a connection attempt may take.
pub const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The PostgreSQL store over one connection string.
#[derive(Clone)]
pub struct PgStore {
    config: String,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for PgStore {
    /// The connection string is not shown: it may hold a password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgStore").finish_non_exhaustive()
    }
}

/// The store.
#[derive(Debug, Clone)]
pub enum Store {
    /// PostgreSQL.
    Postgres(PgStore),
    /// In memory, for tests.
    Memory(Arc<MemoryStore>),
}

impl Store {
    /// A PostgreSQL store over `config` (a libpq-style connection string).
    pub fn postgres(config: impl Into<String>, diag: DiagnosticSink) -> Self {
        Store::Postgres(PgStore {
            config: config.into(),
            diag,
        })
    }

    /// An empty in-memory store, for tests.
    pub fn memory() -> Self {
        Store::Memory(Arc::new(MemoryStore::default()))
    }

    /// Applies every migration, unless the store's recorded versions hold
    /// one this build does not know: it then refuses, having written
    /// nothing. The check and the migrations are one transaction under one
    /// lock.
    pub async fn migrate(&self) -> Result<(), String> {
        let Store::Postgres(pg) = self else {
            return Ok(());
        };
        let c = pg.client().await?;
        c.batch_execute(
            "BEGIN; \
             SELECT pg_advisory_xact_lock(hashtext('mitzo-services')); \
             CREATE TABLE IF NOT EXISTS services.applied_migrations ( \
                 version    text        PRIMARY KEY, \
                 applied_at timestamptz NOT NULL DEFAULT now() \
             );",
        )
        .await
        .map_err(|e| format!("migrate: {e}"))?;
        let known: Vec<&str> = MIGRATIONS.iter().map(|(v, _)| *v).collect();
        let rows = c
            .query(
                "SELECT version FROM services.applied_migrations WHERE version <> ALL($1)",
                &[&known],
            )
            .await
            .map_err(|e| format!("migrate: {e}"))?;
        let unknown: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
        if !unknown.is_empty() {
            // Closing the connection here rolls the transaction back.
            return Err(format!(
                "the store's schema holds migration(s) this build does not know: {}",
                unknown.join(", ")
            ));
        }
        let all: String = MIGRATIONS
            .iter()
            .map(|(version, sql)| {
                format!(
                    "{sql}\nINSERT INTO services.applied_migrations (version) \
                     VALUES ('{version}') ON CONFLICT DO NOTHING;\n"
                )
            })
            .collect();
        c.batch_execute(&format!("{all}COMMIT;"))
            .await
            .map_err(|e| format!("migrate: {e}"))
    }

    /// The named service's last applied cursor, if it has one.
    pub async fn cursor(&self, service: &Name) -> Result<Option<Cursor>, String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                let row = c
                    .query_opt(
                        "SELECT cursor FROM services.feed_cursors WHERE service = $1",
                        &[&service.as_str().to_owned()],
                    )
                    .await
                    .map_err(|e| format!("read the feed cursor: {e}"))?;
                row.map(|r| r.get::<_, String>(0))
                    .map(|s| Cursor::try_from(s).map_err(|e| format!("stored cursor: {e}")))
                    .transpose()
            }
            Store::Memory(m) => {
                let rows = m.rows.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(rows
                    .get(service.as_str())
                    .map(|s| Cursor::try_from(s.clone()).map_err(|e| format!("stored cursor: {e}")))
                    .transpose()?)
            }
        }
    }

    /// Records `cursor` as the named service's last applied position, in
    /// one write with what it learned from the events up to it (at P1 the
    /// cursor is all a named service learns; later slices write their own
    /// tables in the same statement as this one).
    pub async fn apply(&self, service: &Name, cursor: Cursor) -> Result<(), String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                c.execute(
                    "INSERT INTO services.feed_cursors (service, cursor) VALUES ($1, $2) \
                     ON CONFLICT (service) DO UPDATE \
                     SET cursor = excluded.cursor, applied_at = now()",
                    &[&service.as_str().to_owned(), &cursor.to_string()],
                )
                .await
                .map_err(|e| format!("apply the feed cursor: {e}"))?;
                Ok(())
            }
            Store::Memory(m) => {
                let mut rows = m.rows.lock().unwrap_or_else(PoisonError::into_inner);
                rows.insert(service.as_str().to_owned(), cursor.to_string());
                Ok(())
            }
        }
    }

    /// Whether the store answers at all.
    pub async fn healthy(&self) -> bool {
        match self {
            Store::Postgres(pg) => pg.client().await.is_ok(),
            Store::Memory(_) => true,
        }
    }
}

impl PgStore {
    /// One connection per call: the calls are rare (a cursor per applied
    /// page) and the store is local, so a held connection buys nothing and
    /// a server restart must not hold the process's threads.
    async fn client(&self) -> Result<Arc<tokio_postgres::Client>, String> {
        let (client, connection) = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio_postgres::connect(&self.config, NoTls),
        )
        .await
        .map_err(|_| format!("connect: no answer within {CONNECT_TIMEOUT:?}"))?
        .map_err(|e| format!("connect: {e}"))?;
        let diag = self.diag.clone();
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                diag(Diagnostic {
                    stage: "store_connection",
                    code: "store_connection_closed",
                    detail: e.to_string(),
                });
            }
        });
        Ok(Arc::new(client))
    }
}

/// The in-memory store, for tests.
#[derive(Debug, Default)]
pub struct MemoryStore {
    /// Service name to its cursor's text form.
    pub rows: Mutex<BTreeMap<String, String>>,
}
