//! Runs the tables in `tests/tables/*.txt`: more than a thousand results that people worked out
//! by hand from `docs/language.md`, without looking at what the compiler gives. Most of them
//! come from an independent review.
//!
//! A table has cases. A case starts with `=== ` and its name, and then has lines of Structured
//! Text and lines that start with `@`. A line that starts with `# ` is a remark.
//!
//! A case with **expressions** has the variables of a PROGRAM as its text:
//!
//! | Line | Meaning |
//! |---|---|
//! | `@parts TYPE ... END_TYPE` | other parts of the source, in front of the PROGRAM |
//! | `@before x := 5;` | statements that run before each expression |
//! | `@gives 7 / 2 ==> DINT 3` | type and value of an expression, or `F0002`, or the errors |
//! | `@statement E0402 5 := i;` | the errors of a statement, or `ok` |
//!
//! A case with **sources** has only these. A source without a PROGRAM gets an empty one:
//!
//! | Line | Meaning |
//! |---|---|
//! | `@source E0302 VAR_GLOBAL a, A : INT; END_VAR` | its errors and warnings, or `ok`. `\n`, `\r` and `\t` stand for themselves |
//!
//! A case with a **program** has the program as its text. It runs one scan of 10 ms:
//!
//! | Line | Meaning |
//! |---|---|
//! | `@file src/b.st` | what follows is another file |
//! | `@scans 3` | so many scans |
//! | `@input 3 255` | `%IB3` for all scans |
//! | `@then Main.x = 5` | the value of a variable at the end |
//! | `@output 0 255` | `%QB0` at the end |
//! | `@stops F0002: division by zero` | the start of the message of the error that stops it |
//! | `@errors E0401 E0404` | the compiler refuses it |
//! | `@accepted` | it compiles and runs |
//! | `@change` | an online change: what follows is the new program, which takes over the values |
//!
//! Several errors are joined with `+`, in the order of their codes. The warning W0102 is left
//! out, because hardly any case calls all its instances.
//!
//! `TABLE=calls cargo test -p plc-lang --test tables` runs one table.

mod constants;
mod orders;

use std::fmt::Write;

use plc_lang::tree::{ExpressionKind, StatementKind};
use plc_lang::{analyze, compile, Diagnostic, Limits, Severity, SourceFile};
use plc_vm::{plan, Artifact, Filter, IoBytes, Machine, Value};

const SCAN_NS: u64 = 10_000_000;

/// A number as digits, a TIME in nanoseconds, a string in quotes, an enumeration as `#1`.
fn text_of(value: &Value) -> String {
    match value {
        Value::Bool(value) => value.to_string().to_uppercase(),
        Value::Int(value) => value.to_string(),
        Value::Uint(value) => value.to_string(),
        Value::Real(value) => format!("{value:?}"),
        Value::Lreal(value) => format!("{value:?}"),
        Value::Time(value) => format!("{value}ns"),
        Value::Text(text) => {
            let text: String = text.iter().map(|b| char::from(*b)).collect();
            format!("'{text}'")
        }
        Value::Enumeration(value) => format!("#{value}"),
    }
}

fn file(path: &str, text: &str) -> SourceFile {
    SourceFile {
        path: path.to_string(),
        text: text.as_bytes().to_vec(),
    }
}

fn main_with(parts: &str, variables: &str, statements: &str) -> [SourceFile; 1] {
    let text =
        format!("{parts}\nPROGRAM Main\nVAR\n{variables}\nEND_VAR\n{statements}\nEND_PROGRAM\n");
    [file("src/a.st", &text)]
}

/// The codes in the order of the alphabet, or `ok`.
fn codes(diagnostics: &[Diagnostic]) -> String {
    let all = diagnostics.iter().map(|d| d.code);
    let mut all: Vec<_> = all.filter(|code| *code != "W0102").collect();
    all.sort_unstable();
    if all.is_empty() {
        return "ok".to_string();
    }
    all.join("+")
}

/// For a difference: what the user would see.
fn shown(diagnostics: &[Diagnostic]) -> String {
    let lines = diagnostics.iter().filter(|d| d.code != "W0102").take(6);
    let lines = lines.map(|d| {
        format!(
            "\n      {} {}:{}:{} {}",
            d.code, d.file, d.line, d.column, d.message
        )
    });
    lines.collect()
}

/// The program as it comes out of its file, or the diagnostics.
fn compiled(files: &[SourceFile]) -> Result<Artifact, Vec<Diagnostic>> {
    let output = compile(files, &Limits::default());
    let artifact = output.artifact.ok_or(output.diagnostics)?;
    Ok(Artifact::decode(&artifact.encode()).expect("the file"))
}

fn value_of(artifact: &Artifact, machine: &Machine, path: &str) -> String {
    let symbols = &artifact.symbols;
    match symbols
        .find(path)
        .map(|leaf| symbols.read(&leaf, machine.data()))
    {
        Some(Some(value)) => text_of(&value),
        Some(None) => "no single value".to_string(),
        None => "no such path".to_string(),
    }
}

/// Type and value of an expression.
fn result_of(parts: &str, variables: &str, before: &str, expression: &str) -> String {
    let files = main_with(parts, variables, &format!("MOVE({expression});"));
    let analysis = analyze(&files);
    if analysis
        .diagnostics
        .iter()
        .any(|d| d.severity() == Severity::Error)
    {
        return codes(&analysis.diagnostics);
    }
    let main = analysis.checked.pous.iter().find(|pou| pou.name == "Main");
    let Some(StatementKind::Evaluate(value)) = main.and_then(|m| m.body.first()).map(|s| &s.kind)
    else {
        return "lost without an error".to_string();
    };
    let ExpressionKind::Standard { arguments, .. } = &value.kind else {
        return "no MOVE".to_string();
    };
    let ty = analysis.checked.types.name(arguments[0].ty);
    let variables = format!("{variables}\nresult_ : {ty};");
    let files = main_with(
        parts,
        &variables,
        &format!("{before}\nresult_ := {expression};"),
    );
    let artifact = match compiled(&files) {
        Ok(artifact) => artifact,
        Err(diagnostics) => return format!("{ty}, but {}", codes(&diagnostics)),
    };
    let mut machine = Machine::new(artifact.program.clone());
    match machine.scan(SCAN_NS, &mut IoBytes::default()) {
        Ok(()) => format!("{ty} {}", value_of(&artifact, &machine, "Main.result_")),
        Err(fault) => fault.error.code().to_string(),
    }
}

/// One program of a case. An online change gives the next one.
struct Stage<'t> {
    files: Vec<SourceFile>,
    scans: usize,
    checks: Vec<(&'t str, &'t str)>,
}

impl Default for Stage<'_> {
    fn default() -> Self {
        Self {
            files: vec![file("src/a.st", "")],
            scans: 1,
            checks: Vec::new(),
        }
    }
}

/// How many results were right, and what was different.
#[derive(Default)]
struct Report {
    right: usize,
    wrong: String,
}

impl Report {
    fn compare(&mut self, what: &str, expected: &str, found: &str, more: &str) {
        if expected.trim() == found.trim() {
            self.right += 1;
        } else {
            let _ = writeln!(
                self.wrong,
                "    {what}\n      expected {expected}, got {found}{more}"
            );
        }
    }
}

/// Two words: `3 255`, or the code and the source.
fn split(rest: &str) -> (&str, &str) {
    rest.split_once(' ').unwrap_or((rest, ""))
}

fn run_case(text: &str, report: &mut Report) {
    let (mut parts, mut before) = (String::new(), String::new());
    let mut stages: Vec<Stage> = vec![Stage::default()];
    let mut expressions = Vec::new();
    for line in text.lines() {
        let stage = stages.last_mut().expect("a stage");
        let (word, rest) = split(line);
        match word {
            "@parts" => parts = parts + rest + "\n",
            "@before" => before = before + rest + "\n",
            "@gives" | "@statement" | "@source" => expressions.push((word, rest)),
            "@scans" => stage.scans = rest.trim().parse().expect("a number of scans"),
            "@file" => stage.files.push(file(rest.trim(), "")),
            "@change" => stages.push(Stage::default()),
            "@then" | "@input" | "@output" | "@stops" | "@errors" | "@accepted" => {
                stage.checks.push((word, rest.trim()));
            }
            "#" => {}
            _ if word.starts_with('@') => panic!("no such line: {line}"),
            _ => {
                let text = &mut stage.files.last_mut().expect("a file").text;
                text.extend_from_slice(line.as_bytes());
                text.push(b'\n');
            }
        }
    }
    if expressions.is_empty() {
        return run_program(&stages, report);
    }
    let variables = String::from_utf8_lossy(&stages[0].files[0].text).into_owned();
    for (word, rest) in expressions {
        if word == "@gives" {
            let (expression, expected) = rest.rsplit_once("==>").expect("==>");
            let found = result_of(&parts, &variables, &before, expression.trim());
            report.compare(expression, expected.trim(), &found, "");
            continue;
        }
        let (expected, source) = split(rest);
        let source = source
            .replace("\\n", "\n")
            .replace("\\r", "\r")
            .replace("\\t", "\t");
        let files = match word {
            "@statement" => main_with(&parts, &variables, &source),
            _ if source.to_uppercase().contains("PROGRAM ") => [file("src/a.st", &source)],
            _ => [file(
                "src/a.st",
                &format!("{source}\nPROGRAM Main END_PROGRAM"),
            )],
        };
        let diagnostics = compile(&files, &Limits::default()).diagnostics;
        let more = shown(&diagnostics);
        report.compare(&source, expected, &codes(&diagnostics), &more);
    }
}

fn run_program(stages: &[Stage], report: &mut Report) {
    let mut io = IoBytes::default();
    let mut old: Option<(Artifact, Machine)> = None;
    for (number, stage) in stages.iter().enumerate() {
        let has_text = |file: &&SourceFile| file.text.iter().any(|b| !b.is_ascii_whitespace());
        let files: Vec<_> = stage.files.iter().filter(has_text).cloned().collect();
        let refused = stage.checks.iter().find(|(word, _)| *word == "@errors");
        let artifact = match (compiled(&files), refused) {
            (Ok(artifact), None) => artifact,
            (Ok(_), Some((_, codes))) => {
                return report.compare("the program", codes, "ok", "");
            }
            (Err(found), wanted) => {
                let wanted = wanted.map_or("ok".to_string(), |(_, codes)| codes.replace(' ', "+"));
                return report.compare("the program", &wanted, &codes(&found), &shown(&found));
            }
        };
        let mut machine = Machine::new(artifact.program.clone());
        if let Some((old, before)) = &old {
            let (plan, _) = plan(&old.symbols, &artifact.symbols, Filter::All).expect("a plan");
            machine.take_over(before, &plan);
        }
        for (_, rest) in stage.checks.iter().filter(|(word, _)| *word == "@input") {
            let (byte, value) = split(rest);
            io.inputs[byte.parse::<usize>().expect("a byte")] =
                value.trim().parse().expect("a value");
        }
        let mut scans = 0..stage.scans;
        let fault = scans.find_map(|_| machine.scan(SCAN_NS, &mut io).err());
        let message =
            fault.map(|f| f.message(&artifact.program, &artifact.symbols, &artifact.lines));
        let what = |what: &str| match stages.len() {
            1 => what.to_string(),
            _ => format!("{what} in program {}", number + 1),
        };
        let mut may_stop = false;
        for (word, rest) in &stage.checks {
            match *word {
                "@then" => {
                    let (path, expected) = rest.split_once(" = ").expect("a path and a value");
                    let found = value_of(&artifact, &machine, path.trim());
                    report.compare(&what(path), expected, &found, "");
                }
                "@output" => {
                    let (byte, expected) = split(rest);
                    let found = io.outputs[byte.parse::<usize>().expect("a byte")];
                    report.compare(
                        &what(&format!("%QB{byte}")),
                        expected,
                        &found.to_string(),
                        "",
                    );
                }
                "@stops" => {
                    may_stop = true;
                    let found = message.clone().unwrap_or("no error".to_string());
                    let start = found.get(..rest.len()).unwrap_or(&found);
                    report.compare(&what("the message"), rest, start, "");
                }
                "@accepted" => report.right += 1,
                _ => {}
            }
        }
        if let (Some(message), false) = (message, may_stop) {
            report.compare(&what("the program"), "no error", &message, "");
        }
        old = Some((artifact, machine));
    }
}

/// Name and text of all tables, or of the one in `TABLE`.
fn tables() -> Vec<(String, String)> {
    let wanted = std::env::var("TABLE").unwrap_or_default();
    let folder = format!("{}/tests/tables", env!("CARGO_MANIFEST_DIR"));
    let files = std::fs::read_dir(folder).expect("the folder");
    let paths = files.map(|file| file.expect("a file").path());
    let mut tables: Vec<_> = paths
        .filter(|path| path.extension().is_some_and(|e| e == "txt"))
        .map(|path| {
            let name = path
                .file_stem()
                .expect("a name")
                .to_string_lossy()
                .into_owned();
            (name, std::fs::read_to_string(&path).expect("text"))
        })
        .filter(|(name, _)| name.contains(&wanted))
        .collect();
    tables.sort();
    tables
}

/// Name and text of each case.
fn cases(table: &str) -> impl Iterator<Item = (&str, &str)> {
    let cases = table.split("\n=== ").skip(1);
    cases.map(|case| case.split_once('\n').unwrap_or((case, "")))
}

#[test]
fn everything_worked_out_by_hand_is_right() {
    let (mut right, mut wrong) = (0, String::new());
    for (name, table) in tables() {
        for (case, text) in cases(&table) {
            let mut report = Report::default();
            run_case(text, &mut report);
            assert!(
                report.right > 0 || !report.wrong.is_empty(),
                "{name}: '{case}' checks nothing"
            );
            right += report.right;
            if !report.wrong.is_empty() {
                let _ = writeln!(wrong, "{name}, {case}:\n{}", report.wrong);
            }
        }
    }
    println!("{right} results are right");
    assert!(wrong.is_empty(), "\n{wrong}");
}
