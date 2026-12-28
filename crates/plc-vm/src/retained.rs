//! Which bytes belong to retained variables (section 3.5 of `docs/language.md`).

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use super::memory::DATA_START;
use super::paths::count;
use super::{Place, Symbol, Symbols, TypeDef, TypeId};

/// Bytes of a retained variable, with its hidden members.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Retained {
    pub at: u32,
    pub len: u32,
    /// A time that changes in every scan. That alone is no reason to save.
    pub clock: bool,
}

impl Symbols {
    /// The bytes to save, in the order of their addresses within each variable. For symbols that
    /// [`Symbols::check`] accepts.
    pub fn retained(&self) -> Vec<Retained> {
        let mut walk = Walk {
            symbols: self,
            facts: BTreeMap::new(),
            found: Vec::new(),
        };
        for root in &self.roots {
            let is_program = matches!(self.get(root.ty), Some(TypeDef::Structure { size: 0, .. }));
            match (self.get(root.ty), root.place) {
                (Some(TypeDef::Structure { members, .. }), _) if is_program => {
                    // Here a low address is an input or output, which can't be retained.
                    let in_data =
                        |m: &&Symbol| matches!(m.place, Place::Byte(at) if at >= DATA_START);
                    for member in members.iter().filter(in_data) {
                        walk.symbol(member, 0, false);
                    }
                }
                (_, Place::Byte(at)) if at >= DATA_START => walk.symbol(root, 0, false),
                _ => {}
            }
        }
        walk.found
    }
}

/// What a type has inside.
#[derive(Copy, Clone, Default)]
struct Facts {
    retain: bool,
    clock: bool,
}

struct Walk<'a> {
    symbols: &'a Symbols,
    facts: BTreeMap<TypeId, Facts>,
    found: Vec<Retained>,
}

impl Walk<'_> {
    fn facts(&mut self, ty: TypeId) -> Facts {
        if let Some(known) = self.facts.get(&ty) {
            return *known;
        }
        let facts = match self.symbols.get(ty) {
            Some(TypeDef::Structure { members, .. }) => {
                members.iter().fold(Facts::default(), |facts, member| {
                    let inside = self.facts(member.ty);
                    Facts {
                        retain: facts.retain || inside.retain || member.flags.retain,
                        clock: facts.clock || inside.clock || member.flags.clock,
                    }
                })
            }
            Some(TypeDef::Array { element, .. }) => self.facts(*element),
            _ => Facts::default(),
        };
        self.facts.insert(ty, facts);
        facts
    }

    /// `around`: something around it is retained.
    fn symbol(&mut self, symbol: &Symbol, base: u32, around: bool) {
        if let Place::Byte(offset) = symbol.place {
            let retained = around || symbol.flags.retain;
            self.part(symbol.ty, base + offset, retained, symbol.flags.clock);
        }
    }

    fn part(&mut self, ty: TypeId, at: u32, retained: bool, clock: bool) {
        let facts = self.facts(ty);
        if retained && !facts.clock {
            let len = self.symbols.size(ty);
            match self.found.last_mut() {
                Some(last) if last.at + last.len == at && last.clock == clock => last.len += len,
                _ => self.found.push(Retained { at, len, clock }),
            }
            return;
        }
        if !retained && !facts.retain {
            return;
        }
        match self.symbols.get(ty) {
            Some(TypeDef::Structure { members, .. }) => {
                for member in members {
                    self.symbol(member, at, retained);
                }
            }
            Some(TypeDef::Array {
                bounds,
                element,
                stride,
            }) => {
                for number in 0..count(bounds) {
                    self.part(*element, at + number * stride, retained, false);
                }
            }
            _ => {}
        }
    }
}
