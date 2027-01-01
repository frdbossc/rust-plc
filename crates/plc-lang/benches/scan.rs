//! How long a scan takes for 10,000 statements of one kind, from the source text:
//! `cargo bench -p plc-lang --bench scan`. It only uses what every version of the compiler has, so
//! the same file measures the version before a change and the one after it.

use std::fmt::Write;
use std::hint::black_box;
use std::time::Instant;

use plc_lang::{compile, Limits, SourceFile};
use plc_vm::{IoBytes, Machine};

const STATEMENTS: usize = 10_000;
const SCANS: usize = 3_000;

const PARTS: &str = "FUNCTION Add : DINT VAR_INPUT a, b : DINT; END_VAR Add := a + b; END_FUNCTION
FUNCTION Step VAR_IN_OUT a : DINT; END_VAR a := a + 1; END_FUNCTION
FUNCTION Mean : REAL VAR_INPUT a, b : REAL; END_VAR VAR sum : REAL; END_VAR
    sum := a + b; Mean := sum * 0.5; END_FUNCTION
FUNCTION Name : STRING[20] VAR_INPUT s : STRING[20]; END_VAR Name := CONCAT(s, 'x'); END_FUNCTION
FUNCTION_BLOCK Motor VAR_INPUT on : BOOL; END_VAR VAR_OUTPUT busy : BOOL; count : DINT; END_VAR
    VAR t : TON; END_VAR t(IN := on, PT := T#5ms); busy := on AND NOT t.Q; count := count + 1;
END_FUNCTION_BLOCK
FUNCTION_BLOCK Outer VAR_INPUT on : BOOL; END_VAR VAR a, b : Motor; END_VAR
    a(on := on); b(on := a.busy); END_FUNCTION_BLOCK
FUNCTION_BLOCK Temporary VAR_INPUT x : DINT; END_VAR VAR_OUTPUT y : DINT; END_VAR VAR_TEMP a, b, c : DINT; END_VAR
    a := x + 1; b := a + x; c := b + a; a := c + b; b := a + c; c := b + a; y := c + b; END_FUNCTION_BLOCK
FUNCTION_BLOCK Calls VAR_INPUT x : DINT; END_VAR VAR_OUTPUT y : DINT; END_VAR
    y := Add(x, 1); y := Add(y, x); y := Add(y, 2); y := Add(x, y); END_FUNCTION_BLOCK
";

/// What an older compiler may not know. Only for the kinds that need it.
const METHODS: &str = "FUNCTION_BLOCK Base VAR x : DINT; END_VAR
    METHOD Add1 x := x + 1; END_METHOD METHOD Add2 VAR_INPUT n : DINT; END_VAR x := x + n; END_METHOD END_FUNCTION_BLOCK
FUNCTION_BLOCK Derived EXTENDS Base METHOD OVERRIDE Add1 x := x + 2; END_METHOD END_FUNCTION_BLOCK
FUNCTION Both VAR_IN_OUT b : Base; END_VAR b.Add1(); b.Add1(); b.Add1(); b.Add1(); END_FUNCTION
";

/// The variables stand in this section. Those with other names are in `VAR`.
fn variables(section: &str) -> String {
    let mut text = section.to_string();
    for n in 0..100 {
        let _ = writeln!(
            text,
            " d{n} : DINT := {n}; b{n} : BOOL; r{n} : REAL := {n}.5;"
        );
    }
    text + "END_VAR
VAR a : ARRAY[0..999] OF DINT; m : ARRAY[0..99] OF Motor; o : ARRAY[0..9] OF Outer;
    v : ARRAY[0..9] OF Temporary; w : ARRAY[0..9] OF Calls; i : DINT; k : INT; s : STRING[20] := 'pump'; t : STRING[20]; END_VAR\n"
}

/// Writes something with a number, and says how many statements that runs.
type Kind = (&'static str, &'static str, fn(usize, &mut String) -> usize);

/// Three numbers of variables that are spread over the memory.
fn spread(n: usize) -> (usize, usize, usize) {
    (n * 7 % 100, (n * 7 + 1) % 100, (n * 13 + 2) % 100)
}

fn integers(n: usize, text: &mut String) -> usize {
    let (x, y, z) = spread(n);
    let _ = writeln!(text, "d{x} := d{y} + d{z};");
    1
}

const KINDS: [Kind; 19] = [
    ("integers", "VAR", integers),
    ("integers, VAR_TEMP", "VAR_TEMP", integers),
    ("booleans", "VAR", |n, text| {
        let (x, y, z) = spread(n);
        let _ = writeln!(text, "b{x} := (b{y} OR b{x}) AND NOT b{z};");
        1
    }),
    ("reals", "VAR", |n, text| {
        let (x, y, z) = spread(n);
        let _ = writeln!(text, "r{x} := r{y} * 0.5 + r{z};");
        1
    }),
    ("if", "VAR", |n, text| {
        let (x, y, z) = spread(n);
        let _ = writeln!(
            text,
            "IF d{x} > d{y} THEN d{z} := d{x}; ELSE d{z} := d{y}; END_IF;"
        );
        2
    }),
    ("case", "VAR", |n, text| {
        let (x, y, z) = spread(n);
        let _ = writeln!(
            text,
            "CASE k OF 1: d{x} := 1; 2, 3: d{y} := 2; 4..9: d{z} := 3; ELSE d{x} := d{y}; END_CASE;"
        );
        2
    }),
    ("for with an array", "VAR", |_, text| {
        *text += "FOR i := 0 TO 999 DO a[i] := a[i] + i; END_FOR;\n";
        1_000
    }),
    ("block with a timer", "VAR", |n, text| {
        let _ = writeln!(text, "m[{}](on := b{});", n % 100, n % 97);
        4
    }),
    ("block, variable index", "VAR", |n, text| {
        let _ = writeln!(text, "m[k](on := b{});", n % 97);
        4
    }),
    ("block in a block", "VAR", |n, text| {
        let _ = writeln!(text, "o[{}](on := b{});", n % 10, n % 97);
        9
    }),
    ("VAR_TEMP in a block", "VAR", |n, text| {
        let _ = writeln!(text, "v[{}](x := d{});", n % 10, n % 97);
        8
    }),
    ("functions in a block", "VAR", |n, text| {
        let _ = writeln!(text, "w[{}](x := d{});", n % 10, n % 97);
        9
    }),
    ("function", "VAR", |n, text| {
        let (x, y, z) = spread(n);
        let _ = writeln!(text, "d{x} := Add(d{y}, d{z});");
        2
    }),
    ("function with a variable", "VAR", |n, text| {
        let (x, y, z) = spread(n);
        let _ = writeln!(text, "r{x} := Mean(r{y}, r{z});");
        3
    }),
    ("function in a function", "VAR", |n, text| {
        let (x, y, z) = spread(n);
        let _ = writeln!(text, "d{x} := Add(Add(d{y}, 1), Add(2, d{z}));");
        4
    }),
    ("function with VAR_IN_OUT", "VAR", |n, text| {
        let _ = writeln!(text, "Step(d{});", n * 7 % 100);
        2
    }),
    ("function with strings", "VAR", |_, text| {
        *text += "t := Name(s);\n";
        2
    }),
    ("method", "VAR", |n, text| {
        let _ = writeln!(text, "h[{}].Add1();", n % 10);
        2
    }),
    ("method by VAR_IN_OUT", "VAR", |n, text| {
        let _ = writeln!(text, "Both(h[{}]);", n % 10);
        9
    }),
];

fn main() {
    println!(
        "{:<28} {:>10} {:>10}",
        "10,000 statements", "best", "median"
    );
    for (name, section, write) in KINDS {
        let mut text = format!("{PARTS}PROGRAM Main\n{}", variables(section));
        if name.starts_with("method") {
            text = format!("{METHODS}{text}VAR h : ARRAY[0..9] OF Derived; d : Base; END_VAR\n");
        }
        let (mut count, mut n) = (0, 0);
        while count < STATEMENTS {
            count += write(n, &mut text);
            n += 1;
        }
        text += "END_PROGRAM\n";
        let files = [SourceFile {
            path: "src/main.st".to_string(),
            text: text.into_bytes(),
        }];
        let output = compile(&files, &Limits::default());
        let artifact = output
            .artifact
            .unwrap_or_else(|| panic!("{:#?}", output.diagnostics));
        let mut machine = Machine::new(artifact.program);
        let mut io = IoBytes::default();
        let mut times: Vec<f64> = (0..SCANS)
            .map(|_| {
                let start = Instant::now();
                let result = machine.scan(1_000_000, black_box(&mut io));
                let time = start.elapsed().as_secs_f64() * 1e6;
                result.expect("no error");
                time * STATEMENTS as f64 / count as f64
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("{name:<28} {:>10.1} {:>10.1}", times[0], times[SCANS / 2]);
    }
}
