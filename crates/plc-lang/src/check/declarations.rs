//! Names of the project, types, and the variables of each POU (chapters 2 to 4).

use std::sync::Arc;

use plc_vm::memory::{MAX_DIMENSIONS, MAX_MEMORY, MAX_TEXT, MAX_TYPE_DEPTH};
use plc_vm::Block;

use super::alarms::ALARM_EXAMPLE;
use super::*;
use crate::ast::{Declaration, Part, Section, TypeBody, TypeExpr};
use crate::stdlib::{is_standard, split_conversion};
use crate::types::{Enumeration, InterfaceType, Layout, Member, Packer, Positions, Structure, Type};

/// Names of types that people bring from TIA and TwinCAT.
const FOREIGN_TYPES: &[(&str, &str)] = &[
    ("VOID", "a FUNCTION without a result has no type at all"),
    ("BIT", "use BOOL"),
    ("IEC_TIMER", "declare a TON, TOF or TP"),
    ("TON_TIME", "use TON"),
    ("TOF_TIME", "use TOF"),
    ("TP_TIME", "use TP"),
    ("IEC_COUNTER", "declare a CTU, CTD or CTUD"),
    ("CTU_INT", "use CTU"),
    ("CTD_INT", "use CTD"),
    ("CTUD_INT", "use CTUD"),
    ("S5TIME", "use TIME"),
];

/// R-3.1.1, R-17.1.3, R-17.2.4.
fn is_allowed(section: SectionKind, source: Option<PouSource<'_>>) -> bool {
    use SectionKind::*;
    match source {
        None => section == Global,
        Some(src) if src.is_accessor() => matches!(section, Var | Temp),
        Some(src) => match src.kind() {
            PouKind::Program => matches!(section, Var | Temp | External),
            PouKind::FunctionBlock | PouKind::Function => section != Global,
            PouKind::Interface => false,
        },
    }
}

impl<'a> Checker<'a, '_> {
    // Step 1: names

    pub(super) fn declare(&mut self, parsed: &'a [Parsed]) {
        self.declare_alarm_class();
        for file in parsed {
            self.file = file.file;
            for part in &file.parts {
                match part {
                    Part::Pou(pou) => self.declare_pou(pou),
                    Part::Interface(iface) => self.declare_interface(iface),
                    Part::Types(types) => {
                        for declaration in types {
                            let item = Item::Type(self.type_infos.len());
                            self.declare_name(&declaration.name, item);
                            self.type_infos.push(TypeInfo {
                                file: self.file,
                                declaration,
                                ty: Lazy::NotYet,
                                depth: 0,
                                start: Lazy::NotYet,
                            });
                        }
                    }
                    Part::Section(section) => self.declare_globals(section),
                }
            }
        }
        self.reserve_conversions();
    }

    /// `Mode_TO_INT` belongs to the enumeration `Mode`, and to every other name of it (R-1.3.6).
    fn reserve_conversions(&mut self) {
        let pous = self
            .pous
            .iter()
            .filter(|pou| pou.source.is_top_level())
            .map(|pou| (pou.file, pou.name()));
        let types = self
            .type_infos
            .iter()
            .map(|ty| (ty.file, &ty.declaration.name));
        let reserved: Vec<_> = pous
            .chain(types)
            .filter(|(_, name)| {
                split_conversion(&name.text)
                    .filter(|(_, to)| to.eq_ignore_ascii_case("INT"))
                    .is_some_and(|(from, _)| self.names_enumeration(from))
            })
            .collect();
        for (file, name) in reserved {
            self.file = file;
            let message = format!(
                "'{}' is the conversion of the enumeration '{}'",
                name.text,
                &name.text[..name.text.len() - "_TO_INT".len()]
            );
            let reported = self.report(codes::RESERVED_NAME, name.span, message);
            let wrong = Item::Wrong(reported, file, name.span);
            self.names.insert(NoCase(&name.text), wrong);
        }
    }

    /// Whether this is an enumeration or another name of one. Nothing is worked out yet.
    fn names_enumeration(&self, name: &str) -> bool {
        let mut name = name;
        // As many names as there can be inside each other.
        for _ in 0..=MAX_TYPE_DEPTH {
            let Some(Item::Type(ty)) = self.names.get(&NoCase(name)) else {
                return false;
            };
            match &self.type_infos[*ty].declaration.body {
                TypeBody::Enumeration { .. } => return true,
                TypeBody::Alias { ty, .. } => match &ty.value {
                    TypeExpr::Name(next) => name = &next.text,
                    _ => return false,
                },
                TypeBody::Structure { .. } | TypeBody::Bad(_) => return false,
            }
        }
        false
    }

    /// Adds a name of the project (R-2.2.1).
    fn declare_name(&mut self, name: &'a ast::Name, item: Item) {
        if name.text.is_empty() {
            return;
        }
        if is_standard(&name.text) && !matches!(item, Item::Global(_)) {
            let message = format!(
                "'{}' is a name of the standard library; only a variable can have it",
                name.text
            );
            let reported = self.report(codes::RESERVED_NAME, name.span, message);
            let wrong = Item::Wrong(reported, self.file, name.span);
            self.names.insert(NoCase(&name.text), wrong);
            return;
        }
        if let Some(first) = self.names.get(&NoCase(&name.text)) {
            if matches!(first, Item::Type(ALARM_CLASS_INDEX)) {
                let message = format!("'{}' is a type of the language", name.text);
                let reported = self.report(codes::RESERVED_NAME, name.span, message);
                let wrong = Item::Wrong(reported, self.file, name.span);
                self.names.insert(NoCase(&name.text), wrong);
                return;
            }
            let (file, span) = match *first {
                Item::Pou(i) => (self.pous[i].file, self.pous[i].name().span),
                Item::Type(i) => {
                    let info = &self.type_infos[i];
                    (info.file, info.declaration.name.span)
                }
                Item::Global(i) => (self.globals[i].file, self.globals[i].name.span),
                Item::Wrong(_, file, span) => (file, span),
            };
            let place = self.place_text(file, span);
            let message = format!(
                "'{}' is already declared on {place} (upper and lower case are the same)",
                name.text
            );
            let reported = self.report(codes::DUPLICATE_NAME, name.span, message);
            // Nobody knows which one is meant where the name is used.
            let wrong = Item::Wrong(reported, file, span);
            self.names.insert(NoCase(&name.text), wrong);
            return;
        }
        self.names.insert(NoCase(&name.text), item);
    }

    fn declare_pou(&mut self, pou: &'a ast::Pou) {
        let (is_abstract, is_final) = self.check_pou_modifiers(pou);
        let index = self.pous.len();
        self.declare_name(&pou.name, Item::Pou(index));
        let block = (pou.kind == PouKind::FunctionBlock).then(|| {
            let name = pou.name.text.to_string();
            self.types.add(Type::Block(PouId(index as u32), name))
        });
        self.pous.push(PouInfo {
            file: self.file,
            source: PouSource::TopLevel(pou),
            role: PouRole::TopLevel,
            block,
            interface: None,
            extends: None,
            extends_error: None,
            implements: Vec::new(),
            is_abstract,
            is_final,
            body_family: None,
            inherited_vars: 0,
            called_super: false,
            names: HashMap::new(),
            variables: Vec::new(),
            in_outs: Vec::new(),
            inputs: Vec::new(),
            wrong_parameters: None,
            call_sites: Vec::new(),
            body: Vec::new(),
        });
        if pou.kind == PouKind::FunctionBlock {
            self.declare_block_members(index, pou);
        }
    }

    fn declare_interface(&mut self, iface: &'a ast::Interface) {
        let index = self.pous.len();
        self.declare_name(&iface.name, Item::Pou(index));
        let ty = self.types.add(Type::Interface(InterfaceType {
            pou: PouId(index as u32),
            name: iface.name.text.to_string(),
            extends: Vec::new(),
        }));
        self.pous.push(PouInfo {
            file: self.file,
            source: PouSource::Interface(iface),
            role: PouRole::TopLevel,
            block: None,
            interface: Some(ty),
            extends: None,
            extends_error: None,
            implements: Vec::new(),
            is_abstract: false,
            is_final: false,
            body_family: None,
            inherited_vars: 0,
            called_super: false,
            names: HashMap::new(),
            variables: Vec::new(),
            in_outs: Vec::new(),
            inputs: Vec::new(),
            wrong_parameters: None,
            call_sites: Vec::new(),
            body: Vec::new(),
        });
        self.declare_interface_members(index, iface);
    }

    fn declare_globals(&mut self, section: &'a Section) {
        self.check_section(section, None);
        for declaration in &section.declarations {
            for name in &declaration.names {
                self.declare_name(name, Item::Global(self.globals.len()));
                let info = self.new_variable(section, declaration, name);
                self.globals.push(info);
            }
        }
    }

    fn new_variable(
        &self,
        section: &Section,
        declaration: &'a Declaration,
        name: &'a ast::Name,
    ) -> VarInfo<'a> {
        let class = match section.kind {
            _ if section.constant.is_some() => Class::Constant,
            SectionKind::Var | SectionKind::Global | SectionKind::External => Class::Var,
            SectionKind::Input => Class::Input,
            SectionKind::Output => Class::Output,
            SectionKind::InOut => Class::InOut,
            SectionKind::Temp => Class::Temp,
        };
        VarInfo {
            file: self.file,
            name,
            declaration: Some(declaration),
            ty: Lazy::NotYet,
            type_depth: 0,
            class,
            retain: section.retain.is_some(),
            start: Start::Default,
            alarm: None,
            value: Lazy::NotYet,
            depth: 0,
            used_in: Vec::new(),
            used_in_start: false,
            origin: None,
        }
    }

    /// Whether the section may stand here, with these words (R-3.1.1, R-3.1.2, R-17.1.3, R-17.2.4,
    /// R-18.1.1), and what counts for all its declarations.
    fn check_section(&mut self, section: &'a Section, source: Option<PouSource<'_>>) {
        use SectionKind::*;
        let keyword = section.kind.text();
        let in_interface = self.pou.is_some_and(|p| match self.pous[p].role {
            PouRole::Method { owner, .. }
            | PouRole::PropertyGet { owner, .. }
            | PouRole::PropertySet { owner, .. } => {
                self.pous[owner.0 as usize].interface.is_some()
            }
            PouRole::TopLevel => false,
        });
        let allowed = if in_interface {
            match source {
                Some(PouSource::Method(_)) => matches!(section.kind, Input | Output | InOut),
                _ => false,
            }
        } else {
            is_allowed(section.kind, source)
        };
        if !allowed {
            match source {
                None => {
                    let message = format!("{keyword} stands outside a POU; only VAR_GLOBAL can");
                    self.report(codes::BAD_SECTION, section.keyword, message);
                    self.help(
                        "variables of the program stand between PROGRAM Main and its statements",
                    );
                }
                Some(PouSource::PropertyGet(..)) if in_interface => {
                    let message = format!("{keyword} can't stand in GET of an INTERFACE");
                    self.report(codes::BAD_SECTION, section.keyword, message);
                }
                Some(PouSource::PropertySet(..)) if in_interface => {
                    let message = format!("{keyword} can't stand in SET of an INTERFACE");
                    self.report(codes::BAD_SECTION, section.keyword, message);
                }
                Some(PouSource::Method(_)) if in_interface => {
                    let message = format!(
                        "{keyword} can't stand in a METHOD of an INTERFACE; only VAR_INPUT, VAR_OUTPUT and VAR_IN_OUT can"
                    );
                    self.report(codes::BAD_SECTION, section.keyword, message);
                }
                Some(PouSource::PropertyGet(..)) => {
                    let message =
                        format!("{keyword} can't stand in GET; use VAR, VAR_TEMP or VAR CONSTANT");
                    self.report(codes::BAD_SECTION, section.keyword, message);
                }
                Some(PouSource::PropertySet(..)) => {
                    let message =
                        format!("{keyword} can't stand in SET; use VAR, VAR_TEMP or VAR CONSTANT");
                    self.report(codes::BAD_SECTION, section.keyword, message);
                }
                Some(PouSource::Method(_)) => {
                    let message = format!("{keyword} can't stand in a METHOD");
                    self.report(codes::BAD_SECTION, section.keyword, message);
                }
                Some(PouSource::Interface(_)) => {
                    let message = format!("{keyword} can't stand in an INTERFACE");
                    self.report(codes::BAD_SECTION, section.keyword, message);
                }
                Some(PouSource::TopLevel(pou)) => {
                    let message = format!("{keyword} can't stand in a {}", pou.kind.text());
                    self.report(codes::BAD_SECTION, section.keyword, message);
                }
            }
        }
        if let Some(span) = section.constant {
            if !matches!(section.kind, Var | Global | External) {
                let message = format!("CONSTANT can't follow {keyword}; use VAR CONSTANT");
                self.report(codes::BAD_SECTION, span, message);
            }
        }
        if let Some(span) = section.retain {
            let place = match section.kind {
                Global => true,
                Var => matches!(
                    source,
                    Some(PouSource::TopLevel(p)) if p.kind != PouKind::Function
                ),
                _ => false,
            };
            if section.constant.is_some() {
                let message = "a constant never changes, so it can't be RETAIN";
                self.report(codes::BAD_SECTION, span, message);
            } else if !place {
                let message = "RETAIN is for VAR in a PROGRAM or FUNCTION_BLOCK, and VAR_GLOBAL";
                self.report(codes::BAD_SECTION, span, message);
            }
        }
        for declaration in &section.declarations {
            if let (Some(start), External) = (&declaration.start, section.kind) {
                self.no_start_value(keyword, start.span);
            }
            if let Some(at) = &declaration.at {
                self.check_at(section, declaration, at.span, source);
            }
        }
    }

    fn no_start_value(&mut self, keyword: &str, span: Span) {
        let message = format!("a {keyword} has no start value: it is a variable of someone else");
        self.report(codes::BAD_SECTION, span, message);
    }

    /// R-3.7.2, without the type.
    fn check_at(
        &mut self,
        section: &Section,
        declaration: &Declaration,
        span: Span,
        source: Option<PouSource<'_>>,
    ) {
        let place = match section.kind {
            SectionKind::Global => true,
            SectionKind::Var => {
                matches!(source, Some(PouSource::TopLevel(p)) if p.kind == PouKind::Program)
            }
            _ => false,
        };
        let message = if !place {
            "AT can only be used in VAR of the PROGRAM and in VAR_GLOBAL"
        } else if section.constant.is_some() || section.retain.is_some() {
            "a variable with AT can't be CONSTANT or RETAIN"
        } else if declaration.names.len() > 1 {
            "an address belongs to one name; declare the others on their own line"
        } else if let Some(start) = &declaration.start {
            let message = "a variable with AT has no start value: its value is that of the address";
            self.report(codes::BAD_SECTION, start.span, message);
            return;
        } else {
            return;
        };
        self.report(codes::BAD_AT, span, message);
    }

    // Step 2 and 3: types and variables

    pub(super) fn declare_variables(&mut self) {
        for ty in 0..self.type_infos.len() {
            // Its error is there already.
            let _ = self.named_type(ty);
        }
        self.global_types();
        // 1. PROGRAMs and top-level FUNCTIONs.
        for pou in 0..self.pous.len() {
            if self.pous[pou].source.is_top_level() && self.pous[pou].block.is_none() {
                self.elsewhere(self.pous[pou].file, Some(pou), |c| c.pou_variables(pou));
            }
        }
        // 2. FUNCTION_BLOCKs in base-before-derived order so derived blocks inherit variables.
        let fb_order = self.fb_order.clone();
        for fb in fb_order {
            self.inherit_block_variables(fb);
            self.elsewhere(self.pous[fb].file, Some(fb), |c| c.pou_variables(fb));
            self.check_member_variable_collisions(fb);
        }
        // 3. Property types (once per property, initializing variable 0 of GET and SET).
        self.declare_property_types();
        // 4. Member POUs (METHOD, GET, SET).
        for pou in 0..self.pous.len() {
            if !self.pous[pou].source.is_top_level() {
                self.elsewhere(self.pous[pou].file, Some(pou), |c| c.pou_variables(pou));
            }
        }
        self.block_layouts();
        // Now all sizes are known.
        for global in 0..self.globals.len() {
            self.check_size(VarRef::Global(global));
        }
        for pou in 0..self.pous.len() {
            let start = self.pous[pou].inherited_vars;
            for variable in start..self.pous[pou].variables.len() {
                self.check_size(VarRef::Local(pou, variable));
            }
        }
    }

    fn global_types(&mut self) {
        for i in 0..self.globals.len() {
            let var = VarRef::Global(i);
            // A type or constant can have needed it before. Its errors are there then.
            if matches!(self.globals[i].ty, Lazy::NotYet) {
                self.work_out_type(var);
            }
            self.check_variable_type(var);
        }
    }

    /// Works out the type of a variable, for all names of its declaration: `a, b : INT` has one
    /// type, and one error when it is wrong.
    pub(super) fn work_out_type(&mut self, var: VarRef) -> TypeId {
        let info = self.variable(var);
        let (file, name, declaration) = (info.file, info.name, info.declaration);
        let pou = self.pou_of(var);
        let is_same = |other: &VarInfo<'a>| match (other.declaration, declaration) {
            (Some(a), Some(b)) => std::ptr::eq(a, b),
            // Only the result of a FUNCTION has none.
            (None, None) => true,
            _ => false,
        };
        let (all, at) = match var {
            VarRef::Global(i) => (&self.globals, i),
            VarRef::Local(pou, i) => (&self.pous[pou].variables, i),
        };
        let first = all[..at]
            .iter()
            .rposition(|v| !is_same(v))
            .map_or(0, |i| i + 1);
        let count = all[first..].iter().take_while(|v| is_same(v)).count();
        let each = |c: &mut Self, set: &dyn Fn(&mut VarInfo<'a>)| {
            let all = match var {
                VarRef::Global(_) => &mut c.globals,
                VarRef::Local(pou, _) => &mut c.pous[pou].variables,
            };
            all[first..first + count].iter_mut().for_each(set);
        };

        each(self, &|info| info.ty = Lazy::Busy);
        let before = std::mem::take(&mut self.met);
        let ty = self.elsewhere(file, pou, |c| match declaration {
            Some(declaration) => c.declared_type(declaration),
            None => match pou.and_then(|pou| c.pous[pou].source.result_type_expr()) {
                Some(result) => c.type_of(result),
                None => TypeId::unknown(c.bug(name.span, "a variable without a declaration")),
            },
        });
        let depth = self.met;
        self.met = before.max(depth);
        each(self, &|info| {
            info.ty = Lazy::Done(ty);
            info.type_depth = depth;
        });
        ty
    }

    /// Whether a variable of its kind can have its type.
    fn check_variable_type(&mut self, var: VarRef) {
        let info = self.variable(var);
        let Lazy::Done(ty) = info.ty else {
            return;
        };
        let (file, class, pou) = (info.file, info.class, self.pou_of(var));
        let source = pou.map(|pou| self.pous[pou].source);
        if info.declaration.is_none() && source.is_some_and(|s| s.is_accessor()) {
            // Checked once per PROPERTY in `declare_property_types`.
            return;
        }
        let result = || pou.and_then(|pou| self.pous[pou].source.result_type_expr());
        let node = info.declaration.map(|d| &d.ty).or_else(result);
        // An ALARM can't stand here at all, so its start value is no second mistake.
        let start = info
            .declaration
            .filter(|d| class == Class::InOut && std::ptr::eq(&d.names[0], info.name))
            .and_then(|d| d.start.as_ref())
            .filter(|_| !self.is_alarm(ty));
        if let Some(start) = start {
            self.elsewhere(file, pou, |c| c.no_start_value("VAR_IN_OUT", start.span));
        }
        let Some(node) = node else {
            return;
        };
        let is_right = self.elsewhere(file, pou, |c| {
            c.check_block_place(ty, class, source, node.span)
        });
        if let Err(reported) = is_right {
            self.variable_mut(var).ty = Lazy::Done(TypeId::unknown(reported));
        }
    }

    /// The type of a declaration, with its address if it has one (R-3.7.3).
    fn declared_type(&mut self, declaration: &'a Declaration) -> TypeId {
        let ty = self.type_of(&declaration.ty);
        let Some(Node {
            value: Ok(address),
            span,
        }) = &declaration.at
        else {
            return ty;
        };
        let types = address.size.types();
        let fits = self
            .types
            .elementary(ty)
            .is_some_and(|ty| types.contains(&ty));
        if !fits && !ty.is_unknown() {
            let names: Vec<_> = types.iter().map(|ty| ty.name()).collect();
            let message = format!(
                "{} doesn't fit this address, which can be {}",
                self.types.name(ty),
                names.join(", ")
            );
            let place = declaration.ty.span.to(*span).to(declaration.ty.span);
            self.report(codes::BAD_AT, place, message);
        }
        ty
    }

    /// Names, types and classes of all variables of a POU.
    fn pou_variables(&mut self, index: usize) {
        let source = self.pous[index].source;
        let is_accessor = source.is_accessor();
        let own_start = self.pous[index].variables.len();
        if !is_accessor && source.kind() == PouKind::Function && source.result_type_expr().is_some()
        {
            let name = source.name();
            let info = VarInfo {
                file: self.file,
                name,
                declaration: None,
                ty: Lazy::NotYet,
                type_depth: 0,
                class: Class::Result,
                retain: false,
                start: Start::Default,
                alarm: None,
                value: Lazy::NotYet,
                depth: 0,
                used_in: Vec::new(),
                used_in_start: false,
                origin: None,
            };
            self.pous[index].variables.push(info);
            self.pous[index]
                .names
                .insert(NoCase(&name.text), Local::Variable(own_start));
        }
        // First all names: a length of an array may be a constant that stands below it.
        let mut externals = Vec::new();
        for section in source.sections() {
            self.check_section(section, Some(source));
            for declaration in &section.declarations {
                for name in &declaration.names {
                    self.local_name(index, section, declaration, name);
                }
                if section.kind == SectionKind::External {
                    externals.push((section, declaration));
                }
            }
        }
        for i in own_start..self.pous[index].variables.len() {
            let var = VarRef::Local(index, i);
            if matches!(self.variable(var).ty, Lazy::NotYet) {
                self.work_out_type(var);
            }
            self.check_variable_type(var);
            if !is_accessor {
                let class = self.variable(var).class;
                if class == Class::InOut {
                    self.pous[index].in_outs.push(i);
                }
                if matches!(class, Class::Input | Class::InOut) {
                    self.pous[index].inputs.push(i);
                }
            }
        }
        for (section, declaration) in externals {
            let ty = self.declared_type(declaration);
            self.check_external(section, declaration, ty);
        }
    }

    /// Adds a name of a POU (R-3.1.5, R-3.1.7, R-17.1.5, R-17.3.3).
    fn local_name(
        &mut self,
        index: usize,
        section: &'a Section,
        declaration: &'a Declaration,
        name: &'a ast::Name,
    ) {
        let external = section.kind == SectionKind::External;
        let global = match self.item(&name.text) {
            Ok(Some(Item::Global(i))) => Some(Ok(i)),
            Err(reported) => Some(Err(reported)),
            _ => None,
        };
        let pou = &self.pous[index];
        let is_pou = pou.name().text.eq_ignore_ascii_case(&name.text);
        let ancestor_member = pou
            .extends
            .and_then(|base| self.find_declared_member_in_hierarchy(base, &name.text));
        let pou = &self.pous[index];
        if is_pou || pou.names.contains_key(&NoCase(&name.text)) || ancestor_member.is_some() {
            let (first_file, first_span) = match pou.names.get(&NoCase(&name.text)) {
                Some(Local::Variable(i)) if !is_pou => {
                    let v = &pou.variables[*i];
                    (v.file, v.name.span)
                }
                Some(Local::Wrong(_, first)) => (pou.file, *first),
                _ if is_pou => (pou.file, pou.name().span),
                _ => ancestor_member.unwrap_or((pou.file, pou.name().span)),
            };
            let place = self.place_text(first_file, first_span);
            let message = format!(
                "'{}' is already declared on {place} (upper and lower case are the same)",
                name.text
            );
            let reported = self.report(codes::DUPLICATE_NAME, name.span, message);
            // It still has a type and a start value to check.
            if !external {
                let info = self.new_variable(section, declaration, name);
                self.pous[index].variables.push(info);
            }
            let pou = &mut self.pous[index];
            let wrong = Local::Wrong(reported, first_span);
            let before = pou.names.insert(NoCase(&name.text), wrong);
            let is_parameter = |i: usize| {
                let class = pou.variables[i].class;
                matches!(class, Class::Input | Class::Output | Class::InOut)
            };
            let was_parameter = matches!(before, Some(Local::Variable(i)) if is_parameter(i));
            if was_parameter || !external && is_parameter(pou.variables.len() - 1) {
                pou.wrong_parameters = Some(reported);
            }
            return;
        }
        let local = if external {
            Local::External(global.unwrap_or_else(|| {
                let message = format!("there is no global variable '{}'", name.text);
                let reported = self.report(codes::EXTERNAL_MISMATCH, name.span, message);
                self.help("declare it in VAR_GLOBAL");
                Err(reported)
            }))
        } else {
            let hides_member = match self.pous[index].role {
                PouRole::Method { owner, .. }
                | PouRole::PropertyGet { owner, .. }
                | PouRole::PropertySet { owner, .. } => {
                    self.check_hides_member(owner.0 as usize, name)
                }
                PouRole::TopLevel => false,
            };
            if !hides_member {
                if let Some(Ok(global)) = global {
                    let (file, span) = (self.globals[global].file, self.globals[global].name.span);
                    let place = self.place_text(file, span);
                    let message = format!("'{}' hides the global variable on {place}", name.text);
                    self.warn(codes::HIDES_GLOBAL, name.span, message);
                }
            }
            let info = self.new_variable(section, declaration, name);
            self.pous[index].variables.push(info);
            Local::Variable(self.pous[index].variables.len() - 1)
        };
        self.pous[index].names.insert(NoCase(&name.text), local);
    }

    /// R-3.1.6.
    fn check_external(&mut self, section: &Section, declaration: &'a Declaration, ty: TypeId) {
        for name in &declaration.names {
            // Without one, or with two, it has an error already.
            let Ok(Some(Item::Global(global))) = self.item(&name.text) else {
                continue;
            };
            let var = VarRef::Global(global);
            let is_constant = self.variable(var).class == Class::Constant;
            // An error in one of the types is there already.
            let types = (self.variable_type(var, name.span), ty.known());
            if section.constant.is_some() != is_constant {
                let message = if is_constant {
                    format!(
                        "the global variable '{}' is CONSTANT; write VAR_EXTERNAL CONSTANT",
                        name.text
                    )
                } else {
                    format!("the global variable '{}' isn't CONSTANT", name.text)
                };
                self.report(codes::EXTERNAL_MISMATCH, name.span, message);
            } else if let (Ok(its), Ok(ty)) = types {
                if its == ty {
                    continue;
                }
                let message = format!(
                    "the global variable '{}' is {}, not {}",
                    name.text,
                    self.types.name(its),
                    self.types.name(ty)
                );
                self.report(codes::EXTERNAL_MISMATCH, name.span, message);
            }
        }
    }

    /// R-4.6.3, R-17.1.3, R-17.3.7, R-19.1.7.
    fn check_block_place(
        &mut self,
        ty: TypeId,
        class: Class,
        source: Option<PouSource<'_>>,
        span: Span,
    ) -> Outcome<()> {
        if class == Class::Constant && self.types.has_interface(ty) {
            return Err(self.report(
                codes::BAD_TYPE,
                span,
                "a constant can't have an interface in it",
            ));
        }
        if !self.types.has_block(ty) {
            return Ok(());
        }
        if self.has_abstract_block(ty) {
            let is_direct_abstract_in_out = class == Class::InOut
                && matches!(
                    self.types.get(ty),
                    Type::Block(pou, _) if self.pous[pou.0 as usize].is_abstract
                );
            if !is_direct_abstract_in_out {
                let name = self.types.name(ty);
                let message = format!("cannot instantiate ABSTRACT FUNCTION_BLOCK {name}");
                return Err(self.report(codes::BAD_TYPE, span, message));
            }
        }
        let is_function_like = source.is_some_and(|s| s.kind() == PouKind::Function);
        let what = match class {
            Class::InOut if self.is_alarm(ty) => {
                "an ALARM can't be a VAR_IN_OUT, because its text stands where it is declared"
            }
            Class::InOut => return Ok(()),
            Class::Var if !is_function_like => return Ok(()),
            Class::Var => match source {
                Some(PouSource::Method(_)) => {
                    "a METHOD keeps nothing between calls, so it can't have an instance"
                }
                Some(PouSource::PropertyGet(..) | PouSource::PropertySet(..)) => {
                    "a PROPERTY keeps nothing between calls, so it can't have an instance"
                }
                _ => "a FUNCTION keeps nothing between calls, so it can't have an instance",
            },
            Class::Temp => "an instance must keep its values, so it can't be in VAR_TEMP",
            Class::Input => "an instance can't be copied; pass it as VAR_IN_OUT",
            Class::Output => "an instance can't be an output; its caller can read its members",
            Class::Result => "an instance can't be the result of a FUNCTION or METHOD",
            Class::Constant => "an instance can't be a constant",
        };
        Err(self.report(codes::BAD_TYPE, span, what))
    }

    // Types

    /// The type that an expression stands for. After an error it is unknown.
    pub(super) fn type_of(&mut self, node: &'a Node<TypeExpr>) -> TypeId {
        self.good_type(node).unwrap_or_else(TypeId::unknown)
    }

    fn good_type(&mut self, node: &'a Node<TypeExpr>) -> Outcome<TypeId> {
        match &node.value {
            TypeExpr::Bad(reported) => Err(*reported),
            TypeExpr::Elementary(ty) => Ok(TypeId::of(*ty)),
            TypeExpr::Text(None) => Ok(self.types.text(80)),
            TypeExpr::Text(Some(length)) => {
                let value = self.constant_integer(length)?;
                match u8::try_from(value) {
                    Ok(length) if (1..=MAX_TEXT).contains(&length) => Ok(self.types.text(length)),
                    _ => {
                        let message =
                            format!("a STRING has a length from 1 to {MAX_TEXT}, not {value}");
                        Err(self.report(codes::BAD_BOUNDS, length.span, message))
                    }
                }
            }
            TypeExpr::Array { bounds, element } => self.array_type(node.span, bounds, element),
            TypeExpr::Name(name) => self.type_with_name(name),
        }
    }

    fn array_type(
        &mut self,
        span: Span,
        bounds: &'a [(Node<ast::Expr>, Node<ast::Expr>)],
        element: &'a Node<TypeExpr>,
    ) -> Outcome<TypeId> {
        let place = element.span;
        let element = self.good_type(element);
        let mut values = Vec::new();
        for (low, high) in bounds {
            let place = low.span.to(high.span);
            let (low, high) = (self.array_bound(low), self.array_bound(high));
            let (low, high) = (low?, high?);
            if low > high {
                let message = format!("the lowest index {low} is above the highest {high}");
                return Err(self.report(codes::BAD_BOUNDS, place, message));
            }
            values.push((low, high));
        }
        if values.len() > MAX_DIMENSIONS {
            let message = format!(
                "an array has at most {MAX_DIMENSIONS} dimensions, not {}",
                values.len()
            );
            return Err(self.report(codes::BAD_BOUNDS, span, message));
        }
        let element = element?;
        if self.is_alarm(element) {
            let message = "all alarms of an array would have the same text";
            let reported = self.report(codes::BAD_TYPE, place, message);
            self.help("put the ALARM in a FUNCTION_BLOCK, and make an array of that");
            return Err(reported);
        }
        if self.has_abstract_block(element) {
            let name = self.types.name(element);
            let message =
                format!("an array cannot have ABSTRACT FUNCTION_BLOCK {name} as elements");
            return Err(self.report(codes::BAD_TYPE, place, message));
        }
        Ok(self.types.array(values, element))
    }

    fn array_bound(&mut self, node: &'a Node<ast::Expr>) -> Outcome<i32> {
        let value = self.constant_integer(node)?;
        i32::try_from(value).map_err(|_| {
            let message = format!("{value} is too large for an index, which must fit DINT");
            self.report(codes::BAD_BOUNDS, node.span, message)
        })
    }

    /// A type of `TYPE`, worked out if needed. `span` is where it is used.
    pub(super) fn type_by_index(&mut self, index: usize, span: Span) -> Outcome<TypeId> {
        let info = &self.type_infos[index];
        match info.ty {
            Lazy::Done(ty) => {
                self.met = self.met.max(info.depth);
                ty.known()
            }
            Lazy::Busy => {
                let message = format!("the type '{}' needs itself", info.declaration.name.text);
                let reported = self.report(codes::NEEDS_ITSELF, span, message);
                self.type_infos[index].ty = Lazy::Done(TypeId::unknown(reported));
                Err(reported)
            }
            Lazy::NotYet if self.depth >= MAX_TYPE_DEPTH => Err(self.too_deep(span)),
            Lazy::NotYet => self.named_type(index),
        }
    }

    fn type_with_name(&mut self, name: &'a ast::Name) -> Outcome<TypeId> {
        let item = self.item(&name.text)?;
        if let Some(block) = Block::from_name(&name.text) {
            return Ok(self.types.standard_block(block));
        }
        let what = match item {
            Some(Item::Type(i)) => return self.type_by_index(i, name.span),
            Some(Item::Pou(i)) => {
                if let Some(block) = self.pous[i].block {
                    return Ok(block);
                }
                if let Some(iface) = self.pous[i].interface {
                    return Ok(iface);
                }
                format!("'{}' is a {}", name.text, self.pous[i].source.kind().text())
            }
            Some(Item::Global(_)) => format!("'{}' is a variable", name.text),
            Some(Item::Wrong(reported, ..)) => return Err(reported),
            None => {
                let message = format!("there is no type '{}'", name.text);
                let reported = self.report(codes::BAD_TYPE, name.span, message);
                let foreign = FOREIGN_TYPES
                    .iter()
                    .find(|(foreign, _)| foreign.eq_ignore_ascii_case(&name.text));
                if let Some((_, help)) = foreign {
                    self.help(*help);
                } else if let Some(like) = self.type_like(&name.text) {
                    self.help(format!("did you mean {like}?"));
                }
                return Err(reported);
            }
        };
        Err(self.report(codes::BAD_TYPE, name.span, format!("{what}, not a type")))
    }

    fn type_like(&mut self, wrong: &str) -> Option<String> {
        self.suggestions = self.suggestions.checked_sub(1)?;
        let declared = self.names.iter().filter_map(|(name, item)| match item {
            Item::Type(_) => Some(name.0),
            Item::Pou(i) => self.pous[*i]
                .block
                .or(self.pous[*i].interface)
                .map(|_| name.0),
            Item::Global(_) | Item::Wrong(..) => None,
        });
        let elementary = plc_vm::Elementary::ALL.iter().map(|ty| ty.name());
        let blocks = Block::ALL.iter().map(|block| block.name());
        let mut names: Vec<&str> = declared.chain(elementary).chain(blocks).collect();
        names.push("STRING");
        names.sort_unstable();
        similar(wrong, names.into_iter()).map(str::to_string)
    }

    /// Works out a type of `TYPE`. It must not be busy.
    fn named_type(&mut self, index: usize) -> Outcome<TypeId> {
        let info = &mut self.type_infos[index];
        if let Lazy::Done(ty) = info.ty {
            return ty.known();
        }
        info.ty = Lazy::Busy;
        let (file, declaration) = (info.file, info.declaration);
        let place = declaration.name.span;
        let (ty, depth) = self.elsewhere(file, None, |c| {
            c.deeper(place, |c| {
                let ty = c.type_body(declaration)?;
                // Arrays without a name count too.
                let layout = c.types.layout(ty);
                let depth = layout.map_or(0, |layout| layout.depth as usize);
                c.met = c.met.max(depth.saturating_sub(1));
                Ok(ty)
            })
        });
        self.type_infos[index].depth = depth;
        self.type_infos[index].ty = Lazy::Done(ty.unwrap_or_else(TypeId::unknown));
        ty
    }

    fn type_body(&mut self, declaration: &'a ast::TypeDecl) -> Outcome<TypeId> {
        let name = declaration.name.text.to_string();
        match &declaration.body {
            TypeBody::Bad(reported) => Err(*reported),
            TypeBody::Alias { ty, .. } => self.good_type(ty),
            TypeBody::Enumeration { values, start } => {
                let list = self.enumeration_values(values);
                let start_name = start.as_ref().or(values.first().map(|value| &value.name));
                let Some(start_name) = start_name else {
                    return Err(self.bug(declaration.name.span, "an enumeration without values"));
                };
                let is_start = |name: &str| name.eq_ignore_ascii_case(&start_name.text);
                if !values.iter().any(|value| is_start(&value.name.text)) {
                    let message = format!("'{}' is not in the list of '{name}'", start_name.text);
                    return Err(self.report(codes::UNDECLARED, start_name.span, message));
                }
                let values = list?;
                let start = values.iter().find(|(name, _)| is_start(name));
                let Some((_, start)) = start.cloned() else {
                    return Err(self.bug(start_name.span, "a value without a number"));
                };
                Ok(self.types.add(Type::Enumeration(Enumeration {
                    name,
                    positions: Positions::new(values.iter().map(|(name, _)| name.as_str())),
                    values,
                    start,
                })))
            }
            TypeBody::Structure { members } => {
                let (members, nodes) = self.structure_members(declaration, members);
                let ty = self.types.add(Type::Structure(Structure {
                    name,
                    positions: Positions::new(members.iter().map(|m| m.name.as_str())),
                    members,
                }));
                self.member_types.insert(ty, nodes);
                Ok(ty)
            }
        }
    }

    /// R-4.3.1 and R-4.3.2. With an error in one value there is no enumeration at all, so that
    /// uses of this value give no second error.
    fn enumeration_values(&mut self, values: &'a [ast::EnumValue]) -> Outcome<Vec<(String, i16)>> {
        let mut names: HashMap<NoCase<'a>, Span> = HashMap::new();
        let mut numbers: HashMap<i16, &'a str> = HashMap::new();
        let mut result = Vec::new();
        let mut complete = Ok(());
        let mut next: Outcome<i128> = Ok(0);
        for value in values {
            let name = &value.name;
            let number = match &value.number {
                Some(number) => self.constant_integer(number),
                None => next,
            };
            next = number.map(|number| number + 1);
            if let Some(first) = names.insert(NoCase(&name.text), name.span) {
                let place = self.place_text(self.file, first);
                let message = format!("'{}' is already in this list, on {place}", name.text);
                let reported = self.report(codes::DUPLICATE_NAME, name.span, message);
                // Without this value, the ones behind it would have other numbers.
                (next, complete) = (Err(reported), Err(reported));
                continue;
            }
            let number = match number {
                Ok(number) => number,
                Err(reported) => {
                    complete = Err(reported);
                    continue;
                }
            };
            let Ok(number) = i16::try_from(number) else {
                let span = value.number.as_ref().map_or(name.span, |n| n.span);
                let message = format!("'{}' would be {number}, which doesn't fit INT", name.text);
                let reported = self.report(codes::OUT_OF_RANGE, span, message);
                (next, complete) = (Err(reported), Err(reported));
                continue;
            };
            if let Some(other) = numbers.insert(number, &name.text) {
                let message = format!("'{}' and '{other}' are both {number}", name.text);
                let reported = self.report(codes::DUPLICATE_NAME, name.span, message);
                (next, complete) = (Err(reported), Err(reported));
                continue;
            }
            result.push((name.text.to_string(), number));
        }
        complete.map(|()| result)
    }

    fn structure_members(
        &mut self,
        declaration: &'a ast::TypeDecl,
        members: &'a [Declaration],
    ) -> (Vec<Member>, Vec<&'a Node<TypeExpr>>) {
        if members.is_empty() {
            let message = format!("the structure '{}' has no members", declaration.name.text);
            self.report(codes::SYNTAX, declaration.name.span, message);
        }
        let mut names: HashMap<NoCase<'a>, (Span, usize)> = HashMap::new();
        let (mut result, mut nodes): (Vec<Member>, _) = (Vec::new(), Vec::new());
        for member in members {
            if let Some(at) = &member.at {
                let message = "a member of a structure can't have an address";
                self.report(codes::BAD_AT, at.span, message);
            }
            let mut ty = self.type_of(&member.ty);
            if self.types.has_block(ty) {
                let message = "a structure can't hold an instance; use a FUNCTION_BLOCK";
                // A block of the program has no size yet, so nothing can be made of it.
                ty = TypeId::unknown(self.report(codes::BAD_TYPE, member.ty.span, message));
            }
            for name in &member.names {
                if let Some((first, position)) = names.get(&NoCase(&name.text)).copied() {
                    let place = self.place_text(self.file, first);
                    let message = format!("the member '{}' is already on {place}", name.text);
                    let reported = self.report(codes::DUPLICATE_NAME, name.span, message);
                    // Nobody knows which one is meant where the name is used.
                    result[position].ty = TypeId::unknown(reported);
                    continue;
                }
                names.insert(NoCase(&name.text), (name.span, result.len()));
                result.push(Member {
                    name: name.text.to_string(),
                    ty,
                    start: Start::Default,
                });
                nodes.push(&member.ty);
            }
        }
        (result, nodes)
    }

    // Blocks inside blocks

    /// Which block contains which: circles, depth and size.
    fn block_layouts(&mut self) {
        let contained = |v: &VarInfo| match v.ty {
            Lazy::Done(ty) if is_in_instance(v.class) => self.block_in(ty),
            _ => None,
        };
        let edges: Vec<Vec<usize>> = self
            .pous
            .iter()
            .map(|pou| {
                let mut blocks: Vec<usize> = pou.variables.iter().filter_map(contained).collect();
                blocks.dedup();
                blocks
            })
            .collect();
        // Why a block has no size.
        let mut wrong: HashMap<usize, Reported> = HashMap::new();
        let graph::Components { of, order } = graph::components(&edges);
        for index in order {
            let pou = &self.pous[index];
            self.file = pou.file;
            let Some(block) = pou.block else {
                continue;
            };
            let mut packer = Packer::default();
            let mut complete = Ok(());
            for i in 0..self.pous[index].variables.len() {
                let variable = &self.pous[index].variables[i];
                if !is_in_instance(variable.class) {
                    continue;
                }
                let place = variable
                    .declaration
                    .map_or(variable.name.span, |d| d.ty.span);
                let ty = match self.variable_type(VarRef::Local(index, i), place) {
                    Ok(ty) => ty,
                    Err(reported) => {
                        complete = Err(reported);
                        continue;
                    }
                };
                let inner = self.block_in(ty);
                if inner.is_some_and(|inner| of[inner] == of[index]) {
                    self.file = self.pous[index].variables[i].file;
                    let message = format!(
                        "'{}' would contain itself: an instance can't be inside its own block",
                        self.pous[index].name().text
                    );
                    let reported = self.report(codes::NEEDS_ITSELF, place, message);
                    self.pous[index].variables[i].ty = Lazy::Done(TypeId::unknown(reported));
                    complete = Err(reported);
                    continue;
                }
                match (
                    self.types.layout(ty),
                    inner.and_then(|inner| wrong.get(&inner)),
                ) {
                    (Ok(layout), _) => {
                        packer.add(layout);
                    }
                    (Err(Some(reported)), _) => complete = Err(reported),
                    (Err(None), Some(reported)) => complete = Err(*reported),
                    (Err(None), None) => complete = Err(self.bug(place, "a type without a size")),
                }
            }
            if let Err(reported) = complete {
                wrong.insert(index, reported);
                continue;
            }
            let mut layout = packer.finish();
            if layout.depth as usize > MAX_TYPE_DEPTH {
                // Once: what contains this one starts to count again.
                self.file = self.pous[index].file;
                self.too_deep(self.pous[index].name().span);
                layout.depth = 0;
            }
            layout.size = layout.size.max(1);
            self.types.set_layout(block, layout);
        }
    }

    /// The block of the program in a type.
    pub(super) fn block_in(&self, ty: TypeId) -> Option<usize> {
        match self.types.get(ty) {
            Type::Block(pou, _) => Some(pou.0 as usize),
            Type::Array { element, .. } => self.block_in(*element),
            _ => None,
        }
    }

    /// A single variable that is larger than any memory. The sum of all is checked when the
    /// memory is laid out.
    fn check_size(&mut self, var: VarRef) {
        let variable = self.variable(var);
        let Lazy::Done(ty) = variable.ty else {
            return;
        };
        let (name, class) = (variable.name, variable.class);
        let place = variable.declaration.map_or(name.span, |d| d.ty.span);
        self.file = variable.file;
        // Without a size it has an error already.
        let Ok(Layout { size, depth, .. }) = self.types.layout(ty) else {
            return;
        };
        let reported = if depth as usize > MAX_TYPE_DEPTH {
            self.too_deep(place)
        } else if size > MAX_MEMORY.into() && class != Class::InOut {
            let message = format!(
                "'{}' needs {size} bytes; a program has at most {MAX_MEMORY}",
                name.text
            );
            self.report(codes::TOO_MUCH_MEMORY, name.span, message)
        } else {
            return;
        };
        self.variable_mut(var).ty = Lazy::Done(TypeId::unknown(reported));
    }

    // Step 4: start values

    pub(super) fn start_values(&mut self) {
        for ty in 0..self.type_infos.len() {
            let place = self.type_infos[ty].declaration.name.span;
            // An error is there already, and nobody needs the value here.
            let _ = self.type_start(ty, place);
            self.member_starts(ty);
        }
        for global in 0..self.globals.len() {
            self.variable_start(VarRef::Global(global));
        }
        // FUNCTION_BLOCKs in base-before-derived order so inherited variables copy from base.
        let fb_order = self.fb_order.clone();
        for fb in fb_order {
            for variable in 0..self.pous[fb].variables.len() {
                self.variable_start(VarRef::Local(fb, variable));
            }
        }
        for pou in 0..self.pous.len() {
            if self.pous[pou].block.is_some() {
                continue;
            }
            for variable in 0..self.pous[pou].variables.len() {
                self.variable_start(VarRef::Local(pou, variable));
            }
        }
    }

    fn member_starts(&mut self, index: usize) {
        let (file, declaration) = (
            self.type_infos[index].file,
            self.type_infos[index].declaration,
        );
        let (TypeBody::Structure { members }, Lazy::Done(ty)) =
            (&declaration.body, &self.type_infos[index].ty)
        else {
            return;
        };
        let ty = *ty;
        let prev_in_type = std::mem::replace(&mut self.in_type_decl, true);
        self.elsewhere(file, None, |c| {
            for member in members {
                let mut start = None;
                for name in &member.names {
                    let Type::Structure(structure) = c.types.get(ty) else {
                        return;
                    };
                    let Some(position) = structure.positions.find(&name.text) else {
                        continue;
                    };
                    // A name that was there twice belongs to its first place.
                    let nodes = c.member_types.get(&ty);
                    let is_this = nodes.is_some_and(|n| std::ptr::eq(n[position], &member.ty));
                    if !is_this {
                        continue;
                    }
                    let member_type = structure.members[position].ty;
                    let start = start.get_or_insert_with(|| {
                        let start = member_type
                            .known()
                            .and_then(|ty| c.declared_start(member, ty));
                        // With an error there will be no program.
                        start.unwrap_or_default()
                    });
                    let start = start.clone();
                    c.types.set_start(ty, position, start);
                }
            }
        });
        self.in_type_decl = prev_in_type;
    }

    fn variable_start(&mut self, var: VarRef) {
        if let Some((orig_pou, orig_i)) = self.variable(var).origin {
            let orig = &self.pous[orig_pou].variables[orig_i];
            let (start, alarm, value, depth) = (
                orig.start.clone(),
                orig.alarm.clone(),
                orig.value.clone(),
                orig.depth,
            );
            let variable = self.variable_mut(var);
            variable.start = start;
            variable.alarm = alarm;
            variable.value = value;
            variable.depth = depth;
            return;
        }
        let info = self.variable(var);
        let (file, name, class) = (info.file, info.name.span, info.class);
        if class == Class::Constant {
            // An error is there already, and nobody needs the value here.
            let _ = self.constant(var, name);
            return;
        }
        let (pou, declaration) = (self.pou_of(var), info.declaration);
        // With an error in the type there is nothing to compare a start value with.
        let Ok(ty) = self.variable_type(var, name) else {
            return;
        };
        let Some(declaration) = declaration else {
            // The result of a FUNCTION/METHOD or implicit variable of GET/SET.
            if let Some(result) = pou.and_then(|pou| self.pous[pou].source.result_type_expr()) {
                let start = self.elsewhere(file, pou, |c| c.default_start(result, ty));
                self.variable_mut(var).start = start.unwrap_or_default();
            }
            return;
        };
        // `a, b : T := ...`: the first one has worked it out.
        let before = match var {
            VarRef::Global(i) => i.checked_sub(1).map(VarRef::Global),
            VarRef::Local(pou, i) => i.checked_sub(1).map(|i| VarRef::Local(pou, i)),
        };
        if let Some(before) = before.map(|before| self.variable(before)) {
            let same = before
                .declaration
                .is_some_and(|d| std::ptr::eq(d, declaration));
            if same {
                let (start, alarm) = (before.start.clone(), before.alarm.clone());
                let variable = self.variable_mut(var);
                (variable.start, variable.alarm) = (start, alarm);
                return;
            }
        }
        if class == Class::InOut || declaration.at.is_some() {
            return;
        }
        if self.is_alarm(ty) {
            // After an error there is no program that needs it.
            if let Ok((start, alarm)) =
                self.elsewhere(file, pou, |c| c.alarm(declaration, name, ty))
            {
                let variable = self.variable_mut(var);
                (variable.start, variable.alarm) = (start, Some(alarm));
            }
            return;
        }
        let start = self.elsewhere(file, pou, |c| c.declared_start(declaration, ty));
        self.variable_mut(var).start = start.unwrap_or_default();
    }

    /// The start value of a declaration, or else of its type.
    pub(super) fn declared_start(
        &mut self,
        declaration: &'a Declaration,
        ty: TypeId,
    ) -> Outcome<Start> {
        match &declaration.start {
            Some(start) => self.start_value(start, ty, &declaration.ty),
            None => self.default_start(&declaration.ty, ty),
        }
    }

    /// The start value that a type gives by itself (R-3.3.1).
    pub(super) fn default_start(&mut self, node: &'a Node<TypeExpr>, ty: TypeId) -> Outcome<Start> {
        let ty = ty.known()?;
        Ok(match &node.value {
            TypeExpr::Name(name) => match self.names.get(&NoCase(&name.text)) {
                Some(Item::Type(i)) => self.type_start(*i, name.span)?,
                // A block has the start values of its variables.
                _ => Start::Default,
            },
            TypeExpr::Array { element, .. } => {
                let Type::Array {
                    bounds,
                    element: inner,
                } = self.types.get(ty)
                else {
                    return Err(self.bug(node.span, "an array that is something else"));
                };
                let count = u32::try_from(TypeTable::elements(bounds)).unwrap_or(u32::MAX);
                match self.default_start(element, *inner)? {
                    Start::Default => Start::Default,
                    start => Start::List(Arc::new([(count, start)])),
                }
            }
            TypeExpr::Bad(reported) => return Err(*reported),
            TypeExpr::Elementary(_) | TypeExpr::Text(_) => Start::Default,
        })
    }

    /// The start value of an alias. `Default` for the other types.
    fn type_start(&mut self, index: usize, span: Span) -> Outcome<Start> {
        let info = &mut self.type_infos[index];
        let (file, declaration) = (info.file, info.declaration);
        match &info.start {
            Lazy::Done(start) => return start.clone(),
            Lazy::Busy => {
                let reported = self.elsewhere(file, None, |c| {
                    let name = &declaration.name;
                    let message = format!("the start value of '{}' needs itself", name.text);
                    c.report(codes::NEEDS_ITSELF, name.span, message)
                });
                self.type_infos[index].start = Lazy::Done(Err(reported));
                return Err(reported);
            }
            Lazy::NotYet => info.start = Lazy::Busy,
        }
        let id = self.type_by_index(index, span);
        let start = match (&declaration.body, id) {
            (_, Err(reported)) => Err(reported),
            // Each variable has a start value of its own, with its text. This one would be lost.
            (
                TypeBody::Alias {
                    start: Some(start), ..
                },
                Ok(id),
            ) if self.is_alarm(id) => self.elsewhere(file, None, |c| {
                let message = "an ALARM has its start value where the variable is declared, \
                                   not in a TYPE";
                let reported = c.report(codes::BAD_PROPERTY, start.span, message);
                c.help(ALARM_EXAMPLE);
                Err(reported)
            }),
            (TypeBody::Alias { ty, start }, Ok(id)) => {
                let prev_in_type = std::mem::replace(&mut self.in_type_decl, true);
                let res = self.elsewhere(file, None, |c| match start {
                    Some(start) => c.start_value(start, id, ty),
                    None => c.default_start(ty, id),
                });
                self.in_type_decl = prev_in_type;
                res
            }
            // They have it in the type.
            (TypeBody::Enumeration { .. } | TypeBody::Structure { .. }, Ok(_)) => {
                Ok(Start::Default)
            }
            (TypeBody::Bad(reported), Ok(_)) => Err(*reported),
        };
        self.type_infos[index].start = Lazy::Done(start.clone());
        start
    }

    /// Whether the type of a declaration has a start value of its own (R-3.2.1).
    pub(super) fn type_has_start(&self, node: &Node<TypeExpr>) -> bool {
        let mut node = node;
        // As many aliases as there can be inside each other.
        for _ in 0..=MAX_TYPE_DEPTH {
            let TypeExpr::Name(name) = &node.value else {
                return false;
            };
            let Some(Item::Type(i)) = self.names.get(&NoCase(&name.text)) else {
                return false;
            };
            match &self.type_infos[*i].declaration.body {
                TypeBody::Alias { start: Some(_), .. }
                | TypeBody::Enumeration { start: Some(_), .. } => return true,
                TypeBody::Alias { ty, start: None } => node = ty,
                _ => return false,
            }
        }
        false
    }

    /// What an expression of an array type has as type of its elements, through all aliases.
    pub(super) fn element_type(&self, node: &'a Node<TypeExpr>) -> Option<&'a Node<TypeExpr>> {
        let mut node = node;
        for _ in 0..=MAX_TYPE_DEPTH {
            let name = match &node.value {
                TypeExpr::Array { element, .. } => return Some(element),
                TypeExpr::Name(name) => name,
                _ => return None,
            };
            let Some(Item::Type(i)) = self.names.get(&NoCase(&name.text)) else {
                return None;
            };
            let TypeBody::Alias { ty, .. } = &self.type_infos[*i].declaration.body else {
                return None;
            };
            node = ty;
        }
        None
    }
}

/// Whether a variable of this class is in the memory of an instance.
fn is_in_instance(class: Class) -> bool {
    matches!(class, Class::Var | Class::Input | Class::Output)
}
