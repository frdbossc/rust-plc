//! Strings in memory, and text to and from numbers.
//!
//! A result is written into a [`Buffer`] and its length is returned. So the target of an
//! instruction may be one of its sources: fill the buffer, then [`store`] it. Positions count
//! from 1, and no function stops the program.

use core::fmt::Write;

use super::memory::MAX_TEXT;
use super::op::{Cmp, IntType};

/// Where a result is made: the longest STRING.
pub type Buffer = [u8; MAX_TEXT as usize];

/// A string in memory: the length as one byte, then the characters.
#[derive(Copy, Clone, Debug)]
pub struct Text<'a> {
    chars: &'a [u8],
}

impl<'a> Text<'a> {
    /// The `STRING[max]` that starts at `memory[0]`. A length byte above `max` counts as
    /// `max`, and so does the end of `memory`.
    pub fn new(memory: &'a [u8], max: u8) -> Self {
        let chars = match memory.split_first() {
            Some((&len, rest)) => &rest[..rest.len().min(usize::from(len.min(max)))],
            None => &[],
        };
        Self { chars }
    }

    pub fn chars(self) -> &'a [u8] {
        self.chars
    }
}

/// Writes `chars` into the `STRING[max]` that starts at `memory[0]`, cut to what fits.
pub fn store(memory: &mut [u8], max: u8, chars: &[u8]) {
    let Some((len, rest)) = memory.split_first_mut() else {
        return;
    };
    let count = chars.len().min(usize::from(max)).min(rest.len());
    *len = count as u8;
    rest[..count].copy_from_slice(&chars[..count]);
}

/// Puts the parts one after the other into `out` and cuts what doesn't fit (R-9.8.6).
fn join(out: &mut Buffer, parts: &[&[u8]]) -> usize {
    let mut len = 0;
    for part in parts {
        let count = part.len().min(out.len() - len);
        out[len..len + count].copy_from_slice(&part[..count]);
        len += count;
    }
    len
}

/// A count or position between 0 and `len`.
fn within(n: i64, len: usize) -> usize {
    n.clamp(0, len as i64) as usize
}

/// `STR_COPY`.
pub fn copy(s: Text, out: &mut Buffer) -> usize {
    join(out, &[s.chars])
}

/// `LEN`.
pub fn len(s: Text) -> i64 {
    s.chars.len() as i64
}

/// `FIND`: the position of the first `b` in `a`, or 0. An empty `b` is never found.
pub fn find(a: Text, b: Text) -> i64 {
    let (a, b) = (a.chars, b.chars);
    if b.is_empty() {
        return 0;
    }
    let at = a.windows(b.len()).position(|window| window == b);
    at.map_or(0, |at| at as i64 + 1)
}

/// Byte by byte; the start of a longer string is smaller (R-6.6.5).
pub fn compare(cmp: Cmp, a: Text, b: Text) -> bool {
    let order = a.chars.cmp(b.chars);
    match cmp {
        Cmp::Eq => order.is_eq(),
        Cmp::Ne => order.is_ne(),
        Cmp::Lt => order.is_lt(),
        Cmp::Le => order.is_le(),
        Cmp::Gt => order.is_gt(),
        Cmp::Ge => order.is_ge(),
    }
}

/// `LEFT(IN, L)`.
pub fn left(s: Text, l: i64, out: &mut Buffer) -> usize {
    join(out, &[&s.chars[..within(l, s.chars.len())]])
}

/// `RIGHT(IN, L)`.
pub fn right(s: Text, l: i64, out: &mut Buffer) -> usize {
    let len = s.chars.len();
    join(out, &[&s.chars[len - within(l, len)..]])
}

/// Where `L` characters from position `P` begin and end. A `P` below 1 counts as 1. After the
/// last character there is nothing.
fn range(s: &[u8], l: i64, p: i64) -> (usize, usize) {
    let start = within(p.max(1) - 1, s.len());
    (start, start + within(l, s.len() - start))
}

/// `MID(IN, L, P)`.
pub fn mid(s: Text, l: i64, p: i64, out: &mut Buffer) -> usize {
    let (start, end) = range(s.chars, l, p);
    join(out, &[&s.chars[start..end]])
}

/// `DELETE(IN, L, P)`.
pub fn delete(s: Text, l: i64, p: i64, out: &mut Buffer) -> usize {
    let (start, end) = range(s.chars, l, p);
    join(out, &[&s.chars[..start], &s.chars[end..]])
}

/// `REPLACE(IN1, IN2, L, P)`.
pub fn replace(a: Text, b: Text, l: i64, p: i64, out: &mut Buffer) -> usize {
    let (start, end) = range(a.chars, l, p);
    join(out, &[&a.chars[..start], b.chars, &a.chars[end..]])
}

/// `INSERT(IN1, IN2, P)`: `b` after position `p` of `a`.
pub fn insert(a: Text, b: Text, p: i64, out: &mut Buffer) -> usize {
    let (head, tail) = a.chars.split_at(within(p, a.chars.len()));
    join(out, &[head, b.chars, tail])
}

/// `CONCAT` of two.
pub fn concat(a: Text, b: Text, out: &mut Buffer) -> usize {
    join(out, &[a.chars, b.chars])
}

/// What `core::fmt` writes. The longest is an LREAL with 17 digits and an exponent.
struct Formatted {
    bytes: [u8; 32],
    len: usize,
}

impl Formatted {
    fn new(value: core::fmt::Arguments) -> Self {
        let mut formatted = Self {
            bytes: [0; 32],
            len: 0,
        };
        // It can't fail: all numbers fit.
        let _ = formatted.write_fmt(value);
        formatted
    }

    fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl Write for Formatted {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let place = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        place.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// `I_TO_STR`. With `unsigned`, the bits of `v` are those of a ULINT.
pub fn int_to_str(v: i64, unsigned: bool, out: &mut Buffer) -> usize {
    let number = if unsigned {
        Formatted::new(format_args!("{}", v as u64))
    } else {
        Formatted::new(format_args!("{v}"))
    };
    join(out, &[number.bytes()])
}

/// `B_TO_STR`.
pub fn bool_to_str(v: bool, out: &mut Buffer) -> usize {
    let text: &[u8] = if v { b"TRUE" } else { b"FALSE" };
    join(out, &[text])
}

/// `F_TO_STR` (R-5.3.12).
pub fn f32_to_str(v: f32, out: &mut Buffer) -> usize {
    // `{:e}` gives the shortest digits that read back as the same value.
    let scientific = Formatted::new(format_args!("{v:e}"));
    real_to_str(f64::from(v), scientific.bytes(), out)
}

/// `D_TO_STR` (R-5.3.12).
pub fn f64_to_str(v: f64, out: &mut Buffer) -> usize {
    let scientific = Formatted::new(format_args!("{v:e}"));
    real_to_str(v, scientific.bytes(), out)
}

/// Places the point. `scientific` is such as `-1.25e-7`.
fn real_to_str(v: f64, scientific: &[u8], out: &mut Buffer) -> usize {
    if v.is_nan() {
        return join(out, &[b"NAN"]);
    }
    let sign: &[u8] = if v.is_sign_negative() { b"-" } else { b"" };
    if v.is_infinite() {
        return join(out, &[sign, b"INF"]);
    }

    let unsigned = scientific.strip_prefix(b"-").unwrap_or(scientific);
    let mut halves = unsigned.split(|&c| c == b'e');
    let mantissa = halves.next().unwrap_or_default();
    let exponent_text = halves.next().unwrap_or_default();
    let digits_of_exponent = exponent_text.strip_prefix(b"-").unwrap_or(exponent_text);
    let mut exponent = digits_of_exponent
        .iter()
        .fold(0i32, |e, c| e * 10 + i32::from(c - b'0'));
    if exponent_text.starts_with(b"-") {
        exponent = -exponent;
    }
    // The digits without the point: one before it, the others after it.
    let (first, rest) = mantissa.split_at(mantissa.len().min(1));
    let rest = rest.strip_prefix(b".").unwrap_or(rest);
    let after_point: &[u8] = if rest.is_empty() { b"0" } else { rest };

    // The exponent of the shortest digits decides, so REAL#1.0E-4, which lies just below
    // 1.0E-4, has none.
    if !(-4..16).contains(&exponent) {
        return join(out, &[sign, first, b".", after_point, b"E", exponent_text]);
    }
    const ZEROS: &[u8] = b"000000000000000";
    if exponent < 0 {
        let zeros = &ZEROS[..(-exponent - 1) as usize];
        return join(out, &[sign, b"0.", zeros, first, rest]);
    }
    let whole = exponent as usize;
    if whole < rest.len() {
        let (before, after) = rest.split_at(whole);
        join(out, &[sign, first, before, b".", after])
    } else {
        let zeros = &ZEROS[..whole - rest.len()];
        join(out, &[sign, first, rest, zeros, b".0"])
    }
}

/// Without the spaces at the start and the end. Only spaces, no tabs or line ends.
fn trim(mut s: &[u8]) -> &[u8] {
    while let [b' ', rest @ ..] = s {
        s = rest;
    }
    while let [rest @ .., b' '] = s {
        s = rest;
    }
    s
}

/// Whether there was a `-`, and what follows the sign.
fn sign(s: &[u8]) -> (bool, &[u8]) {
    match s {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, s),
    }
}

/// `STR_TO_I`: 0 for another form and for a number outside `ty` (R-5.3.13). The result of U64
/// is its bit pattern.
pub fn str_to_int(s: Text, ty: IntType) -> i64 {
    let (negative, digits) = sign(trim(s.chars));
    if digits.is_empty() {
        return 0;
    }
    let mut number: i128 = 0;
    for &c in digits {
        if !c.is_ascii_digit() {
            return 0;
        }
        // Anything above all types stays above them.
        number = number
            .saturating_mul(10)
            .saturating_add(i128::from(c - b'0'));
    }
    if negative {
        number = -number;
    }
    let bits = ty.bits();
    let (low, high) = if ty.is_signed() {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0, (1i128 << bits) - 1)
    };
    if (low..=high).contains(&number) {
        number as i64
    } else {
        0
    }
}

/// `STR_TO_B`: `'TRUE'` in any case and `'1'` (R-5.3.14).
pub fn str_to_bool(s: Text) -> bool {
    let s = trim(s.chars);
    s.eq_ignore_ascii_case(b"TRUE") || s == b"1"
}

/// The text of a real number without its spaces, when it has the form of R-5.3.13. Rust reads
/// more forms than that, such as `1.`, `.5` and `inf`.
fn real_form(s: &[u8]) -> Option<&str> {
    fn digits(s: &[u8]) -> Option<&[u8]> {
        let count = s.iter().take_while(|c| c.is_ascii_digit()).count();
        (count > 0).then(|| &s[count..])
    }

    let s = trim(s);
    let mut rest = digits(sign(s).1)?;
    if let [b'.', fraction @ ..] = rest {
        rest = digits(fraction)?;
    }
    if let [b'e' | b'E', exponent @ ..] = rest {
        rest = digits(sign(exponent).1)?;
    }
    if !rest.is_empty() {
        return None;
    }
    core::str::from_utf8(s).ok()
}

/// `STR_TO_F`: rounded once, to REAL. 0 for another form and above the range.
pub fn str_to_f32(s: Text) -> f32 {
    let number = real_form(s.chars).and_then(|text| text.parse::<f32>().ok());
    number.filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// `STR_TO_D`.
pub fn str_to_f64(s: Text) -> f64 {
    let number = real_form(s.chars).and_then(|text| text.parse::<f64>().ok());
    number.filter(|v| v.is_finite()).unwrap_or(0.0)
}
