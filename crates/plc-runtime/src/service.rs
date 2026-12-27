//! The one way into the PLC for people and tools. HTTP, MCP and OPC UA only translate.
//!
//! The methods block: a change waits until the scan has taken it, so what is read afterwards
//! shows it. Never call them from the scan.

mod points;
mod program;
mod trace;
mod views;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use plc_fieldbus::{outputs_are_off, BusStatus};
use plc_project::{MachineConfig, RackSlot, Tag};
use plc_rt::{
    spsc_channel, triple_buffer, JitterSnapshot, ScanChannels, SpscProducer, TripleBufferReader,
    TripleBufferWriter,
};
use plc_sim::SimInputs;
use plc_vm::{Artifact, VmProgram, VmState, ENCODERS};

use crate::bus::BusKind;
use crate::events::{Event, EventLog, Severity};
use crate::fault::Fault;
use crate::host::{Answer, Command, Frame, ProgramHost, Request, Requests, State, REQUEST_QUEUE};
use crate::retain::RetainFile;
use crate::{lock, Forces, Image, Trace};

pub use views::{ForceView, IoView, SampleView, StatusView, TagView, TraceView, VariableView};

/// Added to the time of a few scans, for a PC that is busy.
const PATIENCE: Duration = Duration::from_secs(1);
/// A loose cable can change the error flag of an encoder in each scan. The log gets one event in
/// this time.
const ENCODER_EVENT_INTERVAL: Duration = Duration::from_secs(1);
const NOT_CONFIRMED: &str = "The device has not confirmed that its outputs are off";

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
    /// `None` for the simulator.
    pub bus_status: Option<BusStatus>,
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
    encoders: EncoderLog,
}

/// What the log says about the encoders.
struct EncoderLog {
    changes: [u32; ENCODERS],
    next: Instant,
}

/// A line of requests to the scan.
struct Line {
    writer: SpscProducer<Request, REQUEST_QUEUE>,
    last_id: u32,
    answer: fn(&Frame) -> Answer,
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
    changes: Mutex<Line>,
    /// Only for stops, so these wait for nobody else.
    stops: Mutex<Line>,
    program: Mutex<Program>,
    /// Held while an online change waits for the scan, so there is one at a time. Taken before
    /// `program`, which must stay free for others.
    changing_program: Mutex<()>,
    forces: Mutex<(Forces, TripleBufferWriter<Forces>)>,
    trace: Mutex<TripleBufferReader<Trace>>,
    trace_rearm: Arc<AtomicBool>,
    sim: Option<SimInputs>,
    retain: Mutex<RetainFile>,
    bus_status: Option<BusStatus>,
    /// Set when the scan ended by itself.
    ended: OnceLock<Fault>,
    /// Set when the scan is told to end.
    stopping: AtomicBool,
    /// The log doesn't say yet that the outputs are off after the end of the scan.
    owes_confirmation: AtomicBool,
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
            stop_answer: Answer::default(),
            program_crc: program.crc32,
            vars: vm.vars(),
            image: Image::new(),
            encoder_error_changes: [0; ENCODERS],
            jitter: JitterSnapshot::default(),
        };
        let (frame_writer, frame_reader) = triple_buffer(first);
        let (change_writer, changes) = spsc_channel();
        let (stop_writer, stops) = spsc_channel();
        let requests = Requests { changes, stops };
        let (program_writer, program_reader) = triple_buffer(program);
        let (force_writer, force_reader) = triple_buffer(Forces::new());
        let (trace_writer, trace_reader) = triple_buffer(Trace::default());
        let trace_rearm = Arc::new(AtomicBool::new(false));

        let scan = ScanSide {
            host: ProgramHost::new(program_reader, requests, vm, setup.start),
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
                encoders: EncoderLog {
                    changes: [0; ENCODERS],
                    next: Instant::now(),
                },
            }),
            changes: Mutex::new(Line {
                writer: change_writer,
                last_id: 0,
                answer: |frame| frame.answer,
            }),
            stops: Mutex::new(Line {
                writer: stop_writer,
                last_id: 0,
                answer: |frame| frame.stop_answer,
            }),
            program: Mutex::new(Program {
                artifact: setup.artifact,
                writer: program_writer,
            }),
            changing_program: Mutex::new(()),
            forces: Mutex::new((Forces::new(), force_writer)),
            trace: Mutex::new(trace_reader),
            trace_rearm,
            sim: setup.sim,
            retain: Mutex::new(retain),
            bus_status: setup.bus_status,
            ended: OnceLock::new(),
            stopping: AtomicBool::new(false),
            owes_confirmation: AtomicBool::new(false),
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

    /// The newest scan. Logs a fault or an encoder error when it is seen for the first time.
    pub fn frame(&self) -> Frame {
        let mut guard = lock(&self.frames);
        let frames = &mut *guard;
        let mut frame = *frames.reader.read();
        if let Some(end) = self.ended.get() {
            // After a panic the last frame is from a scan that still ran.
            frame.state = State::Fault;
            frame.fault.get_or_insert(*end);
            frame.image.clear_outputs();
        } else if self.is_stopping() && frame.state == State::Run {
            frame.state = State::Stop;
        }
        let new_fault = frame.fault.filter(|_| frame.fault != frames.logged);
        frames.logged = frame.fault;
        let encoder_events = frames.encoders.events(&frame);
        drop(guard); // the log must not hold up others

        if let Some(fault) = new_fault {
            let text = format!("FAULT {}: {}", fault.cause.code(), self.describe(fault));
            self.events.push(fault.cycle, Severity::Fault, "PLC", text);
        }
        for (severity, text) in encoder_events {
            self.events.push(frame.cycle, severity, "Encoder", text);
        }
        frame
    }

    /// The cause of a fault, with what the bus knows about it.
    fn describe(&self, fault: Fault) -> String {
        let problem = self.bus_status.as_ref().and_then(BusStatus::start_problem);
        match problem {
            Some(problem) => format!("{}: {problem}", fault.cause),
            None => fault.cause.to_string(),
        }
    }

    /// True when the devices have confirmed that every output is off. False when one is on, or
    /// when nobody knows.
    pub fn outputs_off(&self) -> bool {
        self.are_outputs_off(&self.frame())
    }

    fn are_outputs_off(&self, frame: &Frame) -> bool {
        match &self.bus_status {
            Some(status) => status.outputs_off(),
            None => outputs_are_off(&frame.image),
        }
    }

    /// Looks at what nobody may have asked for, so it gets into the events.
    pub fn watch(&self) {
        let off = self.outputs_off(); // reads a frame too
        if off && self.owes_confirmation.swap(false, Ordering::AcqRel) {
            let text = "The device has confirmed that its outputs are off";
            self.log(Severity::Info, "PLC", text.to_string());
        }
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
        let (frame, accepted) = self.request(command)?;
        if !accepted {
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
        let text = if self.outputs_off() {
            "The scan has ended and the outputs are off. Restart plc-runtime to go on".to_string()
        } else {
            self.owes_confirmation.store(true, Ordering::Release);
            format!("The scan has ended. {NOT_CONFIRMED}. Restart plc-runtime to go on")
        };
        self.log(Severity::Fault, "PLC", text);
    }

    /// Refuses every change from now on, also one that waits for the scan.
    pub fn begin_stop(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    /// Called when the process ends without a confirmation.
    pub fn give_up_outputs(&self) {
        if let Some(status) = &self.bus_status {
            status.give_up();
        }
        let text = format!("{NOT_CONFIRMED}. They may still be on");
        self.log(Severity::Fault, "PLC", text);
    }

    pub fn has_ended(&self) -> bool {
        self.ended.get().is_some()
    }

    /// An error when no scan is left to do anything.
    fn check_scan(&self) -> Result<()> {
        match self.ended.get() {
            None if self.is_stopping() => {
                let text = "plc-runtime is stopping".to_string();
                Err(ServiceError::Conflict(text))
            }
            None => Ok(()),
            Some(fault) => Err(ServiceError::Conflict(format!(
                "the scan has ended ({}). plc-runtime must be restarted",
                fault.cause
            ))),
        }
    }

    /// Gives a command to the scan and waits. The answer is whether it was accepted.
    fn request(&self, command: Command) -> Result<(Frame, bool)> {
        let mut line = lock(match command {
            Command::Stop => &self.stops,
            _ => &self.changes,
        });
        self.check_scan()?;
        line.last_id = line.last_id.wrapping_add(1);
        let id = line.last_id;
        // The queue is only full when the scan does not take requests.
        if line.writer.try_push(Request { id, command }).is_err() {
            return Err(no_answer());
        }
        let answer = line.answer;
        let frame = self.wait(|frame| answer(frame).id == id)?;
        Ok((frame, answer(&frame).accepted))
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
            // Before the frame, so the last one is seen.
            let ended = self.has_ended() || self.is_stopping();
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

impl EncoderLog {
    fn events(&mut self, frame: &Frame) -> Vec<(Severity, String)> {
        let mut events = Vec::new();
        let now = Instant::now();
        if self.changes == frame.encoder_error_changes || now < self.next {
            return events;
        }
        for (i, &changes) in frame.encoder_error_changes.iter().enumerate() {
            let new = changes.wrapping_sub(self.changes[i]);
            if new == 0 {
                continue;
            }
            let has_error = frame.image.encoders_in[i].error;
            // An even number: it came and went, or went and came.
            events.push(match (has_error, new % 2 == 0) {
                (true, _) => (Severity::Warn, format!("%ENC{i} reports an error")),
                (false, true) => (
                    Severity::Warn,
                    format!("%ENC{i} reported an error for a short time"),
                ),
                (false, false) => (
                    Severity::Info,
                    format!("%ENC{i} no longer reports an error"),
                ),
            });
        }
        self.changes = frame.encoder_error_changes;
        self.next = now + ENCODER_EVENT_INTERVAL;
        events
    }
}

fn no_answer() -> ServiceError {
    ServiceError::NoAnswer(
        "the scan did not answer in time. The change may still happen later".to_string(),
    )
}

#[cfg(test)]
mod tests;
