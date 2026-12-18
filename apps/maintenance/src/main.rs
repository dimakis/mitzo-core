//! `mitzo-maintenance step --config FILE --model MODEL`
//!
//! Reads one request from stdin and runs one step (see the library).
//!
//! - **Exit 0**: stdout is one JSON object, `{"reply": "<the model's JSON
//!   object, as text>", "key": "...", "attempt": N, "reused": bool}`.
//! - **Exit 3**: the step gave no reply. The last stderr line is
//!   `{"code": "...", "detail": "..."}` with the step's stable code.
//! - **Exit 2**: usage or configuration. The same stderr form.
//!
//! No credential and no content is written to stderr.

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

use mitzo_maintenance::config;
use mitzo_maintenance::feed::SocketFeed;
use mitzo_maintenance::ports::socket_connector;
use mitzo_maintenance::{
    Exchange, Journal, ServiceConnection, Settings, Step, StepError, SystemClock,
};

const USAGE: &str = "usage: mitzo-maintenance step --config FILE --model MODEL < request";

fn fail(exit: u8, code: &str, detail: &str) -> ExitCode {
    eprintln!("{}", serde_json::json!({"code": code, "detail": detail}));
    ExitCode::from(exit)
}

fn args() -> Result<(PathBuf, String), String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.as_slice() {
        [step, c, config, m, model] if step == "step" && c == "--config" && m == "--model" => {
            Ok((PathBuf::from(config), model.clone()))
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    if let Err(e) = mitzo_crypto_provider::check() {
        return fail(2, "crypto_not_fips", &e.to_string());
    }
    let (path, model) = match args() {
        Ok(a) => a,
        Err(e) => return fail(2, "usage", &e),
    };
    let cfg = match config::load(&path) {
        Ok(c) => c,
        Err(e) => return fail(2, "config", &e),
    };
    if model != cfg.model {
        return fail(
            2,
            "model_mismatch",
            &format!("the session runs {}, not {model}", cfg.model),
        );
    }
    let mut request = String::new();
    if let Err(e) = std::io::stdin().read_to_string(&mut request) {
        return fail(2, "stdin", &e.to_string());
    }
    let exchange = match Exchange::open(&cfg.exchange) {
        Ok(x) => x,
        Err(e) => return fail(3, "exchange_io", &e.to_string()),
    };
    let mut journal = match Journal::open(&cfg.state_dir, &cfg.session.0.to_string()) {
        Ok(j) => j,
        Err(e) => {
            let e = StepError::Journal(e);
            return fail(3, e.code(), &e.to_string());
        }
    };
    // Both connect on first use: a reply already written is returned with
    // neither the kernel nor the feed. Each call is bounded by the deadline.
    let mut deliver = ServiceConnection::new(
        socket_connector(cfg.kernel_socket),
        cfg.service.clone(),
        cfg.kernel_credential,
        cfg.deadline,
    );
    let mut feed = SocketFeed::new(
        socket_connector(cfg.feed_socket),
        cfg.service,
        cfg.feed_credential,
        cfg.deadline,
    );
    let settings = Settings {
        session: cfg.session,
        deadline: cfg.deadline,
        resume_window: cfg.resume_window,
        poll: cfg.poll,
        stale_retries: 5,
    };
    let outcome = Step {
        settings,
        exchange: &exchange,
        deliver: &mut deliver,
        feed: &mut feed,
        clock: &SystemClock,
    }
    .run(&mut journal, &request);
    match outcome {
        Ok(o) => {
            println!(
                "{}",
                serde_json::json!({
                    "reply": o.reply,
                    "key": o.key.as_str(),
                    "attempt": o.attempt,
                    "reused": o.reused,
                })
            );
            ExitCode::SUCCESS
        }
        Err(e) => fail(3, e.code(), &e.to_string()),
    }
}
