//! The services process's PostgreSQL store, and its migrations.
//!
//! One schema, `services`, owned by the role `mitzo_services`
//! (`migrations/provision.sql`), which has no right at all on the gateway's
//! schema; the gateway's role reads this one and cannot write it. The
//! split of the two stores is enforced by the database (application spec,
//! sections 3.4 and 3.5), and the tests that check each role's rights run
//! against PostgreSQL in CI.
//!
//! That split holds only for a process that connects as `mitzo_services`,
//! so [`local_database`] refuses a connection string that names another
//! role, or a server that is not on this machine, before anything connects;
//! and every connection is checked again before it is used, for a role that
//! has gained an administrator's right or a membership in another role.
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
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use mitzo_client_events::{Cursor, Name};
use tokio_postgres::NoTls;
use tokio_postgres::config::Host;

use crate::inbox::MemoryInbox;
use crate::knowledge::part::Part;
use crate::operations::MemoryTables;
use crate::pull_requests::MemoryPulls;
use crate::{Diagnostic, DiagnosticSink};

/// Every migration, in order. Each is idempotent and only goes forward.
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_feed_cursors",
        include_str!("../migrations/0001_feed_cursors.sql"),
    ),
    (
        "0002_tool_operations",
        include_str!("../migrations/0002_tool_operations.sql"),
    ),
    ("0003_inbox", include_str!("../migrations/0003_inbox.sql")),
    (
        "0004_gateway_channel",
        include_str!("../migrations/0004_gateway_channel.sql"),
    ),
    (
        "0005_tool_calls_outside",
        include_str!("../migrations/0005_tool_calls_outside.sql"),
    ),
    (
        "0006_inbox_attempts",
        include_str!("../migrations/0006_inbox_attempts.sql"),
    ),
    (
        "0007_pull_requests",
        include_str!("../migrations/0007_pull_requests.sql"),
    ),
    (
        "0008_knowledge_part",
        include_str!("../migrations/0008_knowledge_part.sql"),
    ),
];

/// The longest a connection attempt may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest the migrations may take, waiting for their lock included.
pub const MIGRATE_TIMEOUT: Duration = Duration::from_secs(30);

/// The services' own role.
pub const ROLE: &str = "mitzo_services";

/// Who the connection is, and whether that role has a right it should not
/// have: an attribute that passes the schemas' rights, or a membership in
/// any other role.
const WHO: &str = "SELECT session_user::text, current_user::text, \
     r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls, \
     EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members m WHERE m.member = r.oid) \
     FROM pg_catalog.pg_roles r WHERE r.rolname = session_user";

/// Reads a connection string, and refuses one that names another role than
/// [`ROLE`] or a host that is not a local socket or a literal loopback
/// address. The string is never part of the error: it may hold a password.
pub fn local_database(text: &str) -> Result<tokio_postgres::Config, String> {
    let config: tokio_postgres::Config = text
        .parse()
        .map_err(|_| "database is not a PostgreSQL connection string".to_owned())?;
    if config.get_user() != Some(ROLE) {
        return Err(format!("database must name user={ROLE}"));
    }
    let hosts = config.get_hosts();
    let addresses = config.get_hostaddrs();
    let local = hosts.iter().all(|h| match h {
        Host::Unix(_) => true,
        Host::Tcp(name) => name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()),
    }) && addresses.iter().all(IpAddr::is_loopback);
    if !local || (hosts.is_empty() && addresses.is_empty()) {
        return Err(
            "database must name a local socket's directory or a literal loopback address as its \
             host: the connection is not encrypted"
                .into(),
        );
    }
    Ok(config)
}

/// The PostgreSQL store over one connection configuration.
#[derive(Clone)]
pub struct PgStore {
    config: Arc<tokio_postgres::Config>,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for PgStore {
    /// The connection is not shown: it may hold a password.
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
    /// A PostgreSQL store over `config` (see [`local_database`]).
    pub fn postgres(config: tokio_postgres::Config, diag: DiagnosticSink) -> Self {
        Store::Postgres(PgStore {
            config: Arc::new(config),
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
    /// lock, and take at most [`MIGRATE_TIMEOUT`] once connected.
    pub async fn migrate(&self) -> Result<(), String> {
        self.migrate_within(MIGRATE_TIMEOUT).await
    }

    /// [`Store::migrate`], with its own limit.
    pub async fn migrate_within(&self, limit: Duration) -> Result<(), String> {
        let Store::Postgres(pg) = self else {
            return Ok(());
        };
        let c = pg.client().await.map_err(|e| format!("migrate: {e}"))?;
        tokio::time::timeout(limit, Self::migrate_over(&c, limit))
            .await
            .unwrap_or_else(|_| Err(format!("migrate: not finished within {limit:?}")))
    }

    /// The migrations, over one connection. Dropping it rolls them back.
    async fn migrate_over(c: &tokio_postgres::Client, limit: Duration) -> Result<(), String> {
        // The server gives up first, so the error says what it waited for,
        // and it does not go on waiting for a client that has gone.
        let wait = (limit / 2).as_millis().max(1);
        c.batch_execute(&format!(
            "BEGIN; \
             SET LOCAL lock_timeout = {wait}; \
             SET LOCAL statement_timeout = {wait}; \
             SELECT pg_advisory_xact_lock(hashtext('mitzo-services'));"
        ))
        .await
        .map_err(|e| format!("migrate: take the migration lock: {e}"))?;
        c.batch_execute(
            "CREATE TABLE IF NOT EXISTS services.applied_migrations ( \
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
    pub(crate) async fn client(&self) -> Result<Arc<tokio_postgres::Client>, String> {
        tokio::time::timeout(CONNECT_TIMEOUT, self.connect())
            .await
            .map_err(|_| format!("connect: no answer within {CONNECT_TIMEOUT:?}"))?
    }

    /// Connects, and checks who the connection is.
    async fn connect(&self) -> Result<Arc<tokio_postgres::Client>, String> {
        let (client, connection) = self
            .config
            .connect(NoTls)
            .await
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
        let who = client
            .query_one(WHO, &[])
            .await
            .map_err(|e| format!("check the store's role: {e}"))?;
        let (session, current): (String, String) = (who.get(0), who.get(1));
        if session != ROLE || current != ROLE {
            return Err(format!(
                "the store's role is {session} acting as {current}, and must be {ROLE}"
            ));
        }
        if who.get(2) || who.get(3) {
            return Err(format!(
                "the role {ROLE} is an administrator or a member of another role; it must have no \
                 right but on its own schema (migrations/provision.sql)"
            ));
        }
        Ok(Arc::new(client))
    }
}

/// The in-memory store, for tests.
#[derive(Debug, Default)]
pub struct MemoryStore {
    /// Service name to its cursor's text form.
    pub rows: Mutex<BTreeMap<String, String>>,
    /// What the tool provider keeps.
    tools: Mutex<MemoryTables>,
    /// What the last look at the owner's publication came to.
    pub part: Mutex<Option<Result<Part, &'static str>>>,
    /// The session inbox.
    inbox: Arc<tokio::sync::Mutex<MemoryInbox>>,
    /// What the pull-request watch keeps.
    pulls: Mutex<MemoryPulls>,
}

impl MemoryStore {
    /// The tool provider's tables. Holding them is one transaction.
    pub(crate) fn tools(&self) -> MutexGuard<'_, MemoryTables> {
        self.tools.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The pull-request watch's tables.
    pub(crate) fn pulls(&self) -> MutexGuard<'_, MemoryPulls> {
        self.pulls.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The inbox's tables. Holding them is one transaction.
    pub(crate) async fn inbox(&self) -> tokio::sync::OwnedMutexGuard<MemoryInbox> {
        Arc::clone(&self.inbox).lock_owned().await
    }
}
