use std::fmt;

use plc_vm::{AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES, ENCODERS};

use crate::{codes, fail, Diagnostic};

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Tok<'a> {
    /// A name or keyword, as written.
    Word(&'a str),
    /// Without sign, so up to 2147483648. Only `-2147483648` may use that last value.
    Int(u32),
    Real(f64),
    Address(Address),
    Symbol(&'static str),
    /// The end of the source. Always the last token, and nowhere else.
    End,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Address {
    Di { byte: u8, bit: u8 },
    Dq { byte: u8, bit: u8 },
    Ai(u8),
    Aq(u8),
    Encoder(u8),
}

#[derive(Copy, Clone, Debug)]
pub struct Token<'a> {
    pub tok: Tok<'a>,
    pub line: u32,
}

impl fmt::Display for Tok<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Word(word) => write!(f, "'{word}'"),
            Self::Int(v) => write!(f, "'{v}'"),
            Self::Real(v) => write!(f, "'{v:?}'"),
            Self::Address(address) => write!(f, "'{address}'"),
            Self::Symbol(symbol) => write!(f, "'{symbol}'"),
            Self::End => f.write_str("the end of the file"),
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Di { byte, bit } => write!(f, "%IX{byte}.{bit}"),
            Self::Dq { byte, bit } => write!(f, "%QX{byte}.{bit}"),
            Self::Ai(ch) => write!(f, "%IW{ch}"),
            Self::Aq(ch) => write!(f, "%QW{ch}"),
            Self::Encoder(ch) => write!(f, "%ENC{ch}"),
        }
    }
}

/// Longer symbols come first, so that `<=` is not read as `<`.
const SYMBOLS: [&str; 16] = [
    ":=", "<>", "<=", ">=", ":", ";", ",", "(", ")", "+", "-", "*", "/", "=", "<", ">",
];

pub fn tokenize(source: &str) -> Result<Vec<Token<'_>>, Diagnostic> {
    let mut tokens = Vec::new();
    let mut last_line = 1;
    for (line, text) in (1..).zip(lines(source)) {
        if let Some(c) = text.chars().find(|&c| hides_text(c)) {
            return fail(
                codes::UNEXPECTED_CHARACTER,
                line,
                format!(
                    "the character U+{:04X} is not allowed, also not in a comment: an editor \
                     doesn't show it, or shows a new line where there is none",
                    u32::from(c)
                ),
            );
        }
        let mut rest = skip_blanks(text.split("//").next().unwrap_or_default());
        while let Some(first) = rest.chars().next() {
            let (tok, len) = next_token(rest, first, line)?;
            tokens.push(Token { tok, line });
            last_line = line;
            rest = skip_blanks(&rest[len..]);
        }
    }
    tokens.push(Token {
        tok: Tok::End,
        line: last_line,
    });
    Ok(tokens)
}

/// The lines of the source. CR, LF and CR LF each end one line.
fn lines(source: &str) -> impl Iterator<Item = &str> {
    source
        .split("\r\n")
        .flat_map(|part| part.split(['\r', '\n']))
}

/// Characters that can make code look different from what the compiler reads: controls, line and
/// paragraph separators, and characters that are invisible or change the direction of the text.
fn hides_text(c: char) -> bool {
    (c.is_control() && c != '\t')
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

fn skip_blanks(text: &str) -> &str {
    text.trim_start_matches([' ', '\t'])
}

/// Reads the token at the start of `text` and returns it with its length in bytes.
fn next_token(text: &str, first: char, line: u32) -> Result<(Tok<'_>, usize), Diagnostic> {
    let length_of = |accept: fn(char) -> bool| text.find(|c| !accept(c)).unwrap_or(text.len());

    if first == '%' {
        let len = 1 + text[1..]
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '.')
            .unwrap_or(text.len() - 1);
        return Ok((Tok::Address(address(&text[..len], line)?), len));
    }
    if first.is_ascii_alphabetic() || first == '_' {
        let len = length_of(|c| c.is_ascii_alphanumeric() || c == '_');
        return Ok((Tok::Word(&text[..len]), len));
    }
    if first.is_ascii_digit() {
        let len = length_of(|c| c.is_ascii_digit() || c == '.');
        return Ok((number(&text[..len], line)?, len));
    }
    match SYMBOLS.into_iter().find(|s| text.starts_with(s)) {
        Some(symbol) => Ok((Tok::Symbol(symbol), symbol.len())),
        None => fail(
            codes::UNEXPECTED_CHARACTER,
            line,
            format!("unexpected character '{}'", first.escape_debug()),
        ),
    }
}

fn number<'a>(text: &str, line: u32) -> Result<Tok<'a>, Diagnostic> {
    let tok = if text.contains('.') {
        text.parse()
            .ok()
            .filter(|v: &f64| v.is_finite())
            .map(Tok::Real)
    } else {
        text.parse()
            .ok()
            .filter(|v| *v <= i32::MIN.unsigned_abs())
            .map(Tok::Int)
    };
    match tok {
        Some(tok) => Ok(tok),
        None => fail(
            codes::BAD_NUMBER,
            line,
            format!("'{text}' is not a valid number or is too large"),
        ),
    }
}

fn address(text: &str, line: u32) -> Result<Address, Diagnostic> {
    let upper = text.to_ascii_uppercase();
    let bits = [("%IX", DI_BYTES), ("%QX", DQ_BYTES)];
    let words = [
        ("%IW", AI_CHANNELS),
        ("%QW", AQ_CHANNELS),
        ("%ENC", ENCODERS),
    ];

    for (prefix, bytes) in bits {
        let Some(rest) = upper.strip_prefix(prefix) else {
            continue;
        };
        let Some((byte, bit)) = rest.split_once('.') else {
            break;
        };
        let (Some(byte), Some(bit)) = (digits(byte), digits(bit)) else {
            break;
        };
        if usize::from(byte) >= bytes || bit >= 8 {
            return fail(
                codes::NO_SUCH_ADDRESS,
                line,
                format!(
                    "{text} doesn't exist: {prefix} goes from {prefix}0.0 to {prefix}{}.7",
                    bytes - 1
                ),
            );
        }
        return Ok(match prefix {
            "%IX" => Address::Di { byte, bit },
            _ => Address::Dq { byte, bit },
        });
    }
    for (prefix, channels) in words {
        let Some(rest) = upper.strip_prefix(prefix) else {
            continue;
        };
        let Some(ch) = digits(rest) else {
            break;
        };
        if usize::from(ch) >= channels {
            return fail(
                codes::NO_SUCH_ADDRESS,
                line,
                format!(
                    "{text} doesn't exist: {prefix} goes from {prefix}0 to {prefix}{}",
                    channels - 1
                ),
            );
        }
        return Ok(match prefix {
            "%IW" => Address::Ai(ch),
            "%QW" => Address::Aq(ch),
            _ => Address::Encoder(ch),
        });
    }
    fail(
        codes::BAD_ADDRESS,
        line,
        format!("'{text}' is not an address; use %IX0.0, %QX0.0, %IW0, %QW0 or %ENC0"),
    )
}

/// Reads a number of digits only. A number above 255 becomes 255, which no address reaches.
fn digits(text: &str) -> Option<u8> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(text.parse().unwrap_or(u8::MAX))
}
