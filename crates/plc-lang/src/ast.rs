//! The syntax tree of one file.
//!
//! It has everything as written. Whether a name exists or a type fits is not known yet. A part
//! that could not be read is `Bad`, with the proof that this has an error, so nothing else
//! complains about it.
//!
//! Comments aren't in the tree. A comment belongs to the node whose span is around it; the
//! tokens of the file have them all.

use plc_vm::Elementary;

pub use super::literal::{Address, Literal};
use super::reported::{Outcome, Reported};
use super::source::Span;

/// Something with its place in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Node<T> {
    pub value: T,
    pub span: Span,
}

/// A name as written, without the `#` or quotes of SCL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub text: Box<str>,
    pub span: Span,
    /// It is written in a way that has an error, as `#name` or with a foreign letter.
    pub wrong: Option<Reported>,
}

/// Contextual modifiers on FUNCTION_BLOCK, METHOD, PROPERTY, GET and SET (R-17.1.10).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Modifier {
    Public,
    Private,
    Protected,
    Internal,
    Override,
    Final,
    Abstract,
}

impl Modifier {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Public => "PUBLIC",
            Self::Private => "PRIVATE",
            Self::Protected => "PROTECTED",
            Self::Internal => "INTERNAL",
            Self::Override => "OVERRIDE",
            Self::Final => "FINAL",
            Self::Abstract => "ABSTRACT",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        if word.eq_ignore_ascii_case("PUBLIC") {
            Some(Self::Public)
        } else if word.eq_ignore_ascii_case("PRIVATE") {
            Some(Self::Private)
        } else if word.eq_ignore_ascii_case("PROTECTED") {
            Some(Self::Protected)
        } else if word.eq_ignore_ascii_case("INTERNAL") {
            Some(Self::Internal)
        } else if word.eq_ignore_ascii_case("OVERRIDE") {
            Some(Self::Override)
        } else if word.eq_ignore_ascii_case("FINAL") {
            Some(Self::Final)
        } else if word.eq_ignore_ascii_case("ABSTRACT") {
            Some(Self::Abstract)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Pou(Pou),
    Interface(Interface),
    /// `TYPE ... END_TYPE`.
    Types(Vec<TypeDecl>),
    /// A section outside a POU. The checker accepts only `VAR_GLOBAL`.
    Section(Section),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    pub name: Name,
    pub extends: Vec<Name>,
    pub methods: Vec<Method>,
    pub properties: Vec<Property>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PouKind {
    Program,
    FunctionBlock,
    Function,
    Interface,
}

impl PouKind {
    /// The keyword.
    pub const fn text(self) -> &'static str {
        match self {
            Self::Program => "PROGRAM",
            Self::FunctionBlock => "FUNCTION_BLOCK",
            Self::Function => "FUNCTION",
            Self::Interface => "INTERFACE",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pou {
    pub kind: PouKind,
    pub modifiers: Vec<Node<Modifier>>,
    pub name: Name,
    /// Type of the result of a FUNCTION.
    pub result: Option<Node<TypeExpr>>,
    pub extends: Option<Name>,
    pub implements: Vec<Name>,
    pub sections: Vec<Section>,
    pub methods: Vec<Method>,
    pub properties: Vec<Property>,
    pub body: Vec<Node<Stmt>>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Method {
    pub modifiers: Vec<Node<Modifier>>,
    pub name: Name,
    pub result: Option<Node<TypeExpr>>,
    pub sections: Vec<Section>,
    pub body: Vec<Node<Stmt>>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub modifiers: Vec<Node<Modifier>>,
    pub name: Name,
    pub ty: Node<TypeExpr>,
    pub accessors: Vec<Accessor>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AccessorKind {
    Get,
    Set,
}

impl AccessorKind {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Set => "SET",
        }
    }

    pub const fn end_text(self) -> &'static str {
        match self {
            Self::Get => "END_GET",
            Self::Set => "END_SET",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Accessor {
    pub kind: AccessorKind,
    pub modifiers: Vec<Node<Modifier>>,
    pub sections: Vec<Section>,
    pub body: Vec<Node<Stmt>>,
    /// The `GET` or `SET` word.
    pub keyword: Span,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Var,
    Input,
    Output,
    InOut,
    Temp,
    Global,
    External,
}

impl SectionKind {
    /// The keyword.
    pub const fn text(self) -> &'static str {
        match self {
            Self::Var => "VAR",
            Self::Input => "VAR_INPUT",
            Self::Output => "VAR_OUTPUT",
            Self::InOut => "VAR_IN_OUT",
            Self::Temp => "VAR_TEMP",
            Self::Global => "VAR_GLOBAL",
            Self::External => "VAR_EXTERNAL",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub kind: SectionKind,
    /// The words behind the keyword, when they are there.
    pub constant: Option<Span>,
    pub retain: Option<Span>,
    pub declarations: Vec<Declaration>,
    /// The keyword.
    pub keyword: Span,
    pub span: Span,
}

/// `a, b : INT := 5;`, also a member of a structure.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub names: Vec<Name>,
    pub at: Option<Node<Outcome<Address>>>,
    pub ty: Node<TypeExpr>,
    pub start: Option<Node<Start>>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeDecl {
    pub name: Name,
    pub body: TypeBody,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeBody {
    /// Another name for a type, with its own start value if given.
    Alias {
        ty: Node<TypeExpr>,
        start: Option<Node<Start>>,
    },
    Enumeration {
        values: Vec<EnumValue>,
        start: Option<Name>,
    },
    Structure {
        members: Vec<Declaration>,
    },
    Bad(Reported),
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumValue {
    pub name: Name,
    pub number: Option<Node<Expr>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeExpr {
    Elementary(Elementary),
    /// `STRING` or `STRING[n]`.
    Text(Option<Box<Node<Expr>>>),
    Array {
        bounds: Vec<(Node<Expr>, Node<Expr>)>,
        element: Box<Node<TypeExpr>>,
    },
    Name(Name),
    Bad(Reported),
}

/// What stands behind `:=` in a declaration.
#[derive(Clone, Debug, PartialEq)]
pub enum Start {
    Value(Expr),
    /// `[1, 3(0)]`.
    List(Vec<StartItem>),
    /// `(Run := TRUE)`.
    Members(Vec<(Name, Node<Start>)>),
    Bad(Reported),
}

#[derive(Clone, Debug, PartialEq)]
pub struct StartItem {
    /// The `3` of `3(0)`: a number or the name of a constant.
    pub count: Option<Node<Expr>>,
    pub value: Node<Start>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Minus,
    Plus,
    Not,
}

impl UnaryOp {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Minus => "-",
            Self::Plus => "+",
            Self::Not => "NOT",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Power,
    Times,
    Divide,
    Mod,
    Plus,
    Minus,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
    Equal,
    NotEqual,
    And,
    Xor,
    Or,
}

impl BinaryOp {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Power => "**",
            Self::Times => "*",
            Self::Divide => "/",
            Self::Mod => "MOD",
            Self::Plus => "+",
            Self::Minus => "-",
            Self::Less => "<",
            Self::Greater => ">",
            Self::LessEqual => "<=",
            Self::GreaterEqual => ">=",
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::And => "AND",
            Self::Xor => "XOR",
            Self::Or => "OR",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Literal(Literal),
    Null,
    Address(Address),
    /// `Mode#Auto`.
    EnumValue(Name, Name),
    /// `Mode.Auto` too: only the checker knows that `Mode` is a type.
    Variable(Variable),
    Unary(Node<UnaryOp>, Box<Node<Expr>>),
    /// Operators of one priority, from left to right.
    Chain {
        first: Box<Node<Expr>>,
        rest: Vec<(Node<BinaryOp>, Node<Expr>)>,
    },
    Brackets(Box<Node<Expr>>),
    Call(Box<Call>),
    Bad(Reported),
}

/// What a variable path starts with: a name, `THIS`, or `SUPER`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VarBase {
    Name(Name),
    This(Span),
    Super(Span),
}

impl VarBase {
    pub fn span(&self) -> Span {
        match self {
            Self::Name(name) => name.span,
            Self::This(span) | Self::Super(span) => *span,
        }
    }

    pub fn name(&self) -> Option<&Name> {
        match self {
            Self::Name(name) => Some(name),
            Self::This(_) | Self::Super(_) => None,
        }
    }
}

/// `a.b[i].3`, `THIS^.Name`, `SUPER^.Start`, `r^`.
#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub base: VarBase,
    pub steps: Vec<Node<Step>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Member(Name),
    /// `.3` or `.%X3`. Too large for `u32` is `u32::MAX`.
    Bit(u32),
    Index(Vec<Node<Expr>>),
    /// `^`.
    Deref,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// A function, or an instance, which may be an element of an array.
    pub target: Variable,
    pub arguments: Vec<Argument>,
    /// The closing bracket.
    pub close: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Argument {
    /// With `:=` or `=>`.
    pub name: Option<Name>,
    /// `Q => c`.
    pub is_output: bool,
    pub value: Node<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    /// The target is a `Variable`, an `Address` or `Bad`.
    Assign {
        target: Node<Expr>,
        value: Node<Expr>,
    },
    /// `h ?= d;` (R-18.2.6, R-19.2.3).
    Cast {
        target: Node<Expr>,
        value: Node<Expr>,
    },
    Call(Call),
    If {
        /// `IF` and every `ELSIF`.
        branches: Vec<(Node<Expr>, Vec<Node<Stmt>>)>,
        otherwise: Option<Vec<Node<Stmt>>>,
    },
    Case {
        selector: Node<Expr>,
        branches: Vec<CaseBranch>,
        otherwise: Option<Vec<Node<Stmt>>>,
    },
    For {
        /// As written; the checker accepts only a simple name.
        variable: Node<Expr>,
        from: Node<Expr>,
        to: Node<Expr>,
        by: Option<Node<Expr>>,
        body: Vec<Node<Stmt>>,
    },
    While {
        condition: Node<Expr>,
        body: Vec<Node<Stmt>>,
    },
    Repeat {
        body: Vec<Node<Stmt>>,
        until: Node<Expr>,
    },
    Exit,
    Continue,
    Return,
    Empty,
    Bad(Reported),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CaseBranch {
    pub labels: Vec<Label>,
    pub body: Vec<Node<Stmt>>,
}

/// `5` or `5..7`.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub low: Node<Expr>,
    pub high: Option<Node<Expr>>,
}
