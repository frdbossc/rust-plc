//! Variables with members, indexes and bits, and what may be written.

use plc_vm::v2::memory::Area;

use super::expressions::{constant, Operand};
use super::*;
use crate::v2::ast::{Expr, Step};
use crate::v2::literal::{Address, AddressSize};
use crate::v2::tree::{self, Base, Place};
use crate::v2::types::{is_bits, is_integer, Type};

/// Why something can't be written (R-7.2.4).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    Constant,
    OwnInput,
    /// `%I`.
    Input,
    BlockOutput,
}

/// A place in the memory, and what can be done with it.
#[derive(Clone, Debug)]
pub(super) struct Found {
    pub place: Place,
    pub read_only: Option<Reason>,
    /// The variable of a FOR around this statement.
    pub is_loop_variable: bool,
    /// One bit of a byte: `w.3`, `%QX0.0` and a variable at such an address.
    pub is_bit: bool,
}

impl Found {
    pub fn io(address: Address, ty: TypeId) -> Self {
        Self {
            place: Place {
                base: Base::Io(address),
                steps: Vec::new(),
                bit: None,
                ty,
            },
            read_only: (address.area == Area::Input).then_some(Reason::Input),
            is_loop_variable: false,
            is_bit: address.size == AddressSize::Bit,
        }
    }
}

impl<'a> Checker<'a, '_> {
    /// The place of a variable. Reports what is wrong.
    pub(super) fn place(&mut self, variable: &'a ast::Variable) -> Option<Found> {
        let name = &variable.name;
        let var = match self.find_variable(&name.text) {
            Ok(Some(var)) => var,
            Ok(None) => {
                self.undeclared(variable);
                return None;
            }
            Err(()) => return None,
        };
        let mut found = self.base(var, name)?;
        for step in &variable.steps {
            self.step(&mut found, step, name)?;
        }
        (found.place.ty != TypeId::UNKNOWN).then_some(found)
    }

    fn base(&mut self, var: VarRef, name: &'a ast::Name) -> Option<Found> {
        let info = self.variable(var);
        let (class, mut ty, declaration) = (info.class, info.ty, info.declaration);
        if class == Class::Constant {
            match info.value {
                Lazy::Busy => {
                    let message = format!("the value of the constant '{}' needs itself", name.text);
                    self.report(codes::NEEDS_ITSELF, name.span, message);
                    return None;
                }
                Lazy::NotYet if self.constant_depth >= crate::v2::MAX_CONSTANT_DEPTH => {
                    self.constants_too_deep(name.span);
                    return None;
                }
                // A length in a type can need a constant before the variables have types.
                Lazy::NotYet if ty == TypeId::UNKNOWN => {
                    ty = self.constant_type(var);
                }
                _ => {}
            }
        }
        let address = declaration
            .and_then(|d| d.at.as_ref())
            .and_then(|at| at.value);
        let read_only = match (class, address) {
            (Class::Constant, _) => Some(Reason::Constant),
            (Class::Input, _) => Some(Reason::OwnInput),
            (_, Some(address)) if address.area == Area::Input => Some(Reason::Input),
            _ => None,
        };
        let (base, is_loop_variable) = match var {
            VarRef::Global(i) => (Base::Global(i as u32), false),
            VarRef::Local(_, i) => (Base::Local(i as u32), self.loop_variables.contains(&i)),
        };
        if ty == TypeId::UNKNOWN {
            return None;
        }
        Some(Found {
            place: Place {
                base,
                steps: Vec::new(),
                bit: None,
                ty,
            },
            read_only,
            is_loop_variable,
            is_bit: address.is_some_and(|a| a.size == AddressSize::Bit),
        })
    }

    fn step(&mut self, found: &mut Found, step: &'a Node<Step>, name: &'a ast::Name) -> Option<()> {
        if found.place.bit.is_some() {
            self.report(
                codes::NO_SUCH_MEMBER,
                step.span,
                "a single bit has no members",
            );
            return None;
        }
        let ty = found.place.ty;
        match &step.value {
            Step::Bit(bit) => {
                let bits = self.types.elementary(ty).filter(|e| is_bits(*e));
                let Some(bits) = bits else {
                    let type_name = self.types.name(ty);
                    let message = format!("{type_name} has no bits with a number");
                    self.report(codes::NO_SUCH_MEMBER, step.span, message);
                    if self.types.elementary(ty).is_some_and(is_integer) {
                        self.help("only BYTE, WORD, DWORD and LWORD do; convert the integer first");
                    }
                    return None;
                };
                let count = bits.size() * 8;
                if *bit >= count {
                    let message = format!("{} has bits 0 to {}", bits.name(), count - 1);
                    self.report(codes::OUT_OF_RANGE, step.span, message);
                    return None;
                }
                found.place.bit = Some(*bit as u8);
                found.is_bit = true;
            }
            Step::Member(member) => {
                let (position, ty) = self.member(found, member)?;
                found.place.steps.push(tree::Step::Member(position));
                found.place.ty = ty;
            }
            Step::Index(indexes) => {
                let Type::Array { bounds, element } = self.types.get(ty) else {
                    let type_name = self.types.name(ty);
                    let message = format!("{type_name} is not an array, so it has no index");
                    let is_text = matches!(self.types.get(ty), Type::Text(_));
                    self.report(codes::BAD_INDEX, step.span, message);
                    if is_text {
                        self.help(format!("MID({}, 1, n) gives character n", name.text));
                    }
                    return None;
                };
                let (bounds, element) = (bounds.clone(), *element);
                if bounds.len() != indexes.len() {
                    let message = format!(
                        "this array needs {} index{}, not {}",
                        bounds.len(),
                        if bounds.len() == 1 { "" } else { "es" },
                        indexes.len()
                    );
                    self.report(codes::BAD_INDEX, step.span, message);
                    let nested = matches!(self.types.get(element), Type::Array { .. });
                    if nested && indexes.len() > 1 {
                        self.help("it is an array of arrays: write a[i][j]");
                    } else if bounds.len() > 1 && indexes.len() == 1 {
                        self.help("write all indexes in one pair of brackets: a[i, j]");
                    }
                    return None;
                }
                let values: Vec<_> = indexes
                    .iter()
                    .zip(bounds)
                    .map(|(index, bounds)| self.index(index, bounds))
                    .collect();
                let values: Option<Vec<_>> = values.into_iter().collect();
                found.place.steps.push(tree::Step::Index(values?));
                found.place.ty = element;
            }
        }
        Some(())
    }

    /// Position and type of a member. Changes what may be written.
    fn member(&mut self, found: &mut Found, name: &'a ast::Name) -> Option<(u32, TypeId)> {
        let ty = found.place.ty;
        let owner = self.types.name(ty);
        match self.types.get(ty) {
            Type::Structure(structure) => {
                if let Some(position) = structure.positions.find(&name.text) {
                    let ty = structure.members[position].ty;
                    return Some((position as u32, ty));
                }
                self.no_member(name, ty);
                None
            }
            Type::StandardBlock(block) => {
                let mut members = block.members().iter();
                let position = members
                    .position(|m| !m.flags.hidden && m.name.eq_ignore_ascii_case(&name.text));
                let Some(position) = position else {
                    self.no_member(name, ty);
                    return None;
                };
                let member = &block.members()[position];
                if member.flags.output {
                    found.read_only.get_or_insert(Reason::BlockOutput);
                }
                Some((position as u32, TypeId::of(member.ty)))
            }
            Type::Block(pou, _) => {
                let pou = pou.0 as usize;
                let Some(Local::Variable(position)) = self.pous[pou].names.get(&NoCase(&name.text))
                else {
                    self.no_member(name, ty);
                    return None;
                };
                let variable = &self.pous[pou].variables[*position];
                let result = (*position as u32, variable.ty);
                let what = match variable.class {
                    Class::Input => return Some(result),
                    Class::Output => {
                        found.read_only.get_or_insert(Reason::BlockOutput);
                        return Some(result);
                    }
                    Class::InOut => "VAR_IN_OUT, which only exists during a call",
                    Class::Temp => "VAR_TEMP",
                    Class::Constant => "a constant",
                    Class::Var | Class::Result => "VAR",
                };
                let message = format!(
                    "'{}' is {what} of {owner}, so only {owner} itself can use it",
                    name.text
                );
                self.report(codes::NO_SUCH_MEMBER, name.span, message);
                self.help("the inputs and outputs of an instance can be used from outside");
                None
            }
            _ => {
                let message = format!("{owner} has no members");
                self.report(codes::NO_SUCH_MEMBER, name.span, message);
                None
            }
        }
    }

    /// Reports a member that doesn't exist.
    pub(super) fn no_member(&mut self, name: &ast::Name, ty: TypeId) {
        let owner = self.types.name(ty);
        let message = format!("{owner} has no member '{}'", name.text);
        self.report(codes::NO_SUCH_MEMBER, name.span, message);
        let Some(left) = self.suggestions.checked_sub(1) else {
            return;
        };
        self.suggestions = left;
        let names: Vec<String> = match self.types.get(ty) {
            Type::Structure(structure) => {
                structure.members.iter().map(|m| m.name.clone()).collect()
            }
            Type::StandardBlock(block) => {
                let seen = block.members().iter().filter(|m| !m.flags.hidden);
                seen.map(|m| m.name.to_string()).collect()
            }
            Type::Block(pou, _) => {
                let variables = self.pous[pou.0 as usize].variables.iter();
                let seen = variables.filter(|v| matches!(v.class, Class::Input | Class::Output));
                seen.map(|v| v.name.text.to_string()).collect()
            }
            _ => Vec::new(),
        };
        if let Some(like) = similar(&name.text, names.iter().map(String::as_str)) {
            self.help(format!("did you mean {like}?"));
        } else if names.is_empty() {
            self.help("it has nothing that can be used from outside");
        } else if names.len() <= 10 {
            self.help(format!("it has {}", names.join(", ")));
        }
    }

    /// A name that is no variable. Once for each name in a POU.
    fn undeclared(&mut self, variable: &'a ast::Variable) {
        let name = &variable.name;
        let quoted = self.source_text(name.span).starts_with('"');
        if quoted || !name.text.is_ascii() || name.text.bytes().all(|b| b == b'_') {
            // The lexer has reported it. A name in quotes may also have been meant as a string.
            return;
        }
        if !self.undeclared.insert((self.pou, NoCase(&name.text))) {
            return;
        }
        let what = match self.names.get(&NoCase(&name.text)) {
            Some(Item::Pou(i)) => {
                let (code, message, help) = match self.pous[*i].ast.kind {
                    PouKind::Function => (
                        codes::TYPE_MISMATCH,
                        format!("'{}' is a FUNCTION and needs brackets", name.text),
                        format!("call it: {}(...)", name.text),
                    ),
                    PouKind::FunctionBlock => (
                        codes::TYPE_MISMATCH,
                        format!("'{}' is a FUNCTION_BLOCK, not a variable", name.text),
                        format!("declare an instance: x : {};", name.text),
                    ),
                    PouKind::Program => (
                        codes::NO_SUCH_MEMBER,
                        format!(
                            "variables of the PROGRAM '{}' can't be used outside it",
                            name.text
                        ),
                        "use VAR_GLOBAL, or an input of this POU".to_string(),
                    ),
                };
                Some((code, message, help))
            }
            Some(Item::Type(_)) => Some((
                codes::TYPE_MISMATCH,
                format!("'{}' is a type, not a variable", name.text),
                format!("declare a variable: x : {};", name.text),
            )),
            _ => None,
        };
        if let Some((code, message, help)) = what {
            self.report(code, name.span, message);
            self.help(help);
            return;
        }
        let message = format!("'{}' is not declared", name.text);
        self.report(codes::UNDECLARED, name.span, message);
        if let Some(enumeration) = self.enumeration_with(&name.text) {
            self.help(format!("write {enumeration}#{}", name.text));
        } else if let Some(like) = self.suggestion(&name.text, &[]) {
            self.help(format!("did you mean {like}?"));
        }
    }

    /// An enumeration that has a value with this name.
    fn enumeration_with(&mut self, value: &str) -> Option<String> {
        self.suggestions = self.suggestions.checked_sub(1)?;
        self.type_infos.iter().find_map(|info| {
            let Lazy::Done(ty) = info.ty else {
                return None;
            };
            let Type::Enumeration(enumeration) = self.types.get(ty) else {
                return None;
            };
            enumeration.positions.find(value)?;
            Some(enumeration.name.clone())
        })
    }

    /// The target of an assignment, `=>` or `VAR_IN_OUT`: a variable or an address.
    pub(super) fn target(&mut self, node: &'a Node<Expr>) -> Target {
        match &node.value {
            Expr::Bad => Target::Bad,
            Expr::Address(address) => {
                Target::Found(Found::io(*address, TypeId::of(address.size.types()[0])))
            }
            Expr::Variable(variable) => {
                let is_enum = matches!(self.find_variable(&variable.name.text), Ok(None))
                    && matches!(
                        self.names.get(&NoCase(&variable.name.text)),
                        Some(Item::Type(_))
                    );
                if is_enum && !variable.steps.is_empty() {
                    return Target::NoPlace;
                }
                self.place(variable).map_or(Target::Bad, Target::Found)
            }
            Expr::Brackets(_) | Expr::Literal(_) | Expr::EnumValue(..) => Target::NoPlace,
            Expr::Unary(..) | Expr::Chain { .. } | Expr::Call(_) => {
                // It can have errors of its own.
                match self.expression(node) {
                    Operand::Bad => Target::Bad,
                    _ => Target::NoPlace,
                }
            }
        }
    }

    /// Reports a place that can't be written.
    pub(super) fn check_writable(&mut self, found: &Found, span: Span) -> bool {
        let text = |c: &Self| c.source_text(span).to_string();
        if found.is_loop_variable {
            let message = format!(
                "'{}' is the variable of a FOR and can't be changed in it",
                text(self)
            );
            self.report(codes::LOOP_VARIABLE_CHANGED, span, message);
            self.help("use EXIT to leave the loop, or WHILE for other steps");
            return false;
        }
        if let Some(reason) = found.read_only {
            let message = self.reason_text(reason, &text(self));
            self.report(codes::NOT_WRITABLE, span, message);
            return false;
        }
        true
    }

    /// What stands at a place of the current file.
    pub(super) fn source_text(&self, span: Span) -> &str {
        self.sources.text(self.file, span)
    }

    /// The value 1, for a FOR without BY.
    pub(super) fn one(span: Span) -> tree::Expression {
        constant(Value::Int(1), TypeId::LINT, span)
    }
}

pub(super) enum Target {
    Found(Found),
    /// A value without a place, such as `a + b`.
    NoPlace,
    /// With an error that is already reported.
    Bad,
}
