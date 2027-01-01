//! The pipe to the judge: one JSON message to a line.

use std::io::{self, BufRead, BufReader, Stdin, Stdout, Write};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::wire::{Ask, Call};

/// The process's input and output. Its clones share them: the kernel's ports
/// each hold one, and the kernel runs on one thread, so one message is never
/// written into another.
#[derive(Debug, Clone)]
pub struct Pipe(Arc<Mutex<Ends>>);

#[derive(Debug)]
struct Ends {
    input: BufReader<Stdin>,
    output: Stdout,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answered<T> {
    answer: T,
}

impl Pipe {
    /// The process's standard input and output.
    pub fn stdio() -> Self {
        Self(Arc::new(Mutex::new(Ends {
            input: BufReader::new(io::stdin()),
            output: io::stdout(),
        })))
    }

    fn ends(&self) -> MutexGuard<'_, Ends> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The judge's next call, or `None` once its end is closed.
    pub fn call(&self) -> Result<Option<Call>, String> {
        let Some(line) = self.ends().line()? else {
            return Ok(None);
        };
        serde_json::from_str(&line)
            .map(Some)
            .map_err(|e| format!("a call could not be read: {e}"))
    }

    /// Write one message.
    pub fn write(&self, message: &Value) -> Result<(), String> {
        self.ends().write(message)
    }

    /// Use a port: write the ask and wait for the judge's answer.
    ///
    /// A port cannot report that its judge has gone, and a kernel must not go
    /// on with an answer nobody gave, so a broken pipe ends the process.
    pub fn ask<T: DeserializeOwned>(&self, ask: &Ask<'_>) -> T {
        let answered = self.exchange(ask);
        answered.unwrap_or_else(|why| {
            eprintln!("mitzo-kernel-seam: {why}");
            std::process::exit(3)
        })
    }

    fn exchange<T: DeserializeOwned>(&self, ask: &Ask<'_>) -> Result<T, String> {
        let mut ends = self.ends();
        ends.write(&json!({ "ask": ask }))?;
        let line = ends
            .line()?
            .ok_or_else(|| "the judge closed the pipe with an ask open".to_owned())?;
        serde_json::from_str::<Answered<T>>(&line)
            .map(|a| a.answer)
            .map_err(|e| format!("an answer could not be read: {e}"))
    }
}

impl Ends {
    fn line(&mut self) -> Result<Option<String>, String> {
        let mut line = String::new();
        match self.input.read_line(&mut line) {
            Ok(0) => Ok(None),
            Ok(_) => Ok(Some(line)),
            Err(e) => Err(format!("the pipe could not be read: {e}")),
        }
    }

    fn write(&mut self, message: &Value) -> Result<(), String> {
        let mut out = self.output.lock();
        writeln!(out, "{message}")
            .and_then(|()| out.flush())
            .map_err(|e| format!("the pipe could not be written: {e}"))
    }
}
