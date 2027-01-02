//! The checked program: every name is found, every value has a type, and every conversion is
//! written out. The emitter makes instructions of it and decides nothing about types.

use plc_vm::{AlarmClass, Block};

use super::ast::PouKind;
use super::literal::{Address, Value};
use super::source::{FileId, Span};
use super::stdlib::Function;
use super::types::{Start, TypeId, TypeTable};

/// Position in [`Checked::pous`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PouId(pub u32);

/// Position in [`Checked::families`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FamilyId(pub u32);

/// A virtual dispatch family: one for each method, `GET`, `SET`, or polymorphic body.
#[derive(Clone, Debug)]
pub struct FamilyInfo {
    /// Block POU where this family was introduced.
    pub root: PouId,
    pub name: String,
    /// Concrete versions belonging to this family: `(block_pou, callable_pou)`.
    pub versions: Vec<(PouId, PouId)>,
}

/// What kind of callable a [`Pou`] represents.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PouRole {
    /// A top-level PROGRAM, FUNCTION, or FUNCTION_BLOCK body.
    TopLevel,
    /// A `METHOD` of `owner`.
    Method { owner: PouId, family: FamilyId },
    /// The `GET` accessor of a `PROPERTY` of `owner`.
    PropertyGet { owner: PouId, family: FamilyId },
    /// The `SET` accessor of a `PROPERTY` of `owner`.
    PropertySet { owner: PouId, family: FamilyId },
}

/// The result of the checker. When there were errors, it isn't complete and can't be used for
/// instructions.
#[derive(Clone, Debug)]
pub struct Checked {
    pub types: TypeTable,
    /// In the order of the files and declarations, with the constants.
    pub globals: Vec<Variable>,
    pub pous: Vec<Pou>,
    /// Virtual dispatch families (methods, property accessors, polymorphic bodies).
    pub families: Vec<FamilyInfo>,
    /// All POUs, each behind those that it calls with one known version. A call of a POU that
    /// doesn't stand before the caller goes through a table. The PROGRAMs are last.
    pub order: Vec<PouId>,
    /// For each PROGRAM, by its position: itself and all POUs that it calls, directly or through
    /// others, with the versions of the blocks that it uses (R-17.5.3). Empty for other POUs.
    pub reached: Vec<Vec<PouId>>,
    /// The blocks that have an instance in the program.
    pub instances: Vec<PouId>,
    /// The calls through a `VAR_IN_OUT` that can come back to their own POU (R-17.6.2): the first
    /// one of each POU to each method or body.
    pub comes_back: Vec<(PouId, Span)>,
    /// Whether any call path can recurse dynamically through `VAR_IN_OUT` / interfaces (R-17.6.2).
    pub has_dynamic_recursion: bool,
}

#[derive(Clone, Debug)]
pub struct Pou {
    pub kind: PouKind,
    pub role: PouRole,
    pub name: String,
    pub file: FileId,
    /// The name in the source.
    pub span: Span,
    /// The type of an instance, for a FUNCTION_BLOCK.
    pub block: Option<TypeId>,
    /// The base block POU, for a FUNCTION_BLOCK with `EXTENDS`.
    pub extends: Option<PouId>,
    /// All interfaces implemented by this FUNCTION_BLOCK (or extended by this INTERFACE),
    /// including through `EXTENDS` of blocks and interfaces.
    pub implements: Vec<PouId>,
    pub is_abstract: bool,
    pub is_final: bool,
    /// Virtual dispatch family for the body of a FUNCTION_BLOCK, if called polymorphically.
    pub body_family: Option<FamilyId>,
    /// Number of leading entries in `variables` inherited from base blocks (for a derived FB).
    pub inherited_vars: usize,
    /// In the order of declaration. The result of a FUNCTION/METHOD/GET is the first; for a
    /// derived FUNCTION_BLOCK, inherited variables of ancestors come first.
    pub variables: Vec<Variable>,
    pub body: Vec<Statement>,
}

impl Checked {
    /// How people call it: `Motor`, `Motor.Start`, `Motor.Speed.GET`.
    pub fn full_name(&self, pou: PouId) -> String {
        let pou = &self.pous[pou.0 as usize];
        let (owner, end) = match pou.role {
            PouRole::TopLevel => return pou.name.clone(),
            PouRole::Method { owner, .. } => (owner, ""),
            PouRole::PropertyGet { owner, .. } => (owner, ".GET"),
            PouRole::PropertySet { owner, .. } => (owner, ".SET"),
        };
        format!("{}.{}{end}", self.pous[owner.0 as usize].name, pou.name)
    }

    /// The block that `THIS` is in this POU: itself, or that of a method. `None` outside a block.
    pub fn owner(&self, pou: usize) -> Option<PouId> {
        match self.pous[pou].role {
            PouRole::TopLevel => self.pous[pou].block.map(|_| PouId(pou as u32)),
            PouRole::Method { owner, .. }
            | PouRole::PropertyGet { owner, .. }
            | PouRole::PropertySet { owner, .. } => Some(owner),
        }
    }

    /// Whether `block` is `base`, extends it, or implements it (directly or through others).
    pub fn is_a(&self, block: PouId, base: PouId) -> bool {
        if self.pous[block.0 as usize].implements.contains(&base) {
            return true;
        }
        let mut next = Some(block);
        while let Some(block) = next {
            if block == base {
                return true;
            }
            next = self.pous[block.0 as usize].extends;
        }
        false
    }

    /// Where a parameter of one version stands in another one. Their sections may have another
    /// order, and a block that extends another one has more variables.
    pub fn parameter_in(&self, from: usize, variable: u32, to: usize) -> Option<u32> {
        if from == to {
            return Some(variable);
        }
        let of = self.pous[from].variables.get(variable as usize)?;
        if of.class == Class::Result {
            return Some(0);
        }
        let mut all = self.pous[to].variables.iter();
        let found = all.position(|v| v.class == of.class && v.name.eq_ignore_ascii_case(&of.name));
        found.map(|i| i as u32)
    }
}

/// Every call in these statements, also those in expressions and indexes.
pub fn each_call<'a>(body: &'a [Statement], found: &mut dyn FnMut(&'a Call)) {
    for statement in body {
        match &statement.kind {
            StatementKind::Assign { to, value } => {
                calls_in_place(to, found);
                calls_in(value, found);
            }
            StatementKind::Call(call) => calls_in_call(call, found),
            StatementKind::Evaluate(value) => calls_in(value, found),
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for (condition, body) in branches {
                    calls_in(condition, found);
                    each_call(body, found);
                }
                each_call(otherwise, found);
            }
            StatementKind::Case {
                selector,
                branches,
                otherwise,
            } => {
                calls_in(selector, found);
                branches.iter().for_each(|b| each_call(&b.body, found));
                each_call(otherwise, found);
            }
            StatementKind::For {
                from, to, by, body, ..
            } => {
                [from, to, by].into_iter().for_each(|e| calls_in(e, found));
                each_call(body, found);
            }
            StatementKind::While {
                condition: value,
                body,
            }
            | StatementKind::Repeat { body, until: value } => {
                calls_in(value, found);
                each_call(body, found);
            }
            StatementKind::Exit | StatementKind::Continue | StatementKind::Return => {}
        }
    }
}

fn calls_in_place<'a>(place: &'a Place, found: &mut dyn FnMut(&'a Call)) {
    for step in &place.steps {
        if let Step::Index(indexes) = step {
            indexes.iter().for_each(|index| calls_in(index, found));
        }
    }
}

fn calls_in_call<'a>(call: &'a Call, found: &mut dyn FnMut(&'a Call)) {
    found(call);
    match &call.target {
        Target::Function(_) | Target::SuperBody(_) => {}
        Target::Block(_, place)
        | Target::VirtualBlock { place, .. }
        | Target::Method { place, .. }
        | Target::Standard(_, place) => calls_in_place(place, found),
    }
    for argument in &call.arguments {
        match argument {
            Argument::Input { value, .. } => calls_in(value, found),
            Argument::InOut { place, .. } => calls_in_place(place, found),
        }
    }
    for output in &call.outputs {
        calls_in_place(&output.to, found);
    }
}

fn calls_in<'a>(e: &'a Expression, found: &mut dyn FnMut(&'a Call)) {
    match &e.kind {
        ExpressionKind::Const(_) => {}
        ExpressionKind::Load(place) | ExpressionKind::Link(place) => calls_in_place(place, found),
        ExpressionKind::Negate(inner)
        | ExpressionKind::Not(inner)
        | ExpressionKind::Convert(inner)
        | ExpressionKind::ConvertTo(inner)
        | ExpressionKind::Cast(inner) => calls_in(inner, found),
        ExpressionKind::Chain { first, rest } => {
            calls_in(first, found);
            rest.iter().for_each(|link| calls_in(&link.right, found));
        }
        ExpressionKind::Call(call) => calls_in_call(call, found),
        ExpressionKind::Standard { arguments, .. } => {
            arguments.iter().for_each(|a| calls_in(a, found));
        }
    }
}

#[derive(Clone, Debug)]
pub struct Variable {
    pub name: String,
    pub ty: TypeId,
    pub class: Class,
    /// Declared as RETAIN.
    pub retain: bool,
    pub start: Start,
    /// For a variable of type `ALARM`.
    pub alarm: Option<Alarm>,
    pub at: Option<Address>,
    pub file: FileId,
    pub span: Span,
}

/// The properties of an `ALARM` (R-9.10.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alarm {
    pub class: AlarmClass,
    pub needs_ack: bool,
    pub text: String,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    /// Keeps its value, except in a FUNCTION.
    Var,
    Temp,
    Input,
    Output,
    InOut,
    /// The result of a FUNCTION. It has the name of the function.
    Result,
    /// Never changes. When it is a single value or a string, it is in the instructions as
    /// `Const`; only structures and arrays need memory.
    Constant,
}

#[derive(Clone, Debug)]
pub struct Expression {
    pub ty: TypeId,
    pub kind: ExpressionKind,
    /// In the file of the POU. For an operation, the place of the operator.
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExpressionKind {
    Const(Value),
    Load(Place),
    /// `-` and `NOT`.
    Negate(Box<Expression>),
    Not(Box<Expression>),
    /// From left to right. A list and not a tree, because it can be very long.
    Chain {
        first: Box<Expression>,
        rest: Vec<Link>,
    },
    /// A conversion that happens by itself, from the type of the value to the type of this.
    Convert(Box<Expression>),
    /// A conversion function such as `DINT_TO_INT`, `Mode_TO_INT`.
    ConvertTo(Box<Expression>),
    /// The 8-byte interface value pointing to an instance (`AS_BLOCK` + `TO_REF`).
    Link(Place),
    /// Runtime interface cast (`h ?= d` is `Assign { to: h, value: Cast(d) }`).
    Cast(Box<Expression>),
    /// A FUNCTION of the program with a result.
    Call(Box<Call>),
    /// The arguments are in the order of the parameters, whatever the order in the source. They
    /// have the types that [`Function`] needs. `evaluate` has their numbers in the order of the
    /// source.
    Standard {
        function: Function,
        arguments: Vec<Expression>,
        evaluate: Vec<u32>,
    },
}

/// An operator and its right side.
#[derive(Clone, Debug)]
pub struct Link {
    pub op: Operation,
    pub right: Expression,
    /// The type of the value so far, with this operation.
    pub ty: TypeId,
    /// The operator.
    pub span: Span,
}

/// Both sides have the same type, except for the last ones.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Add,
    Subtract,
    /// Also TIME with LINT and LINT with TIME.
    Multiply,
    /// Also TIME by LINT.
    Divide,
    Mod,
    Power,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    /// With BOOL the right side is only evaluated when it counts (R-6.7.1).
    And,
    Or,
    Xor,
    /// TIME by LREAL, R-6.5.3.
    TimeTimesReal,
    RealTimesTime,
    TimeByReal,
}

/// Something with an address.
#[derive(Clone, Debug)]
pub struct Place {
    pub base: Base,
    pub steps: Vec<Step>,
    /// A single bit of it. The type is then BOOL.
    pub bit: Option<u8>,
    /// Without the bit.
    pub ty: TypeId,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Base {
    /// Position in [`Checked::globals`].
    Global(u32),
    /// Position in [`Pou::variables`]. The class tells where it is.
    Local(u32),
    /// A `VAR` of another PROGRAM: `(pou, variable)` (R-16.1.5). Read-only outside its PROGRAM.
    Program(PouId, u32),
    /// An address without a name. For a bit, [`Place::bit`] is `None` and the type BOOL.
    Io(Address),
    /// The current block instance (`THIS`), used inside methods/properties to reach block
    /// members (`steps = [Member(i), ...]`) or pass `THIS` as a `VAR_IN_OUT` / call target.
    This,
}

#[derive(Clone, Debug)]
pub enum Step {
    /// Position of the member of a structure, of the variable of a block of the program, or of
    /// the member of a standard block.
    Member(u32),
    /// One LINT for each dimension.
    Index(Vec<Expression>),
}

#[derive(Clone, Debug)]
pub struct Call {
    pub target: Target,
    /// In the order of the source. Inputs of a FUNCTION that are missing get their start value.
    pub arguments: Vec<Argument>,
    /// `=>`, in the order of the source.
    pub outputs: Vec<Output>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Target {
    Function(PouId),
    /// A block of the program, with its instance (statically dispatched).
    Block(PouId, Place),
    /// A block body called polymorphically through a `VAR_IN_OUT` (R-17.5.1).
    VirtualBlock {
        family: FamilyId,
        block: PouId,
        place: Place,
    },
    /// `SUPER()` in a derived block's body: calls `base`'s body on `THIS` (R-17.3.4).
    SuperBody(PouId),
    /// A method or property `GET`/`SET` call (section 18 of `docs/design/language.md`).
    /// `version` is `Some(pou)` when statically known, and `None` for virtual dispatch.
    /// `declared` is the version that the type of the instance has, also when it is abstract: the
    /// positions of the parameters are those of it. All versions have the same parameters.
    Method {
        family: FamilyId,
        version: Option<PouId>,
        declared: PouId,
        place: Place,
    },
    Standard(Block, Place),
}

/// `variable` is the position of the parameter: in [`Pou::variables`], or in the members of a
/// standard block.
#[derive(Clone, Debug)]
pub enum Argument {
    Input { variable: u32, value: Expression },
    InOut { variable: u32, place: Place },
}

#[derive(Clone, Debug)]
pub struct Output {
    pub variable: u32,
    /// The type of the output. It converts to that of `to`.
    pub ty: TypeId,
    pub to: Place,
}

#[derive(Clone, Debug)]
pub struct Statement {
    pub kind: StatementKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StatementKind {
    /// The value has the type of the place.
    Assign {
        to: Place,
        value: Expression,
    },
    /// A FUNCTION or an instance.
    Call(Call),
    /// A standard function whose result nobody uses.
    Evaluate(Expression),
    If {
        branches: Vec<(Expression, Vec<Statement>)>,
        otherwise: Vec<Statement>,
    },
    Case {
        selector: Expression,
        branches: Vec<CaseBranch>,
        otherwise: Vec<Statement>,
    },
    For {
        /// Position in [`Pou::variables`].
        variable: u32,
        from: Expression,
        to: Expression,
        /// A LINT.
        by: Expression,
        body: Vec<Statement>,
    },
    While {
        condition: Expression,
        body: Vec<Statement>,
    },
    Repeat {
        body: Vec<Statement>,
        until: Expression,
    },
    Exit,
    Continue,
    Return,
}

#[derive(Clone, Debug)]
pub struct CaseBranch {
    /// Both ends belong to it. No value is in two branches.
    pub ranges: Vec<(i128, i128)>,
    pub body: Vec<Statement>,
}
