//! Device logins: the gateway's one table (`migrations/0001_device_logins.sql`).
//!
//! A login is a random 256-bit token handed to the device once, in an
//! `HttpOnly` cookie. The table keeps only the token's SHA-256, the device's
//! name and the expiry. Ending a login (expiry or sign-out) refuses that
//! device and changes nothing else.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use tokio_postgres::NoTls;

use crate::{Diagnostic, DiagnosticSink};

/// The migration, applied at start-up. Idempotent.
pub const MIGRATION: &str = include_str!("../migrations/0001_device_logins.sql");

/// The longest device name, in characters.
pub const DEVICE_MAX: usize = 80;

/// How long an expired login's row is kept, in days, before a sign-in
/// deletes it.
pub const EXPIRED_KEPT_DAYS: i32 = 7;

/// A live login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    /// Its row.
    pub id: i64,
    /// The device's name, as the owner gave it.
    pub device: String,
    /// When it expires, in milliseconds since the Unix epoch.
    pub expires_at_ms: i64,
}

/// What a presented token is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// A live login.
    Live(Login),
    /// A login that has expired.
    Expired,
    /// No login has this token (never issued, or signed out).
    Unknown,
}

/// A new login and the token for its device. The token is shown once.
#[derive(Debug)]
pub struct Issued {
    /// The login.
    pub login: Login,
    /// The device's token.
    pub token: String,
}

/// The store could not be used.
#[derive(Debug)]
pub struct StoreError(pub String);

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "login store: {}", self.0)
    }
}

impl std::error::Error for StoreError {}

/// The login store.
pub enum Logins {
    /// PostgreSQL: the only store outside tests.
    Postgres(PgLogins),
    /// In memory, with a clock the test moves.
    #[cfg(test)]
    Memory(memory::MemoryLogins),
}

impl std::fmt::Debug for Logins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Postgres(_) => f.write_str("Logins::Postgres"),
            #[cfg(test)]
            Self::Memory(_) => f.write_str("Logins::Memory"),
        }
    }
}

fn new_token() -> Result<(String, [u8; 32]), StoreError> {
    let mut raw = [0u8; 32];
    SystemRandom::new()
        .fill(&mut raw)
        .map_err(|_| StoreError("the system's random source failed".into()))?;
    let token = URL_SAFE_NO_PAD.encode(raw);
    Ok((token.clone(), token_digest(&token)))
}

/// The stored form of a token.
pub fn token_digest(token: &str) -> [u8; 32] {
    let d = digest(&SHA256, token.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

impl Logins {
    /// Signs a device in for `hours`.
    pub async fn sign_in(&self, device: &str, hours: u32) -> Result<Issued, StoreError> {
        match self {
            Self::Postgres(p) => p.sign_in(device, hours).await,
            #[cfg(test)]
            Self::Memory(m) => m.sign_in(device, hours),
        }
    }

    /// Checks a presented token.
    pub async fn check(&self, token: &str) -> Result<Check, StoreError> {
        match self {
            Self::Postgres(p) => p.check(token).await,
            #[cfg(test)]
            Self::Memory(m) => Ok(m.check(token)),
        }
    }

    /// Ends one login. Nothing else changes.
    pub async fn sign_out(&self, id: i64) -> Result<(), StoreError> {
        match self {
            Self::Postgres(p) => p.sign_out(id).await,
            #[cfg(test)]
            Self::Memory(m) => {
                m.sign_out(id);
                Ok(())
            }
        }
    }

    /// Login `id` now: [`Check::Live`], [`Check::Expired`], or
    /// [`Check::Unknown`] once signed out.
    pub async fn state(&self, id: i64) -> Result<Check, StoreError> {
        match self {
            Self::Postgres(p) => p.state(id).await,
            #[cfg(test)]
            Self::Memory(m) => Ok(m.state(id)),
        }
    }
}

/// The PostgreSQL store. Reconnects when its connection has closed.
pub struct PgLogins {
    config: String,
    client: tokio::sync::Mutex<Option<Arc<tokio_postgres::Client>>>,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for PgLogins {
    /// The connection string is not shown: it may hold a password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgLogins").finish_non_exhaustive()
    }
}

impl PgLogins {
    /// A store over `config` (a libpq-style connection string). Connects on
    /// first use.
    pub fn new(config: impl Into<String>, diag: DiagnosticSink) -> Self {
        Self {
            config: config.into(),
            client: tokio::sync::Mutex::new(None),
            diag,
        }
    }

    async fn client(&self) -> Result<Arc<tokio_postgres::Client>, StoreError> {
        let mut slot = self.client.lock().await;
        if let Some(c) = slot.as_ref()
            && !c.is_closed()
        {
            return Ok(c.clone());
        }
        *slot = None;
        let (client, connection) = tokio_postgres::connect(&self.config, NoTls)
            .await
            .map_err(|e| StoreError(format!("connect: {e}")))?;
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

    /// Applies the gateway's migrations in order (the logins', then the
    /// owner's messages' and holds', [`crate::outbox::MIGRATION`]), holding a
    /// transaction-scoped advisory lock so that two starting gateways do not
    /// race.
    pub async fn migrate(&self) -> Result<(), StoreError> {
        let c = self.client().await?;
        let outbox = crate::outbox::MIGRATION;
        let sql = format!(
            "BEGIN; SELECT pg_advisory_xact_lock(hashtext('mitzo-gateway')); {MIGRATION} {outbox} COMMIT;"
        );
        c.batch_execute(&sql)
            .await
            .map_err(|e| StoreError(format!("migrate: {e}")))
    }

    async fn sign_in(&self, device: &str, hours: u32) -> Result<Issued, StoreError> {
        let (token, hashed) = new_token()?;
        let c = self.client().await?;
        // Bounded storage: logins expired for longer than EXPIRED_KEPT_DAYS go
        // when another device signs in. Until then a device that presents an
        // expired login is told it expired, not that it was never signed in.
        c.execute(
            "DELETE FROM gateway.device_logins \
             WHERE expires_at < now() - make_interval(days => $1)",
            &[&EXPIRED_KEPT_DAYS],
        )
        .await
        .map_err(|e| StoreError(format!("prune: {e}")))?;
        let hours = i32::try_from(hours).map_err(|_| StoreError("hours out of range".into()))?;
        let row = c
            .query_one(
                "INSERT INTO gateway.device_logins (device, token_sha256, expires_at) \
                 VALUES ($1, $2, now() + make_interval(hours => $3)) \
                 RETURNING id, (extract(epoch FROM expires_at) * 1000)::bigint",
                &[&device, &hashed.as_slice(), &hours],
            )
            .await
            .map_err(|e| StoreError(format!("sign in: {e}")))?;
        Ok(Issued {
            login: Login {
                id: row.get(0),
                device: device.to_owned(),
                expires_at_ms: row.get(1),
            },
            token,
        })
    }

    async fn check(&self, token: &str) -> Result<Check, StoreError> {
        let hashed = token_digest(token);
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT id, device, (extract(epoch FROM expires_at) * 1000)::bigint, \
                        expires_at > now() \
                 FROM gateway.device_logins WHERE token_sha256 = $1",
                &[&hashed.as_slice()],
            )
            .await
            .map_err(|e| StoreError(format!("check: {e}")))?;
        Ok(match row {
            None => Check::Unknown,
            Some(r) if r.get::<_, bool>(3) => Check::Live(Login {
                id: r.get(0),
                device: r.get(1),
                expires_at_ms: r.get(2),
            }),
            Some(_) => Check::Expired,
        })
    }

    async fn sign_out(&self, id: i64) -> Result<(), StoreError> {
        let c = self.client().await?;
        c.execute("DELETE FROM gateway.device_logins WHERE id = $1", &[&id])
            .await
            .map_err(|e| StoreError(format!("sign out: {e}")))?;
        Ok(())
    }

    async fn state(&self, id: i64) -> Result<Check, StoreError> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT device, (extract(epoch FROM expires_at) * 1000)::bigint, \
                        expires_at > now() \
                 FROM gateway.device_logins WHERE id = $1",
                &[&id],
            )
            .await
            .map_err(|e| StoreError(format!("state: {e}")))?;
        Ok(match row {
            None => Check::Unknown,
            Some(r) if r.get::<_, bool>(2) => Check::Live(Login {
                id,
                device: r.get(0),
                expires_at_ms: r.get(1),
            }),
            Some(_) => Check::Expired,
        })
    }

    /// Ends a login now, as its expiry would. For tests and for the owner's
    /// local tooling; nothing else changes.
    pub async fn expire(&self, id: i64) -> Result<(), StoreError> {
        let c = self.client().await?;
        c.execute(
            "UPDATE gateway.device_logins SET expires_at = signed_in_at + interval '1 microsecond' \
             WHERE id = $1",
            &[&id],
        )
        .await
        .map_err(|e| StoreError(format!("expire: {e}")))?;
        Ok(())
    }
}

/// The lock every PostgreSQL test of the gateway holds: each recreates the
/// `gateway` schema.
#[cfg(test)]
pub(crate) const fn pg_serial() -> &'static tokio::sync::Mutex<()> {
    static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    &SERIAL
}

#[cfg(test)]
mod pg_tests {
    //! The PostgreSQL store against a real server, run with
    //! `MITZO_GATEWAY_TEST_DATABASE` set to a connection string whose role
    //! may create the `gateway` schema: `cargo test -p mitzo-gateway --
    //! --ignored`. CI runs them once its PostgreSQL step is on the default
    //! branch. They share one schema, so each holds [`SERIAL`] throughout.

    use std::sync::Arc;

    use super::{Check, EXPIRED_KEPT_DAYS, Logins, PgLogins};

    /// One test at a time: each recreates the `gateway` schema.
    static SERIAL: &tokio::sync::Mutex<()> = super::pg_serial();

    async fn store() -> PgLogins {
        let url = std::env::var("MITZO_GATEWAY_TEST_DATABASE")
            .expect("MITZO_GATEWAY_TEST_DATABASE names the test database");
        let (c, conn) = tokio_postgres::connect(&url, tokio_postgres::NoTls)
            .await
            .expect("connects");
        tokio::spawn(conn);
        c.batch_execute("DROP SCHEMA IF EXISTS gateway CASCADE; CREATE SCHEMA gateway;")
            .await
            .expect("a fresh schema");
        let s = PgLogins::new(url, Arc::new(|_| {}));
        s.migrate().await.expect("migrates");
        s.migrate().await.expect("migrating again changes nothing");
        s
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_login_lives_expires_and_signs_out() {
        let _one = SERIAL.lock().await;
        let pg = store().await;
        let logins = Logins::Postgres(pg);
        let a = logins.sign_in("phone", 24).await.unwrap();
        let b = logins.sign_in("laptop", 1).await.unwrap();
        assert_ne!(a.token, b.token);
        assert_eq!(
            logins.check(&a.token).await.unwrap(),
            Check::Live(a.login.clone())
        );
        assert_eq!(logins.check("forged").await.unwrap(), Check::Unknown);
        let Logins::Postgres(pg) = &logins else {
            unreachable!()
        };
        pg.expire(a.login.id).await.unwrap();
        assert_eq!(logins.check(&a.token).await.unwrap(), Check::Expired);
        assert_eq!(logins.state(a.login.id).await.unwrap(), Check::Expired);
        // Ending one login leaves the other.
        assert_eq!(
            logins.state(b.login.id).await.unwrap(),
            Check::Live(b.login.clone())
        );
        logins.sign_out(b.login.id).await.unwrap();
        assert_eq!(logins.check(&b.token).await.unwrap(), Check::Unknown);
        assert_eq!(logins.state(b.login.id).await.unwrap(), Check::Unknown);
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn only_the_tokens_digest_is_stored() {
        let _one = SERIAL.lock().await;
        let pg = store().await;
        let issued = Logins::Postgres(pg).sign_in("phone", 24).await.unwrap();
        let c = direct().await;
        let row = c
            .query_one(
                "SELECT token_sha256 FROM gateway.device_logins WHERE id = $1",
                &[&issued.login.id],
            )
            .await
            .unwrap();
        let stored: Vec<u8> = row.get(0);
        assert_eq!(stored, super::token_digest(&issued.token).to_vec());
        assert_ne!(stored, issued.token.as_bytes());
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_sign_in_deletes_logins_long_expired_and_keeps_recent_ones() {
        let _one = SERIAL.lock().await;
        let pg = store().await;
        let logins = Logins::Postgres(pg);
        let old = logins.sign_in("old phone", 1).await.unwrap();
        let recent = logins.sign_in("recent phone", 1).await.unwrap();
        let c = direct().await;
        // `old` expired long ago, `recent` a moment ago.
        c.execute(
            "UPDATE gateway.device_logins \
             SET signed_in_at = now() - make_interval(days => $2 + 2), \
                 expires_at = now() - make_interval(days => $2 + 1) WHERE id = $1",
            &[&old.login.id, &EXPIRED_KEPT_DAYS],
        )
        .await
        .unwrap();
        c.execute(
            "UPDATE gateway.device_logins \
             SET signed_in_at = now() - interval '2 hours', \
                 expires_at = now() - interval '1 hour' WHERE id = $1",
            &[&recent.login.id],
        )
        .await
        .unwrap();
        logins.sign_in("new phone", 1).await.unwrap();
        assert_eq!(logins.check(&old.token).await.unwrap(), Check::Unknown);
        assert_eq!(logins.check(&recent.token).await.unwrap(), Check::Expired);
    }

    /// A connection of the test's own, beside the store's.
    async fn direct() -> tokio_postgres::Client {
        let url = std::env::var("MITZO_GATEWAY_TEST_DATABASE").unwrap();
        let (c, conn) = tokio_postgres::connect(&url, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn);
        c
    }
}

#[cfg(test)]
pub mod memory {
    //! The in-memory store, for tests only.

    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::{Check, Issued, Login, StoreError, new_token, token_digest};

    #[derive(Debug)]
    pub struct MemoryLogins {
        pub now_ms: AtomicI64,
        rows: Mutex<HashMap<[u8; 32], Login>>,
        next: AtomicI64,
    }

    impl Default for MemoryLogins {
        /// Its clock starts at the wall clock, which the event stream's
        /// expiry timer also uses.
        fn default() -> Self {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis();
            Self {
                now_ms: AtomicI64::new(i64::try_from(now).unwrap()),
                rows: Mutex::new(HashMap::new()),
                next: AtomicI64::new(0),
            }
        }
    }

    impl MemoryLogins {
        pub fn sign_in(&self, device: &str, hours: u32) -> Result<Issued, StoreError> {
            let (token, hashed) = new_token()?;
            // As the PostgreSQL store: long-expired logins go on a sign-in.
            let cutoff = self.now_ms.load(Ordering::SeqCst)
                - i64::from(super::EXPIRED_KEPT_DAYS) * 86_400_000;
            self.rows
                .lock()
                .unwrap()
                .retain(|_, l| l.expires_at_ms >= cutoff);
            let login = Login {
                id: self.next.fetch_add(1, Ordering::SeqCst) + 1,
                device: device.to_owned(),
                expires_at_ms: self.now_ms.load(Ordering::SeqCst) + i64::from(hours) * 3_600_000,
            };
            self.rows.lock().unwrap().insert(hashed, login.clone());
            Ok(Issued { login, token })
        }

        pub fn check(&self, token: &str) -> Check {
            match self.rows.lock().unwrap().get(&token_digest(token)) {
                None => Check::Unknown,
                Some(l) if l.expires_at_ms > self.now_ms.load(Ordering::SeqCst) => {
                    Check::Live(l.clone())
                }
                Some(_) => Check::Expired,
            }
        }

        pub fn sign_out(&self, id: i64) {
            self.rows.lock().unwrap().retain(|_, l| l.id != id);
        }

        pub fn state(&self, id: i64) -> Check {
            let now = self.now_ms.load(Ordering::SeqCst);
            match self.rows.lock().unwrap().values().find(|l| l.id == id) {
                None => Check::Unknown,
                Some(l) if l.expires_at_ms > now => Check::Live(l.clone()),
                Some(_) => Check::Expired,
            }
        }

        /// Ends login `id` now, as its expiry would.
        pub fn expire(&self, id: i64) {
            let now = self.now_ms.load(Ordering::SeqCst);
            for l in self.rows.lock().unwrap().values_mut() {
                if l.id == id {
                    l.expires_at_ms = now;
                }
            }
        }
    }
}
