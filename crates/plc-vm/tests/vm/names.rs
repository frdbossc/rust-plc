//! Makes symbols by hand, with the layout that the compiler gives them.

use plc_vm::memory::{align_up, DATA_START};
use plc_vm::{Block, Elementary, Flags, Kind, Numbered, Place, Symbol, Symbols, TypeDef, TypeId};

pub const NONE: Flags = Flags::NONE;
pub const RETAIN: Flags = Flags {
    retain: true,
    ..Flags::NONE
};

#[derive(Clone)]
pub struct Names {
    types: Vec<TypeDef>,
    globals: Vec<Symbol>,
    members: Vec<Symbol>,
    numbered: Vec<Numbered>,
    /// The first byte after all variables.
    pub end: u32,
}

impl Names {
    pub fn new() -> Self {
        Self {
            types: Vec::new(),
            globals: Vec::new(),
            members: Vec::new(),
            numbered: Vec::new(),
            end: DATA_START,
        }
    }

    pub fn add(&mut self, ty: TypeDef) -> TypeId {
        self.types.push(ty);
        TypeId(self.types.len() as u32 - 1)
    }

    pub fn elementary(&mut self, ty: Elementary) -> TypeId {
        self.add(TypeDef::Elementary(ty))
    }

    pub fn text(&mut self, max: u8) -> TypeId {
        self.add(TypeDef::Text { max })
    }

    pub fn enumeration(&mut self, name: &str, values: &[(&str, i16)]) -> TypeId {
        let value = |(name, number): &(&str, i16)| (name.to_string(), *number);
        self.add(TypeDef::Enumeration {
            name: name.to_string(),
            values: values.iter().map(value).collect(),
        })
    }

    pub fn array(&mut self, bounds: &[(i32, i32)], element: TypeId) -> TypeId {
        self.add(TypeDef::Array {
            bounds: bounds.to_vec(),
            element,
            stride: self.size(element),
        })
    }

    pub fn structure(
        &mut self,
        name: &str,
        kind: Kind,
        members: &[(&str, TypeId, Flags)],
    ) -> TypeId {
        let mut end = 0;
        let mut align = 1;
        let members = members
            .iter()
            .map(|(name, ty, flags)| {
                align = self.align(*ty).max(align);
                let at = align_up(end, self.align(*ty));
                end = at + self.size(*ty);
                symbol(name, *ty, at, *flags)
            })
            .collect();
        self.add(TypeDef::Structure {
            name: name.to_string(),
            kind,
            size: align_up(end, align).max(1),
            members,
        })
    }

    /// A standard block with its real layout.
    pub fn standard(&mut self, block: Block) -> TypeId {
        let members = block
            .members()
            .iter()
            .map(|m| symbol(m.name, self.elementary(m.ty), m.offset, m.flags))
            .collect();
        self.add(TypeDef::Structure {
            name: block.name().to_string(),
            kind: Kind::Block,
            size: block.size(),
            members,
        })
    }

    /// Gives the type a number. `is` has the other types that it can be used as.
    pub fn number(&mut self, ty: TypeId, is: &[TypeId]) -> u16 {
        let mut is = [is, &[ty]].concat();
        is.sort_unstable();
        self.numbered.push(Numbered { ty, is });
        self.numbered.len() as u16 - 1
    }

    fn place(&mut self, name: &str, ty: TypeId, flags: Flags) -> Symbol {
        let at = align_up(self.end, self.align(ty));
        self.end = at + self.size(ty);
        symbol(name, ty, at, flags)
    }

    /// A global variable. Gives its address.
    pub fn global(&mut self, name: &str, ty: TypeId, flags: Flags) -> u32 {
        let symbol = self.place(name, ty, flags);
        self.globals.push(symbol);
        self.end - self.size(ty)
    }

    /// A variable of the PROGRAM. Gives its address.
    pub fn var(&mut self, name: &str, ty: TypeId, flags: Flags) -> u32 {
        let symbol = self.place(name, ty, flags);
        self.members.push(symbol);
        self.end - self.size(ty)
    }

    /// A variable of the PROGRAM with `AT`.
    pub fn at(&mut self, name: &str, ty: TypeId, place: Place) {
        self.members.push(Symbol {
            place,
            ..symbol(name, ty, 0, Flags::NONE)
        });
    }

    /// With the PROGRAM `Main`.
    pub fn build(mut self) -> Symbols {
        let members = std::mem::take(&mut self.members);
        let ty = self.add(TypeDef::Structure {
            name: "Main".to_string(),
            kind: Kind::Program,
            size: 0,
            members,
        });
        self.globals.push(symbol("Main", ty, 0, Flags::NONE));
        Symbols {
            types: self.types,
            roots: self.globals,
            numbered: self.numbered,
        }
    }

    fn size(&self, ty: TypeId) -> u32 {
        match &self.types[ty.0 as usize] {
            TypeDef::Elementary(ty) => ty.size(),
            TypeDef::Text { max } => u32::from(*max) + 1,
            TypeDef::Enumeration { .. } => 2,
            TypeDef::Reference { .. } | TypeDef::Interface { .. } => 8,
            TypeDef::Structure { size, .. } => *size,
            TypeDef::Array { bounds, stride, .. } => {
                let counts = bounds.iter().map(|(low, high)| high.abs_diff(*low) + 1);
                counts.product::<u32>() * stride
            }
        }
    }

    fn align(&self, ty: TypeId) -> u32 {
        match &self.types[ty.0 as usize] {
            TypeDef::Elementary(ty) => ty.size(),
            TypeDef::Text { .. } => 1,
            TypeDef::Enumeration { .. } => 2,
            TypeDef::Reference { .. } | TypeDef::Interface { .. } => 8,
            TypeDef::Structure { members, .. } => {
                let aligns = members.iter().map(|member| self.align(member.ty));
                aligns.max().unwrap_or(1)
            }
            TypeDef::Array { element, .. } => self.align(*element),
        }
    }
}

fn symbol(name: &str, ty: TypeId, at: u32, flags: Flags) -> Symbol {
    Symbol {
        name: name.to_string(),
        ty,
        place: Place::Byte(at),
        flags,
    }
}
