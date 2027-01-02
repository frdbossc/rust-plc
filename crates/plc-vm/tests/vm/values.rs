//! Values as people and files write them, retained bytes, and pages of the list of variables.

use std::sync::Arc;

use plc_vm::memory::DATA_START;
use plc_vm::{
    plan, time, Block, Elementary, Filter, Kind, Machine, Op, Plain, Retained, Symbols, TypeDef,
    Value,
};

use crate::builder::Builder;
use crate::names::{Names, NONE, RETAIN};
use crate::plan::random_symbols;
use crate::Rng;

#[test]
fn a_time_has_all_its_parts_that_are_not_zero() {
    const MS: i64 = 1_000_000;
    for (ns, text) in [
        (0, "T#0s"),
        (90_500 * MS, "T#1m30s500ms"),
        (-5 * MS, "T#-5ms"),
        (1, "T#1ns"),
        (1_001_001_001, "T#1s1ms1us1ns"),
        (86_400_000 * MS, "T#1d"),
        (400 * 86_400_000 * MS + 3_600_000 * MS, "T#400d1h"),
        (i64::MAX, "T#106751d23h47m16s854ms775us807ns"),
        (i64::MIN, "T#-106751d23h47m16s854ms775us808ns"),
    ] {
        assert_eq!(time::to_text(ns), text);
        assert_eq!(time::parse(text), Ok(ns));
    }
    let mut rng = Rng(1);
    for _ in 0..10_000 {
        let ns = rng.next() as i64 >> rng.below(64);
        assert_eq!(time::parse(&time::to_text(ns)), Ok(ns));
    }
}

/// The forms of section 1.5 of `docs/language.md`.
#[test]
fn a_time_can_be_written_in_every_form_of_the_language() {
    const S: i64 = 1_000_000_000;
    for (text, ns) in [
        ("T#1h2m3.5s", 3_723_500_000_000),
        ("time#1.5S", 1_500_000_000),
        ("t#90m", 5_400 * S),
        ("T#36h5m", 129_900 * S),
        ("T#1h_30m", 5_400 * S),
        ("T#10_000ms", 10 * S),
        ("T#-1m30s", -90 * S),
        ("T#1.000_000_001s", S + 1),
        ("T#0.50s", S / 2),
        ("T#1.0ns", 1),
    ] {
        assert_eq!(time::parse(text), Ok(ns), "{text}");
    }
    for text in [
        "",
        "5s",
        "T",
        "T#",
        "T#-",
        "T#5",
        "T#s",
        "T#5x",
        "T#1s1h",
        "T#1s1s",
        "T#1.5h2m",
        "T#1h90m",
        "T#0.5ns",
        "T#1__0s",
        "T#_1s",
        "T#1_s",
        "T#1. s",
        "T#.5s",
        "T#1.s",
        "T# 5s",
        "T#5s ",
        "T#+5s",
        "T#--5s",
        "S#5s",
        "T#300000d",
        "T#1h__2m",
        "T#5sé",
    ] {
        assert!(time::parse(text).is_err(), "{text}");
    }
}

fn text(text: &str) -> Plain {
    Plain::Text(text.to_string())
}

#[test]
fn values_in_json_and_toml() {
    use Elementary::*;
    use Plain::{Integer, Nothing};
    let ty = TypeDef::Elementary;
    let mode = TypeDef::Enumeration {
        name: "Mode".to_string(),
        values: vec![("Off".to_string(), 0), ("Auto".to_string(), 10)],
    };
    let string = TypeDef::Text { max: 3 };
    // There and back.
    for (ty, value, plain) in [
        (ty(Bool), Value::Bool(true), Plain::Bool(true)),
        (ty(Sint), Value::Int(-128), Integer(-128)),
        (ty(Dword), Value::Uint(0xFFFF_FFFF), Integer(0xFFFF_FFFF)),
        (ty(Lint), Value::Int(i64::MIN), text("-9223372036854775808")),
        (
            ty(Ulint),
            Value::Uint(u64::MAX),
            text("18446744073709551615"),
        ),
        (ty(Lword), Value::Uint(5), text("5")),
        (ty(Real), Value::Real(0.1), Plain::Real(0.1)),
        (ty(Real), Value::Real(f32::MAX), Plain::Real(3.4028235e38)),
        (ty(Real), Value::Real(-0.0), Plain::Real(-0.0)),
        (ty(Lreal), Value::Lreal(1.0e300), Plain::Real(1.0e300)),
        (ty(Time), Value::Time(-5_000_000), text("T#-5ms")),
        (
            string.clone(),
            Value::Text(vec![b'a', 0xE9, 0]),
            text("aé\0"),
        ),
        (mode.clone(), Value::Enumeration(10), text("Auto")),
    ] {
        assert_eq!(value.to_plain(&ty), plain, "{ty:?}");
        assert_eq!(Value::from_plain(&ty, &plain), Some(value), "{ty:?}");
    }
    assert_eq!(Value::Real(f32::NAN).to_plain(&ty(Real)), Nothing);
    assert_eq!(Value::Lreal(f64::INFINITY).to_plain(&ty(Lreal)), Nothing);
    assert_eq!(Value::Enumeration(3).to_plain(&mode), Nothing);

    // Other ways to write them.
    for (ty, plain, value) in [
        (ty(Real), Integer(5), Value::Real(5.0)),
        (ty(Lreal), Integer(-5), Value::Lreal(-5.0)),
        (ty(Lint), Integer(7), Value::Int(7)),
        (ty(Ulint), Integer(u64::MAX.into()), Value::Uint(u64::MAX)),
        (ty(Time), text("TIME#0.5ms"), Value::Time(500_000)),
        (mode.clone(), text("auto"), Value::Enumeration(10)),
    ] {
        assert_eq!(Value::from_plain(&ty, &plain), Some(value), "{plain:?}");
    }

    for (ty, plain, wanted) in [
        (ty(Bool), Integer(1), "true or false"),
        (ty(Bool), text("true"), "true or false"),
        (ty(Usint), Integer(256), "a whole number from 0 to 255"),
        (ty(Usint), Integer(-1), "a whole number from 0 to 255"),
        (
            ty(Int),
            Integer(32_768),
            "a whole number from -32768 to 32767",
        ),
        (
            ty(Int),
            Plain::Real(1.0),
            "a whole number from -32768 to 32767",
        ),
        (ty(Int), text("1"), "a whole number from -32768 to 32767"),
        (
            ty(Ulint),
            text("18446744073709551616"),
            "a whole number from 0 to 18446744073709551615",
        ),
        (
            ty(Ulint),
            text("+1"),
            "a whole number from 0 to 18446744073709551615",
        ),
        (ty(Real), Plain::Real(1.0e39), "a finite number"),
        (ty(Real), Nothing, "a finite number"),
        (ty(Lreal), Plain::Real(f64::NAN), "a finite number"),
        (ty(Time), Integer(5), "a time such as \"T#1m30s\""),
        (ty(Time), text("5s"), "a time such as \"T#1m30s\""),
        (
            string.clone(),
            text("abcd"),
            "a text of at most 3 characters",
        ),
        (string.clone(), text("€"), "a text of at most 3 characters"),
        (mode.clone(), text("Test"), "one of Off, Auto"),
        (mode.clone(), Integer(10), "one of Off, Auto"),
    ] {
        assert_eq!(Value::from_plain(&ty, &plain), None, "{ty:?} {plain:?}");
        assert_eq!(ty.wanted(), wanted);
    }
}

#[test]
fn a_page_of_variables_is_the_same_part_of_the_whole_list() {
    let mut rng = Rng(2);
    let mut longest = 0;
    for _ in 0..300 {
        let seed = rng.next() >> 1;
        let (symbols, _) = random_symbols(&mut rng, seed);
        for prefix in ["", "main", "Main.x", "Main.y", "g", "g.a", "nothing"] {
            let all: Vec<_> = symbols.leaves(prefix).collect();
            assert_eq!(symbols.count(prefix), all.len(), "{prefix}");
            longest = longest.max(all.len());
            for skip in [
                0,
                1,
                2,
                all.len() / 2,
                all.len().max(1) - 1,
                all.len(),
                9_999,
            ] {
                let page: Vec<_> = symbols.leaves_from(prefix, skip).take(5).collect();
                let expected: Vec<_> = all.iter().skip(skip).take(5).cloned().collect();
                assert_eq!(page, expected, "{prefix} {skip}");
            }
        }
    }
    assert!(longest > 50, "{longest}");
}

#[test]
fn the_end_of_a_large_array_is_as_near_as_its_start() {
    let mut n = Names::new();
    let bool = n.elementary(Elementary::Bool);
    let row = n.array(&[(0, 9)], bool);
    let large = n.array(&[(1, 1_000_000)], row);
    n.var("a", large, NONE);
    let symbols = n.build();
    assert_eq!(symbols.count("Main"), 10_000_000);
    let mut last = symbols.leaves_from("", 9_999_998);
    assert_eq!(last.next().unwrap().0, "Main.a[1000000][8]");
    assert_eq!(last.next().unwrap().0, "Main.a[1000000][9]");
    assert_eq!(last.next(), None);
}

/// `Main.t` is a retained timer, and in `Main.m` only `Hours` of each element is retained.
fn retaining() -> (Symbols, u32) {
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    let ton = n.standard(Block::Ton);
    let motor = [("a", int, NONE), ("Hours", int, RETAIN), ("b", int, NONE)];
    let motor = n.structure("Motor", Kind::Block, &motor);
    let motors = n.array(&[(1, 2)], motor);
    n.global("g", int, RETAIN); // 192
    n.global("h", int, NONE); // 194
    n.var("t", ton, RETAIN); // 200
    n.var("m", motors, NONE); // 232
    n.var("x", int, RETAIN); // 244
    n.var("y", int, RETAIN); // 246
    let end = n.end;
    (n.build(), end)
}

#[test]
fn the_bytes_of_retained_variables() {
    let bytes = |at, len, clock| Retained { at, len, clock };
    let mut expected = vec![
        bytes(192, 2, false),
        // IN, PT, Q, ET and $IN in the order of the declaration. $TIME is a clock.
        bytes(200, 1, false),
        bytes(208, 8, false),
        bytes(201, 1, false),
        bytes(216, 8, false),
        bytes(202, 1, false),
        bytes(224, 8, true),
        bytes(234, 2, false),
        bytes(240, 2, false),
        bytes(244, 4, false),
    ];
    assert_eq!(retaining().0.retained(), expected);
    expected.clear();
    assert_eq!(Names::new().build().retained(), expected);
}

/// The same as the retained leaves, and never a byte twice, whatever the symbols look like.
#[test]
fn retained_bytes_are_those_of_the_retained_values() {
    let mut rng = Rng(3);
    for _ in 0..1_000 {
        let seed = rng.next() >> 1;
        let (symbols, end) = random_symbols(&mut rng, seed);
        let mut saved = vec![false; end as usize];
        for piece in symbols.retained() {
            for byte in piece.at..piece.at + piece.len {
                assert!(byte >= DATA_START);
                assert!(!std::mem::replace(&mut saved[byte as usize], true));
            }
        }
        for (path, leaf) in symbols.leaves("") {
            let plc_vm::Place::Byte(at) = leaf.place else {
                continue;
            };
            let bytes = at..at + symbols.size(leaf.ty);
            for byte in bytes {
                assert_eq!(saved[byte as usize], leaf.flags.retain, "{path}");
            }
        }
    }
}

#[test]
fn symbols_can_stand_alone_in_a_file() {
    let (symbols, end) = retaining();
    let bytes = symbols.encode();
    assert_eq!(Symbols::decode(&bytes).as_ref(), Some(&symbols));
    assert_eq!(symbols.check(end), Ok(()));
    for len in 0..bytes.len() {
        assert_eq!(Symbols::decode(&bytes[..len]), None);
    }
    assert_eq!(Symbols::decode(&[&bytes[..], &[0]].concat()), None);
}

#[test]
fn saved_bytes_go_into_a_new_machine_with_their_time() {
    let (symbols, end) = retaining();
    let mut b = Builder::new();
    b.var(&vec![9; (end - DATA_START) as usize]);
    b.op(Op::Ret);
    let mut machine = Machine::new(Arc::new(b.build()));
    let (mut there, _) = plan(&symbols, &symbols, Filter::Retained).unwrap();
    let saved = vec![5; end as usize];
    machine.restore(&saved, 1_234, &mut there);
    assert_eq!(machine.now_ns(), 1_234);
    let mut expected = vec![9; end as usize];
    expected[..DATA_START as usize].fill(0);
    for piece in symbols.retained() {
        expected[piece.at as usize..][..piece.len as usize].fill(5);
    }
    // The gaps in the timer come along.
    expected[200..232].fill(5);
    assert_eq!(machine.data(), expected);
    // Bytes that are missing change nothing.
    machine.restore(&[], 0, &mut there);
    assert_eq!(machine.data(), expected);
}

/// More ranges than an online change may have.
#[test]
fn a_start_has_no_limit_on_the_number_of_ranges() {
    let make = |swapped: bool| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let mut members = vec![("a", int, RETAIN), ("b", int, NONE)];
        if swapped {
            members.swap(0, 1);
        }
        let s = n.structure("S", Kind::Block, &members);
        let array = n.array(&[(1, 20_000)], s);
        n.var("x", array, NONE);
        n.build()
    };
    let (there, report) = plan(&make(false), &make(true), Filter::Retained).unwrap();
    assert_eq!((there.ranges.len(), report.kept), (20_000, 20_000));
}
