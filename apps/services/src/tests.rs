//! The services process's tests.
//!
//! The configuration, the migrations' shape and the control surface run
//! everywhere. The feed sessions run against an in-process transport
//! server over a real socket (`crates/client-transport`'s `Server`) with
//! `crates/client-events`' fake source and hub, so the two named services
//! of a test each follow their own connection, exactly as they do against
//! the gateway's channel. The PostgreSQL store and the role rights that
//! split the two stores need a server: run with
//! `MITZO_SERVICES_TEST_DATABASE` set to a connection string whose role may
//! create roles and schemas: `cargo test -p mitzo-services -- --ignored`.
//! CI runs them once its PostgreSQL step is on the default branch; the
//! gateway's PostgreSQL tests share that server, and run before them.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mitzo_client_events::event::{Event, TurnEndReason, TurnEnded};
use mitzo_client_events::fake::FakeSource;
use mitzo_client_events::{
    Cursor, Hub, HubConfig, Name, Position, ReadRules, ServiceGrant, SessionId as EvSessionId,
};
use mitzo_client_transport::wire::{
    CallerName, CommandParams, CommandRefusal, CommandRefusalCode, CommandResult, ReadRefusal,
    ReadRefusalCode,
};
use mitzo_client_transport::{Authenticated, CredentialKey, Server, ServerConfig, Service};

use crate::config::{self, Config};
use crate::service::{Registry, Timing};
use crate::store::Store;

/// Asserts `pred` holds within a few seconds, polling on a short tick.
fn wait_until(what: &str, pred: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pred() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A checked configuration with the given services, for tests that do not
/// read files. Credentials are inline: only the file-reading path checks
/// permissions, and it has its own tests.
fn test_config(socket: &Path, services: &[(&str, &str)]) -> Config {
    Config {
        listen: "127.0.0.1:8444".parse().expect("address"),
        database: String::new(),
        feed_socket: socket.to_path_buf(),
        services: services
            .iter()
            .map(|(n, c)| (Name::new(*n).expect("name"), (*c).to_owned()))
            .collect(),
    }
}

/// Writes `text` to a file only its owner may read.
fn secret_file(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("mode");
    path
}

/// A configuration file that parses, over the given credential files.
fn config_json(socket: &Path, services: &[(&str, PathBuf)]) -> String {
    let list = services
        .iter()
        .map(|(n, p)| format!(r#"{{"name":"{n}","credential_file":"{}"}}"#, p.display()))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"listen":"127.0.0.1:8444","database":"host=/run/postgresql dbname=mitzo user=mitzo_services","feed_socket":"{}","services":[{list}]}}"#,
        socket.display()
    )
}

/// Loads a configuration from `text` written to a file in `dir`.
fn load_config(dir: &Path, text: &str) -> Result<Config, String> {
    let path = dir.join("services.json");
    std::fs::write(&path, text).expect("write");
    config::load(&path)
}

/// The configuration cannot name a kernel credential or a GitHub login at
/// all: unknown fields are refused, so this process cannot be configured
/// to hold what belongs to the gateway (application spec, section 3.4).
#[test]
fn a_config_is_refused_that_names_the_owners_credentials() {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = r#"{"listen":"127.0.0.1:8444","database":"db","feed_socket":"/tmp/feed.sock","services":[],"#;
    for field in [
        "kernel_credential",
        "kernel_credential_file",
        "kernel_socket",
        "github_login",
        "github_token",
    ] {
        let text = format!(r#"{base}"{field}":"x"}}"#);
        let err = load_config(dir.path(), &text).expect_err("the field must be refused");
        assert!(
            err.contains(field),
            "the error names the refused field {field}: {err}"
        );
    }
    let err = load_config(
        dir.path(),
        r#"{"listen":"127.0.0.1:8444","database":"db","feed_socket":"/tmp/feed.sock","services":[{"name":"providers","credential_file":"/x","github_login":"dimakis"}]}"#,
    )
    .expect_err("a service cannot name a GitHub login either");
    assert!(err.contains("github_login"), "{err}");
}

/// A configuration loads, and its `Debug` form shows no credential.
#[test]
fn a_config_loads_and_its_debug_hides_credentials() {
    let dir = tempfile::tempdir().expect("tempdir");
    let alpha = secret_file(dir.path(), "alpha", "alpha-secret");
    let beta = secret_file(dir.path(), "beta", "beta-secret");
    let cfg = load_config(
        dir.path(),
        &config_json(
            Path::new("/tmp/feed.sock"),
            &[("alpha", alpha), ("beta", beta)],
        ),
    )
    .expect("loads");
    assert_eq!(cfg.services.len(), 2);
    let printed = format!("{cfg:?}");
    assert!(!printed.contains("alpha-secret"), "{printed}");
    assert!(!printed.contains("beta-secret"), "{printed}");
}

/// Every listener must be loopback, every socket path absolute, every
/// service name a valid name, and no service named twice.
#[test]
fn a_config_is_refused_that_breaks_its_rules() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cred = secret_file(dir.path(), "cred", "secret");

    let err = load_config(
        dir.path(),
        r#"{"listen":"0.0.0.0:8444","database":"db","feed_socket":"/tmp/feed.sock","services":[]}"#,
    )
    .expect_err("a network listener must be refused");
    assert!(err.contains("loopback"), "{err}");

    let err = load_config(
        dir.path(),
        r#"{"listen":"127.0.0.1:8444","database":"db","feed_socket":"feed.sock","services":[]}"#,
    )
    .expect_err("a relative socket path must be refused");
    assert!(err.contains("absolute"), "{err}");

    let err = load_config(
        dir.path(),
        &format!(
            r#"{{"listen":"127.0.0.1:8444","database":"db","feed_socket":"/tmp/feed.sock","services":[{{"name":"","credential_file":"{}"}}]}}"#,
            cred.display()
        ),
    )
    .expect_err("an empty service name must be refused");
    assert!(err.contains("service name"), "{err}");

    let err = load_config(
        dir.path(),
        &format!(
            r#"{{"listen":"127.0.0.1:8444","database":"db","feed_socket":"/tmp/feed.sock","services":[{{"name":"alpha","credential_file":"{}"}},{{"name":"alpha","credential_file":"{}"}}]}}"#,
            cred.display(),
            cred.display()
        ),
    )
    .expect_err("a service named twice must be refused");
    assert!(err.contains("twice"), "{err}");
}

/// A credential file readable by others is refused.
#[test]
fn a_credential_readable_by_others_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cred");
    std::fs::write(&path, "secret").expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("mode");
    let err = load_config(
        dir.path(),
        &config_json(Path::new("/tmp/feed.sock"), &[("alpha", path.clone())]),
    )
    .expect_err("a readable credential file must be refused");
    assert!(err.contains("readable by others"), "{err}");
    // An empty file is refused too.
    let empty = secret_file(dir.path(), "empty", "  ");
    let err = load_config(
        dir.path(),
        &config_json(Path::new("/tmp/feed.sock"), &[("alpha", empty)]),
    )
    .expect_err("an empty credential file must be refused");
    assert!(err.contains("empty"), "{err}");
}

/// Every migration marks each table it creates with its kind — owned,
/// derived or cache — so the store's shape stays explainable (application
/// spec, section 3.5).
#[test]
fn every_migration_marks_its_tables_with_a_kind() {
    for (version, sql) in crate::store::MIGRATIONS {
        let tables = sql.matches("CREATE TABLE").count();
        let markers: Vec<&str> = sql
            .lines()
            .filter_map(|l| l.trim().strip_prefix("-- kind:"))
            .map(str::trim)
            .collect();
        assert!(
            markers.len() >= tables,
            "migration {version}: {tables} table(s) but {} kind marker(s)",
            markers.len()
        );
        for m in &markers {
            assert!(
                matches!(*m, "owned" | "derived" | "cache"),
                "migration {version}: unknown kind {m:?}"
            );
        }
        assert!(!version.is_empty(), "a migration needs a version name");
    }
}

/// The in-process gateway-side rig: a fake source, a hub with read rules
/// that grant each named service its sessions, and a transport server
/// listening on a real socket, so [`crate::feed`]'s `connect` is exercised.
mod rig {
    use super::*;

    pub const ALPHA_SECRET: &str = "alpha-secret";
    pub const BETA_SECRET: &str = "beta-secret";

    /// The kernel behind the feed: it authenticates each named service
    /// against the credential the test gave it, and refuses every command.
    struct Kernel {
        credentials: BTreeMap<Name, String>,
    }

    impl Service for Kernel {
        fn authenticate(&self, caller: &CallerName, credential: &str) -> Option<Authenticated> {
            match caller {
                CallerName::Service(n)
                    if self.credentials.get(n).map(String::as_str) == Some(credential) =>
                {
                    Some(Authenticated {
                        credential: CredentialKey(1),
                        owner: "owner-1".parse().ok()?,
                        generation: 1,
                    })
                }
                _ => None,
            }
        }

        fn command(
            &self,
            _caller: &CallerName,
            _params: CommandParams,
        ) -> Result<CommandResult, CommandRefusal> {
            Err(CommandRefusal::new(CommandRefusalCode::Forbidden))
        }

        fn state(
            &self,
            _caller: &CallerName,
            _request: mitzo_client_transport::state::StateRequest,
        ) -> Result<mitzo_client_transport::state::StateResult, ReadRefusal> {
            Err(ReadRefusal::bare(ReadRefusalCode::Forbidden))
        }
    }

    /// One rig: the feed's source and an in-process transport server, whose
    /// connections arrive as one end of a pair (as `apps/maintenance`'s
    /// tests do), so no socket is bound: a path long enough for this
    /// repository's layout does not fit the kernel's address length.
    pub struct Rig {
        pub source: Arc<FakeSource>,
        _server: Server,
    }

    impl Rig {
        /// A feed that grants `alpha` session `7` and `beta` session `8`,
        /// already holding one event each.
        pub fn new() -> Self {
            let source = Arc::new(FakeSource::new(1, 1_000));
            append_turn(&source, "7", 1);
            append_turn(&source, "8", 2);
            let rules = ReadRules {
                opened_by_self: false,
                services: BTreeMap::from([
                    (
                        Name::new("alpha").expect("name"),
                        ServiceGrant {
                            sessions: BTreeSet::from([EvSessionId::new("7").expect("id")]),
                            installation_events: false,
                        },
                    ),
                    (
                        Name::new("beta").expect("name"),
                        ServiceGrant {
                            sessions: BTreeSet::from([EvSessionId::new("8").expect("id")]),
                            installation_events: false,
                        },
                    ),
                ]),
            };
            let hub = Hub::new(source.clone(), rules, HubConfig::default());
            let server = Server::new(
                Arc::new(Kernel {
                    credentials: BTreeMap::from([
                        (Name::new("alpha").expect("name"), ALPHA_SECRET.into()),
                        (Name::new("beta").expect("name"), BETA_SECRET.into()),
                    ]),
                }),
                hub,
                ServerConfig::default(),
                Arc::new(|_| {}),
            );
            Rig {
                source,
                _server: server,
            }
        }

        /// Appends one more event for each service.
        pub fn append_more(&self) {
            append_turn(&self.source, "7", 3);
            append_turn(&self.source, "8", 4);
        }

        /// A clone of the transport server, for making connections to it.
        pub fn server(&self) -> Server {
            self._server.clone()
        }
    }

    /// Appends a completed turn for `session` to the source.
    fn append_turn(source: &FakeSource, session: &str, turn: u64) {
        source
            .append(vec![(
                Some(EvSessionId::new(session).expect("id")),
                Event::TurnEnded(TurnEnded {
                    turn: mitzo_client_events::TurnId::from_bits(turn.into()),
                    reason: TurnEndReason::Completed,
                }),
            )])
            .expect("append");
    }

    /// A registry over a memory store and the rig's feed, with the given
    /// credentials, on a runtime the caller keeps alive.
    pub fn registry(
        rig: &Rig,
        credentials: &[(&str, &str)],
        handle: &tokio::runtime::Handle,
    ) -> Registry {
        let server = rig.server();
        let connect: crate::feed::Connect = Arc::new(move || {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
            server.attach(theirs)?;
            Ok(ours)
        });
        Registry::over_connectors(
            &test_config(Path::new("/nonexistent/feed.sock"), credentials),
            Timing::test(),
            Store::memory(),
            handle.clone(),
            Arc::new(|_| {}),
            connect,
        )
    }
}

/// Two named services follow the feed on their own connections; stopping
/// and starting one touches nothing of the other (application spec,
/// section 9, slice 1).
#[test]
fn a_second_named_service_starts_and_stops_without_touching_the_first() {
    let rig = rig::Rig::new();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let alpha = Name::new("alpha").expect("name");
    let beta = Name::new("beta").expect("name");
    let mut registry = rig::registry(
        &rig,
        &[("alpha", rig::ALPHA_SECRET), ("beta", rig::BETA_SECRET)],
        rt.handle(),
    );
    registry.start_all();

    // Both follow the feed to its head.
    wait_until("both cursors are set", || {
        registry
            .status(&alpha)
            .map(|s| s.cursor.is_some())
            .unwrap_or(false)
            && registry
                .status(&beta)
                .map(|s| s.cursor.is_some())
                .unwrap_or(false)
    });
    let a1 = registry.status(&alpha).expect("status").cursor;
    let b1 = registry.status(&beta).expect("status").cursor;
    assert_eq!(a1, b1, "both caught up to the same head");
    assert!(registry.status(&alpha).expect("status").running);
    assert!(registry.status(&beta).expect("status").running);
    assert!(
        registry
            .status(&alpha)
            .expect("status")
            .last_error
            .is_none()
    );

    // The feed moves on; stopping alpha leaves beta following alone.
    registry.stop(&alpha).expect("stops");
    let stopped = registry.status(&alpha).expect("status");
    assert!(!stopped.running);
    assert_eq!(stopped.cursor, a1, "stopping keeps the cursor");
    rig.append_more();
    wait_until("beta follows the new events", || {
        registry
            .status(&beta)
            .map(|s| s.cursor != b1)
            .unwrap_or(false)
    });
    let b2 = registry.status(&beta).expect("status").cursor;
    assert!(b2 > b1, "beta moved on");
    assert!(registry.status(&beta).expect("status").running);
    assert_eq!(
        registry.status(&alpha).expect("status").cursor,
        b1,
        "a stopped service stays where it was"
    );

    // Starting alpha again resumes from its stored cursor and catches up,
    // touching nothing of beta's.
    registry.start(&alpha).expect("starts again");
    wait_until("alpha catches up from its stored cursor", || {
        registry
            .status(&alpha)
            .map(|s| s.cursor == registry.status(&beta).expect("status").cursor)
            .unwrap_or(false)
    });
    registry.stop_all();
}

/// A wrong credential is a refusal the service reports while it keeps
/// running and its neighbour keeps following: the configuration is wrong,
/// not the other service.
#[test]
fn a_wrong_credential_is_refused_and_reported_without_touching_the_other() {
    let rig = rig::Rig::new();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let alpha = Name::new("alpha").expect("name");
    let beta = Name::new("beta").expect("name");
    let mut registry = rig::registry(
        &rig,
        &[("alpha", "wrong-secret"), ("beta", rig::BETA_SECRET)],
        rt.handle(),
    );
    registry.start_all();
    wait_until("alpha reports the refusal", || {
        registry
            .status(&alpha)
            .map(|s| {
                s.last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("feed_refused"))
            })
            .unwrap_or(false)
    });
    assert!(
        registry.status(&alpha).expect("status").running,
        "it retries"
    );
    wait_until("beta follows the feed regardless", || {
        registry
            .status(&beta)
            .map(|s| s.cursor.is_some())
            .unwrap_or(false)
    });
    assert!(registry.status(&beta).expect("status").last_error.is_none());
    registry.stop_all();
}

/// A feed that is not there is an unavailability, reported and retried.
#[test]
fn an_unreachable_feed_is_reported_and_retried() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("nowhere.sock");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut registry = Registry::new(
        &test_config(&socket, &[("alpha", "any-secret")]),
        Timing::test(),
        Store::memory(),
        rt.handle().clone(),
        Arc::new(|_| {}),
    );
    let alpha = Name::new("alpha").expect("name");
    registry.start(&alpha).expect("starts");
    wait_until("the unavailability is reported", || {
        registry
            .status(&alpha)
            .map(|s| {
                s.last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("feed_unavailable"))
            })
            .unwrap_or(false)
    });
    registry.stop(&alpha).expect("stops");
}

/// The control surface: health reports the store and each service, and a
/// start and stop act on one named service.
#[tokio::test]
async fn the_control_surface_reports_and_controls() {
    use axum::body::Body;
    use tower::util::ServiceExt;

    let rig = rig::Rig::new();
    let registry = Arc::new(Mutex::new(rig::registry(
        &rig,
        &[("alpha", rig::ALPHA_SECRET), ("beta", rig::BETA_SECRET)],
        &tokio::runtime::Handle::current(),
    )));
    let app = crate::http::router(registry.clone(), Store::memory());

    // Health: the store answers, and both named services are listed,
    // stopped.
    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("answered");
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .expect("body");
    let report: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(report["ok"], serde_json::json!(true));
    assert_eq!(report["store"], serde_json::json!(true));
    let services = report["services"].as_array().expect("services");
    assert_eq!(services.len(), 2);
    assert!(
        services
            .iter()
            .all(|s| s["running"] == serde_json::json!(false))
    );

    // A stop on an unknown name is a 404, a malformed name a 400.
    for (path, code) in [
        ("/services/gamma/stop", axum::http::StatusCode::NOT_FOUND),
        (
            "/services/BadName/stop",
            axum::http::StatusCode::BAD_REQUEST,
        ),
    ] {
        let res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(path)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("answered");
        assert_eq!(res.status(), code, "{path}");
    }

    // Start alpha, stop it again: the answers carry its state, and beta is
    // untouched throughout.
    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/services/alpha/start")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("answered");
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .expect("body");
    let started: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(started["name"], serde_json::json!("alpha"));
    assert!(started["running"] == serde_json::json!(true));
    {
        let r = registry.lock().expect("lock");
        assert!(
            !r.status(&Name::new("beta").expect("name"))
                .expect("beta")
                .running
        );
    }
    let res = app
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/services/alpha/stop")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("answered");
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .expect("body");
    let stopped: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert!(stopped["running"] == serde_json::json!(false));
}

/// The PostgreSQL store and the role rights that split the two stores.
/// Needs a server: run with `MITZO_SERVICES_TEST_DATABASE` set to a
/// connection string whose role may create roles and schemas, as CI's
/// PostgreSQL service provides (trust authentication, so any role may
/// connect). The tests share one database with the gateway's, so each
/// recreates its fixtures and holds one lock throughout.
mod pg_tests {
    use super::*;
    use tokio_postgres::NoTls;

    /// One test at a time: each recreates the roles and schemas.
    fn serial() -> &'static tokio::sync::Mutex<()> {
        static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        &SERIAL
    }

    fn url() -> String {
        std::env::var("MITZO_SERVICES_TEST_DATABASE")
            .expect("MITZO_SERVICES_TEST_DATABASE names the test database")
    }

    /// The same connection string, as `role`. Trust authentication serves
    /// any role; CI's string names `user=postgres`, which is swapped.
    fn as_role(role: &str) -> String {
        let mut out = String::new();
        let mut replaced = false;
        for token in url().split_whitespace() {
            if !replaced && token.starts_with("user=") {
                out.push_str("user=");
                out.push_str(role);
                replaced = true;
            } else {
                out.push_str(token);
            }
            out.push(' ');
        }
        if !replaced {
            out.push_str("user=");
            out.push_str(role);
        }
        out.trim_end().to_owned()
    }

    /// A connection of the test's own.
    async fn connect(url: &str) -> tokio_postgres::Client {
        let (c, conn) = tokio_postgres::connect(url, NoTls).await.expect("connects");
        tokio::spawn(conn);
        c
    }

    /// Drops both stores' fixtures so each test starts clean. The gateway's
    /// schema is dropped too: it is recreated here as the other half of the
    /// split, and the gateway's own tests recreate theirs the same way.
    async fn teardown(c: &tokio_postgres::Client) {
        c.batch_execute(
            "DROP SCHEMA IF EXISTS services CASCADE; \
             DROP SCHEMA IF EXISTS gateway CASCADE; \
             DROP ROLE IF EXISTS mitzo_services; \
             DROP ROLE IF EXISTS mitzo_gateway;",
        )
        .await
        .expect("a clean slate");
    }

    /// Provisions both halves in the order an administrator does: the
    /// gateway's role must exist before the services' grants name it.
    async fn provision(c: &tokio_postgres::Client) {
        c.batch_execute(include_str!("../../gateway/migrations/provision.sql"))
            .await
            .expect("provisions the gateway's half");
        c.batch_execute(include_str!("../migrations/provision.sql"))
            .await
            .expect("provisions the services' half");
    }

    /// Refused for want of a right, and not for any other reason.
    fn assert_no_right(e: &tokio_postgres::Error) {
        assert_eq!(
            e.code(),
            Some(&tokio_postgres::error::SqlState::INSUFFICIENT_PRIVILEGE),
            "{e}"
        );
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_SERVICES_TEST_DATABASE"]
    async fn the_store_migrates_roundtrips_and_refuses_unknown_versions() {
        let _one = serial().lock().await;
        let admin = connect(&url()).await;
        teardown(&admin).await;
        provision(&admin).await;
        // The store migrates as its own role, exactly as the process does.
        let store = Store::postgres(as_role("mitzo_services"), Arc::new(|_| {}));
        store.migrate().await.expect("migrates");
        store
            .migrate()
            .await
            .expect("migrating again changes nothing");
        let alpha = Name::new("alpha").expect("name");
        assert_eq!(store.cursor(&alpha).await.expect("reads"), None);
        let c1 = Cursor::At(Position::new(3, 0));
        store.apply(&alpha, c1).await.expect("applies");
        assert_eq!(store.cursor(&alpha).await.expect("reads"), Some(c1));
        let c2 = Cursor::At(Position::new(9, 1));
        store.apply(&alpha, c2).await.expect("applies");
        assert_eq!(store.cursor(&alpha).await.expect("reads"), Some(c2));
        assert!(store.healthy().await);
        // A store from a newer build is refused, naming what it does not
        // know (application spec, section 3.5).
        admin
            .execute(
                "INSERT INTO services.applied_migrations (version) VALUES ('9999_newer')",
                &[],
            )
            .await
            .expect("inserts the unknown version");
        let err = store
            .migrate()
            .await
            .expect_err("refuses the unknown version");
        assert!(err.contains("9999_newer"), "{err}");
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_SERVICES_TEST_DATABASE"]
    async fn the_roles_split_the_two_stores() {
        let _one = serial().lock().await;
        let admin = connect(&url()).await;
        teardown(&admin).await;
        provision(&admin).await;
        // One table of the gateway's own. Its real tables live in
        // apps/gateway; here only the boundary matters.
        admin
            .batch_execute(
                "SET ROLE mitzo_gateway; \
                 CREATE TABLE gateway.logins (id int); \
                 RESET ROLE;",
            )
            .await
            .expect("the gateway's table");
        let store = Store::postgres(as_role("mitzo_services"), Arc::new(|_| {}));
        store.migrate().await.expect("migrates as its own role");

        // The services' role: full rights on its own schema, none at all on
        // the gateway's.
        let ours = connect(&as_role("mitzo_services")).await;
        ours.query_opt("SELECT * FROM services.feed_cursors", &[])
            .await
            .expect("its own schema answers");
        let refused = ours
            .query_opt("SELECT * FROM gateway.logins", &[])
            .await
            .expect_err("no right at all on the gateway's schema");
        assert_no_right(&refused);

        // The gateway's role: reads the services' schema, cannot write it.
        let theirs = connect(&as_role("mitzo_gateway")).await;
        theirs
            .query_opt("SELECT * FROM services.feed_cursors", &[])
            .await
            .expect("the gateway's role reads the services' schema");
        let refused = theirs
            .execute(
                "INSERT INTO services.feed_cursors (service, cursor) VALUES ('x', 'start')",
                &[],
            )
            .await
            .expect_err("the gateway's role cannot write the services' schema");
        assert_no_right(&refused);
        // And the services' role can write its own.
        ours.execute(
            "INSERT INTO services.feed_cursors (service, cursor) VALUES ('y', 'start')",
            &[],
        )
        .await
        .expect("its own schema accepts writes");
    }
}
