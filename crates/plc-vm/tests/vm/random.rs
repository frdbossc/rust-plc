//! Random programs. Whatever the verifier accepts must run with any inputs, and end by itself or
//! with F0001 to F0004.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use allocation_counter::measure;
use plc_vm::memory::{DATA_START, MAX_CALLS};
use plc_vm::op::{Flow, Give, Need, Reach, Slot, Take, OPS};
use plc_vm::{verify, IoBytes, Machine, Op, Program, Run, VmError, VmFault, NO_FUNCTION};

use crate::builder::{Builder, FRAMES};
use crate::Rng;

/// What the generator believes to be on the stack. It is written without a look at the verifier.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Ty {
    Value(Slot),
    Address(u32),
}

struct Callee {
    this_size: u32,
    in_outs: Vec<u32>,
    /// Bytes for its frame and those of everything that it calls.
    needs: u32,
    /// With itself.
    depth: usize,
}

struct GenBlock {
    size: u32,
}

struct GenFamily {
    in_outs: Vec<u32>,
    first: u16,
}

/// Writes one program from the first to the last instruction.
struct Generator<'a> {
    rng: &'a mut Rng,
    b: Builder,
    frames: u32,
    numbers: u32,
    /// Bytes of all elements, from one to the next, and the instruction.
    arrays: Vec<(u32, u32, Op)>,
    callees: Vec<Callee>,
    blocks: Vec<GenBlock>,
    families: Vec<GenFamily>,

    this_size: u32,
    window: u32,
    /// Of this function.
    refs: Vec<u32>,
    /// With everything that it calls.
    needs: u32,
    depth: usize,
    stack: Vec<Ty>,
    /// Labels without a place, each with the stack that it needs.
    waiting: Vec<(u32, Vec<Ty>)>,
    /// Labels where the stack was empty.
    behind: Vec<u32>,
}

/// A valid program of up to about 300 instructions.
pub fn random_program(rng: &mut Rng) -> Program {
    let mut b = Builder::new();
    // With the inputs and outputs, room for the longest string.
    let mut image = vec![0; 80 + rng.below(300)];
    rng.fill(&mut image);
    b.var(&image);
    let frames = b.var(&[]);
    let memory_len = frames + FRAMES;
    let numbers = 1 + rng.below(6) as u32;
    for n in 0..numbers {
        let bits = [rng.next(), n.into(), u64::MAX, 1 << 63, f64::NAN.to_bits()];
        b.number(*rng.pick(&bits));
    }
    let arrays = (0..1 + rng.below(4))
        .map(|_| {
            let low = *rng.pick(&[0, 1, -3, i32::MIN, i32::MAX - 8]);
            let (count, stride) = (1 + rng.below(8) as u32, 1 + rng.below(24) as u32);
            (count * stride, stride, b.index(low, count, stride))
        })
        .collect();
    let mut generator = Generator {
        rng,
        b,
        frames,
        numbers,
        arrays,
        callees: Vec::new(),
        blocks: Vec::new(),
        families: Vec::new(),
        this_size: 0,
        window: 0,
        refs: Vec::new(),
        needs: 0,
        depth: 1,
        stack: Vec::new(),
        waiting: Vec::new(),
        behind: Vec::new(),
    };
    for number in 0..generator.rng.below(5) {
        let is_block = generator.rng.one_in(2);
        let this_size = if is_block {
            1 + generator.rng.below(64) as u32
        } else {
            0
        };
        generator.function(this_size);
        let in_outs = generator.rng.below(generator.refs.len() + 1);
        let (window, count) = (generator.window, in_outs as u32);
        let name = format!("F{number}");
        let func_idx = generator.b.function_with(&name, this_size, window, count);
        let in_outs_vec = generator.refs[..in_outs].to_vec();
        if this_size > 0 {
            let block_id = generator.blocks.len() as u16;
            let extra = block_id.saturating_add(10);
            let is = if generator.rng.one_in(2) {
                vec![block_id, extra]
            } else {
                vec![block_id]
            };
            generator.b.block_info(this_size, &is);
            generator.blocks.push(GenBlock { size: this_size });
            generator.b.family(&in_outs_vec, block_id, &[func_idx]);
            generator.families.push(GenFamily {
                in_outs: in_outs_vec.clone(),
                first: block_id,
            });
        }
        generator.callees.push(Callee {
            this_size,
            in_outs: in_outs_vec,
            needs: generator.needs,
            depth: generator.depth,
        });
    }
    generator.function(0);
    let (window, needs) = (generator.window, generator.needs);
    let mut program = generator.b.build_with(window);
    program.tasks[0].refs = program.tasks[0].refs.saturating_add(8);
    for block in &mut program.blocks {
        let count = (program.data_end - DATA_START) / block.size;
        let row = Run {
            start: DATA_START,
            stride: block.size,
            count,
        };
        block.at = vec![row; usize::from(count > 0)].into();
    }
    assert!(needs <= FRAMES && memory_len == program.memory_len);
    program.steps_per_scan = 1 + rng.below(3_000) as u32;
    program
}

impl Generator<'_> {
    fn function(&mut self, this_size: u32) {
        self.this_size = this_size;
        self.window = self.rng.below(100) as u32;
        self.needs = self.window;
        self.refs = (0..1 + self.rng.below(4))
            .map(|_| 1 + self.rng.below(64) as u32)
            .collect();
        for len in &self.refs {
            self.b.reference(*len);
        }
        self.depth = 1;
        self.behind.clear();
        for _ in 0..2 + self.rng.below(40) {
            self.maybe_place();
            let info = self.rng.pick(OPS);
            self.instruction(info.code, info.len);
            if self.stack.len() > 40 {
                self.empty_the_stack();
            }
        }
        // After each end, one of the labels that still wait.
        loop {
            self.empty_the_stack();
            self.b.op(Op::Ret);
            if !self.go_on_at_a_label() {
                return;
            }
        }
    }

    /// Gives a place to labels that fit here, and notes where a loop can start.
    fn maybe_place(&mut self) {
        if let Some(at) = self.waiting.iter().position(|(_, s)| *s == self.stack) {
            if self.rng.one_in(3) {
                let (label, _) = self.waiting.swap_remove(at);
                self.b.place(label);
            }
        }
        if self.stack.is_empty() && self.rng.one_in(3) {
            let label = self.b.here();
            self.behind.push(label);
        }
    }

    /// After an instruction that never goes on. False when no label waits.
    fn go_on_at_a_label(&mut self) -> bool {
        if self.waiting.is_empty() {
            return false;
        }
        let at = self.rng.below(self.waiting.len());
        let (label, stack) = self.waiting.swap_remove(at);
        self.b.place(label);
        self.stack = stack;
        true
    }

    /// Uses up everything on the stack.
    fn empty_the_stack(&mut self) {
        while let Some(top) = self.stack.last() {
            let code = match top {
                Ty::Value(_) if self.rng.one_in(2) => 0x1B, // DROP
                Ty::Value(_) => 0x23,                       // STORE
                Ty::Address(_) => *self.rng.pick(&[0x27, 0x22, 0x1A]),
            };
            let op = self.operands(code, 6);
            if self.fits(&op) {
                self.b.op(op);
                self.apply(&op);
            }
        }
    }

    /// One instruction with this code, and whatever it needs before it.
    fn instruction(&mut self, code: u8, len: usize) {
        let mut op = self.operands(code, len);
        let in_outs = match op {
            Op::Call { function, .. } | Op::CallFb { function, .. } => {
                self.callees[usize::from(function)].in_outs.clone()
            }
            Op::CallV { family, .. } => self.families[usize::from(family)].in_outs.clone(),
            _ => Vec::new(),
        };
        // They go before the instance.
        for (slot, len) in (0..).zip(&in_outs) {
            self.push(&Take::Address(Need::Bytes(*len)), Slot::I);
            let give = Op::RefArg { slot };
            self.b.op(give);
            self.apply(&give);
        }
        // For CALL_V, push a tagged data-area address (or NULL) so valid random programs never
        // trigger F0005.
        if let Op::CallV { family, .. } = op {
            let fam = &self.families[usize::from(family)];
            let block_id = fam.first;
            let size = self.blocks[usize::from(block_id)].size;
            let data_len = self.frames - DATA_START;
            if size <= data_len && !self.rng.one_in(16) {
                let at = DATA_START + self.rng.below((data_len - size + 1) as usize) as u32;
                let addr_op = Op::Addr { at };
                self.b.op(addr_op);
                self.apply(&addr_op);
                let tag_op = Op::AsBlock { block: block_id };
                self.b.op(tag_op);
                self.apply(&tag_op);
            } else {
                let null_op = Op::Addr { at: 0 };
                self.b.op(null_op);
                self.apply(&null_op);
            }
        } else if let Op::ToRef | Op::Deref { .. } = op {
            // The first place of a block, as a value for `DEREF`.
            let fits = |block: &GenBlock| block.size <= self.frames - DATA_START;
            let Some(block) = self.blocks.iter().position(fits) else {
                return;
            };
            let size = self.blocks[block].size;
            let block = block as u16;
            let mut make = vec![Op::Addr { at: DATA_START }, Op::AsBlock { block }];
            if let Op::Deref { kind, len } = &mut op {
                *kind = block;
                *len = 1 + self.rng.below(size as usize) as u32;
                make.push(Op::ToRef);
            }
            for op in make {
                self.b.op(op);
                self.apply(&op);
            }
        } else if !(in_outs.is_empty() && self.rng.one_in(2) && self.fits(&op)) {
            let effect = op.effect();
            let any = *self.rng.pick(&[Slot::B, Slot::I, Slot::F, Slot::D]);
            for take in effect.takes() {
                self.push(take, any);
            }
        }
        match &mut op {
            Op::Ret => {
                self.empty_the_stack();
                if self.waiting.is_empty() {
                    return;
                }
            }
            Op::Jump { to } => {
                // Now and then an endless loop, when there is a label to go on after it.
                let can_loop = self.stack.is_empty() && !self.behind.is_empty();
                *to = if can_loop && !self.waiting.is_empty() && self.rng.one_in(8) {
                    *self.rng.pick(&self.behind)
                } else {
                    self.new_label(self.stack.clone())
                };
            }
            Op::JumpF { to } | Op::JumpT { to } => {
                let after = self.stack[..self.stack.len() - 1].to_vec();
                *to = if after.is_empty() && !self.behind.is_empty() && self.rng.one_in(2) {
                    *self.rng.pick(&self.behind)
                } else {
                    self.new_label(after)
                };
            }
            Op::AndJump { to } | Op::OrJump { to } => {
                *to = self.new_label(self.stack.clone());
            }
            Op::Case { .. } => {
                let after = self.stack[..self.stack.len() - 1].to_vec();
                let unsigned = self.rng.one_in(2);
                let order = |v: i64| if unsigned { v ^ i64::MIN } else { v };
                let mut ends: Vec<i64> = (0..2 * self.rng.below(5))
                    .map(|_| {
                        *self
                            .rng
                            .pick(&[-3, -1, 0, 1, 2, 5, 100, i64::MIN, i64::MAX])
                    })
                    .collect();
                ends.sort_by_key(|v| order(*v));
                ends.dedup();
                let ranges: Vec<_> = ends
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|[low, high]| (*low, *high, self.new_label(after.clone())))
                    .collect();
                let other = self.new_label(after);
                op = self.b.case(unsigned, &ranges, other);
            }
            Op::Call { function, by } | Op::CallFb { function, by } => {
                let callee = &self.callees[usize::from(*function)];
                self.depth = self.depth.max(callee.depth + 1);
                self.needs = self.needs.max(*by + callee.needs);
            }
            _ => {}
        }
        self.b.op(op);
        self.apply(&op);
        if matches!(op.flow(), Flow::Return | Flow::Jump(_) | Flow::Case(_)) {
            self.go_on_at_a_label();
        }
    }

    fn new_label(&mut self, stack: Vec<Ty>) -> u32 {
        let label = self.b.label();
        self.waiting.push((label, stack));
        label
    }

    /// The instruction with random operands that are inside their limits.
    fn operands(&mut self, code: u8, len: usize) -> Op {
        loop {
            let mut bytes = vec![code; len];
            self.rng.fill(&mut bytes[1..]);
            // Small numbers find an operand with few values. A maximum length may be large.
            let end = *self.rng.pick(&[4, 128, 255]);
            bytes[1..].iter_mut().for_each(|byte| *byte %= end);
            let Some(mut op) = Op::decode(&mut bytes.as_slice()) else {
                continue;
            };
            let random = self.rng.next() as u32;
            let below = |end: u32| random % end;
            match &mut op {
                Op::Load { ty, at } | Op::Store { ty, at } => {
                    *at = below(self.frames - ty.size() + 1);
                }
                Op::LoadFrame { ty, offset } | Op::StoreFrame { ty, offset } => {
                    match self.window.checked_sub(ty.size()) {
                        Some(last) => *offset = below(last + 1),
                        None => return Op::Now,
                    }
                }
                Op::LoadThis { ty, offset } | Op::StoreThis { ty, offset } => {
                    match self.this_size.checked_sub(ty.size()) {
                        Some(last) => *offset = below(last + 1),
                        None => return Op::Now,
                    }
                }
                Op::Addr { at } => *at = below(self.frames),
                Op::AddrFrame { .. } if self.window == 0 => return Op::Now,
                Op::AddrFrame { offset } => *offset = below(self.window),
                // Only stands before a call.
                Op::RefArg { .. } => return Op::Now,
                Op::AddrThis { .. } if self.this_size == 0 => return Op::Now,
                Op::AddrThis { offset } => *offset = below(self.this_size),
                Op::Offset { offset } => *offset %= 40,
                Op::PushI64 { number } | Op::PushD { number } => *number = below(self.numbers),
                Op::Index { .. } => op = self.rng.pick(&self.arrays).2,
                Op::RefGet { slot } | Op::RefSet { slot } => {
                    *slot = below(self.refs.len() as u32) as u16;
                }
                Op::Call { function, by } | Op::CallFb { function, by } => {
                    *by = below(200);
                    let wants_block = code == 0x08;
                    let fits = |callee: &&(usize, &Callee)| {
                        (callee.1.this_size > 0) == wants_block && callee.1.depth < MAX_CALLS
                    };
                    let all: Vec<_> = self.callees.iter().enumerate().collect();
                    let all: Vec<_> = all.iter().filter(fits).collect();
                    match all.is_empty() {
                        true => return Op::Now,
                        false => *function = self.rng.pick(&all).0 as u16,
                    }
                }
                Op::CallV { family, by } => {
                    if self.families.is_empty() {
                        return Op::Now;
                    }
                    *family = below(self.families.len() as u32) as u16;
                    *by = below(200);
                }
                Op::AsBlock { block } => {
                    if self.blocks.is_empty() {
                        return Op::Now;
                    }
                    *block = below(self.blocks.len() as u32) as u16;
                }
                Op::Copy { len } | Op::Zero { len } | Op::Deref { len, .. } => {
                    *len = 1 + *len % 100;
                }
                Op::BitGet { bit } | Op::BitSet { bit } => *bit %= 64,
                Op::Mux { inputs } => *inputs = 1 + *inputs % 16,
                _ => {}
            }
            // A string can have a maximum length of 0 here.
            if !op.operands_ok() {
                continue;
            }
            return op;
        }
    }

    fn needed(&self, need: Need) -> u32 {
        match need {
            Need::Bytes(bytes) => bytes,
            Need::MoreThan(bytes) => bytes + 1,
            Need::Array(table) => self.array(table).0,
            Need::Ref(slot) => self.refs[usize::from(slot)],
            Need::Instance(function) => self.callees[usize::from(function)].this_size,
            Need::Block(block) => self.blocks[usize::from(block)].size,
        }
    }

    fn array(&self, table: u16) -> (u32, u32, Op) {
        self.arrays[usize::from(table)]
    }

    /// Whether the stack has what the instruction takes.
    fn fits(&self, op: &Op) -> bool {
        let effect = op.effect();
        let takes = effect.takes();
        let Some(start) = self.stack.len().checked_sub(takes.len()) else {
            return false;
        };
        let mut any = None;
        takes
            .iter()
            .zip(&self.stack[start..])
            .all(|(take, ty)| match (*take, *ty) {
                (Take::Is(wanted), Ty::Value(slot)) => wanted == slot,
                (Take::Any, Ty::Value(slot)) => *any.get_or_insert(slot) == slot,
                (Take::Address(need), Ty::Address(len)) => self.needed(need) <= len,
                _ => false,
            })
    }

    /// Puts something on the stack that an instruction can take.
    fn push(&mut self, take: &Take, any: Slot) {
        let op = match *take {
            Take::Address(need) => {
                let needed = self.needed(need);
                let slot = self.rng.below(self.refs.len());
                if self.refs[slot] >= needed && self.rng.one_in(2) {
                    Op::RefGet { slot: slot as u16 }
                } else if self.this_size >= needed && self.rng.one_in(2) {
                    let offset = self.rng.below((self.this_size - needed + 1) as usize) as u32;
                    Op::AddrThis { offset }
                } else if self.window >= needed && self.rng.one_in(2) {
                    let offset = self.rng.below((self.window - needed + 1) as usize) as u32;
                    Op::AddrFrame { offset }
                } else {
                    let at = self.rng.below((self.frames - needed + 1) as usize) as u32;
                    Op::Addr { at }
                }
            }
            Take::Is(slot) => self.value(slot),
            Take::Any => self.value(any),
        };
        self.b.op(op);
        self.apply(&op);
    }

    fn value(&mut self, slot: Slot) -> Op {
        let from_memory = self.rng.one_in(2);
        let code = match slot {
            _ if from_memory => 0x20,
            Slot::B => 0x10,
            Slot::I => *self.rng.pick(&[0x11, 0x11, 0x12]),
            Slot::F => 0x13,
            Slot::D => 0x14,
        };
        loop {
            let len = OPS.iter().find(|info| info.code == code).unwrap().len;
            let op = self.operands(code, len);
            if op.effect().gives() == [Give::Is(slot)] {
                return op;
            }
        }
    }

    /// What the instruction does to the stack.
    fn apply(&mut self, op: &Op) {
        let effect = op.effect();
        let start = self.stack.len() - effect.takes().len();
        let taken = self.stack.split_off(start);
        let any = effect.takes().iter().position(|take| *take == Take::Any);
        let behind = match taken.first() {
            Some(Ty::Address(len)) => *len,
            _ => 0,
        };
        for give in effect.gives() {
            self.stack.push(match *give {
                Give::Is(slot) => Ty::Value(slot),
                Give::Any => taken[any.unwrap()],
                Give::Address(reach) => Ty::Address(match reach {
                    Reach::Memory(at) => self.frames - at,
                    Reach::Frame(offset) => self.window - offset,
                    Reach::This(offset) => self.this_size - offset,
                    Reach::Rest(offset) => behind - offset,
                    Reach::Element(table) => {
                        let (all, stride, _) = self.array(table);
                        behind - all + stride
                    }
                    Reach::Ref(slot) => self.refs[usize::from(slot)],
                    Reach::Same => behind,
                    Reach::Bytes(len) => len,
                }),
            });
        }
    }
}

/// Fills the variables and the outputs with anything, also with what no program would write.
fn random_values(rng: &mut Rng, machine: &mut Machine, io: &mut IoBytes) {
    let start = plc_vm::memory::DATA_START;
    let mut data = vec![0; machine.data().len() - start as usize];
    rng.fill(&mut data);
    assert!(machine.write(start, &data));
    rng.fill(&mut io.outputs);
}

/// Whether the instruction looks at a value or address with a number, which the verifier can't
/// know. Only such a one may give F0005.
pub fn looks_at_a_value(program: &Program, fault: VmFault) -> bool {
    matches!(
        program.code.get(fault.pc as usize),
        Some(Op::CallV { .. } | Op::ToRef | Op::Deref { .. } | Op::Cast { .. })
    )
}

/// How each of some scans ends.
pub fn run_faults(rng: &mut Rng, program: &Arc<Program>) -> Vec<Option<VmFault>> {
    let mut machine = Machine::new(program.clone());
    let mut io = IoBytes::default();
    (0..20)
        .map(|scan| {
            if scan % 5 == 0 {
                random_values(rng, &mut machine, &mut io);
            }
            rng.fill(&mut io.inputs);
            let mut result = Ok(());
            let work = measure(|| result = machine.scan(rng.next() >> 30, &mut io));
            assert_eq!(work.count_total, 0, "a scan must not allocate");
            result.err()
        })
        .collect()
}

/// Every instruction of the first scan, in order. A step limit that is too low tells which
/// instruction is next, so this needs no help from the VM. It also checks what each one costs.
fn trace(program: &Program, most: usize) -> Vec<Op> {
    let next = |limit: u32| {
        let mut program = program.clone();
        program.steps_per_scan = limit;
        let result = Machine::new(Arc::new(program)).scan(0, &mut IoBytes::default());
        match result {
            Err(fault) if fault.error == VmError::TooManySteps => Some(fault.pc),
            _ => None,
        }
    };
    let mut ran = Vec::new();
    let mut used = 0;
    let mut pc = next(0);
    while let Some(at) = pc.filter(|_| ran.len() < most) {
        let op = program.code[at as usize];
        used += op.steps();
        assert_eq!(next(used - 1), Some(at), "{op} costs less than its steps");
        let after = next(used);
        // The same place again would mean that it costs more, except for a jump to itself.
        assert!(after != Some(at) || op.flow() == Flow::Jump(at), "{op}");
        if after.is_some() || op == Op::Ret {
            ran.push(op);
        }
        pc = after;
    }
    ran
}

#[test]
fn valid_programs_run() {
    let mut rng = Rng(1);
    let mut ends = BTreeMap::new();
    let mut ran: BTreeSet<&str> = BTreeSet::new();
    let mut longest = 0;
    for number in 0..4_000 {
        let program = random_program(&mut rng);
        if let Err(e) = verify(&program) {
            panic!("{number}: {e}\n{program}");
        }
        let text = program.to_string();
        assert_eq!(
            text.lines().count(),
            program.code.len()
                + 1
                + program.tasks.len()
                + program.blocks.len()
                + program.families.len()
                + 2 * program.functions.len()
        );
        let program = Arc::new(program);
        for end in run_faults(&mut rng, &program) {
            if let Some(fault) = end.filter(|fault| fault.error == VmError::Internal) {
                assert!(looks_at_a_value(&program, fault), "{number}\n{program}");
            }
            *ends.entry(end.map(|f| f.error.code())).or_insert(0) += 1;
        }
        if number % 4 == 0 {
            let trace = trace(&program, 300);
            longest = longest.max(trace.len());
            ran.extend(trace.iter().map(Op::name));
        }
    }
    println!("{ends:?}, longest {longest}");
    // All four errors and the normal end, each often.
    for end in [
        None,
        Some("F0001"),
        Some("F0002"),
        Some("F0003"),
        Some("F0004"),
    ] {
        assert!(ends.get(&end).is_some_and(|count| *count > 100), "{end:?}");
    }
    assert_eq!(longest, 300);
    let missing: Vec<_> = OPS.iter().filter(|info| !ran.contains(info.name)).collect();
    assert!(missing.is_empty(), "never ran: {missing:?}");
}

/// Changes something in the program, wherever it is.
fn change(rng: &mut Rng, program: &mut Program) {
    let numbers = [
        0,
        1,
        2,
        8,
        192,
        1 << 16,
        i32::MAX as u32,
        u32::MAX,
        rng.next() as u32,
    ];
    let number = *rng.pick(&numbers);
    let near = |old: u32| [number, old.wrapping_add(1), old.wrapping_sub(1)];
    let len = program.code.len();
    match rng.below(14) {
        // An operand, or the instruction itself.
        0..=4 => {
            let op = &mut program.code[rng.below(len)];
            let mut bytes = Vec::new();
            op.encode(&mut bytes);
            let at = rng.below(bytes.len());
            let random = rng.next() as u8;
            bytes[at] = *rng.pick(&[random, bytes[at] ^ 1, bytes[at].wrapping_add(1)]);
            bytes.extend([0; 5]);
            *op = Op::decode(&mut bytes.as_slice()).unwrap_or(Op::Drop);
        }
        5 => program.code[rng.below(len)] = program.code[rng.below(len)],
        6 => program.code.swap(rng.below(len), rng.below(len)),
        7 => {
            let function = rng.below(program.functions.len());
            let function = &mut program.functions[function];
            let field = match rng.below(6) {
                0 => &mut function.start,
                1 => &mut function.end,
                2 => &mut function.this_size,
                3 => &mut function.window,
                4 => {
                    function.in_outs = *rng.pick(&near(function.in_outs));
                    return;
                }
                _ => {
                    let slot = rng.below(function.refs.len());
                    &mut function.refs[slot]
                }
            };
            *field = *rng.pick(&near(*field));
        }
        8 => {
            let table = rng.below(program.indexes.len());
            let table = &mut program.indexes[table];
            match rng.below(3) {
                0 => table.low = *rng.pick(&near(table.low as u32)) as i32,
                1 => table.count = *rng.pick(&near(table.count)),
                _ => table.stride = *rng.pick(&near(table.stride)),
            }
        }
        9 => match rng.below(5) {
            0 => program.frames = *rng.pick(&near(program.frames)),
            1 => program.tasks[0].refs = *rng.pick(&near(program.tasks[0].refs)),
            2 => program.tasks[0].frames = *rng.pick(&near(program.tasks[0].frames)),
            3 => program.tasks[0].every = *rng.pick(&near(program.tasks[0].every)),
            _ => {
                if !program.marks.is_empty() {
                    let idx = rng.below(program.marks.len());
                    program.marks[idx] ^= rng.next() as u8;
                }
            }
        },
        10 if !program.cases.is_empty() => {
            let table = rng.below(program.cases.len());
            let table = &mut program.cases[table];
            match rng.below(3) {
                0 => table.unsigned ^= true,
                1 => table.other = *rng.pick(&near(table.other)),
                _ => {
                    for range in &mut table.ranges {
                        range.to = *rng.pick(&near(range.to));
                        range.low = range.low.wrapping_sub(i64::from(rng.one_in(2)));
                    }
                }
            }
        }
        11 if !program.blocks.is_empty() => {
            let b = rng.below(program.blocks.len());
            let block = &mut program.blocks[b];
            if rng.one_in(2) {
                block.size = *rng.pick(&near(block.size));
            } else if !block.is.is_empty() {
                let i = rng.below(block.is.len());
                block.is[i] = *rng.pick(&near(u32::from(block.is[i]))) as u16;
            }
        }
        12 if !program.families.is_empty() => {
            let f = rng.below(program.families.len());
            let family = &mut program.families[f];
            match rng.below(3) {
                0 => family.first = *rng.pick(&near(u32::from(family.first))) as u16,
                1 if !family.functions.is_empty() => {
                    let i = rng.below(family.functions.len());
                    family.functions[i] = if rng.one_in(2) {
                        NO_FUNCTION
                    } else {
                        *rng.pick(&near(u32::from(family.functions[i]))) as u16
                    };
                }
                _ if !family.in_outs.is_empty() => {
                    let i = rng.below(family.in_outs.len());
                    family.in_outs[i] = *rng.pick(&near(family.in_outs[i]));
                }
                _ => {}
            }
        }
        _ => match rng.below(3) {
            0 => program.memory_len = *rng.pick(&near(program.memory_len)),
            1 => program.data_end = *rng.pick(&near(program.data_end)),
            _ => {
                let mut image = program.image.to_vec();
                image.truncate(rng.below(image.len() + 1));
                program.image = image.into();
            }
        },
    }
}

#[test]
fn changed_programs_are_refused_or_run() {
    let mut rng = Rng(2);
    let (mut accepted, mut refused) = (0, BTreeMap::new());
    for _ in 0..40_000 {
        let mut program = random_program(&mut rng);
        for _ in 0..1 + rng.below(3) {
            change(&mut rng, &mut program);
        }
        let result = verify(&program);
        // A refused program never runs. If it did, it could end with F0005, but not panic.
        let has_areas = (192..1 << 20).contains(&program.memory_len)
            && program.data_end >= 192
            && program.tasks.iter().all(|t| t.refs < 1 << 20);
        if result.is_err() && !has_areas {
            continue;
        }
        program.steps_per_scan = program.steps_per_scan.min(3_000);
        let program = Arc::new(program);
        let ends = run_faults(&mut rng, &program);
        match result {
            Ok(()) => {
                accepted += 1;
                for fault in ends.into_iter().flatten() {
                    if fault.error == VmError::Internal {
                        assert!(
                            matches!(
                                program.code.get(fault.pc as usize),
                                Some(
                                    Op::CallV { .. }
                                        | Op::ToRef
                                        | Op::Deref { .. }
                                        | Op::Cast { .. }
                                )
                            ),
                            "unexpected F0005 at pc {}:\n{program}",
                            fault.pc
                        );
                    }
                }
            }
            Err(e) => *refused.entry(format!("{:?}", e.reason)).or_insert(0) += 1,
        }
    }
    println!("{accepted} accepted, refused: {refused:?}");
    assert!(accepted > 5_000 && refused.len() > 15);
}

/// Instructions without any plan. Nearly all are refused; the short ones that aren't must run.
#[test]
fn random_instructions_are_refused_or_run() {
    let mut rng = Rng(3);
    let mut b = Builder::new();
    b.op(Op::RefGet { slot: 0 }).op(Op::Zero { len: 8 });
    b.op(Op::Ret);
    b.reference(8);
    b.function_with("Fun", 0, 8, 1);
    b.var(&[7; 40]);
    b.index(0, 4, 8);
    b.reference(8);
    b.number(5);
    b.op(Op::Ret);
    let empty = b.build();

    let mut accepted = 0;
    for _ in 0..2_000_000 {
        let mut code = empty.code[..3].to_vec();
        code.extend((0..1 + rng.below(4)).map(|_| small(&mut rng)));
        code.push(Op::Ret);
        let mut program = empty.clone();
        program.functions[1].end = code.len() as u32;
        program.marks = vec![0; code.len().div_ceil(8)].into();
        program.code = code.into();
        program.steps_per_scan = 500;
        if verify(&program).is_ok() {
            accepted += 1;
            let ends = run_faults(&mut rng, &Arc::new(program.clone()));
            let mut wrong = ends.into_iter().flatten();
            let is_wrong =
                |f: VmFault| f.error == VmError::Internal && !looks_at_a_value(&program, f);
            assert!(!wrong.any(is_wrong), "{program}");
        }
    }
    println!("{accepted} accepted");
    assert!(accepted > 300);
}

/// Any instruction, with operands below 8.
fn small(rng: &mut Rng) -> Op {
    loop {
        let info = rng.pick(OPS);
        // The first byte is the low one of every number.
        let mut bytes = vec![0; info.len];
        bytes[0] = info.code;
        bytes[1..]
            .iter_mut()
            .take(2)
            .for_each(|byte| *byte = rng.next() as u8 % 8);
        if info.len > 4 {
            bytes[2..].rotate_left(usize::from(info.len == 5));
        }
        if let Some(op) = Op::decode(&mut bytes.as_slice()) {
            return op;
        }
    }
}
