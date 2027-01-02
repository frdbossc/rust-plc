//! Multi-task proof for Step 1.2 (section 18 of `docs/design/language.md`).
//!
//! Runs a second, threaded checked-tree interpreter where each task runs on its own OS thread and
//! yields before every compiler mark point. In each scan, the VM runs `Machine::scan_with_marks`
//! to report the exact number of marks each task passed, and the coordinator grants each task
//! thread that exact number of marks in `(every, task_index)` order. After every scan, every
//! variable leaf and every output byte must agree bit-for-bit.
//!
//! Also checks that programs whose tasks share nothing produce the exact same final state with
//! every slice (`1`, `2`, `5`, `17`, `100`, `100_000`).

use std::collections::BTreeMap;
use std::sync::{mpsc, Mutex};

use plc_lang::ast::PouKind;
use plc_lang::literal::{Address, AddressSize, Value as LitValue};
use plc_lang::tree::*;
use plc_lang::types::{Start, Type, TypeId};
use plc_lang::{analyze_tasks, compile_tasks, Limits, Severity, TaskSpec};
use plc_vm::memory::{Area, INPUT_BYTES, IO_BYTES, MIN_SCAN_US, OUTPUTS_START, OUTPUT_BYTES};
use plc_vm::{Artifact, Block, Elementary, IoBytes, Machine, TaskState, Value as VmValue};

use crate::blocks;
use crate::generator::Rng;
use crate::interpreter::{link_from_start, LinkPath, LinkRoot, V};
use crate::numbers::{compares, nearest, power, power32, wrap};
use crate::{file, is_same, standard, SCAN_NS};

// ============================================================================
// Threaded multi-task checked-tree interpreter
// ============================================================================

/// Shared mutable state across all task threads: `VAR_GLOBAL`s and every PROGRAM's persistent
/// `VAR` variables.
struct SharedState {
    globals: Vec<V>,
    /// Persistent `VAR` values of every `PouKind::Program`, keyed by `PouId.0 as usize`.
    programs: BTreeMap<usize, Vec<V>>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Root {
    Global(usize),
    Program(usize, usize),
    Local(usize, usize),
    Io(Address),
}

#[derive(Clone, Debug)]
struct PlaceRef {
    root: Root,
    path: Vec<usize>,
    name: String,
    block: Option<usize>,
}

struct Frame {
    pou: usize,
    variables: Vec<V>,
    in_outs: BTreeMap<usize, PlaceRef>,
    this: Option<PlaceRef>,
}

enum Flow {
    Next,
    Exit,
    Continue,
    Return,
}

enum WorkerStop {
    Shutdown,
    Fault(String),
}

type WorkerResult<T> = std::result::Result<T, WorkerStop>;

enum TaskCmd {
    Start {
        inputs: [u8; INPUT_BYTES],
        outputs: [u8; OUTPUT_BYTES],
        now_ns: i128,
        marks: u64,
    },
    Resume {
        marks: u64,
    },
    Shutdown,
}

enum TaskEvent {
    Paused {
        marks_consumed: u64,
    },
    Finished {
        outputs: [u8; OUTPUT_BYTES],
        marks_consumed: u64,
    },
    Fault {
        message: String,
    },
}

fn single_value(value: &LitValue) -> V {
    match value {
        LitValue::Bool(v) => V::Bool(*v),
        LitValue::Int(v) => V::Int(*v),
        LitValue::Real(v) => V::Real(*v),
        LitValue::Lreal(v) => V::Lreal(*v),
        LitValue::Text(v) => V::Text(v.clone()),
    }
}

fn start_value(checked: &Checked, ty: TypeId, start: &Start) -> V {
    let members = |all: Vec<(TypeId, &Start)>| {
        let mut list: Vec<V> = all
            .iter()
            .map(|(ty, start)| start_value(checked, *ty, start))
            .collect();
        if let Start::Members(given) = start {
            for (i, start) in given.iter() {
                list[*i as usize] = start_value(checked, all[*i as usize].0, start);
            }
        }
        V::List(list)
    };
    match (checked.types.get(ty), start) {
        (Type::Interface(_), Start::Link(link)) => V::Link(Some(link_from_start(checked, link))),
        (Type::Interface(_), _) => V::Link(None),
        (_, Start::Value(value)) => single_value(value),
        (Type::Elementary(Elementary::Bool), _) => V::Bool(false),
        (Type::Elementary(Elementary::Real), _) => V::Real(0.0),
        (Type::Elementary(Elementary::Lreal), _) => V::Lreal(0.0),
        (Type::Elementary(_), _) => V::Int(0),
        (Type::Text(_), _) => V::Text(Vec::new()),
        (Type::Enumeration(enumeration), _) => V::Int(enumeration.start.into()),
        (Type::Structure(structure), _) => {
            members(structure.members.iter().map(|m| (m.ty, &m.start)).collect())
        }
        (Type::Block(pou, _), _) => {
            let variables = checked.pous[pou.0 as usize].variables.iter();
            members(variables.map(|v| (v.ty, &v.start)).collect())
        }
        (Type::StandardBlock(block), _) => {
            let all = block.members().iter();
            members(all.map(|m| (TypeId::of(m.ty), &Start::Default)).collect())
        }
        (Type::Array { bounds, element }, _) => {
            let count = bounds
                .iter()
                .map(|(low, high)| (high - low + 1) as usize)
                .product();
            let mut list = Vec::new();
            if let Start::List(given) = start {
                for (times, start) in given.iter() {
                    let value = start_value(checked, *element, start);
                    list.extend((0..*times).map(|_| value.clone()));
                }
            }
            list.resize_with(count, || start_value(checked, *element, &Start::Default));
            V::List(list)
        }
        (Type::Unknown, _) => panic!("type with an error"),
    }
}

fn all_starts(checked: &Checked, variables: &[Variable]) -> Vec<V> {
    variables
        .iter()
        .map(|v| start_value(checked, v.ty, &v.start))
        .collect()
}

fn read_io(inputs: &[u8; INPUT_BYTES], outputs: &[u8; OUTPUT_BYTES], address: &Address) -> u64 {
    let bytes: &[u8] = match address.area {
        Area::Input => inputs,
        Area::Output => outputs,
    };
    let at = address.byte as usize;
    let count = address.size.bytes() as usize;
    bytes[at..at + count]
        .iter()
        .rev()
        .fold(0, |acc, byte| (acc << 8) | u64::from(*byte))
}

fn io_value(
    checked: &Checked,
    inputs: &[u8; INPUT_BYTES],
    outputs: &[u8; OUTPUT_BYTES],
    address: &Address,
    ty: TypeId,
) -> V {
    let bits = read_io(inputs, outputs, address);
    match (address.size, checked.types.elementary(ty)) {
        (AddressSize::Bit, _) => V::Bool((bits >> address.bit) & 1 == 1),
        (_, Some(Elementary::Real)) => V::Real(f32::from_bits(bits as u32)),
        (_, Some(el)) => V::Int(wrap(bits.into(), el)),
        _ => panic!("unsupported address type"),
    }
}

/// Runs a standard block using `plc-vm`'s timer semantics (non-monotonic `now_ns` clamps `dt` to 0
/// and resting timers keep their old `$TIME`).
fn run_standard_block(block: Block, m: &mut [V], now: i128) {
    match block {
        Block::Ton | Block::Tof | Block::Tp => {
            let on = |v: &V| match v {
                V::Bool(b) => *b,
                other => panic!("{other:?} as BOOL"),
            };
            let int = |v: &V| match v {
                V::Int(n) => *n,
                other => panic!("{other:?} as INT"),
            };
            let (input, pt, before) = (on(&m[0]), int(&m[1]).max(0), on(&m[4]));
            let (mut q, mut et) = (on(&m[2]), int(&m[3]).max(0));
            let last = int(&m[5]);
            let passed = (now - last).max(0);
            let keep_time = match block {
                Block::Ton => {
                    et = match (input, before) {
                        (false, _) | (true, false) => 0,
                        (true, true) => (et + passed).min(pt),
                    };
                    q = input && et >= pt;
                    input
                }
                Block::Tof => {
                    if input {
                        (q, et) = (true, 0);
                    } else if q {
                        et = if before { 0 } else { (et + passed).min(pt) };
                        q = et < pt;
                    }
                    input != before || (!input && q)
                }
                _ => {
                    let edge = input && !before;
                    let mut is_free = !q;
                    if q {
                        et = (et + passed).min(pt);
                        q = et < pt;
                        is_free = !q;
                    }
                    if is_free && edge {
                        et = 0;
                        q = pt > 0;
                    } else if is_free && !input {
                        et = 0;
                    }
                    input != before || q
                }
            };
            m[2] = V::Bool(q);
            m[3] = V::Int(et);
            m[4] = V::Bool(input);
            if keep_time {
                m[5] = V::Int(now);
            }
        }
        other => blocks::run(other, m, now),
    }
}

/// One OS thread per task.
struct TaskWorker<'a> {
    checked: &'a Checked,
    shared: &'a Mutex<SharedState>,
    programs: Vec<usize>,
    cmd_rx: mpsc::Receiver<TaskCmd>,
    evt_tx: mpsc::Sender<TaskEvent>,
    frames: Vec<Frame>,
    inputs: [u8; INPUT_BYTES],
    outputs: [u8; OUTPUT_BYTES],
    now: i128,
    permits: u64,
    marks_consumed: u64,
}

impl<'a> TaskWorker<'a> {
    fn run_loop(mut self) {
        while let Ok(cmd) = self.cmd_rx.recv() {
            match cmd {
                TaskCmd::Start {
                    inputs,
                    outputs,
                    now_ns,
                    marks,
                } => {
                    self.inputs = inputs;
                    self.outputs = outputs;
                    self.now = now_ns;
                    self.permits = marks;
                    self.marks_consumed = 0;
                    self.frames.clear();
                    match self.run_programs() {
                        Ok(()) => {
                            let _ = self.evt_tx.send(TaskEvent::Finished {
                                outputs: self.outputs,
                                marks_consumed: self.marks_consumed,
                            });
                        }
                        Err(WorkerStop::Shutdown) => return,
                        Err(WorkerStop::Fault(message)) => {
                            let _ = self.evt_tx.send(TaskEvent::Fault { message });
                        }
                    }
                }
                TaskCmd::Resume { .. } => panic!("Resume received while idle"),
                TaskCmd::Shutdown => return,
            }
        }
    }

    fn run_programs(&mut self) -> WorkerResult<()> {
        let count = self.programs.len();
        for slot in 0..count {
            let pou = self.programs[slot];
            self.run_pou(pou, None, BTreeMap::new(), Vec::new())?;
        }
        Ok(())
    }

    /// Waits on the coordinator gate before executing a marked point (R-16.3.1).
    fn before_mark(&mut self) -> WorkerResult<()> {
        while self.permits == 0 {
            let _ = self.evt_tx.send(TaskEvent::Paused {
                marks_consumed: self.marks_consumed,
            });
            match self.cmd_rx.recv() {
                Ok(TaskCmd::Resume { marks }) => {
                    self.permits = marks;
                    self.marks_consumed = 0;
                }
                Ok(TaskCmd::Shutdown) | Err(_) => return Err(WorkerStop::Shutdown),
                Ok(TaskCmd::Start { .. }) => panic!("Start received while paused"),
            }
        }
        self.permits -= 1;
        self.marks_consumed += 1;
        Ok(())
    }

    fn get(&self, from: &PlaceRef, ty: TypeId) -> V {
        match from.root {
            Root::Io(address) => io_value(self.checked, &self.inputs, &self.outputs, &address, ty),
            Root::Global(i) => {
                let state = self.shared.lock().expect("shared state lock");
                walk_path(&state.globals[i], &from.path).clone()
            }
            Root::Program(pou, i) => {
                let state = self.shared.lock().expect("shared state lock");
                walk_path(&state.programs[&pou][i], &from.path).clone()
            }
            Root::Local(frame, i) => {
                walk_path(&self.frames[frame].variables[i], &from.path).clone()
            }
        }
    }

    fn set(&mut self, to: &PlaceRef, value: V) {
        match to.root {
            Root::Io(address) => {
                let at = address.byte as usize;
                let bits = match (value, address.size) {
                    (V::Bool(on), AddressSize::Bit) => {
                        let rest = self.outputs[at] & !(1 << address.bit);
                        u64::from(rest | (u8::from(on) << address.bit))
                    }
                    (V::Int(v), _) => v as u64,
                    (V::Real(v), _) => v.to_bits().into(),
                    _ => panic!("unsupported IO value"),
                };
                assert_eq!(address.area, Area::Output);
                for i in 0..address.size.bytes() as usize {
                    self.outputs[at + i] = (bits >> (8 * i)) as u8;
                }
            }
            Root::Global(i) => {
                let mut state = self.shared.lock().expect("shared state lock");
                *walk_path_mut(&mut state.globals[i], &to.path) = value;
            }
            Root::Program(pou, i) => {
                let mut state = self.shared.lock().expect("shared state lock");
                let vars = state.programs.get_mut(&pou).expect("program storage");
                *walk_path_mut(&mut vars[i], &to.path) = value;
            }
            Root::Local(frame, i) => {
                *walk_path_mut(&mut self.frames[frame].variables[i], &to.path) = value;
            }
        }
    }

    fn block_of(&self, ty: TypeId) -> Option<usize> {
        match self.checked.types.get(ty) {
            Type::Block(pou, _) => Some(pou.0 as usize),
            _ => None,
        }
    }

    fn part(of: &PlaceRef, position: usize, name: &str, block: Option<usize>) -> PlaceRef {
        let mut path = of.path.clone();
        path.push(position);
        PlaceRef {
            root: of.root,
            path,
            name: format!("{}{name}", of.name),
            block,
        }
    }

    fn variable(&self, i: usize) -> PlaceRef {
        let current = self.frames.len() - 1;
        let frame = &self.frames[current];
        let pou = &self.checked.pous[frame.pou];
        let variable = &pou.variables[i];
        if let Some(address) = variable.at {
            return PlaceRef {
                root: Root::Io(address),
                path: Vec::new(),
                name: variable.name.clone(),
                block: None,
            };
        }
        let block = self.block_of(variable.ty);
        let keeps = matches!(variable.class, Class::Var | Class::Input | Class::Output);
        match (&pou.kind, variable.class) {
            (_, Class::InOut) => frame.in_outs[&i].clone(),
            (PouKind::FunctionBlock, _) if keeps => {
                let this = frame.this.as_ref().expect("FB instance");
                Self::part(this, i, &format!(".{}", variable.name), block)
            }
            (PouKind::Program, Class::Var) => PlaceRef {
                root: Root::Program(frame.pou, i),
                path: Vec::new(),
                name: format!("{}.{}", pou.name, variable.name),
                block,
            },
            _ => PlaceRef {
                root: Root::Local(current, i),
                path: Vec::new(),
                name: String::new(),
                block,
            },
        }
    }

    fn place(&mut self, place: &'a Place) -> WorkerResult<PlaceRef> {
        let types = &self.checked.types;
        let (mut found, mut ty) = match place.base {
            Base::Global(i) => {
                let variable = &self.checked.globals[i as usize];
                let root = variable.at.map_or(Root::Global(i as usize), Root::Io);
                (
                    PlaceRef {
                        root,
                        path: Vec::new(),
                        name: variable.name.clone(),
                        block: self.block_of(variable.ty),
                    },
                    variable.ty,
                )
            }
            Base::Local(i) => {
                let pou = self.frames.last().expect("active frame").pou;
                let ty = self.checked.pous[pou].variables[i as usize].ty;
                (self.variable(i as usize), ty)
            }
            Base::Program(pou, i) => {
                let p = &self.checked.pous[pou.0 as usize];
                let variable = &p.variables[i as usize];
                let root = variable
                    .at
                    .map_or(Root::Program(pou.0 as usize, i as usize), Root::Io);
                (
                    PlaceRef {
                        root,
                        path: Vec::new(),
                        name: format!("{}.{}", p.name, variable.name),
                        block: self.block_of(variable.ty),
                    },
                    variable.ty,
                )
            }
            Base::Io(address) => (
                PlaceRef {
                    root: Root::Io(address),
                    path: Vec::new(),
                    name: String::new(),
                    block: None,
                },
                place.ty,
            ),
            Base::This => panic!("THIS is not supported in compare/tasks until step 2.3"),
        };
        for step in &place.steps {
            match (step, types.get(ty)) {
                (Step::Member(i), of) => {
                    let i = *i as usize;
                    let (member_name, next_ty) = match of {
                        Type::Structure(s) => (s.members[i].name.as_str(), s.members[i].ty),
                        Type::Block(pou, _) => {
                            let v = &self.checked.pous[pou.0 as usize].variables[i];
                            (v.name.as_str(), v.ty)
                        }
                        Type::StandardBlock(block) => {
                            let m = &block.members()[i];
                            (m.name, TypeId::of(m.ty))
                        }
                        _ => panic!("member of non-composite"),
                    };
                    ty = next_ty;
                    found = Self::part(&found, i, &format!(".{member_name}"), self.block_of(ty));
                }
                (Step::Index(indexes), Type::Array { bounds, element }) => {
                    let mut number = 0usize;
                    let mut names = Vec::new();
                    for (index, (low, high)) in indexes.iter().zip(bounds) {
                        let V::Int(value) = self.value(index)? else {
                            panic!("non-integer index");
                        };
                        if !(i128::from(*low)..=i128::from(*high)).contains(&value) {
                            return Err(WorkerStop::Fault(format!(
                                "F0001: index {value} outside {low}..{high}"
                            )));
                        }
                        number = number * (high - low + 1) as usize + (value as i32 - low) as usize;
                        names.push(value.to_string());
                    }
                    ty = *element;
                    found = Self::part(
                        &found,
                        number,
                        &format!("[{}]", names.join(",")),
                        self.block_of(ty),
                    );
                }
                _ => panic!("index on non-array"),
            }
        }
        Ok(found)
    }

    fn read(&mut self, place: &'a Place) -> WorkerResult<V> {
        let from = self.place(place)?;
        let value = self.get(&from, place.ty);
        Ok(match (place.bit, value) {
            (Some(bit), V::Int(v)) => V::Bool((v >> bit) & 1 == 1),
            (_, value) => value,
        })
    }

    fn write(&mut self, place: &'a Place, value: V) -> WorkerResult<()> {
        let to = self.place(place)?;
        let value = match (place.bit, value) {
            (Some(bit), V::Bool(on)) => {
                let V::Int(old) = self.get(&to, place.ty) else {
                    panic!("bit of non-integer");
                };
                V::Int((old & !(1 << bit)) | (i128::from(on) << bit))
            }
            (_, value) => value,
        };
        self.set(&to, value);
        Ok(())
    }

    fn run_pou(
        &mut self,
        pou: usize,
        this: Option<PlaceRef>,
        in_outs: BTreeMap<usize, PlaceRef>,
        inputs: Vec<(usize, V)>,
    ) -> WorkerResult<Vec<V>> {
        let variables = &self.checked.pous[pou].variables;
        let mut values = all_starts(self.checked, variables);
        for (i, value) in inputs {
            values[i] = value;
        }
        self.frames.push(Frame {
            pou,
            variables: values,
            in_outs,
            this,
        });
        self.body(&self.checked.pous[pou].body)?;
        Ok(self.frames.pop().expect("active frame").variables)
    }

    fn body(&mut self, body: &'a [Statement]) -> WorkerResult<Flow> {
        for statement in body {
            // `Repeat` merges its entry mark with `body[0]` (or `until` if `body` is empty).
            if !matches!(statement.kind, StatementKind::Repeat { .. }) {
                self.before_mark()?;
            }
            match self.statement(statement)? {
                Flow::Next => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Next)
    }

    fn is_true(&mut self, condition: &'a Expression) -> WorkerResult<bool> {
        match self.value(condition)? {
            V::Bool(v) => Ok(v),
            other => panic!("{other:?} as BOOL"),
        }
    }

    fn int(&mut self, e: &'a Expression) -> WorkerResult<i128> {
        match self.value(e)? {
            V::Int(v) => Ok(v),
            other => panic!("{other:?} as INT"),
        }
    }

    fn statement(&mut self, statement: &'a Statement) -> WorkerResult<Flow> {
        match &statement.kind {
            StatementKind::Assign { to, value } => {
                let value = self.value(value)?;
                self.write(to, value)?;
            }
            StatementKind::Call(call) => {
                self.call(call)?;
            }
            StatementKind::Evaluate(value) => {
                self.value(value)?;
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for (i, (condition, body)) in branches.iter().enumerate() {
                    if i > 0 {
                        self.before_mark()?;
                    }
                    if self.is_true(condition)? {
                        return self.body(body);
                    }
                }
                return self.body(otherwise);
            }
            StatementKind::Case {
                selector,
                branches,
                otherwise,
            } => {
                let value = self.int(selector)?;
                let fits = |branch: &&CaseBranch| {
                    branch
                        .ranges
                        .iter()
                        .any(|(low, high)| (*low..=*high).contains(&value))
                };
                return match branches.iter().find(fits) {
                    Some(branch) => self.body(&branch.body),
                    None => self.body(otherwise),
                };
            }
            StatementKind::For {
                variable,
                from,
                to,
                by,
                body,
            } => return self.for_loop(*variable, [from, to, by], body),
            StatementKind::While { condition, body } => {
                let mut first = true;
                loop {
                    if !first {
                        self.before_mark()?;
                    }
                    first = false;
                    if !self.is_true(condition)? {
                        break;
                    }
                    match self.body(body)? {
                        Flow::Exit => break,
                        Flow::Return => return Ok(Flow::Return),
                        Flow::Next | Flow::Continue => {}
                    }
                }
            }
            StatementKind::Repeat { body, until } => loop {
                match self.body(body)? {
                    Flow::Exit => break,
                    Flow::Return => return Ok(Flow::Return),
                    Flow::Next | Flow::Continue => {}
                }
                self.before_mark()?;
                if self.is_true(until)? {
                    break;
                }
            },
            StatementKind::Exit => return Ok(Flow::Exit),
            StatementKind::Continue => return Ok(Flow::Continue),
            StatementKind::Return => return Ok(Flow::Return),
        }
        Ok(Flow::Next)
    }

    fn for_loop(
        &mut self,
        variable: u32,
        [from, to, by]: [&'a Expression; 3],
        body: &'a [Statement],
    ) -> WorkerResult<Flow> {
        let mut value = self.int(from)?;
        let limit = self.int(to)?;
        let step = self.int(by)?;
        let ty = self.checked.types.elementary(from.ty).expect("integer");
        let own = self.variable(variable as usize);
        self.set(&own, V::Int(value));
        if step == 0 {
            return Err(WorkerStop::Fault("F0003: FOR step is 0".to_string()));
        }
        while if step > 0 {
            value <= limit
        } else {
            value >= limit
        } {
            if body.is_empty() {
                self.before_mark()?;
            } else {
                match self.body(body)? {
                    Flow::Exit => return Ok(Flow::Next),
                    Flow::Return => return Ok(Flow::Return),
                    Flow::Next | Flow::Continue => {}
                }
            }
            let next = value + step;
            if wrap(next, ty) != next {
                break;
            }
            value = next;
            self.set(&own, V::Int(value));
        }
        Ok(Flow::Next)
    }

    fn call(&mut self, call: &'a Call) -> WorkerResult<Option<V>> {
        let instance = match &call.target {
            Target::Function(_) => None,
            Target::Block(_, place) | Target::Standard(_, place) => {
                Some((self.place(place)?, place.ty))
            }
            Target::VirtualBlock { .. } | Target::SuperBody(_) | Target::Method { .. } => {
                panic!("virtual/method calls are not supported in compare/tasks until step 2.3")
            }
        };
        let mut inputs = Vec::new();
        let mut in_outs = BTreeMap::new();
        for argument in &call.arguments {
            match argument {
                Argument::Input { variable, value } => {
                    inputs.push((*variable as usize, self.value(value)?));
                }
                Argument::InOut { variable, place } => {
                    in_outs.insert(*variable as usize, self.place(place)?);
                }
            }
        }
        let after = match (&call.target, instance) {
            (Target::Function(pou), _) => self.run_pou(pou.0 as usize, None, in_outs, inputs)?,
            (Target::Block(..) | Target::Standard(..), Some((this, ty))) => {
                for (i, value) in inputs {
                    self.set(&Self::part(&this, i, "", None), value);
                }
                if let Target::Block(pou, _) = &call.target {
                    self.run_pou(pou.0 as usize, Some(this.clone()), in_outs, Vec::new())?;
                } else if let Target::Standard(block, _) = &call.target {
                    let V::List(mut members) = self.get(&this, ty) else {
                        panic!("standard block instance");
                    };
                    if let Target::Standard(Block::Alarm, place) = &call.target {
                        let variable = match place.base {
                            Base::Global(i) => &self.checked.globals[i as usize],
                            Base::Local(i) => {
                                &self.checked.pous[self.frames.last().expect("frame").pou].variables
                                    [i as usize]
                            }
                            Base::Program(pou, i) => {
                                &self.checked.pous[pou.0 as usize].variables[i as usize]
                            }
                            Base::Io(_) | Base::This => panic!("alarm at IO"),
                        };
                        let needs_ack = variable.alarm.as_ref().expect("alarm props").needs_ack;
                        blocks::alarm(&mut members, self.now, needs_ack);
                    } else {
                        run_standard_block(*block, &mut members, self.now);
                    }
                    self.set(&this, V::List(members));
                }
                let V::List(values) = self.get(&this, ty) else {
                    panic!("block instance");
                };
                values
            }
            _ => panic!("call without instance"),
        };
        for output in &call.outputs {
            let value = after[output.variable as usize].clone();
            let to = if output.to.bit.is_some() {
                TypeId::BOOL
            } else {
                output.to.ty
            };
            let value = self.convert(value, output.ty, to);
            self.write(&output.to, value)?;
        }
        Ok(after.into_iter().next())
    }

    fn convert(&self, value: V, from: TypeId, to: TypeId) -> V {
        if from == to {
            return value;
        }
        match (value, self.checked.types.get(to)) {
            (V::Int(v), Type::Elementary(Elementary::Real)) => V::Real(v as f32),
            (V::Int(v), Type::Elementary(Elementary::Lreal)) => V::Lreal(v as f64),
            (V::Real(v), Type::Elementary(Elementary::Lreal)) => V::Lreal(v.into()),
            (V::Text(mut text), Type::Text(max)) => {
                text.truncate(usize::from(*max));
                V::Text(text)
            }
            (value, _) => value,
        }
    }

    fn value(&mut self, e: &'a Expression) -> WorkerResult<V> {
        Ok(match &e.kind {
            ExpressionKind::Const(v) => {
                if matches!(self.checked.types.get(e.ty), Type::Interface(_)) {
                    V::Link(None)
                } else {
                    single_value(v)
                }
            }
            ExpressionKind::Load(place) => self.read(place)?,
            ExpressionKind::Link(place) => {
                let target = self.place(place)?;
                let block = target.block.expect("an instance for interface link");
                let root = match target.root {
                    Root::Global(i) => LinkRoot::Global(i),
                    Root::Program(p, i) => LinkRoot::Program(p, i),
                    Root::Local(f, i) => LinkRoot::Local(f, i),
                    Root::Io(_) => panic!("interface link to IO address"),
                };
                V::Link(Some(LinkPath {
                    root,
                    path: target.path,
                    name: target.name,
                    block,
                }))
            }
            ExpressionKind::Cast(inner) => {
                let value = self.value(inner)?;
                let Type::Interface(target) = self.checked.types.get(e.ty) else {
                    panic!("cast to non-interface");
                };
                match value {
                    V::Link(Some(link))
                        if self.checked.is_a(PouId(link.block as u32), target.pou) =>
                    {
                        V::Link(Some(link))
                    }
                    V::Link(_) => V::Link(None),
                    other => panic!("cast of {other:?}"),
                }
            }
            ExpressionKind::Negate(inner) => match self.value(inner)? {
                V::Real(v) => V::Real(-v),
                V::Lreal(v) => V::Lreal(-v),
                V::Int(v) => V::Int(wrap(-v, self.elementary(e.ty))),
                other => panic!("- with {other:?}"),
            },
            ExpressionKind::Not(inner) => match self.value(inner)? {
                V::Bool(v) => V::Bool(!v),
                V::Int(v) => V::Int(wrap(!v, self.elementary(e.ty))),
                other => panic!("NOT with {other:?}"),
            },
            ExpressionKind::Convert(inner) => {
                let value = self.value(inner)?;
                self.convert(value, inner.ty, e.ty)
            }
            ExpressionKind::ConvertTo(inner) => {
                let value = self.value(inner)?;
                let from = self.checked.types.elementary(inner.ty);
                let to = self.checked.types.elementary(e.ty);
                standard::convert(value, from, to)
            }
            ExpressionKind::Call(call) => self.call(call)?.expect("function result"),
            ExpressionKind::Chain { first, rest } => {
                let mut left = self.value(first)?;
                for link in rest {
                    left = self.link(left, link)?;
                }
                left
            }
            ExpressionKind::Standard {
                function,
                arguments,
                evaluate,
            } => {
                let mut values: Vec<Option<V>> = arguments.iter().map(|_| None).collect();
                for i in evaluate {
                    values[*i as usize] = Some(self.value(&arguments[*i as usize])?);
                }
                let values = values.into_iter().map(|v| v.expect("arg")).collect();
                standard::call(
                    *function,
                    values,
                    self.checked.types.elementary(e.ty),
                    self.now,
                )
            }
        })
    }

    fn elementary(&self, ty: TypeId) -> Elementary {
        self.checked.types.elementary(ty).expect("elementary type")
    }

    fn link(&mut self, left: V, link: &'a Link) -> WorkerResult<V> {
        if let (V::Bool(left), Operation::And | Operation::Or) = (&left, link.op) {
            if *left == (link.op == Operation::Or) {
                return Ok(V::Bool(*left));
            }
        }
        let right = self.value(&link.right)?;
        use Operation::*;
        Ok(match (left, link.op, right) {
            (V::Int(_), Divide | Mod, V::Int(0)) => {
                return Err(WorkerStop::Fault("F0002: division by zero".to_string()));
            }
            (V::Bool(a), op, V::Bool(b)) => V::Bool(match op {
                And | Or => b,
                Xor | NotEqual => a != b,
                Equal => a == b,
                _ => panic!("{op:?} with BOOL"),
            }),
            (V::Int(a), Add, V::Int(b)) => V::Int(wrap(a + b, self.elementary(link.ty))),
            (V::Int(a), Subtract, V::Int(b)) => V::Int(wrap(a - b, self.elementary(link.ty))),
            (V::Int(a), Multiply, V::Int(b)) => {
                V::Int(wrap(a.wrapping_mul(b), self.elementary(link.ty)))
            }
            (V::Int(a), Divide, V::Int(b)) => V::Int(wrap(a / b, self.elementary(link.ty))),
            (V::Int(a), Mod, V::Int(b)) => V::Int(a % b),
            (V::Int(a), And, V::Int(b)) => V::Int(a & b),
            (V::Int(a), Or, V::Int(b)) => V::Int(a | b),
            (V::Int(a), Xor, V::Int(b)) => V::Int(a ^ b),
            (V::Int(a), TimeTimesReal, V::Lreal(b)) | (V::Lreal(b), RealTimesTime, V::Int(a)) => {
                V::Int(nearest(a as f64 * b, Elementary::Time))
            }
            (V::Int(a), TimeByReal, V::Lreal(b)) => V::Int(nearest(a as f64 / b, Elementary::Time)),
            (V::Real(a), Power, V::Real(b)) => V::Real(power32(a, b)),
            (V::Lreal(a), Power, V::Lreal(b)) => V::Lreal(power(a, b)),
            (V::Real(a), Add, V::Real(b)) => V::Real(a + b),
            (V::Real(a), Subtract, V::Real(b)) => V::Real(a - b),
            (V::Real(a), Multiply, V::Real(b)) => V::Real(a * b),
            (V::Real(a), Divide, V::Real(b)) => V::Real(a / b),
            (V::Lreal(a), Add, V::Lreal(b)) => V::Lreal(a + b),
            (V::Lreal(a), Subtract, V::Lreal(b)) => V::Lreal(a - b),
            (V::Lreal(a), Multiply, V::Lreal(b)) => V::Lreal(a * b),
            (V::Lreal(a), Divide, V::Lreal(b)) => V::Lreal(a / b),
            (V::Int(a), op, V::Int(b)) => V::Bool(compares(op, Some(a.cmp(&b)))),
            (V::Text(a), op, V::Text(b)) => V::Bool(compares(op, Some(a.cmp(&b)))),
            (V::Real(a), op, V::Real(b)) => V::Bool(compares(op, a.partial_cmp(&b))),
            (V::Lreal(a), op, V::Lreal(b)) => V::Bool(compares(op, a.partial_cmp(&b))),
            (V::Link(a), Equal, V::Link(b)) => V::Bool(a == b),
            (V::Link(a), NotEqual, V::Link(b)) => V::Bool(a != b),
            (a, op, b) => panic!("{a:?} {op:?} {b:?}"),
        })
    }
}

fn walk_path<'v>(mut value: &'v V, path: &[usize]) -> &'v V {
    for &i in path {
        let V::List(list) = value else {
            panic!("path into non-list");
        };
        value = &list[i];
    }
    value
}

fn walk_path_mut<'v>(mut value: &'v mut V, path: &[usize]) -> &'v mut V {
    for &i in path {
        let V::List(list) = value else {
            panic!("path into non-list");
        };
        value = &mut list[i];
    }
    value
}

fn collect_leaves(
    checked: &Checked,
    shared: &SharedState,
    inputs: &[u8; INPUT_BYTES],
    outputs: &[u8; OUTPUT_BYTES],
) -> BTreeMap<String, V> {
    let mut leaves = BTreeMap::new();
    for (i, variable) in checked.globals.iter().enumerate() {
        if variable.class != Class::Var {
            continue;
        }
        let val = match variable.at {
            Some(addr) => io_value(checked, inputs, outputs, &addr, variable.ty),
            None => shared.globals[i].clone(),
        };
        flatten_leaf(
            checked,
            variable.ty,
            val,
            variable.name.clone(),
            &mut leaves,
        );
    }
    for (pou_idx, pou) in checked.pous.iter().enumerate() {
        if pou.kind != PouKind::Program {
            continue;
        }
        let prog_vars = &shared.programs[&pou_idx];
        for (i, variable) in pou.variables.iter().enumerate() {
            if variable.class != Class::Var {
                continue;
            }
            let val = match variable.at {
                Some(addr) => io_value(checked, inputs, outputs, &addr, variable.ty),
                None => prog_vars[i].clone(),
            };
            let name = format!("{}.{}", pou.name, variable.name);
            flatten_leaf(checked, variable.ty, val, name, &mut leaves);
        }
    }
    leaves
}

fn flatten_leaf(
    checked: &Checked,
    ty: TypeId,
    value: V,
    name: String,
    leaves: &mut BTreeMap<String, V>,
) {
    let V::List(list) = value else {
        leaves.insert(name, value);
        return;
    };
    match checked.types.get(ty) {
        Type::Structure(structure) => {
            for (member, value) in structure.members.iter().zip(list) {
                flatten_leaf(
                    checked,
                    member.ty,
                    value,
                    format!("{name}.{}", member.name),
                    leaves,
                );
            }
        }
        Type::Block(pou, _) => {
            let variables = &checked.pous[pou.0 as usize].variables;
            for (variable, value) in variables.iter().zip(list) {
                if matches!(variable.class, Class::Var | Class::Input | Class::Output) {
                    flatten_leaf(
                        checked,
                        variable.ty,
                        value,
                        format!("{name}.{}", variable.name),
                        leaves,
                    );
                }
            }
        }
        Type::StandardBlock(block) => {
            for (member, value) in block.members().iter().zip(list) {
                if !member.flags.hidden {
                    leaves.insert(format!("{name}.{}", member.name), value);
                }
            }
        }
        Type::Array { bounds, element } => {
            for (number, value) in list.into_iter().enumerate() {
                let mut rest = number;
                let mut names = Vec::new();
                for (low, high) in bounds.iter().rev() {
                    let count = (high - low + 1) as usize;
                    names.insert(0, (low + (rest % count) as i32).to_string());
                    rest /= count;
                }
                flatten_leaf(
                    checked,
                    *element,
                    value,
                    format!("{name}[{}]", names.join(",")),
                    leaves,
                );
            }
        }
        _ => panic!("list for non-composite type"),
    }
}

fn merge_outputs(
    dst: &mut [u8; OUTPUT_BYTES],
    src: &[u8; OUTPUT_BYTES],
    written: &[u8; OUTPUT_BYTES],
) {
    for ((out, &val), &mask) in dst.iter_mut().zip(src).zip(written) {
        *out = (*out & !mask) | (val & mask);
    }
}

/// Statistics observed during a multi-task comparison run.
#[derive(Default, Debug)]
struct RunStats {
    paused_slices: u64,
    completed_runs: u64,
    max_longest_scans: u32,
}

struct TaskHandle {
    cmd_tx: mpsc::Sender<TaskCmd>,
    evt_rx: mpsc::Receiver<TaskEvent>,
    open: bool,
    ends: u64,
    pending_start: Option<([u8; INPUT_BYTES], [u8; OUTPUT_BYTES], i128)>,
}

/// Compiles ST source with `tasks` and `limits`, returning the decoded artifact and diagnostics.
fn compile_multi_task(
    text: &str,
    tasks: &[TaskSpec],
    limits: &Limits,
) -> Result<(Artifact, Vec<plc_lang::Diagnostic>), String> {
    let files = [file(text)];
    let output = compile_tasks(&files, limits, tasks);
    let errors: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|d| d.severity() == Severity::Error)
        .collect();
    let Some(artifact) = output.artifact.filter(|_| errors.is_empty()) else {
        let lines: Vec<_> = errors
            .iter()
            .map(|e| {
                let line = text.lines().nth(e.line as usize - 1).unwrap_or("");
                format!(
                    "{} {}:{} {}\n    {line}",
                    e.code, e.line, e.column, e.message
                )
            })
            .collect();
        return Err(format!("compile failed:\n{}\n\n{text}", lines.join("\n")));
    };
    let decoded = Artifact::decode(&artifact.encode()).map_err(|e| e.to_string())?;
    Ok((decoded, output.diagnostics))
}

/// Runs `scans` scans of `artifact` on both the VM and the threaded multi-task interpreter,
/// asserting bit-for-bit agreement on every variable leaf and output byte after every scan.
fn compare_multi_task(
    text: &str,
    tasks: &[TaskSpec],
    artifact: &Artifact,
    scan_inputs: &[[u8; INPUT_BYTES]],
    dt_ns: u64,
) -> Result<RunStats, String> {
    let files = [file(text)];
    let analysis = analyze_tasks(&files, tasks);
    let checked = &analysis.checked;

    let mut prog_by_name: BTreeMap<String, usize> = BTreeMap::new();
    let mut prog_vars: BTreeMap<usize, Vec<V>> = BTreeMap::new();
    for (idx, pou) in checked.pous.iter().enumerate() {
        if pou.kind == PouKind::Program {
            prog_by_name.insert(pou.name.to_ascii_lowercase(), idx);
            prog_vars.insert(idx, all_starts(checked, &pou.variables));
        }
    }
    let shared = Mutex::new(SharedState {
        globals: all_starts(checked, &checked.globals),
        programs: prog_vars,
    });

    let mut order: Vec<usize> = (0..artifact.program.tasks.len()).collect();
    order.sort_by_key(|&i| (artifact.program.tasks[i].every, i));

    let mut stats = RunStats::default();

    std::thread::scope(|scope| -> Result<(), String> {
        let mut handles = Vec::with_capacity(tasks.len());
        for spec in tasks {
            let programs: Vec<usize> = spec
                .programs
                .iter()
                .map(|name| prog_by_name[&name.to_ascii_lowercase()])
                .collect();
            let (cmd_tx, cmd_rx) = mpsc::channel();
            let (evt_tx, evt_rx) = mpsc::channel();
            let worker = TaskWorker {
                checked,
                shared: &shared,
                programs,
                cmd_rx,
                evt_tx,
                frames: Vec::new(),
                inputs: [0; INPUT_BYTES],
                outputs: [0; OUTPUT_BYTES],
                now: 0,
                permits: 0,
                marks_consumed: 0,
            };
            scope.spawn(move || worker.run_loop());
            handles.push(TaskHandle {
                cmd_tx,
                evt_rx,
                open: false,
                ends: 0,
                pending_start: None,
            });
        }

        let mut machine = Machine::new(artifact.program.clone());
        let mut vm_io = IoBytes::default();
        let mut interp_outputs = [0u8; OUTPUT_BYTES];
        let mut now_ns: i128 = 0;
        let mut started = false;
        let mut tick: u64 = 0;
        let mut marks_passed = vec![0u64; tasks.len()];

        let result: Result<(), String> = (|| {
            for (scan_idx, &inputs) in scan_inputs.iter().enumerate() {
                vm_io.inputs = inputs;
                if let Err(fault) = machine.scan_with_marks(dt_ns, &mut vm_io, &mut marks_passed) {
                    let msg = fault.message(&artifact.program, &artifact.symbols, &artifact.lines);
                    return Err(format!("scan {scan_idx}: VM fault: {msg}"));
                }
                let vm_states: Vec<TaskState> = machine.tasks().to_vec();

                if started {
                    now_ns += i128::from(dt_ns);
                }
                started = true;
                let scan_tick = tick;
                tick = tick.wrapping_add(1);

                for (out, &written) in interp_outputs.iter_mut().zip(&artifact.program.written) {
                    *out &= written;
                }

                for &idx in &order {
                    let every = artifact.program.tasks[idx].every;
                    let is_due = scan_tick.is_multiple_of(u64::from(every));
                    let handle = &mut handles[idx];

                    if is_due && !handle.open {
                        handle.open = true;
                        handle.pending_start = Some((inputs, interp_outputs, now_ns));
                    }

                    if !handle.open {
                        if marks_passed[idx] != 0 {
                            return Err(format!(
                                "scan {scan_idx}, task {idx}: closed in interpreter but VM passed {} marks",
                                marks_passed[idx]
                            ));
                        }
                        continue;
                    }

                    let marks = marks_passed[idx];
                    let vm_finished = vm_states[idx].ends > handle.ends;

                    // Zero marks executed and still open: either slice budget was 0 or the VM
                    // paused after invisible VAR_TEMP init right before the first statement mark.
                    if marks == 0 && !vm_finished {
                        continue;
                    }

                    let cmd =
                        if let Some((snap_in, snap_out, snap_now)) = handle.pending_start.take() {
                            TaskCmd::Start {
                                inputs: snap_in,
                                outputs: snap_out,
                                now_ns: snap_now,
                                marks,
                            }
                        } else {
                            TaskCmd::Resume { marks }
                        };
                    handle
                        .cmd_tx
                        .send(cmd)
                        .map_err(|_| format!("scan {scan_idx}, task {idx}: worker exited"))?;

                    match handle
                        .evt_rx
                        .recv()
                        .map_err(|_| format!("scan {scan_idx}, task {idx}: worker hung up"))?
                    {
                        TaskEvent::Paused { marks_consumed } => {
                            if marks_consumed != marks {
                                return Err(format!(
                                    "scan {scan_idx}, task {idx}: paused after {marks_consumed} marks, VM passed {marks}"
                                ));
                            }
                            if vm_finished {
                                return Err(format!(
                                    "scan {scan_idx}, task {idx}: paused in interpreter but finished in VM (marks={marks})"
                                ));
                            }
                            stats.paused_slices += 1;
                        }
                        TaskEvent::Finished {
                            outputs,
                            marks_consumed,
                        } => {
                            if marks_consumed != marks {
                                return Err(format!(
                                    "scan {scan_idx}, task {idx}: finished after {marks_consumed} marks, VM passed {marks}"
                                ));
                            }
                            if !vm_finished {
                                return Err(format!(
                                    "scan {scan_idx}, task {idx}: finished in interpreter but stayed open in VM (marks={marks})"
                                ));
                            }
                            merge_outputs(
                                &mut interp_outputs,
                                &outputs,
                                &artifact.program.tasks[idx].written,
                            );
                            handle.open = false;
                            handle.ends += 1;
                            stats.completed_runs += 1;
                        }
                        TaskEvent::Fault { message } => {
                            return Err(format!(
                                "scan {scan_idx}, task {idx}: interpreter fault: {message}"
                            ));
                        }
                    }
                }

                // Compare every variable leaf and output byte against the VM.
                let mut vm_data = machine.data().to_vec();
                vm_data[..INPUT_BYTES].copy_from_slice(&vm_io.inputs);
                vm_data[OUTPUTS_START as usize..IO_BYTES].copy_from_slice(&vm_io.outputs);

                let interp_leaves = {
                    let state = shared.lock().expect("shared state lock");
                    collect_leaves(checked, &state, &inputs, &interp_outputs)
                };

                let mut diffs = Vec::new();
                let mut count = 0usize;
                for (path, leaf) in artifact.symbols.leaves("") {
                    let vm_val = artifact
                        .symbols
                        .read(&leaf, &vm_data)
                        .expect("readable leaf");
                    match interp_leaves.get(&path) {
                        Some(expected) if is_same(expected, &vm_val) => {}
                        expected => diffs.push(format!(
                            "scan {scan_idx}: {path}: interp={expected:?}, vm={vm_val:?}"
                        )),
                    }
                    count += 1;
                }
                if count != interp_leaves.len() {
                    diffs.push(format!(
                        "scan {scan_idx}: VM has {count} leaves, interpreter has {}",
                        interp_leaves.len()
                    ));
                }
                if interp_outputs != vm_io.outputs {
                    diffs.push(format!(
                        "scan {scan_idx}: outputs differ: interp={interp_outputs:?}, vm={:?}",
                        vm_io.outputs
                    ));
                }
                if !diffs.is_empty() {
                    let shown = &diffs[..diffs.len().min(12)];
                    return Err(shown.join("\n"));
                }
            }

            for state in machine.tasks() {
                stats.max_longest_scans = stats.max_longest_scans.max(state.longest_scans);
            }
            Ok(())
        })();

        for handle in handles {
            let _ = handle.cmd_tx.send(TaskCmd::Shutdown);
        }
        result
    })?;

    Ok(stats)
}

fn gen_scan_inputs(rng: &mut Rng, scans: usize) -> Vec<[u8; INPUT_BYTES]> {
    let mut result = Vec::with_capacity(scans);
    let mut inputs = [0u8; INPUT_BYTES];
    for _ in 0..scans {
        for byte in (0..8).chain(64..96) {
            if rng.below(3) == 0 {
                inputs[byte] = rng.next() as u8;
            }
        }
        result.push(inputs);
    }
    result
}

// ============================================================================
// Random multi-task ST program generators
// ============================================================================

struct GeneratedMultiTask {
    text: String,
    tasks: Vec<TaskSpec>,
}

/// Generates a random multi-task program with shared mutable `VAR_GLOBAL`s (scalars, structs,
/// arrays, strings), shared `FUNCTION`s, private `FUNCTION_BLOCK` + `TON` instances, cross-PROGRAM
/// reads, `FOR`/`WHILE`/`REPEAT`/`IF`/`ELSIF`/`CASE`, `%I` reads, disjoint `%Q` writes, and
/// `TIME()`.
fn generate_shared_program(rng: &mut Rng) -> GeneratedMultiTask {
    let num_tasks = 2 + rng.below(3); // 2..=4 tasks
    let mut task_specs = Vec::with_capacity(num_tasks);
    let mut all_programs: Vec<(usize, String)> = Vec::new();

    // Ensure at least one slow task, and usually a mix of fast and multiple slow tasks.
    let num_fast = rng.below(2).min(num_tasks - 1); // 0 or 1 fast task
    let mut prog_counter = 0usize;
    for t in 0..num_tasks {
        let every_scans = if t < num_fast {
            1
        } else {
            2 + rng.below(6) as u32 // 2..=7
        };
        let prog_count = 1 + rng.below(2); // 1..=2 PROGRAMs per task
        let mut progs = Vec::with_capacity(prog_count);
        for _ in 0..prog_count {
            let name = format!("Prog{prog_counter}");
            prog_counter += 1;
            all_programs.push((t, name.clone()));
            progs.push(name);
        }
        task_specs.push(TaskSpec {
            name: format!("Task{t}"),
            every_scans,
            programs: progs,
        });
    }

    let mut out = String::new();
    out.push_str(
        "TYPE\n\
         \x20   Rec : STRUCT\n\
         \x20       a : INT := 3;\n\
         \x20       b : DINT := 10;\n\
         \x20       ok : BOOL := FALSE;\n\
         \x20   END_STRUCT;\n\
         END_TYPE\n\n",
    );

    // Shared globals: scalars, structs, arrays, strings.
    out.push_str(
        "VAR_GLOBAL\n\
         \x20   g_i0 : INT := 1;\n\
         \x20   g_i1 : INT := -5;\n\
         \x20   g_d0 : DINT := 100;\n\
         \x20   g_b0 : BOOL := FALSE;\n\
         \x20   g_w0 : WORD := 16#00A5;\n\
         \x20   g_r0 : REAL := 1.25;\n\
         \x20   g_t0 : TIME := T#5ms;\n\
         \x20   g_rec : Rec;\n\
         \x20   g_arr : ARRAY[0..3] OF INT := [2, 4, 6, 8];\n\
         \x20   g_recs : ARRAY[1..2] OF Rec;\n\
         \x20   g_str : STRING[16] := 'init';\n\
         END_VAR\n\n",
    );

    // Shared FUNCTIONs called by multiple tasks (tests per-task frames + mid-function pause).
    out.push_str(
        "FUNCTION MixStep : INT\n\
         VAR_INPUT\n\
         \x20   x : INT;\n\
         \x20   k : INT;\n\
         END_VAR\n\
         VAR_IN_OUT\n\
         \x20   acc : DINT;\n\
         END_VAR\n\
         VAR_TEMP\n\
         \x20   i : INT;\n\
         \x20   lim : INT;\n\
         \x20   sum : INT := 0;\n\
         END_VAR\n\
         \x20   lim := LIMIT(1, k, 3);\n\
         \x20   FOR i := 1 TO lim DO\n\
         \x20       IF (i MOD 2) = 0 THEN\n\
         \x20           sum := sum + x + i;\n\
         \x20       ELSIF x > 0 THEN\n\
         \x20           sum := sum + 2;\n\
         \x20       ELSE\n\
         \x20           sum := sum - 1;\n\
         \x20       END_IF;\n\
         \x20       acc := acc + INT_TO_DINT(sum);\n\
         \x20   END_FOR;\n\
         \x20   MixStep := sum + g_i0;\n\
         END_FUNCTION\n\n",
    );

    out.push_str(
        "FUNCTION TouchRec : INT\n\
         VAR_INPUT\n\
         \x20   delta : INT;\n\
         END_VAR\n\
         VAR_IN_OUT\n\
         \x20   r : Rec;\n\
         END_VAR\n\
         VAR_TEMP\n\
         \x20   n : INT := 0;\n\
         END_VAR\n\
         \x20   REPEAT\n\
         \x20       n := n + 1;\n\
         \x20       r.a := r.a + delta;\n\
         \x20   UNTIL n >= 2\n\
         \x20   END_REPEAT;\n\
         \x20   r.b := r.b + INT_TO_DINT(r.a);\n\
         \x20   r.ok := r.a > 0;\n\
         \x20   TouchRec := r.a;\n\
         END_FUNCTION\n\n",
    );

    // Private FB type (each PROGRAM gets its own instance, respecting R-16.3.4).
    out.push_str(
        "FUNCTION_BLOCK FilterBlock\n\
         VAR_INPUT\n\
         \x20   in_val : INT;\n\
         \x20   en : BOOL;\n\
         END_VAR\n\
         VAR_OUTPUT\n\
         \x20   out_val : INT;\n\
         END_VAR\n\
         VAR\n\
         \x20   prev : INT := 0;\n\
         \x20   runs : DINT := 0;\n\
         END_VAR\n\
         \x20   runs := runs + 1;\n\
         \x20   IF en THEN\n\
         \x20       out_val := (prev + in_val) / 2;\n\
         \x20       prev := in_val;\n\
         \x20   ELSE\n\
         \x20       out_val := prev;\n\
         \x20   END_IF;\n\
         END_FUNCTION_BLOCK\n\n",
    );

    // Emit each PROGRAM.
    for (p_idx, (task_idx, prog_name)) in all_programs.iter().enumerate() {
        let q_byte = *task_idx; // disjoint %QX{t}.*, %QB{t}
        let q_word_a = 64 + 4 * task_idx; // disjoint %QW64, 68, 72, 76
        let q_word_b = 66 + 4 * task_idx; // disjoint %QW66, 70, 74, 78
        let i_byte = p_idx % 8;
        let i_word = 64 + 2 * (p_idx % 8);
        let other_prog = &all_programs[(p_idx + 1) % all_programs.len()].1;

        out.push_str(&format!(
            "PROGRAM {prog_name}\n\
             VAR\n\
             \x20   local_i : INT := {init_i};\n\
             \x20   local_d : DINT := 0;\n\
             \x20   local_b : BOOL := FALSE;\n\
             \x20   local_w : WORD := 0;\n\
             \x20   local_t : TIME := T#0ms;\n\
             \x20   local_rec : Rec;\n\
             \x20   local_arr : ARRAY[0..3] OF INT;\n\
             \x20   tmr : TON;\n\
             \x20   flt : FilterBlock;\n\
             \x20   in_bit AT %IX{i_byte}.{p_bit} : BOOL;\n\
             END_VAR\n\
             VAR_TEMP\n\
             \x20   ti : INT := 0;\n\
             \x20   idx : INT := 0;\n\
             \x20   cnt : INT := 0;\n\
             END_VAR\n",
            init_i = (p_idx as i32) + 1,
            p_bit = p_idx % 8,
        ));

        let stmt_count = 4 + rng.below(5); // 4..=8 statements per PROGRAM
        for s in 0..stmt_count {
            let kind = if s == 0 {
                rng.below(3) // keep early statements varied
            } else {
                rng.below(13)
            };
            let stmt = match kind {
                0 => {
                    // Shared global scalar update + %I read + cross-PROGRAM read.
                    format!(
                        "    g_i0 := g_i0 + BYTE_TO_INT(%IB{i_byte}) + {other_prog}.local_i;\n\
                         \x20   local_i := g_i0 - g_i1;\n"
                    )
                }
                1 => {
                    // Shared FUNCTION call with VAR_IN_OUT on global DINT.
                    let k = 1 + rng.below(3);
                    format!(
                        "    local_i := MixStep(x := local_i, k := {k}, acc := g_d0);\n\
                         \x20   g_i1 := local_i + 1;\n"
                    )
                }
                2 => {
                    // Shared FUNCTION call with VAR_IN_OUT on shared struct or local struct.
                    if rng.below(2) == 0 {
                        "    local_i := TouchRec(delta := 2, r := g_rec);\n".to_string()
                    } else {
                        "    local_i := TouchRec(delta := 1, r := local_rec);\n\
                         \x20   g_rec := local_rec;\n"
                            .to_string()
                    }
                }
                3 => {
                    // FOR loop with variable/constant bounds, CONTINUE/EXIT, array write.
                    let reverse = rng.below(2) == 0;
                    if reverse {
                        "    FOR ti := 3 TO 0 BY -1 DO\n\
                         \x20       IF ti = 2 THEN\n\
                         \x20           CONTINUE;\n\
                         \x20       END_IF;\n\
                         \x20       g_arr[ti] := g_arr[ti] + ti + 1;\n\
                         \x20       local_arr[ti] := g_arr[ti];\n\
                         \x20   END_FOR;\n"
                            .to_string()
                    } else {
                        "    FOR ti := 0 TO 3 DO\n\
                         \x20       g_arr[ti] := local_i + ti;\n\
                         \x20       IF ti = 2 AND g_b0 THEN\n\
                         \x20           EXIT;\n\
                         \x20       END_IF;\n\
                         \x20   END_FOR;\n"
                            .to_string()
                    }
                }
                4 => {
                    // WHILE loop touching globals and structs.
                    let max_iter = 1 + rng.below(3);
                    format!(
                        "    cnt := 0;\n\
                         \x20   WHILE cnt < {max_iter} DO\n\
                         \x20       g_d0 := g_d0 + INT_TO_DINT(cnt + 1);\n\
                         \x20       g_recs[1].a := g_recs[1].a + 1;\n\
                         \x20       cnt := cnt + 1;\n\
                         \x20   END_WHILE;\n"
                    )
                }
                5 => {
                    // REPEAT loop (occasionally with nested IF).
                    let max_iter = 1 + rng.below(3);
                    format!(
                        "    cnt := 0;\n\
                         \x20   REPEAT\n\
                         \x20       cnt := cnt + 1;\n\
                         \x20       local_d := local_d + INT_TO_DINT(cnt);\n\
                         \x20   UNTIL cnt >= {max_iter}\n\
                         \x20   END_REPEAT;\n"
                    )
                }
                6 => {
                    // IF / ELSIF / ELSE using %I, cross-PROGRAM read, and globals.
                    format!(
                        "    IF in_bit AND (g_i0 > 0) THEN\n\
                         \x20       g_b0 := NOT g_b0;\n\
                         \x20       g_r0 := g_r0 + 0.5;\n\
                         \x20   ELSIF {other_prog}.local_b THEN\n\
                         \x20       g_w0 := g_w0 XOR 16#000F;\n\
                         \x20   ELSIF WORD_TO_INT(%IW{i_word}) > 100 THEN\n\
                         \x20       g_rec.ok := TRUE;\n\
                         \x20   ELSE\n\
                         \x20       g_i1 := g_i1 - 1;\n\
                         \x20   END_IF;\n"
                    )
                }
                7 => {
                    // CASE with ranges and ELSE.
                    "    idx := ABS(g_i0) MOD 5;\n\
                     \x20   CASE idx OF\n\
                     \x20       0..1:\n\
                     \x20           local_w := g_w0 OR 16#0003;\n\
                     \x20           local_w.0 := TRUE;\n\
                     \x20       2, 3:\n\
                     \x20           local_w := g_w0 AND 16#00FF;\n\
                     \x20       ELSE\n\
                     \x20           local_w := 16#0055;\n\
                     \x20   END_CASE;\n\
                     \x20   g_w0 := local_w;\n"
                        .to_string()
                }
                8 => {
                    // TIME() and TON timer (verifies frozen task.now_ns).
                    format!(
                        "    local_t := TIME();\n\
                         \x20   g_t0 := local_t;\n\
                         \x20   tmr(IN := NOT tmr.Q, PT := T#10ms);\n\
                         \x20   local_b := tmr.Q;\n\
                         \x20   %QX{q_byte}.0 := tmr.Q;\n"
                    )
                }
                9 => {
                    // Disjoint %Q writes (digital + analog) and readback.
                    let other_q = (task_idx + 1) % num_tasks;
                    format!(
                        "    %QX{q_byte}.1 := in_bit XOR g_b0;\n\
                         \x20   %QX{q_byte}.2 := %QX{other_q}.0;\n\
                         \x20   %QW{q_word_a} := INT_TO_WORD(local_i + g_i0);\n\
                         \x20   %QW{q_word_b} := %IW{i_word};\n\
                         \x20   local_b := %QX{q_byte}.1;\n"
                    )
                }
                10 => {
                    // Private FB call + string update.
                    "    flt(in_val := local_i + g_i0, en := NOT local_b, out_val => local_i);\n\
                     \x20   g_str := CONCAT('v', INT_TO_STRING(ABS(local_i) MOD 99));\n"
                        .to_string()
                }
                11 => {
                    // Clamped variable array indexing + struct array element copy.
                    "    idx := LIMIT(0, ABS(g_i1) MOD 4, 3);\n\
                     \x20   g_arr[idx] := g_arr[idx] + 3;\n\
                     \x20   g_recs[2] := g_recs[1];\n"
                        .to_string()
                }
                _ => {
                    // Cross-PROGRAM struct/array read + encoder %ID read.
                    format!(
                        "    local_d := DWORD_TO_DINT(%ID80) + {other_prog}.local_d + {other_prog}.local_rec.b;\n\
                         \x20   %QX{q_byte}.3 := local_d > 0;\n"
                    )
                }
            };
            out.push_str(&stmt);
        }

        out.push_str("END_PROGRAM\n\n");
    }

    GeneratedMultiTask {
        text: out,
        tasks: task_specs,
    }
}

/// Generates a random multi-task program whose tasks share NO mutable state:
/// - No mutable `VAR_GLOBAL`s (only `VAR_GLOBAL CONSTANT`s)
/// - No cross-task PROGRAM reads or cross-task `%Q` reads
/// - Disjoint `%Q` writes per task
/// - Shared pure `FUNCTION`s with locals/temps/`VAR_IN_OUT`
/// - `every_scans` wide enough that even `steps_per_slice = 1` finishes every run with
///   `left_out == 0`!
fn generate_disjoint_program(rng: &mut Rng) -> GeneratedMultiTask {
    let num_tasks = 2 + rng.below(3); // 2..=4 tasks
    let mut task_specs = Vec::with_capacity(num_tasks);
    let mut task_progs: Vec<Vec<String>> = Vec::with_capacity(num_tasks);

    // Wide periods for slow tasks so even at steps_per_slice = 1 with up to 4 slow tasks sharing
    // the slice, every task finishes well before its next due scan (left_out == 0).
    // With `scans = 690`: 300 starts at 0, 300, 600 (tail 90, alone); 350 at 0, 350 (tail 340);
    // 400 at 0, 400 (tail 290); 450 at 0, 450 (tail 240).
    let slow_periods: [u32; 4] = [300, 350, 400, 450];
    let mut prog_counter = 0usize;
    let has_fast = rng.below(2) == 0;
    let mut slow_idx = 0usize;

    for t in 0..num_tasks {
        let every_scans = if t == 0 && has_fast {
            1
        } else {
            let p = slow_periods[slow_idx];
            slow_idx += 1;
            p
        };
        let prog_count = 1 + rng.below(2);
        let mut progs = Vec::with_capacity(prog_count);
        for _ in 0..prog_count {
            progs.push(format!("Unit{prog_counter}"));
            prog_counter += 1;
        }
        task_progs.push(progs.clone());
        task_specs.push(TaskSpec {
            name: format!("Worker{t}"),
            every_scans,
            programs: progs,
        });
    }

    let mut out = String::new();
    out.push_str(
        "TYPE\n\
         \x20   State : STRUCT\n\
         \x20       x : INT := 1;\n\
         \x20       y : DINT := 0;\n\
         \x20       flag : BOOL := FALSE;\n\
         \x20   END_STRUCT;\n\
         END_TYPE\n\n\
         VAR_GLOBAL CONSTANT\n\
         \x20   K_BIAS : INT := 7;\n\
         \x20   K_MAX : INT := 3;\n\
         END_VAR\n\n",
    );

    // Pure shared FUNCTIONs: touch only parameters, VAR_IN_OUT, VAR_TEMP, and constants.
    out.push_str(
        "FUNCTION PureFold : INT\n\
         VAR_INPUT\n\
         \x20   seed : INT;\n\
         \x20   rounds : INT;\n\
         END_VAR\n\
         VAR_IN_OUT\n\
         \x20   st : State;\n\
         END_VAR\n\
         VAR_TEMP\n\
         \x20   i : INT;\n\
         \x20   n : INT;\n\
         \x20   acc : INT := 0;\n\
         END_VAR\n\
         \x20   n := LIMIT(1, rounds, K_MAX);\n\
         \x20   FOR i := 1 TO n DO\n\
         \x20       acc := acc + seed + i;\n\
         \x20       st.y := st.y + INT_TO_DINT(acc);\n\
         \x20   END_FOR;\n\
         \x20   st.x := st.x + acc + K_BIAS;\n\
         \x20   st.flag := (st.x MOD 2) = 0;\n\
         \x20   PureFold := st.x;\n\
         END_FUNCTION\n\n\
         FUNCTION PureWave : DINT\n\
         VAR_INPUT\n\
         \x20   a : INT;\n\
         \x20   b : INT;\n\
         END_VAR\n\
         VAR_TEMP\n\
         \x20   k : INT := 0;\n\
         \x20   res : DINT := 0;\n\
         END_VAR\n\
         \x20   WHILE k < 2 DO\n\
         \x20       IF a > b THEN\n\
         \x20           res := res + INT_TO_DINT(a - b + k);\n\
         \x20       ELSIF a = b THEN\n\
         \x20           res := res + INT_TO_DINT(K_BIAS);\n\
         \x20       ELSE\n\
         \x20           res := res + INT_TO_DINT(b - a);\n\
         \x20       END_IF;\n\
         \x20       k := k + 1;\n\
         \x20   END_WHILE;\n\
         \x20   PureWave := res;\n\
         END_FUNCTION\n\n",
    );

    out.push_str(
        "FUNCTION_BLOCK Integrator\n\
         VAR_INPUT\n\
         \x20   delta : INT;\n\
         END_VAR\n\
         VAR_OUTPUT\n\
         \x20   total : DINT;\n\
         END_VAR\n\
         VAR\n\
         \x20   sum : DINT := 0;\n\
         END_VAR\n\
         \x20   sum := sum + INT_TO_DINT(delta);\n\
         \x20   total := sum;\n\
         END_FUNCTION_BLOCK\n\n",
    );

    for (t, progs) in task_progs.iter().enumerate() {
        let q_byte = t;
        let q_word_a = 64 + 4 * t;
        let q_word_b = 66 + 4 * t;

        for (slot, prog_name) in progs.iter().enumerate() {
            let i_byte = (t * 2 + slot) % 8;
            let i_word = 64 + 2 * ((t * 2 + slot) % 8);
            let prev_in_same_task = (slot > 0).then(|| progs[slot - 1].as_str());

            out.push_str(&format!(
                "PROGRAM {prog_name}\n\
                 VAR\n\
                 \x20   v_i : INT := {init};\n\
                 \x20   v_d : DINT := 0;\n\
                 \x20   v_b : BOOL := FALSE;\n\
                 \x20   v_t : TIME := T#0ms;\n\
                 \x20   st : State;\n\
                 \x20   buf : ARRAY[0..2] OF INT := [1, 2, 3];\n\
                 \x20   txt : STRING[12] := 'ok';\n\
                 \x20   tmr : TON;\n\
                 \x20   integ : Integrator;\n\
                 END_VAR\n\
                 VAR_TEMP\n\
                 \x20   k : INT := 0;\n\
                 \x20   idx : INT := 0;\n\
                 END_VAR\n",
                init = (t * 3 + slot + 1) as i32,
            ));

            // Keep body compact (~10-20 marks per task total) so slice = 1 always finishes well
            // inside `every_scans` (70..100).
            let stmt_count = 3 + rng.below(2); // 3..=4 statements per PROGRAM
            for _ in 0..stmt_count {
                let kind = rng.below(8);
                let stmt = match kind {
                    0 => {
                        let rounds = 1 + rng.below(2);
                        format!(
                            "    v_i := PureFold(seed := BYTE_TO_INT(%IB{i_byte}), rounds := {rounds}, st := st);\n"
                        )
                    }
                    1 => {
                        format!(
                            "    v_d := v_d + PureWave(a := v_i, b := WORD_TO_INT(%IW{i_word}) MOD 50);\n"
                        )
                    }
                    2 => {
                        format!(
                            "    FOR k := 0 TO 2 DO\n\
                             \x20       buf[k] := buf[k] + k + 1;\n\
                             \x20   END_FOR;\n\
                             \x20   %QW{q_word_a} := INT_TO_WORD(buf[0] + buf[2]);\n"
                        )
                    }
                    3 => {
                        let q_bit = slot % 4;
                        format!(
                            "    v_t := TIME();\n\
                             \x20   tmr(IN := %IX{i_byte}.{q_bit} OR NOT tmr.Q, PT := T#15ms);\n\
                             \x20   v_b := tmr.Q;\n\
                             \x20   %QX{q_byte}.{q_bit} := tmr.Q;\n"
                        )
                    }
                    4 => {
                        let q_bit = 4 + (slot % 4);
                        format!(
                            "    integ(delta := v_i MOD 17, total => v_d);\n\
                             \x20   %QX{q_byte}.{q_bit} := (v_d MOD 2) = 0;\n\
                             \x20   %QW{q_word_b} := DINT_TO_WORD(v_d);\n"
                        )
                    }
                    5 => "    idx := ABS(v_i) MOD 3;\n\
                         \x20   CASE idx OF\n\
                         \x20       0: v_i := v_i + 2;\n\
                         \x20       1: v_i := v_i - 1;\n\
                         \x20       ELSE v_i := v_i + K_BIAS;\n\
                         \x20   END_CASE;\n"
                        .to_string(),
                    6 => "    k := 0;\n\
                         \x20   REPEAT\n\
                         \x20       k := k + 1;\n\
                         \x20       st.x := st.x + k;\n\
                         \x20   UNTIL k >= 2\n\
                         \x20   END_REPEAT;\n\
                         \x20   txt := CONCAT('t', INT_TO_STRING(ABS(st.x) MOD 99));\n"
                        .to_string(),
                    _ => {
                        // Read previous PROGRAM of the SAME task (still completely disjoint from
                        // other tasks!) or own %Q.
                        if let Some(prev) = prev_in_same_task {
                            format!(
                                "    v_d := v_d + {prev}.v_d + INT_TO_DINT({prev}.v_i);\n\
                                 \x20   %QX{q_byte}.7 := %QX{q_byte}.0 XOR (v_d > 0);\n"
                            )
                        } else {
                            format!(
                                "    IF %IX{i_byte}.0 THEN\n\
                                 \x20       v_i := v_i + 3;\n\
                                 \x20   ELSE\n\
                                 \x20       v_i := v_i - 2;\n\
                                 \x20   END_IF;\n"
                            )
                        }
                    }
                };
                out.push_str(&stmt);
            }

            out.push_str("END_PROGRAM\n\n");
        }
    }

    GeneratedMultiTask {
        text: out,
        tasks: task_specs,
    }
}

struct VmOutcome {
    leaves: BTreeMap<String, VmValue>,
    outputs: [u8; OUTPUT_BYTES],
    states: Vec<TaskState>,
    is_open: bool,
}

/// Runs a compiled program for `scan_inputs.len()` scans and returns the final leaves, outputs,
/// and per-task states.
fn run_vm_to_end(
    artifact: &Artifact,
    scan_inputs: &[[u8; INPUT_BYTES]],
    dt_ns: u64,
) -> Result<VmOutcome, String> {
    let mut machine = Machine::new(artifact.program.clone());
    let mut io = IoBytes::default();
    for (scan_idx, &inputs) in scan_inputs.iter().enumerate() {
        io.inputs = inputs;
        if let Err(fault) = machine.scan(dt_ns, &mut io) {
            let msg = fault.message(&artifact.program, &artifact.symbols, &artifact.lines);
            return Err(format!("scan {scan_idx}: VM fault: {msg}"));
        }
    }
    let mut data = machine.data().to_vec();
    data[..INPUT_BYTES].copy_from_slice(&io.inputs);
    data[OUTPUTS_START as usize..IO_BYTES].copy_from_slice(&io.outputs);
    let mut leaves = BTreeMap::new();
    for (path, leaf) in artifact.symbols.leaves("") {
        let value = artifact.symbols.read(&leaf, &data).expect("readable leaf");
        leaves.insert(path, value);
    }
    Ok(VmOutcome {
        leaves,
        outputs: io.outputs,
        states: machine.tasks().to_vec(),
        is_open: machine.is_open(),
    })
}

fn vm_values_equal(a: &VmValue, b: &VmValue) -> bool {
    match (a, b) {
        (VmValue::Bool(x), VmValue::Bool(y)) => x == y,
        (VmValue::Int(x), VmValue::Int(y)) | (VmValue::Time(x), VmValue::Time(y)) => x == y,
        (VmValue::Uint(x), VmValue::Uint(y)) => x == y,
        (VmValue::Enumeration(x), VmValue::Enumeration(y)) => x == y,
        (VmValue::Real(x), VmValue::Real(y)) => {
            x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan())
        }
        (VmValue::Lreal(x), VmValue::Lreal(y)) => {
            x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan())
        }
        (VmValue::Text(x), VmValue::Text(y)) => x == y,
        _ => false,
    }
}

// ============================================================================
// Tests
// ============================================================================

/// Hand-crafted stress test covering tricky mark boundaries:
/// - Empty `FOR` body, empty `REPEAT` body, `CONTINUE`/`EXIT`/`RETURN`
/// - Slow task paused inside a shared `FUNCTION` called by a fast task on the next scan
/// - Multi-PROGRAM slow task with `VAR_TEMP` in the second PROGRAM
/// - Multiple slow tasks where the slower task opens when `slice_budget == 0`
/// - Tested with `steps_per_slice` in `[1, 2, 5, 13, 100_000]`.
#[test]
fn task_mark_edge_cases_match_threaded_interpreter() {
    let text = "\
VAR_GLOBAL
    g_cnt : INT := 0;
    g_sum : DINT := 0;
    g_seen_t : TIME := T#0ms;
END_VAR

FUNCTION SharedFn : INT
VAR_INPUT
    a : INT;
END_VAR
VAR_IN_OUT
    tot : DINT;
END_VAR
VAR_TEMP
    k : INT := 0;
END_VAR
    IF a < 0 THEN
        SharedFn := 0;
        RETURN;
    ELSIF a = 0 THEN
        k := 1;
    ELSE
        k := 2;
    END_IF;
    tot := tot + INT_TO_DINT(a + k);
    SharedFn := a + k;
END_FUNCTION

PROGRAM FastProg
VAR
    runs : INT := 0;
END_VAR
    runs := runs + 1;
    g_cnt := SharedFn(a := runs, tot := g_sum);
    %QX0.0 := (g_cnt MOD 2) = 1;
END_PROGRAM

PROGRAM SlowPartA
VAR
    step_a : INT := 0;
    tmr : TON;
END_VAR
VAR_TEMP
    i : INT := 0;
    w : INT := 0;
END_VAR
    FOR i := 1 TO 3 DO
    END_FOR;
    REPEAT
    UNTIL TRUE
    END_REPEAT;
    FOR i := 1 TO 4 DO
        IF i = 2 THEN
            CONTINUE;
        END_IF;
        step_a := step_a + SharedFn(a := i, tot := g_sum);
        IF i = 3 THEN
            EXIT;
        END_IF;
    END_FOR;
    WHILE w < 2 DO
        w := w + 1;
        g_cnt := g_cnt + w;
    END_WHILE;
    tmr(IN := TRUE, PT := T#10ms);
    %QX1.0 := tmr.Q;
END_PROGRAM

PROGRAM SlowPartB
VAR
    seen_fast : INT := 0;
END_VAR
VAR_TEMP
    init_tmp : INT := 9;
END_VAR
    seen_fast := FastProg.runs + init_tmp + BYTE_TO_INT(%IB0);
    g_seen_t := TIME();
    %QW68 := INT_TO_WORD(seen_fast);
END_PROGRAM

PROGRAM SlowerProg
VAR
    snap_in : INT := 0;
    snap_out : BOOL := FALSE;
    snap_time : TIME := T#0ms;
END_VAR
    snap_in := BYTE_TO_INT(%IB1);
    snap_out := %QX0.0;
    snap_time := TIME();
    g_sum := g_sum + INT_TO_DINT(snap_in);
    %QX2.0 := snap_out;
END_PROGRAM
";

    let tasks = vec![
        TaskSpec {
            name: "Fast".to_string(),
            every_scans: 1,
            programs: vec!["FastProg".to_string()],
        },
        TaskSpec {
            name: "SlowA".to_string(),
            every_scans: 3,
            programs: vec!["SlowPartA".to_string(), "SlowPartB".to_string()],
        },
        TaskSpec {
            name: "SlowB".to_string(),
            every_scans: 3,
            programs: vec!["SlowerProg".to_string()],
        },
    ];

    let mut rng = Rng(0x5EED_E001);
    let scan_inputs = gen_scan_inputs(&mut rng, 45);

    for slice in [1u32, 2, 5, 13, 100_000] {
        let limits = Limits {
            scan_us: MIN_SCAN_US,
            steps_per_scan: 1_000_000,
            steps_per_slice: slice,
            ..Limits::default()
        };
        let (artifact, _) = compile_multi_task(text, &tasks, &limits).expect("compiles");
        let stats = compare_multi_task(text, &tasks, &artifact, &scan_inputs, SCAN_NS)
            .unwrap_or_else(|err| panic!("slice={slice}: {err}"));
        if slice == 1 {
            assert!(
                stats.paused_slices > 10 && stats.max_longest_scans > 1,
                "slice=1 should pause many times, got {stats:?}"
            );
        }
    }
}

/// Random multi-task programs (2-4 tasks, 1-2 PROGRAMs per task, shared globals/structs/arrays/
/// functions, loops, I/O, timers, cross-PROGRAM reads) tested against the threaded interpreter
/// with random slices AND explicit `steps_per_slice = 1`.
#[test]
fn random_multi_task_programs_match_threaded_interpreter() {
    let programs = 48usize;
    let scans = 40usize;
    let mut total_paused = 0u64;
    let mut total_completed = 0u64;
    let mut max_scans = 0u32;

    for seed in 1..=programs as u64 {
        let mut rng = Rng(seed.wrapping_mul(0xA5A5_1234_5678_9ABC) ^ 0x1357_9BDF);
        let generated = generate_shared_program(&mut rng);
        let scan_inputs = gen_scan_inputs(&mut rng, scans);
        let random_slice = match rng.below(4) {
            0 => 2 + rng.below(10) as u32,
            1 => 10 + rng.below(40) as u32,
            2 => 50 + rng.below(200) as u32,
            _ => 100_000,
        };

        for slice in [1u32, random_slice] {
            let limits = Limits {
                scan_us: MIN_SCAN_US,
                steps_per_scan: 1_000_000,
                steps_per_slice: slice,
                ..Limits::default()
            };
            let (artifact, _) = compile_multi_task(&generated.text, &generated.tasks, &limits)
                .unwrap_or_else(|e| panic!("seed={seed} slice={slice}: {e}"));
            let stats = compare_multi_task(
                &generated.text,
                &generated.tasks,
                &artifact,
                &scan_inputs,
                SCAN_NS,
            )
            .unwrap_or_else(|e| {
                panic!(
                    "seed={seed} slice={slice} tasks={:?}:\n{e}\n\n{}",
                    generated.tasks, generated.text
                )
            });
            total_paused += stats.paused_slices;
            total_completed += stats.completed_runs;
            max_scans = max_scans.max(stats.max_longest_scans);
        }
    }

    assert!(
        total_paused > 100,
        "expected many paused slices, got {total_paused}"
    );
    assert!(
        total_completed > 200,
        "expected many completed runs, got {total_completed}"
    );
    assert!(
        max_scans > 3,
        "expected multi-scan slow runs, got max={max_scans}"
    );
}

/// Programs whose tasks share NO mutable global state produce bit-for-bit identical variables and
/// outputs across every slice in `[1, 2, 5, 17, 100, 100_000]`.
#[test]
fn disjoint_tasks_give_same_result_with_every_slice() {
    let slices: [u32; 6] = [1, 2, 5, 17, 100, 100_000];
    let programs = 24usize;
    // 690 scans: slow tasks (300, 350, 400, 450) each get 2-3 runs and >= 90 scans of quiet tail
    // so even slice = 1 finishes every open run before the final scan.
    let scans = 690usize;
    let mut saw_multi_scan_preemption = false;

    for seed in 1..=programs as u64 {
        let mut rng = Rng(seed.wrapping_mul(0xD15D_0123_4567_89AB) ^ 0x2468_ACE0);
        let generated = generate_disjoint_program(&mut rng);
        let scan_inputs = gen_scan_inputs(&mut rng, scans);

        let mut reference: Option<VmOutcome> = None;

        for &slice in slices.iter().rev() {
            let limits = Limits {
                scan_us: MIN_SCAN_US,
                steps_per_scan: 1_000_000,
                steps_per_slice: slice,
                ..Limits::default()
            };
            let (artifact, diags) = compile_multi_task(&generated.text, &generated.tasks, &limits)
                .unwrap_or_else(|e| panic!("disjoint seed={seed} slice={slice}: {e}"));

            // Confirm the compiler sees no cross-task shared-write / torn-read warnings.
            for d in &diags {
                assert!(
                    !matches!(d.code, "W0106" | "W0107"),
                    "disjoint seed={seed} unexpectedly emitted {}: {}\n{}",
                    d.code,
                    d.message,
                    generated.text
                );
            }

            let outcome = run_vm_to_end(&artifact, &scan_inputs, SCAN_NS)
                .unwrap_or_else(|e| panic!("disjoint seed={seed} slice={slice}: {e}"));

            assert!(
                !outcome.is_open,
                "disjoint seed={seed} slice={slice}: tasks still open at end: {:?}",
                outcome.states
            );
            for (t, st) in outcome.states.iter().enumerate() {
                assert_eq!(
                    st.left_out, 0,
                    "disjoint seed={seed} slice={slice} task {t} left out {} starts (longest_scans={})",
                    st.left_out, st.longest_scans
                );
                assert_eq!(st.starts, st.ends);
                if slice == 1 && st.longest_scans > 1 {
                    saw_multi_scan_preemption = true;
                }
            }

            match &reference {
                None => reference = Some(outcome),
                Some(ref_out) => {
                    for (t, (st, ref_st)) in outcome.states.iter().zip(&ref_out.states).enumerate()
                    {
                        assert_eq!(
                            (st.starts, st.ends),
                            (ref_st.starts, ref_st.ends),
                            "disjoint seed={seed} slice={slice} task {t} run counts differ"
                        );
                    }
                    assert_eq!(
                        outcome.outputs, ref_out.outputs,
                        "disjoint seed={seed} slice={slice}: outputs differ from slice=100_000"
                    );
                    assert_eq!(outcome.leaves.len(), ref_out.leaves.len());
                    for (path, ref_val) in &ref_out.leaves {
                        let val = outcome.leaves.get(path).expect("same leaf path");
                        assert!(
                            vm_values_equal(val, ref_val),
                            "disjoint seed={seed} slice={slice}: {path} differs: got {val:?}, expected {ref_val:?}"
                        );
                    }
                }
            }
        }
    }

    assert!(
        saw_multi_scan_preemption,
        "slice=1 should have preempted at least one slow task across multiple scans"
    );
}
