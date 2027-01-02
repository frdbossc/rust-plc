//! Expressions: types, conversions and untyped numbers (chapters 5 and 6).

use plc_vm::Elementary;

use super::calls::OpenCall;
use super::places::{Found, PropertyAccess, Reason, ResolvedPlace};
use super::*;
use crate::ast::{BinaryOp, Expr, Literal, UnaryOp};
use crate::consts::{integer_value, Number, Why, UNTYPED};
use crate::literal::range;
use crate::stdlib::{conversion_exists, Side};
use crate::tree::{Base, Call, Expression, ExpressionKind, Link, Operation, Place};
use crate::types::{as_real, common, converts, is_bits, is_integer, is_number, is_real, Type};

/// The result of checking an expression.
#[derive(Clone, Debug)]
pub(super) enum Operand {
    /// It takes its type from what stands next to it.
    Untyped(Number),
    /// A call of a standard function that takes its type in the same way (R-6.2.8).
    Open(Box<OpenCall>),
    Typed(Expression),
    /// A `FUNCTION_BLOCK` instance (or `THIS`) that can become an interface value (`Link(place)`).
    Instance(Found, Span),
    /// The `NULL` literal, which takes its interface type from context.
    Null(Span),
    Bad(Reported),
}

impl Operand {
    /// Gives a value with a type, or the error.
    pub fn of(value: Outcome<Expression>) -> Self {
        value.map_or_else(Self::Bad, Self::Typed)
    }

    /// For something without a type: whether it is a real.
    fn is_untyped_real(&self) -> Option<bool> {
        match self {
            Self::Untyped(number) => Some(matches!(number, Number::Real(_))),
            Self::Open(call) => Some(call.is_real()),
            Self::Typed(_) | Self::Instance(..) | Self::Null(_) | Self::Bad(_) => None,
        }
    }
}

/// What a message calls an untyped number.
fn untyped_text(number: Number) -> String {
    match number {
        Number::Int(value) => value.to_string(),
        Number::Real(value) => format!("{value:?}"),
    }
}

pub(super) fn constant(value: Value, ty: TypeId, span: Span) -> Expression {
    Expression {
        ty,
        kind: ExpressionKind::Const(value),
        span,
    }
}

impl<'a> Checker<'a, '_> {
    pub(super) fn expression(&mut self, node: &'a Node<Expr>) -> Operand {
        self.expression_value(&node.value, node.span)
    }

    pub(super) fn expression_value(&mut self, value: &'a Expr, span: Span) -> Operand {
        match value {
            Expr::Bad(reported) => Operand::Bad(*reported),
            Expr::Literal(literal) => self.literal(literal, span),
            Expr::Null => Operand::Null(span),
            Expr::Brackets(inner) => self.expression(inner),
            Expr::Unary(op, operand) => {
                let operand = self.expression(operand);
                self.unary(op, operand, span)
            }
            Expr::Chain { first, rest } => {
                let mut left = self.expression(first);
                for (op, right) in rest {
                    let value = match &left {
                        Operand::Typed(left) => self.wanting(left.ty, |c| c.expression(right)),
                        _ => self.expression(right),
                    };
                    left = self.binary(left, op, value, right.span);
                }
                left
            }
            Expr::Address(address) => {
                if self.in_constant {
                    return self.not_constant(span, "an address changes while the program runs");
                }
                let ty = TypeId::of(address.size.types()[0]);
                self.load(Found::io(*address, ty), span)
            }
            Expr::EnumValue(ty, name) => self.enum_value(ty, name),
            Expr::Variable(variable) => self.variable_value(variable, span),
            Expr::Call(_) if self.in_constant => {
                self.not_constant(span, "a function can't be used here")
            }
            Expr::Call(call) => self.call_value(call, span),
        }
    }

    pub(super) fn not_constant(&mut self, span: Span, why: &str) -> Operand {
        let message = format!("this must be a constant: {why}");
        Operand::Bad(self.report(codes::NOT_CONSTANT, span, message))
    }

    fn literal(&mut self, literal: &Literal, span: Span) -> Operand {
        match literal {
            Literal::Integer(value) => Operand::Untyped(Number::Int((*value).into())),
            Literal::Real(value) => Operand::Untyped(Number::Real(*value)),
            Literal::Typed(ty, value) => {
                Operand::Typed(constant(value.clone(), TypeId::of(*ty), span))
            }
            Literal::Text(text) => {
                // `''` fits in the shortest string.
                let ty = self.types.text(text.len().clamp(1, 254) as u8);
                Operand::Typed(constant(Value::Text(text.clone()), ty, span))
            }
        }
    }

    pub(super) fn load(&mut self, found: Found, span: Span) -> Operand {
        let ty = if found.place.bit.is_some() {
            TypeId::BOOL
        } else {
            found.place.ty
        };
        Operand::Typed(Expression {
            ty,
            kind: ExpressionKind::Load(found.place),
            span,
        })
    }

    fn variable_value(&mut self, variable: &'a ast::Variable, span: Span) -> Operand {
        if let Some(value) = self.dotted_enum_value(variable) {
            return value;
        }
        if self.in_constant {
            match &variable.base {
                ast::VarBase::Name(name) => {
                    // Its type may not be known yet, so this can't wait for it.
                    if let Ok(Some(var)) = self.find_local_or_block_variable(&name.text) {
                        if self.variable(var).class != Class::Constant {
                            return self
                                .not_constant(span, "a variable changes while the program runs");
                        }
                    } else if self
                        .current_owner_block()
                        .is_some_and(|owner| self.has_visible_declared_member(owner, &name.text))
                    {
                        return self.not_constant(
                            span,
                            "a method or property changes while the program runs",
                        );
                    } else if let Ok(Some(Item::Global(i))) = self.item(&name.text) {
                        if self.globals[i].class != Class::Constant {
                            return self
                                .not_constant(span, "a variable changes while the program runs");
                        }
                    } else if let Ok(Some(Item::Pou(prog))) = self.item(&name.text) {
                        if self.pous[prog].source.is_top_level()
                            && self.pous[prog].source.kind() == PouKind::Program
                        {
                            if let Some(ast::Step::Member(member)) =
                                variable.steps.first().map(|s| &s.value)
                            {
                                if let Some(Local::Variable(pos)) =
                                    self.pous[prog].names.get(&NoCase(&member.text))
                                {
                                    if self.pous[prog].variables[*pos].class != Class::Constant {
                                        return self.not_constant(
                                            span,
                                            "a variable changes while the program runs",
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                ast::VarBase::This(_) => {
                    if let Some(owner) = self.current_owner_block() {
                        let steps = match variable.steps.first().map(|s| &s.value) {
                            Some(ast::Step::Deref) => &variable.steps[1..],
                            _ => &variable.steps[..],
                        };
                        if steps.is_empty() {
                            return self.not_constant(span, "'THIS' can't be used here");
                        }
                        if let Some(ast::Step::Member(member)) = steps.first().map(|s| &s.value) {
                            if let Some(Local::Variable(pos)) =
                                self.pous[owner].names.get(&NoCase(&member.text))
                            {
                                if self.pous[owner].variables[*pos].class != Class::Constant {
                                    return self.not_constant(
                                        span,
                                        "a variable changes while the program runs",
                                    );
                                }
                            } else if self.has_visible_declared_member(owner, &member.text) {
                                return self.not_constant(
                                    span,
                                    "a method or property changes while the program runs",
                                );
                            }
                        }
                    }
                }
                ast::VarBase::Super(_) => {
                    if let Some(base_block) = self
                        .current_owner_block()
                        .and_then(|owner| self.pous[owner].extends)
                    {
                        let steps = match variable.steps.first().map(|s| &s.value) {
                            Some(ast::Step::Deref) => &variable.steps[1..],
                            _ => &variable.steps[..],
                        };
                        if steps.is_empty() {
                            return self.not_constant(span, "'SUPER' can't be used here");
                        }
                        if let Some(ast::Step::Member(member)) = steps.first().map(|s| &s.value) {
                            if self.has_visible_declared_member(base_block, &member.text) {
                                return self.not_constant(
                                    span,
                                    "a method or property changes while the program runs",
                                );
                            }
                        }
                    }
                }
            }
        }
        let resolved = match self.resolve_variable(&variable.base, &variable.steps) {
            Ok(resolved) => resolved,
            Err(reported) => return Operand::Bad(reported),
        };
        let found = match resolved {
            ResolvedPlace::Place(found) => found,
            ResolvedPlace::Property(prop) => {
                if self.in_constant {
                    return self.not_constant(span, "a property cannot be used here");
                }
                return self.property_read(prop, span);
            }
            ResolvedPlace::BareSuper(s) => {
                return Operand::Bad(self.report(
                    codes::TYPE_MISMATCH,
                    s,
                    "'SUPER' cannot be used as a value",
                ));
            }
        };
        if found.place.bit.is_none() {
            if matches!(self.types.get(found.place.ty), Type::Block(..)) {
                if self.in_constant {
                    return self.not_constant(span, "an instance cannot be used here");
                }
                return Operand::Instance(found, span);
            }
            if self.types.has_block(found.place.ty) {
                let name = self.types.name(found.place.ty);
                let message =
                    format!("an instance of {name} is not a value; use one of its outputs");
                return Operand::Bad(self.report(codes::TYPE_MISMATCH, span, message));
            }
        }
        let (var, is_direct) = match found.place.base {
            Base::Global(i) => (VarRef::Global(i as usize), found.place.steps.is_empty()),
            Base::Local(i) => (
                VarRef::Local(self.pou.unwrap_or(0), i as usize),
                found.place.steps.is_empty(),
            ),
            Base::Program(pou, i) => (
                VarRef::Local(pou.0 as usize, i as usize),
                found.place.steps.is_empty(),
            ),
            Base::This => match (self.current_owner_block(), found.place.steps.first()) {
                (Some(owner), Some(tree::Step::Member(i))) => (
                    VarRef::Local(owner, *i as usize),
                    found.place.steps.len() == 1,
                ),
                _ => {
                    if self.in_constant {
                        return self.not_constant(span, "'THIS' cannot be used here");
                    }
                    return self.load(found, span);
                }
            },
            Base::Io(_) => return self.load(found, span),
        };
        let is_constant = self.variable(var).class == Class::Constant;
        let is_single = matches!(
            self.types.get(found.place.ty),
            Type::Elementary(_) | Type::Text(_) | Type::Enumeration(_)
        );
        if is_constant && is_single && is_direct {
            let value = match self.constant(var, variable.base.span()) {
                Ok(Constant::Single(value)) => value,
                Ok(Constant::Whole) => {
                    return Operand::Bad(self.bug(span, "a constant without its value"));
                }
                Err(reported) => return Operand::Bad(reported),
            };
            return match (found.place.bit, value) {
                (None, value) => Operand::Typed(constant(value, found.place.ty, span)),
                // `w.3` of a constant.
                (Some(bit), Value::Int(value)) => {
                    let value = Value::Bool(value >> bit & 1 == 1);
                    Operand::Typed(constant(value, TypeId::BOOL, span))
                }
                (Some(_), _) => Operand::Bad(self.bug(span, "a bit of something else")),
            };
        }
        if self.in_constant {
            let why = if is_constant {
                "an element or member of a constant can't be used here"
            } else {
                "a variable changes while the program runs"
            };
            return self.not_constant(span, why);
        }
        self.load(found, span)
    }

    fn property_read(&mut self, prop: PropertyAccess<'a>, span: Span) -> Operand {
        if prop.receiver_read_only == Some(Reason::OtherProgram) {
            let message = format!(
                "only its own PROGRAM can use property '{}'",
                prop.prop_name.text
            );
            return Operand::Bad(self.report(codes::NO_SUCH_MEMBER, prop.prop_name.span, message));
        }
        if !self.can_access_member(prop.entry.visibility_block, prop.entry.visibility) {
            let owner = self.pous[prop.entry.visibility_block].name().text.clone();
            let message = format!(
                "property '{}' is {} in '{owner}' and cannot be used from here",
                prop.prop_name.text,
                prop.entry.visibility.text()
            );
            return Operand::Bad(self.report(codes::NO_SUCH_MEMBER, prop.prop_name.span, message));
        }
        let Some(get) = prop.entry.get else {
            let message = format!(
                "property '{}' has no GET and cannot be read",
                prop.prop_name.text
            );
            return Operand::Bad(self.report(codes::NO_SUCH_MEMBER, prop.prop_name.span, message));
        };
        if !self.can_access_member(get.visibility_block, get.visibility) {
            let owner = self.pous[get.visibility_block].name().text.clone();
            let message = format!(
                "GET of property '{}' is {} in '{owner}' and cannot be used from here",
                prop.prop_name.text,
                get.visibility.text()
            );
            return Operand::Bad(self.report(codes::NO_SUCH_MEMBER, prop.prop_name.span, message));
        }
        if prop.is_super && get.is_abstract {
            let message = format!(
                "cannot read ABSTRACT property '{}' through SUPER",
                prop.prop_name.text
            );
            return Operand::Bad(self.report(codes::NOT_CALLABLE, prop.prop_name.span, message));
        }
        if let Err(reported) = prop.entry.ty.known() {
            return Operand::Bad(reported);
        }
        self.mark_used(&prop.receiver);
        let version = self.dispatch_version(
            get.family,
            get.pou,
            prop.receiver_block,
            &prop.receiver,
            prop.is_super,
        );
        self.record_method_call_site(
            get.family,
            get.pou,
            version,
            prop.receiver_block,
            &prop.receiver,
            prop.is_super,
            prop.prop_name.span,
        );
        Operand::Typed(Expression {
            ty: prop.entry.ty,
            kind: ExpressionKind::Call(Box::new(Call {
                target: tree::Target::Method {
                    family: get.family,
                    version,
                    declared: PouId(get.pou as u32),
                    place: prop.receiver,
                },
                arguments: Vec::new(),
                outputs: Vec::new(),
                span,
            })),
            span,
        })
    }

    // Enumerations

    /// `Mode.Auto`, when `Mode` is no variable (R-4.3.3).
    fn dotted_enum_value(&mut self, variable: &'a ast::Variable) -> Option<Operand> {
        let ast::VarBase::Name(base_name) = &variable.base else {
            return None;
        };
        if self.has_value_name(&base_name.text) {
            return None;
        }
        let Some(Item::Type(_)) = self.names.get(&NoCase(&base_name.text)) else {
            return None;
        };
        let (first, rest) = variable.steps.split_first()?;
        let ast::Step::Member(name) = &first.value else {
            return None;
        };
        let value = self.enum_value(base_name, name);
        if let (Some(step), Operand::Typed(_)) = (rest.first(), &value) {
            let message = "a value of an enumeration has no members or bits";
            let reported = self.report(codes::NO_SUCH_MEMBER, step.span, message);
            return Some(Operand::Bad(reported));
        }
        Some(value)
    }

    fn enum_value(&mut self, ty: &'a ast::Name, name: &'a ast::Name) -> Operand {
        let item = match self.item(&ty.text) {
            Ok(item) => item,
            Err(reported) => return Operand::Bad(reported),
        };
        let Some(Item::Type(index)) = item else {
            let message = format!("there is no enumeration '{}'", ty.text);
            return Operand::Bad(self.report(codes::UNDECLARED, ty.span, message));
        };
        let id = match self.type_by_index(index, ty.span) {
            Ok(id) => id,
            Err(reported) => return Operand::Bad(reported),
        };
        let enumeration = match self.types.get(id) {
            Type::Enumeration(enumeration) => enumeration,
            _ => {
                let message = format!("'{}' is not an enumeration", ty.text);
                return Operand::Bad(self.report(codes::TYPE_MISMATCH, ty.span, message));
            }
        };
        let values = &enumeration.values;
        if let Some(position) = enumeration.positions.find(&name.text) {
            let value = Value::Int(values[position].1.into());
            return Operand::Typed(constant(value, id, ty.span.to(name.span)));
        }
        let like = similar(&name.text, values.iter().map(|(value, _)| value.as_str()));
        let help = match like {
            Some(like) => format!("did you mean {}#{like}?", enumeration.name),
            None => {
                let names: Vec<_> = values.iter().take(10).map(|(v, _)| v.as_str()).collect();
                format!("its values are {}", names.join(", "))
            }
        };
        let message = format!("'{}' has no value '{}'", enumeration.name, name.text);
        let reported = self.report(codes::UNDECLARED, name.span, message);
        self.help(help);
        Operand::Bad(reported)
    }

    /// Converts a `FUNCTION_BLOCK` instance (or `THIS`) into an interface value `Link(place)`
    /// (R-18.2.2, R-18.2.7, E0317).
    fn link_instance(&mut self, found: Found, iface_ty: TypeId, span: Span) -> Outcome<Expression> {
        let Type::Interface(iface) = self.types.get(iface_ty) else {
            return Err(self.bug(span, "link_instance for a non-interface type"));
        };
        let (iface_pou, iface_name) = (iface.pou.0 as usize, iface.name.clone());
        let Type::Block(block_pou, block_name) = self.types.get(found.place.ty) else {
            return Err(self.bug(span, "link_instance for a non-block place"));
        };
        let (block_pou, block_name) = (block_pou.0 as usize, block_name.clone());
        if !self.is_subtype(block_pou, iface_pou) {
            return Err(self.report(
                codes::TYPE_MISMATCH,
                span,
                format!("'{block_name}' does not implement interface '{iface_name}'"),
            ));
        }
        if matches!(found.place.base, Base::Program(..))
            || found.read_only == Some(Reason::OtherProgram)
        {
            return Err(self.report(
                codes::BAD_REFERENCE,
                span,
                "an instance in another PROGRAM cannot be assigned to an interface",
            ));
        }
        if found.read_only.is_some() || matches!(found.place.base, Base::Io(_)) {
            return Err(self.report(
                codes::BAD_REFERENCE,
                span,
                "this variable cannot be referenced by an interface",
            ));
        }
        self.mark_used(&found.place);
        Ok(Expression {
            ty: iface_ty,
            kind: ExpressionKind::Link(found.place),
            span,
        })
    }

    /// Turns an `Instance` or `Null` operand into an error when used where only values are allowed.
    fn reject_non_value(&mut self, operand: Operand) -> Operand {
        match operand {
            Operand::Instance(found, span) => {
                let name = self.types.name(found.place.ty);
                let message =
                    format!("an instance of {name} is not a value; use one of its outputs");
                Operand::Bad(self.report(codes::TYPE_MISMATCH, span, message))
            }
            Operand::Null(span) => Operand::Bad(self.report(
                codes::TYPE_MISMATCH,
                span,
                "'NULL' can only be used with an interface",
            )),
            other => other,
        }
    }

    // Operators

    fn unary(&mut self, op: &Node<UnaryOp>, operand: Operand, span: Span) -> Operand {
        let operand = self.reject_non_value(operand);
        let sign = op.value.text();
        let value = match (self.closed(operand), op.value) {
            (Operand::Bad(reported), _) => return Operand::Bad(reported),
            (Operand::Open(_), _) | (Operand::Instance(..), _) | (Operand::Null(_), _) => {
                return Operand::Bad(self.bug(span, "a call without a type"));
            }
            (Operand::Untyped(number), UnaryOp::Not) => {
                let number = untyped_text(number);
                let message =
                    format!("NOT needs a BOOL or a bit string; {number} has no number of bits");
                let reported = self.report(codes::TYPE_MISMATCH, span, message);
                self.help(format!("give it a type, such as WORD#{number}"));
                return Operand::Bad(reported);
            }
            (Operand::Untyped(number), UnaryOp::Plus) => return Operand::Untyped(number),
            (Operand::Untyped(Number::Real(value)), UnaryOp::Minus) => {
                return Operand::Untyped(Number::Real(-value));
            }
            (Operand::Untyped(Number::Int(value)), UnaryOp::Minus) => {
                if -value < UNTYPED.0 {
                    let message = format!("-{value} is below the lowest integer, {}", UNTYPED.0);
                    return Operand::Bad(self.report(codes::OUT_OF_RANGE, span, message));
                }
                return Operand::Untyped(Number::Int(-value));
            }
            (Operand::Typed(value), _) => value,
        };
        let elementary = self.types.elementary(value.ty);
        let ty = value.ty;
        let fits = elementary.is_some_and(|e| match op.value {
            UnaryOp::Not => e == Elementary::Bool || is_bits(e),
            UnaryOp::Plus => is_number(e) || e == Elementary::Time,
            UnaryOp::Minus => {
                is_real(e) || (!is_bits(e) && range(e).is_some_and(|(low, _)| low < 0))
            }
        });
        if !fits {
            let name = self.types.name(ty);
            let message = format!("{sign} can't be used with {name}");
            let reported = self.report(codes::TYPE_MISMATCH, span, message);
            match (elementary, op.value) {
                (Some(e), UnaryOp::Minus) if is_integer(e) => {
                    self.help(format!("{name} has no negative values; convert it first"));
                }
                (Some(e), UnaryOp::Not) if is_integer(e) => {
                    self.help(format!(
                        "convert it to a bit string: {name}_TO_{}",
                        bits_of(e).name()
                    ));
                }
                _ => {}
            }
            return Operand::Bad(reported);
        }
        let kind = match op.value {
            UnaryOp::Plus => return Operand::Typed(value),
            UnaryOp::Minus => ExpressionKind::Negate(Box::new(value)),
            UnaryOp::Not => ExpressionKind::Not(Box::new(value)),
        };
        Operand::Typed(Expression {
            ty,
            kind,
            span: op.span,
        })
    }

    fn binary(
        &mut self,
        left: Operand,
        op: &Node<BinaryOp>,
        right: Operand,
        right_span: Span,
    ) -> Operand {
        let equality = matches!(op.value, BinaryOp::Equal | BinaryOp::NotEqual);
        let (left, right) = if equality {
            (left, right)
        } else {
            (self.reject_non_value(left), self.reject_non_value(right))
        };
        let has_type = |operand: &Operand| matches!(operand, Operand::Typed(_));
        let (left, right) = if has_type(&left) || has_type(&right) {
            (left, right)
        } else {
            // Nothing here gives a call its type.
            (self.closed(left), self.closed(right))
        };
        match (left, right) {
            (Operand::Bad(reported), _) | (_, Operand::Bad(reported)) => Operand::Bad(reported),
            (Operand::Untyped(left), Operand::Untyped(right)) => {
                self.untyped_binary(left, op, right, right_span)
            }
            (left, right) => match op.value {
                BinaryOp::And | BinaryOp::Or | BinaryOp::Xor => {
                    self.logic(left, op, right, right_span)
                }
                BinaryOp::Equal
                | BinaryOp::NotEqual
                | BinaryOp::Less
                | BinaryOp::LessEqual
                | BinaryOp::Greater
                | BinaryOp::GreaterEqual => self.comparison(left, op, right, right_span),
                _ => self.arithmetic(left, op, right, right_span),
            },
        }
    }

    fn untyped_binary(
        &mut self,
        left: Number,
        op: &Node<BinaryOp>,
        right: Number,
        right_span: Span,
    ) -> Operand {
        use std::cmp::Ordering::*;
        let order = left.compare(right);
        let result = match op.value {
            BinaryOp::Equal => order == Equal,
            BinaryOp::NotEqual => order != Equal,
            BinaryOp::Less => order == Less,
            BinaryOp::LessEqual => order != Greater,
            BinaryOp::Greater => order == Greater,
            BinaryOp::GreaterEqual => order != Less,
            BinaryOp::And | BinaryOp::Or | BinaryOp::Xor => {
                let (sign, number) = (op.value.text(), untyped_text(left));
                let message = format!(
                    "{sign} needs BOOL or bit strings; numbers alone have no number of bits"
                );
                let reported = self.report(codes::TYPE_MISMATCH, op.span, message);
                self.help(format!("give one of them a type, such as WORD#{number}"));
                return Operand::Bad(reported);
            }
            BinaryOp::Mod if !matches!((left, right), (Number::Int(_), Number::Int(_))) => {
                return Operand::Bad(self.report(
                    codes::TYPE_MISMATCH,
                    op.span,
                    "MOD needs integers",
                ));
            }
            _ => {
                let (code, span, message) = match left.calculate(operation(op.value), right) {
                    Ok(value) => return Operand::Untyped(value),
                    Err(Why::DivisionByZero) => {
                        (codes::DIVISION_BY_ZERO, right_span, "division by zero")
                    }
                    Err(_) => (
                        codes::OUT_OF_RANGE,
                        op.span,
                        "the result of this calculation is too large",
                    ),
                };
                return Operand::Bad(self.report(code, span, message));
            }
        };
        Operand::Typed(constant(Value::Bool(result), TypeId::BOOL, op.span))
    }

    /// `AND`, `OR` and `XOR`.
    fn logic(
        &mut self,
        left: Operand,
        op: &Node<BinaryOp>,
        right: Operand,
        right_span: Span,
    ) -> Operand {
        let is_bool = |c: &Self, operand: &Operand| match operand {
            Operand::Typed(value) => c.types.elementary(value.ty) == Some(Elementary::Bool),
            _ => false,
        };
        if is_bool(self, &left) && is_bool(self, &right) {
            return self.link(left, op, right, TypeId::BOOL);
        }
        let fits = |c: &Self, operand: &Operand| match operand {
            Operand::Typed(value) => c.types.elementary(value.ty).is_some_and(is_bits),
            other => other.is_untyped_real() == Some(false),
        };
        if fits(self, &left) && fits(self, &right) {
            let (left, right, ty) = match self.unified(left, op, right, right_span) {
                Ok(both) => both,
                Err(reported) => return Operand::Bad(reported),
            };
            return self.link(Operand::Typed(left), op, Operand::Typed(right), ty);
        }
        let (a, b) = (self.operand_name(&left), self.operand_name(&right));
        let sign = op.value.text();
        let message = format!("{sign} needs two BOOL or two bit strings, got {a} and {b}");
        let reported = self.report(codes::TYPE_MISMATCH, op.span, message);
        if is_bool(self, &left) || is_bool(self, &right) {
            self.help("both sides are a BOOL of their own, as in a > 0 AND b > 0");
            return Operand::Bad(reported);
        }
        for operand in [&left, &right] {
            let Operand::Typed(value) = operand else {
                continue;
            };
            if let Some(e) = self.types.elementary(value.ty).filter(|e| is_integer(*e)) {
                self.help(format!(
                    "convert the integer to a bit string: {}_TO_{}",
                    e.name(),
                    bits_of(e).name()
                ));
                break;
            }
        }
        Operand::Bad(reported)
    }

    fn comparison(
        &mut self,
        left: Operand,
        op: &Node<BinaryOp>,
        right: Operand,
        right_span: Span,
    ) -> Operand {
        let equality = matches!(op.value, BinaryOp::Equal | BinaryOp::NotEqual);
        if let (Operand::Typed(value), false) = (&left, equality) {
            let is_comparison = matches!(value.kind, ExpressionKind::Chain { .. });
            if value.ty == TypeId::BOOL && is_comparison {
                let message = "the left side is already the BOOL of another comparison";
                let reported = self.report(codes::TYPE_MISMATCH, op.span, message);
                self.help("write a < b AND b < c");
                return Operand::Bad(reported);
            }
        }
        let is_iface = |operand: &Operand| {
            matches!(operand, Operand::Typed(v) if matches!(self.types.get(v.ty), Type::Interface(_)))
        };
        let is_special = |operand: &Operand| {
            is_iface(operand) || matches!(operand, Operand::Null(_) | Operand::Instance(..))
        };
        if is_special(&left) || is_special(&right) {
            if !equality {
                let (x, y) = (self.operand_name(&left), self.operand_name(&right));
                let message = if is_iface(&left) && is_iface(&right) {
                    format!("values of {x} can only be compared with = and <>")
                } else {
                    format!("{x} can't be compared with {y} using {}", op.value.text())
                };
                return Operand::Bad(self.report(codes::TYPE_MISMATCH, op.span, message));
            }
            return match (left, right) {
                (Operand::Typed(a), Operand::Typed(b))
                    if matches!(
                        (self.types.get(a.ty), self.types.get(b.ty)),
                        (Type::Interface(_), Type::Interface(_))
                    ) =>
                {
                    if a.ty == b.ty {
                        self.link(Operand::Typed(a), op, Operand::Typed(b), TypeId::BOOL)
                    } else if self.types.converts(a.ty, b.ty) {
                        let a = self.converted(a, b.ty);
                        self.link(Operand::Typed(a), op, Operand::Typed(b), TypeId::BOOL)
                    } else if self.types.converts(b.ty, a.ty) {
                        let b = self.converted(b, a.ty);
                        self.link(Operand::Typed(a), op, Operand::Typed(b), TypeId::BOOL)
                    } else {
                        let (x, y) = (self.types.name(a.ty), self.types.name(b.ty));
                        let sign = op.value.text();
                        Operand::Bad(self.report(
                            codes::TYPE_MISMATCH,
                            op.span,
                            format!("{x} can't be compared with {y} using {sign}"),
                        ))
                    }
                }
                (Operand::Typed(a), Operand::Null(nspan))
                    if matches!(self.types.get(a.ty), Type::Interface(_)) =>
                {
                    let b = constant(Value::Int(0), a.ty, nspan);
                    self.link(Operand::Typed(a), op, Operand::Typed(b), TypeId::BOOL)
                }
                (Operand::Null(nspan), Operand::Typed(b))
                    if matches!(self.types.get(b.ty), Type::Interface(_)) =>
                {
                    let a = constant(Value::Int(0), b.ty, nspan);
                    self.link(Operand::Typed(a), op, Operand::Typed(b), TypeId::BOOL)
                }
                (Operand::Typed(a), Operand::Instance(found, ispan))
                    if matches!(self.types.get(a.ty), Type::Interface(_)) =>
                {
                    match self.link_instance(found, a.ty, ispan) {
                        Ok(b) => self.link(Operand::Typed(a), op, Operand::Typed(b), TypeId::BOOL),
                        Err(reported) => Operand::Bad(reported),
                    }
                }
                (Operand::Instance(found, ispan), Operand::Typed(b))
                    if matches!(self.types.get(b.ty), Type::Interface(_)) =>
                {
                    match self.link_instance(found, b.ty, ispan) {
                        Ok(a) => self.link(Operand::Typed(a), op, Operand::Typed(b), TypeId::BOOL),
                        Err(reported) => Operand::Bad(reported),
                    }
                }
                (left, right) => {
                    let (x, y) = (self.operand_name(&left), self.operand_name(&right));
                    let sign = op.value.text();
                    Operand::Bad(self.report(
                        codes::TYPE_MISMATCH,
                        op.span,
                        format!("{x} can't be compared with {y} using {sign}"),
                    ))
                }
            };
        }
        if let (Operand::Typed(a), Operand::Typed(b)) = (&left, &right) {
            let same = a.ty == b.ty;
            let fits = match (self.types.get(a.ty), self.types.get(b.ty)) {
                (Type::Text(_), Type::Text(_)) => true,
                (Type::Enumeration(_), Type::Enumeration(_)) => same && equality,
                (Type::Elementary(Elementary::Bool), _) => same && equality,
                (Type::Elementary(Elementary::Time), _) => same,
                _ => false,
            };
            if fits {
                return self.link(left, op, right, TypeId::BOOL);
            }
            let sign = op.value.text();
            let (x, y) = (self.types.name(a.ty), self.types.name(b.ty));
            let single = |ty: &Type| {
                matches!(
                    ty,
                    Type::Enumeration(_) | Type::Elementary(Elementary::Bool)
                )
            };
            let message = if same && !equality && single(self.types.get(a.ty)) {
                Some(format!("values of {x} can only be compared with = and <>"))
            } else if matches!(
                self.types.get(a.ty),
                Type::Structure(_) | Type::Array { .. }
            ) {
                Some(format!(
                    "{x} can't be compared as a whole; compare the members or elements"
                ))
            } else if self.numeric(a.ty) && self.numeric(b.ty) {
                None
            } else {
                Some(format!("{x} can't be compared with {y} using {sign}"))
            };
            if let Some(message) = message {
                return Operand::Bad(self.report(codes::TYPE_MISMATCH, op.span, message));
            }
        }
        let (left, right, _) = match self.unified(left, op, right, right_span) {
            Ok(both) => both,
            Err(reported) => return Operand::Bad(reported),
        };
        self.link(
            Operand::Typed(left),
            op,
            Operand::Typed(right),
            TypeId::BOOL,
        )
    }

    fn arithmetic(
        &mut self,
        left: Operand,
        op: &Node<BinaryOp>,
        right: Operand,
        right_span: Span,
    ) -> Operand {
        let is_time = |c: &Self, operand: &Operand| match operand {
            Operand::Typed(value) => c.types.elementary(value.ty) == Some(Elementary::Time),
            _ => false,
        };
        if is_time(self, &left) || is_time(self, &right) {
            return self.time_arithmetic(left, op, right, right_span);
        }
        // Bit strings, BOOL and everything else that isn't a number.
        for operand in [&left, &right] {
            let Operand::Typed(value) = operand else {
                continue;
            };
            let elementary = self.types.elementary(value.ty);
            if elementary.is_some_and(is_number) {
                continue;
            }
            let (sign, name) = (op.value.text(), self.types.name(value.ty));
            let message = format!("{sign} can't be used with {name}");
            let reported = self.report(codes::TYPE_MISMATCH, op.span, message);
            match (elementary, self.types.get(value.ty)) {
                (Some(e), _) if is_bits(e) => {
                    let help = format!("convert it to a number: {name}_TO_{}", number_of(e).name());
                    self.help(help);
                }
                (_, Type::Text(_)) if op.value == BinaryOp::Plus => {
                    self.help("join strings with CONCAT(a, b)");
                }
                (_, Type::Enumeration(_)) => self.help(format!("{name}_TO_INT gives its number")),
                _ => {}
            }
            return Operand::Bad(reported);
        }
        let (left, right, ty) = match self.unified(left, op, right, right_span) {
            Ok(both) => both,
            Err(reported) => return Operand::Bad(reported),
        };
        let Some(elementary) = self.types.elementary(ty) else {
            return Operand::Bad(self.bug(op.span, "a number of no type"));
        };
        if op.value == BinaryOp::Mod && !is_integer(elementary) {
            let message = format!("MOD needs integers, not {}", elementary.name());
            return Operand::Bad(self.report(codes::TYPE_MISMATCH, op.span, message));
        }
        if op.value == BinaryOp::Power {
            let Some(real) = as_real(elementary) else {
                let name = elementary.name();
                let message =
                    format!("** calculates in REAL or LREAL, and {name} doesn't fit in either");
                let reported = self.report(codes::TYPE_MISMATCH, op.span, message);
                self.help(format!("convert it: {name}_TO_LREAL"));
                return Operand::Bad(reported);
            };
            let ty = TypeId::of(real);
            let (left, right) = (self.converted(left, ty), self.converted(right, ty));
            return self.link(Operand::Typed(left), op, Operand::Typed(right), ty);
        }
        let divides = matches!(op.value, BinaryOp::Divide | BinaryOp::Mod);
        if divides && is_integer(elementary) {
            if let Err(reported) = self.check_divisor(&right, right_span) {
                return Operand::Bad(reported);
            }
        }
        self.link(Operand::Typed(left), op, Operand::Typed(right), ty)
    }

    /// R-6.4.6.
    fn check_divisor(&mut self, right: &Expression, span: Span) -> Outcome<()> {
        if integer_value(&self.types, right) == Some(0) {
            return Err(self.report(codes::DIVISION_BY_ZERO, span, "division by zero"));
        }
        Ok(())
    }

    /// Chapter 6.5. One of the operands is a TIME.
    fn time_arithmetic(
        &mut self,
        left: Operand,
        op: &Node<BinaryOp>,
        right: Operand,
        right_span: Span,
    ) -> Operand {
        #[derive(Clone, Copy, PartialEq)]
        enum Side {
            Time,
            Integer,
            Real,
            Other,
        }
        let side = |c: &Self, operand: &Operand| match operand {
            Operand::Typed(value) => match c.types.elementary(value.ty) {
                Some(Elementary::Time) => Side::Time,
                Some(e) if e == Elementary::Lint || converts(e, Elementary::Lint) => Side::Integer,
                Some(e) if is_real(e) => Side::Real,
                _ => Side::Other,
            },
            other => match other.is_untyped_real() {
                Some(true) => Side::Real,
                Some(false) => Side::Integer,
                None => Side::Other,
            },
        };
        let (a, b) = (side(self, &left), side(self, &right));
        let operation = match (a, op.value, b) {
            (Side::Time, BinaryOp::Plus, Side::Time) => Operation::Add,
            (Side::Time, BinaryOp::Minus, Side::Time) => Operation::Subtract,
            (Side::Time, BinaryOp::Times, Side::Integer)
            | (Side::Integer, BinaryOp::Times, Side::Time) => Operation::Multiply,
            (Side::Time, BinaryOp::Divide, Side::Integer) => Operation::Divide,
            (Side::Time, BinaryOp::Times, Side::Real) => Operation::TimeTimesReal,
            (Side::Real, BinaryOp::Times, Side::Time) => Operation::RealTimesTime,
            (Side::Time, BinaryOp::Divide, Side::Real) => Operation::TimeByReal,
            _ => {
                let (x, y) = (self.operand_name(&left), self.operand_name(&right));
                let sign = op.value.text();
                let message = format!("{sign} can't be used with {x} and {y}");
                let reported = self.report(codes::TYPE_MISMATCH, op.span, message);
                match (a, op.value, b) {
                    (Side::Time, BinaryOp::Divide, Side::Time) => {
                        self.help("TIME_TO_LREAL(a) / TIME_TO_LREAL(b) gives the ratio");
                    }
                    (_, BinaryOp::Plus | BinaryOp::Minus, _) => {
                        self.help("write a time with its unit, such as T#5ms");
                    }
                    _ => {}
                }
                return Operand::Bad(reported);
            }
        };
        let number = |c: &mut Self, operand: Operand, side: Side, span| match (operand, side) {
            (Operand::Typed(value), Side::Integer) => Ok(c.converted(value, TypeId::LINT)),
            (Operand::Typed(value), Side::Real) => Ok(c.converted(value, TypeId::LREAL)),
            (Operand::Typed(value), _) => Ok(value),
            (untyped, Side::Integer) => c.given(untyped, Elementary::Lint, span),
            (untyped, _) => c.given(untyped, Elementary::Lreal, span),
        };
        let left = number(self, left, a, op.span);
        let right = number(self, right, b, right_span);
        let (left, right) = match (left, right) {
            (Ok(left), Ok(right)) => (left, right),
            (Err(reported), _) | (_, Err(reported)) => return Operand::Bad(reported),
        };
        if operation == Operation::Divide {
            if let Err(reported) = self.check_divisor(&right, right_span) {
                return Operand::Bad(reported);
            }
        }
        self.linked(left, operation, right, TypeId::TIME, op.span)
    }

    /// Both operands in their common type (R-6.2.4 to R-6.2.6, R-6.3.1). At most one is
    /// untyped, and the others are numbers or bit strings, or else it is an error.
    fn unified(
        &mut self,
        left: Operand,
        op: &Node<BinaryOp>,
        right: Operand,
        right_span: Span,
    ) -> Outcome<(Expression, Expression, TypeId)> {
        match (left, right) {
            (Operand::Typed(left), Operand::Typed(right)) => {
                let types = (
                    self.types.elementary(left.ty),
                    self.types.elementary(right.ty),
                );
                let common = match types {
                    (Some(a), Some(b)) => common(a, b),
                    _ => None,
                };
                let Some(common) = common else {
                    let (a, b) = (self.types.name(left.ty), self.types.name(right.ty));
                    let sign = op.value.text();
                    let message = format!("{sign} can't join {a} and {b}: no type holds both");
                    let reported = self.report(codes::TYPE_MISMATCH, op.span, message);
                    if let (Some(a), Some(b)) = types {
                        self.join_help(a, b);
                    }
                    return Err(reported);
                };
                let ty = TypeId::of(common);
                Ok((self.converted(left, ty), self.converted(right, ty), ty))
            }
            (Operand::Typed(left), number) => {
                let (left, number) = self.joined(left, number, right_span)?;
                let ty = left.ty;
                Ok((left, number, ty))
            }
            (number, Operand::Typed(right)) => {
                let (right, number) = self.joined(right, number, op.span)?;
                let ty = right.ty;
                Ok((number, right, ty))
            }
            _ => Err(self.bug(op.span, "two operands without a type")),
        }
    }

    fn join_help(&mut self, a: Elementary, b: Elementary) {
        let to = |from: Elementary, to: Elementary| {
            let sides = (Side::Elementary(from), Side::Elementary(to));
            conversion_exists(sides.0, sides.1).then(|| format!("{}_TO_{}", from.name(), to.name()))
        };
        if let Some(name) = to(a, b).or_else(|| to(b, a)) {
            self.help(format!("convert one of them, for example with {name}"));
        }
    }

    /// A value and something untyped next to it, both in the type of the operation.
    fn joined(
        &mut self,
        value: Expression,
        number: Operand,
        span: Span,
    ) -> Outcome<(Expression, Expression)> {
        let elementary = self.types.elementary(value.ty);
        let is_real_number = match (number.is_untyped_real(), &number) {
            (Some(is_real), _) => is_real,
            (None, Operand::Bad(reported)) => return Err(*reported),
            (None, _) => return Err(self.bug(span, "a number that has a type")),
        };
        match elementary {
            Some(e) if is_real_number && is_integer(e) => {
                let Some(real) = as_real(e) else {
                    let text = self.operand_name(&number);
                    let name = e.name();
                    let message =
                        format!("{name} and {text} can't be joined: {name} doesn't fit in LREAL");
                    let reported = self.report(codes::TYPE_MISMATCH, span, message);
                    self.help(format!("convert it: {name}_TO_LREAL"));
                    return Err(reported);
                };
                let number = self.given(number, real, span)?;
                Ok((self.converted(value, TypeId::of(real)), number))
            }
            Some(e) if is_number(e) || (is_bits(e) && !is_real_number) => {
                let number = self.given(number, e, span)?;
                Ok((value, number))
            }
            _ => {
                let name = self.types.name(value.ty);
                let text = self.operand_name(&number);
                let message = format!("{name} and {text} can't be used together");
                let reported = self.report(codes::TYPE_MISMATCH, span, message);
                if elementary == Some(Elementary::Bool) {
                    self.help("the values of BOOL are TRUE and FALSE");
                }
                Err(reported)
            }
        }
    }

    /// Something untyped as a value of `ty`.
    fn given(&mut self, operand: Operand, ty: Elementary, span: Span) -> Outcome<Expression> {
        match operand {
            Operand::Untyped(number) => self.fitted(number, ty, span),
            Operand::Open(call) => self.close(*call, TypeId::of(ty)),
            Operand::Bad(reported) => Err(reported),
            Operand::Typed(_) | Operand::Instance(..) | Operand::Null(_) => {
                Err(self.bug(span, "a value that has a type already"))
            }
        }
    }

    /// Gives a call its own type, where nothing else does (R-6.2.11).
    fn closed(&mut self, operand: Operand) -> Operand {
        match operand {
            Operand::Open(call) => Operand::of(self.close_alone(*call)),
            other => other,
        }
    }

    /// An untyped number as a value of `ty`. It must fit; an untyped real only fits a real.
    fn fitted(&mut self, number: Number, ty: Elementary, span: Span) -> Outcome<Expression> {
        let value = match (number, ty) {
            (Number::Int(value), Elementary::Real) => Some(Value::Real(value as f32)),
            (Number::Int(value), Elementary::Lreal) => Some(Value::Lreal(value as f64)),
            (Number::Real(value), Elementary::Real) => {
                let value = value as f32;
                value.is_finite().then_some(Value::Real(value))
            }
            (Number::Real(value), Elementary::Lreal) => Some(Value::Lreal(value)),
            (Number::Int(value), _) => {
                let fits = range(ty).is_some_and(|(low, high)| (low..=high).contains(&value));
                fits.then_some(Value::Int(value))
            }
            (Number::Real(_), _) => None,
        };
        if let Some(value) = value {
            return Ok(constant(value, TypeId::of(ty), span));
        }
        let (text, name) = (untyped_text(number), ty.name());
        let message = match range(ty) {
            Some((low, high)) => {
                format!("{text} doesn't fit {name}, which goes from {low} to {high}")
            }
            None => format!("{text} doesn't fit {name}"),
        };
        let reported = self.report(codes::OUT_OF_RANGE, span, message);
        if let (Number::Int(value), true) = (number, is_number(ty)) {
            let larger = default_integer(value);
            // With ULINT and a number below 0, for example, that would be the next error.
            if common(ty, larger).is_some() {
                let larger = larger.name();
                self.help(format!("to calculate in {larger}, write {larger}#{text}"));
            }
        } else if let (Number::Int(value), true) = (number, is_bits(ty)) {
            let larger = [Elementary::Word, Elementary::Dword, Elementary::Lword]
                .into_iter()
                .find(|ty| range(*ty).is_some_and(|(low, high)| (low..=high).contains(&value)));
            if let Some(larger) = larger {
                self.help(format!("to use more bits, write {}#{text}", larger.name()));
            }
        }
        Err(reported)
    }

    /// A conversion that happens by itself and is allowed.
    pub(super) fn converted(&mut self, value: Expression, ty: TypeId) -> Expression {
        if value.ty == ty {
            return value;
        }
        let span = value.span;
        Expression {
            ty,
            kind: ExpressionKind::Convert(Box::new(value)),
            span,
        }
    }

    fn link(&mut self, left: Operand, op: &Node<BinaryOp>, right: Operand, ty: TypeId) -> Operand {
        match (left, right) {
            (Operand::Typed(left), Operand::Typed(right)) => {
                self.linked(left, operation(op.value), right, ty, op.span)
            }
            _ => Operand::Bad(self.bug(op.span, "an operand without a type")),
        }
    }

    /// Adds an operation behind a value.
    fn linked(
        &mut self,
        left: Expression,
        op: Operation,
        right: Expression,
        ty: TypeId,
        span: Span,
    ) -> Operand {
        let link = Link {
            op,
            right,
            ty,
            span,
        };
        let kind = match left.kind {
            ExpressionKind::Chain { first, mut rest } => {
                rest.push(link);
                ExpressionKind::Chain { first, rest }
            }
            kind => ExpressionKind::Chain {
                first: Box::new(Expression { kind, ..left }),
                rest: vec![link],
            },
        };
        Operand::Typed(Expression { ty, kind, span })
    }

    fn numeric(&self, ty: TypeId) -> bool {
        self.types
            .elementary(ty)
            .is_some_and(|e| is_number(e) || is_bits(e))
    }

    pub(super) fn operand_name(&self, operand: &Operand) -> String {
        match operand {
            Operand::Typed(value) => self.types.name(value.ty),
            Operand::Untyped(number) => format!("the number {}", untyped_text(*number)),
            Operand::Open(call) => format!("a number from {}", call.name()),
            Operand::Instance(found, _) => {
                format!("an instance of {}", self.types.name(found.place.ty))
            }
            Operand::Null(_) => "NULL".to_string(),
            Operand::Bad(_) => "a value with an error".to_string(),
        }
    }

    // What is needed at a place

    /// A value for something of type `ty`, as in an assignment (R-7.2.1).
    pub(super) fn assigned(
        &mut self,
        operand: Operand,
        ty: TypeId,
        span: Span,
    ) -> Outcome<Expression> {
        let ty = ty.known()?;
        let elementary = self.types.elementary(ty);
        match operand {
            Operand::Bad(reported) => Err(reported),
            Operand::Null(nspan) => {
                if matches!(self.types.get(ty), Type::Interface(_)) {
                    return Ok(constant(Value::Int(0), ty, nspan));
                }
                let name = self.types.name(ty);
                Err(self.report(
                    codes::TYPE_MISMATCH,
                    span,
                    format!("expected {name}, got NULL"),
                ))
            }
            Operand::Instance(found, ispan) => {
                if matches!(self.types.get(ty), Type::Interface(_)) {
                    return self.link_instance(found, ty, ispan);
                }
                let name = self.types.name(found.place.ty);
                let message =
                    format!("an instance of {name} is not a value; use one of its outputs");
                Err(self.report(codes::TYPE_MISMATCH, ispan, message))
            }
            Operand::Untyped(_) | Operand::Open(_) => {
                let is_real_number = operand.is_untyped_real() == Some(true);
                let fits = elementary.is_some_and(|e| {
                    is_real(e) || (!is_real_number && (is_number(e) || is_bits(e)))
                });
                if let (true, Some(e)) = (fits, elementary) {
                    return self.given(operand, e, span);
                }
                let (got, name) = (self.operand_name(&operand), self.types.name(ty));
                let message = format!("expected {name}, got {got}");
                let reported = self.report(codes::TYPE_MISMATCH, span, message);
                let Operand::Untyped(number) = operand else {
                    return Err(reported);
                };
                let text = untyped_text(number);
                match (elementary, self.types.get(ty), number) {
                    (Some(Elementary::Bool), ..) => self.help("write TRUE or FALSE"),
                    (Some(Elementary::Time), ..) => {
                        self.help(format!("write a unit, such as T#{text}ms"))
                    }
                    (Some(_), _, Number::Real(_)) => {
                        self.help(format!(
                            "round it with LREAL_TO_{name}, or write a whole number"
                        ));
                    }
                    (_, Type::Text(_), _) => {
                        self.help(format!("a string stands in quotes: '{text}'"))
                    }
                    (_, Type::Enumeration(enumeration), _) => {
                        let first = enumeration.values.first().map_or("", |(name, _)| name);
                        let help = format!("write one of its values, such as {name}#{first}");
                        self.help(help);
                    }
                    _ => {}
                }
                Err(reported)
            }
            Operand::Typed(value) => {
                if self.types.converts(value.ty, ty) {
                    return Ok(self.converted(value, ty));
                }
                let (from, to) = (self.types.name(value.ty), self.types.name(ty));
                let message = format!("{from} doesn't convert to {to} by itself");
                let reported = self.report(codes::TYPE_MISMATCH, span, message);
                match self.untyped_argument(&value) {
                    // `i := SEL(b, 1, 2) * 10` with an INT.
                    Some(number) if self.types.converts(ty, value.ty) => {
                        self.help(format!("give one of the numbers this type: {to}#{number}"));
                    }
                    _ => self.conversion_help(value.ty, ty),
                }
                Err(reported)
            }
        }
    }

    /// A number in the arguments of a standard function that gave the function its type.
    fn untyped_argument(&self, value: &Expression) -> Option<i128> {
        let arguments = match &value.kind {
            ExpressionKind::Standard { arguments, .. } => arguments,
            ExpressionKind::Negate(inner) => return self.untyped_argument(inner),
            ExpressionKind::Chain { first, .. } => return self.untyped_argument(first),
            _ => return None,
        };
        arguments
            .iter()
            .rev()
            .find_map(|argument| match argument.kind {
                ExpressionKind::Const(Value::Int(number)) if argument.ty == value.ty => {
                    Some(number)
                }
                _ => None,
            })
    }

    pub(super) fn conversion_help(&mut self, from: TypeId, to: TypeId) {
        let side = |ty: &Type| match ty {
            Type::Elementary(e) => Some(Side::Elementary(*e)),
            Type::Text(_) => Some(Side::Text),
            _ => None,
        };
        let sides = (side(self.types.get(from)), side(self.types.get(to)));
        let help = match (self.types.get(from), self.types.get(to), sides) {
            (_, _, (Some(a), Some(b))) if conversion_exists(a, b) => {
                format!("use {}_TO_{}", a.name(), b.name())
            }
            (Type::Elementary(e), Type::Elementary(Elementary::Bool), _) if is_real(*e) => {
                "compare it, as in x <> 0.0".to_string()
            }
            (Type::Elementary(Elementary::Bool), Type::Elementary(e), _) if is_real(*e) => {
                "use SEL(x, 0.0, 1.0)".to_string()
            }
            (Type::Enumeration(enumeration), Type::Elementary(e), _) if is_integer(*e) => {
                format!("{}_TO_INT gives its number", enumeration.name)
            }
            (Type::Elementary(e), Type::Enumeration(_), _) if is_integer(*e) => {
                "use CASE to choose a value of the enumeration".to_string()
            }
            _ => return,
        };
        self.help(help);
    }

    /// A value where no type is needed (R-6.2.11).
    pub(super) fn defaulted(&mut self, operand: Operand, span: Span) -> Outcome<Expression> {
        match operand {
            Operand::Bad(reported) => Err(reported),
            Operand::Typed(value) => Ok(value),
            Operand::Instance(found, ispan) => {
                let name = self.types.name(found.place.ty);
                let message =
                    format!("an instance of {name} is not a value; use one of its outputs");
                Err(self.report(codes::TYPE_MISMATCH, ispan, message))
            }
            Operand::Null(nspan) => Err(self.report(
                codes::TYPE_MISMATCH,
                nspan,
                "'NULL' can only be used with an interface",
            )),
            Operand::Open(call) => self.close_alone(*call),
            Operand::Untyped(Number::Real(value)) => {
                Ok(constant(Value::Lreal(value), TypeId::LREAL, span))
            }
            Operand::Untyped(Number::Int(value)) => {
                let ty = TypeId::of(default_integer(value));
                Ok(constant(Value::Int(value), ty, span))
            }
        }
    }

    /// An integer of any type.
    pub(super) fn integer(&mut self, operand: Operand, span: Span) -> Outcome<Expression> {
        let value = self.defaulted(operand, span)?;
        if self.types.elementary(value.ty).is_some_and(is_integer) {
            return Ok(value);
        }
        let message = format!("expected an integer, got {}", self.types.name(value.ty));
        Err(self.report(codes::TYPE_MISMATCH, span, message))
    }

    /// The condition of an IF or loop.
    pub(super) fn condition(&mut self, node: &'a Node<Expr>, word: &str) -> Outcome<Expression> {
        let operand = self.expression(node);
        let name = match &operand {
            Operand::Bad(reported) => return Err(*reported),
            Operand::Typed(value) if value.ty == TypeId::BOOL => {
                return self.assigned(operand, TypeId::BOOL, node.span);
            }
            other => self.operand_name(other),
        };
        let message = format!("{word} needs a BOOL, got {name}");
        let reported = self.report(codes::TYPE_MISMATCH, node.span, message);
        self.help("compare it, as in x > 0");
        Err(reported)
    }

    /// An index of an array: a LINT (R-4.5.3).
    pub(super) fn index(
        &mut self,
        node: &'a Node<Expr>,
        (low, high): (i32, i32),
    ) -> Outcome<Expression> {
        // The index of an array may be a variable, also where the array is.
        let operand = self.expression(node);
        let value = self.integer(operand, node.span)?;
        if value.ty == TypeId::of(Elementary::Ulint) {
            let message = "an index can't be ULINT, which has values above every index";
            let reported = self.report(codes::TYPE_MISMATCH, node.span, message);
            self.help("use ULINT_TO_LINT");
            return Err(reported);
        }
        if let Some(index) = integer_value(&self.types, &value) {
            if !(i128::from(low)..=i128::from(high)).contains(&index) {
                let message = format!(
                    "the index {index} is outside the array, which goes from {low} to {high}"
                );
                return Err(self.report(codes::OUT_OF_RANGE, node.span, message));
            }
        }
        Ok(self.converted(value, TypeId::LINT))
    }

    /// Why something can't be written, as a message.
    pub(super) fn reason_text(&self, reason: Reason, name: &str) -> String {
        match reason {
            Reason::Constant => format!("'{name}' is a constant and never changes"),
            Reason::OwnInput => {
                format!("'{name}' is an input of this POU, which can only read it; use a variable of its own")
            }
            Reason::Input => format!("'{name}' is an input %I and can't be written"),
            Reason::BlockOutput => {
                format!("'{name}' is an output of an instance; only the block itself writes it")
            }
            Reason::OtherProgram => {
                format!("'{name}' belongs to another PROGRAM; only that PROGRAM can write it")
            }
        }
    }

    pub(super) fn place_type(place: &Place) -> TypeId {
        if place.bit.is_some() {
            TypeId::BOOL
        } else {
            place.ty
        }
    }
}

/// DINT, or the first type in which the number fits (R-6.2.11).
pub(super) fn default_integer(value: i128) -> Elementary {
    let fits =
        |ty: &Elementary| range(*ty).is_some_and(|(low, high)| (low..=high).contains(&value));
    [Elementary::Dint, Elementary::Lint]
        .into_iter()
        .find(fits)
        .unwrap_or(Elementary::Ulint)
}

/// The bit string with as many bits as an integer.
fn bits_of(ty: Elementary) -> Elementary {
    match ty.size() {
        1 => Elementary::Byte,
        2 => Elementary::Word,
        4 => Elementary::Dword,
        _ => Elementary::Lword,
    }
}

/// The integer with as many bits as a bit string.
fn number_of(ty: Elementary) -> Elementary {
    match ty.size() {
        1 => Elementary::Usint,
        2 => Elementary::Uint,
        4 => Elementary::Udint,
        _ => Elementary::Ulint,
    }
}

fn operation(op: BinaryOp) -> Operation {
    match op {
        BinaryOp::Power => Operation::Power,
        BinaryOp::Times => Operation::Multiply,
        BinaryOp::Divide => Operation::Divide,
        BinaryOp::Mod => Operation::Mod,
        BinaryOp::Plus => Operation::Add,
        BinaryOp::Minus => Operation::Subtract,
        BinaryOp::Less => Operation::Less,
        BinaryOp::Greater => Operation::Greater,
        BinaryOp::LessEqual => Operation::LessEqual,
        BinaryOp::GreaterEqual => Operation::GreaterEqual,
        BinaryOp::Equal => Operation::Equal,
        BinaryOp::NotEqual => Operation::NotEqual,
        BinaryOp::And => Operation::And,
        BinaryOp::Xor => Operation::Xor,
        BinaryOp::Or => Operation::Or,
    }
}
