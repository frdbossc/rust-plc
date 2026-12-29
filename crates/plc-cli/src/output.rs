//! What a command prints and how it ends.

use std::io::{self, Write};
use std::process::ExitCode;

use serde::Serialize;
use serde_json::{Map, Value};

const FAILED: u8 = 1;
const WRONG_USAGE: u8 = 2;

/// The result of one command. Human output goes to `stdout` and `stderr`; with `--json`,
/// stdout gets the fields instead.
#[derive(Default)]
pub struct Outcome {
    code: u8,
    fields: Map<String, Value>,
    stdout: String,
    stderr: String,
}

impl Outcome {
    pub fn ok() -> Outcome {
        Outcome::default()
    }

    /// Exit code 1.
    pub fn failed(message: impl Into<String>) -> Outcome {
        Outcome::ok().fail(message)
    }

    /// Exit code 2.
    pub fn usage(message: impl Into<String>) -> Outcome {
        let mut outcome = Outcome::failed(message);
        outcome.code = WRONG_USAGE;
        outcome
    }

    /// Exit code 2 with a text for stderr that is already complete.
    pub fn usage_printed(text: String) -> Outcome {
        Outcome {
            code: WRONG_USAGE,
            stderr: text,
            ..Outcome::default()
        }
    }

    /// Marks the command as failed and keeps what it has so far.
    pub fn fail(mut self, message: impl Into<String>) -> Outcome {
        let message = message.into();
        self.code = FAILED;
        self.note(&format!("error: {message}"));
        self.field("error", message)
    }

    pub fn field(mut self, key: &str, value: impl Serialize) -> Outcome {
        // Our own types always turn into JSON; NaN becomes null.
        let value = serde_json::to_value(value).unwrap_or(Value::Null);
        self.fields.insert(key.to_string(), value);
        self
    }

    /// Adds a line for people on stdout.
    pub fn text(mut self, line: impl AsRef<str>) -> Outcome {
        push_line(&mut self.stdout, line.as_ref());
        self
    }

    /// Adds a line on stderr.
    pub fn note(&mut self, line: &str) {
        push_line(&mut self.stderr, line);
    }

    /// Why the command failed.
    pub fn error(&self) -> Option<&str> {
        self.fields.get("error")?.as_str()
    }

    /// What `--json` prints.
    pub fn document(&self) -> Value {
        let mut document = Map::new();
        document.insert("ok".to_string(), Value::Bool(self.code == 0));
        document.extend(self.fields.clone());
        Value::Object(document)
    }

    /// Writes the output. A closed pipe is not an error.
    pub fn emit(self, json: bool) -> ExitCode {
        let stdout = if json {
            format!("{}\n", self.document())
        } else {
            self.stdout
        };
        // The results first, so that a closing error line ends up below them.
        let _ = io::stdout().write_all(stdout.as_bytes());
        let _ = io::stderr().write_all(self.stderr.as_bytes());
        ExitCode::from(self.code)
    }
}

fn push_line(buffer: &mut String, line: &str) {
    buffer.push_str(line.trim_end_matches('\n'));
    buffer.push('\n');
}
