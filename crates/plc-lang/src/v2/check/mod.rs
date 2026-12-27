//! Syntax trees to checked program: names, types, constants and calls.
//!
//! The order is that of the design: names, types, variables, start values, statements, and then
//! which POU calls which. Types and constants are worked out when something first needs them,
//! because they may stand in any order and need each other.
//!
//! Something with an error gets [`TypeId::UNKNOWN`] or `None`. That is silent: everything that
//! meets it stays silent too, so one mistake gives one error.

mod calls;
mod constants;
mod declarations;
mod expressions;
mod graph;
mod places;
mod statements;

use std::collections::{HashMap, HashSet};

use plc_vm::v2::memory::MAX_CALLS;

use super::ast::{self, Node, PouKind, SectionKind};
use super::codes;
use super::diag::{severity, Severity};
use super::literal::Value;
use super::names::{similar, NoCase};
use super::source::{FileId, Problem, Span};
use super::tree::{self, Checked, Class, PouId};
use super::types::{Start, TypeId, TypeTable};
use super::{Parsed, Sources};

/// Checks a whole project. `sources` and `parsed` belong together.
pub fn check(sources: &Sources<'_>, parsed: &[Parsed]) -> (Checked, Vec<Problem>) {
    let mut checker = Checker::new(sources);
    checker.declare(parsed);
    checker.declare_variables();
    checker.start_values();
    checker.statements();
    checker.call_order(parsed);
    checker.finish()
}

/// What a name of the project is.
#[derive(Copy, Clone)]
enum Item {
    Pou(usize),
    Type(usize),
    Global(usize),
}

/// What a name in a POU is, before the names of the project.
#[derive(Copy, Clone)]
enum Local {
    Variable(usize),
    /// `VAR_EXTERNAL`: the global variable. `None` when there is none.
    External(Option<usize>),
}

/// A variable of the project or of a POU.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
enum VarRef {
    Global(usize),
    Local(usize, usize),
}

/// Something that is worked out when it is first needed.
#[derive(Clone)]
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
    /// Most named types inside each other, with this one.
    depth: usize,
    /// The start value of an alias.
    start: Lazy<Start>,
}

struct VarInfo<'a> {
    file: FileId,
    name: &'a ast::Name,
    declaration: Option<&'a ast::Declaration>,
    ty: TypeId,
    class: Class,
    retain: bool,
    start: Start,
    /// The value of a constant. `None` inside when it is a structure or array, or has an error.
    value: Lazy<Option<Value>>,
    /// Most constants inside each other, with this one.
    depth: usize,
    /// An instance that is called or passed on.
    used: bool,
}

struct PouInfo<'a> {
    file: FileId,
    ast: &'a ast::Pou,
    block: Option<TypeId>,
    result: TypeId,
    names: HashMap<NoCase<'a>, Local>,
    variables: Vec<VarInfo<'a>>,
    /// Positions of the `VAR_IN_OUT`.
    in_outs: Vec<usize>,
    /// The POUs it calls, with the place of the first call of each.
    calls: Vec<(usize, Span)>,
    body: Vec<tree::Statement>,
}

struct Checker<'a, 's> {
    sources: &'s Sources<'s>,
    problems: Vec<Problem>,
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
    type_depth: usize,
    constant_depth: usize,
    /// The highest depth of the types and constants that the current one has met.
    types_met: usize,
    constants_met: usize,
    /// Variables of the FOR statements around this place.
    loop_variables: Vec<usize>,
    loops: usize,

    /// Which POU calls which, to have each pair once.
    called: HashSet<(usize, usize)>,
    /// Names without a declaration that have an error already, by POU.
    undeclared: HashSet<(Option<usize>, NoCase<'a>)>,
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
            problems: Vec::new(),
            types: TypeTable::default(),
            member_types: HashMap::new(),
            names: HashMap::new(),
            type_infos: Vec::new(),
            globals: Vec::new(),
            pous: Vec::new(),
            file: FileId(0),
            pou: None,
            in_constant: false,
            type_depth: 0,
            constant_depth: 0,
            types_met: 0,
            constants_met: 0,
            loop_variables: Vec::new(),
            loops: 0,
            called: HashSet::new(),
            undeclared: HashSet::new(),
            order: Vec::new(),
            suggestions: MAX_SUGGESTIONS,
        }
    }

    // Reporting

    fn report(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.problems.push(Problem {
            code,
            file: self.file,
            span,
            message: message.into(),
            help: None,
        });
    }

    /// Adds what to do to the last problem.
    fn help(&mut self, help: impl Into<String>) {
        if let Some(problem) = self.problems.last_mut() {
            problem.help = Some(help.into());
        }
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

    /// The local variable with this name, or else the global one. `Err` when it is a
    /// `VAR_EXTERNAL` with an error.
    fn find_variable(&self, name: &str) -> Result<Option<VarRef>, ()> {
        if let Some(pou) = self.pou {
            match self.pous[pou].names.get(&NoCase(name)) {
                Some(Local::Variable(i)) => return Ok(Some(VarRef::Local(pou, *i))),
                Some(Local::External(Some(i))) => return Ok(Some(VarRef::Global(*i))),
                Some(Local::External(None)) => return Err(()),
                None => {}
            }
        }
        Ok(match self.names.get(&NoCase(name)) {
            Some(Item::Global(i)) => Some(VarRef::Global(*i)),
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

    // The end

    /// Which POU calls which: recursion, depth and order.
    fn call_order(&mut self, parsed: &[Parsed]) {
        let programs: Vec<usize> = (0..self.pous.len())
            .filter(|i| self.pous[*i].ast.kind == PouKind::Program)
            .collect();
        if programs.is_empty() && parsed.iter().all(|file| file.problems.is_empty()) {
            self.file = FileId(0);
            let message = "the project has no PROGRAM";
            self.report(codes::NOT_ONE_PROGRAM, Span::default(), message);
            self.help("one file under src needs PROGRAM Main ... END_PROGRAM");
        }
        for extra in programs.iter().skip(1) {
            let (first, extra) = (&self.pous[programs[0]], &self.pous[*extra]);
            self.file = extra.file;
            let place = self.place_text(first.file, first.ast.name.span);
            let message = format!(
                "there is already a PROGRAM: '{}' on {place}. Make this a FUNCTION_BLOCK and call \
                 it from there",
                first.ast.name.text
            );
            self.report(codes::NOT_ONE_PROGRAM, extra.ast.name.span, message);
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

    fn finish(mut self) -> (Checked, Vec<Problem>) {
        let has_errors = self
            .problems
            .iter()
            .any(|p| severity(p.code) == Severity::Error);
        if !has_errors {
            self.unused_instances();
        }
        let variables = |infos: Vec<VarInfo<'_>>| -> Vec<tree::Variable> {
            infos
                .into_iter()
                .map(|info| tree::Variable {
                    name: info.name.text.to_string(),
                    ty: info.ty,
                    class: info.class,
                    retain: info.retain,
                    start: info.start,
                    at: info
                        .declaration
                        .and_then(|d| d.at.as_ref())
                        .and_then(|at| at.value),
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
        (checked, self.problems)
    }

    /// Instances that nothing calls (R-8.4.9). Only without errors: a call may be in a
    /// statement that could not be read.
    fn unused_instances(&mut self) {
        let locals = self.pous.iter().flat_map(|pou| &pou.variables);
        let unused: Vec<_> = self
            .globals
            .iter()
            .chain(locals)
            .filter(|v| !v.used && v.class == Class::Var && self.types.has_block(v.ty))
            .map(|v| (v.file, v.name.span, v.name.text.clone()))
            .collect();
        for (file, span, name) in unused {
            self.file = file;
            let message = format!("'{name}' is never called, so it does nothing");
            self.report(codes::NEVER_CALLED, span, message);
        }
    }
}
