//! Syntax trees to checked program: names, types, constants and calls.
//!
//! The order is that of the design: names, types, variables, start values, statements, and then
//! which POU calls which. Types and constants are worked out when something first needs them,
//! because they may stand in any order and need each other.
//!
//! After an error the result is a [`Reported`], or something that holds one. Everything that
//! meets it stays silent, so one mistake gives one error. "Not worked out yet" is another thing,
//! see [`Lazy`].

mod alarms;
mod calls;
mod constants;
mod declarations;
mod expressions;
mod graph;
mod places;
mod statements;
mod tasks;

use std::collections::{HashMap, HashSet};

use plc_vm::memory::{MAX_CALLS, MAX_TYPE_DEPTH};

use alarms::ALARM_CLASS_INDEX;

use super::ast::{self, Node, PouKind, SectionKind};
use super::codes;
use super::diag::{severity, Severity};
use super::literal::Value;
use super::names::{similar, NoCase};
use super::reported::{Outcome, Reported, Reports};
use super::source::{FileId, Problem, Span};
use super::tree::{self, Checked, Class, PouId};
use super::types::{Start, TypeId, TypeTable};
use super::{Parsed, Sources, TaskSpec};

/// Checks a whole project without tasks (expects one PROGRAM).
pub fn check(sources: &Sources<'_>, parsed: &[Parsed]) -> (Checked, Vec<Problem>) {
    check_with_tasks(sources, parsed, &[])
}

/// Checks a whole project with the configured `[[tasks]]`.
pub fn check_with_tasks(
    sources: &Sources<'_>,
    parsed: &[Parsed],
    tasks: &[TaskSpec],
) -> (Checked, Vec<Problem>) {
    let mut checker = Checker::new(sources);
    checker.declare(parsed);
    checker.declare_variables();
    checker.start_values();
    checker.statements();
    checker.call_order(parsed, tasks);
    checker.finish(tasks)
}

/// What a name of the project is.
#[derive(Copy, Clone)]
enum Item {
    Pou(usize),
    Type(usize),
    Global(usize),
    /// It has an error, such as two declarations. The place is that of the first one.
    Wrong(Reported, FileId, Span),
}

/// What a name in a POU is, before the names of the project.
#[derive(Copy, Clone)]
enum Local {
    Variable(usize),
    /// `VAR_EXTERNAL`: the global variable.
    External(Outcome<usize>),
    /// It is declared twice. The place is that of the first one.
    Wrong(Reported, Span),
}

/// A variable of the project or of a POU.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
enum VarRef {
    Global(usize),
    Local(usize, usize),
}

/// Something that is worked out when it is first needed.
#[derive(Copy, Clone)]
enum Lazy<T> {
    NotYet,
    /// Being worked out now. Needing it again is a circle.
    Busy,
    Done(T),
}

struct TypeInfo<'a> {
    file: FileId,
    declaration: &'a ast::TypeDecl,
    ty: Lazy<TypeId>,
    /// Most types and constants that need each other in a row, with this one.
    depth: usize,
    /// The start value of an alias.
    start: Lazy<Outcome<Start>>,
}

/// The value of a constant.
#[derive(Clone)]
enum Constant {
    Single(Value),
    /// A structure or array. Its value is the start value of the variable.
    Whole,
}

struct VarInfo<'a> {
    file: FileId,
    name: &'a ast::Name,
    declaration: Option<&'a ast::Declaration>,
    ty: Lazy<TypeId>,
    /// Most constants and types in a row that the type needs.
    type_depth: usize,
    class: Class,
    retain: bool,
    start: Start,
    alarm: Option<tree::Alarm>,
    /// The value of a constant.
    value: Lazy<Outcome<Constant>>,
    /// Most constants and types that need each other in a row, with this constant.
    depth: usize,
    /// The POUs that call this instance or pass it on.
    used_in: Vec<usize>,
}

struct PouInfo<'a> {
    file: FileId,
    ast: &'a ast::Pou,
    block: Option<TypeId>,
    names: HashMap<NoCase<'a>, Local>,
    variables: Vec<VarInfo<'a>>,
    /// Positions of the `VAR_IN_OUT`, and of these and the inputs.
    in_outs: Vec<usize>,
    inputs: Vec<usize>,
    /// A parameter is declared twice, so nobody knows how many there are.
    wrong_parameters: Option<Reported>,
    /// The POUs it calls, with the place of the first call of each.
    calls: Vec<(usize, Span)>,
    body: Vec<tree::Statement>,
}

struct Checker<'a, 's> {
    sources: &'s Sources<'s>,
    problems: Reports,
    types: TypeTable,
    /// How the members of each structure are declared.
    member_types: HashMap<TypeId, Vec<&'a Node<ast::TypeExpr>>>,
    names: HashMap<NoCase<'a>, Item>,
    type_infos: Vec<TypeInfo<'a>>,
    globals: Vec<VarInfo<'a>>,
    pous: Vec<PouInfo<'a>>,

    // Where the checker is
    file: FileId,
    pou: Option<usize>,
    /// Only constants are allowed here.
    in_constant: bool,
    /// Types and constants that are being worked out inside each other.
    depth: usize,
    /// The highest depth of the types and constants that the current one has met.
    met: usize,
    /// Variables of the FOR statements around this place.
    loop_variables: Vec<usize>,
    loops: usize,

    /// Which POU calls which, to have each pair once.
    called: HashSet<(usize, usize)>,
    /// Names without a declaration that have an error already, by POU.
    undeclared: HashMap<(Option<usize>, NoCase<'a>), Reported>,
    /// The type that the value at this place gets, when that is known.
    wanted: Option<TypeId>,
    /// The result of `call_order`.
    order: Vec<PouId>,
    /// "Did you mean" is a search over all names, so not for each of a thousand errors.
    suggestions: usize,
}

const MAX_SUGGESTIONS: usize = 200;

impl<'a, 's> Checker<'a, 's> {
    fn new(sources: &'s Sources<'s>) -> Self {
        Self {
            sources,
            problems: Reports::default(),
            types: TypeTable::default(),
            member_types: HashMap::new(),
            names: HashMap::new(),
            type_infos: Vec::new(),
            globals: Vec::new(),
            pous: Vec::new(),
            file: FileId(0),
            pou: None,
            in_constant: false,
            depth: 0,
            met: 0,
            loop_variables: Vec::new(),
            loops: 0,
            called: HashSet::new(),
            undeclared: HashMap::new(),
            wanted: None,
            order: Vec::new(),
            suggestions: MAX_SUGGESTIONS,
        }
    }

    // Reporting

    fn problem(&self, code: &'static str, span: Span, message: String) -> Problem {
        Problem {
            code,
            file: self.file,
            span,
            message,
            help: None,
        }
    }

    fn report(&mut self, code: &'static str, span: Span, message: impl Into<String>) -> Reported {
        let problem = self.problem(code, span, message.into());
        self.problems.error(problem)
    }

    fn warn(&mut self, code: &'static str, span: Span, message: String) {
        let problem = self.problem(code, span, message);
        self.problems.warning(problem);
    }

    /// Something that can't happen. When it does, the user must know that this part of the
    /// program is missing.
    fn bug(&mut self, span: Span, why: &str) -> Reported {
        self.report(
            codes::INTERNAL,
            span,
            format!("a bug in the compiler: {why}"),
        )
    }

    /// Adds what to do to the last problem.
    fn help(&mut self, help: impl Into<String>) {
        self.problems.help(help);
    }

    /// `src/a.st:12`, for a message about another place.
    fn place_text(&self, file: FileId, span: Span) -> String {
        let (path, line) = self.sources.place(file, span.start);
        if file == self.file {
            format!("line {line}")
        } else {
            format!("{path}:{line}")
        }
    }

    // Names

    fn variable(&self, var: VarRef) -> &VarInfo<'a> {
        match var {
            VarRef::Global(i) => &self.globals[i],
            VarRef::Local(pou, i) => &self.pous[pou].variables[i],
        }
    }

    fn variable_mut(&mut self, var: VarRef) -> &mut VarInfo<'a> {
        match var {
            VarRef::Global(i) => &mut self.globals[i],
            VarRef::Local(pou, i) => &mut self.pous[pou].variables[i],
        }
    }

    /// What the project has with this name.
    fn item(&self, name: &str) -> Outcome<Option<Item>> {
        match self.names.get(&NoCase(name)) {
            Some(Item::Wrong(reported, ..)) => Err(*reported),
            item => Ok(item.copied()),
        }
    }

    /// The local variable with this name, or else the global one. An error when it is a wrong
    /// `VAR_EXTERNAL`.
    fn find_variable(&self, name: &str) -> Outcome<Option<VarRef>> {
        if let Some(pou) = self.pou {
            match self.pous[pou].names.get(&NoCase(name)) {
                Some(Local::Variable(i)) => return Ok(Some(VarRef::Local(pou, *i))),
                Some(Local::External(global)) => return Ok(Some(VarRef::Global((*global)?))),
                Some(Local::Wrong(reported, _)) => return Err(*reported),
                None => {}
            }
        }
        Ok(match self.item(name)? {
            Some(Item::Global(i)) => Some(VarRef::Global(i)),
            _ => None,
        })
    }

    /// A name like this one, among the variables that can be used here and what `more` gives.
    fn suggestion(&mut self, wrong: &str, more: &[&str]) -> Option<String> {
        self.suggestions = self.suggestions.checked_sub(1)?;
        let locals = self
            .pou
            .into_iter()
            .flat_map(|pou| self.pous[pou].names.keys());
        let globals = self.names.iter().filter_map(|(name, item)| match item {
            Item::Global(_) => Some(name),
            _ => None,
        });
        let mut names: Vec<&str> = locals
            .chain(globals)
            .map(|name| name.0)
            .chain(more.iter().copied())
            .collect();
        // The order of a `HashMap` differs from run to run.
        names.sort_unstable();
        similar(wrong, names.into_iter()).map(str::to_string)
    }

    /// Runs `inner` at another place of the project.
    fn elsewhere<T>(
        &mut self,
        file: FileId,
        pou: Option<usize>,
        inner: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let before = (self.file, self.pou);
        (self.file, self.pou) = (file, pou);
        let result = inner(self);
        (self.file, self.pou) = before;
        result
    }

    /// Checks a value that `ty` is known for. It only makes the help of an error better.
    fn wanting<T>(&mut self, ty: TypeId, inner: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.wanted.replace(ty);
        let result = inner(self);
        self.wanted = before;
        result
    }

    /// Works out a type or constant that others need. Gives its depth too: how many of them need
    /// each other in a row. That is counted from below, so it doesn't depend on the order in
    /// the files.
    fn deeper<T>(
        &mut self,
        place: Span,
        inner: impl FnOnce(&mut Self) -> Outcome<T>,
    ) -> (Outcome<T>, usize) {
        self.depth += 1;
        let before = std::mem::take(&mut self.met);
        let mut result = inner(self);
        if self.met >= MAX_TYPE_DEPTH {
            result = Err(self.too_deep(place));
            // Whatever needs this one starts to count again, or it has the same error.
            self.met = 0;
        }
        self.depth -= 1;
        let depth = self.met + 1;
        self.met = before.max(depth);
        (result, depth)
    }

    fn too_deep(&mut self, span: Span) -> Reported {
        let message = format!(
            "more than {MAX_TYPE_DEPTH} types inside each other, or constants that need each other"
        );
        self.report(codes::NESTED_TOO_DEEP, span, message)
    }

    // The end

    /// Which POU calls which: recursion, depth and order.
    fn call_order(&mut self, parsed: &[Parsed], tasks: &[TaskSpec]) {
        let programs: Vec<usize> = (0..self.pous.len())
            .filter(|i| self.pous[*i].ast.kind == PouKind::Program)
            .collect();
        if programs.is_empty() && parsed.iter().all(|file| file.problems.is_empty()) {
            self.file = FileId(0);
            let message = "the project has no PROGRAM";
            self.report(codes::NOT_ONE_PROGRAM, Span::default(), message);
            self.help("one file under src needs PROGRAM Main ... END_PROGRAM");
        }
        if tasks.is_empty() {
            for extra in programs.iter().skip(1) {
                let (first, extra) = (&self.pous[programs[0]], &self.pous[*extra]);
                self.file = extra.file;
                let place = self.place_text(first.file, first.ast.name.span);
                let message = format!(
                    "there is already a PROGRAM: '{}' on {place}. Make this a FUNCTION_BLOCK or \
                     put each PROGRAM in [[tasks]] in machine.toml",
                    first.ast.name.text
                );
                self.report(codes::NOT_ONE_PROGRAM, extra.ast.name.span, message);
            }
        } else {
            for extra in programs.iter().skip(plc_vm::memory::MAX_PROGRAMS) {
                let extra = &self.pous[*extra];
                self.file = extra.file;
                let message = format!(
                    "PROGRAM '{}' is one too many; a project has at most {} PROGRAMs",
                    extra.ast.name.text,
                    plc_vm::memory::MAX_PROGRAMS
                );
                self.report(codes::NOT_ONE_PROGRAM, extra.ast.name.span, message);
            }
            let mut in_tasks: HashSet<String> = HashSet::new();
            let prog_names: HashSet<String> = programs
                .iter()
                .map(|&i| self.pous[i].ast.name.text.to_ascii_lowercase())
                .collect();
            for task in tasks {
                for name in &task.programs {
                    let key = name.to_ascii_lowercase();
                    if !prog_names.contains(&key) {
                        self.file = FileId(0);
                        let message = format!(
                            "task '{}' names PROGRAM '{name}', which is not in the sources",
                            task.name
                        );
                        self.report(codes::NOT_ONE_PROGRAM, Span::default(), message);
                    } else if !in_tasks.insert(key) {
                        self.file = FileId(0);
                        let message = format!("PROGRAM '{name}' stands in the tasks twice");
                        self.report(codes::NOT_ONE_PROGRAM, Span::default(), message);
                    }
                }
            }
            for &prog in &programs {
                let p = &self.pous[prog];
                if !in_tasks.contains(&p.ast.name.text.to_ascii_lowercase()) {
                    self.file = p.file;
                    let message = format!(
                        "PROGRAM '{}' stands in no task, so it would never run",
                        p.ast.name.text
                    );
                    self.report(codes::NOT_ONE_PROGRAM, p.ast.name.span, message);
                }
            }
        }

        let edges: Vec<Vec<usize>> = self
            .pous
            .iter()
            .map(|pou| pou.calls.iter().map(|(callee, _)| *callee).collect())
            .collect();
        let components = graph::components(&edges);
        let mut depth = vec![1; self.pous.len()];
        let mut too_deep = false;
        for &pou in &components.order {
            self.file = self.pous[pou].file;
            for (callee, span) in self.pous[pou].calls.clone() {
                let name = self.pous[callee].ast.name.text.clone();
                if components.of[callee] == components.of[pou] {
                    let message = if callee == pou {
                        format!("'{name}' calls itself")
                    } else {
                        let caller = &self.pous[pou].ast.name.text;
                        format!("'{name}' calls '{caller}' again, directly or through others")
                    };
                    self.report(codes::RECURSION, span, message);
                    self.help("a loop can do this work: FOR or WHILE");
                    continue;
                }
                let below = depth[callee] + 1;
                if below > MAX_CALLS && !std::mem::replace(&mut too_deep, true) {
                    let message =
                        format!("this is a row of more than {MAX_CALLS} POUs that call each other");
                    self.report(codes::CALLS_TOO_DEEP, span, message);
                }
                depth[pou] = depth[pou].max(below);
            }
        }
        let is_program = |i: &usize| self.pous[*i].ast.kind == PouKind::Program;
        let (last, first): (Vec<usize>, Vec<usize>) =
            components.order.iter().partition(|i| is_program(i));
        self.order = first
            .into_iter()
            .chain(last)
            .map(|i| PouId(i as u32))
            .collect();
    }

    fn finish(mut self, tasks: &[TaskSpec]) -> (Checked, Vec<Problem>) {
        let has_errors = self
            .problems
            .iter()
            .any(|p| severity(p.code) == Severity::Error);
        if !has_errors {
            self.unused_instances();
        }
        self.check_types();
        let variables = |infos: Vec<VarInfo<'_>>| -> Vec<tree::Variable> {
            infos
                .into_iter()
                .map(|info| tree::Variable {
                    name: info.name.text.to_string(),
                    ty: match info.ty {
                        Lazy::Done(ty) => ty,
                        // `check_types` has reported it.
                        Lazy::NotYet | Lazy::Busy => TypeId::BOOL,
                    },
                    class: info.class,
                    retain: info.retain,
                    start: info.start,
                    alarm: info.alarm,
                    at: info
                        .declaration
                        .and_then(|d| d.at.as_ref())
                        // A wrong address has its error.
                        .and_then(|at| at.value.ok()),
                    file: info.file,
                    span: info.name.span,
                })
                .collect()
        };
        let pous = self.pous.into_iter().map(|pou| tree::Pou {
            kind: pou.ast.kind,
            name: pou.ast.name.text.to_string(),
            file: pou.file,
            span: pou.ast.name.span,
            block: pou.block,
            variables: variables(pou.variables),
            calls: pou.calls.iter().map(|(i, _)| PouId(*i as u32)).collect(),
            body: pou.body,
        });
        let checked = Checked {
            pous: pous.collect(),
            globals: variables(self.globals),
            types: self.types,
            order: self.order,
        };
        let mut problems = self.problems.into_vec();
        if !has_errors && tasks.len() > 1 {
            problems.extend(tasks::check_tasks(&checked, tasks));
        }
        (checked, problems)
    }

    /// Every variable has been looked at, also when something is wrong.
    fn check_types(&mut self) {
        let locals = self.pous.iter().flat_map(|pou| &pou.variables);
        let all = self.globals.iter().chain(locals);
        let is_open = |v: &&VarInfo| !matches!(v.ty, Lazy::Done(_));
        let open: Vec<_> = all.filter(is_open).map(|v| (v.file, v.name.span)).collect();
        for (file, span) in open {
            self.file = file;
            self.bug(span, "this variable has no type");
        }
    }

    /// The POUs that the PROGRAM calls, directly or through others, and itself (R-12.1.8).
    fn running_pous(&self) -> Vec<bool> {
        let mut runs = vec![false; self.pous.len()];
        let is_program = |i: &usize| self.pous[*i].ast.kind == PouKind::Program;
        let mut open: Vec<usize> = (0..self.pous.len()).filter(is_program).collect();
        while let Some(pou) = open.pop() {
            if !std::mem::replace(&mut runs[pou], true) {
                open.extend(self.pous[pou].calls.iter().map(|(callee, _)| *callee));
            }
        }
        runs
    }

    /// Instances that nothing calls (R-8.4.9). Only without errors: a call may be in a
    /// statement that could not be read.
    fn unused_instances(&mut self) {
        let runs = self.running_pous();
        // Only its own POU can call a local one, so it counts whether that runs or not.
        let locals = self.pous.iter().flat_map(|pou| &pou.variables);
        let locals = locals.filter(|v| v.used_in.is_empty());
        let globals = self.globals.iter();
        let globals = globals.filter(|v| !v.used_in.iter().any(|pou| runs[*pou]));
        let unused: Vec<_> = globals
            .chain(locals)
            .filter(|v| {
                let is_instance = matches!(v.ty, Lazy::Done(ty) if self.types.has_block(ty));
                v.class == Class::Var && is_instance
            })
            .map(|v| (v.file, v.name.span, v.name.text.clone(), v.alarm.is_some()))
            .collect();
        for (file, span, name, is_alarm) in unused {
            self.file = file;
            let message = match is_alarm {
                true => format!("the alarm '{name}' is never called, so it can never come"),
                false => format!("'{name}' is never called, so it does nothing"),
            };
            self.warn(codes::NEVER_CALLED, span, message);
        }
    }
}
