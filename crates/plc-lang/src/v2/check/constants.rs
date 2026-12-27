//! Constants and start values (chapters 3.2 and 3.3).

use std::sync::Arc;

use super::*;
use crate::v2::ast::{Expr, StartItem, TypeExpr};
use crate::v2::consts::{evaluate, Failure, Why};
use crate::v2::types::Type;
use crate::v2::MAX_CONSTANT_DEPTH;

impl<'a> Checker<'a, '_> {
    /// The value of a constant that is a single value. Reports its errors when it is needed for
    /// the first time.
    pub(super) fn constant(&mut self, var: VarRef) -> Option<Value> {
        let info = self.variable(var);
        let (file, declaration, ty) = (info.file, info.declaration?, info.ty);
        match &info.value {
            Lazy::Done(value) => {
                let value = value.clone();
                self.constants_met = self.constants_met.max(self.variable(var).depth);
                return value;
            }
            // The caller knows the place, and reports it.
            Lazy::Busy => return None,
            Lazy::NotYet => {}
        }
        // A constant can be needed before the types of the variables are known: in a type.
        let ty = if ty == TypeId::UNKNOWN {
            self.constant_type(var)
        } else {
            ty
        };
        self.variable_mut(var).value = Lazy::Busy;
        self.constant_depth += 1;
        let met = std::mem::take(&mut self.constants_met);
        let pou = self.pou_of(var);
        let start = self.elsewhere(file, pou, |c| {
            if declaration.start.is_none() && !c.type_has_start(&declaration.ty) {
                let name = c.variable(var).name;
                let message = format!(
                    "the constant '{}' has no value; add := and a value",
                    name.text
                );
                c.report(codes::NOT_CONSTANT, name.span, message);
                return Start::Default;
            }
            let start = c.declared_start(declaration, ty);
            if c.constants_met + 1 > MAX_CONSTANT_DEPTH {
                c.constants_too_deep(c.variable(var).name.span);
                c.constants_met = 0;
                return Start::Default;
            }
            start
        });
        self.constant_depth -= 1;
        let depth = self.constants_met + 1;
        self.constants_met = met.max(depth);
        let value = match &start {
            Start::Value(value) => Some(value.clone()),
            _ => None,
        };
        let info = self.variable_mut(var);
        info.depth = depth;
        info.start = start;
        info.value = Lazy::Done(value.clone());
        value
    }

    /// The type of a constant that is needed before the variables of its POU have types. Its
    /// errors come when the variable gets its type.
    pub(super) fn constant_type(&mut self, var: VarRef) -> TypeId {
        let info = self.variable(var);
        let (file, Some(declaration)) = (info.file, info.declaration) else {
            return TypeId::UNKNOWN;
        };
        let pou = self.pou_of(var);
        let before = self.problems.len();
        let ty = self.elsewhere(file, pou, |c| c.type_of(&declaration.ty));
        self.problems.truncate(before);
        ty
    }

    fn pou_of(&self, var: VarRef) -> Option<usize> {
        match var {
            VarRef::Global(_) => None,
            VarRef::Local(pou, _) => Some(pou),
        }
    }

    pub(super) fn constants_too_deep(&mut self, span: Span) {
        let message =
            format!("more than {MAX_CONSTANT_DEPTH} constants that need each other in a row");
        self.report(codes::NESTED_TOO_DEEP, span, message);
    }

    pub(super) fn report_constant(&mut self, (why, span): Failure, whole: Span) {
        let (code, message) = match why {
            Why::NotConstant => (codes::NOT_CONSTANT, "this must be a constant"),
            Why::OutOfRange => (
                codes::OUT_OF_RANGE,
                "the result of this calculation doesn't fit its type",
            ),
            Why::DivisionByZero => (codes::DIVISION_BY_ZERO, "division by zero"),
        };
        let span = if span == Span::default() { whole } else { span };
        self.report(code, span, message);
    }

    /// A constant integer of any type: a bound, a length, a number of an enumeration.
    pub(super) fn constant_integer(&mut self, node: &'a Node<Expr>) -> Option<i128> {
        let before = std::mem::replace(&mut self.in_constant, true);
        let operand = self.expression(node);
        self.in_constant = before;
        let value = self.integer(operand, node.span)?;
        match evaluate(&self.types, &value) {
            Ok(Value::Int(value)) => Some(value),
            Ok(_) => None,
            Err(failure) => {
                self.report_constant(failure, node.span);
                None
            }
        }
    }

    /// A start value for something of type `ty`, which `node` declares.
    pub(super) fn start_value(
        &mut self,
        start: &'a Node<ast::Start>,
        ty: TypeId,
        node: &'a Node<TypeExpr>,
    ) -> Start {
        if ty == TypeId::UNKNOWN {
            // Names in it can still be wrong, but nobody knows what they should be.
            return Start::Default;
        }
        match &start.value {
            ast::Start::Bad => Start::Default,
            ast::Start::Value(value) => {
                let is_single = matches!(
                    self.types.get(ty),
                    Type::Elementary(_) | Type::Text(_) | Type::Enumeration(_)
                );
                if !is_single {
                    let form = match self.types.get(ty) {
                        Type::Array { .. } => "an array has a list of values: [1, 2, 3(0)]",
                        Type::Structure(_) => "a structure has names and values: (A := 1, B := 2)",
                        _ => "an instance has names and values of inputs: (PT := T#5s)",
                    };
                    self.report(codes::BAD_START_VALUE, start.span, form);
                    return Start::Default;
                }
                self.single_start(value, start.span, ty)
            }
            ast::Start::List(items) => self.start_list(start.span, items, ty, node),
            ast::Start::Members(members) => self.start_members(start.span, members, ty),
        }
    }

    fn single_start(&mut self, value: &'a Expr, span: Span, ty: TypeId) -> Start {
        let before = std::mem::replace(&mut self.in_constant, true);
        let operand = self.expression_value(value, span);
        self.in_constant = before;
        let Some(value) = self.assigned(operand, ty, span) else {
            return Start::Default;
        };
        match evaluate(&self.types, &value) {
            Ok(value) => Start::Value(value),
            Err(failure) => {
                self.report_constant(failure, span);
                Start::Default
            }
        }
    }

    /// `[1, 3(0)]` (R-3.3.3, R-3.3.4).
    fn start_list(
        &mut self,
        span: Span,
        items: &'a [StartItem],
        ty: TypeId,
        node: &'a Node<TypeExpr>,
    ) -> Start {
        let Type::Array { bounds, element } = self.types.get(ty) else {
            let message = format!("a list is for an array; this is {}", self.types.name(ty));
            self.report(codes::BAD_START_VALUE, span, message);
            return Start::Default;
        };
        let (room, element) = (TypeTable::elements(bounds), *element);
        let Some(element_node) = self.element_type(node) else {
            return Start::Default;
        };
        let mut used: u64 = 0;
        let mut result = Vec::with_capacity(items.len());
        for item in items {
            let count = match &item.count {
                None => 1,
                Some(count) => {
                    let Some(value) = self.constant_integer(count) else {
                        return Start::Default;
                    };
                    if value < 1 {
                        let message =
                            format!("a value can be repeated 1 time or more, not {value}");
                        self.report(codes::OUT_OF_RANGE, count.span, message);
                        return Start::Default;
                    }
                    u64::try_from(value).unwrap_or(u64::MAX)
                }
            };
            used = used.saturating_add(count);
            if used > room {
                let message = format!("the array has {room} elements; this list has more");
                self.report(codes::BAD_START_VALUE, item.value.span, message);
                return Start::Default;
            }
            let value = self.start_value(&item.value, element, element_node);
            // It fits: `used` is at most the size of an array that fits in the memory.
            result.push((count as u32, value));
        }
        if used < room {
            match self.default_start(element_node, element) {
                Start::Default => {}
                rest => result.push(((room - used) as u32, rest)),
            }
        }
        Start::List(result.into())
    }

    /// `(Run := TRUE)` for a structure (R-3.3.5) or an instance (R-3.3.6).
    fn start_members(
        &mut self,
        span: Span,
        members: &'a [(ast::Name, Node<ast::Start>)],
        ty: TypeId,
    ) -> Start {
        let is_known = matches!(
            self.types.get(ty),
            Type::Structure(_) | Type::Block(..) | Type::StandardBlock(_)
        );
        if !is_known {
            let name = self.types.name(ty);
            let message =
                format!("names and values are for a structure or instance; this is {name}");
            self.report(codes::BAD_START_VALUE, span, message);
            return Start::Default;
        }
        let mut seen: HashSet<NoCase<'a>> = HashSet::new();
        let mut result = Vec::new();
        for (name, value) in members {
            if !seen.insert(NoCase(&name.text)) {
                let message = format!("'{}' is given twice", name.text);
                self.report(codes::BAD_START_VALUE, name.span, message);
                continue;
            }
            if let Some((position, start)) = self.start_member(name, value, ty) {
                result.push((position, start));
            }
        }
        Start::Members(Arc::from(result))
    }

    fn start_member(
        &mut self,
        name: &'a ast::Name,
        value: &'a Node<ast::Start>,
        ty: TypeId,
    ) -> Option<(u32, Start)> {
        let owner = self.types.name(ty);
        match self.types.get(ty) {
            Type::Structure(structure) => {
                let Some(position) = structure.positions.find(&name.text) else {
                    self.no_member(name, ty);
                    return None;
                };
                let member = structure.members[position].ty;
                let node = self.member_types.get(&ty)?[position];
                let start = self.start_value(value, member, node);
                Some((position as u32, start))
            }
            Type::StandardBlock(block) => {
                let mut members = block.members().iter();
                let position =
                    members.position(|m| m.flags.input && m.name.eq_ignore_ascii_case(&name.text));
                let Some(position) = position else {
                    self.only_inputs(name, &owner);
                    return None;
                };
                let member = TypeId::of(block.members()[position].ty);
                let ast::Start::Value(expression) = &value.value else {
                    let message = "this input has a single value";
                    self.report(codes::BAD_START_VALUE, value.span, message);
                    return None;
                };
                Some((
                    position as u32,
                    self.single_start(expression, value.span, member),
                ))
            }
            Type::Block(pou, _) => {
                let pou = pou.0 as usize;
                let position = match self.pous[pou].names.get(&NoCase(&name.text)) {
                    Some(Local::Variable(i)) => Some(*i),
                    _ => None,
                };
                let input = position.filter(|i| self.pous[pou].variables[*i].class == Class::Input);
                let Some(position) = input else {
                    self.only_inputs(name, &owner);
                    return None;
                };
                let input = &self.pous[pou].variables[position];
                let (ty, node) = (input.ty, &input.declaration?.ty);
                Some((position as u32, self.start_value(value, ty, node)))
            }
            _ => None,
        }
    }

    fn only_inputs(&mut self, name: &ast::Name, owner: &str) {
        let message = format!(
            "'{}' is not an input of {owner}; only inputs can have a start value here",
            name.text
        );
        self.report(codes::NO_SUCH_MEMBER, name.span, message);
    }
}
