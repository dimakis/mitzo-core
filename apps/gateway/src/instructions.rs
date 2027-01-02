//! What a chat is told when it opens (application spec, section 3.7; kernel
//! design note, section 4.6, "Session instructions").
//!
//! An open names its instructions by digest, and the kernel records the
//! digest and holds no text. So before a device opens a chat it asks here
//! ([`prepare`]), and gets one text and its digest. The text is made of parts,
//! in this order:
//!
//! 1. the owner's published knowledge, which the services process makes
//!    (`services.knowledge_part`);
//! 2. the agent profile the chat is opened with, if it has one
//!    ([`crate::profiles`]);
//! 3. the working-copy line, for a chat with a working copy.
//!
//! A seat's charter will come before the profile. A new kind of part needs a
//! new [`Origin`] and no change to the table.
//!
//! - **Each part begins with a line that names what it is from**, so two texts
//!   from different sources have different digests, and the digest alone says
//!   what a chat was told. The working-copy line is fixed, and is its own.
//! - **A profile is told from the exact revision the device names**, and the
//!   text's record names it too. The kernel keeps the digest, so the record
//!   says which revision a chat was opened with, and a later edit changes
//!   neither. A retired profile opens no new chat.
//! - **The digest is given out only once the text can be found by it.** First
//!   the text is a row of `gateway.instructions`, which is only added to. Then
//!   it is the file `<64 hex digits>.txt` in `instructions_dir`, where the
//!   kernel's daemon looks for it at each launch of the chat
//!   (`crates/kerneld/src/instructions.rs`). Files are never removed. One that
//!   has gone, or is not what was written, is written again from the table: at
//!   start, and whenever the same text is asked for.
//! - **Nothing is left out silently.** With no verified publication the answer
//!   is a refusal that says why. The device asks again without knowledge only
//!   if the owner chose that.
//! - **A text that is too long is refused**, and never cut.
//!
//! No text at all, and the working-copy line alone, are known to the daemon
//! as part of its build. They have no row and no file, so a chat can open
//! with them whatever has failed here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use mitzo_client_transport::ids::Digest;
use mitzo_crypto_provider::digest::sha256;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_postgres::error::SqlState;

use crate::http::{App, json_body, json_response, refusal, same_origin, signed_in};
use crate::kernel::{GatewayCode, code_str};
use crate::pg::Lazy;
use crate::profiles::{Pin, Profiles, guidance};

/// The most bytes a text may have, as the daemon has it (`MAX_BYTES` in
/// `crates/kerneld/src/instructions.rs`; a test compares the two).
pub const MAX_BYTES: usize = 100_000;

/// The line a chat with a working copy is told, as the daemon has it.
pub const WORKING_COPY: &str =
    include_str!("../../../crates/kerneld/src/working-copy-instructions.txt").trim_ascii_end();

/// The longest the services' last look at the publication may be ago. They
/// look every 15 seconds.
const CHECKED_WITHIN: Duration = Duration::from_secs(60);

/// The longest one call to the store may take.
const WITHIN: Duration = Duration::from_secs(5);

/// The services have not looked at the publication lately, or never did.
const NOT_CHECKED: &str = "knowledge_not_checked";

/// What a part is from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Origin {
    /// The owner's published knowledge, of this source revision.
    Knowledge {
        /// The publication's source revision.
        revision: String,
    },
    /// One revision of an agent profile of the owner's.
    Profile(Pin),
    /// The fixed line for a chat with a working copy.
    WorkingCopy,
}

/// A whole text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Instructions {
    /// The text's digest, which an open names.
    pub digest: Digest,
    /// The text.
    pub text: String,
    /// What each part is from, in order ([`Origin`]), as JSON: a row may have
    /// a kind that this build does not know.
    pub parts: Value,
}

/// Puts a text together from its parts.
fn compile(parts: &[(Origin, String)]) -> Instructions {
    let texts: Vec<&str> = parts.iter().map(|(_, text)| text.as_str()).collect();
    let text = texts.join("\n\n");
    let origins: Vec<&Origin> = parts.iter().map(|(origin, _)| origin).collect();
    Instructions {
        digest: Digest(sha256(text.as_bytes())),
        text,
        parts: json!(origins),
    }
}

fn working_copy() -> (Origin, String) {
    (Origin::WorkingCopy, WORKING_COPY.to_owned())
}

/// The text of `digest`, if it is one the daemon has as part of its build.
fn built_in(digest: &Digest) -> Option<Instructions> {
    [compile(&[]), compile(&[working_copy()])]
        .into_iter()
        .find(|i| i.digest == *digest)
}

/// The knowledge part, as the services process made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Knowledge {
    /// The publication's source revision.
    pub revision: String,
    /// The text.
    pub text: String,
}

/// Whether a chat is to be told the owner's published knowledge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wanted {
    /// From the latest verified publication, or the request is refused.
    Latest,
    /// No: the owner chose to open the chat without it.
    None,
}

/// What a device asks for.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    /// Whether the chat has a working copy.
    pub working_copy: bool,
    /// Whether it is told the owner's knowledge. There is no default, so
    /// leaving it out is always somebody's choice.
    pub knowledge: Wanted,
    /// The agent profile it is opened with, if it has one.
    #[serde(default)]
    pub profile: Option<Pin>,
}

/// Why there is no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// There is no knowledge part, for the reason this code names.
    NoKnowledge(String),
    /// There is no such profile, or no such revision of it.
    NoProfile,
    /// The owner has retired the profile.
    RetiredProfile,
    /// It would have this many bytes.
    TooLong(usize),
    /// The store cannot be used.
    Store(String),
    /// The daemon could not find it, or its record would be wrong.
    Failed(String),
}

/// The texts, and where they are kept.
#[derive(Debug)]
pub struct Texts {
    store: Store,
    /// The daemon's `launcher.harness.instructions_dir`.
    dir: Option<PathBuf>,
    /// Held while a file is written.
    writing: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Debug)]
enum Store {
    /// `gateway.instructions`, and the services' row.
    Postgres(Arc<Lazy>),
    /// In memory, for tests.
    Memory(Memory),
}

/// The store in memory, for tests.
#[derive(Debug, Default)]
struct Memory {
    knowledge: Mutex<Option<Result<Knowledge, String>>>,
    rows: Mutex<BTreeMap<String, (String, Value)>>,
}

async fn within<T>(call: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(WITHIN, call)
        .await
        .unwrap_or_else(|_| Err(format!("instructions: no answer within {WITHIN:?}")))
}

/// The part that is from the revision `pin` names.
async fn profile(pin: Pin, profiles: &Profiles) -> Result<(Origin, String), Refused> {
    let found = within(profiles.at(&pin)).await.map_err(Refused::Store)?;
    let found = found.ok_or(Refused::NoProfile)?;
    if found.retired {
        return Err(Refused::RetiredProfile);
    }
    let Pin { id, revision } = &pin;
    let text = guidance(&found.latest.definition)
        .map_err(|e| Refused::Failed(format!("read profile {id:?}, revision {revision}: {e}")))?;
    let text = format!("From revision {revision} of the owner's agent profile {id}.\n\n{text}");
    Ok((Origin::Profile(pin), text))
}

/// What [`Texts::restore`] came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// How many files it wrote.
    pub written: usize,
    /// What went wrong. The daemon may not find these texts.
    pub failed: Vec<String>,
}

/// Writes `text` where the daemon looks for `digest`, unless it is there, and
/// returns whether it wrote it.
fn place(dir: &Path, digest: &Digest, text: &str) -> Result<bool, String> {
    use std::io::Write;
    let digest = digest.to_string();
    let hex = digest.trim_start_matches("sha256:");
    let path = dir.join(format!("{hex}.txt"));
    // The daemon follows no link, so a link is not the file.
    let is_file = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
    if is_file && std::fs::read(&path).is_ok_and(|there| there == text.as_bytes()) {
        return Ok(false);
    }
    let next = dir.join(format!("{hex}.tmp"));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&next)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&next, &path)?;
        std::fs::File::open(dir)?.sync_all()
    };
    write()
        .map(|()| true)
        .map_err(|e| format!("{}: {e}", path.display()))
}

impl Texts {
    /// Those in PostgreSQL, with their files in `dir`.
    pub fn postgres(connection: Arc<Lazy>, dir: Option<PathBuf>) -> Self {
        Self::over(Store::Postgres(connection), dir)
    }

    /// None yet, in memory, for tests.
    pub fn memory(dir: Option<PathBuf>) -> Self {
        Self::over(Store::Memory(Memory::default()), dir)
    }

    fn over(store: Store, dir: Option<PathBuf>) -> Self {
        Texts {
            store,
            dir,
            writing: Arc::default(),
        }
    }

    /// What services have of the owner's knowledge from now on. For tests;
    /// what is in PostgreSQL is unchanged.
    pub fn set_knowledge(&self, found: Result<Knowledge, String>) {
        if let Store::Memory(m) = &self.store {
            *m.knowledge.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
        }
    }

    /// The knowledge part from the latest verified publication. The inner
    /// error is the code of why there is none; the outer one is for the
    /// operator.
    async fn knowledge(&self) -> Result<Result<Knowledge, String>, String> {
        let connection = match &self.store {
            Store::Postgres(c) => c,
            Store::Memory(m) => {
                let found = m.knowledge.lock().unwrap_or_else(PoisonError::into_inner);
                return Ok(found.clone().unwrap_or_else(|| Err(NOT_CHECKED.into())));
            }
        };
        within(async {
            let c = connection.client().await?;
            let read = c
                .query_opt(
                    "SELECT revision, text, failure, \
                     checked_at < now() - make_interval(secs => $1) \
                     FROM services.knowledge_part",
                    &[&CHECKED_WITHIN.as_secs_f64()],
                )
                .await;
            let row = match read {
                Ok(row) => row,
                // The services process has never run on this database.
                Err(e) if e.code() == Some(&SqlState::UNDEFINED_TABLE) => None,
                Err(e) => return Err(format!("read the knowledge part: {e}")),
            };
            let Some(row) = row.filter(|r| !r.get::<_, bool>(3)) else {
                return Ok(Err(NOT_CHECKED.into()));
            };
            let column = |n: usize| row.get::<_, Option<String>>(n);
            match (column(0), column(1), column(2)) {
                (Some(revision), Some(text), None) => Ok(Ok(Knowledge { revision, text })),
                (_, _, Some(failure)) => Ok(Err(failure)),
                _ => Err("read the knowledge part: neither a text nor a failure".into()),
            }
        })
        .await
    }

    /// Adds the row of `made`, or finds the same one.
    async fn keep(&self, made: &Instructions) -> Result<(), Refused> {
        let digest = made.digest.to_string();
        let parts = match &self.store {
            Store::Postgres(connection) => {
                let failed = |e| format!("keep the instructions: {e}");
                let kept = within(async {
                    let c = connection.client().await?;
                    c.execute(
                        "INSERT INTO gateway.instructions (digest, text, parts) \
                         VALUES ($1, $2, $3) ON CONFLICT (digest) DO NOTHING",
                        &[&digest, &made.text, &made.parts.to_string()],
                    )
                    .await
                    .map_err(failed)?;
                    self.row(&digest).await
                });
                let kept = kept.await.map_err(Refused::Store)?;
                kept.map(|(_, parts)| parts)
            }
            Store::Memory(m) => {
                let mut rows = m.rows.lock().unwrap_or_else(PoisonError::into_inner);
                let new = || (made.text.clone(), made.parts.clone());
                Some(rows.entry(digest.clone()).or_insert_with(new).1.clone())
            }
        };
        // One digest has one record of where it is from. A part that quotes
        // another's first line could make the same text of other parts.
        if parts.as_ref() != Some(&made.parts) {
            return Err(Refused::Failed(format!(
                "{digest} is kept as made of other parts: {parts:?}, and not {}",
                made.parts
            )));
        }
        Ok(())
    }

    /// The kept text of `digest`, and its parts.
    async fn row(&self, digest: &str) -> Result<Option<(String, Value)>, String> {
        match &self.store {
            Store::Postgres(connection) => {
                let c = connection.client().await?;
                let row = c
                    .query_opt(
                        "SELECT text, parts FROM gateway.instructions WHERE digest = $1",
                        &[&digest],
                    )
                    .await
                    .map_err(|e| format!("read the instructions: {e}"))?;
                row.map(|r| {
                    let parts = serde_json::from_str(r.get(1));
                    let parts = parts.map_err(|e| format!("the parts of {digest}: {e}"))?;
                    Ok((r.get(0), parts))
                })
                .transpose()
            }
            Store::Memory(m) => {
                let rows = m.rows.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(rows.get(digest).cloned())
            }
        }
    }

    /// Makes sure that the daemon finds `text` by `digest`, and returns
    /// whether its file had to be written.
    async fn place(&self, digest: Digest, text: String) -> Result<bool, String> {
        let dir = self
            .dir
            .clone()
            .ok_or("gateway.json has no instructions_dir")?;
        let one = Arc::clone(&self.writing).lock_owned().await;
        // The lock goes with the write, which goes on if the device goes away.
        tokio::task::spawn_blocking(move || {
            let _one = one;
            place(&dir, &digest, &text)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// The text for a chat as `ask` describes it, with its profile from
    /// `profiles`. Once it is returned, a chat can be opened with its digest.
    pub async fn prepare(&self, ask: Ask, profiles: &Profiles) -> Result<Instructions, Refused> {
        let mut parts = Vec::new();
        if ask.knowledge == Wanted::Latest {
            let found = self.knowledge().await.map_err(Refused::Store)?;
            let Knowledge { revision, text } = found.map_err(Refused::NoKnowledge)?;
            parts.push((Origin::Knowledge { revision }, text));
        }
        if let Some(pin) = ask.profile {
            parts.push(profile(pin, profiles).await?);
        }
        if ask.working_copy {
            parts.push(working_copy());
        }
        let made = compile(&parts);
        if built_in(&made.digest).is_some() {
            return Ok(made);
        }
        if made.text.len() > MAX_BYTES {
            return Err(Refused::TooLong(made.text.len()));
        }
        self.keep(&made).await?;
        let placed = self.place(made.digest, made.text.clone()).await;
        placed.map_err(Refused::Failed)?;
        Ok(made)
    }

    /// What a chat with `digest` was told, if it was made here.
    pub async fn read(&self, digest: Digest) -> Result<Option<Instructions>, String> {
        if let Some(known) = built_in(&digest) {
            return Ok(Some(known));
        }
        let row = within(self.row(&digest.to_string())).await?;
        Ok(row.map(|(text, parts)| Instructions {
            digest,
            text,
            parts,
        }))
    }

    /// Writes again the file of each kept text that the daemon would not
    /// find: one that has gone, and one that is a link or has other bytes,
    /// which the daemon refuses. One that fails does not keep the others from
    /// being written. Without a directory there is nothing to do.
    pub async fn restore(&self) -> Restored {
        let mut restored = Restored::default();
        if self.dir.is_none() {
            return restored;
        }
        let digests = match self.digests().await {
            Ok(digests) => digests,
            Err(e) => {
                restored.failed.push(e);
                return restored;
            }
        };
        for digest in digests {
            let Ok(row) = tokio::time::timeout(WITHIN, self.row(&digest)).await else {
                // The rest would each wait as long, and the gateway with them.
                let why = format!("{digest}, and any after it: no answer within {WITHIN:?}");
                restored.failed.push(why);
                break;
            };
            match self.place_row(&digest, row).await {
                Ok(true) => restored.written += 1,
                Ok(false) => {}
                Err(e) => restored.failed.push(format!("{digest}: {e}")),
            }
        }
        restored
    }

    /// Makes sure that the daemon finds the text that the row of `digest` has.
    async fn place_row(
        &self,
        digest: &str,
        row: Result<Option<(String, Value)>, String>,
    ) -> Result<bool, String> {
        let (text, _) = row?.ok_or("its row has gone")?;
        let named = digest.parse::<Digest>().map_err(|e| e.to_string())?;
        self.place(named, text).await
    }

    /// The digest of every kept text.
    async fn digests(&self) -> Result<Vec<String>, String> {
        match &self.store {
            Store::Postgres(connection) => {
                within(async {
                    let c = connection.client().await?;
                    let rows = c
                        .query("SELECT digest FROM gateway.instructions", &[])
                        .await;
                    let rows = rows.map_err(|e| format!("list the instructions: {e}"))?;
                    Ok(rows.iter().map(|r| r.get(0)).collect())
                })
                .await
            }
            Store::Memory(m) => {
                let rows = m.rows.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(rows.keys().cloned().collect())
            }
        }
    }
}

/// The refusal that says why a chat cannot be told the owner's knowledge.
fn no_knowledge(why: &str) -> Response {
    let code = code_str(GatewayCode::KnowledgeUnavailable);
    let body = json!({"gateway": {"code": code, "why": why}});
    json_response(StatusCode::CONFLICT, body)
}

/// `POST /api/instructions`: the text for a chat about to open.
pub(crate) async fn prepare(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Some(ask) = json_body::<Ask>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let (code, detail) = match app.instructions.prepare(ask, &app.profiles).await {
        Ok(made) => return json_response(StatusCode::OK, json!(made)),
        // The services process has reported why.
        Err(Refused::NoKnowledge(why)) => return no_knowledge(&why),
        Err(Refused::NoProfile) => return refusal(GatewayCode::UnknownProfile),
        Err(Refused::RetiredProfile) => return refusal(GatewayCode::ProfileRetired),
        Err(Refused::TooLong(bytes)) => (
            GatewayCode::InstructionsTooLong,
            format!("{bytes} bytes, over {MAX_BYTES}"),
        ),
        Err(Refused::Store(e)) => (GatewayCode::StoreUnavailable, e),
        Err(Refused::Failed(e)) => (GatewayCode::InstructionsFailed, e),
    };
    app.report("instructions", code_str(code), detail);
    refusal(code)
}

/// `GET /api/instructions/DIGEST`: what a chat was told.
pub(crate) async fn read(
    State(app): State<Arc<App>>,
    UrlPath(digest): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Ok(digest) = digest.parse::<Digest>() else {
        return refusal(GatewayCode::BadRequest);
    };
    match app.instructions.read(digest).await {
        Ok(Some(known)) => json_response(StatusCode::OK, json!(known)),
        Ok(None) => refusal(GatewayCode::UnknownInstructions),
        Err(e) => {
            app.report("instructions_read", "store_unavailable", e);
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

/// `GET /api/knowledge`: the revision a chat opened now would be told, or why
/// there is none.
pub(crate) async fn knowledge(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    match app.instructions.knowledge().await {
        Ok(Ok(k)) => json_response(StatusCode::OK, json!({"revision": k.revision})),
        Ok(Err(why)) => no_knowledge(&why),
        Err(e) => {
            app.report("knowledge_read", "store_unavailable", e);
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

#[cfg(test)]
mod pg_tests {
    //! The tables against a real server, as the other stores' tests.

    use super::*;
    use crate::logins::pg_tests::{SERIAL, store};

    const LATEST: Ask = Ask {
        working_copy: true,
        knowledge: Wanted::Latest,
        profile: None,
    };

    /// The services' row as their migration makes it
    /// (`apps/services/src/knowledge/part.rs`).
    const KNOWLEDGE_PART: &str = "DROP SCHEMA IF EXISTS services CASCADE; \
         CREATE SCHEMA services; \
         CREATE TABLE services.knowledge_part ( \
             one boolean PRIMARY KEY DEFAULT true, revision text, text text, failure text, \
             checked_at timestamptz NOT NULL DEFAULT now());";

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_text_is_made_of_the_services_row_while_that_is_fresh() {
        let _one = SERIAL.lock().await;
        let connection = store().await.connection();
        let c = connection.client().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let texts = Texts::postgres(connection.clone(), Some(dir.path().to_owned()));
        let profiles = Profiles::Postgres(connection.clone());
        let why = async || match texts.prepare(LATEST, &profiles).await {
            Err(Refused::NoKnowledge(why)) => why,
            other => panic!("{other:?}"),
        };

        c.batch_execute("DROP SCHEMA IF EXISTS services CASCADE;")
            .await
            .unwrap();
        assert_eq!(why().await, NOT_CHECKED, "services never ran");
        c.batch_execute(KNOWLEDGE_PART).await.unwrap();
        assert_eq!(why().await, NOT_CHECKED, "nor looked");
        c.batch_execute("INSERT INTO services.knowledge_part (failure) VALUES ('broken');")
            .await
            .unwrap();
        assert_eq!(why().await, "broken");

        c.batch_execute(
            "UPDATE services.knowledge_part \
             SET failure = NULL, revision = 'r1', text = 'From r1.';",
        )
        .await
        .unwrap();
        let made = texts.prepare(LATEST, &profiles).await.unwrap();
        assert_eq!(made.text, format!("From r1.\n\n{WORKING_COPY}"));
        assert_eq!(texts.read(made.digest).await, Ok(Some(made)));

        c.batch_execute(
            "UPDATE services.knowledge_part SET checked_at = now() - interval '2 minutes';",
        )
        .await
        .unwrap();
        assert_eq!(why().await, NOT_CHECKED, "not for some time");
        c.batch_execute("DROP SCHEMA services CASCADE;")
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_kept_text_is_never_changed_and_its_file_comes_back() {
        let _one = SERIAL.lock().await;
        let connection = store().await.connection();
        let c = connection.client().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let texts = Texts::postgres(connection.clone(), Some(dir.path().to_owned()));
        super::tests::a_text_is_kept_once_and_its_file_comes_back(&texts, dir.path()).await;
        for change in [
            "UPDATE gateway.instructions SET parts = '[]'",
            "DELETE FROM gateway.instructions",
            "TRUNCATE gateway.instructions",
        ] {
            let refused = c.batch_execute(change).await.expect_err(change);
            let why = refused.as_db_error().expect("the database's").message();
            assert!(why.contains("only added to"), "{change}: {why}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(revision: &str) -> (Origin, String) {
        let revision = revision.to_owned();
        let text = format!("From revision {revision}.");
        (Origin::Knowledge { revision }, text)
    }

    /// On a store of either kind, with its files in `dir`.
    pub(super) async fn a_text_is_kept_once_and_its_file_comes_back(texts: &Texts, dir: &Path) {
        let made = compile(&[from("a"), working_copy()]);
        assert_eq!(texts.read(made.digest).await, Ok(None));
        for _ in 0..2 {
            assert_eq!(texts.keep(&made).await, Ok(()));
        }
        assert_eq!(texts.read(made.digest).await, Ok(Some(made.clone())));

        // The same text, said to be of other parts.
        let other = Instructions {
            parts: json!([{"kind": "knowledge", "revision": "b"}]),
            ..made.clone()
        };
        let refused = texts.keep(&other).await;
        assert!(matches!(refused, Err(Refused::Failed(_))), "{refused:?}");
        assert_eq!(texts.read(made.digest).await, Ok(Some(made.clone())));

        // A later build's kind of part is read by this one.
        let later = Instructions {
            parts: json!([{"kind": "later", "id": "x"}]),
            ..compile(&[from("c")])
        };
        assert_eq!(texts.keep(&later).await, Ok(()));
        assert_eq!(texts.read(later.digest).await, Ok(Some(later.clone())));

        // Rows whose files were never written, or have gone.
        let file = |of: &Instructions| {
            let digest = of.digest.to_string();
            dir.join(format!("{}.txt", digest.trim_start_matches("sha256:")))
        };
        let wrote = |written| Restored {
            written,
            failed: Vec::new(),
        };
        assert!(!file(&made).exists());
        assert_eq!(texts.restore().await, wrote(2));
        assert_eq!(std::fs::read_to_string(file(&made)).unwrap(), made.text);
        assert_eq!(texts.restore().await, wrote(0));

        // Files that are there, and that the daemon refuses: other bytes, and
        // a link to the right ones.
        std::fs::write(file(&made), "another text").unwrap();
        let elsewhere = dir.join("elsewhere");
        std::fs::rename(file(&later), &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, file(&later)).unwrap();
        assert_eq!(texts.restore().await, wrote(2));
        for of in [&made, &later] {
            assert!(std::fs::symlink_metadata(file(of)).unwrap().is_file());
            assert_eq!(std::fs::read_to_string(file(of)).unwrap(), of.text);
        }

        // One that cannot be written does not stop the other, whichever of
        // the two comes first.
        for (stuck, other) in [(&made, &later), (&later, &made)] {
            for of in [stuck, other] {
                std::fs::remove_file(file(of)).unwrap();
            }
            std::fs::create_dir(file(stuck)).unwrap();
            let Restored { written, failed } = texts.restore().await;
            assert_eq!((written, failed.len()), (1, 1), "{failed:?}");
            assert!(
                failed[0].starts_with(&stuck.digest.to_string()),
                "{failed:?}"
            );
            assert_eq!(std::fs::read_to_string(file(other)).unwrap(), other.text);
            std::fs::remove_dir(file(stuck)).unwrap();
            assert_eq!(texts.restore().await, wrote(1));
        }
    }

    #[tokio::test]
    async fn a_text_is_kept_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let texts = Texts::memory(Some(dir.path().to_owned()));
        a_text_is_kept_once_and_its_file_comes_back(&texts, dir.path()).await;
    }

    #[test]
    fn the_limit_and_the_built_in_texts_are_the_daemons() {
        use mitzo_kernel::record::Digest as KernelDigest;
        use mitzo_kerneld::{instructions, session};
        assert_eq!(MAX_BYTES as u64, instructions::MAX_BYTES);
        assert_eq!(WORKING_COPY, session::WORKING_COPY_INSTRUCTIONS);
        let line = compile(&[working_copy()]);
        assert_eq!(line.digest.0, KernelDigest::of(WORKING_COPY.as_bytes()).0);
        assert_eq!(built_in(&line.digest), Some(line));
        let none = compile(&[]);
        assert_eq!((none.text.as_str(), &none.parts), ("", &json!([])));
        assert_eq!(built_in(&none.digest), Some(none));
        let more = compile(&[from("a")]);
        assert_eq!(built_in(&more.digest), None);
    }

    #[test]
    fn a_link_or_another_text_in_a_files_place_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let made = compile(&[from("a")]);
        let digest = made.digest.to_string();
        let hex = digest.trim_start_matches("sha256:");
        let file = dir.path().join(format!("{hex}.txt"));
        let elsewhere = dir.path().join("elsewhere");
        std::fs::write(&elsewhere, &made.text).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        for _ in 0..2 {
            place(dir.path(), &made.digest, &made.text).unwrap();
            assert!(std::fs::symlink_metadata(&file).unwrap().is_file());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), made.text);
            std::fs::write(&file, "another text").unwrap();
        }
        let gone = place(&dir.path().join("gone"), &made.digest, &made.text);
        assert!(gone.is_err());
    }
}
