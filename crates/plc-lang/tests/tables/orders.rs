//! The order of files, parts and declarations has no influence (R-2.1.2, R-3.2.4). Every
//! program of the tables runs in other orders too, and must do the same.

use plc_lang::ast::{Part, SectionKind};
use plc_lang::{SourceFile, Sources, Span, TaskSpec};
use plc_vm::{IoBytes, Machine};

use super::{
    cases, codes, compile_with, compiled_with, default_limits, file, parse_task, read_leaf, tables,
    text_of, SCAN_NS,
};

/// Takes a number from 0 up to but not including `n`. The same sequence each time.
pub struct Rng(pub u64);

impl Rng {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }

    fn shuffle<T>(&mut self, list: &mut [T]) {
        for i in (1..list.len()).rev() {
            list.swap(i, self.below(i + 1));
        }
    }
}

/// Cuts a source into parts of which the order doesn't matter. `None` when it can't be read.
fn pieces(files: &[SourceFile], rng: &mut Rng) -> Option<Vec<String>> {
    let sources = Sources::new(files);
    let parsed = sources.parse();
    if parsed.iter().any(|file| !file.problems.is_empty()) {
        return None;
    }
    let mut pieces = Vec::new();
    for file in &parsed {
        let cut = |span: Span| sources.text(file.file, span).to_string();
        for part in &file.parts {
            match part {
                Part::Types(types) => {
                    pieces.extend(
                        types
                            .iter()
                            .map(|ty| format!("TYPE {} END_TYPE", cut(ty.span))),
                    );
                }
                Part::Interface(iface) => pieces.push(cut(iface.span)),
                Part::Section(section) => pieces.extend(declarations(section, &cut)),
                Part::Pou(pou) => {
                    let (Some(first), Some(last)) = (pou.sections.first(), pou.sections.last())
                    else {
                        pieces.push(cut(pou.span));
                        continue;
                    };
                    let before = Span {
                        start: pou.span.start,
                        end: first.span.start,
                    };
                    let behind = Span {
                        start: last.span.end,
                        end: pou.span.end,
                    };
                    // The order of the parameters counts in a call without names.
                    let is_parameter =
                        |kind| matches!(kind, SectionKind::Input | SectionKind::InOut);
                    let (inputs, others): (Vec<_>, Vec<_>) = pou
                        .sections
                        .iter()
                        .partition(|section| is_parameter(section.kind));
                    let mut all: Vec<_> =
                        others.iter().flat_map(|s| declarations(s, &cut)).collect();
                    rng.shuffle(&mut all);
                    all.extend(inputs.iter().map(|section| cut(section.span)));
                    pieces.push(format!(
                        "{}\n{}\n{}",
                        cut(before),
                        all.join("\n"),
                        cut(behind)
                    ));
                }
            }
        }
    }
    Some(pieces)
}

/// Each declaration as a section of its own.
fn declarations(section: &plc_lang::ast::Section, cut: &dyn Fn(Span) -> String) -> Vec<String> {
    let constant = if section.constant.is_some() {
        " CONSTANT"
    } else {
        ""
    };
    let retain = if section.retain.is_some() {
        " RETAIN"
    } else {
        ""
    };
    let head = format!("{}{constant}{retain}", section.kind.text());
    let each = section.declarations.iter();
    each.map(|d| format!("{head} {} END_VAR", cut(d.span)))
        .collect()
}

/// What a program does, without the lines, which are others in another order.
fn result(files: &[SourceFile], tasks: &[TaskSpec]) -> String {
    let limits = default_limits();
    let Ok((artifact, _)) = compiled_with(files, &limits, tasks) else {
        let mut all: Vec<_> = compile_with(files, &limits, tasks).diagnostics;
        // One wrong constant can have its error in one place or another.
        all.sort_by_key(|d| d.code);
        all.dedup_by_key(|d| d.code);
        return codes(&all);
    };
    let mut machine = Machine::new(artifact.program.clone());
    let mut io = IoBytes::default();
    let mut text = String::new();
    for _ in 0..3 {
        if let Err(fault) = machine.scan(SCAN_NS, &mut io) {
            text += fault.error.code();
        }
    }
    let symbols = &artifact.symbols;
    let mut values: Vec<_> = symbols
        .leaves("")
        .map(|(path, leaf)| {
            let value = read_leaf(symbols, &leaf, &machine, &io).expect("a value");
            format!("{path} = {}", text_of(&value))
        })
        .collect();
    values.sort();
    format!("{text}{values:?}{:?}", io.outputs)
}

/// The programs of the tables, each with its case and tasks.
fn programs() -> Vec<(String, Vec<SourceFile>, Vec<TaskSpec>)> {
    let mut programs = Vec::new();
    for (table, text) in tables() {
        for (case, text) in cases(&text) {
            let name = format!("{table}, {case}");
            if text.contains("@gives ") || text.contains("@statement ") {
                continue;
            }
            let sources = text
                .lines()
                .filter_map(|line| line.strip_prefix("@source "));
            let sources: Vec<_> = sources.filter_map(|line| line.split_once(' ')).collect();
            if !sources.is_empty() {
                for (_, source) in sources {
                    let main = match source.to_uppercase().contains("PROGRAM ") {
                        true => "",
                        false => " PROGRAM Main END_PROGRAM",
                    };
                    programs.push((
                        name.clone(),
                        vec![file("src/a.st", &format!("{source}{main}"))],
                        Vec::new(),
                    ));
                }
                continue;
            }
            for stage in text.split("@change") {
                let tasks: Vec<_> = stage
                    .lines()
                    .filter_map(|line| line.strip_prefix("@task "))
                    .map(parse_task)
                    .collect();
                let lines = stage.lines().filter(|line| !line.starts_with(['@', '#']));
                let text: Vec<_> = lines.collect();
                programs.push((
                    name.clone(),
                    vec![file("src/a.st", &text.join("\n"))],
                    tasks,
                ));
            }
        }
    }
    programs
}

#[test]
fn the_order_of_parts_and_declarations_does_not_matter() {
    let mut rng = Rng(1);
    let (mut count, mut different) = (0, Vec::new());
    for (name, files, tasks) in programs() {
        let expected = result(&files, &tasks);
        for _ in 0..8 {
            let Some(mut pieces) = pieces(&files, &mut rng) else {
                break;
            };
            rng.shuffle(&mut pieces);
            let mut texts = vec![String::new(); 1 + rng.below(3)];
            for piece in &pieces {
                let at = rng.below(texts.len());
                texts[at] += &format!("{piece}\n");
            }
            let paths = ["src/a.st", "src/b.st", "src/c.st"];
            let files: Vec<_> = paths.iter().zip(&texts).map(|(p, t)| file(p, t)).collect();
            let found = result(&files, &tasks);
            count += 1;
            if found != expected {
                different.push(format!(
                    "{name}\n{}\nexpected {expected}\ngot      {found}",
                    texts.join("\n")
                ));
                break;
            }
        }
    }
    println!("{count} other orders");
    assert!(count > 1_000 || std::env::var("TABLE").is_ok());
    different.truncate(3);
    assert!(different.is_empty(), "{}", different.join("\n\n"));
}
