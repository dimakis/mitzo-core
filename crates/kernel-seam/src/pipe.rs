//! The pipe to the judge: one JSON message to a line.

use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::wire::{Ask, Call};

/// The judge's end of the input and the output. Its clones share them: the kernel's ports
/// each hold one, and the kernel runs on one thread, so one message is never
/// written into another.
#[derive(Debug, Clone)]
pub struct Pipe(Arc<Mutex<Ends>>);

struct Ends {
    input: Box<dyn BufRead + Send>,
    output: Box<dyn Write + Send>,
}

impl fmt::Debug for Ends {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ends").finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answered<T> {
    answer: T,
}

impl Pipe {
    /// The process's standard input and output.
    pub fn stdio() -> Self {
        Self::new(BufReader::new(io::stdin()), io::stdout())
    }

    /// Any other two ends.
    fn new(input: impl BufRead + Send + 'static, output: impl Write + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(Ends {
            input: Box::new(input),
            output: Box::new(output),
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
        let line = format!("{message}\n");
        self.output
            .write_all(line.as_bytes())
            .and_then(|()| self.output.flush())
            .map_err(|e| format!("the pipe could not be written: {e}"))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// What the program wrote.
    #[derive(Debug, Clone, Default)]
    pub struct Written(Arc<Mutex<Vec<u8>>>);

    impl Written {
        pub fn lines(&self) -> Vec<String> {
            let bytes = self.0.lock().unwrap().clone();
            let text = String::from_utf8(bytes).unwrap();
            assert!(
                text.is_empty() || text.ends_with('\n'),
                "a whole line: {text}"
            );
            text.lines().map(str::to_owned).collect()
        }
    }

    impl Write for Written {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A pipe to a judge that says `lines`, whatever it is asked.
    pub fn scripted(lines: &str) -> (Pipe, Written) {
        let written = Written::default();
        let input = io::Cursor::new(lines.to_owned().into_bytes());
        (Pipe::new(input, written.clone()), written)
    }

    #[test]
    fn an_ask_is_one_line_and_takes_one_answer() {
        let (pipe, written) = scripted("{\"answer\": \"judge\"}\n{\"call\": \"counts\"}\n");
        assert_eq!(pipe.exchange(&Ask::BackendKind), Ok("judge".to_owned()));
        assert_eq!(written.lines(), [r#"{"ask":{"port":"backend_kind"}}"#]);
        // The next line is the judge's next call, and then it is done.
        assert!(matches!(pipe.call(), Ok(Some(Call::Counts {}))));
        assert!(matches!(pipe.call(), Ok(None)));
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_never_taken_for_one() {
        for line in [
            "",
            "\n",
            "judge\n",
            "{\"answer\": 3}\n",
            "{\"answer\": \"judge\", \"and\": 1}\n",
            "{\"call\": \"counts\"}\n",
        ] {
            let (pipe, _) = scripted(line);
            let answer: Result<String, String> = pipe.exchange(&Ask::BackendKind);
            assert!(answer.is_err(), "{line:?}");
        }
    }
}
