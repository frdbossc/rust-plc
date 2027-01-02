//! Constants and start values (chapters 3.2 and 3.3).

use std::sync::Arc;

use plc_vm::memory::MAX_TYPE_DEPTH;
use plc_vm::Block;

use super::expressions::Operand;
use super::*;
use crate::ast::{Expr, StartItem, TypeExpr, VarBase};
use crate::consts::{evaluate, Failure, Why};
use crate::tree::Expression;
use crate::types::{LinkStart, LinkStep, Type};

impl<'a> Checker<'a, '_> {
    /// The value of a constant. Reports its errors when it is needed for the first time.
    /// `span` is the place where it is needed.
    pub(super) fn constant(&mut self, var: VarRef, span: Span) -> Outcome<Constant> {
        if let Some((orig_pou, orig_i)) = self.variable(var).origin {
            let orig = VarRef::Local(orig_pou, orig_i);
            let value = self.constant(orig, span);
            let (start, depth) = {
                let o = self.variable(orig);
                (o.start.clone(), o.depth)
            };
            let info = self.variable_mut(var);
            info.start = start;
            info.depth = depth;
            info.value = Lazy::Done(value.clone());
            return value;
        }
        let info = self.variable(var);
        let (file, name) = (info.file, info.name);
        match &info.value {
            Lazy::Done(value) => {
                let (value, depth) = (value.clone(), info.depth);
                self.met = self.met.max(depth);
                return value;
            }
            Lazy::Busy => {
                let message = format!("the value of the constant '{}' needs itself", name.text);
                let reported = self.report(codes::NEEDS_ITSELF, span, message);
                // One circle is one mistake, also when it needs itself in two places.
                self.variable_mut(var).value = Lazy::Done(Err(reported));
                return Err(reported);
            }
            Lazy::NotYet if self.depth >= MAX_TYPE_DEPTH => return Err(self.too_deep(span)),
            Lazy::NotYet => {}
        }
        self.variable_mut(var).value = Lazy::Busy;
        let pou = self.pou_of(var);
        let (value, depth) = self.elsewhere(file, pou, |c| {
            c.deeper(name.span, |c| c.constant_value(var, name.span))
        });
        let info = self.variable_mut(var);
        info.depth = depth;
        info.value = Lazy::Done(value.clone());
        value
    }

    /// Works out the type and the value of a constant, at its own place.
    fn constant_value(&mut self, var: VarRef, span: Span) -> Outcome<Constant> {
        let ty = self.variable_type(var, span)?;
        if self.types.has_block(ty) || self.types.has_interface(ty) {
            // That it can't be a constant is an error of its declaration.
            return Ok(Constant::Whole);
        }
        let info = self.variable(var);
        let (name, Some(declaration)) = (info.name, info.declaration) else {
            return Err(self.bug(span, "a constant without a declaration"));
        };
        if declaration.start.is_none() && !self.type_has_start(&declaration.ty) {
            let message = format!(
                "the constant '{}' has no value; add := and a value",
                name.text
            );
            return Err(self.report(codes::NOT_CONSTANT, name.span, message));
        }
        let start = self.declared_start(declaration, ty)?;
        let value = match (self.types.get(ty), &start) {
            (Type::Structure(_) | Type::Array { .. }, _) => Constant::Whole,
            (_, Start::Value(value)) => Constant::Single(value.clone()),
            // An enumeration keeps its start value in the type.
            (Type::Enumeration(enumeration), Start::Default) => {
                Constant::Single(Value::Int(enumeration.start.into()))
            }
            _ => return Err(self.bug(name.span, "a constant without a value")),
        };
        self.variable_mut(var).start = start;
        Ok(value)
    }

    /// The type of a variable, worked out if needed. `span` is the place where it is needed.
    pub(super) fn variable_type(&mut self, var: VarRef, span: Span) -> Outcome<TypeId> {
        let info = self.variable(var);
        match info.ty {
            Lazy::Done(ty) => {
                self.met = self.met.max(info.type_depth);
                ty.known()
            }
            Lazy::Busy => {
                let message = format!("the type of '{}' needs itself", info.name.text);
                let reported = self.report(codes::NEEDS_ITSELF, span, message);
                self.variable_mut(var).ty = Lazy::Done(TypeId::unknown(reported));
                Err(reported)
            }
            // Together with its value, which counts how many constants need each other.
            Lazy::NotYet if info.class == Class::Constant && matches!(info.value, Lazy::NotYet) => {
                let value = self.constant(var, span);
                match (self.variable(var).ty, value) {
                    (Lazy::Done(ty), _) => ty.known(),
                    (_, Err(reported)) => Err(reported),
                    (_, Ok(_)) => Err(self.bug(span, "a constant without a type")),
                }
            }
            Lazy::NotYet => self.work_out_type(var).known(),
        }
    }

    pub(super) fn pou_of(&self, var: VarRef) -> Option<usize> {
        match var {
            VarRef::Global(_) => None,
            VarRef::Local(pou, _) => Some(pou),
        }
    }

    pub(super) fn report_constant(&mut self, (why, span): Failure, whole: Span) -> Reported {
        let (code, message) = match why {
            Why::NotConstant => (codes::NOT_CONSTANT, "this must be a constant"),
            Why::OutOfRange => (
                codes::OUT_OF_RANGE,
                "the result of this calculation doesn't fit its type",
            ),
            Why::DivisionByZero => (codes::DIVISION_BY_ZERO, "division by zero"),
        };
        let span = if span == Span::default() { whole } else { span };
        self.report(code, span, message)
    }

    /// An expression in which only constants are allowed.
    fn constant_operand(&mut self, value: &'a Expr, span: Span) -> Operand {
        let before = std::mem::replace(&mut self.in_constant, true);
        let operand = self.expression_value(value, span);
        self.in_constant = before;
        operand
    }

    /// A constant integer of any type: a bound, a length, a number of an enumeration.
    pub(super) fn constant_integer(&mut self, node: &'a Node<Expr>) -> Outcome<i128> {
        let operand = self.constant_operand(&node.value, node.span);
        let value = self.integer(operand, node.span)?;
        self.constant_number(&value, node.span)
    }

    /// A constant that converts to `ty`, which has integers as its values.
    pub(super) fn constant_of(&mut self, node: &'a Node<Expr>, ty: TypeId) -> Outcome<i128> {
        let operand = self.wanting(ty, |c| c.constant_operand(&node.value, node.span));
        let value = self.assigned(operand, ty, node.span)?;
        self.constant_number(&value, node.span)
    }

    fn constant_number(&mut self, value: &Expression, span: Span) -> Outcome<i128> {
        match evaluate(&self.types, value) {
            Ok(Value::Int(value)) => Ok(value),
            Ok(_) => Err(self.bug(span, "a constant that is no integer")),
            Err(failure) => Err(self.report_constant(failure, span)),
        }
    }

    /// A start value for something of type `ty`, which `node` declares.
    pub(super) fn start_value(
        &mut self,
        start: &'a Node<ast::Start>,
        ty: TypeId,
        node: &'a Node<TypeExpr>,
    ) -> Outcome<Start> {
        // Names in it can still be wrong, but nobody knows what they should be.
        let ty = ty.known()?;
        match &start.value {
            ast::Start::Bad(reported) => Err(*reported),
            ast::Start::Value(value) => {
                let form = match self.types.get(ty) {
                    Type::Elementary(_) | Type::Text(_) | Type::Enumeration(_) => {
                        return self.single_start(value, start.span, ty);
                    }
                    Type::Interface(_) => {
                        return self.interface_start(value, start.span, ty);
                    }
                    Type::Array { .. } => "an array has a list of values: [1, 2, 3(0)]",
                    Type::Structure(_) => "a structure has names and values: (A := 1, B := 2)",
                    Type::StandardBlock(Block::Alarm) => {
                        "an ALARM has names and values: (Text := 'No water')"
                    }
                    _ => "an instance has names and values of inputs: (PT := T#5s)",
                };
                Err(self.report(codes::BAD_START_VALUE, start.span, form))
            }
            ast::Start::List(items) => self.start_list(start.span, items, ty, node),
            ast::Start::Members(members) => self.start_members(start.span, members, ty),
        }
    }

    pub(super) fn single_start(
        &mut self,
        value: &'a Expr,
        span: Span,
        ty: TypeId,
    ) -> Outcome<Start> {
        let operand = self.wanting(ty, |c| c.constant_operand(value, span));
        self.warn_when_cut(&operand, ty, span);
        let value = self.assigned(operand, ty, span)?;
        match evaluate(&self.types, &value) {
            Ok(value) => Ok(Start::Value(value)),
            Err(failure) => Err(self.report_constant(failure, span)),
        }
    }

    /// A start value for an interface variable: `NULL` or a constant instance path
    /// (R-18.2.3, R-18.2.7, R-19.2.4).
    fn interface_start(&mut self, mut value: &'a Expr, span: Span, ty: TypeId) -> Outcome<Start> {
        while let Expr::Brackets(inner) = value {
            value = &inner.value;
        }
        let Type::Interface(iface) = self.types.get(ty) else {
            return Err(self.bug(span, "interface_start for a non-interface type"));
        };
        let (iface_pou, iface_name) = (iface.pou.0 as usize, iface.name.clone());
        match value {
            Expr::Bad(reported) => Err(*reported),
            Expr::Null => Ok(Start::Default),
            Expr::Variable(variable) => {
                let VarBase::Name(name) = &variable.base else {
                    return Err(self.report(
                        codes::NOT_CONSTANT,
                        span,
                        "a start value of an interface must be NULL or an instance in VAR_GLOBAL or a PROGRAM",
                    ));
                };
                if let Some(deref) = variable
                    .steps
                    .iter()
                    .find(|s| matches!(s.value, ast::Step::Deref))
                {
                    return Err(self.report(
                        codes::NOT_SUPPORTED,
                        deref.span,
                        "^ is not supported: there are no pointers; use VAR_IN_OUT",
                    ));
                }
                let (program, var_idx, mut cur_ty, rest) =
                    if let Some(var) = self.find_local_or_block_variable(&name.text)? {
                        match var {
                            VarRef::Global(g) => {
                                if self.globals[g].class != Class::Var {
                                    return Err(self.report(
                                        codes::BAD_REFERENCE,
                                        name.span,
                                        format!("'{}' cannot be used as an interface start value", name.text),
                                    ));
                                }
                                let vty = self.variable_type(VarRef::Global(g), name.span)?;
                                (None, g, vty, &variable.steps[..])
                            }
                            VarRef::Local(var_pou, pos) => {
                                let is_own_prog = self.pou == Some(var_pou)
                                    && self.pous[var_pou].source.is_top_level()
                                    && self.pous[var_pou].source.kind() == PouKind::Program;
                                if !is_own_prog {
                                    return Err(self.report(
                                        codes::BAD_REFERENCE,
                                        name.span,
                                        "a start value here can only point to a global instance",
                                    ));
                                }
                                if self.pous[var_pou].variables[pos].class != Class::Var {
                                    return Err(self.report(
                                        codes::BAD_REFERENCE,
                                        name.span,
                                        format!(
                                            "'{}' is not a VAR instance and cannot be used as a start value",
                                            name.text
                                        ),
                                    ));
                                }
                                let vty =
                                    self.variable_type(VarRef::Local(var_pou, pos), name.span)?;
                                (Some(PouId(var_pou as u32)), pos, vty, &variable.steps[..])
                            }
                        }
                    } else {
                        match self.item(&name.text)? {
                            Some(Item::Global(g)) => {
                                if self.globals[g].class != Class::Var {
                                    return Err(self.report(
                                        codes::BAD_REFERENCE,
                                        name.span,
                                        format!("'{}' cannot be used as an interface start value", name.text),
                                    ));
                                }
                                let vty = self.variable_type(VarRef::Global(g), name.span)?;
                                (None, g, vty, &variable.steps[..])
                            }
                            Some(Item::Pou(prog))
                                if self.pous[prog].source.is_top_level()
                                    && self.pous[prog].source.kind() == PouKind::Program =>
                            {
                                let Some((first, rest)) = variable.steps.split_first() else {
                                    return Err(self.report(
                                        codes::NOT_CONSTANT,
                                        span,
                                        format!(
                                            "PROGRAM '{}' is not an instance; write {}.Instance",
                                            name.text, name.text
                                        ),
                                    ));
                                };
                                let ast::Step::Member(member) = &first.value else {
                                    return Err(self.report(
                                        codes::NO_SUCH_MEMBER,
                                        first.span,
                                        format!(
                                            "PROGRAM '{}' expects a variable name after '.'",
                                            name.text
                                        ),
                                    ));
                                };
                                if self.in_type_decl {
                                    return Err(self.report(
                                        codes::BAD_REFERENCE,
                                        span,
                                        "in a TYPE, a start value can only point to a global instance",
                                    ));
                                }
                                if self.pou.is_some() && self.pou != Some(prog) {
                                    return Err(self.report(
                                        codes::BAD_REFERENCE,
                                        span,
                                        "a start value here cannot point to an instance of another PROGRAM",
                                    ));
                                }
                                let pos = match self.pous[prog].names.get(&NoCase(&member.text)) {
                                    Some(Local::Variable(pos)) => *pos,
                                    Some(Local::Wrong(reported, _)) => return Err(*reported),
                                    _ => {
                                        let owner = self.pous[prog].name().text.clone();
                                        return Err(self.report(
                                            codes::NO_SUCH_MEMBER,
                                            member.span,
                                            format!(
                                                "PROGRAM '{owner}' has no variable '{}'",
                                                member.text
                                            ),
                                        ));
                                    }
                                };
                                if self.pous[prog].variables[pos].class != Class::Var {
                                    return Err(self.report(
                                        codes::BAD_REFERENCE,
                                        member.span,
                                        format!(
                                            "'{}' is not a VAR instance and cannot be used as a start value",
                                            member.text
                                        ),
                                    ));
                                }
                                let vty =
                                    self.variable_type(VarRef::Local(prog, pos), member.span)?;
                                (Some(PouId(prog as u32)), pos, vty, rest)
                            }
                            _ => return Err(self.undeclared(name)),
                        }
                    };

                let mut link_steps: Vec<LinkStep> = Vec::new();
                for step in rest {
                    cur_ty.known()?;
                    match &step.value {
                        ast::Step::Index(indexes) => {
                            let Type::Array { bounds, element } = self.types.get(cur_ty) else {
                                let type_name = self.types.name(cur_ty);
                                return Err(self.report(
                                    codes::BAD_INDEX,
                                    step.span,
                                    format!("{type_name} is not an array, so it has no index"),
                                ));
                            };
                            let (bounds, element) = (bounds.clone(), *element);
                            if bounds.len() != indexes.len() {
                                return Err(self.report(
                                    codes::BAD_INDEX,
                                    step.span,
                                    format!(
                                        "this array needs {} index{}, not {}",
                                        bounds.len(),
                                        if bounds.len() == 1 { "" } else { "es" },
                                        indexes.len()
                                    ),
                                ));
                            }
                            let mut offsets = Vec::with_capacity(indexes.len());
                            for (idx_expr, (low, high)) in indexes.iter().zip(bounds) {
                                let val = self.constant_integer(idx_expr)?;
                                if !(i128::from(low)..=i128::from(high)).contains(&val) {
                                    return Err(self.report(
                                        codes::OUT_OF_RANGE,
                                        idx_expr.span,
                                        format!(
                                            "the index {val} is outside the array, which goes from {low} to {high}"
                                        ),
                                    ));
                                }
                                offsets.push((val - i128::from(low)) as u32);
                            }
                            link_steps.push(LinkStep::Index(offsets.into_boxed_slice()));
                            cur_ty = element;
                        }
                        ast::Step::Member(member) => match self.types.get(cur_ty) {
                            Type::Structure(structure) => {
                                let Some(pos) = structure.positions.find(&member.text) else {
                                    return Err(self.no_member(member, cur_ty));
                                };
                                let mty = structure.members[pos].ty;
                                link_steps.push(LinkStep::Member(pos as u32));
                                cur_ty = mty;
                            }
                            _ => return Err(self.no_member(member, cur_ty)),
                        },
                        ast::Step::Bit(_) => {
                            return Err(self.report(
                                codes::NOT_CONSTANT,
                                step.span,
                                "a bit is not an instance",
                            ));
                        }
                        ast::Step::Deref => {
                            return Err(self.report(
                                codes::NOT_SUPPORTED,
                                step.span,
                                "^ is not supported: there are no pointers; use VAR_IN_OUT",
                            ));
                        }
                    }
                }
                cur_ty.known()?;
                let Type::Block(block_pou, block_name) = self.types.get(cur_ty) else {
                    let got = self.types.name(cur_ty);
                    return Err(self.report(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("expected an instance implementing {iface_name}, got {got}"),
                    ));
                };
                let (block_pou, block_name) = (*block_pou, block_name.clone());
                if !self.is_subtype(block_pou.0 as usize, iface_pou) {
                    return Err(self.report(
                        codes::TYPE_MISMATCH,
                        span,
                        format!("'{block_name}' does not implement interface '{iface_name}'"),
                    ));
                }
                // R-18.2.7: giving an instance as a start value counts for W0102.
                let target_var = match program {
                    None => VarRef::Global(var_idx),
                    Some(prog) => VarRef::Local(prog.0 as usize, var_idx),
                };
                if let Some(caller) = self.pou {
                    let used_in = &mut self.variable_mut(target_var).used_in;
                    if used_in.last() != Some(&caller) {
                        used_in.push(caller);
                    }
                } else {
                    self.variable_mut(target_var).used_in_start = true;
                }
                Ok(Start::Link(LinkStart {
                    program,
                    variable: var_idx as u32,
                    steps: link_steps.into(),
                    block: block_pou,
                }))
            }
            _ => Err(self.report(
                codes::NOT_CONSTANT,
                span,
                "a start value of an interface must be NULL or an instance in VAR_GLOBAL or a PROGRAM",
            )),
        }
    }

    /// A text that is too long for the string that starts with it (R-3.3.10).
    fn warn_when_cut(&mut self, operand: &Operand, ty: TypeId, span: Span) {
        let (Type::Text(room), Operand::Typed(value)) = (self.types.get(ty), operand) else {
            return;
        };
        let room = usize::from(*room);
        if let Ok(Value::Text(text)) = evaluate(&self.types, value) {
            if text.len() > room {
                let message = format!(
                    "this text has {} characters and {} holds {room}: the end is cut off",
                    text.len(),
                    self.types.name(ty)
                );
                self.warn(codes::TEXT_IS_CUT, span, message);
                self.help(format!("declare STRING[{}]", text.len()));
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
    ) -> Outcome<Start> {
        let Type::Array { bounds, element } = self.types.get(ty) else {
            let message = format!("a list is for an array; this is {}", self.types.name(ty));
            return Err(self.report(codes::BAD_START_VALUE, span, message));
        };
        let (room, element) = (TypeTable::elements(bounds), *element);
        let Some(element_node) = self.element_type(node) else {
            return Err(self.bug(span, "an array without the type of its elements"));
        };
        let mut used: u64 = 0;
        let mut result = Vec::with_capacity(items.len());
        let mut complete = Ok(());
        for item in items {
            let count = match &item.count {
                None => 1,
                Some(count) => {
                    let value = self.constant_integer(count)?;
                    if value < 1 {
                        let message =
                            format!("a value can be repeated 1 time or more, not {value}");
                        return Err(self.report(codes::OUT_OF_RANGE, count.span, message));
                    }
                    u64::try_from(value).unwrap_or(u64::MAX)
                }
            };
            used = used.saturating_add(count);
            if used > room {
                let message = format!("the array has {room} elements; this list has more");
                return Err(self.report(codes::BAD_START_VALUE, item.value.span, message));
            }
            match self.start_value(&item.value, element, element_node) {
                // It fits: `used` is at most the size of an array that fits in the memory.
                Ok(value) => result.push((count as u32, value)),
                Err(reported) => complete = Err(reported),
            }
        }
        complete?;
        if used < room {
            match self.default_start(element_node, element)? {
                Start::Default => {}
                rest => result.push(((room - used) as u32, rest)),
            }
        }
        Ok(Start::List(result.into()))
    }

    /// `(Run := TRUE)` for a structure (R-3.3.5) or an instance (R-3.3.6).
    fn start_members(
        &mut self,
        span: Span,
        members: &'a [(ast::Name, Node<ast::Start>)],
        ty: TypeId,
    ) -> Outcome<Start> {
        let is_known = matches!(
            self.types.get(ty),
            Type::Structure(_) | Type::Block(..) | Type::StandardBlock(_)
        );
        if !is_known {
            let name = self.types.name(ty);
            let message =
                format!("names and values are for a structure or instance; this is {name}");
            return Err(self.report(codes::BAD_START_VALUE, span, message));
        }
        let mut seen: HashSet<NoCase<'a>> = HashSet::new();
        let mut result = Vec::new();
        let mut complete = Ok(());
        for (name, value) in members {
            if !seen.insert(NoCase(&name.text)) {
                let message = format!("'{}' is given twice", name.text);
                complete = Err(self.report(codes::BAD_START_VALUE, name.span, message));
                continue;
            }
            match self.start_member(name, value, ty) {
                Ok(member) => result.push(member),
                Err(reported) => complete = Err(reported),
            }
        }
        complete?;
        Ok(Start::Members(Arc::from(result)))
    }

    pub(super) fn start_member(
        &mut self,
        name: &'a ast::Name,
        value: &'a Node<ast::Start>,
        ty: TypeId,
    ) -> Outcome<(u32, Start)> {
        let owner = self.types.name(ty);
        match self.types.get(ty) {
            Type::Structure(structure) => {
                let Some(position) = structure.positions.find(&name.text) else {
                    return Err(self.no_member(name, ty));
                };
                let member = structure.members[position].ty;
                let nodes = self.member_types.get(&ty);
                let Some(node) = nodes.and_then(|nodes| nodes.get(position)).copied() else {
                    return Err(self.bug(name.span, "a member without its declaration"));
                };
                let start = self.start_value(value, member, node)?;
                Ok((position as u32, start))
            }
            Type::StandardBlock(block) => {
                let mut members = block.members().iter();
                let position =
                    members.position(|m| m.flags.input && m.name.eq_ignore_ascii_case(&name.text));
                let Some(position) = position else {
                    let block = *block;
                    return Err(match self.misplaced_property(block, name) {
                        Some(reported) => reported,
                        None => self.only_inputs(name, &owner),
                    });
                };
                let member = TypeId::of(block.members()[position].ty);
                let expression = match &value.value {
                    ast::Start::Value(expression) => expression,
                    ast::Start::Bad(reported) => return Err(*reported),
                    ast::Start::List(_) | ast::Start::Members(_) => {
                        let message = "this input has a single value";
                        return Err(self.report(codes::BAD_START_VALUE, value.span, message));
                    }
                };
                let start = self.single_start(expression, value.span, member)?;
                Ok((position as u32, start))
            }
            Type::Block(pou, _) => {
                let pou = pou.0 as usize;
                let position = match self.pous[pou].names.get(&NoCase(&name.text)) {
                    Some(Local::Variable(i)) => Some(*i),
                    Some(Local::Wrong(reported, _)) => return Err(*reported),
                    _ => None,
                };
                let input = position.filter(|i| self.pous[pou].variables[*i].class == Class::Input);
                let Some(position) = input else {
                    return Err(self.only_inputs(name, &owner));
                };
                let var = VarRef::Local(pou, position);
                let ty = self.variable_type(var, name.span)?;
                let Some(declaration) = self.variable(var).declaration else {
                    return Err(self.bug(name.span, "an input without a declaration"));
                };
                let start = self.start_value(value, ty, &declaration.ty)?;
                Ok((position as u32, start))
            }
            _ => Err(self.bug(name.span, "a start value for a member of something else")),
        }
    }

    fn only_inputs(&mut self, name: &ast::Name, owner: &str) -> Reported {
        let message = format!(
            "'{}' is not an input of {owner}; only inputs can have a start value here",
            name.text
        );
        self.report(codes::NO_SUCH_MEMBER, name.span, message)
    }
}
