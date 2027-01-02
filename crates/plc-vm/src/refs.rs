//! References and interfaces: 8 bytes in a variable that point to another one (section 17 of
//! `docs/design/language.md`).
//!
//! The low half is the address. The high half is the number of the type that stands there, plus
//! 1. `NULL` is 0. A number is a position in [`Program::blocks`] and in [`Symbols::numbered`].
//!
//! Nobody has to trust such a value. For each number, [`BlockInfo::at`] has every place where a
//! variable of that type stands, worked out from the symbols. A value counts only when its address
//! is exactly one of them, and that is looked up at each use. So whatever bits stand there, the
//! program reaches a whole variable of the right type, or stops.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::memory::{DATA_START, MAX_RUNS};
use super::paths::count;
use super::{BlockInfo, Kind, Place, Program, Symbol, Symbols, TypeDef, TypeId, VmError};

/// A type that a reference or interface can point to. Its number is its position in
/// [`Symbols::numbered`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Numbered {
    pub ty: TypeId,
    /// What a variable of this type can be used as: its own type, the blocks that it extends and
    /// the interfaces that it implements, as far as some reference has them. Sorted.
    pub is: Vec<TypeId>,
}

/// Variables of one type that stand in a row: at `start`, `start + stride` and so on.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub start: u32,
    pub stride: u32,
    pub count: u32,
}

/// The 8 bytes for variable `address` of the type with this number.
pub const fn link(address: u32, number: u16) -> u64 {
    (number as u64 + 1) << 32 | address as u64
}

/// The address and the number. `None` when it has no number, such as `NULL`.
pub(super) fn parts(link: u64) -> Option<(u32, u16)> {
    let number = ((link >> 32) as u32).checked_sub(1)?;
    Some((link as u32, u16::try_from(number).ok()?))
}

/// Which variable of these runs starts at `address`. They are sorted and don't overlap.
fn find(runs: &[Run], address: u32) -> Option<u32> {
    let after = runs.partition_point(|run| run.start <= address);
    let run = runs.get(after.checked_sub(1)?)?;
    let offset = address - run.start;
    let number = offset.checked_div(run.stride)?;
    (number < run.count && offset.is_multiple_of(run.stride)).then_some(number)
}

impl Program {
    /// The type of what `link` points to. `NULL` gives F0006, and everything that isn't exactly a
    /// variable F0005.
    fn linked(&self, link: u64) -> Result<&BlockInfo, VmError> {
        if link == 0 {
            return Err(VmError::NullRef);
        }
        let (address, number) = parts(link).ok_or(VmError::Internal)?;
        let info = self.blocks.get(usize::from(number));
        let info = info.ok_or(VmError::Internal)?;
        find(&info.at, address).ok_or(VmError::Internal)?;
        Ok(info)
    }

    /// For `DEREF`: what `link` points to can be used as `kind`, and has `len` bytes.
    pub(super) fn deref(&self, link: u64, kind: u16, len: u32) -> Result<(), VmError> {
        let info = self.linked(link)?;
        match info.is.binary_search(&kind).is_ok() && len <= info.size {
            true => Ok(()),
            false => Err(VmError::Internal),
        }
    }

    /// For `TO_REF`: the address on the stack, with its number, is a variable.
    pub(super) fn to_link(&self, address: u64) -> Result<(), VmError> {
        self.linked(address)
            .map(|_| ())
            .map_err(|_| VmError::Internal)
    }

    /// For `CAST`: the same value when it can be used as `kind`, otherwise `NULL`.
    pub(super) fn cast(&self, link: u64, kind: u16) -> Result<u64, VmError> {
        match self.linked(link) {
            Ok(info) => Ok(if info.is.binary_search(&kind).is_ok() {
                link
            } else {
                0
            }),
            Err(VmError::NullRef) => Ok(0),
            Err(other) => Err(other),
        }
    }

    /// Fills in where the variables of each number stand, and checks that `symbols` has the same
    /// numbers. For symbols that [`Symbols::check`] accepts.
    pub fn set_places(&mut self, symbols: &Symbols) -> Result<(), &'static str> {
        let same = self.blocks.len() == symbols.numbered.len()
            && self.blocks.iter().zip(&symbols.numbered).all(|(b, n)| {
                let is = n.is.iter().map(|ty| ty.0);
                b.size == symbols.size(n.ty) && b.is.iter().map(|k| u32::from(*k)).eq(is)
            });
        if !same {
            return Err("the program and the variables have other numbers for the types");
        }
        let places = symbols.places().ok_or("too many places for references")?;
        for (block, runs) in self.blocks.iter_mut().zip(places) {
            block.at = runs.into();
        }
        Ok(())
    }
}

impl Symbols {
    /// The number of each type that has one.
    fn numbers(&self) -> BTreeMap<TypeId, u16> {
        let numbers = self.numbered.iter().zip(0..);
        numbers.map(|(numbered, n)| (numbered.ty, n)).collect()
    }

    /// The path of the variable that `link` points to. `None` for `NULL`, and for everything that
    /// isn't exactly a variable.
    pub fn linked_path(&self, link: u64) -> Option<String> {
        let (address, number) = parts(link)?;
        let ty = self.numbered.get(usize::from(number))?.ty;
        self.path_at(address, &|found| found == ty)
    }

    /// For each number, where its variables stand, in order. `None` when they are too many.
    pub fn places(&self) -> Option<Vec<Vec<Run>>> {
        let mut places = vec![Vec::new(); self.numbered.len()];
        if places.is_empty() {
            return Some(places);
        }
        let mut finder = Finder {
            symbols: self,
            numbers: self.numbers(),
            inside: BTreeMap::new(),
            total: 0,
        };
        let mut all = 0;
        for (at, ty) in self.variables() {
            for &(number, run) in finder.inside(ty)? {
                let start = run.start + at;
                places[usize::from(number)].push(Run { start, ..run });
                all += 1;
                if all > MAX_RUNS {
                    return None;
                }
            }
        }
        for runs in &mut places {
            runs.sort_unstable_by_key(|run| run.start);
        }
        Some(places)
    }

    /// The global variables and those of the PROGRAMs that have a value of their own.
    fn variables(&self) -> impl Iterator<Item = (u32, TypeId)> + '_ {
        let is_program = |root: &Symbol| {
            let kind = match self.get(root.ty) {
                Some(TypeDef::Structure { kind, .. }) => Some(*kind),
                _ => None,
            };
            kind == Some(Kind::Program)
        };
        let all = self
            .roots
            .iter()
            .flat_map(move |root| match is_program(root) {
                true => match self.get(root.ty) {
                    Some(TypeDef::Structure { members, .. }) => members.as_slice(),
                    _ => &[],
                },
                false => core::slice::from_ref(root),
            });
        all.filter_map(|symbol| match symbol.place {
            Place::Byte(at) if !symbol.flags.hidden && at >= DATA_START => Some((at, symbol.ty)),
            _ => None,
        })
    }

    /// Every reference and interface in a variable that keeps its value: its address, its type
    /// and its path. They come in the order of the declarations.
    pub fn links(&self) -> Vec<(u32, TypeId, String)> {
        // Without this, every value of every program would be looked at.
        if self.count_links() == 0 {
            return Vec::new();
        }
        let is_link = |ty: TypeId| self.get(ty).is_some_and(TypeDef::is_link);
        let mut links = Vec::new();
        self.each_link(&is_link, &mut links);
        links
    }

    fn each_link(&self, is_link: &dyn Fn(TypeId) -> bool, links: &mut Vec<(u32, TypeId, String)>) {
        let counts = self.link_counts();
        let mut open: Vec<(u32, TypeId, String)> = Vec::new();
        for root in self.roots.iter().rev() {
            if let Place::Byte(at) = root.place {
                open.push((at, root.ty, root.name.clone()));
            }
        }
        while let Some((at, ty, path)) = open.pop() {
            if counts.get(ty.0 as usize).is_none_or(|count| *count == 0) {
                continue;
            }
            if is_link(ty) {
                links.push((at, ty, path));
                continue;
            }
            match self.get(ty) {
                Some(TypeDef::Structure { members, .. }) => {
                    for member in members.iter().rev().filter(|m| !m.flags.hidden) {
                        if let Place::Byte(offset) = member.place {
                            let path = alloc::format!("{path}.{}", member.name);
                            open.push((at + offset, member.ty, path));
                        }
                    }
                }
                Some(TypeDef::Array {
                    bounds,
                    element,
                    stride,
                }) => {
                    for number in (0..count(bounds)).rev() {
                        let index = super::paths::index_text(bounds, number);
                        open.push((at + number * stride, *element, path.clone() + &index));
                    }
                }
                _ => {}
            }
        }
    }

    /// For each type, how many references and interfaces a variable of it has.
    fn link_counts(&self) -> Vec<u64> {
        let mut counts: Vec<u64> = Vec::with_capacity(self.types.len());
        for ty in &self.types {
            let of = |ty: TypeId| counts.get(ty.0 as usize).copied().unwrap_or(0);
            counts.push(match ty {
                TypeDef::Structure { members, .. } => members.iter().map(|m| of(m.ty)).sum(),
                TypeDef::Array {
                    bounds, element, ..
                } => u64::from(count(bounds)) * of(*element),
                TypeDef::Reference { .. } | TypeDef::Interface { .. } => 1,
                TypeDef::Elementary(_) | TypeDef::Text { .. } | TypeDef::Enumeration { .. } => 0,
            });
        }
        counts
    }

    /// How many references and interfaces the variables have (R-19.4.4).
    pub fn count_links(&self) -> u64 {
        let counts = self.link_counts();
        let of = |root: &Symbol| counts.get(root.ty.0 as usize).copied().unwrap_or(0);
        self.roots.iter().map(of).sum()
    }
}

/// Finds the numbered variables inside each type.
struct Finder<'a> {
    symbols: &'a Symbols,
    numbers: BTreeMap<TypeId, u16>,
    /// By type, with places from its start.
    inside: BTreeMap<TypeId, Vec<(u16, Run)>>,
    /// Runs of all of them.
    total: usize,
}

impl Finder<'_> {
    /// Types are at most 32 deep.
    fn inside(&mut self, ty: TypeId) -> Option<&[(u16, Run)]> {
        if !self.inside.contains_key(&ty) {
            let found = self.look(ty)?;
            self.total += found.len();
            // Each type around them has them again, and a made-up file can have many.
            if self.total > 4 * MAX_RUNS {
                return None;
            }
            self.inside.insert(ty, found);
        }
        self.inside.get(&ty).map(Vec::as_slice)
    }

    fn look(&mut self, ty: TypeId) -> Option<Vec<(u16, Run)>> {
        let mut found = Vec::new();
        if let Some(number) = self.numbers.get(&ty) {
            let run = Run {
                start: 0,
                stride: self.symbols.size(ty).max(1),
                count: 1,
            };
            found.push((*number, run));
        }
        let symbols = self.symbols;
        match symbols.get(ty) {
            Some(TypeDef::Structure { members, .. }) => {
                // A reference can't point to the hidden state of a block.
                for member in members.iter().filter(|member| !member.flags.hidden) {
                    let Place::Byte(offset) = member.place else {
                        continue;
                    };
                    let parts = self.inside(member.ty)?.iter();
                    found.extend(parts.map(|(number, run)| {
                        let start = run.start + offset;
                        (*number, Run { start, ..*run })
                    }));
                    if found.len() > MAX_RUNS {
                        return None;
                    }
                }
            }
            Some(TypeDef::Array {
                bounds,
                element,
                stride,
            }) => {
                let elements = count(bounds);
                let inside = self.inside(*element)?.to_vec();
                let mut times = BTreeMap::new();
                for (number, _) in &inside {
                    *times.entry(*number).or_insert(0) += 1;
                }
                for (number, run) in inside {
                    // Two in each element would be mixed up with each other, and a search needs
                    // an order.
                    let is_alone = times.get(&number) == Some(&1);
                    for run in repeated(run, *stride, elements, is_alone) {
                        if found.len() == MAX_RUNS {
                            return None;
                        }
                        found.push((number, run));
                    }
                }
            }
            _ => {}
        }
        Some(found)
    }
}

/// A run in each of `times` elements of an array: one run when they make one row together.
/// `is_alone`: the element has no other run of this type.
fn repeated(run: Run, stride: u32, times: u32, is_alone: bool) -> impl Iterator<Item = Run> {
    let is_full = u64::from(run.stride) * u64::from(run.count) == stride.into();
    let is_row = is_alone && (run.count == 1 || is_full);
    let (one, times) = match is_row {
        true => {
            let row = Run {
                start: run.start,
                stride: if run.count == 1 { stride } else { run.stride },
                count: run.count * times,
            };
            (row, 1)
        }
        false => (run, times),
    };
    (0..times).map(move |n| Run {
        start: one.start + n * stride,
        ..one
    })
}

// Online change

/// Variables of one type that are the same in the old and the new program.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: Run,
    pub to: u32,
    pub to_stride: u32,
    /// Of the type in the new program.
    pub number: u16,
}

/// A reference or interface of the new program that has kept its old value.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct LinkPlace {
    pub at: u32,
    /// Its type in the new program: what the variable behind it must be.
    pub kind: TypeId,
}

/// Lets references and interfaces point to the same variables after an online change or a start
/// with retained values (R-19.4.1). Made outside the scan, used in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkPlan {
    pub places: Box<[LinkPlace]>,
    /// The path of each of them.
    pub paths: Box<[String]>,
    /// For each number of the old program, its part of `moves`.
    pub parts: Box<[(u32, u32)]>,
    /// In each part sorted by the old address.
    pub moves: Box<[Move]>,
    /// For each number of the new program, what it can be used as.
    pub is: Box<[Box<[TypeId]>]>,
    /// The scan writes here which of `places` became `NULL`, although something was in them.
    /// There is room for all of them.
    pub cleared: Vec<u32>,
}

impl LinkPlan {
    /// The same variable in the new program, or `NULL`.
    fn follow(&self, link: u64, kind: TypeId) -> u64 {
        let followed = || {
            let (address, number) = parts(link)?;
            let (start, end) = *self.parts.get(usize::from(number))?;
            let moves = self.moves.get(start as usize..end as usize)?;
            let after = moves.partition_point(|m| m.from.start <= address);
            let found = moves.get(after.checked_sub(1)?)?;
            let n = find(core::slice::from_ref(&found.from), address)?;
            let is = self.is.get(usize::from(found.number))?;
            is.binary_search(&kind).ok()?;
            let at = found.to.checked_add(n.checked_mul(found.to_stride)?)?;
            Some(super::refs::link(at, found.number))
        };
        followed().unwrap_or(0)
    }

    /// Translates the values that were copied into `memory`. Doesn't allocate.
    pub(super) fn apply(&mut self, memory: &mut [u8]) {
        self.cleared.clear();
        for (i, place) in self.places.iter().enumerate() {
            let bytes = memory.get_mut(place.at as usize..);
            let Some(bytes) = bytes.and_then(|rest| rest.first_chunk_mut::<8>()) else {
                continue;
            };
            let old = u64::from_le_bytes(*bytes);
            if old == 0 {
                continue;
            }
            let new = self.follow(old, place.kind);
            *bytes = new.to_le_bytes();
            if new == 0 && self.cleared.len() < self.cleared.capacity() {
                self.cleared.push(i as u32);
            }
        }
    }

    /// The paths of those that became `NULL`.
    pub fn cleared_paths(&self) -> Vec<String> {
        let paths = self.cleared.iter();
        paths
            .filter_map(|i| self.paths.get(*i as usize).cloned())
            .collect()
    }
}
