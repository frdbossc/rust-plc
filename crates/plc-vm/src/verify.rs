//! The wall between a program and the PLC: section 6 of `docs/design/language.md`.
//!
//! [`verify`] looks at each instruction once, from the first to the last, and knows for each the
//! types on the stack before it. That works because of two rules:
//!
//! - A jump forward writes down the stack for its target. Every other way to the target must
//!   have the same stack.
//! - A jump back goes to an instruction that was seen with an empty stack, and has an empty
//!   stack itself. So nothing that was seen before changes.
//!
//! An instruction that nothing leads to is refused, so no instruction runs that wasn't checked.
//!
//! The checks of one instruction stand in [`Checker::instruction`], in this order: its own
//! operands, its entries in tables, the memory it names, what it takes and gives, and where it
//! goes. Each step only uses what the steps before it have proven.
//!
//! A `VAR_IN_OUT` that `REF_ARG` hands on isn't on the real stack, but it is on the one here, as
//! [`Known::Given`], until the call takes it. So every rule about jumps, loops and `RET` also
//! holds for a call that is half prepared.
//!
//! The functions are looked at from the first to the last, and a call only goes to one before. So
//! each one has a [`Needs`] when it is called, and that of the PROGRAM is what the whole program
//! needs. Nothing has to be checked for that when it runs.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use super::int::order;
use super::memory::{
    DATA_START, MAX_CALLS, MAX_MEMORY_LEN, MAX_OPS, MAX_PROGRAMS, MAX_SCAN_US, MAX_STACK,
    MAX_STEPS_PER_SCAN, MAX_TABLE, MAX_TASKS, MAX_TASK_EVERY, MIN_SCAN_US, OUTPUT_BYTES,
};
use super::op::{Flow, Give, Need, Reach, Slot, Take, Within};
use super::symbols::{is_function_name, is_name};
use super::{CaseTable, Function, IndexTable, Op, Program, NO_FUNCTION};

/// Why a program is refused.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VerifyError {
    /// The instruction. `None` when it is about the program as a whole.
    pub pc: Option<u32>,
    pub reason: Reason,
}

macro_rules! reasons {
    ($($name:ident $text:literal,)*) => {
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        pub enum Reason { $(#[doc = $text] $name,)* }

        impl Reason {
            pub const ALL: &[Reason] = &[$(Reason::$name,)*];
        }

        impl fmt::Display for Reason {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self { $(Self::$name => $text,)* })
            }
        }
    };
}

reasons! {
    ScanTime "the scan time is outside its range",
    StepLimit "the step limit is outside its range",
    TooLarge "too many instructions, or too many entries in a table",
    Marks "the mark bitset does not match the number of instructions",
    Areas "the areas don't fit in the memory",
    Functions "the functions don't cover the code one after the other",
    FunctionName "a function has a name that isn't allowed",
    NoProgram "a task program is a block or has VAR_IN_OUT, so it isn't a PROGRAM",
    Tasks "the tasks are not valid",
    InstanceSize "an instance is larger than the memory",
    RefLength "a reference has a length of 0 or more than the memory",
    InOuts "a function has more VAR_IN_OUT than references",
    Frames "the calls need more memory for their frames than there is",
    RefPlaces "the calls have more references than there are places",
    IndexTable "an array is empty, larger than the memory, or has bounds outside DINT",
    CaseTable "the ranges of a CASE aren't sorted, or overlap",
    Blocks "a block type is empty, larger than the memory, or its type list isn't sorted",
    Families "a virtual call family has an invalid function, block range, or VAR_IN_OUT list",

    Operand "an operand is outside its range",
    NoEntry "a table doesn't have this entry",
    OutsideMemory "the address is outside the memory",
    OutsideInstance "the address is outside the instance",
    OutsideFrame "the address is outside the frame",
    CallOrder "a call of a function that doesn't stand before this one",
    CallKind "CALL needs a function and CALL_FB a block",
    CallDepth "calls are nested too deep",
    CaseTwice "a second CASE uses the same table",
    GivenOrder "REF_ARG doesn't give the next VAR_IN_OUT",
    Given "a call doesn't get the VAR_IN_OUT that it needs, or too many",

    StackEmpty "a value is missing on the stack",
    WrongType "a value on the stack has the wrong type",
    TooShort "there isn't enough memory behind the address",
    StackFull "too many values on the stack",

    JumpOutside "a jump out of the function",
    JumpBack "a jump back that isn't allowed, or with values on the stack",
    StackDiffers "two ways to this instruction have different values on the stack",
    NotReached "nothing leads to this instruction",
    StackLeft "values are left on the stack at RET",
    NoEnd "the function runs past its end",
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.pc {
            Some(pc) => write!(f, "instruction {pc}: {}", self.reason),
            None => self.reason.fmt(f),
        }
    }
}

impl core::error::Error for VerifyError {}

/// Checks that a program can't leave its memory, its stack or its functions. A program that
/// passes ends by itself or with F0001 to F0004, F0006 to F0008 (or F0005 on a made-up `CALL_V`).
pub fn verify(program: &Program) -> Result<(), VerifyError> {
    let program_task = tables(program).map_err(|reason| VerifyError { pc: None, reason })?;
    let mut checker = Checker {
        program,
        program_task,
        stacks: Stacks::default(),
        before: vec![None; program.code.len()],
        used_cases: vec![false; program.cases.len()],
        needs: Vec::with_capacity(program.functions.len()),
    };
    for (func_idx, function) in program.functions.iter().enumerate() {
        checker.function(func_idx, function)?;
    }
    for task in &program.tasks {
        for &p in &task.programs {
            let needs = checker.needs[usize::from(p)];
            ensure(needs.frames <= u64::from(task.frames), Reason::Frames)
                .and(ensure(needs.refs <= task.refs as usize, Reason::RefPlaces))
                .map_err(|reason| VerifyError { pc: None, reason })?;
        }
    }
    Ok(())
}

fn ensure(holds: bool, reason: Reason) -> Result<(), Reason> {
    holds.then_some(()).ok_or(reason)
}

/// Everything that needs no look at the code. Returns for each function index the task index
/// that owns it as a PROGRAM, or `None` for non-PROGRAM functions.
fn tables(program: &Program) -> Result<Vec<Option<usize>>, Reason> {
    ensure(
        (MIN_SCAN_US..=MAX_SCAN_US).contains(&program.scan_us),
        Reason::ScanTime,
    )?;
    ensure(
        (1..=MAX_STEPS_PER_SCAN).contains(&program.steps_per_scan)
            && (1..=MAX_STEPS_PER_SCAN).contains(&program.steps_per_slice),
        Reason::StepLimit,
    )?;
    let counts = [
        program.functions.len(),
        program.indexes.len(),
        program.cases.len(),
        program.blocks.len(),
        program.families.len(),
        program.functions.iter().map(|f| f.refs.len()).sum(),
    ];
    ensure(
        program.code.len() <= MAX_OPS
            && counts.iter().all(|count| *count <= MAX_TABLE)
            && program.tasks.iter().all(|t| t.refs as usize <= MAX_TABLE),
        Reason::TooLarge,
    )?;
    ensure(
        program.marks.len() == program.code.len().div_ceil(8),
        Reason::Marks,
    )?;

    let memory = program.memory_len;
    let image_end = u64::from(DATA_START) + program.image.len() as u64;
    ensure(
        DATA_START <= program.data_end
            && u64::from(program.data_end) <= image_end
            && image_end <= u64::from(program.frames)
            && program.frames <= memory
            && memory <= MAX_MEMORY_LEN,
        Reason::Areas,
    )?;

    let mut end = 0;
    for function in &program.functions {
        ensure(
            function.start == end && function.start < function.end,
            Reason::Functions,
        )?;
        end = function.end;
        ensure(is_function_name(&function.name), Reason::FunctionName)?;
        ensure(function.this_size <= memory, Reason::InstanceSize)?;
        ensure(function.window <= memory, Reason::Frames)?;
        let refs = &function.refs;
        ensure(function.in_outs as usize <= refs.len(), Reason::InOuts)?;
        let refs_fit = refs.iter().all(|len| (1..=memory).contains(len));
        ensure(refs_fit, Reason::RefLength)?;
    }
    ensure(
        end as usize == program.code.len() && !program.functions.is_empty(),
        Reason::Functions,
    )?;

    ensure(
        (1..=MAX_TASKS).contains(&program.tasks.len()),
        Reason::Tasks,
    )?;
    let mut program_task = vec![None; program.functions.len()];
    let mut task_names = BTreeSet::new();
    let mut total_programs: usize = 0;
    let mut total_frames: u64 = 0;
    let mut all_written = [0u8; OUTPUT_BYTES];
    for (task_idx, task) in program.tasks.iter().enumerate() {
        ensure(is_name(&task.name), Reason::Tasks)?;
        ensure(
            task_names.insert(task.name.to_ascii_lowercase()),
            Reason::Tasks,
        )?;
        ensure((1..=MAX_TASK_EVERY).contains(&task.every), Reason::Tasks)?;
        ensure(!task.programs.is_empty(), Reason::Tasks)?;
        total_programs += task.programs.len();
        ensure(total_programs <= MAX_PROGRAMS, Reason::Tasks)?;
        for &p in &task.programs {
            let idx = usize::from(p);
            let function = program.functions.get(idx).ok_or(Reason::Tasks)?;
            ensure(program_task[idx].is_none(), Reason::Tasks)?;
            ensure(
                function.this_size == 0 && function.in_outs == 0,
                Reason::NoProgram,
            )?;
            program_task[idx] = Some(task_idx);
        }
        ensure(task.frames.is_multiple_of(8), Reason::Areas)?;
        total_frames += u64::from(task.frames);
        for (all, &bits) in all_written.iter_mut().zip(&task.written) {
            ensure(*all & bits == 0, Reason::Tasks)?;
            *all |= bits;
        }
    }
    ensure(all_written == program.written, Reason::Tasks)?;
    ensure(
        u64::from(program.frames) + total_frames <= u64::from(memory),
        Reason::Areas,
    )?;

    for table in &program.indexes {
        ensure(
            table.count > 0
                && table.stride > 0
                && array_len(table) <= u64::from(memory)
                && i64::from(table.low) + i64::from(table.count) - 1 <= i64::from(i32::MAX),
            Reason::IndexTable,
        )?;
    }
    ensure(program.cases.iter().all(is_sorted), Reason::CaseTable)?;

    for block in &program.blocks {
        ensure((1..=memory).contains(&block.size), Reason::Blocks)?;
        ensure(block.is.windows(2).all(|w| w[0] < w[1]), Reason::Blocks)?;
    }

    let names = program.extends.iter().flat_map(|(a, b)| [a, b]);
    ensure(
        program.extends.len() <= MAX_TABLE && names.into_iter().all(|name| is_name(name)),
        Reason::Blocks,
    )?;

    for family in &program.families {
        ensure(
            family.in_outs.len() <= MAX_TABLE
                && family.in_outs.iter().all(|len| (1..=memory).contains(len)),
            Reason::Families,
        )?;
        let end_block = usize::from(family.first)
            .checked_add(family.functions.len())
            .ok_or(Reason::Families)?;
        ensure(end_block <= program.blocks.len(), Reason::Families)?;
        for (offset, &func_idx) in family.functions.iter().enumerate() {
            if func_idx == NO_FUNCTION {
                continue;
            }
            let block_idx = usize::from(family.first) + offset;
            let f = program
                .functions
                .get(usize::from(func_idx))
                .ok_or(Reason::Families)?;
            ensure(
                f.this_size > 0
                    && program_task[usize::from(func_idx)].is_none()
                    && f.this_size <= program.blocks[block_idx].size
                    && f.in_outs as usize == family.in_outs.len()
                    && f.refs[..f.in_outs as usize] == *family.in_outs,
                Reason::Families,
            )?;
        }
    }

    Ok(program_task)
}

/// Bytes from the first element to the end of the last one.
fn array_len(table: &IndexTable) -> u64 {
    u64::from(table.count) * u64::from(table.stride)
}

fn is_sorted(table: &CaseTable) -> bool {
    let order = |a, b| order(a, b, table.unsigned);
    let ranges = &table.ranges;
    ranges
        .iter()
        .all(|range| order(range.low, range.high).is_le())
        && ranges.is_sorted_by(|a, b| order(a.high, b.low).is_lt())
}

/// What the verifier knows about one place of the stack.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Known {
    Value(Slot),
    /// An address with this many bytes of memory behind it, 1 or more.
    Address(u32),
    /// The same, but handed on to the next call. It takes no place on the real stack.
    Given(u32),
}

/// What a function needs, with everything that it calls.
#[derive(Copy, Clone, Default)]
struct Needs {
    /// Bytes from the start of its frame.
    frames: u64,
    refs: usize,
    /// Functions that are active at the same time.
    calls: usize,
}

/// A whole stack as one number. Two stacks with the same values have the same number.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Stack(u32);

impl Stack {
    const EMPTY: Self = Self(0);
}

struct Node {
    top: Known,
    below: Stack,
    /// Values on the real stack.
    depth: usize,
    /// How many are [`Known::Given`]. Number `n` is reference `n` of the next call.
    given: usize,
}

/// All stacks of one function. Stack `n` is node `n - 1`: its top value, and the stack below.
/// So an instruction adds at most two nodes, however many values there are.
#[derive(Default)]
struct Stacks {
    nodes: Vec<Node>,
    numbers: BTreeMap<(Known, Stack), Stack>,
}

impl Stacks {
    fn clear(&mut self) {
        self.nodes.clear();
        self.numbers.clear();
    }

    /// `None` for the empty stack.
    fn node(&self, stack: Stack) -> Option<&Node> {
        self.nodes.get((stack.0 as usize).checked_sub(1)?)
    }

    fn push(&mut self, below: Stack, top: Known) -> Result<Stack, Reason> {
        let (mut depth, mut given) = self.node(below).map_or((0, 0), |n| (n.depth, n.given));
        match top {
            Known::Given(_) => given += 1,
            Known::Value(_) | Known::Address(_) => depth += 1,
        }
        ensure(depth <= MAX_STACK, Reason::StackFull)?;
        let nodes = &mut self.nodes;
        Ok(*self.numbers.entry((top, below)).or_insert_with(|| {
            nodes.push(Node {
                top,
                below,
                depth,
                given,
            });
            Stack(nodes.len() as u32)
        }))
    }

    fn given(&self, stack: Stack) -> usize {
        self.node(stack).map_or(0, |node| node.given)
    }

    /// The top value, and the stack without it.
    fn pop(&self, stack: Stack) -> Result<(Known, Stack), Reason> {
        let node = self.node(stack).ok_or(Reason::StackEmpty)?;
        Ok((node.top, node.below))
    }
}

struct Checker<'a> {
    program: &'a Program,
    /// For each function index, the owning task if it is a PROGRAM, or `None`.
    program_task: Vec<Option<usize>>,
    stacks: Stacks,
    /// The stack before each instruction, as far as it is known.
    before: Vec<Option<Stack>>,
    /// Each table belongs to one `CASE`, so that the work here stays in line with the size of
    /// the program.
    used_cases: Vec<bool>,
    /// For each function that is ready.
    needs: Vec<Needs>,
}

impl Checker<'_> {
    /// Returns the exclusive end of the fixed-memory region containing `[at..at+len]` for
    /// `func_idx`, or `None` when outside the permitted regions.
    ///
    /// Non-PROGRAM functions may only access `[0..program.frames)`.
    /// A PROGRAM of task `k` may access `[0..program.frames)` or its own task's frame slice
    /// `[frame_start_k..frame_start_k + task_k.frames)`.
    fn fixed_memory_end(&self, func_idx: usize, at: u32, len: u32) -> Option<u32> {
        let end = u64::from(at) + u64::from(len);
        if end <= u64::from(self.program.frames) {
            return Some(self.program.frames);
        }
        if let Some(task_idx) = self.program_task[func_idx] {
            let start = self.program.task_frame_start(task_idx);
            let frame_end = start + self.program.tasks[task_idx].frames;
            if at >= start && end <= u64::from(frame_end) {
                return Some(frame_end);
            }
        }
        None
    }

    fn function(&mut self, func_idx: usize, function: &Function) -> Result<(), VerifyError> {
        self.stacks.clear();
        self.needs.push(Needs {
            frames: function.window.into(),
            refs: function.refs.len(),
            calls: 1,
        });
        // Hidden references start at address 0, which only safely covers `[0..program.frames)`.
        // Any hidden reference whose declared length exceeds `program.frames` must therefore be
        // definitely initialized via `Op::RefSet` before any `Op::RefGet`.
        let mut ref_init = RefInit::prepare(self.program, function)?;
        // The stack that the instruction before hands on. `None` when it never does.
        let mut handed_on = Some(Stack::EMPTY);
        for pc in function.start..function.end {
            let error = |reason| VerifyError {
                pc: Some(pc),
                reason,
            };
            let before = match (handed_on, self.before[pc as usize]) {
                (Some(a), Some(b)) if a != b => return Err(error(Reason::StackDiffers)),
                (Some(stack), _) | (None, Some(stack)) => stack,
                (None, None) => return Err(error(Reason::NotReached)),
            };
            self.before[pc as usize] = Some(before);
            handed_on = self
                .instruction(func_idx, function, pc, before, ref_init.as_mut())
                .map_err(error)?;
        }
        match handed_on {
            None => Ok(()),
            Some(_) => Err(VerifyError {
                pc: Some(function.end - 1),
                reason: Reason::NoEnd,
            }),
        }
    }

    /// Gives the stack for the next instruction, or `None` when this one never goes there.
    fn instruction(
        &mut self,
        func_idx: usize,
        function: &Function,
        pc: u32,
        before: Stack,
        mut ref_init: Option<&mut RefInit>,
    ) -> Result<Option<Stack>, Reason> {
        let op = self.program.code[pc as usize];
        ensure(op.operands_ok(), Reason::Operand)?;
        self.entries(function, &op)?;
        if let Some(init) = ref_init.as_deref_mut() {
            init.begin(pc)?;
            match op {
                Op::RefGet { slot } => init.check_get(slot)?,
                Op::RefSet { slot } => init.mark_set(slot),
                _ => {}
            }
        }
        let mut memory_region_end = self.program.frames;
        if let Some(access) = op.static_access() {
            match access.within {
                Within::Memory => {
                    memory_region_end = self
                        .fixed_memory_end(func_idx, access.at, access.len)
                        .ok_or(Reason::OutsideMemory)?;
                }
                Within::This => {
                    let end = u64::from(access.at) + u64::from(access.len);
                    ensure(
                        end <= u64::from(function.this_size),
                        Reason::OutsideInstance,
                    )?;
                }
                Within::Frame => {
                    let end = u64::from(access.at) + u64::from(access.len);
                    ensure(end <= u64::from(function.window), Reason::OutsideFrame)?;
                }
            }
        }
        let after = self.effect(function, &op, before, memory_region_end)?;

        let mut jumps = Jumps {
            before: &mut self.before,
            inside: function.start..function.end,
            pc,
        };
        let flow = op.flow();
        let next = match flow {
            Flow::Next => Some(after),
            Flow::Return => {
                ensure(after == Stack::EMPTY, Reason::StackLeft)?;
                None
            }
            Flow::Jump(to) => {
                jumps.add(to, after)?;
                if let Some(init) = ref_init.as_deref_mut() {
                    init.jump(pc, to)?;
                }
                None
            }
            Flow::Branch { to, keeps } => {
                jumps.add(to, if keeps { before } else { after })?;
                if let Some(init) = ref_init.as_deref_mut() {
                    init.jump(pc, to)?;
                }
                Some(after)
            }
            Flow::Case(table) => {
                let table = &self.program.cases[usize::from(table)];
                let targets = table.ranges.iter().map(|range| range.to);
                for to in targets.chain([table.other]) {
                    ensure(to > pc, Reason::JumpBack)?;
                    jumps.add(to, after)?;
                    if let Some(init) = ref_init.as_deref_mut() {
                        init.jump(pc, to)?;
                    }
                }
                None
            }
        };
        if let Some(init) = ref_init {
            init.end(next.is_some());
        }
        Ok(next)
    }

    /// Every entry of a table that the instruction names must exist. A call must go to a
    /// function that is ready, of the right kind, and not too deep.
    fn entries(&mut self, function: &Function, op: &Op) -> Result<(), Reason> {
        let program = self.program;
        let exists = |entry: usize, count: usize| ensure(entry < count, Reason::NoEntry);
        match *op {
            Op::PushI64 { number } | Op::PushD { number } => {
                exists(number as usize, program.numbers.len())
            }
            Op::Index { table } => exists(table.into(), program.indexes.len()),
            Op::RefGet { slot } | Op::RefSet { slot } => exists(slot.into(), function.refs.len()),
            Op::AsBlock { block } => exists(block.into(), program.blocks.len()),
            Op::CallV { family, .. } => {
                let fam = program
                    .families
                    .get(usize::from(family))
                    .ok_or(Reason::NoEntry)?;
                if let Some(caller) = self.needs.last_mut() {
                    caller.refs = caller.refs.max(function.refs.len() + fam.in_outs.len());
                }
                Ok(())
            }
            Op::Case { table } => {
                let used = self.used_cases.get_mut(usize::from(table));
                let used = used.ok_or(Reason::NoEntry)?;
                ensure(!*used, Reason::CaseTwice)?;
                *used = true;
                Ok(())
            }
            Op::Call { function: n, by } | Op::CallFb { function: n, by } => {
                let callee = usize::from(n);
                let Some((caller, ready)) = self.needs.split_last_mut() else {
                    return Err(Reason::CallOrder);
                };
                let needs = ready.get(callee).ok_or(Reason::CallOrder)?;
                // At most 32 times 2^32 bytes, so this fits in 64 bits.
                caller.frames = caller.frames.max(u64::from(by) + needs.frames);
                caller.refs = caller.refs.max(function.refs.len() + needs.refs);
                caller.calls = caller.calls.max(1 + needs.calls);
                ensure(caller.calls <= MAX_CALLS, Reason::CallDepth)?;
                ensure(self.program_task[callee].is_none(), Reason::CallKind)?;
                let is_block = program.functions[callee].this_size > 0;
                let wants_block = matches!(op, Op::CallFb { .. });
                ensure(is_block == wants_block, Reason::CallKind)
            }
            _ => Ok(()),
        }
    }

    /// The stack after the instruction. All entries that it names exist.
    fn effect(
        &mut self,
        function: &Function,
        op: &Op,
        before: Stack,
        memory_region_end: u32,
    ) -> Result<Stack, Reason> {
        let program = self.program;
        let index = |table: u16| &program.indexes[usize::from(table)];
        let ref_len = |slot: u16| function.refs[usize::from(slot)];

        let effect = op.effect();
        let mut stack = before;
        let mut any = None;
        // The bytes behind the address that was taken. No instruction that gives an address
        // takes more than one.
        let mut behind = 0;
        for take in effect.takes().iter().rev() {
            let (top, below) = self.stacks.pop(stack)?;
            stack = below;
            match (*take, top) {
                (Take::Is(wanted), Known::Value(slot)) if slot == wanted => {}
                (Take::Any, Known::Value(slot)) if any.is_none_or(|other| other == slot) => {
                    any = Some(slot);
                }
                (Take::Address(need), Known::Address(len)) => {
                    let needed = match need {
                        Need::Bytes(bytes) => u64::from(bytes),
                        Need::MoreThan(bytes) => u64::from(bytes) + 1,
                        Need::Array(table) => array_len(index(table)),
                        Need::Ref(slot) => u64::from(ref_len(slot)),
                        Need::Instance(callee) => {
                            u64::from(program.functions[usize::from(callee)].this_size)
                        }
                        Need::Block(block) => u64::from(program.blocks[usize::from(block)].size),
                    };
                    ensure(needed <= u64::from(len), Reason::TooShort)?;
                    behind = len;
                }
                _ => return Err(Reason::WrongType),
            }
        }

        for give in effect.gives() {
            let top = match *give {
                Give::Is(slot) => Known::Value(slot),
                Give::Any => Known::Value(any.ok_or(Reason::WrongType)?),
                // None of these goes below 1: `static_access` was inside, and `behind` was
                // enough for the needs above.
                Give::Address(reach) => Known::Address(match reach {
                    Reach::Memory(at) => memory_region_end - at,
                    Reach::This(offset) => function.this_size - offset,
                    Reach::Frame(offset) => function.window - offset,
                    Reach::Rest(offset) => behind - offset,
                    Reach::Element(table) => {
                        let IndexTable { count, stride, .. } = *index(table);
                        behind - (count - 1) * stride
                    }
                    Reach::Ref(slot) => ref_len(slot),
                    Reach::Same => behind,
                    Reach::Bytes(len) => len,
                }),
            };
            stack = self.stacks.push(stack, top)?;
        }

        match *op {
            Op::RefArg { slot } => {
                let next = self.stacks.given(stack);
                ensure(usize::from(slot) == next, Reason::GivenOrder)?;
                self.stacks.push(stack, Known::Given(behind))
            }
            Op::Call { function, .. } | Op::CallFb { function, .. } => {
                let callee = &program.functions[usize::from(function)];
                self.take_given(&callee.refs[..callee.in_outs as usize], stack)
            }
            Op::CallV { family, .. } => {
                self.take_given(&program.families[usize::from(family)].in_outs, stack)
            }
            _ => Ok(stack),
        }
    }

    /// The stack without the `VAR_IN_OUT` of a call. None may be left for another one: the
    /// references of this call lie at the same place.
    fn take_given(&self, in_outs: &[u32], mut stack: Stack) -> Result<Stack, Reason> {
        ensure(self.stacks.given(stack) == in_outs.len(), Reason::Given)?;
        for needed in in_outs.iter().rev() {
            let (top, below) = self.stacks.pop(stack)?;
            let Known::Given(len) = top else {
                return Err(Reason::Given);
            };
            ensure(*needed <= len, Reason::TooShort)?;
            stack = below;
        }
        Ok(stack)
    }
}

/// The jumps of one instruction.
struct Jumps<'a> {
    before: &'a mut [Option<Stack>],
    /// The instructions of the function.
    inside: Range<u32>,
    pc: u32,
}

impl Jumps<'_> {
    /// A jump to `to`, with this stack.
    fn add(&mut self, to: u32, stack: Stack) -> Result<(), Reason> {
        ensure(self.inside.contains(&to), Reason::JumpOutside)?;
        let target = &mut self.before[to as usize];
        if to <= self.pc {
            let allowed = stack == Stack::EMPTY && *target == Some(Stack::EMPTY);
            return ensure(allowed, Reason::JumpBack);
        }
        let known = *target.get_or_insert(stack);
        ensure(known == stack, Reason::StackDiffers)
    }
}

/// Bounded-memory definite-initialization tracker for hidden references whose length exceeds
/// `program.frames`. Uses bit-packed `Rc<[u64]>` stored only at jump targets, with a strict
/// linear allocation budget so crafted `.plcb` files cannot amplify verifier memory.
struct RefInit {
    slots: BTreeMap<u16, usize>,
    words: usize,
    all_zero: Rc<[u64]>,
    back_targets: BTreeSet<u32>,
    before: BTreeMap<u32, Rc<[u64]>>,
    handed: Option<Rc<[u64]>>,
    current: Rc<[u64]>,
    budget_words: usize,
}

impl RefInit {
    fn prepare(program: &Program, function: &Function) -> Result<Option<Self>, VerifyError> {
        let in_outs = function.in_outs as usize;
        if function.refs.len() <= in_outs {
            return Ok(None);
        }
        // Only track hidden slots with `len > program.frames` that are actually read by `RefGet`.
        let mut gets: BTreeMap<u16, u32> = BTreeMap::new();
        let mut sets: BTreeSet<u16> = BTreeSet::new();
        let mut back_targets: BTreeSet<u32> = BTreeSet::new();
        for pc in function.start..function.end {
            let op = program.code[pc as usize];
            match op {
                Op::RefGet { slot } => {
                    let s = usize::from(slot);
                    if s >= in_outs
                        && function
                            .refs
                            .get(s)
                            .is_some_and(|&len| len > program.frames)
                    {
                        gets.entry(slot).or_insert(pc);
                    }
                }
                Op::RefSet { slot } => {
                    let s = usize::from(slot);
                    if s >= in_outs
                        && function
                            .refs
                            .get(s)
                            .is_some_and(|&len| len > program.frames)
                    {
                        sets.insert(slot);
                    }
                }
                _ => {}
            }
            match op.flow() {
                Flow::Jump(to) | Flow::Branch { to, .. } if to <= pc => {
                    back_targets.insert(to);
                }
                _ => {}
            }
        }
        if gets.is_empty() {
            return Ok(None);
        }
        // Any read large hidden ref that is never written in this function is definitely invalid.
        for (&slot, &pc) in &gets {
            if !sets.contains(&slot) {
                return Err(VerifyError {
                    pc: Some(pc),
                    reason: Reason::OutsideMemory,
                });
            }
        }
        let mut slots = BTreeMap::new();
        for &slot in gets.keys() {
            let idx = slots.len();
            slots.insert(slot, idx);
        }
        let words = slots.len().div_ceil(64);
        let all_zero: Rc<[u64]> = Rc::from(vec![0u64; words]);
        let budget_words = (function.end - function.start) as usize + function.refs.len() + 64;
        Ok(Some(Self {
            slots,
            words,
            back_targets,
            before: BTreeMap::new(),
            handed: Some(Rc::clone(&all_zero)),
            current: Rc::clone(&all_zero),
            all_zero,
            budget_words,
        }))
    }

    fn alloc_bits(&mut self, mut fill: impl FnMut(&mut [u64])) -> Rc<[u64]> {
        if self.budget_words < self.words {
            // Sound fallback: conservatively treat all slots as uninitialized without allocating.
            return Rc::clone(&self.all_zero);
        }
        self.budget_words -= self.words;
        let mut buf = vec![0u64; self.words];
        fill(&mut buf);
        Rc::from(buf)
    }

    fn intersect(&mut self, a: &Rc<[u64]>, b: &Rc<[u64]>) -> Rc<[u64]> {
        if Rc::ptr_eq(a, b) || a.as_ref() == b.as_ref() {
            return Rc::clone(a);
        }
        if a.iter().zip(b.iter()).all(|(&x, &y)| (x & y) == 0) {
            return Rc::clone(&self.all_zero);
        }
        self.alloc_bits(|buf| {
            for ((dst, &x), &y) in buf.iter_mut().zip(a.iter()).zip(b.iter()) {
                *dst = x & y;
            }
        })
    }

    fn begin(&mut self, pc: u32) -> Result<(), Reason> {
        let from_jump = if self.back_targets.contains(&pc) {
            self.before.get(&pc).cloned()
        } else {
            self.before.remove(&pc)
        };
        let state = match (self.handed.take(), from_jump) {
            (Some(a), Some(b)) => self.intersect(&a, &b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => return Err(Reason::NotReached),
        };
        if self.back_targets.contains(&pc) {
            self.before.insert(pc, Rc::clone(&state));
        }
        self.current = state;
        Ok(())
    }

    fn check_get(&self, slot: u16) -> Result<(), Reason> {
        if let Some(&idx) = self.slots.get(&slot) {
            let bit = (self.current[idx / 64] >> (idx % 64)) & 1;
            ensure(bit == 1, Reason::OutsideMemory)?;
        }
        Ok(())
    }

    fn mark_set(&mut self, slot: u16) {
        if let Some(&idx) = self.slots.get(&slot) {
            let word = idx / 64;
            let mask = 1u64 << (idx % 64);
            if self.current[word] & mask != 0 {
                return;
            }
            let prev = Rc::clone(&self.current);
            self.current = self.alloc_bits(|buf| {
                buf.copy_from_slice(&prev);
                buf[word] |= mask;
            });
        }
    }

    fn jump(&mut self, pc: u32, to: u32) -> Result<(), Reason> {
        if to <= pc {
            let Some(target) = self.before.get(&to) else {
                return Err(Reason::JumpBack);
            };
            let holds = target
                .iter()
                .zip(self.current.iter())
                .all(|(&needed, &have)| (needed & !have) == 0);
            return ensure(holds, Reason::OutsideMemory);
        }
        if let Some(existing) = self.before.get(&to).cloned() {
            let current = Rc::clone(&self.current);
            let merged = self.intersect(&existing, &current);
            self.before.insert(to, merged);
        } else {
            self.before.insert(to, Rc::clone(&self.current));
        }
        Ok(())
    }

    fn end(&mut self, falls_through: bool) {
        self.handed = falls_through.then(|| Rc::clone(&self.current));
    }
}

/// Static resource requirements of one function together with all functions it reaches via
/// `CALL` and `CALL_FB`. Computed directly from [`Program`] in [`Machine::new`](super::Machine::new).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FunctionNeeds {
    pub frames: u64,
    pub refs: u32,
    pub calls: usize,
}

/// Computes bottom-up static resource needs for each function in `program`. Never panics even on
/// an unverified program.
pub(crate) fn function_needs(program: &Program) -> Vec<FunctionNeeds> {
    let mut all: Vec<FunctionNeeds> = Vec::with_capacity(program.functions.len());
    for (func_idx, function) in program.functions.iter().enumerate() {
        let mut frames = u64::from(function.window);
        let own_refs = function.refs.len();
        let mut refs = own_refs;
        let mut calls = 1usize;
        let start = function.start as usize;
        let end = function.end as usize;
        if start <= end && end <= program.code.len() {
            for op in &program.code[start..end] {
                match *op {
                    Op::Call { function: n, by } | Op::CallFb { function: n, by } => {
                        let callee = usize::from(n);
                        if callee < func_idx {
                            let need = all[callee];
                            frames = frames.max(u64::from(by).saturating_add(need.frames));
                            refs = refs.max(own_refs.saturating_add(need.refs as usize));
                            calls = calls.max(1usize.saturating_add(need.calls));
                        }
                    }
                    Op::CallV { family, .. } => {
                        if let Some(fam) = program.families.get(usize::from(family)) {
                            refs = refs.max(own_refs.saturating_add(fam.in_outs.len()));
                        }
                    }
                    _ => {}
                }
            }
        }
        all.push(FunctionNeeds {
            frames,
            refs: u32::try_from(refs).unwrap_or(u32::MAX),
            calls,
        });
    }
    all
}
