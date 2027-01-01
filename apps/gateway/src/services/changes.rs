//! The owner's changes to what the services process owns, until services
//! have answered them and for a while after (application spec, section 3.4;
//! `migrations/0006_service_changes.sql`).
//!
//! Each is under the ID of the device's request that made it. A change is
//! pending until it is answered, whatever happens to either process, and is
//! never reported as failed: it can still happen. The channel
//! ([`services`](super)) sends it until then; services apply it once.
//!
//! No route makes one yet: cancelling an inbox row comes with the rows'
//! place in a chat.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mitzo_client_transport::ids::GeneralId;
use tokio::sync::watch;

use super::wire::{Answer, Change};
use crate::outbox::FINISHED_KEPT_DAYS;
use crate::pg::Lazy;

/// The longest one call may take: a database that does not answer must not
/// look like one that has nothing to send.
const WITHIN: Duration = Duration::from_secs(5);

/// How many changes are read at once.
const READ: i64 = 100;

/// A change, its ID and what services answered, if they did.
type Row = (GeneralId, Change, Option<Answer>);

/// The ID was given to another change before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdReused;

/// The owner's changes.
#[derive(Debug)]
pub struct ServiceChanges {
    store: Store,
    /// Counts what is made, so the channel knows when to look.
    made: watch::Sender<u64>,
}

#[derive(Debug)]
enum Store {
    /// `gateway.service_changes`.
    Postgres(Arc<Lazy>),
    /// In memory, for tests; every call fails while the flag is set.
    Memory(Mutex<Vec<Row>>, AtomicBool),
}

/// A value as its column has it.
fn text(what: &str, value: &impl serde::Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| format!("encode {what}: {e}"))
}

fn parsed<T: serde::de::DeserializeOwned>(what: &str, text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|e| format!("a stored {what}: {e}"))
}

async fn within<T>(call: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(WITHIN, call)
        .await
        .unwrap_or_else(|_| Err(format!("service changes: no answer within {WITHIN:?}")))
}

impl ServiceChanges {
    /// Those in PostgreSQL.
    pub fn postgres(connection: Arc<Lazy>) -> Self {
        Self::over(Store::Postgres(connection))
    }

    /// None yet, in memory, for tests.
    pub fn memory() -> Self {
        Self::over(Store::Memory(Mutex::default(), AtomicBool::new(false)))
    }

    fn over(store: Store) -> Self {
        ServiceChanges {
            store,
            made: watch::Sender::new(0),
        }
    }

    /// Every call fails from now on, or works again. For tests; those in
    /// PostgreSQL are unchanged.
    pub fn set_unavailable(&self, unavailable: bool) {
        if let Store::Memory(_, down) = &self.store {
            down.store(unavailable, Ordering::SeqCst);
        }
    }

    fn rows<'a>(
        rows: &'a Mutex<Vec<Row>>,
        down: &AtomicBool,
    ) -> Result<std::sync::MutexGuard<'a, Vec<Row>>, String> {
        if down.load(Ordering::SeqCst) {
            return Err("service changes: unavailable (test)".into());
        }
        Ok(rows.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Records a change, or finds the same one. Returns services' answer, or
    /// `None` while it is pending. An error says that it was not recorded, or
    /// may not have been: the device sends it again.
    pub async fn make(
        &self,
        id: &GeneralId,
        change: &Change,
    ) -> Result<Result<Option<Answer>, IdReused>, String> {
        let (before, answer) = match &self.store {
            Store::Postgres(c) => within(Self::make_in(c, id, change)).await?,
            Store::Memory(rows, down) => {
                let mut rows = Self::rows(rows, down)?;
                match rows.iter().find(|(of, ..)| of == id) {
                    Some((_, before, answer)) => (before.clone(), *answer),
                    None => {
                        rows.push((id.clone(), change.clone(), None));
                        (change.clone(), None)
                    }
                }
            }
        };
        self.made.send_modify(|n| *n += 1);
        Ok(if before == *change {
            Ok(answer)
        } else {
            Err(IdReused)
        })
    }

    async fn make_in(
        connection: &Lazy,
        id: &GeneralId,
        change: &Change,
    ) -> Result<(Change, Option<Answer>), String> {
        let failed = |e| format!("make a service change: {e}");
        let c = connection.client().await?;
        c.execute(
            "DELETE FROM gateway.service_changes \
             WHERE answered_at < now() - make_interval(days => $1)",
            &[&FINISHED_KEPT_DAYS],
        )
        .await
        .map_err(failed)?;
        c.execute(
            "INSERT INTO gateway.service_changes (id, change) VALUES ($1, $2) \
             ON CONFLICT (id) DO NOTHING",
            &[&id.as_str(), &text("a change", change)?],
        )
        .await
        .map_err(failed)?;
        let row = c
            .query_one(
                "SELECT change, answer FROM gateway.service_changes WHERE id = $1",
                &[&id.as_str()],
            )
            .await
            .map_err(failed)?;
        let answer = row.get::<_, Option<&str>>(1);
        Ok((
            parsed("change", row.get(0))?,
            answer.map(|a| parsed("answer", a)).transpose()?,
        ))
    }

    /// The oldest changes that have no answer, in the order they were made.
    pub(super) async fn unanswered(&self) -> Result<Vec<(GeneralId, Change)>, String> {
        match &self.store {
            Store::Postgres(connection) => {
                within(async {
                    let c = connection.client().await?;
                    let rows = c
                        .query(
                            "SELECT id, change FROM gateway.service_changes \
                             WHERE answer IS NULL ORDER BY seq LIMIT $1",
                            &[&READ],
                        )
                        .await
                        .map_err(|e| format!("read the service changes: {e}"))?;
                    rows.iter()
                        .map(|r| {
                            let id = r.get::<_, &str>(0).parse();
                            Ok((
                                id.map_err(|e| format!("a stored change's ID: {e}"))?,
                                parsed("change", r.get(1))?,
                            ))
                        })
                        .collect()
                })
                .await
            }
            Store::Memory(rows, down) => Ok(Self::rows(rows, down)?
                .iter()
                .filter(|(_, _, answer)| answer.is_none())
                .map(|(id, change, _)| (id.clone(), change.clone()))
                .collect()),
        }
    }

    /// Records what services answered.
    pub(super) async fn answered(&self, id: &GeneralId, answer: Answer) -> Result<(), String> {
        match &self.store {
            Store::Postgres(connection) => {
                within(async {
                    let c = connection.client().await?;
                    c.execute(
                        "UPDATE gateway.service_changes SET answer = $2, answered_at = now() \
                         WHERE id = $1 AND answer IS NULL",
                        &[&id.as_str(), &text("an answer", &answer)?],
                    )
                    .await
                    .map_err(|e| format!("answer a service change: {e}"))?;
                    Ok(())
                })
                .await
            }
            Store::Memory(rows, down) => {
                let mut rows = Self::rows(rows, down)?;
                if let Some((_, _, of)) = rows.iter_mut().find(|(of, ..)| of == id) {
                    *of = Some(answer);
                }
                Ok(())
            }
        }
    }

    /// Changes whenever a change is made.
    pub(super) fn made(&self) -> watch::Receiver<u64> {
        self.made.subscribe()
    }
}

#[cfg(test)]
mod pg_tests {
    //! The table against a real server, as the other stores' tests.

    use super::*;
    use crate::logins::PgLogins;

    #[tokio::test]
    #[ignore = "needs PostgreSQL: MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_change_is_pending_until_it_is_answered() {
        let _one = crate::logins::pg_serial().lock().await;
        let url = std::env::var("MITZO_GATEWAY_TEST_DATABASE")
            .expect("MITZO_GATEWAY_TEST_DATABASE names the test database");
        let logins = PgLogins::new(url, Arc::new(|_| {}));
        let connection = logins.connection();
        let c = connection.client().await.expect("connects");
        c.batch_execute("DROP SCHEMA IF EXISTS gateway CASCADE; CREATE SCHEMA gateway;")
            .await
            .expect("resets the schema");
        logins.migrate().await.expect("migrates");
        super::tests::a_change_is_kept_until_it_is_answered(ServiceChanges::postgres(
            connection.clone(),
        ))
        .await;
        // One answered long ago is dropped, and one pending is not.
        c.batch_execute(
            "UPDATE gateway.service_changes SET made_at = now() - interval '8 days', \
             answered_at = answered_at - interval '8 days';",
        )
        .await
        .expect("ages them");
        let changes = ServiceChanges::postgres(connection.clone());
        let row = Change::CancelRow { row: "new".into() };
        let made = changes.make(&"c9".parse().expect("an ID"), &row).await;
        assert_eq!(made, Ok(Ok(None)));
        let left = c
            .query("SELECT id FROM gateway.service_changes ORDER BY seq", &[])
            .await
            .expect("reads");
        let left: Vec<String> = left.iter().map(|r| r.get(0)).collect();
        assert_eq!(left, ["c2", "c9"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> GeneralId {
        s.parse().expect("an ID")
    }

    fn cancel(row: &str) -> Change {
        Change::CancelRow { row: row.into() }
    }

    /// On a store of either kind. Leaves `c1` answered and `c2` pending.
    pub(super) async fn a_change_is_kept_until_it_is_answered(changes: ServiceChanges) {
        let mut made = changes.made();
        assert_eq!(changes.unanswered().await, Ok(vec![]));
        for (n, row) in [("c1", "r1"), ("c2", "r2"), ("c1", "r1")] {
            assert_eq!(changes.make(&id(n), &cancel(row)).await, Ok(Ok(None)));
        }
        assert!(made.has_changed().expect("there"));
        made.borrow_and_update();
        let both = vec![(id("c1"), cancel("r1")), (id("c2"), cancel("r2"))];
        assert_eq!(changes.unanswered().await, Ok(both));
        let reused = changes.make(&id("c1"), &cancel("r2")).await;
        assert_eq!(reused, Ok(Err(IdReused)));
        let answer = Answer::Prevented;
        assert_eq!(changes.answered(&id("c1"), answer).await, Ok(()));
        let left = vec![(id("c2"), cancel("r2"))];
        assert_eq!(changes.unanswered().await, Ok(left));
        let again = changes.make(&id("c1"), &cancel("r1")).await;
        assert_eq!(again, Ok(Ok(Some(answer))));
    }

    #[tokio::test]
    async fn a_change_is_kept_in_memory_until_it_is_answered() {
        a_change_is_kept_until_it_is_answered(ServiceChanges::memory()).await;
    }
}
