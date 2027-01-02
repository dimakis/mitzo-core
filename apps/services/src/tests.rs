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
//! CI runs them on every build; the
//! gateway's PostgreSQL tests share that server, and run before them.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mitzo_client_events::event::{Event, TurnEndReason, TurnEnded};
use mitzo_client_events::fake::FakeSource;
use mitzo_client_events::{
    Cursor, Digest, EventSource, Hub, HubConfig, LoggedEvent, Name, Position, ReadRules,
    ServiceGrant, SessionId as EvSessionId,
};
use mitzo_client_transport::wire::{
    CallerName, CommandParams, CommandRefusal, CommandRefusalCode, CommandResult, ReadRefusal,
    ReadRefusalCode,
};
use mitzo_client_transport::{Authenticated, CredentialKey, Server, ServerConfig, Service};

use crate::channel::Channel;
use crate::config::{self, Config};
use crate::feed::News;
use crate::service::{Registry, Timing};
use crate::store::Store;

mod attempts;
mod channel;
mod check;
mod deliver;
mod gws;
mod inbox;
mod knowledge;
mod provider;
mod pull_requests;
mod web;

/// A connection that no test here needs.
fn nowhere() -> crate::feed::Connect {
    Arc::new(|| Err(std::io::ErrorKind::NotFound.into()))
}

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
        database: tokio_postgres::Config::new(),
        feed_socket: socket.to_path_buf(),
        services: services
            .iter()
            .map(|(n, c)| (Name::new(*n).expect("name"), (*c).to_owned()))
            .collect(),
        provider: None,
        knowledge: None,
        gateway: None,
    }
}

/// A configuration file that sets up every tool, over files in `dir`. Its
/// knowledge is at `knowledge`.
fn whole_config(dir: &Path, knowledge: &crate::knowledge::Source) -> serde_json::Value {
    let secret = secret_file(dir, "credential", "secret\n");
    let setting = dir.join("web.json");
    std::fs::write(&setting, r#"{"pages": "any"}"#).expect("write");
    let gws = secret_file(dir, "gws", "");
    std::fs::set_permissions(&gws, std::fs::Permissions::from_mode(0o700)).expect("mode");
    serde_json::json!({
        "listen": "127.0.0.1:8444",
        "database": "host=/run/postgresql dbname=mitzo user=mitzo_services",
        "feed_socket": dir.join("feed.sock"),
        "services": [],
        "provider": {
            "kernel_socket": dir.join("kernel.sock"),
            "credential_file": secret,
            "work_items": {"url": "http://127.0.0.1:1/work-items", "credential_file": secret},
            "web": {
                "credential_file": secret,
                "setting_file": setting,
                "search": {"brave_key_file": secret, "tavily_key_file": secret},
            },
            "gws": {"credential_file": secret, "program": gws},
        },
        "knowledge": {"publications": knowledge.publications, "tree": knowledge.tree},
    })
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

/// The provider is configured on its own, under its own name, and its
/// credential is not shown.
#[test]
fn a_provider_is_configured_with_the_kernels_socket_and_its_credential() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = secret_file(dir.path(), "provider", "provider-secret");
    let load = |socket: &str, services: &[(&str, PathBuf)]| {
        let mut file: serde_json::Value =
            serde_json::from_str(&config_json(Path::new("/tmp/feed.sock"), services))
                .expect("JSON");
        file["provider"] = serde_json::json!({"kernel_socket": socket, "credential_file": secret});
        load_config(dir.path(), &file.to_string())
    };
    let cfg = load("/tmp/kernel.sock", &[]).expect("loads");
    let provider = cfg.provider.as_ref().expect("configured");
    assert_eq!(provider.kernel_socket, Path::new("/tmp/kernel.sock"));
    assert_eq!(provider.credential, "provider-secret");
    assert!(!format!("{cfg:?}").contains("provider-secret"));

    let err = load("kernel.sock", &[]).expect_err("a relative path");
    assert!(err.contains("absolute"), "{err}");
    let err = load("/tmp/kernel.sock", &[("mitzo", secret.clone())]).expect_err("its name");
    assert!(err.contains("a tool provider's name"), "{err}");
}

/// The work-item service is named by a loopback URL with a credential of its
/// own. There is no way to name its store.
#[test]
fn the_work_item_service_is_configured_by_its_address_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = secret_file(dir.path(), "provider", "provider-secret");
    let own = secret_file(dir.path(), "work", "work-secret");
    let load = |work_items: serde_json::Value| {
        let mut file: serde_json::Value =
            serde_json::from_str(&config_json(Path::new("/tmp/feed.sock"), &[])).expect("JSON");
        file["provider"] = serde_json::json!({
            "kernel_socket": "/tmp/kernel.sock", "credential_file": secret,
            "work_items": work_items,
        });
        load_config(dir.path(), &file.to_string())
    };
    let url = "http://127.0.0.1:3103/work-items";
    let cfg = load(serde_json::json!({"url": url, "credential_file": own})).expect("loads");
    let shown = format!("{cfg:?}");
    assert!(shown.contains("127.0.0.1:3103"), "{shown}");
    assert!(!shown.contains("work-secret"), "{shown}");

    for (work_items, why) in [
        (serde_json::json!({"url": url}), "credential_file"),
        (
            serde_json::json!({"url": "/tmp/work.db", "credential_file": own}),
            "http://",
        ),
        (
            serde_json::json!({"url": url, "credential_file": own, "store": "/tmp/work.db"}),
            "unknown field `store`",
        ),
    ] {
        let err = load(work_items).expect_err("refused");
        assert!(err.contains(why), "{err}");
    }
}

/// The web provider has a credential of its own and the name of its own
/// service, and the owner's setting is named by an absolute path.
#[test]
fn the_web_is_configured_with_its_own_credential_and_setting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = secret_file(dir.path(), "provider", "provider-secret");
    let own = secret_file(dir.path(), "web", "web-secret");
    let load = |web: serde_json::Value, services: &[(&str, PathBuf)]| {
        let mut file: serde_json::Value =
            serde_json::from_str(&config_json(Path::new("/tmp/feed.sock"), services))
                .expect("JSON");
        file["provider"] = serde_json::json!({
            "kernel_socket": "/tmp/kernel.sock", "credential_file": secret, "web": web,
        });
        load_config(dir.path(), &file.to_string())
    };
    let web = |setting: &str| serde_json::json!({"credential_file": own, "setting_file": setting});
    let cfg = load(web("/tmp/web.json"), &[]).expect("loads");
    let shown = format!("{cfg:?}");
    assert!(shown.contains("/tmp/web.json"), "{shown}");
    assert!(!shown.contains("web-secret"), "{shown}");
    load(serde_json::json!({"credential_file": own}), &[]).expect("no setting is needed");

    // A key for searches need not be there yet. Only its place is shown.
    let searching = |search: serde_json::Value| {
        load(
            serde_json::json!({"credential_file": own, "search": search}),
            &[],
        )
    };
    let key = secret_file(dir.path(), "brave", "brave-secret");
    let cfg = searching(serde_json::json!({
        "brave_key_file": key, "tavily_key_file": "/nonexistent/tavily",
    }));
    let shown = format!("{:?}", cfg.expect("loads"));
    assert!(shown.contains("/nonexistent/tavily"), "{shown}");
    assert!(!shown.contains("brave-secret"), "{shown}");
    for (bad, why) in [
        (
            serde_json::json!({"tavily_key_file": "tavily"}),
            "an absolute path",
        ),
        (
            serde_json::json!({"google_key_file": "/a"}),
            "unknown field",
        ),
        (serde_json::json!({"brave_key": "x"}), "unknown field"),
    ] {
        let err = searching(bad).expect_err("refused");
        assert!(err.contains(why), "{err}");
    }

    let err = load(web("web.json"), &[]).expect_err("a relative path");
    assert!(
        err.contains("setting_file must be an absolute path"),
        "{err}"
    );
    let err = load(web("/tmp/web.json"), &[("web", own.clone())]).expect_err("its name");
    assert!(err.contains("a tool provider's name"), "{err}");
}

/// The Google provider has a credential of its own and the name of its own
/// service. The program is named by an absolute path, and there is no field for
/// a Google credential.
#[test]
fn gws_is_configured_with_its_own_credential_and_program() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = secret_file(dir.path(), "provider", "provider-secret");
    let own = secret_file(dir.path(), "gws", "gws-secret");
    let load = |gws: serde_json::Value, services: &[(&str, PathBuf)]| {
        let mut file: serde_json::Value =
            serde_json::from_str(&config_json(Path::new("/tmp/feed.sock"), services))
                .expect("JSON");
        file["provider"] = serde_json::json!({
            "kernel_socket": "/tmp/kernel.sock", "credential_file": secret, "gws": gws,
        });
        load_config(dir.path(), &file.to_string())
    };
    let gws = |program: &str| serde_json::json!({"credential_file": own, "program": program});
    let cfg = load(gws("/opt/gws"), &[]).expect("loads");
    let shown = format!("{cfg:?}");
    assert!(shown.contains("/opt/gws"), "{shown}");
    assert!(!shown.contains("gws-secret"), "{shown}");

    let err = load(gws("gws"), &[]).expect_err("a relative path");
    assert!(err.contains("program must be an absolute path"), "{err}");
    let err = load(gws("/opt/gws"), &[("gws", own.clone())]).expect_err("its name");
    assert!(err.contains("a tool provider's name"), "{err}");
    let mut more = gws("/opt/gws");
    more["token"] = "x".into();
    let err = load(more, &[]).expect_err("no such field");
    assert!(err.contains("unknown field `token`"), "{err}");
}

/// The inbox's rows are sent with a credential of their own, which is not shown.
/// Without it nothing sends them.
#[test]
fn the_inbox_is_configured_with_its_own_credential() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = secret_file(dir.path(), "provider", "provider-secret");
    let own = secret_file(dir.path(), "inbox", "inbox-secret");
    let load = |more: serde_json::Value, services: &[(&str, PathBuf)]| {
        let mut file: serde_json::Value =
            serde_json::from_str(&config_json(Path::new("/tmp/feed.sock"), services))
                .expect("JSON");
        file["provider"] =
            serde_json::json!({"kernel_socket": "/tmp/kernel.sock", "credential_file": secret});
        if !more.is_null() {
            file["provider"]["inbox"] = more;
        }
        load_config(dir.path(), &file.to_string())
    };
    let inbox = |cfg: &Config| cfg.provider.as_ref().expect("configured").inbox.clone();
    let named = serde_json::json!({"credential_file": own});
    let cfg = load(named.clone(), &[]).expect("loads");
    assert_eq!(inbox(&cfg).as_deref(), Some("inbox-secret"));
    assert!(!format!("{cfg:?}").contains("inbox-secret"));
    let none = load(serde_json::Value::Null, &[("inbox", own.clone())]).expect("loads");
    assert_eq!(inbox(&none), None);

    let err = load(named, &[("inbox", own)]).expect_err("its name");
    assert!(err.contains("the inbox's"), "{err}");
    let err = load(serde_json::json!({"credential": "x"}), &[]).expect_err("no such field");
    assert!(err.contains("unknown field `credential`"), "{err}");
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

/// Only a regular file of a sane size, named by its own absolute path, is
/// read as a credential. A pipe is refused at once and not waited for.
#[test]
fn a_credential_that_is_not_a_plain_file_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let real = secret_file(dir.path(), "real", "secret");
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("link");
    let pipe = dir.path().join("pipe");
    let made = std::process::Command::new("mkfifo")
        .args(["-m", "600"])
        .arg(&pipe)
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    let folder = dir.path().join("folder");
    std::fs::create_dir(&folder).expect("folder");
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).expect("mode");
    let large = secret_file(dir.path(), "large", &"x".repeat(4097));
    for (path, why) in [
        (PathBuf::from("real"), "absolute"),
        (link, "symbolic link"),
        (pipe, "not a regular file"),
        (folder, "not a regular file"),
        (large, "more than 4096"),
    ] {
        let text = config_json(Path::new("/tmp/feed.sock"), &[("alpha", path.clone())]);
        let err = load_config(dir.path(), &text).expect_err("refused");
        assert!(err.contains(why), "{}: {err}", path.display());
    }
}

/// The database is this machine's, and the role is the services' own. What
/// is refused is refused before anything connects, and without showing the
/// connection string.
#[test]
fn a_database_elsewhere_or_as_another_role_is_refused() {
    use crate::store::local_database;
    for good in [
        "host=/run/postgresql dbname=mitzo user=mitzo_services",
        "host=127.0.0.1 port=5432 dbname=mitzo user=mitzo_services",
        "hostaddr=127.0.0.1 dbname=mitzo user=mitzo_services",
        "postgresql://mitzo_services@127.0.0.1:5432/mitzo",
    ] {
        local_database(good).unwrap_or_else(|e| panic!("{good}: {e}"));
    }
    for (bad, why) in [
        ("host=/run/postgresql user=postgres password=pw", "user="),
        ("host=/run/postgresql password=pw", "user="),
        ("host=192.0.2.1 user=mitzo_services password=pw", "loopback"),
        (
            "host=db.example user=mitzo_services password=pw",
            "loopback",
        ),
        ("host=localhost user=mitzo_services password=pw", "loopback"),
        (
            "host=127.0.0.1,192.0.2.1 user=mitzo_services password=pw",
            "loopback",
        ),
        (
            "host=127.0.0.1 hostaddr=192.0.2.1 user=mitzo_services password=pw",
            "loopback",
        ),
        ("user=mitzo_services password=pw", "loopback"),
        ("password=pw nonsense", "connection string"),
    ] {
        let err = local_database(bad).expect_err(bad);
        assert!(err.contains(why), "{bad}: {err}");
        assert!(!err.contains("pw"), "{err}");
    }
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
    use mitzo_client_transport::state::{
        PendingView, SessionStateName, SessionView, StateAnswer, StateRequest, StateResult,
    };
    use mitzo_client_transport::wire::Mode;

    pub const ALPHA_SECRET: &str = "alpha-secret";
    pub const BETA_SECRET: &str = "beta-secret";

    /// The kernel behind the feed: it authenticates each named service
    /// against the credential the test gave it, and refuses every command.
    struct Kernel {
        credentials: BTreeMap<Name, String>,
        states: Arc<Mutex<Option<States>>>,
    }

    /// The sessions' current states, and the cursor they are as of.
    type States = (Cursor, Vec<SessionView>);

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
            request: StateRequest,
        ) -> Result<StateResult, ReadRefusal> {
            assert_eq!(request, StateRequest::Sessions { live_only: false });
            let states = self.states.lock().expect("lock").clone();
            let (cursor, sessions) =
                states.ok_or_else(|| ReadRefusal::bare(ReadRefusalCode::ReadFailed))?;
            let answer = StateAnswer::Sessions(sessions);
            Ok(StateResult { cursor, answer })
        }
    }

    /// One rig: the feed's source and an in-process transport server, whose
    /// connections arrive as one end of a pair (as `apps/maintenance`'s
    /// tests do), so no socket is bound: a path long enough for this
    /// repository's layout does not fit the kernel's address length.
    pub struct Rig {
        source: Arc<FakeSource>,
        hub: Hub,
        states: Arc<Mutex<Option<States>>>,
        _server: Server,
    }

    impl Rig {
        /// A feed that grants `alpha` session `7` and `beta` session `8`,
        /// already holding one event each.
        pub fn new() -> Self {
            let rig = Self::empty();
            rig.source.append(turn_ended("7", 1)).expect("append");
            rig.source.append(turn_ended("8", 2)).expect("append");
            rig
        }

        /// The same feed over a log that holds nothing yet.
        pub fn empty() -> Self {
            let source = Arc::new(FakeSource::new(1, 1_000));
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
            let states = Arc::default();
            let server = Server::new(
                Arc::new(Kernel {
                    credentials: BTreeMap::from([
                        (Name::new("alpha").expect("name"), ALPHA_SECRET.into()),
                        (Name::new("beta").expect("name"), BETA_SECRET.into()),
                    ]),
                    states: Arc::clone(&states),
                }),
                hub.clone(),
                ServerConfig::default(),
                Arc::new(|_| {}),
            );
            Rig {
                source,
                hub,
                states,
                _server: server,
            }
        }

        /// Appends one more event for each service and publishes it to the
        /// live subscriptions, as the gateway does.
        pub fn append_more(&self) {
            for step in [turn_ended("7", 3), turn_ended("8", 4)] {
                self.source.commit(&self.hub, step).expect("commit");
            }
        }

        /// Ends one more turn of `alpha`'s session, and publishes it.
        pub fn alpha_event(&self, turn: u64) {
            self.source
                .commit(&self.hub, turn_ended("7", turn))
                .expect("commit");
        }

        /// The feed tells the current state of `alpha`'s session, as of the
        /// log's head, or cannot read it.
        pub fn tells_states(&self, can: bool) {
            let states = can.then(|| (self.source.head(), vec![quiet("7")]));
            *self.states.lock().expect("lock") = states;
        }

        /// The feed's source.
        pub fn source(&self) -> &FakeSource {
            &self.source
        }

        /// A clone of the transport server, for making connections to it.
        pub fn server(&self) -> Server {
            self._server.clone()
        }
    }

    /// An open session in which nothing runs.
    fn quiet(session: &str) -> SessionView {
        SessionView {
            session: session.parse().expect("id"),
            state: SessionStateName::Open,
            unavailable_reason: None,
            session_revision: 4,
            instance: 1,
            turn: None,
            steer_pending: false,
            policy_revision: 1,
            mode: Mode::Agent,
            budget: 100,
            spent: 0,
            powers: vec![],
            pending: PendingView::default(),
            outcome_unknown: false,
            awaiting_approval: false,
        }
    }

    /// One step: a completed turn of `session`.
    fn turn_ended(session: &str, turn: u64) -> Vec<(Option<EvSessionId>, Event)> {
        vec![(
            Some(EvSessionId::new(session).expect("id")),
            Event::TurnEnded(TurnEnded {
                turn: mitzo_client_events::TurnId::from_bits(turn.into()),
                reason: TurnEndReason::Completed,
            }),
        )]
    }

    /// Makes each session's connection to the rig's feed, and counts them in
    /// `opened`.
    pub fn connector(rig: &Rig, opened: Arc<AtomicUsize>) -> crate::feed::Connect {
        let server = rig.server();
        Arc::new(move || {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
            server.attach(theirs)?;
            opened.fetch_add(1, Ordering::SeqCst);
            Ok(ours)
        })
    }

    /// A registry over a memory store and the rig's feed, with the given
    /// credentials, on a runtime the caller keeps alive.
    pub fn registry(
        rig: &Rig,
        credentials: &[(&str, &str)],
        handle: &tokio::runtime::Handle,
    ) -> Registry {
        Registry::over_connectors(
            &test_config(Path::new("/nonexistent/feed.sock"), credentials),
            Timing::test(),
            Store::memory(),
            handle.clone(),
            Arc::new(|_| {}),
            connector(rig, Arc::new(AtomicUsize::new(0))),
            nowhere(),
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
    let registry = rig::registry(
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
    let registry = rig::registry(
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
    let registry = Registry::new(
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
    let registry = Arc::new(rig::registry(
        &rig,
        &[("alpha", rig::ALPHA_SECRET), ("beta", rig::BETA_SECRET)],
        &tokio::runtime::Handle::current(),
    ));
    let app = crate::http::router(registry.clone(), Store::memory(), Channel::new());

    // Health: the store answers, and both named services are listed,
    // stopped.
    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .header("host", "127.0.0.1:8444")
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
                    .header("host", "127.0.0.1:8444")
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
                .header("host", "127.0.0.1:8444")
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
    assert!(
        !registry
            .status(&Name::new("beta").expect("name"))
            .expect("beta")
            .running
    );
    let res = app
        .oneshot(
            axum::http::Request::builder()
                .header("host", "127.0.0.1:8444")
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

/// One service, `alpha`, over `connect` and `store`.
fn alpha_over(
    timing: Timing,
    store: Store,
    handle: &tokio::runtime::Handle,
    connect: crate::feed::Connect,
) -> (Name, Registry) {
    let registry = Registry::over_connectors(
        &test_config(
            Path::new("/nonexistent/feed.sock"),
            &[("alpha", rig::ALPHA_SECRET)],
        ),
        timing,
        store,
        handle.clone(),
        Arc::new(|_| {}),
        connect,
        nowhere(),
    );
    (Name::new("alpha").expect("name"), registry)
}

/// A quiet feed is not a failed one: a live subscription outlasts
/// `call_timeout` on the same connection, reports no error, and still
/// delivers what comes next.
#[test]
fn a_quiet_live_subscription_outlasts_the_call_timeout() {
    let rig = rig::Rig::new();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let opened = Arc::new(AtomicUsize::new(0));
    let timing = Timing {
        call_timeout: Duration::from_millis(200),
        ..Timing::test()
    };
    let connect = rig::connector(&rig, Arc::clone(&opened));
    let (alpha, registry) = alpha_over(timing, Store::memory(), rt.handle(), connect);
    registry.start(&alpha).expect("starts");
    let cursor = || registry.status(&alpha).expect("status").cursor;
    wait_until("alpha is caught up", || cursor().is_some());
    let caught_up = cursor();

    std::thread::sleep(timing.call_timeout * 4);
    assert_eq!(registry.status(&alpha).expect("status").last_error, None);
    rig.append_more();
    wait_until("alpha follows the next event", || cursor() > caught_up);
    assert_eq!(
        opened.load(Ordering::SeqCst),
        1,
        "one connection throughout"
    );
    registry.stop_all();
}

/// A feed that connects but never answers: each call ends at
/// `call_timeout` and is reported, and a stop does not wait for it.
#[test]
fn a_silent_feed_is_bounded_and_a_stop_does_not_wait_for_it() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    // The far ends are kept open, and nothing reads or writes them.
    let held = Arc::new(Mutex::new(Vec::new()));
    let silent = |held: Arc<Mutex<Vec<_>>>| -> crate::feed::Connect {
        Arc::new(move || {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
            held.lock().expect("lock").push(theirs);
            Ok(ours)
        })
    };

    let quick = Timing {
        call_timeout: Duration::from_millis(50),
        ..Timing::test()
    };
    let connect = silent(Arc::clone(&held));
    let (alpha, registry) = alpha_over(quick, Store::memory(), rt.handle(), connect);
    registry.start(&alpha).expect("starts");
    wait_until("the silence is reported", || {
        registry
            .status(&alpha)
            .expect("status")
            .last_error
            .is_some_and(|e| e.contains("feed_unavailable"))
    });
    registry.stop(&alpha).expect("stops");

    let patient = Timing {
        call_timeout: Duration::from_secs(60),
        ..Timing::test()
    };
    held.lock().expect("lock").clear();
    let connect = silent(Arc::clone(&held));
    let (alpha, registry) = alpha_over(patient, Store::memory(), rt.handle(), connect);
    registry.start(&alpha).expect("starts");
    wait_until("the call is waiting", || {
        !held.lock().expect("lock").is_empty()
    });
    let asked = Instant::now();
    registry.stop(&alpha).expect("stops");
    assert!(asked.elapsed() < Duration::from_secs(5), "a stop cuts it");
    assert!(!registry.status(&alpha).expect("status").running);
}

/// A stored cursor that cannot be read is a failure to report and retry. It
/// never starts the service over, which would move the cursor back.
#[test]
fn an_unreadable_stored_cursor_is_reported_and_kept() {
    let rig = rig::Rig::new();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let rows = Arc::new(crate::store::MemoryStore::default());
    let stored = |v: &str| {
        rows.rows
            .lock()
            .expect("lock")
            .insert("alpha".into(), v.into())
    };
    stored("not a cursor");
    let opened = Arc::new(AtomicUsize::new(0));
    let (alpha, registry) = alpha_over(
        Timing::test(),
        Store::Memory(Arc::clone(&rows)),
        rt.handle(),
        rig::connector(&rig, Arc::clone(&opened)),
    );
    registry.start(&alpha).expect("starts");
    wait_until("the unreadable cursor is reported", || {
        registry
            .status(&alpha)
            .expect("status")
            .last_error
            .is_some_and(|e| e.contains("store_unavailable"))
    });
    assert_eq!(registry.status(&alpha).expect("status").cursor, None);
    assert_eq!(opened.load(Ordering::SeqCst), 0, "the feed is not read");

    // Once it can be read, the service goes on by itself. The row is still
    // the one that was there.
    assert_eq!(stored("start").as_deref(), Some("not a cursor"));
    wait_until("alpha catches up", || {
        let s = registry.status(&alpha).expect("status");
        s.cursor.is_some() && s.last_error.is_none()
    });
    registry.stop_all();
}

/// A log rotated past a service's cursor took changes with it that no
/// later event repeats. The service is handed its sessions' current states
/// and goes on from the cursor they are as of. The same for one that never
/// read the beginning, whether it has no cursor or stopped while the log was
/// still empty: the feed answers both from the first event it has left.
/// While the states cannot be read, it says so and keeps its cursor.
#[test]
fn after_a_rotation_a_service_goes_on_from_the_current_states() {
    for stored in [Some("c1.1.0"), None, Some("start")] {
        let rig = rig::Rig::new();
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        let rows = Arc::new(crate::store::MemoryStore::default());
        let row = || rows.rows.lock().expect("lock").get("alpha").cloned();
        let before = stored.map(str::to_owned);
        if let Some(cursor) = &before {
            let mut rows = rows.rows.lock().expect("lock");
            rows.insert("alpha".to_owned(), cursor.clone());
        }
        // Alpha's session changes only in the part that is rotated away.
        rig.append_more();
        let digest = Digest::new(format!("sha256:{}", "a".repeat(64))).expect("digest");
        rig.source().rotate(digest);

        let follower = crate::feed::Follower::connected(
            Name::new("alpha").expect("name"),
            rig::ALPHA_SECRET.into(),
            Timing::test(),
            rig::connector(&rig, Arc::new(AtomicUsize::new(0))),
        );
        let store = Store::Memory(Arc::clone(&rows));
        let status = Mutex::new(crate::feed::Status::stopped());
        let stop = Arc::new(AtomicBool::new(false));
        // What it is handed: each session of the states, and each event.
        let news = Mutex::new(Vec::new());
        let on_news = |n: News<'_>| {
            let mut news = news.lock().expect("lock");
            match n {
                News::States(s) => news.extend(s.iter().map(|s| format!("is {}", s.session))),
                News::Events(e) => news.extend(e.iter().map(|e| e.event.type_name().to_owned())),
            }
        };
        let run =
            || crate::feed::run_session(&follower, &store, rt.handle(), &stop, &status, &on_news);

        rig.tells_states(false);
        let failed = run().expect_err("the states cannot be read");
        assert_eq!(failed.code(), "feed_unavailable", "{failed}");
        assert_eq!(row(), before, "the cursor has not moved");
        assert!(news.lock().expect("lock").is_empty());

        rig.tells_states(true);
        std::thread::scope(|scope| {
            // A failed wait must not leave the session running.
            struct Release<'a>(&'a AtomicBool);
            impl Drop for Release<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let _release = Release(&stop);
            let session = scope.spawn(run);
            let head = rig.source().head();
            wait_until("alpha goes on from the states", || {
                status.lock().expect("lock").cursor == Some(head)
            });
            rig.alpha_event(5);
            let head = rig.source().head();
            wait_until("the next event arrives", || row() == Some(head.to_string()));
            stop.store(true, Ordering::SeqCst);
            assert_eq!(session.join().expect("no panic"), Ok(head));
        });
        assert_eq!(*news.lock().expect("lock"), ["is 7", "turn.ended"]);
    }
}

/// An empty log has lost nothing: a service follows it from the start, and
/// its first event arrives live.
#[test]
fn an_empty_log_is_followed_from_the_start() {
    let rig = rig::Rig::empty();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let (alpha, registry) = alpha_over(
        Timing::test(),
        Store::memory(),
        rt.handle(),
        rig::connector(&rig, Arc::new(AtomicUsize::new(0))),
    );
    registry.start(&alpha).expect("starts");
    let status = || registry.status(&alpha).expect("status");
    wait_until("alpha is caught up", || {
        status().cursor == Some(Cursor::Start)
    });
    rig.alpha_event(1);
    wait_until("the first event arrives", || {
        status().cursor == Some(rig.source().head())
    });
    assert_eq!(status().last_error, None);
    registry.stop_all();
}

/// A service that takes its live events more slowly than they come is cut
/// off at its queue's bound, says so, and reads everything it missed from
/// its stored cursor.
#[test]
fn a_service_that_falls_behind_is_cut_off_and_catches_up() {
    let rig = rig::Rig::new();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let alpha = Name::new("alpha").expect("name");
    let timing = Timing {
        live_queue: 1,
        ..Timing::test()
    };
    let follower = crate::feed::Follower::connected(
        alpha,
        rig::ALPHA_SECRET.into(),
        timing,
        rig::connector(&rig, Arc::new(AtomicUsize::new(0))),
    );
    let store = Store::memory();
    let status = Mutex::new(crate::feed::Status::stopped());
    let stop = Arc::new(AtomicBool::new(false));
    let (stall, stalled) = (AtomicBool::new(false), AtomicBool::new(false));
    let seen = Mutex::new(BTreeSet::new());
    let on_news = |news: News<'_>| {
        let News::Events(events) = news else {
            panic!("the log was not rotated");
        };
        let mut seen = seen.lock().expect("lock");
        seen.extend(events.iter().map(|e| e.position));
        drop(seen);
        while stall.load(Ordering::SeqCst) {
            stalled.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let run = || crate::feed::run_session(&follower, &store, rt.handle(), &stop, &status, &on_news);
    let cursor = || status.lock().expect("lock").cursor;

    // A failed wait must not leave the session running: the scope joins it.
    struct Release<'a>(&'a AtomicBool, &'a AtomicBool);
    impl Drop for Release<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            self.1.store(false, Ordering::SeqCst);
        }
    }

    std::thread::scope(|scope| {
        let _release = Release(&stop, &stall);
        let session = scope.spawn(run);
        wait_until("alpha is caught up", || cursor().is_some());
        stall.store(true, Ordering::SeqCst);
        rig.alpha_event(3);
        wait_until("alpha is held", || stalled.load(Ordering::SeqCst));
        for turn in 4..54 {
            rig.alpha_event(turn);
            std::thread::sleep(Duration::from_millis(5));
        }
        stall.store(false, Ordering::SeqCst);
        let ended = session.join().expect("no panic");
        assert_eq!(ended, Err(crate::feed::FeedFailure::Behind));
    });

    // The next session starts from the stored cursor, as the supervisor's
    // does, and reads the rest.
    stop.store(false, Ordering::SeqCst);
    let head = rig.source().head();
    std::thread::scope(|scope| {
        let _release = Release(&stop, &stall);
        let session = scope.spawn(run);
        wait_until("alpha has caught up again", || cursor() == Some(head));
        stop.store(true, Ordering::SeqCst);
        assert_eq!(session.join().expect("no panic"), Ok(head));
    });
    let session = EvSessionId::new("7").expect("id");
    let all: BTreeSet<Position> = rig
        .source()
        .all()
        .into_iter()
        .filter(|e| e.session.as_ref() == Some(&session))
        .map(|e| e.position)
        .collect();
    assert_eq!(*seen.lock().expect("lock"), all, "every event was seen");
}

/// A named service that stops and starts again is running, and an unknown
/// one is named in the error.
#[test]
fn a_service_restarts_and_an_unknown_one_is_refused() {
    let rig = rig::Rig::new();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let connect = rig::connector(&rig, Arc::new(AtomicUsize::new(0)));
    let (alpha, registry) = alpha_over(Timing::test(), Store::memory(), rt.handle(), connect);
    for _ in 0..3 {
        registry.start(&alpha).expect("starts");
        registry.start(&alpha).expect("starting twice is a no-op");
        assert!(registry.status(&alpha).expect("status").running);
        registry.stop(&alpha).expect("stops");
        registry.stop(&alpha).expect("stopping twice is a no-op");
        assert!(!registry.status(&alpha).expect("status").running);
    }
    let gamma = Name::new("gamma").expect("name");
    let unknown = crate::service::ServiceError::Unknown(gamma.clone());
    assert_eq!(registry.start(&gamma), Err(unknown.clone()));
    assert_eq!(registry.stop(&gamma), Err(unknown));
}

/// A web page cannot use the control surface: a request with an `Origin`,
/// or one that does not name exactly one loopback host, is refused before
/// it reaches a handler.
#[tokio::test]
async fn the_control_surface_refuses_a_web_page() {
    use axum::http::StatusCode;
    use tower::util::ServiceExt;

    let rig = rig::Rig::new();
    let registry = Arc::new(rig::registry(
        &rig,
        &[("alpha", rig::ALPHA_SECRET)],
        &tokio::runtime::Handle::current(),
    ));
    let app = crate::http::router(Arc::clone(&registry), Store::memory(), Channel::new());
    let ask = async |method: &str, path: &str, headers: &[(&str, &str)]| {
        let mut request = axum::http::Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(axum::body::Body::empty()).expect("request");
        app.clone()
            .oneshot(request)
            .await
            .expect("answered")
            .status()
    };

    let local = ("host", "127.0.0.1:8444");
    for headers in [
        // A page's own request, and one from a sandboxed frame.
        &[local, ("origin", "https://example.com")][..],
        &[local, ("origin", "null")],
        &[local, ("origin", "http://127.0.0.1:8444")],
        // A name rebound to this address, and names that only look local.
        &[("host", "example.com:8444")],
        &[("host", "localhost.example.com")],
        &[("host", "127.0.0.1.example.com")],
        &[("host", "192.168.1.2:8444")],
        // No host, or two.
        &[],
        &[local, ("host", "example.com")],
    ] {
        for (method, path) in [("GET", "/health"), ("POST", "/services/alpha/start")] {
            let status = ask(method, path, headers).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {headers:?}");
        }
    }
    let alpha = Name::new("alpha").expect("name");
    assert!(!registry.status(&alpha).expect("status").running);

    for host in [
        "127.0.0.1:8444",
        "localhost:8444",
        "LocalHost",
        "[::1]:8444",
    ] {
        let status = ask("GET", "/health", &[("host", host)]).await;
        assert_eq!(status, StatusCode::OK, "{host}");
    }
}

/// Health answers 503, with the report, while the store does not answer.
#[tokio::test]
async fn health_is_unavailable_while_the_store_is() {
    use tower::util::ServiceExt;

    let rig = rig::Rig::new();
    let registry = Arc::new(rig::registry(
        &rig,
        &[("alpha", rig::ALPHA_SECRET)],
        &tokio::runtime::Handle::current(),
    ));
    let dir = tempfile::tempdir().expect("tempdir");
    let nowhere = format!("host={} user=mitzo_services", dir.path().display());
    let nowhere = crate::store::local_database(&nowhere).expect("a local database");
    let store = Store::postgres(nowhere, Arc::new(|_| {}));
    let app = crate::http::router(registry, store, Channel::new());
    let res = app
        .oneshot(
            axum::http::Request::builder()
                .header("host", "127.0.0.1:8444")
                .uri("/health")
                .body(axum::body::Body::empty())
                .expect("request"),
        )
        .await
        .expect("answered");
    assert_eq!(res.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .expect("body");
    let report: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(report["ok"], serde_json::json!(false));
    assert_eq!(report["services"][0]["name"], serde_json::json!("alpha"));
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

    /// The store the process has: as its own role, over the same server,
    /// by a literal address as the configuration requires.
    fn own_store() -> Store {
        let url = as_role("mitzo_services").replace("host=localhost", "host=127.0.0.1");
        let config = crate::store::local_database(&url).expect("a local database");
        Store::postgres(config, Arc::new(|_| {}))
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

    /// A migrated store on a clean database, and the test's own connection
    /// to it as the services' role.
    async fn fresh() -> (Store, tokio_postgres::Client) {
        let admin = connect(&url()).await;
        teardown(&admin).await;
        provision(&admin).await;
        let store = own_store();
        store.migrate().await.expect("migrates");
        (store, connect(&as_role("mitzo_services")).await)
    }

    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn each_operation_has_one_effect() {
        let _one = serial().lock().await;
        let (store, _) = fresh().await;
        provider::each_operation_has_one_effect(store).await;
    }

    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn a_call_outside_is_recorded_before_it_is_made() {
        let _one = serial().lock().await;
        let (store, _) = fresh().await;
        provider::work::a_call_outside_is_recorded_before_it_is_made(store).await;
    }

    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn a_long_handover_is_read_in_parts() {
        let _one = serial().lock().await;
        let (store, _) = fresh().await;
        provider::a_long_handover_is_read_in_parts(store).await;
    }

    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn a_read_of_knowledge_is_recorded() {
        let _one = serial().lock().await;
        let (store, _) = fresh().await;
        provider::a_read_of_knowledge_is_recorded(store).await;
    }

    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn the_tables_belong_to_the_first_credential() {
        let _one = serial().lock().await;
        let (store, _) = fresh().await;
        provider::the_tables_belong_to_the_first_credential(store).await;
    }

    /// A call whose transaction is still open when the kernel asks about it.
    /// The answer waits for the transaction, and is what became of it: the
    /// result if it was committed, never run if its process died first.
    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn an_answer_waits_for_a_call_that_is_still_open() {
        let _one = serial().lock().await;
        let (store, watch) = fresh().await;
        for (n, commits) in [(1, true), (2, false)] {
            let dying = connect(&as_role("mitzo_services")).await;
            dying
                .batch_execute(&format!(
                    "BEGIN; \
                     INSERT INTO services.tool_operations \
                     (op, session, tool, deadline, ok, content) \
                     VALUES ('g1.{n}', '1', 'handover_write', '1', true, 'done'); \
                     INSERT INTO services.handovers (session, revision, text) \
                     VALUES ('{n}', 1, 'kept');"
                ))
                .await
                .expect("an open call");
            let op = format!("g1.{n}").parse().expect("an operation");
            let asked = {
                let store = store.clone();
                tokio::spawn(async move { store.settle(op).await })
            };
            // It has reached the row and waits there.
            waits_for_a_lock(&watch, || !asked.is_finished()).await;
            if commits {
                dying.batch_execute("COMMIT").await.expect("commits");
            }
            drop(dying);
            let answer = asked.await.expect("ran").expect("the store answers");
            let answer = provider::answered(answer);
            assert_eq!(answer.ok, commits, "{answer:?}");
            let kept = watch
                .query(
                    "SELECT 1 FROM services.handovers WHERE session = $1",
                    &[&n.to_string()],
                )
                .await
                .expect("reads");
            assert_eq!(kept.len(), usize::from(commits));
        }
    }

    /// Rules that hold on a store of either kind, on PostgreSQL.
    macro_rules! rules {
        ($from:ident: $($rule:ident)+) => {
            $(#[tokio::test]
            #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
            async fn $rule() {
                let _one = serial().lock().await;
                let (store, _) = fresh().await;
                $from::$rule(store).await;
            })+
        };
    }

    rules! {
        inbox:
        a_key_has_one_row
        a_refused_hand_over_stores_nothing
        a_limit_counts_what_is_undelivered
        two_hand_overs_never_share_the_last_place
        a_cancel_is_answered_once
        a_cancel_and_a_hand_over_never_both_succeed
        a_removed_group_takes_nothing_more
    }

    rules! {
        attempts:
        an_attempt_has_three_moments
        a_refusal_ends_one_attempt
        a_lost_answer_repeats_the_same_command
        another_callers_command_settles_nothing
        a_stored_attempt_can_be_taken_back
        a_hand_over_looks_again
        a_row_waits_until_it_can_go
        a_withdrawn_turn_settles_when_the_session_moves
        a_withdrawn_steer_settles_when_its_turn_ends
        a_steer_that_was_not_taken_goes_as_a_turn
        a_rule_is_asked_before_every_attempt
        a_rotation_loses_nothing_and_repeats_nothing
        a_closed_session_refuses_what_waits
    }

    rules! {
        deliver:
        a_row_goes_once_wherever_the_process_dies
        a_row_with_a_time_goes_at_that_time
    }

    rules! {
        channel:
        a_session_follows_its_events
        every_state_replaces_what_was_known
        a_change_is_applied_once
        a_hand_over_needs_a_session_that_can_take_it
    }

    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn a_rule_that_fails_leaves_nothing_of_what_it_wrote() {
        let _one = serial().lock().await;
        let (store, _) = fresh().await;
        attempts::a_rule_that_fails_leaves_nothing_of_what_it_wrote(store).await;
    }

    /// A hand-over whose transaction is still open when its key is cancelled.
    /// The cancel waits for it, and then sees what became of it: a row to
    /// cancel if it was committed, and no row if its process died first. A
    /// services process started again finds the same.
    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn a_cancel_waits_for_a_hand_over_that_is_still_open() {
        use crate::inbox::{State, Withdrawn};
        let _one = serial().lock().await;
        let (store, watch) = fresh().await;
        let rooms = Name::new("rooms").expect("a name");
        let id = |s: &str| s.parse().expect("an ID");
        store
            .inbox_group(&rooms, &id("group"))
            .await
            .expect("the store answers");
        for (key, commits) in [("k1", true), ("k2", false)] {
            let dying = connect(&as_role("mitzo_services")).await;
            dying
                .batch_execute(&format!(
                    "BEGIN; \
                     LOCK TABLE services.inbox_rows IN SHARE ROW EXCLUSIVE MODE; \
                     INSERT INTO services.inbox_rows \
                     (id, creator, key, group_name, generation, session, text, may_steer, state) \
                     VALUES ('{key}', 'rooms', '{key}', 'group', 1, '7', 'hello', false, 'pending');"
                ))
                .await
                .expect("an open hand-over");
            let cancelling = {
                let (store, rooms, key) = (store.clone(), rooms.clone(), id(key));
                tokio::spawn(async move { store.inbox_cancel(&rooms, &key).await })
            };
            waits_for_a_lock(&watch, || !cancelling.is_finished()).await;
            if commits {
                dying.batch_execute("COMMIT").await.expect("commits");
            }
            drop(dying);
            let answer = cancelling.await.expect("ran").expect("the store answers");
            assert_eq!(answer, Withdrawn::Prevented);
            let again = own_store();
            let row = again.inbox_row(&rooms, &id(key)).await;
            let state = row.expect("the store answers").map(|r| r.state);
            assert_eq!(state, commits.then_some(State::Cancelled));
            let answer = again.inbox_cancel(&rooms, &id(key)).await;
            assert_eq!(answer, Ok(Withdrawn::Prevented));
        }
    }

    /// The gateway's role reads what a new chat is told of the owner's
    /// knowledge: one row, either a text or why there is none, and when that
    /// was last looked at.
    #[tokio::test]
    #[ignore = "needs MITZO_SERVICES_TEST_DATABASE"]
    async fn the_gateway_reads_what_a_new_chat_is_told() {
        use crate::knowledge::part::Part;
        let _one = serial().lock().await;
        let (store, ours) = fresh().await;
        let theirs = connect(&as_role("mitzo_gateway")).await;
        let part = |text: &str| {
            Ok(Part {
                revision: "r".into(),
                text: text.into(),
            })
        };
        for found in [
            Err("publication_broken"),
            part("one"),
            part("two"),
            Err("knowledge_not_configured"),
        ] {
            // The second time it is the same, and only looked at again.
            for _ in 0..2 {
                ours.batch_execute(
                    "UPDATE services.knowledge_part SET checked_at = now() - interval '1 hour'",
                )
                .await
                .expect("ages it");
                store.keep_part(&found).await.expect("kept");
                let row = theirs
                    .query_one(
                        "SELECT revision, text, failure, \
                         checked_at > now() - interval '1 minute' FROM services.knowledge_part",
                        &[],
                    )
                    .await
                    .expect("one row");
                let (text, code) = match &found {
                    Ok(p) => (Some((&*p.revision, &*p.text)), None),
                    Err(code) => (None, Some(*code)),
                };
                assert_eq!(row.get::<_, Option<&str>>(0), text.map(|t| t.0));
                assert_eq!(row.get::<_, Option<&str>>(1), text.map(|t| t.1));
                assert_eq!(row.get::<_, Option<&str>>(2), code);
                assert!(row.get::<_, bool>(3), "looked at just now");
            }
        }
    }

    /// Waits until a statement of the services' role waits for a lock, while
    /// `runs` holds.
    async fn waits_for_a_lock(watch: &tokio_postgres::Client, runs: impl Fn() -> bool) {
        let waiting = "SELECT count(*) FROM pg_stat_activity \
                       WHERE usename = 'mitzo_services' AND wait_event_type = 'Lock'";
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let row = watch.query_one(waiting, &[]).await.expect("counts");
            if row.get::<_, i64>(0) > 0 {
                return;
            }
            assert!(runs(), "answered while the lock was held");
            assert!(Instant::now() < deadline, "it never waited");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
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
        let store = own_store();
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
        // The refusal comes before any write: a table this build would
        // create is not created.
        admin
            .batch_execute("DROP TABLE services.feed_cursors")
            .await
            .expect("drops the table");
        let err = store
            .migrate()
            .await
            .expect_err("refuses the unknown version");
        assert!(err.contains("9999_newer"), "{err}");
        let row = admin
            .query_one("SELECT to_regclass('services.feed_cursors') IS NULL", &[])
            .await
            .expect("looks for the table");
        assert!(row.get::<_, bool>(0), "the refused migration wrote nothing");
    }

    /// A role that has gained a right beyond its own schema is refused
    /// before anything is read or migrated, and works again without it.
    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_SERVICES_TEST_DATABASE"]
    async fn a_role_with_more_than_its_schema_is_refused() {
        let _one = serial().lock().await;
        let admin = connect(&url()).await;
        teardown(&admin).await;
        provision(&admin).await;
        let store = own_store();
        for (gain, lose) in [
            (
                "ALTER ROLE mitzo_services SUPERUSER",
                "ALTER ROLE mitzo_services NOSUPERUSER",
            ),
            (
                "ALTER ROLE mitzo_services CREATEROLE",
                "ALTER ROLE mitzo_services NOCREATEROLE",
            ),
            (
                "GRANT mitzo_gateway TO mitzo_services",
                "REVOKE mitzo_gateway FROM mitzo_services",
            ),
        ] {
            admin.batch_execute(gain).await.expect(gain);
            let err = store.migrate().await.expect_err(gain);
            assert!(err.contains("must have no right"), "{gain}: {err}");
            assert!(!store.healthy().await, "{gain}");
            admin.batch_execute(lose).await.expect(lose);
        }
        let row = admin
            .query_one(
                "SELECT to_regclass('services.applied_migrations') IS NULL",
                &[],
            )
            .await
            .expect("looks for the table");
        assert!(row.get::<_, bool>(0), "nothing was migrated");
        store.migrate().await.expect("migrates without them");
    }

    /// A migration lock held elsewhere does not hold the start for ever.
    #[tokio::test]
    #[ignore = "needs PostgreSQL: set MITZO_SERVICES_TEST_DATABASE"]
    async fn a_held_migration_lock_is_reported_in_time() {
        let _one = serial().lock().await;
        let admin = connect(&url()).await;
        teardown(&admin).await;
        provision(&admin).await;
        admin
            .batch_execute("SELECT pg_advisory_lock(hashtext('mitzo-services'))")
            .await
            .expect("holds the lock");
        let store = own_store();
        let asked = Instant::now();
        let err = store
            .migrate_within(Duration::from_millis(500))
            .await
            .expect_err("the lock is held");
        assert!(err.contains("migration lock"), "{err}");
        assert!(asked.elapsed() < Duration::from_secs(5));
        admin
            .batch_execute("SELECT pg_advisory_unlock(hashtext('mitzo-services'))")
            .await
            .expect("lets it go");
        store.migrate().await.expect("migrates once it is free");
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
        let store = own_store();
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
