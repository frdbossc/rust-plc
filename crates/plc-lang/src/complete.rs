//! A second look at the result of the checker: when it found no error, everything of the source
//! must be in the checked program.
//!
//! [`reported`](super::reported) already makes sure that nothing is left out without an error.
//! This finds what that can't see, and it knows nothing of how the checker works: it counts.

use std::collections::{HashMap, HashSet};

use plc_vm::Block;

use super::ast::{self, AccessorKind, Modifier, Node, Part, PouKind, SectionKind, Stmt};
use super::source::{FileId, Span};
use super::tree::{
    Argument, Call, Checked, Expression, ExpressionKind, FamilyId, Place, Pou, PouId, PouRole,
    Statement, StatementKind, Step, Target, Variable,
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
    let mut pous = checked.pous.iter().enumerate();
    let mut private_families: HashSet<FamilyId> = HashSet::new();
    // Independently track AST names and EXTENDS/IMPLEMENTS so `complete.rs` verifies
    // `checked.pous[i].implements` and interface family coverage from source (Trap 11).
    let mut pou_index_by_name: HashMap<String, usize> = HashMap::new();
    let mut ast_iface_extends: HashMap<usize, Vec<String>> = HashMap::new();
    let mut ast_fb_extends: HashMap<usize, String> = HashMap::new();
    let mut ast_fb_implements: HashMap<usize, Vec<String>> = HashMap::new();
    let mut top_locations: Vec<(usize, FileId, Span, String)> = Vec::new();
    for (file, part) in parts {
        match part {
            Part::Section(section) => globals += names(section),
            Part::Types(_) => {}
            Part::Interface(iface) => {
                let Some((iface_idx, made)) = pous.next() else {
                    return Some((file, iface.name.span, "an INTERFACE is missing".to_string()));
                };
                if made.role != PouRole::TopLevel
                    || made.kind != PouKind::Interface
                    || made.block.is_some()
                {
                    return Some((
                        file,
                        iface.name.span,
                        format!("INTERFACE '{}' has the wrong role or kind", iface.name.text),
                    ));
                }
                pou_index_by_name.insert(iface.name.text.to_ascii_uppercase(), iface_idx);
                ast_iface_extends.insert(
                    iface_idx,
                    iface
                        .extends
                        .iter()
                        .map(|n| n.text.to_ascii_uppercase())
                        .collect(),
                );
                top_locations.push((
                    iface_idx,
                    file,
                    iface.name.span,
                    iface.name.text.to_string(),
                ));
                for method in &iface.methods {
                    let Some((_, made_m)) = pous.next() else {
                        return Some((
                            file,
                            method.name.span,
                            format!(
                                "METHOD '{}' of INTERFACE '{}' is missing",
                                method.name.text, iface.name.text
                            ),
                        ));
                    };
                    let PouRole::Method { owner, .. } = made_m.role else {
                        return Some((
                            file,
                            method.name.span,
                            format!("METHOD '{}' has the wrong role", method.name.text),
                        ));
                    };
                    if owner != PouId(iface_idx as u32) || !made_m.is_abstract {
                        return Some((
                            file,
                            method.name.span,
                            format!(
                                "METHOD '{}' of INTERFACE '{}' is malformed",
                                method.name.text, iface.name.text
                            ),
                        ));
                    }
                    if let Some(err) = check_pou(
                        file,
                        method.name.span,
                        &method.name.text,
                        in_method(method),
                        made_m,
                        checked,
                    ) {
                        return Some(err);
                    }
                }
                for prop in &iface.properties {
                    for acc in &prop.accessors {
                        let Some((_, made_a)) = pous.next() else {
                            return Some((
                                file,
                                acc.keyword,
                                format!(
                                    "{} of PROPERTY '{}' is missing",
                                    acc.kind.text(),
                                    prop.name.text
                                ),
                            ));
                        };
                        let owner = match (acc.kind, made_a.role) {
                            (AccessorKind::Get, PouRole::PropertyGet { owner, .. })
                            | (AccessorKind::Set, PouRole::PropertySet { owner, .. }) => owner,
                            _ => {
                                return Some((
                                    file,
                                    acc.keyword,
                                    format!(
                                        "{} of PROPERTY '{}' has the wrong role",
                                        acc.kind.text(),
                                        prop.name.text
                                    ),
                                ));
                            }
                        };
                        if owner != PouId(iface_idx as u32) || !made_a.is_abstract {
                            return Some((
                                file,
                                acc.keyword,
                                format!(
                                    "{} of PROPERTY '{}' of INTERFACE '{}' is malformed",
                                    acc.kind.text(),
                                    prop.name.text,
                                    iface.name.text
                                ),
                            ));
                        }
                        if let Some(err) = check_pou(
                            file,
                            acc.keyword,
                            &prop.name.text,
                            in_accessor(acc),
                            made_a,
                            checked,
                        ) {
                            return Some(err);
                        }
                    }
                }
            }
            Part::Pou(pou) => {
                let source = in_source(pou);
                let Some((pou_idx, made)) = pous.next() else {
                    return Some((file, pou.name.span, "a POU is missing".to_string()));
                };
                if made.role != PouRole::TopLevel {
                    return Some((
                        file,
                        pou.name.span,
                        format!("POU '{}' has the wrong role", pou.name.text),
                    ));
                }
                if pou.kind == PouKind::FunctionBlock {
                    pou_index_by_name.insert(pou.name.text.to_ascii_uppercase(), pou_idx);
                    if let Some(ext) = &pou.extends {
                        ast_fb_extends.insert(pou_idx, ext.text.to_ascii_uppercase());
                    }
                    ast_fb_implements.insert(
                        pou_idx,
                        pou.implements
                            .iter()
                            .map(|n| n.text.to_ascii_uppercase())
                            .collect(),
                    );
                    top_locations.push((pou_idx, file, pou.name.span, pou.name.text.to_string()));
                }
                if pou.extends.is_some() != made.extends.is_some() {
                    return Some((
                        file,
                        pou.name.span,
                        format!("EXTENDS of '{}' is missing or unexpected", pou.name.text),
                    ));
                }
                let has = |word| pou.modifiers.iter().any(|m| m.value == word);
                let words = (has(Modifier::Abstract), has(Modifier::Final));
                if words != (made.is_abstract, made.is_final) {
                    let what = format!("ABSTRACT or FINAL of '{}' is missing", pou.name.text);
                    return Some((file, pou.name.span, what));
                }
                if let Some(err) =
                    check_pou(file, pou.name.span, &pou.name.text, source, made, checked)
                {
                    return Some(err);
                }
                for method in &pou.methods {
                    let Some((_, made_m)) = pous.next() else {
                        return Some((
                            file,
                            method.name.span,
                            format!("METHOD '{}' is missing", method.name.text),
                        ));
                    };
                    let PouRole::Method { family, .. } = made_m.role else {
                        return Some((
                            file,
                            method.name.span,
                            format!("METHOD '{}' has the wrong role", method.name.text),
                        ));
                    };
                    if method
                        .modifiers
                        .iter()
                        .any(|m| m.value == Modifier::Private)
                    {
                        private_families.insert(family);
                    }
                    if let Some(what) = lost_words(&method.modifiers, made_m, family, checked) {
                        let what = format!("{what} of METHOD '{}' is missing", method.name.text);
                        return Some((file, method.name.span, what));
                    }
                    if let Some(err) = check_pou(
                        file,
                        method.name.span,
                        &method.name.text,
                        in_method(method),
                        made_m,
                        checked,
                    ) {
                        return Some(err);
                    }
                }
                for prop in &pou.properties {
                    let prop_private = prop.modifiers.iter().any(|m| m.value == Modifier::Private);
                    for acc in &prop.accessors {
                        let Some((_, made_a)) = pous.next() else {
                            return Some((
                                file,
                                acc.keyword,
                                format!(
                                    "{} of PROPERTY '{}' is missing",
                                    acc.kind.text(),
                                    prop.name.text
                                ),
                            ));
                        };
                        let family = match (acc.kind, made_a.role) {
                            (AccessorKind::Get, PouRole::PropertyGet { family, .. })
                            | (AccessorKind::Set, PouRole::PropertySet { family, .. }) => family,
                            _ => {
                                return Some((
                                    file,
                                    acc.keyword,
                                    format!(
                                        "{} of PROPERTY '{}' has the wrong role",
                                        acc.kind.text(),
                                        prop.name.text
                                    ),
                                ));
                            }
                        };
                        if prop_private
                            || acc.modifiers.iter().any(|m| m.value == Modifier::Private)
                        {
                            private_families.insert(family);
                        }
                        // An accessor that the base block doesn't have is new also with OVERRIDE.
                        let words = prop.modifiers.iter();
                        let words: Vec<_> = words
                            .filter(|m| m.value != Modifier::Override)
                            .cloned()
                            .collect();
                        if let Some(what) = lost_words(&words, made_a, family, checked) {
                            let what =
                                format!("{what} of PROPERTY '{}' is missing", prop.name.text);
                            return Some((file, acc.keyword, what));
                        }
                        if let Some(err) = check_pou(
                            file,
                            acc.keyword,
                            &prop.name.text,
                            in_accessor(acc),
                            made_a,
                            checked,
                        ) {
                            return Some(err);
                        }
                    }
                }
            }
        }
    }
    if let Some((_, extra)) = pous.next() {
        return Some((
            extra.file,
            extra.span,
            format!("unexpected extra POU '{}'", extra.name),
        ));
    }
    // Independently compute transitive `implements` from the AST (Trap 11).
    let mut source_implements: HashMap<usize, HashSet<usize>> = HashMap::new();
    for &(idx, file, span, ref name) in &top_locations {
        let mut expected: HashSet<usize> = HashSet::new();
        let mut queue: Vec<usize> = Vec::new();
        if checked.pous[idx].kind == PouKind::Interface {
            if let Some(bases) = ast_iface_extends.get(&idx) {
                for b in bases {
                    if let Some(&b_idx) = pou_index_by_name.get(b) {
                        if expected.insert(b_idx) {
                            queue.push(b_idx);
                        }
                    }
                }
            }
        } else {
            let mut cur = Some(idx);
            let mut seen_blocks: HashSet<usize> = HashSet::new();
            while let Some(b) = cur {
                if !seen_blocks.insert(b) {
                    break;
                }
                if let Some(ifaces) = ast_fb_implements.get(&b) {
                    for iface_name in ifaces {
                        if let Some(&i_idx) = pou_index_by_name.get(iface_name) {
                            if expected.insert(i_idx) {
                                queue.push(i_idx);
                            }
                        }
                    }
                }
                cur = ast_fb_extends
                    .get(&b)
                    .and_then(|parent| pou_index_by_name.get(parent).copied());
            }
        }
        while let Some(iface) = queue.pop() {
            if let Some(bases) = ast_iface_extends.get(&iface) {
                for b in bases {
                    if let Some(&b_idx) = pou_index_by_name.get(b) {
                        if expected.insert(b_idx) {
                            queue.push(b_idx);
                        }
                    }
                }
            }
        }
        let actual: HashSet<usize> = checked.pous[idx]
            .implements
            .iter()
            .map(|id| id.0 as usize)
            .collect();
        if actual != expected {
            return Some((
                file,
                span,
                format!("IMPLEMENTS of '{name}' does not match source"),
            ));
        }
        source_implements.insert(idx, expected);
    }
    let all = checked.pous.iter().enumerate();
    let concrete: Vec<(usize, &Pou)> = all
        .filter(|(_, pou)| pou.role == PouRole::TopLevel && pou.block.is_some() && !pou.is_abstract)
        .collect();
    for (fam_idx, family) in checked.families.iter().enumerate() {
        let fam_id = FamilyId(fam_idx as u32);
        let root = family.root.0 as usize;
        if root >= checked.pous.len() {
            return Some((
                FileId(0),
                Span::default(),
                format!("family '{}' has an invalid root", family.name),
            ));
        }
        let mut covered: HashSet<PouId> = HashSet::new();
        for &(block, callable) in &family.versions {
            let (b, c) = (block.0 as usize, callable.0 as usize);
            if b >= checked.pous.len()
                || c >= checked.pous.len()
                || checked.pous[b].is_abstract
                || checked.pous[c].is_abstract
            {
                return Some((
                    checked.pous[root].file,
                    checked.pous[root].span,
                    format!(
                        "family '{}' has an invalid or abstract version",
                        family.name
                    ),
                ));
            }
            covered.insert(block);
        }
        // Every concrete block that is, extends, or implements `family.root` must have a function
        // in the family (for a PRIVATE family, only `root` itself when concrete).
        let is_private = private_families.contains(&fam_id);
        let is_interface = checked.pous[root].kind == PouKind::Interface;
        for &(idx, pou) in &concrete {
            let fits = if is_interface {
                source_implements
                    .get(&idx)
                    .is_some_and(|set| set.contains(&root))
            } else if is_private {
                idx == root
            } else {
                block_extends(checked, idx, root)
            };
            if fits && !covered.contains(&PouId(idx as u32)) {
                return Some((
                    pou.file,
                    pou.span,
                    format!(
                        "concrete block '{}' has no function in family '{}'",
                        pou.name, family.name
                    ),
                ));
            }
        }
    }
    let first = checked.globals.first().map(|v| (v.file, v.span));
    let (file, span) = first.unwrap_or_default();
    let unknown = checked.globals.iter().any(|v| is_incomplete(v, checked));
    (checked.globals.len() != globals || unknown)
        .then(|| (file, span, "a global variable is missing".to_string()))
}

/// A word of the source that isn't in the checked member.
fn lost_words(
    words: &[Node<Modifier>],
    made: &Pou,
    family: FamilyId,
    checked: &Checked,
) -> Option<&'static str> {
    let has = |word| words.iter().any(|m| m.value == word);
    let (PouRole::Method { owner, .. }
    | PouRole::PropertyGet { owner, .. }
    | PouRole::PropertySet { owner, .. }) = made.role
    else {
        return Some("the block");
    };
    // What replaces another one belongs to the family of a block behind EXTENDS.
    let Some(all) = checked.families.get(family.0 as usize) else {
        return Some("the family");
    };
    let is_own = all.root == owner;
    if has(Modifier::Override) && is_own {
        return Some("OVERRIDE");
    }
    if has(Modifier::Abstract) != made.is_abstract {
        return Some("ABSTRACT");
    }
    (has(Modifier::Final) != made.is_final).then_some("FINAL")
}

fn block_extends(checked: &Checked, mut derived: usize, base: usize) -> bool {
    let mut steps = 0;
    loop {
        if derived == base {
            return true;
        }
        steps += 1;
        if steps > checked.pous.len() {
            return false;
        }
        match checked.pous[derived].extends {
            Some(parent) => derived = parent.0 as usize,
            None => return false,
        }
    }
}

fn check_pou(
    file: FileId,
    span: Span,
    name: &str,
    source: Count,
    made: &Pou,
    checked: &Checked,
) -> Option<Missing> {
    if made.variables.len() < made.inherited_vars {
        return Some((
            file,
            span,
            format!("'{name}' has fewer variables than inherited_vars"),
        ));
    }
    let mut seen = Seen::default();
    seen.statements(&made.body, checked.families.len());
    seen.count.variables = made.variables.len() - made.inherited_vars;
    let is_unknown = |v: &Variable| is_incomplete(v, checked);
    seen.unknown |= made.variables.iter().any(is_unknown);
    if seen.count != source || seen.unknown {
        let what = format!(
            "a part of '{name}' is missing ({source:?}, {:?}, unknown: {})",
            seen.count, seen.unknown
        );
        return Some((file, span, what));
    }
    None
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

fn in_method(method: &ast::Method) -> Count {
    let sections: usize = method.sections.iter().map(names).sum();
    let mut count = Count {
        variables: sections + usize::from(method.result.is_some()),
        ..Count::default()
    };
    count_statements(&method.body, &mut count);
    count
}

fn in_accessor(accessor: &ast::Accessor) -> Count {
    let sections: usize = accessor.sections.iter().map(names).sum();
    let mut count = Count {
        // GET has implicit Result variable 0; SET has implicit Input variable 0.
        variables: sections + 1,
        ..Count::default()
    };
    count_statements(&accessor.body, &mut count);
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
    fn statements(&mut self, statements: &[Statement], family_count: usize) {
        for statement in statements {
            self.count.statements += 1;
            match &statement.kind {
                StatementKind::Assign { to, value } => {
                    self.place(to, family_count);
                    self.expression(value, family_count);
                }
                StatementKind::Call(call) => self.call(call, family_count),
                StatementKind::Evaluate(value) => self.expression(value, family_count),
                StatementKind::If {
                    branches,
                    otherwise,
                } => {
                    for (condition, body) in branches {
                        self.expression(condition, family_count);
                        self.statements(body, family_count);
                    }
                    self.statements(otherwise, family_count);
                }
                StatementKind::Case {
                    selector,
                    branches,
                    otherwise,
                } => {
                    self.expression(selector, family_count);
                    for branch in branches {
                        self.count.labels += branch.ranges.len();
                        self.statements(&branch.body, family_count);
                    }
                    self.statements(otherwise, family_count);
                }
                StatementKind::For {
                    from, to, by, body, ..
                } => {
                    [from, to, by]
                        .into_iter()
                        .for_each(|e| self.expression(e, family_count));
                    self.statements(body, family_count);
                }
                StatementKind::While { condition, body } => {
                    self.expression(condition, family_count);
                    self.statements(body, family_count);
                }
                StatementKind::Repeat { body, until } => {
                    self.statements(body, family_count);
                    self.expression(until, family_count);
                }
                StatementKind::Exit | StatementKind::Continue | StatementKind::Return => {}
            }
        }
    }

    fn ty(&mut self, ty: TypeId) {
        self.unknown |= ty.is_unknown();
    }

    fn place(&mut self, place: &Place, family_count: usize) {
        self.ty(place.ty);
        for step in &place.steps {
            if let Step::Index(indexes) = step {
                indexes
                    .iter()
                    .for_each(|index| self.expression(index, family_count));
            }
        }
    }

    fn call(&mut self, call: &Call, family_count: usize) {
        match &call.target {
            Target::Function(_) | Target::SuperBody(_) => {}
            Target::Block(_, place) | Target::Standard(_, place) => {
                self.place(place, family_count);
            }
            Target::VirtualBlock { family, place, .. } | Target::Method { family, place, .. } => {
                self.unknown |= (family.0 as usize) >= family_count;
                self.place(place, family_count);
            }
        }
        for argument in &call.arguments {
            match argument {
                Argument::Input { value, .. } => self.expression(value, family_count),
                Argument::InOut { place, .. } => self.place(place, family_count),
            }
        }
        for output in &call.outputs {
            self.ty(output.ty);
            self.place(&output.to, family_count);
        }
    }

    fn expression(&mut self, e: &Expression, family_count: usize) {
        self.ty(e.ty);
        match &e.kind {
            ExpressionKind::Const(_) => {}
            ExpressionKind::Load(place) | ExpressionKind::Link(place) => {
                self.place(place, family_count)
            }
            ExpressionKind::Negate(inner)
            | ExpressionKind::Not(inner)
            | ExpressionKind::Convert(inner)
            | ExpressionKind::ConvertTo(inner)
            | ExpressionKind::Cast(inner) => self.expression(inner, family_count),
            ExpressionKind::Chain { first, rest } => {
                self.expression(first, family_count);
                for link in rest {
                    self.ty(link.ty);
                    self.expression(&link.right, family_count);
                }
            }
            ExpressionKind::Call(call) => self.call(call, family_count),
            ExpressionKind::Standard { arguments, .. } => {
                arguments
                    .iter()
                    .for_each(|a| self.expression(a, family_count));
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

    /// The same for methods, properties and what stands in front of them.
    #[test]
    fn what_the_checker_loses_of_a_block_is_found() {
        let text = "
            FUNCTION_BLOCK ABSTRACT A METHOD ABSTRACT M END_METHOD
            PROPERTY R : INT GET R := 1; END_GET SET END_SET END_PROPERTY END_FUNCTION_BLOCK
            FUNCTION_BLOCK FINAL B EXTENDS A METHOD FINAL OVERRIDE M VAR n : INT; END_VAR n := 1; END_METHOD END_FUNCTION_BLOCK
            PROGRAM P VAR b : B; END_VAR b.M(); b.R := 2; END_PROGRAM";
        let files = [SourceFile {
            path: "src/a.st".to_string(),
            text: text.into(),
        }];
        let sources = Sources::new(&files);
        let parsed = sources.parse();
        let after = |change: fn(&mut Checked)| {
            let mut checked = analyze(&files).checked;
            change(&mut checked);
            missing(&parsed, &checked).map(|(_, _, what)| what)
        };
        assert_eq!(after(|_| {}), None);
        // A, A.M, R.GET, R.SET, B, B.M, P
        let lost: [fn(&mut Checked); 14] = [
            |c| c.pous[0].is_abstract = false,
            |c| c.pous[1].is_abstract = false,
            |c| drop(c.pous.remove(3)),
            |c| c.pous[2].body.clear(),
            |c| c.pous[4].extends = None,
            |c| c.pous[4].is_final = false,
            |c| c.pous[5].is_final = false,
            |c| c.pous[5].body.clear(),
            |c| drop(c.pous[5].variables.pop()),
            |c| c.pous[5].role = PouRole::TopLevel,
            |c| drop(c.pous[6].body.pop()),
            |c| drop(c.families.pop()),
            // B.M as a method of its own.
            |c| c.families.iter_mut().for_each(|f| f.root = PouId(4)),
            |c| c.families.iter_mut().for_each(|f| f.versions.clear()),
        ];
        for (i, change) in lost.into_iter().enumerate() {
            assert!(after(change).is_some(), "{i}");
        }
    }
}
