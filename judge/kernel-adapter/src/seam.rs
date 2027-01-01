//! The kernel's process, and the JSON lines spoken with it.
//!
//! Everything it writes is untrusted input: a line is bounded, an answer has a
//! deadline, and what it printed is shown escaped and cut short.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};

/// The longest the kernel may take to write its next line.
const PATIENCE: Duration = Duration::from_secs(60);
/// The longest line it may write.
const LINE: u64 = 64 << 20;
/// How much of what it prints is kept.
const PRINTED: u64 = 4 << 10;

/// How to start the kernel: its seam, or a sandbox that runs the seam.
#[derive(Debug, Clone)]
pub struct SeamCommand {
    program: OsString,
    args: Vec<OsString>,
}

impl SeamCommand {
    /// Run `program`.
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    /// With one more argument.
    #[must_use]
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }
}

/// A running kernel process. It is killed when dropped.
#[derive(Debug)]
pub struct Seam {
    child: Child,
    input: ChildStdin,
    lines: Receiver<Result<String, String>>,
    printed: Option<JoinHandle<String>>,
}

impl Seam {
    /// Start the process.
    pub fn start(command: &SeamCommand) -> Result<Self, String> {
        let mut child = Command::new(&command.program)
            .args(&command.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("the kernel's process did not start: {e}"))?;
        let (Some(input), Some(output), Some(errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            unreachable!("all three are piped")
        };
        // One message is answered before the next is written, so more than a
        // few lines waiting means the process does not keep to the protocol.
        let (send, lines) = sync_channel(4);
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            loop {
                let line = read_line(&mut output);
                let last = line.is_err();
                if send.send(line).is_err() || last {
                    return;
                }
            }
        });
        let printed = std::thread::spawn(move || {
            let mut errors = errors;
            let mut kept = Vec::new();
            // What is past the bound is still read, so that a process that
            // prints a lot is never stopped by a full pipe.
            let read = errors
                .by_ref()
                .take(PRINTED)
                .read_to_end(&mut kept)
                .and_then(|_| std::io::copy(&mut errors, &mut std::io::sink()));
            let mut shown = String::from_utf8_lossy(&kept).escape_debug().to_string();
            if let Err(e) = read {
                shown.push_str(&format!(" (and then it could not be read: {e})"));
            }
            shown
        });
        Ok(Self {
            child,
            input,
            lines,
            printed: Some(printed),
        })
    }

    /// Make one call, answering each of the kernel's asks with `answer` until
    /// it returns.
    pub fn call(
        &mut self,
        call: &Value,
        mut answer: impl FnMut(&Value) -> Result<Value, String>,
    ) -> Result<Value, String> {
        self.write(call)?;
        loop {
            let mut message = self.read()?;
            if let Some(ask) = message.get("ask") {
                let answer = answer(ask)?;
                self.write(&json!({ "answer": answer }))?;
            } else if let Some(returned) = message.get_mut("return") {
                return Ok(returned.take());
            } else {
                return Err(self.ended("the kernel wrote a line that is neither ask nor return"));
            }
        }
    }

    fn write(&mut self, message: &Value) -> Result<(), String> {
        let written = writeln!(self.input, "{message}").and_then(|()| self.input.flush());
        written.map_err(|e| self.ended(&format!("the kernel's process takes no input: {e}")))
    }

    fn read(&mut self) -> Result<Value, String> {
        let line = match self.lines.recv_timeout(PATIENCE) {
            Ok(Ok(line)) => line,
            Ok(Err(why)) => return Err(self.ended(&why)),
            Err(RecvTimeoutError::Timeout) => {
                return Err(self.ended("the kernel did not answer in time"));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(self.ended("the kernel's process has ended"));
            }
        };
        serde_json::from_str(&line)
            .map_err(|e| self.ended(&format!("the kernel wrote a line that is not JSON: {e}")))
    }

    /// Stop the process and say why, with what it printed.
    fn ended(&mut self, why: &str) -> String {
        self.kill();
        match self.printed.take().map(JoinHandle::join) {
            Some(Ok(printed)) if !printed.is_empty() => format!("{why}; it printed: {printed}"),
            _ => why.to_owned(),
        }
    }

    fn kill(&mut self) {
        // A process that has already ended cannot be killed, and that is all
        // this wants.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Seam {
    fn drop(&mut self) {
        self.kill();
    }
}

fn read_line(from: &mut impl BufRead) -> Result<String, String> {
    let mut line = String::new();
    match from.by_ref().take(LINE).read_line(&mut line) {
        Ok(0) => Err("the kernel's process has ended".to_owned()),
        Ok(_) if line.ends_with('\n') => Ok(line),
        Ok(_) => Err("the kernel wrote a line that does not end, or is too long".to_owned()),
        Err(e) => Err(format!("the kernel's output could not be read: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(script: &str) -> Result<Value, String> {
        let command = SeamCommand::new("/bin/sh").arg("-c").arg(script);
        let mut seam = Seam::start(&command)?;
        seam.call(&json!({ "call": "x" }), |ask| Ok(json!([ask])))
    }

    #[test]
    fn a_call_answers_each_ask_and_ends_with_the_return() {
        let script = r#"read call; echo '{"ask": 1}'; read a; echo "{\"return\": $a}""#;
        assert_eq!(run(script), Ok(json!({ "answer": [1] })));
    }

    #[test]
    fn a_process_that_ends_or_talks_nonsense_is_an_error_with_what_it_printed() {
        let ended = run("read call; echo oops >&2").unwrap_err();
        assert!(ended.contains("ended") && ended.contains("oops"), "{ended}");
        for script in ["read call; echo hello", r#"read call; echo '{"other": 1}'"#] {
            assert!(run(script).is_err(), "{script}");
        }
    }

    #[test]
    fn what_it_prints_is_escaped() {
        let shown = run(r"read call; printf '\033[31m::error::x' >&2").unwrap_err();
        assert!(!shown.contains('\u{1b}'), "{shown}");
    }
}
