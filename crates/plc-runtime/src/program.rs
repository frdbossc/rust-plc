//! The program in the scan: running it, exchanging it, and the copy of its data for others.
//!
//! Nothing here allocates, frees, locks or waits. A new program comes in a `Box`, and the same
//! `Box` goes back with the old one inside.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use plc_rt::{
    monotonic_now_ns, spsc_channel, triple_buffer_of, SpscConsumer, SpscProducer,
    TripleBufferReader, TripleBufferWriter,
};
use plc_vm::memory::{INPUTS_START, OUTPUTS_START};
use plc_vm::{Alarm, CopyPlan, IoBytes, Machine, VmFault};

use crate::alarms::{self, Event, Follow, Report, Reporter, Reports, Watch};
use crate::{io, Image};

/// Programs that can be on their way. The service sends one at a time.
const CHANGES: usize = 4;
/// Longest value of one variable: a STRING.
pub const MAX_VALUE: usize = 255;

/// Between two copies that somebody asked for. All readers share them, so more readers don't make
/// more copies.
const COPY_PAUSE_NS: u64 = 10_000_000;
/// The pause is also this many times as long as the last copy took. So copying takes about 2 % of
/// the time at most, however many variables there are: the time in the program stands still when
/// a scan takes too long.
const COPY_SHARE: u64 = 50;
/// The copy may have taken long because something else had the CPU.
const LONGEST_PAUSE_NS: u64 = 200_000_000;
/// A scan that comes too late anyway makes no copy, but nobody waits longer than this.
const LATE_LIMIT_NS: u64 = 500_000_000;

/// What the end of a turn needs to know.
#[derive(Copy, Clone, Debug)]
pub struct Moment {
    pub cycle: u64,
    /// Of a clock that never goes back.
    pub clock_ns: u64,
    /// It was a scan with the bus, which must be on time. Otherwise only a look at the requests.
    pub is_scan: bool,
    /// The scan before this one ended too late.
    pub is_late: bool,
    /// The program runs, and its outputs are on.
    pub runs: bool,
}

/// The variables, inputs and outputs at the end of one turn.
pub struct Snapshot {
    pub turn: u64,
    pub cycle: u64,
    /// The outputs were on, so forces counted for them. They are not in `data`.
    pub runs: bool,
    /// The program time.
    pub now_ns: i64,
    /// The memory of the program from address 0 up to its `data_end`.
    pub data: Box<[u8]>,
    /// When each alarm came and went, in the order of the list of alarms.
    pub alarms: Box<[alarms::Moment]>,
}

/// A program with everything that belongs to it in the scan.
pub struct Loaded {
    machine: Machine,
    alarms: Watch,
    copies: TripleBufferWriter<Snapshot>,
    generation: u32,
}

impl Loaded {
    /// Allocates the three buffers for readers and fills them with the start values, so the scan
    /// never waits for a page of memory, and there is always something to read.
    pub fn new(
        machine: Machine,
        alarms: &[Arc<Alarm>],
        generation: u32,
    ) -> (Self, TripleBufferReader<Snapshot>) {
        let alarms = Watch::new(alarms, machine.data());
        let (copies, reader) = triple_buffer_of([0; 3].map(|_| Snapshot {
            turn: 0,
            cycle: 0,
            runs: false,
            now_ns: machine.now_ns(),
            data: machine.data().into(),
            alarms: alarms.moments().into(),
        }));
        let loaded = Self {
            machine,
            alarms,
            copies,
            generation,
        };
        (loaded, reader)
    }
}

/// An online change on its way to the scan, and back.
pub struct Change {
    /// The new program. On the way back the old one, or still the new one when it is refused.
    pub program: Loaded,
    pub plan: CopyPlan,
    pub alarms: Follow,
    /// The generation that the plan is made for.
    pub from: u32,
}

/// A change that comes back. `accepted` is false when `Change::from` was not the active program.
pub struct Returned {
    pub change: Box<Change>,
    pub accepted: bool,
}

/// A new value for a variable. The place counts for one generation only.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Write {
    pub generation: u32,
    pub at: u32,
    pub len: u8,
    pub bytes: [u8; MAX_VALUE],
}

/// Acknowledges one alarm of a generation, or all alarms of whatever program runs.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Acknowledge {
    /// The generation, and the number in its list.
    pub alarm: Option<(u32, u16)>,
    /// See [`alarms::Book::ask`].
    pub token: u32,
}

/// What became of a request.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    Accepted,
    /// The state doesn't allow it.
    #[default]
    Refused,
    /// It was made for another program.
    Outdated,
}

/// The part of each frame that is about the program.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgramFrame {
    /// Counts the looks at the requests, also while no scan runs.
    pub turn: u64,
    /// Which program is active. Each one that is loaded gets the next number.
    pub generation: u32,
    /// The turn of the last copy for readers.
    pub data_turn: u64,
    /// How many alarms are active, and how many wait for somebody.
    pub alarms_active: u16,
    pub alarms_waiting: u16,
}

/// The ends of the lines that stay outside the scan.
pub struct ProgramLines {
    pub changes: SpscProducer<Box<Change>, CHANGES>,
    pub returned: SpscConsumer<Returned, CHANGES>,
    /// Set by somebody who wants a copy of the data.
    pub wanted: Arc<AtomicBool>,
}

/// The scan's side.
pub struct ScanProgram {
    active: Loaded,
    changes: SpscConsumer<Box<Change>, CHANGES>,
    returned: SpscProducer<Returned, CHANGES>,
    /// What found no room on the way back. It is tried again in each turn.
    held: Option<Returned>,
    wanted: Arc<AtomicBool>,
    reporter: Reporter,
    /// Somebody wrote a variable since the last look at the alarms.
    is_written: bool,
    /// The program is new in this turn, so its buffers still have the start values.
    is_new: bool,
    /// When the last copy was made, and how long the next one that somebody asks for has to wait.
    copied_ns: u64,
    pause_ns: u64,
    frame: ProgramFrame,
}

impl ScanProgram {
    pub fn new(program: Loaded) -> (Self, ProgramLines, Reports) {
        let (to_scan, changes) = spsc_channel();
        let (returned, from_scan) = spsc_channel();
        let wanted = Arc::new(AtomicBool::new(false));
        let (reporter, alarms) = alarms::queue();
        let frame = ProgramFrame {
            generation: program.generation,
            ..ProgramFrame::default()
        };
        let mut scan = Self {
            active: program,
            changes,
            returned,
            held: None,
            wanted: Arc::clone(&wanted),
            reporter,
            is_written: false,
            is_new: false,
            copied_ns: 0,
            pause_ns: 0,
            frame,
        };
        let lines = ProgramLines {
            changes: to_scan,
            returned: from_scan,
            wanted,
        };
        scan.count_alarms();
        (scan, lines, alarms)
    }

    pub fn frame(&self) -> ProgramFrame {
        self.frame
    }

    fn count_alarms(&mut self) {
        let (active, waiting) = self.active.alarms.counts();
        self.frame.alarms_active = active;
        self.frame.alarms_waiting = waiting;
    }

    /// For the reports of the alarms. The event and the time of day come later.
    fn report(&self, cycle: u64, token: u32) -> Report {
        Report {
            event: Event::Missing(0),
            cycle,
            unix_ms: 0,
            generation: self.active.generation,
            token,
        }
    }

    fn look_at_alarms(&mut self, cycle: u64) {
        let report = self.report(cycle, 0);
        let Loaded {
            machine, alarms, ..
        } = &mut self.active;
        alarms.look(machine.data(), &mut self.reporter, report);
        self.is_written = false;
        self.count_alarms();
    }

    /// Between two scans. Gives also how many it were.
    pub fn acknowledge(&mut self, what: &Acknowledge, cycle: u64) -> (Outcome, u16) {
        let alarm = match what.alarm {
            Some((generation, _)) if generation != self.active.generation => {
                return (Outcome::Outdated, 0);
            }
            alarm => alarm.map(|(_, number)| number),
        };
        if self.is_written {
            self.look_at_alarms(cycle);
        }
        let report = self.report(cycle, what.token);
        let Loaded {
            machine, alarms, ..
        } = &mut self.active;
        let count = alarms.acknowledge(alarm, machine, &mut self.reporter, report);
        self.count_alarms();
        (Outcome::Accepted, count)
    }

    /// The start of a turn. Puts a new program in the place of the active one, when there is
    /// one. So the change is always between two scans.
    pub fn begin(&mut self, cycle: u64) {
        self.frame.turn = self.frame.turn.wrapping_add(1);
        self.give_back();
        if self.is_written {
            self.look_at_alarms(cycle);
        }
        self.reporter.tell_missing(self.report(cycle, 0));
        if self.held.is_some() {
            return;
        }
        let Some(mut change) = self.changes.try_pop() else {
            return;
        };
        let accepted = change.from == self.active.generation;
        if accepted {
            let new = &mut change.program;
            new.machine.take_over(&self.active.machine, &change.plan);
            // The numbers of removed alarms are those of the old program.
            let report = self.report(cycle, 0);
            let (alarms, old) = (&mut new.alarms, &self.active.alarms);
            alarms.take_over(old, &change.alarms, &mut self.reporter, report);
            std::mem::swap(&mut self.active, new);
            self.frame.generation = self.active.generation;
            self.count_alarms();
            self.is_new = true;
        }
        self.held = Some(Returned { change, accepted });
        self.give_back();
    }

    fn give_back(&mut self) {
        if let Some(returned) = self.held.take() {
            self.held = self.returned.try_push(returned).err();
        }
    }

    pub fn write(&mut self, write: &Write) -> Outcome {
        if write.generation != self.active.generation {
            return Outcome::Outdated;
        }
        let bytes = &write.bytes[..usize::from(write.len)];
        match self.active.machine.write(write.at, bytes) {
            true => {
                self.is_written = true;
                Outcome::Accepted
            }
            false => Outcome::Refused,
        }
    }

    /// One scan of the program, `dt_ns` after the one before, and a look at its alarms. Also after an error: what was called
    /// before it counts.
    pub fn run(&mut self, cycle: u64, dt_ns: u64, image: &mut Image) -> Result<(), VmFault> {
        let mut bytes = io::from_image(image);
        let result = self.active.machine.scan(dt_ns, &mut bytes);
        io::outputs_to_image(&bytes, image);
        self.look_at_alarms(cycle);
        result
    }

    /// The end of a run of the engine, after its last turn. This counts as a turn of its own:
    /// somebody may wait for a copy that is newer than the last one.
    pub fn finish(&mut self, cycle: u64, image: &Image) {
        self.frame.turn = self.frame.turn.wrapping_add(1);
        self.copy(cycle, false, image);
    }

    /// The end of a turn. Makes a copy of the data when somebody wants one and it doesn't hold up
    /// the scans too much, when `must` is set because nobody may be able to ask later, and for a
    /// new program.
    ///
    /// `image` has the inputs as the program sees them and the outputs. When it doesn't run they
    /// are off, or in FAULT the safe ones. The machine only gets them in a scan, so its own may be
    /// older.
    pub fn end(&mut self, moment: &Moment, image: &Image, must: bool) {
        let is_new = std::mem::take(&mut self.is_new);
        let is_wanted = || self.may_copy(moment) && self.wanted.load(Ordering::Acquire);
        if !(is_new || must || is_wanted()) {
            return;
        }
        let start = monotonic_now_ns();
        self.copy(moment.cycle, moment.runs, image);
        let took = monotonic_now_ns().saturating_sub(start);
        self.copied_ns = moment.clock_ns;
        self.pause_ns = (took * COPY_SHARE).clamp(COPY_PAUSE_NS, LONGEST_PAUSE_NS);
    }

    /// Whether this is a good moment for a copy that somebody asked for. The wish stays until it
    /// is one.
    fn may_copy(&self, moment: &Moment) -> bool {
        let since = moment.clock_ns.saturating_sub(self.copied_ns);
        !moment.is_scan || since >= self.pause_ns && (!moment.is_late || since >= LATE_LIMIT_NS)
    }

    fn copy(&mut self, cycle: u64, runs: bool, image: &Image) {
        // Before the copy, so that a wish that comes now gets the next one.
        self.wanted.store(false, Ordering::Release);
        let turn = self.frame.turn;
        let Loaded {
            machine,
            alarms,
            copies,
            ..
        } = &mut self.active;
        let IoBytes { inputs, outputs } = io::from_image(image);
        copies.write_with(|copy| {
            copy.turn = turn;
            copy.cycle = cycle;
            copy.runs = runs;
            copy.now_ns = machine.now_ns();
            // The buffers were made from this machine, so every place is there.
            for (start, bytes) in [
                (0, machine.data()),
                (INPUTS_START as usize, &inputs[..]),
                (OUTPUTS_START as usize, &outputs[..]),
            ] {
                if let Some(place) = copy.data.get_mut(start..start + bytes.len()) {
                    place.copy_from_slice(bytes);
                }
            }
            copy.alarms.copy_from_slice(alarms.moments());
        });
        self.frame.data_turn = turn;
    }
}
