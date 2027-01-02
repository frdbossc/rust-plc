//! Checks symbols that come from a file: a `.plcb` file or the file with retained variables.
//!
//! What passes can be walked without surprises: every type only has types before it, is at most
//! [`MAX_TYPE_DEPTH`] deep and has a size of 1 byte or more, and no two variables share a byte.
//! So there are never more values than bytes of memory.

use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use super::memory::{
    Area, DATA_START, INPUTS_START, INPUT_BYTES, MAX_DIMENSIONS, MAX_LINKS, MAX_MEMORY,
    MAX_PROGRAMS, MAX_TABLE, MAX_TEXT, MAX_TYPE_DEPTH, OUTPUTS_START, OUTPUT_BYTES,
};
use super::symbols::is_name;
use super::{Block, Elementary, Kind, Numbered, Place, Symbol, Symbols, TypeDef, TypeId};

/// What is wrong, and with which variable or type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolError {
    /// Empty for a type without a name.
    pub name: String,
    pub reason: &'static str,
}

impl fmt::Display for SymbolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The name can be anything, so it is written with escapes.
        write!(f, "{:?}: {}", self.name, self.reason)
    }
}

impl core::error::Error for SymbolError {}

impl SymbolError {
    /// Without a name.
    pub(super) fn of(reason: &'static str) -> Self {
        Self {
            name: String::new(),
            reason,
        }
    }
}

/// What is known about a type after its check.
#[derive(Copy, Clone)]
struct Checked {
    /// 1 to [`MAX_MEMORY`], or 0 for the PROGRAM.
    size: u32,
    /// How many structures and arrays are inside each other.
    depth: usize,
    /// Whether this type is or contains a reference or interface.
    has_link: bool,
}

type Check<T> = Result<T, &'static str>;

fn ensure(holds: bool, reason: &'static str) -> Check<()> {
    holds.then_some(()).ok_or(reason)
}

impl Symbols {
    /// `data_end` is the one of the program that the symbols belong to.
    pub fn check(&self, data_end: u32) -> Result<(), SymbolError> {
        let mut types: Vec<Checked> = Vec::with_capacity(self.types.len());
        for ty in &self.types {
            let checked = check_type(ty, &types).map_err(|reason| SymbolError {
                name: ty.declared_name().unwrap_or_default().to_string(),
                reason,
            })?;
            types.push(checked);
        }
        self.check_links()
            .map_err(|(name, reason)| SymbolError { name, reason })?;

        // 1..=MAX_PROGRAMS PROGRAMs stand at the end of `roots`, each at Place::Byte(0).
        let error = |name: &str, reason| SymbolError {
            name: name.to_string(),
            reason,
        };
        let no_program = || error("", "there is no PROGRAM at the end");
        let is_program_root = |root: &Symbol| {
            root.place == Place::Byte(0)
                && matches!(
                    self.types.get(root.ty.0 as usize),
                    Some(TypeDef::Structure {
                        kind: Kind::Program,
                        ..
                    })
                )
        };
        let first_program = self
            .roots
            .iter()
            .rposition(|root| !is_program_root(root))
            .map_or(0, |last_global| last_global + 1);
        let (globals, programs) = self.roots.split_at(first_program);
        if programs.is_empty() {
            return Err(no_program());
        }
        ensure(programs.len() <= MAX_PROGRAMS, "too many PROGRAMs")
            .map_err(|reason| error("", reason))?;
        unique_names(&self.roots).map_err(|reason| error("", reason))?;

        let mut used = Vec::new();
        for symbol in globals {
            let place = check_variable(symbol, self, &types, data_end);
            used.extend(place.map_err(|reason| error(&symbol.name, reason))?);
        }
        for program in programs {
            // It has a path, so it isn't hidden.
            let is_shown = check_symbol(program)
                .and_then(|()| ensure(!program.flags.hidden, "the PROGRAM can't be hidden"));
            is_shown.map_err(|reason| error(&program.name, reason))?;
            let Some(TypeDef::Structure { members, .. }) = self.types.get(program.ty.0 as usize)
            else {
                return Err(no_program());
            };
            for symbol in members {
                let place = check_variable(symbol, self, &types, data_end);
                used.extend(place.map_err(|reason| error(&symbol.name, reason))?);
            }
        }
        apart(used).map_err(|reason| error("", reason))?;
        ensure(
            self.count_links() <= MAX_LINKS,
            "too many references and interfaces",
        )
        .map_err(|reason| error("", reason))
    }

    /// What a reference can point to, and the types with a number.
    fn check_links(&self) -> Result<(), (String, &'static str)> {
        for (position, ty) in self.types.iter().enumerate() {
            let TypeDef::Reference { to } = ty else {
                continue;
            };
            let is_before = (to.0 as usize) < position;
            let is_right = match self.get(*to) {
                Some(TypeDef::Structure { kind, .. }) => *kind != Kind::Program,
                // So a circle always goes through a name, and nobody walks in one.
                Some(TypeDef::Reference { .. } | TypeDef::Interface { .. }) | None => false,
                Some(_) => is_before,
            };
            ensure(is_right, "a reference can't point to this type")
                .map_err(|reason| (String::new(), reason))?;
        }
        ensure(
            self.numbered.len() <= MAX_TABLE,
            "too many types with a number",
        )
        .map_err(|reason| (String::new(), reason))?;
        let mut known = BTreeSet::new();
        for Numbered { ty, is } in &self.numbered {
            let name = || {
                let def = self.get(*ty).and_then(TypeDef::declared_name);
                def.unwrap_or_default().to_string()
            };
            // All of them have names of their own, or are the type itself.
            let is_kind = |kind: &TypeId| match self.get(*kind) {
                Some(TypeDef::Structure { kind, .. }) => *kind == Kind::Block,
                Some(TypeDef::Interface { .. }) => true,
                _ => false,
            };
            let can_be = match self.get(*ty) {
                Some(TypeDef::Structure { kind, .. }) => *kind != Kind::Program,
                Some(TypeDef::Reference { .. } | TypeDef::Interface { .. }) | None => false,
                Some(_) => true,
            };
            ensure(
                can_be && known.insert(*ty),
                "this type can't have a number, or has two",
            )
            .and_then(|()| {
                ensure(
                    is.is_sorted_by(|a, b| a < b)
                        && is.contains(ty)
                        && is.iter().all(|kind| kind == ty || is_kind(kind)),
                    "a type with a number has a wrong list of what it is",
                )
            })
            .map_err(|reason| (name(), reason))?;
        }
        Ok(())
    }
}

impl Symbols {
    /// Whether only the standard blocks have their names. Not a part of [`Symbols::check`]: the
    /// file with the retained variables can be from before a block was there.
    pub(super) fn check_standard_names(&self) -> Result<(), SymbolError> {
        for ty in &self.types {
            let Some(name) = ty.declared_name() else {
                continue;
            };
            let block = Block::ALL
                .iter()
                .find(|block| block.name().eq_ignore_ascii_case(name));
            let kind = match ty {
                TypeDef::Structure { kind, .. } => Some(*kind),
                _ => None,
            };
            if block.is_some_and(|block| kind != Some(Kind::Block) || block.name() != name) {
                return Err(SymbolError {
                    name: name.to_string(),
                    reason: "only a standard block has this name",
                });
            }
        }
        Ok(())
    }
}

const NAME: &str = "this name isn't allowed";
const OVERLAP: &str = "two variables share memory";

fn check_type(ty: &TypeDef, before: &[Checked]) -> Check<Checked> {
    let part = |id: TypeId| {
        let known = before.get(id.0 as usize).copied();
        let known = known.ok_or("a type uses one that doesn't stand before it")?;
        ensure(known.size > 0, "a PROGRAM can't be a part of something")?;
        Ok(known)
    };
    let checked = match ty {
        // `check_links` looks at what it points to.
        TypeDef::Reference { .. } => Checked {
            size: 8,
            depth: 0,
            has_link: true,
        },
        TypeDef::Interface { name } => {
            ensure(is_name(name), NAME)?;
            Checked {
                size: 8,
                depth: 0,
                has_link: true,
            }
        }
        TypeDef::Elementary(elementary) => Checked {
            size: elementary.size(),
            depth: 0,
            has_link: false,
        },
        TypeDef::Text { max } => {
            ensure((1..=MAX_TEXT).contains(max), "wrong length of a STRING")?;
            Checked {
                size: u32::from(*max) + 1,
                depth: 0,
                has_link: false,
            }
        }
        TypeDef::Enumeration { name, values } => {
            ensure(is_name(name), NAME)?;
            ensure(!values.is_empty(), "an enumeration without values")?;
            let names: BTreeSet<_> = values.iter().map(|(n, _)| n.to_ascii_lowercase()).collect();
            let numbers: BTreeSet<_> = values.iter().map(|(_, number)| *number).collect();
            ensure(
                names.len() == values.len() && numbers.len() == values.len(),
                "two values of an enumeration are the same",
            )?;
            ensure(names.iter().all(|name| is_name(name)), NAME)?;
            Checked {
                size: Elementary::Int.size(),
                depth: 0,
                has_link: false,
            }
        }
        TypeDef::Structure {
            name,
            kind,
            size,
            members,
        } => {
            ensure(is_name(name), NAME)?;
            unique_names(members)?;
            let mut depth = 0;
            let mut has_link = false;
            let mut used = Vec::with_capacity(members.len());
            for member in members {
                check_symbol(member)?;
                let ty = part(member.ty)?;
                ensure(
                    !(member.flags.hidden && ty.has_link),
                    "a hidden member can't have a reference or interface",
                )?;
                depth = depth.max(ty.depth);
                has_link |= ty.has_link;
                if *kind == Kind::Program {
                    // `check_variable` looks at the places.
                    continue;
                }
                let Place::Byte(offset) = member.place else {
                    return Err("a bit can't be a member");
                };
                let end = offset.checked_add(ty.size).filter(|end| end <= size);
                used.push((offset, end.ok_or("a member is outside its structure")?));
            }
            if *kind == Kind::Program {
                ensure(*size == 0, "the PROGRAM has a size of 0")?;
                return Ok(Checked {
                    size: 0,
                    depth: 0,
                    has_link,
                });
            }
            apart(used)?;
            Checked {
                size: *size,
                depth: depth + 1,
                has_link,
            }
        }
        TypeDef::Array {
            bounds,
            element,
            stride,
        } => {
            let element = part(*element)?;
            ensure(
                (1..=MAX_DIMENSIONS).contains(&bounds.len()),
                "wrong number of dimensions",
            )?;
            ensure(
                bounds.iter().all(|(low, high)| low <= high),
                "an array without elements",
            )?;
            ensure(element.size <= *stride, "the elements of an array overlap")?;
            let counts = bounds
                .iter()
                .map(|(low, high)| high.abs_diff(*low) as u64 + 1);
            let size = counts
                .into_iter()
                .try_fold(u64::from(*stride), u64::checked_mul)
                .and_then(|size| u32::try_from(size).ok());
            Checked {
                size: size.ok_or("a type is larger than the memory")?,
                depth: element.depth + 1,
                has_link: element.has_link,
            }
        }
    };
    ensure(checked.size > 0, "a type without a size")?;
    ensure(
        checked.size <= MAX_MEMORY,
        "a type is larger than the memory",
    )?;
    ensure(checked.depth <= MAX_TYPE_DEPTH, "types are nested too deep")?;
    Ok(checked)
}

/// The name and the flags.
fn check_symbol(symbol: &Symbol) -> Check<()> {
    let flags = symbol.flags;
    let hidden = symbol.name.strip_prefix('$');
    ensure(is_name(hidden.unwrap_or(&symbol.name)), NAME)?;
    ensure(
        hidden.is_some() == flags.hidden && (flags.hidden || !flags.clock),
        "a hidden member needs a name with $, and only such a member",
    )
}

/// Ignores case.
fn unique_names(symbols: &[Symbol]) -> Check<()> {
    let names: BTreeSet<_> = symbols
        .iter()
        .map(|symbol| symbol.name.to_ascii_lowercase())
        .collect();
    ensure(
        names.len() == symbols.len(),
        "two variables have the same name",
    )
}

/// None of the ranges, from the first byte up to the last one not included, has a byte of
/// another one.
fn apart(mut used: Vec<(u32, u32)>) -> Check<()> {
    used.sort_unstable();
    ensure(used.is_sorted_by(|a, b| a.1 <= b.0), OVERLAP)
}

/// A global variable or one of the PROGRAM. It lies in the data, which gives its bytes, or it
/// is an address of an input or output that exists.
fn check_variable(
    symbol: &Symbol,
    symbols: &Symbols,
    types: &[Checked],
    data_end: u32,
) -> Check<Option<(u32, u32)>> {
    check_symbol(symbol)?;
    let id = symbol.ty.0 as usize;
    let checked = types.get(id).copied();
    let size = checked.map_or(0, |ty| ty.size);
    ensure(size > 0, "a variable without a type")?;
    ensure(
        !(symbol.flags.hidden && checked.is_some_and(|ty| ty.has_link)),
        "a hidden member can't have a reference or interface",
    )?;
    let elementary = match symbols.types.get(id) {
        Some(TypeDef::Elementary(elementary)) => Some(*elementary),
        _ => None,
    };

    let at = match symbol.place {
        Place::Byte(at) if at >= DATA_START => {
            let end = at.checked_add(size).filter(|end| *end <= data_end);
            let end = end.ok_or("a variable is outside the data")?;
            return Ok(Some((at, end)));
        }
        Place::Byte(at) => {
            ensure(
                elementary.is_some_and(|ty| ty != Elementary::Bool),
                "this type can't have an address",
            )?;
            at
        }
        Place::Bit(at, bit) => {
            ensure(
                elementary == Some(Elementary::Bool) && bit < 8,
                "a bit needs a BOOL, and a number from 0 to 7",
            )?;
            at
        }
    };
    let exists = [
        (Area::Input, INPUTS_START, INPUT_BYTES),
        (Area::Output, OUTPUTS_START, OUTPUT_BYTES),
    ]
    .into_iter()
    .any(|(area, start, len)| {
        let byte = at.checked_sub(start).filter(|byte| *byte < len as u32);
        byte.is_some_and(|byte| area.exists(byte, size))
    });
    ensure(exists, "an address that doesn't exist")?;
    ensure(!symbol.flags.retain, "an address can't be retained")?;
    Ok(None)
}
