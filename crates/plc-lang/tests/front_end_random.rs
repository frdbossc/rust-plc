//! Random and damaged text: the front end never panics, always comes to an end, and loses
//! nothing of the text.

use plc_lang::v2::lexer::{tokenize, TokenKind};
use plc_lang::v2::FileId;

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
