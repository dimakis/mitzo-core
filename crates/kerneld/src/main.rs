//! `mitzo-kerneld`: the Mitzo kernel as a service.
//!
//! ```text
//! mitzo-kerneld serve --data-dir DIR
//! mitzo-kerneld credential add CALLER --data-dir DIR
//! mitzo-kerneld credential list --data-dir DIR
//! mitzo-kerneld credential remove ID --data-dir DIR
//! ```
//!
//! `serve` reads `DIR/kerneld.json` (`{"owner": "...", "capacity": BYTES}`),
//! starts the kernel on `DIR/journal`, and listens on `DIR/kernel.sock`.
//! launchd restarts it; a restart is a kernel restart (section 3.3).
//!
//! `credential` is the owner's local command for callers' credentials
//! (section 3.6): `add` prints a new credential's number and secret once,
//! `remove` takes effect for the next connection and closes the connections
//! that used it. A caller is `owner`, `service:<name>` or `provider:<name>`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use mitzo_client_events::HubConfig;
use mitzo_client_transport::ServerConfig;
use mitzo_journal::FailStop;
use mitzo_kernel::Config;
use mitzo_kernel::ids::OwnerId;
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kerneld::credentials::Store;
use mitzo_kerneld::daemon::{Daemon, Diagnostic, Options, system_clock};
use mitzo_kerneld::nolauncher;
use serde::Deserialize;

const USAGE: &str = "usage:
  mitzo-kerneld serve --data-dir DIR
  mitzo-kerneld credential add CALLER --data-dir DIR
  mitzo-kerneld credential list --data-dir DIR
  mitzo-kerneld credential remove ID --data-dir DIR";

/// `DIR/kerneld.json`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    /// The installation's one owner.
    owner: String,
    /// The log's bound, in bytes.
    capacity: u64,
}

fn kernel_config(f: FileConfig) -> Config {
    Config {
        owner: OwnerId::new(f.owner),
        capacity: f.capacity,
        reserve: ReserveConfig::default(),
        // No launch manifest is admitted in this build (step I4 adds them).
        manifests: Default::default(),
        accounts: Default::default(),
        services: Default::default(),
        max_id_draws: 8,
        launch_deadline_ms: 60_000,
        providers: Default::default(),
        provider_deadline_ms: 60_000,
        native_deadline_ms: 600_000,
        cancel_deadline_ms: 30_000,
        approval_expiry_ms: 3_600_000,
        max_in_flight: 16,
        max_pending_approvals: 8,
        max_steers_per_turn: 4,
        steer_deadline_ms: 10_000,
    }
}

/// One diagnostic per line on standard error, as JSON.
fn report(d: Diagnostic) {
    let line = serde_json::json!({
        "stage": d.stage,
        "code": d.code,
        "session": d.session,
        "step": d.step,
        "detail": d.detail,
    });
    eprintln!("{line}");
}

fn data_dir(args: &[String]) -> Result<PathBuf, String> {
    let at = args
        .iter()
        .position(|a| a == "--data-dir")
        .ok_or("--data-dir is required")?;
    args.get(at + 1)
        .map(PathBuf::from)
        .ok_or_else(|| "--data-dir needs a directory".into())
}

fn serve(dir: PathBuf) -> Result<(), String> {
    let text = std::fs::read(dir.join("kerneld.json"))
        .map_err(|e| format!("{}: {e}", dir.join("kerneld.json").display()))?;
    let file: FileConfig =
        serde_json::from_slice(&text).map_err(|e| format!("kerneld.json: {e}"))?;
    let opts = Options {
        data_dir: dir,
        kernel: kernel_config(file),
        hub: HubConfig::default(),
        server: ServerConfig::default(),
        tick: Duration::from_millis(250),
        credential_poll: Duration::from_secs(2),
        latch: FailStop::process(),
        clock: system_clock(),
        diagnostics: Arc::new(report),
    };
    let daemon = Daemon::start(opts, Box::new(nolauncher::effects)).map_err(|e| e.to_string())?;
    eprintln!(
        "mitzo-kerneld: epoch {} on {}",
        daemon.report().epoch,
        daemon.socket().display()
    );
    // Runs until the kernel latches fail-stop; launchd stops it otherwise.
    while !daemon.failing() {
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("the kernel latched fail-stop on a failed durable write".into())
}

fn credential(args: &[String], dir: PathBuf) -> Result<(), String> {
    let store = Store::new(&dir);
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    match args.first().map(String::as_str) {
        Some("add") => {
            let caller = args.get(1).ok_or("credential add CALLER")?;
            let (id, secret) = store.add(caller).map_err(|e| e.to_string())?;
            println!("credential {id} for {caller}");
            println!("{secret}");
            eprintln!("Shown once. Give it to the caller's process; it is not kept.");
            Ok(())
        }
        Some("list") => {
            for e in store.list().map_err(|e| e.to_string())? {
                println!("{}\t{}", e.id, e.caller);
            }
            Ok(())
        }
        Some("remove") => {
            let id: u64 = args
                .get(1)
                .ok_or("credential remove ID")?
                .parse()
                .map_err(|_| "ID is a number")?;
            let e = store.remove(id).map_err(|e| e.to_string())?;
            println!("removed credential {} for {}", e.id, e.caller);
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => data_dir(&args).and_then(serve),
        Some("credential") => data_dir(&args).and_then(|d| credential(&args[1..], d)),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("mitzo-kerneld: {why}");
            ExitCode::FAILURE
        }
    }
}
