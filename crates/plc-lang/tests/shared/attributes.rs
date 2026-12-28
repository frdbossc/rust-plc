//! Compares each declaration of the source with its variable in the checked program: name, kind,
//! RETAIN, address, type and whether it has a start value.

use plc_lang::ast::{Part, Section, SectionKind, TypeExpr};
use plc_lang::tree::{Class, Variable};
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
                Part::Types(_) => None,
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
            let has_start = declaration.start.is_none() || variable.start != Start::Default;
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
