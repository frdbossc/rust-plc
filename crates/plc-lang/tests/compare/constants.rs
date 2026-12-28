//! Random programs of constants and types that need each other, in random orders and files.
//!
//! The other generator can't find what the checker loses, because the interpreter reads the same
//! checked program. This one knows itself what must come out of every statement, and which error
//! a program with one mistake must have.

use std::collections::BTreeMap;
use std::fmt::Write;

use plc_lang::{compile, Limits, Severity, SourceFile};
use plc_vm::{Artifact, IoBytes, Machine, Value};

use super::generator::Rng;
use super::SCAN_NS;

/// What a name stands for.
#[derive(Clone)]
enum Item {
    /// A constant, or the name of an integer type with this start value.
    Int(i64),
    IntType(i64),
    /// An enumeration with its values, and the one it is declared to start with. Other names of
    /// it have the same values.
    Enumeration(Vec<(String, i64)>, Option<i64>),
    /// A constant of an enumeration, and the name of that.
    Value(String, i64),
    /// An array of integers from `low`, with its start values.
    Array(i64, Vec<i64>),
    Row(i64, Vec<i64>),
    /// A string type and its start value.
    TextType(usize, String),
    Text(String),
}

struct Declared {
    name: String,
    item: Item,
    /// With its section or `TYPE`.
    text: String,
    /// What is written between the name and the `;`, for a constant integer.
    value: Option<String>,
    /// The names that its text uses.
    needs: Vec<usize>,
    is_type: bool,
}

struct Gen<'r> {
    rng: &'r mut Rng,
    all: Vec<Declared>,
    statements: Vec<String>,
    /// Variables of the PROGRAM, and what they must be in the end.
    variables: String,
    expected: BTreeMap<String, i64>,
}

const LETTERS: &str = "abcdefghijklmnopqrstuvwxyz";

impl Gen<'_> {
    fn chance(&mut self, percent: usize) -> bool {
        self.rng.below(100) < percent
    }

    /// One of the items for which `want` gives something.
    fn find<T>(&mut self, want: impl Fn(&Item) -> Option<T>) -> Option<(String, T)> {
        let all = self.all.iter().enumerate();
        let found: Vec<_> = all
            .filter_map(|(i, d)| want(&d.item).map(|found| (i, found)))
            .collect();
        if found.is_empty() {
            return None;
        }
        let at = self.rng.below(found.len());
        let (i, found) = found.into_iter().nth(at)?;
        Some((self.all[i].name.clone(), found))
    }

    /// A single integer: a number, or the name of a constant.
    fn atom(&mut self) -> (String, i64) {
        if self.chance(75) {
            let int = |item: &Item| match item {
                Item::Int(value) => Some(*value),
                _ => None,
            };
            if let Some(found) = self.find(int) {
                return found;
            }
        }
        let value = 1 + self.rng.below(6) as i64;
        (value.to_string(), value)
    }

    /// An expression with a value from 1 to 12, so that it can be the length of something.
    fn integer(&mut self) -> (String, i64) {
        let (a, x) = self.atom();
        let (b, y) = self.atom();
        let all = [
            (format!("{a} + {b}"), x + y),
            (format!("{a} * {b}"), x * y),
            (format!("{a} - {b}"), x - y),
            (format!("({a} + {b}) / 2"), (x + y) / 2),
            (format!("{a} * 7 MOD ({b} + 1)"), x * 7 % (y + 1)),
        ];
        let (text, value) = all[self.rng.below(all.len())].clone();
        match (1..=12).contains(&value) && self.chance(60) {
            true => (text, value),
            false => (a, x),
        }
    }

    fn declare(&mut self, name: &str, item: Item, text: String, is_type: bool) {
        let words: Vec<_> = text.split(|c: char| !c.is_alphanumeric()).collect();
        let needs = (0..self.all.len()).filter(|i| words.contains(&&*self.all[*i].name));
        let needs = needs.collect();
        self.all.push(Declared {
            name: name.to_string(),
            item,
            text,
            value: None,
            needs,
            is_type,
        });
    }

    fn constant(&mut self, name: &str, item: Item, text: &str) {
        let text = format!("VAR_GLOBAL CONSTANT {name} : {text}; END_VAR");
        self.declare(name, item, text, false);
    }

    fn ty(&mut self, name: &str, item: Item, text: &str) {
        self.declare(name, item, format!("TYPE {name} : {text}; END_TYPE"), true);
    }

    /// `[2, 3(a)]`, with at most `count` values. What isn't there is 0.
    fn list(&mut self, count: usize) -> (String, Vec<i64>) {
        let (mut texts, mut values) = (Vec::new(), Vec::new());
        while values.len() < count && (values.is_empty() || self.chance(60)) {
            let (value, x) = self.integer();
            let (times, n) = self.atom();
            if self.chance(50) && values.len() + n as usize <= count {
                texts.push(format!("{times}({value})"));
                values.extend(vec![x; n as usize]);
            } else {
                texts.push(value);
                values.push(x);
            }
        }
        values.resize(count, 0);
        (format!("[{}]", texts.join(", ")), values)
    }

    fn enumeration(&mut self, name: &str) {
        let (mut texts, mut values) = (Vec::new(), Vec::new());
        let mut next = 0;
        for letter in ["A", "B", "C", "D"] {
            // Two values with the same number are refused.
            let (text, number) = self.integer();
            if self.chance(50) && number >= next {
                texts.push(format!("{letter} := {text}"));
                next = number;
            } else {
                texts.push(letter.to_string());
            }
            values.push((letter.to_string(), next));
            next += 1;
        }
        let (mut start, mut text) = (None, format!("({})", texts.join(", ")));
        if self.chance(60) {
            let (letter, number) = values[self.rng.below(4)].clone();
            start = Some(number);
            text += &format!(" := {letter}");
        }
        self.ty(name, Item::Enumeration(values, start), &text);
    }

    /// Another name of an enumeration, or a constant of it.
    fn of_enumeration(&mut self, name: &str, is_type: bool) {
        let enumeration = |item: &Item| match item {
            Item::Enumeration(values, start) => Some((values.clone(), *start)),
            _ => None,
        };
        let Some((ty, (values, mut start))) = self.find(enumeration) else {
            return self.enumeration(name);
        };
        let mut text = ty.clone();
        match self.rng.below(3) {
            0 => {
                let (letter, number) = values[self.rng.below(4)].clone();
                text += &format!(" := {ty}#{letter}");
                start = Some(number);
            }
            // Another constant of exactly this type.
            1 if !is_type => {
                let same = |item: &Item| match item {
                    Item::Value(of, value) if *of == ty => Some(*value),
                    _ => None,
                };
                if let Some((constant, value)) = self.find(same) {
                    text += &format!(" := {constant}");
                    start = Some(value);
                }
            }
            _ => {}
        }
        match is_type {
            true => self.ty(name, Item::Enumeration(values, start), &text),
            false => {
                // Without a start value anywhere, the constant needs one (R-3.2.1).
                let value = start.unwrap_or_else(|| {
                    text += &format!(" := {ty}#A");
                    values[0].1
                });
                self.constant(name, Item::Value(ty, value), &text);
            }
        }
    }

    fn array(&mut self, name: &str) {
        let ((a, x), (b, y)) = (self.atom(), self.atom());
        let ((low, x), (high, y)) = match x <= y {
            true => ((a, x), (b, y)),
            false => ((b, y), (a, x)),
        };
        let mut text = format!("ARRAY[{low}..{high}] OF INT");
        let mut values = vec![0; (y - x + 1) as usize];
        let is_type = self.chance(60);
        if !is_type || self.chance(60) {
            let (list, found) = self.list(values.len());
            text += &format!(" := {list}");
            values = found;
        }
        match is_type {
            true => self.ty(name, Item::Array(x, values), &text),
            false => self.constant(name, Item::Row(x, values), &text),
        }
    }

    fn text(&mut self, name: &str) {
        let (length, n) = self.integer();
        let (chars, count) = (&LETTERS[..self.rng.below(15)], n as usize);
        let kept = chars[..chars.len().min(count)].to_string();
        let text = format!("STRING[{length}] := '{chars}'");
        match self.chance(50) {
            true => self.ty(name, Item::TextType(count, kept), &text),
            false => self.constant(name, Item::Text(kept), &text),
        }
    }

    fn item(&mut self, name: &str) {
        match self.rng.below(10) {
            0..=2 => {
                let (text, value) = self.integer();
                self.constant(name, Item::Int(value), &format!("INT := {text}"));
                self.all.last_mut().expect("it").value = Some(text);
            }
            3 => {
                let (text, value) = self.integer();
                self.ty(name, Item::IntType(value), &format!("INT := {text}"));
            }
            4 => self.enumeration(name),
            5 => self.of_enumeration(name, true),
            6 => self.of_enumeration(name, false),
            7 | 8 => self.array(name),
            _ => self.text(name),
        }
        // A constant with the start value of its type.
        let start = |item: &Item| match item {
            Item::IntType(value) => Some(*value),
            _ => None,
        };
        if self.chance(15) {
            if let Some((ty, value)) = self.find(start) {
                self.constant(&format!("{name}s"), Item::Int(value), &ty);
            }
        }
    }

    /// A variable of the PROGRAM that must have this value in the end.
    fn result(&mut self, value: i64) -> String {
        let name = format!("r{}", self.expected.len());
        self.variables += &format!("{name} : INT := -99;\n");
        self.expected.insert(name.clone(), value);
        name
    }

    fn variable(&mut self, ty: &str) -> String {
        let name = format!("v{}", self.variables.len());
        self.variables += &format!("{name} : {ty};\n");
        name
    }

    /// Statements that use an item in every way that there is.
    fn uses(&mut self, i: usize) {
        let name = self.all[i].name.clone();
        let mut text = String::new();
        match self.all[i].item.clone() {
            Item::Int(value) => {
                let (r, s, t) = (self.result(value), self.result(value * 2), self.result(1));
                // Twice in the types of variables, and in an expression.
                let a = self.variable(&format!("ARRAY[1..{name}, {name}..{name}] OF INT"));
                let b = self.variable(&format!("STRING[{name}]"));
                text = format!(
                    "{r} := {name}; {a}[{name}, {name}] := {name} * 2; {s} := {a}[{r}, {r}];
                    {b} := '{LETTERS}'; IF LEN({b}) = {name} THEN {t} := 1; END_IF;"
                );
            }
            Item::IntType(value) => {
                let (r, v) = (self.result(value), self.variable(&name));
                text = format!("{r} := {v};");
            }
            Item::Enumeration(values, start) => {
                let is_first = start.is_none_or(|start| start == values[0].1);
                let (r, v) = (self.result(i64::from(is_first)), self.variable(&name));
                text = format!("IF {v} = {name}#A THEN {r} := 1; ELSE {r} := 0; END_IF; ");
                // Another name of an enumeration has no conversion of its own.
                if self.all[i].text.contains("(A") {
                    for (letter, number) in values {
                        let r = self.result(number);
                        write!(text, "{r} := {name}_TO_INT({name}#{letter}); ").expect("text");
                    }
                }
            }
            Item::Value(ty, _) => {
                let (r, s) = (self.result(1), self.result(2));
                let (v, w) = (
                    self.variable(&ty),
                    self.variable(&format!("{ty} := {name}")),
                );
                text = format!(
                    "{v} := {name}; IF {v} = {w} THEN {r} := 1; END_IF;
                    CASE {v} OF {name}: {s} := 2; ELSE {s} := 3; END_CASE;"
                );
            }
            Item::Array(low, values) | Item::Row(low, values) => {
                let is_type = self.all[i].is_type;
                let v = if is_type {
                    self.variable(&name)
                } else {
                    name.clone()
                };
                for (n, value) in values.iter().enumerate().take(4) {
                    let (r, k) = (self.result(*value), self.variable("INT"));
                    write!(text, "{k} := {}; {r} := {v}[{k}]; ", low + n as i64).expect("text");
                }
            }
            Item::TextType(max, kept) => {
                let (r, s) = (self.result(kept.len() as i64), self.result(max as i64));
                let v = self.variable(&name);
                text = format!("{r} := LEN({v}); {v} := '{LETTERS}'; {s} := LEN({v});");
            }
            Item::Text(kept) => {
                let r = self.result(1);
                text = format!("IF {name} = '{kept}' THEN {r} := 1; END_IF;");
            }
        }
        self.statements.push(text);
    }

    fn shuffled(&mut self, parts: &mut [String]) {
        for i in (1..parts.len()).rev() {
            parts.swap(i, self.rng.below(i + 1));
        }
    }

    /// All parts in a random order, in one to three files.
    fn files(&mut self) -> Vec<SourceFile> {
        let mut parts: Vec<_> = self.all.iter().map(|d| d.text.clone()).collect();
        parts.push(format!(
            "PROGRAM Main VAR\n{} END_VAR\n{}\nEND_PROGRAM",
            self.variables,
            self.statements.join("\n")
        ));
        self.shuffled(&mut parts);
        let mut texts = vec![String::new(); 1 + self.rng.below(3)];
        for part in parts {
            let at = self.rng.below(texts.len());
            texts[at] += &(part + "\n");
        }
        let paths = ["src/b.st", "src/a.st", "src/c.st"];
        let files = paths.iter().zip(texts);
        files
            .map(|(path, text)| SourceFile {
                path: path.to_string(),
                text: text.into_bytes(),
            })
            .collect()
    }

    /// Whether `from` needs `to`, directly or through others.
    fn reaches(&self, from: usize, to: usize) -> bool {
        from == to
            || self.all[from]
                .needs
                .iter()
                .any(|next| self.reaches(*next, to))
    }

    /// Puts a mistake in the value of one constant. Gives the error that it must have.
    fn mistake(&mut self) -> Option<&'static str> {
        let constants: Vec<_> = (0..self.all.len())
            .filter(|i| self.all[*i].value.is_some())
            .collect();
        if constants.is_empty() {
            return None;
        }
        let at = constants[self.rng.below(constants.len())];
        let (value, code) = match self.rng.below(9) {
            0 => ("INT#32767 + INT#1".to_string(), "E0404"),
            1 => ("40000".to_string(), "E0404"),
            2 => ("Nowhere".to_string(), "E0301"),
            3 => ("'a'".to_string(), "E0401"),
            4 => ("changes + 1".to_string(), "E0403"),
            5 => ("5 / (INT#2 - 2)".to_string(), "E0410"),
            _ => {
                // A circle through whatever needs this one.
                let users: Vec<_> = (0..self.all.len())
                    .filter(|i| self.reaches(*i, at))
                    .collect();
                let user = users[self.rng.below(users.len())];
                let name = &self.all[user].name;
                let value = match &self.all[user].item {
                    Item::Int(_) => name.clone(),
                    // What isn't an integer has an error of its own when it isn't in the circle.
                    _ => return None,
                };
                (value, "E0308")
            }
        };
        let name = &self.all[at].name;
        self.all[at].text = format!("VAR_GLOBAL CONSTANT {name} : INT := {value}; END_VAR");
        Some(code)
    }
}

fn shown(files: &[SourceFile]) -> String {
    let texts = files.iter().map(|f| String::from_utf8_lossy(&f.text));
    texts.collect::<Vec<_>>().join("--- another file\n")
}

/// The errors, without the warnings.
fn errors(files: &[SourceFile]) -> (Option<Artifact>, Vec<String>) {
    let output = compile(files, &Limits::default());
    let errors = output.diagnostics.iter();
    let errors = errors.filter(|d| d.severity() == Severity::Error);
    let errors = errors.map(|d| format!("{} {}:{} {}", d.code, d.file, d.line, d.message));
    (output.artifact, errors.collect())
}

#[test]
fn constants_and_types_have_the_value_that_they_must_have() {
    let count = super::number("PROGRAMS").unwrap_or(4_000);
    let (mut results, mut mistakes) = (0, BTreeMap::new());
    for seed in 1..=count {
        let mut rng = Rng(seed);
        let mut gen = Gen {
            rng: &mut rng,
            all: Vec::new(),
            statements: Vec::new(),
            variables: String::new(),
            expected: BTreeMap::new(),
        };
        for i in 0..3 + gen.rng.below(12) {
            gen.item(&format!("c{i}"));
        }
        for i in 0..gen.all.len() {
            gen.uses(i);
        }
        gen.all.push(Declared {
            name: "changes".to_string(),
            item: Item::Text(String::new()),
            text: "VAR_GLOBAL changes : INT; END_VAR".to_string(),
            value: None,
            needs: Vec::new(),
            is_type: false,
        });

        let files = gen.files();
        let (artifact, found) = errors(&files);
        let Some(artifact) = artifact else {
            panic!("SEED {seed}: {}\n{}", found.join("\n"), shown(&files));
        };
        let mut machine = Machine::new(artifact.program.clone());
        let result = machine.scan(SCAN_NS, &mut IoBytes::default());
        assert_eq!(result, Ok(()), "SEED {seed}\n{}", shown(&files));
        for (name, expected) in &gen.expected {
            let leaf = artifact
                .symbols
                .find(&format!("Main.{name}"))
                .expect("a path");
            let value = artifact.symbols.read(&leaf, machine.data());
            let is_right = value == Some(Value::Int(*expected));
            assert!(
                is_right,
                "SEED {seed}: {name} is {value:?}, not {expected}\n{}",
                shown(&files)
            );
            results += 1;
        }

        // The same program with one mistake has that error, once, and no other one.
        let Some(code) = gen.mistake() else {
            continue;
        };
        *mistakes.entry(code).or_insert(0) += 1;
        for _ in 0..3 {
            let files = gen.files();
            let (_, found) = errors(&files);
            let is_right = match code {
                // Several circles can go through the same constant.
                "E0308" => !found.is_empty() && found.iter().all(|e| e.starts_with(code)),
                _ => found.len() == 1 && found[0].starts_with(code),
            };
            assert!(
                is_right,
                "SEED {seed}, {code}: {}\n{}",
                found.join("\n"),
                shown(&files)
            );
        }
    }
    println!("{results} values, {mistakes:?}");
    assert!(results > 10 * count && mistakes.len() == 6);
}
