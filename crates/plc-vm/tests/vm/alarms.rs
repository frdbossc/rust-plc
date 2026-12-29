//! The list of the alarms of a program, and the check of what a file says about them.

use std::sync::Arc;

use plc_vm::memory::MAX_ALARMS;
use plc_vm::{
    AlarmClass, AlarmText, Alarms, Block, Elementary, Flags, Kind, Place, Symbols, TypeDef, TypeId,
};

use crate::names::{Names, NONE};

/// Offsets of `Active` and `Waiting` in an instance.
const ACTIVE: u32 = 1;
const WAITING: u32 = 4;

pub fn text(owner: Option<TypeId>, member: u32, class: AlarmClass, text: &str) -> AlarmText {
    AlarmText {
        owner,
        member,
        class,
        text: Arc::from(text),
    }
}

/// A global alarm, one in the PROGRAM, and one in a block that is in an array in an array.
fn example() -> (Symbols, Alarms, [u32; 3]) {
    let mut n = Names::new();
    let bool = n.elementary(Elementary::Bool);
    let alarm = n.standard(Block::Alarm);
    let valve = n.structure(
        "Valve",
        Kind::Block,
        &[("Open", bool, Flags::INPUT), ("Timeout", alarm, NONE)],
    );
    let row = n.array(&[(1, 2)], valve);
    let rows = n.array(&[(-1, 0)], row);
    n.global("Ready", bool, NONE);
    let power = n.global("Power", alarm, NONE);
    let valves = n.var("Valves", rows, NONE);
    let door = n.var("Door", alarm, NONE);
    let symbols = n.build();
    let main = TypeId(symbols.types.len() as u32 - 1);
    let texts = vec![
        text(None, 1, AlarmClass::Error, "No power"),
        text(Some(valve), 1, AlarmClass::Warning, "It did not open"),
        text(Some(main), 1, AlarmClass::Info, "The door is open"),
    ];
    (symbols, Alarms(texts), [power, valves, door])
}

// R-9.10.2
#[test]
fn every_instance_has_its_own_alarm() {
    let (symbols, alarms, [power, valves, door]) = example();
    assert!(alarms.check(&symbols));
    let found: Vec<_> = alarms
        .list(&symbols)
        .into_iter()
        .map(|a| (a.path, a.active, a.waiting, a.class, a.text.to_string()))
        .collect();
    let alarm = |path: &str, at: u32, class, text: &str| {
        let (active, waiting) = (at + ACTIVE, at + WAITING);
        (path.to_string(), active, waiting, class, text.to_string())
    };
    // A valve has 8 bytes in front of its alarm.
    let valve = |path: &str, number: u32| {
        let at = valves + 40 * number + 8;
        alarm(path, at, AlarmClass::Warning, "It did not open")
    };
    let expected = [
        alarm("Power", power, AlarmClass::Error, "No power"),
        valve("Main.Valves[-1][1].Timeout", 0),
        valve("Main.Valves[-1][2].Timeout", 1),
        valve("Main.Valves[0][1].Timeout", 2),
        valve("Main.Valves[0][2].Timeout", 3),
        alarm("Main.Door", door, AlarmClass::Info, "The door is open"),
    ];
    assert_eq!(found, expected);
    // The same places as for the path of each output.
    for alarm in alarms.list(&symbols) {
        for (name, at) in [("Active", alarm.active), ("Waiting", alarm.waiting)] {
            let leaf = symbols.find(&format!("{}.{name}", alarm.path));
            assert_eq!(leaf.map(|leaf| leaf.place), Some(Place::Byte(at)));
        }
    }
    assert_eq!(symbols.count_alarms(), 6);
}

#[test]
fn alarms_that_are_refused() {
    type Change = fn(&mut Symbols, &mut Alarms);
    let changes: &[(&str, Change)] = &[
        ("one is missing", |_, a| drop(a.0.pop())),
        ("all are missing", |_, a| a.0.clear()),
        ("one is there twice", |_, a| a.0.insert(0, a.0[0].clone())),
        ("another order", |_, a| a.0.swap(0, 2)),
        ("not an alarm", |_, a| a.0[0].member = 0),
        ("no such variable", |_, a| a.0[0].member = 9),
        ("no such type", |_, a| a.0[2].owner = Some(TypeId(99))),
        ("a type without members", |_, a| {
            a.0[1].owner = Some(TypeId(0))
        }),
        ("no text", |_, a| a.0[0].text = Arc::from("")),
        ("only blanks", |_, a| {
            a.0[0].text = Arc::from(" \u{a0}\u{ad}")
        }),
        ("a long text", |_, a| a.0[0].text = "a".repeat(255).into()),
        ("a character that no string can have", |_, a| {
            a.0[0].text = Arc::from("5 €")
        }),
        ("a second line", |_, a| a.0[0].text = Arc::from("a\nb")),
        ("an escape for the screen", |_, a| {
            a.0[0].text = Arc::from("\u{1b}[2J")
        }),
        ("a control character above U+007F", |_, a| {
            a.0[0].text = Arc::from("a\u{85}b")
        }),
        ("another size", |s, _| match alarm_type(s) {
            TypeDef::Structure { size, .. } => *size = 40,
            _ => unreachable!(),
        }),
        ("another place", |s, _| match alarm_type(s) {
            TypeDef::Structure { members, .. } => members[3].place = Place::Byte(6),
            _ => unreachable!(),
        }),
        ("another member", |s, _| match alarm_type(s) {
            TypeDef::Structure { members, .. } => members[4].name = "Q".to_string(),
            _ => unreachable!(),
        }),
        ("a member less", |s, _| match alarm_type(s) {
            TypeDef::Structure { members, .. } => drop(members.pop()),
            _ => unreachable!(),
        }),
    ];
    for (name, change) in changes {
        let (mut symbols, mut alarms, _) = example();
        change(&mut symbols, &mut alarms);
        assert!(!alarms.check(&symbols), "{name}");
    }
    // The longest text, with a character of two bytes in the file.
    let (symbols, mut alarms, _) = example();
    alarms.0[0].text = "é".repeat(254).into();
    assert!(alarms.check(&symbols));
}

fn alarm_type(symbols: &mut Symbols) -> &mut TypeDef {
    let is_it = |ty: &&mut TypeDef| ty.declared_name() == Some("ALARM");
    symbols.types.iter_mut().find(is_it).unwrap()
}

#[test]
fn an_array_of_alarms_is_refused() {
    let mut n = Names::new();
    let alarm = n.standard(Block::Alarm);
    let array = n.array(&[(1, 2)], alarm);
    n.global("x", array, NONE);
    assert!(!Alarms::default().check(&n.build()));
}

// R-12.1.11
#[test]
fn how_many_alarms_there_can_be() {
    for (count, is_right) in [(MAX_ALARMS as i32, true), (MAX_ALARMS as i32 + 1, false)] {
        let mut n = Names::new();
        let alarm = n.standard(Block::Alarm);
        let block = n.structure("B", Kind::Block, &[("a", alarm, NONE)]);
        let array = n.array(&[(1, count)], block);
        n.var("x", array, NONE);
        let symbols = n.build();
        let alarms = Alarms(vec![text(Some(block), 0, AlarmClass::Error, "x")]);
        assert_eq!(alarms.check(&symbols), is_right);
        assert_eq!(symbols.count_alarms(), count as u32);
    }
    // More than fits a number. The memory for it wouldn't exist, but the count doesn't know.
    let mut n = Names::new();
    let alarm = n.standard(Block::Alarm);
    let mut ty = n.structure("B", Kind::Block, &[("a", alarm, NONE), ("b", alarm, NONE)]);
    for _ in 0..40 {
        ty = n.add(TypeDef::Array {
            bounds: vec![(1, 7)],
            element: ty,
            stride: 1,
        });
    }
    let mut symbols = n.build();
    symbols.roots[0].ty = ty;
    assert_eq!(symbols.count_alarms(), u32::MAX);
}
