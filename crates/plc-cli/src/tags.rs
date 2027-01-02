//! Warnings about `tags.toml`. What is wrong without the program is an error, and
//! `plc-project` reports it.

use std::collections::BTreeMap;
use std::fs;

use plc_lang::names::similar;
use plc_project::{Address, Project, Tag};
use plc_vm::{Kind, Symbol, Symbols, TypeDef};
use serde::Deserialize;
use toml::Spanned;

use crate::diagnostic::{Diagnostic, Severity, SHARED_ADDRESS, WRONG_TAG};

pub fn check(project: &Project, symbols: &Symbols) -> Vec<Diagnostic> {
    let lines = lines(project);
    let mut first: BTreeMap<Address, &str> = BTreeMap::new();
    let mut warnings = Vec::new();
    for (index, tag) in project.tags.iter().enumerate() {
        let (code, (message, help)) = match tag.address.parse::<Address>() {
            Ok(address) => match first.get(&address) {
                Some(other) => {
                    let name = &tag.name;
                    let text = format!("tags \"{other}\" and \"{name}\" both use {address}");
                    (SHARED_ADDRESS, (text, None))
                }
                None => {
                    first.insert(address, &tag.name);
                    continue;
                }
            },
            // No address: `Project::load` refused every other bad text.
            Err(_) => match wrong_variable(tag, symbols) {
                Some(problem) => (WRONG_TAG, problem),
                None => continue,
            },
        };
        warnings.push(Diagnostic {
            severity: Severity::Warning,
            file: "tags.toml".to_string(),
            line: lines.get(index).copied(),
            column: None,
            code,
            message,
            help,
        });
    }
    warnings
}

/// The line of the name of each tag. `plc-project` has read the file already, but doesn't tell.
fn lines(project: &Project) -> Vec<usize> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        tags: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        name: Spanned<String>,
    }
    let text = fs::read_to_string(project.root.join("tags.toml")).unwrap_or_default();
    let Ok(file) = toml::from_str::<File>(&text) else {
        return Vec::new();
    };
    let (mut line, mut at) = (1, 0);
    let line_of = |entry: Entry| {
        let start = entry.name.span().start;
        line += text[at..start].matches('\n').count();
        at = start;
        line
    };
    file.tags.into_iter().map(line_of).collect()
}

/// What is wrong with a tag that shows a variable, and what may help.
fn wrong_variable(tag: &Tag, symbols: &Symbols) -> Option<(String, Option<String>)> {
    let Tag {
        name, data_type, ..
    } = tag;
    let found = symbols.find(name);
    let Some((leaf, ty)) = found.and_then(|leaf| Some((leaf, symbols.get(leaf.ty)?))) else {
        let text = format!("tag \"{name}\" has no address, and there is no variable {name}");
        let help = nearest(symbols, name).map(|near| format!("did you mean {near}?"));
        return Some((text, help));
    };
    let holds = match ty {
        TypeDef::Elementary(elementary) => elementary.name(),
        TypeDef::Text { .. } | TypeDef::Enumeration { .. } => "STRING",
        TypeDef::Reference { .. } | TypeDef::Interface { .. } => {
            let ty = symbols.type_name(leaf.ty);
            let text = format!("tag \"{name}\" shows a variable of type {ty}");
            let help = "a tag can't show what something points to; show the variable itself";
            return Some((text, Some(help.to_string())));
        }
        TypeDef::Structure { .. } | TypeDef::Array { .. } => {
            let ty = symbols.type_name(leaf.ty);
            let text = format!("tag \"{name}\" shows a variable of type {ty}");
            return Some((text, Some("only its parts have a value".to_string())));
        }
    };
    (holds != data_type).then(|| {
        let text = format!("tag \"{name}\" is {data_type}, but the variable is {holds}");
        (text, Some(format!("write type = \"{holds}\"")))
    })
}

/// The variable that somebody may have meant with a path that doesn't exist.
fn nearest(symbols: &Symbols, path: &str) -> Option<String> {
    symbols
        .meant(path)
        .or_else(|| repaired(symbols, path))
        .or_else(|| {
            symbols.roots.iter().find_map(|root| {
                let is_program = matches!(
                    symbols.get(root.ty),
                    Some(TypeDef::Structure {
                        kind: Kind::Program,
                        ..
                    })
                );
                is_program
                    .then(|| repaired(symbols, &format!("{}.{path}", root.name)))
                    .flatten()
            })
        })
}

/// The path with its first wrong name replaced by one that looks like it.
fn repaired(symbols: &Symbols, path: &str) -> Option<String> {
    let mut ends = path.match_indices(['.', '[']).map(|(at, _)| at);
    let exists = |at: &usize| symbols.find(&path[..*at]).is_some();
    let (start, members): (&str, &[Symbol]) = match ends.rfind(exists) {
        None => ("", &symbols.roots),
        Some(at) => match symbols.get(symbols.find(&path[..at])?.ty)? {
            TypeDef::Structure { members, .. } => (path.get(..=at)?, members),
            _ => return None,
        },
    };
    let rest = &path[start.len()..];
    let (wrong, after) = rest.split_at(rest.find(['.', '[']).unwrap_or(rest.len()));
    let shown = members.iter().filter(|member| !member.flags.hidden);
    let name = similar(wrong, shown.map(|member| member.name.as_str()))?;
    let all = format!("{start}{name}{after}");
    Some(match symbols.find(&all) {
        Some(_) => all,
        None => format!("{start}{name}"),
    })
}

#[cfg(test)]
mod tests {
    use plc_lang::{compile_tasks, Limits, SourceFile, TaskSpec};

    use super::nearest;

    #[test]
    fn nearest_searches_every_program_root() {
        let source = "
TYPE Motor : STRUCT Speed : REAL; END_STRUCT; END_TYPE
PROGRAM Press
VAR
    Force : INT;
    Drive : Motor;
END_VAR
    Force := 1;
END_PROGRAM
PROGRAM Quality
VAR
    Samples : INT;
END_VAR
    Samples := 2;
END_PROGRAM
";
        let files = [SourceFile {
            path: "src/main.st".to_string(),
            text: source.as_bytes().to_vec(),
        }];
        let tasks = [
            TaskSpec {
                name: "press".to_string(),
                every_scans: 1,
                programs: vec!["Press".to_string()],
            },
            TaskSpec {
                name: "quality".to_string(),
                every_scans: 20,
                programs: vec!["Quality".to_string()],
            },
        ];
        let output = compile_tasks(&files, &Limits::default(), &tasks);
        let artifact = output.artifact.expect("compiles");
        let symbols = &artifact.symbols;

        assert_eq!(nearest(symbols, "Force").as_deref(), Some("Press.Force"));
        assert_eq!(
            nearest(symbols, "Samples").as_deref(),
            Some("Quality.Samples")
        );
        assert_eq!(nearest(symbols, "Forc").as_deref(), Some("Press.Force"));
        assert_eq!(
            nearest(symbols, "Driv.Speed").as_deref(),
            Some("Press.Drive.Speed")
        );
        assert_eq!(
            nearest(symbols, "Sampls").as_deref(),
            Some("Quality.Samples")
        );
    }
}
