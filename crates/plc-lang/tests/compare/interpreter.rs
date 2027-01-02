//! Runs a checked program by walking its tree. It is slow and simple: a variable is a tree of
//! values, a `VAR_IN_OUT` a path to another variable, and nothing here knows an address or an
//! instruction. It follows `docs/language.md` and uses nothing of the VM.

use std::collections::BTreeMap;

use plc_lang::ast::PouKind;
use plc_lang::consts::integer_value;
use plc_lang::literal::{Address, AddressSize, Value};
use plc_lang::source::Span;
use plc_lang::stdlib::{Allowed, Function, FUNCTIONS};
use plc_lang::tree::*;
use plc_lang::types::{LinkStart, LinkStep, Start, Type, TypeId};
use plc_lang::LineIndex;
use plc_vm::memory::Area;
use plc_vm::{Block, Elementary};

use crate::blocks;
use crate::numbers::*;
use crate::standard;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LinkRoot {
    Global(usize),
    /// A persistent `VAR` of a `PROGRAM`: `(pou_index, variable_index)`.
    Program(usize, usize),
    /// A variable of an active call: `(frame_index, variable_index)`.
    Local(usize, usize),
}

/// Canonical path to a target block instance (never a VM memory address).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkPath {
    pub root: LinkRoot,
    pub path: Vec<usize>,
    /// Symbol path (e.g. `"Main.fb1"`, `"Main.fbs1[0,3]"`).
    pub name: String,
    /// Dynamic `PouId` (as `usize`) of the target instance.
    pub block: usize,
}

pub fn link_from_start(checked: &Checked, link: &LinkStart) -> LinkPath {
    let (root, mut ty, mut name) = match link.program {
        None => {
            let v = &checked.globals[link.variable as usize];
            (
                LinkRoot::Global(link.variable as usize),
                v.ty,
                v.name.clone(),
            )
        }
        Some(prog) => {
            let p = &checked.pous[prog.0 as usize];
            let v = &p.variables[link.variable as usize];
            (
                LinkRoot::Program(prog.0 as usize, link.variable as usize),
                v.ty,
                format!("{}.{}", p.name, v.name),
            )
        }
    };
    let mut path = Vec::new();
    for step in link.steps.iter() {
        match step {
            LinkStep::Member(i) => {
                let i = *i as usize;
                let (member_name, next_ty) = match checked.types.get(ty) {
                    Type::Block(pou, _) => {
                        let v = &checked.pous[pou.0 as usize].variables[i];
                        (v.name.as_str(), v.ty)
                    }
                    Type::Structure(s) => (s.members[i].name.as_str(), s.members[i].ty),
                    Type::StandardBlock(block) => {
                        let m = &block.members()[i];
                        (m.name, TypeId::of(m.ty))
                    }
                    _ => panic!("member step in Start::Link on non-composite"),
                };
                path.push(i);
                name += &format!(".{member_name}");
                ty = next_ty;
            }
            LinkStep::Index(offsets) => {
                let Type::Array { bounds, element } = checked.types.get(ty) else {
                    panic!("index step in Start::Link on non-array");
                };
                let mut number = 0usize;
                let mut names = Vec::new();
                for (offset, (low, high)) in offsets.iter().zip(bounds) {
                    number = number * (high - low + 1) as usize + *offset as usize;
                    names.push((low + *offset as i32).to_string());
                }
                path.push(number);
                name += &format!("[{}]", names.join(","));
                ty = *element;
            }
        }
    }
    LinkPath {
        root,
        path,
        name,
        block: link.block.0 as usize,
    }
}

#[derive(Clone, Debug)]
pub enum V {
    Bool(bool),
    /// Integers, bit strings, enumerations and TIME.
    Int(i128),
    Real(f32),
    Lreal(f64),
    Text(Vec<u8>),
    /// An interface value: `None` for `NULL`, or the canonical path to its target instance.
    Link(Option<LinkPath>),
    /// Members of a structure, variables of an instance, or elements of an array.
    List(Vec<V>),
}

/// Why the program stopped.
#[derive(Debug, PartialEq)]
pub enum Stop {
    /// Code, value and message with its place.
    Error(String),
    /// Too long for this test.
    TooLong,
}

#[derive(Copy, Clone, Debug, PartialEq)]
enum Root {
    Global(usize),
    /// A variable of the PROGRAM that keeps its value.
    Main(usize),
    /// A variable of a call that is active: the number of the call, and the variable.
    Local(usize, usize),
    Io(Address),
}

/// A variable or a part of one.
#[derive(Clone, Debug)]
struct Ref {
    root: Root,
    path: Vec<usize>,
    /// How messages call it.
    name: String,
    /// The block that an instance really is, whatever the variable says that leads to it.
    block: Option<usize>,
}

struct Frame {
    pou: usize,
    variables: Vec<V>,
    in_outs: BTreeMap<usize, Ref>,
    this: Option<Ref>,
}

enum Flow {
    Next,
    Exit,
    Continue,
    Return,
}

pub struct Interpreter<'a> {
    checked: &'a Checked,
    lines: LineIndex,
    globals: Vec<V>,
    main: Vec<V>,
    frames: Vec<Frame>,
    pub inputs: [u8; 96],
    pub outputs: [u8; 80],
    /// Program time in nanoseconds.
    pub now: i128,
    /// Steps that are left in this scan.
    left: u32,
    /// Calls of FUNCTIONs until now.
    calls: u64,
    /// How often each kind of thing was done.
    pub seen: BTreeMap<String, u64>,
}

type Result<T> = std::result::Result<T, Stop>;

impl<'a> Interpreter<'a> {
    pub fn new(checked: &'a Checked, text: &str) -> Self {
        let mut new = Self {
            checked,
            lines: LineIndex::new(text.as_bytes()),
            globals: Vec::new(),
            main: Vec::new(),
            frames: Vec::new(),
            inputs: [0; 96],
            outputs: [0; 80],
            now: 0,
            left: 0,
            calls: 0,
            seen: BTreeMap::new(),
        };
        new.globals = new.all_starts(&checked.globals);
        new.main = new.all_starts(&checked.pous[new.main_pou()].variables);
        new
    }

    fn main_pou(&self) -> usize {
        self.checked.order.last().expect("a PROGRAM").0 as usize
    }

    pub fn saw(&mut self, what: &str) {
        match self.seen.get_mut(what) {
            Some(count) => *count += 1,
            None => {
                self.seen.insert(what.to_string(), 1);
            }
        }
    }

    pub fn type_name(&self, ty: TypeId) -> String {
        match self.checked.types.get(ty) {
            Type::Text(_) => "STRING".to_string(),
            Type::Enumeration(_) => "enumeration".to_string(),
            Type::Structure(_) => "structure".to_string(),
            Type::Array { .. } => "array".to_string(),
            Type::Interface(_) => "interface".to_string(),
            _ => self.checked.types.name(ty),
        }
    }

    // Start values

    fn all_starts(&self, variables: &[Variable]) -> Vec<V> {
        let starts = variables.iter().map(|v| self.start(v.ty, &v.start));
        starts.collect()
    }

    fn start(&self, ty: TypeId, start: &Start) -> V {
        let members = |all: Vec<(TypeId, &Start)>| {
            let mut list: Vec<V> = all
                .iter()
                .map(|(ty, start)| self.start(*ty, start))
                .collect();
            if let Start::Members(given) = start {
                for (i, start) in given.iter() {
                    list[*i as usize] = self.start(all[*i as usize].0, start);
                }
            }
            V::List(list)
        };
        match (self.checked.types.get(ty), start) {
            (Type::Interface(_), Start::Link(link)) => {
                V::Link(Some(link_from_start(self.checked, link)))
            }
            (Type::Interface(_), _) => V::Link(None),
            (_, Start::Value(value)) => single(value),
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
                let variables = self.checked.pous[pou.0 as usize].variables.iter();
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
                        let value = self.start(*element, start);
                        list.extend((0..*times).map(|_| value.clone()));
                    }
                }
                list.resize_with(count, || self.start(*element, &Start::Default));
                V::List(list)
            }
            (Type::Unknown, _) => panic!("a type with an error"),
        }
    }

    // Memory

    fn io(&self, address: &Address) -> u64 {
        let bytes: &[u8] = match address.area {
            Area::Input => &self.inputs,
            Area::Output => &self.outputs,
        };
        let at = address.byte as usize;
        let count = address.size.bytes() as usize;
        let all = bytes[at..at + count].iter().rev();
        all.fold(0, |all, byte| all << 8 | u64::from(*byte))
    }

    /// `ty` tells how the bits are read.
    fn get(&self, from: &Ref, ty: TypeId) -> V {
        let mut value = match from.root {
            Root::Io(address) => {
                let bits = self.io(&address);
                return match (address.size, self.checked.types.elementary(ty)) {
                    (AddressSize::Bit, _) => V::Bool(bits >> address.bit & 1 == 1),
                    (_, Some(Elementary::Real)) => V::Real(f32::from_bits(bits as u32)),
                    (_, Some(ty)) => V::Int(wrap(bits.into(), ty)),
                    _ => panic!("an address with this type"),
                };
            }
            Root::Global(i) => &self.globals[i],
            Root::Main(i) => &self.main[i],
            Root::Local(frame, i) => &self.frames[frame].variables[i],
        };
        for i in &from.path {
            let V::List(list) = value else {
                panic!("a part of a single value");
            };
            value = &list[*i];
        }
        value.clone()
    }

    fn set(&mut self, to: &Ref, value: V) {
        let mut place = match to.root {
            Root::Io(address) => {
                let at = address.byte as usize;
                let bits = match (value, address.size) {
                    (V::Bool(on), AddressSize::Bit) => {
                        let rest = self.outputs[at] & !(1 << address.bit);
                        u64::from(rest | u8::from(on) << address.bit)
                    }
                    (V::Int(value), _) => value as u64,
                    (V::Real(value), _) => value.to_bits().into(),
                    _ => panic!("an address with this value"),
                };
                assert_eq!(address.area, Area::Output);
                for i in 0..address.size.bytes() as usize {
                    self.outputs[at + i] = (bits >> (8 * i)) as u8;
                }
                return;
            }
            Root::Global(i) => &mut self.globals[i],
            Root::Main(i) => &mut self.main[i],
            Root::Local(frame, i) => &mut self.frames[frame].variables[i],
        };
        for i in &to.path {
            let V::List(list) = place else {
                panic!("a part of a single value");
            };
            place = &mut list[*i];
        }
        *place = value;
    }

    fn part(of: &Ref, position: usize, name: &str) -> Ref {
        let mut part = of.clone();
        part.path.push(position);
        part.name += name;
        part.block = None;
        part
    }

    fn block_of(&self, ty: TypeId) -> Option<usize> {
        match self.checked.types.get(ty) {
            Type::Block(pou, _) => Some(pou.0 as usize),
            _ => None,
        }
    }

    /// Where variable `i` of `block` is in an instance that can be of a block that extends it.
    /// Only the name counts: such a block has more variables, and no temporary ones of others.
    fn position(&self, of: &Ref, block: usize, i: usize) -> usize {
        let name = &self.checked.pous[block].variables[i].name;
        let real = of.block.expect("an instance");
        let mut all = self.checked.pous[real].variables.iter();
        all.position(|v| v.name.eq_ignore_ascii_case(name) && v.class != Class::Temp)
            .expect("the variable of the other block")
    }

    fn member(&self, of: &Ref, block: usize, i: usize) -> Ref {
        let variable = &self.checked.pous[block].variables[i];
        let position = self.position(of, block, i);
        Ref {
            block: self.block_of(variable.ty),
            ..Self::part(of, position, &format!(".{}", variable.name))
        }
    }

    /// The block whose variables and methods the current POU uses.
    fn owner(&self) -> usize {
        let pou = self.frames.last().expect("a call").pou;
        self.checked.owner(pou).expect("a block").0 as usize
    }

    /// The version of a method or part of a property for an instance: that of its block, or of
    /// the nearest one that it extends. By name, and without the families of the compiler.
    fn version(&self, block: usize, declared: usize) -> usize {
        let pous = &self.checked.pous;
        let kind = |pou: &Pou| match pou.role {
            PouRole::TopLevel => None,
            PouRole::Method { owner, .. } => Some((owner, 0)),
            PouRole::PropertyGet { owner, .. } => Some((owner, 1)),
            PouRole::PropertySet { owner, .. } => Some((owner, 2)),
        };
        let (_, what) = kind(&pous[declared]).expect("a method");
        let mut next = Some(PouId(block as u32));
        while let Some(block) = next {
            let is_it = |pou: &Pou| {
                kind(pou) == Some((block, what))
                    && pou.name.eq_ignore_ascii_case(&pous[declared].name)
            };
            if let Some(found) = pous.iter().position(is_it) {
                assert!(!pous[found].is_abstract, "an abstract method runs");
                return found;
            }
            next = pous[block.0 as usize].extends;
        }
        panic!("no version of {}", pous[declared].name);
    }

    /// An instance that stands there by itself and not as a part: it can be of another block.
    fn is_open(&self, place: &Place) -> bool {
        let pou = &self.checked.pous[self.frames.last().expect("a call").pou];
        place.steps.is_empty()
            && match place.base {
                Base::This => true,
                Base::Local(i) => pou.variables[i as usize].class == Class::InOut,
                _ => false,
            }
    }

    /// A variable of the current POU.
    fn variable(&self, i: usize) -> Ref {
        let current = self.frames.len() - 1;
        let frame = &self.frames[current];
        let pou = &self.checked.pous[frame.pou];
        let variable = &pou.variables[i];
        if let Some(address) = variable.at {
            return Ref {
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
                let this = frame.this.as_ref().expect("an instance");
                self.member(this, frame.pou, i)
            }
            (PouKind::Program, Class::Var) => Ref {
                root: Root::Main(i),
                path: Vec::new(),
                name: format!("{}.{}", pou.name, variable.name),
                block,
            },
            _ => Ref {
                root: Root::Local(current, i),
                path: Vec::new(),
                name: String::new(),
                block,
            },
        }
    }

    /// Evaluates the indexes of a place, each checked before the next one.
    fn place(&mut self, place: &'a Place) -> Result<Ref> {
        let types = &self.checked.types;
        let (mut found, mut ty) = match place.base {
            Base::Global(i) => {
                let variable = &self.checked.globals[i as usize];
                let found = Ref {
                    root: variable.at.map_or(Root::Global(i as usize), Root::Io),
                    path: Vec::new(),
                    name: variable.name.clone(),
                    block: self.block_of(variable.ty),
                };
                (found, variable.ty)
            }
            Base::Local(i) => {
                let pou = self.frames.last().expect("a call").pou;
                let ty = self.checked.pous[pou].variables[i as usize].ty;
                (self.variable(i as usize), ty)
            }
            Base::Program(pou, i) => {
                let p = &self.checked.pous[pou.0 as usize];
                let variable = &p.variables[i as usize];
                let found = Ref {
                    root: variable.at.map_or(Root::Main(i as usize), Root::Io),
                    path: Vec::new(),
                    name: format!("{}.{}", p.name, variable.name),
                    block: self.block_of(variable.ty),
                };
                (found, variable.ty)
            }
            Base::Io(address) => {
                let found = Ref {
                    root: Root::Io(address),
                    path: Vec::new(),
                    name: String::new(),
                    block: None,
                };
                (found, place.ty)
            }
            Base::This => {
                let this = self.frames.last().expect("a call").this.clone();
                let owner = self.checked.pous[self.owner()].block;
                (this.expect("an instance"), owner.expect("its type"))
            }
        };
        for step in &place.steps {
            match (step, types.get(ty)) {
                (Step::Member(i), of) => {
                    let i = *i as usize;
                    if let Type::Block(pou, _) = of {
                        let block = pou.0 as usize;
                        ty = self.checked.pous[block].variables[i].ty;
                        let is_constant =
                            self.checked.pous[block].variables[i].class == Class::Constant;
                        self.saw(match is_constant {
                            true => "a constant of a block",
                            false => "a variable of a block",
                        });
                        found = self.member(&found, block, i);
                        continue;
                    }
                    let name;
                    (name, ty) = match of {
                        Type::Structure(s) => (s.members[i].name.as_str(), s.members[i].ty),
                        Type::StandardBlock(block) => {
                            let member = &block.members()[i];
                            (member.name, TypeId::of(member.ty))
                        }
                        _ => panic!("a member of a single value"),
                    };
                    found = Self::part(&found, i, &format!(".{name}"));
                }
                (Step::Index(indexes), Type::Array { bounds, element }) => {
                    let mut number = 0;
                    let mut names = Vec::new();
                    for (index, (low, high)) in indexes.iter().zip(bounds) {
                        let V::Int(value) = self.value(index)? else {
                            panic!("an index that is no integer");
                        };
                        if !(i128::from(*low)..=i128::from(*high)).contains(&value) {
                            let why = format!("F0001: index {value} is outside {low}..{high}");
                            return self.stop(&why, index.span);
                        }
                        number = number * (high - low + 1) as usize + (value as i32 - low) as usize;
                        names.push(value.to_string());
                    }
                    let types = &self.checked.types;
                    let mut all = indexes.iter();
                    let is_constant = all.all(|i| integer_value(types, i).is_some());
                    self.saw(if is_constant {
                        "index constant"
                    } else {
                        "index variable"
                    });
                    found = Self::part(&found, number, &format!("[{}]", names.join(",")));
                    ty = *element;
                    found.block = self.block_of(ty);
                }
                _ => panic!("an index of something else"),
            }
        }
        Ok(found)
    }

    fn read(&mut self, place: &'a Place) -> Result<V> {
        let from = self.place(place)?;
        self.saw_place("read", place);
        let value = self.get(&from, place.ty);
        Ok(match (place.bit, value) {
            (Some(bit), V::Int(value)) => V::Bool(value >> bit & 1 == 1),
            (_, value) => value,
        })
    }

    fn write(&mut self, place: &'a Place, value: V) -> Result<()> {
        let before = self.calls;
        let to = self.place(place)?;
        if self.calls > before {
            self.saw(&format!(
                "a call in an index of a target {}",
                self.type_name(place.ty)
            ));
        }
        self.saw_place("write", place);
        let value = match (place.bit, value) {
            (Some(bit), V::Bool(on)) => {
                let V::Int(old) = self.get(&to, place.ty) else {
                    panic!("a bit of something else");
                };
                V::Int(old & !(1 << bit) | i128::from(on) << bit)
            }
            (_, value) => value,
        };
        self.set(&to, value);
        Ok(())
    }

    fn saw_place(&mut self, what: &str, place: &Place) {
        let base = match place.base {
            Base::Global(_) => "a global variable".to_string(),
            Base::Io(address) => format!("an address {:?} {:?}", address.area, address.size),
            Base::Local(i) => {
                let pou = &self.checked.pous[self.frames.last().expect("a call").pou];
                let class = pou.variables[i as usize].class;
                format!("{class:?} of a {:?}", pou.kind)
            }
            Base::Program(..) => "a variable of a PROGRAM".to_string(),
            Base::This => "THIS".to_string(),
        };
        self.saw(&format!("{what} {base}"));
        self.saw(&format!("{what} type {}", self.type_name(place.ty)));
        if place.bit.is_some() {
            self.saw(&format!("{what} bit"));
        }
    }

    // Running

    /// The message as in R-11.1.2.
    fn stop<T>(&mut self, why: &str, span: Span) -> Result<T> {
        let frame = self.frames.last().expect("a call");
        let line = self.lines.line(span.start);
        let mut text = format!(
            "{why}, at src/a.st:{line} in {}",
            self.checked.full_name(PouId(frame.pou as u32))
        );
        if let Some(this) = &frame.this {
            text += &format!(" ({})", this.name);
        }
        self.saw(&why[..5]);
        Err(Stop::Error(text))
    }

    pub fn scan(&mut self) -> Result<()> {
        self.left = 20_000;
        self.frames.clear();
        let pou = self.main_pou();
        let before = self.outputs;
        let result = self.run(pou, None, BTreeMap::new(), Vec::new()).map(|_| ());
        if result.is_err() {
            self.outputs = before;
        }
        result
    }

    /// Runs a POU, and gives its variables at the end.
    fn run(
        &mut self,
        pou: usize,
        this: Option<Ref>,
        in_outs: BTreeMap<usize, Ref>,
        inputs: Vec<(usize, V)>,
    ) -> Result<Vec<V>> {
        // More calls than the PLC has room for. The tables have the exact number.
        if self.frames.len() >= 60 {
            return Err(Stop::TooLong);
        }
        let variables = &self.checked.pous[pou].variables;
        let mut values = self.all_starts(variables);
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
        Ok(self.frames.pop().expect("this call").variables)
    }

    fn step(&mut self) -> Result<()> {
        self.left = self.left.checked_sub(1).ok_or(Stop::TooLong)?;
        Ok(())
    }

    fn body(&mut self, body: &'a [Statement]) -> Result<Flow> {
        for statement in body {
            self.step()?;
            match self.statement(statement)? {
                Flow::Next => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Next)
    }

    fn is_true(&mut self, condition: &'a Expression) -> Result<bool> {
        self.step()?;
        match self.value(condition)? {
            V::Bool(value) => Ok(value),
            other => panic!("{other:?} as a condition"),
        }
    }

    fn int(&mut self, e: &'a Expression) -> Result<i128> {
        match self.value(e)? {
            V::Int(value) => Ok(value),
            other => panic!("{other:?} as an integer"),
        }
    }

    fn statement(&mut self, statement: &'a Statement) -> Result<Flow> {
        match &statement.kind {
            StatementKind::Assign { to, value } => {
                self.saw("statement assign");
                let value = self.value(value)?;
                self.write(to, value)?;
            }
            StatementKind::Call(call) => {
                self.saw("statement call");
                self.call(call)?;
            }
            StatementKind::Evaluate(value) => {
                self.saw("statement evaluate");
                self.value(value)?;
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for (i, (condition, body)) in branches.iter().enumerate() {
                    if self.is_true(condition)? {
                        self.saw(if i == 0 {
                            "statement if"
                        } else {
                            "statement elsif"
                        });
                        return self.body(body);
                    }
                }
                self.saw("statement else");
                return self.body(otherwise);
            }
            StatementKind::Case {
                selector,
                branches,
                otherwise,
            } => {
                let value = self.int(selector)?;
                let fits = |branch: &&CaseBranch| {
                    let mut ranges = branch.ranges.iter();
                    ranges.any(|(low, high)| (*low..=*high).contains(&value))
                };
                self.saw(&format!("case {}", self.type_name(selector.ty)));
                return match branches.iter().find(fits) {
                    Some(branch) => {
                        self.saw("statement case");
                        self.body(&branch.body)
                    }
                    None => {
                        self.saw("statement case else");
                        self.body(otherwise)
                    }
                };
            }
            StatementKind::For {
                variable,
                from,
                to,
                by,
                body,
            } => return self.for_loop(statement.span, *variable, [from, to, by], body),
            StatementKind::While { condition, body } => {
                while self.is_true(condition)? {
                    self.saw("statement while");
                    match self.body(body)? {
                        Flow::Exit => break,
                        Flow::Return => return Ok(Flow::Return),
                        Flow::Next | Flow::Continue => {}
                    }
                }
            }
            StatementKind::Repeat { body, until } => loop {
                self.saw("statement repeat");
                match self.body(body)? {
                    Flow::Exit => break,
                    Flow::Return => return Ok(Flow::Return),
                    Flow::Next | Flow::Continue => {}
                }
                if self.is_true(until)? {
                    break;
                }
            },
            StatementKind::Exit => {
                self.saw("statement exit");
                return Ok(Flow::Exit);
            }
            StatementKind::Continue => {
                self.saw("statement continue");
                return Ok(Flow::Continue);
            }
            StatementKind::Return => {
                self.saw("statement return");
                return Ok(Flow::Return);
            }
        }
        Ok(Flow::Next)
    }

    /// Chapter 7.5.
    fn for_loop(
        &mut self,
        span: Span,
        variable: u32,
        [from, to, by]: [&'a Expression; 3],
        body: &'a [Statement],
    ) -> Result<Flow> {
        let mut value = self.int(from)?;
        let limit = self.int(to)?;
        let step = self.int(by)?;
        let ty = self.checked.types.elementary(from.ty).expect("an integer");
        let own = self.variable(variable as usize);
        self.set(&own, V::Int(value));
        if step == 0 {
            return self.stop("F0003: the step of a FOR is 0", span);
        }
        self.saw(&format!("for {}", ty.name()));
        while if step > 0 {
            value <= limit
        } else {
            value >= limit
        } {
            self.step()?;
            self.saw("statement for");
            match self.body(body)? {
                Flow::Exit => return Ok(Flow::Next),
                Flow::Return => return Ok(Flow::Return),
                Flow::Next | Flow::Continue => {}
            }
            let next = value + step;
            if wrap(next, ty) != next {
                self.saw("for at the end of its type");
                break;
            }
            value = next;
            self.set(&own, V::Int(value));
        }
        Ok(Flow::Next)
    }

    /// What the declaration of an alarm says.
    fn needs_ack(&self, place: &Place) -> bool {
        if let (Base::This, [Step::Member(i)]) = (place.base, place.steps.as_slice()) {
            let alarm = &self.checked.pous[self.owner()].variables[*i as usize].alarm;
            return alarm.as_ref().expect("its properties").needs_ack;
        }
        assert!(place.steps.is_empty(), "an alarm is a variable of its own");
        let variable = match place.base {
            Base::Global(i) => &self.checked.globals[i as usize],
            Base::Local(i) => {
                &self.checked.pous[self.frames.last().expect("a frame").pou].variables[i as usize]
            }
            Base::Program(pou, i) => &self.checked.pous[pou.0 as usize].variables[i as usize],
            Base::Io(_) | Base::This => panic!("an alarm with an address"),
        };
        variable.alarm.as_ref().expect("its properties").needs_ack
    }

    /// Resolves the target instance of a method or property call. For an interface, reads the
    /// link and faults with F0006 if it is `NULL`.
    fn method_instance(&mut self, place: &'a Place, span: Span) -> Result<Ref> {
        if matches!(self.checked.types.get(place.ty), Type::Interface(_)) {
            self.saw("call through an interface");
            return match self.read(place)? {
                V::Link(Some(link)) => Ok(Ref {
                    root: match link.root {
                        LinkRoot::Global(i) => Root::Global(i),
                        LinkRoot::Program(_, i) => Root::Main(i),
                        LinkRoot::Local(f, i) => Root::Local(f, i),
                    },
                    path: link.path,
                    name: link.name,
                    block: Some(link.block),
                }),
                V::Link(None) => self.stop("F0006: a reference or interface is NULL", span),
                other => panic!("{other:?} as an interface"),
            };
        }
        self.place(place)
    }

    /// Runs a call, and gives the result of a FUNCTION or method.
    fn call(&mut self, call: &'a Call) -> Result<Option<V>> {
        // An assignment to a property: first the value and then the instance (R-17.2.1).
        if let Target::Method {
            declared, place, ..
        } = &call.target
        {
            let role = self.checked.pous[declared.0 as usize].role;
            if let (PouRole::PropertySet { .. }, [Argument::Input { value, .. }]) =
                (role, call.arguments.as_slice())
            {
                let value = self.value(value)?;
                let this = self.method_instance(place, call.span)?;
                let real = this.block.expect("an instance");
                let pou = match call.target {
                    Target::Method {
                        version: Some(version),
                        ..
                    } => version.0 as usize,
                    _ => self.version(real, declared.0 as usize),
                };
                self.saw("SET");
                self.calls += 1;
                self.run(pou, Some(this), BTreeMap::new(), vec![(0, value)])?;
                return Ok(None);
            }
        }
        let instance = match &call.target {
            Target::Function(_) => None,
            Target::SuperBody(base) => {
                self.saw("call of SUPER()");
                let frame = self.frames.last().expect("a call");
                let (own, base) = (frame.pou, base.0 as usize);
                // The other body has the same VAR_IN_OUT, by name.
                let mut in_outs = BTreeMap::new();
                for (i, to) in &frame.in_outs {
                    let name = &self.checked.pous[own].variables[*i].name;
                    let mut all = self.checked.pous[base].variables.iter();
                    if let Some(i) = all.position(|v| v.name == *name) {
                        in_outs.insert(i, to.clone());
                    }
                }
                let this = frame.this.clone();
                self.run(base, this, in_outs, Vec::new())?;
                return Ok(None);
            }
            Target::Block(_, place)
            | Target::Standard(_, place)
            | Target::VirtualBlock { place, .. } => Some((self.place(place)?, place.ty)),
            Target::Method { place, .. } => {
                Some((self.method_instance(place, call.span)?, place.ty))
            }
        };
        let mut inputs = Vec::new();
        let mut in_outs = BTreeMap::new();
        for argument in &call.arguments {
            match argument {
                Argument::Input { variable, value } => {
                    self.saw(&format!("input {}", self.type_name(value.ty)));
                    inputs.push((*variable as usize, self.value(value)?));
                }
                Argument::InOut { variable, place } => {
                    self.saw(&format!("in_out {}", self.type_name(place.ty)));
                    in_outs.insert(*variable as usize, self.place(place)?);
                }
            }
        }
        let after = match (&call.target, instance) {
            (Target::Function(pou), _) => {
                self.saw("call of a FUNCTION");
                self.calls += 1;
                self.run(pou.0 as usize, None, in_outs, inputs)?
            }
            (
                Target::Method {
                    version,
                    declared,
                    place,
                    ..
                },
                Some((this, _)),
            ) => {
                let declared = declared.0 as usize;
                let real = this.block.expect("an instance");
                let mut pou = self.version(real, declared);
                if let Some(version) = version.map(|version| version.0 as usize) {
                    // SUPER, or a PRIVATE method, when another block has one with this name.
                    let is_this = place.base == Base::This && place.steps.is_empty();
                    assert!(version == pou || is_this, "the wrong version");
                    self.saw("a call of a known version");
                    pou = version;
                } else {
                    self.saw("a call of a version that the instance decides");
                }
                self.saw(match self.checked.pous[pou].role {
                    PouRole::PropertyGet { .. } => "GET",
                    _ => "a method",
                });
                if self.is_open(place)
                    && self.checked.pous[pou].role != self.checked.pous[declared].role
                {
                    self.saw("another version than the declared one");
                }
                let to = |i: usize| {
                    let to = self.checked.parameter_in(declared, i as u32, pou);
                    to.expect("the same parameter") as usize
                };
                let inputs = inputs
                    .into_iter()
                    .map(|(i, value)| (to(i), value))
                    .collect();
                let in_outs = in_outs
                    .into_iter()
                    .map(|(i, place)| (to(i), place))
                    .collect();
                let outputs: Vec<usize> = call
                    .outputs
                    .iter()
                    .map(|o| to(o.variable as usize))
                    .collect();
                self.calls += 1;
                let after = self.run(pou, Some(this), in_outs, inputs)?;
                return self.outputs(call, after, &outputs);
            }
            (
                Target::Block(..) | Target::VirtualBlock { .. } | Target::Standard(..),
                Some((this, ty)),
            ) => {
                let block = self.block_of(ty);
                let to = |i: usize| match block {
                    Some(block) => self.position(&this, block, i),
                    None => i,
                };
                let inputs: Vec<_> = inputs.into_iter().map(|(i, v)| (to(i), v)).collect();
                let outputs: Vec<usize> = call
                    .outputs
                    .iter()
                    .map(|o| to(o.variable as usize))
                    .collect();
                for (i, value) in inputs {
                    self.set(&Self::part(&this, i, ""), value);
                }
                if let Some(declared) = block {
                    self.saw("call of a FUNCTION_BLOCK");
                    let real = this.block.expect("an instance");
                    if let Target::Block(pou, _) = &call.target {
                        assert_eq!(pou.0 as usize, real, "the wrong body");
                    } else {
                        self.saw("call of a body that the instance decides");
                    }
                    let to = |i: usize| {
                        let to = self.checked.parameter_in(declared, i as u32, real);
                        to.expect("the same parameter") as usize
                    };
                    let in_outs = in_outs.into_iter().map(|(i, place)| (to(i), place));
                    self.run(real, Some(this.clone()), in_outs.collect(), Vec::new())?;
                } else if let Target::Standard(block, _) = &call.target {
                    self.saw(&format!("block {}", block.name()));
                    let V::List(mut members) = self.get(&this, ty) else {
                        panic!("an instance");
                    };
                    if let Target::Standard(Block::Alarm, place) = &call.target {
                        let needs_ack = self.needs_ack(place);
                        self.saw(&format!("an alarm with NeedsAck {needs_ack}"));
                        blocks::alarm(&mut members, self.now, needs_ack);
                    } else {
                        blocks::run(*block, &mut members, self.now);
                    }
                    self.set(&this, V::List(members));
                }
                let V::List(values) = self.get(&this, ty) else {
                    panic!("an instance");
                };
                return self.outputs(call, values, &outputs);
            }
            _ => panic!("a call without an instance"),
        };
        let outputs: Vec<usize> = call.outputs.iter().map(|o| o.variable as usize).collect();
        self.outputs(call, after, &outputs)
    }

    /// `from` has the position of each output in `after`.
    fn outputs(&mut self, call: &'a Call, after: Vec<V>, from: &[usize]) -> Result<Option<V>> {
        for (output, from) in call.outputs.iter().zip(from) {
            self.saw(&format!("output {}", self.type_name(output.ty)));
            let before = self.calls;
            let value = after[*from].clone();
            let to = if output.to.bit.is_some() {
                TypeId::BOOL
            } else {
                output.to.ty
            };
            let value = self.convert(value, output.ty, to);
            self.write(&output.to, value)?;
            if self.calls > before && call.outputs.len() > 1 {
                self.saw("a call in an index behind =>");
            }
        }
        Ok(after.into_iter().next())
    }

    // Values

    /// R-5.1.1 and R-5.1.3.
    fn convert(&mut self, value: V, from: TypeId, to: TypeId) -> V {
        if from == to {
            return value;
        }
        self.saw(&format!(
            "convert {} to {}",
            self.type_name(from),
            self.type_name(to)
        ));
        match (value, self.checked.types.get(to)) {
            (V::Int(value), Type::Elementary(Elementary::Real)) => V::Real(value as f32),
            (V::Int(value), Type::Elementary(Elementary::Lreal)) => V::Lreal(value as f64),
            (V::Real(value), Type::Elementary(Elementary::Lreal)) => V::Lreal(value.into()),
            (V::Text(mut text), Type::Text(max)) => {
                text.truncate(usize::from(*max));
                V::Text(text)
            }
            (value, _) => value,
        }
    }

    pub fn value(&mut self, e: &'a Expression) -> Result<V> {
        Ok(match &e.kind {
            ExpressionKind::Const(value) => {
                self.saw("constant");
                if matches!(self.checked.types.get(e.ty), Type::Interface(_)) {
                    self.saw("NULL");
                    V::Link(None)
                } else {
                    single(value)
                }
            }
            ExpressionKind::Load(place) => self.read(place)?,
            ExpressionKind::Link(place) => {
                self.saw("interface link");
                let target = self.place(place)?;
                let block = target.block.expect("an instance for interface link");
                let root = match target.root {
                    Root::Global(i) => LinkRoot::Global(i),
                    Root::Main(i) => LinkRoot::Program(self.main_pou(), i),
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
                self.saw("interface cast");
                let value = self.value(inner)?;
                let Type::Interface(target) = self.checked.types.get(e.ty) else {
                    panic!("cast to non-interface");
                };
                match value {
                    V::Link(Some(link))
                        if self.checked.is_a(PouId(link.block as u32), target.pou) =>
                    {
                        self.saw("interface cast succeeded");
                        V::Link(Some(link))
                    }
                    V::Link(_) => {
                        self.saw("interface cast gave NULL");
                        V::Link(None)
                    }
                    other => panic!("cast of {other:?}"),
                }
            }
            ExpressionKind::Negate(inner) => {
                let value = self.value(inner)?;
                self.saw(&format!("negate {}", self.type_name(e.ty)));
                match value {
                    V::Real(value) => V::Real(-value),
                    V::Lreal(value) => V::Lreal(-value),
                    V::Int(value) => V::Int(wrap(-value, self.elementary(e.ty))),
                    other => panic!("- with {other:?}"),
                }
            }
            ExpressionKind::Not(inner) => {
                let value = self.value(inner)?;
                self.saw(&format!("not {}", self.type_name(e.ty)));
                match value {
                    V::Bool(value) => V::Bool(!value),
                    V::Int(value) => V::Int(wrap(!value, self.elementary(e.ty))),
                    other => panic!("NOT with {other:?}"),
                }
            }
            ExpressionKind::Convert(inner) => {
                let value = self.value(inner)?;
                self.convert(value, inner.ty, e.ty)
            }
            ExpressionKind::ConvertTo(inner) => {
                let value = self.value(inner)?;
                let (from, to) = (self.type_name(inner.ty), self.type_name(e.ty));
                self.saw(&format!("{from}_TO_{to}"));
                let from = self.checked.types.elementary(inner.ty);
                standard::convert(value, from, self.checked.types.elementary(e.ty))
            }
            ExpressionKind::Call(call) => self.call(call)?.expect("a result"),
            ExpressionKind::Chain { first, rest } => {
                let mut left = self.value(first)?;
                let mut ty = first.ty;
                for link in rest {
                    left = self.link(left, ty, link)?;
                    ty = link.ty;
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
                let has_type = FUNCTIONS
                    .iter()
                    .any(|f| f.function == *function && f.allowed != Allowed::Nothing);
                // The number `N` or `K` isn't of the common type.
                let ty = match function {
                    Function::Shl | Function::Shr | Function::Rol | Function::Ror => e.ty,
                    _ => arguments.last().map_or(e.ty, |a| a.ty),
                };
                self.saw(&match has_type {
                    true => format!("{function:?} of {}", self.type_name(ty)),
                    false => format!("{function:?}"),
                });
                if !evaluate.is_sorted() {
                    self.saw("a standard function with another order");
                }
                let values = values.into_iter().map(|v| v.expect("a value")).collect();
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
        self.checked
            .types
            .elementary(ty)
            .expect("an elementary type")
    }

    fn link(&mut self, left: V, left_ty: TypeId, link: &'a Link) -> Result<V> {
        let name = |i: &Self| format!("{:?} of {}", link.op, i.type_name(left_ty));
        // The right side only when it counts (R-6.7.1).
        if let (V::Bool(left), Operation::And | Operation::Or) = (&left, link.op) {
            if *left == (link.op == Operation::Or) {
                self.saw("the right side is left out");
                return Ok(V::Bool(*left));
            }
        }
        let right = self.value(&link.right)?;
        self.saw(&name(self));
        use Operation::*;
        Ok(match (left, link.op, right) {
            (V::Int(_), Divide | Mod, V::Int(0)) => {
                return self.stop("F0002: division by zero", link.span);
            }
            (V::Bool(a), op, V::Bool(b)) => V::Bool(match op {
                And | Or => b,
                Xor | NotEqual => a != b,
                Equal => a == b,
                _ => panic!("{op:?} with BOOL"),
            }),
            (V::Int(a), Add, V::Int(b)) => V::Int(wrap(a + b, self.elementary(link.ty))),
            (V::Int(a), Subtract, V::Int(b)) => V::Int(wrap(a - b, self.elementary(link.ty))),
            // Two ULINT can need more than 128 bits. The low 64 stay right.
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

    // Looking at the result

    /// Every variable with a path and a single value.
    pub fn leaves(&self) -> BTreeMap<String, V> {
        let mut leaves = BTreeMap::new();
        let program = &self.checked.pous[self.main_pou()];
        let globals = self.checked.globals.iter().enumerate();
        let globals = globals.map(|(i, v)| (v, Root::Global(i), v.name.clone()));
        let main = program.variables.iter().enumerate();
        let main = main.map(|(i, v)| (v, Root::Main(i), format!("{}.{}", program.name, v.name)));
        for (variable, root, name) in globals.chain(main) {
            if variable.class != Class::Var {
                continue;
            }
            let from = Ref {
                root: variable.at.map_or(root, Root::Io),
                path: Vec::new(),
                name: String::new(),
                block: None,
            };
            self.leaf(variable.ty, self.get(&from, variable.ty), name, &mut leaves);
        }
        leaves
    }

    fn leaf(&self, ty: TypeId, value: V, name: String, leaves: &mut BTreeMap<String, V>) {
        let V::List(list) = value else {
            leaves.insert(name, value);
            return;
        };
        match self.checked.types.get(ty) {
            Type::Structure(structure) => {
                for (member, value) in structure.members.iter().zip(list) {
                    self.leaf(member.ty, value, format!("{name}.{}", member.name), leaves);
                }
            }
            Type::Block(pou, _) => {
                let variables = &self.checked.pous[pou.0 as usize].variables;
                for (variable, value) in variables.iter().zip(list) {
                    if matches!(variable.class, Class::Var | Class::Input | Class::Output) {
                        self.leaf(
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
                    self.leaf(
                        *element,
                        value,
                        format!("{name}[{}]", names.join(",")),
                        leaves,
                    );
                }
            }
            _ => panic!("a list of a single value"),
        }
    }

    /// Changes an INT of the PROGRAM between two scans.
    pub fn set_main(&mut self, name: &str, value: i128) {
        let variables = &self.checked.pous[self.main_pou()].variables;
        let i = variables
            .iter()
            .position(|v| v.name == name)
            .expect("the variable");
        self.main[i] = V::Int(value);
    }
}

fn single(value: &Value) -> V {
    match value {
        Value::Bool(value) => V::Bool(*value),
        Value::Int(value) => V::Int(*value),
        Value::Real(value) => V::Real(*value),
        Value::Lreal(value) => V::Lreal(*value),
        Value::Text(value) => V::Text(value.clone()),
    }
}
