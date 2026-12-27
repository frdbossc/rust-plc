//! The values of numbers, times, strings and addresses (chapters 1.4 to 1.6 and 10.1).

use plc_vm::v2::memory::{Area, MAX_TEXT};
use plc_vm::v2::Elementary;

use super::codes;

/// The value of a constant. Which variants fit a type is clear from the type.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    /// Integers, bit strings, the number of an enumeration value, and TIME in nanoseconds.
    Int(i128),
    /// REAL.
    Real(f32),
    /// LREAL.
    Lreal(f64),
    /// One byte for each character.
    Text(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    /// Without a type: takes its type from what stands next to it (R-6.2.4).
    Integer(u64),
    /// Without a type.
    Real(f64),
    /// With its type: `INT#5`, `TRUE`, `T#5s`.
    Typed(Elementary, Value),
    Text(Vec<u8>),
}

/// `%IX0.3`, `%QW64`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Address {
    pub area: Area,
    pub size: AddressSize,
    /// Byte number as written.
    pub byte: u32,
    /// 0 unless the size is `Bit`.
    pub bit: u8,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum AddressSize {
    Bit,
    Byte,
    Word,
    Double,
}

impl AddressSize {
    pub const fn bytes(self) -> u32 {
        match self {
            Self::Bit | Self::Byte => 1,
            Self::Word => 2,
            Self::Double => 4,
        }
    }

    /// The types of R-10.2.1. The first one is that of the address alone.
    pub const fn types(self) -> &'static [Elementary] {
        use Elementary::*;
        match self {
            Self::Bit => &[Bool],
            Self::Byte => &[Byte, Sint, Usint],
            Self::Word => &[Word, Int, Uint],
            Self::Double => &[Dword, Dint, Udint, Real],
        }
    }
}

/// Code and message.
pub type Wrong = (&'static str, String);

fn wrong<T>(code: &'static str, message: impl Into<String>) -> Result<T, Wrong> {
    Err((code, message.into()))
}

/// The elementary type with this name. STRING isn't one.
pub fn elementary(name: &str) -> Option<Elementary> {
    let has_name = |ty: &&Elementary| ty.name().eq_ignore_ascii_case(name);
    Elementary::ALL.iter().find(has_name).copied()
}

/// Lowest and highest value of an integer, a bit string or TIME. `None` for the others.
pub fn range(ty: Elementary) -> Option<(i128, i128)> {
    let int = ty.int_type()?;
    Some(if int.is_signed() {
        let half = 1i128 << (int.bits() - 1);
        (-half, half - 1)
    } else {
        (0, (1i128 << int.bits()) - 1)
    })
}

/// Digits of one base, with single underscores between them. `None` when they are malformed or
/// the number has more than 64 bits; then `Err(true)` tells which.
fn digits(text: &str, base: u32) -> Result<u64, bool> {
    let mut value: Option<u64> = Some(0);
    let mut after_digit = false;
    for c in text.chars() {
        match c.to_digit(base) {
            Some(digit) => {
                value = value
                    .and_then(|v| v.checked_mul(u64::from(base)))
                    .and_then(|v| v.checked_add(u64::from(digit)));
                after_digit = true;
            }
            None if c == '_' && after_digit => after_digit = false,
            None => return Err(false),
        }
    }
    if !after_digit {
        return Err(false);
    }
    value.ok_or(true)
}

/// A number with or without type: `12`, `16#FF`, `1.5E3`, `INT#-5`, `BOOL#TRUE`.
pub fn number(text: &str) -> Result<Literal, Wrong> {
    match text.split_once('#') {
        Some((ty, rest)) if ty.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') => {
            typed_number(text, ty, rest)
        }
        _ => untyped_number(text),
    }
}

fn untyped_number(text: &str) -> Result<Literal, Wrong> {
    let malformed = |why: &str| {
        wrong(
            codes::BAD_NUMBER,
            format!("'{text}' is not a number: {why}"),
        )
    };
    let too_large = || {
        wrong(
            codes::BAD_NUMBER,
            format!("{text} is too large: the largest integer is {}", u64::MAX),
        )
    };
    if let Some((base, rest)) = text.split_once('#') {
        let base = match base {
            "2" => 2,
            "8" => 8,
            "16" => 16,
            _ => return malformed("the base before # must be 2, 8 or 16"),
        };
        return match digits(rest, base) {
            Ok(value) => Ok(Literal::Integer(value)),
            Err(true) => too_large(),
            Err(false) => malformed(&format!(
                "after {base}# come digits of base {base}, with single underscores between them"
            )),
        };
    }
    if text.contains('.') {
        let ok = |part: &str| matches!(digits(part, 10), Ok(_) | Err(true));
        let (whole, rest) = text.split_once('.').unwrap_or((text, ""));
        let (fraction, exponent) = match rest.split_once(['e', 'E']) {
            Some((fraction, exponent)) => (fraction, Some(exponent)),
            None => (rest, None),
        };
        let exponent_ok = exponent.is_none_or(|e| ok(e.strip_prefix(['+', '-']).unwrap_or(e)));
        if fraction.is_empty() {
            return malformed(&format!("a digit must follow the point, as in {whole}.0"));
        }
        if !ok(whole) || !ok(fraction) || !exponent_ok {
            return malformed("a real looks like 1.5 or 1.5E-3");
        }
        let plain = text.replace('_', "");
        return match plain.parse::<f64>() {
            Ok(value) if value.is_finite() => Ok(Literal::Real(value)),
            _ => wrong(
                codes::BAD_NUMBER,
                format!("{text} is too large: the largest LREAL is 1.8E308"),
            ),
        };
    }
    match digits(text, 10) {
        Ok(value) => Ok(Literal::Integer(value)),
        Err(true) => too_large(),
        Err(false) => {
            if let Some((whole, exponent)) = text.split_once(['e', 'E']) {
                let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
                if digits(whole, 10).is_ok() && digits(exponent, 10).is_ok() {
                    return malformed(&format!(
                        "a number with an exponent needs a point, as in {whole}.0E{exponent}"
                    ));
                }
            }
            if text.contains('_') && text.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
                return malformed("an underscore stands alone, between two digits");
            }
            malformed("a letter can't follow a digit")
        }
    }
}

fn typed_number(text: &str, name: &str, rest: &str) -> Result<Literal, Wrong> {
    let Some(ty) = elementary(name).filter(|ty| *ty != Elementary::Time) else {
        return wrong(
            codes::BAD_NUMBER,
            format!("'{name}' is not a type that can stand in front of a number"),
        );
    };
    let malformed = |why: String| {
        wrong(
            codes::BAD_NUMBER,
            format!("'{text}' is not a number: {why}"),
        )
    };
    if ty == Elementary::Bool {
        let value = match rest.to_ascii_uppercase().as_str() {
            "TRUE" | "1" => true,
            "FALSE" | "0" => false,
            _ => return malformed("a BOOL is BOOL#TRUE, BOOL#FALSE, BOOL#1 or BOOL#0".to_string()),
        };
        return Ok(Literal::Typed(ty, Value::Bool(value)));
    }
    let (negative, unsigned) = match rest.strip_prefix('-') {
        Some(unsigned) => (true, unsigned),
        None => (false, rest),
    };
    if unsigned.is_empty() || !unsigned.starts_with(|c: char| c.is_ascii_digit()) {
        return malformed(format!("a number must follow {name}#"));
    }
    let value = untyped_number(unsigned)?;
    if let Some((low, high)) = range(ty) {
        let Literal::Integer(value) = value else {
            return malformed(format!("{} has no fraction", ty.name()));
        };
        let value = if negative {
            -i128::from(value)
        } else {
            i128::from(value)
        };
        if !(low..=high).contains(&value) {
            return wrong(
                codes::BAD_NUMBER,
                format!(
                    "{value} doesn't fit {}, which goes from {low} to {high}",
                    ty.name()
                ),
            );
        }
        return Ok(Literal::Typed(ty, Value::Int(value)));
    }
    // From the text, so that it is rounded only once. A number with a base has no point.
    let sign = if negative { -1.0 } else { 1.0 };
    let plain = match value {
        Literal::Integer(value) => value.to_string(),
        _ => unsigned.replace('_', ""),
    };
    let value = match ty {
        Elementary::Real => Value::Real(plain.parse::<f32>().unwrap_or(f32::NAN) * sign as f32),
        _ => Value::Lreal(plain.parse::<f64>().unwrap_or(f64::NAN) * sign),
    };
    match value {
        Value::Real(v) if !v.is_finite() => wrong(
            codes::BAD_NUMBER,
            format!("{rest} is too large for REAL, which goes up to 3.4E38"),
        ),
        value => Ok(Literal::Typed(ty, value)),
    }
}

/// The units of a time, from large to small: name, nanoseconds, and how many of them make one of
/// the next larger unit.
const UNITS: [(&str, i128, u64); 7] = [
    ("d", 86_400_000_000_000, u64::MAX),
    ("h", 3_600_000_000_000, 24),
    ("m", 60_000_000_000, 60),
    ("s", 1_000_000_000, 60),
    ("ms", 1_000_000, 1000),
    ("us", 1_000, 1000),
    ("ns", 1, 1000),
];

/// `T#1h2m3.5s`. Gives nanoseconds.
pub fn time(text: &str) -> Result<i64, Wrong> {
    let bad = |why: String| wrong(codes::BAD_TIME, format!("'{text}' is not a time: {why}"));
    let rest = text.split_once('#').map_or("", |(_, rest)| rest);
    let (negative, mut rest) = match rest.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    if rest.is_empty() {
        return bad("a number with a unit must follow, as in T#5s".to_string());
    }
    let mut total: i128 = 0;
    let mut last_unit = None;
    while !rest.is_empty() {
        if last_unit.is_some() {
            rest = rest.strip_prefix('_').unwrap_or(rest);
        }
        let number_end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '_' || c == '.'))
            .unwrap_or(rest.len());
        let (number, tail) = rest.split_at(number_end);
        let unit_end = tail
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(tail.len());
        let (unit, tail) = tail.split_at(unit_end);
        let (whole, fraction) = match number.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (number, None),
        };
        let digits_ok = |part: &str| digits(part, 10) != Err(false);
        if !digits_ok(whole) || !fraction.is_none_or(digits_ok) {
            return bad("each part is a number and a unit, as in T#1h30m".to_string());
        }
        let Some(index) = UNITS
            .iter()
            .position(|(name, ..)| name.eq_ignore_ascii_case(unit))
        else {
            return bad(if unit.is_empty() {
                format!("the unit is missing after {number}; use d, h, m, s, ms, us or ns")
            } else {
                format!("'{unit}' is not a unit; use d, h, m, s, ms, us or ns")
            });
        };
        let (name, ns, limit) = UNITS[index];
        if let Some(last) = last_unit {
            if index <= last {
                return bad("the units go from large to small, each once: d h m s ms us ns".into());
            }
        }
        let whole = digits(whole, 10).unwrap_or(u64::MAX);
        if last_unit.is_some() && whole >= limit {
            return bad(format!("only the first part can be {limit} {name} or more"));
        }
        // Both fit easily: 64 bits times at most 47 bits.
        total += i128::from(whole) * ns;
        if let Some(fraction) = fraction {
            if !tail.is_empty() {
                return bad("only the last part can have a point".to_string());
            }
            let digits: Vec<u8> = fraction.bytes().filter(|b| *b != b'_').collect();
            let used = digits.iter().rposition(|b| *b != b'0').map_or(0, |i| i + 1);
            // One day is 2^16 * 5^11 * 27 ns, so with more than 16 digits it is never whole.
            let value = digits[..used.min(17)]
                .iter()
                .fold(0, |value, digit| value * 10 + i128::from(digit - b'0'));
            let scale = 10i128.pow(used.min(17) as u32);
            if used > 16 || value * ns % scale != 0 {
                return bad("the smallest step is 1 ns".to_string());
            }
            total += value * ns / scale;
        }
        last_unit = Some(index);
        rest = tail;
    }
    let total = if negative { -total } else { total };
    match i64::try_from(total) {
        Ok(ns) => Ok(ns),
        Err(_) => wrong(
            codes::BAD_TIME,
            format!("'{text}' is too long: TIME goes up to about 292 years"),
        ),
    }
}

/// Whether R-1.1.5 forbids a character everywhere.
pub fn hides_text(c: char) -> bool {
    (c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
        || matches!(
            c,
            '\u{ad}'
                | '\u{61c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// The bytes of a string. `text` is what stands between the quotes. The error comes with the
/// place of the wrong character in `text`.
pub fn string(text: &str) -> Result<Vec<u8>, (usize, Wrong)> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        let bad = |message: String| Err((at, (codes::BAD_STRING, message)));
        if c != '$' {
            match u8::try_from(u32::from(c)) {
                Ok(byte) if byte >= b' ' && !(0x7F..0xA0).contains(&byte) => bytes.push(byte),
                Ok(b'\t') => return bad("write $T for a tab in a string".to_string()),
                _ => {
                    return bad(format!(
                        "a string can't hold '{c}': only characters up to U+00FF, such as é"
                    ));
                }
            }
            continue;
        }
        let rest = &text[at + 1..];
        let byte = match rest.chars().next().map(|c| c.to_ascii_uppercase()) {
            Some('$') => b'$',
            Some('\'') => b'\'',
            Some('L' | 'N') => 0x0A,
            Some('P') => 0x0C,
            Some('R') => 0x0D,
            Some('T') => 0x09,
            _ => {
                let hex = rest
                    .get(..2)
                    .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
                let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) else {
                    return bad(
                        "after $ comes $, ', L, N, P, R, T or two hexadecimal digits; write $$ \
                         for a dollar sign"
                            .to_string(),
                    );
                };
                chars.next();
                byte
            }
        };
        chars.next();
        bytes.push(byte);
    }
    if bytes.len() > usize::from(MAX_TEXT) {
        let message = format!(
            "the string has {} characters; {MAX_TEXT} is the limit",
            bytes.len()
        );
        return Err((0, (codes::BAD_STRING, message)));
    }
    Ok(bytes)
}

/// An address with its `%`. It must also exist.
pub fn address(text: &str) -> Result<Address, Wrong> {
    let malformed = || {
        wrong(
            codes::BAD_ADDRESS,
            format!("'{text}' is not an address; write %IX0.0, %IB0, %IW64 or %ID80, with Q for an output"),
        )
    };
    let upper = text.to_ascii_uppercase();
    let rest = upper.strip_prefix('%').unwrap_or(&upper);
    if rest.starts_with('M') {
        return wrong(
            codes::NOT_SUPPORTED,
            format!(
                "{text}: there is no memory area %M; declare a variable, in VAR_GLOBAL if needed"
            ),
        );
    }
    let (area, rest) = if let Some(rest) = rest.strip_prefix('I') {
        (Area::Input, rest)
    } else if let Some(rest) = rest.strip_prefix('Q') {
        (Area::Output, rest)
    } else {
        return malformed();
    };
    if rest.ends_with('*') {
        return wrong(
            codes::NOT_SUPPORTED,
            format!("{text}: an address with * is not supported; write the number"),
        );
    }
    let (size, rest) = match rest.as_bytes().first() {
        Some(b'X') => (AddressSize::Bit, &rest[1..]),
        Some(b'B') => (AddressSize::Byte, &rest[1..]),
        Some(b'W') => (AddressSize::Word, &rest[1..]),
        Some(b'D') => (AddressSize::Double, &rest[1..]),
        Some(b'L') => {
            return wrong(
                codes::NOT_SUPPORTED,
                format!("{text}: an address of 64 bits is not supported; use two of 32 bits"),
            );
        }
        _ => (AddressSize::Bit, rest),
    };
    // A number that is too large for `u32` doesn't exist either.
    let number = |digits: &str| {
        let ok = !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && (digits.len() == 1 || !digits.starts_with('0'));
        ok.then(|| digits.parse().unwrap_or(u32::MAX))
    };
    let (byte, bit) = match (size, rest.split_once('.')) {
        (AddressSize::Bit, Some((byte, bit))) => (number(byte), number(bit)),
        (AddressSize::Bit, None) => {
            if number(rest).is_some() {
                return wrong(
                    codes::BAD_ADDRESS,
                    format!("{text} has no bit number; write it after a point, as in {text}.0"),
                );
            }
            return malformed();
        }
        (_, None) => (number(rest), Some(0)),
        (_, Some(_)) => return malformed(),
    };
    let (Some(byte), Some(bit)) = (byte, bit) else {
        return malformed();
    };
    if bit > 7 {
        return wrong(
            codes::BAD_ADDRESS,
            format!("{text}: the bit number goes from 0 to 7"),
        );
    }
    if !area.exists(byte, size.bytes()) {
        let exist = match area {
            Area::Input => "%IB0 to %IB7 and %IB64 to %IB95",
            Area::Output => "%QB0 to %QB7 and %QB64 to %QB79",
        };
        return wrong(
            codes::NO_SUCH_ADDRESS,
            format!("{text} doesn't exist; the bytes that exist are {exist}"),
        );
    }
    Ok(Address {
        area,
        size,
        byte,
        bit: bit as u8,
    })
}
