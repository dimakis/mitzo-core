//! What a new chat is told of the owner's published knowledge: the documents
//! `knowledge.start_with` names, in that order, from the latest verified
//! publication (application spec, section 3.7).
//!
//! This process makes the text and keeps it in its store, in one row
//! (`migrations/0008_knowledge_part.sql`), for the gateway to read when a
//! chat opens. If there is no text, the row says why, by a code, so that the
//! owner can be told and can choose to open the chat without it.
//!
//! The publication is looked at every [`EVERY`], and the row says when that
//! last was. If this process stops, the row grows old, and it can no longer
//! be taken for the latest.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use super::{Library, Unverified};
use crate::store::Store;
use crate::{Diagnostic, DiagnosticSink};

/// How often the publication is looked at.
pub const EVERY: Duration = Duration::from_secs(15);

/// The most bytes the text may have. It is the most that everything a chat
/// is told may have together (`MAX_BYTES` in
/// `crates/kerneld/src/instructions.rs`), so a longer one fits no chat.
pub const MAX_BYTES: usize = 100_000;

/// The text, and the source revision it was made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The publication's source revision, which the text's first line names.
    pub revision: String,
    /// The text.
    pub text: String,
}

/// Why there is no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoPart {
    /// There is no verified publication.
    Unverified(Unverified),
    /// The configuration names no document to start with.
    NoneNamed,
    /// The publication has no document of this path.
    Missing(String),
    /// The text would have this many bytes.
    TooLong(usize),
}

impl NoPart {
    /// The stable code, which the store keeps.
    pub fn code(&self) -> &'static str {
        match self {
            NoPart::Unverified(why) => why.code(),
            NoPart::NoneNamed => "knowledge_start_not_configured",
            NoPart::Missing(_) => "knowledge_document_missing",
            NoPart::TooLong(_) => "knowledge_too_long",
        }
    }
}

impl std::fmt::Display for NoPart {
    /// For the operator.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoPart::Unverified(why) => why.fmt(f),
            NoPart::NoneNamed => f.write_str("knowledge.start_with names no document"),
            NoPart::Missing(path) => write!(
                f,
                "the latest publication has no document {path:?}, which knowledge.start_with names"
            ),
            NoPart::TooLong(bytes) => write!(
                f,
                "the documents of knowledge.start_with make {bytes} bytes, over {MAX_BYTES}"
            ),
        }
    }
}

impl Library {
    /// The text from the latest publication, or why there is none. This
    /// blocks, as [`Library::latest`] does.
    pub fn part(&self) -> Result<Part, NoPart> {
        let named = self.source.as_ref().map(|s| s.start_with.as_slice());
        // Then no publication is read for this.
        if named.is_some_and(<[String]>::is_empty) {
            return Err(NoPart::NoneNamed);
        }
        let publication = self.latest().map_err(NoPart::Unverified)?;
        let revision = publication.revision.clone();
        let mut text = format!("From revision {revision} of the owner's published knowledge.");
        for path in named.unwrap_or_default() {
            let document = publication
                .documents
                .get(path)
                .ok_or_else(|| NoPart::Missing(path.clone()))?;
            text.push_str(&format!("\n\n[{path}]\n{}", document.trim_end()));
        }
        if text.len() > MAX_BYTES {
            return Err(NoPart::TooLong(text.len()));
        }
        Ok(Part { revision, text })
    }
}

impl Store {
    /// Keeps what the last look at the publication came to, in place of the
    /// one before.
    pub(crate) async fn keep_part(&self, found: &Result<Part, &'static str>) -> Result<(), String> {
        let pg = match self {
            Store::Postgres(pg) => pg,
            Store::Memory(m) => {
                *m.part.lock().unwrap_or_else(PoisonError::into_inner) = Some(found.clone());
                return Ok(());
            }
        };
        let (revision, text, failure) = match found {
            Ok(part) => (Some(&*part.revision), Some(&*part.text), None),
            Err(code) => (None, None, Some(*code)),
        };
        let failed = |e| format!("keep the knowledge part: {e}");
        let c = pg.client().await?;
        // Nearly always the same again. Then the text is not written anew.
        let same = c
            .execute(
                "UPDATE services.knowledge_part SET checked_at = now() \
                 WHERE revision IS NOT DISTINCT FROM $1 AND text IS NOT DISTINCT FROM $2 \
                 AND failure IS NOT DISTINCT FROM $3",
                &[&revision, &text, &failure],
            )
            .await
            .map_err(failed)?;
        if same == 0 {
            c.execute(
                "INSERT INTO services.knowledge_part (revision, text, failure) \
                 VALUES ($1, $2, $3) ON CONFLICT (one) DO UPDATE SET \
                 revision = excluded.revision, text = excluded.text, \
                 failure = excluded.failure, checked_at = now()",
                &[&revision, &text, &failure],
            )
            .await
            .map_err(failed)?;
        }
        Ok(())
    }
}

/// Looks at the publication once, and keeps what that came to.
async fn look(library: &Arc<Library>, store: &Store) -> Result<(), Diagnostic> {
    let report = |code, detail| Diagnostic {
        stage: "knowledge_part",
        code,
        detail,
    };
    let reader = Arc::clone(library);
    let found = tokio::task::spawn_blocking(move || reader.part())
        .await
        .map_err(|e| report("knowledge_read_failed", e.to_string()))?;
    store
        .keep_part(&found.clone().map_err(|why| why.code()))
        .await
        .map_err(|e| report("store_unavailable", e))?;
    match found {
        // The library has reported the first itself. The second is how the
        // owner configured it, and no failure.
        Ok(_) | Err(NoPart::Unverified(_) | NoPart::NoneNamed) => Ok(()),
        Err(why) => Err(report(why.code(), why.to_string())),
    }
}

/// Looks at the publication now, and again after each `every`, until dropped.
/// What is wrong is reported once, for as long as it stands.
pub async fn keep(library: Arc<Library>, store: Store, diag: DiagnosticSink, every: Duration) {
    let mut reported = None;
    loop {
        let wrong = look(&library, &store).await.err();
        if let Some(d) = &wrong
            && reported.as_ref() != Some(d)
        {
            diag(d.clone());
        }
        reported = wrong;
        tokio::time::sleep(every).await;
    }
}
