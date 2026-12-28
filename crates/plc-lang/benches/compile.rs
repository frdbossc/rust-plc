//! How long the compiler takes for a program of 10,000 statements, and how long a scan of that
//! program takes: `cargo bench -p plc-lang`. The target for the scan is 500 microseconds
//! (section 8 of `docs/design/language.md`).

use std::env;
use std::fmt::Write;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use plc_lang::{analyze, compile, Limits, SourceFile, Sources};
use plc_vm::{Artifact, IoBytes, Machine};

const BLOCK: &str = "FUNCTION_BLOCK Drive
VAR_INPUT on : BOOL; speed : REAL; END_VAR
VAR_OUTPUT running : BOOL; hours : DINT; END_VAR
VAR delay : TON; END_VAR
    delay(IN := on, PT := T#2s);
    running := delay.Q AND speed > 0.0;
    IF running THEN
        hours := hours + 1;
    END_IF;
END_FUNCTION_BLOCK
";

/// Statements that one part runs in a scan, with those of the block: 20.
fn part(n: usize, text: &mut String) {
    let (a, b, c) = (n % 50, (n * 7 + 1) % 50, (n * 13 + 2) % 50);
    let state = n % 4;
    let _ = write!(
        text,
        "    d{a} := d{b} + d{c};
    b{a} := (b{b} OR d{a} > 100) AND NOT b{c};
    r{a} := r{b} * 0.5 + r{c};
    IF d{a} > d{b} THEN i{a} := i{a} + 1; ELSE i{a} := i{b} - 1; END_IF;
    drives[i{c} MOD 50](on := b{a}, speed := r{b});
    CASE state{state} OF
        0: i{b} := 5;
        1, 2: i{b} := i{c} + 2;
        3..9: i{b} := 7;
        ELSE i{b} := 0;
    END_CASE;
    FOR k := 0 TO 3 DO
        row[k] := row[k] + i{a};
    END_FOR;
    w{a}.3 := b{b};
    r{b} := LIMIT(0.0, SCALE_X(0.0, r{c}, 80.0), 100.0);
    text := CONCAT(name, 'abc');
    d{c} := d{c} + INT_TO_DINT(row[2]) / 3;
"
    );
}

fn program(parts: usize) -> String {
    let mut text = BLOCK.to_string() + "PROGRAM Main\nVAR\n";
    for n in 0..50 {
        let _ = writeln!(text, "    d{n} : DINT := {n}; b{n} : BOOL; r{n} : REAL := {n}.5; i{n} : INT := {n}; w{n} : WORD;");
    }
    text += "    state0 : INT; state1 : INT := 1; state2 : INT := 5; state3 : INT := 20;\n";
    text += "    drives : ARRAY[-49..49] OF Drive; row : ARRAY[0..3] OF INT; k : INT;\n";
    text += "    name : STRING[20] := 'pump '; text : STRING[40];\nEND_VAR\n";
    (0..parts).for_each(|n| part(n, &mut text));
    text + "END_PROGRAM\n"
}

/// The best and the median time.
fn time(times: usize, mut work: impl FnMut()) -> (Duration, Duration) {
    let mut all: Vec<Duration> = (0..times)
        .map(|_| {
            let start = Instant::now();
            work();
            start.elapsed()
        })
        .collect();
    all.sort();
    (all[0], all[times / 2])
}

fn show(name: &str, (best, median): (Duration, Duration)) {
    println!("{name:<44} {best:>12.1?} {median:>12.1?}");
}

struct Checker {
    enabled: bool,
    scale: f64,
    failures: Vec<String>,
}

impl Checker {
    fn from_args() -> Self {
        let mut enabled = false;
        let mut scale = 1.0;
        let mut args = env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--check" => enabled = true,
                "--scale" => {
                    let value = args.next().expect("--scale needs a positive number");
                    scale = value.parse::<f64>().expect("invalid --scale");
                    assert!(scale > 0.0 && scale.is_finite(), "invalid --scale");
                }
                "--bench" => {}
                other => panic!("unknown argument: {other}"),
            }
        }
        Self {
            enabled,
            scale,
            failures: Vec::new(),
        }
    }

    fn verify(&mut self, name: &str, best: Duration, limit: Duration) {
        if !self.enabled {
            return;
        }
        let budget = Duration::from_secs_f64(limit.as_secs_f64() * self.scale);
        if best > budget {
            self.failures.push(format!(
                "{name}: best {best:.1?} exceeded budget {budget:.1?}"
            ));
        }
    }

    fn finish(self) -> ExitCode {
        if self.failures.is_empty() {
            ExitCode::SUCCESS
        } else {
            eprintln!("\nBenchmark slowdown detected:");
            for failure in &self.failures {
                eprintln!("  - {failure}");
            }
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let mut checker = Checker::from_args();
    let text = program(500);
    let files = [SourceFile {
        path: "src/main.st".to_string(),
        text: text.into_bytes(),
    }];
    let output = compile(&files, &Limits::default());
    let artifact = output
        .artifact
        .unwrap_or_else(|| panic!("{:#?}", output.diagnostics));
    let program = &artifact.program;
    println!(
        "10,000 statements in a scan, {} lines, {} KB of text, {} instructions, {} bytes of memory",
        files[0].text.iter().filter(|byte| **byte == b'\n').count(),
        files[0].text.len() / 1000,
        program.code.len(),
        program.memory_len
    );
    println!("{:<44} {:>12} {:>12}", "", "best", "median");
    let parse_t = time(50, || {
        Sources::new(&files).parse();
    });
    show("read the text", parse_t);
    let analyze_t = time(50, || {
        analyze(&files);
    });
    show("read and check", analyze_t);
    let compile_t = time(50, || {
        compile(&files, &Limits::default());
    });
    show("compile, with the verifier", compile_t);
    checker.verify(
        "compile, with the verifier",
        compile_t.0,
        Duration::from_millis(200),
    );
    let roundtrip_t = time(50, || {
        Artifact::decode(&artifact.encode()).expect("a file");
    });
    show("write the file and read it back", roundtrip_t);
    checker.verify(
        "write the file and read it back",
        roundtrip_t.0,
        Duration::from_millis(50),
    );
    let mut machine = Machine::new(program.clone());
    let mut io = IoBytes::default();
    let scan = time(2_000, || {
        machine.scan(10_000_000, &mut io).expect("no error");
    });
    show("one scan", scan);
    checker.verify(
        "one scan (10,000 statements)",
        scan.0,
        Duration::from_micros(800),
    );
    println!(
        "{:.1} ns for a statement",
        scan.0.as_nanos() as f64 / 10_000.0
    );
    alarms(&mut checker);
    checker.finish()
}

/// As many alarms as a program can have, in 100 instances of a block with 50, each called in
/// every scan.
fn alarms(checker: &mut Checker) {
    let all = |line: &dyn Fn(usize) -> String| (1..=50).map(line).collect::<String>();
    let declared = all(&|i| format!("a{i} : ALARM := (Text := 'Something is wrong with {i}');\n"));
    let calls = all(&|i| {
        format!(
            "a{i}(Signal := n MOD {} = 0, Delay := T#1s, Ack := x);\n",
            i + 1
        )
    });
    let text = format!(
        "FUNCTION_BLOCK B VAR_INPUT n : DINT; x : BOOL; END_VAR VAR {declared} END_VAR
        {calls} END_FUNCTION_BLOCK
        PROGRAM Main VAR b : ARRAY[1..100] OF B; i, n : DINT; x : BOOL; END_VAR
        n := n + 1; FOR i := 1 TO 100 DO b[i](n := n + i, x := x); END_FOR; END_PROGRAM"
    );
    let files = [SourceFile {
        path: "src/main.st".to_string(),
        text: text.into_bytes(),
    }];
    let artifact = compile(&files, &Limits::default()).artifact;
    let artifact = artifact.expect("a right program");
    let count = artifact.alarms.list(&artifact.symbols).len();
    let mut machine = Machine::new(artifact.program.clone());
    let mut io = IoBytes::default();
    println!("\n{count} alarms");
    let scan = time(2_000, || {
        machine.scan(10_000_000, &mut io).expect("no error");
    });
    show("one scan that calls all of them", scan);
    checker.verify("5,000 alarms scan", scan.0, Duration::from_micros(800));
    println!(
        "{:.1} ns for an alarm, with its condition",
        scan.0.as_nanos() as f64 / count as f64
    );
    let list_t = time(50, || {
        artifact.alarms.list(&artifact.symbols);
    });
    show("the list with paths, places and texts", list_t);
    checker.verify("5,000 alarms list", list_t.0, Duration::from_millis(10));
}
