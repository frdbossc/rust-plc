//! Variables with members, indexes and bits, and what may be written.

use plc_vm::memory::Area;

use super::expressions::{constant, Operand};
use super::oop::{MemberEntry, PropertyEntry};
use super::*;
use crate::ast::{Expr, Step, VarBase};
use crate::literal::{Address, AddressSize};
use crate::tree::{self, Base, Place};
use crate::types::{is_bits, is_integer, Type};

/// Why something can't be written (R-7.2.4, R-16.1.5).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    Constant,
    OwnInput,
    /// `%I`.
    Input,
    BlockOutput,
    /// A variable of another PROGRAM (R-16.1.5).
    OtherProgram,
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

/// A resolved property access (read or write, checked at its use site).
#[derive(Clone, Debug)]
pub(super) struct PropertyAccess<'a> {
    pub receiver: Place,
    pub receiver_block: usize,
    pub receiver_read_only: Option<Reason>,
    pub prop_name: &'a ast::Name,
    pub entry: PropertyEntry,
    pub is_super: bool,
}

/// The result of resolving a variable path (`ast::Variable`).
#[derive(Clone, Debug)]
pub(super) enum ResolvedPlace<'a> {
    Place(Found),
    Property(PropertyAccess<'a>),
    BareSuper(Span),
}

impl<'a> Checker<'a, '_> {
    /// Resolves a variable path into a memory place, property access, or bare `SUPER`.
    pub(super) fn resolve_variable(
        &mut self,
        base: &'a VarBase,
        mut steps: &'a [Node<Step>],
    ) -> Outcome<ResolvedPlace<'a>> {
        // `THIS^` and `SUPER^` mean the same as `THIS` and `SUPER` (R-17.4.3).
        if matches!(base, VarBase::This(_) | VarBase::Super(_))
            && matches!(steps.first().map(|s| &s.value), Some(Step::Deref))
        {
            steps = &steps[1..];
        }
        if let Some(deref) = steps.iter().find(|s| matches!(s.value, Step::Deref)) {
            return Err(self.report(
                codes::NOT_SUPPORTED,
                deref.span,
                "^ is not supported: there are no pointers; use VAR_IN_OUT",
            ));
        }

        match base {
            VarBase::This(span) => self.resolve_this(*span, steps),
            VarBase::Super(span) => self.resolve_super(*span, steps),
            VarBase::Name(name) => self.resolve_named(name, steps),
        }
    }

    fn resolve_this(&mut self, span: Span, steps: &'a [Node<Step>]) -> Outcome<ResolvedPlace<'a>> {
        let Some(owner) = self.current_owner_block() else {
            return Err(self.report(
                codes::UNDECLARED,
                span,
                "'THIS' can only be used inside a FUNCTION_BLOCK",
            ));
        };
        let Some(owner_ty) = self.pous[owner].block else {
            return Err(self.bug(span, "owner block without a block type"));
        };
        let this_found = Found {
            place: Place {
                base: Base::This,
                steps: Vec::new(),
                bit: None,
                ty: owner_ty,
            },
            read_only: None,
            is_loop_variable: false,
            is_bit: false,
        };
        let Some((first, rest)) = steps.split_first() else {
            return Ok(ResolvedPlace::Place(this_found));
        };
        let Step::Member(member_name) = &first.value else {
            return self.apply_steps(this_found, steps, None);
        };
        // `THIS.Name` bypasses method/accessor locals and looks directly on `owner`.
        match self.pous[owner].names.get(&NoCase(&member_name.text)) {
            Some(Local::Variable(pos)) => {
                let pos = *pos;
                let found = self
                    .base(VarRef::Local(owner, pos), member_name)
                    .inspect_err(|_| {
                        self.check_step_indexes(rest);
                    })?;
                return self.apply_steps(found, rest, Some(member_name));
            }
            Some(Local::Wrong(reported, _)) => return Err(*reported),
            Some(Local::External(_)) | None => {}
        }
        if let Some(entry) = self.lookup_member(owner, &member_name.text) {
            return match entry {
                MemberEntry::Property(entry) => {
                    if let Some(extra) = rest.first() {
                        return Err(self.property_chaining_error(member_name, extra.span));
                    }
                    Ok(ResolvedPlace::Property(PropertyAccess {
                        receiver: this_found.place,
                        receiver_block: owner,
                        receiver_read_only: None,
                        prop_name: member_name,
                        entry: entry.with_visibility_owner(),
                        is_super: false,
                    }))
                }
                MemberEntry::Method(_) => Err(self.method_needs_brackets(member_name)),
            };
        }
        if let Some(anc) = self.find_ancestor_temp(owner, &member_name.text) {
            let anc_name = self.pous[anc].name().text.clone();
            let message = format!(
                "'{}' is VAR_TEMP of '{anc_name}' and cannot be used here",
                member_name.text
            );
            return Err(self.report(codes::NO_SUCH_MEMBER, member_name.span, message));
        }
        if let Some(priv_block) = self.find_ancestor_private(owner, &member_name.text) {
            let priv_name = self.pous[priv_block].name().text.clone();
            let message = format!(
                "'{}' is PRIVATE in '{priv_name}' and cannot be used here",
                member_name.text
            );
            return Err(self.report(codes::NO_SUCH_MEMBER, member_name.span, message));
        }
        Err(self.no_member(member_name, owner_ty))
    }

    fn resolve_super(&mut self, span: Span, steps: &'a [Node<Step>]) -> Outcome<ResolvedPlace<'a>> {
        let Some(owner) = self.current_owner_block() else {
            return Err(self.report(
                codes::UNDECLARED,
                span,
                "'SUPER' can only be used inside a FUNCTION_BLOCK that has EXTENDS",
            ));
        };
        let base_block = match self.pous[owner].extends {
            Some(b) => b,
            None => {
                if let Some(reported) = self.pous[owner].extends_error {
                    return Err(reported);
                }
                let owner_name = self.pous[owner].name().text.clone();
                let message = format!(
                    "FUNCTION_BLOCK '{owner_name}' has no EXTENDS, so 'SUPER' cannot be used"
                );
                return Err(self.report(codes::UNDECLARED, span, message));
            }
        };
        let Some(owner_ty) = self.pous[owner].block else {
            return Err(self.bug(span, "owner block without a block type"));
        };
        let Some((first, rest)) = steps.split_first() else {
            return Ok(ResolvedPlace::BareSuper(span));
        };
        let Step::Member(member_name) = &first.value else {
            return Err(self.report(
                codes::NO_SUCH_MEMBER,
                first.span,
                "SUPER expects a method or property name after '.'",
            ));
        };
        if let Some(entry) = self.lookup_member(base_block, &member_name.text) {
            return match entry {
                MemberEntry::Property(entry) => {
                    if let Some(extra) = rest.first() {
                        return Err(self.property_chaining_error(member_name, extra.span));
                    }
                    Ok(ResolvedPlace::Property(PropertyAccess {
                        receiver: Place {
                            base: Base::This,
                            steps: Vec::new(),
                            bit: None,
                            ty: owner_ty,
                        },
                        receiver_block: base_block,
                        receiver_read_only: None,
                        prop_name: member_name,
                        entry: entry.with_visibility_owner(),
                        is_super: true,
                    }))
                }
                MemberEntry::Method(_) => Err(self.method_needs_brackets(member_name)),
            };
        }
        if matches!(
            self.pous[base_block].names.get(&NoCase(&member_name.text)),
            Some(Local::Variable(_))
        ) || self
            .find_ancestor_temp(base_block, &member_name.text)
            .is_some()
        {
            let message = format!(
                "SUPER.{} cannot be used for a variable; there is only one instance of it",
                member_name.text
            );
            let reported = self.report(codes::NO_SUCH_MEMBER, member_name.span, message);
            self.help(format!(
                "write '{}' or 'THIS.{}'",
                member_name.text, member_name.text
            ));
            return Err(reported);
        }
        if let Some(priv_block) = self.find_ancestor_private(base_block, &member_name.text) {
            let priv_name = self.pous[priv_block].name().text.clone();
            let message = format!(
                "'{}' is PRIVATE in '{priv_name}' and cannot be used here",
                member_name.text
            );
            return Err(self.report(codes::NO_SUCH_MEMBER, member_name.span, message));
        }
        let Some(base_ty) = self.pous[base_block].block else {
            return Err(self.bug(span, "base block without a block type"));
        };
        Err(self.no_member(member_name, base_ty))
    }

    fn resolve_named(
        &mut self,
        name: &'a ast::Name,
        steps: &'a [Node<Step>],
    ) -> Outcome<ResolvedPlace<'a>> {
        // 1. Local variable of current POU or variable of owning FUNCTION_BLOCK.
        if let Some(var) = self.find_local_or_block_variable(&name.text)? {
            let found = self.base(var, name).inspect_err(|_| {
                self.check_step_indexes(steps);
            })?;
            return self.apply_steps(found, steps, Some(name));
        }
        // 2. Own/inherited member of owning FUNCTION_BLOCK.
        if let Some(owner) = self.current_owner_block() {
            if let Some(entry) = self.lookup_member(owner, &name.text) {
                let Some(owner_ty) = self.pous[owner].block else {
                    return Err(self.bug(name.span, "owner block without a block type"));
                };
                return match entry {
                    MemberEntry::Property(entry) => {
                        if let Some(extra) = steps.first() {
                            return Err(self.property_chaining_error(name, extra.span));
                        }
                        Ok(ResolvedPlace::Property(PropertyAccess {
                            receiver: Place {
                                base: Base::This,
                                steps: Vec::new(),
                                bit: None,
                                ty: owner_ty,
                            },
                            receiver_block: owner,
                            receiver_read_only: None,
                            prop_name: name,
                            entry: entry.with_visibility_owner(),
                            is_super: false,
                        }))
                    }
                    MemberEntry::Method(_) => Err(self.method_needs_brackets(name)),
                };
            }
        }
        // 3. Global variable or `ProgramName.Var`.
        match self.item(&name.text)? {
            Some(Item::Global(i)) => {
                let found = self.base(VarRef::Global(i), name).inspect_err(|_| {
                    self.check_step_indexes(steps);
                })?;
                return self.apply_steps(found, steps, Some(name));
            }
            Some(Item::Pou(prog))
                if self.pous[prog].source.is_top_level()
                    && self.pous[prog].source.kind() == PouKind::Program
                    && !steps.is_empty() =>
            {
                let (first, rest) = (&steps[0], &steps[1..]);
                let found = self.program_member(prog, first).inspect_err(|_| {
                    self.check_step_indexes(rest);
                })?;
                return self.apply_steps(found, rest, Some(name));
            }
            _ => {}
        }
        // 4. Ancestor VAR_TEMP or PRIVATE method/property (better error than E0301).
        if let Some(owner) = self.current_owner_block() {
            if let Some(anc) = self.find_ancestor_temp(owner, &name.text) {
                let anc_name = self.pous[anc].name().text.clone();
                let message = format!(
                    "'{}' is VAR_TEMP of '{anc_name}' and cannot be used here",
                    name.text
                );
                return Err(self.report(codes::NO_SUCH_MEMBER, name.span, message));
            }
            if let Some(priv_block) = self.find_ancestor_private(owner, &name.text) {
                let priv_name = self.pous[priv_block].name().text.clone();
                let message = format!(
                    "'{}' is PRIVATE in '{priv_name}' and cannot be used here",
                    name.text
                );
                return Err(self.report(codes::NO_SUCH_MEMBER, name.span, message));
            }
        }
        Err(self.undeclared(name))
    }

    /// Applies `steps` onto `found`, stopping if a property step is reached (R-17.2.5).
    fn apply_steps(
        &mut self,
        mut found: Found,
        steps: &'a [Node<Step>],
        name_hint: Option<&'a ast::Name>,
    ) -> Outcome<ResolvedPlace<'a>> {
        for (idx, step) in steps.iter().enumerate() {
            found.place.ty.known()?;
            if found.place.bit.is_some() {
                return Err(self.report(
                    codes::NO_SUCH_MEMBER,
                    step.span,
                    "a single bit has no members",
                ));
            }
            if let Step::Member(member_name) = &step.value {
                if let Type::Interface(iface) = self.types.get(found.place.ty) {
                    let iface_pou = iface.pou.0 as usize;
                    if let Some(entry) = self.lookup_member(iface_pou, &member_name.text) {
                        return match entry {
                            MemberEntry::Property(entry) => {
                                if let Some(extra) = steps.get(idx + 1) {
                                    return Err(
                                        self.property_chaining_error(member_name, extra.span)
                                    );
                                }
                                Ok(ResolvedPlace::Property(PropertyAccess {
                                    receiver: found.place,
                                    receiver_block: iface_pou,
                                    // Accessing a property through an interface variable of
                                    // another PROGRAM is allowed (reading the variable is).
                                    receiver_read_only: None,
                                    prop_name: member_name,
                                    entry: entry.with_visibility_owner(),
                                    is_super: false,
                                }))
                            }
                            MemberEntry::Method(_) => Err(self.method_needs_brackets(member_name)),
                        };
                    }
                    return Err(self.no_member(member_name, found.place.ty));
                }
                if let Type::Block(pou_id, _) = self.types.get(found.place.ty) {
                    let block_pou = pou_id.0 as usize;
                    let has_var = self.pous[block_pou]
                        .names
                        .contains_key(&NoCase(&member_name.text));
                    if !has_var {
                        if let Some(entry) = self.lookup_member(block_pou, &member_name.text) {
                            return match entry {
                                MemberEntry::Property(entry) => {
                                    if let Some(extra) = steps.get(idx + 1) {
                                        return Err(
                                            self.property_chaining_error(member_name, extra.span)
                                        );
                                    }
                                    Ok(ResolvedPlace::Property(PropertyAccess {
                                        receiver: found.place,
                                        receiver_block: block_pou,
                                        receiver_read_only: found.read_only,
                                        prop_name: member_name,
                                        entry: entry.with_visibility_owner(),
                                        is_super: false,
                                    }))
                                }
                                MemberEntry::Method(_) => {
                                    Err(self.method_needs_brackets(member_name))
                                }
                            };
                        }
                        if let Some(priv_block) =
                            self.find_ancestor_private(block_pou, &member_name.text)
                        {
                            if self.current_owner_block() == Some(priv_block) {
                                if let Some(entry) =
                                    self.lookup_member(priv_block, &member_name.text)
                                {
                                    return match entry {
                                        MemberEntry::Property(entry) => {
                                            if let Some(extra) = steps.get(idx + 1) {
                                                return Err(self.property_chaining_error(
                                                    member_name,
                                                    extra.span,
                                                ));
                                            }
                                            Ok(ResolvedPlace::Property(PropertyAccess {
                                                receiver: found.place,
                                                receiver_block: block_pou,
                                                receiver_read_only: found.read_only,
                                                prop_name: member_name,
                                                entry: entry.with_visibility_owner(),
                                                is_super: false,
                                            }))
                                        }
                                        MemberEntry::Method(_) => {
                                            Err(self.method_needs_brackets(member_name))
                                        }
                                    };
                                }
                            }
                            let priv_name = self.pous[priv_block].name().text.clone();
                            let message = format!(
                                "'{}' is PRIVATE in '{priv_name}' and cannot be used here",
                                member_name.text
                            );
                            return Err(self.report(
                                codes::NO_SUCH_MEMBER,
                                member_name.span,
                                message,
                            ));
                        }
                    }
                }
            }
            self.step(&mut found, step, name_hint)?;
        }
        found.place.ty.known()?;
        Ok(ResolvedPlace::Place(found))
    }

    pub(super) fn property_chaining_error(
        &mut self,
        prop_name: &ast::Name,
        span: Span,
    ) -> Reported {
        let message = format!(
            "a member, element or bit of property '{}' cannot be accessed directly",
            prop_name.text
        );
        let reported = self.report(codes::SYNTAX, span, message);
        self.help("assign the property to a variable first");
        reported
    }

    fn method_needs_brackets(&mut self, name: &ast::Name) -> Reported {
        let message = format!("'{}' is a METHOD and needs brackets", name.text);
        let reported = self.report(codes::TYPE_MISMATCH, name.span, message);
        self.help(format!("write {}() to call it", name.text));
        reported
    }

    /// Whether `name` resolves to a local/block variable, block member, or global variable
    /// (used to distinguish `Mode.Auto` from a variable or property access).
    pub(super) fn has_value_name(&self, name: &str) -> bool {
        if !matches!(self.find_variable(name), Ok(None)) {
            return true;
        }
        self.current_owner_block().is_some_and(|owner| {
            self.lookup_member(owner, name).is_some()
                || self.has_visible_declared_member(owner, name)
        })
    }

    fn check_step_indexes(&mut self, steps: &'a [Node<Step>]) {
        let indexes = steps.iter().filter_map(|step| match &step.value {
            Step::Index(indexes) => Some(indexes),
            Step::Member(_) | Step::Bit(_) | Step::Deref => None,
        });
        indexes.flatten().for_each(|index| self.check_only(index));
    }

    /// `ProgramName.VarName` (R-16.1.5).
    fn program_member(&mut self, prog: usize, step: &'a Node<Step>) -> Outcome<Found> {
        let owner = self.pous[prog].name().text.clone();
        let Step::Member(member) = &step.value else {
            let message = format!("PROGRAM '{owner}' expects a variable name after '.'");
            return Err(self.report(codes::NO_SUCH_MEMBER, step.span, message));
        };
        let position = match self.pous[prog].names.get(&NoCase(&member.text)) {
            Some(Local::Variable(position)) => *position,
            Some(Local::Wrong(reported, _)) => return Err(*reported),
            _ => {
                let message = format!("PROGRAM '{owner}' has no variable '{}'", member.text);
                return Err(self.report(codes::NO_SUCH_MEMBER, member.span, message));
            }
        };
        let class = self.pous[prog].variables[position].class;
        if class == Class::Temp {
            let message = format!(
                "'{}' is VAR_TEMP of PROGRAM '{owner}', so only '{owner}' itself can use it",
                member.text
            );
            return Err(self.report(codes::NO_SUCH_MEMBER, member.span, message));
        }
        let mut found = self.base(VarRef::Local(prog, position), member)?;
        if self.pou != Some(prog) {
            found.place.base = Base::Program(PouId(prog as u32), position as u32);
            found.is_loop_variable = false;
            found.read_only.get_or_insert(Reason::OtherProgram);
        }
        Ok(found)
    }

    pub(super) fn base(&mut self, var: VarRef, name: &'a ast::Name) -> Outcome<Found> {
        // A method or property cannot use VAR_TEMP or VAR_IN_OUT of its block (R-17.1.4).
        if let VarRef::Local(var_pou, i) = var {
            if self.pou != Some(var_pou) && self.pous[var_pou].block.is_some() {
                let class = self.pous[var_pou].variables[i].class;
                if matches!(class, Class::Temp | Class::InOut) {
                    let owner = self.pous[var_pou].name().text.clone();
                    let what = match class {
                        Class::Temp => "VAR_TEMP",
                        _ => "VAR_IN_OUT",
                    };
                    let message = format!(
                        "'{}' is {what} of '{owner}', which only exists while its body runs",
                        name.text
                    );
                    return Err(self.report(codes::NO_SUCH_MEMBER, name.span, message));
                }
            }
        }
        // The type may have an error, or need itself.
        let ty = self.variable_type(var, name.span)?;
        let info = self.variable(var);
        let class = info.class;
        let address = match info.declaration.and_then(|d| d.at.as_ref()) {
            Some(at) => Some(at.value?),
            None => None,
        };
        let read_only = match (class, address) {
            (Class::Constant, _) => Some(Reason::Constant),
            (Class::Input, _) => Some(Reason::OwnInput),
            (_, Some(address)) if address.area == Area::Input => Some(Reason::Input),
            _ => None,
        };
        let (base, steps, is_loop_variable) = match var {
            VarRef::Global(i) => (Base::Global(i as u32), Vec::new(), false),
            VarRef::Local(var_pou, i)
                if self.pou != Some(var_pou) && self.pous[var_pou].block.is_some() =>
            {
                (Base::This, vec![tree::Step::Member(i as u32)], false)
            }
            VarRef::Local(_, i) => (
                Base::Local(i as u32),
                Vec::new(),
                self.loop_variables.contains(&i),
            ),
        };
        Ok(Found {
            place: Place {
                base,
                steps,
                bit: None,
                ty,
            },
            read_only,
            is_loop_variable,
            is_bit: address.is_some_and(|a| a.size == AddressSize::Bit),
        })
    }

    fn step(
        &mut self,
        found: &mut Found,
        step: &'a Node<Step>,
        name: Option<&'a ast::Name>,
    ) -> Outcome<()> {
        if found.place.bit.is_some() {
            return Err(self.report(
                codes::NO_SUCH_MEMBER,
                step.span,
                "a single bit has no members",
            ));
        }
        let ty = found.place.ty;
        match &step.value {
            Step::Bit(bit) => {
                let bits = self.types.elementary(ty).filter(|e| is_bits(*e));
                let Some(bits) = bits else {
                    let type_name = self.types.name(ty);
                    let message = format!("{type_name} has no bits with a number");
                    let reported = self.report(codes::NO_SUCH_MEMBER, step.span, message);
                    if self.types.elementary(ty).is_some_and(is_integer) {
                        self.help("only BYTE, WORD, DWORD and LWORD do; convert the integer first");
                    }
                    return Err(reported);
                };
                let count = bits.size() * 8;
                if *bit >= count {
                    let message = format!("{} has bits 0 to {}", bits.name(), count - 1);
                    return Err(self.report(codes::OUT_OF_RANGE, step.span, message));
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
                    let reported = self.report(codes::BAD_INDEX, step.span, message);
                    if is_text {
                        if let Some(name) = name {
                            self.help(format!("MID({}, 1, n) gives character n", name.text));
                        }
                    }
                    return Err(reported);
                };
                let (bounds, element) = (bounds.clone(), *element);
                if bounds.len() != indexes.len() {
                    let message = format!(
                        "this array needs {} index{}, not {}",
                        bounds.len(),
                        if bounds.len() == 1 { "" } else { "es" },
                        indexes.len()
                    );
                    let reported = self.report(codes::BAD_INDEX, step.span, message);
                    let nested = matches!(self.types.get(element), Type::Array { .. });
                    if nested && indexes.len() > 1 {
                        self.help("it is an array of arrays: write a[i][j]");
                    } else if bounds.len() > 1 && indexes.len() == 1 {
                        self.help("write all indexes in one pair of brackets: a[i, j]");
                    }
                    return Err(reported);
                }
                let values: Vec<_> = indexes
                    .iter()
                    .zip(bounds)
                    .map(|(index, bounds)| self.index(index, bounds))
                    .collect();
                let values: Outcome<Vec<_>> = values.into_iter().collect();
                found.place.steps.push(tree::Step::Index(values?));
                found.place.ty = element;
            }
            Step::Deref => {
                return Err(self.report(
                    codes::NOT_SUPPORTED,
                    step.span,
                    "^ is not supported: there are no pointers; use VAR_IN_OUT",
                ));
            }
        }
        Ok(())
    }

    /// Position and type of a member. Changes what may be written.
    fn member(&mut self, found: &mut Found, name: &'a ast::Name) -> Outcome<(u32, TypeId)> {
        let ty = found.place.ty;
        let owner = self.types.name(ty);
        match self.types.get(ty) {
            Type::Structure(structure) => {
                if let Some(position) = structure.positions.find(&name.text) {
                    let ty = structure.members[position].ty;
                    return Ok((position as u32, ty));
                }
                Err(self.no_member(name, ty))
            }
            Type::StandardBlock(block) => {
                let block = *block;
                let mut members = block.members().iter();
                let position = members
                    .position(|m| !m.flags.hidden && m.name.eq_ignore_ascii_case(&name.text));
                let Some(position) = position else {
                    let property = self.misplaced_property(block, name);
                    return Err(property.unwrap_or_else(|| self.no_member(name, ty)));
                };
                let member = &block.members()[position];
                if member.flags.output {
                    found.read_only.get_or_insert(Reason::BlockOutput);
                }
                Ok((position as u32, TypeId::of(member.ty)))
            }
            Type::Block(pou, _) => {
                let pou = pou.0 as usize;
                let position = match self.pous[pou].names.get(&NoCase(&name.text)) {
                    Some(Local::Variable(position)) => *position,
                    Some(Local::Wrong(reported, _)) => return Err(*reported),
                    _ => return Err(self.no_member(name, ty)),
                };
                let class = self.pous[pou].variables[position].class;
                if class == Class::Output {
                    found.read_only.get_or_insert(Reason::BlockOutput);
                }
                let what = match class {
                    Class::Input | Class::Output => {
                        let ty = self.variable_type(VarRef::Local(pou, position), name.span)?;
                        return Ok((position as u32, ty));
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
                let reported = self.report(codes::NO_SUCH_MEMBER, name.span, message);
                self.help("the inputs and outputs of an instance can be used from outside");
                Err(reported)
            }
            _ => {
                let message = format!("{owner} has no members");
                Err(self.report(codes::NO_SUCH_MEMBER, name.span, message))
            }
        }
    }

    /// Reports a member that doesn't exist.
    pub(super) fn no_member(&mut self, name: &ast::Name, ty: TypeId) -> Reported {
        let owner = self.types.name(ty);
        let message = format!("{owner} has no member '{}'", name.text);
        let reported = self.report(codes::NO_SUCH_MEMBER, name.span, message);
        let Some(left) = self.suggestions.checked_sub(1) else {
            return reported;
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
                let pou = pou.0 as usize;
                let variables = self.pous[pou].variables.iter();
                let seen = variables.filter(|v| matches!(v.class, Class::Input | Class::Output));
                let mut list: Vec<String> = seen.map(|v| v.name.text.to_string()).collect();
                if let Some(members) = self.block_members.get(&pou) {
                    for &m_name in &members.order {
                        if let Some(&entry) = members.by_name.get(&NoCase(m_name)) {
                            let (vis_block, vis) = match entry {
                                MemberEntry::Method(m) => (m.visibility_block, m.visibility),
                                MemberEntry::Property(p) => (p.visibility_block, p.visibility),
                            };
                            if self.can_access_member(vis_block, vis) {
                                list.push(m_name.to_string());
                            }
                        }
                    }
                }
                list
            }
            Type::Interface(iface) => {
                let pou = iface.pou.0 as usize;
                self.block_members
                    .get(&pou)
                    .map(|m| m.order.iter().map(|s| (*s).to_string()).collect())
                    .unwrap_or_default()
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
        reported
    }

    /// A name that is no variable. Once for each name in a POU.
    pub(super) fn undeclared(&mut self, name: &'a ast::Name) -> Reported {
        let quoted = self.source_text(name.span).starts_with('"');
        let is_no_name = !name.text.is_ascii() || name.text.bytes().all(|b| b == b'_');
        if let (Some(reported), true) = (name.wrong, quoted || is_no_name) {
            // A name in quotes may also have been meant as a string.
            return reported;
        }
        let key = (self.pou, NoCase(&name.text));
        if let Some(reported) = self.undeclared.get(&key) {
            return *reported;
        }
        let reported = self.report_undeclared(name);
        self.undeclared.insert(key, reported);
        reported
    }

    fn report_undeclared(&mut self, name: &'a ast::Name) -> Reported {
        let what = match self.names.get(&NoCase(&name.text)) {
            Some(Item::Pou(i)) => {
                let (code, message, help) = match self.pous[*i].source.kind() {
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
                        codes::TYPE_MISMATCH,
                        format!("'{}' is a PROGRAM, not a variable", name.text),
                        format!("read one of its variables: {}.Name", name.text),
                    ),
                    PouKind::Interface => (
                        codes::TYPE_MISMATCH,
                        format!("'{}' is an INTERFACE, not a variable", name.text),
                        format!("declare a variable: x : {};", name.text),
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
            let reported = self.report(code, name.span, message);
            self.help(help);
            return reported;
        }
        let message = format!("'{}' is not declared", name.text);
        let reported = self.report(codes::UNDECLARED, name.span, message);
        if let Some(enumeration) = self.enumeration_with(&name.text) {
            self.help(format!("write {enumeration}#{}", name.text));
        } else if let Some(like) = self.suggestion(&name.text, &[]) {
            self.help(format!("did you mean {like}?"));
        }
        reported
    }

    /// An enumeration that has a value with this name: the one that is wanted here, or else one
    /// of the project, or else the one that each project has.
    fn enumeration_with(&mut self, value: &str) -> Option<String> {
        self.suggestions = self.suggestions.checked_sub(1)?;
        let (standard, own) = self.type_infos.split_at(ALARM_CLASS_INDEX + 1);
        let types = own.iter().chain(standard).filter_map(|info| match info.ty {
            Lazy::Done(ty) => Some(ty),
            _ => None,
        });
        self.wanted.into_iter().chain(types).find_map(|ty| {
            let Type::Enumeration(enumeration) = self.types.get(ty) else {
                return None;
            };
            enumeration.positions.find(value)?;
            Some(enumeration.name.clone())
        })
    }

    /// The target of an assignment, `=>` or `VAR_IN_OUT`: a variable, property or address.
    pub(super) fn target(&mut self, node: &'a Node<Expr>) -> Target<'a> {
        match &node.value {
            Expr::Bad(reported) => Target::Bad(*reported),
            Expr::Address(address) => {
                Target::Found(Found::io(*address, TypeId::of(address.size.types()[0])))
            }
            Expr::Variable(variable) => {
                if let ast::VarBase::Name(name) = &variable.base {
                    let is_enum = !self.has_value_name(&name.text)
                        && matches!(self.names.get(&NoCase(&name.text)), Some(Item::Type(_)));
                    if is_enum && !variable.steps.is_empty() {
                        return Target::NoPlace;
                    }
                }
                match self.resolve_variable(&variable.base, &variable.steps) {
                    Ok(ResolvedPlace::Place(found)) => Target::Found(found),
                    Ok(ResolvedPlace::Property(prop)) => Target::Property(prop),
                    Ok(ResolvedPlace::BareSuper(span)) => Target::BareSuper(span),
                    Err(reported) => Target::Bad(reported),
                }
            }
            Expr::Null | Expr::Brackets(_) | Expr::Literal(_) | Expr::EnumValue(..) => {
                Target::NoPlace
            }
            Expr::Unary(..) | Expr::Chain { .. } | Expr::Call(_) => {
                // It can have errors of its own.
                match self.expression(node) {
                    Operand::Bad(reported) => Target::Bad(reported),
                    _ => Target::NoPlace,
                }
            }
        }
    }

    /// Reports a place that can't be written.
    pub(super) fn check_writable(&mut self, found: &Found, span: Span) -> Outcome<()> {
        let text = |c: &Self| c.source_text(span).to_string();
        if found.is_loop_variable {
            let message = format!(
                "'{}' is the variable of a FOR and can't be changed in it",
                text(self)
            );
            let reported = self.report(codes::LOOP_VARIABLE_CHANGED, span, message);
            self.help("use EXIT to leave the loop, or WHILE for other steps");
            return Err(reported);
        }
        if let Some(reason) = found.read_only {
            let message = self.reason_text(reason, &text(self));
            return Err(self.report(codes::NOT_WRITABLE, span, message));
        }
        Ok(())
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

pub(super) enum Target<'a> {
    Found(Found),
    Property(PropertyAccess<'a>),
    BareSuper(Span),
    /// A value without a place, such as `a + b`.
    NoPlace,
    Bad(Reported),
}
