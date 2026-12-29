//! The one way into the PLC for people and tools. HTTP, MCP and OPC UA only translate.
//!
//! The methods block: a change waits until the scan has taken it, so what is read afterwards
//! shows it. Never call them from the scan.

mod alarms;
mod points;
mod program;
mod trace;
mod views;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use plc_core::SafeOutputs;
use plc_fieldbus::{outputs_are_off, BusStatus};
use plc_project::{Address, AfterBusFault, MachineConfig, RackSlot, SafeOutput, SafeValue, Tag};
use plc_rt::{
    spsc_channel, triple_buffer, JitterSnapshot, ScanChannels, SpscProducer, TripleBufferReader,
    TripleBufferWriter,
};
use plc_sim::SimInputs;
use plc_vm::memory::MAX_TASKS;
use plc_vm::{Artifact, Machine as Vm};

use crate::bus::BusKind;
use crate::desk::Desk;
use crate::events::{Event, EventLog, Severity};
use crate::fault::{Cause, Fault};
use crate::host::{Answer, Command, Frame, ProgramHost, Request, Requests, REQUEST_QUEUE};
use crate::program::{Outcome, ProgramFrame};
use crate::retain::{Occasion, RetainFile};
use crate::state::{Machine, State};
use crate::{lock, Forces, Image, Trace, AQ_CHANNELS, DQ_BYTES, ENCODERS};

pub use alarms::{AcknowledgeView, DEFAULT_HISTORY};
pub use program::Upload;
pub use views::{
    ChangeView, ForceView, IoView, Ms, SampleView, StatusView, TagView, TaskView, TraceView,
    WaitingChangeView,
};

/// Added to the time of a few scans, for a PC that is busy.
const PATIENCE: Duration = Duration::from_secs(1);
/// A loose cable can change the error flag of an encoder in each scan. The log gets one event in
/// this time.
const ENCODER_EVENT_INTERVAL: Duration = Duration::from_secs(1);
/// Late scans and lost frames can come one after the other. The log gets one event in this time.
const LATE_EVENT_INTERVAL: Duration = Duration::from_secs(60);
/// Variables in one answer when the client doesn't say how many, and at most.
pub const DEFAULT_PAGE: usize = 1_000;
pub const LARGEST_PAGE: usize = 10_000;
const RESTART: &str = "plc-runtime must be restarted";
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
    /// Too much at the same time. It is worth trying again.
    Busy(String),
}

impl ServiceError {
    pub fn text(&self) -> &str {
        match self {
            ServiceError::Invalid(text)
            | ServiceError::NotFound(text)
            | ServiceError::Conflict(text)
            | ServiceError::BadProgram(text)
            | ServiceError::NoAnswer(text)
            | ServiceError::Busy(text) => text,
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
    logged_bus_starts: u32,
    encoders: EncoderLog,
    late: LateLog,
    tasks: TaskLog,
    waiting_change: WaitingChangeLog,
    /// The turn of the newest frame, and when it was seen for the first time.
    turn: (u64, Instant),
}

/// Rate-limited tracking of task starts left out (WARN Tasks).
#[derive(Default)]
struct TaskLog {
    generation: u32,
    stats_epoch: u32,
    left_out: [u64; MAX_TASKS],
    next: Option<Instant>,
}

/// Tracks whether the current waiting online change has already been logged (INFO Program).
#[derive(Default)]
struct WaitingChangeLog {
    tracking: Option<(u64, u32)>,
    logged: bool,
}

/// What the log says about the encoders.
struct EncoderLog {
    changes: [u32; ENCODERS],
    next: Instant,
}

/// What the log says about scans that ended too late, and about exchanges with the bus that got no
/// answer. One of them stops nothing, but it is no good sign.
#[derive(Default)]
struct LateLog {
    overruns: u64,
    lost_frames: u64,
    next: Option<Instant>,
}

/// A line of requests to the scan.
struct Line {
    writer: SpscProducer<Request, REQUEST_QUEUE>,
    last_id: u32,
    answer: fn(&Frame) -> Answer,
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
    /// The program and its variables.
    desk: Desk,
    /// Bytes that the memory of a program may have, from `[limits]` of the project.
    memory_limit: u32,
    /// Somebody sends a program, or the PLC works on it.
    is_uploading: Arc<AtomicBool>,
    forces: Mutex<(Forces, TripleBufferWriter<Forces>)>,
    trace: Mutex<TripleBufferReader<Trace>>,
    trace_rearm: Arc<AtomicBool>,
    sim: Option<SimInputs>,
    retain: Mutex<RetainFile>,
    bus_status: Option<BusStatus>,
    /// Set when the scan thread is gone or hangs. Only a new process helps then.
    died: OnceLock<Cause>,
    /// Set at startup when `--require-rt` is enabled and real-time setup failed.
    run_blocked: OnceLock<String>,
    /// The fault text in the log and the start of the bus it belongs to, so that attempts that
    /// fail in the same way don't fill the log.
    logged_fault: Mutex<(u32, String)>,
    /// Set when the scan is told to end.
    stopping: AtomicBool,
    /// Set when the scan thread has ended and made its last copy of the variables.
    scan_is_over: AtomicBool,
    /// The log doesn't say yet that the outputs are off after the end of the scan.
    owes_confirmation: AtomicBool,
}

impl Service {
    /// Makes the service and the scan's side of it, and restores the retained variables.
    pub fn new(setup: Setup) -> (Service, ScanSide) {
        let events = EventLog::default();
        let mut retain = RetainFile::new(setup.retain_path, setup.config.plc.name.clone());
        let mut vm = Vm::new(Arc::clone(&setup.artifact.program));
        for (severity, text) in retain.restore(&setup.artifact, &mut vm).1.events {
            events.push(0, severity, "Retain", text);
        }

        let retries = setup.config.plc.after_bus_fault == AfterBusFault::Restart;
        let machine = Machine::new(setup.start, retries);
        let (change_writer, changes) = spsc_channel();
        let (stop_writer, stops) = spsc_channel();
        let requests = Requests { changes, stops };
        let safe_outputs = build_safe_outputs(&setup.config.safe_outputs);
        let (desk, scan_program) = Desk::new(setup.artifact, vm);
        let host = ProgramHost::with_safe_outputs(scan_program, requests, machine, safe_outputs);
        let first = host.frame(0, &Image::new(), &JitterSnapshot::default());
        let (frame_writer, frame_reader) = triple_buffer(first);
        let (force_writer, force_reader) = triple_buffer(Forces::new());
        let (trace_writer, trace_reader) = triple_buffer(Trace::default());
        let trace_rearm = Arc::new(AtomicBool::new(false));

        let scan = ScanSide {
            host,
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
                logged_bus_starts: 0,
                encoders: EncoderLog {
                    changes: [0; ENCODERS],
                    next: Instant::now(),
                },
                late: LateLog::default(),
                tasks: TaskLog::default(),
                waiting_change: WaitingChangeLog::default(),
                turn: (0, Instant::now()),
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
            desk,
            memory_limit: setup.config.limits.memory_kib.saturating_mul(1024),
            is_uploading: Arc::default(),
            forces: Mutex::new((Forces::new(), force_writer)),
            trace: Mutex::new(trace_reader),
            trace_rearm,
            sim: setup.sim,
            retain: Mutex::new(retain),
            bus_status: setup.bus_status,
            died: OnceLock::new(),
            run_blocked: OnceLock::new(),
            logged_fault: Mutex::default(),
            stopping: AtomicBool::new(false),
            scan_is_over: AtomicBool::new(false),
            owes_confirmation: AtomicBool::new(false),
        };
        (service, scan)
    }

    pub fn log(&self, severity: Severity, source: &'static str, message: String) {
        let cycle = self.frame().cycle;
        self.events.push(cycle, severity, source, message);
    }

    pub(crate) fn block_run(&self, reason: String) {
        let _ = self.run_blocked.set(reason);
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
        if frame.program.turn != frames.turn.0 {
            frames.turn = (frame.program.turn, Instant::now());
        }
        if let Some(cause) = self.died.get() {
            // The last frame is from a scan that still ran.
            frame.state = State::Fault;
            frame.next = None;
            frame.retry_in = None;
            frame.scan_runs = false;
            frame.has_safe_outputs = false;
            frame.fault.get_or_insert(Fault::at(frame.cycle, *cause));
            frame.image.clear_outputs();
        } else if self.is_stopping() && frame.state == State::Run {
            frame.state = State::Stop;
        }
        let new_fault = frame.fault.filter(|_| frame.fault != frames.logged);
        frames.logged = frame.fault;
        let has_started = frame.bus_starts != frames.logged_bus_starts;
        frames.logged_bus_starts = frame.bus_starts;
        let encoder_events = frames.encoders.events(&frame);
        let late = frames
            .late
            .text(frame.jitter.overruns, self.lost_frames(), self.period);
        let task_left_out = frames.tasks.entries(&frame.program);
        let waiting_change = frames.waiting_change.check(&frame.program);
        drop(guard); // the log must not hold up others

        if has_started {
            // The outputs were off, otherwise the bus would not have started again.
            self.owes_confirmation.store(false, Ordering::Release);
            let warnings = self.bus_status.as_ref().map(BusStatus::take_warnings);
            for text in warnings.into_iter().flatten() {
                self.events
                    .push(frame.cycle, Severity::Warn, "Fieldbus", text);
            }
            let text = format!("The fieldbus has started. The PLC is in {}", frame.state);
            self.events.push(frame.cycle, Severity::Info, "PLC", text);
        }

        if let Some(fault) = new_fault {
            let text = format!("FAULT {}: {}", fault.cause.code(), self.describe(fault));
            let mut logged = lock(&self.logged_fault);
            let is_new = !fault.cause.is_bus_fault() || *logged != (frame.bus_starts, text.clone());
            *logged = (frame.bus_starts, text.clone());
            drop(logged);
            if is_new {
                self.events.push(fault.cycle, Severity::Fault, "PLC", text);
            }
        }
        if let Some(text) = late {
            self.events.push(frame.cycle, Severity::Warn, "Scan", text);
        }
        if !task_left_out.is_empty() {
            let info = self.desk.task_info(frame.program.generation);
            let period_us = self.period.as_micros() as u64;
            let parts: Vec<String> = task_left_out
                .into_iter()
                .filter_map(|(idx, delta, longest_scans)| {
                    let (name, every) = info.get(idx)?;
                    let longest_ms = Ms::from_scans(u64::from(longest_scans), period_us);
                    let every_ms = Ms::from_scans(u64::from(*every), period_us);
                    Some(format!(
                        "{name}: {delta} starts left out since the last such message, \
                         because its run had not ended. Its longest run took {longest_ms} ms, \
                         and it starts every {every_ms} ms"
                    ))
                })
                .collect();
            if !parts.is_empty() {
                self.events
                    .push(frame.cycle, Severity::Warn, "Tasks", parts.join("; "));
            }
        }
        if let Some((target_id, open)) = waiting_change {
            let info = self.desk.task_info(frame.program.generation);
            let names: Vec<&str> = open
                .into_iter()
                .filter_map(|idx| info.get(idx).map(|(name, _)| name.as_str()))
                .collect();
            if !names.is_empty() {
                let text = format!(
                    "Online change to program 0x{target_id:08X} waits for a run of {}",
                    names.join(", ")
                );
                self.events
                    .push(frame.cycle, Severity::Info, "Program", text);
            }
        }
        for (severity, text) in encoder_events {
            self.events.push(frame.cycle, severity, "Encoder", text);
        }
        frame
    }

    /// An error when the newest frame is old and there should be a newer one. What it shows must
    /// not look like the present.
    fn check_frame(&self) -> Result<()> {
        let age = lock(&self.frames).turn.1.elapsed();
        let is_over = self.died.get().is_some() || self.scan_is_over.load(Ordering::Acquire);
        if is_over || age <= self.patience() {
            return Ok(());
        }
        let text = format!("the scan has not answered for {:.1} s", age.as_secs_f32());
        Err(ServiceError::NoAnswer(text))
    }

    /// How long the scan may take to answer.
    fn patience(&self) -> Duration {
        3 * self.period + PATIENCE
    }

    /// The cause of a fault, with what the bus knows about it.
    fn describe(&self, fault: Fault) -> String {
        let bus = self
            .bus_status
            .as_ref()
            .filter(|_| fault.cause.is_bus_fault());
        match bus.and_then(BusStatus::start_problem) {
            Some(problem) => format!("{}: {problem}", fault.cause),
            None => match fault.cause {
                Cause::Program { fault, generation } => {
                    format!(
                        "Program error: {}",
                        self.desk.fault_text(&fault, generation)
                    )
                }
                cause => cause.to_string(),
            },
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

    /// 0 for the simulator.
    pub(crate) fn lost_frames(&self) -> u64 {
        self.bus_status.as_ref().map_or(0, BusStatus::lost_frames)
    }

    /// Looks at what nobody may have asked for, so it gets into the events.
    pub fn watch(&self) {
        self.desk.update_alarms();
        self.log_changes();
        let off = self.outputs_off(); // reads a frame too
        if off && self.owes_confirmation.swap(false, Ordering::AcqRel) {
            let text = "The device has confirmed that its outputs are off";
            self.log(Severity::Info, "PLC", text.to_string());
        }
    }

    pub fn status(&self) -> StatusView {
        let frame = self.frame();
        let active_forces = lock(&self.forces).0.active_count();
        let artifact = self
            .desk
            .artifact_for(frame.program.generation)
            .unwrap_or_else(|| self.artifact());
        StatusView::new(self, &frame, active_forces, &artifact)
    }

    /// `start`, `stop` or `reset`.
    pub fn command(&self, name: &str) -> Result<()> {
        let command = match name {
            "start" => {
                if let Some(reason) = self.run_blocked.get() {
                    return Err(ServiceError::Conflict(format!(
                        "cannot start: --require-rt refused RUN because real-time settings failed: {reason}"
                    )));
                }
                Command::Start
            }
            "stop" => Command::Stop,
            "reset" => Command::Reset,
            _ => {
                return Err(ServiceError::Invalid(format!(
                    "unknown command {name:?}, expected start, stop or reset"
                )));
            }
        };
        let (frame, answer) = self.request(command)?;
        if answer.outcome != Outcome::Accepted {
            return Err(ServiceError::Conflict(format!(
                "cannot {name} while the PLC is in {}",
                frame.state
            )));
        }
        self.log(Severity::Info, "PLC", format!("{name}: accepted"));
        if command == Command::Stop {
            self.save_retained(Occasion::Last);
        }
        Ok(())
    }

    /// Called by the scan thread when the scan ended by itself, or when the bus did not start.
    pub(crate) fn scan_ended(&self, retry_in: Option<Duration>) {
        let next = match retry_in {
            Some(pause) => format!(
                "The next attempt to start the fieldbus is in {} s",
                pause.as_secs_f32().ceil()
            ),
            None => "A reset starts the fieldbus again".to_string(),
        };
        if self.outputs_off() {
            let text = format!("No scan runs and the outputs are off. {next}");
            self.log(Severity::Fault, "PLC", text);
        } else {
            self.owes_confirmation.store(true, Ordering::Release);
            let text = format!("No scan runs. {}", self.not_confirmed(&next));
            self.log(Severity::Fault, "PLC", text);
        }
    }

    pub(crate) fn not_confirmed(&self, next: &str) -> String {
        format!("{NOT_CONFIRMED}. {next}")
    }

    /// Called when the scan thread is gone or hangs. Takes no lock, so say it in the log later.
    pub(crate) fn scan_died(&self, cause: Cause) {
        let _ = self.died.set(cause);
    }

    /// Called at the end of the scan thread, whatever ended it.
    pub(crate) fn scan_is_over(&self) {
        self.scan_is_over.store(true, Ordering::Release);
    }

    /// `None` for the simulator. It takes no lock to turn the outputs off with this.
    pub(crate) fn bus_status(&self) -> Option<&BusStatus> {
        self.bus_status.as_ref()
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
        let text = self.not_confirmed("They may still be on");
        self.log(Severity::Fault, "PLC", text);
    }

    /// In FAULT, and nothing changes that before somebody does something. A program error doesn't
    /// count: the scan still runs then.
    pub fn waits_for_a_person(&self) -> bool {
        let frame = self.frame();
        frame.state == State::Fault && !frame.scan_runs && frame.next.is_none()
    }

    /// An error when no thread is left to do anything.
    fn check_scan(&self) -> Result<()> {
        match self.died.get() {
            None if self.is_stopping() => {
                let text = "plc-runtime is stopping".to_string();
                Err(ServiceError::Conflict(text))
            }
            None => Ok(()),
            Some(cause) => Err(ServiceError::Conflict(format!("{}. {RESTART}", cause))),
        }
    }

    /// Gives a command to the scan and waits for what became of it.
    fn request(&self, command: Command) -> Result<(Frame, Answer)> {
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
        self.wait(|frame| answer(frame).id == id)
            .map(|frame| (frame, answer(&frame)))
    }

    /// Waits until a scan has run that started after this call. While no scan runs, a look at the
    /// requests counts as one.
    fn settle(&self) -> Result<()> {
        // One may be under way already.
        let seen = self.frame().program.turn;
        self.wait(|frame| frame.program.turn >= seen + 2).map(drop)
    }

    /// For a change: gives up when the process stops.
    fn wait(&self, done: impl Fn(&Frame) -> bool) -> Result<Frame> {
        self.wait_until(done, || self.died.get().is_some() || self.is_stopping())
    }

    /// Waits for a frame, but not when `is_vain` says that there will be no other one.
    fn wait_until(
        &self,
        done: impl Fn(&Frame) -> bool,
        is_vain: impl Fn() -> bool,
    ) -> Result<Frame> {
        let deadline = Instant::now() + self.patience();
        let pause = (self.period / 4).clamp(Duration::from_micros(100), Duration::from_millis(5));
        loop {
            // Before the frame, so the last one is seen.
            let ended = is_vain() || self.scan_is_over.load(Ordering::Acquire);
            let frame = self.frame();
            if done(&frame) {
                return Ok(frame);
            }
            if ended {
                self.check_scan()?;
                return Err(no_answer());
            }
            if Instant::now() >= deadline {
                return Err(no_answer());
            }
            thread::sleep(pause);
        }
    }
}

impl LateLog {
    fn text(&mut self, overruns: u64, lost_frames: u64, period: Duration) -> Option<String> {
        let now = Instant::now();
        let late = overruns.saturating_sub(self.overruns);
        let lost = lost_frames.saturating_sub(self.lost_frames);
        if late + lost == 0 || self.next.is_some_and(|next| now < next) {
            return None;
        }
        *self = Self {
            overruns,
            lost_frames,
            next: Some(now + LATE_EVENT_INTERVAL),
        };
        let mut texts = Vec::new();
        if late > 0 {
            let us = period.as_micros();
            texts.push(format!(
                "Scans that took longer than {us} us since the last such message: {late}"
            ));
        }
        if lost > 0 {
            texts.push(format!(
                "Exchanges with the fieldbus without an answer in time: {lost}"
            ));
        }
        Some(texts.join(". "))
    }
}

impl TaskLog {
    fn entries(&mut self, frame: &ProgramFrame) -> Vec<(usize, u64, u32)> {
        if frame.generation != self.generation || frame.stats_epoch != self.stats_epoch {
            self.generation = frame.generation;
            self.stats_epoch = frame.stats_epoch;
            self.left_out = [0; MAX_TASKS];
        }
        let count = usize::from(frame.task_count).min(MAX_TASKS);
        let has_new = (0..count).any(|i| frame.tasks[i].left_out > self.left_out[i]);
        let now = Instant::now();
        if !has_new || self.next.is_some_and(|next| now < next) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for i in 0..count {
            let cur = frame.tasks[i].left_out;
            let delta = cur.saturating_sub(self.left_out[i]);
            if delta > 0 {
                self.left_out[i] = cur;
                out.push((i, delta, frame.tasks[i].longest_scans));
            }
        }
        self.next = Some(now + LATE_EVENT_INTERVAL);
        out
    }
}

impl WaitingChangeLog {
    fn check(&mut self, frame: &ProgramFrame) -> Option<(u32, Vec<usize>)> {
        if !frame.change_waiting {
            *self = Self::default();
            return None;
        }
        let key = (frame.change_since_ns, frame.change_target_id);
        if self.tracking != Some(key) {
            self.tracking = Some(key);
            self.logged = false;
        }
        if self.logged || frame.change_wait_scans <= 1 {
            return None;
        }
        let count = usize::from(frame.task_count).min(MAX_TASKS);
        let open: Vec<usize> = (0..count)
            .filter(|&i| (frame.change_waits_mask & (1u16 << i)) != 0)
            .collect();
        if open.is_empty() {
            return None;
        }
        self.logged = true;
        Some((frame.change_target_id, open))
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
            let address = Address::Enc(i as u8);
            // An even number: it came and went, or went and came.
            events.push(match (has_error, new % 2 == 0) {
                (true, _) => (Severity::Warn, format!("{address} reports an error")),
                (false, true) => (
                    Severity::Warn,
                    format!("{address} reported an error for a short time"),
                ),
                (false, false) => (
                    Severity::Info,
                    format!("{address} no longer reports an error"),
                ),
            });
        }
        self.changes = frame.encoder_error_changes;
        self.next = now + ENCODER_EVENT_INTERVAL;
        events
    }
}

fn build_safe_outputs(entries: &[SafeOutput]) -> SafeOutputs<DQ_BYTES, AQ_CHANNELS> {
    let mut safe = SafeOutputs::new();
    for entry in entries {
        match (entry.address, entry.value) {
            (Address::Dq { byte, bit }, SafeValue::Bool(value)) => {
                safe.dq.set(usize::from(byte), bit, value);
            }
            (Address::Aq(channel), SafeValue::Int(value)) => {
                if let Some(slot) = safe.aq.get_mut(usize::from(channel)) {
                    *slot = i32::from(value);
                }
            }
            _ => {}
        }
    }
    safe
}

fn no_answer() -> ServiceError {
    ServiceError::NoAnswer(
        "the scan did not answer in time. The change may still happen later".to_string(),
    )
}

#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
