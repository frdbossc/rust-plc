//! From the path of a variable to its place in the memory, and back (section 3.6 of
//! `docs/language.md`).
//!
//! All of this expects symbols that [`Symbols::check`] accepts, as those of the compiler and of
//! a decoded file.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::slice;

use super::{Flags, Kind, Place, Symbol, Symbols, TypeDef, TypeId};

/// A variable, or a part of one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub ty: TypeId,
    /// Counts from the start of the memory.
    pub place: Place,
    /// `retain` is also set when something around it is retained.
    pub flags: Flags,
}

impl Leaf {
    /// What is around the roots.
    const ALL: Self = Self {
        ty: TypeId(u32::MAX),
        place: Place::Byte(0),
        flags: Flags::NONE,
    };

    /// `offset` bytes further.
    fn part(self, ty: TypeId, offset: u32) -> Self {
        let place = match self.place {
            Place::Byte(at) => Place::Byte(at.wrapping_add(offset)),
            // Only a BOOL is a bit, and that has no parts.
            bit => bit,
        };
        Self { ty, place, ..self }
    }

    fn member(self, member: &Symbol) -> Self {
        let place = match member.place {
            Place::Byte(offset) => self.part(member.ty, offset).place,
            // Only a root or a variable of the PROGRAM, and those are around address 0.
            bit => bit,
        };
        let retain = self.flags.retain || member.flags.retain;
        Self {
            ty: member.ty,
            place,
            flags: Flags {
                retain,
                ..member.flags
            },
        }
    }
}

/// How many elements an array has.
pub(super) fn count(bounds: &[(i32, i32)]) -> u32 {
    let sizes = bounds.iter().map(|(low, high)| high.abs_diff(*low));
    sizes.fold(1, |count, size| count.wrapping_mul(size.wrapping_add(1)))
}

/// The indexes of element `number`, such as `[-1,2]`. The last one changes fastest.
pub(super) fn index_text(bounds: &[(i32, i32)], mut number: u32) -> String {
    let mut text = String::new();
    for (low, high) in bounds.iter().rev() {
        let size = high.abs_diff(*low).wrapping_add(1).max(1);
        let index = low.wrapping_add_unsigned(number % size);
        number /= size;
        let comma = if text.is_empty() { "" } else { "," };
        text = format!("{index}{comma}{text}");
    }
    format!("[{text}]")
}

/// The other way round, for what stands between the brackets. A number has one way to write it,
/// so `+1`, `01` and `-0` are refused.
fn element_number(bounds: &[(i32, i32)], text: &str) -> Option<u32> {
    let mut indexes = text.split(',');
    let mut number = 0u32;
    for (low, high) in bounds {
        let text = indexes.next()?;
        let index: i32 = text.parse().ok()?;
        if format!("{index}") != text || !(*low..=*high).contains(&index) {
            return None;
        }
        let size = high.abs_diff(*low).checked_add(1)?;
        let offset = index.abs_diff(*low);
        number = number.checked_mul(size)?.checked_add(offset)?;
    }
    indexes.next().is_none().then_some(number)
}

/// The name at the start, and what follows it.
fn split_name(path: &str) -> (&str, &str) {
    path.split_at(path.find(['.', '[']).unwrap_or(path.len()))
}

/// Hidden members can't be found.
fn named<'a>(symbols: &'a [Symbol], name: &str) -> Option<&'a Symbol> {
    let is_it = |s: &&Symbol| !s.flags.hidden && s.name.eq_ignore_ascii_case(name);
    symbols.iter().find(is_it)
}

impl Symbols {
    pub fn get(&self, ty: TypeId) -> Option<&TypeDef> {
        self.types.get(ty.0 as usize)
    }

    /// Bytes in the memory. 0 for the PROGRAM.
    pub fn size(&self, ty: TypeId) -> u32 {
        match self.get(ty) {
            Some(TypeDef::Elementary(elementary)) => elementary.size(),
            Some(TypeDef::Text { max }) => u32::from(*max) + 1,
            Some(TypeDef::Enumeration { .. }) => 2,
            Some(TypeDef::Structure { size, .. }) => *size,
            Some(TypeDef::Array { bounds, stride, .. }) => count(bounds).wrapping_mul(*stride),
            Some(TypeDef::Reference { .. } | TypeDef::Interface { .. }) => 8,
            None => 0,
        }
    }

    /// As in a declaration, such as `ARRAY[1..5] OF INT`.
    pub fn type_name(&self, ty: TypeId) -> String {
        match self.get(ty) {
            Some(TypeDef::Elementary(elementary)) => elementary.name().to_string(),
            Some(TypeDef::Text { max }) => format!("STRING[{max}]"),
            Some(TypeDef::Array {
                bounds, element, ..
            }) => {
                let bounds: Vec<_> = bounds
                    .iter()
                    .map(|(low, high)| format!("{low}..{high}"))
                    .collect();
                let element = self.type_name(*element);
                format!("ARRAY[{}] OF {element}", bounds.join(", "))
            }
            // That is a structure, which has a name, or a type before this one.
            Some(TypeDef::Reference { to }) => format!("REF_TO {}", self.type_name(*to)),
            Some(other) => other.declared_name().unwrap_or_default().to_string(),
            None => String::new(),
        }
    }

    /// The variable with this path. It can also be a structure, an array or an instance.
    /// Ignores case.
    pub fn find(&self, path: &str) -> Option<Leaf> {
        self.locate(path).map(|(_, leaf)| leaf)
    }

    /// The path with the names as they are declared.
    pub fn declared(&self, path: &str) -> Option<String> {
        self.locate(path).map(|(declared, _)| declared)
    }

    /// For a message about a path that doesn't exist: the one that somebody may have meant,
    /// because there is no short form for a variable of a PROGRAM (R-3.6.1).
    pub fn meant(&self, path: &str) -> Option<String> {
        for root in &self.roots {
            if matches!(
                self.get(root.ty),
                Some(TypeDef::Structure {
                    kind: Kind::Program,
                    ..
                })
            ) {
                if let Some((found, _)) = self.locate(&format!("{}.{path}", root.name)) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// Also gives the path with the names as they are declared.
    fn locate(&self, path: &str) -> Option<(String, Leaf)> {
        let (name, mut rest) = split_name(path);
        let root = named(&self.roots, name)?;
        let mut found = root.name.clone();
        let mut leaf = Leaf::ALL.member(root);
        while !rest.is_empty() {
            match self.get(leaf.ty)? {
                TypeDef::Structure { members, .. } => {
                    let (name, after) = split_name(rest.strip_prefix('.')?);
                    let member = named(members, name)?;
                    found.push('.');
                    found.push_str(&member.name);
                    leaf = leaf.member(member);
                    rest = after;
                }
                TypeDef::Array {
                    bounds,
                    element,
                    stride,
                } => {
                    let (indexes, after) = rest.strip_prefix('[')?.split_once(']')?;
                    let number = element_number(bounds, indexes)?;
                    found.push_str(&index_text(bounds, number));
                    leaf = leaf.part(*element, number.wrapping_mul(*stride));
                    rest = after;
                }
                _ => return None,
            }
        }
        Some((found, leaf))
    }

    /// All variables of an elementary type, STRING or enumeration at or inside `prefix`, each
    /// with its path, in the order of the declaration. An empty prefix gives all of them, and
    /// one that doesn't exist gives none. It makes them one by one.
    pub fn leaves(&self, prefix: &str) -> impl Iterator<Item = (String, Leaf)> + '_ {
        self.leaves_from(prefix, 0)
    }

    /// How many [`Symbols::leaves`] gives.
    pub fn count(&self, prefix: &str) -> usize {
        let counts = self.counts();
        let of = |ty: TypeId| counts.get(ty.0 as usize).copied().unwrap_or(0);
        if prefix.is_empty() {
            return self.roots.iter().map(|root| of(root.ty)).sum();
        }
        self.find(prefix).map_or(0, |leaf| of(leaf.ty))
    }

    /// For each type, how many values it has, without the hidden ones.
    fn counts(&self) -> Vec<usize> {
        let mut counts: Vec<usize> = Vec::with_capacity(self.types.len());
        for ty in &self.types {
            let of = |ty: TypeId| counts.get(ty.0 as usize).copied().unwrap_or(0);
            let count = match ty {
                TypeDef::Structure { members, .. } => {
                    let shown = members.iter().filter(|member| !member.flags.hidden);
                    shown.map(|member| of(member.ty)).sum()
                }
                TypeDef::Array {
                    bounds, element, ..
                } => count(bounds) as usize * of(*element),
                _ => 1,
            };
            counts.push(count);
        }
        counts
    }

    /// [`Symbols::leaves`] without the first `skip` ones. It doesn't make those, so the end of
    /// a large array is as near as its start.
    pub fn leaves_from(
        &self,
        prefix: &str,
        skip: usize,
    ) -> impl Iterator<Item = (String, Leaf)> + '_ {
        let mut leaves = Leaves {
            symbols: self,
            counts: self.counts(),
            skip,
            path: String::new(),
            open: Vec::new(),
            first: None,
        };
        if prefix.is_empty() {
            leaves.open.push(Open {
                around: Leaf::ALL,
                path_len: 0,
                parts: Parts::Members(self.roots.iter()),
            });
        } else if let Some((path, leaf)) = self.locate(prefix) {
            leaves.path = path;
            leaves.first = leaves.enter(leaf);
        }
        leaves
    }

    /// The path of the instance at this address of a block for which `is_block` says true.
    pub(super) fn instance(&self, address: u32, is_block: &dyn Fn(&str) -> bool) -> Option<String> {
        self.path_at(address, &|ty| match self.get(ty) {
            Some(TypeDef::Structure { name, kind, .. }) => *kind == Kind::Block && is_block(name),
            _ => false,
        })
    }

    /// The path of the variable at this address of a type for which `is_it` says true. The first
    /// member of something has the same address, so the address alone isn't enough.
    pub(super) fn path_at(&self, address: u32, is_it: &dyn Fn(TypeId) -> bool) -> Option<String> {
        for root in &self.roots {
            let size = self.size(root.ty);
            let may_hold = match root.place {
                Place::Byte(at) => (at..at.saturating_add(size)).contains(&address) || size == 0,
                Place::Bit(..) => false,
            };
            if may_hold {
                if let Some(found) = self.path_in(root, address, is_it) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn path_in(
        &self,
        root: &Symbol,
        address: u32,
        is_it: &dyn Fn(TypeId) -> bool,
    ) -> Option<String> {
        let mut path = root.name.clone();
        let mut around = Leaf::ALL.member(root);
        loop {
            // Into the elements, up to something that isn't an array.
            let members = loop {
                let Place::Byte(at) = around.place else {
                    return None;
                };
                if at == address && is_it(around.ty) {
                    return Some(path);
                }
                match self.get(around.ty)? {
                    TypeDef::Structure { members, .. } => break members,
                    TypeDef::Array {
                        bounds,
                        element,
                        stride,
                    } => {
                        let number = address.checked_sub(at)?.checked_div(*stride)?;
                        if number >= count(bounds) {
                            return None;
                        }
                        path.push_str(&index_text(bounds, number));
                        around = around.part(*element, number.wrapping_mul(*stride));
                    }
                    _ => return None,
                }
            };
            let holds = |symbol: &&Symbol| match around.member(symbol).place {
                Place::Byte(at) => {
                    let size = self.size(symbol.ty);
                    (at..at.saturating_add(size)).contains(&address)
                }
                Place::Bit(..) => false,
            };
            let symbol = members.iter().find(holds).filter(|s| !s.flags.hidden)?;
            path.push('.');
            path.push_str(&symbol.name);
            around = around.member(symbol);
        }
    }
}

/// See [`Symbols::leaves`].
struct Leaves<'a> {
    symbols: &'a Symbols,
    /// Values of each type.
    counts: Vec<usize>,
    /// Values that are still to be left out.
    skip: usize,
    /// The path of what was found last.
    path: String,
    /// What the walk is inside of, the innermost last.
    open: Vec<Open<'a>>,
    /// A value that was the prefix itself.
    first: Option<(String, Leaf)>,
}

struct Open<'a> {
    around: Leaf,
    /// Characters of its own path.
    path_len: usize,
    parts: Parts<'a>,
}

/// What is still to come.
enum Parts<'a> {
    Members(slice::Iter<'a, Symbol>),
    Elements {
        bounds: &'a [(i32, i32)],
        element: TypeId,
        stride: u32,
        next: u32,
    },
}

impl Leaves<'_> {
    /// Whether all of this type is left out. Then it counts as done.
    fn passes(&mut self, ty: TypeId) -> bool {
        let count = self.counts.get(ty.0 as usize).copied().unwrap_or(0);
        let passes = self.skip > 0 && count <= self.skip;
        self.skip -= if passes { count } else { 0 };
        passes
    }

    /// Gives a value at once, and opens everything else.
    fn enter(&mut self, leaf: Leaf) -> Option<(String, Leaf)> {
        if self.passes(leaf.ty) {
            return None;
        }
        let parts = match self.symbols.get(leaf.ty)? {
            TypeDef::Structure { members, .. } => Parts::Members(members.iter()),
            TypeDef::Array {
                bounds,
                element,
                stride,
            } => Parts::Elements {
                bounds,
                element: *element,
                stride: *stride,
                next: 0,
            },
            _ => return Some((self.path.clone(), leaf)),
        };
        self.open.push(Open {
            around: leaf,
            path_len: self.path.len(),
            parts,
        });
        None
    }
}

impl Iterator for Leaves<'_> {
    type Item = (String, Leaf);

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(first) = self.first.take() {
            return Some(first);
        }
        loop {
            let open = self.open.last_mut()?;
            self.path.truncate(open.path_len);
            let part = match &mut open.parts {
                Parts::Members(members) => members.find(|m| !m.flags.hidden).map(|member| {
                    if !self.path.is_empty() {
                        self.path.push('.');
                    }
                    self.path.push_str(&member.name);
                    open.around.member(member)
                }),
                Parts::Elements {
                    bounds,
                    element,
                    stride,
                    next,
                } => (*next < count(bounds)).then(|| {
                    let each = self.counts.get(element.0 as usize).copied().unwrap_or(0);
                    if let Some(passed) = self.skip.checked_div(each) {
                        // The last one stays, so that there is one to go on with.
                        let left = count(bounds) - 1 - *next;
                        let passed = passed.min(left as usize);
                        *next += passed as u32;
                        self.skip -= passed * each;
                    }
                    let number = *next;
                    *next += 1;
                    self.path.push_str(&index_text(bounds, number));
                    open.around.part(*element, number.wrapping_mul(*stride))
                }),
            };
            match part {
                None => {
                    self.open.pop();
                }
                Some(leaf) => {
                    if let Some(found) = self.enter(leaf) {
                        return Some(found);
                    }
                }
            }
        }
    }
}
