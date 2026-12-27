//! Statements (chapter 7).

use super::places::{Found, Target};
use super::*;
use crate::v2::ast::{Expr, Label, Stmt};
use crate::v2::consts::{evaluate, integer_value};
use crate::v2::tree::{Base, CaseBranch, Statement, StatementKind};
use crate::v2::types::{is_bits, is_integer, Type};

impl<'a> Checker<'a, '_> {
    // Step 5

    pub(super) fn statements(&mut self) {
        for index in 0..self.pous.len() {
            let pou = &self.pous[index];
            (self.file, self.pou) = (pou.file, Some(index));
            let body = &self.pous[index].ast.body;
            self.pous[index].body = self.block(body);
        }
        self.pou = None;
    }

    fn block(&mut self, statements: &'a [Node<Stmt>]) -> Vec<Statement> {
        let mut result = Vec::with_capacity(statements.len());
        for statement in statements {
            if let Some(kind) = self.statement(statement) {
                result.push(Statement {
                    kind,
                    span: statement.span,
                });
            }
        }
        result
    }

    /// `None` for an empty statement and after an error.
    fn statement(&mut self, node: &'a Node<Stmt>) -> Option<StatementKind> {
        match &node.value {
            Stmt::Bad | Stmt::Empty => None,
            Stmt::Assign { target, value } => self.assignment(target, value),
            Stmt::Call(call) => self.call_statement(call, node.span),
            Stmt::If {
                branches,
                otherwise,
            } => {
                let branches: Vec<_> = branches
                    .iter()
                    .map(|(condition, body)| (self.condition(condition, "IF"), self.block(body)))
                    .collect();
                let otherwise = otherwise
                    .as_ref()
                    .map_or(Vec::new(), |body| self.block(body));
                let branches: Option<Vec<_>> = branches
                    .into_iter()
                    .map(|(condition, body)| Some((condition?, body)))
                    .collect();
                Some(StatementKind::If {
                    branches: branches?,
                    otherwise,
                })
            }
            Stmt::Case {
                selector,
                branches,
                otherwise,
            } => self.case(selector, branches, otherwise.as_deref()),
            Stmt::For {
                variable,
                from,
                to,
                by,
                body,
            } => self.for_loop(variable, from, to, by.as_ref(), body),
            Stmt::While { condition, body } => {
                let condition = self.condition(condition, "WHILE");
                let body = self.loop_body(body);
                Some(StatementKind::While {
                    condition: condition?,
                    body,
                })
            }
            Stmt::Repeat { body, until } => {
                let body = self.loop_body(body);
                let until = self.condition(until, "UNTIL");
                Some(StatementKind::Repeat {
                    body,
                    until: until?,
                })
            }
            Stmt::Exit => self.in_loop("EXIT", node.span, StatementKind::Exit),
            Stmt::Continue => self.in_loop("CONTINUE", node.span, StatementKind::Continue),
            Stmt::Return => Some(StatementKind::Return),
        }
    }

    fn in_loop(&mut self, word: &str, span: Span, kind: StatementKind) -> Option<StatementKind> {
        if self.loops == 0 {
            let message = format!("{word} is only for FOR, WHILE and REPEAT");
            self.report(codes::NOT_IN_A_LOOP, span, message);
            self.help("RETURN ends the POU");
            return None;
        }
        Some(kind)
    }

    fn loop_body(&mut self, body: &'a [Node<Stmt>]) -> Vec<Statement> {
        self.loops += 1;
        let body = self.block(body);
        self.loops -= 1;
        body
    }

    fn assignment(
        &mut self,
        target: &'a Node<Expr>,
        value: &'a Node<Expr>,
    ) -> Option<StatementKind> {
        let found = match self.target(target) {
            Target::Found(found) => Some(found),
            Target::Bad => None,
            Target::NoPlace => {
                let message = "a value can only be assigned to a variable or an output %Q";
                self.report(codes::NOT_WRITABLE, target.span, message);
                None
            }
        };
        if let Some(found) = &found {
            if self.types.has_block(found.place.ty) && !found.is_bit {
                let name = self.types.name(found.place.ty);
                let message =
                    format!("an instance of {name} can't be assigned; only its inputs can");
                self.report(codes::TYPE_MISMATCH, target.span, message);
                return None;
            }
        }
        // The value can have errors of its own.
        let operand = self.expression(value);
        let found = found?;
        if !self.check_writable(&found, target.span) {
            return None;
        }
        let value = self.assigned(operand, Self::place_type(&found.place), value.span)?;
        Some(StatementKind::Assign {
            to: found.place,
            value,
        })
    }

    // CASE

    fn case(
        &mut self,
        selector: &'a Node<Expr>,
        branches: &'a [ast::CaseBranch],
        otherwise: Option<&'a [Node<Stmt>]>,
    ) -> Option<StatementKind> {
        let operand = self.expression(selector);
        let value = self.defaulted(operand, selector.span).and_then(|value| {
            let fits = match self.types.get(value.ty) {
                Type::Elementary(e) => is_integer(*e) || is_bits(*e),
                Type::Enumeration(_) => true,
                _ => false,
            };
            if !fits {
                let name = self.types.name(value.ty);
                let message =
                    format!("CASE needs an integer, a bit string or an enumeration, got {name}");
                self.report(codes::TYPE_MISMATCH, selector.span, message);
                if value.ty == TypeId::BOOL {
                    self.help("use IF for a BOOL");
                }
            }
            fits.then_some(value)
        });
        let ty = value.as_ref().map_or(TypeId::UNKNOWN, |value| value.ty);
        // Low, high and place of every label, to find values that are there twice.
        let mut all: Vec<(i128, i128, Span)> = Vec::new();
        let mut result = Vec::with_capacity(branches.len());
        for branch in branches {
            let first = all.len();
            for label in &branch.labels {
                if let Some((low, high)) = self.label(label, ty) {
                    let span = label
                        .high
                        .as_ref()
                        .map_or(label.low.span, |h| label.low.span.to(h.span));
                    all.push((low, high, span));
                }
            }
            result.push(CaseBranch {
                ranges: all[first..]
                    .iter()
                    .map(|(low, high, _)| (*low, *high))
                    .collect(),
                body: self.block(&branch.body),
            });
        }
        let otherwise = otherwise.map_or(Vec::new(), |body| self.block(body));
        self.double_labels(all, ty);
        Some(StatementKind::Case {
            selector: value?,
            branches: result,
            otherwise,
        })
    }

    fn label(&mut self, label: &'a Label, ty: TypeId) -> Option<(i128, i128)> {
        let low = self.label_value(&label.low, ty);
        let Some(high) = &label.high else {
            return low.map(|low| (low, low));
        };
        let high_value = self.label_value(high, ty);
        let (low, high_value) = (low?, high_value?);
        let span = label.low.span.to(high.span);
        if matches!(self.types.get(ty), Type::Enumeration(_)) {
            let message = "an enumeration has no ranges; write its values with commas";
            self.report(codes::TYPE_MISMATCH, span, message);
            return None;
        }
        if low > high_value {
            let message = format!("this range is empty: {low} is above {high_value}");
            self.report(codes::BAD_CASE_LABEL, span, message);
            return None;
        }
        Some((low, high_value))
    }

    fn label_value(&mut self, node: &'a Node<Expr>, ty: TypeId) -> Option<i128> {
        let before = std::mem::replace(&mut self.in_constant, true);
        let operand = self.expression(node);
        self.in_constant = before;
        let value = self.assigned(operand, ty, node.span)?;
        match evaluate(&self.types, &value) {
            Ok(Value::Int(value)) => Some(value),
            Ok(_) => None,
            Err(failure) => {
                self.report_constant(failure, node.span);
                None
            }
        }
    }

    /// R-7.4.4.
    fn double_labels(&mut self, mut labels: Vec<(i128, i128, Span)>, ty: TypeId) {
        labels.sort_unstable();
        // The label that reaches the furthest so far.
        let mut widest: Option<(i128, i128, Span)> = None;
        for label in labels {
            if let Some(other) = widest.filter(|other| label.0 <= other.1) {
                // The one that stands last in the source is the mistake.
                let (first, second) = if other.2 < label.2 {
                    (other, label)
                } else {
                    (label, other)
                };
                let value = match self.types.get(ty) {
                    Type::Enumeration(e) => {
                        let name = e.values.iter().find(|(_, n)| i128::from(*n) == label.0);
                        name.map_or(String::new(), |(name, _)| name.clone())
                    }
                    _ => label.0.to_string(),
                };
                let place = self.place_text(self.file, first.2);
                let message = format!("{value} is already in the label on {place}");
                self.report(codes::BAD_CASE_LABEL, second.2, message);
            }
            if widest.is_none_or(|other| label.1 > other.1) {
                widest = Some(label);
            }
        }
    }

    // FOR

    fn for_loop(
        &mut self,
        variable: &'a Node<Expr>,
        from: &'a Node<Expr>,
        to: &'a Node<Expr>,
        by: Option<&'a Node<Expr>>,
        body: &'a [Node<Stmt>],
    ) -> Option<StatementKind> {
        let position = self.loop_variable(variable);
        let ty = position.map_or(TypeId::UNKNOWN, |i| {
            self.variable(VarRef::Local(self.pou.unwrap_or(0), i)).ty
        });
        let limit = |c: &mut Self, node: &'a Node<Expr>| {
            let operand = c.expression(node);
            c.assigned(operand, ty, node.span)
        };
        let (from, to_value) = (limit(self, from), limit(self, to));
        let step = match by {
            None => Some(Self::one(to.span)),
            Some(node) => {
                let operand = self.expression(node);
                let value = self.assigned(operand, TypeId::LINT, node.span);
                if let Some(0) = value.as_ref().and_then(|v| integer_value(&self.types, v)) {
                    let message = "a step of 0 never ends the loop";
                    self.report(codes::STEP_IS_ZERO, node.span, message);
                }
                value
            }
        };
        if let Some(position) = position {
            self.loop_variables.push(position);
        }
        let body = self.loop_body(body);
        if position.is_some() {
            self.loop_variables.pop();
        }
        Some(StatementKind::For {
            variable: position? as u32,
            from: from?,
            to: to_value?,
            by: step?,
            body,
        })
    }

    /// R-7.5.1. Gives the position in the variables of the POU.
    fn loop_variable(&mut self, node: &'a Node<Expr>) -> Option<usize> {
        let found = match self.target(node) {
            Target::Found(found) => found,
            Target::Bad => return None,
            Target::NoPlace => {
                self.report(codes::BAD_LOOP_VARIABLE, node.span, "FOR needs a variable");
                return None;
            }
        };
        if found.is_loop_variable {
            self.check_writable(&found, node.span);
            return None;
        }
        let why = self.loop_variable_problem(&found);
        if let Some(why) = why {
            self.report(codes::BAD_LOOP_VARIABLE, node.span, why);
            self.help("declare an integer for it in VAR or VAR_TEMP of this POU");
            return None;
        }
        match found.place.base {
            Base::Local(i) => Some(i as usize),
            _ => None,
        }
    }

    fn loop_variable_problem(&self, found: &Found) -> Option<String> {
        let Base::Local(i) = found.place.base else {
            return Some(
                "the variable of a FOR can't be a global variable or an address".to_string(),
            );
        };
        if !found.place.steps.is_empty() || found.place.bit.is_some() {
            return Some("the variable of a FOR can't be a member, element or bit".to_string());
        }
        let info = self.variable(VarRef::Local(self.pou?, i as usize));
        let what = match info.class {
            Class::Var | Class::Temp => {
                let has_address = info.declaration.is_some_and(|d| d.at.is_some());
                if has_address {
                    return Some("the variable of a FOR can't have an address".to_string());
                }
                if self.types.elementary(info.ty).is_some_and(is_integer) {
                    return None;
                }
                let name = self.types.name(info.ty);
                return Some(format!(
                    "the variable of a FOR must be an integer, not {name}"
                ));
            }
            Class::Input => "an input",
            Class::Output => "an output",
            Class::InOut => "a VAR_IN_OUT",
            Class::Result => "the result of the function",
            Class::Constant => "a constant",
        };
        Some(format!("the variable of a FOR can't be {what}"))
    }
}
