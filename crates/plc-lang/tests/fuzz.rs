//! Random source text: `compile` never panics, and what it accepts runs without errors.

use plc_core::ProcessImage;
use plc_lang::{codes, compile};
use plc_vm::{Artifact, VmState};

/// SplitMix64. The same seed gives the same sequence.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const WORDS: &[&str] = &[
    "VAR",
    "RETAIN",
    "END_VAR",
    "IF",
    "THEN",
    "ELSIF",
    "ELSE",
    "END_IF",
    "OR",
    "XOR",
    "AND",
    "NOT",
    "TRUE",
    "FALSE",
    "BOOL",
    "INT",
    "REAL",
    "TON",
    "TOF",
    "R_TRIG",
    "F_TRIG",
    "PID",
    "a",
    "b",
    "c",
    "%IX0.0",
    "%QX0.0",
    "%IW0",
    "%QW0",
    "%ENC0",
    "%QX20.0",
    "%",
    "0",
    "1",
    "5",
    "2147483647",
    "2147483648",
    "0.5",
    "1.",
    "9.9.9",
    ":=",
    ":",
    ";",
    ",",
    "(",
    ")",
    "+",
    "-",
    "*",
    "/",
    "=",
    "<>",
    "<",
    "<=",
    ">",
    ">=",
    "//",
    "\n",
    "é",
    "#",
    "\0",
    "\u{a0}",
];

const VALID: &[&str] = &[
    "VAR a : INT; b : BOOL; END_VAR
VAR RETAIN c : REAL; END_VAR
a := a + 1;
IF a >= 10 AND NOT b THEN
    a := -a / 3;
    c := c * 1.5 - a;
ELSIF c <= 0.5 OR %IX0.3 THEN
    b := TON(0, %IX0.0 XOR b, 5);
ELSE
    %QX0.1 := R_TRIG(0, %IX0.1);
END_IF;
%QW0 := c;
",
    "VAR a : REAL; END_VAR
IF NOT %IX0.0 THEN
    %QX0.0 := FALSE; %QW0 := 0;
ELSE
    %QX0.0 := TOF(1, (%IW1 > 5) XOR FALSE OR TRUE, 20);
    a := PID(0, 85.0, %IW0, 2.5, 0.4, -1);
    %QW0 := a * 276.48; // scale
END_IF;
%QX0.2 := F_TRIG(2, %QX0.0); %QW1 := %QW0 - %ENC2;
",
    "%QW0 := -2147483648 + (1 + 2) * (3 - (4 / %IW0));",
];

/// Checks one source. Returns true when it compiled.
fn check(rng: &mut Rng, source: &str) -> bool {
    match compile(source) {
        Ok(artifact) => {
            assert_eq!(artifact.program.verify(), Ok(()), "{source}");
            assert_eq!(
                Artifact::decode(&artifact.encode()).as_ref(),
                Ok(&artifact),
                "{source}"
            );
            let mut state = VmState::new();
            let mut io = ProcessImage::<8, 8, 8, 8, 0>::new();
            for _ in 0..4 {
                io.di.set_byte(0, rng.next() as u8);
                io.ai[0] = rng.next() as i32;
                io.encoders_in[2].position = rng.next() as i32;
                // Not even the step budget: there are no loops in the language yet.
                assert_eq!(
                    state.execute(&artifact.program, 1_000_000, &mut io),
                    Ok(()),
                    "{source}"
                );
            }
            true
        }
        Err(errors) => {
            // CR, LF and CR LF each end a line.
            let lines = source.replace("\r\n", "\n").split(['\r', '\n']).count();
            assert!(!errors.is_empty(), "{source}");
            for e in errors {
                assert_ne!(e.code, codes::INTERNAL, "{e}\n{source}");
                assert!(e.line >= 1 && e.line as usize <= lines, "{e}\n{source}");
            }
            false
        }
    }
}

#[test]
fn random_tokens() {
    let mut rng = Rng(1);
    for _ in 0..100_000 {
        let source: Vec<&str> = (0..rng.below(40)).map(|_| rng.pick(WORDS)).collect();
        check(&mut rng, &source.join(" "));
    }
}

/// Random tokens rarely form a whole program, so this one builds expressions by the rules.
/// The types are still random.
#[test]
fn random_expressions() {
    fn expression(rng: &mut Rng, depth: usize, out: &mut String) {
        match rng.below(if depth == 0 { 3 } else { 8 }) {
            0 => out.push_str(rng.pick(&["1", "0", "2147483647", "%IW0", "%QW0", "a"])),
            1 => out.push_str(rng.pick(&["0.5", "100.0", "c"])),
            2 => out.push_str(rng.pick(&["TRUE", "%IX0.1", "b"])),
            3 => {
                out.push_str(rng.pick(&["-", "NOT "]));
                expression(rng, depth - 1, out);
            }
            4 => {
                out.push('(');
                expression(rng, depth - 1, out);
                out.push(')');
            }
            _ => {
                expression(rng, depth - 1, out);
                out.push_str(rng.pick(&[
                    " + ", " - ", " * ", " / ", " < ", " <= ", " = ", " <> ", " AND ", " OR ",
                ]));
                expression(rng, depth - 1, out);
            }
        }
    }

    let mut rng = Rng(2);
    let mut compiled = 0;
    for _ in 0..50_000 {
        let mut source = String::from("VAR a : INT; b : BOOL; c : REAL; END_VAR\n");
        source.push_str(rng.pick(&["a", "b", "c", "%QW0", "%QX0.0"]));
        source.push_str(" := ");
        expression(&mut rng, 4, &mut source);
        source.push(';');
        compiled += usize::from(check(&mut rng, &source));
    }
    assert!(compiled > 5_000, "{compiled}");
}

#[test]
fn mutated_programs() {
    let mut rng = Rng(3);
    for valid in VALID {
        assert!(check(&mut rng, valid), "must compile:\n{valid}");
        let mut compiled = 0;
        for _ in 0..30_000 {
            let mut chars: Vec<char> = valid.chars().collect();
            for _ in 0..1 + rng.below(3) {
                let at = rng.below(chars.len());
                let end = (at + rng.below(12)).min(chars.len());
                match rng.below(4) {
                    0 => drop(chars.drain(at..end)),
                    1 => {
                        let part = chars[at..end].to_vec();
                        let to = rng.below(chars.len());
                        chars.splice(to..to, part);
                    }
                    2 => drop(chars.splice(at..at, rng.pick(WORDS).chars())),
                    _ => chars[at] = char::from(rng.below(128) as u8),
                }
                if chars.is_empty() {
                    break;
                }
            }
            let source: String = chars.into_iter().collect();
            compiled += usize::from(check(&mut rng, &source));
        }
        assert!(compiled > 500, "{compiled}:\n{valid}");
    }
}
