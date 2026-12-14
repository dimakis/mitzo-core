//! `mitzo-gateway`: the Mitzo application's gateway.
//!
//! ```text
//! mitzo-gateway serve --config FILE
//! mitzo-gateway passphrase
//! ```
//!
//! `serve` reads `FILE` (see the `config` module), applies the login table's
//! migration, connects to the kernel daemon's socket as the owner, and
//! serves devices. Stopping it, or a device's going away, changes nothing at
//! the kernel.
//!
//! `passphrase` reads the owner's passphrase from standard input and prints
//! the hash to put in `passphrase_hash`.

use std::io::BufRead;
use std::process::ExitCode;
use std::sync::Arc;

use mitzo_client_transport::Client;
use mitzo_gateway::client_files::ClientFiles;
use mitzo_gateway::config::{self, Config};
use mitzo_gateway::http::{App, router};
use mitzo_gateway::kernel::Kernel;
use mitzo_gateway::logins::{Logins, PgLogins};
use mitzo_gateway::passphrase::PassphraseHash;
use mitzo_gateway::stderr_diagnostics;

const USAGE: &str = "usage:
  mitzo-gateway serve --config FILE
  mitzo-gateway passphrase";

fn config_path(args: &[String]) -> Result<std::path::PathBuf, String> {
    let at = args
        .iter()
        .position(|a| a == "--config")
        .ok_or("--config is required")?;
    args.get(at + 1)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "--config needs a file".into())
}

fn passphrase() -> Result<(), String> {
    eprintln!("Type the owner's passphrase and press return:");
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let line = line.trim_end_matches(['\r', '\n']);
    let hash = PassphraseHash::hash(line).map_err(|e| e.to_string())?;
    println!("{hash}");
    Ok(())
}

async fn serve(cfg: Config) -> Result<(), String> {
    let diag = stderr_diagnostics();
    let store = PgLogins::new(cfg.database.clone(), diag.clone());
    store.migrate().await.map_err(|e| e.to_string())?;
    let socket = cfg.kernel_socket.clone();
    let kernel = Kernel::new(
        Arc::new(move || Client::connect(&socket)),
        cfg.kernel_credential,
        diag.clone(),
    );
    let pump = kernel
        .start_subscription()
        .map_err(|e| format!("start the subscription: {e}"))?;
    let mut app = App::new(
        kernel,
        Logins::Postgres(store),
        cfg.passphrase,
        cfg.login_hours,
        diag,
    );
    if let Some(dir) = &cfg.client_dir {
        app.client = Some(ClientFiles::load(dir)?);
    }
    let app = Arc::new(app);
    let service = router(app).into_make_service();
    let handle = axum_server::Handle::new();
    let shutdown = handle.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            shutdown.shutdown();
        }
    });
    eprintln!("mitzo-gateway: listening on {}", cfg.listen);
    let served = match cfg.tls {
        Some(tls) => {
            let rustls = axum_server::tls_rustls::RustlsConfig::from_pem_file(&tls.cert, &tls.key)
                .await
                .map_err(|e| format!("tls: {e}"))?;
            axum_server::bind_rustls(cfg.listen, rustls)
                .handle(handle)
                .serve(service)
                .await
        }
        None => {
            axum_server::bind(cfg.listen)
                .handle(handle)
                .serve(service)
                .await
        }
    };
    tokio::task::spawn_blocking(move || pump.stop())
        .await
        .map_err(|e| e.to_string())?;
    served.map_err(|e| format!("serve: {e}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => config_path(&args)
            .and_then(|p| config::load(&p))
            .and_then(|cfg| {
                if rustls::crypto::ring::default_provider()
                    .install_default()
                    .is_err()
                {
                    return Err("a TLS provider was already installed".into());
                }
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?
                    .block_on(serve(cfg))
            }),
        Some("passphrase") => passphrase(),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("mitzo-gateway: {why}");
            ExitCode::FAILURE
        }
    }
}
