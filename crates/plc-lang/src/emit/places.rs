//! Variables: where they are, reading and writing them.

use plc_vm::memory::{DATA_START, OUTPUTS_START};
use plc_vm::{Elementary, IndexTable, IntType, MemType, Op};

use super::Emitter;
use crate::ast::PouKind;
use crate::consts::{evaluate, integer_value};
use crate::layout::Home;
use crate::literal::{AddressSize, Value};
use crate::tree::{Base, Class, Expression, Place, Step, Variable};
use crate::types::{Type, TypeId, TypeTable};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Location {
    /// An address in the memory.
    Memory(u32),
    /// Bytes from the start of the frame.
    Frame(u32),
    /// Bytes from the start of the current instance.
    This(u32),
    /// Bytes behind the address in a reference.
    Ref(u16, u32),
    /// Bytes behind the address on top of the stack.
    Stack(u32),
}

/// Something with an address, that an instruction can read and write.
#[derive(Copy, Clone, Debug)]
pub struct Spot {
    pub location: Location,
    /// Only one bit, of something with this type.
    pub bit: Option<(MemType, u8)>,
}

impl Spot {
    pub fn at(address: u32) -> Self {
        Self {
            location: Location::Memory(address),
            bit: None,
        }
    }

    pub fn in_frame(offset: u32) -> Self {
        Self {
            location: Location::Frame(offset),
            bit: None,
        }
    }

    pub fn on_ref(slot: u16) -> Self {
        Self {
            location: Location::Ref(slot, 0),
            bit: None,
        }
    }

    /// `offset` bytes further.
    pub fn plus(self, offset: u32) -> Self {
        let location = match self.location {
            Location::Memory(at) => Location::Memory(at.saturating_add(offset)),
            Location::Frame(at) => Location::Frame(at.saturating_add(offset)),
            Location::This(at) => Location::This(at.saturating_add(offset)),
            Location::Ref(slot, at) => Location::Ref(slot, at.saturating_add(offset)),
            Location::Stack(at) => Location::Stack(at.saturating_add(offset)),
        };
        Self { location, ..self }
    }

    pub fn is_on_stack(self) -> bool {
        matches!(self.location, Location::Stack(_))
    }
}

/// How a single value is stored. `None` for a STRING, structure, array or block.
pub fn mem_type(types: &TypeTable, ty: TypeId) -> Option<MemType> {
    match types.get(ty) {
        Type::Elementary(elementary) => Some(elementary.mem_type()),
        Type::Enumeration(_) => Some(MemType::I16),
        _ => None,
    }
}

impl<'a> Emitter<'a> {
    pub fn is_single(&self, ty: TypeId) -> bool {
        mem_type(&self.checked.types, ty).is_some()
    }

    /// The type of calculations. `None` when it isn't an integer, bit string, enumeration or
    /// TIME.
    pub fn int_type(&self, ty: TypeId) -> Option<IntType> {
        match self.checked.types.get(ty) {
            Type::Elementary(elementary) => elementary.int_type(),
            Type::Enumeration(_) => Some(IntType::I16),
            _ => None,
        }
    }

    pub fn elementary(&self, ty: TypeId) -> Option<Elementary> {
        self.checked.types.elementary(ty)
    }

    /// Whether 64 bits are compared without a sign.
    pub fn is_unsigned(&self, ty: TypeId) -> bool {
        self.int_type(ty) == Some(IntType::U64)
    }

    /// A variable of this POU as a whole.
    pub fn variable_spot(&mut self, position: u32) -> Spot {
        self.base_spot(Base::Local(position))
    }

    fn base_spot(&mut self, base: Base) -> Spot {
        let (home, key, variable) = match base {
            Base::Io(address) => {
                let spot = Spot::at(address.area.address(address.byte));
                let is_bit = address.size == AddressSize::Bit;
                let bit = is_bit.then_some((MemType::U8, address.bit));
                return Spot { bit, ..spot };
            }
            Base::Global(position) => {
                let i = position as usize;
                (self.homes.globals[i], None, &self.checked.globals[i])
            }
            Base::Local(position) => {
                let i = position as usize;
                let home = self.homes.pous[self.pou][i];
                (home, Some(self.pou), &self.current().variables[i])
            }
            Base::Program(pou, position) => {
                let (p, i) = (pou.0 as usize, position as usize);
                let home = self.homes.pous[p][i];
                (home, Some(p), &self.checked.pous[p].variables[i])
            }
            Base::This => {
                return Spot {
                    location: Location::This(0),
                    bit: None,
                }
            }
        };
        match home {
            Home::Memory(at) => Spot::at(at),
            Home::Frame(offset) => Spot::in_frame(offset),
            Home::This(offset) => Spot {
                location: Location::This(offset),
                bit: None,
            },
            Home::Ref(slot) => Spot::on_ref(slot),
            Home::Io(address) => self.base_spot(Base::Io(address)),
            Home::Constant => {
                let (Base::Global(position) | Base::Local(position) | Base::Program(_, position)) =
                    base
                else {
                    return self.no_place();
                };
                self.constant_spot(key, position, variable)
            }
        }
    }

    /// The memory of a constant structure or array.
    fn constant_spot(&mut self, pou: Option<usize>, position: u32, variable: &Variable) -> Spot {
        let key = (pou, position);
        if let Some(at) = self.placed.get(&key) {
            return Spot::at(*at);
        }
        let bytes = self.starts.bytes(variable.ty, &variable.start);
        let align = self.layouts.of(variable.ty).align as usize;
        let at = self.constant(bytes, align);
        self.placed.insert(key, at);
        Spot::at(at)
    }

    /// For a place that can't exist.
    fn no_place(&mut self) -> Spot {
        self.broken();
        Spot::at(0)
    }

    /// Finds the memory of a place. A variable index leaves an address on the stack, and each
    /// index is checked before the next one is evaluated (R-6.9.4).
    pub fn spot(&mut self, place: &'a Place) -> Spot {
        let checked = self.checked;
        let mut steps = place.steps.as_slice();
        // A member of THIS is a variable of the block, and that can be a constant.
        if let (Base::This, [Step::Member(member), rest @ ..]) = (place.base, steps) {
            let owner = checked.owner(self.pou);
            let owner = owner.map(|owner| (owner.0 as usize, &checked.pous[owner.0 as usize]));
            let variable = owner.and_then(|(_, pou)| pou.variables.get(*member as usize));
            let (Some((owner, pou)), Some(variable)) = (owner, variable) else {
                return self.no_place();
            };
            let base = match (variable.class, pou.block) {
                (Class::Constant, _) => self.constant_spot(Some(owner), *member, variable),
                (Class::Var | Class::Input | Class::Output, Some(block)) => Spot {
                    location: Location::This(self.layouts.offset(block, *member as usize)),
                    bit: None,
                },
                _ => return self.no_place(),
            };
            steps = rest;
            return self.steps(base, variable.ty, steps, place.bit);
        }
        let spot = self.base_spot(place.base);
        let ty = match place.base {
            Base::Global(i) => checked.globals[i as usize].ty,
            Base::Local(i) => self.current().variables[i as usize].ty,
            Base::Program(pou, i) => checked.pous[pou.0 as usize].variables[i as usize].ty,
            Base::Io(_) | Base::This => place.ty,
        };
        self.steps(spot, ty, steps, place.bit)
    }

    fn steps(
        &mut self,
        mut spot: Spot,
        mut ty: TypeId,
        steps: &'a [Step],
        bit: Option<u8>,
    ) -> Spot {
        let checked = self.checked;
        let types = &checked.types;
        for step in steps {
            match (step, types.get(ty)) {
                (Step::Member(member), of) => {
                    let member = *member as usize;
                    spot = spot.plus(self.layouts.offset(ty, member));
                    ty = match of {
                        Type::Structure(structure) => structure.members[member].ty,
                        Type::Block(pou, _) => checked.pous[pou.0 as usize].variables[member].ty,
                        Type::StandardBlock(block) => TypeId::of(block.members()[member].ty),
                        _ => return self.no_place(),
                    };
                }
                (Step::Index(indexes), Type::Array { bounds, element }) => {
                    ty = *element;
                    let mut stride = u64::from(self.layouts.size(ty)) * TypeTable::elements(bounds);
                    for (index, (low, high)) in indexes.iter().zip(bounds) {
                        let count = TypeTable::elements(&[(*low, *high)]);
                        // Arrays are never larger than the memory, so all of this fits.
                        stride /= count;
                        let (count, stride) = (count as u32, stride as u32);
                        if let Some(value) = integer_value(types, index) {
                            let element = value - i128::from(*low);
                            spot = spot.plus(element as u32 * stride);
                            continue;
                        }
                        self.push(spot);
                        self.value(index);
                        let before = self.at(index.span);
                        self.code.index(IndexTable {
                            low: *low,
                            count,
                            stride,
                        });
                        self.code.line = before;
                        spot = Spot {
                            location: Location::Stack(0),
                            bit: None,
                        };
                    }
                }
                _ => return self.no_place(),
            }
        }
        if let (Some(bit), Some(whole)) = (bit, mem_type(types, ty)) {
            spot.bit = Some((whole, bit));
        }
        spot
    }

    /// Puts the address on the stack, when it isn't there yet.
    pub fn push(&mut self, spot: Spot) {
        let offset = match spot.location {
            Location::Memory(at) => return self.code.op(Op::Addr { at }),
            Location::Frame(offset) => return self.code.op(Op::AddrFrame { offset }),
            Location::This(offset) => return self.code.op(Op::AddrThis { offset }),
            Location::Ref(slot, offset) => {
                self.code.op(Op::RefGet { slot });
                offset
            }
            Location::Stack(offset) => offset,
        };
        if offset > 0 {
            self.code.op(Op::Offset { offset });
        }
    }

    /// Takes the address from the stack into a hidden reference, so that it can be used more
    /// than once. `len` is what must be behind it.
    pub fn off_stack(&mut self, spot: Spot, len: u32) -> Spot {
        if !spot.is_on_stack() {
            return spot;
        }
        self.push(spot);
        let slot = self.hidden_ref(len);
        self.code.op(Op::RefSet { slot });
        Spot {
            bit: spot.bit,
            ..Spot::on_ref(slot)
        }
    }

    /// Reads a single value.
    pub fn load(&mut self, spot: Spot, ty: TypeId) {
        match spot.bit {
            Some((whole, bit)) => {
                self.load_as(spot, whole);
                self.code.op(Op::BitGet { bit });
            }
            None => match mem_type(&self.checked.types, ty) {
                Some(ty) => self.load_as(spot, ty),
                None => self.broken(),
            },
        }
    }

    fn load_as(&mut self, spot: Spot, ty: MemType) {
        match spot.location {
            Location::Memory(at) => self.code.op(Op::Load { ty, at }),
            Location::Frame(offset) => self.code.op(Op::LoadFrame { ty, offset }),
            Location::This(offset) => self.code.op(Op::LoadThis { ty, offset }),
            Location::Ref(..) | Location::Stack(_) => {
                self.push(spot);
                self.code.op(Op::LoadAt { ty });
            }
        }
    }

    /// Writes a single value, which is on top of the stack, or below the address.
    pub fn store(&mut self, spot: Spot, ty: TypeId) {
        self.writes(spot, self.layouts.size(ty));
        match spot.bit {
            Some((whole, bit)) => {
                // The address is needed twice.
                let spot = self.off_stack(spot, whole.size());
                self.load_as(spot, whole);
                self.code.op(Op::BitSet { bit });
                self.store_as(spot, whole);
            }
            None => match mem_type(&self.checked.types, ty) {
                Some(ty) => self.store_as(spot, ty),
                None => self.broken(),
            },
        }
    }

    fn store_as(&mut self, spot: Spot, ty: MemType) {
        match spot.location {
            Location::Memory(at) => self.code.op(Op::Store { ty, at }),
            Location::Frame(offset) => self.code.op(Op::StoreFrame { ty, offset }),
            Location::This(offset) => self.code.op(Op::StoreThis { ty, offset }),
            Location::Ref(..) | Location::Stack(_) => {
                self.push(spot);
                self.code.op(Op::StoreAt { ty });
            }
        }
    }

    /// Remembers which outputs the program writes (R-14.2.6).
    pub fn writes(&mut self, spot: Spot, len: u32) {
        let Location::Memory(at) = spot.location else {
            return;
        };
        if !self.code.reachable || at >= DATA_START {
            return;
        }
        // Bit 8 of a word is bit 0 of its second byte (R-10.2.3).
        let (at, len, bits) = match spot.bit {
            Some((_, bit)) => (at + u32::from(bit / 8), 1, 1 << (bit % 8)),
            None => (at, len, 0xFF),
        };
        for at in at..at + len {
            let byte = at.checked_sub(OUTPUTS_START).map(|byte| byte as usize);
            if let Some(byte) = byte.and_then(|byte| self.written.get_mut(byte)) {
                *byte |= bits;
            }
        }
    }

    /// The value, when it is a constant and a single value.
    pub fn single_constant(&self, value: &Expression) -> Option<Value> {
        let types = &self.checked.types;
        let value = evaluate(types, value).ok()?;
        (!matches!(value, Value::Text(_))).then_some(value)
    }

    /// Whether it is in the instance of this POU.
    pub fn is_in_this(&self, base: Base) -> bool {
        match base {
            Base::This => true,
            Base::Local(i) => {
                let variable = &self.current().variables[i as usize];
                self.current().kind == PouKind::FunctionBlock && crate::layout::is_member(variable)
            }
            Base::Global(_) | Base::Program(..) | Base::Io(_) => false,
        }
    }

    /// Whether something with this base lies behind a reference.
    pub fn is_ref(&self, base: Base) -> bool {
        match base {
            Base::Local(i) => self.current().variables[i as usize].class == Class::InOut,
            Base::Global(_) | Base::Program(..) | Base::Io(_) | Base::This => false,
        }
    }
}
