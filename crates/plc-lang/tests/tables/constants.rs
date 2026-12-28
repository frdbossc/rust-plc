//! A constant expression has the value that the same expression has in the running program
//! (R-3.2.3). Each random expression is written three times: with literals in a statement, as
//! the value of a constant, and with a variable in the place of each literal.

use plc_lang::tree::{ExpressionKind, StatementKind};
use plc_lang::{analyze, compile, Limits, Severity};
use plc_vm::{IoBytes, Machine};

use super::orders::Rng;
use super::{codes, compiled, file, main_with, value_of, SCAN_NS};

const VALUES: &[(&str, &[&str])] = &[
    ("SINT", &["-128", "127", "-1", "1", "5", "0", "-7"]),
    ("USINT", &["255", "0", "1", "5", "128"]),
    ("INT", &["-32768", "32767", "-1", "1", "0", "100", "-7"]),
    ("UINT", &["65535", "0", "1", "5", "32768"]),
    (
        "DINT",
        &["-2147483648", "2147483647", "-1", "0", "16777217"],
    ),
    ("UDINT", &["4294967295", "0", "1", "2147483648"]),
    (
        "LINT",
        &[
            "-9223372036854775808",
            "9223372036854775807",
            "-1",
            "0",
            "9007199254740993",
        ],
    ),
    (
        "ULINT",
        &["18446744073709551615", "9223372036854775808", "1", "0"],
    ),
    (
        "REAL",
        &[
            "0.1", "-2.5", "3.0E38", "1.0E-40", "0.0", "-0.0", "2.0", "3",
        ],
    ),
    (
        "LREAL",
        &[
            "0.1",
            "-2.5",
            "1.0E308",
            "0.0",
            "-0.0",
            "9007199254740993.0",
            "3",
        ],
    ),
    ("BYTE", &["255", "0", "16", "7"]),
    ("WORD", &["65535", "0", "32768"]),
    ("DWORD", &["4294967295", "0", "9"]),
    ("LWORD", &["18446744073709551615", "0", "6"]),
    ("TIME", &["0s", "-1ns", "3s", "-1m30s", "106751d", "1.5ms"]),
    ("BOOL", &["TRUE", "FALSE"]),
    ("STRING", &["'a'", "'ab'", "''", "'$FF'"]),
];

/// The first ten types are numbers, the next four bit strings.
const NUMBERS: std::ops::Range<usize> = 0..10;
const BITS: std::ops::Range<usize> = 10..14;
const TIME: usize = 14;
const BOOL: usize = 15;
const STRING: usize = 16;

/// The same expression with literals and with variables.
struct Both(String, String);

struct Gen {
    rng: Rng,
    variables: String,
    count: usize,
}

impl Gen {
    fn pick<'t>(&mut self, list: &[&'t str]) -> &'t str {
        list[self.rng.below(list.len())]
    }

    fn leaf(&mut self, ty: usize) -> Both {
        let (name, values) = VALUES[ty];
        let value = self.pick(values);
        let literal = match name {
            "STRING" | "BOOL" => value.to_string(),
            "TIME" => format!("T#{value}"),
            _ => format!("{name}#{value}"),
        };
        self.count += 1;
        let variable = format!("v{}", self.count);
        self.variables += &format!("{variable} : {name} := {literal};\n");
        Both(literal, variable)
    }

    fn one(&mut self, sign: &str, a: Both) -> Both {
        Both(format!("({sign}{})", a.0), format!("({sign}{})", a.1))
    }

    fn two(&mut self, a: Both, op: &str, b: Both) -> Both {
        Both(
            format!("({} {op} {})", a.0, b.0),
            format!("({} {op} {})", a.1, b.1),
        )
    }

    fn number(&mut self, depth: usize) -> Both {
        if depth == 0 {
            let ty = NUMBERS.start + self.rng.below(NUMBERS.len());
            return self.leaf(ty);
        }
        let a = self.number(depth - 1);
        if self.rng.below(6) == 0 {
            return self.one("-", a);
        }
        let op = self.pick(&["+", "-", "*", "/", "MOD", "**"]);
        let b = if self.rng.below(4) == 0 {
            // A number without a type.
            let number = self.pick(&["1", "2", "0.5", "100", "3.0"]);
            Both(number.to_string(), number.to_string())
        } else {
            self.number(depth - 1)
        };
        self.two(a, op, b)
    }

    fn bits(&mut self, depth: usize) -> Both {
        if depth == 0 {
            let ty = BITS.start + self.rng.below(BITS.len());
            return self.leaf(ty);
        }
        let a = self.bits(depth - 1);
        if self.rng.below(4) == 0 {
            return self.one("NOT ", a);
        }
        let op = self.pick(&["AND", "OR", "XOR"]);
        let b = self.bits(0);
        self.two(a, op, b)
    }

    fn time(&mut self, depth: usize) -> Both {
        if depth == 0 {
            return self.leaf(TIME);
        }
        let a = self.time(depth - 1);
        match self.rng.below(4) {
            0 => {
                let (op, b) = (self.pick(&["+", "-"]), self.time(0));
                self.two(a, op, b)
            }
            1 => {
                let b = self.number(0);
                self.two(b, "*", a)
            }
            2 => self.one("-", a),
            _ => {
                let (op, b) = (self.pick(&["*", "/"]), self.number(0));
                self.two(a, op, b)
            }
        }
    }

    fn boolean(&mut self, depth: usize) -> Both {
        if depth == 0 {
            return self.leaf(BOOL);
        }
        let op = self.pick(&["=", "<>", "<", ">", "<=", ">="]);
        let (a, b) = match self.rng.below(6) {
            0 => (self.number(1), self.number(1)),
            1 => (self.bits(1), self.bits(0)),
            2 => (self.leaf(STRING), self.leaf(STRING)),
            3 => (self.time(1), self.time(0)),
            4 => {
                let a = self.boolean(depth - 1);
                return self.one("NOT ", a);
            }
            _ => {
                let op = self.pick(&["AND", "OR", "XOR", "=", "<>"]);
                let (a, b) = (self.boolean(depth - 1), self.boolean(depth - 1));
                return self.two(a, op, b);
            }
        };
        self.two(a, op, b)
    }
}

/// The type of an expression, or its errors.
fn type_of(variables: &str, expression: &str) -> Result<String, String> {
    let analysis = analyze(&main_with("", variables, &format!("MOVE({expression});")));
    if analysis
        .diagnostics
        .iter()
        .any(|d| d.severity() == Severity::Error)
    {
        return Err(codes(&analysis.diagnostics));
    }
    let StatementKind::Evaluate(value) = &analysis.checked.pous[0].body[0].kind else {
        panic!("{expression}");
    };
    let ExpressionKind::Standard { arguments, .. } = &value.kind else {
        panic!("{expression}");
    };
    Ok(analysis.checked.types.name(arguments[0].ty))
}

/// The value of `x` after one scan, or the error.
fn run(parts: &str, variables: &str, value: &str) -> Result<String, String> {
    let files = main_with(parts, variables, &format!("x := {value};"));
    let artifact = compiled(&files).map_err(|found| codes(&found))?;
    let mut machine = Machine::new(artifact.program.clone());
    match machine.scan(SCAN_NS, &mut IoBytes::default()) {
        Ok(()) => Ok(value_of(&artifact, &machine, "Main.x")),
        Err(fault) => Err(fault.error.code().to_string()),
    }
}

/// Whether all these errors, joined with `+`, are among `allowed`.
fn only(codes: &str, allowed: &[&str]) -> bool {
    codes.split('+').all(|code| allowed.contains(&code))
}

#[test]
fn constants_have_the_value_of_the_running_program() {
    let (mut same, mut outside, mut refused) = (0, 0, 0);
    for seed in 1..6_000 {
        let mut gen = Gen {
            rng: Rng(seed),
            variables: String::new(),
            count: 0,
        };
        let depth = 1 + gen.rng.below(3);
        let Both(literals, names) = match gen.rng.below(5) {
            0 | 1 => gen.number(depth),
            2 => gen.boolean(depth),
            3 => gen.time(depth),
            _ => gen.bits(depth),
        };
        let variables = gen.variables;
        let ty = match type_of(&variables, &names) {
            Ok(ty) => ty,
            Err(_) => {
                // Then the types don't fit, with literals too.
                assert!(type_of("a : INT;", &literals).is_err(), "{literals}");
                refused += 1;
                continue;
            }
        };
        let running = run("", &format!("{variables}x : {ty};"), &names);
        let statement = run("", &format!("x : {ty};"), &literals);
        // The compiler finds a division by a constant zero itself.
        let finds_zero = statement
            .as_ref()
            .is_err_and(|codes| only(codes, &["E0410"]));
        let is_zero = finds_zero && running == Err("F0002".to_string());
        // It also finds the ones that `AND` and `OR` don't come to.
        let is_unseen = finds_zero && running.is_ok() && ty == "BOOL";
        assert!(
            statement == running || is_zero || is_unseen,
            "{literals}: {statement:?}, {running:?}"
        );

        let constant = format!("VAR_GLOBAL CONSTANT c : {ty} := {literals}; END_VAR");
        match run(&constant, &format!("x : {ty};"), "c") {
            Ok(value) => {
                assert_eq!(Ok(value), running, "{literals}");
                same += 1;
            }
            // A result outside its type, where the program wraps around or gives infinity.
            Err(code) => {
                assert!(
                    only(&code, &["E0404", "E0410"]),
                    "{literals}: {code}, {running:?}"
                );
                outside += 1;
            }
        }
    }
    println!("{same} the same, {outside} outside their type, {refused} with types that don't fit");
    assert!(same > 1_500 && outside > 300);
    // A constant that nobody uses is worked out too.
    let files = [file(
        "src/a.st",
        "VAR_GLOBAL CONSTANT c : INT := INT#32767 + INT#1; END_VAR PROGRAM P END_PROGRAM",
    )];
    assert_eq!(
        codes(&compile(&files, &Limits::default()).diagnostics),
        "E0404"
    );
}
