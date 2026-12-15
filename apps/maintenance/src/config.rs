//! The client's configuration file, private to the job that runs it:
//!
//! ```json
//! {
//!   "kernel_socket": "/path/to/kernel/data/kernel.sock",
//!   "feed_socket": "/path/to/gateway/feed.sock",
//!   "service": "maintenance",
//!   "kernel_credential_file": "/path/to/service-credential",
//!   "feed_credential_file": "/path/to/feed-credential",
//!   "session": "7",
//!   "model": "claude-haiku-5-5",
//!   "exchange": "/path/to/exchange",
//!   "state_dir": "/path/to/state",
//!   "deadline_seconds": 600,
//!   "resume_window_seconds": 3600,
//!   "poll_ms": 2000
//! }
//! ```
//!
//! - `model` is the model the owner opened the session on. A step names the
//!   model it expects, and a different one is refused before anything is
//!   sent, so a job's record of which model answered cannot silently be
//!   wrong.
//! - `exchange` must be one of the session's write roots, resolved.
//! - Both credential files must be readable by their owner only. The kernel
//!   credential is the one `mitzo-kerneld credential add service:<name>`
//!   printed; the feed credential is the one the gateway's `service_feed`
//!   configuration names.
//! - Every path is absolute.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mitzo_client_events::Name;
use mitzo_client_transport::ids::SessionId;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    kernel_socket: PathBuf,
    feed_socket: PathBuf,
    service: String,
    kernel_credential_file: PathBuf,
    feed_credential_file: PathBuf,
    session: String,
    model: String,
    exchange: PathBuf,
    state_dir: PathBuf,
    #[serde(default = "default_deadline")]
    deadline_seconds: u64,
    #[serde(default = "default_resume")]
    resume_window_seconds: u64,
    #[serde(default = "default_poll")]
    poll_ms: u64,
}

fn default_deadline() -> u64 {
    600
}
fn default_resume() -> u64 {
    3600
}
fn default_poll() -> u64 {
    2000
}

/// The checked configuration. Its `Debug` form leaves out both credentials.
pub struct Config {
    /// The kernel's socket.
    pub kernel_socket: PathBuf,
    /// The gateway's service feed socket.
    pub feed_socket: PathBuf,
    /// The service's name, at both.
    pub service: Name,
    /// Its credential at the kernel.
    pub kernel_credential: String,
    /// Its credential at the feed.
    pub feed_credential: String,
    /// The session.
    pub session: SessionId,
    /// The session's model.
    pub model: String,
    /// The exchange directory.
    pub exchange: PathBuf,
    /// The journal's directory.
    pub state_dir: PathBuf,
    /// How long one step waits in all.
    pub deadline: Duration,
    /// How long an unfinished attempt is carried on.
    pub resume_window: Duration,
    /// The wait between two reads.
    pub poll: Duration,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("kernel_socket", &self.kernel_socket)
            .field("feed_socket", &self.feed_socket)
            .field("service", &self.service)
            .field("kernel_credential", &"<redacted>")
            .field("feed_credential", &"<redacted>")
            .field("session", &self.session)
            .field("model", &self.model)
            .field("exchange", &self.exchange)
            .field("state_dir", &self.state_dir)
            .field("deadline", &self.deadline)
            .field("resume_window", &self.resume_window)
            .field("poll", &self.poll)
            .finish()
    }
}

/// Reads and checks `path`.
pub fn load(path: &Path) -> Result<Config, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let f: File = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    for (what, p) in [
        ("kernel_socket", &f.kernel_socket),
        ("feed_socket", &f.feed_socket),
        ("kernel_credential_file", &f.kernel_credential_file),
        ("feed_credential_file", &f.feed_credential_file),
        ("exchange", &f.exchange),
        ("state_dir", &f.state_dir),
    ] {
        if !p.is_absolute() {
            return Err(format!("{what} must be an absolute path"));
        }
    }
    let session = f
        .session
        .parse::<u64>()
        .ok()
        .filter(|_| !f.session.starts_with('0') || f.session == "0")
        .map(SessionId)
        .ok_or_else(|| format!("session {:?} is not a session ID", f.session))?;
    if f.model.trim().is_empty() {
        return Err("model is empty".into());
    }
    if f.deadline_seconds == 0 || f.poll_ms == 0 {
        return Err("deadline_seconds and poll_ms are at least 1".into());
    }
    // An attempt must be carried on for at least as long as one step can
    // wait on it; a shorter window would replace a turn still running.
    if f.resume_window_seconds < f.deadline_seconds {
        return Err("resume_window_seconds is at least deadline_seconds".into());
    }
    Ok(Config {
        kernel_socket: f.kernel_socket,
        feed_socket: f.feed_socket,
        service: Name::new(&f.service).map_err(|e| format!("service {:?}: {e}", f.service))?,
        kernel_credential: read_secret(&f.kernel_credential_file)?,
        feed_credential: read_secret(&f.feed_credential_file)?,
        session,
        model: f.model,
        exchange: f.exchange,
        state_dir: f.state_dir,
        deadline: Duration::from_secs(f.deadline_seconds),
        resume_window: Duration::from_secs(f.resume_window_seconds),
        poll: Duration::from_millis(f.poll_ms),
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

    fn config(dir: &Path, change: impl FnOnce(&mut serde_json::Value)) -> Result<Config, String> {
        let k = write(dir, "k", "kernel-secret\n", 0o600);
        let f = write(dir, "f", "feed-secret\n", 0o600);
        let mut v = serde_json::json!({
            "kernel_socket": dir.join("kernel.sock"),
            "feed_socket": dir.join("feed.sock"),
            "service": "maintenance",
            "kernel_credential_file": k,
            "feed_credential_file": f,
            "session": "7",
            "model": "claude-haiku-5-5",
            "exchange": dir.join("x"),
            "state_dir": dir.join("s"),
        });
        change(&mut v);
        load(&write(dir, "c.json", &v.to_string(), 0o600))
    }

    #[test]
    fn a_complete_file_loads_with_defaults() {
        let d = tempfile::tempdir().unwrap();
        let c = config(d.path(), |_| {}).unwrap();
        assert_eq!(c.session, SessionId(7));
        assert_eq!(c.kernel_credential, "kernel-secret");
        assert_eq!(c.feed_credential, "feed-secret");
        assert_eq!(c.deadline, Duration::from_secs(600));
    }

    #[test]
    fn bad_values_are_refused() {
        let d = tempfile::tempdir().unwrap();
        assert!(config(d.path(), |v| v["session"] = "07".into()).is_err());
        assert!(config(d.path(), |v| v["session"] = "x".into()).is_err());
        assert!(config(d.path(), |v| v["exchange"] = "rel".into()).is_err());
        assert!(config(d.path(), |v| v["model"] = " ".into()).is_err());
        assert!(config(d.path(), |v| v["extra"] = 1.into()).is_err());
        assert!(config(d.path(), |v| v["poll_ms"] = 0.into()).is_err());
        assert!(config(d.path(), |v| v["resume_window_seconds"] = 0.into()).is_err());
        assert!(
            config(d.path(), |v| {
                v["deadline_seconds"] = 600.into();
                v["resume_window_seconds"] = 599.into();
            })
            .is_err()
        );
    }

    #[test]
    fn debug_never_shows_a_credential() {
        let d = tempfile::tempdir().unwrap();
        let text = format!("{:?}", config(d.path(), |_| {}).unwrap());
        assert!(!text.contains("kernel-secret") && !text.contains("feed-secret"));
        assert!(text.contains("<redacted>"));
    }

    #[test]
    fn a_credential_others_can_read_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let open = write(d.path(), "open", "s", 0o644);
        let e = config(d.path(), |v| {
            v["kernel_credential_file"] = open.display().to_string().into()
        })
        .unwrap_err();
        assert!(e.contains("chmod 600"), "{e}");
    }
}
