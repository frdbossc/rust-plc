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
//! | `@task fast 1 Main` | a task: name, period in scans, and its PROGRAMs |
//! | `@scan_us 1000` | scan time in microseconds (default 10000, matching 10 ms) |
//! | `@slice 100` | `steps_per_slice` for slow tasks |
//! | `@all_slices` | runs the stage with slices 1, 2, 5, 17, 100 and 100000 |
//! | `@scans 3` | so many scans |
//! | `@input 3 255` | `%IB3` for all scans |
//! | `@input_at 2 3 99` | set `%IB3` to 99 before scan 2 (1-based) |
//! | `@then Main.x = 5` | the value of a variable at the end |
//! | `@output 0 255` | `%QB0` at the end |
//! | `@alarms 3` | how many alarms the program has |
//! | `@alarm Main.x Error No water` | path, class and text of one of them |
//! | `@stops F0002: division by zero` | the start of the message of the error that stops it |
//! | `@errors E0401 E0404` | the compiler refuses it |
//! | `@one_error E0401` | the compiler refuses it with only this error; warnings don't count |
//! | `@warnings W0106` | the warnings of the compiler, or `ok` |
//! | `@accepted` | it compiles and runs |
//! | `@change` | an online change: what follows is the new program, which takes over the values |
//!
//! Several errors are joined with `+`, in the order of their codes. The warning W0102 is left
//! out, because hardly any case calls all its instances.
//!
//! `TABLE=calls cargo test -p plc-lang --test tables` runs one table.
//!
//! The tables in `generated` are made by the programs in `generators`, which work out every
//! result themselves in Python. Nothing in there knows the compiler. The build doesn't need
//! Python: a few hundred programs of each kind are in the repository. They were made like this,
//! in the folder `generators`:
//!
//! ```text
//! python values.py good 1 201 ../generated/values.txt
//! python values.py mistake 1 351 ../generated/mistakes.txt
//! python flow.py 1 401 ../generated/flow.txt 3000
//! python calls.py 1 221 ../generated/calls.txt 3000
//! python alarms.py 1 71 ../generated/alarms.txt
//! python tasks.py 1 121 ../generated/tasks.txt
//! python objects.py 1 201 ../generated/objects.txt
//! ```
//!
//! The first two numbers are seeds, and programs with more characters than the last one are left
//! out. To test many more, write them to a folder outside the repository, and name it:
//! `GENERATED=/tmp/more cargo test -p plc-lang --test tables generated`.

#[path = "../shared/attributes.rs"]
mod attributes;
mod constants;
mod orders;
#[path = "../shared/printer.rs"]
mod printer;

use std::fmt::Write;

use plc_lang::tree::{ExpressionKind, StatementKind};
use plc_lang::{
    analyze, compile, compile_tasks, Diagnostic, Limits, Output, Severity, SourceFile, TaskSpec,
};
use plc_vm::memory::{DATA_START, INPUTS_START, IO_BYTES, OUTPUTS_START};
use plc_vm::{plan, Artifact, Filter, IoBytes, Leaf, Machine, Place, Symbols, Value};

const SCAN_NS: u64 = 10_000_000;
const DEFAULT_SCAN_US: u32 = (SCAN_NS / 1_000) as u32;
const ALL_SLICES: [u32; 6] = [1, 2, 5, 17, 100, 100_000];

fn default_limits() -> Limits {
    Limits {
        scan_us: DEFAULT_SCAN_US,
        ..Limits::default()
    }
}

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
        Value::Path(path) => path.clone().unwrap_or("NULL".to_string()),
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
    let mut all: Vec<_> = all
        .filter(|code| !matches!(*code, "W0102" | "W0103"))
        .collect();
    all.sort_unstable();
    if all.is_empty() {
        return "ok".to_string();
    }
    all.join("+")
}

/// For a difference: what the user would see.
fn shown(diagnostics: &[Diagnostic]) -> String {
    let lines = diagnostics
        .iter()
        .filter(|d| !matches!(d.code, "W0102" | "W0103"))
        .take(6);
    let lines = lines.map(|d| {
        format!(
            "\n      {} {}:{}:{} {}",
            d.code, d.file, d.line, d.column, d.message
        )
    });
    lines.collect()
}

/// Parses `@task <name> <every_scans> <Prog1> [<Prog2> ...]`.
fn parse_task(rest: &str) -> TaskSpec {
    let mut parts = rest.split_whitespace();
    let name = parts.next().expect("a task name").to_string();
    let every_scans = parts
        .next()
        .expect("a task period in scans")
        .parse()
        .expect("a number of scans");
    let programs: Vec<String> = parts.map(str::to_string).collect();
    assert!(!programs.is_empty(), "a task needs at least one PROGRAM");
    TaskSpec {
        name,
        every_scans,
        programs,
    }
}

fn compile_with(files: &[SourceFile], limits: &Limits, tasks: &[TaskSpec]) -> Output {
    if tasks.is_empty() {
        compile(files, limits)
    } else {
        compile_tasks(files, limits, tasks)
    }
}

/// The program as it comes out of its file, with its warnings, or the diagnostics on error.
fn compiled_with(
    files: &[SourceFile],
    limits: &Limits,
    tasks: &[TaskSpec],
) -> Result<(Artifact, Vec<Diagnostic>), Vec<Diagnostic>> {
    let output = compile_with(files, limits, tasks);
    let artifact = output.artifact.ok_or(output.diagnostics.clone())?;
    let decoded = Artifact::decode(&artifact.encode()).expect("the file");
    Ok((decoded, output.diagnostics))
}

/// The program as it comes out of its file, or the diagnostics.
fn compiled(files: &[SourceFile]) -> Result<Artifact, Vec<Diagnostic>> {
    compiled_with(files, &default_limits(), &[]).map(|(artifact, _)| artifact)
}

fn read_leaf(symbols: &Symbols, leaf: &Leaf, machine: &Machine, io: &IoBytes) -> Option<Value> {
    let address = match leaf.place {
        Place::Byte(at) | Place::Bit(at, _) => at,
    };
    if address < DATA_START {
        let mut bytes = [0u8; IO_BYTES];
        bytes[INPUTS_START as usize..OUTPUTS_START as usize].copy_from_slice(&io.inputs);
        bytes[OUTPUTS_START as usize..IO_BYTES].copy_from_slice(&io.outputs);
        symbols.read(leaf, &bytes)
    } else {
        symbols.read(leaf, machine.data())
    }
}

fn value_of(artifact: &Artifact, machine: &Machine, path: &str) -> String {
    value_of_io(artifact, machine, &IoBytes::default(), path)
}

fn value_of_io(artifact: &Artifact, machine: &Machine, io: &IoBytes, path: &str) -> String {
    let symbols = &artifact.symbols;
    match symbols
        .find(path)
        .map(|leaf| read_leaf(symbols, &leaf, machine, io))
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
    let mut io = IoBytes::default();
    match machine.scan(SCAN_NS, &mut io) {
        Ok(()) => format!(
            "{ty} {}",
            value_of_io(&artifact, &machine, &io, "Main.result_")
        ),
        Err(fault) => fault.error.code().to_string(),
    }
}

/// One program of a case. An online change gives the next one.
struct Stage<'t> {
    files: Vec<SourceFile>,
    tasks: Vec<TaskSpec>,
    scans: usize,
    scan_us: Option<u32>,
    slice: Option<u32>,
    all_slices: bool,
    checks: Vec<(&'t str, &'t str)>,
}

impl Default for Stage<'_> {
    fn default() -> Self {
        Self {
            files: vec![file("src/a.st", "")],
            tasks: Vec::new(),
            scans: 1,
            scan_us: None,
            slice: None,
            all_slices: false,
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

/// `\n` in a table stands for the end of a line.
fn unescaped(source: &str) -> String {
    let lines = source.replace("\\n", "\n");
    lines.replace("\\r", "\r").replace("\\t", "\t")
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
            "@scan_us" => stage.scan_us = Some(rest.trim().parse().expect("scan_us")),
            "@task" => stage.tasks.push(parse_task(rest)),
            "@slice" => stage.slice = Some(rest.trim().parse().expect("a slice")),
            "@all_slices" => stage.all_slices = true,
            "@file" => stage.files.push(file(rest.trim(), "")),
            "@change" => stages.push(Stage::default()),
            "@then" | "@input" | "@input_at" | "@output" | "@stops" | "@errors" | "@one_error"
            | "@warnings" | "@accepted" | "@alarms" | "@alarm" => {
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
        let source = unescaped(source);
        let files = match word {
            "@statement" => main_with(&parts, &variables, &source),
            _ if source.to_uppercase().contains("PROGRAM ") => [file("src/a.st", &source)],
            _ => [file(
                "src/a.st",
                &format!("{source}\nPROGRAM Main END_PROGRAM"),
            )],
        };
        let diagnostics = compile(&files, &default_limits()).diagnostics;
        let more = shown(&diagnostics);
        report.compare(&source, expected, &codes(&diagnostics), &more);
    }
}

fn run_program(stages: &[Stage], report: &mut Report) {
    for stage in stages {
        assert!(
            !(stage.slice.is_some() && stage.all_slices),
            "stage cannot specify both @slice and @all_slices"
        );
    }
    if stages.iter().any(|stage| stage.all_slices) {
        for (index, &slice) in ALL_SLICES.iter().enumerate() {
            run_program_once(stages, Some(slice), index == 0, report);
        }
    } else {
        run_program_once(stages, None, true, report);
    }
}

fn parse_input_at(rest: &str) -> (usize, usize, u8) {
    let mut parts = rest.split_whitespace();
    let scan: usize = parts.next().expect("a scan").parse().expect("a scan");
    assert!(scan >= 1, "@input_at scan number is 1-based");
    let byte: usize = parts.next().expect("a byte").parse().expect("a byte");
    let value: u8 = parts.next().expect("a value").parse().expect("a value");
    assert!(parts.next().is_none(), "extra text in @input_at: {rest}");
    (scan, byte, value)
}

fn run_program_once(
    stages: &[Stage],
    slice_override: Option<u32>,
    check_attributes: bool,
    report: &mut Report,
) {
    let mut io = IoBytes::default();
    let mut old: Option<(Artifact, Machine)> = None;
    for (number, stage) in stages.iter().enumerate() {
        let has_text = |file: &&SourceFile| file.text.iter().any(|b| !b.is_ascii_whitespace());
        let files: Vec<_> = stage.files.iter().filter(has_text).cloned().collect();
        let slice = if stage.all_slices {
            slice_override
        } else {
            stage.slice
        };
        let mut limits = default_limits();
        if let Some(us) = stage.scan_us {
            limits.scan_us = us;
        }
        if let Some(steps) = slice {
            limits.steps_per_slice = steps;
        }
        let scan_ns = u64::from(limits.scan_us) * 1_000;
        let mut checks = stage.checks.iter();
        if let Some((_, code)) = checks.find(|(word, _)| *word == "@one_error") {
            let mut found = compile_with(&files, &limits, &stage.tasks).diagnostics;
            found.retain(|d| d.severity() == Severity::Error);
            return report.compare("the program", code, &codes(&found), &shown(&found));
        }
        let refused = stage.checks.iter().find(|(word, _)| *word == "@errors");
        let (artifact, diagnostics) = match (compiled_with(&files, &limits, &stage.tasks), refused)
        {
            (Ok(compiled), None) => compiled,
            (Ok(_), Some((_, codes))) => {
                return report.compare("the program", codes, "ok", "");
            }
            (Err(found), wanted) => {
                let wanted = wanted.map_or("ok".to_string(), |(_, codes)| codes.replace(' ', "+"));
                return report.compare("the program", &wanted, &codes(&found), &shown(&found));
            }
        };
        if check_attributes {
            report.compare(
                "the declarations",
                "",
                &attributes::difference(&files).unwrap_or_default(),
                "",
            );
        }
        let mut machine = Machine::new(artifact.program.clone());
        if let Some((old, before)) = &old {
            assert!(
                !before.is_open(),
                "online change into program {} requires all tasks to finish first (R-16.7.1)",
                number + 1
            );
            let (mut plan, _) = plan(&old.symbols, &artifact.symbols, Filter::All).expect("a plan");
            machine.take_over(before, &mut plan);
        }
        for (_, rest) in stage.checks.iter().filter(|(word, _)| *word == "@input") {
            let (byte, value) = split(rest);
            io.inputs[byte.parse::<usize>().expect("a byte")] =
                value.trim().parse().expect("a value");
        }
        let scheduled_inputs: Vec<_> = stage
            .checks
            .iter()
            .filter(|(word, _)| *word == "@input_at")
            .map(|(_, rest)| parse_input_at(rest))
            .collect();
        let mut fault = None;
        for scan_index in 0..stage.scans {
            let scan_num = scan_index + 1;
            for &(at_scan, byte, value) in &scheduled_inputs {
                if at_scan == scan_num {
                    io.inputs[byte] = value;
                }
            }
            if let Err(err) = machine.scan(scan_ns, &mut io) {
                fault = Some(err);
                break;
            }
        }
        let message =
            fault.map(|f| f.message(&artifact.program, &artifact.symbols, &artifact.lines));
        let what = |what: &str| {
            let base = match stages.len() {
                1 => what.to_string(),
                _ => format!("{what} in program {}", number + 1),
            };
            match (stage.all_slices, slice) {
                (true, Some(steps)) => format!("{base} (slice {steps})"),
                _ => base,
            }
        };
        let mut may_stop = false;
        for (word, rest) in &stage.checks {
            match *word {
                "@warnings" => {
                    let wanted = rest.replace(' ', "+");
                    report.compare(
                        &what("warnings"),
                        &wanted,
                        &codes(&diagnostics),
                        &shown(&diagnostics),
                    );
                }
                "@then" => {
                    let (path, expected) = rest.split_once(" = ").expect("a path and a value");
                    let found = value_of_io(&artifact, &machine, &io, path.trim());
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
                "@alarms" => {
                    let count = artifact.alarms.list(&artifact.symbols).len();
                    report.compare(&what("alarms"), rest, &count.to_string(), "");
                }
                "@alarm" => {
                    let (path, expected) = split(rest);
                    let all = artifact.alarms.list(&artifact.symbols);
                    let found = all.iter().find(|alarm| alarm.path == path);
                    let found = found.map(|alarm| format!("{} {}", alarm.class.name(), alarm.text));
                    let found = found.unwrap_or("no such alarm".to_string());
                    report.compare(&what(path), expected, &found, "");
                }
                _ => {}
            }
        }
        if let (Some(message), false) = (message, may_stop) {
            report.compare(&what("the program"), "no error", &message, "");
        }
        old = Some((artifact, machine));
    }
}

/// Name and text of the tables that people made, or of the one in `TABLE`.
fn tables() -> Vec<(String, String)> {
    tables_in(&format!("{}/tests/tables", env!("CARGO_MANIFEST_DIR")))
}

/// The ones that the generators made.
fn generated() -> Vec<(String, String)> {
    let folder = format!("{}/tests/tables/generated", env!("CARGO_MANIFEST_DIR"));
    tables_in(&std::env::var("GENERATED").unwrap_or(folder))
}

fn tables_in(folder: &str) -> Vec<(String, String)> {
    let wanted = std::env::var("TABLE").unwrap_or_default();
    let files = std::fs::read_dir(folder).expect("the folder");
    let paths = files.map(|file| file.expect("a file").path());
    let mut tables: Vec<_> = paths
        .filter(|path| path.extension().is_some_and(|e| e == "txt"))
        .map(|path| {
            let name = path.file_stem().expect("a name").to_string_lossy();
            let text = std::fs::read_to_string(&path).expect("text");
            (name.into_owned(), text)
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

/// Runs all cases, a table on each thread. Gives the number of right results.
fn run(tables: &[(String, String)]) -> usize {
    let run_table = |(name, table): &(String, String)| {
        let (mut right, mut wrong) = (0, String::new());
        for (case, text) in cases(table) {
            let mut report = Report::default();
            run_case(text, &mut report);
            let checks = report.right > 0 || !report.wrong.is_empty();
            assert!(checks, "{name}: '{case}' checks nothing");
            right += report.right;
            if !report.wrong.is_empty() && wrong.len() < 20_000 {
                let _ = writeln!(wrong, "{name}, {case}:\n{}", report.wrong);
            }
        }
        (right, wrong)
    };
    let results: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = tables
            .iter()
            .map(|table| scope.spawn(|| run_table(table)))
            .collect();
        let results = threads.into_iter().map(|t| t.join().expect("no panic"));
        results.collect()
    });
    let wrong: String = results.iter().map(|(_, wrong)| wrong.as_str()).collect();
    assert!(wrong.is_empty(), "\n{wrong}");
    results.iter().map(|(right, _)| right).sum()
}

#[test]
fn everything_worked_out_by_hand_is_right() {
    println!("{} results are right", run(&tables()));
}

#[test]
fn generated_programs_do_what_their_generator_says() {
    println!("{} results are right", run(&generated()));
}

/// Nothing gets lost or changes its place between the source and the syntax tree.
#[test]
fn the_syntax_tree_has_every_token_of_the_source() {
    let mut count = 0;
    for (name, table) in tables().into_iter().chain(generated()) {
        for (case, text) in cases(&table) {
            let is_directive = |line: &&str| line.starts_with(['@', '#']);
            let sources = text
                .lines()
                .filter_map(|line| line.strip_prefix("@source "));
            let sources: Vec<_> = match sources.map(|line| unescaped(split(line).1)).collect() {
                empty if Vec::is_empty(&empty) => {
                    let lines = text.lines().filter(|line| !is_directive(line));
                    vec![lines.collect::<Vec<_>>().join("\n")]
                }
                sources => sources,
            };
            for source in sources {
                let different = printer::difference(&source).unwrap_or_default();
                assert!(different.is_empty(), "{name}, {case}:\n{different}");
                count += 1;
            }
        }
    }
    println!("{count} sources");
}
