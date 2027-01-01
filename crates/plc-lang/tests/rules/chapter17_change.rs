//! Online change and RETAIN with members that a block has from another one (17.7). The cases by
//! hand stand in `tests/tables/online_change.txt`.

use std::collections::BTreeMap;

use plc_lang::{compile, Limits};
use plc_vm::{Filter, Value};

use crate::run::*;
use crate::support::{errors, source};

// R-17.7.1
#[test]
fn a_path_does_not_show_which_block_declares_it() {
    let text = "FUNCTION_BLOCK A VAR_INPUT i : INT; END_VAR VAR_OUTPUT o : INT; END_VAR VAR t : TON; Bad : ALARM := (Text := 'x'); END_VAR METHOD M Bad(); END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A VAR own : A; END_VAR END_FUNCTION_BLOCK
        PROGRAM Main VAR b : ARRAY[1..2] OF B; END_VAR b[1].M(); END_PROGRAM";
    let plc = Plc::new(text);
    let symbols = &plc.artifact.symbols;
    let paths: Vec<_> = symbols.leaves("Main.b[2]").map(|(path, _)| path).collect();
    let members = |of: &str| {
        let names = [
            "i",
            "o",
            "t.IN",
            "t.PT",
            "t.Q",
            "t.ET",
            "Bad.Signal",
            "Bad.Delay",
            "Bad.Ack",
            "Bad.Active",
            "Bad.Waiting",
        ];
        names.map(|name| format!("{of}.{name}")).to_vec()
    };
    let expected = [members("Main.b[2]"), members("Main.b[2].own")].concat();
    assert_eq!(paths, expected);
    assert!(symbols.find("main.B[2].T.et").is_some() && symbols.find("Main.b[2].A.i").is_none());
    let mut alarms: Vec<_> = plc
        .artifact
        .alarms
        .list(symbols)
        .into_iter()
        .map(|a| a.path)
        .collect();
    alarms.sort();
    assert_eq!(
        alarms,
        [
            "Main.b[1].Bad",
            "Main.b[1].own.Bad",
            "Main.b[2].Bad",
            "Main.b[2].own.Bad"
        ]
    );
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
}

#[derive(Clone, PartialEq)]
struct Member {
    /// Position in the row of blocks. 0 is the block of the instances.
    level: usize,
    ty: &'static str,
    is_retained: bool,
}

/// A row of blocks that extend each other, and where each variable is declared.
struct Version {
    /// The names behind `L`, from the nearest to the farthest.
    bases: Vec<&'static str>,
    members: BTreeMap<String, Member>,
}

const TYPES: [&str; 5] = ["INT", "DINT", "STRING[10]", "TON", "ALARM"];

impl Version {
    fn new(rng: &mut Rng, old: Option<&Version>) -> Self {
        let mut bases = vec!["A", "B", "C"];
        for i in (1..bases.len()).rev() {
            bases.swap(i, rng.below(i + 1));
        }
        bases.truncate(rng.below(4));
        let mut members = BTreeMap::new();
        for n in 0..10 {
            if rng.below(6) == 0 {
                continue;
            }
            let name = format!("x{n}");
            let before = old.and_then(|old| old.members.get(&name));
            let member = Member {
                level: rng.below(bases.len() + 1),
                ty: match before {
                    Some(before) if rng.below(8) > 0 => before.ty,
                    _ => TYPES[rng.below(TYPES.len())],
                },
                is_retained: match before {
                    Some(before) if rng.below(5) > 0 => before.is_retained,
                    _ => rng.below(2) == 0,
                },
            };
            members.insert(name, member);
        }
        Self { bases, members }
    }

    /// Each block has a version of `Run` that runs its own timers and alarms, and then that of
    /// its base.
    fn text(&self, rng: &mut Rng) -> String {
        let names: Vec<&str> = [&["L"], &self.bases[..]].concat();
        let mut parts = Vec::new();
        for (level, name) in names.iter().enumerate() {
            let base = names.get(level + 1);
            let mut declared = String::new();
            let mut run = String::new();
            let mut own: Vec<_> = self
                .members
                .iter()
                .filter(|(_, m)| m.level == level)
                .collect();
            if rng.below(2) == 0 {
                own.reverse();
            }
            for (name, member) in own {
                let word = if member.is_retained { " RETAIN" } else { "" };
                let start = match member.ty {
                    "INT" | "DINT" => " := 7",
                    "STRING[10]" => " := 'start'",
                    "ALARM" => " := (Text := 'a')",
                    _ => "",
                };
                declared += &format!("VAR{word} {name} : {}{start}; END_VAR ", member.ty);
                match member.ty {
                    "TON" => run += &format!("{name}(IN := TRUE, PT := T#1h); "),
                    "ALARM" => run += &format!("{name}(Signal := TRUE); "),
                    _ => {}
                }
            }
            let (extends, word, up) = match base {
                Some(base) => (format!(" EXTENDS {base}"), "OVERRIDE ", "SUPER.Run();"),
                None => (String::new(), "", ""),
            };
            parts.push(format!("FUNCTION_BLOCK {name}{extends} {declared}METHOD {word}Run {run}{up} END_METHOD END_FUNCTION_BLOCK\n"));
        }
        // Through the VAR_IN_OUT of the block at the end of the row.
        let last = names[names.len() - 1];
        parts.push(format!(
            "FUNCTION Do1 VAR_IN_OUT d : {last}; END_VAR d.Run(); END_FUNCTION\n"
        ));
        parts.push("PROGRAM Main VAR a : ARRAY[1..2] OF L; b : L; END_VAR a[1].Run(); a[2].Run(); Do1(b); END_PROGRAM\n".to_string());
        for i in (1..parts.len()).rev() {
            parts.swap(i, rng.below(i + 1));
        }
        parts.concat()
    }
}

/// Members that move to another block of the row, come and go, while bases are added, removed and
/// exchanged. What is kept follows from name, type and RETAIN alone.
// R-17.7.2, R-17.7.3
#[test]
fn members_keep_their_value_wherever_they_are_declared() {
    let mut rng = Rng(11);
    let (mut kept, mut moved) = (0, 0);
    for round in 0..600 {
        let old = Version::new(&mut rng, None);
        let new = Version::new(&mut rng, Some(&old));
        let (old_text, new_text) = (old.text(&mut rng), new.text(&mut rng));
        let only = [Filter::All, Filter::Retained][round % 2];
        let mut plc = Plc::new(&old_text);
        plc.scan().scan().scan();
        let instances = ["Main.a[1]", "Main.a[2]", "Main.b"];
        let mut number = 100;
        for instance in instances {
            for (name, member) in &old.members {
                number += 1;
                let value = match member.ty {
                    "INT" | "DINT" => Value::Int(number),
                    "STRING[10]" => Value::Text(number.to_string().into_bytes()),
                    _ => continue,
                };
                plc.set(&format!("{instance}.{name}"), value);
            }
        }
        let mut plc = plc.change_to(Plc::new(&new_text), only);
        let check = |plc: &Plc, is_after_a_scan: bool| {
            let (mut number, mut kept, mut moved) = (100, 0, 0);
            for instance in instances {
                let numbers: BTreeMap<&String, i64> = old
                    .members
                    .keys()
                    .map(|name| {
                        number += 1;
                        (name, number)
                    })
                    .collect();
                for (name, member) in &new.members {
                    let before = old.members.get(name).filter(|before| {
                        let is_wanted =
                            only == Filter::All || (before.is_retained && member.is_retained);
                        before.ty == member.ty && is_wanted
                    });
                    if let Some(before) = before {
                        kept += 1;
                        let block =
                            |v: &Version, level: usize| level.checked_sub(1).map(|i| v.bases[i]);
                        moved +=
                            usize::from(block(&old, before.level) != block(&new, member.level));
                    }
                    let path = format!("{instance}.{name}");
                    let (path, expected) = match (member.ty, before) {
                        ("INT" | "DINT", Some(_)) => (path, numbers[name].to_string()),
                        ("INT" | "DINT", None) => (path, "7".to_string()),
                        ("STRING[10]", Some(_)) => (path, format!("'{}'", numbers[name])),
                        ("STRING[10]", None) => (path, "'start'".to_string()),
                        // The first scan of a timer gives 0, and the third 20 ms.
                        ("TON", _) => {
                            let scans = match before {
                                Some(_) => 2 + i64::from(is_after_a_scan),
                                None => 0,
                            };
                            (path + ".ET", format!("{}ns", scans * 10 * MS))
                        }
                        _ => {
                            let is_on = before.is_some() || is_after_a_scan;
                            (path + ".Active", is_on.to_string().to_uppercase())
                        }
                    };
                    assert_eq!(
                        plc.show(&path),
                        expected,
                        "round {round}: {path}\n{old_text}\n{new_text}"
                    );
                }
            }
            (kept, moved)
        };
        let found = check(&plc, false);
        kept += found.0;
        moved += found.1;
        plc.scan();
        check(&plc, true);
    }
    assert!(kept > 5_000 && moved > 2_000, "{kept} {moved}");
}

/// What to do when a method calls another instance of the same block on its way.
// R-17.6.1
#[test]
fn the_message_for_another_instance_of_the_same_block() {
    let text = |call: &str| {
        format!("FUNCTION_BLOCK A VAR n : INT; END_VAR METHOD M n := n + 1; END_METHOD M(); END_FUNCTION_BLOCK
FUNCTION_BLOCK B EXTENDS A VAR other : A; END_VAR
METHOD OVERRIDE M {call} END_METHOD SUPER(); END_FUNCTION_BLOCK
FUNCTION Body VAR_IN_OUT a : A; END_VAR a(); END_FUNCTION
PROGRAM Main VAR b : B; END_VAR b(); END_PROGRAM")
    };
    let output = compile(&[source("src/a.st", &text("other();"))], &Limits::default());
    let found: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|d| d.code == "E0312")
        .collect();
    assert!(!found.is_empty());
    for error in found {
        let help = error.help.as_deref().unwrap_or_default();
        assert!(help.contains("VAR_IN_OUT"), "{error:?}");
    }
    // The help is right.
    assert_eq!(errors(&text("Body(other);")), []);
    let mut plc = Plc::new(&text("Body(other);"));
    plc.scan().scan();
    assert_eq!(plc.show_all(&["Main.b.other.n", "Main.b.n"]), "2 0");
    // A real circle still gets the advice of a loop.
    let output = compile(
        &[source(
            "src/a.st",
            "FUNCTION F F(); END_FUNCTION PROGRAM P F(); END_PROGRAM",
        )],
        &Limits::default(),
    );
    assert!(output.diagnostics[0]
        .help
        .as_deref()
        .unwrap()
        .contains("loop"));
}
