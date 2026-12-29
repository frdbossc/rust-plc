//! Paths, and values of variables.

use plc_vm::memory::DATA_START;
use plc_vm::{Block, Elementary, Flags, Kind, Leaf, Place, Symbols, TypeDef, Value};

use crate::names::{Names, RETAIN};

/// `Limit` (global), and in `Main`: `Count`, `t1` (TON), `m` (2 by 3 INT), `Motors` (2 of the
/// block `Motor`) and `Start` at `%IX3.7`.
fn symbols() -> Symbols {
    let mut n = Names::new();
    let bool = n.elementary(Elementary::Bool);
    let int = n.elementary(Elementary::Int);
    let dint = n.elementary(Elementary::Dint);
    let ton = n.standard(Block::Ton);
    let m = n.array(&[(-1, 0), (1, 3)], int);
    let motor = [("On", bool, Flags::INPUT), ("Hours", dint, RETAIN)];
    let motor = n.structure("Motor", Kind::Block, &motor);
    let motors = n.array(&[(1, 2)], motor);
    n.global("Limit", dint, Flags::NONE); // 192
    n.var("Count", dint, RETAIN); // 196
    n.var("t1", ton, RETAIN); // 200
    n.var("m", m, Flags::NONE); // 232
    n.var("Motors", motors, Flags::NONE); // 244
    n.at("Start", bool, Place::Bit(3, 7));
    let end = n.end;
    let symbols = n.build();
    assert_eq!(symbols.check(end), Ok(()));
    symbols
}

fn at(leaf: Option<Leaf>) -> Option<Place> {
    leaf.map(|leaf| leaf.place)
}

#[test]
fn a_path_leads_to_its_place() {
    let symbols = symbols();
    for (path, address) in [
        ("Limit", 192),
        ("Main.Count", 196),
        ("MAIN.count", 196),
        ("Main.t1", 200),
        ("Main.t1.ET", 216),
        ("Main.m", 232),
        ("Main.m[-1,1]", 232),
        ("Main.m[-1,3]", 236),
        ("Main.m[0,1]", 238),
        ("Main.Motors[2].Hours", 256),
    ] {
        assert_eq!(at(symbols.find(path)), Some(Place::Byte(address)), "{path}");
    }
    assert_eq!(at(symbols.find("Main.Start")), Some(Place::Bit(3, 7)));

    for path in [
        "",
        ".",
        "Count",
        "Main.",
        ".Main",
        "Main..Count",
        "Main.Count.",
        "Main.Count.x",
        "Main.Count[1]",
        "Main.t1.$IN",
        "Main.t1.$TIME",
        "Main.t1[0]",
        "Main.m.x",
        "Main.m[",
        "Main.m[]",
        "Main.m[0]",
        "Main.m[0][1]",
        "Main.m[0,1",
        "Main.m[0,1,1]",
        "Main.m[0,1]x",
        "Main.m[0,1].x",
        "Main.m[ 0,1]",
        "Main.m[0, 1]",
        "Main.m[+0,1]",
        "Main.m[-0,1]",
        "Main.m[00,1]",
        "Main.m[0,01]",
        "Main.m[1,1]",
        "Main.m[0,4]",
        "Main.m[0,4294967297]",
        "Main.Motors[0].On",
        "Main.Motors[2]On",
        "Main Count",
    ] {
        assert_eq!(symbols.find(path), None, "{path}");
    }
}

#[test]
fn a_path_without_the_program_was_meant_with_it() {
    let symbols = symbols();
    let meant = |path| symbols.meant(path);
    assert_eq!(meant("count").as_deref(), Some("Main.Count"));
    assert_eq!(meant("motors[2].On").as_deref(), Some("Main.Motors[2].On"));
    assert_eq!(meant("Nope"), None);
    assert_eq!(meant(""), None);
}

#[test]
fn meant_and_paths_search_all_programs() {
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    n.global("Shared", int, Flags::NONE);
    n.var("Alpha", int, Flags::NONE);
    let second_at = n.end;
    let mut sym = n.build();
    let ty = plc_vm::TypeId(sym.types.len() as u32);
    sym.types.push(TypeDef::Structure {
        name: "Second".to_string(),
        kind: Kind::Program,
        size: 0,
        members: vec![plc_vm::Symbol {
            name: "Beta".to_string(),
            ty: int,
            place: Place::Byte(second_at),
            flags: Flags::NONE,
        }],
    });
    sym.roots.push(plc_vm::Symbol {
        name: "Second".to_string(),
        ty,
        place: Place::Byte(0),
        flags: Flags::NONE,
    });
    assert_eq!(sym.check(second_at + 2), Ok(()));
    assert_eq!(sym.meant("alpha").as_deref(), Some("Main.Alpha"));
    assert_eq!(sym.meant("beta").as_deref(), Some("Second.Beta"));
    assert_eq!(
        sym.find("Second.Beta").map(|l| l.place),
        Some(Place::Byte(second_at))
    );
    let leaves: Vec<_> = sym.leaves("").map(|(p, _)| p).collect();
    assert_eq!(leaves, ["Shared", "Main.Alpha", "Second.Beta"]);
}

#[test]
fn all_values_in_the_order_of_the_declaration() {
    let symbols = symbols();
    let list = |prefix| {
        let leaves = symbols.leaves(prefix);
        leaves.map(|(path, _)| path).collect::<Vec<_>>()
    };
    let expected = [
        "Limit",
        "Main.Count",
        "Main.t1.IN",
        "Main.t1.PT",
        "Main.t1.Q",
        "Main.t1.ET",
        "Main.m[-1,1]",
        "Main.m[-1,2]",
        "Main.m[-1,3]",
        "Main.m[0,1]",
        "Main.m[0,2]",
        "Main.m[0,3]",
        "Main.Motors[1].On",
        "Main.Motors[1].Hours",
        "Main.Motors[2].On",
        "Main.Motors[2].Hours",
        "Main.Start",
    ];
    assert_eq!(list(""), expected);
    assert_eq!(list("main"), expected[1..]);
    assert_eq!(list("main.T1"), expected[2..6]);
    assert_eq!(list("Main.Motors[2]"), expected[14..16]);
    // A value itself, with the name as it is declared.
    assert_eq!(list("MAIN.COUNT"), ["Main.Count"]);
    assert!(list("Main.x").is_empty() && list("Mai").is_empty());

    let retained: Vec<_> = symbols
        .leaves("")
        .filter(|(_, leaf)| leaf.flags.retain)
        .map(|(path, _)| path)
        .collect();
    let expected = [
        "Main.Count",
        "Main.t1.IN",
        "Main.t1.PT",
        "Main.t1.Q",
        "Main.t1.ET",
        "Main.Motors[1].Hours",
        "Main.Motors[2].Hours",
    ];
    assert_eq!(retained, expected);
    for (path, leaf) in symbols.leaves("") {
        assert_eq!(symbols.find(&path), Some(leaf), "{path}");
    }
}

/// The list is made one by one, so the first values of a large array cost nothing.
#[test]
fn a_large_array_is_not_written_out() {
    let mut n = Names::new();
    let bool = n.elementary(Elementary::Bool);
    let large = n.array(&[(1, 16_000_000)], bool);
    n.var("a", large, Flags::NONE);
    let symbols = n.build();
    let found: Vec<_> = symbols.leaves("").take(2).map(|(path, _)| path).collect();
    assert_eq!(found, ["Main.a[1]", "Main.a[2]"]);
    let last = symbols.find("Main.a[16000000]");
    assert_eq!(at(last), Some(Place::Byte(DATA_START + 15_999_999)));
}

#[test]
fn values_to_and_from_bytes() {
    use Elementary::*;
    let enumeration = TypeDef::Enumeration {
        name: "Mode".to_string(),
        values: vec![("Off".to_string(), 0), ("Auto".to_string(), -2)],
    };
    let text = TypeDef::Text { max: 5 };
    let ty = TypeDef::Elementary;
    let chars = |text: &str| Value::Text(text.as_bytes().to_vec());
    for (ty, value, bytes) in [
        (ty(Bool), Value::Bool(true), &[1][..]),
        (ty(Sint), Value::Int(-2), &[0xFE]),
        (ty(Usint), Value::Uint(254), &[0xFE]),
        (ty(Byte), Value::Uint(255), &[0xFF]),
        (ty(Int), Value::Int(-32_768), &[0, 0x80]),
        (ty(Uint), Value::Uint(65_535), &[0xFF, 0xFF]),
        (ty(Word), Value::Uint(0x1234), &[0x34, 0x12]),
        (ty(Dint), Value::Int(-1), &[0xFF; 4]),
        (ty(Udint), Value::Uint(1 << 31), &[0, 0, 0, 0x80]),
        (ty(Dword), Value::Uint(1), &[1, 0, 0, 0]),
        (ty(Lint), Value::Int(i64::MIN), &[0, 0, 0, 0, 0, 0, 0, 0x80]),
        (ty(Ulint), Value::Uint(u64::MAX), &[0xFF; 8]),
        (ty(Lword), Value::Uint(1), &[1, 0, 0, 0, 0, 0, 0, 0]),
        (ty(Time), Value::Time(-1), &[0xFF; 8]),
        (ty(Real), Value::Real(1.0), &[0, 0, 0x80, 0x3F]),
        (ty(Lreal), Value::Lreal(-2.0), &[0, 0, 0, 0, 0, 0, 0, 0xC0]),
        (enumeration.clone(), Value::Enumeration(-2), &[0xFE, 0xFF]),
        (text.clone(), chars("abc"), &[3, b'a', b'b', b'c']),
        (text.clone(), chars(""), &[0]),
    ] {
        assert_eq!(value.to_bytes(&ty).as_deref(), Some(bytes), "{ty:?}");
        let mut memory = bytes.to_vec();
        memory.resize(8, 0x55);
        assert_eq!(Value::read(&ty, &memory), Some(value), "{ty:?}");
    }
    for (ty, value) in [
        (ty(Sint), Value::Int(128)),
        (ty(Usint), Value::Uint(256)),
        (ty(Int), Value::Int(-32_769)),
        (ty(Int), Value::Uint(1)),
        (ty(Uint), Value::Int(1)),
        (ty(Udint), Value::Uint(1 << 32)),
        (ty(Bool), Value::Int(1)),
        (ty(Time), Value::Int(1)),
        (ty(Real), Value::Lreal(1.0)),
        (enumeration.clone(), Value::Enumeration(1)),
        (ty(Int), Value::Enumeration(0)),
        (text.clone(), chars("abcdef")),
        (ty(Bool), chars("a")),
    ] {
        assert_eq!(value.to_bytes(&ty), None, "{ty:?} {value:?}");
    }
    // Something from outside: another byte than 0 or 1, and a length above the maximum.
    assert_eq!(Value::read(&ty(Bool), &[4]), Some(Value::Bool(true)));
    let read = Value::read(&text, b"\xFFabcdefg");
    assert_eq!(read, Some(chars("abcde")));
    // Not enough bytes.
    assert_eq!(Value::read(&ty(Dint), &[0; 3]), None);
    assert_eq!(Value::read(&text, &[0; 5]), None);
}

#[test]
fn a_bit_is_read_from_its_byte() {
    let symbols = symbols();
    let leaf = symbols.find("Main.Start").unwrap();
    let mut data = vec![0; 300];
    assert_eq!(symbols.read(&leaf, &data), Some(Value::Bool(false)));
    data[3] = 0x80;
    assert_eq!(symbols.read(&leaf, &data), Some(Value::Bool(true)));
    let all = symbols.find("Main.m").unwrap();
    assert_eq!(symbols.read(&all, &data), None);
}
