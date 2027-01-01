//! The real kernel, with every one of its ports on a pipe.
//!
//! The judge starts this program and speaks JSON lines with it, one message
//! to a line. The judge holds the storage, the clock, the random source and
//! every scripted party; this process holds the kernel and nothing else. It
//! opens no file and no socket, and reads no clock.
//!
//! One exchange runs at a time:
//!
//! 1. the judge writes a [`Call`](wire::Call), which is one method of the
//!    kernel;
//! 2. while the kernel runs, each use of a port is written as an
//!    [`Ask`](wire::Ask) (`{"ask": ...}`), and the judge answers it
//!    (`{"answer": ...}`) before the kernel goes on;
//! 3. the method's result is written as `{"return": ...}`.
//!
//! The program decides nothing. What a call means, and whether an answer is
//! right, is the judge's business; see `judge/kernel-adapter/README.md`.
//!
//! It exits when its input ends, and with a failure as soon as a message
//! cannot be read: a judge that no longer understands the kernel's ports must
//! not get a result out of them.

mod pipe;
mod ports;
mod wire;

use std::process::ExitCode;

use mitzo_journal::FailStop;
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::record::Admitted;
use mitzo_kernel::{Answer, Kernel, Refusal, StartError};
use serde_json::{Value, json};

use pipe::Pipe;
use ports::PipeStorage;
use wire::Call;

fn main() -> ExitCode {
    let pipe = Pipe::stdio();
    let mut kernel = None;
    loop {
        let call = match pipe.call() {
            Ok(Some(call)) => call,
            Ok(None) => return ExitCode::SUCCESS,
            Err(why) => return stop(&why),
        };
        let returned = match perform(&pipe, &mut kernel, call) {
            Ok(value) => value,
            Err(why) => return stop(&why),
        };
        if let Err(why) = pipe.write(&json!({ "return": returned })) {
            return stop(&why);
        }
    }
}

fn stop(why: &str) -> ExitCode {
    eprintln!("mitzo-kernel-seam: {why}");
    ExitCode::from(2)
}

/// One method of the kernel, and what it returned.
fn perform(
    pipe: &Pipe,
    kernel: &mut Option<Kernel<PipeStorage>>,
    call: Call,
) -> Result<Value, String> {
    if let Call::Start { config, now } = call {
        if kernel.is_some() {
            return Err("a process runs one kernel, and it has started".to_owned());
        }
        let started = Kernel::start(
            PipeStorage::new(pipe.clone()),
            DataDirLock::simulated(),
            FailStop::isolated(),
            config.into_config()?,
            ports::all(pipe),
            now,
        );
        return Ok(match started {
            Ok((started, report)) => {
                *kernel = Some(started);
                json!({ "ok": {
                    "epoch": report.epoch,
                    "torn_tail": report.torn_tail,
                    "self_test": report.self_test.passed,
                } })
            }
            Err(why) => json!({ "not_started": {
                "code": start_code(&why),
                "detail": why.to_string(),
            } }),
        });
    }
    let kernel = kernel
        .as_mut()
        .ok_or_else(|| "the kernel has not started".to_owned())?;
    let result = match call {
        Call::Start { .. } => unreachable!("handled above"),
        Call::Command { caller, raw, now } => kernel
            .command(&caller.into_caller(), raw.as_bytes(), now)
            .map(answer),
        Call::Harness {
            session,
            instance,
            event,
            now,
        } => done(kernel.harness(session, instance, event.into_event(), now)),
        Call::Provider {
            provider,
            connection,
            message,
            now,
        } => done(kernel.provider(&provider, connection, message.into_message(), now)),
        Call::Tick { now } => done(kernel.tick(now)),
        Call::LaunchFailed {
            session,
            instance,
            now,
        } => done(kernel.launch_failed(session, instance, now)),
        Call::ContainmentReturned {
            session,
            instance,
            outcome,
            now,
        } => done(kernel.containment_returned(session, instance, outcome.into_outcome(), now)),
        Call::RelayFailed { session, now } => done(kernel.relay_failed(session, now)),
        Call::TransportReady { session, dest } => done(kernel.transport_ready(session, &dest)),
        Call::Session { session } => Ok(kernel.state().sessions.get(&session).map_or(
            Value::Null,
            |s| json!({ "revision": s.revision, "policy": s.policy, "instance": s.instance }),
        )),
        Call::Counts {} => Ok(kernel
            .diagnostic_counts()
            .iter()
            .map(|((stage, code), n)| json!({ "stage": stage, "code": code, "count": n }))
            .collect()),
    };
    let mut returned = match result {
        Ok(value) => json!({ "ok": value }),
        Err(refusal) => json!({ "refused": refusal }),
    };
    returned["failed"] = Value::Bool(kernel.failed().is_some());
    Ok(returned)
}

fn done(result: Result<(), Refusal>) -> Result<Value, Refusal> {
    result.map(|()| Value::Null)
}

fn answer(answer: Answer) -> Value {
    let (kind, receipt) = match answer {
        Answer::Admitted(receipt) => ("admitted", receipt),
        Answer::Duplicate(receipt) => ("duplicate", receipt),
        Answer::NoEffect => return json!({ "answer": "no_effect" }),
    };
    let session = match receipt.admitted {
        Admitted::Opened { session } => Some(session),
        Admitted::Applied => None,
    };
    json!({ "answer": kind, "session": session })
}

fn start_code(why: &StartError) -> &'static str {
    match why {
        StartError::Untrusted(_) => "untrusted",
        StartError::StorageFailed(_) => "storage_failed",
        StartError::Recovery(_) => "recovery",
        StartError::Config(_) => "config",
        StartError::NoRoom { .. } => "no_room",
    }
}
