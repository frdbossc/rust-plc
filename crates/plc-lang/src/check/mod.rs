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
pub(super) mod graph;
mod oop;
mod places;
mod statements;
pub(super) mod tasks;

use std::collections::{HashMap, HashSet};

use plc_vm::memory::MAX_TYPE_DEPTH;

use alarms::ALARM_CLASS_INDEX;
use oop::{BlockMembers, CallSite, PouSource};

use super::ast::{self, Node, PouKind, SectionKind};
use super::codes;
use super::diag::{severity, Severity};
use super::literal::Value;
use super::names::{similar, NoCase};
use super::reported::{Outcome, Reported, Reports};
use super::source::{FileId, Problem, Span};
use super::tree::{self, Checked, Class, FamilyId, FamilyInfo, PouId, PouRole};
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
    checker.resolve_extends();
    checker.declare_variables();
    checker.start_values();
    checker.resolve_members_and_families();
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
    /// Used as a start value in `VAR_GLOBAL` or `TYPE` (counts for W0102).
    used_in_start: bool,
    /// For an inherited variable on a derived `FUNCTION_BLOCK`, the original `(block_pou, var_index)`.
    origin: Option<(usize, usize)>,
}

struct PouInfo<'a> {
    file: FileId,
    source: PouSource<'a>,
    role: PouRole,
    block: Option<TypeId>,
    interface: Option<TypeId>,
    extends: Option<usize>,
    extends_error: Option<Reported>,
    /// All interfaces implemented by this FUNCTION_BLOCK (or extended by this INTERFACE).
    implements: Vec<usize>,
    is_abstract: bool,
    is_final: bool,
    body_family: Option<FamilyId>,
    inherited_vars: usize,
    called_super: bool,
    names: HashMap<NoCase<'a>, Local>,
    variables: Vec<VarInfo<'a>>,
    /// Positions of the `VAR_IN_OUT`, and of these and the inputs.
    in_outs: Vec<usize>,
    inputs: Vec<usize>,
    /// A parameter is declared twice, so nobody knows how many there are.
    wrong_parameters: Option<Reported>,
    /// Classified call sites for per-block recursion and dynamic dispatch (chapter 17).
    call_sites: Vec<CallSite>,
    body: Vec<tree::Statement>,
}

impl<'a> PouInfo<'a> {
    pub(super) fn name(&self) -> &'a ast::Name {
        self.source.name()
    }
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
    /// Effective method & property tables per `FUNCTION_BLOCK` or `INTERFACE` POU index.
    block_members: HashMap<usize, BlockMembers<'a>>,
    /// Direct `EXTENDS` edges for each `INTERFACE` POU index.
    iface_extends: HashMap<usize, Vec<usize>>,
    /// All `INTERFACE` POU indices in base-before-derived topological order.
    iface_order: Vec<usize>,
    /// All `FUNCTION_BLOCK` POU indices in base-before-derived topological order.
    fb_order: Vec<usize>,
    /// Virtual dispatch families (methods, property accessors, polymorphic bodies).
    families: Vec<FamilyInfo>,
    /// Whether any call path can recurse dynamically (R-17.6.2).
    has_dynamic_recursion: bool,
    comes_back: Vec<(PouId, Span)>,
    reached: Vec<Vec<PouId>>,
    instances: Vec<PouId>,

    // Where the checker is
    file: FileId,
    pou: Option<usize>,
    /// Only constants are allowed here.
    in_constant: bool,
    /// Inside a `TYPE` declaration (for R-19.2.4: only global instances as interface start values).
    in_type_decl: bool,
    /// Types and constants that are being worked out inside each other.
    depth: usize,
    /// The highest depth of the types and constants that the current one has met.
    met: usize,
    /// Variables of the FOR statements around this place.
    loop_variables: Vec<usize>,
    loops: usize,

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
            block_members: HashMap::new(),
            iface_extends: HashMap::new(),
            iface_order: Vec::new(),
            fb_order: Vec::new(),
            families: Vec::new(),
            has_dynamic_recursion: false,
            comes_back: Vec::new(),
            reached: Vec::new(),
            instances: Vec::new(),
            file: FileId(0),
            pou: None,
            in_constant: false,
            in_type_decl: false,
            depth: 0,
            met: 0,
            loop_variables: Vec::new(),
            loops: 0,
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

    /// The local variable of the current POU, or else of its owning `FUNCTION_BLOCK`.
    /// Does NOT search globals (so block properties/methods can take precedence over globals).
    fn find_local_or_block_variable(&self, name: &str) -> Outcome<Option<VarRef>> {
        if let Some(pou) = self.pou {
            match self.pous[pou].names.get(&NoCase(name)) {
                Some(Local::Variable(i)) => return Ok(Some(VarRef::Local(pou, *i))),
                Some(Local::External(global)) => return Ok(Some(VarRef::Global((*global)?))),
                Some(Local::Wrong(reported, _)) => return Err(*reported),
                None => {}
            }
            if let Some(owner) = self.current_owner_block().filter(|&o| o != pou) {
                match self.pous[owner].names.get(&NoCase(name)) {
                    Some(Local::Variable(i)) => return Ok(Some(VarRef::Local(owner, *i))),
                    Some(Local::External(global)) => return Ok(Some(VarRef::Global((*global)?))),
                    Some(Local::Wrong(reported, _)) => return Err(*reported),
                    None => {}
                }
            }
        }
        Ok(None)
    }

    /// The local/block variable with this name, or else the global one. An error when it is a
    /// wrong `VAR_EXTERNAL`.
    fn find_variable(&self, name: &str) -> Outcome<Option<VarRef>> {
        if let Some(var) = self.find_local_or_block_variable(name)? {
            return Ok(Some(var));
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
            .filter(|i| {
                self.pous[*i].source.is_top_level()
                    && self.pous[*i].source.kind() == PouKind::Program
            })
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
                let place = self.place_text(first.file, first.name().span);
                let message = format!(
                    "there is already a PROGRAM: '{}' on {place}. Make this a FUNCTION_BLOCK or \
                     put each PROGRAM in [[tasks]] in machine.toml",
                    first.name().text
                );
                self.report(codes::NOT_ONE_PROGRAM, extra.name().span, message);
            }
        } else {
            for extra in programs.iter().skip(plc_vm::memory::MAX_PROGRAMS) {
                let extra = &self.pous[*extra];
                self.file = extra.file;
                let message = format!(
                    "PROGRAM '{}' is one too many; a project has at most {} PROGRAMs",
                    extra.name().text,
                    plc_vm::memory::MAX_PROGRAMS
                );
                self.report(codes::NOT_ONE_PROGRAM, extra.name().span, message);
            }
            let mut in_tasks: HashSet<String> = HashSet::new();
            let prog_names: HashSet<String> = programs
                .iter()
                .map(|&i| self.pous[i].name().text.to_ascii_lowercase())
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
                if !in_tasks.contains(&p.name().text.to_ascii_lowercase()) {
                    self.file = p.file;
                    let message = format!(
                        "PROGRAM '{}' stands in no task, so it would never run",
                        p.name().text
                    );
                    self.report(codes::NOT_ONE_PROGRAM, p.name().span, message);
                }
            }
        }

        self.check_call_graphs();
    }

    fn finish(mut self, tasks: &[TaskSpec]) -> (Checked, Vec<Problem>) {
        let has_errors = self
            .problems
            .iter()
            .any(|p| severity(p.code) == Severity::Error);
        if !has_errors {
            self.unused_instances();
            self.check_super_not_called();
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
            kind: pou.source.kind(),
            role: pou.role,
            name: pou.source.name().text.to_string(),
            file: pou.file,
            span: pou.source.span(),
            block: pou.block,
            extends: pou.extends.map(|i| PouId(i as u32)),
            implements: pou
                .implements
                .into_iter()
                .map(|i| PouId(i as u32))
                .collect(),
            is_abstract: pou.is_abstract,
            is_final: pou.is_final,
            body_family: pou.body_family,
            inherited_vars: pou.inherited_vars,
            variables: variables(pou.variables),
            body: pou.body,
        });
        let checked = Checked {
            pous: pous.collect(),
            globals: variables(self.globals),
            types: self.types,
            families: self.families,
            order: self.order,
            has_dynamic_recursion: self.has_dynamic_recursion,
            comes_back: self.comes_back,
            reached: self.reached,
            instances: self.instances,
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
        for pou in self.reached.iter().flatten() {
            runs[pou.0 as usize] = true;
        }
        runs
    }

    /// Instances that nothing calls (R-8.4.9). Only without errors: a call may be in a
    /// statement that could not be read.
    fn unused_instances(&mut self) {
        let runs = self.running_pous();
        // Skip inherited copies on derived FUNCTION_BLOCKs so each declaration is checked once.
        let locals = self.pous.iter().enumerate().flat_map(|(i, pou)| {
            pou.variables[pou.inherited_vars..]
                .iter()
                .map(move |v| (i, v))
        });
        // Of a block that runs, only calls count that the program reaches: in its methods, its body
        // and those of the blocks that extend it. Of another one, any call.
        let mut is_alive = vec![false; self.pous.len()];
        for pou in (0..self.pous.len()).filter(|pou| runs[*pou]) {
            let mut next = match self.pous[pou].role {
                PouRole::TopLevel => Some(pou),
                PouRole::Method { owner, .. }
                | PouRole::PropertyGet { owner, .. }
                | PouRole::PropertySet { owner, .. } => Some(owner.0 as usize),
            };
            while let Some(block) = next {
                is_alive[block] = true;
                next = self.pous[block].extends;
            }
        }
        let locals = locals.filter(|(pou, v)| {
            !v.used_in_start
                && match is_alive[*pou] {
                    true => !v.used_in.iter().any(|user| runs[*user]),
                    false => v.used_in.is_empty(),
                }
        });
        let locals = locals.map(|(_, v)| v);
        let globals = self.globals.iter();
        let globals =
            globals.filter(|v| !v.used_in_start && !v.used_in.iter().any(|pou| runs[*pou]));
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
