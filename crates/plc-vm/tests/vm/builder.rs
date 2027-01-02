//! Makes programs by hand.

use plc_vm::memory::{
    align_up, DATA_START, DEFAULT_SCAN_US, DEFAULT_STEPS_PER_SLICE, MAX_TEXT, OUTPUT_BYTES,
};
use plc_vm::{
    BlockInfo, CaseRange, CaseTable, Family, Function, IndexTable, MemType, Op, Program, TaskInfo,
};

/// While building, `to` of a jump is the number of a label. `build` puts the instruction there.
pub struct Builder {
    code: Vec<Op>,
    marked: Vec<usize>,
    functions: Vec<Function>,
    numbers: Vec<u64>,
    indexes: Vec<IndexTable>,
    cases: Vec<CaseTable>,
    blocks: Vec<BlockInfo>,
    families: Vec<Family>,
    /// Those of the function that is built now.
    refs: Vec<u32>,
    image: Vec<u8>,
    /// The instruction of each label.
    labels: Vec<Option<u32>>,
}

/// Bytes of memory for the frames of every program that is built here.
pub const FRAMES: u32 = 4096;
/// Bytes of the frame of a function that says nothing else, and how far the next one is behind
/// it.
pub const WINDOW: u32 = 64;

impl Builder {
    pub fn new() -> Self {
        Self {
            code: Vec::new(),
            marked: Vec::new(),
            functions: Vec::new(),
            numbers: Vec::new(),
            indexes: Vec::new(),
            cases: Vec::new(),
            blocks: Vec::new(),
            families: Vec::new(),
            refs: Vec::new(),
            image: Vec::new(),
            labels: Vec::new(),
        }
    }

    /// Marks the next instruction to be emitted as a statement/loop boundary.
    #[allow(dead_code)]
    pub fn mark(&mut self) -> &mut Self {
        self.marked.push(self.code.len());
        self
    }

    pub fn op(&mut self, op: Op) -> &mut Self {
        self.code.push(op);
        self
    }

    pub fn ops(&mut self, ops: impl IntoIterator<Item = Op>) -> &mut Self {
        self.code.extend(ops);
        self
    }

    /// A label that jumps can use before it has a place.
    pub fn label(&mut self) -> u32 {
        self.labels.push(None);
        self.labels.len() as u32 - 1
    }

    /// The label stands for the next instruction.
    pub fn place(&mut self, label: u32) -> &mut Self {
        let place = &mut self.labels[label as usize];
        assert_eq!(*place, None, "label {label} is placed twice");
        *place = Some(self.code.len() as u32);
        self
    }

    /// A label for the next instruction.
    pub fn here(&mut self) -> u32 {
        let label = self.label();
        self.place(label);
        label
    }

    /// A variable with this start value. Gives its address, a multiple of 8.
    pub fn var(&mut self, start: &[u8]) -> u32 {
        let at = align_up(self.image.len() as u32, 8);
        self.image.resize(at as usize, 0);
        self.image.extend_from_slice(start);
        DATA_START + at
    }

    /// A `STRING[max]` with this text.
    pub fn text(&mut self, max: u8, start: &str) -> u32 {
        assert!(max <= MAX_TEXT && start.len() <= usize::from(max));
        let mut bytes = vec![start.len() as u8];
        bytes.extend_from_slice(start.as_bytes());
        bytes.resize(usize::from(max) + 1, 0);
        self.var(&bytes)
    }

    pub fn number(&mut self, bits: u64) -> u32 {
        self.numbers.push(bits);
        self.numbers.len() as u32 - 1
    }

    pub fn index(&mut self, low: i32, count: u32, stride: u32) -> Op {
        self.indexes.push(IndexTable { low, count, stride });
        let table = self.indexes.len() as u16 - 1;
        Op::Index { table }
    }

    /// A `CASE` with the ranges, each with its label, and the label for all other values.
    pub fn case(&mut self, unsigned: bool, ranges: &[(i64, i64, u32)], other: u32) -> Op {
        let range = |&(low, high, to)| CaseRange { low, high, to };
        self.cases.push(CaseTable {
            unsigned,
            ranges: ranges.iter().map(range).collect(),
            other,
        });
        let table = self.cases.len() as u16 - 1;
        Op::Case { table }
    }

    /// A reference of this function, to something of this length.
    pub fn reference(&mut self, len: u32) -> u16 {
        self.refs.push(len);
        self.refs.len() as u16 - 1
    }

    /// Adds a block type to `Program::blocks` and returns its block number.
    #[allow(dead_code)]
    pub fn block_info(&mut self, size: u32, is: &[u16]) -> u16 {
        self.blocks.push(BlockInfo {
            size,
            is: is.into(),
            at: Box::default(),
        });
        self.blocks.len() as u16 - 1
    }

    /// Adds a virtual dispatch family to `Program::families` and returns its family number.
    #[allow(dead_code)]
    pub fn family(&mut self, in_outs: &[u32], first: u16, functions: &[u16]) -> u16 {
        self.families.push(Family {
            in_outs: in_outs.into(),
            first,
            functions: functions.into(),
        });
        self.families.len() as u16 - 1
    }

    /// Everything since the last function is one. `this_size` is 0 when it isn't a block.
    pub fn function(&mut self, name: &str, this_size: u32) -> u16 {
        self.function_with(name, this_size, WINDOW, 0)
    }

    /// The first `in_outs` references are `VAR_IN_OUT`.
    pub fn function_with(&mut self, name: &str, this_size: u32, window: u32, in_outs: u32) -> u16 {
        self.functions.push(Function {
            name: name.to_string(),
            start: self.functions.last().map_or(0, |f| f.end),
            end: self.code.len() as u32,
            this_size,
            window,
            in_outs,
            refs: std::mem::take(&mut self.refs).into(),
        });
        self.functions.len() as u16 - 1
    }

    /// Everything since the last function is the PROGRAM `Main`.
    pub fn build(self) -> Program {
        self.build_with(WINDOW)
    }

    pub fn build_with(mut self, window: u32) -> Program {
        let main = self.function_with("Main", 0, window, 0);
        let refs = self.functions.iter().map(|f| f.refs.len() as u32).sum();
        let tasks = vec![TaskInfo {
            name: "Main".to_string(),
            every: 1,
            programs: Box::new([main]),
            written: [0xFF; OUTPUT_BYTES],
            frames: FRAMES,
            refs,
        }];
        self.build_tasks(DEFAULT_SCAN_US, 100_000, DEFAULT_STEPS_PER_SLICE, tasks)
    }

    /// Builds a multi-task program from all functions already added with [`Self::function`] /
    /// [`Self::function_with`].
    pub fn build_tasks(
        mut self,
        scan_us: u32,
        steps_per_scan: u32,
        steps_per_slice: u32,
        tasks: Vec<TaskInfo>,
    ) -> Program {
        let place = |to: &mut u32| *to = self.labels[*to as usize].expect("a label has no place");
        for op in &mut self.code {
            if let Op::Jump { to }
            | Op::JumpF { to }
            | Op::JumpT { to }
            | Op::AndJump { to }
            | Op::OrJump { to } = op
            {
                place(to);
            }
        }
        for table in &mut self.cases {
            table
                .ranges
                .iter_mut()
                .for_each(|range| place(&mut range.to));
            place(&mut table.other);
        }
        let mut marks = vec![0u8; self.code.len().div_ceil(8)];
        for pc in self.marked {
            if pc < self.code.len() {
                marks[pc >> 3] |= 1u8 << (pc & 7);
            }
        }
        let mut written = [0u8; OUTPUT_BYTES];
        let mut total_frames = 0u32;
        for task in &tasks {
            total_frames = total_frames.wrapping_add(task.frames);
            for (all, &bits) in written.iter_mut().zip(&task.written) {
                *all |= bits;
            }
        }
        let data_end = DATA_START + self.image.len() as u32;
        Program {
            id: 0,
            scan_us,
            steps_per_scan,
            steps_per_slice,
            memory_len: data_end + total_frames,
            data_end,
            frames: data_end,
            code: self.code.into(),
            marks: marks.into(),
            functions: self.functions.into(),
            tasks: tasks.into(),
            numbers: self.numbers.into(),
            indexes: self.indexes.into(),
            cases: self.cases.into(),
            blocks: self.blocks.into(),
            families: self.families.into(),
            extends: Box::default(),
            image: self.image.into(),
            written,
        }
    }
}

pub fn call(function: u16) -> Op {
    let by = WINDOW;
    Op::Call { function, by }
}

pub fn call_fb(function: u16) -> Op {
    let by = WINDOW;
    Op::CallFb { function, by }
}

pub fn load(ty: MemType, at: u32) -> Op {
    Op::Load { ty, at }
}

pub fn store(ty: MemType, at: u32) -> Op {
    Op::Store { ty, at }
}
