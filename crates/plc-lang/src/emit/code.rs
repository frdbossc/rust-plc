//! Collects the instructions of a program, with their lines, jumps and tables.

use std::collections::HashMap;

use plc_vm::memory::{MAX_OPS, MAX_STACK, MAX_TABLE};
use plc_vm::op::Flow;
use plc_vm::{CaseRange, CaseTable, IndexTable, LineEntry, Op};

/// A place that jumps go to. Its number stands in the jumps until the POU is ready.
#[derive(Copy, Clone, Debug)]
pub struct Label(u32);

#[derive(Copy, Clone, Default)]
struct LabelInfo {
    /// A jump goes there.
    used: bool,
    at: Option<u32>,
}

/// File and line.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub file: u16,
    pub line: u32,
}

#[derive(Default)]
pub struct Code {
    pub ops: Vec<Op>,
    /// Bitset of statement and loop-pass marks (R-16.3.1), 1 bit per instruction.
    marks: Vec<u8>,
    /// Whether the next emitted instruction gets a mark bit.
    mark_pending: bool,
    pub lines: Vec<LineEntry>,
    pub numbers: Vec<u64>,
    pub indexes: Vec<IndexTable>,
    pub cases: Vec<CaseTable>,
    known_numbers: HashMap<u64, u32>,
    known_indexes: HashMap<IndexTable, u16>,
    /// Where the instructions that follow come from.
    pub line: Line,
    /// Whether the next instruction can run. The verifier refuses what can't, so nothing is
    /// added while this is false.
    pub reachable: bool,
    /// Values on the stack.
    depth: usize,
    /// More values than the stack has places.
    pub is_too_deep: bool,
    /// More instructions, or entries in a table, than a program can have.
    pub is_too_large: bool,
    labels: Vec<LabelInfo>,
    /// The first instruction and `CASE` of this POU.
    start: (usize, usize),
}

impl Code {
    /// Starts a POU.
    pub fn begin(&mut self) {
        self.labels.clear();
        self.start = (self.ops.len(), self.cases.len());
        self.reachable = true;
        self.mark_pending = false;
        self.depth = 0;
    }

    /// Marks the next emitted instruction as a valid task pause point (R-16.3.1).
    pub fn mark_next(&mut self) {
        if self.reachable {
            self.mark_pending = true;
        }
    }

    /// Packed mark bitset covering `0..self.ops.len()`.
    pub fn marks_bytes(&self) -> Box<[u8]> {
        let len = self.ops.len().div_ceil(8);
        let mut out = self.marks.clone();
        out.resize(len, 0);
        out.into_boxed_slice()
    }

    /// Fills in the jumps of the POU. False when one goes nowhere, which is a mistake in the
    /// emitter.
    #[must_use]
    pub fn finish(&mut self) -> bool {
        let labels = &self.labels;
        let mut complete = true;
        let mut place = |to: &mut u32| match labels.get(*to as usize).and_then(|l| l.at) {
            Some(at) => *to = at,
            None => complete = false,
        };
        for op in &mut self.ops[self.start.0..] {
            if let Op::Jump { to }
            | Op::JumpF { to }
            | Op::JumpT { to }
            | Op::AndJump { to }
            | Op::OrJump { to } = op
            {
                place(to);
            }
        }
        for table in &mut self.cases[self.start.1..] {
            table.ranges.iter_mut().for_each(|r| place(&mut r.to));
            place(&mut table.other);
        }
        complete
    }

    pub fn op(&mut self, op: Op) {
        if !self.reachable {
            return;
        }
        if self.ops.len() >= MAX_OPS {
            self.is_too_large = true;
            return;
        }
        let same = self.lines.last().is_some_and(|last| {
            let Line { file, line } = self.line;
            (last.file, last.line) == (file, line)
        });
        if !same {
            self.lines.push(LineEntry {
                pc: self.ops.len() as u32,
                file: self.line.file,
                line: self.line.line,
            });
        }
        let pc = self.ops.len();
        if std::mem::take(&mut self.mark_pending) {
            let byte = pc >> 3;
            if self.marks.len() <= byte {
                self.marks.resize(byte + 1, 0);
            }
            self.marks[byte] |= 1 << (pc & 7);
        }
        self.ops.push(op);
        let effect = op.effect();
        self.depth = self.depth.saturating_sub(effect.takes().len()) + effect.gives().len();
        self.is_too_deep |= self.depth > MAX_STACK;
        if matches!(op.flow(), Flow::Return | Flow::Jump(_) | Flow::Case(_)) {
            self.reachable = false;
        }
    }

    pub fn label(&mut self) -> Label {
        self.labels.push(LabelInfo::default());
        Label(self.labels.len() as u32 - 1)
    }

    /// The label stands for the next instruction.
    pub fn place(&mut self, label: Label) {
        let info = &mut self.labels[label.0 as usize];
        info.at = Some(self.ops.len() as u32);
        self.reachable |= info.used;
    }

    /// A label for the next instruction, for a jump back.
    pub fn here(&mut self) -> Label {
        let label = self.label();
        self.place(label);
        label
    }

    /// `make` gets what stands in the instruction for the label.
    pub fn jump(&mut self, label: Label, make: impl Fn(u32) -> Op) {
        if self.reachable {
            self.labels[label.0 as usize].used = true;
            self.op(make(label.0));
        }
    }

    /// Takes the selector and goes to the first label of the range that holds it. The ranges
    /// are in the order of their numbers.
    pub fn case(&mut self, unsigned: bool, ranges: Vec<(i64, i64, Label)>, other: Label) {
        if !self.reachable {
            return;
        }
        for label in ranges.iter().map(|(_, _, label)| *label).chain([other]) {
            self.labels[label.0 as usize].used = true;
        }
        let ranges = ranges.into_iter();
        self.cases.push(CaseTable {
            unsigned,
            ranges: ranges
                .map(|(low, high, to)| CaseRange {
                    low,
                    high,
                    to: to.0,
                })
                .collect(),
            other: other.0,
        });
        let table = self.number(self.cases.len() - 1);
        self.op(Op::Case { table });
    }

    /// The number of an entry in a table, which has 16 bits.
    pub fn number(&mut self, position: usize) -> u16 {
        self.is_too_large |= position >= MAX_TABLE;
        position as u16
    }

    pub fn push_int(&mut self, value: i64) {
        match i32::try_from(value) {
            Ok(value) => self.op(Op::PushI { value }),
            Err(_) => {
                let number = self.wide(value as u64);
                self.op(Op::PushI64 { number });
            }
        }
    }

    pub fn push_lreal(&mut self, value: f64) {
        let number = self.wide(value.to_bits());
        self.op(Op::PushD { number });
    }

    fn wide(&mut self, bits: u64) -> u32 {
        let numbers = &mut self.numbers;
        *self.known_numbers.entry(bits).or_insert_with(|| {
            numbers.push(bits);
            numbers.len() as u32 - 1
        })
    }

    pub fn index(&mut self, table: IndexTable) {
        let number = match self.known_indexes.get(&table) {
            Some(number) => *number,
            None => {
                self.indexes.push(table);
                let number = self.number(self.indexes.len() - 1);
                self.known_indexes.insert(table, number);
                number
            }
        };
        self.op(Op::Index { table: number });
    }
}
