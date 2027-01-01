//! The gateway's PostgreSQL connection and its migrations, shared by the
//! login store and the derived Needs-you index.

use std::sync::Arc;

use tokio_postgres::NoTls;

use crate::{Diagnostic, DiagnosticSink};

/// Every migration, in order. Each is idempotent and only goes forward.
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_device_logins",
        include_str!("../migrations/0001_device_logins.sql"),
    ),
    (
        "0002_push_devices",
        include_str!("../migrations/0002_push_devices.sql"),
    ),
    ("0002_owner_messages", crate::outbox::MIGRATION),
    (
        "0003_needs_you_index",
        include_str!("../migrations/0003_needs_you_index.sql"),
    ),
    (
        "0004_needs_you_dismissed",
        include_str!("../migrations/0004_needs_you_dismissed.sql"),
    ),
    (
        "0005_account_keys",
        include_str!("../migrations/0005_account_keys.sql"),
    ),
    (
        "0006_service_changes",
        include_str!("../migrations/0006_service_changes.sql"),
    ),
    (
        "0010_session_copies",
        include_str!("../migrations/0010_session_copies.sql"),
    ),
];

/// The longest a connection attempt may take.
pub const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The longest a call under [`within`] may take.
const WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

/// `call`, or an error if the database does not answer in time: that must not
/// look like one that has nothing. `what` names the call in the error.
pub(crate) async fn within<T>(
    what: &str,
    call: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(WITHIN, call)
        .await
        .unwrap_or_else(|_| Err(format!("{what}: no answer within {WITHIN:?}")))
}

/// One connection, made on first use and again after it closes.
pub struct Lazy {
    config: String,
    client: tokio::sync::Mutex<Option<Arc<tokio_postgres::Client>>>,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for Lazy {
    /// The connection string is not shown: it may hold a password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lazy").finish_non_exhaustive()
    }
}

impl Lazy {
    /// A connection over `config` (a libpq-style connection string).
    pub fn new(config: impl Into<String>, diag: DiagnosticSink) -> Self {
        Self {
            config: config.into(),
            client: tokio::sync::Mutex::new(None),
            diag,
        }
    }

    /// The connection, made again if it has closed. The error is the
    /// driver's, as text.
    pub async fn client(&self) -> Result<Arc<tokio_postgres::Client>, String> {
        let mut slot = self.client.lock().await;
        if let Some(c) = slot.as_ref()
            && !c.is_closed()
        {
            return Ok(c.clone());
        }
        *slot = None;
        // Bounded: a server that does not answer is an error, not a wait that
        // holds whoever needs the store (the Needs-you follower among them).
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
        let client = Arc::new(client);
        *slot = Some(client.clone());
        Ok(client)
    }

    /// Applies every migration in order, holding a transaction-scoped
    /// advisory lock so that two starting gateways do not race.
    pub async fn migrate(&self) -> Result<(), String> {
        let c = self.client().await?;
        let all: String = MIGRATIONS.iter().map(|(_, sql)| *sql).collect();
        let sql = format!(
            "BEGIN; SELECT pg_advisory_xact_lock(hashtext('mitzo-gateway')); {all} COMMIT;"
        );
        c.batch_execute(&sql)
            .await
            .map_err(|e| format!("migrate: {e}"))
    }
}
