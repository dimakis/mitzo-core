//! The owner's Google Workspace, for agents to read (`docs/mvp.md`, slice P3
//! and decision 7).
//!
//! **What is here so far is the reader**, and of that the calendar
//! ([`calendar`]). No tool calls it yet, and the configuration has no field
//! for it.
//!
//! - **It can only read.** A [`Request`] is a `GET`, or the renewal of the
//!   sign-in, and there is no way to write another. The sign-in is one of its
//!   own, and one that Google says can do more than the reads here need is not
//!   used ([`Failure::TooBroad`]).
//! - **A failure is never an empty answer.** Signed out, refused, unreachable
//!   and "there is nothing" are told apart ([`Failure::told`]).
//! - **What is read is not the owner speaking.** A mail, an invitation or a
//!   document can be written by anyone. Every result begins with its source
//!   and says that it is information.
//!
//! No diagnostic has any of what was read in it, and neither the sign-in nor a
//! token is ever in an error.

mod calendar;
mod client;
mod https;

pub use calendar::Day;
pub use client::{Answer, Answering, Client, Failure, NoAnswer, Request, Service, Transport};
pub use https::Https;

#[cfg(test)]
pub(crate) use https::{ANSWER_MAX, exchange};

use std::time::Duration;

use crate::tools::Reply;
use crate::{Diagnostic, DiagnosticSink};

/// The longest one read may take, with every request it makes.
pub(crate) const READ_WITHIN: Duration = Duration::from_secs(20);

/// A read of the owner's Google Workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// The events of the owner's main calendar from one day to another, both
    /// counted in.
    Calendar {
        /// The first day.
        first: Day,
        /// The last day.
        last: Day,
        /// The byte of the text to start at.
        from: usize,
    },
}

impl Ask {
    /// Whether it can be asked as it is. The error is told to the agent.
    fn check(&self) -> Result<(), String> {
        match self {
            Ask::Calendar { first, last, .. } => calendar::check(*first, *last),
        }
    }
}

/// The owner's Google Workspace.
pub struct Google {
    client: Client,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for Google {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Google")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

impl Google {
    /// What `client` reaches. Nothing is asked yet.
    pub fn new(client: Client, diag: DiagnosticSink) -> Self {
        Google { client, diag }
    }

    /// Reads what `ask` names. The error is told to the agent.
    pub async fn read(&self, ask: &Ask) -> Result<Reply, String> {
        ask.check()?;
        let read = async {
            match ask {
                Ask::Calendar { first, last, from } => {
                    calendar::read(&self.client, *first, *last, *from).await
                }
            }
        };
        let limit = READ_WITHIN.as_secs();
        tokio::time::timeout(READ_WITHIN, read)
            .await
            .unwrap_or_else(|_| {
                let why = format!("no whole answer within {limit} seconds");
                Err(Failure::Unreachable(why))
            })
            .map_err(|failure| {
                if let Some(detail) = failure.for_the_operator() {
                    (self.diag)(Diagnostic {
                        stage: "google",
                        code: failure.code(),
                        detail,
                    });
                }
                failure.told()
            })
    }
}

/// `text` as part of one line, of at most `max` characters. What others wrote
/// cannot begin a line of its own with it.
fn one_line(text: &str, max: usize) -> String {
    let words = text.split(|c: char| c.is_whitespace() || c.is_control());
    let line = words
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    clipped(&line, max)
}

/// The first `max` characters of `text`, with a mark if there are more.
fn clipped(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}
