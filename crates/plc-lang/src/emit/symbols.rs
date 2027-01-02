//! The table of variables with a path (section 10 of `docs/design/language.md`), and the texts of
//! the alarms among them.

use std::collections::HashMap;

use plc_vm::{AlarmText, Alarms, Flags, Kind, Numbered, Place, Symbol, Symbols, TypeDef};

use crate::ast::PouKind;
use crate::layout::{is_member, Home, Homes, Layouts};
use crate::literal::AddressSize;
use crate::tree::{Alarm, Checked, Class, PouId, Variable};
use crate::types::{Type, TypeId};

struct Builder<'a> {
    checked: &'a Checked,
    layouts: &'a Layouts,
    symbols: Symbols,
    alarms: Vec<AlarmText>,
    /// Only the types that a variable needs.
    ids: HashMap<TypeId, plc_vm::TypeId>,
}

/// The `kind` (position in `Symbols::types`) of every `INTERFACE` in `checked`. All interfaces
/// are placed first in `Symbols::types`, so their numbers are known before any code is emitted
/// and also cover interfaces that only appear in call frames.
pub fn interface_kinds(checked: &Checked) -> HashMap<PouId, u16> {
    let mut kinds = HashMap::new();
    for id in checked.types.ids() {
        if let Type::Interface(iface) = checked.types.get(id) {
            let kind = kinds.len() as u16;
            kinds.insert(iface.pou, kind);
        }
    }
    kinds
}

/// `numbered` are the blocks with a number, in that order.
pub fn symbols(
    checked: &Checked,
    layouts: &Layouts,
    homes: &Homes,
    numbered: &[PouId],
) -> (Symbols, Alarms) {
    let mut builder = Builder {
        checked,
        layouts,
        symbols: Symbols::default(),
        alarms: Vec::new(),
        ids: HashMap::new(),
    };
    let mut interface_ids = HashMap::new();
    for id in checked.types.ids() {
        if let Type::Interface(iface) = checked.types.get(id) {
            let vm_id = builder.add(TypeDef::Interface {
                name: iface.name.clone(),
            });
            builder.ids.insert(id, vm_id);
            interface_ids.insert(iface.pou, vm_id);
        }
    }
    let (roots, alarms) = builder.variables(&checked.globals, &homes.globals);
    builder.symbols.roots = roots;
    builder.add_alarms(None, alarms);
    for (pou, homes) in checked.pous.iter().zip(&homes.pous) {
        if pou.kind == PouKind::Program {
            let (members, alarms) = builder.variables(&pou.variables, homes);
            let ty = builder.add(TypeDef::Structure {
                name: pou.name.clone(),
                kind: Kind::Program,
                size: 0,
                members,
            });
            builder.add_alarms(Some(ty), alarms);
            builder.symbols.roots.push(Symbol {
                name: pou.name.clone(),
                ty,
                place: Place::Byte(0),
                flags: Flags::NONE,
            });
        }
    }
    for &block in numbered {
        let pou = &checked.pous[block.0 as usize];
        if let Some(block_ty) = pou.block {
            let ty = builder.ty(block_ty);
            let mut is = vec![ty];
            for iface in &pou.implements {
                if let Some(&id) = interface_ids.get(iface) {
                    is.push(id);
                }
            }
            let mut base = pou.extends;
            while let Some(b) = base {
                let base_pou = &checked.pous[b.0 as usize];
                if let Some(base_ty) = base_pou.block {
                    if let Some(&id) = builder.ids.get(&base_ty) {
                        is.push(id);
                    }
                }
                base = base_pou.extends;
            }
            is.sort_unstable();
            is.dedup();
            builder.symbols.numbered.push(Numbered { ty, is });
        }
    }
    let mut alarms = builder.alarms;
    alarms.sort_by_key(|alarm| (alarm.owner, alarm.member));
    (builder.symbols, Alarms(alarms))
}

/// Alarms, each with the position of its symbol.
type Found<'a> = Vec<(usize, &'a Alarm)>;

impl<'a> Builder<'a> {
    fn add(&mut self, ty: TypeDef) -> plc_vm::TypeId {
        self.symbols.types.push(ty);
        plc_vm::TypeId(self.symbols.types.len() as u32 - 1)
    }

    fn add_alarms(&mut self, owner: Option<plc_vm::TypeId>, alarms: Found) {
        let texts = alarms.into_iter().map(|(member, alarm)| AlarmText {
            owner,
            member: member as u32,
            class: alarm.class,
            text: alarm.text.as_str().into(),
        });
        self.alarms.extend(texts);
    }

    /// The variables that keep their value (R-3.6.4).
    fn variables(&mut self, variables: &'a [Variable], homes: &[Home]) -> (Vec<Symbol>, Found<'a>) {
        let mut found = Vec::new();
        let mut alarms = Vec::new();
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
                Home::This(_) | Home::Frame(_) | Home::Ref(_) | Home::Constant => continue,
            };
            alarms.extend(variable.alarm.as_ref().map(|alarm| (found.len(), alarm)));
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
        (found, alarms)
    }

    /// Adds a type behind the types that it needs. Types are at most 32 deep.
    fn ty(&mut self, ty: TypeId) -> plc_vm::TypeId {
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
        let mut alarms = Vec::new();
        let def = match checked.types.get(ty) {
            Type::Elementary(elementary) => TypeDef::Elementary(*elementary),
            Type::Interface(iface) => TypeDef::Interface {
                name: iface.name.clone(),
            },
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
                    .enumerate()
                    .map(|(number, (position, v))| {
                        alarms.extend(v.alarm.as_ref().map(|alarm| (number, alarm)));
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
        self.add_alarms(Some(id), alarms);
        self.ids.insert(ty, id);
        id
    }
}
