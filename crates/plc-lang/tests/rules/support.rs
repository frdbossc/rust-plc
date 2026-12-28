//! What the tests of all chapters use.

use plc_lang::lexer::{tokenize, TokenKind};
use plc_lang::literal::Value;
use plc_lang::tree::{ExpressionKind, StatementKind};
use plc_lang::types::Start;
use plc_lang::{analyze, consts, Diagnostic, FileId, LineIndex, Problem, SourceFile, Sources};

/// The problems of the lexer.
pub fn lexer_problems(text: &str) -> Vec<Problem> {
    tokenize(FileId(0), text).problems.into_vec()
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

/// The text of the only token, which must be a wrong literal.
pub fn one_bad_token(text: &str) -> &str {
    match tokens(text)[..] {
        [(TokenKind::Bad(_), text)] => text,
        ref other => panic!("{text}: {other:?}"),
    }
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

/// All errors and warnings of one text.
pub fn check(text: &str) -> Vec<Diagnostic> {
    analyze(&[source("src/a.st", text)]).diagnostics
}

/// Code and line of each error and warning.
pub fn errors(text: &str) -> Vec<(&'static str, u32)> {
    short(&check(text))
}

/// A PROGRAM with these variables on line 3 and these statements on line 5.
pub fn main_with(variables: &str, statements: &str) -> String {
    format!("PROGRAM Main\nVAR\n{variables}\nEND_VAR\n{statements}\nEND_PROGRAM\n")
}

/// The text has no errors and no warnings.
pub fn accepted(text: &str) {
    let found = check(text);
    assert_eq!(found, [], "{text}");
}

/// Each of these statements has this one error, alone in a PROGRAM with these variables.
pub fn refused_in(variables: &str, code: &str, statements: &[&str]) {
    for statement in statements {
        let found = check(&main_with(variables, statement));
        assert_eq!(short(&found), [(code, 5)], "{statement}\n{found:#?}");
    }
}

/// Each of these statements is right in a PROGRAM with these variables.
pub fn accepted_in(variables: &str, statements: &[&str]) {
    for statement in statements {
        let found = check(&main_with(variables, statement));
        let found: Vec<_> = found.into_iter().filter(|d| d.code != "W0102").collect();
        assert_eq!(found, [], "{statement}");
    }
}

/// Type of an expression, and its value when it is constant.
pub fn typed(variables: &str, expression: &str) -> (String, Option<Value>) {
    typed_with("", variables, expression)
}

/// As [`typed`], with other parts in front of the PROGRAM.
pub fn typed_with(parts: &str, variables: &str, expression: &str) -> (String, Option<Value>) {
    let main = main_with(variables, &format!("MOVE({expression});"));
    let text = format!("{parts}\n{main}");
    let analysis = analyze(&[source("src/a.st", &text)]);
    let found = analysis.diagnostics;
    assert!(
        found.iter().all(|d| d.code == "W0102"),
        "{expression}: {found:#?}"
    );
    let StatementKind::Evaluate(value) = &analysis.checked.pous.last().expect("Main").body[0].kind
    else {
        panic!("a standard function");
    };
    let ExpressionKind::Standard { arguments, .. } = &value.kind else {
        panic!("MOVE");
    };
    let types = &analysis.checked.types;
    let value = consts::evaluate(types, &arguments[0]).ok();
    (types.name(arguments[0].ty), value)
}

pub fn type_of(variables: &str, expression: &str) -> String {
    typed(variables, expression).0
}

/// The start value of the variable `x` of this type.
pub fn start_of(types: &str, declaration: &str) -> Start {
    let text = format!("{types}\nVAR_GLOBAL {declaration}; END_VAR\nPROGRAM Main END_PROGRAM");
    let analysis = analyze(&[source("src/a.st", &text)]);
    assert_eq!(analysis.diagnostics, [], "{declaration}");
    let last = analysis.checked.globals.last();
    last.expect("a variable").start.clone()
}
