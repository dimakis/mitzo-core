//! A scripted stand-in for `codex app-server` over stdio.
//!
//! It is not Codex. It reads the host's lines and replays a script of
//! Codex's lines, so the adapter can be tested over real pipes, without Codex
//! or a model.
//!
//! ```text
//! mitzo-fake-codex SCRIPT [LOG]
//! ```
//!
//! `SCRIPT` is a JSON array of steps, run in order:
//!
//! | Step | What it does |
//! |---|---|
//! | `{"expect": "METHOD"}` | Reads host lines until one is a request or notification with this method. Its `id`, if any, becomes `$id`. |
//! | `{"expect_answer": ID}` | Reads host lines until one is a response or error response with this id. |
//! | `{"send": VALUE}` | Writes VALUE as one line, every string `"$id"` in it replaced by the last `$id`. |
//! | `{"raw": "TEXT"}` | Writes TEXT as one line, as it is. |
//! | `{"sleep_ms": N}` | Waits N milliseconds. |
//! | `{"exit": N}` | Exits with code N. |
//! | `{"hang": true}` | Never writes again and never exits on its own. |
//!
//! When the script ends it reads until end of input and exits 0. A host line
//! that is not the one expected ends it with code 97 (and the line on
//! standard error); end of input while expecting a line, with code 98. A host
//! line that is not JSON is ignored, as Codex 0.171.0 ignores it. Every host
//! line read is appended to `LOG` when one is given, so a test can compare
//! what the adapter wrote.

use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::time::Duration;

use serde_json::Value;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(script) = args.get(1) else {
        eprintln!("usage: mitzo-fake-codex SCRIPT [LOG]");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(script).unwrap_or_else(|e| {
        eprintln!("{script}: {e}");
        std::process::exit(2)
    });
    let steps: Vec<Value> = serde_json::from_str(&text).unwrap_or_else(|e| {
        eprintln!("{script}: {e}");
        std::process::exit(2)
    });
    let mut fake = Fake {
        stdin: std::io::stdin().lock(),
        log: args.get(2).map(|p| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .unwrap_or_else(|e| {
                    eprintln!("{p}: {e}");
                    std::process::exit(2)
                })
        }),
        id: Value::Null,
    };
    for step in &steps {
        fake.run(step);
    }
    // Read to the end, so the host's last lines are logged.
    while fake.next_line().is_some() {}
    std::process::exit(0);
}

struct Fake<R: BufRead> {
    stdin: R,
    log: Option<std::fs::File>,
    /// The id of the last request expected.
    id: Value,
}

fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    // A closed output means the host is gone; there is no one to tell.
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

impl<R: BufRead> Fake<R> {
    fn run(&mut self, step: &Value) {
        if let Some(method) = step.get("expect").and_then(Value::as_str) {
            let msg = self.expect(|m| m.get("method").and_then(Value::as_str) == Some(method));
            self.id = msg.get("id").cloned().unwrap_or(Value::Null);
        } else if let Some(id) = step.get("expect_answer") {
            self.expect(|m| {
                m.get("method").is_none()
                    && m.get("id") == Some(id)
                    && (m.get("result").is_some() || m.get("error").is_some())
            });
        } else if let Some(v) = step.get("send") {
            emit(&self.substitute(v).to_string());
        } else if let Some(t) = step.get("raw").and_then(Value::as_str) {
            emit(t);
        } else if let Some(ms) = step.get("sleep_ms").and_then(Value::as_u64) {
            std::thread::sleep(Duration::from_millis(ms));
        } else if let Some(code) = step.get("exit").and_then(Value::as_i64) {
            std::process::exit(i32::try_from(code).unwrap_or(1));
        } else if step.get("hang").is_some() {
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        } else {
            eprintln!("unknown script step: {step}");
            std::process::exit(2);
        }
    }

    /// The next host line, logged; `None` at end of input.
    fn next_line(&mut self) -> Option<String> {
        let mut line = String::new();
        match self.stdin.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                let line = line.trim_end_matches(['\n', '\r']).to_string();
                if let Some(log) = &mut self.log {
                    let _ = writeln!(log, "{line}");
                    let _ = log.flush();
                }
                Some(line)
            }
        }
    }

    /// Reads until a JSON line that `want` accepts; exits on any other.
    fn expect(&mut self, want: impl Fn(&Value) -> bool) -> Value {
        loop {
            let Some(line) = self.next_line() else {
                eprintln!("end of input while expecting a line");
                std::process::exit(98);
            };
            // Codex ignores a line that is not JSON.
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if want(&msg) {
                return msg;
            }
            eprintln!("unexpected host line: {line}");
            std::process::exit(97);
        }
    }

    fn substitute(&self, v: &Value) -> Value {
        match v {
            Value::String(s) if s == "$id" => self.id.clone(),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.substitute(x)).collect()),
            Value::Object(m) => Value::Object(
                m.iter()
                    .map(|(k, x)| (k.clone(), self.substitute(x)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
}
