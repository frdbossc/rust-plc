//! Compares each declaration of the source with its variable in the checked program: name, kind,
//! RETAIN, address, type, whether it has a start value, and the properties of an `ALARM`.

use plc_lang::ast::{self, Declaration, Expr, Part, Section, SectionKind, TypeExpr};
use plc_lang::literal::{Literal, Value};
use plc_lang::tree::{Alarm, Class, Variable};
use plc_lang::types::{Start, TypeTable};
use plc_lang::{analyze, SourceFile, Sources};

/// The first difference. Only for a program without errors.
pub fn difference(files: &[SourceFile]) -> Option<String> {
    let checked = analyze(files).checked;
    let mut globals = checked.globals.iter();
    let mut pous = checked.pous.iter();
    for file in Sources::new(files).parse() {
        for part in &file.parts {
            let different = match part {
                Part::Types(_) | Part::Interface(_) => None,
                Part::Section(section) => in_section(section, &mut globals, &checked.types),
                Part::Pou(pou) => {
                    let mut variables = pous.next()?.variables.iter();
                    // The result stands first.
                    let has_result = pou.result.is_none()
                        || variables.next().is_some_and(|v| v.class == Class::Result);
                    let sections = pou.sections.iter();
                    let mut all =
                        sections.map(|section| in_section(section, &mut variables, &checked.types));
                    let different = all.find_map(|different| different);
                    different.or((!has_result).then(|| format!("{}: no result", pou.name.text)))
                }
            };
            if different.is_some() {
                return different;
            }
        }
    }
    globals.next().map(|v| format!("{} is too much", v.name))
}

fn in_section<'v>(
    section: &Section,
    variables: &mut impl Iterator<Item = &'v Variable>,
    types: &TypeTable,
) -> Option<String> {
    let class = match section.kind {
        SectionKind::External => return None,
        _ if section.constant.is_some() => Class::Constant,
        SectionKind::Var | SectionKind::Global => Class::Var,
        SectionKind::Input => Class::Input,
        SectionKind::Output => Class::Output,
        SectionKind::InOut => Class::InOut,
        SectionKind::Temp => Class::Temp,
    };
    for declaration in &section.declarations {
        let address = declaration.at.as_ref();
        let address = address.map(|at| at.value.expect("a right address"));
        for name in &declaration.names {
            let Some(variable) = variables.next() else {
                return Some(format!("{} is missing", name.text));
            };
            let ty = types.name(variable.ty);
            let is_type = match &declaration.ty.value {
                TypeExpr::Elementary(elementary) => ty == elementary.name(),
                TypeExpr::Array { .. } => ty.starts_with("ARRAY["),
                TypeExpr::Text(_) => ty.starts_with("STRING["),
                TypeExpr::Name(_) => true,
                TypeExpr::Bad(_) => false,
            };
            let has_start = match &variable.alarm {
                Some(alarm) => is_alarm(alarm, declaration),
                None => declaration.start.is_none() || variable.start != Start::Default,
            };
            let is_right = variable.name == *name.text
                && variable.class == class
                && variable.retain == section.retain.is_some()
                && variable.at == address
                && is_type
                && has_start;
            if !is_right {
                return Some(format!("{}: {variable:?}, {ty}", name.text));
            }
        }
    }
    None
}

/// Whether the properties are those of the declaration. What isn't a literal is only looked for.
fn is_alarm(alarm: &Alarm, declaration: &Declaration) -> bool {
    let Some(ast::Start::Members(members)) = declaration.start.as_ref().map(|s| &s.value) else {
        return false;
    };
    let property = |name: &str| {
        let mut members = members.iter();
        let found = members.find(|(member, _)| member.text.eq_ignore_ascii_case(name));
        found.map(|(_, value)| &value.value)
    };
    let is_text = match property("Text") {
        Some(ast::Start::Value(Expr::Literal(Literal::Text(text)))) => {
            alarm.text.chars().eq(text.iter().map(|b| char::from(*b)))
        }
        other => other.is_some() && !alarm.text.is_empty(),
    };
    let is_class = match property("Class") {
        Some(ast::Start::Value(Expr::EnumValue(_, name))) => {
            name.text.eq_ignore_ascii_case(alarm.class.name())
        }
        None => alarm.class.name() == "Error",
        Some(_) => true,
    };
    let needs_ack = match property("NeedsAck") {
        Some(ast::Start::Value(Expr::Literal(Literal::Typed(_, Value::Bool(value))))) => *value,
        None => alarm.class.name() == "Error",
        Some(_) => alarm.needs_ack,
    };
    is_text && is_class && needs_ack == alarm.needs_ack
}
