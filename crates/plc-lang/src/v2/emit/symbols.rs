//! The table of variables with a path (section 10 of `docs/design/language.md`).

use std::collections::HashMap;

use plc_vm::v2::{Flags, Kind, Place, Symbol, Symbols, TypeDef};

use crate::v2::ast::PouKind;
use crate::v2::layout::{is_member, Home, Homes, Layouts};
use crate::v2::literal::AddressSize;
use crate::v2::tree::{Checked, Class, Variable};
use crate::v2::types::{Type, TypeId};

struct Builder<'a> {
    checked: &'a Checked,
    layouts: &'a Layouts,
    symbols: Symbols,
    /// Only the types that a variable needs.
    ids: HashMap<TypeId, plc_vm::v2::TypeId>,
}

pub fn symbols(checked: &Checked, layouts: &Layouts, homes: &Homes) -> Symbols {
    let mut builder = Builder {
        checked,
        layouts,
        symbols: Symbols::default(),
        ids: HashMap::new(),
    };
    builder.symbols.roots = builder.variables(&checked.globals, &homes.globals);
    for (pou, homes) in checked.pous.iter().zip(&homes.pous) {
        if pou.kind == PouKind::Program {
            let members = builder.variables(&pou.variables, homes);
            let ty = builder.add(TypeDef::Structure {
                name: pou.name.clone(),
                kind: Kind::Program,
                size: 0,
                members,
            });
            builder.symbols.roots.push(Symbol {
                name: pou.name.clone(),
                ty,
                place: Place::Byte(0),
                flags: Flags::NONE,
            });
        }
    }
    builder.symbols
}

impl Builder<'_> {
    fn add(&mut self, ty: TypeDef) -> plc_vm::v2::TypeId {
        self.symbols.types.push(ty);
        plc_vm::v2::TypeId(self.symbols.types.len() as u32 - 1)
    }

    /// The variables that keep their value (R-3.6.4).
    fn variables(&mut self, variables: &[Variable], homes: &[Home]) -> Vec<Symbol> {
        let mut found = Vec::new();
        for (variable, home) in variables.iter().zip(homes) {
            let place = match *home {
                _ if variable.class != Class::Var => continue,
                Home::Memory(at) => Place::Byte(at),
                Home::Io(address) => {
                    let at = address.area.address(address.byte);
                    match address.size {
                        AddressSize::Bit => Place::Bit(at, address.bit),
                        _ => Place::Byte(at),
                    }
                }
                Home::This(_) | Home::Ref(_) | Home::Constant => continue,
            };
            found.push(Symbol {
                name: variable.name.clone(),
                ty: self.ty(variable.ty),
                place,
                flags: Flags {
                    retain: variable.retain,
                    ..Flags::NONE
                },
            });
        }
        found
    }

    /// Adds a type behind the types that it needs. Types are at most 32 deep.
    fn ty(&mut self, ty: TypeId) -> plc_vm::v2::TypeId {
        if let Some(id) = self.ids.get(&ty) {
            return *id;
        }
        let member = |name: &str, ty, offset, flags| Symbol {
            name: name.to_string(),
            ty,
            place: Place::Byte(offset),
            flags,
        };
        let checked = self.checked;
        let structure = |name: &str, kind, members| TypeDef::Structure {
            name: name.to_string(),
            kind,
            size: self.layouts.size(ty),
            members,
        };
        let def = match checked.types.get(ty) {
            Type::Elementary(elementary) => TypeDef::Elementary(*elementary),
            Type::Text(max) => TypeDef::Text { max: *max },
            Type::Enumeration(enumeration) => TypeDef::Enumeration {
                name: enumeration.name.clone(),
                values: enumeration.values.clone(),
            },
            Type::Structure(of) => {
                let members = of.members.iter().enumerate();
                let members = members
                    .map(|(position, m)| {
                        let offset = self.layouts.offset(ty, position);
                        member(&m.name, self.ty(m.ty), offset, Flags::NONE)
                    })
                    .collect();
                structure(&of.name, Kind::Structure, members)
            }
            Type::Block(pou, name) => {
                let variables = checked.pous[pou.0 as usize].variables.iter().enumerate();
                let members = variables
                    .filter(|(_, v)| is_member(v))
                    .map(|(position, v)| {
                        let flags = Flags {
                            retain: v.retain,
                            input: v.class == Class::Input,
                            output: v.class == Class::Output,
                            ..Flags::NONE
                        };
                        let offset = self.layouts.offset(ty, position);
                        member(&v.name, self.ty(v.ty), offset, flags)
                    })
                    .collect();
                structure(name, Kind::Block, members)
            }
            Type::StandardBlock(block) => {
                let members = block.members().iter();
                let members = members
                    .map(|m| member(m.name, self.ty(TypeId::of(m.ty)), m.offset, m.flags))
                    .collect();
                structure(block.name(), Kind::Block, members)
            }
            Type::Array { bounds, element } => TypeDef::Array {
                bounds: bounds.clone(),
                element: self.ty(*element),
                stride: self.layouts.size(*element),
            },
            // Doesn't occur in a program without errors, and the check of the result finds it.
            Type::Unknown => TypeDef::Text { max: 0 },
        };
        let id = self.add(def);
        self.ids.insert(ty, id);
        id
    }
}
