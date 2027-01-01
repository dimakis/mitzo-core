//! Which session works in a copy of which repository, for the services process:
//! its pull-request watch watches what the sessions work in (application spec,
//! section 9, slice 25; `migrations/0010_session_copies.sql`).
//!
//! No event of the kernel's names a session's working copy. The device names
//! its path in the `session.open` it makes, so the gateway keeps, under that
//! command's ID, which repository the path is a copy of. It does so **before**
//! it forwards the command: an open whose answer is lost is known here too. The
//! session is learnt from the event that the command wrote, which carries its
//! ID. The chats index reads that event, from where it was after a restart.
//!
//! **A session that was learnt is stored**, and never forgotten. So the set
//! services are sent only grows: it loses nothing when the index has to be made
//! again or the log is rotated. The watch drops all it has of a repository that
//! no session works in, so a set with something missing would be worse than
//! none. Which sessions are closed is for services to say: they follow every
//! session's state.
//!
//! Nothing here reads a working copy. What it is a copy of is the owner's
//! configuration to say. A session opened by something other than a device of
//! the gateway's, or before there was this record, is not known here.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use mitzo_client_transport::ids::{GeneralId, SessionId};
use tokio::sync::watch;

use super::wire::{CopyOf, Repository};
use crate::chats::Chats;
use crate::needs_you::NeedsYou;
use crate::pg::{Lazy, within};

/// A working copy that an open named.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Opened {
    /// The command's ID.
    command: String,
    /// The repository's name in the configuration.
    repository: String,
    /// The session it opened, once that is known. An open that the kernel
    /// refused never has one.
    session: Option<SessionId>,
}

/// What is known of the sessions' copies.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Known {
    /// For services: those whose session is known and whose repository is on
    /// GitHub.
    pub copies: BTreeSet<CopyOf>,
    /// Whether the session of any open is not known.
    pub waiting: bool,
}

/// The record, and what it is joined with.
#[derive(Debug)]
pub struct SessionCopies {
    store: Store,
    /// Each configured repository's name on GitHub, for those that have one.
    github: BTreeMap<String, Repository>,
    index: Arc<NeedsYou>,
    /// Counts what is recorded, so the channel knows when to look.
    recorded: watch::Sender<u64>,
}

#[derive(Debug)]
enum Store {
    /// `gateway.session_copies`.
    Postgres(Arc<Lazy>),
    /// In memory, for tests; every call fails while the flag is set.
    Memory(Arc<Mutex<Vec<Opened>>>, AtomicBool),
}

impl SessionCopies {
    /// The record in PostgreSQL. `github` is each configured repository's name
    /// on GitHub; `index` follows the kernel's log.
    pub fn postgres(
        connection: Arc<Lazy>,
        github: BTreeMap<String, Repository>,
        index: Arc<NeedsYou>,
    ) -> Self {
        Self::over(Store::Postgres(connection), github, index)
    }

    /// An empty one in memory, for tests.
    pub fn memory(github: BTreeMap<String, Repository>, index: Arc<NeedsYou>) -> Self {
        let store = Store::Memory(Arc::default(), AtomicBool::new(false));
        Self::over(store, github, index)
    }

    fn over(store: Store, github: BTreeMap<String, Repository>, index: Arc<NeedsYou>) -> Self {
        SessionCopies {
            store,
            github,
            index,
            recorded: watch::Sender::new(0),
        }
    }

    /// The one that a gateway has when it starts again, with a new `index`.
    #[cfg(test)]
    pub(crate) fn restarted(&self, index: Arc<NeedsYou>) -> Self {
        let store = match &self.store {
            Store::Postgres(connection) => Store::Postgres(connection.clone()),
            Store::Memory(rows, _) => Store::Memory(rows.clone(), AtomicBool::new(false)),
        };
        Self::over(store, self.github.clone(), index)
    }

    /// Every call fails from now on, or works again. For tests; the record in
    /// PostgreSQL is unchanged.
    pub fn set_unavailable(&self, unavailable: bool) {
        if let Store::Memory(_, down) = &self.store {
            down.store(unavailable, Ordering::SeqCst);
        }
    }

    fn rows<'a>(
        rows: &'a Mutex<Vec<Opened>>,
        down: &AtomicBool,
    ) -> Result<MutexGuard<'a, Vec<Opened>>, String> {
        if down.load(Ordering::SeqCst) {
            return Err("session copies: unavailable (test)".into());
        }
        Ok(rows.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Records that the open `command`, which is about to be sent, names a copy
    /// of each of `repositories`. The same again changes nothing. An error says
    /// that it may not be recorded, and then the command is not to be sent.
    pub async fn opening(
        &self,
        command: &GeneralId,
        repositories: &BTreeSet<&str>,
    ) -> Result<(), String> {
        let command = command.as_str();
        match &self.store {
            Store::Postgres(connection) => {
                let names: Vec<&str> = repositories.iter().copied().collect();
                within("record a session's copy", async {
                    let c = connection.client().await?;
                    c.execute(
                        "INSERT INTO gateway.session_copies (command, repository) \
                         SELECT $1, unnest($2::text[]) ON CONFLICT DO NOTHING",
                        &[&command, &names],
                    )
                    .await
                    .map_err(|e| format!("record a session's copy: {e}"))
                })
                .await?;
            }
            Store::Memory(rows, down) => {
                let mut rows = Self::rows(rows, down)?;
                for name in repositories {
                    let same = |r: &Opened| r.command == command && r.repository == *name;
                    if !rows.iter().any(same) {
                        rows.push(Opened {
                            command: command.to_owned(),
                            repository: (*name).to_owned(),
                            session: None,
                        });
                    }
                }
            }
        }
        self.recorded.send_modify(|n| *n += 1);
        Ok(())
    }

    /// What is recorded, with the sessions that only `chats` knows of. Those
    /// are stored first: what was said once is known for good.
    pub(super) async fn known(&self, chats: &Chats) -> Result<Known, String> {
        let mut opened = self.opened().await?;
        if opened.iter().any(|o| o.session.is_none()) {
            let sessions: BTreeMap<&str, &str> = chats
                .opened_with()
                .map(|(session, command)| (command.as_str(), session.as_str()))
                .collect();
            for o in opened.iter_mut().filter(|o| o.session.is_none()) {
                if let Some(session) = sessions.get(o.command.as_str()) {
                    let session = session.parse();
                    let session = session.map_err(|e| format!("a session in the log: {e}"))?;
                    self.learnt(&o.command, session).await?;
                    o.session = Some(session);
                }
            }
        }
        Ok(Known {
            waiting: opened.iter().any(|o| o.session.is_none()),
            copies: opened
                .iter()
                .filter_map(|o| {
                    Some(CopyOf {
                        session: o.session?,
                        repository: self.github.get(&o.repository)?.clone(),
                    })
                })
                .collect(),
        })
    }

    async fn opened(&self) -> Result<Vec<Opened>, String> {
        match &self.store {
            Store::Postgres(connection) => {
                let rows = within("read the sessions' copies", async {
                    let c = connection.client().await?;
                    let sql = "SELECT command, repository, session FROM gateway.session_copies";
                    let rows = c.query(sql, &[]).await;
                    rows.map_err(|e| format!("read the sessions' copies: {e}"))
                })
                .await?;
                rows.iter()
                    .map(|r| {
                        let session = r.get::<_, Option<&str>>(2).map(str::parse).transpose();
                        Ok(Opened {
                            command: r.get(0),
                            repository: r.get(1),
                            session: session.map_err(|e| format!("a stored session: {e}"))?,
                        })
                    })
                    .collect()
            }
            Store::Memory(rows, down) => Ok(Self::rows(rows, down)?.clone()),
        }
    }

    /// Stores that `command` opened `session`.
    async fn learnt(&self, command: &str, session: SessionId) -> Result<(), String> {
        match &self.store {
            Store::Postgres(connection) => {
                within("store a copy's session", async {
                    let c = connection.client().await?;
                    c.execute(
                        "UPDATE gateway.session_copies SET session = $2 WHERE command = $1",
                        &[&command, &session.to_string()],
                    )
                    .await
                    .map_err(|e| format!("store a copy's session: {e}"))
                })
                .await?;
            }
            Store::Memory(rows, down) => {
                let mut rows = Self::rows(rows, down)?;
                for o in rows.iter_mut().filter(|o| o.command == command) {
                    o.session = Some(session);
                }
            }
        }
        Ok(())
    }

    /// Changes whenever something is recorded.
    pub(super) fn recorded(&self) -> watch::Receiver<u64> {
        self.recorded.subscribe()
    }

    /// The index that says which session a command opened.
    pub(super) fn index(&self) -> &NeedsYou {
        &self.index
    }
}

#[cfg(test)]
mod pg_tests {
    //! The table against a real server, as the other stores' tests.

    use super::*;
    use crate::logins::PgLogins;

    #[tokio::test]
    #[ignore = "needs PostgreSQL: MITZO_GATEWAY_TEST_DATABASE"]
    async fn a_session_that_was_learnt_is_never_forgotten() {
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
        // A gateway that starts again applies every migration again.
        logins.migrate().await.expect("migrates again");
        let index = Arc::new(NeedsYou::new());
        let copies = SessionCopies::postgres(connection, super::tests::github(), index);
        super::tests::what_was_learnt_is_never_forgotten(copies).await;
    }
}

#[cfg(test)]
mod tests {
    use mitzo_client_events::event::{Event, Mode, SessionOpening, StartKind};
    use mitzo_client_events::{CommandId, Cursor, Digest, LoggedEvent, Name, Position, Principal};

    use super::*;

    pub(super) fn github() -> BTreeMap<String, Repository> {
        let named = |name: &str, on: &str| (name.to_owned(), on.parse().expect("a repository"));
        [named("one", "example/one"), named("two", "example/two")].into()
    }

    /// Takes launch `instance` of `session`, made by `command`, into `chats`.
    fn launch(chats: &mut Chats, session: u64, command: &str, by: Principal, instance: u32) {
        let digest = || Digest::new(format!("sha256:{}", "0".repeat(64))).expect("a digest");
        let event = LoggedEvent {
            position: Position::new(1, 0),
            epoch: 1,
            at: 1,
            session: Some(mitzo_client_events::SessionId::from_number(session)),
            session_revision: Some(1),
            command_id: Some(CommandId::new(command).expect("a command")),
            event: Event::SessionOpening(SessionOpening {
                instance,
                backend: "macos-local".into(),
                manifest_digest: digest(),
                launch_digest: digest(),
                instructions_digest: None,
                mode: Mode::Agent,
                overrides: vec![],
                opened_by: by,
                opened_for: None,
                start_kind: StartKind::Fresh,
            }),
        };
        chats.apply(&event, Cursor::Start);
    }

    /// On an empty store of either kind.
    pub(super) async fn what_was_learnt_is_never_forgotten(copies: SessionCopies) {
        let recorded = copies.recorded();
        for (command, names) in [
            ("open-1", vec!["one"]),
            // The same again, as a device that lost the answer sends it.
            ("open-1", vec!["one"]),
            ("open-2", vec!["one", "two"]),
            // Not on GitHub.
            ("open-3", vec!["local"]),
            ("refused", vec!["one"]),
        ] {
            let id = command.parse().expect("an ID");
            let names = names.into_iter().collect();
            copies.opening(&id, &names).await.expect("records");
        }
        assert!(recorded.has_changed().expect("there"));
        assert_eq!(copies.opened().await.expect("reads").len(), 5);
        let mut chats = Chats::default();
        let none = Known {
            copies: BTreeSet::new(),
            waiting: true,
        };
        assert_eq!(copies.known(&chats).await, Ok(none));

        for (session, command) in [(7, "open-1"), (8, "open-2"), (9, "open-3")] {
            launch(&mut chats, session, command, Principal::Owner, 1);
        }
        // Another caller's command of the same ID, and a later launch, are not
        // the open.
        let provider = Principal::Provider(Name::new("mitzo").expect("a name"));
        launch(&mut chats, 10, "refused", provider, 1);
        launch(&mut chats, 11, "refused", Principal::Owner, 2);
        let of = |session, on: &str| CopyOf {
            session: SessionId(session),
            repository: on.parse().expect("a repository"),
        };
        let all = || Known {
            copies: [
                of(7, "example/one"),
                of(8, "example/one"),
                of(8, "example/two"),
            ]
            .into(),
            waiting: true,
        };
        assert_eq!(copies.known(&chats).await, Ok(all()));

        // The gateway starts again, and its index was lost.
        let copies = copies.restarted(Arc::new(NeedsYou::new()));
        assert_eq!(copies.known(&Chats::default()).await, Ok(all()));
    }

    #[tokio::test]
    async fn a_session_that_was_learnt_is_never_forgotten_in_memory() {
        let copies = SessionCopies::memory(github(), Arc::new(NeedsYou::new()));
        what_was_learnt_is_never_forgotten(copies).await;
    }
}
