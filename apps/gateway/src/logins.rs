//! Device logins (`migrations/0001_device_logins.sql`).
//!
//! A login is a random 256-bit token handed to the device once, in an
//! `HttpOnly` cookie. The table keeps only the token's SHA-256, the device's
//! name and the expiry. Ending a login (expiry or sign-out) refuses that
//! device and changes nothing else.
//!
//! A login may also carry its device's push registration
//! (`migrations/0002_push_devices.sql`): the phone shell's APNs token, which
//! goes with the login's row. With it may come the digests of the phone's two
//! notification secrets (`migrations/0007_phone_answers.sql`): each does one
//! thing ([`PhoneUse`]), for as long as the login is live, and is no login.
//!
//! The store is asked about every request. The gateway also remembers, in
//! memory and by digest, the logins the store has lately said are live, so
//! that one of them can still stop a session while the store does not answer
//! ([`Logins::lately_live`]). Nothing else uses that.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::DiagnosticSink;
use crate::deliver::now_ms;
use crate::pg::Lazy;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mitzo_crypto_provider::digest::sha256;

/// One device's push registration: its login and its APNs device token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushDevice {
    /// The login it was registered with.
    pub login_id: i64,
    /// The device token, lowercase hexadecimal.
    pub token: String,
}

/// Whether `token` has the shape of an APNs device token: 64 to 200
/// lowercase hexadecimal digits.
pub fn is_push_token(token: &str) -> bool {
    (64..=200).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What one of a phone's notification secrets may do. It may do nothing
/// else, and the other secret may not do it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneUse {
    /// Read an approval that is waiting.
    Read,
    /// Approve it once, or reject it.
    Answer,
}

/// The digests of a phone's two notification secrets, each the SHA-256 of
/// the secret's text. The gateway never has the secrets until one is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhoneDigests {
    /// Of the secret for [`PhoneUse::Read`].
    pub reads: [u8; 32],
    /// Of the secret for [`PhoneUse::Answer`].
    pub answers: [u8; 32],
}

/// The longest device name, in characters.
pub const DEVICE_MAX: usize = 80;

/// How long an expired login's row is kept, in days, before a sign-in
/// deletes it.
pub const EXPIRED_KEPT_DAYS: i32 = 7;

/// How long after the store last said that a login is live it can still stop
/// a session while the store does not answer, in milliseconds.
pub const LATELY_MS: i64 = 15 * 60 * 1000;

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

/// One device's login, as the owner's list of devices shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRow {
    /// Its login's row.
    pub id: i64,
    /// The device's name, as the owner gave it.
    pub device: String,
    /// When its login expires (or expired), in milliseconds since the Unix epoch.
    pub expires_at_ms: i64,
    /// Whether its login is live; an expired one is listed until a sign-in
    /// deletes it ([`EXPIRED_KEPT_DAYS`]).
    pub live: bool,
    /// Whether it is registered for push.
    pub push: bool,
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

/// The logins the store has lately said are live, by their token's digest.
#[derive(Default)]
struct Lately(Mutex<Remembered>);

#[derive(Default)]
struct Remembered {
    /// Each login, and when the store was asked about it, in milliseconds
    /// since the Unix epoch.
    logins: HashMap<[u8; 32], (Login, i64)>,
    /// Counts the times a login ended. An answer to a question asked before
    /// the last of them may be older than that end, and is not remembered.
    ends: u64,
}

impl std::fmt::Debug for Lately {
    /// The digests are not shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lately").finish_non_exhaustive()
    }
}

impl Lately {
    fn lock(&self) -> MutexGuard<'_, Remembered> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// To be taken before the store is asked, and given with its answer.
    fn ends(&self) -> u64 {
        self.lock().ends
    }

    /// The store's answer about the login with `digest`, asked at `asked_ms`.
    fn answered(&self, digest: [u8; 32], found: &Check, ends: u64, asked_ms: i64) {
        let mut r = self.lock();
        match found {
            Check::Live(l) if r.ends == ends => {
                r.logins.retain(|_, (_, at)| asked_ms - *at < LATELY_MS);
                r.logins.insert(digest, (l.clone(), asked_ms));
            }
            Check::Live(_) => {}
            Check::Expired | Check::Unknown => {
                if r.logins.remove(&digest).is_some() {
                    r.ends += 1;
                }
            }
        }
    }

    /// The same about login `id`, if it is remembered.
    fn answered_by_id(&self, id: i64, found: &Check, ends: u64, asked_ms: i64) {
        let digest = self
            .lock()
            .logins
            .iter()
            .find_map(|(d, (l, _))| (l.id == id).then_some(*d));
        if let Some(digest) = digest {
            self.answered(digest, found, ends, asked_ms);
        }
    }

    fn end(&self, id: i64) {
        let mut r = self.lock();
        r.logins.retain(|_, (l, _)| l.id != id);
        r.ends += 1;
    }

    /// Login `id` is being ended: it is forgotten now, before the store is
    /// told, and again when this is dropped, done or given up. So neither a
    /// store that fails midway nor a check made meanwhile leaves it behind.
    fn ending(&self, id: i64) -> Ending<'_> {
        self.end(id);
        Ending(self, id)
    }

    /// The login with `digest`, if it has not expired and the store was asked
    /// about it less than [`LATELY_MS`] ago. With the clock set back to
    /// before that, neither is known, and there is none.
    fn get(&self, digest: &[u8; 32], now_ms: i64) -> Option<Login> {
        let r = self.lock();
        let (login, at) = r.logins.get(digest)?;
        let live = now_ms < login.expires_at_ms && (0..LATELY_MS).contains(&(now_ms - at));
        live.then(|| login.clone())
    }
}

struct Ending<'a>(&'a Lately, i64);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        self.0.end(self.1);
    }
}

fn new_token() -> Result<(String, [u8; 32]), StoreError> {
    let mut raw = [0u8; 32];
    mitzo_crypto_provider::rand::fill(&mut raw)
        .map_err(|_| StoreError("the system's random source failed".into()))?;
    let token = URL_SAFE_NO_PAD.encode(raw);
    Ok((token.clone(), token_digest(&token)))
}

/// The stored form of a token.
pub fn token_digest(token: &str) -> [u8; 32] {
    sha256(token.as_bytes())
}

impl Logins {
    fn lately(&self) -> &Lately {
        match self {
            Self::Postgres(p) => &p.lately,
            #[cfg(test)]
            Self::Memory(m) => &m.lately,
        }
    }

    fn now_ms(&self) -> i64 {
        match self {
            Self::Postgres(_) => now_ms(),
            #[cfg(test)]
            Self::Memory(m) => m.now_ms.load(std::sync::atomic::Ordering::SeqCst),
        }
    }

    /// The login with this token, if the store said less than [`LATELY_MS`]
    /// ago that it is live, and it has neither ended nor expired since. Only
    /// for stopping a session, and only once the store has failed to answer.
    pub fn lately_live(&self, token: &str) -> Option<Login> {
        self.lately().get(&token_digest(token), self.now_ms())
    }

    /// Signs a device in for `hours`.
    pub async fn sign_in(&self, device: &str, hours: u32) -> Result<Issued, StoreError> {
        match self {
            Self::Postgres(p) => p.sign_in(device, hours).await,
            #[cfg(test)]
            Self::Memory(m) => {
                m.gate().await?;
                m.sign_in(device, hours)
            }
        }
    }

    /// Checks a presented token.
    pub async fn check(&self, token: &str) -> Result<Check, StoreError> {
        let (ends, asked) = (self.lately().ends(), self.now_ms());
        let found = match self {
            Self::Postgres(p) => p.check(token).await?,
            #[cfg(test)]
            Self::Memory(m) => {
                m.gate().await?;
                m.check(token)
            }
        };
        self.lately()
            .answered(token_digest(token), &found, ends, asked);
        Ok(found)
    }

    /// Ends one login. Nothing else changes.
    pub async fn sign_out(&self, id: i64) -> Result<(), StoreError> {
        let _ending = self.lately().ending(id);
        match self {
            Self::Postgres(p) => p.sign_out(id).await,
            #[cfg(test)]
            Self::Memory(m) => {
                m.gate().await?;
                m.sign_out(id);
                Ok(())
            }
        }
    }

    /// Login `id` now: [`Check::Live`], [`Check::Expired`], or
    /// [`Check::Unknown`] once signed out.
    pub async fn state(&self, id: i64) -> Result<Check, StoreError> {
        let (ends, asked) = (self.lately().ends(), self.now_ms());
        let found = match self {
            Self::Postgres(p) => p.state(id).await?,
            #[cfg(test)]
            Self::Memory(m) => {
                m.gate().await?;
                m.state(id)
            }
        };
        self.lately().answered_by_id(id, &found, ends, asked);
        Ok(found)
    }

    /// Every device's login, live or expired, oldest first.
    pub async fn devices(&self) -> Result<Vec<DeviceRow>, StoreError> {
        match self {
            Self::Postgres(p) => p.devices().await,
            #[cfg(test)]
            Self::Memory(m) => Ok(m.devices()),
        }
    }

    /// Moves live login `id`'s expiry to `hours` from now, keeping its
    /// token. `None`: the login is not live (expired or gone), and nothing
    /// changed; an expired login is renewed by signing in again.
    pub async fn renew(&self, id: i64, hours: u32) -> Result<Option<Login>, StoreError> {
        match self {
            Self::Postgres(p) => p.renew(id, hours).await,
            #[cfg(test)]
            Self::Memory(m) => Ok(m.renew(id, hours)),
        }
    }

    /// Registers `token` (see [`is_push_token`]) for login `login_id`,
    /// replacing that login's earlier token and taking the token from any
    /// other login that had it. `secrets` replaces the digests the login had,
    /// and `None` leaves it with none. `false`: the login no longer exists
    /// (signed out meanwhile), and nothing was stored.
    pub async fn register_push(
        &self,
        login_id: i64,
        token: &str,
        secrets: Option<PhoneDigests>,
    ) -> Result<bool, StoreError> {
        match self {
            Self::Postgres(p) => p.register_push(login_id, token, secrets).await,
            #[cfg(test)]
            Self::Memory(m) => Ok(m.register_push(login_id, token, secrets)),
        }
    }

    /// Checks a phone's notification secret for one use: [`Check::Live`]
    /// with the login it was registered by, [`Check::Expired`] once that
    /// login has expired, and [`Check::Unknown`] for a secret nobody
    /// registered for this use, or whose device is signed out.
    pub async fn check_phone(&self, secret: &str, may: PhoneUse) -> Result<Check, StoreError> {
        match self {
            Self::Postgres(p) => p.check_phone(secret, may).await,
            #[cfg(test)]
            Self::Memory(m) => {
                m.gate().await?;
                Ok(m.check_phone(secret, may))
            }
        }
    }

    /// Ends login `login_id`'s push. The login is unchanged.
    pub async fn unregister_push(&self, login_id: i64) -> Result<(), StoreError> {
        match self {
            Self::Postgres(p) => p.unregister_push(login_id).await,
            #[cfg(test)]
            Self::Memory(m) => {
                m.unregister_push(login_id);
                Ok(())
            }
        }
    }

    /// Every device with push whose login is live or expired for less than
    /// [`EXPIRED_KEPT_DAYS`]: a device whose login has just expired is still
    /// told that something waits, and signs in again to see it; one that has
    /// not signed in for longer gets nothing. A signed-out device has no row.
    pub async fn push_devices(&self) -> Result<Vec<PushDevice>, StoreError> {
        match self {
            Self::Postgres(p) => p.push_devices().await,
            #[cfg(test)]
            Self::Memory(m) => Ok(m.push_devices()),
        }
    }

    /// Forgets a token the push service says is no longer valid.
    pub async fn forget_push_token(&self, token: &str) -> Result<(), StoreError> {
        match self {
            Self::Postgres(p) => p.forget_push_token(token).await,
            #[cfg(test)]
            Self::Memory(m) => {
                m.forget_push_token(token);
                Ok(())
            }
        }
    }
}

/// The PostgreSQL store. Reconnects when its connection has closed.
#[derive(Debug)]
pub struct PgLogins {
    conn: Arc<Lazy>,
    lately: Lately,
}

impl PgLogins {
    /// A store over `config` (a libpq-style connection string). Connects on
    /// first use.
    pub fn new(config: impl Into<String>, diag: DiagnosticSink) -> Self {
        Self::over(Arc::new(Lazy::new(config, diag)))
    }

    /// A store over a connection it shares.
    pub fn over(conn: Arc<Lazy>) -> Self {
        Self {
            conn,
            lately: Lately::default(),
        }
    }

    /// The connection, to share with the gateway's other tables.
    pub fn connection(&self) -> Arc<Lazy> {
        self.conn.clone()
    }

    async fn client(&self) -> Result<Arc<tokio_postgres::Client>, StoreError> {
        self.conn.client().await.map_err(StoreError)
    }

    /// Applies every migration of the gateway's store ([`crate::pg::MIGRATIONS`]).
    pub async fn migrate(&self) -> Result<(), StoreError> {
        self.conn.migrate().await.map_err(StoreError)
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

    async fn check_phone(&self, secret: &str, may: PhoneUse) -> Result<Check, StoreError> {
        let hashed = token_digest(secret);
        let sql = match may {
            PhoneUse::Read => {
                "SELECT l.id, l.device, (extract(epoch FROM l.expires_at) * 1000)::bigint, \
                        l.expires_at > now() \
                 FROM gateway.push_devices p \
                 JOIN gateway.device_logins l ON l.id = p.login_id \
                 WHERE p.reads_sha256 = $1"
            }
            PhoneUse::Answer => {
                "SELECT l.id, l.device, (extract(epoch FROM l.expires_at) * 1000)::bigint, \
                        l.expires_at > now() \
                 FROM gateway.push_devices p \
                 JOIN gateway.device_logins l ON l.id = p.login_id \
                 WHERE p.answers_sha256 = $1"
            }
        };
        let c = self.client().await?;
        let row = c
            .query_opt(sql, &[&hashed.as_slice()])
            .await
            .map_err(|e| StoreError(format!("check phone: {e}")))?;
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

    async fn devices(&self) -> Result<Vec<DeviceRow>, StoreError> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT l.id, l.device, (extract(epoch FROM l.expires_at) * 1000)::bigint, \
                        l.expires_at > now(), p.login_id IS NOT NULL \
                 FROM gateway.device_logins l \
                 LEFT JOIN gateway.push_devices p ON p.login_id = l.id \
                 ORDER BY l.id",
                &[],
            )
            .await
            .map_err(|e| StoreError(format!("devices: {e}")))?;
        Ok(rows
            .iter()
            .map(|r| DeviceRow {
                id: r.get(0),
                device: r.get(1),
                expires_at_ms: r.get(2),
                live: r.get(3),
                push: r.get(4),
            })
            .collect())
    }

    async fn renew(&self, id: i64, hours: u32) -> Result<Option<Login>, StoreError> {
        let hours = i32::try_from(hours).map_err(|_| StoreError("hours out of range".into()))?;
        let c = self.client().await?;
        let row = c
            .query_opt(
                "UPDATE gateway.device_logins \
                 SET expires_at = now() + make_interval(hours => $2) \
                 WHERE id = $1 AND expires_at > now() \
                 RETURNING device, (extract(epoch FROM expires_at) * 1000)::bigint",
                &[&id, &hours],
            )
            .await
            .map_err(|e| StoreError(format!("renew: {e}")))?;
        Ok(row.map(|r| Login {
            id,
            device: r.get(0),
            expires_at_ms: r.get(1),
        }))
    }

    /// Ends a login now, as its expiry would. For tests and for the owner's
    /// local tooling; nothing else changes.
    pub async fn expire(&self, id: i64) -> Result<(), StoreError> {
        let _ending = self.lately.ending(id);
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

    async fn register_push(
        &self,
        login_id: i64,
        token: &str,
        secrets: Option<PhoneDigests>,
    ) -> Result<bool, StoreError> {
        use tokio_postgres::error::SqlState;
        let reads = secrets.as_ref().map(|s| s.reads.as_slice());
        let answers = secrets.as_ref().map(|s| s.answers.as_slice());
        let c = self.client().await?;
        // Two statements, on a connection other requests share, so not one
        // transaction: a token moves to the login that registered it last,
        // and so do the secrets, which the same phone keeps when it signs in
        // again. Another login registering the same ones between the two makes
        // the insert conflict on them; then both run once more. A login
        // signed out meanwhile fails the foreign key: no row, and its device
        // is told it is not signed in.
        for _ in 0..2 {
            c.execute(
                "DELETE FROM gateway.push_devices \
                 WHERE login_id <> $2 \
                   AND (apns_token = $1 OR reads_sha256 = $3 OR answers_sha256 = $4)",
                &[&token, &login_id, &reads, &answers],
            )
            .await
            .map_err(|e| StoreError(format!("register push: {e}")))?;
            match c
                .execute(
                    "INSERT INTO gateway.push_devices \
                         (login_id, apns_token, reads_sha256, answers_sha256) \
                     VALUES ($1, $2, $3, $4) \
                     ON CONFLICT (login_id) DO UPDATE \
                     SET apns_token = EXCLUDED.apns_token, \
                         reads_sha256 = EXCLUDED.reads_sha256, \
                         answers_sha256 = EXCLUDED.answers_sha256, \
                         registered_at = now()",
                    &[&login_id, &token, &reads, &answers],
                )
                .await
            {
                Ok(_) => return Ok(true),
                Err(e) if e.code() == Some(&SqlState::FOREIGN_KEY_VIOLATION) => return Ok(false),
                Err(e) if e.code() == Some(&SqlState::UNIQUE_VIOLATION) => continue,
                Err(e) => return Err(StoreError(format!("register push: {e}"))),
            }
        }
        Err(StoreError(
            "register push: another login took the same token or secrets twice meanwhile".into(),
        ))
    }

    async fn unregister_push(&self, login_id: i64) -> Result<(), StoreError> {
        let c = self.client().await?;
        c.execute(
            "DELETE FROM gateway.push_devices WHERE login_id = $1",
            &[&login_id],
        )
        .await
        .map_err(|e| StoreError(format!("unregister push: {e}")))?;
        Ok(())
    }

    async fn push_devices(&self) -> Result<Vec<PushDevice>, StoreError> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT p.login_id, p.apns_token \
                 FROM gateway.push_devices p \
                 JOIN gateway.device_logins l ON l.id = p.login_id \
                 WHERE l.expires_at > now() - make_interval(days => $1) \
                 ORDER BY p.login_id",
                &[&EXPIRED_KEPT_DAYS],
            )
            .await
            .map_err(|e| StoreError(format!("push devices: {e}")))?;
        Ok(rows
            .iter()
            .map(|r| PushDevice {
                login_id: r.get(0),
                token: r.get(1),
            })
            .collect())
    }

    async fn forget_push_token(&self, token: &str) -> Result<(), StoreError> {
        let c = self.client().await?;
        c.execute(
            "DELETE FROM gateway.push_devices WHERE apns_token = $1",
            &[&token],
        )
        .await
        .map_err(|e| StoreError(format!("forget push token: {e}")))?;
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
pub(crate) mod pg_tests {
    //! The PostgreSQL store against a real server, run with
    //! `MITZO_GATEWAY_TEST_DATABASE` set to a connection string whose role
    //! may create the `gateway` schema: `cargo test -p mitzo-gateway --
    //! --ignored`. CI runs them once its PostgreSQL step is on the default
    //! branch. They share one schema, so each holds [`SERIAL`] throughout.

    use std::sync::Arc;

    use super::{Check, EXPIRED_KEPT_DAYS, Logins, PgLogins};

    /// One test at a time: each recreates the `gateway` schema.
    pub(crate) static SERIAL: &tokio::sync::Mutex<()> = super::pg_serial();

    pub(crate) async fn store() -> PgLogins {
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

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_push_token_follows_its_login() {
        let _one = SERIAL.lock().await;
        super::tests::push_token_follows_its_login(Logins::Postgres(store().await)).await;
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_phones_secrets_do_one_thing_each_and_end_with_its_login() {
        let _one = SERIAL.lock().await;
        super::tests::phone_secrets_do_one_thing_each(
            Logins::Postgres(store().await),
            async |l: &Logins, id| match l {
                Logins::Postgres(p) => p.expire(id).await.unwrap(),
                Logins::Memory(_) => unreachable!("a PostgreSQL store"),
            },
        )
        .await;
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_registration_made_before_the_secrets_has_none_and_is_kept() {
        let _one = SERIAL.lock().await;
        let pg = store().await;
        let logins = Logins::Postgres(pg);
        let id = logins.sign_in("phone", 24).await.unwrap().login.id;
        let c = direct().await;
        // The table as 0002 left it, with a row, migrated again.
        c.batch_execute(
            "ALTER TABLE gateway.push_devices \
             DROP COLUMN reads_sha256 CASCADE, DROP COLUMN answers_sha256 CASCADE",
        )
        .await
        .unwrap();
        c.execute(
            "INSERT INTO gateway.push_devices (login_id, apns_token) VALUES ($1, $2)",
            &[&id, &"a7".repeat(32)],
        )
        .await
        .unwrap();
        let Logins::Postgres(pg) = &logins else {
            unreachable!()
        };
        pg.migrate().await.unwrap();
        assert_eq!(logins.push_devices().await.unwrap().len(), 1);
        assert_eq!(
            logins.check_phone("", super::PhoneUse::Read).await.unwrap(),
            Check::Unknown
        );
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn devices_are_listed_renewed_and_removed() {
        let _one = SERIAL.lock().await;
        super::tests::devices_are_listed_renewed_and_removed(
            Logins::Postgres(store().await),
            async |l: &Logins, id| match l {
                Logins::Postgres(p) => p.expire(id).await.unwrap(),
                Logins::Memory(_) => unreachable!("a PostgreSQL store"),
            },
        )
        .await;
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn push_stops_once_a_login_has_been_expired_for_the_kept_days() {
        let _one = SERIAL.lock().await;
        let logins = Logins::Postgres(store().await);
        let old = logins.sign_in("lost phone", 1).await.unwrap().login.id;
        let recent = logins.sign_in("phone", 1).await.unwrap().login.id;
        for (id, token) in [(old, "d4"), (recent, "e5")] {
            assert!(
                logins
                    .register_push(id, &token.repeat(32), None)
                    .await
                    .unwrap()
            );
        }
        let c = direct().await;
        c.execute(
            "UPDATE gateway.device_logins \
             SET signed_in_at = now() - make_interval(days => $2 + 2), \
                 expires_at = now() - make_interval(days => $2 + 1) WHERE id = $1",
            &[&old, &EXPIRED_KEPT_DAYS],
        )
        .await
        .unwrap();
        c.execute(
            "UPDATE gateway.device_logins \
             SET signed_in_at = now() - interval '2 hours', \
                 expires_at = now() - interval '1 hour' WHERE id = $1",
            &[&recent],
        )
        .await
        .unwrap();
        let ids: Vec<i64> = logins
            .push_devices()
            .await
            .unwrap()
            .into_iter()
            .map(|d| d.login_id)
            .collect();
        assert_eq!(ids, [recent]);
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

    use std::collections::{BTreeMap, HashMap};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

    use super::{
        Check, DeviceRow, Issued, Lately, Login, PhoneDigests, PhoneUse, PushDevice, StoreError,
        new_token, token_digest,
    };

    /// A push registration's row: its token, and the phone's digests.
    type Registered = (String, Option<PhoneDigests>);

    #[derive(Debug)]
    pub struct MemoryLogins {
        pub now_ms: AtomicI64,
        rows: Mutex<HashMap<[u8; 32], Login>>,
        next: AtomicI64,
        push: Mutex<BTreeMap<i64, Registered>>,
        pub(super) lately: Lately,
        down: AtomicBool,
        hung: AtomicBool,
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
                push: Mutex::new(BTreeMap::new()),
                lately: Lately::default(),
                down: AtomicBool::new(false),
                hung: AtomicBool::new(false),
            }
        }
    }

    impl MemoryLogins {
        /// Makes the store unreachable, or reachable again, for the calls
        /// that decide whether a device is signed in.
        pub fn set_down(&self, down: bool) {
            self.down.store(down, Ordering::SeqCst);
        }

        /// Makes the same calls wait with no answer, or answer again.
        pub fn set_hung(&self, hung: bool) {
            self.hung.store(hung, Ordering::SeqCst);
        }

        pub(super) async fn gate(&self) -> Result<(), StoreError> {
            if self.hung.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            if self.down.load(Ordering::SeqCst) {
                return Err(StoreError("connect: the test database is down".into()));
            }
            Ok(())
        }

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

        /// As the table's foreign key: a push registration lasts as long as
        /// its login's row.
        fn live_push(&self) -> std::sync::MutexGuard<'_, BTreeMap<i64, Registered>> {
            let ids: Vec<i64> = self.rows.lock().unwrap().values().map(|l| l.id).collect();
            let mut push = self.push.lock().unwrap();
            push.retain(|id, _| ids.contains(id));
            push
        }

        pub fn register_push(
            &self,
            login_id: i64,
            token: &str,
            secrets: Option<PhoneDigests>,
        ) -> bool {
            let exists = self.rows.lock().unwrap().values().any(|l| l.id == login_id);
            if !exists {
                return false;
            }
            let mut push = self.live_push();
            push.retain(|id, (t, s)| {
                let same = |of: fn(&PhoneDigests) -> [u8; 32]| {
                    s.as_ref()
                        .map(of)
                        .is_some_and(|d| secrets.as_ref().map(of) == Some(d))
                };
                *id == login_id || (t != token && !same(|d| d.reads) && !same(|d| d.answers))
            });
            push.insert(login_id, (token.to_owned(), secrets));
            true
        }

        pub fn check_phone(&self, secret: &str, may: PhoneUse) -> Check {
            let digest = token_digest(secret);
            let found = self.live_push().iter().find_map(|(id, (_, s))| {
                let s = s.as_ref()?;
                let d = match may {
                    PhoneUse::Read => s.reads,
                    PhoneUse::Answer => s.answers,
                };
                (d == digest).then_some(*id)
            });
            found.map_or(Check::Unknown, |id| self.state(id))
        }

        pub fn unregister_push(&self, login_id: i64) {
            self.live_push().remove(&login_id);
        }

        pub fn push_devices(&self) -> Vec<PushDevice> {
            let cutoff = self.now_ms.load(Ordering::SeqCst)
                - i64::from(super::EXPIRED_KEPT_DAYS) * 86_400_000;
            let recent: Vec<i64> = self
                .rows
                .lock()
                .unwrap()
                .values()
                .filter(|l| l.expires_at_ms > cutoff)
                .map(|l| l.id)
                .collect();
            self.live_push()
                .iter()
                .filter(|(id, _)| recent.contains(id))
                .map(|(id, (t, _))| PushDevice {
                    login_id: *id,
                    token: t.clone(),
                })
                .collect()
        }

        pub fn forget_push_token(&self, token: &str) {
            self.live_push().retain(|_, (t, _)| t != token);
        }

        pub fn devices(&self) -> Vec<DeviceRow> {
            let now = self.now_ms.load(Ordering::SeqCst);
            let push: Vec<i64> = self.live_push().keys().copied().collect();
            let mut rows: Vec<DeviceRow> = self
                .rows
                .lock()
                .unwrap()
                .values()
                .map(|l| DeviceRow {
                    id: l.id,
                    device: l.device.clone(),
                    expires_at_ms: l.expires_at_ms,
                    live: l.expires_at_ms > now,
                    push: push.contains(&l.id),
                })
                .collect();
            rows.sort_by_key(|r| r.id);
            rows
        }

        pub fn renew(&self, id: i64, hours: u32) -> Option<Login> {
            let now = self.now_ms.load(Ordering::SeqCst);
            let mut rows = self.rows.lock().unwrap();
            let l = rows
                .values_mut()
                .find(|l| l.id == id && l.expires_at_ms > now)?;
            l.expires_at_ms = now + i64::from(hours) * 3_600_000;
            Some(l.clone())
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Check, Logins, PhoneDigests, PushDevice, is_push_token, token_digest};
    use crate::logins::memory::MemoryLogins;

    /// Shared by the in-memory store's test and the PostgreSQL one: the
    /// devices are listed with their push, a live login is renewed with its
    /// token kept, and removing one device ends its login and push and no
    /// other. `expire` ends a login now, as its expiry would.
    pub(crate) async fn devices_are_listed_renewed_and_removed(
        logins: Logins,
        expire: impl AsyncFn(&Logins, i64),
    ) {
        let phone = logins.sign_in("phone", 1).await.unwrap();
        let laptop = logins.sign_in("laptop", 1).await.unwrap().login.id;
        let token = "d4".repeat(32);
        assert!(
            logins
                .register_push(phone.login.id, &token, None)
                .await
                .unwrap()
        );
        let rows = logins.devices().await.unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| (r.id, r.device.as_str(), r.live, r.push))
                .collect::<Vec<_>>(),
            [
                (phone.login.id, "phone", true, true),
                (laptop, "laptop", true, false)
            ]
        );

        // Renewed: a later expiry, the same token still signs it in.
        let renewed = logins.renew(phone.login.id, 48).await.unwrap().unwrap();
        assert_eq!(renewed.device, "phone");
        assert!(renewed.expires_at_ms > phone.login.expires_at_ms);
        assert!(matches!(
            logins.check(&phone.token).await.unwrap(),
            Check::Live(l) if l.expires_at_ms == renewed.expires_at_ms
        ));

        // Removing the phone ends its login and its push; the laptop stays.
        logins.sign_out(phone.login.id).await.unwrap();
        assert_eq!(logins.check(&phone.token).await.unwrap(), Check::Unknown);
        assert!(logins.push_devices().await.unwrap().is_empty());
        let rows = logins.devices().await.unwrap();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [laptop]);
        // Removing it again changes nothing, and a gone login renews nothing.
        logins.sign_out(phone.login.id).await.unwrap();
        assert_eq!(logins.devices().await.unwrap().len(), 1);
        assert_eq!(logins.renew(phone.login.id, 48).await.unwrap(), None);

        // An expired login is listed as expired and is not renewed.
        expire(&logins, laptop).await;
        let rows = logins.devices().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].live);
        assert_eq!(logins.renew(laptop, 48).await.unwrap(), None);
        assert!(!logins.devices().await.unwrap()[0].live);
    }

    #[tokio::test]
    async fn devices_are_listed_renewed_and_removed_in_memory() {
        devices_are_listed_renewed_and_removed(
            Logins::Memory(MemoryLogins::default()),
            async |l: &Logins, id| match l {
                Logins::Memory(m) => m.expire(id),
                Logins::Postgres(_) => unreachable!("a memory store"),
            },
        )
        .await;
    }

    /// Shared by the in-memory store's test and the PostgreSQL one.
    pub(crate) async fn phone_secrets_do_one_thing_each(
        logins: Logins,
        expire: impl AsyncFn(&Logins, i64),
    ) {
        use super::PhoneUse::{Answer, Read};
        let digests = |r: &str, a: &str| {
            Some(PhoneDigests {
                reads: token_digest(r),
                answers: token_digest(a),
            })
        };
        let a = logins.sign_in("phone", 24).await.unwrap();
        let (t1, t2) = ("a1".repeat(32), "b2".repeat(32));
        let check = async |secret: &str, may| logins.check_phone(secret, may).await.unwrap();
        logins
            .register_push(a.login.id, &t1, digests("read", "answer"))
            .await
            .unwrap();
        assert_eq!(check("read", Read).await, Check::Live(a.login.clone()));
        assert_eq!(check("answer", Answer).await, Check::Live(a.login.clone()));
        // Neither does the other's work, and neither is a login.
        assert_eq!(check("read", Answer).await, Check::Unknown);
        assert_eq!(check("answer", Read).await, Check::Unknown);
        assert_eq!(logins.check("read").await.unwrap(), Check::Unknown);
        assert_eq!(logins.check("answer").await.unwrap(), Check::Unknown);
        // And the login's own token does neither.
        assert_eq!(check(&a.token, Read).await, Check::Unknown);
        assert_eq!(check(&a.token, Answer).await, Check::Unknown);

        // The same phone signed in again takes them along, even with a new
        // token from Apple.
        let b = logins.sign_in("phone", 24).await.unwrap();
        logins
            .register_push(b.login.id, &t2, digests("read", "answer"))
            .await
            .unwrap();
        assert_eq!(check("read", Read).await, Check::Live(b.login.clone()));
        assert_eq!(logins.push_devices().await.unwrap().len(), 1);

        // New ones replace the old; registering with none leaves none.
        logins
            .register_push(b.login.id, &t2, digests("read 2", "answer 2"))
            .await
            .unwrap();
        assert_eq!(check("read", Read).await, Check::Unknown);
        assert_eq!(check("read 2", Read).await, Check::Live(b.login.clone()));
        logins.register_push(b.login.id, &t2, None).await.unwrap();
        assert_eq!(check("read 2", Read).await, Check::Unknown);
        assert_eq!(check("answer 2", Answer).await, Check::Unknown);

        // They end with the login: expired, then signed out.
        logins
            .register_push(b.login.id, &t2, digests("read", "answer"))
            .await
            .unwrap();
        expire(&logins, b.login.id).await;
        assert_eq!(check("read", Read).await, Check::Expired);
        assert_eq!(check("answer", Answer).await, Check::Expired);
        logins.sign_out(b.login.id).await.unwrap();
        assert_eq!(check("read", Read).await, Check::Unknown);
        assert_eq!(check("answer", Answer).await, Check::Unknown);
    }

    #[tokio::test]
    async fn a_phones_secrets_do_one_thing_each_and_end_with_its_login_in_memory() {
        phone_secrets_do_one_thing_each(
            Logins::Memory(MemoryLogins::default()),
            async |l: &Logins, id| match l {
                Logins::Memory(m) => m.expire(id),
                Logins::Postgres(_) => unreachable!("a memory store"),
            },
        )
        .await;
    }

    /// Shared by the in-memory store's test and the PostgreSQL one.
    pub(crate) async fn push_token_follows_its_login(logins: Logins) {
        let a = logins.sign_in("phone", 24).await.unwrap().login.id;
        let b = logins.sign_in("phone again", 24).await.unwrap().login.id;
        let t1 = "a1".repeat(32);
        let t2 = "b2".repeat(32);
        let dev = |login_id: i64, token: &str| PushDevice {
            login_id,
            token: token.to_owned(),
        };
        logins.register_push(a, &t1, None).await.unwrap();
        logins.register_push(a, &t2, None).await.unwrap();
        assert_eq!(logins.push_devices().await.unwrap(), [dev(a, &t2)]);
        // The token moves to the login that registered it last.
        logins.register_push(b, &t2, None).await.unwrap();
        assert_eq!(logins.push_devices().await.unwrap(), [dev(b, &t2)]);
        // Signing a device out ends its push.
        logins.register_push(a, &t1, None).await.unwrap();
        logins.sign_out(a).await.unwrap();
        assert_eq!(logins.push_devices().await.unwrap(), [dev(b, &t2)]);
        // A token the push service refuses is forgotten.
        logins.forget_push_token(&t2).await.unwrap();
        assert!(logins.push_devices().await.unwrap().is_empty());
        logins.register_push(b, &t1, None).await.unwrap();
        logins.unregister_push(b).await.unwrap();
        assert!(logins.push_devices().await.unwrap().is_empty());
        // A login that no longer exists registers nothing.
        assert!(!logins.register_push(a, &t1, None).await.unwrap());
        assert!(logins.push_devices().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_push_token_follows_its_login_in_memory() {
        push_token_follows_its_login(Logins::Memory(MemoryLogins::default())).await;
    }

    #[tokio::test]
    async fn push_stops_once_a_login_has_been_expired_for_the_kept_days() {
        use std::sync::atomic::Ordering;
        let m = MemoryLogins::default();
        let a = m.sign_in("phone", 1).unwrap().login.id;
        assert!(m.register_push(a, &"c3".repeat(32), None));
        m.expire(a);
        // Just expired: still told something waits.
        assert_eq!(m.push_devices().len(), 1);
        let day = 86_400_000;
        m.now_ms.fetch_add(
            i64::from(super::EXPIRED_KEPT_DAYS) * day + 1,
            Ordering::SeqCst,
        );
        // Expired for longer than the kept days, with no sign-in since to
        // delete its row: nothing more.
        assert!(m.push_devices().is_empty());
    }

    /// A check and a sign-out at the same time: whatever their order at the
    /// store, the login is not remembered once the sign-out is done.
    #[tokio::test]
    async fn a_check_made_around_a_sign_out_does_not_bring_the_login_back() {
        let logins = Logins::Memory(MemoryLogins::default());
        let issued = logins.sign_in("phone", 24).await.unwrap();
        let (id, live) = (issued.login.id, Check::Live(issued.login.clone()));
        let (digest, now) = (token_digest(&issued.token), logins.now_ms());
        let lately = logins.lately();
        let remembered = || logins.lately_live(&issued.token).is_some();

        // Asked before the sign-out, answered after it.
        let ends = lately.ends();
        logins.sign_out(id).await.unwrap();
        lately.answered(digest, &live, ends, now);
        assert!(!remembered());
        // Asked and answered while the store was still deleting it.
        let ending = lately.ending(id);
        lately.answered(digest, &live, lately.ends(), now);
        assert!(remembered());
        drop(ending);
        assert!(!remembered());
        // Found gone by one check, while an older one still says live.
        lately.answered(digest, &live, lately.ends(), now);
        let ends = lately.ends();
        lately.answered(digest, &Check::Unknown, ends, now);
        lately.answered(digest, &live, ends, now);
        assert!(!remembered());
        // And with the clock set back, nothing is known.
        lately.answered(digest, &live, lately.ends(), now + 1);
        assert!(!remembered());
    }

    #[test]
    fn a_push_token_is_64_to_200_lowercase_hex_digits() {
        assert!(is_push_token(&"0f".repeat(32)));
        assert!(is_push_token(&"a".repeat(200)));
        assert!(!is_push_token(&"a".repeat(63)));
        assert!(!is_push_token(&"a".repeat(201)));
        assert!(!is_push_token(&"A".repeat(64)));
        assert!(!is_push_token(&format!("{}g", "a".repeat(63))));
    }
}
