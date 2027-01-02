//! Methods, properties, visibility, inheritance, overrides and per-block recursion (chapter 17).

use std::collections::{HashMap, HashSet};

use plc_vm::memory::MAX_CALLS;
use plc_vm::{Block, Elementary};

use super::*;
use crate::ast::{Accessor, AccessorKind, Method, Modifier, Property, Stmt};
use crate::literal::Value;
use crate::tree::{FamilyId, FamilyInfo, PouId, PouRole};
use crate::types::{Start, Type, TypeId};

/// Maximum number of blocks/interfaces in an `EXTENDS` chain (R-17.3.1, R-18.1.2).
const MAX_EXTENDS_DEPTH: usize = 16;

/// Maximum number of interfaces a `FUNCTION_BLOCK` can implement (R-18.1.6).
const MAX_IMPLEMENTS: usize = 32;

/// Access visibility on a method, property, accessor, or top-level POU (R-17.1.6).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Visibility {
    Public,
    Internal,
    Protected,
    Private,
}

impl Visibility {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Public => "PUBLIC",
            Self::Internal => "INTERNAL",
            Self::Protected => "PROTECTED",
            Self::Private => "PRIVATE",
        }
    }

    /// Higher means wider access (R-17.2.4): Public > Internal > Protected > Private.
    pub const fn rank(self) -> u8 {
        match self {
            Self::Public => 3,
            Self::Internal => 2,
            Self::Protected => 1,
            Self::Private => 0,
        }
    }
}

/// Validated modifiers parsed from an AST modifier list (R-17.1.10).
#[derive(Copy, Clone, Debug, Default)]
pub(super) struct Modifiers {
    pub visibility: Option<(Visibility, Span)>,
    pub is_override: Option<Span>,
    pub is_final: Option<Span>,
    pub is_abstract: Option<Span>,
}

/// What AST node a [`PouInfo`] comes from.
#[derive(Copy, Clone)]
pub(super) enum PouSource<'a> {
    TopLevel(&'a ast::Pou),
    Interface(&'a ast::Interface),
    Method(&'a Method),
    PropertyGet(&'a Property, &'a Accessor),
    PropertySet(&'a Property, &'a Accessor),
}

impl<'a> PouSource<'a> {
    pub fn kind(&self) -> PouKind {
        match self {
            Self::TopLevel(pou) => pou.kind,
            Self::Interface(_) => PouKind::Interface,
            Self::Method(_) | Self::PropertyGet(..) | Self::PropertySet(..) => PouKind::Function,
        }
    }

    pub fn name(&self) -> &'a ast::Name {
        match self {
            Self::TopLevel(pou) => &pou.name,
            Self::Interface(iface) => &iface.name,
            Self::Method(method) => &method.name,
            Self::PropertyGet(prop, _) | Self::PropertySet(prop, _) => &prop.name,
        }
    }

    pub fn span(&self) -> Span {
        match self {
            Self::TopLevel(pou) => pou.name.span,
            Self::Interface(iface) => iface.name.span,
            Self::Method(method) => method.name.span,
            Self::PropertyGet(_, acc) | Self::PropertySet(_, acc) => acc.keyword,
        }
    }

    pub fn result_type_expr(&self) -> Option<&'a Node<ast::TypeExpr>> {
        match self {
            Self::TopLevel(pou) => pou.result.as_ref(),
            Self::Interface(_) => None,
            Self::Method(method) => method.result.as_ref(),
            Self::PropertyGet(prop, _) | Self::PropertySet(prop, _) => Some(&prop.ty),
        }
    }

    pub fn sections(&self) -> &'a [ast::Section] {
        match self {
            Self::TopLevel(pou) => &pou.sections,
            Self::Interface(_) => &[],
            Self::Method(method) => &method.sections,
            Self::PropertyGet(_, acc) | Self::PropertySet(_, acc) => &acc.sections,
        }
    }

    pub fn body(&self) -> &'a [Node<Stmt>] {
        match self {
            Self::TopLevel(pou) => &pou.body,
            Self::Interface(_) => &[],
            Self::Method(method) => &method.body,
            Self::PropertyGet(_, acc) | Self::PropertySet(_, acc) => &acc.body,
        }
    }

    pub fn ast_pou(&self) -> Option<&'a ast::Pou> {
        match self {
            Self::TopLevel(pou) => Some(pou),
            _ => None,
        }
    }

    pub fn ast_interface(&self) -> Option<&'a ast::Interface> {
        match self {
            Self::Interface(iface) => Some(iface),
            _ => None,
        }
    }

    pub fn is_accessor(&self) -> bool {
        matches!(self, Self::PropertyGet(..) | Self::PropertySet(..))
    }

    pub fn is_top_level(&self) -> bool {
        matches!(self, Self::TopLevel(_) | Self::Interface(_))
    }
}

/// A method or property declared directly on a `FUNCTION_BLOCK`.
#[derive(Clone)]
pub(super) enum DeclaredMember<'a> {
    Method {
        ast: &'a Method,
        pou: usize,
        modifiers: Modifiers,
        duplicate: bool,
    },
    Property {
        ast: &'a Property,
        modifiers: Modifiers,
        get_pou: Option<usize>,
        get_vis: Option<(Visibility, Span)>,
        set_pou: Option<usize>,
        set_vis: Option<(Visibility, Span)>,
        ty: TypeId,
        duplicate: bool,
    },
}

impl<'a> DeclaredMember<'a> {
    pub fn name(&self) -> &'a ast::Name {
        match self {
            Self::Method { ast, .. } => &ast.name,
            Self::Property { ast, .. } => &ast.name,
        }
    }

    pub fn is_private(&self) -> bool {
        let vis = match self {
            Self::Method { modifiers, .. } | Self::Property { modifiers, .. } => {
                modifiers.visibility.map(|(v, _)| v)
            }
        };
        vis == Some(Visibility::Private)
    }
}

/// An effective method in a `FUNCTION_BLOCK`'s member table.
#[derive(Copy, Clone, Debug)]
pub(super) struct MethodEntry {
    pub pou: usize,
    pub family: FamilyId,
    pub declaring_block: usize,
    /// Root block that originally introduced this method (used for visibility checks).
    pub visibility_block: usize,
    pub visibility: Visibility,
    pub is_final: bool,
    pub is_abstract: bool,
}

/// One accessor (`GET` or `SET`) of an effective property.
#[derive(Copy, Clone, Debug)]
pub(super) struct AccessorEntry {
    pub pou: usize,
    pub family: FamilyId,
    pub declaring_block: usize,
    /// Root block that originally introduced this accessor (used for visibility checks).
    pub visibility_block: usize,
    pub visibility: Visibility,
    pub is_abstract: bool,
}

/// An effective property in a `FUNCTION_BLOCK`'s member table.
#[derive(Copy, Clone, Debug)]
pub(super) struct PropertyEntry {
    pub ty: TypeId,
    pub declaring_block: usize,
    /// Root block that originally introduced this property (used for visibility checks).
    pub visibility_block: usize,
    pub visibility: Visibility,
    pub is_final: bool,
    pub get: Option<AccessorEntry>,
    pub set: Option<AccessorEntry>,
}

impl PropertyEntry {
    /// Returns a copy whose `declaring_block` fields reflect `visibility_block`, so downstream
    /// property-access checks always check visibility against the introducing block.
    pub(super) fn with_visibility_owner(mut self) -> Self {
        self.declaring_block = self.visibility_block;
        if let Some(get) = &mut self.get {
            get.declaring_block = get.visibility_block;
        }
        if let Some(set) = &mut self.set {
            set.declaring_block = set.visibility_block;
        }
        self
    }
}

/// A method or property entry in a `FUNCTION_BLOCK`'s effective member table.
#[derive(Copy, Clone, Debug)]
pub(super) enum MemberEntry {
    Method(MethodEntry),
    Property(PropertyEntry),
}

/// Effective member table of a `FUNCTION_BLOCK` (inherited non-private + own).
#[derive(Clone, Default)]
pub(super) struct BlockMembers<'a> {
    /// Own declared members in declaration order.
    pub declared: Vec<DeclaredMember<'a>>,
    /// Where the first one with each name stands in `declared`.
    at: HashMap<NoCase<'a>, usize>,
    /// Lookup of effective members by name (case-insensitive).
    pub by_name: HashMap<NoCase<'a>, MemberEntry>,
    /// Effective member names in deterministic declaration order (inherited first, then own).
    pub order: Vec<&'a str>,
}

/// What a `VAR_IN_OUT` call targets in the full call graph.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum InOutTarget {
    Family(FamilyId),
    Direct(usize),
}

/// One call site inside a POU, classified for per-block static recursion vs dynamic dispatch.
#[derive(Copy, Clone, Debug)]
pub(super) enum CallSite {
    /// Static call to a FUNCTION (`receiver_block = None`) or concrete instance (`Some(block)`).
    Direct {
        callee: usize,
        receiver_block: Option<usize>,
        span: Span,
    },
    /// `SUPER()` or `SUPER.M()` or `SUPER.Prop`: calls `callee` keeping the caller's `THIS` block.
    DirectSuper { callee: usize, span: Span },
    /// Call on `THIS` (`M()`, `THIS.M()`, `THIS.Prop`, `THIS()`): resolves `family` on `THIS`'s block.
    /// `known` is the version, when all blocks have the same one.
    ViaThis {
        family: FamilyId,
        known: Option<usize>,
        span: Span,
    },
    /// Call through a `VAR_IN_OUT` parameter: excluded from static-only recursion (R-17.6.1),
    /// expanded to instantiated concrete subtypes in the full call graph (R-17.5.3, R-17.6.2).
    ViaInOut {
        target: InOutTarget,
        known: Option<usize>,
        receiver_block: usize,
        span: Span,
    },
}

fn has_non_empty_statements(body: &[Node<Stmt>]) -> bool {
    body.iter()
        .any(|s| !matches!(s.value, Stmt::Empty | Stmt::Bad(_)))
}

impl<'a> Checker<'a, '_> {
    /// Parses a modifier list, refusing duplicates and multiple visibility modifiers (R-17.1.10).
    pub(super) fn parse_modifiers(&mut self, list: &[Node<Modifier>]) -> Modifiers {
        let mut parsed = Modifiers::default();
        for node in list {
            match node.value {
                Modifier::Public | Modifier::Internal | Modifier::Protected | Modifier::Private => {
                    let vis = match node.value {
                        Modifier::Public => Visibility::Public,
                        Modifier::Internal => Visibility::Internal,
                        Modifier::Protected => Visibility::Protected,
                        Modifier::Private => Visibility::Private,
                        _ => unreachable!(),
                    };
                    if let Some((prev, _)) = parsed.visibility {
                        let message = if prev == vis {
                            format!("duplicate modifier '{}'", node.value.text())
                        } else {
                            format!(
                                "'{}' cannot be combined with '{}'",
                                node.value.text(),
                                prev.text()
                            )
                        };
                        self.report(codes::BAD_MODIFIER, node.span, message);
                    } else {
                        parsed.visibility = Some((vis, node.span));
                    }
                }
                Modifier::Override => {
                    if parsed.is_override.is_some() {
                        self.report(
                            codes::BAD_MODIFIER,
                            node.span,
                            "duplicate modifier 'OVERRIDE'",
                        );
                    } else {
                        parsed.is_override = Some(node.span);
                    }
                }
                Modifier::Final => {
                    if parsed.is_final.is_some() {
                        self.report(codes::BAD_MODIFIER, node.span, "duplicate modifier 'FINAL'");
                    } else {
                        parsed.is_final = Some(node.span);
                    }
                }
                Modifier::Abstract => {
                    if parsed.is_abstract.is_some() {
                        self.report(
                            codes::BAD_MODIFIER,
                            node.span,
                            "duplicate modifier 'ABSTRACT'",
                        );
                    } else {
                        parsed.is_abstract = Some(node.span);
                    }
                }
            }
        }
        parsed
    }

    /// Validates modifiers on a top-level `PROGRAM`, `FUNCTION`, or `FUNCTION_BLOCK`.
    pub(super) fn check_pou_modifiers(&mut self, pou: &ast::Pou) -> (bool, bool) {
        let mods = self.parse_modifiers(&pou.modifiers);
        let kind = pou.kind;
        if let Some((vis, span)) = mods.visibility {
            if matches!(vis, Visibility::Private | Visibility::Protected) {
                let message = format!("'{}' is not allowed on a {}", vis.text(), kind.text());
                self.report(codes::BAD_MODIFIER, span, message);
            }
        }
        if let Some(span) = mods.is_override {
            let message = format!("'OVERRIDE' is not allowed on a {}", kind.text());
            self.report(codes::BAD_MODIFIER, span, message);
        }
        if kind != PouKind::FunctionBlock {
            if let Some(span) = mods.is_abstract {
                let message = format!("'ABSTRACT' is not allowed on a {}", kind.text());
                self.report(codes::BAD_MODIFIER, span, message);
            }
            if let Some(span) = mods.is_final {
                let message = format!("'FINAL' is not allowed on a {}", kind.text());
                self.report(codes::BAD_MODIFIER, span, message);
            }
            return (false, false);
        }
        if let (Some(_), Some(final_span)) = (mods.is_abstract, mods.is_final) {
            self.report(
                codes::BAD_MODIFIER,
                final_span,
                "a FUNCTION_BLOCK cannot be both ABSTRACT and FINAL",
            );
        }
        (mods.is_abstract.is_some(), mods.is_final.is_some())
    }

    /// Validates modifiers on a `METHOD` or `PROPERTY` inside `owner_block`.
    fn check_member_modifiers(
        &mut self,
        owner_block: usize,
        kind_word: &str,
        list: &[Node<Modifier>],
    ) -> Modifiers {
        let mods = self.parse_modifiers(list);
        if let (Some(_), Some(final_span)) = (mods.is_abstract, mods.is_final) {
            self.report(
                codes::BAD_MODIFIER,
                final_span,
                format!("a {kind_word} cannot be both ABSTRACT and FINAL"),
            );
        }
        if let (Some(abs_span), Some((Visibility::Private, _))) =
            (mods.is_abstract, mods.visibility)
        {
            self.report(
                codes::BAD_MODIFIER,
                abs_span,
                format!("an ABSTRACT {kind_word} cannot be PRIVATE"),
            );
        }
        if let Some(abs_span) = mods.is_abstract {
            let owner = &self.pous[owner_block];
            if !owner.is_abstract {
                let owner_name = owner.name().text.clone();
                let message =
                    format!("ABSTRACT {kind_word} requires FUNCTION_BLOCK ABSTRACT '{owner_name}'");
                self.report(codes::BAD_MODIFIER, abs_span, message);
            } else if owner.is_final {
                let owner_name = owner.name().text.clone();
                let message = format!(
                    "FINAL FUNCTION_BLOCK '{owner_name}' cannot have an ABSTRACT {kind_word}"
                );
                self.report(codes::BAD_MODIFIER, abs_span, message);
            }
        }
        mods
    }

    /// Validates modifiers on `GET` or `SET` (only visibility modifiers are allowed).
    fn check_accessor_modifiers(&mut self, accessor: &Accessor) -> Option<(Visibility, Span)> {
        let mods = self.parse_modifiers(&accessor.modifiers);
        let word = accessor.kind.text();
        if let Some(span) = mods.is_override {
            self.report(
                codes::BAD_MODIFIER,
                span,
                format!("'OVERRIDE' is not allowed on {word}; put it on PROPERTY"),
            );
        }
        if let Some(span) = mods.is_final {
            self.report(
                codes::BAD_MODIFIER,
                span,
                format!("'FINAL' is not allowed on {word}; put it on PROPERTY"),
            );
        }
        if let Some(span) = mods.is_abstract {
            self.report(
                codes::BAD_MODIFIER,
                span,
                format!("'ABSTRACT' is not allowed on {word}; put it on PROPERTY"),
            );
        }
        mods.visibility
    }

    /// Registers `METHOD`s and `PROPERTY` `GET`/`SET` accessors of `owner_block` as `PouInfo`s.
    pub(super) fn declare_block_members(&mut self, owner_block: usize, pou: &'a ast::Pou) {
        let mut seen: HashMap<NoCase<'a>, Span> = HashMap::new();
        let mut declared = Vec::new();
        let placeholder = FamilyId(u32::MAX);

        for method in &pou.methods {
            let mods = self.check_member_modifiers(owner_block, "METHOD", &method.modifiers);
            if mods.is_abstract.is_some() && has_non_empty_statements(&method.body) {
                let span = method
                    .body
                    .iter()
                    .find(|s| !matches!(s.value, Stmt::Empty | Stmt::Bad(_)))
                    .map_or(method.name.span, |s| s.span);
                self.report(
                    codes::BAD_MODIFIER,
                    span,
                    format!(
                        "ABSTRACT method '{}' cannot have statements",
                        method.name.text
                    ),
                );
            }
            let called_in_twincat = ["FB_init", "FB_exit", "FB_reinit"];
            if let Some(name) = called_in_twincat
                .iter()
                .find(|name| name.eq_ignore_ascii_case(&method.name.text))
            {
                let message = format!("'{name}' isn't called by the PLC, as it is in TwinCAT");
                self.report(codes::NOT_SUPPORTED, method.name.span, message);
                self.help("use start values, or a method with another name that the program calls");
            }
            let mut duplicate = false;
            if !method.name.text.is_empty() {
                if method.name.text.eq_ignore_ascii_case(&pou.name.text) {
                    self.report(
                        codes::DUPLICATE_NAME,
                        method.name.span,
                        format!(
                            "a method can't have the name of its FUNCTION_BLOCK '{}'",
                            pou.name.text
                        ),
                    );
                    duplicate = true;
                } else if let Some(&first) = seen.get(&NoCase(&method.name.text)) {
                    let place = self.place_text(self.file, first);
                    let message = format!(
                        "'{}' is already declared on {place} (upper and lower case are the same)",
                        method.name.text
                    );
                    self.report(codes::DUPLICATE_NAME, method.name.span, message);
                    duplicate = true;
                } else {
                    seen.insert(NoCase(&method.name.text), method.name.span);
                }
            }
            let method_pou = self.pous.len();
            self.pous.push(PouInfo {
                file: self.file,
                source: PouSource::Method(method),
                role: PouRole::Method {
                    owner: PouId(owner_block as u32),
                    family: placeholder,
                },
                block: None,
                interface: None,
                extends: None,
                extends_error: None,
                implements: Vec::new(),
                is_abstract: mods.is_abstract.is_some(),
                is_final: mods.is_final.is_some(),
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
            declared.push(DeclaredMember::Method {
                ast: method,
                pou: method_pou,
                modifiers: mods,
                duplicate,
            });
        }

        for prop in &pou.properties {
            let mods = self.check_member_modifiers(owner_block, "PROPERTY", &prop.modifiers);
            let mut duplicate = false;
            if !prop.name.text.is_empty() {
                if prop.name.text.eq_ignore_ascii_case(&pou.name.text) {
                    self.report(
                        codes::DUPLICATE_NAME,
                        prop.name.span,
                        format!(
                            "a property can't have the name of its FUNCTION_BLOCK '{}'",
                            pou.name.text
                        ),
                    );
                    duplicate = true;
                } else if let Some(&first) = seen.get(&NoCase(&prop.name.text)) {
                    let place = self.place_text(self.file, first);
                    let message = format!(
                        "'{}' is already declared on {place} (upper and lower case are the same)",
                        prop.name.text
                    );
                    self.report(codes::DUPLICATE_NAME, prop.name.span, message);
                    duplicate = true;
                } else {
                    seen.insert(NoCase(&prop.name.text), prop.name.span);
                }
            }
            let mut get_pou = None;
            let mut get_vis = None;
            let mut set_pou = None;
            let mut set_vis = None;
            let mut first_get: Option<Span> = None;
            let mut first_set: Option<Span> = None;

            for accessor in &prop.accessors {
                let acc_vis = self.check_accessor_modifiers(accessor);
                if mods.is_abstract.is_some() {
                    if let Some((Visibility::Private, vis_span)) = acc_vis {
                        self.report(
                            codes::BAD_MODIFIER,
                            vis_span,
                            format!(
                                "an ABSTRACT property cannot have a PRIVATE {}",
                                accessor.kind.text()
                            ),
                        );
                    }
                }
                if mods.is_abstract.is_some() && has_non_empty_statements(&accessor.body) {
                    let span = accessor
                        .body
                        .iter()
                        .find(|s| !matches!(s.value, Stmt::Empty | Stmt::Bad(_)))
                        .map_or(accessor.keyword, |s| s.span);
                    self.report(
                        codes::BAD_MODIFIER,
                        span,
                        format!(
                            "ABSTRACT property '{}' {} cannot have statements",
                            prop.name.text,
                            accessor.kind.text()
                        ),
                    );
                }
                match accessor.kind {
                    AccessorKind::Get => {
                        if let Some(first) = first_get {
                            let place = self.place_text(self.file, first);
                            self.report(
                                codes::DUPLICATE_NAME,
                                accessor.keyword,
                                format!(
                                    "duplicate GET in property '{}' (first on {place})",
                                    prop.name.text
                                ),
                            );
                            continue;
                        }
                        first_get = Some(accessor.keyword);
                        let acc_pou = self.pous.len();
                        self.pous.push(PouInfo {
                            file: self.file,
                            source: PouSource::PropertyGet(prop, accessor),
                            role: PouRole::PropertyGet {
                                owner: PouId(owner_block as u32),
                                family: placeholder,
                            },
                            block: None,
                            interface: None,
                            extends: None,
                            extends_error: None,
                            implements: Vec::new(),
                            is_abstract: mods.is_abstract.is_some(),
                            is_final: mods.is_final.is_some(),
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
                        get_pou = Some(acc_pou);
                        get_vis = acc_vis;
                    }
                    AccessorKind::Set => {
                        if let Some(first) = first_set {
                            let place = self.place_text(self.file, first);
                            self.report(
                                codes::DUPLICATE_NAME,
                                accessor.keyword,
                                format!(
                                    "duplicate SET in property '{}' (first on {place})",
                                    prop.name.text
                                ),
                            );
                            continue;
                        }
                        first_set = Some(accessor.keyword);
                        let acc_pou = self.pous.len();
                        self.pous.push(PouInfo {
                            file: self.file,
                            source: PouSource::PropertySet(prop, accessor),
                            role: PouRole::PropertySet {
                                owner: PouId(owner_block as u32),
                                family: placeholder,
                            },
                            block: None,
                            interface: None,
                            extends: None,
                            extends_error: None,
                            implements: Vec::new(),
                            is_abstract: mods.is_abstract.is_some(),
                            is_final: mods.is_final.is_some(),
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
                        set_pou = Some(acc_pou);
                        set_vis = acc_vis;
                    }
                }
            }

            declared.push(DeclaredMember::Property {
                ast: prop,
                modifiers: mods,
                get_pou,
                get_vis,
                set_pou,
                set_vis,
                ty: TypeId::BOOL, // filled in during declare_variables
                duplicate,
            });
        }

        let mut at = HashMap::new();
        for (i, member) in declared.iter().enumerate() {
            let member: &DeclaredMember<'a> = member;
            at.entry(NoCase(&member.name().text)).or_insert(i);
        }
        self.block_members.insert(
            owner_block,
            BlockMembers {
                at,
                declared,
                by_name: HashMap::new(),
                order: Vec::new(),
            },
        );
    }

    /// Validates modifiers on a `METHOD`, `PROPERTY`, `GET`, or `SET` inside an `INTERFACE`
    /// (R-18.1.1: everything in an interface is public and abstract; `PRIVATE`, `PROTECTED`,
    /// `INTERNAL`, `OVERRIDE`, `FINAL`, `ABSTRACT` are refused with E0315).
    fn check_interface_member_modifiers(&mut self, kind_word: &str, list: &[Node<Modifier>]) {
        let mods = self.parse_modifiers(list);
        if let Some((vis, span)) = mods.visibility {
            if vis != Visibility::Public {
                self.report(
                    codes::BAD_MODIFIER,
                    span,
                    format!(
                        "'{}' is not allowed on a {kind_word} of an INTERFACE; everything in an INTERFACE is PUBLIC",
                        vis.text()
                    ),
                );
            }
        }
        if let Some(span) = mods.is_override {
            self.report(
                codes::BAD_MODIFIER,
                span,
                format!("'OVERRIDE' is not allowed on a {kind_word} of an INTERFACE"),
            );
        }
        if let Some(span) = mods.is_final {
            self.report(
                codes::BAD_MODIFIER,
                span,
                format!("'FINAL' is not allowed on a {kind_word} of an INTERFACE"),
            );
        }
        if let Some(span) = mods.is_abstract {
            self.report(
                codes::BAD_MODIFIER,
                span,
                format!("'ABSTRACT' is not allowed on a {kind_word} of an INTERFACE"),
            );
        }
    }

    /// Registers `METHOD`s and `PROPERTY` `GET`/`SET` accessors of `owner_iface` as abstract `PouInfo`s.
    pub(super) fn declare_interface_members(
        &mut self,
        owner_iface: usize,
        iface: &'a ast::Interface,
    ) {
        let mut seen: HashMap<NoCase<'a>, Span> = HashMap::new();
        let mut declared = Vec::new();
        let placeholder = FamilyId(u32::MAX);

        for method in &iface.methods {
            self.check_interface_member_modifiers("METHOD", &method.modifiers);
            if has_non_empty_statements(&method.body) {
                let span = method
                    .body
                    .iter()
                    .find(|s| !matches!(s.value, Stmt::Empty | Stmt::Bad(_)))
                    .map_or(method.name.span, |s| s.span);
                self.report(
                    codes::SYNTAX,
                    span,
                    format!(
                        "method '{}' of an INTERFACE cannot have statements",
                        method.name.text
                    ),
                );
            }
            let mut duplicate = false;
            if !method.name.text.is_empty() {
                if method.name.text.eq_ignore_ascii_case(&iface.name.text) {
                    self.report(
                        codes::DUPLICATE_NAME,
                        method.name.span,
                        format!(
                            "a method can't have the name of its INTERFACE '{}'",
                            iface.name.text
                        ),
                    );
                    duplicate = true;
                } else if let Some(&first) = seen.get(&NoCase(&method.name.text)) {
                    let place = self.place_text(self.file, first);
                    let message = format!(
                        "'{}' is already declared on {place} (upper and lower case are the same)",
                        method.name.text
                    );
                    self.report(codes::DUPLICATE_NAME, method.name.span, message);
                    duplicate = true;
                } else {
                    seen.insert(NoCase(&method.name.text), method.name.span);
                }
            }
            let method_pou = self.pous.len();
            self.pous.push(PouInfo {
                file: self.file,
                source: PouSource::Method(method),
                role: PouRole::Method {
                    owner: PouId(owner_iface as u32),
                    family: placeholder,
                },
                block: None,
                interface: None,
                extends: None,
                extends_error: None,
                implements: Vec::new(),
                is_abstract: true,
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
            declared.push(DeclaredMember::Method {
                ast: method,
                pou: method_pou,
                modifiers: Modifiers::default(),
                duplicate,
            });
        }

        for prop in &iface.properties {
            self.check_interface_member_modifiers("PROPERTY", &prop.modifiers);
            let mut duplicate = false;
            if !prop.name.text.is_empty() {
                if prop.name.text.eq_ignore_ascii_case(&iface.name.text) {
                    self.report(
                        codes::DUPLICATE_NAME,
                        prop.name.span,
                        format!(
                            "a property can't have the name of its INTERFACE '{}'",
                            iface.name.text
                        ),
                    );
                    duplicate = true;
                } else if let Some(&first) = seen.get(&NoCase(&prop.name.text)) {
                    let place = self.place_text(self.file, first);
                    let message = format!(
                        "'{}' is already declared on {place} (upper and lower case are the same)",
                        prop.name.text
                    );
                    self.report(codes::DUPLICATE_NAME, prop.name.span, message);
                    duplicate = true;
                } else {
                    seen.insert(NoCase(&prop.name.text), prop.name.span);
                }
            }
            let mut get_pou = None;
            let mut set_pou = None;
            let mut first_get: Option<Span> = None;
            let mut first_set: Option<Span> = None;

            for accessor in &prop.accessors {
                self.check_interface_member_modifiers(accessor.kind.text(), &accessor.modifiers);
                if has_non_empty_statements(&accessor.body) {
                    let span = accessor
                        .body
                        .iter()
                        .find(|s| !matches!(s.value, Stmt::Empty | Stmt::Bad(_)))
                        .map_or(accessor.keyword, |s| s.span);
                    self.report(
                        codes::SYNTAX,
                        span,
                        format!(
                            "{} of property '{}' in an INTERFACE cannot have statements",
                            accessor.kind.text(),
                            prop.name.text
                        ),
                    );
                }
                match accessor.kind {
                    AccessorKind::Get => {
                        if let Some(first) = first_get {
                            let place = self.place_text(self.file, first);
                            self.report(
                                codes::DUPLICATE_NAME,
                                accessor.keyword,
                                format!(
                                    "duplicate GET in property '{}' (first on {place})",
                                    prop.name.text
                                ),
                            );
                            continue;
                        }
                        first_get = Some(accessor.keyword);
                        let acc_pou = self.pous.len();
                        self.pous.push(PouInfo {
                            file: self.file,
                            source: PouSource::PropertyGet(prop, accessor),
                            role: PouRole::PropertyGet {
                                owner: PouId(owner_iface as u32),
                                family: placeholder,
                            },
                            block: None,
                            interface: None,
                            extends: None,
                            extends_error: None,
                            implements: Vec::new(),
                            is_abstract: true,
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
                        get_pou = Some(acc_pou);
                    }
                    AccessorKind::Set => {
                        if let Some(first) = first_set {
                            let place = self.place_text(self.file, first);
                            self.report(
                                codes::DUPLICATE_NAME,
                                accessor.keyword,
                                format!(
                                    "duplicate SET in property '{}' (first on {place})",
                                    prop.name.text
                                ),
                            );
                            continue;
                        }
                        first_set = Some(accessor.keyword);
                        let acc_pou = self.pous.len();
                        self.pous.push(PouInfo {
                            file: self.file,
                            source: PouSource::PropertySet(prop, accessor),
                            role: PouRole::PropertySet {
                                owner: PouId(owner_iface as u32),
                                family: placeholder,
                            },
                            block: None,
                            interface: None,
                            extends: None,
                            extends_error: None,
                            implements: Vec::new(),
                            is_abstract: true,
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
                        set_pou = Some(acc_pou);
                    }
                }
            }

            declared.push(DeclaredMember::Property {
                ast: prop,
                modifiers: Modifiers::default(),
                get_pou,
                get_vis: None,
                set_pou,
                set_vis: None,
                ty: TypeId::BOOL,
                duplicate,
            });
        }

        let mut at = HashMap::new();
        for (i, member) in declared.iter().enumerate() {
            let member: &DeclaredMember<'a> = member;
            at.entry(NoCase(&member.name().text)).or_insert(i);
        }
        self.block_members.insert(
            owner_iface,
            BlockMembers {
                at,
                declared,
                by_name: HashMap::new(),
                order: Vec::new(),
            },
        );
    }

    // Step 2: EXTENDS and IMPLEMENTS hierarchy

    /// Resolves `INTERFACE ... EXTENDS`, `FUNCTION_BLOCK ... EXTENDS`, and `IMPLEMENTS`,
    /// checks cycles/depth/limits, and computes `self.iface_order` and `self.fb_order`.
    pub(super) fn resolve_extends(&mut self) {
        self.resolve_interface_extends();

        let fb_indices: Vec<usize> = (0..self.pous.len())
            .filter(|&i| self.pous[i].block.is_some())
            .collect();

        // 1. Resolve each `EXTENDS Base` target.
        for &fb in &fb_indices {
            let Some(ast_pou) = self.pous[fb].source.ast_pou() else {
                continue;
            };
            let Some(base_name) = &ast_pou.extends else {
                continue;
            };
            if base_name.text.is_empty() {
                continue;
            }
            self.file = self.pous[fb].file;
            if Block::from_name(&base_name.text).is_some() {
                let message = format!("standard block '{}' cannot be extended", base_name.text);
                let reported = self.report(codes::BAD_TYPE, base_name.span, message);
                self.pous[fb].extends_error = Some(reported);
                continue;
            }
            match self.item(&base_name.text) {
                Err(reported) | Ok(Some(Item::Wrong(reported, ..))) => {
                    self.pous[fb].extends_error = Some(reported);
                }
                Ok(Some(Item::Pou(base_pou))) if self.pous[base_pou].block.is_some() => {
                    if self.pous[base_pou].is_final {
                        let message = format!(
                            "FINAL FUNCTION_BLOCK '{}' cannot be extended",
                            self.pous[base_pou].name().text
                        );
                        let reported = self.report(codes::BAD_MODIFIER, base_name.span, message);
                        self.pous[fb].extends_error = Some(reported);
                    } else {
                        self.pous[fb].extends = Some(base_pou);
                    }
                }
                Ok(Some(Item::Pou(other))) => {
                    let message = format!(
                        "'{}' is a {}, not a FUNCTION_BLOCK",
                        base_name.text,
                        self.pous[other].source.kind().text()
                    );
                    let reported = self.report(codes::BAD_TYPE, base_name.span, message);
                    self.pous[fb].extends_error = Some(reported);
                }
                Ok(Some(Item::Type(_))) => {
                    let message = format!("'{}' is a TYPE, not a FUNCTION_BLOCK", base_name.text);
                    let reported = self.report(codes::BAD_TYPE, base_name.span, message);
                    self.pous[fb].extends_error = Some(reported);
                }
                Ok(Some(Item::Global(_))) => {
                    let message =
                        format!("'{}' is a variable, not a FUNCTION_BLOCK", base_name.text);
                    let reported = self.report(codes::BAD_TYPE, base_name.span, message);
                    self.pous[fb].extends_error = Some(reported);
                }
                Ok(None) => {
                    let message = format!("there is no FUNCTION_BLOCK '{}'", base_name.text);
                    let reported = self.report(codes::BAD_TYPE, base_name.span, message);
                    self.pous[fb].extends_error = Some(reported);
                }
            }
        }

        // 2. Detect and break inheritance cycles (E0308).
        // state: 0 = unvisited, 1 = on current path, 2 = done
        let mut state: HashMap<usize, u8> = HashMap::new();
        for &start in &fb_indices {
            if state.get(&start).copied().unwrap_or(0) != 0 {
                continue;
            }
            let mut path = Vec::new();
            let mut cur = start;
            loop {
                state.insert(cur, 1);
                path.push(cur);
                let Some(next) = self.pous[cur].extends else {
                    break;
                };
                match state.get(&next).copied().unwrap_or(0) {
                    0 => cur = next,
                    1 => {
                        // `cur` -> `next` closes a cycle.
                        self.file = self.pous[cur].file;
                        let span = self.pous[cur]
                            .source
                            .ast_pou()
                            .and_then(|p| p.extends.as_ref())
                            .map_or(self.pous[cur].name().span, |n| n.span);
                        let name = self.pous[cur].name().text.clone();
                        let message = format!(
                            "FUNCTION_BLOCK '{name}' cannot extend itself, directly or through other blocks"
                        );
                        let reported = self.report(codes::NEEDS_ITSELF, span, message);
                        self.pous[cur].extends = None;
                        self.pous[cur].extends_error = Some(reported);
                        break;
                    }
                    _ => break,
                }
            }
            for node in path {
                state.insert(node, 2);
            }
        }

        // 3. Check chain depth <= MAX_EXTENDS_DEPTH (16 blocks, R-17.3.1 -> E0203).
        for &fb in &fb_indices {
            let mut depth = 1usize;
            let mut cur = fb;
            while let Some(base) = self.pous[cur].extends {
                depth += 1;
                cur = base;
            }
            if depth > MAX_EXTENDS_DEPTH {
                self.file = self.pous[fb].file;
                let span = self.pous[fb]
                    .source
                    .ast_pou()
                    .and_then(|p| p.extends.as_ref())
                    .map_or(self.pous[fb].name().span, |n| n.span);
                let message = format!(
                    "inheritance chain has {depth} blocks; at most {MAX_EXTENDS_DEPTH} are allowed"
                );
                let reported = self.report(codes::NESTED_TOO_DEEP, span, message);
                self.pous[fb].extends = None;
                self.pous[fb].extends_error = Some(reported);
            }
        }

        // 4. Compute base-before-derived topological order of all FUNCTION_BLOCKs.
        let mut visited: HashSet<usize> = HashSet::new();
        let mut order = Vec::with_capacity(fb_indices.len());
        for &fb in &fb_indices {
            if visited.contains(&fb) {
                continue;
            }
            let mut chain = Vec::new();
            let mut cur = Some(fb);
            while let Some(node) = cur {
                if visited.contains(&node) {
                    break;
                }
                chain.push(node);
                cur = self.pous[node].extends;
            }
            for node in chain.into_iter().rev() {
                if visited.insert(node) {
                    order.push(node);
                }
            }
        }
        self.fb_order = order;

        // 5. Resolve `FUNCTION_BLOCK ... IMPLEMENTS` in base-before-derived order (R-18.1.4, R-18.1.6).
        let fb_order = self.fb_order.clone();
        for fb in fb_order {
            let mut all_ifaces: Vec<usize> = Vec::new();
            let add_iface = |iface: usize, list: &mut Vec<usize>| {
                if !list.contains(&iface) {
                    list.push(iface);
                }
            };
            if let Some(base) = self.pous[fb].extends {
                for &iface in &self.pous[base].implements {
                    add_iface(iface, &mut all_ifaces);
                }
            }
            let impl_names: Vec<&'a ast::Name> = self.pous[fb]
                .source
                .ast_pou()
                .map(|p| p.implements.iter().collect())
                .unwrap_or_default();
            self.file = self.pous[fb].file;
            for iface_name in impl_names {
                if iface_name.text.is_empty() {
                    continue;
                }
                if Block::from_name(&iface_name.text).is_some() {
                    let message =
                        format!("standard block '{}' is not an INTERFACE", iface_name.text);
                    self.report(codes::BAD_TYPE, iface_name.span, message);
                    continue;
                }
                match self.item(&iface_name.text) {
                    Err(_) | Ok(Some(Item::Wrong(..))) => {}
                    Ok(Some(Item::Pou(ip))) if self.pous[ip].interface.is_some() => {
                        add_iface(ip, &mut all_ifaces);
                        let transitive = self.pous[ip].implements.clone();
                        for base_ip in transitive {
                            add_iface(base_ip, &mut all_ifaces);
                        }
                    }
                    Ok(Some(Item::Pou(other))) => {
                        let message = format!(
                            "'{}' is a {}, not an INTERFACE",
                            iface_name.text,
                            self.pous[other].source.kind().text()
                        );
                        self.report(codes::BAD_TYPE, iface_name.span, message);
                    }
                    Ok(Some(Item::Type(_))) => {
                        let message = format!("'{}' is a TYPE, not an INTERFACE", iface_name.text);
                        self.report(codes::BAD_TYPE, iface_name.span, message);
                    }
                    Ok(Some(Item::Global(_))) => {
                        let message =
                            format!("'{}' is a variable, not an INTERFACE", iface_name.text);
                        self.report(codes::BAD_TYPE, iface_name.span, message);
                    }
                    Ok(None) => {
                        let message = format!("there is no INTERFACE '{}'", iface_name.text);
                        self.report(codes::BAD_TYPE, iface_name.span, message);
                    }
                }
            }
            if all_ifaces.len() > MAX_IMPLEMENTS {
                let name = self.pous[fb].name().text.clone();
                let span = self.pous[fb].name().span;
                self.report(
                    codes::PROGRAM_TOO_LARGE,
                    span,
                    format!(
                        "FUNCTION_BLOCK '{name}' implements {} interfaces; at most {MAX_IMPLEMENTS} are allowed",
                        all_ifaces.len()
                    ),
                );
            }
            self.pous[fb].implements = all_ifaces;
        }
    }

    /// Resolves `INTERFACE ... EXTENDS`, breaks cycles (E0308), checks depth <= 16 (E0203),
    /// computes `self.iface_order` (bases before derived), and populates `PouInfo::implements`
    /// and `InterfaceType::extends` with the complete transitive closure.
    fn resolve_interface_extends(&mut self) {
        let iface_indices: Vec<usize> = (0..self.pous.len())
            .filter(|&i| self.pous[i].interface.is_some())
            .collect();

        // 1. Resolve direct base interfaces.
        let mut direct: HashMap<usize, Vec<(usize, Span)>> = HashMap::new();
        for &iface in &iface_indices {
            let Some(ast_iface) = self.pous[iface].source.ast_interface() else {
                continue;
            };
            self.file = self.pous[iface].file;
            let mut bases: Vec<(usize, Span)> = Vec::new();
            for base_name in &ast_iface.extends {
                if base_name.text.is_empty() {
                    continue;
                }
                if Block::from_name(&base_name.text).is_some() {
                    let message =
                        format!("standard block '{}' is not an INTERFACE", base_name.text);
                    self.report(codes::BAD_TYPE, base_name.span, message);
                    continue;
                }
                match self.item(&base_name.text) {
                    Err(_) | Ok(Some(Item::Wrong(..))) => {}
                    Ok(Some(Item::Pou(base_pou))) if self.pous[base_pou].interface.is_some() => {
                        if !bases.iter().any(|&(b, _)| b == base_pou) {
                            bases.push((base_pou, base_name.span));
                        }
                    }
                    Ok(Some(Item::Pou(other))) => {
                        let message = format!(
                            "'{}' is a {}, not an INTERFACE",
                            base_name.text,
                            self.pous[other].source.kind().text()
                        );
                        self.report(codes::BAD_TYPE, base_name.span, message);
                    }
                    Ok(Some(Item::Type(_))) => {
                        let message = format!("'{}' is a TYPE, not an INTERFACE", base_name.text);
                        self.report(codes::BAD_TYPE, base_name.span, message);
                    }
                    Ok(Some(Item::Global(_))) => {
                        let message =
                            format!("'{}' is a variable, not an INTERFACE", base_name.text);
                        self.report(codes::BAD_TYPE, base_name.span, message);
                    }
                    Ok(None) => {
                        let message = format!("there is no INTERFACE '{}'", base_name.text);
                        self.report(codes::BAD_TYPE, base_name.span, message);
                    }
                }
            }
            direct.insert(iface, bases);
        }

        // 2. Detect and break cycles (E0308) and build base-before-derived topological order.
        let mut state: HashMap<usize, u8> = HashMap::new();
        let mut order: Vec<usize> = Vec::with_capacity(iface_indices.len());
        let mut clean_direct: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut cycle_reported: HashSet<(usize, usize)> = HashSet::new();

        #[allow(clippy::too_many_arguments)]
        fn dfs_iface(
            u: usize,
            direct: &HashMap<usize, Vec<(usize, Span)>>,
            state: &mut HashMap<usize, u8>,
            order: &mut Vec<usize>,
            clean_direct: &mut HashMap<usize, Vec<usize>>,
            cycle_reported: &mut HashSet<(usize, usize)>,
            checker: &mut Checker<'_, '_>,
        ) {
            state.insert(u, 1);
            let edges = direct.get(&u).cloned().unwrap_or_default();
            let mut kept = Vec::new();
            for (v, span) in edges {
                match state.get(&v).copied().unwrap_or(0) {
                    0 => {
                        kept.push(v);
                        dfs_iface(
                            v,
                            direct,
                            state,
                            order,
                            clean_direct,
                            cycle_reported,
                            checker,
                        );
                    }
                    1 => {
                        if cycle_reported.insert((u, v)) {
                            checker.file = checker.pous[u].file;
                            let name = checker.pous[u].name().text.clone();
                            let message = format!(
                                "INTERFACE '{name}' cannot extend itself, directly or through other interfaces"
                            );
                            checker.report(codes::NEEDS_ITSELF, span, message);
                        }
                    }
                    _ => {
                        kept.push(v);
                    }
                }
            }
            clean_direct.insert(u, kept);
            state.insert(u, 2);
            order.push(u);
        }

        for &iface in &iface_indices {
            if state.get(&iface).copied().unwrap_or(0) == 0 {
                dfs_iface(
                    iface,
                    &direct,
                    &mut state,
                    &mut order,
                    &mut clean_direct,
                    &mut cycle_reported,
                    self,
                );
            }
        }

        // 3. Check chain depth <= MAX_EXTENDS_DEPTH (16 interfaces, R-18.1.2 -> E0203)
        // and compute transitive extended interfaces in topological order.
        let mut depths: HashMap<usize, usize> = HashMap::new();
        for &iface in &order {
            let bases = clean_direct.get(&iface).cloned().unwrap_or_default();
            let max_base_depth = bases
                .iter()
                .map(|b| depths.get(b).copied().unwrap_or(1))
                .max()
                .unwrap_or(0);
            let depth = max_base_depth + 1;
            if depth > MAX_EXTENDS_DEPTH {
                self.file = self.pous[iface].file;
                let span = self.pous[iface]
                    .source
                    .ast_interface()
                    .and_then(|i| i.extends.first())
                    .map_or(self.pous[iface].name().span, |n| n.span);
                let message = format!(
                    "interface inheritance chain has {depth} interfaces; at most {MAX_EXTENDS_DEPTH} are allowed"
                );
                self.report(codes::NESTED_TOO_DEEP, span, message);
                clean_direct.insert(iface, Vec::new());
                depths.insert(iface, 1);
                continue;
            }
            depths.insert(iface, depth);
            let mut all_bases: Vec<usize> = Vec::new();
            for &b in &bases {
                if !all_bases.contains(&b) {
                    all_bases.push(b);
                }
                for &anc in &self.pous[b].implements {
                    if !all_bases.contains(&anc) {
                        all_bases.push(anc);
                    }
                }
            }
            let base_types: Vec<TypeId> = all_bases
                .iter()
                .filter_map(|&b| self.pous[b].interface)
                .collect();
            if let Some(iface_ty) = self.pous[iface].interface {
                self.types.set_interface_extends(iface_ty, base_types);
            }
            self.pous[iface].implements = all_bases;
        }

        self.iface_extends = clean_direct;
        self.iface_order = order;
    }

    // Inheritance of variables & collision checks

    /// Copies inherited non-`Temp` variables from `base` into `derived` (called in `fb_order`).
    pub(super) fn inherit_block_variables(&mut self, derived: usize) {
        let Some(base) = self.pous[derived].extends else {
            return;
        };
        let mut inherited = Vec::new();
        for (i, v) in self.pous[base].variables.iter().enumerate() {
            if v.class == Class::Temp {
                continue;
            }
            let origin = v.origin.unwrap_or((base, i));
            inherited.push(VarInfo {
                file: v.file,
                name: v.name,
                declaration: v.declaration,
                ty: v.ty,
                type_depth: v.type_depth,
                class: v.class,
                retain: v.retain,
                start: Start::Default, // copied in start_values()
                alarm: None,           // copied in start_values()
                value: Lazy::NotYet,   // delegated via origin in constant()
                depth: v.depth,
                used_in: Vec::new(),
                used_in_start: false,
                origin: Some(origin),
            });
        }
        let count = inherited.len();
        self.pous[derived].inherited_vars = count;
        for (idx, var) in inherited.into_iter().enumerate() {
            let name = var.name;
            let class = var.class;
            self.pous[derived].variables.push(var);
            self.pous[derived]
                .names
                .entry(NoCase(&name.text))
                .or_insert(Local::Variable(idx));
            if class == Class::InOut {
                self.pous[derived].in_outs.push(idx);
            }
            if matches!(class, Class::Input | Class::InOut) {
                self.pous[derived].inputs.push(idx);
            }
        }
    }

    /// Checks whether `name` matches any method or property declared on `block` or any ancestor
    /// (R-17.1.5, R-17.3.3). Returns `(file, span)` of the colliding member if found.
    fn declared_member(&self, block: usize, name: &str) -> Option<&DeclaredMember<'a>> {
        let members = self.block_members.get(&block)?;
        members.declared.get(*members.at.get(&NoCase(name))?)
    }

    pub(super) fn find_declared_member_in_hierarchy(
        &self,
        block: usize,
        name: &str,
    ) -> Option<(FileId, Span)> {
        let mut cur = Some(block);
        while let Some(b) = cur {
            if let Some(m) = self.declared_member(b, name) {
                return Some((self.pous[b].file, m.name().span));
            }
            cur = self.pous[b].extends;
        }
        None
    }

    /// Checks that no method or property declared on `block` collides with any variable of
    /// `block` or its ancestors (R-17.1.5, R-17.3.3 -> E0302).
    pub(super) fn check_member_variable_collisions(&mut self, block: usize) {
        let members: Vec<(usize, &'a ast::Name)> = self
            .block_members
            .get(&block)
            .map(|m| {
                m.declared
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| {
                        !matches!(
                            d,
                            DeclaredMember::Method {
                                duplicate: true,
                                ..
                            } | DeclaredMember::Property {
                                duplicate: true,
                                ..
                            }
                        )
                    })
                    .map(|(i, d)| (i, d.name()))
                    .collect()
            })
            .unwrap_or_default();

        self.file = self.pous[block].file;
        for (idx, name) in members {
            if name.text.is_empty() {
                continue;
            }
            let collision = match self.pous[block].names.get(&NoCase(&name.text)) {
                Some(Local::Variable(v_idx)) => {
                    let v = &self.pous[block].variables[*v_idx];
                    Some((v.file, v.name.span))
                }
                Some(Local::Wrong(_, span)) => Some((self.pous[block].file, *span)),
                _ => None,
            };
            if let (None, Ok(Some(Item::Global(global)))) = (collision, self.item(&name.text)) {
                let global = &self.globals[global];
                let place = self.place_text(global.file, global.name.span);
                let message = format!("'{}' hides the global variable on {place}", name.text);
                self.warn(codes::HIDES_GLOBAL, name.span, message);
            }
            if let Some((file, span)) = collision {
                let place = self.place_text(file, span);
                let message = format!(
                    "'{}' is already declared as a variable on {place} (upper and lower case are the same)",
                    name.text
                );
                self.report(codes::DUPLICATE_NAME, name.span, message);
                if let Some(bm) = self.block_members.get_mut(&block) {
                    match &mut bm.declared[idx] {
                        DeclaredMember::Method { duplicate, .. }
                        | DeclaredMember::Property { duplicate, .. } => *duplicate = true,
                    }
                }
            }
        }
    }

    /// Checks whether a local variable `name` declared inside a method/property of `owner_block`
    /// hides a visible variable, method, or property of `owner_block` (R-17.1.5 -> W0105).
    /// Returns `true` if W0105 was emitted.
    pub(super) fn check_hides_member(&mut self, owner_block: usize, name: &ast::Name) -> bool {
        // 1. Check variables of owner_block (inherited + own).
        if let Some(Local::Variable(i)) = self.pous[owner_block].names.get(&NoCase(&name.text)) {
            let v = &self.pous[owner_block].variables[*i];
            let place = self.place_text(v.file, v.name.span);
            let message = format!(
                "'{}' hides the member of '{}' declared on {place}",
                name.text,
                self.pous[owner_block].name().text
            );
            self.warn(codes::HIDES_MEMBER, name.span, message);
            return true;
        }
        // 2. Check own methods/properties of owner_block, and non-private methods/properties of ancestors.
        let mut cur = Some(owner_block);
        while let Some(b) = cur {
            let is_own = b == owner_block;
            let found = self.declared_member(b, &name.text);
            if let Some(m) = found.filter(|m| is_own || !m.is_private()) {
                let place = self.place_text(self.pous[b].file, m.name().span);
                let message = format!(
                    "'{}' hides the member of '{}' declared on {place}",
                    name.text,
                    self.pous[owner_block].name().text
                );
                self.warn(codes::HIDES_MEMBER, name.span, message);
                return true;
            }
            cur = self.pous[b].extends;
        }
        false
    }

    /// Resolves the type of every `PROPERTY` on every `INTERFACE` and `FUNCTION_BLOCK` once,
    /// checking R-17.2.5.
    pub(super) fn declare_property_types(&mut self) {
        let owners: Vec<usize> = self
            .iface_order
            .iter()
            .chain(&self.fb_order)
            .copied()
            .collect();
        for fb in owners {
            let count = self.block_members.get(&fb).map_or(0, |m| m.declared.len());
            for idx in 0..count {
                let Some(DeclaredMember::Property {
                    ast: prop,
                    get_pou,
                    set_pou,
                    ..
                }) = self
                    .block_members
                    .get(&fb)
                    .and_then(|m| m.declared.get(idx))
                    .cloned()
                else {
                    continue;
                };
                let mut ty = self.elsewhere(self.pous[fb].file, Some(fb), |c| c.type_of(&prop.ty));
                if self.types.has_block(ty) {
                    let reported = self.elsewhere(self.pous[fb].file, Some(fb), |c| {
                        c.report(
                            codes::BAD_TYPE,
                            prop.ty.span,
                            format!(
                                "PROPERTY '{}' cannot have block type {}",
                                prop.name.text,
                                c.types.name(ty)
                            ),
                        )
                    });
                    ty = TypeId::unknown(reported);
                }
                if let Some(bm) = self.block_members.get_mut(&fb) {
                    if let DeclaredMember::Property { ty: slot, .. } = &mut bm.declared[idx] {
                        *slot = ty;
                    }
                }
                // Populate variable 0 (Result / Input) of GET and SET with the resolved property type.
                if let Some(gp) = get_pou {
                    self.init_property_var0(gp, prop, Class::Result, ty);
                }
                if let Some(sp) = set_pou {
                    self.init_property_var0(sp, prop, Class::Input, ty);
                }
            }
        }
    }

    fn init_property_var0(&mut self, pou_idx: usize, prop: &'a Property, class: Class, ty: TypeId) {
        let file = self.pous[pou_idx].file;
        self.pous[pou_idx].variables.push(VarInfo {
            file,
            name: &prop.name,
            declaration: None,
            ty: Lazy::Done(ty),
            type_depth: 0,
            class,
            retain: false,
            start: Start::Default,
            alarm: None,
            value: Lazy::NotYet,
            depth: 0,
            used_in: Vec::new(),
            used_in_start: false,
            origin: None,
        });
        if !prop.name.text.is_empty() {
            self.pous[pou_idx]
                .names
                .insert(NoCase(&prop.name.text), Local::Variable(0));
        }
        if class == Class::Input {
            self.pous[pou_idx].inputs.push(0);
        }
    }

    // Step 5: Overrides, visibility inheritance, families, and abstract completeness

    /// Builds effective member tables in base-before-derived order for interfaces and blocks,
    /// validates overrides (R-17.3.5), abstract completeness (R-17.3.6), and `IMPLEMENTS`
    /// conformance (R-18.1.3), and populates `self.families`.
    pub(super) fn resolve_members_and_families(&mut self) {
        self.resolve_interface_members_and_families();

        let fb_order = self.fb_order.clone();
        for fb in fb_order {
            self.file = self.pous[fb].file;

            // 1. Clone inherited non-private members from direct base.
            let mut by_name: HashMap<NoCase<'a>, MemberEntry> = HashMap::new();
            let mut order: Vec<&'a str> = Vec::new();
            if let Some(base) = self.pous[fb].extends {
                if let Some(base_members) = self.block_members.get(&base) {
                    for &name in &base_members.order {
                        if let Some(&entry) = base_members.by_name.get(&NoCase(name)) {
                            let is_private = match entry {
                                MemberEntry::Method(m) => m.visibility == Visibility::Private,
                                MemberEntry::Property(p) => p.visibility == Visibility::Private,
                            };
                            if !is_private {
                                by_name.insert(NoCase(name), entry);
                                order.push(name);
                            }
                        }
                    }
                }
            }

            // 2. Process own declared methods & properties.
            let declared = self
                .block_members
                .get(&fb)
                .map(|m| m.declared.clone())
                .unwrap_or_default();

            for decl in declared {
                match decl {
                    DeclaredMember::Method {
                        ast: method,
                        pou: method_pou,
                        modifiers,
                        duplicate,
                    } => {
                        if duplicate || method.name.text.is_empty() {
                            // Still assign a valid dummy family so PouRole never holds u32::MAX.
                            let fam = self.new_family(fb, method.name.text.to_string());
                            self.set_pou_family(method_pou, fam);
                            continue;
                        }
                        let key = NoCase(&method.name.text);
                        let existing = by_name.get(&key).copied();
                        let entry = match existing {
                            Some(MemberEntry::Property(base_prop)) => {
                                let base_name =
                                    self.pous[base_prop.declaring_block].name().text.clone();
                                self.report(
                                    codes::BAD_MODIFIER,
                                    method.name.span,
                                    format!(
                                        "method '{}' cannot replace property '{}' of '{base_name}'",
                                        method.name.text, method.name.text
                                    ),
                                );
                                let fam = self.new_family(fb, method.name.text.to_string());
                                self.set_pou_family(method_pou, fam);
                                continue;
                            }
                            Some(MemberEntry::Method(base_m)) => {
                                let base_block_name =
                                    self.pous[base_m.declaring_block].name().text.clone();
                                if modifiers.is_override.is_none() {
                                    self.report(
                                        codes::BAD_MODIFIER,
                                        method.name.span,
                                        format!(
                                            "method '{}' replaces the one in '{base_block_name}' and needs OVERRIDE",
                                            method.name.text
                                        ),
                                    );
                                }
                                if base_m.is_final {
                                    self.report(
                                        codes::BAD_MODIFIER,
                                        method.name.span,
                                        format!(
                                            "method '{}' in '{base_block_name}' is FINAL and cannot be overridden",
                                            method.name.text
                                        ),
                                    );
                                }
                                if let Some((vis, span)) = modifiers.visibility {
                                    if vis != base_m.visibility {
                                        self.report(
                                            codes::BAD_MODIFIER,
                                            span,
                                            format!(
                                                "override of '{}' must be {} as in '{base_block_name}', or omit the visibility",
                                                method.name.text,
                                                base_m.visibility.text()
                                            ),
                                        );
                                    }
                                }
                                self.check_method_signature_match(
                                    method_pou,
                                    base_m.pou,
                                    method.name.span,
                                    &base_block_name,
                                );
                                self.set_pou_family(method_pou, base_m.family);
                                MethodEntry {
                                    pou: method_pou,
                                    family: base_m.family,
                                    declaring_block: fb,
                                    visibility_block: base_m.visibility_block,
                                    visibility: base_m.visibility,
                                    is_final: modifiers.is_final.is_some(),
                                    is_abstract: modifiers.is_abstract.is_some(),
                                }
                            }
                            None => {
                                if let Some(ov_span) = modifiers.is_override {
                                    if let Some(priv_block) =
                                        self.find_ancestor_private(fb, &method.name.text)
                                    {
                                        let priv_name = self.pous[priv_block].name().text.clone();
                                        self.report(
                                            codes::BAD_MODIFIER,
                                            ov_span,
                                            format!(
                                                "method '{}' in '{priv_name}' is PRIVATE and cannot be overridden",
                                                method.name.text
                                            ),
                                        );
                                    } else {
                                        self.report(
                                            codes::BAD_MODIFIER,
                                            ov_span,
                                            format!(
                                                "method '{}' has OVERRIDE, but no base block declares it",
                                                method.name.text
                                            ),
                                        );
                                    }
                                }
                                let fam = self.new_family(fb, method.name.text.to_string());
                                self.set_pou_family(method_pou, fam);
                                order.push(&method.name.text);
                                MethodEntry {
                                    pou: method_pou,
                                    family: fam,
                                    declaring_block: fb,
                                    visibility_block: fb,
                                    visibility: modifiers
                                        .visibility
                                        .map_or(Visibility::Public, |(v, _)| v),
                                    is_final: modifiers.is_final.is_some(),
                                    is_abstract: modifiers.is_abstract.is_some(),
                                }
                            }
                        };
                        by_name.insert(key, MemberEntry::Method(entry));
                    }
                    DeclaredMember::Property {
                        ast: prop,
                        modifiers,
                        get_pou,
                        get_vis,
                        set_pou,
                        set_vis,
                        ty,
                        duplicate,
                    } => {
                        if duplicate || prop.name.text.is_empty() {
                            if let Some(gp) = get_pou {
                                let fam = self.new_family(fb, format!("{}.GET", prop.name.text));
                                self.set_pou_family(gp, fam);
                            }
                            if let Some(sp) = set_pou {
                                let fam = self.new_family(fb, format!("{}.SET", prop.name.text));
                                self.set_pou_family(sp, fam);
                            }
                            continue;
                        }
                        let key = NoCase(&prop.name.text);
                        let existing = by_name.get(&key).copied();
                        let entry = match existing {
                            Some(MemberEntry::Method(base_m)) => {
                                let base_name =
                                    self.pous[base_m.declaring_block].name().text.clone();
                                self.report(
                                    codes::BAD_MODIFIER,
                                    prop.name.span,
                                    format!(
                                        "property '{}' cannot replace method '{}' of '{base_name}'",
                                        prop.name.text, prop.name.text
                                    ),
                                );
                                if let Some(gp) = get_pou {
                                    let fam =
                                        self.new_family(fb, format!("{}.GET", prop.name.text));
                                    self.set_pou_family(gp, fam);
                                }
                                if let Some(sp) = set_pou {
                                    let fam =
                                        self.new_family(fb, format!("{}.SET", prop.name.text));
                                    self.set_pou_family(sp, fam);
                                }
                                continue;
                            }
                            Some(MemberEntry::Property(base_p)) => {
                                let base_block_name =
                                    self.pous[base_p.declaring_block].name().text.clone();
                                if modifiers.is_override.is_none() {
                                    self.report(
                                        codes::BAD_MODIFIER,
                                        prop.name.span,
                                        format!(
                                            "property '{}' replaces the one in '{base_block_name}' and needs OVERRIDE",
                                            prop.name.text
                                        ),
                                    );
                                }
                                if base_p.is_final {
                                    self.report(
                                        codes::BAD_MODIFIER,
                                        prop.name.span,
                                        format!(
                                            "property '{}' in '{base_block_name}' is FINAL and cannot be overridden",
                                            prop.name.text
                                        ),
                                    );
                                }
                                if let Some((vis, span)) = modifiers.visibility {
                                    if vis != base_p.visibility {
                                        self.report(
                                            codes::BAD_MODIFIER,
                                            span,
                                            format!(
                                                "override of property '{}' must be {} as in '{base_block_name}', or omit the visibility",
                                                prop.name.text,
                                                base_p.visibility.text()
                                            ),
                                        );
                                    }
                                }
                                if !ty.is_unknown() && !base_p.ty.is_unknown() && ty != base_p.ty {
                                    self.report(
                                        codes::OVERRIDE_MISMATCH,
                                        prop.ty.span,
                                        format!(
                                            "property '{}' has type {}, but '{}' in '{base_block_name}' has type {}",
                                            prop.name.text,
                                            self.types.name(ty),
                                            prop.name.text,
                                            self.types.name(base_p.ty)
                                        ),
                                    );
                                }
                                let prop_vis = base_p.visibility;
                                let get = self.resolve_override_accessor(
                                    fb,
                                    &prop.name.text,
                                    "GET",
                                    prop_vis,
                                    modifiers.is_abstract.is_some(),
                                    get_pou,
                                    get_vis,
                                    base_p.get,
                                    prop.name.span,
                                );
                                let set = self.resolve_override_accessor(
                                    fb,
                                    &prop.name.text,
                                    "SET",
                                    prop_vis,
                                    modifiers.is_abstract.is_some(),
                                    set_pou,
                                    set_vis,
                                    base_p.set,
                                    prop.name.span,
                                );
                                PropertyEntry {
                                    ty,
                                    declaring_block: fb,
                                    visibility_block: base_p.visibility_block,
                                    visibility: prop_vis,
                                    is_final: modifiers.is_final.is_some(),
                                    get,
                                    set,
                                }
                            }
                            None => {
                                if let Some(ov_span) = modifiers.is_override {
                                    if let Some(priv_block) =
                                        self.find_ancestor_private(fb, &prop.name.text)
                                    {
                                        let priv_name = self.pous[priv_block].name().text.clone();
                                        self.report(
                                            codes::BAD_MODIFIER,
                                            ov_span,
                                            format!(
                                                "property '{}' in '{priv_name}' is PRIVATE and cannot be overridden",
                                                prop.name.text
                                            ),
                                        );
                                    } else {
                                        self.report(
                                            codes::BAD_MODIFIER,
                                            ov_span,
                                            format!(
                                                "property '{}' has OVERRIDE, but no base block declares it",
                                                prop.name.text
                                            ),
                                        );
                                    }
                                }
                                let prop_vis =
                                    modifiers.visibility.map_or(Visibility::Public, |(v, _)| v);
                                let get = get_pou.map(|gp| {
                                    let vis = self.check_accessor_vis_against_prop(
                                        &prop.name.text,
                                        "GET",
                                        prop_vis,
                                        get_vis,
                                    );
                                    let fam =
                                        self.new_family(fb, format!("{}.GET", prop.name.text));
                                    self.set_pou_family(gp, fam);
                                    AccessorEntry {
                                        pou: gp,
                                        family: fam,
                                        declaring_block: fb,
                                        visibility_block: fb,
                                        visibility: vis,
                                        is_abstract: modifiers.is_abstract.is_some(),
                                    }
                                });
                                let set = set_pou.map(|sp| {
                                    let vis = self.check_accessor_vis_against_prop(
                                        &prop.name.text,
                                        "SET",
                                        prop_vis,
                                        set_vis,
                                    );
                                    let fam =
                                        self.new_family(fb, format!("{}.SET", prop.name.text));
                                    self.set_pou_family(sp, fam);
                                    AccessorEntry {
                                        pou: sp,
                                        family: fam,
                                        declaring_block: fb,
                                        visibility_block: fb,
                                        visibility: vis,
                                        is_abstract: modifiers.is_abstract.is_some(),
                                    }
                                });
                                order.push(&prop.name.text);
                                PropertyEntry {
                                    ty,
                                    declaring_block: fb,
                                    visibility_block: fb,
                                    visibility: prop_vis,
                                    is_final: modifiers.is_final.is_some(),
                                    get,
                                    set,
                                }
                            }
                        };
                        by_name.insert(key, MemberEntry::Property(entry));
                    }
                }
            }

            // 3. Abstract completeness check for concrete blocks (R-17.3.6).
            if !self.pous[fb].is_abstract {
                let fb_name = self.pous[fb].name().text.clone();
                let fb_span = self.pous[fb].name().span;
                for &name in &order {
                    match by_name[&NoCase(name)] {
                        MemberEntry::Method(m) if m.is_abstract && m.declaring_block != fb => {
                            let from = self.pous[m.declaring_block].name().text.clone();
                            self.report(
                                codes::OVERRIDE_MISMATCH,
                                fb_span,
                                format!(
                                    "FUNCTION_BLOCK '{fb_name}' must implement ABSTRACT method '{name}' from '{from}'"
                                ),
                            );
                        }
                        MemberEntry::Property(p) => {
                            if let Some(get) =
                                p.get.filter(|g| g.is_abstract && g.declaring_block != fb)
                            {
                                let from = self.pous[get.declaring_block].name().text.clone();
                                self.report(
                                    codes::OVERRIDE_MISMATCH,
                                    fb_span,
                                    format!(
                                        "FUNCTION_BLOCK '{fb_name}' must implement ABSTRACT GET of property '{name}' from '{from}'"
                                    ),
                                );
                            }
                            if let Some(set) =
                                p.set.filter(|s| s.is_abstract && s.declaring_block != fb)
                            {
                                let from = self.pous[set.declaring_block].name().text.clone();
                                self.report(
                                    codes::OVERRIDE_MISMATCH,
                                    fb_span,
                                    format!(
                                        "FUNCTION_BLOCK '{fb_name}' must implement ABSTRACT SET of property '{name}' from '{from}'"
                                    ),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }

            // 4. Check IMPLEMENTS conformance (R-18.1.3) and register concrete block's effective
            // callables into both its own families and every implemented interface's families.
            self.check_implements_and_register(fb, &by_name);

            if !self.pous[fb].is_abstract {
                let block_id = PouId(fb as u32);
                for &name in &order {
                    match by_name[&NoCase(name)] {
                        MemberEntry::Method(m) if !m.is_abstract => {
                            self.families[m.family.0 as usize]
                                .versions
                                .push((block_id, PouId(m.pou as u32)));
                        }
                        MemberEntry::Property(p) => {
                            if let Some(get) = p.get.filter(|g| !g.is_abstract) {
                                self.families[get.family.0 as usize]
                                    .versions
                                    .push((block_id, PouId(get.pou as u32)));
                            }
                            if let Some(set) = p.set.filter(|s| !s.is_abstract) {
                                self.families[set.family.0 as usize]
                                    .versions
                                    .push((block_id, PouId(set.pou as u32)));
                            }
                        }
                        _ => {}
                    }
                }
            }

            if let Some(bm) = self.block_members.get_mut(&fb) {
                bm.by_name = by_name;
                bm.order = order;
            }
        }
    }

    /// Builds effective member tables and families for all `INTERFACE`s in base-before-derived order.
    fn resolve_interface_members_and_families(&mut self) {
        let iface_order = self.iface_order.clone();
        for iface in iface_order {
            self.file = self.pous[iface].file;
            let iface_span = self.pous[iface].name().span;
            let mut by_name: HashMap<NoCase<'a>, MemberEntry> = HashMap::new();
            let mut order: Vec<&'a str> = Vec::new();

            // 1. Merge inherited members from direct base interfaces (R-18.1.2).
            let direct_bases = self.iface_extends.get(&iface).cloned().unwrap_or_default();
            for base in direct_bases {
                let base_entries: Vec<(&'a str, MemberEntry)> = self
                    .block_members
                    .get(&base)
                    .map(|m| {
                        m.order
                            .iter()
                            .filter_map(|&name| m.by_name.get(&NoCase(name)).map(|&e| (name, e)))
                            .collect()
                    })
                    .unwrap_or_default();
                for (name, entry) in base_entries {
                    let key = NoCase(name);
                    match (by_name.get(&key).copied(), entry) {
                        (None, e) => {
                            by_name.insert(key, e);
                            order.push(name);
                        }
                        (Some(MemberEntry::Method(prev)), MemberEntry::Method(next)) => {
                            if prev.family != next.family {
                                let prev_owner =
                                    self.pous[prev.declaring_block].name().text.clone();
                                self.check_method_signature_match(
                                    next.pou,
                                    prev.pou,
                                    iface_span,
                                    &prev_owner,
                                );
                            }
                        }
                        (Some(MemberEntry::Property(mut prev)), MemberEntry::Property(next)) => {
                            if !prev.ty.is_unknown() && !next.ty.is_unknown() && prev.ty != next.ty
                            {
                                let prev_owner =
                                    self.pous[prev.declaring_block].name().text.clone();
                                self.report(
                                    codes::OVERRIDE_MISMATCH,
                                    iface_span,
                                    format!(
                                        "property '{name}' has conflicting types {} and {} from '{prev_owner}'",
                                        self.types.name(next.ty),
                                        self.types.name(prev.ty)
                                    ),
                                );
                            }
                            if prev.get.is_none() {
                                prev.get = next.get;
                            }
                            if prev.set.is_none() {
                                prev.set = next.set;
                            }
                            by_name.insert(key, MemberEntry::Property(prev));
                        }
                        (Some(_), _) => {
                            self.report(
                                codes::OVERRIDE_MISMATCH,
                                iface_span,
                                format!(
                                    "extended interfaces disagree on whether '{name}' is a method or a property"
                                ),
                            );
                        }
                    }
                }
            }

            // 2. Process own declared methods & properties of `iface`.
            let declared = self
                .block_members
                .get(&iface)
                .map(|m| m.declared.clone())
                .unwrap_or_default();
            for decl in declared {
                match decl {
                    DeclaredMember::Method {
                        ast: method,
                        pou: method_pou,
                        duplicate,
                        ..
                    } => {
                        let fam = self.new_family(iface, method.name.text.to_string());
                        self.set_pou_family(method_pou, fam);
                        if duplicate || method.name.text.is_empty() {
                            continue;
                        }
                        let key = NoCase(&method.name.text);
                        match by_name.get(&key).copied() {
                            Some(MemberEntry::Property(prev)) => {
                                let prev_owner =
                                    self.pous[prev.declaring_block].name().text.clone();
                                self.report(
                                    codes::OVERRIDE_MISMATCH,
                                    method.name.span,
                                    format!(
                                        "method '{}' conflicts with property '{}' of '{prev_owner}'",
                                        method.name.text, method.name.text
                                    ),
                                );
                                continue;
                            }
                            Some(MemberEntry::Method(prev)) => {
                                let prev_owner =
                                    self.pous[prev.declaring_block].name().text.clone();
                                self.check_method_signature_match(
                                    method_pou,
                                    prev.pou,
                                    method.name.span,
                                    &prev_owner,
                                );
                            }
                            None => {
                                order.push(&method.name.text);
                            }
                        }
                        by_name.insert(
                            key,
                            MemberEntry::Method(MethodEntry {
                                pou: method_pou,
                                family: fam,
                                declaring_block: iface,
                                visibility_block: iface,
                                visibility: Visibility::Public,
                                is_final: false,
                                is_abstract: true,
                            }),
                        );
                    }
                    DeclaredMember::Property {
                        ast: prop,
                        get_pou,
                        set_pou,
                        ty,
                        duplicate,
                        ..
                    } => {
                        let get = get_pou.map(|gp| {
                            let fam = self.new_family(iface, format!("{}.GET", prop.name.text));
                            self.set_pou_family(gp, fam);
                            AccessorEntry {
                                pou: gp,
                                family: fam,
                                declaring_block: iface,
                                visibility_block: iface,
                                visibility: Visibility::Public,
                                is_abstract: true,
                            }
                        });
                        let set = set_pou.map(|sp| {
                            let fam = self.new_family(iface, format!("{}.SET", prop.name.text));
                            self.set_pou_family(sp, fam);
                            AccessorEntry {
                                pou: sp,
                                family: fam,
                                declaring_block: iface,
                                visibility_block: iface,
                                visibility: Visibility::Public,
                                is_abstract: true,
                            }
                        });
                        if duplicate || prop.name.text.is_empty() {
                            continue;
                        }
                        let key = NoCase(&prop.name.text);
                        let merged = match by_name.get(&key).copied() {
                            Some(MemberEntry::Method(prev)) => {
                                let prev_owner =
                                    self.pous[prev.declaring_block].name().text.clone();
                                self.report(
                                    codes::OVERRIDE_MISMATCH,
                                    prop.name.span,
                                    format!(
                                        "property '{}' conflicts with method '{}' of '{prev_owner}'",
                                        prop.name.text, prop.name.text
                                    ),
                                );
                                continue;
                            }
                            Some(MemberEntry::Property(prev)) => {
                                if !ty.is_unknown() && !prev.ty.is_unknown() && ty != prev.ty {
                                    let prev_owner =
                                        self.pous[prev.declaring_block].name().text.clone();
                                    self.report(
                                        codes::OVERRIDE_MISMATCH,
                                        prop.ty.span,
                                        format!(
                                            "property '{}' has type {}, but '{}' in '{prev_owner}' has type {}",
                                            prop.name.text,
                                            self.types.name(ty),
                                            prop.name.text,
                                            self.types.name(prev.ty)
                                        ),
                                    );
                                }
                                PropertyEntry {
                                    ty,
                                    declaring_block: iface,
                                    visibility_block: iface,
                                    visibility: Visibility::Public,
                                    is_final: false,
                                    get: get.or(prev.get),
                                    set: set.or(prev.set),
                                }
                            }
                            None => {
                                order.push(&prop.name.text);
                                PropertyEntry {
                                    ty,
                                    declaring_block: iface,
                                    visibility_block: iface,
                                    visibility: Visibility::Public,
                                    is_final: false,
                                    get,
                                    set,
                                }
                            }
                        };
                        by_name.insert(key, MemberEntry::Property(merged));
                    }
                }
            }

            if let Some(bm) = self.block_members.get_mut(&iface) {
                bm.by_name = by_name;
                bm.order = order;
            }
        }
    }

    /// Checks R-18.1.3 for `fb` against every interface in `self.pous[fb].implements`, and
    /// registers concrete `fb` into every implemented interface's method/accessor families.
    fn check_implements_and_register(
        &mut self,
        fb: usize,
        by_name: &HashMap<NoCase<'a>, MemberEntry>,
    ) {
        let ifaces = self.pous[fb].implements.clone();
        if ifaces.is_empty() {
            return;
        }
        let fb_is_abstract = self.pous[fb].is_abstract;
        let fb_name = self.pous[fb].name().text.clone();
        let fb_span = self.pous[fb].name().span;
        let block_id = PouId(fb as u32);
        self.file = self.pous[fb].file;

        for iface in ifaces {
            let iface_name = self.pous[iface].name().text.clone();
            let declared = self
                .block_members
                .get(&iface)
                .map(|m| m.declared.clone())
                .unwrap_or_default();
            for decl in declared {
                match decl {
                    DeclaredMember::Method {
                        ast: method,
                        pou: iface_pou,
                        duplicate,
                        ..
                    } => {
                        if duplicate || method.name.text.is_empty() {
                            continue;
                        }
                        let PouRole::Method {
                            family: iface_fam, ..
                        } = self.pous[iface_pou].role
                        else {
                            continue;
                        };
                        let key = NoCase(&method.name.text);
                        match by_name.get(&key).copied() {
                            None => {
                                if !fb_is_abstract {
                                    self.report(
                                        codes::OVERRIDE_MISMATCH,
                                        fb_span,
                                        format!(
                                            "FUNCTION_BLOCK '{fb_name}' implements '{iface_name}' and must have method '{}'",
                                            method.name.text
                                        ),
                                    );
                                }
                            }
                            Some(MemberEntry::Property(_)) => {
                                self.report(
                                    codes::OVERRIDE_MISMATCH,
                                    fb_span,
                                    format!(
                                        "FUNCTION_BLOCK '{fb_name}' implements '{iface_name}': '{}' must be a METHOD, not a PROPERTY",
                                        method.name.text
                                    ),
                                );
                            }
                            Some(MemberEntry::Method(m)) => {
                                if m.visibility != Visibility::Public {
                                    let span = if m.declaring_block == fb {
                                        self.pous[m.pou].source.span()
                                    } else {
                                        fb_span
                                    };
                                    self.report(
                                        codes::OVERRIDE_MISMATCH,
                                        span,
                                        format!(
                                            "method '{}' must be PUBLIC to implement '{iface_name}'",
                                            method.name.text
                                        ),
                                    );
                                }
                                let span = if m.declaring_block == fb {
                                    self.pous[m.pou].source.span()
                                } else {
                                    fb_span
                                };
                                self.check_method_signature_match(
                                    m.pou,
                                    iface_pou,
                                    span,
                                    &iface_name,
                                );
                                if !fb_is_abstract && !m.is_abstract {
                                    let versions =
                                        &mut self.families[iface_fam.0 as usize].versions;
                                    if !versions.iter().any(|&(b, _)| b == block_id) {
                                        versions.push((block_id, PouId(m.pou as u32)));
                                    }
                                }
                            }
                        }
                    }
                    DeclaredMember::Property {
                        ast: prop,
                        get_pou: iface_get,
                        set_pou: iface_set,
                        ty: iface_ty,
                        duplicate,
                        ..
                    } => {
                        if duplicate || prop.name.text.is_empty() {
                            continue;
                        }
                        let key = NoCase(&prop.name.text);
                        match by_name.get(&key).copied() {
                            None => {
                                if !fb_is_abstract {
                                    self.report(
                                        codes::OVERRIDE_MISMATCH,
                                        fb_span,
                                        format!(
                                            "FUNCTION_BLOCK '{fb_name}' implements '{iface_name}' and must have property '{}'",
                                            prop.name.text
                                        ),
                                    );
                                }
                            }
                            Some(MemberEntry::Method(_)) => {
                                self.report(
                                    codes::OVERRIDE_MISMATCH,
                                    fb_span,
                                    format!(
                                        "FUNCTION_BLOCK '{fb_name}' implements '{iface_name}': '{}' must be a PROPERTY, not a METHOD",
                                        prop.name.text
                                    ),
                                );
                            }
                            Some(MemberEntry::Property(p)) => {
                                if p.visibility != Visibility::Public {
                                    self.report(
                                        codes::OVERRIDE_MISMATCH,
                                        fb_span,
                                        format!(
                                            "property '{}' must be PUBLIC to implement '{iface_name}'",
                                            prop.name.text
                                        ),
                                    );
                                }
                                if !p.ty.is_unknown() && !iface_ty.is_unknown() && p.ty != iface_ty
                                {
                                    self.report(
                                        codes::OVERRIDE_MISMATCH,
                                        fb_span,
                                        format!(
                                            "property '{}' has type {}, but '{iface_name}.{}' has type {}",
                                            prop.name.text,
                                            self.types.name(p.ty),
                                            prop.name.text,
                                            self.types.name(iface_ty)
                                        ),
                                    );
                                }
                                if let Some(igp) = iface_get {
                                    if let PouRole::PropertyGet {
                                        family: iface_fam, ..
                                    } = self.pous[igp].role
                                    {
                                        match p.get {
                                            None => {
                                                if !fb_is_abstract {
                                                    self.report(
                                                        codes::OVERRIDE_MISMATCH,
                                                        fb_span,
                                                        format!(
                                                            "property '{}' of '{fb_name}' must have GET to implement '{iface_name}'",
                                                            prop.name.text
                                                        ),
                                                    );
                                                }
                                            }
                                            Some(g) => {
                                                if g.visibility != Visibility::Public {
                                                    self.report(
                                                        codes::OVERRIDE_MISMATCH,
                                                        fb_span,
                                                        format!(
                                                            "GET of property '{}' must be PUBLIC to implement '{iface_name}'",
                                                            prop.name.text
                                                        ),
                                                    );
                                                }
                                                if !fb_is_abstract && !g.is_abstract {
                                                    let versions = &mut self.families
                                                        [iface_fam.0 as usize]
                                                        .versions;
                                                    if !versions.iter().any(|&(b, _)| b == block_id)
                                                    {
                                                        versions
                                                            .push((block_id, PouId(g.pou as u32)));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if let Some(isp) = iface_set {
                                    if let PouRole::PropertySet {
                                        family: iface_fam, ..
                                    } = self.pous[isp].role
                                    {
                                        match p.set {
                                            None => {
                                                if !fb_is_abstract {
                                                    self.report(
                                                        codes::OVERRIDE_MISMATCH,
                                                        fb_span,
                                                        format!(
                                                            "property '{}' of '{fb_name}' must have SET to implement '{iface_name}'",
                                                            prop.name.text
                                                        ),
                                                    );
                                                }
                                            }
                                            Some(s) => {
                                                if s.visibility != Visibility::Public {
                                                    self.report(
                                                        codes::OVERRIDE_MISMATCH,
                                                        fb_span,
                                                        format!(
                                                            "SET of property '{}' must be PUBLIC to implement '{iface_name}'",
                                                            prop.name.text
                                                        ),
                                                    );
                                                }
                                                if !fb_is_abstract && !s.is_abstract {
                                                    let versions = &mut self.families
                                                        [iface_fam.0 as usize]
                                                        .versions;
                                                    if !versions.iter().any(|&(b, _)| b == block_id)
                                                    {
                                                        versions
                                                            .push((block_id, PouId(s.pou as u32)));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn check_accessor_vis_against_prop(
        &mut self,
        prop_name: &str,
        kind_word: &str,
        prop_vis: Visibility,
        acc_vis: Option<(Visibility, Span)>,
    ) -> Visibility {
        let Some((vis, span)) = acc_vis else {
            return prop_vis;
        };
        if vis.rank() > prop_vis.rank() {
            self.report(
                codes::BAD_MODIFIER,
                span,
                format!(
                    "{kind_word} of property '{prop_name}' cannot be {} when PROPERTY is {}",
                    vis.text(),
                    prop_vis.text()
                ),
            );
            return prop_vis;
        }
        vis
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_override_accessor(
        &mut self,
        fb: usize,
        prop_name: &str,
        kind_word: &str,
        prop_vis: Visibility,
        is_abstract: bool,
        acc_pou: Option<usize>,
        acc_vis: Option<(Visibility, Span)>,
        base_acc: Option<AccessorEntry>,
        prop_span: Span,
    ) -> Option<AccessorEntry> {
        let Some(pou) = acc_pou else {
            // Inherit from base if omitted (R-17.3.5).
            return base_acc;
        };
        if let Some(base) = base_acc {
            let base_block_name = self.pous[base.declaring_block].name().text.clone();
            if base.visibility == Visibility::Private {
                self.report(
                    codes::BAD_MODIFIER,
                    self.pous[pou].source.span(),
                    format!(
                        "{kind_word} of property '{prop_name}' in '{base_block_name}' is PRIVATE and cannot be overridden"
                    ),
                );
            }
            if let Some((vis, span)) = acc_vis {
                if vis.rank() > prop_vis.rank() {
                    self.report(
                        codes::BAD_MODIFIER,
                        span,
                        format!(
                            "{kind_word} of property '{prop_name}' cannot be {} when PROPERTY is {}",
                            vis.text(),
                            prop_vis.text()
                        ),
                    );
                } else if vis != base.visibility {
                    self.report(
                        codes::BAD_MODIFIER,
                        span,
                        format!(
                            "override {kind_word} of property '{prop_name}' must be {} as in '{base_block_name}', or omit the visibility",
                            base.visibility.text()
                        ),
                    );
                }
            }
            let _ = prop_span;
            self.set_pou_family(pou, base.family);
            Some(AccessorEntry {
                pou,
                family: base.family,
                declaring_block: fb,
                visibility_block: base.visibility_block,
                visibility: base.visibility,
                is_abstract,
            })
        } else {
            // Base property didn't have this accessor; derived adds it as a new family.
            let vis = self.check_accessor_vis_against_prop(prop_name, kind_word, prop_vis, acc_vis);
            let fam = self.new_family(fb, format!("{prop_name}.{kind_word}"));
            self.set_pou_family(pou, fam);
            Some(AccessorEntry {
                pou,
                family: fam,
                declaring_block: fb,
                visibility_block: fb,
                visibility: vis,
                is_abstract,
            })
        }
    }

    fn new_family(&mut self, root_block: usize, name: String) -> FamilyId {
        let id = FamilyId(self.families.len() as u32);
        self.families.push(FamilyInfo {
            root: PouId(root_block as u32),
            name,
            versions: Vec::new(),
        });
        id
    }

    fn set_pou_family(&mut self, pou: usize, fam: FamilyId) {
        match &mut self.pous[pou].role {
            PouRole::Method { family, .. }
            | PouRole::PropertyGet { family, .. }
            | PouRole::PropertySet { family, .. } => *family = fam,
            PouRole::TopLevel => {}
        }
    }

    /// Checks exact signature match between an overriding method and its base method (R-17.3.5).
    fn check_method_signature_match(
        &mut self,
        derived_pou: usize,
        base_pou: usize,
        span: Span,
        base_block_name: &str,
    ) {
        if self.pous[derived_pou].wrong_parameters.is_some()
            || self.pous[base_pou].wrong_parameters.is_some()
        {
            return;
        }
        let method_name = self.pous[derived_pou].name().text.clone();
        // 1. Result type.
        let d_res = self.pous[derived_pou]
            .variables
            .first()
            .filter(|v| v.class == Class::Result)
            .and_then(|v| match v.ty {
                Lazy::Done(ty) => Some(ty),
                _ => None,
            });
        let b_res = self.pous[base_pou]
            .variables
            .first()
            .filter(|v| v.class == Class::Result)
            .and_then(|v| match v.ty {
                Lazy::Done(ty) => Some(ty),
                _ => None,
            });
        match (d_res, b_res) {
            (Some(d), Some(b)) if !d.is_unknown() && !b.is_unknown() && d != b => {
                self.report(
                    codes::OVERRIDE_MISMATCH,
                    span,
                    format!(
                        "override of '{method_name}' returns {}, but '{base_block_name}.{method_name}' returns {}",
                        self.types.name(d),
                        self.types.name(b)
                    ),
                );
                return;
            }
            (Some(_), None) => {
                self.report(
                    codes::OVERRIDE_MISMATCH,
                    span,
                    format!(
                        "override of '{method_name}' has a result, but '{base_block_name}.{method_name}' has none"
                    ),
                );
                return;
            }
            (None, Some(_)) => {
                self.report(
                    codes::OVERRIDE_MISMATCH,
                    span,
                    format!(
                        "override of '{method_name}' has no result, but '{base_block_name}.{method_name}' returns one"
                    ),
                );
                return;
            }
            _ => {}
        }

        // 2. Parameters (VAR_INPUT, VAR_OUTPUT, VAR_IN_OUT) in declaration order.
        let params = |pou: usize| -> Vec<(Class, String, TypeId, Start)> {
            self.pous[pou]
                .variables
                .iter()
                .filter(|v| matches!(v.class, Class::Input | Class::Output | Class::InOut))
                .map(|v| {
                    let ty = match v.ty {
                        Lazy::Done(ty) => ty,
                        _ => TypeId::BOOL,
                    };
                    (v.class, v.name.text.to_string(), ty, v.start.clone())
                })
                .collect()
        };
        let dp = params(derived_pou);
        let bp = params(base_pou);
        if dp.len() != bp.len() {
            self.report(
                codes::OVERRIDE_MISMATCH,
                span,
                format!(
                    "override of '{method_name}' has {} parameter(s), but '{base_block_name}.{method_name}' has {}",
                    dp.len(),
                    bp.len()
                ),
            );
            return;
        }
        for ((d_class, d_name, d_ty, d_start), (b_class, b_name, b_ty, b_start)) in
            dp.iter().zip(&bp)
        {
            if d_class != b_class {
                self.report(
                    codes::OVERRIDE_MISMATCH,
                    span,
                    format!(
                        "parameter '{d_name}' of '{method_name}' has a different section than in '{base_block_name}.{method_name}'"
                    ),
                );
                return;
            }
            if !d_name.eq_ignore_ascii_case(b_name) {
                self.report(
                    codes::OVERRIDE_MISMATCH,
                    span,
                    format!(
                        "parameter '{d_name}' of '{method_name}' must be named '{b_name}' as in '{base_block_name}.{method_name}'"
                    ),
                );
                return;
            }
            if !d_ty.is_unknown() && !b_ty.is_unknown() && d_ty != b_ty {
                self.report(
                    codes::OVERRIDE_MISMATCH,
                    span,
                    format!(
                        "parameter '{d_name}' of '{method_name}' has type {}, but in '{base_block_name}.{method_name}' it is {}",
                        self.types.name(*d_ty),
                        self.types.name(*b_ty)
                    ),
                );
                return;
            }
            if *d_class != Class::InOut
                && !d_ty.is_unknown()
                && !self.starts_equal(*d_ty, d_start, b_start)
            {
                self.report(
                    codes::OVERRIDE_MISMATCH,
                    span,
                    format!(
                        "parameter '{d_name}' of '{method_name}' has a different start value than in '{base_block_name}.{method_name}'"
                    ),
                );
                return;
            }
        }
    }

    /// Whether two evaluated start values of type `ty` are equal (treating `Start::Default`
    /// as equal to the type's zero/default value).
    fn starts_equal(&self, ty: TypeId, a: &Start, b: &Start) -> bool {
        if a == b {
            return true;
        }
        match (a, b) {
            (Start::Default, Start::Value(v)) | (Start::Value(v), Start::Default) => {
                self.is_default_value(ty, v)
            }
            (Start::Members(ma), Start::Members(mb)) => {
                let Type::Structure(structure) = self.types.get(ty) else {
                    return false;
                };
                for (i, member) in structure.members.iter().enumerate() {
                    let sa = ma
                        .iter()
                        .find(|(pos, _)| *pos as usize == i)
                        .map_or(&member.start, |(_, s)| s);
                    let sb = mb
                        .iter()
                        .find(|(pos, _)| *pos as usize == i)
                        .map_or(&member.start, |(_, s)| s);
                    if !self.starts_equal(member.ty, sa, sb) {
                        return false;
                    }
                }
                true
            }
            (Start::Default, Start::Members(m)) | (Start::Members(m), Start::Default) => {
                let Type::Structure(structure) = self.types.get(ty) else {
                    return false;
                };
                m.iter().all(|(pos, s)| {
                    let member = &structure.members[*pos as usize];
                    self.starts_equal(member.ty, s, &member.start)
                })
            }
            (Start::Default, Start::List(items)) | (Start::List(items), Start::Default) => {
                let Type::Array { element, .. } = self.types.get(ty) else {
                    return false;
                };
                items
                    .iter()
                    .all(|(_, s)| self.starts_equal(*element, s, &Start::Default))
            }
            (Start::List(la), Start::List(lb)) => {
                let Type::Array { bounds, element } = self.types.get(ty) else {
                    return false;
                };
                let total = TypeTable::elements(bounds);
                let mut pos = 0u64;
                let (mut ia, mut rem_a, mut val_a) = (0usize, 0u64, &Start::Default);
                let (mut ib, mut rem_b, mut val_b) = (0usize, 0u64, &Start::Default);
                while pos < total {
                    while rem_a == 0 && ia < la.len() {
                        let (cnt, ref s) = la[ia];
                        ia += 1;
                        rem_a = u64::from(cnt);
                        val_a = s;
                    }
                    if rem_a == 0 {
                        rem_a = total - pos;
                        val_a = &Start::Default;
                    }
                    while rem_b == 0 && ib < lb.len() {
                        let (cnt, ref s) = lb[ib];
                        ib += 1;
                        rem_b = u64::from(cnt);
                        val_b = s;
                    }
                    if rem_b == 0 {
                        rem_b = total - pos;
                        val_b = &Start::Default;
                    }
                    let step = rem_a.min(rem_b).min(total - pos);
                    if !self.starts_equal(*element, val_a, val_b) {
                        return false;
                    }
                    rem_a -= step;
                    rem_b -= step;
                    pos += step;
                }
                true
            }
            _ => false,
        }
    }

    fn is_default_value(&self, ty: TypeId, value: &Value) -> bool {
        match (self.types.get(ty), value) {
            (Type::Elementary(Elementary::Bool), Value::Bool(b)) => !*b,
            (Type::Elementary(Elementary::Real), Value::Real(v)) => *v == 0.0,
            (Type::Elementary(Elementary::Lreal), Value::Lreal(v)) => *v == 0.0,
            (Type::Elementary(_), Value::Int(v)) => *v == 0,
            (Type::Text(_), Value::Text(bytes)) => bytes.is_empty(),
            (Type::Enumeration(e), Value::Int(v)) => *v == i128::from(e.start),
            (Type::Interface(_), Value::Int(v)) => *v == 0,
            _ => false,
        }
    }

    // Queries used during statement / expression / call checking

    /// The `FUNCTION_BLOCK` POU that owns the current POU (body, method, GET, or SET).
    pub(super) fn current_owner_block(&self) -> Option<usize> {
        let pou = self.pou?;
        match self.pous[pou].role {
            PouRole::TopLevel if self.pous[pou].block.is_some() => Some(pou),
            PouRole::Method { owner, .. }
            | PouRole::PropertyGet { owner, .. }
            | PouRole::PropertySet { owner, .. } => Some(owner.0 as usize),
            PouRole::TopLevel => None,
        }
    }

    /// Whether `derived` is `base`, extends `base`, or implements `base` (directly or transitively).
    pub(super) fn is_subtype(&self, derived: usize, base: usize) -> bool {
        if self.pous[derived].implements.contains(&base) {
            return true;
        }
        let mut cur = Some(derived);
        while let Some(b) = cur {
            if b == base {
                return true;
            }
            cur = self.pous[b].extends;
        }
        false
    }

    /// Whether a type is an `ABSTRACT` `FUNCTION_BLOCK` or an array of one.
    pub(super) fn has_abstract_block(&self, ty: TypeId) -> bool {
        match self.types.get(ty) {
            Type::Block(pou, _) => self.pous[pou.0 as usize].is_abstract,
            Type::Array { element, .. } => self.has_abstract_block(*element),
            _ => false,
        }
    }

    /// Whether the current POU can access a member with `visibility` declared on `declaring_block`
    /// (R-17.1.6).
    pub(super) fn can_access_member(&self, declaring_block: usize, visibility: Visibility) -> bool {
        match visibility {
            Visibility::Public | Visibility::Internal => true,
            Visibility::Protected => self
                .current_owner_block()
                .is_some_and(|cur| self.is_subtype(cur, declaring_block)),
            Visibility::Private => self.current_owner_block() == Some(declaring_block),
        }
    }

    /// Whether `name` matches a visible declared method or property on `receiver_block` or any
    /// of its ancestors. Works even before `resolve_members_and_families` populates `by_name`.
    pub(super) fn has_visible_declared_member(&self, receiver_block: usize, name: &str) -> bool {
        let caller = self.current_owner_block();
        let mut cur = Some(receiver_block);
        while let Some(b) = cur {
            let found = self.declared_member(b, name);
            if found.is_some_and(|m| !m.is_private() || caller == Some(b)) {
                return true;
            }
            cur = self.pous[b].extends;
        }
        false
    }

    /// Looks up an effective member (method or property) on `block`.
    pub(super) fn lookup_member(&self, block: usize, name: &str) -> Option<MemberEntry> {
        self.block_members
            .get(&block)
            .and_then(|m| m.by_name.get(&NoCase(name)).copied())
    }

    /// If an ancestor strictly above `block` has a `VAR_TEMP` named `name`, returns that ancestor.
    pub(super) fn find_ancestor_temp(&self, block: usize, name: &str) -> Option<usize> {
        let mut cur = self.pous[block].extends;
        while let Some(b) = cur {
            if let Some(Local::Variable(i)) = self.pous[b].names.get(&NoCase(name)) {
                if self.pous[b].variables[*i].class == Class::Temp {
                    return Some(b);
                }
            }
            cur = self.pous[b].extends;
        }
        None
    }

    /// If an ancestor strictly above `block` declares a `PRIVATE` method or property named `name`,
    /// returns that ancestor.
    pub(super) fn find_ancestor_private(&self, block: usize, name: &str) -> Option<usize> {
        let mut cur = self.pous[block].extends;
        while let Some(b) = cur {
            if self
                .declared_member(b, name)
                .is_some_and(DeclaredMember::is_private)
            {
                return Some(b);
            }
            cur = self.pous[b].extends;
        }
        None
    }

    /// Lazily creates or returns the polymorphic `body_family` for `block` (R-17.5.1).
    pub(super) fn ensure_body_family(&mut self, block: usize) -> FamilyId {
        if let Some(fam) = self.pous[block].body_family {
            return fam;
        }
        let name = format!("{}.body", self.pous[block].name().text);
        let fam = self.new_family(block, name);
        let versions: Vec<(PouId, PouId)> = self
            .fb_order
            .iter()
            .copied()
            .filter(|&sub| !self.pous[sub].is_abstract && self.is_subtype(sub, block))
            .map(|sub| (PouId(sub as u32), PouId(sub as u32)))
            .collect();
        self.families[fam.0 as usize].versions = versions;
        self.pous[block].body_family = Some(fam);
        fam
    }

    /// Whether `block` has any subclass (strict subtype) in the project.
    pub(super) fn has_subclass(&self, block: usize) -> bool {
        self.fb_order
            .iter()
            .any(|&sub| sub != block && self.is_subtype(sub, block))
    }

    /// Whether a receiver place can hold a subtype of its static block type at runtime.
    pub(super) fn is_polymorphic_receiver(&self, place: &tree::Place) -> bool {
        if !place.steps.is_empty() {
            return false;
        }
        match place.base {
            tree::Base::This => true,
            tree::Base::Local(i) => self.pou.is_some_and(|p| {
                self.pous[p]
                    .variables
                    .get(i as usize)
                    .is_some_and(|v| v.class == Class::InOut)
            }),
            _ => false,
        }
    }

    /// Whether `place` starts from a `VAR_IN_OUT` parameter of the current POU (for R-17.6.1).
    pub(super) fn is_in_out_receiver(&self, place: &tree::Place) -> bool {
        match place.base {
            tree::Base::Local(i) => self.pou.is_some_and(|p| {
                self.pous[p]
                    .variables
                    .get(i as usize)
                    .is_some_and(|v| v.class == Class::InOut)
            }),
            _ => false,
        }
    }

    /// Chooses `Some(static_pou)` or `None` (virtual dispatch) for a method/accessor call.
    pub(super) fn dispatch_version(
        &self,
        family: FamilyId,
        static_pou: usize,
        receiver_block: usize,
        place: &tree::Place,
        is_super: bool,
    ) -> Option<PouId> {
        if self.pous[receiver_block].interface.is_some() {
            return None;
        }
        if is_super || !self.is_polymorphic_receiver(place) {
            return Some(PouId(static_pou as u32));
        }
        // PRIVATE methods and accessors can never be overridden, so always dispatch statically
        // (even inside an ABSTRACT block or through a derived VAR_IN_OUT).
        let is_private = match self.pous[static_pou].role {
            PouRole::Method { owner, .. } => self
                .lookup_member(owner.0 as usize, &self.pous[static_pou].name().text)
                .is_some_and(|e| {
                    matches!(e, MemberEntry::Method(m) if m.visibility == Visibility::Private)
                }),
            PouRole::PropertyGet { owner, .. } => self
                .lookup_member(owner.0 as usize, &self.pous[static_pou].name().text)
                .is_some_and(|e| {
                    matches!(e, MemberEntry::Property(p) if p.visibility == Visibility::Private || p.get.is_some_and(|g| g.visibility == Visibility::Private))
                }),
            PouRole::PropertySet { owner, .. } => self
                .lookup_member(owner.0 as usize, &self.pous[static_pou].name().text)
                .is_some_and(|e| {
                    matches!(e, MemberEntry::Property(p) if p.visibility == Visibility::Private || p.set.is_some_and(|s| s.visibility == Visibility::Private))
                }),
            PouRole::TopLevel => false,
        };
        if is_private {
            return Some(PouId(static_pou as u32));
        }
        if self.pous[receiver_block].is_abstract {
            return None;
        }
        let info = &self.families[family.0 as usize];
        let static_id = PouId(static_pou as u32);
        let has_override = info
            .versions
            .iter()
            .any(|&(sub, ver)| self.is_subtype(sub.0 as usize, receiver_block) && ver != static_id);
        if has_override {
            None
        } else {
            Some(static_id)
        }
    }

    /// Records a call site on the current POU.
    pub(super) fn record_call_site(&mut self, site: CallSite) {
        if let Some(pou) = self.pou {
            self.pous[pou].call_sites.push(site);
        }
    }

    // Whole-project OOP checks: W0104, per-block static recursion, dynamic recursion & depth

    /// R-17.3.4: emits W0104 when `B EXTENDS A`, `A` has non-empty body statements, and `B`
    /// never calls `SUPER()`.
    pub(super) fn check_super_not_called(&mut self) {
        let warnings: Vec<(FileId, Span, String, String)> = self
            .fb_order
            .iter()
            .filter_map(|&fb| {
                let base = self.pous[fb].extends?;
                if self.pous[fb].called_super {
                    return None;
                }
                if !has_non_empty_statements(self.pous[base].source.body()) {
                    return None;
                }
                Some((
                    self.pous[fb].file,
                    self.pous[fb].name().span,
                    self.pous[fb].name().text.to_string(),
                    self.pous[base].name().text.to_string(),
                ))
            })
            .collect();
        for (file, span, derived, base) in warnings {
            self.file = file;
            self.warn(
                codes::SUPER_NOT_CALLED,
                span,
                format!(
                    "FUNCTION_BLOCK '{derived}' extends '{base}', whose body is never called with SUPER()"
                ),
            );
            self.help("write SUPER(); in its body, where the body of the other block must run");
        }
    }

    /// Resolves `family` on a specific block `block` (concrete or abstract) for per-block
    /// static recursion checking.
    fn resolve_family_on_block(&self, block: usize, family: FamilyId) -> Option<usize> {
        let root = self.families[family.0 as usize].root.0 as usize;
        if self.pous[root].body_family == Some(family) {
            return Some(block);
        }
        if self.pous[root].interface.is_some() {
            let block_id = PouId(block as u32);
            return self.families[family.0 as usize]
                .versions
                .iter()
                .find(|&&(b, _)| b == block_id)
                .map(|&(_, callable)| callable.0 as usize);
        }
        // `Name`, or `Name.GET` and `Name.SET` of a property.
        let name = self.families[family.0 as usize].name.split('.').next();
        let found = match self.lookup_member(block, name.unwrap_or_default()) {
            Some(MemberEntry::Method(m)) => (m.family == family).then_some((m.pou, m.is_abstract)),
            Some(MemberEntry::Property(p)) => {
                let mut parts = [p.get, p.set].into_iter().flatten();
                let part = parts.find(|part| part.family == family);
                part.map(|part| (part.pou, part.is_abstract))
            }
            None => None,
        };
        if let Some((pou, is_abstract)) = found {
            return (!is_abstract).then_some(pou);
        }
        // A block that extends `root` has its PRIVATE members too, but can't name them.
        (block != root && self.is_subtype(block, root))
            .then(|| self.resolve_family_on_block(root, family))
            .flatten()
    }

    /// Returns the set of concrete `FUNCTION_BLOCK` POUs that have at least one instance in the
    /// program (R-17.5.3).
    fn instantiated_blocks(&self) -> HashSet<usize> {
        let mut instantiated = HashSet::new();
        let mut work = Vec::new();
        let add_type = |ty: TypeId, set: &mut HashSet<usize>, work: &mut Vec<usize>| {
            if let Some(fb) = self.block_in(ty) {
                if !self.pous[fb].is_abstract && set.insert(fb) {
                    work.push(fb);
                }
            }
        };
        for v in &self.globals {
            if v.class != Class::InOut {
                if let Lazy::Done(ty) = v.ty {
                    add_type(ty, &mut instantiated, &mut work);
                }
            }
        }
        for pou in &self.pous {
            if pou.source.is_top_level() && pou.source.kind() == PouKind::Program {
                for v in &pou.variables {
                    if v.class != Class::InOut {
                        if let Lazy::Done(ty) = v.ty {
                            add_type(ty, &mut instantiated, &mut work);
                        }
                    }
                }
            }
        }
        while let Some(fb) = work.pop() {
            for v in &self.pous[fb].variables {
                if matches!(v.class, Class::Var | Class::Input | Class::Output) {
                    if let Lazy::Done(ty) = v.ty {
                        add_type(ty, &mut instantiated, &mut work);
                    }
                }
            }
        }
        instantiated
    }

    /// Runs:
    /// 1. Static-only per-block recursion check (R-17.6.1 -> E0312).
    /// 2. Full call graph expansion with instantiated subtypes (R-17.5.3), populating `Pou::calls`,
    ///    `has_dynamic_recursion` (R-17.6.2), static depth check (E0604), and `self.order`.
    pub(super) fn check_call_graphs(&mut self) {
        // --- 1. Static-only specialized call graph (R-17.6.1) ---
        let mut node_id: HashMap<(Option<usize>, usize), usize> = HashMap::new();
        let mut nodes: Vec<(Option<usize>, usize)> = Vec::new();
        let mut add_node = |key: (Option<usize>, usize)| -> usize {
            *node_id.entry(key).or_insert_with(|| {
                let id = nodes.len();
                nodes.push(key);
                id
            })
        };

        for (i, pou) in self.pous.iter().enumerate() {
            if pou.source.is_top_level() && pou.block.is_none() && pou.interface.is_none() {
                add_node((None, i));
            }
        }
        for &fb in &self.fb_order {
            // Body of fb and any ancestor bodies reachable via SUPER().
            let mut cur = Some(fb);
            while let Some(anc) = cur {
                add_node((Some(fb), anc));
                cur = self.pous[anc].extends;
            }
            // All methods and accessors owned by fb or any ancestor.
            for (i, pou) in self.pous.iter().enumerate() {
                let owner = match pou.role {
                    PouRole::Method { owner, .. }
                    | PouRole::PropertyGet { owner, .. }
                    | PouRole::PropertySet { owner, .. } => Some(owner.0 as usize),
                    PouRole::TopLevel => None,
                };
                if let Some(owner) = owner {
                    if self.is_subtype(fb, owner) {
                        add_node((Some(fb), i));
                    }
                }
            }
        }

        let mut static_edges: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        let mut edge_meta: Vec<Vec<(usize, Span)>> = vec![Vec::new(); nodes.len()];

        for (u, &(ctx_block, pou_idx)) in nodes.iter().enumerate() {
            for &site in &self.pous[pou_idx].call_sites {
                match site {
                    CallSite::Direct {
                        callee,
                        receiver_block,
                        span,
                    } => {
                        if let Some(&v) = node_id.get(&(receiver_block, callee)) {
                            static_edges[u].push(v);
                            edge_meta[u].push((callee, span));
                        }
                    }
                    CallSite::DirectSuper { callee, span } => {
                        if let Some(&v) = node_id.get(&(ctx_block, callee)) {
                            static_edges[u].push(v);
                            edge_meta[u].push((callee, span));
                        }
                    }
                    CallSite::ViaThis { family, span, .. } => {
                        if let Some(block) = ctx_block {
                            if let Some(callee) = self.resolve_family_on_block(block, family) {
                                if let Some(&v) = node_id.get(&(Some(block), callee)) {
                                    static_edges[u].push(v);
                                    edge_meta[u].push((callee, span));
                                }
                            }
                        }
                    }
                    CallSite::ViaInOut { .. } => {
                        // Intentionally excluded from static-only recursion check (R-17.6.1).
                    }
                }
            }
        }

        // Determine which (ctx_block, pou) nodes are actually callable (entry points and anything
        // reachable from them via static calls / SUPER / THIS).
        let mut active = vec![false; nodes.len()];
        let mut active_work = Vec::new();
        let mut mark_active = |u: usize| {
            if !active[u] {
                active[u] = true;
                active_work.push(u);
            }
        };
        for (u, &(ctx, _)) in nodes.iter().enumerate() {
            if ctx.is_none() {
                mark_active(u);
            }
        }
        for &fb in &self.fb_order {
            if let Some(&u) = node_id.get(&(Some(fb), fb)) {
                mark_active(u);
            }
            if let Some(members) = self.block_members.get(&fb) {
                for &entry in members.by_name.values() {
                    match entry {
                        MemberEntry::Method(m) if !m.is_abstract => {
                            if let Some(&u) = node_id.get(&(Some(fb), m.pou)) {
                                mark_active(u);
                            }
                        }
                        MemberEntry::Property(p) => {
                            if let Some(g) = p.get.filter(|g| !g.is_abstract) {
                                if let Some(&u) = node_id.get(&(Some(fb), g.pou)) {
                                    mark_active(u);
                                }
                            }
                            if let Some(s) = p.set.filter(|s| !s.is_abstract) {
                                if let Some(&u) = node_id.get(&(Some(fb), s.pou)) {
                                    mark_active(u);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        while let Some(u) = active_work.pop() {
            for &v in &static_edges[u] {
                if !active[v] {
                    active[v] = true;
                    active_work.push(v);
                }
            }
        }

        let static_sccs = graph::components(&static_edges);
        let mut reported_recursion: HashSet<(usize, Span)> = HashSet::new();
        let mut had_static_recursion = false;
        for u in 0..nodes.len() {
            if !active[u] {
                continue;
            }
            let (_, caller_pou) = nodes[u];
            for (&v, &(callee_pou, span)) in static_edges[u].iter().zip(&edge_meta[u]) {
                // The same POU for an instance of another block isn't the same: a device can call
                // one of its base. Such a way ends by itself, because there are fewer blocks left.
                let is_recursive = static_sccs.of[u] == static_sccs.of[v];
                if is_recursive {
                    had_static_recursion = true;
                    if reported_recursion.insert((caller_pou, span)) {
                        self.file = self.pous[caller_pou].file;
                        let callee_name = self.pous[callee_pou].name().text.clone();
                        let message = if callee_pou == caller_pou {
                            format!("'{callee_name}' calls itself")
                        } else {
                            let caller_name = &self.pous[caller_pou].name().text;
                            format!(
                                "'{callee_name}' calls '{caller_name}' again, directly or through others"
                            )
                        };
                        self.report(codes::RECURSION, span, message);
                        self.help("a loop can do this work: FOR or WHILE");
                    }
                }
            }
        }

        // --- 2. The same with the calls through a VAR_IN_OUT (R-17.5.3, R-17.6.2) ---
        // Each node knows which block THIS is, so a method of a base block only reaches the
        // versions of that block, and not those of every other one.
        let mut instantiated: Vec<usize> = self.instantiated_blocks().into_iter().collect();
        instantiated.sort_unstable();
        self.instances = instantiated.iter().map(|i| PouId(*i as u32)).collect();
        let mut edges: Vec<Vec<(usize, Span)>> = static_edges
            .iter()
            .zip(&edge_meta)
            .map(|(to, meta)| {
                to.iter()
                    .zip(meta)
                    .map(|(v, (_, span))| (*v, *span))
                    .collect()
            })
            .collect();
        for (u, &(_, pou)) in nodes.iter().enumerate() {
            // The same call again adds nothing.
            let mut seen = HashSet::new();
            for &site in &self.pous[pou].call_sites {
                let CallSite::ViaInOut {
                    target,
                    receiver_block,
                    span,
                    ..
                } = site
                else {
                    continue;
                };
                if !seen.insert((target, receiver_block)) {
                    continue;
                }
                let fits = |block: &&usize| self.is_subtype(**block, receiver_block);
                for &block in instantiated.iter().filter(fits) {
                    let callee = match target {
                        InOutTarget::Family(family) => self.resolve_family_on_block(block, family),
                        InOutTarget::Direct(callee) => Some(callee),
                    };
                    let node = callee.and_then(|callee| node_id.get(&(Some(block), callee)));
                    edges[u].extend(node.map(|v| (*v, span)));
                }
            }
        }
        let targets: Vec<Vec<usize>> = edges
            .iter()
            .map(|to| to.iter().map(|(v, _)| *v).collect())
            .collect();
        let components = graph::components(&targets);

        // What can come back, and how deep the rest goes (R-12.1.4).
        let mut comes_back: Vec<(PouId, Span)> = Vec::new();
        let mut depth = vec![1; nodes.len()];
        let mut too_deep = false;
        for &u in &components.order {
            let pou = nodes[u].1;
            for &(v, span) in &edges[u] {
                if components.of[u] == components.of[v] {
                    let is_in_out = !static_edges[u].contains(&v);
                    if active[u] && is_in_out && !comes_back.contains(&(PouId(pou as u32), span)) {
                        comes_back.push((PouId(pou as u32), span));
                    }
                    continue;
                }
                let below = depth[v] + 1;
                if below > MAX_CALLS && !std::mem::replace(&mut too_deep, true) {
                    self.file = self.pous[pou].file;
                    let message =
                        format!("this is a row of more than {MAX_CALLS} POUs that call each other");
                    self.report(codes::CALLS_TOO_DEEP, span, message);
                }
                depth[u] = depth[u].max(below);
            }
        }
        // A row without a call through a VAR_IN_OUT may not be longer either (R-17.6.2).
        if !had_static_recursion {
            let mut depth = vec![1; nodes.len()];
            for &u in &static_sccs.order {
                for (&v, &(_, span)) in static_edges[u].iter().zip(&edge_meta[u]) {
                    depth[u] = depth[u].max(depth[v] + 1);
                    if depth[u] > MAX_CALLS && !std::mem::replace(&mut too_deep, true) {
                        self.file = self.pous[nodes[u].1].file;
                        let message = format!(
                            "this is a row of more than {MAX_CALLS} POUs that call each other"
                        );
                        self.report(codes::CALLS_TOO_DEEP, span, message);
                    }
                }
            }
        }
        comes_back.sort_unstable();
        self.has_dynamic_recursion = !had_static_recursion && !comes_back.is_empty();
        self.comes_back = comes_back;

        // What each PROGRAM reaches.
        let is_program = |i: &usize| {
            self.pous[*i].source.is_top_level() && self.pous[*i].source.kind() == PouKind::Program
        };
        let mut reached = vec![Vec::new(); self.pous.len()];
        for program in (0..self.pous.len()).filter(is_program) {
            let mut seen = vec![false; nodes.len()];
            let mut open: Vec<usize> = node_id.get(&(None, program)).copied().into_iter().collect();
            let mut pous = vec![false; self.pous.len()];
            while let Some(u) = open.pop() {
                if !std::mem::replace(&mut seen[u], true) {
                    pous[nodes[u].1] = true;
                    open.extend(&targets[u]);
                }
            }
            let all = pous
                .iter()
                .enumerate()
                .filter(|(_, is_reached)| **is_reached);
            reached[program] = all.map(|(i, _)| PouId(i as u32)).collect();
        }
        self.reached = reached;

        // An instruction that calls a known function needs it to stand before. The others go
        // through a table: those with more than one version, and those that can come back.
        let mut between: Vec<Vec<usize>> = vec![Vec::new(); self.pous.len()];
        for (u, to) in targets.iter().enumerate() {
            between[nodes[u].1].extend(to.iter().map(|v| nodes[*v].1));
        }
        let rings = graph::components(&between).of;
        let known: Vec<Vec<usize>> = self
            .pous
            .iter()
            .enumerate()
            .map(|(pou, info)| {
                let callees = info.call_sites.iter().filter_map(|site| match *site {
                    CallSite::Direct { callee, .. } | CallSite::DirectSuper { callee, .. } => {
                        Some(callee)
                    }
                    CallSite::ViaThis { known, .. } => known,
                    CallSite::ViaInOut { known, .. } => {
                        known.filter(|callee| rings[pou] != rings[*callee])
                    }
                });
                callees.collect()
            })
            .collect();
        let order = graph::components(&known).order;
        let (last, first): (Vec<usize>, Vec<usize>) = order.iter().partition(|i| is_program(i));
        self.order = first
            .into_iter()
            .chain(last)
            .map(|i| PouId(i as u32))
            .collect();
    }
}

#[cfg(test)]
mod verify_findings {
    use crate::check::check;
    use crate::{SourceFile, Sources};

    fn check_src(src: &str) -> (crate::tree::Checked, Vec<crate::source::Problem>) {
        let files = [SourceFile {
            path: "src/test.st".to_string(),
            text: src.into(),
        }];
        let sources = Sources::new(&files);
        let parsed = sources.parse();
        for file in &parsed {
            assert!(file.problems.is_empty(), "{:?}", file.problems);
        }
        check(&sources, &parsed)
    }

    fn err_codes(src: &str) -> Vec<&'static str> {
        let (_, probs) = check_src(src);
        probs
            .into_iter()
            .filter(|p| crate::diag::severity(p.code) == crate::diag::Severity::Error)
            .map(|p| p.code)
            .collect()
    }

    #[test]
    fn finding_2_protected_override_and_private_on_derived() {
        // Base A and sibling C accessing overridden PROTECTED method & property on B,
        // plus A accessing its own PRIVATE method & property on B.
        let ok = "
            FUNCTION_BLOCK A
            VAR v : INT; END_VAR
            METHOD PROTECTED Prot : INT
                Prot := 1;
            END_METHOD
            PROPERTY PROTECTED Val : INT
                GET Val := v; END_GET
                SET v := Val; END_SET
            END_PROPERTY
            PROPERTY PUBLIC Mixed : INT
                GET Mixed := v; END_GET
                SET PROTECTED v := Mixed; END_SET
            END_PROPERTY
            METHOD PRIVATE Priv : INT
                Priv := 7;
            END_METHOD
            PROPERTY PRIVATE PrivProp : INT
                GET PrivProp := v; END_GET
                SET v := PrivProp; END_SET
            END_PROPERTY
            METHOD UseB : INT
            VAR_IN_OUT b : B; END_VAR
                b.Val := 10;
                b.Mixed := 11;
                b.PrivProp := 12;
                UseB := b.Prot() + b.Val + b.Priv() + b.PrivProp;
            END_METHOD
            END_FUNCTION_BLOCK

            FUNCTION_BLOCK B EXTENDS A
            METHOD OVERRIDE Prot : INT
                Prot := 2;
            END_METHOD
            PROPERTY OVERRIDE Val : INT
                GET Val := 20; END_GET
                SET END_SET
            END_PROPERTY
            PROPERTY OVERRIDE Mixed : INT
                GET Mixed := 21; END_GET
                SET END_SET
            END_PROPERTY
            END_FUNCTION_BLOCK

            FUNCTION_BLOCK C EXTENDS A
            METHOD UseSibling : INT
            VAR_IN_OUT b : B; END_VAR
                b.Val := 30;
                b.Mixed := 31;
                UseSibling := b.Prot() + b.Val;
            END_METHOD
            END_FUNCTION_BLOCK

            PROGRAM Main
            VAR a : A; b : B; c : C; r : INT; END_VAR
                r := a.UseB(b := b) + c.UseSibling(b := b) + b.Mixed;
            END_PROGRAM
        ";
        assert_eq!(err_codes(ok), Vec::<&str>::new());

        // Outside caller still rejected for PROTECTED and PRIVATE
        let bad = "
            FUNCTION_BLOCK A
            METHOD PROTECTED Prot : INT Prot := 1; END_METHOD
            PROPERTY PROTECTED Val : INT
                GET Val := 1; END_GET
                SET END_SET
            END_PROPERTY
            METHOD PRIVATE Priv : INT Priv := 2; END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK B EXTENDS A
            METHOD OVERRIDE Prot : INT Prot := 2; END_METHOD
            PROPERTY OVERRIDE Val : INT
                GET Val := 2; END_GET
                SET END_SET
            END_PROPERTY
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK C EXTENDS A
            METHOD BadPriv : INT
            VAR_IN_OUT b : B; END_VAR
                BadPriv := b.Priv();
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main
            VAR b : B; x : INT; END_VAR
                x := b.Prot();
                x := b.Val;
                b.Val := 3;
                x := b.Priv();
            END_PROGRAM
        ";
        assert_eq!(
            err_codes(bad),
            vec!["E0412", "E0412", "E0412", "E0412", "E0412"]
        );
    }

    #[test]
    fn finding_3_abstract_property_private_accessor() {
        let src = "
            FUNCTION_BLOCK ABSTRACT A
            PROPERTY ABSTRACT P1 : INT
                GET PRIVATE END_GET
            END_PROPERTY
            PROPERTY ABSTRACT P2 : INT
                SET PRIVATE END_SET
            END_PROPERTY
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM
        ";
        assert_eq!(err_codes(src), vec!["E0315", "E0315"]);
    }

    #[test]
    fn finding_4_override_equivalent_array_and_struct_starts() {
        let ok = "
            TYPE
                Speed : REAL := 1.5;
                Mode : (Auto := 10, Manual);
                Point : STRUCT
                    x : INT := 5;
                    y : INT;
                END_STRUCT;
            END_TYPE
            FUNCTION_BLOCK A
            METHOD M
            VAR_INPUT
                a : ARRAY[1..3] OF INT := [1, 1, 0];
                b : ARRAY[1..2] OF Speed;
                c : ARRAY[1..2] OF Mode;
                d : ARRAY[1..2] OF Point;
                e : ARRAY[1..1000] OF INT := [1000(0)];
            END_VAR
            END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK B EXTENDS A
            METHOD OVERRIDE M
            VAR_INPUT
                a : ARRAY[1..3] OF INT := [2(1)];
                b : ARRAY[1..2] OF REAL := [1.5, 1.5];
                c : ARRAY[1..2] OF Mode := [Mode#Auto, Mode#Auto];
                d : ARRAY[1..2] OF Point := [(x := 5), (x := 5, y := 0)];
                e : ARRAY[1..1000] OF INT;
            END_VAR
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main VAR b : B; END_VAR b.M(); END_PROGRAM
        ";
        assert_eq!(err_codes(ok), Vec::<&str>::new());

        let bad = "
            TYPE Mode : (Auto := 10, Manual); END_TYPE
            FUNCTION_BLOCK A
            METHOD M
            VAR_INPUT
                a : ARRAY[1..3] OF INT := [1, 1, 0];
                c : ARRAY[1..2] OF Mode;
            END_VAR
            END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK B EXTENDS A
            METHOD OVERRIDE M
            VAR_INPUT
                a : ARRAY[1..3] OF INT := [1, 2, 0];
                c : ARRAY[1..2] OF Mode := [Mode#Auto, Mode#Manual];
            END_VAR
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main VAR b : B; END_VAR b.M(); END_PROGRAM
        ";
        assert_eq!(err_codes(bad), vec!["E0316"]);
    }

    #[test]
    fn finding_5_ancestor_var_temp_does_not_shadow_property_or_global() {
        let ok = "
            VAR_GLOBAL g_tmp : INT := 42; END_VAR
            FUNCTION_BLOCK Base
            VAR_TEMP
                Tmp : INT;
                g_tmp : INT;
            END_VAR
                Tmp := 1;
                g_tmp := 2;
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK Derived EXTENDS Base
            PROPERTY Tmp : INT
                GET Tmp := 7; END_GET
            END_PROPERTY
            METHOD ReadBoth : INT
                ReadBoth := Tmp + g_tmp;
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main VAR d : Derived; x : INT; END_VAR x := d.ReadBoth(); END_PROGRAM
        ";
        assert_eq!(err_codes(ok), Vec::<&str>::new());

        // Still E0412 if Derived doesn't declare Tmp and there is no global Tmp.
        let bad = "
            FUNCTION_BLOCK Base
            VAR_TEMP OnlyBase : INT; END_VAR
                OnlyBase := 1;
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK Derived EXTENDS Base
            METHOD ReadBad : INT
                ReadBad := OnlyBase;
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main VAR d : Derived; x : INT; END_VAR x := d.ReadBad(); END_PROGRAM
        ";
        assert_eq!(err_codes(bad), vec!["E0412"]);
    }

    #[test]
    fn finding_6_static_cross_context_recursion() {
        let rec = "
            VAR_GLOBAL g_a : A; END_VAR
            FUNCTION_BLOCK A
            METHOD M1 THIS.M2(); END_METHOD
            METHOD M2 END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK B EXTENDS A
            METHOD OVERRIDE M2 g_a.M1(); END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main VAR b : B; END_VAR b.M1(); END_PROGRAM
        ";
        let (checked, probs) = check_src(rec);
        let errs: Vec<_> = probs
            .iter()
            .filter(|p| crate::diag::severity(p.code) == crate::diag::Severity::Error)
            .map(|p| p.code)
            .collect();
        // B.M1 (A.M1), B.M2 and then A.M1 of another instance, which runs A.M2: it ends.
        assert_eq!(errs, Vec::<&str>::new());
        assert!(!checked.has_dynamic_recursion);

        // Non-recursive when B overrides M1 without calling SUPER.M1().
        let non_rec = "
            VAR_GLOBAL g_a : A; END_VAR
            FUNCTION_BLOCK A
            METHOD M1 THIS.M2(); END_METHOD
            METHOD M2 END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK B EXTENDS A
            METHOD OVERRIDE M1 END_METHOD
            METHOD OVERRIDE M2 g_a.M1(); END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main VAR b : B; END_VAR b.M1(); b.M2(); END_PROGRAM
        ";
        let (checked2, probs2) = check_src(non_rec);
        let errs2: Vec<_> = probs2
            .iter()
            .filter(|p| crate::diag::severity(p.code) == crate::diag::Severity::Error)
            .map(|p| p.code)
            .collect();
        assert_eq!(errs2, Vec::<&str>::new());
        assert!(!checked2.has_dynamic_recursion);

        // The same when B overrides M1 and calls SUPER.M1().
        let rec_super = "
            VAR_GLOBAL g_a : A; END_VAR
            FUNCTION_BLOCK A
            METHOD M1 THIS.M2(); END_METHOD
            METHOD M2 END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK B EXTENDS A
            METHOD OVERRIDE M1 SUPER.M1(); END_METHOD
            METHOD OVERRIDE M2 g_a.M1(); END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main VAR b : B; END_VAR b.M1(); END_PROGRAM
        ";
        assert_eq!(err_codes(rec_super), Vec::<&str>::new());
    }

    #[test]
    fn finding_9_member_same_name_as_fb() {
        let src = "
            FUNCTION_BLOCK Motor
            METHOD Motor : INT Motor := 1; END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK Pump
            PROPERTY PUMP : INT GET PUMP := 1; END_GET END_PROPERTY
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM
        ";
        assert_eq!(err_codes(src), vec!["E0302", "E0302"]);
    }

    #[test]
    fn finding_10_constant_expressions_with_members_this_super() {
        let src = "
            FUNCTION_BLOCK Base
            VAR CONSTANT K : INT := 5; END_VAR
            VAR
                ok1 : INT := THIS.K;
                arr1 : ARRAY[1..P] OF INT;
                v1 : INT := P;
                v2 : INT := M;
                v3 : INT := THIS;
                v4 : INT := THIS.P;
                v5 : INT := THIS.M;
            END_VAR
            PROPERTY P : INT GET P := 3; END_GET END_PROPERTY
            METHOD M : INT M := 4; END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK Derived EXTENDS Base
            VAR
                ok2 : INT := THIS.K;
                arr2 : ARRAY[1..P] OF INT;
                v6 : INT := SUPER;
                v7 : INT := SUPER.P;
                v8 : INT := SUPER.M;
            END_VAR
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM
        ";
        assert_eq!(
            err_codes(src),
            vec![
                "E0403", "E0403", "E0403", "E0403", "E0403", "E0403", "E0403", "E0403", "E0403",
                "E0403"
            ]
        );
    }
}
