//! What the tests of all chapters use.

use plc_lang::v2::lexer::{tokenize, TokenKind};
use plc_lang::v2::{Diagnostic, FileId, LineIndex, Problem, SourceFile, Sources};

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

pub fn source(path: &str, text: &str) -> SourceFile {
    SourceFile {
        path: path.to_string(),
        text: text.as_bytes().to_vec(),
    }
}

/// The errors of reading the files, without checking names and types.
pub fn read(files: &[SourceFile]) -> Vec<Diagnostic> {
    let sources = Sources::new(files);
    let parsed = sources.parse();
    sources.diagnostics(parsed.into_iter().flat_map(|p| p.problems).collect())
}

/// The errors of reading one text.
pub fn syntax(text: &str) -> Vec<Diagnostic> {
    read(&[source("src/a.st", text)])
}

/// Code and line of each.
pub fn short(diagnostics: &[Diagnostic]) -> Vec<(&'static str, u32)> {
    diagnostics.iter().map(|d| (d.code, d.line)).collect()
}

/// Code and line of each error of reading one text.
pub fn syntax_errors(text: &str) -> Vec<(&'static str, u32)> {
    short(&syntax(text))
}

/// The statements stand on line 2 of a PROGRAM.
pub fn in_program(statements: &str) -> String {
    format!("PROGRAM Main\n{statements}\nEND_PROGRAM\n")
}

/// Each of these statements alone, on line 2, gives this one error of reading.
pub fn statements_refused(code: &str, statements: &[&str]) {
    for statement in statements {
        let errors = syntax(&in_program(statement));
        let shown = &statement[..statement.len().min(200)];
        assert_eq!(short(&errors), [(code, 2)], "{shown}\n{errors:#?}");
    }
}

/// Each of these statements can be read.
pub fn statements_read(statements: &[&str]) {
    for statement in statements {
        let errors = syntax_errors(&in_program(statement));
        let shown = &statement[..statement.len().min(200)];
        assert_eq!(errors, [], "{shown}");
    }
}
