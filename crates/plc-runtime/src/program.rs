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
use plc_vm::memory::{DATA_START, INPUTS_START, MAX_TASKS, OUTPUTS_START};
use plc_vm::{
    Alarm, CopyPlan, Elementary, IoBytes, Kind, Machine, Place, Symbols, TaskState, TypeDef,
    VmFault,
};

use crate::alarms::{self, Event, Follow, Report, Reporter, Reports, Watch};
use crate::{io, Image, AI_CHANNELS, ENCODERS};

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

/// Pre-resolved byte offsets for optional terminal-status BOOL arrays in the program.
/// Resolved once outside the scan loop so each scan only performs direct byte writes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StatusBindings {
    ai_error: Box<[(u8, u32)]>,
    ai_overrange: Box<[(u8, u32)]>,
    ai_underrange: Box<[(u8, u32)]>,
    enc_error: Box<[(u8, u32)]>,
}

impl StatusBindings {
    fn resolve(symbols: &Symbols) -> Self {
        let programs = program_names(symbols);
        Self {
            ai_error: find_bool_offsets(symbols, &programs, "IO_AI_ERROR", AI_CHANNELS),
            ai_overrange: find_bool_offsets(symbols, &programs, "IO_AI_OVERRANGE", AI_CHANNELS),
            ai_underrange: find_bool_offsets(symbols, &programs, "IO_AI_UNDERRANGE", AI_CHANNELS),
            enc_error: find_bool_offsets(symbols, &programs, "IO_ENC_ERROR", ENCODERS),
        }
    }

    /// Writes current terminal status flags directly into VM memory.
    /// Zero allocations, zero locks, zero symbol lookups.
    fn write(&self, machine: &mut Machine, image: &Image) {
        for &(ch, offset) in &self.ai_error {
            machine.write(offset, &[u8::from(image.ai_status[usize::from(ch)].error)]);
        }
        for &(ch, offset) in &self.ai_overrange {
            machine.write(
                offset,
                &[u8::from(image.ai_status[usize::from(ch)].overrange)],
            );
        }
        for &(ch, offset) in &self.ai_underrange {
            machine.write(
                offset,
                &[u8::from(image.ai_status[usize::from(ch)].underrange)],
            );
        }
        for &(ch, offset) in &self.enc_error {
            machine.write(
                offset,
                &[u8::from(image.encoders_in[usize::from(ch)].error)],
            );
        }
    }
}

fn program_names(symbols: &Symbols) -> Vec<&str> {
    symbols
        .roots
        .iter()
        .filter_map(|root| {
            matches!(
                symbols.get(root.ty),
                Some(TypeDef::Structure {
                    kind: Kind::Program,
                    ..
                })
            )
            .then_some(root.name.as_str())
        })
        .collect()
}

/// Finds every global or PROGRAM-local `ARRAY[0..N-1] OF BOOL` binding for `array`, so two
/// different PROGRAMs declaring local terminal-status arrays both receive live updates.
fn find_bool_offsets(
    symbols: &Symbols,
    programs: &[&str],
    array: &str,
    count: usize,
) -> Box<[(u8, u32)]> {
    let check = |leaf: plc_vm::Leaf| {
        let Place::Byte(offset) = leaf.place else {
            return None;
        };
        if offset < DATA_START {
            return None;
        }
        matches!(
            symbols.get(leaf.ty),
            Some(TypeDef::Elementary(Elementary::Bool))
        )
        .then_some(offset)
    };
    let mut out = Vec::new();
    for index in 0..count {
        if let Some(offset) = symbols.find(&format!("{array}[{index}]")).and_then(check) {
            out.push((index as u8, offset));
        }
        for program in programs {
            if let Some(offset) = symbols
                .find(&format!("{program}.{array}[{index}]"))
                .and_then(check)
            {
                out.push((index as u8, offset));
            }
        }
    }
    out.into_boxed_slice()
}

/// A program with everything that belongs to it in the scan.
pub struct Loaded {
    machine: Machine,
    alarms: Watch,
    bindings: StatusBindings,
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
        Self::with_bindings(machine, alarms, StatusBindings::default(), generation)
    }

    /// Like [`Loaded::new`], resolving optional terminal-status BOOL arrays from `symbols` once
    /// outside the scan loop.
    pub fn with_symbols(
        machine: Machine,
        alarms: &[Arc<Alarm>],
        symbols: &Symbols,
        generation: u32,
    ) -> (Self, TripleBufferReader<Snapshot>) {
        let bindings = StatusBindings::resolve(symbols);
        Self::with_bindings(machine, alarms, bindings, generation)
    }

    fn with_bindings(
        machine: Machine,
        alarms: &[Arc<Alarm>],
        bindings: StatusBindings,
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
            bindings,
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
    /// Per-task counters and status in `Program::tasks` order; only the first `task_count` entries
    /// are valid.
    pub tasks: [TaskState; MAX_TASKS],
    pub task_count: u8,
    /// Longest call of `Machine::scan` in which the slow-task slice was used up, in microseconds.
    pub full_slice_us: Option<u32>,
    /// True while an online change is waiting for open task runs to end (R-16.7.1).
    pub change_waiting: bool,
    /// Monotonic timestamp (ns) when the waiting online change arrived.
    pub change_since_ns: u64,
    /// `Program::id` of the waiting online change, or 0 when none waits.
    pub change_target_id: u32,
    /// Bitmask of tasks the waiting online change is waiting for. Kept non-zero on the final
    /// handoff scan between the last open run ending and the next `begin()` swapping the program.
    pub change_waits_mask: u16,
    /// Number of scans the current online change has waited (`0` when none waits, `>= 2` when it
    /// has waited longer than one scan).
    pub change_wait_scans: u32,
    /// Monotonically incremented each time task counters are reset (START or new program), so
    /// task event tracking never misses a reset between polls.
    pub stats_epoch: u32,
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
    /// An online change waiting for open task runs to finish (R-16.7.1).
    waiting: Option<Box<Change>>,
    /// Monotonic timestamp (ns) when `waiting` arrived.
    waiting_since_ns: u64,
    /// How many scans `waiting` has waited so far.
    waiting_scans: u32,
    /// Incremented whenever task counters reset (START or online change).
    stats_epoch: u32,
    /// What found no room on the way back. It is tried again in each turn.
    held: Option<Returned>,
    wanted: Arc<AtomicBool>,
    reporter: Reporter,
    /// Somebody wrote a variable since the last look at the alarms.
    is_written: bool,
    /// The program is new in this turn, so its buffers still have the start values.
    is_new: bool,
    /// Longest call of `Machine::scan` in which the slice was used up, in microseconds.
    full_slice_us: Option<u32>,
    /// Bitmask of tasks that ran in the current turn.
    tasks_run: u16,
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
            waiting: None,
            waiting_since_ns: 0,
            waiting_scans: 0,
            stats_epoch: 0,
            held: None,
            wanted: Arc::clone(&wanted),
            reporter,
            is_written: false,
            is_new: false,
            full_slice_us: None,
            tasks_run: 0,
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
        scan.sync_tasks();
        (scan, lines, alarms)
    }

    pub fn frame(&self) -> ProgramFrame {
        self.frame
    }

    /// Bitmask of tasks that ran in the last scan of this turn.
    pub fn tasks_run(&self) -> u16 {
        self.tasks_run
    }

    /// Drops all open task runs (R-16.6.2). Called outside RUN and at engine end.
    pub fn drop_runs(&mut self) {
        self.active.machine.drop_runs();
        self.tasks_run = 0;
        self.sync_tasks();
    }

    /// Resets per-task counters and `full_slice_us` on START.
    pub fn reset_task_stats(&mut self) {
        self.active.machine.reset_task_stats();
        self.full_slice_us = None;
        self.tasks_run = 0;
        self.stats_epoch = self.stats_epoch.wrapping_add(1);
        self.sync_tasks();
    }

    fn sync_tasks(&mut self) {
        let states = self.active.machine.tasks();
        let count = states.len().min(MAX_TASKS);
        self.frame.tasks[..count].copy_from_slice(&states[..count]);
        for slot in &mut self.frame.tasks[count..] {
            *slot = TaskState::default();
        }
        self.frame.task_count = count as u8;
        self.frame.full_slice_us = self.full_slice_us;
        self.frame.change_waiting = self.waiting.is_some();
        self.frame.change_since_ns = if self.waiting.is_some() {
            self.waiting_since_ns
        } else {
            0
        };
        self.frame.change_wait_scans = if self.waiting.is_some() {
            self.waiting_scans
        } else {
            0
        };
        self.frame.stats_epoch = self.stats_epoch;
        self.frame.change_target_id = self
            .waiting
            .as_ref()
            .map_or(0, |change| change.program.machine.program().id);
        if self.waiting.is_some() {
            let mut open_mask = 0u16;
            for (i, state) in self.frame.tasks[..count].iter().enumerate() {
                if state.open_scans > 0 {
                    open_mask |= 1u16 << i;
                }
            }
            if open_mask != 0 {
                self.frame.change_waits_mask = open_mask;
            }
        } else {
            self.frame.change_waits_mask = 0;
        }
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

    /// The start of a turn. Puts a new program in the place of the active one when no task run is
    /// open, or holds the change until open runs finish (R-16.7.1).
    pub fn begin(&mut self, cycle: u64, clock_ns: u64) {
        self.frame.turn = self.frame.turn.wrapping_add(1);
        self.tasks_run = 0;
        self.give_back();
        if self.is_written {
            self.look_at_alarms(cycle);
        }
        self.reporter.tell_missing(self.report(cycle, 0));

        if self.waiting.is_none() && self.held.is_none() {
            if let Some(change) = self.changes.try_pop() {
                if change.from != self.active.generation {
                    self.held = Some(Returned {
                        change,
                        accepted: false,
                    });
                    self.give_back();
                } else if self.active.machine.is_open() {
                    self.waiting = Some(change);
                    self.waiting_since_ns = if clock_ns != 0 {
                        clock_ns
                    } else {
                        monotonic_now_ns()
                    };
                    self.waiting_scans = 1;
                } else {
                    self.apply_change(change, cycle);
                }
            }
        } else if self.waiting.is_some() {
            if self.held.is_none() && !self.active.machine.is_open() {
                if let Some(change) = self.waiting.take() {
                    self.waiting_scans = 0;
                    self.apply_change(change, cycle);
                }
            } else {
                self.waiting_scans = self.waiting_scans.saturating_add(1);
            }
        }
        self.active.machine.hold(self.waiting.is_some());
        self.sync_tasks();
    }

    fn apply_change(&mut self, mut change: Box<Change>, cycle: u64) {
        self.active.machine.hold(false);
        let new = &mut change.program;
        new.machine
            .take_over(&self.active.machine, &mut change.plan);
        // The numbers of removed alarms are those of the old program.
        let report = self.report(cycle, 0);
        let (alarms, old) = (&mut new.alarms, &self.active.alarms);
        alarms.take_over(old, &change.alarms, &mut self.reporter, report);
        std::mem::swap(&mut self.active, new);
        self.frame.generation = self.active.generation;
        self.full_slice_us = None;
        self.stats_epoch = self.stats_epoch.wrapping_add(1);
        self.count_alarms();
        self.is_new = true;
        self.held = Some(Returned {
            change,
            accepted: true,
        });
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

    /// One scan of the program, `dt_ns` after the one before, and a look at its alarms. Also
    /// after an error: what was called before it counts.
    pub fn run(&mut self, cycle: u64, dt_ns: u64, image: &mut Image) -> Result<(), VmFault> {
        self.active.bindings.write(&mut self.active.machine, image);
        let mut bytes = io::from_image(image);
        let start = monotonic_now_ns();
        let result = self.active.machine.scan(dt_ns, &mut bytes);
        let took_us =
            u32::try_from(monotonic_now_ns().saturating_sub(start) / 1_000).unwrap_or(u32::MAX);
        if self.active.machine.slice_is_used_up() {
            self.full_slice_us = Some(self.full_slice_us.map_or(took_us, |prev| prev.max(took_us)));
        }
        self.tasks_run = self.active.machine.tasks_run();
        io::outputs_to_image(&bytes, image);
        self.look_at_alarms(cycle);
        self.sync_tasks();
        result
    }

    /// The end of a run of the engine, after its last turn. This counts as a turn of its own:
    /// somebody may wait for a copy that is newer than the last one.
    pub fn finish(&mut self, cycle: u64, image: &Image) {
        self.frame.turn = self.frame.turn.wrapping_add(1);
        self.active.machine.drop_runs();
        self.tasks_run = 0;
        self.sync_tasks();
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
