//! A project in a temporary folder, a PLC that runs it, and a small HTTP client.
#![allow(dead_code)] // each test file uses a part of this

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use plc_core::{Fieldbus, PlcError};
use plc_lang::{Limits, SourceFile, TaskSpec};
use plc_rt::RtConfig;
use plc_runtime::bus::{BusKind, BusOptions};
use plc_runtime::state::State;
use plc_runtime::{Image, Options, Runtime};
use plc_vm::{source_hash, Artifact};
use serde_json::{json, Value as Json};

/// Long enough for any PC. A test only waits this long when it fails.
pub const DEADLINE: Duration = Duration::from_secs(30);

/// 8 bytes or channels with nothing on.
pub const OFF: [i32; 8] = [0; 8];

/// Uses inputs, outputs, an edge, and several types.
pub const SOURCE: &str = "
PROGRAM Main
VAR
    Lamp AT %QX0.0 : BOOL;
    Raw AT %IW66 : INT;
    Position AT %ID80 : DINT;
    Level AT %QW66 : INT;
    Follow AT %QW68 : INT;
END_VAR
VAR RETAIN
    Count : INT;
END_VAR
VAR
    Half : REAL;
    Enable : BOOL;
    Edge : R_TRIG;
END_VAR
    Lamp := %IX0.0;
    Edge(CLK := %IX0.1);
    IF Edge.Q THEN
        Count := Count + 1;
    END_IF;
    Half := Raw * 0.5;
    Level := Raw + 1;
    Follow := DINT_TO_INT(Position);
END_PROGRAM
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
name = "main.count"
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
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("plc-runtime-{}-{n}", std::process::id()));
        fs::create_dir_all(dir.join("build")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        let project = Self(dir);
        project.write("machine.toml", MACHINE.as_bytes());
        project.write("tags.toml", TAGS.as_bytes());
        project.build(source);
        project
    }

    /// Another program in the same project.
    pub fn build(&self, source: &str) {
        self.write("src/main.st", main_with(source).as_bytes());
        self.write("build/program.plcb", &compile(source).encode());
    }

    /// Another program in the same project with custom limits and tasks.
    pub fn build_with(&self, source: &str, limits: &Limits, tasks: &[TaskSpec]) {
        self.write("src/main.st", main_with(source).as_bytes());
        self.write(
            "build/program.plcb",
            &compile_with(source, limits, tasks).encode(),
        );
    }

    /// Rewrites `scan_period_us` in `machine.toml` and rebuilds `program.plcb` to match.
    pub fn set_period_us(&self, source: &str, period_us: u64) {
        let machine = fs::read_to_string(self.0.join("machine.toml")).unwrap();
        let updated = machine.replace(
            "scan_period_us = 5000",
            &format!("scan_period_us = {period_us}"),
        );
        self.write("machine.toml", updated.as_bytes());
        let limits = Limits {
            scan_us: period_us as u32,
            steps_per_slice: (100 * period_us).clamp(1_000, 100_000_000) as u32,
            ..Limits::default()
        };
        self.build_with(source, &limits, &[]);
    }

    /// On the Modbus device at `address`.
    pub fn on_modbus(source: &str, address: SocketAddr) -> Self {
        Self::on_modbus_and(source, address, "")
    }

    /// With one more line in the `[plc]` part of `machine.toml`.
    pub fn on_modbus_and(source: &str, address: SocketAddr, line: &str) -> Self {
        let project = Self::new(source);
        let machine = format!(
            "[plc]\nname = \"P\"\nscan_period_us = 5000\nfieldbus = \"modbus\"\n{line}\n\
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

    pub fn options(&self) -> Options {
        options(self.0.clone())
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

/// On the simulator, HTTP on a free port, and patient enough for a busy PC.
pub fn options(project: PathBuf) -> Options {
    Options {
        project,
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
        require_rt: false,
        hw_watchdog: None,
        min_watchdog_timeout: DEADLINE,
        max_overruns: None,
        http: Some("127.0.0.1:0".to_string()),
        #[cfg(feature = "opcua")]
        opcua_port: None,
        retain_path: None,
    }
}

/// Only variables and statements belong in a PROGRAM.
fn main_with(source: &str) -> String {
    match source.contains("PROGRAM") {
        true => source.to_string(),
        false => format!("PROGRAM Main\n{source}\nEND_PROGRAM\n"),
    }
}

/// Limits matching `MACHINE` (`scan_period_us = 5000`).
pub fn machine_limits() -> Limits {
    Limits {
        scan_us: 5_000,
        steps_per_slice: 500_000,
        ..Limits::default()
    }
}

/// As `plcctl build` does it, from a file `src/main.st`, matching `MACHINE`.
pub fn compile(source: &str) -> Artifact {
    compile_with(source, &machine_limits(), &[])
}

/// Compiles `source` with custom limits and tasks.
pub fn compile_with(source: &str, limits: &Limits, tasks: &[TaskSpec]) -> Artifact {
    let path = "src/main.st".to_string();
    let text = main_with(source).into_bytes();
    let hash = source_hash(&[(path.clone(), text.clone())]);
    let output = plc_lang::compile_tasks(&[SourceFile { path, text }], limits, tasks);
    let artifact = output.artifact;
    let artifact = artifact.unwrap_or_else(|| panic!("{source}\n{:#?}", output.diagnostics));
    assert_eq!(artifact.source_hash, hash);
    // The number of the program is in the file.
    Artifact::decode(&artifact.encode()).unwrap()
}

/// Turns an output on and never ends its scan, so it hits the step limit.
pub const ENDLESS: &str = "%QX0.5 := TRUE; WHILE TRUE DO ; END_WHILE;";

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
    /// Returns when the bus has started, or when that failed.
    pub fn start(options: Options) -> Self {
        let plc = Self::start_now(options);
        plc.wait_for("/api/status", |s| s["state"] != "STARTING");
        plc
    }

    pub fn start_now(options: Options) -> Self {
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
        self.get(&format!("/api/variables/{name}"))["value"].clone()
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

type InnerBus = plc_runtime::bus::Bus;

/// A bus on which one scan takes too long.
pub struct SlowBus {
    inner: InnerBus,
    scans_before: u32,
    time: Duration,
}

impl SlowBus {
    pub fn new(inner: InnerBus, scans_before: u32, time: Duration) -> Self {
        Self {
            inner,
            scans_before,
            time,
        }
    }
}

/// A bus that never returns from a scan once a file exists.
pub struct HangingBus {
    inner: InnerBus,
    file: PathBuf,
}

impl HangingBus {
    pub fn new(inner: InnerBus, file: PathBuf) -> Self {
        Self { inner, file }
    }
}

/// A bus on which one scan takes a while, once a file exists. It removes the file first.
pub struct PausingBus {
    inner: InnerBus,
    file: PathBuf,
    time: Duration,
}

impl PausingBus {
    pub fn new(inner: InnerBus, file: PathBuf, time: Duration) -> Self {
        Self { inner, file, time }
    }
}

/// A bus that starts only when it may.
pub struct GatedBus {
    inner: InnerBus,
    may_start: Arc<AtomicBool>,
}

impl GatedBus {
    pub fn new(inner: InnerBus, may_start: Arc<AtomicBool>) -> Self {
        Self { inner, may_start }
    }
}

macro_rules! wrap_bus {
    ($bus:ty, $before_init:expr, $before_write:expr) => {
        impl Fieldbus<8, 8, 8, 8, 2> for $bus {
            fn init(&mut self) -> Result<(), PlcError> {
                #[allow(clippy::redundant_closure_call)]
                ($before_init)(self);
                self.inner.init()
            }
            fn read_inputs(&mut self, image: &mut Image) -> Result<(), PlcError> {
                self.inner.read_inputs(image)
            }
            fn write_outputs(&mut self, image: &Image) -> Result<(), PlcError> {
                #[allow(clippy::redundant_closure_call)]
                ($before_write)(self);
                self.inner.write_outputs(image)
            }
            fn safe_stop(&mut self) {
                self.inner.safe_stop();
            }
            fn is_operational(&self) -> bool {
                self.inner.is_operational()
            }
            fn name(&self) -> &str {
                self.inner.name()
            }
        }
    };
}

wrap_bus!(SlowBus, |_: &mut SlowBus| {}, |bus: &mut SlowBus| {
    if bus.scans_before == 0 {
        thread::sleep(bus.time);
    }
    bus.scans_before = bus.scans_before.wrapping_sub(1);
});

wrap_bus!(
    PausingBus,
    |_: &mut PausingBus| {},
    |bus: &mut PausingBus| {
        if bus.file.exists() {
            fs::remove_file(&bus.file).unwrap();
            thread::sleep(bus.time);
        }
    }
);

wrap_bus!(
    HangingBus,
    |_: &mut HangingBus| {},
    |bus: &mut HangingBus| {
        while bus.file.exists() {
            std::hint::spin_loop();
        }
    }
);

wrap_bus!(
    GatedBus,
    |bus: &mut GatedBus| {
        while !bus.may_start.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(1));
        }
    },
    |_: &mut GatedBus| {}
);
