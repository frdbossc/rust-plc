//! Runs the program inside the scan, and takes the requests.
//!
//! Nothing here allocates, frees, locks or waits.

use std::time::Duration;

use plc_core::{PlcError, PlcProgram, SafeOutputs, ScanContext};
use plc_rt::{JitterSnapshot, SpscConsumer};

use crate::fault::{Cause, Fault};
use crate::program::{Acknowledge, Moment, Outcome, ProgramFrame, ScanProgram, Write};
use crate::state::{Event, Machine, State};
use crate::{Image, AI_CHANNELS, AQ_CHANNELS, AXES, DI_BYTES, DQ_BYTES, ENCODERS};

/// Requests that can wait for the scan.
pub const REQUEST_QUEUE: usize = 64;
const REQUESTS_PER_TURN: usize = 16;

// A `Box` for the value would be freed in the scan.
#[allow(clippy::large_enum_variant)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Command {
    Start,
    Stop,
    Reset,
    Write(Write),
    Acknowledge(Acknowledge),
}

#[derive(Copy, Clone, Debug)]
pub struct Request {
    pub id: u32,
    pub command: Command,
}

/// The two lines to the scan. A stop has its own, so it never waits behind other requests.
pub struct Requests {
    pub changes: SpscConsumer<Request, REQUEST_QUEUE>,
    pub stops: SpscConsumer<Request, REQUEST_QUEUE>,
}

/// What became of the last request in a line.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// 0 before the first request.
    pub id: u32,
    pub outcome: Outcome,
    /// How many alarms it acknowledged.
    pub alarms: u16,
}

/// All that other threads see of one scan, or of one look at the requests while no scan runs.
/// The variables are in a [`Snapshot`](crate::program::Snapshot), and only when somebody asks.
#[derive(Copy, Clone, Debug)]
pub struct Frame {
    pub cycle: u64,
    pub program: ProgramFrame,
    pub state: State,
    /// STOP or RUN when the PLC goes there by itself.
    pub next: Option<State>,
    /// Until the PLC tries to start the bus again.
    pub retry_in: Option<Duration>,
    /// False when the bus is stopped or starts.
    pub scan_runs: bool,
    /// The outputs that are on have the values of `[safe_outputs]`.
    pub has_safe_outputs: bool,
    /// How often the bus has started.
    pub bus_starts: u32,
    pub fault: Option<Fault>,
    pub answer: Answer,
    pub stop_answer: Answer,
    /// With forces applied.
    pub image: Image,
    /// How often the error flag of each encoder changed. It may come and go between two frames
    /// that somebody reads.
    pub encoder_error_changes: [u32; ENCODERS],
    pub jitter: JitterSnapshot,
}

pub struct ProgramHost {
    program: ScanProgram,
    requests: Requests,
    answer: Answer,
    stop_answer: Answer,
    machine: Machine,
    retry_in: Option<Duration>,
    bus_starts: u32,
    cycle: u64,
    encoder_errors: [bool; ENCODERS],
    encoder_error_changes: [u32; ENCODERS],
    safe_outputs: SafeOutputs<DQ_BYTES, AQ_CHANNELS>,
}

impl ProgramHost {
    pub fn new(program: ScanProgram, requests: Requests, machine: Machine) -> Self {
        Self::with_safe_outputs(program, requests, machine, SafeOutputs::new())
    }

    pub fn with_safe_outputs(
        program: ScanProgram,
        requests: Requests,
        machine: Machine,
        safe_outputs: SafeOutputs<DQ_BYTES, AQ_CHANNELS>,
    ) -> Self {
        Self {
            program,
            requests,
            answer: Answer::default(),
            stop_answer: Answer::default(),
            machine,
            retry_in: None,
            bus_starts: 0,
            cycle: 0,
            encoder_errors: [false; ENCODERS],
            encoder_error_changes: [0; ENCODERS],
            safe_outputs,
        }
    }

    pub fn frame(&self, cycle: u64, image: &Image, jitter: &JitterSnapshot) -> Frame {
        Frame {
            cycle,
            program: self.program.frame(),
            state: self.machine.state(),
            next: self.machine.next(),
            retry_in: self.retry_in,
            scan_runs: self.machine.scan_runs(),
            has_safe_outputs: self.machine.has_safe_outputs(),
            bus_starts: self.bus_starts,
            fault: self.machine.fault(),
            answer: self.answer,
            stop_answer: self.stop_answer,
            image: *image,
            encoder_error_changes: self.encoder_error_changes,
            jitter: *jitter,
        }
    }

    fn answer(&mut self, request: &Request) -> Answer {
        let handled = |is_allowed| match is_allowed {
            true => Outcome::Accepted,
            false => Outcome::Refused,
        };
        let (outcome, alarms) = match &request.command {
            Command::Start => (handled(self.machine.handle(Event::Start)), 0),
            Command::Stop => (handled(self.machine.handle(Event::Stop)), 0),
            Command::Reset => (handled(self.machine.handle(Event::Reset)), 0),
            Command::Write(write) => (self.program.write(write), 0),
            Command::Acknowledge(what) => self.program.acknowledge(what, self.cycle),
        };
        Answer {
            id: request.id,
            outcome,
            alarms,
        }
    }

    fn fault(&self, cause: Cause) -> Fault {
        Fault::at(self.cycle, cause)
    }

    pub fn state(&self) -> State {
        self.machine.state()
    }

    /// Prevents entering RUN (used when `--require-rt` is set and RT setup failed).
    pub fn forbid_run(&mut self) {
        self.machine.forbid_run();
    }

    pub fn bus_started(&mut self) {
        self.machine.handle(Event::BusStarted);
        self.bus_starts = self.bus_starts.wrapping_add(1);
        if self.machine.state() == State::Run {
            self.program.reset_task_stats();
        }
    }

    pub fn bus_did_not_start(&mut self, error: PlcError) {
        let fault = self.fault(Cause::Engine(error));
        self.machine.fail(Event::BusDidNotStart, fault);
    }

    pub fn retry_is_planned(&self) -> bool {
        self.machine.retry_is_planned()
    }

    pub fn retry_is_due(&mut self) {
        self.machine.handle(Event::RetryIsDue);
    }

    /// Only for people to see.
    pub fn set_retry_in(&mut self, retry_in: Option<Duration>) {
        self.retry_in = retry_in;
    }
}

impl PlcProgram<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES> for ProgramHost {
    fn step(&mut self, ctx: &ScanContext, image: &mut Image) {
        self.cycle = ctx.cycle;
        let was_running = self.machine.state() == State::Run;
        let mut ran = was_running;
        for _ in 0..REQUESTS_PER_TURN {
            let Some(request) = self.requests.changes.try_pop() else {
                break;
            };
            self.answer = self.answer(&request);
        }
        // Last, so a stop also undoes a start of the same scan.
        if let Some(request) = self.requests.stops.try_pop() {
            self.stop_answer = self.answer(&request);
        }
        if self.machine.state() != State::Run {
            self.program.drop_runs();
        } else if !was_running {
            self.program.reset_task_stats();
        }
        self.program.begin(self.cycle, ctx.monotonic_ns);

        for (i, encoder) in image.encoders_in.iter().enumerate() {
            if encoder.error != self.encoder_errors[i] {
                self.encoder_errors[i] = encoder.error;
                self.encoder_error_changes[i] = self.encoder_error_changes[i].wrapping_add(1);
            }
        }

        if self.machine.state() == State::Run {
            ran = true;
            // In STOP/FAULT program time stands still (R-9.1.3), so only consecutive RUN scans
            // advance by real elapsed time.
            let dt_ns = if was_running {
                ctx.elapsed_or_period_ns()
            } else {
                ctx.period_ns
            };
            if let Err(error) = self.program.run(ctx.cycle, dt_ns, image) {
                let cause = Cause::Program {
                    fault: error,
                    generation: self.program.frame().generation,
                };
                let fault = self.fault(cause);
                self.machine.fail(Event::ProgramFault, fault);
            }
        }
        let runs = self.machine.state() == State::Run;
        if !runs {
            self.apply_safe_outputs(image);
        }
        // Nobody may be able to ask after the PLC has left RUN, and saving needs the last values.
        let moment = Moment {
            cycle: ctx.cycle,
            clock_ns: ctx.monotonic_ns,
            is_scan: self.machine.scan_runs(),
            is_late: ctx.overrun,
            runs,
        };
        self.program.end(&moment, image, ran && !runs);
    }

    fn outputs_enabled(&self) -> bool {
        self.machine.state() == State::Run
    }

    fn apply_safe_outputs(&self, image: &mut Image) {
        if self.machine.has_safe_outputs() {
            image.apply_safe_outputs(&self.safe_outputs);
        } else {
            image.clear_outputs();
        }
    }

    fn fault_code(&self) -> u16 {
        self.machine.fault().map_or(0, |fault| fault.cause.code())
    }

    fn tasks_run(&self) -> u16 {
        self.program.tasks_run()
    }

    fn on_engine_fault(&mut self, error: PlcError) {
        let fault = self.fault(Cause::Engine(error));
        self.machine.fail(Event::ScanEnded, fault);
    }

    fn on_engine_end(&mut self, image: &Image) {
        self.program.finish(self.cycle, image);
    }
}
