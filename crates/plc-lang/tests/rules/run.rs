//! Compiles a text, runs it, and reads variables by their path.

use plc_lang::{compile, listing, Limits, SourceFile};
use plc_vm::{plan, Artifact, Filter, IoBytes, Machine, Value, VmFault};

use crate::support::{main_with, source, typed_with};

/// One millisecond.
pub const MS: i64 = 1_000_000;

/// A PLC with a scan time of 10 ms.
pub struct Plc {
    pub artifact: Artifact,
    machine: Machine,
    pub io: IoBytes,
}

/// The program, as it comes out of its file. Everything that `compile` accepts must pass all
/// checks, so an error E0901 shows the instructions.
pub fn compiled(files: &[SourceFile]) -> Artifact {
    let output = compile(files, &Limits::default());
    let errors: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|d| !matches!(d.code, "W0102" | "W0103"))
        .collect();
    let Some(artifact) = output.artifact.filter(|_| errors.is_empty()) else {
        let text = listing(files, &Limits::default()).unwrap_or_default();
        panic!(
            "{}\n{errors:#?}\n{text}",
            String::from_utf8_lossy(&files[0].text)
        );
    };
    let read = Artifact::decode(&artifact.encode()).expect("the file");
    assert_eq!(
        (&read.symbols, &read.lines, &read.alarms),
        (&artifact.symbols, &artifact.lines, &artifact.alarms)
    );
    read
}

impl Plc {
    pub fn new(text: &str) -> Self {
        Self::of(&[source("src/a.st", text)])
    }

    pub fn of(files: &[SourceFile]) -> Self {
        let artifact = compiled(files);
        Self {
            machine: Machine::new(artifact.program.clone()),
            artifact,
            io: IoBytes::default(),
        }
    }

    /// A PROGRAM `Main` with these variables and statements, which start on line 5.
    pub fn main(variables: &str, statements: &str) -> Self {
        Self::new(&main_with(variables, statements))
    }

    /// The same with other parts in front of it, on lines of their own.
    pub fn with(parts: &str, variables: &str, statements: &str) -> Self {
        Self::new(&format!("{parts}\n{}", main_with(variables, statements)))
    }

    /// Sets a variable, runs a scan, and gives the other ones, as in [`Plc::show_all`].
    pub fn step(&mut self, path: &str, value: Value, paths: &[&str]) -> String {
        self.set(path, value).scan();
        self.show_all(paths)
    }

    /// The new program with the values of this one.
    pub fn change_to(self, mut new: Self, only: Filter) -> Self {
        let (old, there) = (&self.artifact.symbols, &new.artifact.symbols);
        let (mut plan, _) = plan(old, there, only).expect("a plan");
        new.machine.take_over(&self.machine, &mut plan);
        new
    }

    pub fn try_scan(&mut self) -> Result<(), VmFault> {
        self.machine.scan(10 * MS as u64, &mut self.io)
    }

    pub fn scan(&mut self) -> &mut Self {
        if let Err(fault) = self.try_scan() {
            panic!("{}\n{}", self.message(fault), self.artifact.program);
        }
        self
    }

    fn message(&self, fault: VmFault) -> String {
        let Artifact {
            program,
            symbols,
            lines,
            ..
        } = &self.artifact;
        fault.message(program, symbols, lines)
    }

    /// The message of a scan that stops with an error.
    pub fn fault(&mut self) -> String {
        let fault = self.try_scan().expect_err("no error");
        self.message(fault)
    }

    pub fn get(&self, path: &str) -> Value {
        let symbols = &self.artifact.symbols;
        let leaf = symbols.find(path).unwrap_or_else(|| panic!("no {path}"));
        let value = symbols.read(&leaf, self.machine.data());
        value.unwrap_or_else(|| panic!("{path} is no single value"))
    }

    /// The value as in [`shown`].
    pub fn show(&self, path: &str) -> String {
        text_of(&self.get(path))
    }

    /// Several values, with a blank between them.
    pub fn show_all(&self, paths: &[&str]) -> String {
        let values: Vec<_> = paths.iter().map(|path| self.show(path)).collect();
        values.join(" ")
    }

    pub fn set(&mut self, path: &str, value: Value) -> &mut Self {
        let symbols = &self.artifact.symbols;
        let leaf = symbols.find(path).unwrap_or_else(|| panic!("no {path}"));
        let ty = symbols.get(leaf.ty).expect("a type");
        let bytes = value
            .to_bytes(ty)
            .unwrap_or_else(|| panic!("{path}: {value:?}"));
        let plc_vm::Place::Byte(at) = leaf.place else {
            panic!("{path} is a bit");
        };
        assert!(self.machine.write(at, &bytes), "{path}");
        self
    }
}

pub fn yes(value: bool) -> Value {
    Value::Bool(value)
}

/// A BOOL as in a program, a number as digits, a TIME in nanoseconds, a string in quotes.
pub fn text_of(value: &Value) -> String {
    match value {
        Value::Bool(value) => value.to_string().to_uppercase(),
        Value::Int(value) => value.to_string(),
        Value::Uint(value) => value.to_string(),
        Value::Real(value) => format!("{value:?}"),
        Value::Lreal(value) => format!("{value:?}"),
        Value::Time(value) => format!("{value}ns"),
        Value::Text(text) => format!(
            "'{}'",
            text.iter().map(|b| char::from(*b)).collect::<String>()
        ),
        Value::Enumeration(value) => format!("#{value}"),
        Value::Path(path) => path.clone().unwrap_or("NULL".to_string()),
    }
}

/// The value of each expression, in a PROGRAM with these variables, after these statements.
/// `parts` stand in front of it.
pub fn shown(parts: &str, variables: &str, statements: &str, expressions: &[&str]) -> Vec<String> {
    let mut declarations = variables.to_string();
    let mut body = format!("{statements}\n");
    for (i, expression) in expressions.iter().enumerate() {
        let ty = typed_with(parts, variables, expression).0;
        declarations += &format!(" result{i} : {ty};");
        body += &format!("result{i} := {expression};\n");
    }
    let mut plc = Plc::with(parts, &declarations, &body);
    plc.scan();
    (0..expressions.len())
        .map(|i| plc.show(&format!("Main.result{i}")))
        .collect()
}

/// Each expression has this value, as in [`shown`].
pub fn gives_after(parts: &str, variables: &str, statements: &str, table: &[(&str, &str)]) {
    let expressions: Vec<_> = table.iter().map(|(expression, _)| *expression).collect();
    let values = shown(parts, variables, statements, &expressions);
    let found: Vec<_> = expressions
        .into_iter()
        .zip(values.iter().map(String::as_str))
        .collect();
    assert_eq!(found, table, "after {statements}");
}

pub fn gives(variables: &str, table: &[(&str, &str)]) {
    gives_after("", variables, "", table);
}
