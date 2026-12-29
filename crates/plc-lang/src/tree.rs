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

/// The result of the checker. When there were errors, it isn't complete and can't be used for
/// instructions.
#[derive(Clone, Debug)]
pub struct Checked {
    pub types: TypeTable,
    /// In the order of the files and declarations, with the constants.
    pub globals: Vec<Variable>,
    pub pous: Vec<Pou>,
    /// All POUs, each behind those that it calls. The PROGRAM is the last.
    pub order: Vec<PouId>,
}

#[derive(Clone, Debug)]
pub struct Pou {
    pub kind: PouKind,
    pub name: String,
    pub file: FileId,
    /// The name in the source.
    pub span: Span,
    /// The type of an instance, for a FUNCTION_BLOCK.
    pub block: Option<TypeId>,
    /// In the order of declaration. The result of a FUNCTION is the first.
    pub variables: Vec<Variable>,
    /// The POUs that it calls, each once.
    pub calls: Vec<PouId>,
    pub body: Vec<Statement>,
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
    /// A block of the program, with its instance.
    Block(PouId, Place),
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
