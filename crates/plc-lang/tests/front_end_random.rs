//! Random and damaged text: the front end never panics, always comes to an end, and loses
//! nothing of the text.

use std::time::Instant;

use plc_lang::v2::lexer::{tokenize, TokenKind};
use plc_lang::v2::{parse, FileId};

/// SplitMix64. The same seed gives the same sequence.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Pieces that are likely to meet in a wrong way.
const PIECES: &[&str] = &[
    " ", "\n", "\r", "\r\n", "\t", ";", ":", "=", ":=", "=>", "<", ">", "<>", "*", "**", "/", "//",
    "(*", "*)", "/*", "*/", "(", ")", "[", "]", ",", ".", "..", "+", "-", "&", "#", "%", "'", "\"",
    "$", "{", "}", "^", "?", "_", "0", "1", "9", "42", "16#", "2#", "1.5", "E", "e-", "1E3",
    "INT#", "T#", "5s", "1h", "ms", "BOOL#", "%IX0.0", "%QW", "%M", "X3", "a", "b1", "Mode",
    "Auto", "é", "€", "\u{feff}", "\u{200b}", "\0", "\u{e000}", "😀",
];

fn random_text(rng: &mut Rng) -> String {
    let count = rng.below(40);
    (0..count)
        .map(|_| PIECES[rng.below(PIECES.len())])
        .collect()
}

fn check_tokens(text: &str) {
    let lexed = tokenize(FileId(0), text);
    let mut end = 0;
    for token in &lexed.tokens {
        assert_eq!(token.start as usize, end, "{text:?}");
        end += token.len as usize;
        assert!(text.is_char_boundary(end), "{text:?}");
        assert_eq!(token.len == 0, token.kind == TokenKind::End, "{text:?}");
    }
    assert_eq!(end, text.len(), "{text:?}");
    let last = lexed.tokens.last().map(|token| token.kind);
    assert_eq!(last, Some(TokenKind::End));
    // What is wrong always has an error.
    let wrong = |kind| matches!(kind, TokenKind::Unknown | TokenKind::Bad);
    if lexed.tokens.iter().any(|token| wrong(token.kind)) {
        assert!(!lexed.problems.is_empty(), "{text:?}");
    }
    for problem in &lexed.problems {
        assert!(problem.span.end as usize <= text.len(), "{text:?}");
        assert!(
            text.is_char_boundary(problem.span.start as usize),
            "{text:?}"
        );
    }
}

#[test]
fn the_tokens_of_random_text_are_that_text() {
    let mut rng = Rng(1);
    for _ in 0..200_000 {
        check_tokens(&random_text(&mut rng));
    }
}

/// Words of whole programs, so that random text gets deep into the parser.
const WORDS: &[&str] = &[
    "PROGRAM",
    "END_PROGRAM",
    "FUNCTION",
    "END_FUNCTION",
    "FUNCTION_BLOCK",
    "END_FUNCTION_BLOCK",
    "TYPE",
    "END_TYPE",
    "STRUCT",
    "END_STRUCT",
    "VAR",
    "VAR_INPUT",
    "VAR_IN_OUT",
    "VAR_GLOBAL",
    "CONSTANT",
    "RETAIN",
    "END_VAR",
    "AT",
    "ARRAY",
    "OF",
    "STRING",
    "INT",
    "REAL",
    "BOOL",
    "TIME",
    "IF",
    "THEN",
    "ELSIF",
    "ELSE",
    "END_IF",
    "CASE",
    "END_CASE",
    "FOR",
    "TO",
    "BY",
    "DO",
    "END_FOR",
    "WHILE",
    "END_WHILE",
    "REPEAT",
    "UNTIL",
    "END_REPEAT",
    "EXIT",
    "RETURN",
    "AND",
    "OR",
    "NOT",
    "MOD",
    "TRUE",
    "METHOD",
    "END_METHOD",
    "UNION",
    "POINTER",
    "a",
    "b",
    "M",
    "t",
    "1",
    "2",
    "1.5",
    "T#5s",
    "'x'",
    "%IX0.0",
    ":=",
    "=>",
    ":",
    ";",
    ";",
    ";",
    ",",
    ".",
    "..",
    "(",
    ")",
    "[",
    "]",
    "+",
    "-",
    "*",
    "**",
    "=",
    "<",
    "#",
    "\n",
    "\n",
    "(*",
    "*)",
    "//",
    "?",
];

fn random_words(rng: &mut Rng) -> String {
    let count = rng.below(80);
    let words = (0..count).map(|_| WORDS[rng.below(WORDS.len())]);
    words.collect::<Vec<_>>().join(" ")
}

/// Reads the text and checks what must always hold.
fn check_parser(text: &str) {
    let parsed = parse(FileId(0), text);
    let starts = parsed.problems.iter().map(|p| p.span.start);
    assert!(starts.max().unwrap_or(0) as usize <= text.len(), "{text:?}");
    // Text that isn't read has an error.
    let words = parsed.tokens.iter().filter(|t| !t.kind.is_blank()).count();
    if parsed.parts.is_empty() && words > 1 {
        let start: String = text.chars().take(200).collect();
        assert!(!parsed.problems.is_empty(), "{start:?}");
    }
}

#[test]
fn random_words_are_read_to_the_end() {
    let mut rng = Rng(2);
    for _ in 0..200_000 {
        check_parser(&random_words(&mut rng));
        check_parser(&random_text(&mut rng));
    }
}

/// A valid program with every kind of part and statement.
const VALID: &str = include_str!("programs/all_statements.st");

#[test]
fn damaged_programs_are_read_to_the_end() {
    assert_eq!(parse(FileId(0), VALID).problems, []);
    let mut rng = Rng(3);
    let bounds: Vec<usize> = (0..=VALID.len())
        .filter(|i| VALID.is_char_boundary(*i))
        .collect();
    for _ in 0..20_000 {
        let mut text = VALID.to_string();
        let (a, b) = (
            bounds[rng.below(bounds.len())],
            bounds[rng.below(bounds.len())],
        );
        match rng.below(4) {
            // Cut a piece out, of any size or a few characters.
            0 => text.replace_range(a.min(b)..a.max(b), ""),
            1 => {
                let end = bounds.iter().copied().find(|i| *i >= a + rng.below(8));
                text.replace_range(a..end.unwrap_or(a).max(a), "");
            }
            2 => text.insert_str(a, WORDS[rng.below(WORDS.len())]),
            _ => {
                let piece = VALID[a.min(b)..a.max(b)].to_string();
                text.insert_str(a, &piece[..piece.floor_char_boundary(200)]);
            }
        }
        check_parser(&text);
    }
}

/// Text that makes a careless parser look at everything again for each word.
#[test]
fn long_text_of_any_kind_is_read_in_bounded_time() {
    for piece in [
        "x := 5; ",
        "x := ",
        "(",
        ")",
        "[",
        "a ",
        "a.",
        "a,",
        "1 ",
        "1,",
        "- ",
        ";",
        ":",
        "\n",
        "IF a THEN ",
        "END_IF ",
        "ELSE ",
        "CASE a OF 1: ",
        "1: ",
        "METHOD x ",
        "END_METHOD ",
        "VAR x := 5; ",
        "VAR a : INT; ",
        "TYPE A : ",
        "TYPE A : STRUCT ",
        "STRUCT ",
        "UNION ",
        "PROGRAM ",
        "PROGRAM P VAR x := 1; END_VAR ",
        "GOTO x; ",
        "(* ",
        "'",
        "\"",
        "#a ",
        "é ",
        "?",
        "%",
        "{",
        "a : (",
        "ARRAY[1..2] OF ",
        "f(a := ",
        "POINTER TO ",
        "a : POINTER ",
        "1.",
        "16#",
        "T#1h",
        "a**",
        "NOT ",
        "REPEAT ",
        "UNTIL ",
        "EXTENDS ",
        "a AT ",
    ] {
        for front in [
            "",
            "PROGRAM P\n",
            "PROGRAM P VAR ",
            "TYPE ",
            "PROGRAM P\nCASE a OF 1: ",
        ] {
            let text = format!("{front}{}", piece.repeat(200_000 / piece.len()));
            let start = Instant::now();
            check_parser(&text);
            let seconds = start.elapsed().as_secs_f64();
            assert!(seconds < 2.0, "{front:?} {piece:?} took {seconds} s");
        }
    }
}
