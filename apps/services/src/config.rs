//! The services process's configuration file, `services.json`:
//!
//! ```json
//! {
//!   "listen": "127.0.0.1:8444",
//!   "database": "host=/path/to/socket-dir dbname=mitzo user=mitzo_services",
//!   "feed_socket": "/path/to/gateway/feed.sock",
//!   "services": [
//!     {"name": "pr-watch", "credential_file": "/path/service-credential"}
//!   ],
//!   "provider": {
//!     "kernel_socket": "/path/to/kerneld/kernel.sock",
//!     "credential_file": "/path/provider-credential",
//!     "work_items": {
//!       "url": "http://127.0.0.1:3103/work-items",
//!       "credential_file": "/path/work-items-credential"
//!     },
//!     "web": {
//!       "credential_file": "/path/web-provider-credential",
//!       "setting_file": "/path/web.json",
//!       "search": {
//!         "brave_key_file": "/path/brave-key",
//!         "tavily_key_file": "/path/tavily-key"
//!       }
//!     },
//!     "gws": {
//!       "credential_file": "/path/gws-provider-credential",
//!       "program": "/path/to/gws"
//!     },
//!     "inbox": {"credential_file": "/path/service-mitzo-credential"}
//!   },
//!   "knowledge": {
//!     "publications": "/path/to/publications",
//!     "tree": "library",
//!     "start_with": ["guides/first.md", "guides/second.md"]
//!   },
//!   "gateway": {
//!     "socket": "/path/to/services/channel.sock",
//!     "credential_file": "/path/gateway-credential"
//!   }
//! }
//! ```
//!
//! - `listen` is the process's own control surface (health, and a start and
//!   stop for each named service) and must be a loopback address: it is for
//!   the owner's machine, not a phone or the network. It is plain HTTP; it
//!   carries no secret and answers no request that changes a session.
//! - `database` is a PostgreSQL connection string. The connection is not
//!   encrypted, so every host in it must be a local socket's directory or a
//!   literal loopback address: a name, `localhost` included, is refused. Its
//!   `user` must be `mitzo_services` (`migrations/provision.sql`), which
//!   owns the `services` schema and has no right on the gateway's; the store
//!   checks the role again on every connection.
//! - `feed_socket` is the gateway's service feed socket
//!   (`gateway.json`'s `service_feed.socket`). Every named service below
//!   connects there as `service:<name>`; the gateway's configuration decides
//!   which sessions' state it receives. No command is sent on it:
//!   the feed refuses commands from every caller.
//! - `provider`, which may be left out, makes this process run Mitzo's own
//!   tools (`src/tools.rs`). It connects to the kernel's client socket as
//!   `provider:mitzo`, with the credential `mitzo-kerneld credential add
//!   provider:mitzo` made; `kerneld.json` must name `mitzo` in `providers`.
//!   It is the named service `mitzo`, so no entry of `services` may have that
//!   name.
//! - `provider.work_items`, which may be left out, is the work-item service
//!   that the tools for work items ask (`src/work_service.rs`). It is on this
//!   machine, so `url` is plain HTTP on a loopback address. The credential is
//!   this process's own there, not the gateway's. Without it those tools say
//!   that the service cannot be used. There is no field for the service's
//!   store: nothing here opens it.
//! - `provider.web`, which may be left out, lets agents read public web pages
//!   (`src/web.rs`). It is a provider of its own, `provider:web`, with its
//!   own credential, and `kerneld.json` must name `web` in `providers` too. It
//!   is the named service `web`. `setting_file` names the owner's setting of
//!   how free that is (`src/web/setting.rs`), which is read at every call.
//!   Without it, every public page may be read.
//! - `provider.web.search`, which may be left out, as may each name in it, says
//!   where the key for each search source is (`src/web/search.rs`). Which source
//!   is asked is the owner's setting. A key's file follows the rules for a
//!   `credential_file`, but it is read at each search and not at the start, so a
//!   key can be added, renewed or taken away while the process runs. Until the
//!   chosen source has one, `web_search` says that it is not set up. An
//!   installation that names no file here does not offer `web_search`.
//! - `provider.gws`, which may be left out, lets agents use the owner's Google
//!   Workspace, to read and to write (`src/gws.rs`). It is a provider of its
//!   own, `provider:gws`, with its own credential, and `kerneld.json` must name
//!   `gws` in `providers` too. It is the named service `gws`. `program` is the
//!   `gws` program, which holds the owner's sign-in: there is no field for a
//!   Google credential. If it is not there, the tool says so at each call.
//! - `provider.inbox`, which may be left out, makes this process send the
//!   session inbox's rows to the kernel (`src/inbox/connections.rs`). Its
//!   credential is the one `mitzo-kerneld credential add service:mitzo` made:
//!   the service has the tool provider's name, so that the owner grants
//!   `deliver` to one name. It is the named service `inbox`, so no entry of
//!   `services` may have that name. Without it no row is sent to any session,
//!   and the rows wait.
//! - `knowledge`, which may be left out, names the owner's published knowledge
//!   (`src/knowledge.rs`): the directory that holds the publications, and the
//!   name of the directory in each that holds its files. Every session may
//!   read all of it. The directory need not exist yet: until it holds a
//!   publication that passes its checks, `knowledge_read` says there is none.
//! - `knowledge.start_with`, which may be left out, names the documents a new
//!   chat is told without asking, in this order (`src/knowledge/part.rs`).
//!   Each is named by its path in that directory, as `knowledge_read` lists
//!   it. Together they may have a little under 100,000 bytes. If one is not in
//!   the latest publication, none of them is told. Without it a new chat is
//!   told nothing of the knowledge, and no problem is reported.
//! - `gateway`, which may be left out, is the gateway's channel
//!   (`src/channel.rs`). This process listens on `socket`, whose directory
//!   must be its owner's alone, and accepts the one caller that shows the
//!   credential in `credential_file`: `gateway.json`'s `services` names the
//!   same socket and the same credential. Without it the session inbox
//!   delivers nothing.
//! - Each `credential_file` of a service holds the credential the gateway's
//!   `service_feed` configuration names for that service. Every one must be a
//!   regular file of at most 4 KiB whose mode gives nobody but its owner any
//!   right, and not a symbolic link. What is checked is the opened file, so
//!   one swapped in at that path is checked too. The mode of the directory
//!   that holds it, and access-control lists, are not checked: who may
//!   replace the file is the directory's to say. The kernel
//!   credentials here are providers' and one service's. They answer the calls
//!   they are sent, and the name `mitzo` can send input to the sessions where
//!   the owner granted it `deliver`, and nothing else. There is no field for
//!   the owner's, which the kernel refuses under another's name, and none for a GitHub login of any kind. Both
//!   belong to the gateway, which is the point of there being two processes.
//! - Every path is absolute.

use std::collections::BTreeMap;
use std::io::Read;
use std::net::SocketAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mitzo_client_events::Name;
use serde::Deserialize;

use crate::gws;
use crate::inbox::connections;
use crate::knowledge::{self, Source};
use crate::service::Timing;
use crate::store;
use crate::tools;
use crate::web::{self, fetch, search};
use crate::work_service::WorkService;

/// The checked configuration. Its `Debug` form leaves out every credential.
pub struct Config {
    /// The loopback address of the control surface.
    pub listen: SocketAddr,
    /// The PostgreSQL connection: local, and as the services' own role.
    pub database: tokio_postgres::Config,
    /// The gateway's service feed socket.
    pub feed_socket: PathBuf,
    /// The named services that follow the feed, each with its credential.
    pub services: BTreeMap<Name, String>,
    /// The tool provider, if this process runs it.
    pub provider: Option<Provider>,
    /// The owner's published knowledge, if he has any.
    pub knowledge: Option<Source>,
    /// The gateway's channel, if this process serves it.
    pub gateway: Option<Gateway>,
}

/// Where the gateway connects, and how it shows who it is.
pub struct Gateway {
    /// The channel's socket.
    pub socket: PathBuf,
    /// The gateway's credential there.
    pub credential: String,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway")
            .field("socket", &self.socket)
            .finish_non_exhaustive()
    }
}

/// How the tool provider reaches the kernel.
pub struct Provider {
    /// The kernel's client socket.
    pub kernel_socket: PathBuf,
    /// The provider's credential there.
    pub credential: String,
    /// The work-item service its tools ask, if there is one.
    pub work_items: Option<WorkService>,
    /// The web provider, if agents may read the web.
    pub web: Option<Web>,
    /// The Google provider, if agents may use the owner's Google Workspace.
    pub gws: Option<Gws>,
    /// The credential of `service:mitzo`, if the inbox's rows are sent.
    pub inbox: Option<String>,
}

/// How agents use the owner's Google Workspace.
pub struct Gws {
    /// The Google provider's credential at the kernel.
    pub credential: String,
    /// The `gws` program.
    pub program: PathBuf,
    /// How its sign-in is renewed.
    pub(crate) renews: Arc<dyn gws::Renews>,
}

impl std::fmt::Debug for Gws {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gws")
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

/// How agents read the web.
pub struct Web {
    /// The web provider's credential at the kernel.
    pub credential: String,
    /// The file with the owner's setting, if there is one.
    pub setting: Option<PathBuf>,
    /// Where the key for each search source is.
    pub search: search::Keys,
    /// The way to the internet.
    pub(crate) way: Arc<dyn fetch::Way>,
}

impl std::fmt::Debug for Web {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Web")
            .field("setting", &self.setting)
            .field("search", &self.search)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provider")
            .field("kernel_socket", &self.kernel_socket)
            .field("work_items", &self.work_items)
            .field("web", &self.web)
            .field("gws", &self.gws)
            .field("inbox", &self.inbox.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    listen: SocketAddr,
    database: String,
    feed_socket: PathBuf,
    services: Vec<FileService>,
    #[serde(default)]
    provider: Option<FileProvider>,
    #[serde(default)]
    knowledge: Option<FileKnowledge>,
    #[serde(default)]
    gateway: Option<FileGateway>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileKnowledge {
    publications: PathBuf,
    tree: String,
    #[serde(default)]
    start_with: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileGateway {
    socket: PathBuf,
    credential_file: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileProvider {
    kernel_socket: PathBuf,
    credential_file: PathBuf,
    #[serde(default)]
    work_items: Option<FileWorkItems>,
    #[serde(default)]
    web: Option<FileWeb>,
    #[serde(default)]
    gws: Option<FileGws>,
    #[serde(default)]
    inbox: Option<FileInbox>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileInbox {
    credential_file: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileGws {
    credential_file: PathBuf,
    program: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileWeb {
    credential_file: PathBuf,
    #[serde(default)]
    setting_file: Option<PathBuf>,
    #[serde(default)]
    search: search::Keys,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileWorkItems {
    url: String,
    credential_file: PathBuf,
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
            .field("provider", &self.provider)
            .field("knowledge", &self.knowledge)
            .field("gateway", &self.gateway)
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

fn web_of(w: &FileWeb) -> Result<Web, String> {
    if w.setting_file.as_ref().is_some_and(|p| !p.is_absolute()) {
        return Err("provider.web: setting_file must be an absolute path".into());
    }
    if !w.search.are_absolute() {
        return Err("provider.web.search: each key file must be an absolute path".into());
    }
    Ok(Web {
        credential: read_secret(&w.credential_file)?,
        setting: w.setting_file.clone(),
        search: w.search.clone(),
        way: Arc::new(fetch::Internet::new()?),
    })
}

fn gws_of(g: &FileGws) -> Result<Gws, String> {
    if !g.program.is_absolute() {
        return Err("provider.gws: program must be an absolute path".into());
    }
    Ok(Gws {
        credential: read_secret(&g.credential_file)?,
        program: g.program.clone(),
        renews: Arc::new(gws::Https::new()?),
    })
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
    let provider = match &f.provider {
        None => None,
        Some(p) => {
            if !p.kernel_socket.is_absolute() {
                return Err("provider: kernel_socket must be an absolute path".into());
            }
            for (name, taken) in [
                (tools::provider_name(), true),
                (web::provider_name(), p.web.is_some()),
                (gws::provider_name(), p.gws.is_some()),
                (connections::service_name(), p.inbox.is_some()),
            ] {
                if taken && services.contains_key(&name) {
                    return Err(format!(
                        "service {name} has a tool provider's name, or the inbox's"
                    ));
                }
            }
            Some(Provider {
                kernel_socket: p.kernel_socket.clone(),
                credential: read_secret(&p.credential_file)?,
                work_items: p
                    .work_items
                    .as_ref()
                    .map(|w| WorkService::new(&w.url, &read_secret(&w.credential_file)?))
                    .transpose()?,
                web: p.web.as_ref().map(web_of).transpose()?,
                gws: p.gws.as_ref().map(gws_of).transpose()?,
                inbox: p
                    .inbox
                    .as_ref()
                    .map(|i| read_secret(&i.credential_file))
                    .transpose()?,
            })
        }
    };
    let knowledge = match &f.knowledge {
        None => None,
        Some(k) => {
            if !k.publications.is_absolute() {
                return Err("knowledge: publications must be an absolute path".into());
            }
            if ["", ".", ".."].contains(&k.tree.as_str()) || k.tree.contains('/') {
                return Err("knowledge: tree must be the name of one directory".into());
            }
            for (n, path) in k.start_with.iter().enumerate() {
                if !knowledge::is_document(path) {
                    return Err(format!(
                        "knowledge: start_with names {path:?}, which cannot be a document: name \
                         a .md file by its path from the tree, such as guides/first.md, in no \
                         hidden directory"
                    ));
                }
                if k.start_with[..n].contains(path) {
                    return Err(format!("knowledge: start_with names {path:?} twice"));
                }
            }
            Some(Source {
                publications: k.publications.clone(),
                tree: k.tree.clone(),
                start_with: k.start_with.clone(),
            })
        }
    };
    let gateway = match &f.gateway {
        None => None,
        Some(g) if !g.socket.is_absolute() => {
            return Err("gateway: socket must be an absolute path".into());
        }
        Some(g) => Some(Gateway {
            socket: g.socket.clone(),
            credential: read_secret(&g.credential_file)?,
        }),
    };
    Ok(Config {
        listen: f.listen,
        database: store::local_database(&f.database)?,
        feed_socket: f.feed_socket.clone(),
        services,
        provider,
        knowledge,
        gateway,
    })
}

/// The most a credential file may hold, in bytes.
const SECRET_LIMIT: u64 = 4096;

/// Reads a secret file that only its owner may read or write. Everything is
/// checked on the open file, and not on the path a second time. A file whose
/// mode gives no one else a right, and that this process could open, is its
/// own user's.
pub(crate) fn read_secret(path: &Path) -> Result<String, String> {
    if !path.is_absolute() {
        return Err(format!(
            "credential_file {} must be an absolute path",
            path.display()
        ));
    }
    // O_NOFOLLOW: a link is refused, not followed. O_NONBLOCK: a pipe does
    // not hold the open; its type is refused below.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP) => format!(
                "{} is a symbolic link; name the file itself",
                path.display()
            ),
            _ => format!("{}: {e}", path.display()),
        })?;
    let meta = file
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "{} is readable by others; make it the owner's alone (chmod 600)",
            path.display()
        ));
    }
    let mut text = String::new();
    file.take(SECRET_LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if text.len() as u64 > SECRET_LIMIT {
        return Err(format!(
            "{} holds more than {SECRET_LIMIT} bytes",
            path.display()
        ));
    }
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
            live_queue: 64,
        }
    }
}
