//! Online changes, chapter 14 of `docs/language.md`, on symbols that are made by hand or at
//! random.

use std::sync::Arc;

use allocation_counter::measure;
use plc_vm::memory::{DATA_START, OUTPUTS_START};
use plc_vm::plan::{MAX_COPY_RANGES, MAX_REPORT};
use plc_vm::{
    plan, verify, Block, ChangeReport, CopyPlan, Elementary, Filter, Flags, IoBytes, Kind, Machine,
    MemType, Op, Place, PlanTooLarge, Program, Retyped, Symbols, TypeDef, TypeId, Value,
};

use crate::builder::{load, store, Builder};
use crate::names::{Names, NONE, RETAIN};
use crate::Rng;

/// A program with its symbols that is running.
struct Running {
    symbols: Symbols,
    machine: Machine,
}

/// Every byte of the variables is `start`. The program does nothing.
fn running(names: Names, start: u8) -> Running {
    let mut b = Builder::new();
    b.var(&vec![start; (names.end - DATA_START) as usize]);
    b.op(Op::Ret);
    with_program(names, b.build())
}

fn with_program(names: Names, program: Program) -> Running {
    verify(&program).unwrap();
    let symbols = names.build();
    symbols.check(program.data_end).unwrap();
    Running {
        symbols,
        machine: Machine::new(Arc::new(program)),
    }
}

impl Running {
    fn set(&mut self, path: &str, value: Value) {
        let leaf = self.symbols.find(path).expect(path);
        let bytes = value.to_bytes(self.symbols.get(leaf.ty).unwrap()).unwrap();
        let Place::Byte(at) = leaf.place else {
            panic!("{path} is a bit")
        };
        assert!(self.machine.write(at, &bytes), "{path}");
    }

    fn get(&self, path: &str) -> Value {
        let leaf = self.symbols.find(path).expect(path);
        self.symbols.read(&leaf, self.machine.data()).unwrap()
    }

    /// What the scan does at an online change.
    fn change_to(&mut self, new: Running) -> ChangeReport {
        let (mut plan, report) = plan(&self.symbols, &new.symbols, Filter::All).unwrap();
        let old = std::mem::replace(self, new);
        let work = measure(|| self.machine.take_over(&old.machine, &mut plan));
        assert_eq!(work.count_total, 0, "the scan must not allocate");
        report
    }
}

fn list(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// `Main.x` with this type.
fn one(make: &dyn Fn(&mut Names) -> TypeId) -> Names {
    let mut names = Names::new();
    let ty = make(&mut names);
    names.var("x", ty, NONE);
    names
}

type Make = Box<dyn Fn(&mut Names) -> TypeId>;

/// Whether `Main.x` keeps its bytes when its type goes from the one to the other.
fn is_kept(old: &Make, new: &Make) -> bool {
    let (old, new) = (one(old), one(new));
    let (from, to) = (old.build(), new.build());
    let (plan, report) = plan(&from, &to, Filter::All).unwrap();
    if plan.ranges.is_empty() {
        assert_eq!((report.kept, report.retyped.len()), (0, 1));
        assert_eq!(report.retyped[0].path, "Main.x");
        return false;
    }
    assert_eq!(report.retyped, []);
    true
}

// R-14.1.1
#[test]
fn a_variable_is_the_same_with_the_same_path_and_type() {
    // Every elementary type against every other one.
    let elementary = |ty: Elementary| -> Make { Box::new(move |n| n.elementary(ty)) };
    for &old in Elementary::ALL {
        for &new in Elementary::ALL {
            let kept = is_kept(&elementary(old), &elementary(new));
            assert_eq!(kept, old == new, "{old:?} {new:?}");
        }
    }

    let text = |max| -> Make { Box::new(move |n| n.text(max)) };
    assert!(is_kept(&text(20), &text(20)));
    assert!(!is_kept(&text(20), &text(40)));
    assert!(!is_kept(&text(20), &text(19)));

    // Structures and blocks go by the name of the type, in any case.
    let structure = |name: &'static str, kind| -> Make {
        Box::new(move |n| {
            let int = n.elementary(Elementary::Int);
            n.structure(name, kind, &[("a", int, NONE)])
        })
    };
    let (is_struct, is_block) = (Kind::Structure, Kind::Block);
    assert!(is_kept(
        &structure("S", is_struct),
        &structure("s", is_struct)
    ));
    assert!(!is_kept(
        &structure("S", is_struct),
        &structure("T", is_struct)
    ));
    assert!(!is_kept(
        &structure("S", is_struct),
        &structure("S", is_block)
    ));
    assert!(!is_kept(
        &structure("S", is_struct),
        &elementary(Elementary::Int)
    ));

    let array = |bounds: &'static [(i32, i32)], ty| -> Make {
        Box::new(move |n| {
            let element = n.elementary(ty);
            n.array(bounds, element)
        })
    };
    let int = Elementary::Int;
    assert!(is_kept(&array(&[(1, 4)], int), &array(&[(2, 9)], int)));
    assert!(!is_kept(
        &array(&[(1, 4)], int),
        &array(&[(1, 2), (1, 2)], int)
    ));
    assert!(!is_kept(
        &array(&[(1, 4)], int),
        &array(&[(1, 4)], Elementary::Uint)
    ));
    assert!(!is_kept(&array(&[(1, 1)], int), &elementary(int)));

    // Every old value of an enumeration must still be there, with its number.
    let mode = |name: &'static str, values: &'static [(&'static str, i16)]| -> Make {
        Box::new(move |n| n.enumeration(name, values))
    };
    let old = mode("Mode", &[("Off", 0), ("Auto", 10)]);
    for (new, expected) in [
        (mode("Mode", &[("Off", 0), ("Auto", 10)]), true),
        (
            mode("MODE", &[("AUTO", 10), ("Test", 11), ("off", 0)]),
            true,
        ),
        (mode("Mode", &[("Off", 0)]), false),
        (mode("Mode", &[("Off", 0), ("Auto", 11)]), false),
        (mode("Mode", &[("Off", 10), ("Auto", 0)]), false),
        (mode("Mode", &[("Off", 0), ("Run", 10)]), false),
        (mode("State", &[("Off", 0), ("Auto", 10)]), false),
    ] {
        assert_eq!(is_kept(&old, &new), expected);
    }

    // On every level: the member is the same, but not what is around it.
    let nested = |outer: &'static str, inner: &'static str| -> Make {
        Box::new(move |n| {
            let int = n.elementary(Elementary::Int);
            let inner = n.structure(inner, Kind::Structure, &[("b", int, NONE)]);
            let inner = n.array(&[(1, 2)], inner);
            n.structure(outer, Kind::Structure, &[("a", inner, NONE)])
        })
    };
    assert!(is_kept(&nested("S", "T"), &nested("S", "T")));
    assert!(!is_kept(&nested("S", "T"), &nested("X", "T")));
    let (old, new) = (
        one(&nested("S", "T")).build(),
        one(&nested("S", "X")).build(),
    );
    let (plan_, report) = plan(&old, &new, Filter::All).unwrap();
    assert_eq!((plan_, report.kept), (CopyPlan::default(), 0));
    assert_eq!(report.retyped[0].path, "Main.x.a");
}

// R-14.1.2
#[test]
fn the_order_the_section_and_retain_do_not_matter() {
    let make = |other: bool| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let time = n.elementary(Elementary::Time);
        if other {
            n.var("c", time, NONE);
            n.var("b", int, Flags::NONE);
            n.var("a", int, RETAIN);
            // From the PROGRAM to VAR_GLOBAL.
            n.global("d", int, NONE);
        } else {
            n.var("a", int, NONE);
            n.var("b", int, RETAIN);
            n.var("c", time, NONE);
            n.var("d", int, NONE);
        }
        running(n, 0)
    };
    let mut plc = make(false);
    plc.set("Main.a", Value::Int(1));
    plc.set("Main.b", Value::Int(2));
    plc.set("Main.c", Value::Time(3));
    plc.set("Main.d", Value::Int(4));
    let report = plc.change_to(make(true));
    assert_eq!(plc.get("Main.a"), Value::Int(1));
    assert_eq!(plc.get("Main.b"), Value::Int(2));
    assert_eq!(plc.get("Main.c"), Value::Time(3));
    assert_eq!(plc.get("d"), Value::Int(0));
    assert_eq!((report.kept, report.new), (3, list(&["d"])));
    assert_eq!(report.lost, list(&["Main.d"]));
}

// R-14.1.3
#[test]
fn a_variable_with_an_address_shows_its_address() {
    let make = |byte: u32, was_address: bool| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let bool = n.elementary(Elementary::Bool);
        n.at("Raw", int, Place::Byte(byte));
        n.at("Lamp", bool, Place::Bit(OUTPUTS_START, 3));
        if was_address {
            n.at("a", int, Place::Byte(64));
            n.var("b", int, NONE);
        } else {
            n.var("a", int, NONE);
            n.at("b", int, Place::Byte(64));
        }
        running(n, 7)
    };
    let mut plc = make(64, true);
    let mut io = IoBytes::default();
    io.inputs[64] = 1;
    io.inputs[66] = 2;
    io.outputs[0] = 0xFF;
    plc.machine.scan(0, &mut io).unwrap();
    assert_eq!(plc.get("Main.Raw"), Value::Int(1));
    plc.set("Main.b", Value::Int(9));

    let report = plc.change_to(make(66, false));
    plc.machine.scan(0, &mut io).unwrap();
    assert_eq!(plc.get("Main.Raw"), Value::Int(2));
    assert_eq!(plc.get("Main.Lamp"), Value::Bool(true));
    // An address had no value to keep, and has no room for one.
    assert_eq!(plc.get("Main.a"), Value::Int(0x0707));
    assert_eq!(plc.get("Main.b"), Value::Int(1));
    let expected = ChangeReport {
        new: list(&["Main.a"]),
        lost: list(&["Main.b"]),
        ..ChangeReport::default()
    };
    assert_eq!(report, expected);
}

/// The table at the end of the chapter.
// R-14.2.1, R-14.2.2
#[test]
fn values_stay_unless_the_variable_is_new_or_another_one() {
    let make = |changed: bool| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let dint = n.elementary(Elementary::Dint);
        let short = n.text(20);
        let long = n.text(40);
        if changed {
            n.var("added", int, NONE);
        }
        n.var("n", int, NONE);
        n.var("m", if changed { dint } else { int }, NONE);
        n.var("s", if changed { long } else { short }, NONE);
        n.var(if changed { "after" } else { "before" }, int, NONE);
        // The start value of each byte is 1 before, and 0 after.
        running(n, u8::from(!changed))
    };
    let mut plc = make(false);
    plc.set("Main.n", Value::Int(7));
    plc.set("Main.m", Value::Int(7));
    plc.set("Main.s", Value::Text(b"abc".to_vec()));
    let report = plc.change_to(make(true));
    assert_eq!(plc.get("Main.n"), Value::Int(7));
    assert_eq!(plc.get("Main.m"), Value::Int(0));
    assert_eq!(plc.get("Main.s"), Value::Text(vec![]));
    assert_eq!(plc.get("Main.added"), Value::Int(0));
    assert_eq!(plc.get("Main.after"), Value::Int(0));
    let retyped = |path: &str, old: &str, new: &str| Retyped {
        path: path.to_string(),
        old: old.to_string(),
        new: new.to_string(),
    };
    let expected = ChangeReport {
        kept: 1,
        new: list(&["Main.added", "Main.after"]),
        lost: list(&["Main.before"]),
        retyped: vec![
            retyped("Main.m", "INT", "DINT"),
            retyped("Main.s", "STRING[20]", "STRING[40]"),
        ],
        cleared: Vec::new(),
        left_out: 0,
    };
    assert_eq!(report, expected);
}

// R-14.2.3
#[test]
fn new_members_and_elements_get_their_start_value() {
    let make = |changed: bool| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let bool = n.elementary(Elementary::Bool);
        let mut members = vec![
            ("Speed", int, NONE),
            ("Old", bool, NONE),
            ("Load", int, NONE),
        ];
        if changed {
            members = vec![
                ("Load", int, NONE),
                ("New", bool, NONE),
                ("Speed", int, NONE),
            ];
        }
        let motor = n.structure("Motor", Kind::Block, &members);
        let bounds = if changed { (0, 7) } else { (1, 5) };
        let motors = n.array(&[bounds], motor);
        let numbers = n.array(&[bounds], int);
        let grid = n.array(&[if changed { (2, 3) } else { (1, 2) }, bounds], int);
        n.var("m", motors, NONE);
        n.var("a", numbers, NONE);
        n.var("g", grid, NONE);
        running(n, if changed { 0 } else { 0x7F })
    };
    let mut plc = make(false);
    let paths: Vec<_> = plc.symbols.leaves("").map(|(path, _)| path).collect();
    for (path, number) in paths.iter().zip(1..) {
        if plc.get(path) != Value::Bool(true) {
            plc.set(path, Value::Int(number));
        }
    }
    let before: Vec<_> = paths.iter().map(|path| (path, plc.get(path))).collect();
    let report = plc.change_to(make(true));
    let mut kept = 0;
    for (path, _) in plc.symbols.leaves("") {
        let old = before.iter().find(|(old, _)| **old == path);
        let start = match plc.get(&path) {
            Value::Bool(_) => Value::Bool(false),
            _ => Value::Int(0),
        };
        kept += usize::from(old.is_some());
        let expected = old.map_or(start, |(_, value)| value.clone());
        assert_eq!(plc.get(&path), expected, "{path}");
    }
    assert_eq!((kept, report.kept), (5 * 2 + 5 + 5, kept));
    let new = [
        "Main.m[0]",
        "Main.m[6..7]",
        "Main.m[1..5].New",
        "Main.a[0]",
        "Main.a[6..7]",
        "Main.g[3,0..7]",
        "Main.g[2,0]",
        "Main.g[2,6..7]",
    ];
    assert_eq!(report.new, list(&new));
    assert_eq!(report.lost, list(&["Main.m[1..5].Old", "Main.g[1,1..5]"]));
    assert_eq!(report.retyped, []);
}

/// The block `Station` with a timer of each kind, an edge and a counter, all with `In` as their
/// input, and the text of its variables.
fn station(n: &mut Names, extra: bool) -> TypeId {
    let blocks = [Block::Ton, Block::Tof, Block::Tp, Block::RTrig, Block::Ctu];
    let types = blocks.map(|block| n.standard(block));
    let bool = n.elementary(Elementary::Bool);
    let mut members = vec![("In", bool, NONE)];
    if extra {
        members.insert(0, ("Extra", types[0], NONE));
    }
    let names = ["Ton", "Tof", "Tp", "Edge", "Count"];
    members.extend(names.iter().zip(types).map(|(name, ty)| (*name, ty, NONE)));
    n.structure("Station", Kind::Block, &members)
}

/// A program that runs the blocks of one station in each scan.
fn station_plc(extra: bool) -> Running {
    let mut n = Names::new();
    let ty = station(&mut n, extra);
    if extra {
        let int = n.elementary(Elementary::Int);
        n.var("above", int, NONE);
    }
    n.var("s", ty, NONE);
    let mut b = Builder::new();
    b.var(&vec![0; (n.end - DATA_START) as usize]);
    let symbols = n.clone().build();
    let at = |path: &str| match symbols.find(path).expect(path).place {
        Place::Byte(at) => at,
        Place::Bit(..) => unreachable!(),
    };
    let preset = b.number(35_000_000);
    for (name, block, input) in [
        ("Ton", Block::Ton, "IN"),
        ("Tof", Block::Tof, "IN"),
        ("Tp", Block::Tp, "IN"),
        ("Edge", Block::RTrig, "CLK"),
        ("Count", Block::Ctu, "CU"),
    ] {
        b.op(load(MemType::Bool, at("Main.s.In")));
        b.op(store(MemType::Bool, at(&format!("Main.s.{name}.{input}"))));
        if input == "IN" {
            b.op(Op::PushI64 { number: preset });
            b.op(store(MemType::I64, at(&format!("Main.s.{name}.PT"))));
        }
        let at = at(&format!("Main.s.{name}"));
        b.op(Op::Addr { at }).op(Op::RunBlock { block });
    }
    b.op(Op::Ret);
    with_program(n, b.build())
}

/// The same inputs into a PLC that changes its program, at every possible scan, and into one that
/// doesn't.
// R-14.2.4
#[test]
fn timers_edges_and_counters_do_not_notice_the_change() {
    let mut rng = Rng(9);
    let inputs: Vec<bool> = (0..30).map(|_| rng.one_in(3)).collect();
    let results = |change_at: usize| {
        let mut plc = station_plc(false);
        let mut results = Vec::new();
        for (scan, on) in inputs.iter().enumerate() {
            if scan == change_at {
                let report = plc.change_to(station_plc(true));
                assert_eq!(report.new, list(&["Main.above", "Main.s.Extra"]));
                assert_eq!((report.lost.len(), report.retyped.len()), (0, 0));
            }
            plc.set("Main.s.In", Value::Bool(*on));
            let mut io = IoBytes::default();
            plc.machine.scan(10_000_000, &mut io).unwrap();
            let leaves = plc.symbols.leaves("Main.s");
            let values = leaves.filter(|(path, _)| !path.starts_with("Main.s.Extra"));
            let values: Vec<_> = values.map(|(path, _)| (plc.get(&path), path)).collect();
            results.push(values);
        }
        results
    };
    let without = results(usize::MAX);
    let is_on = |path: &str| {
        let on = (Value::Bool(true), path.to_string());
        without.iter().filter(|values| values.contains(&on)).count()
    };
    for path in ["Main.s.Tof.Q", "Main.s.Tp.Q", "Main.s.Edge.Q"] {
        assert!(is_on(path) > 3, "{path} must do something");
    }
    // Also before the first scan, when the program time doesn't move yet.
    for change_at in 0..inputs.len() {
        assert_eq!(results(change_at), without, "a change at scan {change_at}");
    }
}

/// `Main.x := 'the constant'` is all that the program does.
// R-14.2.5
#[test]
fn constants_are_those_of_the_new_program() {
    let make = |constant: i32| {
        let mut n = Names::new();
        let dint = n.elementary(Elementary::Dint);
        let x = n.var("x", dint, NONE);
        let mut b = Builder::new();
        b.var(&[0; 4]);
        let data_end = n.end;
        let constant = b.var(&constant.to_le_bytes());
        b.op(load(MemType::I32, constant))
            .op(store(MemType::I32, x))
            .op(Op::Ret);
        let program = Program {
            data_end,
            ..b.build()
        };
        with_program(n, program)
    };
    let mut plc = make(5);
    plc.machine.scan(0, &mut IoBytes::default()).unwrap();
    assert_eq!(plc.get("Main.x"), Value::Int(5));
    let report = plc.change_to(make(6));
    assert_eq!((report.kept, plc.get("Main.x")), (1, Value::Int(5)));
    plc.machine.scan(0, &mut IoBytes::default()).unwrap();
    assert_eq!(plc.get("Main.x"), Value::Int(6));
}

/// The part of R-14.2.6 that is in the VM. Which bits a program writes is up to the compiler.
#[test]
fn outputs_that_the_new_program_does_not_write_go_off() {
    let make = |written: [u8; 2]| {
        let mut b = Builder::new();
        b.op(Op::Ret);
        let mut program = b.build();
        program.written = [0; 80];
        program.written[..2].copy_from_slice(&written);
        program.tasks[0].written = program.written;
        with_program(Names::new(), program)
    };
    let mut plc = make([0xFF, 0xFF]);
    let mut io = IoBytes::default();
    io.outputs[..2].copy_from_slice(&[0xA5, 0xFF]);
    plc.machine.scan(0, &mut io).unwrap();
    assert_eq!(io.outputs[..2], [0xA5, 0xFF]);
    plc.change_to(make([0xFF, 0x0F]));
    for _ in 0..2 {
        plc.machine.scan(0, &mut io).unwrap();
        assert_eq!(io.outputs[..2], [0xA5, 0x0F]);
    }
}

/// With [`Filter::Retained`], as after a start.
#[test]
fn only_what_is_retained_in_both_programs_is_used_after_a_start() {
    let make = |new: bool| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let ton = n.standard(Block::Ton);
        let hours = if new {
            ("Hours", int, RETAIN)
        } else {
            ("Hours", int, NONE)
        };
        // The old instance is retained as a whole, the new one only in part.
        let members = [("a", int, NONE), hours, ("t", ton, NONE)];
        let motor = n.structure("Motor", Kind::Block, &members);
        let motors = n.array(&[(1, 2)], motor);
        let flags = |is_retained: bool| if is_retained { RETAIN } else { NONE };
        n.var("both", int, RETAIN);
        n.var("none", int, NONE);
        n.var("before", int, flags(!new));
        n.var("after", int, flags(new));
        n.var("m", motors, flags(!new));
        n.var(if new { "added" } else { "gone" }, ton, RETAIN);
        n.var(if new { "silent2" } else { "silent1" }, ton, NONE);
        n.build()
    };
    let (old, new) = (make(false), make(true));
    let (plan, report) = plan(&old, &new, Filter::Retained).unwrap();
    let expected = ChangeReport {
        kept: 3,
        new: list(&["Main.after", "Main.added"]),
        lost: list(&[
            "Main.before",
            "Main.m[1..2].a",
            "Main.m[1..2].t",
            "Main.gone",
        ]),
        ..ChangeReport::default()
    };
    assert_eq!(report, expected);
    let bytes: Vec<_> = plan.ranges.iter().map(|range| range.len).collect();
    assert_eq!(bytes, [2, 2, 2]);
}

/// A timer with other hidden members than today, as from another version of the PLC.
#[test]
fn hidden_state_is_kept_completely_or_not_at_all() {
    let timer = |hidden: &[&'static str]| {
        let mut n = Names::new();
        let time = n.elementary(Elementary::Time);
        let mut members = vec![("ET", time, Flags::OUTPUT)];
        members.extend(hidden.iter().map(|name| (*name, time, Flags::CLOCK)));
        let ton = n.structure("TON", Kind::Block, &members);
        n.var("t", ton, NONE);
        n.build()
    };
    let change = |old: &[&'static str], new: &[&'static str]| {
        let (plan, report) = plan(&timer(old), &timer(new), Filter::All).unwrap();
        (plan.ranges.len(), report.kept, report.retyped.len())
    };
    assert_eq!(change(&["$TIME"], &["$TIME"]), (1, 1, 0));
    assert_eq!(change(&["$A", "$B"], &["$B", "$A"]), (3, 1, 0));
    assert_eq!(change(&["$TIME"], &["$START"]), (0, 0, 1));
    assert_eq!(change(&["$TIME"], &[]), (0, 0, 1));
    assert_eq!(change(&[], &["$TIME"]), (0, 0, 1));
}

/// The same members in the same order and size, at other places: as from another version of the
/// compiler, in a file with retained variables.
#[test]
fn another_layout_of_the_same_type_is_copied_by_member() {
    let make = |places: [u32; 2]| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let s = n.structure("S", Kind::Structure, &[("a", int, NONE), ("b", int, NONE)]);
        n.var("x", s, RETAIN);
        let end = n.end;
        let mut symbols = n.build();
        if let TypeDef::Structure { members, .. } = &mut symbols.types[s.0 as usize] {
            for (member, at) in members.iter_mut().zip(places) {
                member.place = Place::Byte(at);
            }
        }
        assert_eq!(symbols.check(end), Ok(()));
        symbols
    };
    for only in [Filter::All, Filter::Retained] {
        let (plan, report) = plan(&make([0, 2]), &make([2, 0]), only).unwrap();
        let ranges: Vec<_> = plan.ranges.iter().map(|r| (r.from, r.to, r.len)).collect();
        assert_eq!(ranges, [(192, 194, 2), (194, 192, 2)]);
        assert_eq!(report.kept, 2);
    }
}

#[test]
fn an_unchanged_array_or_structure_is_one_range() {
    let mut n = Names::new();
    let ton = n.standard(Block::Ton);
    let bool = n.elementary(Elementary::Bool);
    let station = n.structure("S", Kind::Structure, &[("t", ton, NONE), ("b", bool, NONE)]);
    let all = n.array(&[(1, 100), (1, 100)], station);
    n.var("a", all, NONE);
    let symbols = n.build();
    let (plan, report) = plan(&symbols, &symbols, Filter::All).unwrap();
    assert_eq!(plan.ranges.len(), 1);
    assert_eq!(plan.ranges[0].len, 400_000);
    assert_eq!(report.kept, 10_000 * 5);
}

#[test]
fn a_plan_that_is_too_large_is_refused_while_it_is_made() {
    let make = |changed: bool, count: i32| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let mut members = vec![("a", int, NONE), ("b", int, NONE)];
        if changed {
            members.swap(0, 1);
        }
        let s = n.structure("S", Kind::Structure, &members);
        let array = n.array(&[(1, count)], s);
        n.var("x", array, NONE);
        n.build()
    };
    // Two ranges for each element.
    let half = MAX_COPY_RANGES as i32 / 2;
    let (plan_, _) = plan(&make(false, half), &make(true, half), Filter::All).unwrap();
    assert_eq!(plan_.ranges.len(), MAX_COPY_RANGES);
    for count in [half + 1, 4_000_000] {
        let (old, new) = (make(false, count), make(true, count));
        let work = measure(|| assert_eq!(plan(&old, &new, Filter::All), Err(PlanTooLarge)));
        assert!(work.bytes_max < 1 << 20, "{}", work.bytes_max);
    }
}

#[test]
fn a_report_has_a_limit() {
    let make = |letter: &str, count: usize| {
        let mut n = Names::new();
        let bool = n.elementary(Elementary::Bool);
        for number in 0..count {
            n.global(&format!("{letter}{number}"), bool, NONE);
        }
        n.build()
    };
    let (old, new) = (make("a", 3), make("b", MAX_REPORT + 5));
    let (_, report) = plan(&old, &new, Filter::All).unwrap();
    assert_eq!((report.new.len(), report.lost.len()), (MAX_REPORT, 3));
    assert_eq!(report.left_out, 5);
}

// Random tables of symbols.

/// Names and types are few, so that two tables have a lot in common.
fn random_type(rng: &mut Rng, n: &mut Names, depth: usize, version: usize) -> TypeId {
    let leaf = |rng: &mut Rng| *rng.pick(&[Elementary::Bool, Elementary::Int, Elementary::Time]);
    match rng.below(if depth == 0 { 5 } else { 9 }) {
        0 | 1 => {
            let ty = leaf(rng);
            n.elementary(ty)
        }
        2 => n.text(*rng.pick(&[3, 4])),
        3 => match rng.below(3) {
            0 => n.enumeration("Mode", &[("Off", 0), ("On", 1)]),
            1 => n.enumeration("Mode", &[("ON", 1), ("Test", 2), ("Off", 0)]),
            _ => n.enumeration("State", &[("Off", 0), ("On", 1)]),
        },
        4 => n.standard(*rng.pick(&[Block::Ton, Block::Ctu, Block::RTrig])),
        5 | 6 => {
            let element = random_type(rng, n, depth - 1, version);
            let mut bounds = |_| {
                let low = rng.below(3) as i32 - 1;
                (low, low + rng.below(4) as i32)
            };
            let bounds: Vec<_> = (0..1 + version % 2).map(&mut bounds).collect();
            n.array(&bounds, element)
        }
        _ => {
            let members = random_members(rng, n, depth - 1, version);
            let members: Vec<_> = members.iter().map(|(n, ty, f)| (*n, *ty, *f)).collect();
            let name = *rng.pick(&["S", "s", "T"]);
            let kind = *rng.pick(&[Kind::Structure, Kind::Structure, Kind::Block]);
            n.structure(name, kind, &members)
        }
    }
}

type Members = Vec<(&'static str, TypeId, Flags)>;

fn random_members(rng: &mut Rng, n: &mut Names, depth: usize, version: usize) -> Members {
    let mut names = vec!["a", "b", "c", "D", "e"];
    if rng.one_in(2) {
        names = vec!["A", "b", "c", "d", "f"];
    }
    let count = 1 + rng.below(names.len());
    (0..count)
        .map(|_| {
            let name = names.swap_remove(rng.below(names.len()));
            let ty = random_type(rng, n, depth, version);
            (name, ty, if rng.one_in(3) { RETAIN } else { NONE })
        })
        .collect()
}

/// `seed` decides everything that two tables have in common.
pub fn random_symbols(rng: &mut Rng, seed: u64) -> (Symbols, u32) {
    let mut n = Names::new();
    for (number, name) in ["g", "h", "x", "y", "z"].into_iter().enumerate() {
        // Mostly the same type as in the other table, and then perhaps with other flags.
        let mut same = Rng(seed + number as u64);
        let version = same.below(2);
        let ty = if rng.one_in(3) {
            random_type(rng, &mut n, 3, version)
        } else {
            random_type(&mut same, &mut n, 3, version)
        };
        let flags = if rng.one_in(3) { RETAIN } else { NONE };
        match rng.below(8) {
            0 => {}
            1 => {
                let int = n.elementary(Elementary::Int);
                n.at(name, int, Place::Byte(64));
            }
            _ if number < 2 => {
                n.global(name, ty, flags);
            }
            _ => {
                n.var(name, ty, flags);
            }
        }
    }
    let end = n.end;
    (n.build(), end)
}

/// Every path that leads to `path`, from the root to the variable itself.
fn levels(path: &str) -> impl Iterator<Item = &str> {
    let ends = path.char_indices().filter(|(_, c)| matches!(c, '.' | '['));
    ends.map(|(at, _)| at)
        .chain([path.len()])
        .map(|end| &path[..end])
}

/// R-14.1.1 for one level, written again without a look at the planner.
fn same_level(old: &TypeDef, new: &TypeDef) -> bool {
    match (old, new) {
        (
            TypeDef::Structure { name, kind, .. },
            TypeDef::Structure {
                name: n, kind: k, ..
            },
        ) => name.to_lowercase() == n.to_lowercase() && kind == k,
        (TypeDef::Array { bounds, .. }, TypeDef::Array { bounds: b, .. }) => {
            bounds.len() == b.len()
        }
        (TypeDef::Enumeration { name, values }, TypeDef::Enumeration { name: n, values: v }) => {
            let lower = |values: &[(String, i16)]| -> Vec<_> {
                values.iter().map(|(n, v)| (n.to_lowercase(), *v)).collect()
            };
            let new = lower(v);
            name == n && lower(values).iter().all(|value| new.contains(value))
        }
        (old, new) => old == new,
    }
}

/// The address in the old memory of the variable that `path` of the new program continues.
fn expected(old: &Symbols, new: &Symbols, path: &str, only: Filter) -> Option<u32> {
    for level in levels(path) {
        let [a, b] = [(old, old.find(level)?), (new, new.find(level)?)];
        let [a, b] = [a, b].map(|(symbols, leaf)| symbols.get(leaf.ty).unwrap());
        if !same_level(a, b) {
            return None;
        }
    }
    let (from, to) = (old.find(path)?, new.find(path)?);
    let retained = from.flags.retain && to.flags.retain;
    match (from.place, to.place) {
        (Place::Byte(at), Place::Byte(to)) if at >= DATA_START && to >= DATA_START => {
            (only == Filter::All || retained).then_some(at)
        }
        _ => None,
    }
}

/// Whether a name of the report, such as `Main.a[1..2,3].b`, stands for this variable or for
/// something around it.
fn covers(name: &str, path: &str) -> bool {
    let split = |text: &str| -> Vec<String> {
        let text = text.replace('[', ".[").replace(']', "").to_lowercase();
        // The two points of a range aren't the end of a name.
        let text = text.replace("..", "~");
        text.split('.').map(str::to_string).collect()
    };
    let (name, path) = (split(name), split(path));
    name.len() <= path.len()
        && name.iter().zip(&path).all(|(name, part)| {
            let (Some(name), Some(part)) = (name.strip_prefix('['), part.strip_prefix('[')) else {
                return name == part;
            };
            name.split(',').zip(part.split(',')).all(|(range, index)| {
                let (low, high) = range.split_once('~').unwrap_or((range, range));
                let [low, high, index] = [low, high, index].map(|t| t.parse::<i32>().unwrap());
                (low..=high).contains(&index)
            })
        })
}

#[test]
fn random_changes_keep_exactly_what_the_rules_say() {
    let mut rng = Rng(11);
    let (mut kept, mut started, mut retyped) = (0, 0, 0);
    for round in 0..6_000 {
        let seed = rng.next() >> 1;
        let (old, old_end) = random_symbols(&mut rng, seed);
        let (new, new_end) = random_symbols(&mut rng, seed);
        assert_eq!((old.check(old_end), new.check(new_end)), (Ok(()), Ok(())));
        let only = *rng.pick(&[Filter::All, Filter::Retained]);
        let (plan, report) = plan(&old, &new, only).unwrap();

        // Where each byte of the new memory comes from. Nothing is written twice, and nothing
        // outside the variables.
        let mut from = vec![None; new_end as usize];
        for range in &plan.ranges {
            assert!(range.from >= DATA_START && range.from + range.len <= old_end);
            assert!(range.to >= DATA_START && range.to + range.len <= new_end);
            for byte in 0..range.len {
                let source = &mut from[(range.to + byte) as usize];
                assert_eq!(source.replace(range.from + byte), None);
            }
        }

        let mut count = 0;
        for (path, leaf) in new.leaves("") {
            let Place::Byte(at) = leaf.place else {
                continue;
            };
            let source = expected(&old, &new, &path, only);
            for byte in 0..new.size(leaf.ty) {
                let found = from[(at + byte) as usize];
                assert_eq!(found, source.map(|at| at + byte), "{round} {path} {only:?}");
            }
            // It is kept, or it is in the report once when it matters.
            let times = report.new.iter().filter(|name| covers(name, &path)).count()
                + report
                    .retyped
                    .iter()
                    .filter(|r| covers(&r.path, &path))
                    .count();
            let matters = at >= DATA_START && (only == Filter::All || leaf.flags.retain);
            if source.is_some() {
                count += 1;
                assert_eq!(times, 0, "{round} {path}\n{report:?}");
            } else if matters {
                started += 1;
                assert_eq!(times, 1, "{round} {path}\n{report:?}");
            }
        }
        assert_eq!(report.kept, count, "{round}");
        kept += count;
        retyped += report.retyped.len();

        // The other way round: every old value is kept, or lost and in the report.
        for (path, leaf) in old.leaves("") {
            let is_kept = expected(&old, &new, &path, only).is_some();
            let matters = matches!(leaf.place, Place::Byte(at) if at >= DATA_START)
                && (only == Filter::All || leaf.flags.retain);
            let times = report
                .lost
                .iter()
                .filter(|name| covers(name, &path))
                .count()
                + report
                    .retyped
                    .iter()
                    .filter(|r| covers(&r.path, &path))
                    .count();
            if matters {
                assert_eq!(times, usize::from(!is_kept), "{round} {path}\n{report:?}");
            }
        }

        // The hidden state of a block goes with the rest of it.
        for (path, _) in new.leaves("").filter(|(path, _)| path.ends_with(".ET")) {
            let timer = path.strip_suffix(".ET").unwrap();
            if let Some(source) = expected(&old, &new, &path, only) {
                let Place::Byte(at) = new.find(timer).unwrap().place else {
                    unreachable!()
                };
                let start = source - Block::Ton.offset("ET").unwrap();
                for byte in 0..Block::Ton.size() {
                    let found = from[(at + byte) as usize];
                    assert!(found.is_none_or(|found| found == start + byte), "{timer}");
                }
                let time = Block::Ton.offset("$TIME").unwrap();
                assert_eq!(from[(at + time) as usize], Some(start + time), "{timer}");
            }
        }
    }
    println!("{kept} kept, {started} with a start value, {retyped} retyped");
    assert!(kept > 50_000 && started > 50_000 && retyped > 1_000);
}
