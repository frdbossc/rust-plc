//! Types: which exist, which are the same, and what converts by itself (chapters 4 to 6 of
//! `docs/language.md`).

use std::collections::HashMap;
use std::sync::Arc;

use plc_vm::memory::align_up;
use plc_vm::{Block, Elementary};

use super::literal::Value;
use super::reported::Reported;
use super::tree::PouId;

/// Two types are the same (R-4.6.1, R-4.6.2) exactly when their numbers are equal.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TypeId(u32);

impl TypeId {
    /// The number of [`Type::Unknown`].
    const UNKNOWN: TypeId = TypeId(0);
    pub const BOOL: TypeId = TypeId::of(Elementary::Bool);
    pub const INT: TypeId = TypeId::of(Elementary::Int);
    pub const DINT: TypeId = TypeId::of(Elementary::Dint);
    pub const LINT: TypeId = TypeId::of(Elementary::Lint);
    pub const REAL: TypeId = TypeId::of(Elementary::Real);
    pub const LREAL: TypeId = TypeId::of(Elementary::Lreal);
    pub const TIME: TypeId = TypeId::of(Elementary::Time);

    pub const fn of(ty: Elementary) -> TypeId {
        TypeId(1 + ty as u32)
    }

    /// The type of something with an error. Everything that meets it stays silent, see
    /// [`reported`](crate::reported). A checked program without errors doesn't have it.
    pub fn unknown(_: Reported) -> TypeId {
        Self::UNKNOWN
    }

    pub fn is_unknown(self) -> bool {
        self == Self::UNKNOWN
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Unknown,
    Elementary(Elementary),
    /// `STRING[n]`.
    Text(u8),
    Enumeration(Enumeration),
    Structure(Structure),
    /// A FUNCTION_BLOCK of the program, with its name.
    Block(PouId, String),
    /// An INTERFACE of the program, with its name and all interfaces that it extends.
    Interface(InterfaceType),
    StandardBlock(Block),
    Array {
        /// First and last index of each dimension.
        bounds: Vec<(i32, i32)>,
        element: TypeId,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceType {
    pub pou: PouId,
    pub name: String,
    /// All interfaces that this interface extends (complete transitive closure).
    pub extends: Vec<TypeId>,
}

/// Finds a name in a long list, without regard to case.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Positions(HashMap<String, usize>);

impl Positions {
    pub fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let names = names.enumerate();
        Self(
            names
                .map(|(i, name)| (name.to_ascii_uppercase(), i))
                .collect(),
        )
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.0.get(&name.to_ascii_uppercase()).copied()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Enumeration {
    pub name: String,
    pub values: Vec<(String, i16)>,
    pub positions: Positions,
    /// The start value of a variable without its own.
    pub start: i16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Structure {
    pub name: String,
    pub members: Vec<Member>,
    pub positions: Positions,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub name: String,
    pub ty: TypeId,
    pub start: Start,
}

/// A start value. Copies are cheap.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Start {
    /// That of the type: 0, the first value, or those of the members.
    #[default]
    Default,
    Value(Value),
    /// The elements in the order of the memory, each with how often it follows. Together at most
    /// as many as the array has; the others are `Default`.
    List(Arc<[(u32, Start)]>),
    /// Position of the member and its value. For a block of the program the position of the
    /// variable, for a standard block of the member. The others are `Default`.
    Members(Arc<[(u32, Start)]>),
    /// A constant start value of an interface (or reference): points to a variable in `VAR_GLOBAL`
    /// or a `PROGRAM`, with constant member and index steps (R-18.2.3, R-19.2.4).
    Link(LinkStart),
}

/// Target of a constant [`Start::Link`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkStart {
    /// `None` for `Checked::globals[variable]`; `Some(prog)` for
    /// `Checked::pous[prog].variables[variable]`.
    pub program: Option<PouId>,
    pub variable: u32,
    pub steps: Arc<[LinkStep]>,
    /// Concrete block POU of the target instance.
    pub block: PouId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkStep {
    Member(u32),
    /// Constant 0-based element offsets for each dimension.
    Index(Box<[u32]>),
}

/// Bytes and alignment of a variable of a type (section 3 of the design).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// More than the memory can hold is possible.
    pub size: u64,
    pub align: u32,
    /// Structures, arrays and blocks inside each other. 0 for a single value.
    pub depth: u32,
}

/// Places members one after the other. Used for structures and blocks.
#[derive(Copy, Clone, Debug)]
pub struct Packer {
    end: u64,
    align: u32,
    depth: u32,
}

impl Default for Packer {
    fn default() -> Self {
        Self {
            end: 0,
            align: 1,
            depth: 0,
        }
    }
}

impl Packer {
    /// Gives the offset of the next member.
    pub fn add(&mut self, member: Layout) -> u64 {
        let offset = align(self.end, member.align);
        self.end = offset.saturating_add(member.size);
        self.align = self.align.max(member.align);
        self.depth = self.depth.max(member.depth);
        offset
    }

    pub fn finish(self) -> Layout {
        Layout {
            size: align(self.end, self.align),
            align: self.align,
            depth: self.depth + 1,
        }
    }
}

/// As `align_up`, for sizes that may not fit in the memory.
fn align(offset: u64, align: u32) -> u64 {
    match u32::try_from(offset) {
        Ok(offset) if offset < 1 << 31 => align_up(offset, align).into(),
        _ => offset
            .checked_next_multiple_of(align.into())
            .unwrap_or(u64::MAX),
    }
}

/// All types of a project.
#[derive(Clone, Debug)]
pub struct TypeTable {
    types: Vec<Type>,
    layouts: Vec<Option<Layout>>,
    texts: HashMap<u8, TypeId>,
    arrays: HashMap<(Vec<(i32, i32)>, TypeId), TypeId>,
    standard: HashMap<Block, TypeId>,
}

impl Default for TypeTable {
    fn default() -> Self {
        let mut table = Self {
            types: vec![Type::Unknown],
            layouts: vec![None],
            texts: HashMap::new(),
            arrays: HashMap::new(),
            standard: HashMap::new(),
        };
        for ty in Elementary::ALL {
            let id = table.add(Type::Elementary(*ty));
            debug_assert_eq!(id, TypeId::of(*ty));
            table.layouts[id.index()] = Some(Layout {
                size: ty.size().into(),
                align: ty.size(),
                depth: 0,
            });
        }
        table
    }
}

impl TypeTable {
    /// A new type, different from all others.
    pub fn add(&mut self, ty: Type) -> TypeId {
        let id = TypeId(self.types.len() as u32);
        self.types.push(ty);
        self.layouts.push(None);
        id
    }

    pub fn get(&self, id: TypeId) -> &Type {
        &self.types[id.index()]
    }

    /// All types, each behind those that it was made from.
    pub fn ids(&self) -> impl Iterator<Item = TypeId> + use<> {
        (0..self.types.len() as u32).map(TypeId)
    }

    /// Sets the start value of a member of a structure.
    pub fn set_start(&mut self, id: TypeId, member: usize, start: Start) {
        if let Type::Structure(structure) = &mut self.types[id.index()] {
            structure.members[member].start = start;
        }
    }

    pub fn text(&mut self, max: u8) -> TypeId {
        if let Some(id) = self.texts.get(&max) {
            return *id;
        }
        let id = self.add(Type::Text(max));
        self.layouts[id.index()] = Some(Layout {
            size: u64::from(max) + 1,
            align: 1,
            depth: 0,
        });
        self.texts.insert(max, id);
        id
    }

    pub fn array(&mut self, bounds: Vec<(i32, i32)>, element: TypeId) -> TypeId {
        let key = (bounds, element);
        if let Some(id) = self.arrays.get(&key) {
            return *id;
        }
        let bounds = key.0.clone();
        let id = self.add(Type::Array { bounds, element });
        self.arrays.insert(key, id);
        id
    }

    pub fn standard_block(&mut self, block: Block) -> TypeId {
        if let Some(id) = self.standard.get(&block) {
            return *id;
        }
        let id = self.add(Type::StandardBlock(block));
        self.layouts[id.index()] = Some(Layout {
            size: block.size().into(),
            align: block.align(),
            depth: 1,
        });
        self.standard.insert(block, id);
        id
    }

    pub fn elementary(&self, id: TypeId) -> Option<Elementary> {
        match self.get(id) {
            Type::Elementary(ty) => Some(*ty),
            _ => None,
        }
    }

    /// Number of elements of an array over all dimensions.
    pub fn elements(bounds: &[(i32, i32)]) -> u64 {
        let counts = bounds
            .iter()
            .map(|(low, high)| (i64::from(*high) - i64::from(*low) + 1).max(0) as u64);
        counts.fold(1, u64::saturating_mul)
    }

    /// Sets the transitive extended interfaces of an interface type.
    pub fn set_interface_extends(&mut self, id: TypeId, extends: Vec<TypeId>) {
        if let Type::Interface(iface) = &mut self.types[id.index()] {
            iface.extends = extends;
        }
    }

    /// Sets the layout of a block of the program, which depends on its variables.
    pub fn set_layout(&mut self, id: TypeId, layout: Layout) {
        self.layouts[id.index()] = Some(layout);
    }

    /// A type with something unknown in it has no size, and gives the proof that there is an
    /// error. `Err(None)` is for a block of the program before `set_layout`.
    /// Types are never deeper than the limit of R-12.1.2, so this doesn't recurse far.
    pub fn layout(&mut self, id: TypeId) -> Result<Layout, Option<Reported>> {
        if let Some(layout) = self.layouts[id.index()] {
            return Ok(layout);
        }
        id.known()?;
        let layout = match self.get(id) {
            Type::Enumeration(_) => Layout {
                size: 2,
                align: 2,
                depth: 0,
            },
            Type::Interface(_) => Layout {
                size: 8,
                align: 8,
                depth: 0,
            },
            Type::Array { bounds, element } => {
                let (count, element) = (Self::elements(bounds), *element);
                let element = self.layout(element)?;
                Layout {
                    size: element.size.saturating_mul(count),
                    align: element.align,
                    depth: element.depth + 1,
                }
            }
            Type::Structure(structure) => {
                let types: Vec<TypeId> = structure.members.iter().map(|m| m.ty).collect();
                let mut packer = Packer::default();
                for ty in types {
                    packer.add(self.layout(ty)?);
                }
                packer.finish()
            }
            _ => return Err(None),
        };
        self.layouts[id.index()] = Some(layout);
        Ok(layout)
    }

    /// Whether the type is a block or an array of blocks.
    pub fn has_block(&self, id: TypeId) -> bool {
        match self.get(id) {
            Type::Block(..) | Type::StandardBlock(_) => true,
            Type::Array { element, .. } => self.has_block(*element),
            _ => false,
        }
    }

    /// Whether the type is or contains an interface (R-19.1.7: constants cannot hold interfaces).
    pub fn has_interface(&self, id: TypeId) -> bool {
        match self.get(id) {
            Type::Interface(_) => true,
            Type::Array { element, .. } => self.has_interface(*element),
            Type::Structure(s) => s.members.iter().any(|m| self.has_interface(m.ty)),
            _ => false,
        }
    }

    /// How messages call the type.
    pub fn name(&self, id: TypeId) -> String {
        match self.get(id) {
            Type::Unknown => "an unknown type".to_string(),
            Type::Elementary(ty) => ty.name().to_string(),
            Type::Text(max) => format!("STRING[{max}]"),
            Type::Enumeration(enumeration) => enumeration.name.clone(),
            Type::Structure(structure) => structure.name.clone(),
            Type::Block(_, name) => name.clone(),
            Type::Interface(iface) => iface.name.clone(),
            Type::StandardBlock(block) => block.name().to_string(),
            Type::Array { bounds, element } => {
                let bounds: Vec<_> = bounds
                    .iter()
                    .map(|(low, high)| format!("{low}..{high}"))
                    .collect();
                format!("ARRAY[{}] OF {}", bounds.join(", "), self.name(*element))
            }
        }
    }

    /// Whether a value of type `from` can be assigned to `to` (R-5.1.1, R-5.1.3).
    pub fn converts(&self, from: TypeId, to: TypeId) -> bool {
        from == to
            || match (self.get(from), self.get(to)) {
                (Type::Elementary(from), Type::Elementary(to)) => converts(*from, *to),
                (Type::Text(_), Type::Text(_)) => true,
                (Type::Interface(from), Type::Interface(_)) => from.extends.contains(&to),
                _ => false,
            }
    }
}

/// Bit strings, for which the bits count and not a value.
pub fn is_bits(ty: Elementary) -> bool {
    use Elementary::*;
    matches!(ty, Byte | Word | Dword | Lword)
}

pub fn is_integer(ty: Elementary) -> bool {
    use Elementary::*;
    matches!(ty, Sint | Usint | Int | Uint | Dint | Udint | Lint | Ulint)
}

pub fn is_real(ty: Elementary) -> bool {
    matches!(ty, Elementary::Real | Elementary::Lreal)
}

pub fn is_number(ty: Elementary) -> bool {
    is_integer(ty) || is_real(ty)
}

/// Whether a value converts by itself to another type: the table of R-5.1.1.
pub fn converts(from: Elementary, to: Elementary) -> bool {
    use Elementary::*;
    let targets: &[Elementary] = match from {
        Sint => &[Int, Dint, Lint, Real, Lreal],
        Usint => &[Int, Uint, Dint, Udint, Lint, Ulint, Real, Lreal],
        Int => &[Dint, Lint, Real, Lreal],
        Uint => &[Dint, Udint, Lint, Ulint, Real, Lreal],
        Dint => &[Lint, Lreal],
        Udint => &[Lint, Ulint, Lreal],
        Real => &[Lreal],
        Byte => &[Word, Dword, Lword],
        Word => &[Dword, Lword],
        Dword => &[Lword],
        Bool | Lint | Ulint | Lreal | Lword | Time => &[],
    };
    targets.contains(&to)
}

/// The common type of two numbers or two bit strings (R-6.3.1).
pub fn common(a: Elementary, b: Elementary) -> Option<Elementary> {
    common_of(&[a, b])
}

/// The common type of all these numbers or bit strings (R-9.5.8).
pub fn common_of(all: &[Elementary]) -> Option<Elementary> {
    use Elementary::*;
    const ORDER: [Elementary; 14] = [
        Sint, Usint, Int, Uint, Dint, Udint, Lint, Ulint, Real, Lreal, Byte, Word, Dword, Lword,
    ];
    let fits = |from: Elementary, to| from == to || converts(from, to);
    ORDER
        .into_iter()
        .find(|ty| all.iter().all(|from| fits(*from, *ty)))
}

/// The type in which a number is calculated as a real (R-6.4.9). `None` for LINT and ULINT, and
/// for what isn't a number.
pub fn as_real(ty: Elementary) -> Option<Elementary> {
    use Elementary::*;
    match ty {
        Real | Lreal => Some(ty),
        _ if converts(ty, Real) => Some(Real),
        _ if converts(ty, Lreal) => Some(Lreal),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(size: u64, align: u32, depth: u32) -> Result<Layout, Option<Reported>> {
        Ok(Layout { size, align, depth })
    }

    fn structure(types: &mut TypeTable, members: &[TypeId]) -> TypeId {
        let members: Vec<_> = members
            .iter()
            .enumerate()
            .map(|(i, ty)| Member {
                name: format!("m{i}"),
                ty: *ty,
                start: Start::Default,
            })
            .collect();
        types.add(Type::Structure(Structure {
            name: "S".to_string(),
            positions: Positions::new(members.iter().map(|m| m.name.as_str())),
            members,
        }))
    }

    #[test]
    fn sizes_follow_the_design() {
        let mut types = TypeTable::default();
        assert_eq!(types.layout(TypeId::BOOL), layout(1, 1, 0));
        assert_eq!(types.layout(TypeId::TIME), layout(8, 8, 0));
        let text = types.text(20);
        assert_eq!(types.layout(text), layout(21, 1, 0));
        // BOOL, LREAL, BOOL: gaps in front of the LREAL and at the end.
        let inner = structure(&mut types, &[TypeId::BOOL, TypeId::LREAL, TypeId::BOOL]);
        assert_eq!(types.layout(inner), layout(24, 8, 1));
        let array = types.array(vec![(1, 2), (0, 2)], inner);
        assert_eq!(types.layout(array), layout(6 * 24, 8, 2));
        let outer = structure(&mut types, &[text, TypeId::INT, array]);
        assert_eq!(types.layout(outer), layout(24 + 6 * 24, 8, 3));
        let timer = types.standard_block(Block::Ton);
        assert_eq!(types.layout(timer), layout(32, 8, 1));
    }

    #[test]
    fn a_size_never_overflows() {
        let mut types = TypeTable::default();
        let all = (i32::MIN, i32::MAX);
        let array = types.array(vec![all; 6], TypeId::LREAL);
        assert_eq!(types.layout(array).map(|l| l.size), Ok(u64::MAX));
        let outer = structure(&mut types, &[array, TypeId::LREAL]);
        assert_eq!(types.layout(outer).map(|l| l.size), Ok(u64::MAX));
    }

    #[test]
    fn the_packer_gives_offsets() {
        let mut types = TypeTable::default();
        let mut packer = Packer::default();
        let mut add = |ty| packer.add(types.layout(ty).unwrap());
        assert_eq!(add(TypeId::BOOL), 0);
        assert_eq!(add(TypeId::INT), 2);
        assert_eq!(add(TypeId::BOOL), 4);
        assert_eq!(add(TypeId::REAL), 8);
        assert_eq!(packer.finish(), layout(12, 4, 1).unwrap());
        assert_eq!(Packer::default().finish(), layout(0, 1, 1).unwrap());
    }

    #[test]
    fn the_same_array_is_the_same_type() {
        let mut types = TypeTable::default();
        let a = types.array(vec![(1, 2)], TypeId::INT);
        assert_eq!(a, types.array(vec![(1, 2)], TypeId::INT));
        assert_ne!(a, types.array(vec![(0, 1)], TypeId::INT));
        assert_ne!(a, types.array(vec![(1, 2)], TypeId::DINT));
        assert_eq!(types.name(a), "ARRAY[1..2] OF INT");
        assert_ne!(types.text(5), types.text(6));
    }

    #[test]
    fn a_common_type_holds_both() {
        for a in Elementary::ALL {
            for b in Elementary::ALL {
                let found = common(*a, *b);
                assert_eq!(found, common(*b, *a), "{a:?} {b:?}");
                if let Some(ty) = found {
                    let fits = |from: Elementary| from == ty || converts(from, ty);
                    assert!(fits(*a) && fits(*b), "{a:?} {b:?} {ty:?}");
                }
                if converts(*a, *b) {
                    assert_eq!(found, Some(*b), "{a:?} {b:?}");
                }
            }
        }
    }
}
