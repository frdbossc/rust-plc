//! A project in a temporary folder, a PLC that runs it, and a small HTTP client.
#![allow(dead_code)] // each test file uses a part of this

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use plc_rt::RtConfig;
use plc_runtime::bus::{BusKind, BusOptions};
use plc_runtime::host::State;
use plc_runtime::{Options, Runtime};
use plc_vm::Artifact;
use serde_json::{json, Value as Json};

/// Long enough for any PC. A test only waits this long when it fails.
pub const DEADLINE: Duration = Duration::from_secs(30);

/// 8 bytes or channels with nothing on.
pub const OFF: [i32; 8] = [0; 8];

/// Uses inputs, outputs, an edge, and all types.
pub const SOURCE: &str = "
VAR RETAIN
    Count : INT;
END_VAR
VAR
    Level : REAL;
    Enable : BOOL;
END_VAR
%QX0.0 := %IX0.0;
IF R_TRIG(0, %IX0.1) THEN
    Count := Count + 1;
END_IF;
Level := %IW1 * 0.5;
%QW1 := %IW1 + 1;
%QW2 := %ENC0;
";

pub const MACHINE: &str = r#"
[plc]
name = "Test_PLC"
scan_period_us = 5000

[[rack.slots]]
slot = 0
module = "CPU"

[[rack.slots]]
slot = 1
module = "EL1008"
role = "Digital input"
"#;

pub const TAGS: &str = r#"
[[tags]]
name = "Lamp.On"
address = "%QX0.0"
type = "BOOL"
comment = "A lamp"

[[tags]]
name = "count"
type = "INT"

[[tags]]
name = "Unused"
type = "REAL"
safety = true
"#;

/// A project folder that is removed at the end.
pub struct Project(PathBuf);

impl Project {
    /// Compiled and ready to run.
    pub fn new(source: &str) -> Self {
        let project = Self::with_artifact(source, &compile(source));
        fs::write(project.path().join("tags.toml"), TAGS).unwrap();
        project
    }

    /// `artifact` is a hand-made one. Its source hash is set to that of `source`.
    pub fn with_artifact(source: &str, artifact: &Artifact) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("plc-runtime-{}-{n}", std::process::id()));
        fs::create_dir_all(dir.join("build")).unwrap();
        let project = Self(dir);
        project.write("machine.toml", MACHINE.as_bytes());
        project.write("main.st", source.as_bytes());
        let hash = plc_vm::source_hash(source.as_bytes());
        let artifact = Artifact::new(artifact.program, artifact.symbols.clone(), hash);
        project.write("build/program.plcb", &artifact.encode());
        project
    }

    /// On the Modbus device at `address`.
    pub fn on_modbus(source: &str, address: SocketAddr) -> Self {
        let project = Self::new(source);
        let machine = format!(
            "[plc]\nname = \"P\"\nscan_period_us = 5000\nfieldbus = \"modbus\"\n\
             [[rack.slots]]\nslot = 0\nmodule = \"CPU\"\n\
             [[rack.slots]]\nslot = 1\nmodule = \"Modbus TCP\"\naddress_range = \"{address}\"\n"
        );
        project.write("machine.toml", machine.as_bytes());
        project
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn write(&self, name: &str, content: &[u8]) {
        fs::write(self.0.join(name), content).unwrap();
    }

    /// On the simulator, HTTP on a free port, and patient enough for a busy PC.
    pub fn options(&self) -> Options {
        Options {
            project: self.0.clone(),
            start: State::Run,
            period: None,
            bus: BusOptions {
                kind: Some(BusKind::Sim),
                interface: None,
                modbus_addr: None,
                max_bus_errors: 3,
                tx_rx_cpu_core: None,
            },
            rt: RtConfig {
                cpu_core: None,
                fifo_priority: None,
                lock_memory: false,
                prefault_stack_bytes: 0,
            },
            hw_watchdog: None,
            min_watchdog_timeout: DEADLINE,
            max_overruns: None,
            http: Some("127.0.0.1:0".to_string()),
            #[cfg(feature = "opcua")]
            opcua_port: None,
            retain_path: None,
        }
    }

    pub fn start(&self) -> Plc {
        Plc::start(self.options())
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn compile(source: &str) -> Artifact {
    plc_lang::compile(source).unwrap()
}

/// A program that never ends its scan, so it hits the step budget.
pub fn endless() -> Artifact {
    use plc_vm::{Op, VmProgram};
    let mut program = VmProgram::empty();
    program.push(Op::PushBool(true)).unwrap();
    program.push(Op::StoreDq { byte: 0, bit: 5 }).unwrap();
    program.push(Op::Jump(0)).unwrap();
    program.verify().unwrap();
    Artifact::new(program, Vec::new(), [0; 32])
}

pub struct Answer {
    pub status: u16,
    pub headers: String,
    pub text: String,
}

impl Answer {
    pub fn json(&self) -> Json {
        assert!(
            self.headers.contains("content-type: application/json"),
            "{}\n{}",
            self.headers,
            self.text
        );
        serde_json::from_str(&self.text).unwrap()
    }

    /// Checks the status and that the body is `{"error": text}`. Returns the text.
    #[track_caller]
    pub fn refused(&self, status: u16) -> String {
        assert_eq!(self.status, status, "{}", self.text);
        let body = self.json();
        assert_eq!(body.as_object().unwrap().len(), 1, "{body}");
        body["error"].as_str().unwrap().to_string()
    }

    #[track_caller]
    pub fn ok(&self) {
        assert_eq!(self.status, 200, "{}", self.text);
    }
}

/// Sends a request with exactly these headers, plus the length of the body.
pub fn send(at: SocketAddr, method: &str, path: &str, headers: &[&str], body: &[u8]) -> Answer {
    let mut stream = TcpStream::connect(at).unwrap();
    stream.set_read_timeout(Some(DEADLINE)).unwrap();
    let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    for header in headers {
        request += &format!("{header}\r\n");
    }
    request += &format!("Content-Length: {}\r\n\r\n", body.len());
    stream.write_all(request.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let answer = String::from_utf8(answer).unwrap();
    let (headers, text) = answer.split_once("\r\n\r\n").unwrap();
    Answer {
        status: headers[9..12].parse().unwrap(),
        headers: headers.to_ascii_lowercase(),
        text: text.to_string(),
    }
}

pub struct Plc {
    pub runtime: Runtime,
    pub address: SocketAddr,
}

impl Plc {
    pub fn start(options: Options) -> Self {
        let runtime = Runtime::start(options).unwrap();
        let address = runtime.http_address().unwrap();
        Self { runtime, address }
    }

    pub fn call(&self, method: &str, path: &str, body: &[u8]) -> Answer {
        let host = format!("Host: {}", self.address);
        send(self.address, method, path, &[&host], body)
    }

    #[track_caller]
    pub fn get(&self, path: &str) -> Json {
        let answer = self.call("GET", path, b"");
        answer.ok();
        answer.json()
    }

    pub fn put(&self, path: &str, body: Json) -> Answer {
        self.call("PUT", path, body.to_string().as_bytes())
    }

    pub fn post(&self, path: &str, body: Json) -> Answer {
        self.call("POST", path, body.to_string().as_bytes())
    }

    pub fn command(&self, name: &str) -> Answer {
        self.post("/api/command", json!({ "command": name }))
    }

    pub fn state(&self) -> String {
        self.get("/api/status")["state"]
            .as_str()
            .unwrap()
            .to_string()
    }

    pub fn variable(&self, name: &str) -> Json {
        self.get("/api/variables")
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == name)
            .unwrap_or_else(|| panic!("no variable {name}"))["value"]
            .clone()
    }

    #[track_caller]
    pub fn set_inputs(&self, inputs: Json) {
        self.put("/api/sim/inputs", inputs).ok();
    }

    /// Waits until `done` is true for the answer at `path`, and returns that answer.
    #[track_caller]
    pub fn wait_for(&self, path: &str, done: impl Fn(&Json) -> bool) -> Json {
        let start = Instant::now();
        loop {
            let answer = self.get(path);
            if done(&answer) {
                return answer;
            }
            assert!(start.elapsed() < DEADLINE, "still {answer}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Whether an event with this severity and text is in the log.
    pub fn has_event(&self, severity: &str, text: &str) -> bool {
        has_event(&self.get("/api/events"), severity, text)
    }
}

pub fn has_event(events: &Json, severity: &str, text: &str) -> bool {
    events
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["severity"] == severity && e["message"].as_str().unwrap().contains(text))
}
