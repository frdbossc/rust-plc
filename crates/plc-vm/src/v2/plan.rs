//! What an online change keeps (chapter 14 of `docs/language.md`), and which retained values are
//! used after a start.
//!
//! [`plan`] walks through both tables of symbols together, from the top, by name. Where it isn't
//! sure that two variables are the same, the new one gets its start value and is in the report:
//! a wrong value is worse than a lost one.
//!
//! It expects symbols that [`Symbols::check`] accepts.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use super::memory::DATA_START;
use super::paths::count;
use super::{Kind, Place, Symbol, Symbols, TypeDef, TypeId};

/// Most ranges in a plan for an online change, so that the copy in the scan stays short. At a
/// start nobody waits, so [`Filter::Retained`] has no limit.
pub const MAX_COPY_RANGES: usize = 16_384;
/// Most names in each list of a [`ChangeReport`].
pub const MAX_REPORT: usize = 10_000;

/// Bytes that keep their value. Addresses in the memory of the old and the new program.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CopyRange {
    pub from: u32,
    pub to: u32,
    pub len: u32,
}

/// Made outside the scan, carried out by [`Machine::take_over`](super::Machine::take_over).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyPlan {
    pub ranges: Box<[CopyRange]>,
}

/// Which variables count.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Filter {
    /// All of them, for an online change.
    All,
    /// Only what is retained in both programs, for a start (R-3.5.3).
    Retained,
}

/// What happens to the variables. A name is that of the highest level: `Main.pump` and not each
/// of its members. Elements of an array are together: `Main.a[6..7]`, `Main.m[1..4].Speed`.
/// Variables with `AT` have no value of their own, so they aren't in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeReport {
    /// How many values are kept, each element and member counted.
    pub kept: usize,
    /// These get their start value.
    pub new: Vec<String>,
    /// The values of these are gone.
    pub lost: Vec<String>,
    /// These have another type now, so they get their start value too.
    pub retyped: Vec<Retyped>,
    /// Names that had no place, because a list has at most [`MAX_REPORT`].
    pub left_out: usize,
}

/// The types can look the same: an enumeration that lost a value, or a STRUCT that became a
/// block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retyped {
    pub path: String,
    pub old: String,
    pub new: String,
}

/// The plan would have more than [`MAX_COPY_RANGES`] ranges.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PlanTooLarge;

impl fmt::Display for PlanTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("too much has changed for an online change: stop the PLC and start it again")
    }
}

impl core::error::Error for PlanTooLarge {}

/// Which values of the program with the symbols `old` go where in the one with `new`.
pub fn plan(
    old: &Symbols,
    new: &Symbols,
    only: Filter,
) -> Result<(CopyPlan, ChangeReport), PlanTooLarge> {
    let mut planner = Planner {
        old: Side::new(old),
        new: Side::new(new),
        matching: BTreeMap::new(),
        same: BTreeMap::new(),
        report: ChangeReport::default(),
        max_ranges: match only {
            Filter::All => MAX_COPY_RANGES,
            Filter::Retained => usize::MAX,
        },
    };
    let mut ranges = Vec::new();
    let around = Part {
        ty: TypeId(u32::MAX),
        at: 0,
        counts: only == Filter::All,
    };
    let roots = Members {
        old: &old.roots,
        new: &new.roots,
        can_be_addresses: true,
    };
    planner.members(around, around, roots, &At::default(), &mut ranges)?;
    let plan = CopyPlan {
        ranges: ranges.into_boxed_slice(),
    };
    Ok((plan, planner.report))
}

/// One of the two programs.
struct Side<'a> {
    symbols: &'a Symbols,
    /// For the types that were asked for: whether something inside is declared with RETAIN.
    retains: BTreeMap<TypeId, bool>,
    /// And how many values it has.
    values: BTreeMap<TypeId, usize>,
}

/// A variable, or a part of one, in one of the two programs.
#[derive(Copy, Clone)]
struct Part {
    ty: TypeId,
    at: u32,
    /// Its value counts: always for [`Filter::All`], and otherwise when it is retained, by itself
    /// or by something around it.
    counts: bool,
}

/// Where the walk is.
#[derive(Clone)]
struct At {
    path: String,
    /// How many elements this stands for, over all arrays around it.
    times: usize,
}

impl Default for At {
    fn default() -> Self {
        Self {
            path: String::new(),
            times: 1,
        }
    }
}

#[derive(Copy, Clone)]
struct Members<'a> {
    old: &'a [Symbol],
    new: &'a [Symbol],
    /// Global variables and those of the PROGRAM can have `AT`.
    can_be_addresses: bool,
}

struct Planner<'a> {
    old: Side<'a>,
    new: Side<'a>,
    /// For the pairs of types that were compared: the answer of `matches`.
    matching: BTreeMap<(TypeId, TypeId), bool>,
    /// And that of `is_same`.
    same: BTreeMap<(TypeId, TypeId), bool>,
    report: ChangeReport,
    max_ranges: usize,
}

impl<'a> Side<'a> {
    fn new(symbols: &'a Symbols) -> Self {
        Self {
            symbols,
            retains: BTreeMap::new(),
            values: BTreeMap::new(),
        }
    }

    fn retains(&mut self, ty: TypeId) -> bool {
        if let Some(known) = self.retains.get(&ty) {
            return *known;
        }
        let retains = match self.symbols.get(ty) {
            Some(TypeDef::Structure { members, .. }) => members
                .iter()
                .any(|member| member.flags.retain || self.retains(member.ty)),
            Some(TypeDef::Array { element, .. }) => self.retains(*element),
            _ => false,
        };
        self.retains.insert(ty, retains);
        retains
    }

    /// Without the hidden ones.
    fn values(&mut self, ty: TypeId) -> usize {
        if let Some(known) = self.values.get(&ty) {
            return *known;
        }
        let values = match self.symbols.get(ty) {
            Some(TypeDef::Structure { members, .. }) => {
                let shown = members.iter().filter(|member| !member.flags.hidden);
                shown.map(|member| self.values(member.ty)).sum()
            }
            Some(TypeDef::Array {
                bounds, element, ..
            }) => count(bounds) as usize * self.values(*element),
            _ => 1,
        };
        self.values.insert(ty, values);
        values
    }

    /// Whether `part` has a value that counts.
    fn matters(&mut self, part: Part) -> bool {
        part.counts || self.retains(part.ty)
    }

    /// As in a declaration.
    fn type_name(&self, ty: TypeId) -> String {
        match self.symbols.get(ty) {
            Some(TypeDef::Elementary(elementary)) => elementary.name().to_string(),
            Some(TypeDef::Text { max }) => format!("STRING[{max}]"),
            Some(TypeDef::Array {
                bounds, element, ..
            }) => {
                let bounds: Vec<_> = bounds
                    .iter()
                    .map(|(low, high)| format!("{low}..{high}"))
                    .collect();
                format!(
                    "ARRAY[{}] OF {}",
                    bounds.join(", "),
                    self.type_name(*element)
                )
            }
            Some(other) => other.declared_name().unwrap_or_default().to_string(),
            None => String::new(),
        }
    }
}

/// Whether a global variable or one of the PROGRAM shows an input or output instead of having a
/// value. Only elementary types can. The PROGRAM itself stands at address 0.
fn is_address(symbol: &Symbol, symbols: &Symbols) -> bool {
    let is_elementary = matches!(symbols.get(symbol.ty), Some(TypeDef::Elementary(_)));
    match symbol.place {
        Place::Bit(..) => true,
        Place::Byte(at) => is_elementary && at < DATA_START,
    }
}

fn is_named(symbol: &Symbol, name: &str) -> bool {
    symbol.name.eq_ignore_ascii_case(name)
}

/// By their names in lower case.
fn by_name(symbols: &[Symbol]) -> BTreeMap<String, &Symbol> {
    let lower = |symbol: &Symbol| symbol.name.to_ascii_lowercase();
    symbols.iter().map(|s| (lower(s), s)).collect()
}

/// Adds a range, or makes the last one longer.
fn add(ranges: &mut Vec<CopyRange>, range: CopyRange, max: usize) -> Result<(), PlanTooLarge> {
    if let Some(last) = ranges.last_mut() {
        if last.from + last.len == range.from && last.to + last.len == range.to {
            last.len += range.len;
            return Ok(());
        }
    }
    if ranges.len() == max {
        return Err(PlanTooLarge);
    }
    ranges.push(range);
    Ok(())
}

/// Adds a name to a list of the report.
fn note<T>(list: &mut Vec<T>, left_out: &mut usize, item: T) {
    if list.len() < MAX_REPORT {
        list.push(item);
    } else {
        *left_out += 1;
    }
}

impl Planner<'_> {
    fn is_new(&mut self, path: String) {
        note(&mut self.report.new, &mut self.report.left_out, path);
    }

    fn is_lost(&mut self, path: String) {
        note(&mut self.report.lost, &mut self.report.left_out, path);
    }

    /// Whether R-14.1.1 calls the types the same on this level. For an array that includes the
    /// type of its elements.
    fn matches(&mut self, old: TypeId, new: TypeId) -> bool {
        if let Some(known) = self.matching.get(&(old, new)) {
            return *known;
        }
        let matches = self.compare(old, new);
        self.matching.insert((old, new), matches);
        matches
    }

    fn compare(&mut self, old: TypeId, new: TypeId) -> bool {
        let types = (self.old.symbols.get(old), self.new.symbols.get(new));
        let (Some(old), Some(new)) = types else {
            return false;
        };
        match (old, new) {
            (TypeDef::Elementary(old), TypeDef::Elementary(new)) => old == new,
            (TypeDef::Text { max: old }, TypeDef::Text { max: new }) => old == new,
            (
                TypeDef::Enumeration { name, values },
                TypeDef::Enumeration {
                    name: new_name,
                    values: new_values,
                },
            ) => {
                let lower = |(name, number): &(String, i16)| (name.to_ascii_lowercase(), *number);
                let there: BTreeSet<_> = new_values.iter().map(lower).collect();
                name.eq_ignore_ascii_case(new_name)
                    && values.iter().all(|value| there.contains(&lower(value)))
            }
            (
                TypeDef::Structure {
                    name,
                    kind,
                    members,
                    ..
                },
                TypeDef::Structure {
                    name: new_name,
                    kind: new_kind,
                    members: new_members,
                    ..
                },
            ) => {
                name.eq_ignore_ascii_case(new_name)
                    && kind == new_kind
                    && self.hidden_state_fits(members, new_members)
            }
            (
                TypeDef::Array {
                    bounds, element, ..
                },
                TypeDef::Array {
                    bounds: new_bounds,
                    element: new_element,
                    ..
                },
            ) => bounds.len() == new_bounds.len() && self.matches(*element, *new_element),
            _ => false,
        }
    }

    /// Hidden members belong together with the others: an `ET` without its hidden time would
    /// jump. So when there are any, all members must be there on both sides.
    fn hidden_state_fits(&mut self, old: &[Symbol], new: &[Symbol]) -> bool {
        if !old.iter().chain(new).any(|member| member.flags.hidden) {
            return true;
        }
        let names = by_name(new);
        old.len() == new.len()
            && old.iter().all(|old| {
                let new = names.get(&old.name.to_ascii_lowercase());
                new.is_some_and(|new| self.matches(old.ty, new.ty))
            })
    }

    /// Whether the types match on every level and have the same layout, with their hidden
    /// members.
    fn is_same(&mut self, old: TypeId, new: TypeId) -> bool {
        if let Some(known) = self.same.get(&(old, new)) {
            return *known;
        }
        let (symbols, new_symbols) = (self.old.symbols, self.new.symbols);
        let same = self.matches(old, new)
            && match (symbols.get(old), new_symbols.get(new)) {
                (
                    Some(TypeDef::Structure {
                        kind,
                        size,
                        members,
                        ..
                    }),
                    Some(TypeDef::Structure {
                        size: new_size,
                        members: new_members,
                        ..
                    }),
                ) => {
                    // The PROGRAM has no bytes of its own.
                    *kind != Kind::Program
                        && size == new_size
                        && members.len() == new_members.len()
                        && members.iter().zip(new_members).all(|(old, new)| {
                            is_named(new, &old.name)
                                && old.place == new.place
                                && self.is_same(old.ty, new.ty)
                        })
                }
                (
                    Some(TypeDef::Array {
                        bounds,
                        element,
                        stride,
                    }),
                    Some(TypeDef::Array {
                        bounds: new_bounds,
                        element: new_element,
                        stride: new_stride,
                    }),
                ) => {
                    bounds == new_bounds
                        && stride == new_stride
                        && self.is_same(*element, *new_element)
                }
                _ => true,
            };
        self.same.insert((old, new), same);
        same
    }

    /// Two variables with the same path.
    fn variable(
        &mut self,
        old: Part,
        new: Part,
        at: &At,
        ranges: &mut Vec<CopyRange>,
    ) -> Result<(), PlanTooLarge> {
        match (self.old.matters(old), self.new.matters(new)) {
            (true, true) => {}
            (true, false) => {
                self.is_lost(at.path.clone());
                return Ok(());
            }
            (false, true) => {
                self.is_new(at.path.clone());
                return Ok(());
            }
            (false, false) => return Ok(()),
        }
        if self.matches(old.ty, new.ty) {
            if old.counts && new.counts && self.is_same(old.ty, new.ty) {
                self.report.kept += at.times * self.new.values(new.ty);
                let range = CopyRange {
                    from: old.at,
                    to: new.at,
                    len: self.new.symbols.size(new.ty),
                };
                return add(ranges, range, self.max_ranges);
            }
            let types = (self.old.symbols.get(old.ty), self.new.symbols.get(new.ty));
            match types {
                (
                    Some(TypeDef::Structure { members, kind, .. }),
                    Some(TypeDef::Structure {
                        members: new_members,
                        ..
                    }),
                ) => {
                    let members = Members {
                        old: members,
                        new: new_members,
                        can_be_addresses: *kind == Kind::Program,
                    };
                    return self.members(old, new, members, at, ranges);
                }
                (Some(TypeDef::Array { .. }), Some(TypeDef::Array { .. })) => {
                    return self.elements(old, new, at, ranges);
                }
                // Values of the same type always have the same layout.
                _ => {}
            }
        }
        let retyped = Retyped {
            path: at.path.clone(),
            old: self.old.type_name(old.ty),
            new: self.new.type_name(new.ty),
        };
        note(&mut self.report.retyped, &mut self.report.left_out, retyped);
        Ok(())
    }

    /// The members of two structures, or the roots.
    fn members(
        &mut self,
        old: Part,
        new: Part,
        members: Members<'_>,
        at: &At,
        ranges: &mut Vec<CopyRange>,
    ) -> Result<(), PlanTooLarge> {
        // `None` for an address.
        let part = |around: Part, member: &Symbol, symbols: &Symbols| match member.place {
            Place::Byte(offset) if !(members.can_be_addresses && is_address(member, symbols)) => {
                Some(Part {
                    ty: member.ty,
                    at: around.at + offset,
                    counts: around.counts || member.flags.retain,
                })
            }
            _ => None,
        };
        let (symbols, new_symbols) = (self.old.symbols, self.new.symbols);
        let path = |member: &Symbol| {
            let point = if at.path.is_empty() { "" } else { "." };
            At {
                path: format!("{}{point}{}", at.path, member.name),
                // Hidden members are copied but not counted.
                times: if member.flags.hidden { 0 } else { at.times },
            }
        };

        let old_names = by_name(members.old);
        for member in members.new {
            let place = path(member);
            let old_part = old_names
                .get(&member.name.to_ascii_lowercase())
                .and_then(|member| part(old, member, symbols));
            match (old_part, part(new, member, new_symbols)) {
                (Some(old), Some(new)) => self.variable(old, new, &place, ranges)?,
                (Some(old), None) if self.old.matters(old) => self.is_lost(place.path),
                (None, Some(new)) if self.new.matters(new) => self.is_new(place.path),
                _ => {}
            }
        }
        let new_names = by_name(members.new);
        for member in members.old {
            if new_names.contains_key(&member.name.to_ascii_lowercase()) {
                continue;
            }
            if part(old, member, symbols).is_some_and(|part| self.old.matters(part)) {
                self.is_lost(path(member).path);
            }
        }
        Ok(())
    }

    /// Two arrays with the same number of dimensions and matching elements.
    fn elements(
        &mut self,
        old: Part,
        new: Part,
        at: &At,
        ranges: &mut Vec<CopyRange>,
    ) -> Result<(), PlanTooLarge> {
        let (
            Some(TypeDef::Array {
                bounds: old_bounds,
                element: old_element,
                stride: old_stride,
            }),
            Some(TypeDef::Array {
                bounds: new_bounds,
                element: new_element,
                stride: new_stride,
            }),
        ) = (self.old.symbols.get(old.ty), self.new.symbols.get(new.ty))
        else {
            return Ok(());
        };
        // The indexes that both have, in each dimension.
        let both: Vec<(i32, i32)> = old_bounds
            .iter()
            .zip(new_bounds)
            .map(|(old, new)| (old.0.max(new.0), old.1.min(new.1)))
            .collect();
        for part in outside(new_bounds, &both) {
            self.is_new(format!("{}{part}", at.path));
        }
        for part in outside(old_bounds, &both) {
            self.is_lost(format!("{}{part}", at.path));
        }
        if both.iter().any(|(low, high)| low > high) {
            return Ok(());
        }

        // One element, as if it stands at address 0 in both programs.
        let mut element = Vec::new();
        let place = At {
            path: format!("{}{}", at.path, indexes_text(&both)),
            times: at.times * count(&both) as usize,
        };
        let part = |ty, around: Part| Part {
            ty,
            at: 0,
            counts: around.counts,
        };
        let (old_part, new_part) = (part(*old_element, old), part(*new_element, new));
        self.variable(old_part, new_part, &place, &mut element)?;
        if element.is_empty() {
            return Ok(());
        }

        // Then the same for each of them. A whole element takes the gap after it along, so that
        // a row becomes one range.
        let is_whole = old.counts && new.counts && self.is_same(*old_element, *new_element);
        if is_whole && old_stride == new_stride {
            if let [range] = element.as_mut_slice() {
                range.len = *new_stride;
            }
        }
        let mut index: Vec<i32> = both.iter().map(|(low, _)| *low).collect();
        loop {
            let from = old.at + number(old_bounds, &index) * old_stride;
            let to = new.at + number(new_bounds, &index) * new_stride;
            for range in &element {
                let range = CopyRange {
                    from: from + range.from,
                    to: to + range.to,
                    len: range.len,
                };
                add(ranges, range, self.max_ranges)?;
            }
            // The next one, with the last dimension the fastest.
            let mut dimensions = index.iter_mut().zip(&both).rev();
            let next = dimensions.find_map(|(index, (low, high))| {
                if *index < *high {
                    *index += 1;
                    return Some(());
                }
                *index = *low;
                None
            });
            if next.is_none() {
                return Ok(());
            }
        }
    }
}

/// Which element has these indexes. They are inside the bounds.
fn number(bounds: &[(i32, i32)], index: &[i32]) -> u32 {
    let offsets = bounds.iter().zip(index);
    offsets.fold(0, |number, ((low, high), index)| {
        number * (high.abs_diff(*low) + 1) + index.abs_diff(*low)
    })
}

/// The elements of an array that aren't in `both`, as parts such as `[6..7]` or `[1..2,3]`.
/// Each element is in one part. `both` can be empty in a dimension.
fn outside(bounds: &[(i32, i32)], both: &[(i32, i32)]) -> Vec<String> {
    let mut parts = Vec::new();
    // Inside `both` up to this dimension, and all of the ones after it.
    let mut part = bounds.to_vec();
    for (dimension, ((low, high), (both_low, both_high))) in bounds.iter().zip(both).enumerate() {
        if both_low > both_high {
            part[dimension] = (*low, *high);
            parts.push(indexes_text(&part));
            break;
        }
        if low < both_low {
            part[dimension] = (*low, *both_low - 1);
            parts.push(indexes_text(&part));
        }
        if both_high < high {
            part[dimension] = (*both_high + 1, *high);
            parts.push(indexes_text(&part));
        }
        part[dimension] = (*both_low, *both_high);
    }
    parts
}

/// Such as `[1..2,3]`.
fn indexes_text(ranges: &[(i32, i32)]) -> String {
    let texts: Vec<_> = ranges
        .iter()
        .map(|(low, high)| {
            if low == high {
                low.to_string()
            } else {
                format!("{low}..{high}")
            }
        })
        .collect();
    format!("[{}]", texts.join(","))
}
