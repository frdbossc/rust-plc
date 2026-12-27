//! Runs the program inside the scan, and holds its state: STOP, RUN or FAULT.
//!
//! Nothing here allocates, locks or blocks.

use std::fmt;

use plc_core::{PlcError, PlcProgram, ScanContext};
use plc_rt::{JitterSnapshot, SpscConsumer, TripleBufferReader};
use plc_vm::{
    Value, VarImage, VarType, VmProgram, VmState, AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES,
    ENCODERS,
};

use crate::fault::{Cause, Fault};
use crate::{Image, AXES};

/// Requests that can wait for the scan.
pub const REQUEST_QUEUE: usize = 64;
const REQUESTS_PER_SCAN: usize = 16;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum State {
    Stop,
    Run,
    Fault,
}

impl State {
    pub const ALL: [State; 3] = [State::Stop, State::Run, State::Fault];

    pub const fn as_str(self) -> &'static str {
        match self {
            State::Stop => "STOP",
            State::Run => "RUN",
            State::Fault => "FAULT",
        }
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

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

/// All that other threads see of one scan.
#[derive(Copy, Clone, Debug)]
pub struct Frame {
    pub cycle: u64,
    pub state: State,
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
    state: State,
    fault: Option<Fault>,
    cycle: u64,
    encoder_errors: [bool; ENCODERS],
    encoder_error_changes: [u32; ENCODERS],
}

impl ProgramHost {
    /// `vm` holds the start values. `start` is STOP or RUN.
    pub fn new(
        mut programs: TripleBufferReader<VmProgram>,
        requests: Requests,
        vm: VmState,
        start: State,
    ) -> Self {
        Self {
            program_crc: programs.read().crc32,
            programs,
            requests,
            answer: Answer::default(),
            stop_answer: Answer::default(),
            vm,
            state: start,
            fault: None,
            cycle: 0,
            encoder_errors: [false; ENCODERS],
            encoder_error_changes: [0; ENCODERS],
        }
    }

    pub fn frame(&self, cycle: u64, image: &Image, jitter: &JitterSnapshot) -> Frame {
        Frame {
            cycle,
            state: self.state,
            fault: self.fault,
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
        match (command, self.state) {
            (Command::Start, State::Stop) => self.state = State::Run,
            (Command::Stop, State::Run) => self.state = State::Stop,
            (Command::Reset, State::Fault) => {
                self.state = State::Stop;
                self.fault = None;
            }
            (Command::Write { ty, index, value }, _) => {
                return self.vm.write(ty, index, value).is_ok();
            }
            _ => return false,
        }
        true
    }

    /// The first fault stays until it is reset.
    fn trip(&mut self, cause: Cause) {
        self.state = State::Fault;
        self.fault.get_or_insert(Fault {
            cause,
            cycle: self.cycle,
        });
    }
}

impl PlcProgram<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES> for ProgramHost {
    fn step(&mut self, ctx: &ScanContext, image: &mut Image) {
        self.cycle = ctx.cycle;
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
        if self.state == State::Run {
            if let Err(fault) = self.vm.execute(program, ctx.period_ns, image) {
                self.trip(Cause::Program(fault));
            }
        }
    }

    fn outputs_enabled(&self) -> bool {
        self.state == State::Run
    }

    fn fault_code(&self) -> u16 {
        self.fault.map_or(0, |fault| fault.cause.code())
    }

    fn on_engine_fault(&mut self, error: PlcError) {
        self.trip(Cause::Engine(error));
    }
}
