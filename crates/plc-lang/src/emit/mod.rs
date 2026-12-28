//! From the checked program to instructions (sections 2 to 4 of `docs/design/language.md`).
//!
//! - `code` collects instructions, lines and tables
//! - `places` finds the memory of variables, reads and writes them
//! - `values` calculates single values, `texts` strings and whole structures
//! - `calls` calls POUs and standard blocks
//! - `symbols` makes the table of variables
//!
//! A value on the stack is what it was when it was read. A string or structure stands there as
//! an address, so it changes with its variable. Who puts one there knows in `later` whether a
//! function of the program runs before it is used, and then a copy is made first.

mod calls;
mod code;
mod places;
mod symbols;
mod texts;
mod values;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use plc_vm::memory::{
    DATA_START, MAX_ALARMS, MAX_MEMORY, MAX_STEPS_PER_SCAN, MAX_TABLE, OUTPUT_BYTES,
};
use plc_vm::{Artifact, Elementary, Function, Lines, Op, Program};

use code::{Code, Label, Line};
use places::Spot;

use super::ast::PouKind;
use super::layout::{Bump, Home, Homes, Layouts, Starts, WORK};
use super::literal::Value;
use super::source::Span;
use super::tree::{Checked, Class, Expression, Pou, PouId, Statement, StatementKind, Variable};
use super::types::{Start, Type, TypeId};
use super::{codes, Limits, Problem, Sources};

/// Bytes that never change: strings, structures and arrays.
#[derive(Default)]
struct Constants {
    bytes: Vec<u8>,
    /// Where each one is, by a hash of its bytes. Another copy of the bytes would cost as much
    /// memory again.
    known: HashMap<u64, u32>,
    /// The most bytes that fit in the memory limit.
    room: u64,
    /// Bytes that didn't fit. The program is refused then.
    lost: u64,
}

impl Constants {
    fn wanted(&self) -> u64 {
        self.bytes.len() as u64 + self.lost
    }
}

/// Where the loop around a statement goes on and where it ends.
#[derive(Copy, Clone)]
struct Loop {
    next: Label,
    end: Label,
}

/// Where the start value of a variable comes from.
#[derive(Copy, Clone)]
enum StartSource {
    /// The instructions have it.
    Single,
    /// Every byte is 0.
    Zero,
    /// The address of a constant.
    Constant(u32),
}

/// What is in use at the start of a statement or value.
#[derive(Copy, Clone)]
struct Mark {
    temps: u64,
    refs: usize,
}

struct Emitter<'a> {
    checked: &'a Checked,
    sources: &'a Sources<'a>,
    layouts: &'a Layouts,
    homes: &'a Homes,
    starts: Starts<'a>,
    code: Code,
    constants: Constants,
    /// Address of the first constant.
    constants_start: u32,
    /// Where the start value of an input of a FUNCTION is that calls leave out.
    inputs: HashMap<(usize, usize), StartSource>,
    /// The inputs of the FUNCTIONs that are called, by the position of the POU.
    input_lists: HashMap<usize, Rc<[usize]>>,
    /// The constant structures and arrays that have an address.
    placed: HashMap<(Option<usize>, u32), u32>,
    /// The hidden temporary variables that are in use, from the start of the work area.
    temps: Bump,
    /// How far they came.
    work_end: u64,
    /// Length of each reference.
    refs: Vec<u32>,
    /// The hidden references of this POU: in use, and free.
    used_refs: Vec<u16>,
    /// By length.
    free_refs: HashMap<u32, Vec<u16>>,
    /// Position in `checked.pous`.
    pou: usize,
    /// Number of the instructions of each POU, in the same order.
    numbers: Vec<u16>,
    loops: Vec<Loop>,
    written: [u8; OUTPUT_BYTES],
    problems: Vec<Problem>,
    /// Something that the checker should have refused.
    is_broken: bool,
}

/// Makes the program. `checked` has no errors. The result isn't verified yet.
pub fn emit(
    mut checked: Checked,
    sources: &Sources<'_>,
    limits: &Limits,
    source_hash: [u8; 32],
) -> Result<Artifact, Vec<Problem>> {
    let layouts = Layouts::new(&mut checked);
    let checked = &checked;
    let Some(main) = checked.order.last().map(|id| &checked.pous[id.0 as usize]) else {
        return Err(vec![internal(None, "there is no PROGRAM")]);
    };
    if !layouts.is_complete {
        return Err(vec![internal(Some(main), "a type has no size")]);
    }
    let is_used = used(checked);
    let homes = Homes::new(checked, &layouts, &is_used);
    let order = checked.order.iter().map(|id| id.0 as usize);
    let order: Vec<usize> = order.filter(|pou| is_used[*pou]).collect();
    let at_main = |code, message, help| Problem {
        code,
        file: main.file,
        span: main.span,
        message,
        help,
    };
    let too_large = || {
        let message = "the program is too large: more than 1,000,000 instructions, or more than \
                       65,536 POUs, indexes, CASE statements or VAR_IN_OUT";
        let help = "write what is repeated as a FUNCTION_BLOCK, or use FOR with an array";
        at_main(
            codes::PROGRAM_TOO_LARGE,
            message.to_string(),
            Some(help.to_string()),
        )
    };
    let needs = |bytes: u64| {
        let limit = limits.memory.min(MAX_MEMORY);
        // Asked after each POU, so not more work than this when it fits.
        if bytes <= u64::from(limit) {
            return None;
        }
        let message = format!(
            "the program needs at least {} KiB of memory and the limit is {} KiB",
            bytes.div_ceil(1024),
            limit / 1024
        );
        let help = largest(checked, &layouts).map(|(name, size)| {
            format!(
                "the largest variable is '{name}' with {} KiB; the limit is memory_kib in \
                 machine.toml",
                u64::from(size).div_ceil(1024)
            )
        });
        Some(at_main(codes::TOO_MUCH_MEMORY, message, help))
    };
    if let Some(problem) = needs(homes.data.saturating_add(homes.work.end)) {
        return Err(vec![problem]);
    }
    if order.len() > MAX_TABLE || homes.refs.len() > MAX_TABLE {
        return Err(vec![too_large()]);
    }

    let starts = Starts {
        checked,
        layouts: &layouts,
    };
    let data_end = DATA_START + homes.data as u32;
    let mut numbers = vec![0; checked.pous.len()];
    for (number, pou) in order.iter().enumerate() {
        numbers[*pou] = number as u16;
    }
    let mut emitter = Emitter {
        checked,
        sources,
        layouts: &layouts,
        homes: &homes,
        starts,
        code: Code::default(),
        constants: Constants {
            room: u64::from(limits.memory.min(MAX_MEMORY)),
            ..Constants::default()
        },
        constants_start: data_end.next_multiple_of(8),
        inputs: HashMap::new(),
        input_lists: HashMap::new(),
        placed: HashMap::new(),
        temps: homes.work,
        work_end: homes.work.end,
        refs: homes.refs.clone(),
        used_refs: Vec::new(),
        free_refs: HashMap::new(),
        pou: 0,
        numbers,
        loops: Vec::new(),
        written: [0; OUTPUT_BYTES],
        problems: Vec::new(),
        is_broken: false,
    };
    let mut functions = Vec::with_capacity(order.len());
    for position in order {
        let start = emitter.code.ops.len() as u32;
        emitter.pou(position);
        let pou = &checked.pous[position];
        functions.push(Function {
            name: pou.name.clone(),
            start,
            end: emitter.code.ops.len() as u32,
            this_size: pou.block.map_or(0, |block| layouts.size(block)),
        });
        if emitter.code.is_too_large || emitter.refs.len() > MAX_TABLE {
            return Err(vec![too_large()]);
        }
        let constants = emitter.constants.wanted();
        if let Some(problem) = needs(homes.data + constants + emitter.work_end) {
            return Err(vec![problem]);
        }
        // The rest of this POU was left out, so there must be an error.
        if emitter.constants.lost > 0 {
            let why = "constants that fit were left out";
            return Err(vec![internal(Some(main), why)]);
        }
    }
    if emitter.is_broken {
        return Err(vec![internal(
            Some(main),
            "the checked program isn't complete",
        )]);
    }
    if !emitter.problems.is_empty() {
        return Err(emitter.problems);
    }

    let mut image = vec![0; homes.data as usize];
    let all = checked.globals.iter().zip(&homes.globals);
    let position = checked.order.last().map_or(0, |id| id.0 as usize);
    let of_main = main.variables.iter().zip(&homes.pous[position]);
    for (variable, home) in all.chain(of_main) {
        if let (Home::Memory(at @ DATA_START..WORK), Class::Var) = (home, variable.class) {
            let at = (at - DATA_START) as usize;
            let len = layouts.size(variable.ty) as usize;
            let starts = &emitter.starts;
            starts.write(variable.ty, &variable.start, &mut image[at..at + len]);
        }
    }
    if !emitter.constants.bytes.is_empty() {
        image.resize((emitter.constants_start - DATA_START) as usize, 0);
        image.extend_from_slice(&emitter.constants.bytes);
    }
    let work = (DATA_START + image.len() as u32).next_multiple_of(8);
    for op in &mut emitter.code.ops {
        if let Op::Load { at, .. } | Op::Store { at, .. } | Op::Addr { at } = op {
            if *at >= WORK {
                *at = *at - WORK + work;
            }
        }
    }
    let memory_len = u64::from(work) + emitter.work_end;
    if let Some(problem) = needs(memory_len - u64::from(DATA_START)) {
        return Err(vec![problem]);
    }
    let (symbols, alarms) = symbols::symbols(checked, &layouts, &homes);
    if symbols.is_too_large() {
        let message = "the program is too large: more than 65,536 types, or more than 250,000 \
                       names of types, variables, members and values";
        let help = "use an array for variables that are the same";
        return Err(vec![at_main(
            codes::PROGRAM_TOO_LARGE,
            message.to_string(),
            Some(help.to_string()),
        )]);
    }
    let count = symbols.count_alarms();
    if count > MAX_ALARMS {
        let message = format!(
            "the program has {count} alarms and {MAX_ALARMS} is the limit; each instance of a \
             block counts with all alarms in it"
        );
        return Err(vec![at_main(codes::PROGRAM_TOO_LARGE, message, None)]);
    }
    let code = emitter.code;
    Ok(Artifact {
        program: Program {
            id: 0,
            steps_per_scan: limits.steps_per_scan.clamp(1, MAX_STEPS_PER_SCAN),
            memory_len: memory_len as u32,
            data_end,
            code: code.ops.into(),
            functions: functions.into(),
            numbers: code.numbers.into(),
            indexes: code.indexes.into(),
            cases: code.cases.into(),
            refs: emitter.refs.into(),
            image: image.into(),
            written: emitter.written,
        }
        .into(),
        symbols: symbols.into(),
        alarms: alarms.into(),
        lines: Lines {
            files: sources.paths().map(str::to_string).collect(),
            entries: code.lines,
        }
        .into(),
        source_hash,
    })
}

/// The POUs that the PROGRAM calls, directly or through others. The other ones aren't in the
/// program at all: a block without an instance can be larger than the memory.
fn used(checked: &Checked) -> Vec<bool> {
    let mut is_used = vec![false; checked.pous.len()];
    let mut open: Vec<PouId> = checked.order.last().copied().into_iter().collect();
    while let Some(pou) = open.pop() {
        if !std::mem::replace(&mut is_used[pou.0 as usize], true) {
            open.extend(&checked.pous[pou.0 as usize].calls);
        }
    }
    is_used
}

/// A mistake in the compiler itself.
pub fn internal(pou: Option<&Pou>, why: &str) -> Problem {
    Problem {
        code: codes::INTERNAL,
        file: pou.map_or(super::FileId(0), |pou| pou.file),
        span: pou.map_or(Span::default(), |pou| pou.span),
        message: format!("a bug in the compiler: {why}"),
        help: Some("your program may be right; please report it with the source text".to_string()),
    }
}

/// The variable that takes most of the memory.
fn largest<'a>(checked: &'a Checked, layouts: &Layouts) -> Option<(&'a str, u32)> {
    let variables = checked.pous.iter().flat_map(|pou| &pou.variables);
    let variables = checked.globals.iter().chain(variables);
    let sizes = variables.map(|v| (v.name.as_str(), layouts.size(v.ty)));
    sizes.max_by_key(|(_, size)| *size)
}

impl<'a> Emitter<'a> {
    fn broken(&mut self) {
        self.is_broken = true;
    }

    fn current(&self) -> &'a Pou {
        &self.checked.pous[self.pou]
    }

    /// The instructions that follow come from this place. Gives the place before.
    fn at(&mut self, span: Span) -> Line {
        let file = self.current().file;
        let (_, line) = self.sources.place(file, span.start);
        let line = Line { file: file.0, line };
        std::mem::replace(&mut self.code.line, line)
    }

    // What is needed for a while

    fn mark(&self) -> Mark {
        Mark {
            temps: self.temps.end,
            refs: self.used_refs.len(),
        }
    }

    /// Gives back what was taken since `mark`.
    fn release(&mut self, mark: Mark) {
        self.temps.end = mark.temps;
        for slot in self.used_refs.drain(mark.refs..) {
            let len = self.refs[usize::from(slot)];
            self.free_refs.entry(len).or_default().push(slot);
        }
    }

    /// A hidden temporary variable with this many bytes.
    fn temp(&mut self, ty: super::types::Layout) -> Spot {
        let at = self.temps.add(ty);
        self.work_end = self.work_end.max(self.temps.end);
        Spot::at(at.saturating_add(WORK).max(WORK))
    }

    /// A hidden temporary variable for a value of this type.
    fn temp_for(&mut self, ty: TypeId) -> Spot {
        self.temp(self.layouts.of(ty))
    }

    /// A hidden reference to something with `len` bytes.
    fn hidden_ref(&mut self, len: u32) -> u16 {
        let free = self.free_refs.get_mut(&len).and_then(Vec::pop);
        let slot = free.unwrap_or_else(|| {
            self.refs.push(len);
            self.code.number(self.refs.len() - 1)
        });
        self.used_refs.push(slot);
        slot
    }

    /// The address of these bytes among the constants.
    fn constant(&mut self, bytes: Vec<u8>, align: usize) -> u32 {
        let constants = &mut self.constants;
        let mut hash = DefaultHasher::new();
        bytes.hash(&mut hash);
        let hash = hash.finish();
        if let Some(at) = constants.known.get(&hash) {
            let found = constants.bytes.get(*at as usize..).unwrap_or_default();
            if found.starts_with(&bytes) && (*at as usize).is_multiple_of(align) {
                return self.constants_start + at;
            }
        }
        let at = constants.bytes.len().next_multiple_of(align);
        if (at + bytes.len()) as u64 > constants.room {
            // With the gap in front, or the sum could seem to fit.
            constants.lost += (at - constants.bytes.len() + bytes.len()) as u64;
            return self.constants_start;
        }
        constants.bytes.resize(at, 0);
        constants.bytes.extend_from_slice(&bytes);
        constants.known.insert(hash, at as u32);
        self.constants_start + at as u32
    }

    // POUs

    fn pou(&mut self, position: usize) {
        self.pou = position;
        let pou = self.current();
        // What a POU keeps while it calls others must stay, so no two of them share anything.
        self.temps.end = self.work_end;
        self.used_refs.clear();
        self.free_refs.clear();
        self.code.begin();
        self.at(pou.span);
        self.start_values(pou);
        self.statements(&pou.body);
        self.code.op(Op::Ret);
        if !self.code.finish() {
            self.broken();
        }
    }

    /// R-3.4.1.
    fn start_values(&mut self, pou: &'a Pou) {
        let homes = &self.homes.pous[self.pou];
        let is_new = |v: &Variable| match v.class {
            Class::Temp | Class::Result => true,
            Class::Var | Class::Output => pou.kind == PouKind::Function,
            _ => false,
        };
        let variables = pou.variables.iter().zip(homes);
        let mut range: Option<(u32, u32)> = None;
        let mut others = Vec::new();
        let mut has_zeros = false;
        for (variable, home) in variables.filter(|(v, _)| is_new(v)) {
            let Home::Memory(at) = *home else {
                return self.broken();
            };
            let end = at + self.layouts.size(variable.ty);
            // They stand one after the other.
            range = Some((range.map_or(at, |(start, _)| start), end));
            let bytes = self.starts.bytes(variable.ty, &variable.start);
            if bytes.iter().all(|byte| *byte == 0) {
                has_zeros = true;
            } else {
                others.push((at, variable, bytes));
            }
        }
        if let (Some((start, end)), true) = (range, has_zeros) {
            self.code.op(Op::Addr { at: start });
            self.code.op(Op::Zero { len: end - start });
        }
        for (at, variable, bytes) in others {
            let source = self.start_source(variable, bytes);
            self.start_value(Spot::at(at), variable, source);
        }
    }

    /// `bytes` are those of the start value.
    fn start_source(&mut self, variable: &Variable, bytes: Vec<u8>) -> StartSource {
        if self.is_single(variable.ty) {
            StartSource::Single
        } else if bytes.iter().all(|byte| *byte == 0) {
            StartSource::Zero
        } else {
            let align = self.layouts.of(variable.ty).align as usize;
            StartSource::Constant(self.constant(bytes, align))
        }
    }

    /// Gives a variable its start value.
    fn start_value(&mut self, to: Spot, variable: &Variable, source: StartSource) {
        let ty = variable.ty;
        let len = self.layouts.size(ty);
        match source {
            StartSource::Single => {
                let value = match (&variable.start, self.checked.types.get(ty)) {
                    (Start::Value(value), _) => value.clone(),
                    (_, Type::Enumeration(enumeration)) => Value::Int(enumeration.start.into()),
                    (_, Type::Elementary(Elementary::Bool)) => Value::Bool(false),
                    (_, Type::Elementary(Elementary::Real)) => Value::Real(0.0),
                    (_, Type::Elementary(Elementary::Lreal)) => Value::Lreal(0.0),
                    (_, Type::Elementary(_)) => Value::Int(0),
                    _ => return self.broken(),
                };
                self.push_value(&value);
                self.store(to, ty);
            }
            StartSource::Zero => {
                self.push(to);
                self.code.op(Op::Zero { len });
            }
            StartSource::Constant(at) => {
                self.code.op(Op::Addr { at });
                self.push(to);
                self.code.op(Op::Copy { len });
            }
        }
    }

    // Statements

    fn statements(&mut self, statements: &'a [Statement]) {
        for statement in statements {
            // What can't be reached is left out as a whole, or its tables would stay. After too
            // many instructions or constants the rest doesn't matter.
            let is_full = self.code.is_too_large || self.constants.lost > 0;
            if !self.code.reachable || is_full {
                return;
            }
            let mark = self.mark();
            self.at(statement.span);
            self.code.is_too_deep = false;
            self.statement(statement);
            self.release(mark);
        }
    }

    /// Reports an expression that needs too many places on the stack.
    fn check_depth(&mut self, span: Span) {
        if std::mem::take(&mut self.code.is_too_deep) {
            self.problems.push(Problem {
                code: codes::EXPRESSION_TOO_COMPLEX,
                file: self.current().file,
                span,
                message: "this expression holds more than 64 values at the same time".to_string(),
                help: Some("calculate a part of it first, in a variable of its own".to_string()),
            });
        }
    }

    fn statement(&mut self, statement: &'a Statement) {
        match &statement.kind {
            StatementKind::Assign { to, value } => {
                self.assign(to, value);
                self.check_depth(statement.span);
            }
            StatementKind::Call(call) => {
                self.call(call);
                self.check_depth(statement.span);
            }
            StatementKind::Evaluate(value) => {
                self.evaluate(value);
                self.check_depth(statement.span);
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                let end = self.code.label();
                for (i, (condition, body)) in branches.iter().enumerate() {
                    let next = self.code.label();
                    self.condition(condition, next);
                    self.statements(body);
                    if i + 1 < branches.len() || !otherwise.is_empty() {
                        self.code.jump(end, |to| Op::Jump { to });
                    }
                    self.code.place(next);
                }
                self.statements(otherwise);
                self.code.place(end);
            }
            StatementKind::Case {
                selector,
                branches,
                otherwise,
            } => {
                let end = self.code.label();
                let other = self.code.label();
                let labels: Vec<Label> = branches.iter().map(|_| self.code.label()).collect();
                let mut ranges: Vec<_> = branches
                    .iter()
                    .zip(&labels)
                    .flat_map(|(branch, label)| branch.ranges.iter().map(|r| (r.0, r.1, *label)))
                    .collect();
                ranges.sort_unstable_by_key(|(low, ..)| *low);
                let ranges = ranges.into_iter();
                let ranges = ranges
                    .map(|(low, high, label)| (low as i64, high as i64, label))
                    .collect();
                self.value(selector);
                self.check_depth(selector.span);
                self.code.case(self.is_unsigned(selector.ty), ranges, other);
                for (branch, label) in branches.iter().zip(labels) {
                    self.code.place(label);
                    self.statements(&branch.body);
                    self.code.jump(end, |to| Op::Jump { to });
                }
                self.code.place(other);
                self.statements(otherwise);
                self.code.place(end);
            }
            StatementKind::For {
                variable,
                from,
                to,
                by,
                body,
            } => self.for_loop(statement.span, *variable, [from, to, by], body),
            StatementKind::While { condition, body } => {
                let next = self.code.here();
                let end = self.code.label();
                self.condition(condition, end);
                self.in_loop(Loop { next, end }, body);
                self.code.jump(next, |to| Op::Jump { to });
                self.code.place(end);
            }
            StatementKind::Repeat { body, until } => {
                let start = self.code.here();
                let next = self.code.label();
                let end = self.code.label();
                self.in_loop(Loop { next, end }, body);
                self.code.place(next);
                self.condition(until, start);
                self.code.place(end);
            }
            StatementKind::Exit => match self.loops.last() {
                Some(around) => self.code.jump(around.end, |to| Op::Jump { to }),
                None => self.broken(),
            },
            StatementKind::Continue => match self.loops.last() {
                Some(around) => self.code.jump(around.next, |to| Op::Jump { to }),
                None => self.broken(),
            },
            StatementKind::Return => self.code.op(Op::Ret),
        }
    }

    /// Goes to `other` when the condition is FALSE.
    fn condition(&mut self, condition: &'a Expression, other: Label) {
        self.at(condition.span);
        self.value(condition);
        self.check_depth(condition.span);
        self.code.jump(other, |to| Op::JumpF { to });
    }

    fn in_loop(&mut self, around: Loop, body: &'a [Statement]) {
        self.loops.push(around);
        self.statements(body);
        self.loops.pop();
    }

    /// The limit and step stand in hidden temporary variables, or in the instructions when they
    /// are constant.
    fn for_loop(
        &mut self,
        span: Span,
        variable: u32,
        [from, to, by]: [&'a Expression; 3],
        body: &'a [Statement],
    ) {
        let own = self.variable_spot(variable);
        let ty = self.current().variables[variable as usize].ty;
        let Some(int) = self.int_type(ty) else {
            return self.broken();
        };
        self.value(from);
        let limit = self.loop_part(to);
        let step = self.loop_part(by);
        self.check_depth(from.span);
        for part in [&step, &limit] {
            if let LoopPart::Temp(temp, ty) = part {
                self.store(*temp, *ty);
            }
        }
        self.store(own, ty);

        let next = self.code.label();
        let end = self.code.label();
        let parts = |e: &mut Self| {
            e.at(span);
            e.load(own, ty);
            for part in [&limit, &step] {
                match part {
                    LoopPart::Temp(temp, ty) => e.load(*temp, *ty),
                    LoopPart::Constant(value) => e.push_value(value),
                }
            }
        };
        parts(self);
        self.code.op(Op::LoopTest { ty: int });
        self.code.jump(end, |to| Op::JumpF { to });
        let start = self.code.here();
        self.in_loop(Loop { next, end }, body);
        self.code.place(next);
        parts(self);
        self.code.op(Op::LoopNext { ty: int });
        self.store(own, ty);
        self.code.jump(start, |to| Op::JumpT { to });
        self.code.place(end);
    }

    /// Evaluates a limit or step. Unless it is constant, it is left on the stack.
    fn loop_part(&mut self, value: &'a Expression) -> LoopPart {
        match self.single_constant(value) {
            Some(value) => LoopPart::Constant(value),
            None => {
                self.value(value);
                LoopPart::Temp(self.temp_for(value.ty), value.ty)
            }
        }
    }
}

enum LoopPart {
    Constant(Value),
    Temp(Spot, TypeId),
}

/// Whether the program and its table of variables belong together. The verifier looks at the
/// program alone.
pub fn check_symbols(artifact: &Artifact) -> Result<(), String> {
    let checked = artifact.symbols.check(artifact.program.data_end);
    checked.map_err(|e| e.to_string())?;
    match artifact.alarms.check(&artifact.symbols) {
        true => Ok(()),
        false => Err("the table of alarms is wrong".to_string()),
    }
}
