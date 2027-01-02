//! Which version of a method runs, and what the calls of a program need together (section 16 of
//! `docs/design/language.md`).
//!
//! A method of a base block runs on the instances of every block that extends it. So what it
//! calls depends on the block of the instance, and everything here goes by pairs: the block that
//! `THIS` is, and the POU.

use std::collections::{BTreeMap, HashMap};

use plc_vm::memory::{MAX_DYNAMIC_CALLS, MAX_TABLE, OUTPUT_BYTES};
use plc_vm::{Family, NO_FUNCTION};

use crate::check::graph;
use crate::layout::Homes;
use crate::tree::{each_call, Base, Call, Checked, Class, FamilyId, Place, PouId, Target};
use crate::types::Type;

/// Who the instance of a call is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Who {
    /// A FUNCTION has none.
    Nobody,
    /// A variable of this block.
    Instance(PouId),
    This,
    /// A `VAR_IN_OUT` of this block, so also each block that extends it.
    InOut(PouId),
}

/// What a call calls.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Callee {
    who: Who,
    family: Option<FamilyId>,
    /// The version, when it is the same for every instance that can come.
    known: Option<PouId>,
}

/// `None` for a standard block.
pub fn callee(checked: &Checked, pou: usize, call: &Call) -> Option<Callee> {
    let who = |place: &Place| match checked.types.get(place.ty) {
        Type::Interface(iface) => Who::InOut(iface.pou),
        Type::Block(block, _) => {
            let is_in_out = |i: u32| checked.pous[pou].variables[i as usize].class == Class::InOut;
            match place.base {
                _ if !place.steps.is_empty() => Who::Instance(*block),
                Base::This => Who::This,
                Base::Local(i) if is_in_out(i) => Who::InOut(*block),
                _ => Who::Instance(*block),
            }
        }
        _ => Who::Nobody,
    };
    Some(match &call.target {
        Target::Function(known) => Callee {
            who: Who::Nobody,
            family: None,
            known: Some(*known),
        },
        Target::Block(known, place) => Callee {
            who: who(place),
            family: checked.pous[known.0 as usize].body_family,
            known: Some(*known),
        },
        Target::VirtualBlock { family, place, .. } => Callee {
            who: who(place),
            family: Some(*family),
            known: None,
        },
        Target::SuperBody(known) => Callee {
            who: Who::This,
            family: None,
            known: Some(*known),
        },
        Target::Method {
            family,
            version,
            place,
            ..
        } => Callee {
            who: who(place),
            family: Some(*family),
            known: *version,
        },
        Target::Standard(..) => return None,
    })
}

#[derive(Default)]
struct FamilyEntry {
    number: u16,
    known: Option<PouId>,
    declared: Option<PouId>,
}

/// The tables of the calls of which the version isn't known, or that can come back.
#[derive(Default)]
pub struct Tables {
    /// Position of each POU in the order of the functions.
    positions: Vec<usize>,
    families: BTreeMap<FamilyId, FamilyEntry>,
    /// The blocks with a version in one of them, or that implement an interface.
    blocks: HashMap<PouId, u16>,
    /// Position of a version by family and block.
    versions: HashMap<(FamilyId, PouId), PouId>,
    /// Too many for a number of 16 bits.
    pub is_too_large: bool,
}

impl Tables {
    pub fn new(checked: &Checked, is_used: &[bool]) -> Self {
        let mut positions = vec![0; checked.pous.len()];
        for (position, pou) in checked.order.iter().enumerate() {
            positions[pou.0 as usize] = position;
        }
        let versions = checked.families.iter().enumerate().flat_map(|(i, family)| {
            let id = FamilyId(i as u32);
            let all = family.versions.iter();
            all.map(move |(block, version)| ((id, *block), *version))
        });
        let mut tables = Self {
            positions,
            versions: versions.collect(),
            ..Self::default()
        };
        let has_implements = checked
            .instances
            .iter()
            .any(|b| !checked.pous[b.0 as usize].implements.is_empty());
        if checked.families.is_empty() && !has_implements {
            return tables;
        }
        for pou in (0..checked.pous.len()).filter(|pou| is_used[*pou]) {
            each_call(&checked.pous[pou].body, &mut |call| {
                let Some(callee) = callee(checked, pou, call) else {
                    return;
                };
                if let (true, Some(family)) = (tables.needs_table(callee, pou), callee.family) {
                    let declared = match &call.target {
                        Target::Method { declared, .. } => Some(*declared),
                        Target::VirtualBlock { block, .. } => Some(*block),
                        Target::Block(known, _) => Some(*known),
                        _ => None,
                    };
                    let entry = tables.families.entry(family).or_default();
                    entry.known = entry.known.or(callee.known);
                    entry.declared = entry.declared.or(declared);
                }
            });
        }
        tables.is_too_large = tables.families.len() > MAX_TABLE;
        for (number, entry) in tables.families.values_mut().enumerate() {
            entry.number = number as u16;
        }
        // Blocks that extend the same one stand next to each other, so that the tables of their
        // methods have no large gaps.
        let roots: Vec<PouId> = tables
            .families
            .keys()
            .map(|family| checked.families[family.0 as usize].root)
            .collect();
        let way = |block: PouId| {
            let base = |block: &PouId| checked.pous[block.0 as usize].extends;
            let mut way: Vec<PouId> = std::iter::successors(Some(block), base).collect();
            way.reverse();
            way
        };
        let mut blocks: Vec<Vec<PouId>> = checked.instances.iter().map(|b| way(*b)).collect();
        blocks.retain(|way| {
            let Some(&block) = way.last() else {
                return false;
            };
            !checked.pous[block.0 as usize].implements.is_empty()
                || roots.iter().any(|&root| checked.is_a(block, root))
        });
        blocks.sort_unstable();
        tables.is_too_large |= blocks.len() > MAX_TABLE;
        let last = blocks.iter().filter_map(|way| way.last().copied());
        tables.blocks = last
            .enumerate()
            .map(|(i, block)| (block, i as u16))
            .collect();
        tables
    }

    /// Whether the function can't be named in the instruction: an instruction only names a
    /// function that stands before it.
    fn needs_table(&self, callee: Callee, caller: usize) -> bool {
        let position = |pou: usize| self.positions[pou];
        callee
            .known
            .is_none_or(|known| position(known.0 as usize) >= position(caller))
    }

    /// The number of the family, when the call goes through a table. `Err` when there is none.
    pub fn family(&self, callee: Callee, caller: usize) -> Result<Option<u16>, ()> {
        if !self.needs_table(callee, caller) {
            return Ok(None);
        }
        let family = callee.family.and_then(|family| self.families.get(&family));
        family.map(|entry| Some(entry.number)).ok_or(())
    }

    /// The number of a block, when a call through a table or an interface can need it.
    pub fn block(&self, block: PouId) -> Option<u16> {
        self.blocks.get(&block).copied()
    }

    /// Map from numbered block POU to its runtime block number.
    pub fn blocks(&self) -> &HashMap<PouId, u16> {
        &self.blocks
    }

    /// The version for an instance of `block`.
    fn version(&self, callee: Callee, block: PouId) -> Option<PouId> {
        let version = callee.family.and_then(|f| self.versions.get(&(f, block)));
        // A PRIVATE method has no versions for the blocks that extend its own.
        version.copied().or(callee.known)
    }

    /// The declared POU of a family, for when a CALL_V family has no concrete versions.
    fn declared(&self, callee: Callee) -> Option<PouId> {
        callee
            .family
            .and_then(|id| self.families.get(&id))
            .and_then(|entry| entry.declared)
    }

    /// The blocks with a number, in that order.
    pub fn numbered(&self) -> Vec<PouId> {
        let mut blocks: Vec<(u16, PouId)> = self.blocks.iter().map(|(b, n)| (*n, *b)).collect();
        blocks.sort_unstable();
        blocks.into_iter().map(|(_, block)| block).collect()
    }

    /// `numbers` are those of the functions.
    pub fn build(
        &self,
        checked: &Checked,
        homes: &Homes,
        is_used: &[bool],
        numbers: &[u16],
    ) -> Box<[Family]> {
        let blocks: Vec<(u16, PouId)> = (0..).zip(self.numbered()).collect();
        let families = self.families.iter().map(|(&id, entry)| {
            let root = checked.families[id.0 as usize].root;
            let callee = Callee {
                who: Who::This,
                family: Some(id),
                known: entry.known,
            };
            let mut found: Vec<(u16, PouId)> = Vec::new();
            let fitting = blocks.iter().filter(|(_, b)| checked.is_a(*b, root));
            for &(number, block) in fitting {
                let version = self.version(callee, block);
                found.extend(
                    version
                        .filter(|v| is_used[v.0 as usize])
                        .map(|v| (number, v)),
                );
            }
            let first = found.first().map_or(0, |(number, _)| *number);
            let end = found
                .last()
                .map_or(0, |(number, _)| usize::from(*number) + 1);
            let mut functions = vec![NO_FUNCTION; end - usize::from(first)];
            for &(number, version) in &found {
                functions[usize::from(number - first)] = numbers[version.0 as usize];
            }
            let any = found
                .first()
                .map(|(_, version)| version.0 as usize)
                .or_else(|| entry.declared.map(|pou| pou.0 as usize));
            Family {
                in_outs: any.map_or(Box::default(), |any| {
                    homes.frames[any].in_outs.clone().into()
                }),
                first,
                functions: functions.into(),
            }
        });
        families.collect()
    }
}

/// What a POU needs itself, and what it calls.
#[derive(Clone, Default)]
pub struct Cost {
    pub window: u64,
    pub refs: usize,
    /// Where the frame of the callee starts, at most, and whether a way leads to the call.
    pub calls: BTreeMap<Callee, (u32, bool)>,
}

/// What a PROGRAM needs with everything that it calls.
#[derive(Clone)]
pub struct Total {
    pub bytes: u64,
    pub refs: usize,
    pub written: [u8; OUTPUT_BYTES],
    /// It reaches a call that can come back.
    pub comes_back: bool,
}

/// For each of these PROGRAMs.
pub fn totals(
    checked: &Checked,
    tables: &Tables,
    costs: &[Cost],
    written: &[[u8; OUTPUT_BYTES]],
    programs: &[usize],
) -> Vec<Total> {
    type Node = (Option<PouId>, usize);
    let mut nodes: Vec<Node> = programs.iter().map(|program| (None, *program)).collect();
    let mut known: HashMap<Node, usize> = nodes.iter().copied().zip(0..).collect();
    // For each node its callees, each with what stands behind it in `Cost::calls`.
    let mut calls: Vec<Vec<(usize, u32, bool)>> = Vec::new();
    // Minimum callee ref slots needed by CALL_V families with zero concrete versions.
    let mut empty_refs: Vec<usize> = Vec::new();
    while let Some(&(this, pou)) = nodes.get(calls.len()) {
        let mut own = Vec::new();
        let mut min_refs = 0usize;
        for (&callee, &(by, is_reached)) in &costs[pou].calls {
            let version = |block: PouId| {
                let version = tables.version(callee, block);
                version.map(|version| (Some(block), version.0 as usize))
            };
            let targets: Vec<Node> = match callee.who {
                Who::Nobody => callee.known.iter().map(|f| (None, f.0 as usize)).collect(),
                Who::Instance(block) => version(block).into_iter().collect(),
                // SUPER means a version that isn't the one of the block.
                Who::This => match (this, callee.known) {
                    (Some(_), Some(known)) => vec![(this, known.0 as usize)],
                    (Some(block), None) => version(block).into_iter().collect(),
                    (None, _) => Vec::new(),
                },
                Who::InOut(base) => {
                    let all = checked.instances.iter().copied();
                    let fitting = all.filter(|block| checked.is_a(*block, base));
                    fitting.filter_map(version).collect()
                }
            };
            if targets.is_empty() {
                if let Some(declared) = tables.declared(callee) {
                    let in_outs = checked.pous[declared.0 as usize]
                        .variables
                        .iter()
                        .filter(|v| v.class == crate::tree::Class::InOut)
                        .count();
                    min_refs = min_refs.max(in_outs);
                }
            }
            for target in targets {
                let number = *known.entry(target).or_insert_with(|| {
                    nodes.push(target);
                    nodes.len() - 1
                });
                own.push((number, by, is_reached));
            }
        }
        calls.push(own);
        empty_refs.push(min_refs);
    }

    let edges: Vec<Vec<usize>> = calls
        .iter()
        .map(|own| own.iter().map(|(to, ..)| *to).collect())
        .collect();
    let components = graph::components(&edges);
    let mut needs = vec![(0u64, 0usize); nodes.len()];
    let mut is_ring = vec![false; nodes.len()];
    for &node in &components.order {
        let cost = &costs[nodes[node].1];
        let (mut bytes, mut refs) = (cost.window, empty_refs[node]);
        for &(to, by, _) in &calls[node] {
            if components.of[node] == components.of[to] {
                is_ring[node] = true;
                continue;
            }
            bytes = bytes.max(u64::from(by) + needs[to].0);
            refs = refs.max(needs[to].1);
        }
        needs[node] = (bytes, cost.refs + refs);
    }

    let total = |program: usize| {
        let mut total = Total {
            bytes: needs[program].0,
            refs: needs[program].1,
            written: [0; OUTPUT_BYTES],
            comes_back: false,
        };
        let mut most_refs = 0;
        // All calls count for the memory, and only those with a way to them for the outputs.
        let mut seen = vec![(false, false); nodes.len()];
        let mut open = vec![(program, true)];
        while let Some((node, is_reached)) = open.pop() {
            let before = seen[node];
            if before.0 && (before.1 || !is_reached) {
                continue;
            }
            seen[node] = (true, before.1 || is_reached);
            let pou = nodes[node].1;
            total.comes_back |= is_ring[node];
            most_refs = most_refs.max(costs[pou].refs + empty_refs[node]);
            if is_reached {
                let bits = total.written.iter_mut().zip(&written[pou]);
                bits.for_each(|(all, bits)| *all |= bits);
            }
            let next = calls[node].iter();
            open.extend(next.map(|(to, _, reached)| (*to, is_reached && *reached)));
        }
        if total.comes_back {
            let most = (most_refs * MAX_DYNAMIC_CALLS).min(MAX_TABLE);
            total.refs = total.refs.max(most);
        }
        total
    };
    (0..programs.len()).map(total).collect()
}
