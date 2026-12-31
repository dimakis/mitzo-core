//! The record of every try to add an API key from a device
//! (`migrations/0005_account_keys.sql`; docs/harnesses.md, section 5.8), and
//! which of them each device has told the owner of.
//!
//! It never holds the key. A try is written before the key is sent, so one
//! whose answer was lost, or that the gateway did not live to finish, is
//! still here and says so. The custodian keeps its own time and way of each
//! account, so a fault here does not hide one.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;

use crate::kernel::LONGEST_CALL;
use crate::logins::Login;
use crate::pg::Lazy;

/// What came of a try.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// Sent, and no answer recorded.
    Asked,
    /// Saved, and usable.
    Added,
    /// Saved, and not usable yet.
    AddedNotReady,
    /// Refused: not a name, a kind or a key.
    Invalid,
    /// Refused: the kernel did not take the gateway as the owner.
    Forbidden,
    /// Refused: there is an account under the name, unchanged.
    LabelInUse,
    /// Not saved: the custodian says so.
    StoreFailed,
    /// The custodian could not say whether it was saved.
    StoreUnknown,
    /// Not sent: the kernel could not be reached.
    NotSent,
    /// The kernel's answer was lost: it may have been saved.
    NoAnswer,
}

impl Answer {
    /// Every answer.
    pub const ALL: [Self; 10] = [
        Self::Asked,
        Self::Added,
        Self::AddedNotReady,
        Self::Invalid,
        Self::Forbidden,
        Self::LabelInUse,
        Self::StoreFailed,
        Self::StoreUnknown,
        Self::NotSent,
        Self::NoAnswer,
    ];

    /// Its name on the wire and in the table.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asked => "asked",
            Self::Added => "added",
            Self::AddedNotReady => "added_not_ready",
            Self::Invalid => "invalid",
            Self::Forbidden => "forbidden",
            Self::LabelInUse => "label_in_use",
            Self::StoreFailed => "store_failed",
            Self::StoreUnknown => "store_unknown",
            Self::NotSent => "not_sent",
            Self::NoAnswer => "no_answer",
        }
    }

    /// Whether there is, or may be, a new account: what the owner's other
    /// devices are told of.
    pub fn may_be_saved(self) -> bool {
        matches!(
            self,
            Self::Added | Self::AddedNotReady | Self::StoreUnknown | Self::NoAnswer
        )
    }

    /// The names of the answers `which` holds for.
    fn names(which: impl Fn(Self) -> bool) -> Vec<&'static str> {
        Self::ALL
            .into_iter()
            .filter(|a| which(*a))
            .map(Self::as_str)
            .collect()
    }
}

/// One try, as a device reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Try {
    /// Its number, in order.
    pub id: i64,
    /// When, in milliseconds since the Unix epoch.
    pub at: i64,
    /// The device it was made on, by the owner's name for it.
    pub device: String,
    /// Whether that is the device asking.
    pub this: bool,
    /// The account's name; absent if what was typed is not one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The key's kind; absent if it is not one a device may add.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What came of it.
    pub answer: Answer,
    /// Whether the device asking has still to tell the owner of it.
    pub unseen: bool,
}

/// The record could not be used.
#[derive(Debug)]
pub struct TryError(pub String);

impl std::fmt::Display for TryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "key tries: {}", self.0)
    }
}

impl std::error::Error for TryError {}

/// How many refused tries are kept. One that saved a key, or may have, is
/// always kept: no number of refused ones can push it out.
const REFUSED_KEPT: i64 = 500;

/// How many of the newest tries a device reads, besides those it has still
/// to tell the owner of.
const LISTED: usize = 20;

/// How long a device goes on telling the owner of a try he has not seen.
const TELL_DAYS: i32 = 30;

/// How long after it was recorded a try with no answer counts as one that
/// lost it, in seconds: the longest the kernel's answer can take, and half a
/// minute for the gateway to start asking and to record what it said.
const ASKED_LOST_S: u32 = LONGEST_CALL.as_secs() as u32 + 30;

/// Where the tries are kept.
#[derive(Debug)]
pub enum KeyTries {
    /// `gateway.account_key_tries` and `gateway.account_key_seen`.
    Postgres(Arc<Lazy>),
    /// In memory, for tests; every call fails while the flag is set.
    Memory(Mutex<Kept>, AtomicBool),
}

/// What the memory store keeps.
#[derive(Debug, Default)]
pub struct Kept {
    rows: Vec<Row>,
    seen: BTreeSet<(i64, i64)>,
}

#[derive(Debug)]
struct Row {
    id: i64,
    at: i64,
    login: Login,
    label: Option<String>,
    kind: Option<String>,
    answer: Answer,
}

impl KeyTries {
    /// An in-memory store, empty.
    pub fn memory() -> Self {
        Self::Memory(Mutex::default(), AtomicBool::new(false))
    }

    /// An in-memory store's calls fail from now on, or work again. For
    /// tests; a PostgreSQL store is unchanged.
    pub fn set_unavailable(&self, unavailable: bool) {
        if let Self::Memory(_, flag) = self {
            flag.store(unavailable, Ordering::SeqCst);
        }
    }

    fn kept<'a>(
        kept: &'a Mutex<Kept>,
        unavailable: &AtomicBool,
    ) -> Result<std::sync::MutexGuard<'a, Kept>, TryError> {
        if unavailable.load(Ordering::SeqCst) {
            return Err(TryError("unavailable (test)".into()));
        }
        Ok(kept.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Records a try from `login`'s device: its number.
    pub async fn record(
        &self,
        login: &Login,
        label: Option<&str>,
        kind: Option<&str>,
        answer: Answer,
    ) -> Result<i64, TryError> {
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(TryError)?;
                let refused = Answer::names(|a| !a.may_be_saved() && a != Answer::Asked);
                c.execute(
                    "DELETE FROM gateway.account_key_tries WHERE id IN \
                     (SELECT id FROM gateway.account_key_tries WHERE answer = ANY($1) \
                      ORDER BY id DESC OFFSET $2)",
                    &[&refused, &REFUSED_KEPT],
                )
                .await
                .map_err(|e| TryError(format!("prune: {e}")))?;
                let row = c
                    .query_one(
                        "INSERT INTO gateway.account_key_tries \
                         (login_id, device, label, kind, answer) \
                         VALUES ($1, $2, $3, $4, $5) RETURNING id",
                        &[&login.id, &login.device, &label, &kind, &answer.as_str()],
                    )
                    .await
                    .map_err(|e| TryError(format!("record: {e}")))?;
                Ok(row.get(0))
            }
            Self::Memory(kept, unavailable) => {
                let mut kept = Self::kept(kept, unavailable)?;
                let id = kept.rows.last().map_or(1, |r| r.id + 1);
                kept.rows.push(Row {
                    id,
                    at: now_ms(),
                    login: login.clone(),
                    label: label.map(str::to_owned),
                    kind: kind.map(str::to_owned),
                    answer,
                });
                Ok(id)
            }
        }
    }

    /// Gives try `id` its answer.
    pub async fn answered(&self, id: i64, answer: Answer) -> Result<(), TryError> {
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(TryError)?;
                c.execute(
                    "UPDATE gateway.account_key_tries SET answer = $2 WHERE id = $1",
                    &[&id, &answer.as_str()],
                )
                .await
                .map_err(|e| TryError(format!("answer: {e}")))?;
            }
            Self::Memory(kept, unavailable) => {
                let mut kept = Self::kept(kept, unavailable)?;
                if let Some(r) = kept.rows.iter_mut().find(|r| r.id == id) {
                    r.answer = answer;
                }
            }
        }
        Ok(())
    }

    /// The newest tries, and every one the device of login `login_id` has
    /// still to tell the owner of: newest first.
    pub async fn list(&self, login_id: i64) -> Result<Vec<Try>, TryError> {
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(TryError)?;
                let rows = c
                    .query(
                        "WITH tries AS (SELECT t.*, \
                           t.login_id <> $1 \
                           AND t.tried_at > now() - make_interval(days => $3) \
                           AND (t.answer = ANY($2) OR (t.answer = 'asked' \
                             AND t.tried_at < now() - make_interval(secs => $4))) \
                           AND NOT EXISTS (SELECT 1 FROM gateway.account_key_seen s \
                             WHERE s.login_id = $1 AND s.try_id = t.id) AS unseen \
                           FROM gateway.account_key_tries t) \
                         SELECT id, (extract(epoch FROM tried_at) * 1000)::bigint, device, \
                                login_id = $1, label, kind, answer, unseen \
                         FROM tries WHERE unseen OR id IN \
                           (SELECT id FROM gateway.account_key_tries ORDER BY id DESC LIMIT $5) \
                         ORDER BY id DESC",
                        &[
                            &login_id,
                            &Answer::names(Answer::may_be_saved),
                            &TELL_DAYS,
                            &f64::from(ASKED_LOST_S),
                            &(LISTED as i64),
                        ],
                    )
                    .await
                    .map_err(|e| TryError(format!("list: {e}")))?;
                rows.iter()
                    .map(|r| {
                        let answer: &str = r.get(6);
                        Ok(Try {
                            id: r.get(0),
                            at: r.get(1),
                            device: r.get(2),
                            this: r.get(3),
                            label: r.get(4),
                            kind: r.get(5),
                            answer: Answer::ALL
                                .into_iter()
                                .find(|a| a.as_str() == answer)
                                .ok_or_else(|| TryError(format!("list: an answer {answer:?}")))?,
                            unseen: r.get(7),
                        })
                    })
                    .collect()
            }
            Self::Memory(kept, unavailable) => {
                let kept = Self::kept(kept, unavailable)?;
                let now = now_ms();
                let newest = kept.rows.len().saturating_sub(LISTED);
                let unseen = |r: &Row| {
                    let lost =
                        r.answer == Answer::Asked && r.at < now - i64::from(ASKED_LOST_S) * 1000;
                    r.login.id != login_id
                        && r.at > now - i64::from(TELL_DAYS) * 86_400_000
                        && (r.answer.may_be_saved() || lost)
                        && !kept.seen.contains(&(login_id, r.id))
                };
                Ok(kept
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(at, r)| *at >= newest || unseen(r))
                    .map(|(_, r)| Try {
                        id: r.id,
                        at: r.at,
                        device: r.login.device.clone(),
                        this: r.login.id == login_id,
                        label: r.label.clone(),
                        kind: r.kind.clone(),
                        answer: r.answer,
                        unseen: unseen(r),
                    })
                    .rev()
                    .collect())
            }
        }
    }

    /// The owner has been told of the tries `ids` on login `login_id`'s
    /// device. Saying so again changes nothing.
    pub async fn seen(&self, login_id: i64, ids: &[i64]) -> Result<(), TryError> {
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(TryError)?;
                c.execute(
                    "INSERT INTO gateway.account_key_seen (login_id, try_id) \
                     SELECT $1, id FROM gateway.account_key_tries WHERE id = ANY($2) \
                     ON CONFLICT DO NOTHING",
                    &[&login_id, &ids],
                )
                .await
                .map_err(|e| TryError(format!("seen: {e}")))?;
            }
            Self::Memory(kept, unavailable) => {
                let mut kept = Self::kept(kept, unavailable)?;
                kept.seen.extend(ids.iter().map(|id| (login_id, *id)));
            }
        }
        Ok(())
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logins::Logins;
    use crate::logins::memory::MemoryLogins;

    /// Shared by the memory store's test and the PostgreSQL one: a try is
    /// kept with its answer, the other devices are told of each one that
    /// saved a key or may have, until the owner has seen it there, and no
    /// number of refused tries hides one.
    async fn a_try_is_kept_and_told_to_the_other_devices(logins: Logins, tries: KeyTries) {
        let phone = logins.sign_in("phone", 1).await.unwrap().login;
        let laptop = logins.sign_in("laptop", 1).await.unwrap().login;
        let kind = "anthropic-api-key";
        let saved = tries
            .record(&phone, Some("work"), Some(kind), Answer::Asked)
            .await
            .unwrap();
        // Just sent: nothing to tell yet.
        let l = tries.list(laptop.id).await.unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].answer, l[0].unseen), (Answer::Asked, false));
        tries.answered(saved, Answer::Added).await.unwrap();
        for _ in 0..LISTED + 5 {
            let refused = tries.record(&phone, None, None, Answer::Invalid).await;
            refused.unwrap();
        }

        let on_laptop = tries.list(laptop.id).await.unwrap();
        assert_eq!(on_laptop.len(), LISTED + 1);
        assert!(on_laptop.windows(2).all(|w| w[0].id > w[1].id));
        let told: Vec<&Try> = on_laptop.iter().filter(|t| t.unseen).collect();
        assert_eq!(told.len(), 1, "{on_laptop:?}");
        assert!((now_ms() - told[0].at).abs() < 60_000);
        assert_eq!(
            *told[0],
            Try {
                id: saved,
                at: told[0].at,
                device: "phone".into(),
                this: false,
                label: Some("work".into()),
                kind: Some(kind.into()),
                answer: Answer::Added,
                unseen: true,
            }
        );

        // The device it was made on tells nothing: the owner was there.
        let on_phone = tries.list(phone.id).await.unwrap();
        assert!(on_phone.iter().all(|t| t.this && !t.unseen));

        for ids in [vec![saved], vec![saved, saved + 1_000]] {
            tries.seen(laptop.id, &ids).await.unwrap();
        }
        let after = tries.list(laptop.id).await.unwrap();
        assert!(after.iter().all(|t| !t.unseen));
        // Seen on one device is not seen on another.
        let tablet = logins.sign_in("tablet", 1).await.unwrap().login;
        let on_tablet = tries.list(tablet.id).await.unwrap();
        assert_eq!(on_tablet.iter().filter(|t| t.unseen).count(), 1);
        // The record outlives the login it was made with.
        logins.sign_out(phone.id).await.unwrap();
        let kept = tries.list(tablet.id).await.unwrap();
        assert!(kept.iter().any(|t| t.id == saved));
    }

    #[tokio::test]
    async fn a_try_is_kept_in_memory() {
        a_try_is_kept_and_told_to_the_other_devices(
            Logins::Memory(MemoryLogins::default()),
            KeyTries::memory(),
        )
        .await;
    }

    #[test]
    fn an_answer_has_one_name() {
        for a in Answer::ALL {
            assert_eq!(serde_json::json!(a), a.as_str());
        }
    }

    mod pg {
        use super::super::*;
        use crate::logins::Logins;
        use crate::logins::pg_tests::{SERIAL, store};

        #[tokio::test]
        #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
        async fn a_try_is_kept_in_postgresql() {
            let _one = SERIAL.lock().await;
            let pg = store().await;
            let tries = KeyTries::Postgres(pg.connection());
            super::a_try_is_kept_and_told_to_the_other_devices(Logins::Postgres(pg), tries).await;
        }

        /// Refused tries are pruned and one that may have saved a key is
        /// not. A try that lost its answer is told once the kernel cannot
        /// still be answering it, and not before.
        #[tokio::test]
        #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
        async fn refused_tries_are_pruned_and_a_lost_one_is_told() {
            let _one = SERIAL.lock().await;
            let pg = store().await;
            let conn = pg.connection();
            let tries = KeyTries::Postgres(conn.clone());
            let logins = Logins::Postgres(pg);
            let phone = logins.sign_in("phone", 1).await.unwrap().login;
            let laptop = logins.sign_in("laptop", 1).await.unwrap().login;
            let lost = tries.record(&phone, Some("lost"), None, Answer::Asked);
            let lost = lost.await.unwrap();
            let c = conn.client().await.unwrap();
            c.execute(
                "INSERT INTO gateway.account_key_tries (login_id, device, answer) \
                 SELECT $1, 'phone', 'invalid' FROM generate_series(1, 600)",
                &[&phone.id],
            )
            .await
            .unwrap();
            let one_more = tries.record(&phone, None, None, Answer::Invalid);
            one_more.await.unwrap();
            let count = "SELECT count(*) FROM gateway.account_key_tries";
            let count: i64 = c.query_one(count, &[]).await.unwrap().get(0);
            assert_eq!(count, REFUSED_KEPT + 2, "with the lost one and the last");

            let unseen = async || -> Vec<i64> {
                let l = tries.list(laptop.id).await.unwrap();
                l.iter().filter(|t| t.unseen).map(|t| t.id).collect()
            };
            assert!(unseen().await.is_empty());
            let waiting = LONGEST_CALL.as_secs_f64();
            for (ago, told) in [(waiting, vec![]), (waiting + 60.0, vec![lost])] {
                c.execute(
                    "UPDATE gateway.account_key_tries \
                     SET tried_at = now() - make_interval(secs => $2) WHERE id = $1",
                    &[&lost, &ago],
                )
                .await
                .unwrap();
                assert_eq!(unseen().await, told, "{ago} s after");
            }
        }
    }
}
