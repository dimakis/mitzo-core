//! The services process's configuration file, `services.json`:
//!
//! ```json
//! {
//!   "listen": "127.0.0.1:8444",
//!   "database": "host=/path/to/socket-dir dbname=mitzo user=mitzo_services",
//!   "feed_socket": "/path/to/gateway/feed.sock",
//!   "services": [
//!     {"name": "providers", "credential_file": "/path/service-credential"},
//!     {"name": "pr-watch", "credential_file": "/path/service-credential"}
//!   ]
//! }
//! ```
//!
//! - `listen` is the process's own control surface (health, and a start and
//!   stop for each named service) and must be a loopback address: it is for
//!   the owner's machine, not a phone or the network. It is plain HTTP; it
//!   carries no secret and answers no request that changes a session.
//! - `database` is a PostgreSQL connection string; the connection is not
//!   encrypted, so it names a local socket or loopback. Its role is
//!   `mitzo_services` (`migrations/provision.sql`), which owns the
//!   `services` schema and has no right on the gateway's.
//! - `feed_socket` is the gateway's service feed socket
//!   (`gateway.json`'s `service_feed.socket`). Every named service below
//!   connects there as `service:<name>`; the gateway's configuration decides
//!   which sessions' state it receives. This process sends no command on it:
//!   the feed refuses commands from every caller.
//! - Each `credential_file` holds the credential the gateway's
//!   `service_feed` configuration names for that service, and must be
//!   readable by its owner only. It is a credential at the gateway's feed,
//!   not at the kernel: this process has no kernel credential and no field
//!   for one, and no field for a GitHub login of any kind. The owner's
//!   kernel credential and his GitHub login belong to the gateway, which is
//!   the point of there being two processes.
//! - Every path is absolute.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use mitzo_client_events::Name;
use serde::Deserialize;

use crate::service::Timing;

/// The checked configuration. Its `Debug` form leaves out every credential.
pub struct Config {
    /// The loopback address of the control surface.
    pub listen: SocketAddr,
    /// The PostgreSQL connection string.
    pub database: String,
    /// The gateway's service feed socket.
    pub feed_socket: PathBuf,
    /// The named services, by name.
    pub services: BTreeMap<Name, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    listen: SocketAddr,
    database: String,
    feed_socket: PathBuf,
    services: Vec<FileService>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileService {
    name: String,
    credential_file: PathBuf,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("listen", &self.listen)
            .field("database", &"<redacted>")
            .field("feed_socket", &self.feed_socket)
            .field("services", &self.services.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Reads and checks `path`.
pub fn load(path: &Path) -> Result<Config, String> {
    let text = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let f: FileConfig =
        serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    check(&f)
}

/// The checks, on the parsed file, so a test can run them on a value.
fn check(f: &FileConfig) -> Result<Config, String> {
    if !f.listen.ip().is_loopback() {
        return Err(format!(
            "listen {} is not loopback: the control surface is for this machine only",
            f.listen
        ));
    }
    if !f.feed_socket.is_absolute() {
        return Err("feed_socket must be an absolute path".into());
    }
    let mut services = BTreeMap::new();
    for s in &f.services {
        let name = Name::new(&s.name).map_err(|e| format!("service name {:?}: {e}", s.name))?;
        let credential = read_secret(&s.credential_file)?;
        if services.insert(name, credential).is_some() {
            return Err(format!("service {:?} is named twice", s.name));
        }
    }
    Ok(Config {
        listen: f.listen,
        database: f.database.clone(),
        feed_socket: f.feed_socket.clone(),
        services,
    })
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

/// The timing the process runs with; tests run faster.
impl Config {
    /// The feed timing for a supervised process.
    pub fn timing(&self) -> Timing {
        Timing {
            call_timeout: std::time::Duration::from_secs(5),
            recv_tick: std::time::Duration::from_millis(250),
            retry_delay: std::time::Duration::from_secs(2),
        }
    }
}
