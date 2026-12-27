//! The conversions of chapter 5.3 and the functions of chapters 9.5 to 9.9.

use plc_lang::v2::stdlib::Function;
use plc_lang::v2::types::{is_bits, is_real};
use plc_vm::v2::Elementary;

use crate::interpreter::V;
use crate::numbers::*;

/// Digits and a point, by R-5.3.12. `digits` is the shortest form with an exponent, as Rust
/// writes it: `-1.25e-7`.
fn real_text(value: f64, digits: String) -> String {
    if value.is_nan() {
        return "NAN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "INF" } else { "-INF" }.to_string();
    }
    let (sign, digits) = match digits.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", digits.as_str()),
    };
    let (mantissa, exponent) = digits.split_once('e').expect("an exponent");
    let exponent: i32 = exponent.parse().expect("a number");
    let mut all = mantissa.replace('.', "");
    if value != 0.0 && !(-4..16).contains(&exponent) {
        if all.len() == 1 {
            all.push('0');
        }
        return format!("{sign}{}.{}E{exponent}", &all[..1], &all[1..]);
    }
    // Zeros in front or behind, until the point fits in.
    let mut point = exponent + 1;
    while point < 1 {
        all.insert(0, '0');
        point += 1;
    }
    let point = point as usize;
    while all.len() < point + 1 {
        all.push('0');
    }
    format!("{sign}{}.{}", &all[..point], &all[point..])
}

/// The number in a text, without the spaces around it. `None` when it has another form.
fn number_text(text: &[u8], may_be_real: bool) -> Option<String> {
    let text = String::from_utf8(text.to_vec()).ok()?;
    let text = text.trim_matches(' ');
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits(unsigned) {
        return Some(text.to_string());
    }
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (unsigned, None),
    };
    let is_mantissa = match mantissa.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(mantissa),
    };
    let is_exponent = |e: &str| digits(e.strip_prefix(['+', '-']).unwrap_or(e));
    (may_be_real && is_mantissa && exponent.is_none_or(is_exponent)).then(|| text.to_string())
}

/// `X_TO_Y`. `None` is a STRING, or an enumeration on the left side.
pub fn convert(value: V, from: Option<Elementary>, to: Option<Elementary>) -> V {
    use Elementary::*;
    let Some(to) = to else {
        let text = match value {
            V::Bool(value) => value.to_string().to_uppercase(),
            V::Int(value) => value.to_string(),
            V::Real(value) => real_text(value.into(), format!("{value:e}")),
            V::Lreal(value) => real_text(value, format!("{value:e}")),
            other => panic!("{other:?} to STRING"),
        };
        return V::Text(text.into_bytes());
    };
    let is_time = from == Some(Time);
    match (value, to) {
        (V::Bool(value), _) => V::Int(value.into()),
        (V::Text(text), Bool) => {
            let text = String::from_utf8_lossy(&text)
                .trim_matches(' ')
                .to_uppercase();
            V::Bool(text == "TRUE" || text == "1")
        }
        (V::Text(text), Real) => {
            let value = number_text(&text, true).map_or(0.0, |t| t.parse::<f32>().expect("a real"));
            V::Real(if value.is_finite() { value } else { 0.0 })
        }
        (V::Text(text), Lreal) => {
            let value = number_text(&text, true).map_or(0.0, |t| t.parse::<f64>().expect("a real"));
            V::Lreal(if value.is_finite() { value } else { 0.0 })
        }
        (V::Text(text), ty) => {
            let value = number_text(&text, false).and_then(|t| t.parse::<i128>().ok());
            V::Int(value.filter(|v| wrap(*v, ty) == *v).unwrap_or(0))
        }
        (V::Int(value), Bool) => V::Bool(value != 0),
        (V::Int(value), Real) if is_time => V::Real((value as f64 / 1e6) as f32),
        (V::Int(value), Lreal) if is_time => V::Lreal(value as f64 / 1e6),
        (V::Int(value), Real) => V::Real(value as f32),
        (V::Int(value), Lreal) => V::Lreal(value as f64),
        (V::Int(value), Time) => V::Int(wrap(value * 1_000_000, Time)),
        (V::Int(value), ty) if is_time => V::Int(wrap(value / 1_000_000, ty)),
        (V::Int(value), ty) => V::Int(wrap(value, ty)),
        (V::Real(value), Lreal) => V::Lreal(value.into()),
        (V::Lreal(value), Real) => V::Real(value as f32),
        (V::Real(value), Time) => V::Int(nearest(f64::from(value) * 1e6, Time)),
        (V::Lreal(value), Time) => V::Int(nearest(value * 1e6, Time)),
        (V::Real(value), ty) => V::Int(nearest(value.into(), ty)),
        (V::Lreal(value), ty) => V::Int(nearest(value, ty)),
        (value, ty) => panic!("{value:?} to {ty:?}"),
    }
}

/// Whether the second value goes before the first one. A NaN loses.
fn is_better(first: &V, second: &V, smallest: bool) -> bool {
    match (first, second) {
        (V::Int(a), V::Int(b)) => {
            if smallest {
                b < a
            } else {
                b > a
            }
        }
        (V::Real(a), V::Real(b)) => a.is_nan() || if smallest { b < a } else { b > a },
        (V::Lreal(a), V::Lreal(b)) => a.is_nan() || if smallest { b < a } else { b > a },
        (a, b) => panic!("{a:?} and {b:?}"),
    }
}

fn best(values: impl IntoIterator<Item = V>, smallest: bool) -> V {
    let mut values = values.into_iter();
    let first = values.next().expect("a value");
    values.fold(
        first,
        |a, b| if is_better(&a, &b, smallest) { b } else { a },
    )
}

fn number(value: &V) -> i128 {
    match value {
        V::Int(value) => *value,
        other => panic!("{other:?} as an integer"),
    }
}

/// `ty` is the type of the result, unless that is a STRING or enumeration.
pub fn call(function: Function, mut a: Vec<V>, ty: Option<Elementary>, now: i128) -> V {
    use Function::*;
    match function {
        Time => return V::Int(now),
        Min => return best(a, true),
        Max => return best(a, false),
        Limit => {
            let high = a.pop().expect("MX");
            let low = a.remove(0);
            return best([best([a.remove(0), low], false), high], true);
        }
        Sel => {
            let V::Bool(chosen) = a[0] else {
                panic!("G");
            };
            return a.swap_remove(1 + usize::from(chosen));
        }
        Mux => {
            let last = a.len() as i128 - 2;
            let k = number(&a[0]).clamp(0, last);
            return a.swap_remove(1 + k as usize);
        }
        Move => return a.remove(0),
        Shl | Shr | Rol | Ror => return V::Int(shift(function, number(&a[0]), number(&a[1]), ty)),
        Len | Left | Right | Mid | Concat | Insert | Delete | Replace | Find => {
            return text(function, a);
        }
        _ => {}
    }
    match (&a[0], &a[1..]) {
        (V::Int(value), []) => {
            assert_eq!(function, Abs);
            V::Int(wrap(value.abs(), ty.expect("a number")))
        }
        (V::Real(x), rest) => {
            let rest: Vec<f32> = rest
                .iter()
                .map(|v| {
                    if let V::Real(v) = v {
                        *v
                    } else {
                        panic!("{v:?}")
                    }
                })
                .collect();
            if function == Trunc {
                return V::Int(whole(f64::from(*x)));
            }
            V::Real(real32(function, *x, &rest))
        }
        (V::Lreal(x), rest) => {
            let rest: Vec<f64> = rest
                .iter()
                .map(|v| {
                    if let V::Lreal(v) = v {
                        *v
                    } else {
                        panic!("{v:?}")
                    }
                })
                .collect();
            if function == Trunc {
                return V::Int(whole(*x));
            }
            V::Lreal(real(function, *x, &rest))
        }
        other => panic!("{function:?} with {other:?}"),
    }
}

/// `TRUNC`.
fn whole(value: f64) -> i128 {
    if value.is_nan() {
        0
    } else {
        nearest(value.trunc(), Elementary::Dint)
    }
}

fn real(function: Function, x: f64, rest: &[f64]) -> f64 {
    match (function, rest) {
        (Function::Abs, []) => {
            if x.is_sign_negative() {
                -x
            } else {
                x
            }
        }
        (Function::Sqrt, []) => libm::sqrt(x),
        (Function::Ln, []) => libm::log(x),
        (Function::Log, []) => libm::log10(x),
        (Function::Exp, []) => libm::exp(x),
        (Function::Sin, []) => libm::sin(x),
        (Function::Cos, []) => libm::cos(x),
        (Function::Tan, []) => libm::tan(x),
        (Function::Asin, []) => libm::asin(x),
        (Function::Acos, []) => libm::acos(x),
        (Function::Atan, []) => libm::atan(x),
        (Function::Atan2, [y]) => libm::atan2(x, *y),
        (Function::Expt, [y]) => power(x, *y),
        (Function::NormX, [value, max]) => {
            if x == *max {
                0.0
            } else {
                (value - x) / (max - x)
            }
        }
        (Function::ScaleX, [value, max]) => value * (max - x) + x,
        other => panic!("{other:?}"),
    }
}

fn real32(function: Function, x: f32, rest: &[f32]) -> f32 {
    match (function, rest) {
        (Function::Abs, []) => {
            if x.is_sign_negative() {
                -x
            } else {
                x
            }
        }
        (Function::Sqrt, []) => libm::sqrtf(x),
        (Function::Ln, []) => libm::logf(x),
        (Function::Log, []) => libm::log10f(x),
        (Function::Exp, []) => libm::expf(x),
        (Function::Sin, []) => libm::sinf(x),
        (Function::Cos, []) => libm::cosf(x),
        (Function::Tan, []) => libm::tanf(x),
        (Function::Asin, []) => libm::asinf(x),
        (Function::Acos, []) => libm::acosf(x),
        (Function::Atan, []) => libm::atanf(x),
        (Function::Atan2, [y]) => libm::atan2f(x, *y),
        (Function::Expt, [y]) => power32(x, *y),
        (Function::NormX, [value, max]) => {
            if x == *max {
                0.0
            } else {
                (value - x) / (max - x)
            }
        }
        (Function::ScaleX, [value, max]) => value * (max - x) + x,
        other => panic!("{other:?}"),
    }
}

/// Chapter 9.7, one bit after the other.
fn shift(function: Function, value: i128, n: i128, ty: Option<Elementary>) -> i128 {
    let ty = ty.expect("a bit string");
    assert!(is_bits(ty) && !is_real(ty));
    let bits = ty.size() * 8;
    let mut value = value;
    let n = match function {
        Function::Shl | Function::Shr => n.clamp(0, bits.into()),
        _ => n.max(0) % i128::from(bits),
    };
    for _ in 0..n {
        let (low, high) = (value & 1, value >> (bits - 1));
        value = match function {
            Function::Shl => wrap(value << 1, ty),
            Function::Shr => value >> 1,
            Function::Rol => wrap(value << 1, ty) | high,
            _ => value >> 1 | low << (bits - 1),
        };
    }
    value
}

/// Chapter 9.8.
fn text(function: Function, a: Vec<V>) -> V {
    let texts: Vec<&[u8]> = a
        .iter()
        .filter_map(|v| {
            if let V::Text(t) = v {
                Some(t.as_slice())
            } else {
                None
            }
        })
        .collect();
    let numbers: Vec<i128> = a
        .iter()
        .filter_map(|v| if let V::Int(n) = v { Some(*n) } else { None })
        .collect();
    let s = texts[0];
    let len = s.len() as i128;
    let count = |i: usize| numbers[i].clamp(0, len) as usize;
    // For MID, DELETE and REPLACE: what stands before, in and behind the part.
    let parts = |l: i128, p: i128| {
        let start = (p.max(1) - 1).min(len);
        let end = (start + l.max(0)).min(len);
        let (start, end) = (start as usize, end as usize);
        (&s[..start], &s[start..end], &s[end..])
    };
    let mut result = match function {
        Function::Len => return V::Int(len),
        Function::Find => {
            let other = texts[1];
            let found = (0..s.len()).find(|i| !other.is_empty() && s[*i..].starts_with(other));
            return V::Int(found.map_or(0, |i| i as i128 + 1));
        }
        Function::Left => s[..count(0)].to_vec(),
        Function::Right => s[s.len() - count(0)..].to_vec(),
        Function::Mid => parts(numbers[0], numbers[1]).1.to_vec(),
        Function::Delete => {
            let (before, _, behind) = parts(numbers[0], numbers[1]);
            [before, behind].concat()
        }
        Function::Replace => {
            let (before, _, behind) = parts(numbers[0], numbers[1]);
            [before, texts[1], behind].concat()
        }
        Function::Insert => [&s[..count(0)], texts[1], &s[count(0)..]].concat(),
        _ => texts.concat(),
    };
    result.truncate(254);
    V::Text(result)
}
