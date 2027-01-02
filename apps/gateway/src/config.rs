//! The gateway's configuration file, `gateway.json`:
//!
//! ```json
//! {
//!   "listen": "127.0.0.1:8443",
//!   "tls": { "cert": "/path/cert.pem", "key": "/path/key.pem" },
//!   "kernel_socket": "/path/to/kernel/data/kernel.sock",
//!   "kernel_credential_file": "/path/to/owner-credential",
//!   "database": "host=/path/to/socket-dir dbname=mitzo user=mitzo_gateway",
//!   "passphrase_hash": "pbkdf2-sha256$600000$...$...",
//!   "login_hours": 24,
//!   "client_dir": "/path/to/apps/client/dist"
//! }
//! ```
//!
//! - `client_dir` (optional) is the built client, served from the gateway's
//!   own origin.
//! - `tls` is required unless `listen` is a loopback address: the login
//!   cookie is `Secure`, and a phone reaches the gateway over the network.
//! - `kernel_credential_file` holds the owner credential printed by
//!   `mitzo-kerneld credential add owner`. It is the gateway's credential at
//!   the kernel, not a device's login, and must be readable by its owner
//!   only.
//! - `database` is a PostgreSQL connection string; the connection is not
//!   encrypted, so it names a local socket or loopback.
//! - `service_feed` (optional) starts the content-free session state feed
//!   for named services (see `service_feed`):
//!   `{"socket": "/abs/feed.sock", "services": [{"name": "maintenance",
//!   "credential_file": "/path", "sessions": ["7"]}]}`. Each credential file
//!   must be readable by its owner only.
//! - `services` (optional) is the channel to the services process (see
//!   `services`): `{"socket": "/abs/channel.sock", "credential_file":
//!   "/path", "confirm_ms": 2000}`. `services.json`'s `gateway` names the same
//!   socket and the same credential; the credential file must be readable by
//!   its owner only. `confirm_ms` (optional) is how long a stop waits for
//!   services to confirm its hold, up to 10000. Without `services`, nothing
//!   that is not the owner's is delivered, and a stop waits for nobody.
//! - `work_items` (optional) is the work-item service the owner's Work tab reads
//!   and edits through (see `work_items`):
//!   `{"url": "http://127.0.0.1:3100/PATH", "credential_file": "/path"}`. The
//!   service is on this machine, so `url` is plain HTTP on a loopback address;
//!   the credential file must be readable by its owner only. Without it, the
//!   Work tab says the service cannot be reached.
//! - `state_dir` (optional, recommended) is an absolute directory only its
//!   owner can open (`chmod 700`). A stop's hold that the database cannot
//!   take is written there (`holds.json`) and stays in force across a
//!   restart until it is in the store. Without it, such a hold is kept in
//!   memory only, and the gateway says so at start-up.
//! - `instructions_dir` (optional) is an absolute directory only its owner
//!   can open (`chmod 700`), and the same one as `kerneld.json`'s
//!   `launcher.harness.instructions_dir`. What a chat is told is written
//!   there before the chat opens (see `instructions`). Nothing in it may be
//!   removed: a chat cannot be opened again without its text. Without it, a
//!   chat can be told nothing but the working-copy line.
//! - `working_copies` (optional) names the repositories a chat can have a
//!   working copy of, and where copies are made (see `working_copies`):
//!   `{"root": "/abs/copies", "repositories": {"mitzo-core": "/abs/repo"}}`,
//!   with `git` (the program) and `clone_timeout_s` optional.
//! - `push` (optional) sends notifications to the phone shell through APNs
//!   (see `apns`): `{"apns": {"key_file": "/abs/AuthKey.p8", "key_id":
//!   "ABC123DEFG", "team_id": "TEAM123456", "topic": "dev.mitzo.core",
//!   "environment": "development"}}`. The key file is the signing key the
//!   owner downloads from Apple, readable by its owner only; `topic` is the
//!   shell's bundle ID; `environment` is `development` for a shell installed
//!   from Xcode and `production` for TestFlight or the App Store.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mitzo_client_events::{Name, SessionId};
use serde::Deserialize;

use crate::apns::{ApnsConfig, Environment, ProviderKey, is_topic};
use crate::passphrase::PassphraseHash;
use crate::service_feed::{FeedConfig, FeedService};
use crate::services::{KERNEL_NAME, ServicesConfig};
use crate::work_items::WorkItems;
use crate::working_copies::{FileWorkingCopies, WorkingCopies};

/// The longest a login may last, in hours (30 days).
pub const MAX_LOGIN_HOURS: u32 = 720;

/// TLS files, in PEM.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TlsFiles {
    /// The certificate chain.
    pub cert: PathBuf,
    /// The private key.
    pub key: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    listen: SocketAddr,
    #[serde(default)]
    tls: Option<TlsFiles>,
    kernel_socket: PathBuf,
    kernel_credential_file: PathBuf,
    database: String,
    passphrase_hash: String,
    login_hours: u32,
    #[serde(default)]
    client_dir: Option<PathBuf>,
    #[serde(default)]
    service_feed: Option<FileFeed>,
    #[serde(default)]
    services: Option<FileServices>,
    #[serde(default)]
    work_items: Option<FileWorkItems>,
    #[serde(default)]
    state_dir: Option<PathBuf>,
    #[serde(default)]
    instructions_dir: Option<PathBuf>,
    #[serde(default)]
    working_copies: Option<FileWorkingCopies>,
    #[serde(default)]
    push: Option<FilePush>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileServices {
    socket: PathBuf,
    credential_file: PathBuf,
    #[serde(default)]
    confirm_ms: Option<u64>,
}

/// How long a stop waits for services to confirm its hold, by default.
const CONFIRM_MS: u64 = 2_000;

/// The longest that may be configured: a stop is not to wait longer.
const CONFIRM_MS_MAX: u64 = 10_000;

fn services(f: FileServices) -> Result<ServicesConfig, String> {
    if !f.socket.is_absolute() {
        return Err("services.socket must be an absolute path".into());
    }
    let confirm = f.confirm_ms.unwrap_or(CONFIRM_MS);
    if !(1..=CONFIRM_MS_MAX).contains(&confirm) {
        return Err(format!("services.confirm_ms is 1 to {CONFIRM_MS_MAX}"));
    }
    Ok(ServicesConfig {
        socket: f.socket,
        credential: read_secret(&f.credential_file)?,
        confirm: Duration::from_millis(confirm),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileWorkItems {
    url: String,
    credential_file: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePush {
    apns: FileApns,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileApns {
    key_file: PathBuf,
    key_id: String,
    team_id: String,
    topic: String,
    environment: Environment,
}

fn push(p: FilePush) -> Result<ApnsConfig, String> {
    let a = p.apns;
    if !is_topic(&a.topic) {
        return Err(format!(
            "push.apns.topic {:?} is not a bundle ID such as dev.mitzo.core",
            a.topic
        ));
    }
    let pem = read_secret(&a.key_file)?;
    Ok(ApnsConfig {
        key: ProviderKey::from_pem(&pem, &a.key_id, &a.team_id)?,
        topic: a.topic,
        environment: a.environment,
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileFeed {
    socket: PathBuf,
    services: Vec<FileFeedService>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileFeedService {
    name: String,
    credential_file: PathBuf,
    sessions: Vec<String>,
}

fn feed(f: FileFeed) -> Result<FeedConfig, String> {
    if !f.socket.is_absolute() {
        return Err("service_feed.socket must be an absolute path".into());
    }
    let mut services = BTreeMap::new();
    for s in f.services {
        let name =
            Name::new(&s.name).map_err(|e| format!("service_feed name {:?}: {e}", s.name))?;
        let sessions = s
            .sessions
            .iter()
            .map(|id| SessionId::new(id).map_err(|e| format!("service_feed session {id:?}: {e}")))
            .collect::<Result<BTreeSet<_>, _>>()?;
        let service = FeedService {
            credential: read_secret(&s.credential_file)?,
            sessions,
        };
        if services.insert(name, service).is_some() {
            return Err(format!("service_feed names {:?} twice", s.name));
        }
    }
    Ok(FeedConfig {
        socket: f.socket,
        services,
    })
}

/// The checked configuration.
#[derive(Debug)]
pub struct Config {
    /// Where to listen.
    pub listen: SocketAddr,
    /// TLS, when not on loopback.
    pub tls: Option<TlsFiles>,
    /// The kernel daemon's socket.
    pub kernel_socket: PathBuf,
    /// The owner credential at the kernel.
    pub kernel_credential: String,
    /// The PostgreSQL connection string.
    pub database: String,
    /// The owner's passphrase hash.
    pub passphrase: PassphraseHash,
    /// How long a device's login lasts.
    pub login_hours: u32,
    /// The built client to serve, if any.
    pub client_dir: Option<PathBuf>,
    /// The service state feed, if any.
    pub service_feed: Option<FeedConfig>,
    /// The channel to the services process, if any.
    pub services: Option<ServicesConfig>,
    /// The work-item service, if any.
    pub work_items: Option<WorkItems>,
    /// The gateway's own directory for what must not wait on the database:
    /// the file of stops' holds not yet in the store.
    pub state_dir: Option<PathBuf>,
    /// Where the kernel's daemon finds what a chat is told.
    pub instructions_dir: Option<PathBuf>,
    /// The repositories chats can have working copies of, if any.
    pub working_copies: Option<WorkingCopies>,
    /// Push through APNs, if configured.
    pub push: Option<ApnsConfig>,
}

impl Config {
    /// The name of the service a new chat's open is to grant `deliver` to:
    /// none without a services process, which is who would deliver.
    pub fn service_name(&self) -> Option<&'static str> {
        self.services.as_ref().map(|_| KERNEL_NAME)
    }
}

/// Reads and checks `path`.
pub fn load(path: &Path) -> Result<Config, String> {
    let text = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let f: FileConfig =
        serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if f.tls.is_none() && !f.listen.ip().is_loopback() {
        return Err(format!(
            "listen {} is not loopback, so tls is required",
            f.listen
        ));
    }
    if !(1..=MAX_LOGIN_HOURS).contains(&f.login_hours) {
        return Err(format!("login_hours is 1 to {MAX_LOGIN_HOURS}"));
    }
    let passphrase = PassphraseHash::parse(&f.passphrase_hash).map_err(|e| e.to_string())?;
    let kernel_credential = read_secret(&f.kernel_credential_file)?;
    if let Some(dir) = &f.state_dir {
        own_dir("state_dir", dir)?;
    }
    if let Some(dir) = &f.instructions_dir {
        own_dir("instructions_dir", dir)?;
    }
    Ok(Config {
        listen: f.listen,
        tls: f.tls,
        kernel_socket: f.kernel_socket,
        kernel_credential,
        database: f.database,
        passphrase,
        login_hours: f.login_hours,
        client_dir: f.client_dir,
        service_feed: f.service_feed.map(feed).transpose()?,
        services: f.services.map(services).transpose()?,
        work_items: f
            .work_items
            .map(|w| WorkItems::new(&w.url, &read_secret(&w.credential_file)?))
            .transpose()?,
        state_dir: f.state_dir,
        instructions_dir: f.instructions_dir,
        working_copies: f.working_copies.map(WorkingCopies::load).transpose()?,
        push: f.push.map(push).transpose()?,
    })
}

/// Checks a directory the gateway keeps files in, the field `name`:
/// absolute, a directory, and the owner's alone. A hold in `state_dir`
/// decides what the gateway sends, and `instructions_dir` holds the owner's
/// knowledge.
fn own_dir(name: &str, dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if !dir.is_absolute() {
        return Err(format!("{name} must be an absolute path"));
    }
    let meta = std::fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !meta.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "{} is open to others; make it the owner's alone (chmod 700)",
            dir.display()
        ));
    }
    Ok(())
}

/// Reads a secret file that only its owner may read or write.
fn read_secret(path: &Path) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "{} is readable by others; make it the owner's alone (chmod 600)",
            path.display()
        ));
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let secret = text.trim();
    if secret.is_empty() {
        return Err(format!("{} is empty", path.display()));
    }
    Ok(secret.to_owned())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn write(dir: &Path, name: &str, body: &str, mode: u32) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    fn config(dir: &Path, listen: &str, tls: bool, cred_mode: u32) -> Result<Config, String> {
        let cred = write(dir, "cred", "secret\n", cred_mode);
        let hash = PassphraseHash::hash("correct horse battery").unwrap();
        let mut v = serde_json::json!({
            "listen": listen,
            "kernel_socket": dir.join("kernel.sock"),
            "kernel_credential_file": cred,
            "database": "host=localhost dbname=mitzo",
            "passphrase_hash": hash.to_string(),
            "login_hours": 24,
        });
        if tls {
            v["tls"] = serde_json::json!({"cert": "c.pem", "key": "k.pem"});
        }
        let p = write(dir, "gateway.json", &v.to_string(), 0o600);
        load(&p)
    }

    #[test]
    fn loopback_needs_no_tls_and_the_network_does() {
        let d = tempfile::tempdir().unwrap();
        let c = config(d.path(), "127.0.0.1:8443", false, 0o600).unwrap();
        assert_eq!(c.kernel_credential, "secret");
        assert!(config(d.path(), "0.0.0.0:8443", false, 0o600).is_err());
        assert!(config(d.path(), "0.0.0.0:8443", true, 0o600).is_ok());
    }

    fn with_feed(dir: &Path, feed: serde_json::Value) -> Result<Config, String> {
        let cred = write(dir, "cred", "secret\n", 0o600);
        let hash = PassphraseHash::hash("correct horse battery").unwrap();
        let v = serde_json::json!({
            "listen": "127.0.0.1:8443",
            "kernel_socket": dir.join("kernel.sock"),
            "kernel_credential_file": cred,
            "database": "host=localhost dbname=mitzo",
            "passphrase_hash": hash.to_string(),
            "login_hours": 24,
            "service_feed": feed,
        });
        load(&write(dir, "gateway.json", &v.to_string(), 0o600))
    }

    fn service(dir: &Path, name: &str, mode: u32, sessions: &[&str]) -> serde_json::Value {
        let file = write(dir, &format!("feed-{name}"), "feed-secret\n", mode);
        serde_json::json!({"name": name, "credential_file": file, "sessions": sessions})
    }

    #[test]
    fn a_service_feed_block_loads() {
        let d = tempfile::tempdir().unwrap();
        let feed = serde_json::json!({
            "socket": d.path().join("feed.sock"),
            "services": [service(d.path(), "maintenance", 0o600, &["7", "9"])],
        });
        let c = with_feed(d.path(), feed).unwrap();
        let f = c.service_feed.expect("a feed");
        let s = &f.services[&Name::new("maintenance").unwrap()];
        assert_eq!(s.credential, "feed-secret");
        assert_eq!(s.sessions.len(), 2);
        assert!(
            config(d.path(), "127.0.0.1:8443", false, 0o600)
                .unwrap()
                .service_feed
                .is_none()
        );
    }

    #[test]
    fn a_bad_service_feed_block_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let ok = service(p, "maintenance", 0o600, &["7"]);
        let cases = [
            serde_json::json!({"socket": "feed.sock", "services": [ok.clone()]}),
            serde_json::json!({"socket": p.join("f.sock"), "services": [ok.clone(), ok.clone()]}),
            serde_json::json!({"socket": p.join("f.sock"), "services": [service(p, "maintenance", 0o600, &["x"])]}),
            serde_json::json!({"socket": p.join("f.sock"), "services": [service(p, "Bad Name", 0o600, &["7"])]}),
            serde_json::json!({"socket": p.join("f.sock"), "services": [service(p, "open", 0o644, &["7"])]}),
            serde_json::json!({"socket": p.join("f.sock"), "services": [ok], "extra": 1}),
        ];
        for feed in cases {
            assert!(with_feed(p, feed.clone()).is_err(), "{feed}");
        }
    }

    fn with_services(dir: &Path, services: serde_json::Value) -> Result<Config, String> {
        config(dir, "127.0.0.1:8443", false, 0o600)?;
        let p = dir.join("gateway.json");
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        v["services"] = services;
        load(&write(dir, "gateway.json", &v.to_string(), 0o600))
    }

    #[test]
    fn a_services_block_loads() {
        let d = tempfile::tempdir().unwrap();
        let cred = write(d.path(), "services", "channel-secret\n", 0o600);
        let block = serde_json::json!({"socket": "/run/c.sock", "credential_file": cred});
        let c = with_services(d.path(), block.clone()).unwrap();
        assert_eq!(c.service_name(), Some("mitzo"));
        let s = c.services.expect("a channel");
        assert_eq!(s.credential, "channel-secret");
        assert_eq!(s.confirm, Duration::from_secs(2));
        assert!(!format!("{s:?}").contains("channel-secret"));
        let mut quick = block;
        quick["confirm_ms"] = 250.into();
        let s = with_services(d.path(), quick).unwrap().services.unwrap();
        assert_eq!(s.confirm, Duration::from_millis(250));
        let none = config(d.path(), "127.0.0.1:8443", false, 0o600).unwrap();
        assert!(none.services.is_none());
        assert_eq!(none.service_name(), None);
    }

    #[test]
    fn a_bad_services_block_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let cred = write(d.path(), "services", "channel-secret\n", 0o600);
        let open = write(d.path(), "open", "channel-secret\n", 0o644);
        for bad in [
            serde_json::json!({"socket": "c.sock", "credential_file": cred}),
            serde_json::json!({"socket": "/c.sock", "credential_file": open}),
            serde_json::json!({"socket": "/c.sock"}),
            serde_json::json!({"socket": "/c.sock", "credential_file": cred, "confirm_ms": 0}),
            serde_json::json!({"socket": "/c.sock", "credential_file": cred, "confirm_ms": 10_001}),
            serde_json::json!({"socket": "/c.sock", "credential_file": cred, "extra": 1}),
        ] {
            assert!(with_services(d.path(), bad.clone()).is_err(), "{bad}");
        }
    }

    fn with_work_items(dir: &Path, work: serde_json::Value) -> Result<Config, String> {
        let cred = write(dir, "cred", "secret\n", 0o600);
        let hash = PassphraseHash::hash("correct horse battery").unwrap();
        let v = serde_json::json!({
            "listen": "127.0.0.1:8443",
            "kernel_socket": dir.join("kernel.sock"),
            "kernel_credential_file": cred,
            "database": "host=localhost dbname=mitzo",
            "passphrase_hash": hash.to_string(),
            "login_hours": 24,
            "work_items": work,
        });
        load(&write(dir, "gateway.json", &v.to_string(), 0o600))
    }

    #[test]
    fn a_work_items_block_loads() {
        let d = tempfile::tempdir().unwrap();
        let cred = write(d.path(), "work-cred", "work-secret\n", 0o600);
        let c = with_work_items(
            d.path(),
            serde_json::json!({"url": "http://127.0.0.1:3100/svc/", "credential_file": cred}),
        )
        .unwrap();
        let shown = format!("{:?}", c.work_items.expect("a work-item service"));
        assert!(
            shown.contains("127.0.0.1:3100") && shown.contains("\"/svc\""),
            "{shown}"
        );
        assert!(!shown.contains("work-secret"));
        assert!(
            config(d.path(), "127.0.0.1:8443", false, 0o600)
                .unwrap()
                .work_items
                .is_none()
        );
    }

    #[test]
    fn a_bad_work_items_block_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let ok = write(p, "work-cred", "work-secret\n", 0o600);
        let open = write(p, "work-open", "work-secret\n", 0o644);
        let empty = write(p, "work-empty", "\n", 0o600);
        let cases = [
            // Readable by others, empty, or missing.
            serde_json::json!({"url": "http://127.0.0.1:3100", "credential_file": open}),
            serde_json::json!({"url": "http://127.0.0.1:3100", "credential_file": empty}),
            serde_json::json!({"url": "http://127.0.0.1:3100", "credential_file": p.join("none")}),
            // Not loopback, not plain HTTP, not an address, or a path no request can carry.
            serde_json::json!({"url": "http://10.0.0.2:3100", "credential_file": ok}),
            serde_json::json!({"url": "https://127.0.0.1:3100", "credential_file": ok}),
            serde_json::json!({"url": "http://localhost:3100", "credential_file": ok}),
            serde_json::json!({"url": "http://127.0.0.1:3100/a<b", "credential_file": ok}),
            // A field the block does not have, or one it needs missing.
            serde_json::json!({"url": "http://127.0.0.1:3100", "credential_file": ok, "extra": 1}),
            serde_json::json!({"url": "http://127.0.0.1:3100"}),
        ];
        for work in cases {
            assert!(with_work_items(p, work.clone()).is_err(), "{work}");
        }
    }

    fn with_push(dir: &Path, apns: serde_json::Value) -> Result<Config, String> {
        let cred = write(dir, "cred", "secret\n", 0o600);
        let hash = PassphraseHash::hash("correct horse battery").unwrap();
        let v = serde_json::json!({
            "listen": "127.0.0.1:8443",
            "kernel_socket": dir.join("kernel.sock"),
            "kernel_credential_file": cred,
            "database": "host=localhost dbname=mitzo",
            "passphrase_hash": hash.to_string(),
            "login_hours": 24,
            "push": {"apns": apns},
        });
        load(&write(dir, "gateway.json", &v.to_string(), 0o600))
    }

    /// A signing key in Apple's `.p8` form.
    fn p8(dir: &Path, mode: u32) -> PathBuf {
        use base64::Engine;
        let der = mitzo_crypto_provider::sign::generate_es256_pkcs8().unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&der);
        let (begin, end) = (crate::apns::PEM_BEGIN, crate::apns::PEM_END);
        let pem = format!("{begin}\n{b64}\n{end}\n");
        write(dir, &format!("key-{mode:o}.p8"), &pem, mode)
    }

    #[test]
    fn a_push_block_loads_and_a_bad_one_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let apns = |key: PathBuf, topic: &str, env: &str| {
            serde_json::json!({
                "key_file": key,
                "key_id": "ABC123DEFG",
                "team_id": "TEAM123456",
                "topic": topic,
                "environment": env,
            })
        };
        let c = with_push(p, apns(p8(p, 0o600), "dev.mitzo.core", "development")).unwrap();
        let push = c.push.expect("push");
        assert_eq!(push.topic, "dev.mitzo.core");
        assert_eq!(push.environment.host(), "api.sandbox.push.apple.com");
        assert!(!format!("{push:?}").contains("PRIVATE"));
        let readable =
            with_push(p, apns(p8(p, 0o644), "dev.mitzo.core", "production")).unwrap_err();
        assert!(readable.contains("chmod 600"), "{readable}");
        assert!(with_push(p, apns(p8(p, 0o600), "mitzo", "production")).is_err());
        assert!(with_push(p, apns(p8(p, 0o600), "dev.mitzo.core", "staging")).is_err());
        assert!(
            with_push(
                p,
                apns(
                    write(p, "junk.p8", "junk", 0o600),
                    "dev.mitzo.core",
                    "production"
                )
            )
            .is_err()
        );
        assert!(
            config(p, "127.0.0.1:8443", false, 0o600)
                .unwrap()
                .push
                .is_none()
        );
    }

    #[test]
    fn a_credential_others_can_read_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let e = config(d.path(), "127.0.0.1:8443", false, 0o644).unwrap_err();
        assert!(e.contains("chmod 600"), "{e}");
    }
}
