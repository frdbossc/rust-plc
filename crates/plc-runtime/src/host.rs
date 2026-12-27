//! Runs the program inside the scan, and takes the requests.
//!
//! Nothing here allocates, locks or blocks.

use std::time::Duration;

use plc_core::{PlcError, PlcProgram, ScanContext};
use plc_rt::{JitterSnapshot, SpscConsumer, TripleBufferReader};
use plc_vm::{
    Value, VarImage, VarType, VmProgram, VmState, AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES,
    ENCODERS,
};

use crate::fault::{Cause, Fault};
use crate::state::{Event, Machine, State};
use crate::{Image, AXES};

/// Requests that can wait for the scan.
pub const REQUEST_QUEUE: usize = 64;
const REQUESTS_PER_SCAN: usize = 16;

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Command {
    Start,
    Stop,
    Reset,
    Write {
        ty: VarType,
        index: u8,
        value: Value,
    },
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
    pub accepted: bool,
}

/// All that other threads see of one scan, or of one look at the requests while no scan runs.
#[derive(Copy, Clone, Debug)]
pub struct Frame {
    pub cycle: u64,
    /// How often requests were taken. Unlike `cycle` this also counts while no scan runs.
    pub turn: u64,
    pub state: State,
    /// STOP or RUN when the PLC goes there by itself.
    pub next: Option<State>,
    /// Until the PLC tries to start the bus again.
    pub retry_in: Option<Duration>,
    /// False when the bus is stopped or starts.
    pub scan_runs: bool,
    /// How often the bus has started.
    pub bus_starts: u32,
    pub fault: Option<Fault>,
    pub answer: Answer,
    pub stop_answer: Answer,
    /// `VmProgram::crc32` of the program that is in use.
    pub program_crc: u32,
    pub vars: VarImage,
    /// With forces applied.
    pub image: Image,
    /// How often the error flag of each encoder changed. It may come and go between two frames
    /// that somebody reads.
    pub encoder_error_changes: [u32; ENCODERS],
    pub jitter: JitterSnapshot,
}

pub struct ProgramHost {
    /// The scan runs the program where the buffer holds it, so nothing is ever copied here.
    programs: TripleBufferReader<VmProgram>,
    program_crc: u32,
    requests: Requests,
    answer: Answer,
    stop_answer: Answer,
    vm: VmState,
    machine: Machine,
    retry_in: Option<Duration>,
    turn: u64,
    bus_starts: u32,
    cycle: u64,
    encoder_errors: [bool; ENCODERS],
    encoder_error_changes: [u32; ENCODERS],
}

impl ProgramHost {
    /// `vm` holds the start values.
    pub fn new(
        mut programs: TripleBufferReader<VmProgram>,
        requests: Requests,
        vm: VmState,
        machine: Machine,
    ) -> Self {
        Self {
            program_crc: programs.read().crc32,
            programs,
            requests,
            answer: Answer::default(),
            stop_answer: Answer::default(),
            vm,
            machine,
            retry_in: None,
            turn: 0,
            bus_starts: 0,
            cycle: 0,
            encoder_errors: [false; ENCODERS],
            encoder_error_changes: [0; ENCODERS],
        }
    }

    pub fn frame(&self, cycle: u64, image: &Image, jitter: &JitterSnapshot) -> Frame {
        Frame {
            cycle,
            turn: self.turn,
            state: self.machine.state(),
            next: self.machine.next(),
            retry_in: self.retry_in,
            scan_runs: self.machine.scan_runs(),
            bus_starts: self.bus_starts,
            fault: self.machine.fault(),
            answer: self.answer,
            stop_answer: self.stop_answer,
            program_crc: self.program_crc,
            vars: self.vm.vars(),
            image: *image,
            encoder_error_changes: self.encoder_error_changes,
            jitter: *jitter,
        }
    }

    fn answer(&mut self, request: Request) -> Answer {
        Answer {
            id: request.id,
            accepted: self.handle(request.command),
        }
    }

    /// Returns false when the state doesn't allow it.
    fn handle(&mut self, command: Command) -> bool {
        self.machine.handle(match command {
            Command::Start => Event::Start,
            Command::Stop => Event::Stop,
            Command::Reset => Event::Reset,
            Command::Write { ty, index, value } => {
                return self.vm.write(ty, index, value).is_ok();
            }
        })
    }

    fn fault(&self, cause: Cause) -> Fault {
        Fault::at(self.cycle, cause)
    }

    pub fn state(&self) -> State {
        self.machine.state()
    }

    pub fn bus_started(&mut self) {
        self.machine.handle(Event::BusStarted);
        self.bus_starts = self.bus_starts.wrapping_add(1);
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
        self.turn = self.turn.wrapping_add(1);
        for _ in 0..REQUESTS_PER_SCAN {
            let Some(request) = self.requests.changes.try_pop() else {
                break;
            };
            self.answer = self.answer(request);
        }
        // Last, so a stop also undoes a start of the same scan.
        if let Some(request) = self.requests.stops.try_pop() {
            self.stop_answer = self.answer(request);
        }

        for (i, encoder) in image.encoders_in.iter().enumerate() {
            if encoder.error != self.encoder_errors[i] {
                self.encoder_errors[i] = encoder.error;
                self.encoder_error_changes[i] = self.encoder_error_changes[i].wrapping_add(1);
            }
        }

        let program = self.programs.read();
        self.program_crc = program.crc32;
        if self.machine.state() == State::Run {
            if let Err(error) = self.vm.execute(program, ctx.period_ns, image) {
                let fault = self.fault(Cause::Program(error));
                self.machine.fail(Event::ProgramFault, fault);
            }
        }
    }

    fn outputs_enabled(&self) -> bool {
        self.machine.state() == State::Run
    }

    fn fault_code(&self) -> u16 {
        self.machine.fault().map_or(0, |fault| fault.cause.code())
    }

    fn on_engine_fault(&mut self, error: PlcError) {
        let fault = self.fault(Cause::Engine(error));
        self.machine.fail(Event::ScanEnded, fault);
    }
}
