//! `mitzo-services`: the Mitzo application's services process (application
//! spec, `docs/app.md` sections 3.1 and 3.4; MVP 2 slice P1).
//!
//! ```text
//! mitzo-services serve --config FILE
//! mitzo-services tools
//! ```
//!
//! `serve` first runs itself again with a clean environment and no
//! inherited descriptor (see the `boundary` module). It then reads `FILE`
//! (see the `config` module), applies the services schema's migrations —
//! refusing to start against a store whose recorded versions it does not
//! know — starts every named service the file names, and listens on the
//! loopback control surface (see the `http` module).
//!
//! Stopping it stops no turn: each named service is stopped cleanly (its
//! feed session ends, its cursor stays), and nothing here has ever sent a
//! command to the kernel, in any name.
//!
//! `tools` prints the table of Mitzo's own tools (see the `tools` module) as
//! `kerneld.json` takes it, in `launcher.harness.mitzo_tools`. It reads no
//! configuration.

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use mitzo_services::boundary;
use mitzo_services::channel::{self, Channel, Server};
use mitzo_services::config::{self, Config};
use mitzo_services::http;
use mitzo_services::pull_requests::{Gateway, Github, Https, NoPushes, NotYet, Parts};
use mitzo_services::service::Registry;
use mitzo_services::stderr_diagnostics;
use mitzo_services::store::Store;
use mitzo_services::tools;
use tokio::signal::unix::{Signal, SignalKind, signal};

const USAGE: &str = "usage:
  mitzo-services serve --config FILE
  mitzo-services tools";

fn config_path(args: &[String]) -> Result<std::path::PathBuf, String> {
    let at = args
        .iter()
        .position(|a| a == "--config")
        .ok_or("--config is required")?;
    args.get(at + 1)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "--config needs a file".into())
}

async fn serve(mut cfg: Config) -> Result<(), String> {
    let diag = stderr_diagnostics();
    // Before anything starts, so a process that cannot be told to stop does
    // not run: launchd sends SIGTERM, and a terminal SIGINT.
    let mut terminate = stop_signal(SignalKind::terminate())?;
    let mut interrupt = stop_signal(SignalKind::interrupt())?;
    // The address is taken before the store is touched or a service starts,
    // so a second process started by mistake writes no cursor.
    let listener = tokio::net::TcpListener::bind(cfg.listen)
        .await
        .map_err(|e| format!("bind {}: {e}", cfg.listen))?;
    let store = Store::postgres(cfg.database.clone(), diag.clone());
    // Refuses a store whose recorded versions this build does not know. A
    // stop does not wait for it: what it has not committed is rolled back.
    tokio::select! {
        migrated = store.migrate() => migrated?,
        _ = terminate.recv() => return Ok(()),
        _ = interrupt.recv() => return Ok(()),
    }
    let gateway = Channel::new();
    // It ends with this function, and what it had not committed is rolled
    // back: the gateway sends it again.
    let mut served_gateway = tokio::task::JoinSet::new();
    if let Some(g) = cfg.gateway.take() {
        let listener = channel::listen(&g.socket).map_err(|e| format!("the channel: {e}"))?;
        eprintln!(
            "mitzo-services: the gateway's channel on {}",
            g.socket.display()
        );
        let server = Server::new(gateway.clone(), &g.credential, store.clone(), diag.clone());
        served_gateway.spawn(async move { server.serve(listener).await });
    }
    let mut registry = Registry::new(
        &cfg,
        cfg.timing(),
        store.clone(),
        tokio::runtime::Handle::current(),
        diag,
    );
    if let Some(credential) = cfg.pull_requests.take() {
        let parts = Parts {
            github: Github::new(Arc::new(Https::new()?), credential),
            copies: Arc::new(Gateway::new(gateway.clone(), store.clone())),
            pushes: Arc::new(NoPushes),
            wakes: Arc::new(NotYet),
        };
        registry = registry.with_pull_requests(parts, cfg.timing());
    }
    let registry = Arc::new(registry);
    // One that does not start is reported as a diagnostic.
    registry.start_all();
    for (name, status) in registry.statuses() {
        if status.running {
            eprintln!("mitzo-services: {name} started");
        }
    }
    let app = http::router(Arc::clone(&registry), store, gateway).into_make_service();
    eprintln!("mitzo-services: listening on {}", cfg.listen);
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        })
        .await;
    // Every named service is stopped cleanly and its thread joined, so a
    // stopped process leaves only stored cursors behind.
    tokio::task::spawn_blocking(move || registry.stop_all())
        .await
        .map_err(|e| format!("stop the named services: {e}"))?;
    served.map_err(|e| format!("serve: {e}"))
}

/// Listens for one of the signals that stop this process.
fn stop_signal(kind: SignalKind) -> Result<Signal, String> {
    signal(kind).map_err(|e| format!("listen for signal {}: {e}", kind.as_raw_value()))
}

fn main() -> ExitCode {
    if let Err(e) = mitzo_crypto_provider::check() {
        eprintln!("mitzo-services: {e}");
        return ExitCode::FAILURE;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => boundary::enter()
            .and_then(|()| config_path(&args))
            .and_then(|p| config::load(&p))
            .and_then(|cfg| {
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("start the runtime: {e}"))?
                    .block_on(serve(cfg))
            }),
        // Not `println`, which panics when its reader has gone.
        Some("tools") if args.len() == 1 => {
            writeln!(std::io::stdout(), "{:#}", tools::configured())
                .map_err(|e| format!("print the tools: {e}"))
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("mitzo-services: {why}");
            ExitCode::FAILURE
        }
    }
}
