//! References and interfaces: a value in memory decides what the program reaches and which code
//! runs. Whatever bits stand there, it must be a whole variable of the right type, or a fault.

use std::collections::BTreeMap;
use std::sync::Arc;

use allocation_counter::measure;
use plc_vm::memory::{DATA_START, MAX_LINKS, OUTPUTS_START};
use plc_vm::{
    link, plan, Elementary, Filter, Flags, IoBytes, Kind, Machine, MemType, Numbered, Op, Place,
    Program, Run, Symbols, TypeDef, TypeId, Value, VmError, VmFault,
};

use crate::builder::Builder;
use crate::names::{Names, NONE, RETAIN};
use crate::Rng;

const DINT: MemType = MemType::I32;
const LINK: MemType = MemType::I64;

/// Every variable with a byte address, also inside others: where it stands, its type and path.
/// Written here again, one variable at a time.
fn everything(symbols: &Symbols) -> Vec<(u32, TypeId, String)> {
    fn inside(
        s: &Symbols,
        at: u32,
        ty: TypeId,
        path: String,
        all: &mut Vec<(u32, TypeId, String)>,
    ) {
        all.push((at, ty, path.clone()));
        match s.get(ty).unwrap() {
            TypeDef::Structure { members, .. } => {
                for member in members.iter().filter(|m| !m.flags.hidden) {
                    if let Place::Byte(offset) = member.place {
                        if offset + at >= DATA_START {
                            inside(
                                s,
                                at + offset,
                                member.ty,
                                format!("{path}.{}", member.name),
                                all,
                            );
                        }
                    }
                }
            }
            TypeDef::Array {
                bounds,
                element,
                stride,
            } => {
                let [(low, high)] = bounds[..] else {
                    let [(a, b), (c, d)] = bounds[..] else {
                        panic!("dimensions")
                    };
                    let mut at = at;
                    for i in a..=b {
                        for j in c..=d {
                            inside(s, at, *element, format!("{path}[{i},{j}]"), all);
                            at += stride;
                        }
                    }
                    return;
                };
                for (n, i) in (low..=high).enumerate() {
                    inside(
                        s,
                        at + n as u32 * stride,
                        *element,
                        format!("{path}[{i}]"),
                        all,
                    );
                }
            }
            _ => {}
        }
    }
    let mut all = Vec::new();
    for root in &symbols.roots {
        let Place::Byte(at) = root.place else {
            continue;
        };
        let is_program = matches!(
            symbols.get(root.ty),
            Some(TypeDef::Structure {
                kind: Kind::Program,
                ..
            })
        );
        if at >= DATA_START || is_program {
            inside(symbols, at, root.ty, root.name.clone(), &mut all);
        }
    }
    all.retain(|(at, ..)| *at >= DATA_START);
    all
}

/// Two blocks where one extends the other, one that has both, and plain variables between them.
/// `Base` starts with a DINT, and `Holder` with a `Derived`, so many things share an address.
struct World {
    symbols: Symbols,
    /// Where the value under test stands.
    value: u32,
    /// The types.
    dint: TypeId,
    base: TypeId,
    other: TypeId,
    device: TypeId,
    size_of_base: u32,
}

fn world() -> World {
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let base = n.structure("Base", Kind::Block, &[("x", dint, NONE), ("y", dint, NONE)]);
    let derived = n.structure(
        "Derived",
        Kind::Block,
        &[("x", dint, NONE), ("y", dint, NONE), ("z", dint, NONE)],
    );
    let hidden = Flags {
        hidden: true,
        ..NONE
    };
    // Nothing can point to a hidden member.
    let members = [("x", dint, NONE), ("$last", dint, hidden)];
    let other = n.structure("Other", Kind::Block, &members);
    let three = n.array(&[(1, 3)], derived);
    let holder = n.structure(
        "Holder",
        Kind::Block,
        &[
            ("d", derived, NONE),
            ("list", three, NONE),
            ("b", base, NONE),
            ("s", dint, NONE),
        ],
    );
    let holders = n.array(&[(0, 1), (5, 6)], holder);
    let numbers = n.array(&[(-1, 5)], dint);
    let word = n.elementary(Elementary::Lint);
    let value = n.global("value", device, NONE);
    n.global("gap", word, NONE);
    n.global("one", base, NONE);
    n.var("two", derived, NONE);
    n.var("other", other, NONE);
    n.var("holders", holders, NONE);
    n.var("numbers", numbers, NONE);
    n.at("out", dint, Place::Byte(OUTPUTS_START));
    n.number(base, &[device]);
    n.number(derived, &[base, device]);
    n.number(other, &[]);
    n.number(dint, &[]);
    let symbols = n.build();
    symbols.check(DATA_START + 4_096).unwrap();
    let size_of_base = symbols.size(base);
    World {
        symbols,
        value,
        dint,
        base,
        other,
        device,
        size_of_base,
    }
}

/// A program that dereferences the value as `kind` with `len` bytes, and writes all of them. With
/// `calls` it calls the method of the instance instead, which writes its number.
fn program(world: &World, kind: TypeId, len: u32, calls: bool) -> Program {
    let mut b = Builder::new();
    b.var(&[0; 4_096]);
    let sizes: Vec<u32> = world
        .symbols
        .numbered
        .iter()
        .map(|n| world.symbols.size(n.ty))
        .collect();
    let methods: Vec<u16> = (0..3)
        .map(|n| {
            for offset in (0..sizes[n]).step_by(4) {
                b.op(Op::PushI {
                    value: n as i32 + 1,
                });
                b.op(Op::StoreThis { ty: DINT, offset });
            }
            b.op(Op::Ret);
            b.function(&format!("M{n}"), sizes[n])
        })
        .collect();
    for numbered in &world.symbols.numbered {
        let is: Vec<u16> = numbered.is.iter().map(|ty| ty.0 as u16).collect();
        b.block_info(world.symbols.size(numbered.ty), &is);
    }
    let family = b.family(&[], 0, &methods);
    b.op(Op::Load {
        ty: LINK,
        at: world.value,
    });
    b.op(Op::Deref {
        kind: kind.0 as u16,
        len,
    });
    if calls {
        b.op(Op::CallV { family, by: 0 });
    } else {
        b.op(Op::RefSet { slot: 0 });
        b.reference(len);
        for offset in (0..len).step_by(4) {
            b.op(Op::PushI { value: -1 });
            b.op(Op::RefGet { slot: 0 });
            if offset > 0 {
                b.op(Op::Offset { offset });
            }
            b.op(Op::StoreAt { ty: DINT });
        }
    }
    b.op(Op::Ret);
    let mut program = b.build();
    program.set_places(&world.symbols).unwrap();
    plc_vm::verify(&program).unwrap();
    program
}

/// Any bits: nonsense, an address anywhere with a number, and values that are nearly right.
fn bits(rng: &mut Rng, all: &[(u32, TypeId, String)], numbered: &[Numbered]) -> u64 {
    // Often a place with the number of its type.
    if rng.below(4) == 0 {
        let (at, ty, _) = &all[rng.below(all.len())];
        if let Some(number) = numbered.iter().position(|n| n.ty == *ty) {
            return link(*at, number as u16);
        }
    }
    let number = rng.below(7) as u64;
    let address = match rng.below(6) {
        0 => return rng.next(),
        1 => return rng.next() & 0xFFFF_FFFF,
        // The inputs, the outputs, the constants behind the variables and the frames.
        2 => rng.below(8_000) as u32,
        3 => rng.below(200) as u32,
        4 => all[rng.below(all.len())]
            .0
            .wrapping_add(rng.below(9) as u32)
            .wrapping_sub(4),
        _ => all[rng.below(all.len())].0,
    };
    number << 32 | u64::from(address)
}

#[test]
fn any_bits_reach_a_whole_variable_of_the_right_type_or_nothing() {
    let world = world();
    let all = everything(&world.symbols);
    let mut rng = Rng(7);
    let base = world.size_of_base;
    let cases = [
        (world.device, 1, true),
        (world.base, base, true),
        (world.base, base, false),
        (world.other, 4, false),
        (world.dint, 4, false),
        // Only `Derived` is long enough.
        (world.device, base + 4, false),
    ];
    let mut counts = BTreeMap::new();
    for (case, (kind, len, calls)) in cases.into_iter().enumerate() {
        let program = Arc::new(program(&world, kind, len, calls));
        // Each address with each number, and then anything.
        let numbers = world.symbols.numbered.len() as u16;
        let addresses = 0..program.memory_len + 8;
        let mut each = addresses.flat_map(|at| (0..numbers).map(move |n| link(at, n)));
        for _ in 0..(program.memory_len + 8) * u32::from(numbers) + 40_000 {
            let random = bits(&mut rng, &all, &world.symbols.numbered);
            let value = each.next().unwrap_or(random);
            let mut machine = Machine::new(program.clone());
            let mut io = IoBytes::default();
            rng.fill(&mut io.outputs);
            assert!(machine.write(world.value, &value.to_le_bytes()));
            let (before, outputs) = (machine.data().to_vec(), io.outputs);
            let result = machine.scan(1, &mut io);

            // What may happen, from the list of all variables.
            let number = (value >> 32).checked_sub(1).map(|n| n as usize);
            let target = number.and_then(|n| world.symbols.numbered.get(n));
            let fits = |n: &&Numbered| n.is.contains(&kind) && world.symbols.size(n.ty) >= len;
            let target = target.filter(fits);
            let found = target.filter(|n| {
                all.iter()
                    .any(|(at, ty, _)| *at == value as u32 && *ty == n.ty)
            });
            match (found, result) {
                (None, Err(fault)) => {
                    let error = if value == 0 {
                        VmError::NullRef
                    } else {
                        VmError::Internal
                    };
                    assert_eq!(fault.error, error, "{value:#x}");
                    assert_eq!(
                        machine.data()[DATA_START as usize..],
                        before[DATA_START as usize..],
                        "{value:#x}"
                    );
                }
                (Some(target), Ok(())) => {
                    let size = if calls {
                        world.symbols.size(target.ty)
                    } else {
                        len
                    };
                    let inside = value as u32 as usize..(value as u32 + size) as usize;
                    let expected = if calls {
                        number.unwrap() as i32 + 1
                    } else {
                        -1
                    };
                    for at in (DATA_START as usize..machine.data().len()).step_by(4) {
                        let read =
                            |data: &[u8]| i32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                        let wanted = if inside.contains(&at) {
                            expected
                        } else {
                            read(&before)
                        };
                        assert_eq!(read(machine.data()), wanted, "{value:#x} at {at}");
                    }
                    // The path leads to the same one.
                    let path = world.symbols.linked_path(value).unwrap();
                    assert!(all.contains(&(value as u32, target.ty, path)));
                }
                (found, result) => panic!("case {case}, {value:#x}: {found:?} {result:?}"),
            }
            assert_eq!(io.outputs, outputs, "{value:#x}");
            *counts.entry((case, found.is_some())).or_insert(0) += 1;
        }
    }
    assert!(
        counts.len() == 12 && counts.values().all(|count| *count > 50),
        "{counts:?}"
    );
}

/// The look comes with each use, and not once for a value.
#[test]
fn a_value_is_looked_at_when_it_is_used_and_not_when_it_is_made() {
    let world = world();
    let program = Arc::new(program(&world, world.base, world.size_of_base, false));
    let one = world.symbols.find("one").unwrap();
    let Place::Byte(at) = one.place else { panic!() };
    let mut machine = Machine::new(program);
    let good = link(at, 0);
    machine.write(world.value, &good.to_le_bytes());
    machine.scan(1, &mut IoBytes::default()).unwrap();
    assert_eq!(world.symbols.linked_path(good).as_deref(), Some("one"));
    for bad in [good + 4, good + (1 << 32), good | 1 << 63, u64::from(at)] {
        machine.write(world.value, &bad.to_le_bytes());
        let fault = machine.scan(1, &mut IoBytes::default()).unwrap_err();
        assert_eq!(fault.error, VmError::Internal, "{bad:#x}");
        assert_eq!(world.symbols.linked_path(bad), None);
    }
}

/// An address without a number isn't one of block 0.
#[test]
fn a_call_needs_a_number() {
    let world = world();
    let Place::Byte(at) = world.symbols.find("one").unwrap().place else {
        panic!()
    };
    let call = Op::CallV { family: 0, by: 0 };
    for (ops, expected) in [
        (vec![Op::Addr { at }, call], Err(VmError::Internal)),
        (
            vec![Op::Addr { at }, Op::AsBlock { block: 0 }, call],
            Ok(()),
        ),
        (vec![Op::Addr { at: 0 }, call], Err(VmError::NullRef)),
    ] {
        let mut b = Builder::new();
        b.var(&[0; 4_096]);
        b.op(Op::Ret);
        let method = b.function("M", 4);
        b.block_info(world.size_of_base, &[0]);
        b.family(&[], 0, &[method]);
        b.ops(ops).op(Op::Ret);
        let program = b.build();
        plc_vm::verify(&program).unwrap();
        let result = Machine::new(Arc::new(program)).scan(1, &mut IoBytes::default());
        assert_eq!(result.map_err(|fault| fault.error), expected);
    }
}

/// `TO_REF` makes only right values, and `CAST` keeps one or gives `NULL`.
#[test]
fn making_and_casting() {
    let world = world();
    let run = |ops: &[Op], value: u64| -> Result<u64, VmError> {
        let mut program = program(&world, world.base, 4, false);
        let mut b = Builder::new();
        b.var(&[0; 4_096]);
        for op in ops {
            b.op(*op);
        }
        b.op(Op::Store {
            ty: LINK,
            at: world.value + 8,
        })
        .op(Op::Ret);
        let blocks = std::mem::take(&mut program.blocks);
        let mut program = b.build();
        program.blocks = blocks;
        plc_vm::verify(&program).unwrap();
        let mut machine = Machine::new(Arc::new(program));
        machine.write(world.value, &value.to_le_bytes());
        machine
            .scan(1, &mut IoBytes::default())
            .map_err(|fault: VmFault| fault.error)?;
        let at = world.value as usize + 8;
        Ok(u64::from_le_bytes(
            machine.data()[at..at + 8].try_into().unwrap(),
        ))
    };
    let at = |path: &str| match world.symbols.find(path).unwrap().place {
        Place::Byte(at) => at,
        Place::Bit(..) => panic!(),
    };
    let two = at("Main.two");
    let made = |at: u32, block: u16| run(&[Op::Addr { at }, Op::AsBlock { block }, Op::ToRef], 0);
    assert_eq!(made(two, 1), Ok(link(two, 1)));
    assert_eq!(made(two, 3), Ok(link(two, 3)), "its first DINT");
    // Another type at this address, a place in between, and no number at all.
    assert_eq!(made(two, 0), Err(VmError::Internal));
    assert_eq!(made(two + 4, 1), Err(VmError::Internal));
    assert_eq!(made(0, 1), Err(VmError::Internal));
    assert_eq!(
        run(&[Op::Addr { at: two }, Op::ToRef], 0),
        Err(VmError::Internal)
    );

    let load = Op::Load {
        ty: LINK,
        at: world.value,
    };
    let cast = |value: u64, kind: TypeId| {
        run(
            &[
                load,
                Op::Cast {
                    kind: kind.0 as u16,
                },
            ],
            value,
        )
    };
    assert_eq!(cast(link(two, 1), world.base), Ok(link(two, 1)));
    assert_eq!(cast(link(two, 1), world.device), Ok(link(two, 1)));
    assert_eq!(cast(link(two, 1), world.other), Ok(0));
    assert_eq!(cast(link(at("Main.other"), 2), world.device), Ok(0));
    assert_eq!(cast(0, world.device), Ok(0));
    assert_eq!(cast(link(two + 1, 1), world.base), Err(VmError::Internal));
}

/// The places of a large array stand in one row, and those of two members in each element not.
#[test]
fn the_places_of_a_type() {
    let world = world();
    let all = everything(&world.symbols);
    let places = world.symbols.places().unwrap();
    for (numbered, runs) in world.symbols.numbered.iter().zip(&places) {
        let found: Vec<u32> = runs
            .iter()
            .flat_map(|run| (0..run.count).map(|n| run.start + n * run.stride))
            .collect();
        let mut expected: Vec<u32> = all
            .iter()
            .filter(|(_, ty, _)| *ty == numbered.ty)
            .map(|(at, ..)| *at)
            .collect();
        expected.sort_unstable();
        assert_eq!(found, expected);
    }
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    let pair = n.structure(
        "Pair",
        Kind::Structure,
        &[("a", int, NONE), ("b", int, NONE)],
    );
    let single = n.array(&[(1, 1_000)], int);
    let both = n.array(&[(1, 2)], pair);
    let start = n.global("many", single, NONE);
    let pairs = n.global("pairs", both, NONE);
    n.number(int, &[]);
    let row = Run {
        start,
        stride: 2,
        count: 1_000,
    };
    let one = |start: u32| Run {
        start,
        stride: 2,
        count: 1,
    };
    let expected = [
        row,
        one(pairs),
        one(pairs + 2),
        one(pairs + 4),
        one(pairs + 6),
    ];
    assert_eq!(n.build().places().unwrap(), [expected]);
}

#[test]
fn symbols_with_wrong_references_are_refused() {
    let base = || {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let node = n.structure("Node", Kind::Structure, &[("v", int, NONE)]);
        n.global("node", node, NONE);
        n.number(node, &[]);
        n.build()
    };
    base().check(4_096).unwrap();
    let (int, node) = (TypeId(0), TypeId(1));
    let main = base().types.len() as u32 - 1;
    let reference = |to: u32| TypeDef::Reference { to: TypeId(to) };
    let more = |ty: TypeDef| move |s: &mut Symbols| s.types.push(ty);
    type Change = Box<dyn FnOnce(&mut Symbols)>;
    let refused: Vec<(Change, &str)> = vec![
        // To itself, to another reference, to the PROGRAM and to nothing.
        (Box::new(more(reference(main + 1))), "can't point to"),
        (Box::new(more(reference(main))), "can't point to"),
        (Box::new(more(reference(99))), "can't point to"),
        // A circle through an array has no name to stop at.
        (
            Box::new(move |s| {
                s.types.push(reference(main + 2));
                s.types.push(TypeDef::Array {
                    bounds: vec![(1, 2)],
                    element: TypeId(main + 1),
                    stride: 8,
                });
            }),
            "can't point to",
        ),
        (
            Box::new(more(TypeDef::Interface {
                name: "a b".to_string(),
            })),
            "name",
        ),
        (
            Box::new(move |s| s.numbered[0].ty = TypeId(99)),
            "can't have a number",
        ),
        (
            Box::new(move |s| s.numbered[0].ty = TypeId(main)),
            "can't have a number",
        ),
        (
            Box::new(move |s| s.numbered.push(s.numbered[0].clone())),
            "can't have a number",
        ),
        (Box::new(move |s| s.numbered[0].is = vec![]), "wrong list"),
        (
            Box::new(move |s| s.numbered[0].is = vec![node, node]),
            "wrong list",
        ),
        (
            Box::new(move |s| s.numbered[0].is = vec![int, node]),
            "wrong list",
        ),
    ];
    for (number, (change, reason)) in refused.into_iter().enumerate() {
        let mut symbols = base();
        change(&mut symbols);
        let error = symbols.check(4_096).expect_err(&format!("{number}"));
        assert!(error.reason.contains(reason), "{number}: {error}");
    }
    // A structure with a reference to itself is right, and its name ends.
    let mut symbols = base();
    symbols.types.insert(1, reference(2));
    for ty in &mut symbols.types[2..] {
        if let TypeDef::Structure { members, .. } = ty {
            members
                .iter_mut()
                .filter(|m| m.ty.0 >= 1)
                .for_each(|m| m.ty.0 += 1);
        }
    }
    symbols.roots.iter_mut().for_each(|root| root.ty.0 += 1);
    symbols.numbered[0].ty.0 += 1;
    symbols.numbered[0].is[0].0 += 1;
    symbols.check(4_096).unwrap();
    assert_eq!(symbols.type_name(TypeId(1)), "REF_TO Node");

    // The most that a program can have, and one more.
    let with = |count: i32| {
        let mut n = Names::new();
        let device = n.add(TypeDef::Interface {
            name: "Device".to_string(),
        });
        let list = n.array(&[(1, count)], device);
        n.global("list", list, NONE);
        n.build().check(DATA_START + 100_000)
    };
    assert!(with(MAX_LINKS as i32).is_ok());
    assert!(with(MAX_LINKS as i32 + 1)
        .unwrap_err()
        .reason
        .contains("too many references"));
}

/// The numbers of the program and those of the symbols belong together.
#[test]
fn other_numbers_are_refused() {
    let world = world();
    let program = || program(&world, world.base, 4, false);
    let mut symbols = world.symbols.clone();
    symbols.numbered.pop();
    assert!(program().set_places(&symbols).is_err());
    let mut symbols = world.symbols.clone();
    symbols.numbered.swap(0, 1);
    assert!(program().set_places(&symbols).is_err());
    let mut changed = program();
    changed.blocks[0].size += 4;
    assert!(changed.set_places(&world.symbols).is_err());
    let mut changed = program();
    changed.blocks[2].is = changed.blocks[0].is.clone();
    assert!(changed.set_places(&world.symbols).is_err());
}

// Online change

/// Random choices that depend on what they are about, so that two versions are mostly the same.
struct Pick<'r> {
    seed: u64,
    about: u64,
    rng: &'r mut Rng,
    /// How many choices of 100 are others.
    others: usize,
}

impl Pick<'_> {
    fn about(&mut self, what: &str) -> &mut Self {
        let hash = |sum: u64, byte: u8| (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3);
        self.about = what.bytes().fold(self.seed, hash);
        self
    }

    fn below(&mut self, n: usize) -> usize {
        self.about = self.about.wrapping_add(1);
        if self.rng.below(100) < self.others {
            return self.rng.below(n);
        }
        Rng(self.about).below(n)
    }
}

/// A random set of variables. Types have the same names in every version, and other members,
/// bounds and places.
struct Version {
    symbols: Symbols,
    end: u32,
}

fn version(rng: &mut Pick, retain: bool) -> Version {
    let mut n = Names::new();
    let scalar = |n: &mut Names, rng: &mut Pick| match rng.below(8) {
        0 => n.elementary(Elementary::Lint),
        _ => TypeId(0),
    };
    let dint = n.elementary(Elementary::Dint);
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let to_dint = n.add(TypeDef::Reference { to: dint });
    let flags = |rng: &mut Pick| {
        if retain && rng.below(2) == 0 {
            RETAIN
        } else {
            NONE
        }
    };
    // `Inner`, `Outer` with some of them, and a structure.
    let mut made: Vec<TypeId> = Vec::new();
    for name in ["Inner", "Outer", "Record"] {
        let kind = if name == "Record" {
            Kind::Structure
        } else {
            Kind::Block
        };
        let mut members = Vec::new();
        for member in ["a", "b", "c", "d", "e"] {
            let ty = match rng.about(&format!("{name}.{member}")).below(9) {
                0 => continue,
                1 | 2 if !made.is_empty() => made[rng.below(made.len())],
                3 if !made.is_empty() => {
                    let low = rng.below(3) as i32;
                    n.array(
                        &[(low, low + rng.below(4) as i32)],
                        made[rng.below(made.len())],
                    )
                }
                4 => {
                    let low = rng.below(3) as i32;
                    n.array(&[(low, low + 2), (0, rng.below(3) as i32)], dint)
                }
                _ => scalar(&mut n, rng),
            };
            members.push((member, ty, flags(rng)));
        }
        if members.is_empty() {
            members.push(("a", dint, NONE));
        }
        for i in (1..members.len()).rev() {
            members.swap(i, rng.rng.below(i + 1));
        }
        made.push(n.structure(name, kind, &members));
    }
    let mut names = vec!["p", "q", "r", "s", "t", "u"];
    for i in (1..names.len()).rev() {
        names.swap(i, rng.rng.below(i + 1));
    }
    rng.about("list");
    let list = n.array(&[(1, 2 + rng.below(3) as i32)], device);
    for name in names {
        let ty = match rng.about(name).below(14) {
            0 => continue,
            1 => {
                // Now it has an address, so nothing can point to it.
                n.at(name, dint, Place::Byte(OUTPUTS_START));
                continue;
            }
            2 => n.array(&[(0, rng.below(4) as i32), (1, 2)], made[rng.below(3)]),
            3 => dint,
            k => made[k % 3],
        };
        let flags = flags(rng);
        match rng.about(&format!("{name}!")).below(2) {
            0 => n.global(&format!("g{name}"), ty, flags),
            _ => n.var(name, ty, flags),
        };
    }
    let all = if retain { RETAIN } else { NONE };
    n.var("devices", list, all);
    n.var("one", to_dint, all);
    n.var("two", to_dint, all);
    let mut numbers = vec![(made[0], rng.below(4) > 0), (made[1], rng.below(4) > 0)];
    if rng.below(2) == 0 {
        numbers.swap(0, 1);
    }
    n.number(dint, &[]);
    for (ty, is_device) in numbers {
        n.number(ty, &[device][..usize::from(is_device)]);
    }
    let end = n.end;
    Version {
        symbols: n.build(),
        end,
    }
}

fn machine(version: &Version) -> Machine {
    let mut b = Builder::new();
    b.var(&vec![0; (version.end - DATA_START) as usize]);
    b.op(Op::Ret);
    Machine::new(Arc::new(b.build()))
}

/// Whether both have the variable with this path, with the same type on each level (R-14.1.1).
fn is_same(old: &Symbols, new: &Symbols, path: &str) -> bool {
    let is_shown = |ty: TypeId, s: &Symbols| match s.get(ty).unwrap() {
        TypeDef::Array {
            bounds, element, ..
        } => format!("{} dimensions of {}", bounds.len(), s.type_name(*element)),
        _ => s.type_name(ty),
    };
    let ends = path
        .match_indices(['.', '['])
        .map(|(at, _)| at)
        .chain([path.len()]);
    ends.into_iter().all(
        |end| match (old.find(&path[..end]), new.find(&path[..end])) {
            (Some(a), Some(b)) => is_shown(a.ty, old) == is_shown(b.ty, new),
            _ => false,
        },
    )
}

// R-19.4.1, R-19.4.2, R-19.4.3
#[test]
fn a_change_leads_to_the_same_variable_or_to_null() {
    let mut rng = Rng(3);
    let (mut kept, mut cleared, mut moved) = (0, 0, 0);
    for round in 0..6_000 {
        let only = [Filter::All, Filter::Retained][round % 2];
        let retain = only == Filter::Retained;
        let seed = rng.next();
        let mut made = |others: usize| {
            let (about, rng) = (seed, &mut rng);
            version(
                &mut Pick {
                    seed,
                    about,
                    rng,
                    others,
                },
                retain,
            )
        };
        let (old, new) = (made(0), made(8));
        old.symbols.check(old.end).unwrap();
        new.symbols.check(new.end).unwrap();
        let mut before = machine(&old);
        let all = everything(&old.symbols);
        let links = old.symbols.links();
        let mut targets = BTreeMap::new();
        for (at, ty, path) in &links {
            let kind = match old.symbols.get(*ty).unwrap() {
                TypeDef::Reference { to } => *to,
                _ => *ty,
            };
            let mut numbers = (0u16..).zip(&old.symbols.numbered);
            let fits: Vec<_> = all
                .iter()
                .filter_map(|(at, ty, path)| {
                    let (number, numbered) = numbers.clone().find(|(_, n)| n.ty == *ty)?;
                    numbered
                        .is
                        .contains(&kind)
                        .then(|| (link(*at, number), path.clone()))
                })
                .collect();
            let _ = numbers.next();
            let value = match rng.below(8) {
                _ if fits.is_empty() => 0,
                0 => 0,
                // Nobody made this one. It must not come over as something.
                1 => rng.next() | 1,
                _ => {
                    let (value, target) = &fits[rng.below(fits.len())];
                    targets.insert(path.to_ascii_lowercase(), target.clone());
                    *value
                }
            };
            assert!(before.write(*at, &value.to_le_bytes()));
        }
        // The saved file has 0 where nothing is retained.
        let mut saved = before.data().to_vec();
        if retain {
            let pieces = old.symbols.retained();
            for (at, byte) in (0u32..).zip(&mut saved) {
                if !pieces.iter().any(|p| (p.at..p.at + p.len).contains(&at)) {
                    *byte = 0;
                }
            }
        }
        let (mut plan, _) = plan(&old.symbols, &new.symbols, only).unwrap();
        let mut after = machine(&new);
        let work = measure(|| match only {
            Filter::All => after.take_over(&before, &mut plan),
            Filter::Retained => after.restore(&saved, 0, &mut plan),
        });
        assert_eq!(work.count_total, 0);

        let mut expected_cleared = Vec::new();
        for (_, ty, path) in new.symbols.links() {
            let leaf = new.symbols.find(&path).unwrap();
            let found = new.symbols.read(&leaf, after.data());
            let old_leaf = old
                .symbols
                .find(&path)
                .filter(|_| is_same(&old.symbols, &new.symbols, &path));
            let was_set = old_leaf.is_some_and(|leaf| {
                let Place::Byte(at) = leaf.place else {
                    panic!()
                };
                before.data()[at as usize..at as usize + 8] != [0; 8]
            });
            let kind = match new.symbols.get(ty).unwrap() {
                TypeDef::Reference { to } => *to,
                _ => ty,
            };
            let target = targets
                .get(&path.to_ascii_lowercase())
                .filter(|_| old_leaf.is_some());
            let expected = target.filter(|target| {
                let can_be = |target: &str| {
                    let leaf = new.symbols.find(target).unwrap();
                    let is_data = matches!(leaf.place, Place::Byte(at) if at >= DATA_START);
                    let numbered = new.symbols.numbered.iter().find(|n| n.ty == leaf.ty);
                    is_data && numbered.is_some_and(|n| n.is.contains(&kind))
                };
                is_same(&old.symbols, &new.symbols, target) && can_be(target)
            });
            assert_eq!(
                found,
                Some(Value::Path(expected.cloned())),
                "round {round}: {path} was {target:?}"
            );
            if let Some(target) = expected {
                kept += 1;
                let place = |s: &Symbols| s.find(target).unwrap().place;
                moved += usize::from(place(&old.symbols) != place(&new.symbols));
            } else if was_set {
                cleared += 1;
                expected_cleared.push(path);
            }
        }
        assert_eq!(
            plan.links.cleared_paths(),
            expected_cleared,
            "round {round}"
        );
    }
    println!("{kept} kept, {moved} of them elsewhere, {cleared} cleared");
    assert!(
        kept > 2_000 && moved > 1_000 && cleared > 2_000,
        "{kept} {moved} {cleared}"
    );
}

/// A new variable has its start value, which is an address of the new program already.
#[test]
fn a_start_value_is_not_translated() {
    let make = |more: bool| {
        let mut n = Names::new();
        let dint = n.elementary(Elementary::Dint);
        let to_dint = n.add(TypeDef::Reference { to: dint });
        if more {
            n.global("first", dint, NONE);
        }
        let x = n.global("x", dint, NONE);
        n.global("old", to_dint, NONE);
        let new = if more {
            n.global("new", to_dint, NONE)
        } else {
            0
        };
        n.number(dint, &[]);
        let end = n.end;
        (
            Version {
                symbols: n.build(),
                end,
            },
            x,
            new,
        )
    };
    let ((old, old_x, _), (new, x, added)) = (make(false), make(true));
    let mut before = machine(&old);
    let Place::Byte(at) = old.symbols.find("old").unwrap().place else {
        panic!()
    };
    before.write(at, &link(old_x, 0).to_le_bytes());
    let mut after = machine(&new);
    after.write(added, &link(x, 0).to_le_bytes());
    let (mut plan, _) = plan(&old.symbols, &new.symbols, Filter::All).unwrap();
    after.take_over(&before, &mut plan);
    for path in ["old", "new"] {
        let leaf = new.symbols.find(path).unwrap();
        let value = new.symbols.read(&leaf, after.data());
        assert_eq!(value, Some(Value::Path(Some("x".to_string()))), "{path}");
    }
}

/// 600,000 pumps in two dimensions are one row, for the program and for the plan.
#[test]
fn a_large_array_is_one_row_in_the_plan() {
    let make = |extra: bool, outer: i32, inner: i32, nested: bool| {
        let mut n = Names::new();
        let dint = n.elementary(Elementary::Dint);
        let device = n.add(TypeDef::Interface {
            name: "Device".to_string(),
        });
        let pump = n.structure("Pump", Kind::Block, &[("Speed", dint, NONE)]);
        let pumps = match nested {
            true => {
                let row = n.array(&[(1, inner)], pump);
                n.array(&[(1, outer)], row)
            }
            false => n.array(&[(1, outer), (1, inner)], pump),
        };
        if extra {
            n.global("first", dint, NONE);
        }
        n.global("pumps", pumps, NONE);
        n.global("d", device, RETAIN);
        n.number(pump, &[device]);
        let end = n.end;
        Version {
            symbols: n.build(),
            end,
        }
    };
    let place = |version: &Version, path: &str| match version.symbols.find(path).unwrap().place {
        Place::Byte(at) => at,
        Place::Bit(..) => panic!(),
    };
    for (nested, path) in [(false, "pumps[299999,2]"), (true, "pumps[299999][2]")] {
        let old = make(false, 300_000, 2, nested);
        for (new, moves) in [
            (make(true, 300_000, 2, nested), 1),
            (make(true, 299_999, 2, nested), 1),
        ] {
            for only in [Filter::All, Filter::Retained] {
                let mut before = machine(&old);
                let value = link(place(&old, path), 0);
                before.write(place(&old, "d"), &value.to_le_bytes());
                let (mut plan, _) = plan(&old.symbols, &new.symbols, only).unwrap();
                assert_eq!(plan.links.moves.len(), moves);
                let mut after = machine(&new);
                after.take_over(&before, &mut plan);
                let leaf = new.symbols.find("d").unwrap();
                let found = new.symbols.read(&leaf, after.data());
                assert_eq!(found, Some(Value::Path(Some(path.to_string()))));
            }
        }
    }
    // With other rows each of them is on its own. Too many for a scan, but not for a start.
    let (old, new) = (
        make(false, 300_000, 2, false),
        make(false, 300_000, 3, false),
    );
    assert!(plan(&old.symbols, &new.symbols, Filter::All).is_err());
    let (plan, _) = plan(&old.symbols, &new.symbols, Filter::Retained).unwrap();
    assert_eq!(plan.links.moves.len(), 300_000);
}

/// `REF_TO` to another type is another type, also when both have the same number in their program.
// R-19.4.2
#[test]
fn a_reference_to_another_type_is_another_variable() {
    let make = |ty: Elementary| {
        let mut n = Names::new();
        let ty = n.elementary(ty);
        let reference = n.add(TypeDef::Reference { to: ty });
        n.global("x", ty, NONE);
        n.global("r", reference, NONE);
        n.number(ty, &[]);
        n.build()
    };
    let (old, new) = (make(Elementary::Dint), make(Elementary::Real));
    let (made, report) = plan(&old, &new, Filter::All).unwrap();
    assert!(made.links.places.is_empty() && made.ranges.is_empty());
    let found = report.retyped.iter().find(|v| v.path == "r").unwrap();
    assert_eq!(
        (found.old.as_str(), found.new.as_str()),
        ("REF_TO DINT", "REF_TO REAL")
    );
    let (made, report) = plan(&old, &old, Filter::All).unwrap();
    assert_eq!((made.links.places.len(), report.retyped.len()), (1, 0));
}

/// Nobody can write one: every form of a value is refused for these types.
// R-19.3.1
#[test]
fn no_value_fits_a_reference() {
    use plc_vm::Plain;
    let types = [
        TypeDef::Interface {
            name: "Device".to_string(),
        },
        TypeDef::Reference { to: TypeId(0) },
    ];
    for ty in &types {
        for plain in [
            Plain::Nothing,
            Plain::Integer(0),
            Plain::Integer(4_294_967_488),
            Plain::Text("one".to_string()),
            Plain::Text(String::new()),
            Plain::Bool(false),
            Plain::Real(0.0),
        ] {
            assert_eq!(Value::from_plain(ty, &plain), None);
        }
        for value in [
            Value::Path(None),
            Value::Path(Some("one".to_string())),
            Value::Int(0),
            Value::Uint(0),
        ] {
            assert_eq!(value.to_bytes(ty), None);
        }
        assert_eq!(Value::read(ty, &[0; 8]), None);
        assert!(ty.is_link() && ty.wanted().contains("only the program"));
    }
    assert_eq!(Value::Path(None).to_plain(&types[0]), Plain::Nothing);
    let _ = Flags::NONE;
}

/// S1: a hidden member or variable may not have a reference or interface anywhere inside it,
/// because online change copies hidden state without translating links.
#[test]
fn hidden_members_with_references_or_interfaces_are_refused() {
    let hidden = Flags {
        hidden: true,
        ..NONE
    };
    // 1. Direct Interface in hidden struct member
    {
        let mut n = Names::new();
        let dev = n.add(TypeDef::Interface {
            name: "Dev".to_string(),
        });
        let s = n.structure("S", Kind::Block, &[("$d", dev, hidden)]);
        n.var("x", s, NONE);
        let err = n.build().check(DATA_START + 64).unwrap_err();
        assert!(err.reason.contains("hidden"), "{err}");
    }
    // 2. Direct Reference in hidden struct member
    {
        let mut n = Names::new();
        let dint = n.elementary(Elementary::Dint);
        let r = n.add(TypeDef::Reference { to: dint });
        let s = n.structure("S", Kind::Block, &[("$r", r, hidden)]);
        n.var("x", s, NONE);
        let err = n.build().check(DATA_START + 64).unwrap_err();
        assert!(err.reason.contains("hidden"), "{err}");
    }
    // 3. Array of Interface in hidden struct member
    {
        let mut n = Names::new();
        let dev = n.add(TypeDef::Interface {
            name: "Dev".to_string(),
        });
        let arr = n.array(&[(1, 3)], dev);
        let s = n.structure("S", Kind::Block, &[("$a", arr, hidden)]);
        n.var("x", s, NONE);
        let err = n.build().check(DATA_START + 64).unwrap_err();
        assert!(err.reason.contains("hidden"), "{err}");
    }
    // 4. Nested Struct containing Reference inside a hidden struct member
    {
        let mut n = Names::new();
        let dint = n.elementary(Elementary::Dint);
        let r = n.add(TypeDef::Reference { to: dint });
        let inner = n.structure("Inner", Kind::Structure, &[("r", r, NONE)]);
        let outer = n.structure("Outer", Kind::Block, &[("$in", inner, hidden)]);
        n.var("x", outer, NONE);
        let err = n.build().check(DATA_START + 64).unwrap_err();
        assert!(err.reason.contains("hidden"), "{err}");
    }
    // 5. Hidden global variable with Interface
    {
        let mut n = Names::new();
        let dev = n.add(TypeDef::Interface {
            name: "Dev".to_string(),
        });
        n.global("$g", dev, hidden);
        let err = n.build().check(DATA_START + 64).unwrap_err();
        assert!(err.reason.contains("hidden"), "{err}");
    }
    // 6. Hidden PROGRAM variable with Reference
    {
        let mut n = Names::new();
        let dint = n.elementary(Elementary::Dint);
        let r = n.add(TypeDef::Reference { to: dint });
        n.var("$p", r, hidden);
        let err = n.build().check(DATA_START + 64).unwrap_err();
        assert!(err.reason.contains("hidden"), "{err}");
    }
    // 7. A hidden non-link member (like a DINT) is still accepted.
    {
        let mut n = Names::new();
        let dint = n.elementary(Elementary::Dint);
        let s = n.structure("S", Kind::Block, &[("$ok", dint, hidden)]);
        n.var("x", s, NONE);
        n.build().check(DATA_START + 64).unwrap();
    }
}

/// S2: a hostile crafted retain file with huge or deeply nested arrays/structs cannot amplify
/// memory or time without bound during `plan(..., Filter::Retained)`.
#[test]
fn hostile_retain_file_is_bounded_in_memory_and_time() {
    use plc_vm::PlanTooLarge;
    use std::time::Instant;

    // Case 1: 2D array where the inner bound differs between retain file and running program.
    // Both have only 1 Run in `places()`, and < 200 bytes encoded, yet would emit 5,000,000 Moves
    // if `Filter::Retained` were unbounded.
    let make_2d = |inner: i32| {
        let mut n = Names::new();
        let b = n.elementary(Elementary::Bool);
        let r = n.add(TypeDef::Reference { to: b });
        let arr = n.array(&[(1, 5_000_000), (1, inner)], b);
        n.global("big", arr, NONE);
        n.global("ptr", r, RETAIN);
        n.number(b, &[]);
        let end = n.end;
        (n.build(), end)
    };
    let (old_2d, old_end) = make_2d(3);
    let (new_2d, new_end) = make_2d(2);
    old_2d.check(old_end).unwrap();
    new_2d.check(new_end).unwrap();
    assert!(old_2d.encode().len() < 300);

    let start = Instant::now();
    let mut result = None;
    let used = measure(|| result = Some(plan(&old_2d, &new_2d, Filter::Retained)));
    assert_eq!(result.unwrap().unwrap_err(), PlanTooLarge);
    assert!(
        used.bytes_max < 128 * 1024 * 1024,
        "2D hostile retain used {} bytes",
        used.bytes_max
    );
    assert!(
        start.elapsed().as_secs() < 5,
        "2D hostile retain took {:?}",
        start.elapsed()
    );

    // Case 2: deeply nested arrays of a struct with two numbered members (2^21 = 2,097,152 moves
    // across 20 levels of caching).
    let make_nested = || {
        let mut n = Names::new();
        let b = n.elementary(Elementary::Bool);
        let r = n.add(TypeDef::Reference { to: b });
        let mut cur = n.structure("Pair", Kind::Structure, &[("a", b, NONE), ("b", b, NONE)]);
        for _ in 0..20 {
            cur = n.array(&[(1, 2)], cur);
        }
        n.global("nest", cur, NONE);
        n.global("ptr", r, RETAIN);
        n.number(b, &[]);
        let end = n.end;
        (n.build(), end)
    };
    let (old_n, old_n_end) = make_nested();
    let (new_n, new_n_end) = make_nested();
    old_n.check(old_n_end).unwrap();
    new_n.check(new_n_end).unwrap();

    let start = Instant::now();
    let mut result = None;
    let used = measure(|| result = Some(plan(&old_n, &new_n, Filter::Retained)));
    assert_eq!(result.unwrap().unwrap_err(), PlanTooLarge);
    assert!(
        used.bytes_max < 128 * 1024 * 1024,
        "nested hostile retain used {} bytes",
        used.bytes_max
    );
    assert!(
        start.elapsed().as_secs() < 5,
        "nested hostile retain took {:?}",
        start.elapsed()
    );
}
