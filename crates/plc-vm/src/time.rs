//! TIME as text, as in a program: `T#1h2m3.5s` (section 1.5 of `docs/language.md`).

use alloc::format;
use alloc::string::{String, ToString};

/// The units, from large to small: name, nanoseconds, and how many of them make one of the next
/// larger unit.
const UNITS: [(&str, u64, u64); 7] = [
    ("d", 86_400_000_000_000, u64::MAX),
    ("h", 3_600_000_000_000, 24),
    ("m", 60_000_000_000, 60),
    ("s", 1_000_000_000, 60),
    ("ms", 1_000_000, 1000),
    ("us", 1_000, 1000),
    ("ns", 1, 1000),
];

/// All parts that aren't 0, such as `T#1m30s500ms`, `T#-5ms` and `T#0s`.
pub fn to_text(ns: i64) -> String {
    let mut text = String::from(if ns < 0 { "T#-" } else { "T#" });
    let mut left = ns.unsigned_abs();
    if left == 0 {
        text += "0s";
    }
    for (name, size, _) in UNITS {
        if left >= size {
            text += &format!("{}{name}", left / size);
            left %= size;
        }
    }
    text
}

/// The value of digits with single underscores between them. A number that is too large gives
/// the largest one. `None` for anything else.
fn digits(text: &str) -> Option<u64> {
    let grouped = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    text.split('_').all(grouped).then(|| {
        let digits = text.bytes().filter(u8::is_ascii_digit);
        digits.fold(0u64, |value, digit| {
            value
                .saturating_mul(10)
                .saturating_add(u64::from(digit - b'0'))
        })
    })
}

/// Reads every form of R-1.5.1 to R-1.5.7. Gives nanoseconds, or what is wrong.
pub fn parse(text: &str) -> Result<i64, String> {
    let bad = |why: &str| Err(format!("'{text}' is not a time: {why}"));
    let (word, rest) = text.split_once('#').unwrap_or_default();
    if !["T", "TIME"].iter().any(|t| t.eq_ignore_ascii_case(word)) {
        return bad("it must start with T#, as in T#5s");
    }
    let (negative, mut rest) = match rest.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    if rest.is_empty() {
        return bad("a number with a unit must follow, as in T#5s");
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
        let Some(whole) = digits(whole).filter(|_| fraction.is_none_or(|f| digits(f).is_some()))
        else {
            return bad("each part is a number and a unit, as in T#1h30m");
        };
        let is_unit = |(name, ..): &(&str, u64, u64)| name.eq_ignore_ascii_case(unit);
        let Some(index) = UNITS.iter().position(is_unit) else {
            return bad(&if unit.is_empty() {
                format!("the unit is missing after {number}; use d, h, m, s, ms, us or ns")
            } else {
                format!("'{unit}' is not a unit; use d, h, m, s, ms, us or ns")
            });
        };
        let (name, ns, limit) = UNITS[index];
        let ns = i128::from(ns);
        if last_unit.is_some_and(|last| index <= last) {
            return bad("the units go from large to small, each once: d h m s ms us ns");
        }
        if last_unit.is_some() && whole >= limit {
            return bad(&format!(
                "only the first part can be {limit} {name} or more"
            ));
        }
        // Both fit easily: 64 bits times at most 47 bits.
        total += i128::from(whole) * ns;
        if let Some(fraction) = fraction {
            if !tail.is_empty() {
                return bad("only the last part can have a point");
            }
            let used = fraction.trim_end_matches(['0', '_']);
            let count = used.bytes().filter(u8::is_ascii_digit).count() as u32;
            // One day is 2^16 * 5^11 * 27 ns, so with more than 16 digits it is never whole.
            let part = match (count, digits(used)) {
                (0, _) => Some(0),
                (1..=16, Some(value)) => {
                    let scale = 10i128.pow(count);
                    let value = i128::from(value) * ns;
                    (value % scale == 0).then(|| value / scale)
                }
                _ => None,
            };
            let Some(part) = part else {
                return bad("the smallest step is 1 ns");
            };
            total += part;
        }
        last_unit = Some(index);
        rest = tail;
    }
    let total = if negative { -total } else { total };
    i64::try_from(total)
        .map_err(|_| format!("'{text}' is too long: TIME goes up to about 292 years"))
}

/// What a message says about a value that isn't a time.
pub(super) fn wanted() -> String {
    "a time such as \"T#1m30s\"".to_string()
}
