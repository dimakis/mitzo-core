//! `mitzo-relay`: run one session's relay as a child of the kernel.
//!
//! ```text
//! mitzo-relay --name NAME --budget N --model ID [--model ID ...] [--profile NAME] [--beta VALUE]
//!     [--tool-type TYPE] [--field NAME] [--block-type TYPE] [--source-type TYPE]
//!     [--anthropic-header NAME] [--access-log PATH]
//! ```
//!
//! Each repeatable flag widens the default-deny request policy
//! ([`mitzo_relay::RequestPolicy`]); with none, the relay accepts only the
//! listed models, user-defined tools, inline content and no betas.
//!
//! The arguments carry no secret. The enrolment arrives on standard input,
//! which must be a pipe or socket:
//!
//! ```text
//! mitzo-relay-enrolment 1
//! kind oauth-bearer|api-key
//! expires-at UNIX-SECONDS|none
//! stand-in 64-LOWER-HEX
//! credential VALUE
//! end
//! ```
//!
//! On success the relay prints `READY <port>` on standard output. It stops
//! when standard input reaches end of file, so it does not outlive the kernel.
//!
//! Exit codes: 0 stopped by end of input; 2 refused (usage, enrolment or a
//! non-pipe input); 3 could not start. Diagnostics on standard error are fixed
//! messages with stable codes; they never contain an enrolled value.

use mitzo_relay::{
    Credential, CredentialKind, EnrolError, JsonLinesLog, Relay, RelayConfig, RequestPolicy,
    StandIn, SystemClock, Upstream,
};
use std::io::{self, BufRead, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::FileTypeExt;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Largest enrolment accepted on standard input.
const MAX_ENROLMENT: u64 = 16 * 1024;

struct Args {
    name: String,
    budget: u64,
    policy: RequestPolicy,
    access_log: Option<String>,
}

const USAGE: &str = "mitzo-relay --name NAME --budget N --model ID [--model ID ...] [--profile NAME] \
[--beta VALUE] [--tool-type TYPE] [--field NAME] [--block-type TYPE] [--source-type TYPE] \
[--anthropic-header NAME] [--access-log PATH]";

fn usage(code: &str) -> ExitCode {
    eprintln!("mitzo-relay: refused ({code}). Usage: {USAGE}");
    ExitCode::from(2)
}

fn parse_args() -> Result<Args, &'static str> {
    let mut it = std::env::args().skip(1);
    let (mut name, mut budget, mut access_log) = (None, None, None);
    let mut policy = RequestPolicy::new(&[]);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or("usage_value_missing");
        match a.as_str() {
            "--name" => name = Some(value()?),
            "--budget" => {
                budget = Some(
                    value()?
                        .parse::<u64>()
                        .map_err(|_| "usage_budget_invalid")?,
                )
            }
            "--model" => policy.models.push(value()?),
            "--profile" => {
                let w = mitzo_relay::policy::profile(&value()?).ok_or("usage_profile_unknown")?;
                policy = policy.clone().apply(w);
            }
            "--beta" => policy.betas.push(value()?),
            "--tool-type" => policy.tool_types.push(value()?),
            "--field" => policy.extra_fields.push(value()?),
            "--block-type" => policy.extra_block_types.push(value()?),
            "--source-type" => policy.extra_source_types.push(value()?),
            "--anthropic-header" => policy
                .extra_anthropic_headers
                .push(value()?.to_ascii_lowercase()),
            "--access-log" => access_log = Some(value()?),
            // Unknown flags, including any attempt to pass a credential, are refused.
            _ => return Err("usage_unknown_argument"),
        }
    }
    if policy.models.is_empty() {
        return Err("usage_model_missing");
    }
    Ok(Args {
        name: name.ok_or("usage_name_missing")?,
        budget: budget.ok_or("usage_budget_missing")?,
        policy,
        access_log,
    })
}

/// Standard input must be a pipe or a socket: never a terminal or a file,
/// which could leave the credential on disk or in a shell's history.
fn stdin_is_pipe() -> bool {
    let Ok(fd) = io::stdin().as_fd().try_clone_to_owned() else {
        return false;
    };
    match std::fs::File::from(fd).metadata() {
        Ok(m) => m.file_type().is_fifo() || m.file_type().is_socket(),
        Err(_) => false,
    }
}

#[derive(Debug)]
enum FrameError {
    Syntax,
    Enrol(EnrolError),
    StandIn,
}

impl FrameError {
    fn code(&self) -> &'static str {
        match self {
            FrameError::Syntax => "enrolment_syntax",
            FrameError::Enrol(e) => e.code(),
            FrameError::StandIn => "stand_in_invalid",
        }
    }
}

/// Read one field line `key value`, zeroed on drop.
fn field(r: &mut impl BufRead, key: &str) -> Result<Zeroizing<String>, FrameError> {
    let mut line = Zeroizing::new(String::new());
    r.read_line(&mut line).map_err(|_| FrameError::Syntax)?;
    let value = line.strip_suffix('\n').ok_or(FrameError::Syntax)?;
    let value = value
        .strip_prefix(key)
        .and_then(|v| v.strip_prefix(' '))
        .ok_or(FrameError::Syntax)?;
    Ok(Zeroizing::new(value.to_string()))
}

fn read_enrolment(r: &mut impl BufRead) -> Result<(StandIn, Credential), FrameError> {
    let mut header = String::new();
    r.read_line(&mut header).map_err(|_| FrameError::Syntax)?;
    if header != "mitzo-relay-enrolment 1\n" {
        return Err(FrameError::Syntax);
    }
    let kind = CredentialKind::parse(&field(r, "kind")?).map_err(FrameError::Enrol)?;
    let expires = field(r, "expires-at")?;
    let expires_at = match expires.as_str() {
        "none" => None,
        s if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            let secs: u64 = s.parse().map_err(|_| FrameError::Syntax)?;
            Some(
                UNIX_EPOCH
                    .checked_add(Duration::from_secs(secs))
                    .ok_or(FrameError::Syntax)?,
            )
        }
        _ => return Err(FrameError::Syntax),
    };
    let stand_in = StandIn::parse(&field(r, "stand-in")?).map_err(|_| FrameError::StandIn)?;
    let value = field(r, "credential")?;
    let credential = Credential::enrol(kind, value.as_bytes(), expires_at, SystemTime::now())
        .map_err(FrameError::Enrol)?;
    let mut end = String::new();
    r.read_line(&mut end).map_err(|_| FrameError::Syntax)?;
    if end != "end\n" {
        return Err(FrameError::Syntax);
    }
    Ok((stand_in, credential))
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(code) => return usage(code),
    };
    if !stdin_is_pipe() {
        eprintln!("mitzo-relay: refused: the enrolment must arrive on a pipe (stdin_not_pipe)");
        return ExitCode::from(2);
    }
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let (stand_in, credential) = {
        let mut limited = (&mut input).take(MAX_ENROLMENT);
        match read_enrolment(&mut limited) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("mitzo-relay: refused: invalid enrolment ({})", e.code());
                return ExitCode::from(2);
            }
        }
    };

    let log: Arc<dyn mitzo_relay::AccessLog> = match &args.access_log {
        Some(p) => match JsonLinesLog::open(std::path::Path::new(p)) {
            Ok(l) => Arc::new(l),
            Err(_) => {
                eprintln!("mitzo-relay: could not open the access log (access_log_open_failed)");
                return ExitCode::from(3);
            }
        },
        None => Arc::new(StderrLog),
    };
    let mut config = RelayConfig::new(
        &args.name,
        stand_in,
        credential,
        Upstream::anthropic(),
        args.budget,
        args.policy,
    );
    config.clock = Arc::new(SystemClock);
    let relay = match Relay::bind(config, log) {
        Ok(r) => r,
        Err(e) => {
            // Bind errors carry only fixed codes or OS error kinds.
            eprintln!("mitzo-relay: could not start ({:?}: {})", e.kind(), e);
            return ExitCode::from(3);
        }
    };
    let handle = match relay.spawn() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("mitzo-relay: could not start ({:?})", e.kind());
            return ExitCode::from(3);
        }
    };
    {
        let mut out = io::stdout().lock();
        if writeln!(out, "READY {}", handle.local_addr().port())
            .and_then(|_| out.flush())
            .is_err()
        {
            eprintln!("mitzo-relay: could not report readiness (ready_write_failed)");
            return ExitCode::from(3);
        }
    }
    // Run until the kernel closes our input.
    let mut sink = [0u8; 256];
    loop {
        match input.read(&mut sink) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    handle.shutdown();
    ExitCode::SUCCESS
}

/// Access records as JSON lines on standard error.
#[derive(Debug)]
struct StderrLog;

impl mitzo_relay::AccessLog for StderrLog {
    fn record(&self, relay: &str, r: &mitzo_relay::AccessRecord) {
        eprintln!("{}", r.to_json(relay));
    }
}
