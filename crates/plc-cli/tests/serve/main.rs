//! `plcctl serve`: real requests to the real program. The numbers are the rules of
//! docs/design/serve.md.

#[path = "../common/mod.rs"]
mod common;

mod commands;
mod files;
mod guards;
mod plc;
#[cfg(unix)]
mod real_plc;
#[cfg(windows)]
mod windows;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Long enough for any PC. A test only waits this long when it fails.
const DEADLINE: Duration = Duration::from_secs(60);
/// Nothing listens here: the system gives this port to nobody.
const NO_PLC: &str = "http://127.0.0.1:1";

/// `plcctl serve` for a folder, until it is dropped.
pub struct Service {
    child: Child,
    pub address: SocketAddr,
    log: Arc<Mutex<String>>,
}

impl Service {
    pub fn start(project: &Path, plc: &str) -> Service {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plcctl"))
            .arg("serve")
            .arg(project)
            .args(["--port", "0", "--url", plc, "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        let lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let written = Arc::clone(&log);
        // Ends with the process.
        thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                written.lock().unwrap().push_str(&(line + "\n"));
            }
        });
        let mut line = String::new();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdout.read_line(&mut line).unwrap();
        let ready: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert_eq!((&ready["ok"], &ready["plc"]), (&json!(true), &json!(plc)));
        let address = ready["url"].as_str().unwrap().strip_prefix("http://");
        Service {
            child,
            address: address.unwrap().parse().unwrap(),
            log,
        }
    }

    pub fn send(&self, method: &str, path: &str, body: &str) -> Reply {
        self.send_with(method, path, "", body.as_bytes())
    }

    /// `headers` are whole lines.
    pub fn send_with(&self, method: &str, path: &str, headers: &str, body: &[u8]) -> Reply {
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n\
             {headers}\r\n",
            self.address,
            body.len()
        )
        .into_bytes();
        request.extend(body);
        self.raw(&request)
    }

    /// Sends exactly these bytes.
    pub fn raw(&self, request: &[u8]) -> Reply {
        let mut stream = self.connect();
        stream.write_all(request).unwrap();
        Reply::read(stream)
    }

    pub fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(self.address).unwrap();
        stream.set_read_timeout(Some(DEADLINE)).unwrap();
        stream
    }

    pub fn get(&self, path: &str) -> Reply {
        self.send("GET", path, "")
    }

    pub fn put(&self, path: &str, text: &str, hash: Option<&str>) -> Reply {
        let body = json!({ "text": text, "hash": hash }).to_string();
        self.send("PUT", &format!("/api/project/files/{path}"), &body)
    }

    /// The hash of a file, as the service gives it.
    pub fn hash(&self, path: &str) -> String {
        let reply = self.get(&format!("/api/project/files/{path}"));
        assert_eq!(reply.status, 200, "{path}: {}", reply.body);
        reply.json()["hash"].as_str().unwrap().to_string()
    }

    /// Waits until this is in the log.
    #[track_caller]
    pub fn logs(&self, text: &str) {
        let start = Instant::now();
        loop {
            let log = self.log.lock().unwrap().clone();
            if log.contains(text) {
                return;
            }
            assert!(start.elapsed() < DEADLINE, "no {text:?} in {log}");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Service {
    /// At once, whatever it is doing.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.kill();
    }
}

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    /// In small letters.
    pub head: String,
    pub body: String,
}

impl Reply {
    pub fn read(stream: TcpStream) -> Reply {
        Reply::read_any(stream).expect("no answer")
    }

    /// `None` when the service closed the connection without an answer.
    pub fn read_any(mut stream: TcpStream) -> Option<Reply> {
        let mut all = Vec::new();
        // A connection that breaks off gives what was sent so far.
        let _ = stream.read_to_end(&mut all);
        let all = String::from_utf8(all).unwrap();
        let (head, body) = all.split_once("\r\n\r\n")?;
        Some(Reply {
            status: head[9..12].parse().unwrap(),
            head: head.to_ascii_lowercase(),
            body: body.to_string(),
        })
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }

    pub fn error(&self) -> String {
        self.json()["error"].as_str().unwrap().to_string()
    }
}
