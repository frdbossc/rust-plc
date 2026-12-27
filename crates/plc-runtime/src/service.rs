//! The one way into the PLC for people and tools. HTTP, MCP and OPC UA only translate.
//!
//! The methods block: a change waits until the scan has taken it, so what is read afterwards
//! shows it. Never call them from the scan.

mod points;
mod program;
mod trace;
mod views;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use plc_project::{MachineConfig, RackSlot, Tag};
use plc_rt::{
    spsc_channel, triple_buffer, JitterSnapshot, ScanChannels, SpscProducer, TripleBufferReader,
    TripleBufferWriter,
};
use plc_sim::SimInputs;
use plc_vm::{Artifact, VmProgram, VmState};

use crate::bus::BusKind;
use crate::events::{Event, EventLog, Severity};
use crate::fault::Fault;
use crate::host::{Answer, Command, Frame, ProgramHost, Request, State, REQUEST_QUEUE};
use crate::retain::RetainFile;
use crate::{lock, Forces, Image, Trace};

pub use views::{ForceView, IoView, SampleView, StatusView, TagView, TraceView, VariableView};

/// Added to the time of a few scans, for a PC that is busy.
const PATIENCE: Duration = Duration::from_secs(1);

/// Why a request failed. The text is for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceError {
    /// The request itself is wrong.
    Invalid(String),
    /// No such variable or address.
    NotFound(String),
    /// Not possible in the present state.
    Conflict(String),
    /// Not a program that can run.
    BadProgram(String),
    /// The scan did not answer in time.
    NoAnswer(String),
}

impl ServiceError {
    pub fn text(&self) -> &str {
        match self {
            ServiceError::Invalid(text)
            | ServiceError::NotFound(text)
            | ServiceError::Conflict(text)
            | ServiceError::BadProgram(text)
            | ServiceError::NoAnswer(text) => text,
        }
    }
}

pub type Result<T> = std::result::Result<T, ServiceError>;

/// What a service needs to start.
pub struct Setup {
    pub config: MachineConfig,
    pub tags: Vec<Tag>,
    pub artifact: Artifact,
    pub period: Duration,
    /// STOP or RUN.
    pub start: State,
    pub bus: BusKind,
    pub sim: Option<SimInputs>,
    pub retain_path: std::path::PathBuf,
}

/// The scan's side of the buffers.
pub struct ScanSide {
    pub host: ProgramHost,
    pub channels: ScanChannels<Frame, 8, 8, 8, 8>,
}

struct Frames {
    reader: TripleBufferReader<Frame>,
    /// The fault that was logged last.
    logged: Option<Fault>,
}

struct Requests {
    writer: SpscProducer<Request, REQUEST_QUEUE>,
    last_id: u32,
}

struct Program {
    artifact: Artifact,
    writer: TripleBufferWriter<VmProgram>,
}

pub struct Service {
    name: String,
    period: Duration,
    bus: BusKind,
    tags: Vec<Tag>,
    hardware: Vec<RackSlot>,
    started: Instant,
    events: EventLog,
    frames: Mutex<Frames>,
    /// Held while a request waits, so there is one at a time.
    requests: Mutex<Requests>,
    /// Held while a change waits. Taken before `requests`.
    program: Mutex<Program>,
    forces: Mutex<(Forces, TripleBufferWriter<Forces>)>,
    trace: Mutex<TripleBufferReader<Trace>>,
    trace_rearm: Arc<AtomicBool>,
    sim: Option<SimInputs>,
    retain: Mutex<RetainFile>,
    /// Set when the scan ended by itself.
    ended: OnceLock<Fault>,
}

impl Service {
    /// Makes the service and the scan's side of it, and restores the retained variables.
    pub fn new(setup: Setup) -> (Service, ScanSide) {
        let events = EventLog::default();
        let retain = RetainFile::new(setup.retain_path);
        let mut vm = VmState::new();
        match retain.restore(&setup.artifact, &mut vm) {
            Ok(0) => {}
            Ok(n) => events.push(
                0,
                Severity::Info,
                "Retain",
                format!("{n} retained variables restored"),
            ),
            Err(e) => events.push(
                0,
                Severity::Warn,
                "Retain",
                format!("{e}. Retained variables have their start value"),
            ),
        }

        let program = setup.artifact.program;
        let first = Frame {
            cycle: 0,
            state: setup.start,
            fault: None,
            answer: Answer::default(),
            program_crc: program.crc32,
            vars: vm.vars(),
            image: Image::new(),
            jitter: JitterSnapshot::default(),
        };
        let (frame_writer, frame_reader) = triple_buffer(first);
        let (request_writer, request_reader) = spsc_channel();
        let (program_writer, program_reader) = triple_buffer(program);
        let (force_writer, force_reader) = triple_buffer(Forces::new());
        let (trace_writer, trace_reader) = triple_buffer(Trace::default());
        let trace_rearm = Arc::new(AtomicBool::new(false));

        let scan = ScanSide {
            host: ProgramHost::new(program_reader, request_reader, vm, setup.start),
            channels: ScanChannels {
                frames: frame_writer,
                forces: force_reader,
                trace: trace_writer,
                trace_rearm: Arc::clone(&trace_rearm),
            },
        };
        let service = Service {
            name: setup.config.plc.name,
            period: setup.period,
            bus: setup.bus,
            tags: setup.tags,
            hardware: setup.config.slots,
            started: Instant::now(),
            events,
            frames: Mutex::new(Frames {
                reader: frame_reader,
                logged: None,
            }),
            requests: Mutex::new(Requests {
                writer: request_writer,
                last_id: 0,
            }),
            program: Mutex::new(Program {
                artifact: setup.artifact,
                writer: program_writer,
            }),
            forces: Mutex::new((Forces::new(), force_writer)),
            trace: Mutex::new(trace_reader),
            trace_rearm,
            sim: setup.sim,
            retain: Mutex::new(retain),
            ended: OnceLock::new(),
        };
        (service, scan)
    }

    pub fn log(&self, severity: Severity, source: &'static str, message: String) {
        let cycle = self.frame().cycle;
        self.events.push(cycle, severity, source, message);
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.list()
    }

    pub fn hardware(&self) -> &[RackSlot] {
        &self.hardware
    }

    /// The newest scan. Logs a fault when it is seen for the first time.
    pub fn frame(&self) -> Frame {
        let mut frames = lock(&self.frames);
        let mut frame = *frames.reader.read();
        if let Some(end) = self.ended.get() {
            // After a panic the last frame is from a scan that still ran.
            frame.state = State::Fault;
            frame.fault.get_or_insert(*end);
            frame.image.clear_outputs();
        }
        if frame.fault != frames.logged {
            if let Some(fault) = frame.fault {
                let text = format!("FAULT {}: {}", fault.cause.code(), fault.cause);
                self.events.push(fault.cycle, Severity::Fault, "PLC", text);
            }
            frames.logged = frame.fault;
        }
        frame
    }

    pub fn status(&self) -> StatusView {
        let frame = self.frame();
        let active_forces = lock(&self.forces).0.active_count();
        let program = lock(&self.program);
        StatusView::new(self, &frame, active_forces, &program.artifact)
    }

    /// `start`, `stop` or `reset`.
    pub fn command(&self, name: &str) -> Result<()> {
        let command = match name {
            "start" => Command::Start,
            "stop" => Command::Stop,
            "reset" => Command::Reset,
            _ => {
                return Err(ServiceError::Invalid(format!(
                    "unknown command {name:?}, expected start, stop or reset"
                )));
            }
        };
        let frame = self.request(command)?;
        if !frame.answer.accepted {
            return Err(ServiceError::Conflict(format!(
                "cannot {name} while the PLC is in {}",
                frame.state
            )));
        }
        self.log(Severity::Info, "PLC", format!("{name}: accepted"));
        if command == Command::Stop {
            self.save_retained();
        }
        Ok(())
    }

    pub fn save_retained(&self) {
        let artifact = lock(&self.program).artifact.clone();
        let mut file = lock(&self.retain);
        let vars = self.frame().vars;
        let result = file.save(&artifact, &vars);
        drop(file);
        if let Err(e) = result {
            self.log(Severity::Warn, "Retain", e);
        }
    }

    /// Called once by the scan thread when the scan ended by itself.
    pub fn scan_ended(&self, fault: Fault) {
        let _ = self.ended.set(fault);
        self.log(
            Severity::Fault,
            "PLC",
            "The scan has ended and the outputs are off. Restart plc-runtime to go on".to_string(),
        );
    }

    pub fn has_ended(&self) -> bool {
        self.ended.get().is_some()
    }

    /// An error when no scan is left to do anything.
    fn check_scan(&self) -> Result<()> {
        match self.ended.get() {
            None => Ok(()),
            Some(fault) => Err(ServiceError::Conflict(format!(
                "the scan has ended ({}). plc-runtime must be restarted",
                fault.cause
            ))),
        }
    }

    /// Gives a command to the scan and waits for the answer.
    fn request(&self, command: Command) -> Result<Frame> {
        let mut requests = lock(&self.requests);
        self.check_scan()?;
        requests.last_id = requests.last_id.wrapping_add(1);
        let id = requests.last_id;
        // The queue is only full when the scan does not take requests.
        if requests.writer.try_push(Request { id, command }).is_err() {
            return Err(no_answer());
        }
        self.wait(|frame| frame.answer.id == id)
    }

    /// Waits until a scan has run that started after this call.
    fn settle(&self) -> Result<()> {
        // One scan may be under way already.
        let seen = self.frame().cycle;
        self.wait(|frame| frame.cycle >= seen + 2).map(drop)
    }

    fn wait(&self, done: impl Fn(&Frame) -> bool) -> Result<Frame> {
        let deadline = Instant::now() + 3 * self.period + PATIENCE;
        let pause = (self.period / 4).clamp(Duration::from_micros(100), Duration::from_millis(5));
        loop {
            let ended = self.has_ended(); // before the frame, so the last one is seen
            let frame = self.frame();
            if done(&frame) {
                return Ok(frame);
            }
            if ended {
                self.check_scan()?;
            }
            if Instant::now() >= deadline {
                return Err(no_answer());
            }
            thread::sleep(pause);
        }
    }
}

fn no_answer() -> ServiceError {
    ServiceError::NoAnswer(
        "the scan did not answer in time. The change may still happen later".to_string(),
    )
}

#[cfg(test)]
mod tests;
