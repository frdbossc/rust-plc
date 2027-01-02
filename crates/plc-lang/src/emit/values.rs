//! Single values: numbers, bit strings, BOOL, TIME and enumerations. Each leaves one value on
//! the stack.

use plc_vm::{Cmp, Elementary, IntType, Math1, Math2, Math3, MemType, Op};

use super::places::{mem_type, Spot};
use super::texts::Text;
use super::Emitter;
use crate::consts::integer_value;
use crate::layout::bits;
use crate::literal::Value;
use crate::stdlib::Function;
use crate::tree::{Expression, ExpressionKind, Link, Operation, Place, Step};
use crate::types::{Type, TypeId};

/// Nanoseconds in a millisecond, the unit of a TIME as a number.
const MILLISECOND: i64 = 1_000_000;

/// An argument of a standard function.
#[derive(Copy, Clone)]
pub enum Argument<'a> {
    /// Still to evaluate.
    Expression(&'a Expression),
    /// Already evaluated, because the order in the source is another one.
    Value(Spot, TypeId),
    Text(Text),
}

impl<'a> Argument<'a> {
    /// Whether evaluating it calls a FUNCTION of the program.
    pub fn has_call(self) -> bool {
        match self {
            Self::Expression(e) => has_call(e),
            Self::Value(..) | Self::Text(_) => false,
        }
    }
}

/// Every part of an expression, also those of indexes, until `found` says true.
fn any(e: &Expression, found: &mut dyn FnMut(&Expression) -> bool) -> bool {
    if found(e) {
        return true;
    }
    match &e.kind {
        ExpressionKind::Const(_) => false,
        ExpressionKind::Load(place) | ExpressionKind::Link(place) => any_index(place, found),
        ExpressionKind::Negate(inner)
        | ExpressionKind::Not(inner)
        | ExpressionKind::Convert(inner)
        | ExpressionKind::ConvertTo(inner)
        | ExpressionKind::Cast(inner) => any(inner, found),
        ExpressionKind::Chain { first, rest } => {
            any(first, found) || rest.iter().any(|link| any(&link.right, found))
        }
        // Nobody looks inside: a call alone decides.
        ExpressionKind::Call(_) => false,
        ExpressionKind::Standard { arguments, .. } => arguments.iter().any(|a| any(a, found)),
    }
}

fn any_index(place: &Place, found: &mut dyn FnMut(&Expression) -> bool) -> bool {
    place.steps.iter().any(|step| match step {
        Step::Member(_) => false,
        Step::Index(indexes) => indexes.iter().any(|index| any(index, found)),
    })
}

fn is_call(e: &Expression) -> bool {
    matches!(e.kind, ExpressionKind::Call(_))
}

pub fn has_call(e: &Expression) -> bool {
    any(e, &mut is_call)
}

/// Whether an index of the place calls a FUNCTION of the program.
pub fn place_has_call(place: &Place) -> bool {
    any_index(place, &mut is_call)
}

/// Whether evaluating the expression reads something for which `reads` says true. It has no
/// calls.
pub fn reads(e: &Expression, reads: &mut dyn FnMut(&Place) -> bool) -> bool {
    any(e, &mut |e| match &e.kind {
        ExpressionKind::Load(place) => reads(place),
        _ => false,
    })
}

impl<'a> Emitter<'a> {
    /// Whether nobody can see when the expression is evaluated: it has no call of a FUNCTION
    /// and can't stop the program.
    pub fn is_plain(&self, e: &Expression) -> bool {
        let types = &self.checked.types;
        let is_constant = |e: &Expression| integer_value(types, e).is_some_and(|v| v != 0);
        !any(e, &mut |e| match &e.kind {
            ExpressionKind::Call(_) => true,
            ExpressionKind::Load(place) | ExpressionKind::Link(place) => {
                place.steps.iter().any(|step| match step {
                    Step::Member(_) => false,
                    Step::Index(indexes) => {
                        indexes.iter().any(|i| integer_value(types, i).is_none())
                    }
                })
            }
            ExpressionKind::Chain { rest, .. } => rest.iter().any(|link| {
                matches!(link.op, Operation::Divide | Operation::Mod)
                    && self.int_type(link.right.ty).is_some()
                    && !is_constant(&link.right)
            }),
            _ => false,
        })
    }

    pub fn push_value(&mut self, value: &Value) {
        match value {
            Value::Bool(value) => self.code.op(Op::PushB { value: *value }),
            Value::Int(_) => self.code.push_int(bits(value) as i64),
            Value::Real(value) => self.code.op(Op::PushF {
                bits: value.to_bits(),
            }),
            Value::Lreal(value) => self.code.push_lreal(*value),
            Value::Text(_) => self.broken(),
        }
    }

    /// Evaluates a single value and leaves it on the stack.
    pub fn value(&mut self, e: &'a Expression) {
        let mark = self.mark();
        match &e.kind {
            ExpressionKind::Const(value) => self.push_value(value),
            ExpressionKind::Load(place) => {
                let spot = self.spot(place);
                self.load(spot, e.ty);
            }
            ExpressionKind::Negate(inner) => {
                self.value(inner);
                self.math1(Math1::Neg, |ty| Op::Neg { ty }, e.ty);
            }
            ExpressionKind::Not(inner) => {
                self.value(inner);
                match self.int_type(e.ty) {
                    Some(ty) => self.code.op(Op::NotI { ty }),
                    None => self.code.op(Op::NotB),
                }
            }
            ExpressionKind::Chain { first, rest } => self.chain(first, rest),
            ExpressionKind::Convert(inner) => {
                self.value(inner);
                self.convert(inner.ty, e.ty);
            }
            ExpressionKind::ConvertTo(inner) => self.convert_to(inner, e.ty),
            ExpressionKind::Link(place) => {
                let spot = self.spot(place);
                self.push_instance(spot, place);
                self.code.op(Op::ToRef);
            }
            ExpressionKind::Cast(inner) => {
                self.value(inner);
                let Type::Interface(iface) = self.checked.types.get(e.ty) else {
                    return self.broken();
                };
                let Some(&kind) = self.interface_kinds.get(&iface.pou) else {
                    return self.broken();
                };
                self.code.op(Op::Cast { kind });
            }
            ExpressionKind::Call(call) => match self.call(call) {
                Some(result) => self.load(result, e.ty),
                None => self.broken(),
            },
            ExpressionKind::Standard {
                function,
                arguments,
                evaluate,
            } => {
                let arguments = self.arguments(arguments, evaluate);
                self.standard(*function, &arguments, e.ty);
            }
        }
        self.release(mark);
    }

    /// An instruction for integers and one for reals that do the same.
    fn math1(&mut self, math: Math1, int: impl Fn(IntType) -> Op, ty: TypeId) {
        match (self.elementary(ty), self.int_type(ty)) {
            (Some(Elementary::Real), _) => self.code.op(Op::Math1F { math }),
            (Some(Elementary::Lreal), _) => self.code.op(Op::Math1D { math }),
            (_, Some(ty)) => self.code.op(int(ty)),
            _ => self.broken(),
        }
    }

    fn math2(&mut self, math: Math2, int: Option<Op>, ty: TypeId) {
        match (self.elementary(ty), int) {
            (Some(Elementary::Real), _) => self.code.op(Op::Math2F { math }),
            (Some(Elementary::Lreal), _) => self.code.op(Op::Math2D { math }),
            (_, Some(op)) => self.code.op(op),
            _ => self.broken(),
        }
    }

    fn math3(&mut self, math: Math3, int: Option<Op>, ty: TypeId) {
        match (self.elementary(ty), int) {
            (Some(Elementary::Real), _) => self.code.op(Op::Math3F { math }),
            (Some(Elementary::Lreal), _) => self.code.op(Op::Math3D { math }),
            (_, Some(op)) => self.code.op(op),
            _ => self.broken(),
        }
    }

    // Operators

    fn chain(&mut self, first: &'a Expression, rest: &'a [Link]) {
        let mut rest = rest.iter();
        // The type of what is on the stack.
        let mut ty = first.ty;
        if let Type::Text(_) = self.checked.types.get(ty) {
            let Some(link) = rest.next() else {
                return self.broken();
            };
            let mark = self.mark();
            let a = self.text(first, has_call(&link.right));
            self.push(a.spot);
            let b = self.text(&link.right, false);
            self.push(b.spot);
            match comparison(link.op) {
                Some(cmp) => self.code.op(Op::StrCmp {
                    cmp,
                    a: a.max,
                    b: b.max,
                }),
                None => self.broken(),
            }
            self.release(mark);
            ty = link.ty;
        } else {
            self.value(first);
        }
        for link in rest {
            self.link(ty, link);
            ty = link.ty;
        }
    }

    /// The left side is on the stack and has type `left`.
    fn link(&mut self, left: TypeId, link: &'a Link) {
        let right = &link.right;
        let is_bool = self.elementary(left) == Some(Elementary::Bool);
        match link.op {
            Operation::And | Operation::Or if is_bool => {
                let is_and = link.op == Operation::And;
                if self.is_plain(right) {
                    self.value(right);
                    self.code.op(if is_and { Op::AndB } else { Op::OrB });
                } else {
                    let end = self.code.label();
                    self.code.jump(end, |to| match is_and {
                        true => Op::AndJump { to },
                        false => Op::OrJump { to },
                    });
                    self.value(right);
                    self.code.place(end);
                }
                return;
            }
            // The TIME becomes an LREAL before the right side is evaluated on top of it.
            Operation::TimeTimesReal | Operation::TimeByReal => {
                self.code.op(Op::IToD { unsigned: false });
                self.value(right);
                let math = match link.op {
                    Operation::TimeByReal => Math2::Div,
                    _ => Math2::Mul,
                };
                self.code.op(Op::Math2D { math });
                self.code.op(Op::DToI { ty: IntType::I64 });
                return;
            }
            Operation::RealTimesTime => {
                self.value(right);
                self.code.op(Op::IToD { unsigned: false });
                self.code.op(Op::Math2D { math: Math2::Mul });
                self.code.op(Op::DToI { ty: IntType::I64 });
                return;
            }
            _ => {}
        }
        self.value(right);
        if let Some(cmp) = comparison(link.op) {
            return self.compare(cmp, left);
        }
        // A TIME with a LINT gives a TIME, and both are 64 bits with a sign.
        let int = self.int_type(link.ty);
        let is_real = int.is_none();
        let before = self.at(link.span);
        match (link.op, int) {
            (Operation::And, Some(_)) => self.code.op(Op::AndI),
            (Operation::Or, Some(_)) => self.code.op(Op::OrI),
            (Operation::Xor, Some(_)) => self.code.op(Op::XorI),
            (Operation::Xor, None) if is_bool => self.code.op(Op::XorB),
            (Operation::Add, _) => {
                self.math2(Math2::Add, int.map(|ty| Op::Add { ty }), link.ty);
            }
            (Operation::Subtract, _) => {
                self.math2(Math2::Sub, int.map(|ty| Op::Sub { ty }), link.ty);
            }
            (Operation::Multiply, _) => {
                self.math2(Math2::Mul, int.map(|ty| Op::Mul { ty }), link.ty);
            }
            (Operation::Divide, _) => {
                self.math2(Math2::Div, int.map(|ty| Op::Div { ty }), link.ty);
            }
            (Operation::Mod, Some(ty)) => self.code.op(Op::Mod { ty }),
            (Operation::Power, _) if is_real => self.math2(Math2::Pow, None, link.ty),
            _ => self.broken(),
        }
        self.code.line = before;
    }

    /// Compares two values of the same type.
    fn compare(&mut self, cmp: Cmp, ty: TypeId) {
        match mem_type(&self.checked.types, ty) {
            Some(MemType::Bool) => {
                self.code.op(Op::XorB);
                if cmp == Cmp::Eq {
                    self.code.op(Op::NotB);
                }
            }
            Some(MemType::F32) => self.code.op(Op::CmpF { cmp }),
            Some(MemType::F64) => self.code.op(Op::CmpD { cmp }),
            Some(_) => self.code.op(Op::CmpI {
                cmp,
                unsigned: self.is_unsigned(ty),
            }),
            None => self.broken(),
        }
    }

    // Conversions

    /// A conversion that happens by itself. An integer on the stack already has 64 bits.
    pub fn convert(&mut self, from: TypeId, to: TypeId) {
        let unsigned = self.is_unsigned(from);
        match (self.elementary(from), self.elementary(to)) {
            (from, to) if from == to => {}
            (Some(Elementary::Real), Some(Elementary::Lreal)) => self.code.op(Op::FToD),
            (Some(Elementary::Lreal), Some(Elementary::Real)) => self.code.op(Op::DToF),
            (_, Some(Elementary::Real)) => self.code.op(Op::IToF { unsigned }),
            (_, Some(Elementary::Lreal)) => self.code.op(Op::IToD { unsigned }),
            _ => {}
        }
    }

    /// A conversion function with a single value as its result (chapter 5.3).
    fn convert_to(&mut self, inner: &'a Expression, to: TypeId) {
        let from = inner.ty;
        if let Type::Text(_) = self.checked.types.get(from) {
            let text = self.text(inner, false);
            self.push(text.spot);
            let src = text.max;
            return match (self.elementary(to), self.int_type(to)) {
                (Some(Elementary::Bool), _) => self.code.op(Op::StrToB { src }),
                (Some(Elementary::Real), _) => self.code.op(Op::StrToF { src }),
                (Some(Elementary::Lreal), _) => self.code.op(Op::StrToD { src }),
                (_, Some(ty)) => self.code.op(Op::StrToI { src, ty }),
                _ => self.broken(),
            };
        }
        self.value(inner);
        use Elementary::{Bool, Lreal, Real, Time};
        let (a, b) = (self.elementary(from), self.elementary(to));
        match (a, b) {
            (Some(Bool), _) => self.code.op(Op::BToI),
            (_, Some(Bool)) => self.code.op(Op::IToB),
            (Some(Real | Lreal), Some(Time)) => {
                if a == Some(Real) {
                    self.code.op(Op::FToD);
                }
                self.code.push_lreal(MILLISECOND as f64);
                self.code.op(Op::Math2D { math: Math2::Mul });
                self.code.op(Op::DToI { ty: IntType::I64 });
            }
            (Some(Time), Some(Real | Lreal)) => {
                self.code.op(Op::IToD { unsigned: false });
                self.code.push_lreal(MILLISECOND as f64);
                self.code.op(Op::Math2D { math: Math2::Div });
                if b == Some(Real) {
                    self.code.op(Op::DToF);
                }
            }
            (_, Some(Time)) => {
                self.code.push_int(MILLISECOND);
                self.code.op(Op::Mul { ty: IntType::I64 });
            }
            (_, Some(Real | Lreal)) => self.convert(from, to),
            _ => {
                let Some(ty) = self.int_type(to) else {
                    return self.broken();
                };
                match a {
                    Some(Real) => self.code.op(Op::FToI { ty }),
                    Some(Lreal) => self.code.op(Op::DToI { ty }),
                    Some(Time) => {
                        self.code.push_int(MILLISECOND);
                        self.code.op(Op::Div { ty: IntType::I64 });
                        self.code.op(Op::Wrap { ty });
                    }
                    _ => self.code.op(Op::Wrap { ty }),
                }
            }
        }
    }

    // Standard functions

    /// The arguments in the order of the parameters. When the source has another order and
    /// somebody could see that, they are evaluated here, into hidden temporary variables
    /// (R-6.9.2).
    pub fn arguments(
        &mut self,
        arguments: &'a [Expression],
        evaluate: &[u32],
    ) -> Vec<Argument<'a>> {
        let mut result: Vec<_> = arguments.iter().map(Argument::Expression).collect();
        if evaluate.is_sorted() || arguments.iter().all(|a| self.is_plain(a)) {
            return result;
        }
        for position in evaluate {
            let position = *position as usize;
            let argument = &arguments[position];
            result[position] = if self.is_single(argument.ty) {
                self.value(argument);
                let temp = self.temp_for(argument.ty);
                self.store(temp, argument.ty);
                Argument::Value(temp, argument.ty)
            } else {
                Argument::Text(self.text(argument, true))
            };
        }
        result
    }

    /// Leaves an argument that is a single value on the stack.
    pub fn argument(&mut self, argument: Argument<'a>) {
        match argument {
            Argument::Expression(e) => self.value(e),
            Argument::Value(spot, ty) => self.load(spot, ty),
            Argument::Text(_) => self.broken(),
        }
    }

    /// Leaves the address of an argument that is a string on the stack. Gives its maximum
    /// length.
    pub fn text_argument(&mut self, argument: Argument<'a>, later: bool) -> u8 {
        let text = match argument {
            Argument::Expression(e) => self.text(e, later),
            Argument::Text(text) => text,
            Argument::Value(..) => {
                self.broken();
                return 1;
            }
        };
        self.push(text.spot);
        text.max
    }

    /// The standard functions with a single value as their result.
    fn standard(&mut self, function: Function, arguments: &[Argument<'a>], ty: TypeId) {
        match function {
            Function::Len => {
                let src = self.text_argument(arguments[0], false);
                return self.code.op(Op::StrLen { src });
            }
            Function::Find => {
                let a = self.text_argument(arguments[0], arguments[1].has_call());
                let b = self.text_argument(arguments[1], false);
                return self.code.op(Op::StrFind { a, b });
            }
            Function::Time => return self.code.op(Op::Now),
            Function::Min | Function::Max => {
                let unsigned = self.is_unsigned(ty);
                let (math, int) = match function {
                    Function::Min => (Math2::Min, Op::MinI { unsigned }),
                    _ => (Math2::Max, Op::MaxI { unsigned }),
                };
                for (i, argument) in arguments.iter().enumerate() {
                    self.argument(*argument);
                    if i > 0 {
                        self.math2(math, Some(int), ty);
                    }
                }
                return;
            }
            _ => {}
        }
        for argument in arguments {
            self.argument(*argument);
        }
        let math1 = |math| match self.elementary(ty) {
            Some(Elementary::Real) => Op::Math1F { math },
            _ => Op::Math1D { math },
        };
        let shift = self.int_type(ty).unwrap_or(IntType::U8);
        let op = match function {
            Function::Abs => {
                if self.int_type(ty).is_none_or(IntType::is_signed) {
                    self.math1(Math1::Abs, |ty| Op::Abs { ty }, ty);
                }
                return;
            }
            Function::Sqrt => math1(Math1::Sqrt),
            Function::Ln => math1(Math1::Ln),
            Function::Log => math1(Math1::Log),
            Function::Exp => math1(Math1::Exp),
            Function::Sin => math1(Math1::Sin),
            Function::Cos => math1(Math1::Cos),
            Function::Tan => math1(Math1::Tan),
            Function::Asin => math1(Math1::Asin),
            Function::Acos => math1(Math1::Acos),
            Function::Atan => math1(Math1::Atan),
            Function::Atan2 => return self.math2(Math2::Atan2, None, ty),
            Function::Expt => return self.math2(Math2::Pow, None, ty),
            Function::Trunc => {
                let is_real = match arguments[0] {
                    Argument::Expression(e) => self.elementary(e.ty) == Some(Elementary::Real),
                    Argument::Value(_, ty) => self.elementary(ty) == Some(Elementary::Real),
                    Argument::Text(_) => false,
                };
                if is_real {
                    Op::FTrunc
                } else {
                    Op::DTrunc
                }
            }
            Function::Limit => {
                let unsigned = self.is_unsigned(ty);
                let int = Some(Op::LimitI { unsigned });
                return self.math3(Math3::Limit, int, ty);
            }
            Function::NormX => return self.math3(Math3::Norm, None, ty),
            Function::ScaleX => return self.math3(Math3::Scale, None, ty),
            Function::Sel => Op::Select,
            Function::Mux => Op::Mux {
                inputs: (arguments.len() - 1) as u8,
            },
            Function::Move => return,
            Function::Shl => Op::Shl { ty: shift },
            Function::Shr => Op::Shr { ty: shift },
            Function::Rol => Op::Rol { ty: shift },
            Function::Ror => Op::Ror { ty: shift },
            Function::Min
            | Function::Max
            | Function::Len
            | Function::Find
            | Function::Time
            | Function::Left
            | Function::Right
            | Function::Mid
            | Function::Concat
            | Function::Insert
            | Function::Delete
            | Function::Replace => return self.broken(),
        };
        self.code.op(op);
    }
}

fn comparison(op: Operation) -> Option<Cmp> {
    Some(match op {
        Operation::Equal => Cmp::Eq,
        Operation::NotEqual => Cmp::Ne,
        Operation::Less => Cmp::Lt,
        Operation::LessEqual => Cmp::Le,
        Operation::Greater => Cmp::Gt,
        Operation::GreaterEqual => Cmp::Ge,
        _ => return None,
    })
}
