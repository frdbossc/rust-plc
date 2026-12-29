//! A program host that is scanned by hand, and programs for it.

use std::sync::{Arc, Mutex, MutexGuard};

use allocation_counter::measure;
use plc_core::{PlcProgram, SafeOutputs, ScanContext};
use plc_rt::{spsc_channel, JitterSnapshot, SpscProducer};
use plc_runtime::desk::{Desk, Result, Scan};
use plc_runtime::host::{Answer, Command, Frame, ProgramHost, Request, Requests, REQUEST_QUEUE};
use plc_runtime::program::{Acknowledge, Outcome, ProgramFrame, ScanProgram, Write};
use plc_runtime::service::ServiceError;
use plc_runtime::state::{Machine as States, State};
use plc_runtime::Image;
use plc_vm::memory::DATA_START;
use plc_vm::{
    Artifact, Block, Elementary, IntType, LineEntry, Lines, Machine, MemType, Op, Place, Program,
    Symbols,
};

use crate::vm::builder::{load, store, Builder};
use crate::vm::names::{Names, NONE, RETAIN};

pub const PERIOD_NS: u64 = 1_000_000;

/// Puts a program, its symbols and one line for each instruction together.
pub fn artifact(names: Names, file: &str, write: impl FnOnce(&mut Builder, &Symbols)) -> Artifact {
    let size = names.end - DATA_START;
    let symbols = names.build();
    let mut b = Builder::new();
    b.var(&vec![0; size as usize]);
    write(&mut b, &symbols);
    let program = b.build();
    let line = |pc: u32| LineEntry {
        pc,
        file: 0,
        line: pc + 1,
    };
    let artifact = Artifact {
        lines: Arc::new(Lines {
            files: vec![file.to_string()],
            entries: (0..program.code.len() as u32).map(line).collect(),
        }),
        program: Arc::new(program),
        symbols: Arc::new(symbols),
        alarms: Arc::default(),
        source_hash: [0; 32],
    };
    // Through the file, so the program has its number and everything is checked.
    Artifact::decode(&artifact.encode()).unwrap()
}

/// Where a variable is.
pub fn at(symbols: &Symbols, path: &str) -> u32 {
    match symbols.find(path).expect(path).place {
        Place::Byte(at) => at,
        Place::Bit(..) => panic!("{path} is a bit"),
    }
}

/// In every scan: `Main.Count` goes up by 1, the timer `Main.t` runs, and `%QB1` gets `number`.
/// `extra` variables of 8 bytes stand in front of these, so their places differ. `Main.Kept` does
/// nothing. All three are retained.
pub fn counting(number: u8, extra: u32) -> Artifact {
    let mut n = Names::new();
    let lint = n.elementary(Elementary::Lint);
    let ton = n.standard(Block::Ton);
    let int = n.elementary(Elementary::Int);
    for index in 0..extra {
        n.var(&format!("Extra{index}"), lint, NONE);
    }
    n.var("Count", lint, RETAIN);
    n.var("Kept", int, RETAIN);
    n.var("t", ton, RETAIN);
    n.at("Input", int, Place::Byte(64));
    n.at("Number", int, Place::Byte(96 + 64));
    artifact(n, "src/count.st", |b, symbols| {
        let lint = MemType::I64;
        let count = at(symbols, "Main.Count");
        let day = b.number(86_400_000_000_000);
        b.op(load(lint, count)).op(Op::PushI { value: 1 });
        b.op(Op::Add { ty: IntType::I64 }).op(store(lint, count));
        b.op(Op::PushB { value: true });
        b.op(store(MemType::Bool, at(symbols, "Main.t.IN")));
        b.op(Op::PushI64 { number: day });
        b.op(store(lint, at(symbols, "Main.t.PT")));
        b.op(Op::Addr {
            at: at(symbols, "Main.t"),
        });
        b.op(Op::RunBlock { block: Block::Ton });
        b.op(Op::PushI {
            value: number.into(),
        });
        b.op(store(MemType::U8, 96 + 1));
        b.op(Op::PushI {
            value: number.into(),
        });
        b.op(store(MemType::I16, 96 + 64)).op(Op::Ret);
    })
}

/// Divides by `Main.Divisor`, which is 0, on line `1 + lines`.
pub fn dividing(lines: u32) -> Artifact {
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    n.var("Divisor", dint, NONE);
    artifact(n, "src/divide.st", |b, symbols| {
        b.op(Op::PushB { value: true });
        b.op(store(MemType::Bool, 96));
        for _ in 0..lines / 2 {
            b.op(Op::Now).op(Op::Drop);
        }
        b.op(Op::PushI { value: 1 });
        b.op(load(MemType::I32, at(symbols, "Main.Divisor")));
        b.op(Op::Div { ty: IntType::I32 }).op(Op::Drop).op(Op::Ret);
    })
}

pub fn machine(artifact: &Artifact) -> Machine {
    Machine::new(Arc::clone(&artifact.program))
}

/// A `Program` is large, so tests change it like this.
pub fn change_program(artifact: &Artifact, change: impl FnOnce(&mut Program)) -> Artifact {
    let mut artifact = artifact.clone();
    change(Arc::make_mut(&mut artifact.program));
    Artifact::decode(&artifact.encode()).unwrap()
}

pub struct Turning {
    pub host: ProgramHost,
    requests: SpscProducer<Request, REQUEST_QUEUE>,
    stops: SpscProducer<Request, REQUEST_QUEUE>,
    pub image: Image,
    pub cycle: u64,
    last_id: u32,
    last: Frame,
    /// As when the process stops.
    pub has_ended: bool,
    /// The run of the engine ends while the next one waits for the scan.
    pub ends_in_next_wait: bool,
    /// The scan makes a turn just before the next write.
    pub turns_before_write: bool,
    pub clock_ns: u64,
    /// From one turn to the next. So long that no copy has to wait for its turn.
    pub clock_step_ns: u64,
    /// Real elapsed scan time passed in `ScanContext::elapsed_ns` (`0` = nominal `PERIOD_NS`).
    pub elapsed_ns: u64,
    /// The scan before the next one ended too late.
    pub is_late: bool,
}

/// Runs a turn whenever somebody waits for the scan.
pub struct Bench(Mutex<Turning>);

impl Bench {
    pub fn new(artifact: &Artifact, start: State) -> (Desk, Bench) {
        let (desk, bench) = Self::starting(artifact, machine(artifact), start);
        bench.lock().host.bus_started();
        bench.turn();
        (desk, bench)
    }

    pub fn with_safe_outputs(
        artifact: &Artifact,
        start: State,
        safe: SafeOutputs<8, 8>,
    ) -> (Desk, Bench) {
        let (desk, scan) = Desk::new(artifact.clone(), machine(artifact));
        let (requests, changes) = spsc_channel();
        let (stops, stop_reader) = spsc_channel();
        let lines = Requests {
            changes,
            stops: stop_reader,
        };
        let host = ProgramHost::with_safe_outputs(scan, lines, States::new(start, false), safe);
        let image = Image::new();
        let last = host.frame(0, &image, &JitterSnapshot::default());
        let bench = Bench(Mutex::new(Turning {
            host,
            requests,
            stops,
            image,
            cycle: 0,
            last_id: 0,
            last,
            has_ended: false,
            ends_in_next_wait: false,
            turns_before_write: false,
            clock_ns: 0,
            clock_step_ns: 1_000_000_000,
            elapsed_ns: 0,
            is_late: false,
        }));
        bench.lock().host.bus_started();
        bench.turn();
        (desk, bench)
    }

    /// The bus has not started yet.
    pub fn starting(artifact: &Artifact, machine: Machine, start: State) -> (Desk, Bench) {
        let (desk, scan) = Desk::new(artifact.clone(), machine);
        (desk, Self::with_scan(scan, start))
    }

    pub fn with_scan(scan: ScanProgram, start: State) -> Bench {
        let (requests, changes) = spsc_channel();
        let (stops, stop_reader) = spsc_channel();
        let lines = Requests {
            changes,
            stops: stop_reader,
        };
        let host = ProgramHost::new(scan, lines, States::new(start, false));
        let image = Image::new();
        let last = host.frame(0, &image, &JitterSnapshot::default());
        Bench(Mutex::new(Turning {
            host,
            requests,
            stops,
            image,
            cycle: 0,
            last_id: 0,
            last,
            has_ended: false,
            ends_in_next_wait: false,
            turns_before_write: false,
            clock_ns: 0,
            clock_step_ns: 1_000_000_000,
            elapsed_ns: 0,
            is_late: false,
        }))
    }

    pub fn lock(&self) -> MutexGuard<'_, Turning> {
        self.0.lock().unwrap()
    }

    /// One scan, or one look at the requests. It must not allocate or free anything.
    pub fn turn(&self) -> Frame {
        self.lock().turn()
    }

    /// Gives a command and runs one turn.
    pub fn command(&self, command: Command) -> Outcome {
        self.answer(command).outcome
    }

    fn answer(&self, command: Command) -> Answer {
        let mut turning = self.lock();
        turning.last_id += 1;
        let id = turning.last_id;
        let is_stop = command == Command::Stop;
        let line = match is_stop {
            true => &mut turning.stops,
            false => &mut turning.requests,
        };
        line.try_push(Request { id, command }).unwrap();
        let frame = turning.turn();
        let answer: Answer = match is_stop {
            true => frame.stop_answer,
            false => frame.answer,
        };
        assert_eq!(answer.id, id);
        answer
    }

    /// Queues a request without a turn.
    pub fn push(&self, id: u32, command: Command) {
        let mut turning = self.lock();
        let line = match command {
            Command::Stop => &mut turning.stops,
            _ => &mut turning.requests,
        };
        line.try_push(Request { id, command }).unwrap();
    }
}

impl Turning {
    /// The part of the last frame that is about the program.
    pub fn program_frame(&self) -> ProgramFrame {
        self.last.program
    }

    /// The end of a run of the engine, as after a bus fault.
    pub fn end_run(&mut self) {
        self.host.on_engine_end(&self.image);
        let jitter = JitterSnapshot::default();
        self.last = self.host.frame(self.cycle, &self.image, &jitter);
    }

    pub fn turn(&mut self) -> Frame {
        self.clock_ns += self.clock_step_ns;
        let ctx = ScanContext {
            cycle: self.cycle,
            period_ns: PERIOD_NS,
            elapsed_ns: self.elapsed_ns,
            monotonic_ns: self.clock_ns,
            overrun: self.is_late,
            ..ScanContext::default()
        };
        let mut frame = None;
        let work = measure(|| {
            self.host.step(&ctx, &mut self.image);
            let jitter = JitterSnapshot::default();
            frame = Some(self.host.frame(self.cycle, &self.image, &jitter));
        });
        assert_eq!((work.count_total, work.count_current), (0, 0));
        self.cycle += 1;
        self.last = frame.unwrap();
        self.last
    }
}

impl Scan for Bench {
    fn now(&self) -> ProgramFrame {
        self.lock().last.program
    }

    fn wait(&self, done: &dyn Fn(&ProgramFrame) -> bool) -> Result<ProgramFrame> {
        if std::mem::take(&mut self.lock().ends_in_next_wait) {
            self.lock().end_run();
        }
        for _ in 0..20 {
            let frame = self.now();
            if done(&frame) {
                return Ok(frame);
            }
            if self.has_ended() {
                return Err(ServiceError::Conflict("ended".to_string()));
            }
            self.turn();
        }
        Err(ServiceError::NoAnswer("no answer".to_string()))
    }

    fn write(&self, write: Write) -> Result<Outcome> {
        if std::mem::take(&mut self.lock().turns_before_write) {
            self.turn();
        }
        Ok(self.command(Command::Write(write)))
    }

    fn acknowledge(&self, what: Acknowledge) -> Result<(Outcome, usize)> {
        if std::mem::take(&mut self.lock().turns_before_write) {
            self.turn();
        }
        let answer = self.answer(Command::Acknowledge(what));
        Ok((answer.outcome, answer.alarms.into()))
    }

    fn has_ended(&self) -> bool {
        self.lock().has_ended
    }
}
