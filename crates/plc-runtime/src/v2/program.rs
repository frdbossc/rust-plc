//! The program in the scan: running it, exchanging it, and the copy of its data for others.
//!
//! Nothing here allocates, frees, locks or waits. A new program comes in a `Box`, and the same
//! `Box` goes back with the old one inside.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use plc_rt::{
    spsc_channel, triple_buffer_of, SpscConsumer, SpscProducer, TripleBufferReader,
    TripleBufferWriter,
};
use plc_vm::v2::memory::{INPUTS_START, OUTPUTS_START};
use plc_vm::v2::{CopyPlan, IoBytes, Machine, VmFault};

use crate::Image;

use super::io;

/// Programs that can be on their way. The service sends one at a time.
const CHANGES: usize = 4;
/// Longest value of one variable: a STRING.
pub const MAX_VALUE: usize = 255;

/// The variables, inputs and outputs at the end of one turn.
pub struct Snapshot {
    pub turn: u64,
    pub cycle: u64,
    /// The program time.
    pub now_ns: i64,
    /// The memory of the program from address 0 up to its `data_end`.
    pub data: Box<[u8]>,
}

/// A program with everything that belongs to it in the scan.
pub struct Loaded {
    machine: Machine,
    copies: TripleBufferWriter<Snapshot>,
    generation: u32,
}

impl Loaded {
    /// Allocates the three buffers for readers and fills them with the start values, so the scan
    /// never waits for a page of memory, and there is always something to read.
    pub fn new(machine: Machine, generation: u32) -> (Self, TripleBufferReader<Snapshot>) {
        let (copies, reader) = triple_buffer_of([0; 3].map(|_| Snapshot {
            turn: 0,
            cycle: 0,
            now_ns: machine.now_ns(),
            data: machine.data().into(),
        }));
        let loaded = Self {
            machine,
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
    /// The program is new in this turn, so its buffers still have the start values.
    is_new: bool,
    frame: ProgramFrame,
}

impl ScanProgram {
    pub fn new(program: Loaded) -> (Self, ProgramLines) {
        let (to_scan, changes) = spsc_channel();
        let (returned, from_scan) = spsc_channel();
        let wanted = Arc::new(AtomicBool::new(false));
        let frame = ProgramFrame {
            generation: program.generation,
            ..ProgramFrame::default()
        };
        let scan = Self {
            active: program,
            changes,
            returned,
            held: None,
            wanted: Arc::clone(&wanted),
            is_new: false,
            frame,
        };
        let lines = ProgramLines {
            changes: to_scan,
            returned: from_scan,
            wanted,
        };
        (scan, lines)
    }

    pub fn frame(&self) -> ProgramFrame {
        self.frame
    }

    /// The start of a turn. Puts a new program in the place of the active one, when there is
    /// one. So the change is always between two scans.
    pub fn begin(&mut self) {
        self.frame.turn = self.frame.turn.wrapping_add(1);
        self.give_back();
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
            std::mem::swap(&mut self.active, new);
            self.frame.generation = self.active.generation;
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
            true => Outcome::Accepted,
            false => Outcome::Refused,
        }
    }

    /// One scan of the program.
    pub fn run(&mut self, period_ns: u64, image: &mut Image) -> Result<(), VmFault> {
        let mut bytes = io::from_image(image);
        let result = self.active.machine.scan(period_ns, &mut bytes);
        io::outputs_to_image(&bytes, image);
        result
    }

    /// The end of a run of the engine, after its last turn. This counts as a turn of its own:
    /// somebody may wait for a copy that is newer than the last one.
    pub fn finish(&mut self, cycle: u64, image: &Image) {
        self.frame.turn = self.frame.turn.wrapping_add(1);
        self.end(cycle, image, true);
    }

    /// The end of a turn. Makes a copy of the data when somebody wants one, when `must` is set
    /// because nobody may be able to ask later, and for a new program.
    ///
    /// `image` has the inputs as the program sees them and its outputs, which are off when it
    /// doesn't run. The machine only gets them in a scan, so its own may be older.
    pub fn end(&mut self, cycle: u64, image: &Image, must: bool) {
        let is_wanted = self.wanted.swap(false, Ordering::AcqRel);
        let is_new = std::mem::take(&mut self.is_new);
        if !(is_wanted || is_new || must) {
            return;
        }
        let (turn, machine) = (self.frame.turn, &self.active.machine);
        let IoBytes { inputs, outputs } = io::from_image(image);
        self.active.copies.write_with(|copy| {
            copy.turn = turn;
            copy.cycle = cycle;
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
        });
        self.frame.data_turn = turn;
    }
}
