//! Temporary projects, running `plcctl`, and a PLC stub.

#![allow(dead_code)] // each test file uses a part of this

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub const MACHINE: &str = "[plc]\nname = \"Demo\"\nscan_period_us = 1000\n";
pub const SOURCE: &str = "PROGRAM Main
VAR
    Count : INT;
    Edge : R_TRIG;
END_VAR
    %QX0.0 := %IX0.0;
    Edge(CLK := %IX0.0);
    IF Edge.Q THEN Count := Count + 1; END_IF;
END_PROGRAM
";
pub const PASSING: &str = "name = \"follows the input\"\n[[step]]\n\
                           set = { \"%IX0.0\" = true }\n\
                           expect = { \"%QX0.0\" = true, \"Main.Count\" = 1 }\n";
pub const FAILING: &str = "name = \"wrong on purpose\"\n[[step]]\nrun_ms = 5\n\
                           expect = { \"%QX0.0\" = true }\n";

/// A folder that is removed when the test ends.
pub struct Folder(PathBuf);

impl Folder {
    pub fn empty() -> Folder {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "plcctl-test-{}-{}-{}",
            std::process::id(),
            time.as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Folder(path)
    }

    /// A project that passes `check`, without tests.
    pub fn project() -> Folder {
        let folder = Folder::empty();
        folder.write("machine.toml", MACHINE);
        folder.write("src/main.st", SOURCE);
        folder
    }

    /// A project with one passing test.
    pub fn tested() -> Folder {
        let folder = Folder::project();
        folder.write("tests/follow.toml", PASSING);
        folder
    }

    pub fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn arg(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    /// Stdout as exactly one JSON document.
    pub fn json(&self) -> Value {
        assert_eq!(self.stdout.lines().count(), 1, "{}", self.stdout);
        serde_json::from_str(&self.stdout).unwrap_or_else(|e| panic!("{e}: {}", self.stdout))
    }
}

pub fn plcctl(args: &[&str]) -> Run {
    plcctl_with(args, &[])
}

/// With these variables of the environment.
pub fn plcctl_with(args: &[&str], variables: &[(&str, &str)]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_plcctl"))
        .args(args)
        .envs(variables.iter().copied())
        .output()
        .unwrap();
    Run {
        code: output.status.code().unwrap(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

#[derive(Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
}

/// A PLC that records every request and answers what the handler says.
pub struct Stub {
    pub url: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Stub {
    pub fn start(handler: impl Fn(&Request) -> (u16, String) + Send + 'static) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        // The thread ends with the test process.
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve(stream, &handler, &seen);
            }
        });
        Stub { url, requests }
    }

    /// The requests so far, as `METHOD path body`.
    pub fn seen(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .map(|r| {
                let body = String::from_utf8_lossy(&r.body);
                format!("{} {} {body}", r.method, r.path)
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    /// The body of the last program that was sent.
    pub fn program(&self) -> Vec<u8> {
        let requests = self.requests.lock().unwrap();
        let sent = requests.iter().rev().find(|r| r.path == "/api/program");
        sent.unwrap().body.clone()
    }
}

fn serve(
    stream: TcpStream,
    handler: &dyn Fn(&Request) -> (u16, String),
    seen: &Mutex<Vec<Request>>,
) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut words = line.split_whitespace().map(str::to_string);
    let (Some(method), Some(path)) = (words.next(), words.next()) else {
        return;
    };
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let request = Request { method, path, body };
    let (status, answer) = handler(&request);
    seen.lock().unwrap().push(request);
    let response = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    );
    reader.into_inner().write_all(response.as_bytes()).unwrap();
}
