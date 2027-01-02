//! What the pull-request watch keeps (`migrations/0007_pull_requests.sql`).
//!
//! Only the watch writes these tables, from one thread, so its writes need no
//! lock against each other.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use mitzo_client_transport::ids::{GeneralId, SessionId};
use serde::{Deserialize, Serialize};

use super::{Reading, Repository};
use crate::store::{PgStore, Store};

/// A watched repository, as it was last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watched {
    /// The repository.
    pub repository: Repository,
    /// When its pull requests were last read. `None` says that they never
    /// were, and nothing of how many there are.
    pub checked_at: Option<SystemTime>,
    /// Why they could not be read after that.
    pub failure: Option<Trouble>,
    /// Its pull requests that are open, or whose end their session was not
    /// told yet.
    pub pulls: BTreeMap<u64, Pull>,
}

/// Why a repository cannot be read now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    /// A stable code.
    pub code: String,
    /// What went wrong.
    pub detail: String,
    /// When it was first so, since it was last read.
    pub since: SystemTime,
    /// When GitHub is asked again.
    pub retry_at: SystemTime,
}

/// A pull request of a watched repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pull {
    /// What it was like, and when.
    pub reading: Option<(Reading, SystemTime)>,
    /// Why it could not be read after that.
    pub failure: Option<String>,
    /// Who is told of it, and what was.
    pub tracked: Tracked,
}

/// Which session a pull request is, and what that session was told of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tracked {
    /// The session, if one is known.
    pub owner: Option<SessionId>,
    /// The keys of the facts that were told.
    pub told: BTreeSet<String>,
    /// The wake that has not been accepted yet.
    pub wake: Option<Wake>,
}

/// News for a session of its pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wake {
    /// The key it is handed over with.
    pub key: GeneralId,
    /// The session.
    pub session: SessionId,
    /// What it is told.
    pub text: String,
    /// The keys of the facts in the text.
    pub facts: BTreeSet<String>,
    /// Whether it may have been handed over. From then on it stays as it is
    /// until there is an answer.
    pub attempted: bool,
}

/// The tables in memory, for tests.
#[derive(Debug, Default)]
pub struct MemoryPulls {
    repositories: BTreeMap<Repository, (Option<SystemTime>, Option<Trouble>)>,
    readings: BTreeMap<Key, Read>,
    tracked: BTreeMap<Key, Tracked>,
}

type Key = (Repository, u64);

/// The last whole reading, and why there is none after it.
type Read = (Option<(Reading, SystemTime)>, Option<String>);

fn number(n: u64) -> Result<i64, String> {
    i64::try_from(n).map_err(|_| format!("pull request {n} is out of range"))
}

fn stored_repository(r: &tokio_postgres::Row) -> Result<Repository, String> {
    r.get::<_, &str>("repository").parse()
}

fn stored_number(r: &tokio_postgres::Row) -> Result<u64, String> {
    u64::try_from(r.get::<_, i64>("number")).map_err(|e| format!("a stored number: {e}"))
}

fn json(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| format!("encode a pull request: {e}"))
}

fn decode_watched(r: &tokio_postgres::Row) -> Result<Watched, String> {
    let code: Option<String> = r.get("failure_code");
    Ok(Watched {
        repository: stored_repository(r)?,
        checked_at: r.get("checked_at"),
        failure: code.map(|code| Trouble {
            code,
            detail: r.get("failure"),
            since: r.get("failed_since"),
            retry_at: r.get("retry_at"),
        }),
        pulls: BTreeMap::new(),
    })
}

/// A reading that this build cannot understand, which another one wrote, is
/// none: it is read again.
fn decode_read(r: &tokio_postgres::Row) -> Read {
    let failure = r.get("failure");
    let (Some(text), Some(at)) = (r.get::<_, Option<&str>>("reading"), r.get("read_at")) else {
        return (None, failure);
    };
    match serde_json::from_str(text) {
        Ok(reading) => (Some((reading, at)), failure),
        Err(e) => (None, Some(format!("the stored reading: {e}"))),
    }
}

fn decode_tracked(r: &tokio_postgres::Row) -> Result<Tracked, String> {
    let bad = |e: serde_json::Error| format!("what a pull request's session was told: {e}");
    Ok(Tracked {
        owner: r
            .get::<_, Option<&str>>("session")
            .map(|s| s.parse().map_err(|e| format!("a stored session: {e}")))
            .transpose()?,
        told: serde_json::from_str(r.get("told")).map_err(bad)?,
        wake: r
            .get::<_, Option<&str>>("wake")
            .map(serde_json::from_str)
            .transpose()
            .map_err(bad)?,
    })
}

impl Store {
    /// Every watched repository with its pull requests, as they were last
    /// read.
    pub async fn pull_requests(&self) -> Result<Vec<Watched>, String> {
        match self {
            Store::Postgres(pg) => pg.pull_requests().await,
            Store::Memory(m) => {
                let m = m.pulls();
                let all = m
                    .repositories
                    .iter()
                    .map(|(repository, (checked_at, failure))| {
                        let mut pulls: BTreeMap<u64, Pull> = BTreeMap::new();
                        for ((_, n), (reading, failure)) in
                            m.readings.iter().filter(|((r, _), _)| r == repository)
                        {
                            let pull = pulls.entry(*n).or_default();
                            pull.reading.clone_from(reading);
                            pull.failure.clone_from(failure);
                        }
                        for ((_, n), tracked) in
                            m.tracked.iter().filter(|((r, _), _)| r == repository)
                        {
                            pulls.entry(*n).or_default().tracked = tracked.clone();
                        }
                        Watched {
                            repository: repository.clone(),
                            checked_at: *checked_at,
                            failure: failure.clone(),
                            pulls,
                        }
                    });
                Ok(all.collect())
            }
        }
    }

    /// Makes `repositories` the ones that are watched, and drops everything
    /// about any other. Every session that had a copy of such a one is closed,
    /// which is final, so nobody is left who could be told twice.
    pub(super) async fn watch_repositories(
        &self,
        repositories: &BTreeSet<Repository>,
    ) -> Result<(), String> {
        match self {
            Store::Postgres(pg) => {
                let names: Vec<String> = repositories.iter().map(Repository::to_string).collect();
                let c = pg.client().await?;
                let done = async {
                    c.batch_execute(BEGIN).await?;
                    for table in ["pull_request_owners", "pull_requests", "pr_repositories"] {
                        let sql =
                            format!("DELETE FROM services.{table} WHERE repository <> ALL($1)");
                        c.execute(sql.as_str(), &[&names]).await?;
                    }
                    c.execute(
                        "INSERT INTO services.pr_repositories (repository) SELECT unnest($1::text[]) \
                         ON CONFLICT DO NOTHING",
                        &[&names],
                    )
                    .await?;
                    c.batch_execute("COMMIT").await
                };
                done.await
                    .map_err(|e: tokio_postgres::Error| format!("write what is watched: {e}"))
            }
            Store::Memory(m) => {
                let mut m = m.pulls();
                m.repositories.retain(|r, _| repositories.contains(r));
                m.readings.retain(|(r, _), _| repositories.contains(r));
                m.tracked.retain(|(r, _), _| repositories.contains(r));
                for r in repositories {
                    m.repositories.entry(r.clone()).or_default();
                }
                Ok(())
            }
        }
    }

    /// Stores what a check of `repository` at `at` read, and whether all of it
    /// could be read: if not, why, and when to try again.
    pub(super) async fn record_check(
        &self,
        repository: &Repository,
        read: BTreeMap<u64, Result<Reading, String>>,
        failure: Option<&Trouble>,
        at: SystemTime,
    ) -> Result<(), String> {
        match self {
            Store::Postgres(pg) => pg.record_check(repository, &read, failure, at).await,
            Store::Memory(m) => {
                let mut m = m.pulls();
                for (n, read) in read {
                    let row = m.readings.entry((repository.clone(), n)).or_default();
                    match read {
                        Ok(reading) => *row = (Some((reading, at)), None),
                        Err(why) => row.1 = Some(why),
                    }
                }
                let row = m.repositories.entry(repository.clone()).or_default();
                if failure.is_none() {
                    row.0 = Some(at);
                }
                row.1 = failure.cloned();
                Ok(())
            }
        }
    }

    /// Stores which session a pull request is, and what it was told.
    pub(super) async fn track(
        &self,
        repository: &Repository,
        n: u64,
        tracked: &Tracked,
    ) -> Result<(), String> {
        match self {
            Store::Postgres(pg) => {
                let wake = tracked.wake.as_ref().map(json).transpose()?;
                let c = pg.client().await?;
                c.execute(
                    "INSERT INTO services.pull_request_owners \
                     (repository, number, session, told, wake) VALUES ($1, $2, $3, $4, $5) \
                     ON CONFLICT (repository, number) DO UPDATE \
                     SET session = excluded.session, told = excluded.told, \
                     wake = excluded.wake, changed_at = now()",
                    &[
                        &repository.to_string(),
                        &number(n)?,
                        &tracked.owner.map(|s| s.to_string()),
                        &json(&tracked.told)?,
                        &wake,
                    ],
                )
                .await
                .map(|_| ())
                .map_err(|e| format!("write a pull request's session: {e}"))
            }
            Store::Memory(m) => {
                let key = (repository.clone(), n);
                m.pulls().tracked.insert(key, tracked.clone());
                Ok(())
            }
        }
    }

    /// Drops everything about a pull request.
    pub(super) async fn forget_pull(&self, repository: &Repository, n: u64) -> Result<(), String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                // One statement, so both rows go or neither does.
                c.execute(
                    "WITH read AS (DELETE FROM services.pull_requests \
                     WHERE repository = $1 AND number = $2) \
                     DELETE FROM services.pull_request_owners \
                     WHERE repository = $1 AND number = $2",
                    &[&repository.to_string(), &number(n)?],
                )
                .await
                .map(|_| ())
                .map_err(|e| format!("drop a pull request: {e}"))
            }
            Store::Memory(m) => {
                let (mut m, key) = (m.pulls(), (repository.clone(), n));
                m.readings.remove(&key);
                m.tracked.remove(&key);
                Ok(())
            }
        }
    }
}

/// Begins a transaction. Dropping the connection rolls it back, and the
/// server gives up before the caller waits for ever.
const BEGIN: &str = "BEGIN; SET LOCAL lock_timeout = '5s'; SET LOCAL statement_timeout = '10s';";

impl PgStore {
    async fn pull_requests(&self) -> Result<Vec<Watched>, String> {
        let failed = |e: tokio_postgres::Error| format!("read the pull requests: {e}");
        let c = self.client().await?;
        // All of it as of one moment.
        c.batch_execute(
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY; \
             SET LOCAL statement_timeout = '10s';",
        )
        .await
        .map_err(failed)?;
        let mut all: BTreeMap<Repository, Watched> = BTreeMap::new();
        for r in c
            .query("SELECT * FROM services.pr_repositories", &[])
            .await
            .map_err(failed)?
        {
            let watched = decode_watched(&r)?;
            all.insert(watched.repository.clone(), watched);
        }
        let readings = c
            .query("SELECT * FROM services.pull_requests", &[])
            .await
            .map_err(failed)?;
        for r in &readings {
            if let Some(watched) = all.get_mut(&stored_repository(r)?) {
                let pull = watched.pulls.entry(stored_number(r)?).or_default();
                (pull.reading, pull.failure) = decode_read(r);
            }
        }
        let owners = c
            .query("SELECT * FROM services.pull_request_owners", &[])
            .await
            .map_err(failed)?;
        for r in &owners {
            if let Some(watched) = all.get_mut(&stored_repository(r)?) {
                let pull = watched.pulls.entry(stored_number(r)?).or_default();
                pull.tracked = decode_tracked(r)?;
            }
        }
        Ok(all.into_values().collect())
    }

    async fn record_check(
        &self,
        repository: &Repository,
        read: &BTreeMap<u64, Result<Reading, String>>,
        failure: Option<&Trouble>,
        at: SystemTime,
    ) -> Result<(), String> {
        let failed = |e: tokio_postgres::Error| format!("write what was read: {e}");
        let name = repository.to_string();
        let c = self.client().await?;
        c.batch_execute(BEGIN).await.map_err(failed)?;
        for (n, read) in read {
            let n = number(*n)?;
            let written = match read {
                Ok(reading) => {
                    c.execute(
                        "INSERT INTO services.pull_requests \
                         (repository, number, reading, read_at) VALUES ($1, $2, $3, $4) \
                         ON CONFLICT (repository, number) DO UPDATE \
                         SET reading = excluded.reading, read_at = excluded.read_at, \
                         failure = NULL",
                        &[&name, &n, &json(reading)?, &at],
                    )
                    .await
                }
                Err(why) => {
                    c.execute(
                        "INSERT INTO services.pull_requests (repository, number, failure) \
                         VALUES ($1, $2, $3) ON CONFLICT (repository, number) DO UPDATE \
                         SET failure = excluded.failure",
                        &[&name, &n, why],
                    )
                    .await
                }
            };
            written.map_err(failed)?;
        }
        let checked_at = failure.is_none().then_some(at);
        c.execute(
            "UPDATE services.pr_repositories \
             SET checked_at = COALESCE($2, checked_at), failure_code = $3, failure = $4, \
             failed_since = $5, retry_at = $6 WHERE repository = $1",
            &[
                &name,
                &checked_at,
                &failure.map(|f| f.code.as_str()),
                &failure.map(|f| f.detail.as_str()),
                &failure.map(|f| f.since),
                &failure.map(|f| f.retry_at),
            ],
        )
        .await
        .map_err(failed)?;
        c.batch_execute("COMMIT").await.map_err(failed)
    }
}
