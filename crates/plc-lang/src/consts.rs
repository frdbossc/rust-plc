//! Calculating with constants, exactly as the running program would, except that a result
//! outside its type is an error (R-3.2.3).

use std::cmp::Ordering;

use plc_vm::Elementary;

use super::literal::{range, Value};
use super::source::Span;
use super::tree::{Expression, ExpressionKind, Operation};
use super::types::{TypeId, TypeTable};

/// A number without a type (R-6.2.1).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Number {
    /// From -2^63 to 2^64 - 1.
    Int(i128),
    /// Finite.
    Real(f64),
}

/// The range of an untyped integer.
pub const UNTYPED: (i128, i128) = (i64::MIN as i128, u64::MAX as i128);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// It depends on something that changes while the program runs.
    NotConstant,
    OutOfRange,
    DivisionByZero,
}

/// Where in the expression it went wrong.
pub type Failure = (Why, Span);

impl Number {
    pub fn to_f64(self) -> f64 {
        match self {
            Self::Int(value) => value as f64,
            Self::Real(value) => value,
        }
    }

    /// Exactly, also between an integer and a real (R-6.2.9).
    pub fn compare(self, other: Number) -> Ordering {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a.cmp(&b),
            (Self::Real(a), Self::Real(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
            (Self::Int(a), Self::Real(b)) => int_real(a, b),
            (Self::Real(a), Self::Int(b)) => int_real(b, a).reverse(),
        }
    }

    /// `op` is one of `+ - * / MOD **`. MOD needs integers.
    pub fn calculate(self, op: Operation, right: Number) -> Result<Number, Why> {
        if let (Self::Int(a), Self::Int(b), true) = (self, right, op != Operation::Power) {
            let value = integer(op, a, b, true)?.ok_or(Why::OutOfRange)?;
            let (low, high) = UNTYPED;
            let fits = (low..=high).contains(&value);
            return if fits {
                Ok(Self::Int(value))
            } else {
                Err(Why::OutOfRange)
            };
        }
        let (a, b) = (self.to_f64(), right.to_f64());
        if op == Operation::Divide && b == 0.0 {
            return Err(Why::DivisionByZero);
        }
        let value = real(op, a, b);
        if value.is_finite() {
            Ok(Self::Real(value))
        } else {
            Err(Why::OutOfRange)
        }
    }
}

fn int_real(int: i128, real: f64) -> Ordering {
    // Every `f64` below 2^100 has a whole part that fits, and `int` is far below that.
    if real.abs() >= 1e30 {
        return if real > 0.0 {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let whole = real.trunc();
    let rest = 0.0f64.partial_cmp(&(real - whole));
    int.cmp(&(whole as i128))
        .then(rest.unwrap_or(Ordering::Equal))
}

/// `None` when it doesn't even fit in 128 bits.
/// `None` when it doesn't even fit 128 bits. When not `exact`, the low bits are right.
fn integer(op: Operation, a: i128, b: i128, exact: bool) -> Result<Option<i128>, Why> {
    Ok(match op {
        Operation::Multiply if !exact => Some(a.wrapping_mul(b)),
        Operation::Add => a.checked_add(b),
        Operation::Subtract => a.checked_sub(b),
        Operation::Multiply => a.checked_mul(b),
        Operation::Divide | Operation::Mod if b == 0 => return Err(Why::DivisionByZero),
        Operation::Divide => a.checked_div(b),
        Operation::Mod => a.checked_rem(b),
        _ => None,
    })
}

fn real(op: Operation, a: f64, b: f64) -> f64 {
    match op {
        Operation::Add => a + b,
        Operation::Subtract => a - b,
        Operation::Multiply => a * b,
        Operation::Divide => a / b,
        // The same function as in the VM, so that a constant is not another number.
        Operation::Power => libm::pow(a, b),
        _ => f64::NAN,
    }
}

fn real32(op: Operation, a: f32, b: f32) -> f32 {
    match op {
        Operation::Add => a + b,
        Operation::Subtract => a - b,
        Operation::Multiply => a * b,
        Operation::Divide => a / b,
        Operation::Power => libm::powf(a, b),
        _ => f32::NAN,
    }
}

/// The value that an integer expression has while the program runs, when that is always the
/// same. Results wrap around as they do then, so `INT#32767 + INT#1` is -32768 (R-6.4.6).
pub fn integer_value(types: &TypeTable, expression: &Expression) -> Option<i128> {
    match calculate(types, expression, false) {
        Ok(Value::Int(value)) => Some(value),
        _ => None,
    }
}

/// The value of a constant expression (R-3.2.2). A result outside its type is an error
/// (R-3.2.3).
pub fn evaluate(types: &TypeTable, expression: &Expression) -> Result<Value, Failure> {
    calculate(types, expression, true)
}

fn calculate(types: &TypeTable, expression: &Expression, exact: bool) -> Result<Value, Failure> {
    let span = expression.span;
    let not_constant = Err((Why::NotConstant, span));
    match &expression.kind {
        ExpressionKind::Const(value) => Ok(value.clone()),
        ExpressionKind::Negate(inner) => {
            let value = match calculate(types, inner, exact)? {
                Value::Int(value) => Value::Int(-value),
                Value::Real(value) => Value::Real(-value),
                Value::Lreal(value) => Value::Lreal(-value),
                _ => return not_constant,
            };
            in_range(types, expression.ty, value, span, exact)
        }
        ExpressionKind::Not(inner) => match calculate(types, inner, exact)? {
            Value::Bool(value) => Ok(Value::Bool(!value)),
            Value::Int(value) => {
                let all = types
                    .elementary(expression.ty)
                    .and_then(range)
                    .map_or(0, |(_, high)| high);
                Ok(Value::Int(value ^ all))
            }
            _ => not_constant,
        },
        ExpressionKind::Convert(inner) => {
            let value = calculate(types, inner, exact)?;
            Ok(convert(types, value, expression.ty))
        }
        ExpressionKind::Chain { first, rest } => {
            let mut left = calculate(types, first, exact)?;
            for link in rest {
                let right = calculate(types, &link.right, exact)?;
                let value = operate(link.op, left, right, link.right.span, link.span, exact)?;
                left = in_range(types, link.ty, value, link.span, exact)?;
            }
            Ok(left)
        }
        ExpressionKind::Load(_)
        | ExpressionKind::Link(_)
        | ExpressionKind::Cast(_)
        | ExpressionKind::ConvertTo(_)
        | ExpressionKind::Call(_)
        | ExpressionKind::Standard { .. } => not_constant,
    }
}

/// A result outside its type is an error when `exact`, and otherwise wraps around.
fn in_range(
    types: &TypeTable,
    ty: TypeId,
    value: Value,
    span: Span,
    exact: bool,
) -> Result<Value, Failure> {
    let ok = match &value {
        Value::Int(value) => {
            let limits = types.elementary(ty).and_then(range);
            match limits {
                Some((low, high)) if !(low..=high).contains(value) && !exact => {
                    let size = high - low + 1;
                    return Ok(Value::Int((value - low).rem_euclid(size) + low));
                }
                limits => limits.is_none_or(|(low, high)| (low..=high).contains(value)),
            }
        }
        Value::Real(value) => value.is_finite() || !exact,
        Value::Lreal(value) => value.is_finite() || !exact,
        Value::Bool(_) | Value::Text(_) => true,
    };
    if ok {
        Ok(value)
    } else {
        Err((Why::OutOfRange, span))
    }
}

/// A conversion that happens by itself.
fn convert(types: &TypeTable, value: Value, to: TypeId) -> Value {
    use super::types::Type;
    match (value, types.get(to)) {
        (Value::Int(value), Type::Elementary(Elementary::Real)) => Value::Real(value as f32),
        (Value::Int(value), Type::Elementary(Elementary::Lreal)) => Value::Lreal(value as f64),
        (Value::Real(value), Type::Elementary(Elementary::Lreal)) => Value::Lreal(value.into()),
        (Value::Text(mut text), Type::Text(max)) => {
            text.truncate(usize::from(*max));
            Value::Text(text)
        }
        (value, _) => value,
    }
}

fn operate(
    op: Operation,
    left: Value,
    right: Value,
    right_span: Span,
    span: Span,
    exact: bool,
) -> Result<Value, Failure> {
    use Operation::*;
    let order = |order: Option<Ordering>| {
        Value::Bool(match op {
            Equal => order == Some(Ordering::Equal),
            NotEqual => order != Some(Ordering::Equal),
            Less => order == Some(Ordering::Less),
            LessEqual => matches!(order, Some(Ordering::Less | Ordering::Equal)),
            Greater => order == Some(Ordering::Greater),
            _ => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
        })
    };
    let compares = matches!(
        op,
        Equal | NotEqual | Less | LessEqual | Greater | GreaterEqual
    );
    Ok(match (left, right) {
        (Value::Bool(a), Value::Bool(b)) => Value::Bool(match op {
            And => a && b,
            Or => a || b,
            NotEqual | Xor => a != b,
            _ => a == b,
        }),
        (Value::Int(a), Value::Int(b)) if compares => order(Some(a.cmp(&b))),
        (Value::Int(a), Value::Int(b)) => Value::Int(match op {
            And => a & b,
            Or => a | b,
            Xor => a ^ b,
            _ => match integer(op, a, b, exact) {
                Ok(Some(value)) => value,
                Ok(None) => return Err((Why::OutOfRange, span)),
                Err(why) => return Err((why, right_span)),
            },
        }),
        (Value::Real(a), Value::Real(b)) if compares => order(a.partial_cmp(&b)),
        (Value::Real(a), Value::Real(b)) => Value::Real(real32(op, a, b)),
        (Value::Lreal(a), Value::Lreal(b)) if compares => order(a.partial_cmp(&b)),
        (Value::Lreal(a), Value::Lreal(b)) => Value::Lreal(real(op, a, b)),
        (Value::Text(a), Value::Text(b)) => order(Some(a.cmp(&b))),
        (Value::Int(time), Value::Lreal(b)) if op == TimeTimesReal => {
            nanoseconds(time as f64 * b, span)?
        }
        (Value::Lreal(a), Value::Int(time)) if op == RealTimesTime => {
            nanoseconds(a * time as f64, span)?
        }
        (Value::Int(time), Value::Lreal(b)) if op == TimeByReal => {
            nanoseconds(time as f64 / b, span)?
        }
        _ => return Err((Why::NotConstant, span)),
    })
}

/// R-6.5.3, but a result outside TIME is an error.
fn nanoseconds(value: f64, span: Span) -> Result<Value, Failure> {
    let value = value.round_ties_even();
    // 2^63 as `f64` is the first value that doesn't fit.
    if value >= i64::MIN as f64 && value < -(i64::MIN as f64) {
        Ok(Value::Int(value as i128))
    } else {
        Err((Why::OutOfRange, span))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_and_reals_compare_exactly() {
        use Ordering::*;
        for (int, real, order) in [
            (1, 1.0, Equal),
            (1, 1.5, Less),
            (2, 1.5, Greater),
            (-1, -1.5, Greater),
            (-2, -1.5, Less),
            (0, -0.0, Equal),
            // As `f64` these two are the same number.
            (9_007_199_254_740_993, 9_007_199_254_740_992.0, Greater),
            (u64::MAX.into(), 18_446_744_073_709_551_616.0, Less),
            (5, 1e300, Less),
            (5, -1e300, Greater),
        ] {
            let (int, real) = (Number::Int(int), Number::Real(real));
            assert_eq!(int.compare(real), order, "{int:?} {real:?}");
            assert_eq!(real.compare(int), order.reverse(), "{int:?} {real:?}");
        }
    }

    #[test]
    fn untyped_numbers_are_exact_up_to_their_limits() {
        use Operation::*;
        let max = u64::MAX.into();
        for (a, op, b, result) in [
            (7, Divide, 2, Ok(3)),
            (-7, Divide, 2, Ok(-3)),
            (-7, Mod, 3, Ok(-1)),
            (7, Mod, -3, Ok(1)),
            (max, Add, 0, Ok(max)),
            (max, Add, 1, Err(Why::OutOfRange)),
            (max, Multiply, max, Err(Why::OutOfRange)),
            (i64::MIN.into(), Subtract, 1, Err(Why::OutOfRange)),
            (1, Divide, 0, Err(Why::DivisionByZero)),
            (1, Mod, 0, Err(Why::DivisionByZero)),
        ] {
            let value = Number::Int(a).calculate(op, Number::Int(b));
            assert_eq!(value, result.map(Number::Int), "{a} {op:?} {b}");
        }
        let power = Number::Int(2).calculate(Power, Number::Int(3));
        assert_eq!(power, Ok(Number::Real(8.0)));
    }
}
