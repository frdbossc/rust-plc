//! Symbols that must be refused, and those next to them that must be accepted.

use plc_vm::{Block, Elementary, Flags, Kind, Place, Symbol, Symbols, TypeDef, TypeId};

use crate::names::{Names, RETAIN};

/// Types 0 to 2 are BOOL, INT and TIME, 3 is the structure `S` with an INT and a TIME, 4 is an
/// array of 3 of them. The global variable `g` is an INT, and the PROGRAM has `a` (INT) and
/// `m` (the array). Type 5 is the PROGRAM.
fn symbols() -> (Symbols, u32) {
    let mut n = Names::new();
    n.elementary(Elementary::Bool);
    let int = n.elementary(Elementary::Int);
    let time = n.elementary(Elementary::Time);
    let members = [("n", int, Flags::NONE), ("t", time, Flags::NONE)];
    let s = n.structure("S", Kind::Structure, &members);
    let array = n.array(&[(1, 3)], s);
    n.global("g", int, RETAIN);
    n.var("a", int, Flags::NONE);
    n.var("m", array, Flags::NONE);
    let end = n.end;
    (n.build(), end)
}

const BOOL: TypeId = TypeId(0);
const INT: TypeId = TypeId(1);
const S: TypeId = TypeId(3);

type Change = fn(&mut Symbols);

fn members(symbols: &mut Symbols, ty: usize) -> &mut Vec<Symbol> {
    match &mut symbols.types[ty] {
        TypeDef::Structure { members, .. } => members,
        _ => panic!("no structure"),
    }
}

fn structure(symbols: &mut Symbols) -> &mut Vec<Symbol> {
    members(symbols, 3)
}

fn program(symbols: &mut Symbols) -> &mut Vec<Symbol> {
    members(symbols, 5)
}

fn array(symbols: &mut Symbols) -> (&mut Vec<(i32, i32)>, &mut TypeId, &mut u32) {
    match &mut symbols.types[4] {
        TypeDef::Array {
            bounds,
            element,
            stride,
        } => (bounds, element, stride),
        _ => panic!("no array"),
    }
}

/// Puts something else in the place of the type INT.
fn type_1(symbols: &mut Symbols, ty: TypeDef) {
    symbols.types[1] = ty;
}

fn values(values: &[(&str, i16)]) -> TypeDef {
    TypeDef::Enumeration {
        name: "E".to_string(),
        values: values.iter().map(|(n, v)| (n.to_string(), *v)).collect(),
    }
}

/// The variable `a` of the PROGRAM gets this type and place.
fn a(symbols: &mut Symbols, ty: TypeId, place: Place) {
    let a = &mut program(symbols)[0];
    (a.ty, a.place) = (ty, place);
}

#[test]
fn symbols_that_are_accepted() {
    let changes: &[(&str, Change)] = &[
        ("as it is", |_| {}),
        ("an enumeration", |s| {
            type_1(s, values(&[("A", 0), ("B", -5)]))
        }),
        ("a short text", |s| type_1(s, TypeDef::Text { max: 1 })),
        ("%IX0.0", |s| a(s, BOOL, Place::Bit(0, 0))),
        ("%QX7.7", |s| a(s, BOOL, Place::Bit(96 + 7, 7))),
        ("%IW65", |s| a(s, INT, Place::Byte(65))),
        ("%QW78", |s| a(s, INT, Place::Byte(96 + 78))),
        ("two on one address", |s| {
            a(s, INT, Place::Byte(64));
            let mut other = program(s)[0].clone();
            other.name = "b".to_string();
            program(s).push(other);
        }),
        ("a hidden member", |s| {
            let n = &mut structure(s)[0];
            n.name = "$N".to_string();
            n.flags = Flags::CLOCK;
        }),
        ("a gap between elements", |s| {
            *array(s).0 = vec![(1, 2)];
            *array(s).2 = 24;
        }),
        ("an empty structure", |s| structure(s).clear()),
        ("the lowest index", |s| {
            *array(s).0 = vec![(i32::MIN, i32::MIN + 2)]
        }),
        ("six dimensions", |s| *array(s).0 = vec![(1, 1); 6]),
    ];
    for (name, change) in changes {
        let (mut symbols, end) = symbols();
        change(&mut symbols);
        assert_eq!(symbols.check(end), Ok(()), "{name}");
    }
    // A program without variables.
    assert_eq!(Names::new().build().check(192), Ok(()));
    for &block in Block::ALL {
        let mut n = Names::new();
        let ty = n.standard(block);
        n.global("x", ty, Flags::NONE);
        let end = n.end;
        assert_eq!(n.build().check(end), Ok(()), "{block:?}");
    }
}

#[test]
fn symbols_that_are_refused() {
    const NAME: &str = "this name isn't allowed";
    const NESTED: &str = "a type uses one that doesn't stand before it";
    const LARGE: &str = "a type is larger than the memory";
    const OVERLAP: &str = "two variables share memory";
    const NO_PROGRAM: &str = "there is no PROGRAM at the end";
    const PART: &str = "a PROGRAM can't be a part of something";
    const ADDRESS: &str = "this type can't have an address";
    const EXISTS: &str = "an address that doesn't exist";
    const HIDDEN: &str = "a hidden member needs a name with $, and only such a member";
    const TWICE: &str = "two variables have the same name";
    const VALUES: &str = "two values of an enumeration are the same";
    const BIT: &str = "a bit needs a BOOL, and a number from 0 to 7";
    const OUTSIDE: &str = "a variable is outside the data";
    let changes: &[(&str, Change)] = &[
        // Types.
        (NESTED, |s| structure(s)[0].ty = S),
        (NESTED, |s| structure(s)[0].ty = TypeId(4)),
        (NESTED, |s| *array(s).1 = TypeId(4)),
        (NESTED, |s| *array(s).1 = TypeId(99)),
        (NESTED, |s| program(s)[0].ty = TypeId(99)),
        ("wrong length of a STRING", |s| {
            type_1(s, TypeDef::Text { max: 0 })
        }),
        ("wrong length of a STRING", |s| {
            type_1(s, TypeDef::Text { max: 255 })
        }),
        ("an enumeration without values", |s| type_1(s, values(&[]))),
        (VALUES, |s| type_1(s, values(&[("A", 0), ("a", 1)]))),
        (VALUES, |s| type_1(s, values(&[("A", 1), ("B", 1)]))),
        (NAME, |s| type_1(s, values(&[("A b", 1)]))),
        ("a member is outside its structure", |s| {
            structure(s)[1].place = Place::Byte(9);
        }),
        ("a member is outside its structure", |s| {
            structure(s)[1].place = Place::Byte(u32::MAX - 3);
        }),
        ("a bit can't be a member", |s| {
            structure(s)[0].place = Place::Bit(0, 0)
        }),
        // Without this check, 32 structures in each other with two members each at the same
        // place would have 4 billion values in a few bytes.
        (OVERLAP, |s| structure(s)[0].place = Place::Byte(7)),
        (OVERLAP, |s| structure(s)[1].place = Place::Byte(0)),
        ("a type without a size", |s| {
            structure(s).clear();
            if let TypeDef::Structure { size, .. } = &mut s.types[3] {
                *size = 0;
            }
        }),
        (LARGE, |s| {
            if let TypeDef::Structure { size, .. } = &mut s.types[3] {
                *size = 16 * 1024 * 1024 + 1;
            }
            *array(s).2 = u32::MAX;
        }),
        ("the elements of an array overlap", |s| *array(s).2 = 15),
        ("the elements of an array overlap", |s| *array(s).2 = 0),
        ("an array without elements", |s| *array(s).0 = vec![(2, 1)]),
        ("wrong number of dimensions", |s| array(s).0.clear()),
        ("wrong number of dimensions", |s| {
            *array(s).0 = vec![(1, 1); 7]
        }),
        (LARGE, |s| *array(s).0 = vec![(i32::MIN, i32::MAX)]),
        (LARGE, |s| *array(s).0 = vec![(i32::MIN, i32::MAX); 6]),
        // 2^28 elements of 16 bytes: 0 in 32 bits.
        (LARGE, |s| *array(s).0 = vec![(0, (1 << 28) - 1)]),
        // Names and flags.
        (NAME, |s| structure(s)[0].name = "a.b".to_string()),
        (NAME, |s| structure(s)[0].name = String::new()),
        (NAME, |s| structure(s)[0].name = "a".repeat(129)),
        (NAME, |s| program(s)[0].name = "ä".to_string()),
        (NAME, |s| s.roots[0].name = "a[1]".to_string()),
        (NAME, |s| s.roots[1].name = "1".to_string()),
        (NAME, |s| {
            if let TypeDef::Structure { name, .. } = &mut s.types[3] {
                *name = "S\n".to_string();
            }
        }),
        (HIDDEN, |s| structure(s)[0].name = "$n".to_string()),
        (HIDDEN, |s| structure(s)[0].flags.hidden = true),
        (HIDDEN, |s| structure(s)[0].flags.clock = true),
        (TWICE, |s| structure(s)[1].name = "N".to_string()),
        (TWICE, |s| program(s)[1].name = "A".to_string()),
        (TWICE, |s| s.roots[0].name = "MAIN".to_string()),
        // The PROGRAM.
        (NO_PROGRAM, |s| s.roots.clear()),
        (NO_PROGRAM, |s| s.roots.swap(0, 1)),
        (NO_PROGRAM, |s| s.roots[1].place = Place::Byte(192)),
        ("the PROGRAM can't be hidden", |s| {
            s.roots[1].name = "$Main".to_string();
            s.roots[1].flags = Flags::HIDDEN;
        }),
        ("the PROGRAM has a size of 0", |s| {
            if let TypeDef::Structure { size, .. } = &mut s.types[5] {
                *size = 8;
            }
        }),
        (PART, |s| {
            s.types.push(TypeDef::Array {
                bounds: vec![(1, 1)],
                element: TypeId(5),
                stride: 1,
            });
        }),
        ("a variable without a type", |s| s.roots[0].ty = TypeId(5)),
        ("a variable without a type", |s| s.roots[0].ty = TypeId(6)),
        // Places.
        (OVERLAP, |s| s.roots[0].place = Place::Byte(193)),
        (OVERLAP, |s| program(s)[0].place = Place::Byte(192)),
        (OUTSIDE, |s| s.roots[0].place = Place::Byte(247)),
        (OUTSIDE, |s| s.roots[0].place = Place::Byte(u32::MAX)),
        (BIT, |s| a(s, BOOL, Place::Bit(0, 8))),
        (BIT, |s| a(s, INT, Place::Bit(0, 0))),
        (EXISTS, |s| a(s, BOOL, Place::Bit(8, 0))),
        (EXISTS, |s| a(s, BOOL, Place::Bit(192, 0))),
        (EXISTS, |s| a(s, BOOL, Place::Bit(176, 0))),
        (EXISTS, |s| a(s, INT, Place::Byte(7))),
        // Its second byte would be an output.
        (EXISTS, |s| a(s, INT, Place::Byte(95))),
        (EXISTS, |s| a(s, INT, Place::Byte(96 + 79))),
        (EXISTS, |s| a(s, INT, Place::Byte(191))),
        (ADDRESS, |s| a(s, BOOL, Place::Byte(0))),
        (ADDRESS, |s| a(s, S, Place::Byte(0))),
        ("an address can't be retained", |s| {
            a(s, INT, Place::Byte(64));
            program(s)[0].flags.retain = true;
        }),
    ];
    for (number, (reason, change)) in changes.iter().enumerate() {
        let (mut symbols, end) = symbols();
        change(&mut symbols);
        let error = symbols.check(end).expect_err(reason);
        assert_eq!(error.reason, *reason, "{number}: {error}");
    }
    let (symbols, end) = symbols();
    assert_eq!(symbols.check(end - 1).unwrap_err().reason, OUTSIDE);
}

#[test]
fn types_are_at_most_32_deep() {
    for (depth, ok) in [(32, true), (33, false)] {
        let mut n = Names::new();
        let mut ty = n.elementary(Elementary::Bool);
        for level in 0..depth {
            ty = if level % 2 == 0 {
                n.array(&[(1, 1)], ty)
            } else {
                n.structure("S", Kind::Structure, &[("m", ty, Flags::NONE)])
            };
        }
        n.global("x", ty, Flags::NONE);
        let end = n.end;
        assert_eq!(n.build().check(end).is_ok(), ok, "{depth}");
    }
}

#[test]
fn a_message_shows_no_strange_characters() {
    let (mut symbols, end) = symbols();
    symbols.roots[0].name = "a\n\u{202E}b".to_string();
    let text = symbols.check(end).unwrap_err().to_string();
    assert_eq!(text, "\"a\\n\\u{202e}b\": this name isn't allowed");
}

#[test]
fn multiple_programs_are_checked() {
    let make = |count: usize, overlap: bool| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        n.global("g", int, RETAIN);
        let mut sym = n.build();
        sym.roots.pop(); // remove default Main
        sym.types.pop();
        let mut addr = 194u32;
        for i in 0..count {
            let var_addr = if overlap && i == 1 { 194 } else { addr };
            addr += 2;
            let ty = TypeId(sym.types.len() as u32);
            let name = format!("Prog{i}");
            sym.types.push(TypeDef::Structure {
                name: name.clone(),
                kind: Kind::Program,
                size: 0,
                members: vec![Symbol {
                    name: format!("x{i}"),
                    ty: int,
                    place: Place::Byte(var_addr),
                    flags: Flags::NONE,
                }],
            });
            sym.roots.push(Symbol {
                name,
                ty,
                place: Place::Byte(0),
                flags: Flags::NONE,
            });
        }
        (sym, addr)
    };
    let (sym, end) = make(2, false);
    assert_eq!(sym.check(end), Ok(()));
    let (sym, end) = make(64, false);
    assert_eq!(sym.check(end), Ok(()));
    let (sym, end) = make(65, false);
    assert_eq!(sym.check(end).unwrap_err().reason, "too many PROGRAMs");
    let (sym, end) = make(2, true);
    assert_eq!(
        sym.check(end).unwrap_err().reason,
        "two variables share memory"
    );
}
