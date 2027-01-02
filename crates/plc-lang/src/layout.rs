//! Where everything is in the memory (section 3 of `docs/design/language.md`), and the bytes of
//! start values.

use std::collections::HashMap;

use plc_vm::memory::DATA_START;

use super::ast::PouKind;
use super::literal::{Address, Value};
use super::tree::{Checked, Class, PouId, Variable};
use super::types::{Layout, LinkStart, LinkStep, Packer, Start, Type, TypeId, TypeTable};

/// Where a variable is.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Home {
    /// An address in the memory.
    Memory(u32),
    /// Bytes from the start of the frame of its POU.
    Frame(u32),
    /// Bytes from the start of the current instance.
    This(u32),
    /// A `VAR_IN_OUT`: the number of its reference in the POU.
    Ref(u16),
    Io(Address),
    /// A constant. It gets a place in the memory when a structure or array is used.
    Constant,
}

/// The size of every type and the places of all members.
pub struct Layouts {
    types: Vec<Layout>,
    /// For structures by member, for blocks by variable of the POU or by member. 0 for a
    /// variable that isn't in the instance.
    offsets: HashMap<TypeId, Vec<u32>>,
    /// Every type has a size. Without an error in the program that is always so.
    pub is_complete: bool,
}

impl Layouts {
    pub fn new(checked: &mut Checked) -> Self {
        let none = Layout {
            size: 0,
            align: 1,
            depth: 0,
        };
        let ids: Vec<TypeId> = checked.types.ids().collect();
        let layout = |id: &TypeId| checked.types.layout(*id).ok();
        let found: Vec<Option<Layout>> = ids.iter().map(layout).collect();
        let mut both = ids.iter().zip(&found);
        let is_complete = both.all(|(id, layout)| layout.is_some() || id.is_unknown());
        let mut layouts = Self {
            types: found
                .into_iter()
                .map(|layout| layout.unwrap_or(none))
                .collect(),
            offsets: HashMap::new(),
            is_complete,
        };
        for id in ids {
            let offsets = match checked.types.get(id) {
                Type::Structure(structure) => {
                    let mut packer = Packer::default();
                    let members = structure.members.iter();
                    members
                        .map(|member| small(packer.add(layouts.of(member.ty))))
                        .collect()
                }
                Type::Block(pou, _) => {
                    let mut packer = Packer::default();
                    let variables = checked.pous[pou.0 as usize].variables.iter();
                    variables
                        .map(|v| match is_member(v) {
                            true => small(packer.add(layouts.of(v.ty))),
                            false => 0,
                        })
                        .collect()
                }
                Type::StandardBlock(block) => block.members().iter().map(|m| m.offset).collect(),
                _ => continue,
            };
            layouts.offsets.insert(id, offsets);
        }
        layouts
    }

    pub fn of(&self, ty: TypeId) -> Layout {
        self.types[ty.index()]
    }

    /// Bytes of a variable of this type.
    pub fn size(&self, ty: TypeId) -> u32 {
        small(self.of(ty).size)
    }

    /// Where a member of a structure or block is in it.
    pub fn offset(&self, ty: TypeId, member: usize) -> u32 {
        let offsets = self.offsets.get(&ty);
        offsets.and_then(|o| o.get(member)).copied().unwrap_or(0)
    }
}

/// A size that is too large for the memory stays too large.
fn small(size: u64) -> u32 {
    size.try_into().unwrap_or(u32::MAX)
}

/// Whether a variable of a FUNCTION_BLOCK is in its instances.
pub fn is_member(variable: &Variable) -> bool {
    matches!(variable.class, Class::Var | Class::Input | Class::Output)
}

/// Places variables one after the other. Sizes that are too large don't overflow.
#[derive(Copy, Clone, Debug, Default)]
pub struct Bump {
    pub end: u64,
}

impl Bump {
    pub fn add(&mut self, layout: Layout) -> u32 {
        let start = self.end.next_multiple_of(layout.align.into());
        self.end = start.saturating_add(layout.size).min(1 << 40);
        small(start)
    }
}

/// The places of all variables, except the temporary ones that the emitter needs itself.
pub struct Homes {
    pub globals: Vec<Home>,
    /// For each POU, by the position of the variable.
    pub pous: Vec<Vec<Home>>,
    /// Bytes of the data: the variables that keep their value.
    pub data: u64,
    /// The frame of each POU.
    pub frames: Vec<Frame>,
}

/// What is in the frame of a POU, as far as the source text says it.
#[derive(Clone, Default)]
pub struct Frame {
    /// Bytes from the start that the caller sees: the inputs, the result and the outputs of a
    /// FUNCTION.
    pub parameters: u32,
    /// Its variables, with the parameters.
    pub variables: Bump,
    /// The length of each `VAR_IN_OUT`.
    pub in_outs: Vec<u32>,
}

impl Homes {
    /// `is_used` tells for each POU whether it needs a frame. Of those in `is_declared` only the
    /// parameters count: calls of another version go by them.
    pub fn new(
        checked: &Checked,
        layouts: &Layouts,
        is_used: &[bool],
        is_declared: &[bool],
    ) -> Self {
        let mut data = Bump::default();
        let mut keep = |variable: &Variable| match (variable.class, variable.at) {
            (Class::Constant, _) => Home::Constant,
            (_, Some(address)) => Home::Io(address),
            _ => Home::Memory(data.add(layouts.of(variable.ty)).saturating_add(DATA_START)),
        };
        let globals = checked.globals.iter().map(&mut keep).collect();
        let mut frames = vec![Frame::default(); checked.pous.len()];
        let mut pous = Vec::with_capacity(checked.pous.len());
        let uses = is_used.iter().zip(is_declared);
        for ((pou, (is_used, is_declared)), frame) in checked.pous.iter().zip(uses).zip(&mut frames)
        {
            let mut homes = vec![Home::Constant; pou.variables.len()];
            if !is_used && !is_declared {
                pous.push(homes);
                continue;
            }
            // The parameters come first, for the caller. The inputs of a FUNCTION stand before
            // what gets a start value in each call, so that this is one piece.
            let part = |class| match class {
                Class::Input => 0,
                Class::Result | Class::Output => 1,
                _ => 2,
            };
            for number in 0..3 {
                for (home, variable) in homes.iter_mut().zip(&pou.variables) {
                    let is_own = matches!(variable.class, Class::Var | Class::Temp);
                    if part(variable.class) != number || (is_own && !is_used) {
                        continue;
                    }
                    *home = match (pou.kind, variable.class) {
                        (_, Class::Constant) => Home::Constant,
                        (_, Class::InOut) => {
                            frame.in_outs.push(layouts.size(variable.ty));
                            // Too many of them are refused before this number is used.
                            Home::Ref((frame.in_outs.len() - 1) as u16)
                        }
                        (PouKind::Program, Class::Var) => keep(variable),
                        (PouKind::FunctionBlock, _) if is_member(variable) => Home::This(0),
                        _ => Home::Frame(frame.variables.add(layouts.of(variable.ty))),
                    };
                }
                if number == 1 {
                    frame.parameters = small(frame.variables.end);
                }
            }
            if let Some(block) = pou.block {
                for (position, home) in homes.iter_mut().enumerate() {
                    if let Home::This(offset) = home {
                        *offset = layouts.offset(block, position);
                    }
                }
            }
            pous.push(homes);
        }
        Self {
            globals,
            pous,
            data: data.end,
            frames,
        }
    }
}

/// Writes start values as bytes.
pub struct Starts<'a> {
    pub checked: &'a Checked,
    pub layouts: &'a Layouts,
    pub homes: &'a Homes,
    pub blocks: &'a HashMap<PouId, u16>,
}

impl Starts<'_> {
    /// The 8-byte link value for a constant [`LinkStart`], or `None` when the target isn't in
    /// memory or has no block number.
    pub fn link_value(&self, link: &LinkStart) -> Option<u64> {
        let (home, mut ty) = match link.program {
            None => {
                let i = link.variable as usize;
                (self.homes.globals.get(i)?, self.checked.globals.get(i)?.ty)
            }
            Some(pou) => {
                let (p, i) = (pou.0 as usize, link.variable as usize);
                (
                    self.homes.pous.get(p)?.get(i)?,
                    self.checked.pous.get(p)?.variables.get(i)?.ty,
                )
            }
        };
        let Home::Memory(mut address) = *home else {
            return None;
        };
        let types = &self.checked.types;
        for step in link.steps.iter() {
            match (step, types.get(ty)) {
                (LinkStep::Member(member), of) => {
                    let member = *member as usize;
                    address = address.saturating_add(self.layouts.offset(ty, member));
                    ty = match of {
                        Type::Structure(structure) => structure.members.get(member)?.ty,
                        Type::Block(pou, _) => {
                            self.checked
                                .pous
                                .get(pou.0 as usize)?
                                .variables
                                .get(member)?
                                .ty
                        }
                        Type::StandardBlock(block) => TypeId::of(block.members().get(member)?.ty),
                        _ => return None,
                    };
                }
                (LinkStep::Index(offsets), Type::Array { bounds, element }) => {
                    ty = *element;
                    let mut stride = u64::from(self.layouts.size(ty)) * TypeTable::elements(bounds);
                    for (&offset, &(low, high)) in offsets.iter().zip(bounds) {
                        let count = TypeTable::elements(&[(low, high)]);
                        stride /= count;
                        address = address.saturating_add(offset.saturating_mul(stride as u32));
                    }
                }
                _ => return None,
            }
        }
        let number = *self.blocks.get(&link.block)?;
        Some(plc_vm::link(address, number))
    }

    /// The bytes of a variable with this start value.
    pub fn bytes(&self, ty: TypeId, start: &Start) -> Vec<u8> {
        let mut bytes = vec![0; self.layouts.size(ty) as usize];
        self.write(ty, start, &mut bytes);
        bytes
    }

    /// `out` is as long as the type and holds only zeros.
    pub fn write(&self, ty: TypeId, start: &Start, out: &mut [u8]) {
        let types = &self.checked.types;
        match (types.get(ty), start) {
            (_, Start::Value(value)) => write_value(types, ty, value, out),
            (_, Start::Link(link)) => {
                if let Some(bits) = self.link_value(link) {
                    out.copy_from_slice(&bits.to_le_bytes());
                }
            }
            (Type::Enumeration(enumeration), _) => {
                write_value(types, ty, &Value::Int(enumeration.start.into()), out);
            }
            (Type::Structure(structure), _) => {
                let members = structure.members.iter().map(|m| Some((m.ty, &m.start)));
                self.write_members(ty, members.collect(), start, out);
            }
            (Type::Block(pou, _), _) => {
                let variables = self.checked.pous[pou.0 as usize].variables.iter();
                let members = variables.map(|v| is_member(v).then_some((v.ty, &v.start)));
                self.write_members(ty, members.collect(), start, out);
            }
            (Type::StandardBlock(block), _) => {
                let members = block.members().iter();
                let members = members.map(|m| Some((TypeId::of(m.ty), &Start::Default)));
                self.write_members(ty, members.collect(), start, out);
            }
            (Type::Array { element, .. }, _) => self.write_elements(*element, start, out),
            // Everything else starts with 0.
            _ => {}
        }
    }

    fn write_members<'s>(
        &self,
        ty: TypeId,
        mut members: Vec<Option<(TypeId, &'s Start)>>,
        start: &'s Start,
        out: &mut [u8],
    ) {
        if let Start::Members(given) = start {
            for (position, value) in given.iter() {
                if let Some(member) = &mut members[*position as usize] {
                    member.1 = value;
                }
            }
        }
        // What isn't in an instance has no place in it.
        let members = members.into_iter().enumerate();
        for (position, (member, start)) in members.filter_map(|(i, m)| Some((i, m?))) {
            let offset = self.layouts.offset(ty, position) as usize;
            let len = self.layouts.size(member) as usize;
            self.write(member, start, &mut out[offset..offset + len]);
        }
    }

    fn write_elements(&self, element: TypeId, start: &Start, mut out: &mut [u8]) {
        let size = self.layouts.size(element) as usize;
        let mut repeat = |count: usize, start: &Start| {
            let (part, rest) = std::mem::take(&mut out).split_at_mut(count * size);
            if let Some(first) = part.get_mut(..size) {
                self.write(element, start, first);
                if first.iter().any(|byte| *byte != 0) {
                    for at in 1..count {
                        part.copy_within(..size, at * size);
                    }
                }
            }
            out = rest;
            out.len() / size
        };
        let mut left = repeat(0, &Start::Default);
        if let Start::List(list) = start {
            for (count, value) in list.iter() {
                left = repeat(*count as usize, value);
            }
        }
        repeat(left, &Start::Default);
    }
}

fn write_value(types: &TypeTable, ty: TypeId, value: &Value, out: &mut [u8]) {
    match value {
        Value::Text(text) => {
            let max = match types.get(ty) {
                Type::Text(max) => usize::from(*max),
                _ => 0,
            };
            let len = text.len().min(max);
            out[0] = len as u8;
            out[1..=len].copy_from_slice(&text[..len]);
        }
        single => {
            let len = out.len();
            out.copy_from_slice(&bits(single).to_le_bytes()[..len]);
        }
    }
}

/// The bits of a single value, in the low end. 0 for a text.
pub fn bits(value: &Value) -> u64 {
    match value {
        Value::Bool(value) => u64::from(*value),
        // The low 64 bits, for a negative number too.
        Value::Int(value) => *value as u64,
        Value::Real(value) => value.to_bits().into(),
        Value::Lreal(value) => value.to_bits(),
        Value::Text(_) => 0,
    }
}
