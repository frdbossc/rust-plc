//! Compares the compiler and the VM with a second, very simple interpreter, for random programs
//! (section 11 of `docs/design/language.md`). Both read `docs/language.md` in their own way, so
//! a mistake in one of them shows.
//!
//! Each statement of a PROGRAM runs alone in a scan of its own, and then all of them in one
//! scan. After every scan all variables and outputs must be equal, and so must the message when
//! the program stops.

mod blocks;
mod constants;
mod coverage;
mod format;
mod generator;
mod interpreter;
mod numbers;
mod standard;
mod tasks;

use std::collections::{BTreeMap, BTreeSet};

use generator::{program, Rng};
use interpreter::{Interpreter, Stop, V};
use plc_lang::lexer::tokenize;
use plc_lang::{
    analyze, compile, compile_tasks, listing, FileId, Limits, Severity, SourceFile, TaskSpec,
};
use plc_vm::{Artifact, IoBytes, Leaf, Machine, Place, Value, VmError, VmFault};

/// A scan time that isn't a whole number of milliseconds.
const SCAN_NS: u64 = 3_700_001;

/// What was seen over all programs.
#[derive(Default)]
struct Seen {
    done: BTreeMap<String, u64>,
    ops: BTreeSet<&'static str>,
    statements: u64,
    scans: u64,
    too_long: u64,
    /// Programs with a call that comes back in a way that is refused.
    rings: u64,
}

impl Seen {
    fn add(&mut self, other: Seen) {
        for (what, count) in other.done {
            *self.done.entry(what).or_default() += count;
        }
        self.ops.extend(other.ops);
        self.statements += other.statements;
        self.scans += other.scans;
        self.too_long += other.too_long;
        self.rings += other.rings;
    }
}

/// The same value. All NaN are equal, and 0.0 isn't -0.0.
fn is_same(value: &V, other: &Value) -> bool {
    match (value, other) {
        (V::Bool(a), Value::Bool(b)) => a == b,
        (V::Int(a), Value::Int(b) | Value::Time(b)) => *a == i128::from(*b),
        (V::Int(a), Value::Uint(b)) => *a == i128::from(*b),
        (V::Int(a), Value::Enumeration(b)) => *a == i128::from(*b),
        (V::Real(a), Value::Real(b)) => a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan(),
        (V::Lreal(a), Value::Lreal(b)) => a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan(),
        (V::Text(a), Value::Text(b)) => a == b,
        _ => false,
    }
}

struct Pair<'a> {
    interpreter: Interpreter<'a>,
    machine: Machine,
    artifact: &'a Artifact,
    io: IoBytes,
}

impl Pair<'_> {
    /// Runs one scan in both. Gives what is different.
    fn scan(&mut self, step: i16, inputs: [u8; 96]) -> Result<Option<Stop>, Vec<String>> {
        let symbols = &self.artifact.symbols;
        if let Some(Leaf {
            place: Place::Byte(at),
            ..
        }) = symbols.find("Main.Step")
        {
            assert!(self.machine.write(at, &step.to_le_bytes()));
            self.interpreter.set_main("Step", step.into());
        }
        self.io.inputs = inputs;
        self.interpreter.inputs = inputs;
        let expected = self.interpreter.scan();
        if expected == Err(Stop::TooLong) {
            return Ok(expected.err());
        }
        let result = self.machine.scan(SCAN_NS, &mut self.io);
        self.interpreter.now += i128::from(SCAN_NS);
        let result = result
            .map_err(|fault| fault.message(&self.artifact.program, symbols, &self.artifact.lines));
        let mut different = Vec::new();
        match (&expected, &result) {
            (Ok(()), Ok(())) => {}
            (Err(Stop::Error(a)), Err(b)) if a == b => {}
            (a, b) => different.push(format!("expected {a:?}, got {b:?}")),
        }
        let leaves = self.interpreter.leaves();
        let mut count = 0;
        for (path, leaf) in symbols.leaves("") {
            let value = symbols.read(&leaf, self.machine.data()).expect("a value");
            match leaves.get(&path) {
                Some(expected) if is_same(expected, &value) => {}
                expected => different.push(format!("{path}: expected {expected:?}, got {value:?}")),
            }
            count += 1;
        }
        if count != leaves.len() {
            different.push(format!("{count} variables, expected {}", leaves.len()));
        }
        if self.interpreter.outputs != self.io.outputs {
            different.push(format!(
                "outputs {:?}, expected {:?}",
                self.io.outputs, self.interpreter.outputs
            ));
        }
        if different.is_empty() {
            Ok(expected.err())
        } else {
            Err(different)
        }
    }
}

/// Compares one program. Gives the text of the difference.
fn compare(seed: u64, seen: &mut Seen) -> Result<(), String> {
    let mut rng = Rng(seed);
    let program = program(&mut rng);
    let count = program.statements.len() as i16;
    let steps: Vec<_> = (1..=count).chain([0, 0]).chain(1..=count).collect();
    let artifact = match compiled(&program.text) {
        // A block whose method calls an instance of its base: the generator can't see that the
        // same POU is on the way twice (R-17.6.1).
        Err(why) if is_ring(&program.text) && !why.contains("E0901") => {
            seen.rings += 1;
            return Ok(());
        }
        other => other?,
    };
    run_both(&program.text, &artifact, &steps, &mut rng, seen).map_err(|(step, why)| {
        let statement = match step {
            0 => "all statements",
            _ => &program.statements[step as usize - 1],
        };
        format!("step {step}: {statement}\n{why}")
    })
}

fn is_ring(text: &str) -> bool {
    let found = analyze(&[file(text)]).diagnostics;
    let mut errors = found.iter().filter(|d| d.severity() == Severity::Error);
    errors.all(|d| d.code == "E0312")
}

/// Why it isn't accepted, or the program, as it comes out of its file.
fn compiled(text: &str) -> Result<Artifact, String> {
    let files = [file(text)];
    let limits = Limits {
        steps_per_scan: 50_000_000,
        ..Limits::default()
    };
    let output = compile(&files, &limits);
    let errors: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|d| !matches!(d.code, "W0102" | "W0103" | "W0104" | "W0105"))
        .collect();
    let Some(artifact) = output.artifact.filter(|_| errors.is_empty()) else {
        let lines: Vec<_> = errors
            .iter()
            .map(|e| {
                let line = text.lines().nth(e.line as usize - 1).unwrap_or("");
                format!(
                    "{} {}:{} {}\n    {line}",
                    e.code, e.line, e.column, e.message
                )
            })
            .collect();
        let code = errors
            .iter()
            .any(|e| e.code == "E0901")
            .then(|| listing(&files, &limits));
        return Err(format!(
            "not accepted:\n{}\n{}",
            lines.join("\n"),
            code.flatten().unwrap_or_default()
        ));
    };
    Artifact::decode(&artifact.encode()).map_err(|e| e.to_string())
}

/// Runs a scan for each step in both. Gives the first step that differs, and how.
fn run_both(
    text: &str,
    artifact: &Artifact,
    steps: &[i16],
    rng: &mut Rng,
    seen: &mut Seen,
) -> Result<(), (i16, String)> {
    for op in &artifact.program.code {
        seen.ops.insert(op.name());
    }
    let files = [file(text)];
    let analysis = analyze(&files);
    let mut pair = Pair {
        interpreter: Interpreter::new(&analysis.checked, text),
        machine: Machine::new(artifact.program.clone()),
        artifact,
        io: IoBytes::default(),
    };
    let mut inputs = [0; 96];
    for step in steps.iter().copied() {
        for byte in (0..8).chain(64..96) {
            if rng.below(3) == 0 {
                inputs[byte] = rng.next() as u8;
            }
        }
        match pair.scan(step, inputs) {
            Ok(Some(Stop::TooLong)) => {
                seen.too_long += 1;
                return Ok(());
            }
            Ok(_) => {}
            Err(different) => {
                let shown = &different[..different.len().min(12)];
                return Err((step, shown.join("\n")));
            }
        }
        seen.scans += 1;
        seen.statements += u64::from(step > 0);
    }
    for (what, count) in std::mem::take(&mut pair.interpreter.seen) {
        *seen.done.entry(what).or_default() += count;
    }
    Ok(())
}

fn file(text: &str) -> SourceFile {
    SourceFile {
        path: "src/a.st".to_string(),
        text: text.as_bytes().to_vec(),
    }
}

/// Compares these programs, and gives the first few that differ.
fn compare_all(seeds: &[u64]) -> (Seen, Vec<String>) {
    let mut seen = Seen::default();
    let mut wrong = Vec::new();
    for seed in seeds {
        if let Err(why) = compare(*seed, &mut seen) {
            wrong.push(format!("SEED={seed}: {why}"));
            if wrong.len() >= 3 {
                break;
            }
        }
    }
    (seen, wrong)
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()
        .and_then(|number| number.parse().ok())
}

/// `SEED=7 cargo test -p plc-lang --test compare` shows program 7, and `PROGRAMS=100000` makes
/// the test longer.
#[test]
fn random_programs_do_the_same_in_both() {
    if let Some(seed) = number("SEED") {
        println!("{}", program(&mut Rng(seed)).text);
        let (_, wrong) = compare_all(&[seed]);
        assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
        return;
    }
    let seeds: Vec<u64> = (1..=number("PROGRAMS").unwrap_or(4_000)).collect();
    let mut seen = Seen::default();
    let mut wrong = Vec::new();
    std::thread::scope(|scope| {
        let parts = seeds.chunks(seeds.len().div_ceil(8));
        let threads: Vec<_> = parts
            .map(|part| scope.spawn(|| compare_all(part)))
            .collect();
        for thread in threads {
            let (part, different) = thread.join().expect("no panic");
            seen.add(part);
            wrong.extend(different);
        }
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    println!("{} programs with a ring", seen.rings);
    assert!(seen.rings * 20 < seeds.len() as u64, "{}", seen.rings);
    coverage::check(&seen);
}

/// Runs a program as a slow task of which each run is cut in many slices, and as the only task.
/// Gives how many runs were compared.
fn compare_sliced(seed: u64) -> Result<usize, String> {
    const EVERY: u32 = 300;
    let mut rng = Rng(seed);
    let main = program(&mut rng).text;
    let text = main.clone() + "PROGRAM Idle END_PROGRAM\n";
    let task = |name: &str, every_scans, program: &str| TaskSpec {
        name: name.to_string(),
        every_scans,
        programs: vec![program.to_string()],
    };
    let limits = Limits {
        steps_per_slice: [7, 40, 300, 2_000][rng.below(4)],
        ..Limits::default()
    };
    let files = [file(&text)];
    let made = |tasks: &[TaskSpec]| compile_tasks(&files, &limits, tasks).artifact;
    let whole = made(&[task("idle", 1, "Idle"), task("main", 1, "Main")]);
    let sliced = made(&[task("idle", 1, "Idle"), task("main", EVERY, "Main")]);
    let (Some(whole), Some(sliced)) = (whole, sliced) else {
        return match is_ring(&main) {
            true => Ok(0),
            false => Err("not accepted".to_string()),
        };
    };
    let (mut a, mut b) = (
        Machine::new(whole.program.clone()),
        Machine::new(sliced.program.clone()),
    );
    let (mut io_a, mut io_b) = (IoBytes::default(), IoBytes::default());
    for run in 0..6 {
        for byte in (0..8).chain(64..96) {
            io_a.inputs[byte] = rng.next() as u8;
        }
        io_b.inputs = io_a.inputs;
        let expected = a.scan(SCAN_NS * u64::from(EVERY), &mut io_a);
        let mut got = Ok(());
        for _ in 0..EVERY {
            got = got.and_then(|()| b.scan(SCAN_NS, &mut io_b));
        }
        let message = |fault: VmFault, of: &Artifact| {
            let text = fault.message(&of.program, &of.symbols, &of.lines);
            text.split(" at ").nth(1).unwrap_or_default().to_string()
        };
        // It didn't get that many slices.
        if got.is_ok() && b.is_open() {
            return Ok(run);
        }
        match (expected, got) {
            (Ok(()), Ok(())) => {}
            // It can't be done in these slices, or in one scan.
            (_, Err(fault)) | (Err(fault), _)
                if matches!(fault.error, VmError::TaskTooLong | VmError::TooManySteps) =>
            {
                return Ok(run);
            }
            (Err(x), Err(y)) if message(x, &whole) == message(y, &sliced) => return Ok(run + 1),
            (x, y) => return Err(format!("run {run}: {x:?} and {y:?}")),
        }
        for (path, leaf) in whole.symbols.leaves("") {
            let other = sliced.symbols.find(&path).expect("the same variables");
            let x = whole.symbols.read(&leaf, a.data());
            let y = sliced.symbols.read(&other, b.data());
            // NaN isn't equal to itself.
            if format!("{x:?}") != format!("{y:?}") {
                return Err(format!("run {run}: {path} is {x:?} and {y:?}"));
            }
        }
        if io_a.outputs != io_b.outputs {
            return Err(format!("run {run}: the outputs differ"));
        }
    }
    Ok(6)
}

/// A slow task can stop in a method, between two calls and inside an instance, and goes on with
/// the same instance, references and variables.
#[test]
fn a_run_that_is_cut_in_slices_does_the_same() {
    let count: u64 = number("PROGRAMS").unwrap_or(1_000);
    let run = |seeds: std::ops::Range<u64>| {
        let mut runs = 0;
        for seed in seeds {
            match compare_sliced(seed) {
                Ok(count) => runs += count,
                Err(why) => panic!("seed {seed}: {why}"),
            }
        }
        runs
    };
    let part = count.div_ceil(8);
    let runs: usize = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|i| scope.spawn(move || run(1_000_000 + i * part..1_000_000 + (i + 1) * part)))
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().expect("no panic"))
            .sum()
    });
    println!("{runs} runs");
    assert!(runs as u64 > count, "only {runs} runs");
}

/// Programs with every kind of part, declaration and statement, and with constants and types that
/// need each other, written by hand.
const VALID: [&str; 4] = [
    include_str!("../programs/all_statements.st"),
    include_str!("../programs/constants.st"),
    include_str!("../programs/objects.st"),
    include_str!("../programs/comes_back.st"),
];

/// One or two words of it become other words of it. Many of those programs are still right,
/// and do things that nobody would write.
#[test]
fn programs_with_exchanged_words_do_the_same_in_both() {
    std::thread::scope(|scope| {
        for valid in VALID {
            scope.spawn(|| exchange_words(valid));
        }
    });
}

fn exchange_words(valid: &str) {
    let tokens = tokenize(FileId(0), valid).tokens;
    let words: Vec<_> = tokens
        .iter()
        .filter(|t| !t.kind.is_blank())
        .map(|t| (t.kind, t.span().range()))
        .collect();
    let mut rng = Rng(5);
    let mut seen = Seen::default();
    let mut accepted = 0;
    for _ in 0..8_000 {
        let mut text = valid.to_string();
        let mut places = [rng.below(words.len()), rng.below(words.len())];
        places.sort();
        let count = 1 + rng.below(2);
        // From the back, so that the places stay right.
        for at in places.into_iter().rev().take(count) {
            // Of the same kind, or else hardly any program is right.
            let (kind, place) = words[at].clone();
            let same: Vec<_> = words.iter().filter(|(other, _)| *other == kind).collect();
            let (_, other) = same[rng.below(same.len())].clone();
            text.replace_range(place, &valid[other]);
        }
        let artifact = match compiled(&text) {
            Ok(artifact) => artifact,
            Err(why) if why.contains("E0901") => panic!("{why}\n{text}"),
            Err(_) => continue,
        };
        accepted += 1;
        if let Err((_, why)) = run_both(&text, &artifact, &[0; 8], &mut rng, &mut seen) {
            panic!("{why}\n{text}");
        }
    }
    println!("{accepted} programs, {} scans", seen.scans);
    assert!(accepted > 1_000, "only {accepted} programs are right");
}
