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

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use super::int::order;
use super::memory::{
    DATA_START, MAX_CALLS, MAX_MEMORY_LEN, MAX_OPS, MAX_STACK, MAX_STEPS_PER_SCAN, MAX_TABLE,
};
use super::op::{Flow, Give, Need, Reach, Slot, Take, Within};
use super::symbols::is_name;
use super::{CaseTable, Function, IndexTable, Op, Program};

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
    StepLimit "the step limit is outside its range",
    TooLarge "too many instructions, or too many entries in a table",
    Areas "the areas don't fit in the memory",
    Functions "the functions don't cover the code one after the other",
    FunctionName "a function has a name that isn't allowed",
    NoProgram "the last function is a block or has VAR_IN_OUT, so it isn't a PROGRAM",
    InstanceSize "an instance is larger than the memory",
    RefLength "a reference has a length of 0 or more than the memory",
    InOuts "a function has more VAR_IN_OUT than references",
    Frames "the calls need more memory for their frames than there is",
    RefPlaces "the calls have more references than there are places",
    IndexTable "an array is empty, larger than the memory, or has bounds outside DINT",
    CaseTable "the ranges of a CASE aren't sorted, or overlap",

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
/// passes ends by itself or with F0001 to F0004.
pub fn verify(program: &Program) -> Result<(), VerifyError> {
    tables(program).map_err(|reason| VerifyError { pc: None, reason })?;
    let mut checker = Checker {
        program,
        stacks: Stacks::default(),
        before: vec![None; program.code.len()],
        used_cases: vec![false; program.cases.len()],
        needs: Vec::with_capacity(program.functions.len()),
    };
    for function in &program.functions {
        checker.function(function)?;
    }
    let needs = checker.needs.last().copied().unwrap_or_default();
    let frames = u64::from(program.memory_len - program.frames);
    ensure(needs.frames <= frames, Reason::Frames)
        .and(ensure(
            needs.refs <= program.ref_places as usize,
            Reason::RefPlaces,
        ))
        .map_err(|reason| VerifyError { pc: None, reason })
}

fn ensure(holds: bool, reason: Reason) -> Result<(), Reason> {
    holds.then_some(()).ok_or(reason)
}

/// Everything that needs no look at the code.
fn tables(program: &Program) -> Result<(), Reason> {
    ensure(
        (1..=MAX_STEPS_PER_SCAN).contains(&program.steps_per_scan),
        Reason::StepLimit,
    )?;
    let counts = [
        program.functions.len(),
        program.indexes.len(),
        program.cases.len(),
        program.functions.iter().map(|f| f.refs.len()).sum(),
        program.ref_places as usize,
    ];
    ensure(
        program.code.len() <= MAX_OPS && counts.iter().all(|count| *count <= MAX_TABLE),
        Reason::TooLarge,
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
        ensure(is_name(&function.name), Reason::FunctionName)?;
        ensure(function.this_size <= memory, Reason::InstanceSize)?;
        ensure(function.window <= memory, Reason::Frames)?;
        let refs = &function.refs;
        ensure(function.in_outs as usize <= refs.len(), Reason::InOuts)?;
        let refs_fit = refs.iter().all(|len| (1..=memory).contains(len));
        ensure(refs_fit, Reason::RefLength)?;
    }
    ensure(end as usize == program.code.len(), Reason::Functions)?;
    let last = program.functions.last().ok_or(Reason::Functions)?;
    let is_program = last.this_size == 0 && last.in_outs == 0;
    ensure(is_program, Reason::NoProgram)?;

    for table in &program.indexes {
        ensure(
            table.count > 0
                && table.stride > 0
                && array_len(table) <= u64::from(memory)
                && i64::from(table.low) + i64::from(table.count) - 1 <= i64::from(i32::MAX),
            Reason::IndexTable,
        )?;
    }
    ensure(program.cases.iter().all(is_sorted), Reason::CaseTable)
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
    fn function(&mut self, function: &Function) -> Result<(), VerifyError> {
        self.stacks.clear();
        self.needs.push(Needs {
            frames: function.window.into(),
            refs: function.refs.len(),
            calls: 1,
        });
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
            handed_on = self.instruction(function, pc, before).map_err(error)?;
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
        function: &Function,
        pc: u32,
        before: Stack,
    ) -> Result<Option<Stack>, Reason> {
        let op = self.program.code[pc as usize];
        ensure(op.operands_ok(), Reason::Operand)?;
        self.entries(function, &op)?;
        if let Some(access) = op.static_access() {
            let (len, reason) = match access.within {
                Within::Memory => (self.program.memory_len, Reason::OutsideMemory),
                Within::This => (function.this_size, Reason::OutsideInstance),
                Within::Frame => (function.window, Reason::OutsideFrame),
            };
            let end = u64::from(access.at) + u64::from(access.len);
            ensure(end <= u64::from(len), reason)?;
        }
        let after = self.effect(function, &op, before)?;

        let mut jumps = Jumps {
            before: &mut self.before,
            inside: function.start..function.end,
            pc,
        };
        Ok(match op.flow() {
            Flow::Next => Some(after),
            Flow::Return => {
                ensure(after == Stack::EMPTY, Reason::StackLeft)?;
                None
            }
            Flow::Jump(to) => {
                jumps.add(to, after)?;
                None
            }
            Flow::Branch { to, keeps } => {
                jumps.add(to, if keeps { before } else { after })?;
                Some(after)
            }
            Flow::Case(table) => {
                let table = &self.program.cases[usize::from(table)];
                let targets = table.ranges.iter().map(|range| range.to);
                for to in targets.chain([table.other]) {
                    ensure(to > pc, Reason::JumpBack)?;
                    jumps.add(to, after)?;
                }
                None
            }
        })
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
                let is_block = program.functions[callee].this_size > 0;
                let wants_block = matches!(op, Op::CallFb { .. });
                ensure(is_block == wants_block, Reason::CallKind)
            }
            _ => Ok(()),
        }
    }

    /// The stack after the instruction. All entries that it names exist.
    fn effect(&mut self, function: &Function, op: &Op, before: Stack) -> Result<Stack, Reason> {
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
                    Reach::Memory(at) => program.memory_len - at,
                    Reach::This(offset) => function.this_size - offset,
                    Reach::Frame(offset) => function.window - offset,
                    Reach::Rest(offset) => behind - offset,
                    Reach::Element(table) => {
                        let IndexTable { count, stride, .. } = *index(table);
                        behind - (count - 1) * stride
                    }
                    Reach::Ref(slot) => ref_len(slot),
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
                self.take_given(&program.functions[usize::from(function)], stack)
            }
            _ => Ok(stack),
        }
    }

    /// The stack without the `VAR_IN_OUT` of a call. None may be left for another one: the
    /// references of this call lie at the same place.
    fn take_given(&self, callee: &Function, mut stack: Stack) -> Result<Stack, Reason> {
        let in_outs = callee.in_outs as usize;
        ensure(self.stacks.given(stack) == in_outs, Reason::Given)?;
        for needed in callee.refs[..in_outs].iter().rev() {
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
