//! Statements (chapter 7).

use super::expressions::Operand;
use super::oop::{CallSite, InOutTarget};
use super::places::{Found, PropertyAccess, Reason, Target};
use super::*;
use crate::ast::{Expr, Label, Stmt};
use crate::consts::integer_value;
use crate::tree::{
    Argument, Base, Call, CaseBranch, Expression, ExpressionKind, Statement, StatementKind,
};
use crate::types::{is_bits, is_integer, Type};

impl<'a> Checker<'a, '_> {
    // Step 5

    pub(super) fn statements(&mut self) {
        for index in 0..self.pous.len() {
            let pou = &self.pous[index];
            let in_interface = pou.interface.is_some()
                || match pou.role {
                    crate::tree::PouRole::Method { owner, .. }
                    | crate::tree::PouRole::PropertyGet { owner, .. }
                    | crate::tree::PouRole::PropertySet { owner, .. } => {
                        self.pous[owner.0 as usize].interface.is_some()
                    }
                    crate::tree::PouRole::TopLevel => false,
                };
            if in_interface {
                continue;
            }
            (self.file, self.pou) = (pou.file, Some(index));
            let body = self.pous[index].source.body();
            self.pous[index].body = self.block(body);
        }
        self.pou = None;
    }

    fn block(&mut self, statements: &'a [Node<Stmt>]) -> Vec<Statement> {
        let mut result = Vec::with_capacity(statements.len());
        for statement in statements {
            // A statement with an error is left out: there will be no program.
            if let Ok(Some(kind)) = self.statement(statement) {
                result.push(Statement {
                    kind,
                    span: statement.span,
                });
            }
        }
        result
    }

    /// `None` for an empty statement.
    fn statement(&mut self, node: &'a Node<Stmt>) -> Outcome<Option<StatementKind>> {
        let kind = match &node.value {
            Stmt::Empty => return Ok(None),
            Stmt::Bad(reported) => Err(*reported),
            Stmt::Assign { target, value } => self.assignment(target, value, node.span),
            Stmt::Cast { target, value } => self.cast_statement(target, value, node.span),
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
                let branches: Outcome<Vec<_>> = branches
                    .into_iter()
                    .map(|(condition, body)| Ok((condition?, body)))
                    .collect();
                branches.map(|branches| StatementKind::If {
                    branches,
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
                condition.map(|condition| StatementKind::While { condition, body })
            }
            Stmt::Repeat { body, until } => {
                let body = self.loop_body(body);
                let until = self.condition(until, "UNTIL");
                until.map(|until| StatementKind::Repeat { body, until })
            }
            Stmt::Exit => self.in_loop("EXIT", node.span, StatementKind::Exit),
            Stmt::Continue => self.in_loop("CONTINUE", node.span, StatementKind::Continue),
            Stmt::Return => Ok(StatementKind::Return),
        };
        kind.map(Some)
    }

    fn in_loop(&mut self, word: &str, span: Span, kind: StatementKind) -> Outcome<StatementKind> {
        if self.loops == 0 {
            let message = format!("{word} is only for FOR, WHILE and REPEAT");
            let reported = self.report(codes::NOT_IN_A_LOOP, span, message);
            self.help("RETURN ends the POU");
            return Err(reported);
        }
        Ok(kind)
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
        stmt_span: Span,
    ) -> Outcome<StatementKind> {
        let found = match self.target(target) {
            Target::Found(found) => Ok(found),
            Target::Property(prop) => return self.property_assignment(prop, value, stmt_span),
            Target::BareSuper(span) => {
                return Err(self.report(codes::NOT_WRITABLE, span, "'SUPER' cannot be assigned"));
            }
            Target::Bad(reported) => Err(reported),
            Target::NoPlace => {
                let message = "a value can only be assigned to a variable or an output %Q";
                Err(self.report(codes::NOT_WRITABLE, target.span, message))
            }
        };
        if let Ok(found) = &found {
            if found.place.base == Base::This && found.place.steps.is_empty() {
                return Err(self.report(
                    codes::NOT_WRITABLE,
                    target.span,
                    "'THIS' cannot be assigned",
                ));
            }
            if self.types.has_block(found.place.ty) && !found.is_bit {
                let name = self.types.name(found.place.ty);
                let message =
                    format!("an instance of {name} can't be assigned; only its inputs can");
                return Err(self.report(codes::TYPE_MISMATCH, target.span, message));
            }
        }
        // The value can have errors of its own.
        let operand = match &found {
            Ok(found) => {
                let ty = Self::place_type(&found.place);
                self.wanting(ty, |c| c.expression(value))
            }
            Err(_) => self.expression(value),
        };
        let found = found?;
        self.check_writable(&found, target.span)?;
        let value = self.assigned(operand, Self::place_type(&found.place), value.span)?;
        Ok(StatementKind::Assign {
            to: found.place,
            value,
        })
    }

    /// `h ?= d;` (R-18.2.6): narrows an interface value into `h`, or sets `h` to `NULL`.
    fn cast_statement(
        &mut self,
        target: &'a Node<Expr>,
        value: &'a Node<Expr>,
        stmt_span: Span,
    ) -> Outcome<StatementKind> {
        let found = match self.target(target) {
            Target::Found(found) => Ok(found),
            Target::Property(prop) => {
                let rhs = self.cast_rhs(value);
                if !matches!(self.types.get(prop.entry.ty), Type::Interface(_)) {
                    let name = self.types.name(prop.entry.ty);
                    return Err(self.report(
                        codes::TYPE_MISMATCH,
                        target.span,
                        format!("'?=' needs an interface on the left, got {name}"),
                    ));
                }
                let rhs = rhs?;
                let cast_val = Expression {
                    ty: prop.entry.ty,
                    kind: ExpressionKind::Cast(Box::new(rhs)),
                    span: value.span,
                };
                return self.property_set_value(prop, cast_val, stmt_span);
            }
            Target::BareSuper(span) => {
                return Err(self.report(codes::NOT_WRITABLE, span, "'SUPER' cannot be assigned"));
            }
            Target::Bad(reported) => Err(reported),
            Target::NoPlace => {
                let message = "the left side of '?=' must be a variable";
                Err(self.report(codes::NOT_WRITABLE, target.span, message))
            }
        };
        let rhs = self.cast_rhs(value);
        let found = found?;
        if found.place.base == Base::This && found.place.steps.is_empty() {
            return Err(self.report(
                codes::NOT_WRITABLE,
                target.span,
                "'THIS' cannot be assigned",
            ));
        }
        self.check_writable(&found, target.span)?;
        let h_ty = Self::place_type(&found.place);
        if !matches!(self.types.get(h_ty), Type::Interface(_)) {
            let name = self.types.name(h_ty);
            return Err(self.report(
                codes::TYPE_MISMATCH,
                target.span,
                format!("'?=' needs an interface on the left, got {name}"),
            ));
        }
        let rhs = rhs?;
        Ok(StatementKind::Assign {
            to: found.place,
            value: Expression {
                ty: h_ty,
                kind: ExpressionKind::Cast(Box::new(rhs)),
                span: value.span,
            },
        })
    }

    fn cast_rhs(&mut self, value: &'a Node<Expr>) -> Outcome<Expression> {
        let operand = self.expression(value);
        match operand {
            Operand::Bad(reported) => Err(reported),
            Operand::Typed(expr) if matches!(self.types.get(expr.ty), Type::Interface(_)) => {
                Ok(expr)
            }
            other => {
                let got = self.operand_name(&other);
                Err(self.report(
                    codes::TYPE_MISMATCH,
                    value.span,
                    format!("'?=' needs an interface on the right, got {got}"),
                ))
            }
        }
    }

    fn property_assignment(
        &mut self,
        prop: PropertyAccess<'a>,
        value: &'a Node<Expr>,
        stmt_span: Span,
    ) -> Outcome<StatementKind> {
        let operand = self.wanting(prop.entry.ty, |c| c.expression(value));
        let set = self.check_property_set(&prop)?;
        let val = self.assigned(operand, prop.entry.ty, value.span)?;
        Ok(self.emit_property_set(prop, set, val, stmt_span))
    }

    fn property_set_value(
        &mut self,
        prop: PropertyAccess<'a>,
        val: Expression,
        stmt_span: Span,
    ) -> Outcome<StatementKind> {
        let set = self.check_property_set(&prop)?;
        Ok(self.emit_property_set(prop, set, val, stmt_span))
    }

    fn check_property_set(
        &mut self,
        prop: &PropertyAccess<'a>,
    ) -> Outcome<super::oop::AccessorEntry> {
        if prop.receiver_read_only == Some(Reason::OtherProgram) {
            let message = format!(
                "property '{}' belongs to another PROGRAM; only that PROGRAM can write it",
                prop.prop_name.text
            );
            return Err(self.report(codes::NOT_WRITABLE, prop.prop_name.span, message));
        }
        if !self.can_access_member(prop.entry.declaring_block, prop.entry.visibility) {
            let owner = self.pous[prop.entry.declaring_block].name().text.clone();
            let message = format!(
                "property '{}' is {} in '{owner}' and cannot be used from here",
                prop.prop_name.text,
                prop.entry.visibility.text()
            );
            return Err(self.report(codes::NO_SUCH_MEMBER, prop.prop_name.span, message));
        }
        let Some(set) = prop.entry.set else {
            let message = format!(
                "property '{}' has no SET and cannot be written",
                prop.prop_name.text
            );
            return Err(self.report(codes::NOT_WRITABLE, prop.prop_name.span, message));
        };
        if !self.can_access_member(set.declaring_block, set.visibility) {
            let owner = self.pous[set.declaring_block].name().text.clone();
            let message = format!(
                "SET of property '{}' is {} in '{owner}' and cannot be used from here",
                prop.prop_name.text,
                set.visibility.text()
            );
            return Err(self.report(codes::NO_SUCH_MEMBER, prop.prop_name.span, message));
        }
        if prop.is_super && set.is_abstract {
            let message = format!(
                "cannot write ABSTRACT property '{}' through SUPER",
                prop.prop_name.text
            );
            return Err(self.report(codes::NOT_CALLABLE, prop.prop_name.span, message));
        }
        Ok(set)
    }

    fn emit_property_set(
        &mut self,
        prop: PropertyAccess<'a>,
        set: super::oop::AccessorEntry,
        val: Expression,
        stmt_span: Span,
    ) -> StatementKind {
        self.mark_used(&prop.receiver);
        let version = self.dispatch_version(
            set.family,
            set.pou,
            prop.receiver_block,
            &prop.receiver,
            prop.is_super,
        );
        self.record_method_call_site(
            set.family,
            set.pou,
            version,
            prop.receiver_block,
            &prop.receiver,
            prop.is_super,
            prop.prop_name.span,
        );
        StatementKind::Call(Call {
            target: tree::Target::Method {
                family: set.family,
                version,
                declared: PouId(set.pou as u32),
                place: prop.receiver,
            },
            arguments: vec![Argument::Input {
                variable: 0,
                value: val,
            }],
            outputs: Vec::new(),
            span: stmt_span,
        })
    }

    /// `version` is the known one, if there is one.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_method_call_site(
        &mut self,
        family: FamilyId,
        static_pou: usize,
        version: Option<PouId>,
        receiver_block: usize,
        receiver: &tree::Place,
        is_super: bool,
        span: Span,
    ) {
        let known = version.map(|pou| pou.0 as usize);
        if is_super {
            self.record_call_site(CallSite::DirectSuper {
                callee: static_pou,
                span,
            });
        } else if receiver.base == Base::This && receiver.steps.is_empty() {
            self.record_call_site(CallSite::ViaThis {
                family,
                known,
                span,
            });
        } else if self.is_in_out_receiver(receiver) || self.pous[receiver_block].interface.is_some()
        {
            self.record_call_site(CallSite::ViaInOut {
                target: InOutTarget::Family(family),
                known,
                receiver_block,
                span,
            });
        } else {
            self.record_call_site(CallSite::Direct {
                callee: static_pou,
                receiver_block: Some(receiver_block),
                span,
            });
        }
    }

    // CASE

    fn case(
        &mut self,
        selector: &'a Node<Expr>,
        branches: &'a [ast::CaseBranch],
        otherwise: Option<&'a [Node<Stmt>]>,
    ) -> Outcome<StatementKind> {
        let operand = self.expression(selector);
        let value = self.defaulted(operand, selector.span).and_then(|value| {
            let fits = match self.types.get(value.ty) {
                Type::Elementary(e) => is_integer(*e) || is_bits(*e),
                Type::Enumeration(_) => true,
                _ => false,
            };
            if fits {
                return Ok(value);
            }
            let name = self.types.name(value.ty);
            let message =
                format!("CASE needs an integer, a bit string or an enumeration, got {name}");
            let reported = self.report(codes::TYPE_MISMATCH, selector.span, message);
            if value.ty == TypeId::BOOL {
                self.help("use IF for a BOOL");
            }
            Err(reported)
        });
        let ty = value
            .as_ref()
            .map_or_else(|r| TypeId::unknown(*r), |value| value.ty);
        // Low, high and place of every label, to find values that are there twice.
        let mut all: Vec<(i128, i128, Span)> = Vec::new();
        let mut result = Vec::with_capacity(branches.len());
        for branch in branches {
            let first = all.len();
            for label in &branch.labels {
                // A label with an error is left out: there will be no program.
                if let Ok((low, high)) = self.label(label, ty) {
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
        Ok(StatementKind::Case {
            selector: value?,
            branches: result,
            otherwise,
        })
    }

    fn label(&mut self, label: &'a Label, ty: TypeId) -> Outcome<(i128, i128)> {
        let low = self.constant_of(&label.low, ty);
        let Some(high) = &label.high else {
            return low.map(|low| (low, low));
        };
        let high_value = self.constant_of(high, ty);
        let (low, high_value) = (low?, high_value?);
        let span = label.low.span.to(high.span);
        if matches!(self.types.get(ty), Type::Enumeration(_)) {
            let message = "an enumeration has no ranges; write its values with commas";
            return Err(self.report(codes::TYPE_MISMATCH, span, message));
        }
        if low > high_value {
            let message = format!("this range is empty: {low} is above {high_value}");
            return Err(self.report(codes::BAD_CASE_LABEL, span, message));
        }
        Ok((low, high_value))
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
                    // Looking for the name takes as long as the list.
                    Type::Enumeration(e) if self.suggestions > 0 => {
                        self.suggestions -= 1;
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
    ) -> Outcome<StatementKind> {
        let position = self.loop_variable(variable);
        let ty = position.and_then(|i| {
            let var = VarRef::Local(self.pou.unwrap_or(0), i);
            self.variable_type(var, variable.span)
        });
        let ty = ty.unwrap_or_else(TypeId::unknown);
        let limit = |c: &mut Self, node: &'a Node<Expr>| {
            let operand = c.expression(node);
            c.assigned(operand, ty, node.span)
        };
        let (from, to_value) = (limit(self, from), limit(self, to));
        let step = match by {
            None => Ok(Self::one(to.span)),
            Some(node) => {
                let operand = self.expression(node);
                let value = self.assigned(operand, TypeId::LINT, node.span);
                value.and_then(|value| match integer_value(&self.types, &value) {
                    Some(0) => {
                        let message = "a step of 0 never ends the loop";
                        Err(self.report(codes::STEP_IS_ZERO, node.span, message))
                    }
                    _ => Ok(value),
                })
            }
        };
        if let Ok(position) = position {
            self.loop_variables.push(position);
        }
        let body = self.loop_body(body);
        if position.is_ok() {
            self.loop_variables.pop();
        }
        Ok(StatementKind::For {
            variable: position? as u32,
            from: from?,
            to: to_value?,
            by: step?,
            body,
        })
    }

    /// R-7.5.1. Gives the position in the variables of the POU.
    fn loop_variable(&mut self, node: &'a Node<Expr>) -> Outcome<usize> {
        let found = match self.target(node) {
            Target::Found(found) => found,
            Target::Property(prop) => {
                let message = format!(
                    "property '{}' is not a variable and cannot be a FOR variable",
                    prop.prop_name.text
                );
                return Err(self.report(codes::BAD_LOOP_VARIABLE, node.span, message));
            }
            Target::BareSuper(span) => {
                return Err(self.report(
                    codes::BAD_LOOP_VARIABLE,
                    span,
                    "'SUPER' cannot be a FOR variable",
                ));
            }
            Target::Bad(reported) => return Err(reported),
            Target::NoPlace => {
                let message = "FOR needs a variable";
                return Err(self.report(codes::BAD_LOOP_VARIABLE, node.span, message));
            }
        };
        if found.is_loop_variable {
            self.check_writable(&found, node.span)?;
        }
        self.good_loop_variable(&found).map_err(|why| {
            let reported = self.report(codes::BAD_LOOP_VARIABLE, node.span, why);
            self.help("declare an integer for it in VAR or VAR_TEMP of this POU");
            reported
        })
    }

    /// Its position, or why it can't be the variable of a FOR.
    fn good_loop_variable(&self, found: &Found) -> Result<usize, String> {
        let (Base::Local(i), Some(pou)) = (found.place.base, self.pou) else {
            let why = "the variable of a FOR can't be a global variable or an address";
            return Err(why.to_string());
        };
        let i = i as usize;
        if !found.place.steps.is_empty() || found.place.bit.is_some() {
            let why = "the variable of a FOR can't be a member, element or bit";
            return Err(why.to_string());
        }
        let info = self.variable(VarRef::Local(pou, i));
        let what = match info.class {
            Class::Var | Class::Temp => {
                let has_address = info.declaration.is_some_and(|d| d.at.is_some());
                if has_address {
                    return Err("the variable of a FOR can't have an address".to_string());
                }
                let ty = found.place.ty;
                if self.types.elementary(ty).is_some_and(is_integer) {
                    return Ok(i);
                }
                let name = self.types.name(ty);
                return Err(format!(
                    "the variable of a FOR must be an integer, not {name}"
                ));
            }
            Class::Input => "an input",
            Class::Output => "an output",
            Class::InOut => "a VAR_IN_OUT",
            Class::Result => "the result of the function",
            Class::Constant => "a constant",
        };
        Err(format!("the variable of a FOR can't be {what}"))
    }
}
