//! What the tests of all chapters use.

use plc_lang::v2::lexer::{tokenize, TokenKind};
use plc_lang::v2::{FileId, LineIndex, Problem};

/// The problems of the lexer.
pub fn lexer_problems(text: &str) -> Vec<Problem> {
    tokenize(FileId(0), text).problems
}

/// Code and line of each error of the lexer.
pub fn lexer_errors(text: &str) -> Vec<(&'static str, u32)> {
    let lines = LineIndex::new(text.as_bytes());
    let problems = lexer_problems(text);
    problems
        .iter()
        .map(|p| (p.code, lines.line(p.span.start)))
        .collect()
}

/// The tokens that the parser sees, with their text. Every text must give its own text back.
pub fn tokens(text: &str) -> Vec<(TokenKind, &str)> {
    let lexed = tokenize(FileId(0), text);
    let mut end = 0;
    for token in &lexed.tokens {
        assert_eq!(token.start, end, "a gap or overlap in {text:?}");
        end += token.len;
    }
    assert_eq!(end as usize, text.len(), "{text:?}");
    let seen = lexed.tokens.iter().filter(|t| !t.kind.is_blank());
    seen.filter(|t| t.kind != TokenKind::End)
        .map(|t| (t.kind, &text[t.span().range()]))
        .collect()
}

/// The texts of the tokens that the parser sees.
pub fn words(text: &str) -> Vec<&str> {
    tokens(text).into_iter().map(|(_, text)| text).collect()
}
