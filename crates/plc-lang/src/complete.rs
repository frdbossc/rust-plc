//! A second look at the result of the checker: when it found no error, everything of the source
//! must be in the checked program.
//!
//! [`reported`](super::reported) already makes sure that nothing is left out without an error.
//! This finds what that can't see, and it knows nothing of how the checker works: it counts.

use plc_vm::Block;

use super::ast::{self, Node, Part, SectionKind, Stmt};
use super::source::{FileId, Span};
use super::tree::{
    Argument, Call, Checked, Expression, ExpressionKind, Place, Statement, StatementKind, Step,
    Target, Variable,
};
use super::types::{Type, TypeId};
use super::Parsed;

/// What there is of something.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct Count {
    variables: usize,
    statements: usize,
    /// Of all CASE.
    labels: usize,
}

/// Where something is missing, and what.
pub type Missing = (FileId, Span, String);

/// `checked` was made of `parsed`, without an error.
pub fn missing(parsed: &[Parsed], checked: &Checked) -> Option<Missing> {
    let parts = parsed
        .iter()
        .flat_map(|file| file.parts.iter().map(|part| (file.file, part)));
    let mut globals = 0;
    let mut pous = checked.pous.iter();
    for (file, part) in parts {
        match part {
            Part::Section(section) => globals += names(section),
            Part::Types(_) => {}
            Part::Interface(iface) => {
                return Some((file, iface.name.span, "an INTERFACE is missing".to_string()));
            }
            Part::Pou(pou) => {
                if !pou.modifiers.is_empty()
                    || pou.extends.is_some()
                    || !pou.implements.is_empty()
                    || !pou.methods.is_empty()
                    || !pou.properties.is_empty()
                {
                    return Some((
                        file,
                        pou.name.span,
                        format!("members or inheritance of '{}' are missing", pou.name.text),
                    ));
                }
                let source = in_source(pou);
                let Some(made) = pous.next() else {
                    return Some((file, pou.name.span, "a POU is missing".to_string()));
                };
                let mut seen = Seen::default();
                seen.statements(&made.body);
                seen.count.variables = made.variables.len();
                // Everything has a type, or else it was left out somewhere.
                let is_unknown = |v: &Variable| is_incomplete(v, checked);
                seen.unknown |= made.variables.iter().any(is_unknown);
                if seen.count != source || seen.unknown {
                    let what = format!(
                        "a part of '{}' is missing ({source:?}, {:?}, unknown: {})",
                        pou.name.text, seen.count, seen.unknown
                    );
                    return Some((file, pou.name.span, what));
                }
            }
        }
    }
    let first = checked.globals.first().map(|v| (v.file, v.span));
    let (file, span) = first.unwrap_or_default();
    let unknown = checked.globals.iter().any(|v| is_incomplete(v, checked));
    (checked.globals.len() != globals || unknown)
        .then(|| (file, span, "a global variable is missing".to_string()))
}

/// Without a type, or an `ALARM` without its text.
fn is_incomplete(variable: &Variable, checked: &Checked) -> bool {
    let is_alarm = matches!(
        checked.types.get(variable.ty),
        Type::StandardBlock(Block::Alarm)
    );
    variable.ty.is_unknown() || is_alarm != variable.alarm.is_some()
}

/// Each name is a variable, but `VAR_EXTERNAL` only names one of someone else.
fn names(section: &ast::Section) -> usize {
    if section.kind == SectionKind::External {
        return 0;
    }
    section.declarations.iter().map(|d| d.names.len()).sum()
}

fn in_source(pou: &ast::Pou) -> Count {
    let sections: usize = pou.sections.iter().map(names).sum();
    let mut count = Count {
        // The result of a FUNCTION is a variable too.
        variables: sections + usize::from(pou.result.is_some()),
        ..Count::default()
    };
    count_statements(&pou.body, &mut count);
    count
}

fn count_statements(statements: &[Node<Stmt>], count: &mut Count) {
    for statement in statements {
        count.statements += usize::from(statement.value != Stmt::Empty);
        match &statement.value {
            Stmt::If {
                branches,
                otherwise,
            } => {
                branches
                    .iter()
                    .for_each(|(_, body)| count_statements(body, count));
                otherwise
                    .iter()
                    .for_each(|body| count_statements(body, count));
            }
            Stmt::Case {
                branches,
                otherwise,
                ..
            } => {
                for branch in branches {
                    count.labels += branch.labels.len();
                    count_statements(&branch.body, count);
                }
                otherwise
                    .iter()
                    .for_each(|body| count_statements(body, count));
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } | Stmt::Repeat { body, .. } => {
                count_statements(body, count);
            }
            Stmt::Assign { .. }
            | Stmt::Cast { .. }
            | Stmt::Call(_)
            | Stmt::Exit
            | Stmt::Continue
            | Stmt::Return
            | Stmt::Empty
            | Stmt::Bad(_) => {}
        }
    }
}

/// What the checked program has.
#[derive(Default)]
struct Seen {
    count: Count,
    /// Something has no type.
    unknown: bool,
}

impl Seen {
    fn statements(&mut self, statements: &[Statement]) {
        for statement in statements {
            self.count.statements += 1;
            match &statement.kind {
                StatementKind::Assign { to, value } => {
                    self.place(to);
                    self.expression(value);
                }
                StatementKind::Call(call) => self.call(call),
                StatementKind::Evaluate(value) => self.expression(value),
                StatementKind::If {
                    branches,
                    otherwise,
                } => {
                    for (condition, body) in branches {
                        self.expression(condition);
                        self.statements(body);
                    }
                    self.statements(otherwise);
                }
                StatementKind::Case {
                    selector,
                    branches,
                    otherwise,
                } => {
                    self.expression(selector);
                    for branch in branches {
                        self.count.labels += branch.ranges.len();
                        self.statements(&branch.body);
                    }
                    self.statements(otherwise);
                }
                StatementKind::For {
                    from, to, by, body, ..
                } => {
                    [from, to, by].into_iter().for_each(|e| self.expression(e));
                    self.statements(body);
                }
                StatementKind::While { condition, body } => {
                    self.expression(condition);
                    self.statements(body);
                }
                StatementKind::Repeat { body, until } => {
                    self.statements(body);
                    self.expression(until);
                }
                StatementKind::Exit | StatementKind::Continue | StatementKind::Return => {}
            }
        }
    }

    fn ty(&mut self, ty: TypeId) {
        self.unknown |= ty.is_unknown();
    }

    fn place(&mut self, place: &Place) {
        self.ty(place.ty);
        for step in &place.steps {
            if let Step::Index(indexes) = step {
                indexes.iter().for_each(|index| self.expression(index));
            }
        }
    }

    fn call(&mut self, call: &Call) {
        match &call.target {
            Target::Function(_) => {}
            Target::Block(_, place) | Target::Standard(_, place) => self.place(place),
        }
        for argument in &call.arguments {
            match argument {
                Argument::Input { value, .. } => self.expression(value),
                Argument::InOut { place, .. } => self.place(place),
            }
        }
        for output in &call.outputs {
            self.ty(output.ty);
            self.place(&output.to);
        }
    }

    fn expression(&mut self, e: &Expression) {
        self.ty(e.ty);
        match &e.kind {
            ExpressionKind::Const(_) => {}
            ExpressionKind::Load(place) => self.place(place),
            ExpressionKind::Negate(inner)
            | ExpressionKind::Not(inner)
            | ExpressionKind::Convert(inner)
            | ExpressionKind::ConvertTo(inner) => self.expression(inner),
            ExpressionKind::Chain { first, rest } => {
                self.expression(first);
                for link in rest {
                    self.ty(link.ty);
                    self.expression(&link.right);
                }
            }
            ExpressionKind::Call(call) => self.call(call),
            ExpressionKind::Standard { arguments, .. } => {
                arguments.iter().for_each(|a| self.expression(a));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::reported::Reports;
    use super::super::source::Problem;
    use super::super::{analyze, SourceFile, Sources};
    use super::*;

    const TEXT: &str = "VAR_GLOBAL g : INT; END_VAR
        FUNCTION F : INT VAR_INPUT a : INT; END_VAR F := a + 1; END_FUNCTION
        PROGRAM P VAR i, k : INT; b : ARRAY[0..3] OF INT; END_VAR
            IF i = 1 THEN k := 1; ELSE k := F(b[i]); END_IF;
            CASE i OF 1, 2: ; 3..5: RETURN; ELSE k := 3; ; END_CASE;
            FOR k := 1 TO 2 DO WHILE TRUE DO EXIT; END_WHILE; END_FOR;
            REPEAT CONTINUE; UNTIL TRUE END_REPEAT;
        END_PROGRAM";

    /// What is missing after `change`.
    fn after(change: impl FnOnce(&mut Checked, TypeId)) -> Option<String> {
        let files = [SourceFile {
            path: "src/a.st".to_string(),
            text: TEXT.into(),
        }];
        let sources = Sources::new(&files);
        let parsed = sources.parse();
        let mut checked = analyze(&files).checked;
        // Only for this test: a problem that isn't one of the program.
        let problem = Problem {
            code: crate::codes::INTERNAL,
            file: FileId(0),
            span: Span::default(),
            message: String::new(),
            help: None,
        };
        let unknown = TypeId::unknown(Reports::default().error(problem));
        change(&mut checked, unknown);
        missing(&parsed, &checked).map(|(_, _, what)| what)
    }

    #[test]
    fn what_the_checker_loses_is_found() {
        assert_eq!(after(|_, _| {}), None);
        // The last POU is the PROGRAM.
        let lost: [fn(&mut Checked, TypeId); 10] = [
            |c, _| drop(c.pous.pop()),
            |c, _| drop(c.globals.pop()),
            |c, _| drop(c.pous[1].variables.pop()),
            |c, _| drop(c.pous[1].body.pop()),
            |c, _| match &mut c.pous[1].body[0].kind {
                StatementKind::If { branches, .. } => branches[0].1.clear(),
                other => panic!("{other:?}"),
            },
            |c, _| match &mut c.pous[1].body[1].kind {
                StatementKind::Case { branches, .. } => drop(branches[0].ranges.pop()),
                other => panic!("{other:?}"),
            },
            |c, _| match &mut c.pous[1].body[2].kind {
                StatementKind::For { body, .. } => body.clear(),
                other => panic!("{other:?}"),
            },
            |c, unknown| c.globals[0].ty = unknown,
            |c, unknown| c.pous[0].variables[1].ty = unknown,
            |c, unknown| match &mut c.pous[0].body[0].kind {
                StatementKind::Assign { value, .. } => value.ty = unknown,
                other => panic!("{other:?}"),
            },
        ];
        for (i, change) in lost.into_iter().enumerate() {
            assert!(after(change).is_some(), "{i}");
        }
    }
}
