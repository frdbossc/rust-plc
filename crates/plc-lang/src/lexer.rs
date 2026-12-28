//! Text to tokens (chapter 1 of `docs/language.md`).
//!
//! The tokens together are exactly the text of the file, also when there are errors in it.

use std::collections::HashSet;

use super::literal::{self, elementary, hides_text};
use super::names::{Keyword, NoCase};
use super::source::{FileId, Problem, Span};
use super::{codes, literal::Wrong};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: u32,
    pub len: u32,
}

impl Token {
    pub fn span(&self) -> Span {
        Span {
            start: self.start,
            end: self.start + self.len,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// Spaces and tabs, and the byte order mark.
    Blank,
    /// CR, LF or CR LF.
    LineEnd,
    Comment,
    /// Characters that don't belong here. The parser skips them; the error is already reported.
    Unknown,
    /// A name or keyword. After an error also `#name`, `"name"` and names with other letters.
    Word,
    /// A number that [`literal::number`] accepts.
    Number,
    /// A time that [`literal::time`] accepts.
    Time,
    /// A string with its quotes, that [`literal::string`] accepts.
    Text,
    /// An address that [`literal::address`] accepts.
    Address,
    /// `%X3` after a point.
    Partial,
    Symbol(Sym),
    /// A number, time, string or address with an error, which is already reported.
    Bad,
    /// The end of the file. Always the last token, and empty.
    End,
}

impl TokenKind {
    /// Whether the parser doesn't see it.
    pub fn is_blank(self) -> bool {
        matches!(
            self,
            Self::Blank | Self::LineEnd | Self::Comment | Self::Unknown
        )
    }
}

macro_rules! symbols {
    ($($name:ident $text:literal,)*) => {
        #[derive(Copy, Clone, Debug, PartialEq, Eq)]
        pub enum Sym { $($name,)* }

        impl Sym {
            pub const fn text(self) -> &'static str {
                match self { $(Self::$name => $text,)* }
            }
        }

        const SYMBOLS: &[(&str, Sym)] = &[$(($text, Sym::$name),)*];
    };
}

// Longer symbols come first, so that `<=` is not read as `<`.
symbols! {
    Assign ":=", Output "=>", NotEqual "<>", LessEqual "<=", GreaterEqual ">=", Power "**",
    Range "..",
    Colon ":", Semicolon ";", Comma ",", Point ".", Open "(", Close ")", OpenIndex "[",
    CloseIndex "]", Plus "+", Minus "-", Times "*", Divide "/", Equal "=", Less "<",
    Greater ">", And "&", Hash "#",
}

/// Signs from other languages, and what to write here. They count as that sign.
const FOREIGN: &[(&str, Sym, &str)] = &[
    ("==", Sym::Equal, "write = to compare"),
    ("!=", Sym::NotEqual, "write <> for 'not equal'"),
    ("&&", Sym::And, "write AND"),
];

pub struct Lexed {
    pub tokens: Vec<Token>,
    pub problems: Vec<Problem>,
    /// The last comment has no end, so everything behind it is missing.
    pub open_comment: bool,
}

pub fn tokenize(file: FileId, text: &str) -> Lexed {
    let mut lexer = Lexer {
        file,
        text,
        pos: 0,
        tokens: Vec::with_capacity(text.len() / 3),
        problems: Vec::new(),
        reported: HashSet::new(),
        open_comment: false,
    };
    lexer.run();
    Lexed {
        tokens: lexer.tokens,
        problems: lexer.problems,
        open_comment: lexer.open_comment,
    }
}

struct Lexer<'a> {
    file: FileId,
    text: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    problems: Vec<Problem>,
    /// Wrong names that already have an error, so that each gives only one.
    reported: HashSet<NoCase<'a>>,
    open_comment: bool,
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// How many signs stand here. More than one is an error, but still one literal.
fn signs(text: &str) -> usize {
    text.bytes()
        .take_while(|b| matches!(b, b'-' | b'+'))
        .count()
}

/// Letters of other alphabets, which people try to use in names.
fn is_foreign(c: char) -> bool {
    !c.is_ascii() && c.is_alphanumeric()
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }

    fn report(&mut self, code: &'static str, start: usize, end: usize, message: impl Into<String>) {
        self.problems.push(Problem {
            code,
            file: self.file,
            span: Span {
                start: start as u32,
                end: end as u32,
            },
            message: message.into(),
            help: None,
        });
    }

    /// Adds the next `len` bytes as one token.
    fn push(&mut self, kind: TokenKind, len: usize) {
        self.tokens.push(Token {
            kind,
            start: self.pos as u32,
            len: len as u32,
        });
        self.pos += len;
    }

    /// Adds the next `len` bytes as `kind`, or as `Bad` with the error.
    fn push_checked<T>(&mut self, kind: TokenKind, len: usize, result: Result<T, Wrong>) {
        let kind = match result {
            Ok(_) => kind,
            Err((code, message)) => {
                self.report(code, self.pos, self.pos + len, message);
                TokenKind::Bad
            }
        };
        self.push(kind, len);
    }

    /// The kind of the last token, when nothing is between it and here.
    fn last_kind(&self) -> Option<TokenKind> {
        self.tokens.last().map(|token| token.kind)
    }

    fn run(&mut self) {
        if self.text.starts_with('\u{feff}') {
            self.push(TokenKind::Blank, '\u{feff}'.len_utf8());
        }
        while let Some(first) = self.rest().chars().next() {
            self.token(first);
        }
        self.push(TokenKind::End, 0);
    }

    fn token(&mut self, first: char) {
        let rest = self.rest();
        let run = |accept: fn(char) -> bool| rest.find(|c| !accept(c)).unwrap_or(rest.len());
        match first {
            ' ' | '\t' => self.push(TokenKind::Blank, run(|c| c == ' ' || c == '\t')),
            '\r' if rest.starts_with("\r\n") => self.push(TokenKind::LineEnd, 2),
            '\r' | '\n' => self.push(TokenKind::LineEnd, 1),
            '\'' => self.string(),
            '"' => self.quoted_name(),
            '%' => self.address(),
            '#' => self.hash(),
            '{' => {
                let len = rest
                    .find('}')
                    .map_or_else(|| run(|c| !matches!(c, '\r' | '\n')), |i| i + 1);
                let message = "a pragma {...} is not supported; remove it";
                self.report(codes::NOT_SUPPORTED, self.pos, self.pos + len, message);
                self.push(TokenKind::Unknown, len);
            }
            '^' => {
                let message = "^ is not supported: there are no pointers; use VAR_IN_OUT";
                self.report(codes::NOT_SUPPORTED, self.pos, self.pos + 1, message);
                self.push(TokenKind::Unknown, 1);
            }
            _ if rest.starts_with("//") => {
                let len = run(|c| !matches!(c, '\r' | '\n'));
                self.comment_token(len);
            }
            _ if rest.starts_with("(*") => self.block_comment("(*", "*)"),
            _ if rest.starts_with("/*") => self.block_comment("/*", "*/"),
            _ if rest.starts_with("*)") || rest.starts_with("*/") => {
                let message = format!("this {} ends no comment", &rest[..2]);
                self.report(codes::SYNTAX, self.pos, self.pos + 2, message);
                self.push(TokenKind::Unknown, 2);
            }
            _ if first.is_ascii_digit() => self.number(),
            _ if is_name(first) || is_foreign(first) => self.word(),
            _ => self.symbol(first),
        }
    }

    /// Reports the first character of the next `len` bytes that is forbidden everywhere.
    fn check_hidden(&mut self, len: usize) {
        let text = &self.text[self.pos..self.pos + len];
        if let Some((at, c)) = text.char_indices().find(|(_, c)| hides_text(*c)) {
            let start = self.pos + at;
            let message = format!(
                "the character U+{:04X} is not allowed, also not in a comment or string: an \
                 editor doesn't show it, or shows the text in another way than it is read",
                u32::from(c)
            );
            self.report(codes::BAD_CHARACTER, start, start + c.len_utf8(), message);
        }
    }

    fn comment_token(&mut self, len: usize) {
        self.check_hidden(len);
        self.push(TokenKind::Comment, len);
    }

    fn block_comment(&mut self, open: &str, close: &str) {
        let bytes = self.rest().as_bytes();
        let (open, close) = (open.as_bytes(), close.as_bytes());
        let mut depth = 0usize;
        let mut at = 0;
        loop {
            let Some(two) = bytes.get(at..at + 2) else {
                let message = format!(
                    "this comment has no end; write {} behind it",
                    String::from_utf8_lossy(close)
                );
                self.report(codes::NOT_CLOSED, self.pos, self.pos + 2, message);
                self.open_comment = true;
                at = bytes.len();
                break;
            };
            if two == open {
                depth += 1;
                at += 2;
            } else if two == close {
                depth -= 1;
                at += 2;
                if depth == 0 {
                    break;
                }
            } else {
                at += 1;
            }
        }
        self.comment_token(at);
    }

    fn word(&mut self) {
        let rest = self.rest();
        let len = rest
            .find(|c| !is_name(c) && !is_foreign(c))
            .unwrap_or(rest.len());
        let word = &rest[..len];
        if rest[len..].starts_with('#') && self.literal_with_type(word) {
            return;
        }
        let wrong = if let Some(c) = word.chars().find(|c| is_foreign(*c)) {
            Some((
                codes::BAD_CHARACTER,
                format!("'{c}' can't be in a name; use the letters A to Z, digits and _"),
            ))
        } else if word.bytes().all(|b| b == b'_') {
            let message = format!("'{word}' is not a name: it needs a letter or a digit");
            Some((codes::SYNTAX, message))
        } else {
            None
        };
        if let Some((code, message)) = wrong {
            if self.reported.insert(NoCase(word)) {
                self.report(code, self.pos, self.pos + len, message);
            }
        }
        self.push(TokenKind::Word, len);
    }

    /// `INT#5`, `T#5s`. False when `word` and the `#` behind it are something else.
    fn literal_with_type(&mut self, word: &str) -> bool {
        let rest = self.rest();
        let after = word.len() + 1;
        let is_time = ["T", "TIME"].iter().any(|t| t.eq_ignore_ascii_case(word));
        let unsupported = match Keyword::find(word) {
            Some(Keyword::String) => Some("a string with a type name"),
            Some(Keyword::Unsupported(feature)) => Some(feature),
            _ if ["LT", "D", "LD"]
                .iter()
                .any(|t| t.eq_ignore_ascii_case(word))
                && rest[after..].starts_with(|c: char| c.is_ascii_digit() || c == '-') =>
            {
                Some("a date or a long time; a time is written as T#5s")
            }
            _ => None,
        };
        if let Some(feature) = unsupported {
            let quote = rest[after..].starts_with('\'');
            let len = after + if quote { 0 } else { self.literal_len(after) };
            let message = format!("{}: this version doesn't support {feature}", &rest[..len]);
            self.report(codes::NOT_SUPPORTED, self.pos, self.pos + len, message);
            self.push(
                if quote {
                    TokenKind::Unknown
                } else {
                    TokenKind::Bad
                },
                len,
            );
            return true;
        }
        if is_time {
            let sign = signs(&rest[after..]);
            let len = after + sign + self.literal_len(after + sign);
            self.push_checked(TokenKind::Time, len, literal::time(&rest[..len]));
            return true;
        }
        let digit_or_minus = rest[after..].starts_with(|c: char| c.is_ascii_digit() || c == '-');
        if elementary(word).is_some() || digit_or_minus {
            let sign = signs(&rest[after..]);
            let len = after + sign + self.number_len(after + sign, true);
            self.push_checked(TokenKind::Number, len, literal::number(&rest[..len]));
            return true;
        }
        false
    }

    /// Letters, digits and points that are followed by a digit, from `at` on.
    fn literal_len(&self, at: usize) -> usize {
        let bytes = &self.rest().as_bytes()[at..];
        let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
        let mut len = 0;
        while let Some(byte) = bytes.get(len) {
            let part =
                byte.is_ascii_alphanumeric() || *byte == b'_' || (*byte == b'.' && digit(len + 1));
            if !part {
                break;
            }
            len += 1;
        }
        len
    }

    fn number(&mut self) {
        // Straight after a point it is a bit number, so `w.1.5` is not the real 1.5.
        let after_point = self.last_kind() == Some(TokenKind::Symbol(Sym::Point));
        let len = self.number_len(0, !after_point);
        self.push_checked(TokenKind::Number, len, literal::number(&self.rest()[..len]));
    }

    /// Length of the number at `at`, with everything that is wrongly attached to it, so that
    /// `12ab` gives one error.
    fn number_len(&self, at: usize, fraction: bool) -> usize {
        let bytes = &self.rest().as_bytes()[at..];
        let is = |i: usize, accept: fn(&u8) -> bool| bytes.get(i).is_some_and(accept);
        let name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
        let run = |mut i: usize| {
            while is(i, name) {
                i += 1;
            }
            i
        };
        let is_point = |i: usize| bytes.get(i) == Some(&b'.');

        let mut end = run(0);
        if bytes.get(end) == Some(&b'#') {
            return run(end + 1);
        }
        let only_digits = bytes[..end]
            .iter()
            .all(|b| b.is_ascii_digit() || *b == b'_');
        if fraction && only_digits && is_point(end) && !is_point(end + 1) {
            // With `1.` the point belongs to the number too: a real without its digit.
            end = run(end + 1);
            // `1.5.2` is one mistake.
            while is_point(end) && is(end + 1, u8::is_ascii_digit) {
                end = run(end + 1);
            }
        }
        // The sign of an exponent. In `16#1E-3` it is a minus, so not after a base.
        let exponent = end > 0 && matches!(bytes[end - 1], b'e' | b'E');
        let digits_before = bytes[..end.saturating_sub(1)]
            .iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b'_' | b'.'));
        if exponent
            && digits_before
            && fraction
            && matches!(bytes.get(end), Some(b'+' | b'-'))
            && is(end + 1, u8::is_ascii_digit)
        {
            end = run(end + 1);
        }
        end
    }

    fn string(&mut self) {
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let mut at = 1;
        // `''` in a string is how other languages write a quote. As one token it is one error.
        let mut doubled = false;
        let closed = loop {
            match bytes.get(at) {
                None | Some(b'\r' | b'\n') => break false,
                Some(b'$')
                    if bytes
                        .get(at + 1)
                        .is_some_and(|b| !matches!(b, b'\r' | b'\n')) =>
                {
                    at += 2;
                }
                Some(b'\'') if bytes.get(at + 1) == Some(&b'\'') => {
                    doubled = true;
                    at += 2;
                }
                Some(b'\'') => {
                    at += 1;
                    break true;
                }
                Some(_) => at += 1,
            }
        };
        // `$` may stand before a character of more than one byte.
        while !rest.is_char_boundary(at) {
            at += 1;
        }
        let before = self.problems.len();
        self.check_hidden(at);
        let start = self.pos;
        if !closed {
            let message = "this string has no end; a string ends with ' on the same line";
            self.report(codes::BAD_STRING, start, start + at, message);
        } else if doubled {
            let message = "write $' for a quote inside a string";
            self.report(codes::BAD_STRING, start, start + at, message);
        } else if self.problems.len() == before {
            let inside = &rest[1..at - 1];
            if let Err((wrong_at, (code, message))) = literal::string(inside) {
                let c = inside[wrong_at..].chars().next().map_or(1, char::len_utf8);
                let wrong_at = start + 1 + wrong_at;
                self.report(code, wrong_at, wrong_at + c, message);
            }
        }
        let good = self.problems.len() == before;
        self.push(
            if good {
                TokenKind::Text
            } else {
                TokenKind::Bad
            },
            at,
        );
    }

    /// `"name"`, as in SCL.
    fn quoted_name(&mut self) {
        let rest = self.rest();
        let end = rest[1..].find(['"', '\r', '\n']).map(|i| i + 1);
        let Some(end) = end.filter(|end| rest[*end..].starts_with('"')) else {
            let message = "\" is not used here; a string stands between single quotes: 'text'";
            self.report(codes::BAD_STRING, self.pos, self.pos + 1, message);
            self.push(TokenKind::Unknown, 1);
            return;
        };
        let name = &rest[1..end];
        let len = end + 1;
        let simple = !name.is_empty()
            && name.chars().all(is_name)
            && !name.starts_with(|c: char| c.is_ascii_digit());
        if self.reported.insert(NoCase(&rest[..len])) {
            let message = if simple {
                format!(
                    "write {name} without quotes; a string stands between single quotes: '{name}'"
                )
            } else {
                format!(
                    "\"{name}\" is not a name here: use letters, digits and _, without quotes; \
                     a string stands between single quotes"
                )
            };
            self.report(codes::SCL_NAME, self.pos, self.pos + len, message);
        }
        self.push(
            if simple {
                TokenKind::Word
            } else {
                TokenKind::Bad
            },
            len,
        );
    }

    fn hash(&mut self) {
        let rest = self.rest();
        let len = rest[1..].find(|c| !is_name(c)).unwrap_or(rest.len() - 1);
        let name = &rest[1..1 + len];
        let is_word = !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit());
        if self.last_kind() == Some(TokenKind::Word) && is_word {
            self.push(TokenKind::Symbol(Sym::Hash), 1);
        } else if is_word {
            if self.reported.insert(NoCase(&rest[..1 + len])) {
                let message = format!("write {name} without #");
                self.report(codes::SCL_NAME, self.pos, self.pos + 1 + len, message);
            }
            self.push(TokenKind::Word, 1 + len);
        } else {
            let message = "# stands between a type and a value, without blanks, as in INT#5";
            self.report(codes::BAD_CHARACTER, self.pos, self.pos + 1, message);
            self.push(TokenKind::Unknown, 1);
        }
    }

    fn address(&mut self) {
        let rest = self.rest();
        let mut len = 1 + self.literal_len(1);
        if self.last_kind() == Some(TokenKind::Symbol(Sym::Point)) {
            self.push(TokenKind::Partial, len);
            return;
        }
        if len == 1 {
            let message = "% starts an address, such as %IX0.0; write MOD for a remainder";
            self.report(codes::BAD_ADDRESS, self.pos, self.pos + 1, message);
            self.push(TokenKind::Unknown, 1);
            return;
        }
        if rest[len..].starts_with('*') && rest[1..len].bytes().all(|b| b.is_ascii_alphabetic()) {
            len += 1;
        }
        self.push_checked(TokenKind::Address, len, literal::address(&rest[..len]));
    }

    fn symbol(&mut self, first: char) {
        let rest = self.rest();
        for (text, sym, message) in FOREIGN {
            if rest.starts_with(text) {
                self.report(codes::SYNTAX, self.pos, self.pos + text.len(), *message);
                self.push(TokenKind::Symbol(*sym), text.len());
                return;
            }
        }
        if let Some((text, sym)) = SYMBOLS.iter().find(|(text, _)| rest.starts_with(text)) {
            self.push(TokenKind::Symbol(*sym), text.len());
            return;
        }
        let len = first.len_utf8();
        if hides_text(first) {
            self.check_hidden(len);
        } else {
            let message = match first {
                '\u{a0}' => "this is a no-break space (U+00A0); write a normal space".to_string(),
                '\u{2018}' | '\u{2019}' | '\u{201c}' | '\u{201d}' => {
                    format!("'{first}' is a typographic quote; write '")
                }
                '|' => "'|' is not used here; write OR".to_string(),
                '!' => "'!' is not used here; write NOT".to_string(),
                '\u{2013}' | '\u{2212}' => format!("'{first}' is not a minus sign; write -"),
                _ => format!("'{first}' is not used in the language"),
            };
            self.report(codes::BAD_CHARACTER, self.pos, self.pos + len, message);
        }
        self.push(TokenKind::Unknown, len);
    }
}
