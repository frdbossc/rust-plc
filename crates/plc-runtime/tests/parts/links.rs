//! References and interfaces outside the program: what tools show, that nobody can write one, and
//! what an online change and the file with retained values make of them.

use plc_runtime::alarms::{HistoryView, Which, HISTORY};
use plc_runtime::desk::{Desk, Result, Scan};
use plc_runtime::events::Severity;
use plc_runtime::host::Command;
use plc_runtime::program::{Acknowledge, Outcome, ProgramFrame, Write};
use plc_runtime::retain::{check_bytes, Occasion, RetainFile};
use plc_runtime::service::ServiceError;
use plc_runtime::state::State;
use plc_vm::memory::{DATA_START, MAX_MEMORY_LEN};
use plc_vm::{
    crc32, link, AlarmClass, AlarmText, Alarms, Artifact, Block, Elementary, Kind, LineEntry,
    Lines, Machine, MemType, Op, TypeDef, TypeId,
};
use serde_json::{json, Value as Json};
use std::sync::Arc;
use std::time::Instant;

use crate::bench::{artifact, at, change_program, machine, Bench};
use crate::vm::names::{Names, NONE, RETAIN};

/// `Main.List` has three interfaces and `Main.r` is a `REF_TO DINT`. The first scan lets
/// `List[1]` point to `Main.Pumps[2]`, `List[2]` to `Main.Belt` and `r` to `Main.Belt.Speed`.
/// `extra` moves everything, and `has_belt` leaves one of them out.
fn line(extra: u32, has_belt: bool) -> Artifact {
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let to_dint = n.add(TypeDef::Reference { to: dint });
    let pump = n.structure("Pump", Kind::Block, &[("Speed", dint, NONE)]);
    let belt = n.structure(
        "Belt",
        Kind::Block,
        &[("Speed", dint, NONE), ("Long", dint, NONE)],
    );
    let pumps = n.array(&[(1, 2)], pump);
    let list = n.array(&[(1, 3)], device);
    let record = n.structure(
        "Record",
        Kind::Structure,
        &[("d", device, NONE), ("n", dint, NONE)],
    );
    for i in 0..extra {
        n.var(&format!("Extra{i}"), dint, NONE);
    }
    n.var("List", list, RETAIN);
    n.var("Pumps", pumps, NONE);
    if has_belt {
        n.var("Belt", belt, NONE);
    }
    n.var("Record", record, NONE);
    n.var("r", to_dint, RETAIN);
    n.var("Started", dint, RETAIN);
    n.number(dint, &[]);
    n.number(pump, &[device]);
    n.number(belt, &[device]);
    artifact(n, "src/line.st", |b, s| {
        for numbered in &s.numbered {
            let is: Vec<u16> = numbered.is.iter().map(|ty| ty.0 as u16).collect();
            b.block_info(s.size(numbered.ty), &is);
        }
        let started = at(s, "Main.Started");
        let end = b.label();
        b.op(Op::Load {
            ty: MemType::I32,
            at: started,
        })
        .op(Op::IToB)
        .op(Op::JumpT { to: end });
        let mut assign = |to: &str, target: &str, block: u16| {
            b.op(Op::Addr { at: at(s, target) })
                .op(Op::AsBlock { block })
                .op(Op::ToRef);
            b.op(Op::Store {
                ty: MemType::I64,
                at: at(s, to),
            });
        };
        assign("Main.List[1]", "Main.Pumps[2]", 1);
        if has_belt {
            assign("Main.List[2]", "Main.Belt", 2);
            assign("Main.r", "Main.Belt.Speed", 0);
        }
        b.op(Op::PushI { value: 1 }).op(Op::Store {
            ty: MemType::I32,
            at: started,
        });
        b.place(end);
        b.op(Op::Ret);
    })
}

fn shown(desk: &Desk, bench: &Bench) -> Vec<(String, String, Json)> {
    let page = desk.variables(bench, "", 0, 100).unwrap();
    let all = page
        .variables
        .into_iter()
        .filter(|v| v.ty.starts_with("REF_TO") || v.ty == "Device");
    all.map(|v| (v.name, v.ty, v.value)).collect()
}

fn values(all: Vec<(String, String, Json)>) -> Vec<Json> {
    all.into_iter().map(|(_, _, value)| value).collect()
}

// R-19.3.2
#[test]
fn tools_show_a_path_or_nothing() {
    let (desk, bench) = Bench::new(&line(0, true), State::Run);
    bench.turn();
    let device = |name: &str, value: Json| (name.to_string(), "Device".to_string(), value);
    let expected = [
        device("Main.List[1]", json!("Main.Pumps[2]")),
        device("Main.List[2]", json!("Main.Belt")),
        device("Main.List[3]", Json::Null),
        device("Main.Record.d", Json::Null),
        (
            "Main.r".to_string(),
            "REF_TO DINT".to_string(),
            json!("Main.Belt.Speed"),
        ),
    ];
    assert_eq!(shown(&desk, &bench), expected);
    assert_eq!(
        desk.variable(&bench, "main.R").unwrap().value,
        json!("Main.Belt.Speed")
    );
}

// R-19.3.1
#[test]
fn nobody_can_write_one() {
    let (desk, bench) = Bench::new(&line(0, true), State::Run);
    bench.turn();
    let before = shown(&desk, &bench);
    let forms = [
        json!(null),
        json!(0),
        json!(4_294_967_500u64),
        json!("Main.Belt"),
        json!(""),
        json!("0"),
        json!(true),
        json!([1, 2]),
        json!({ "d": "Main.Belt" }),
        json!({ "value": 0 }),
    ];
    for path in ["Main.r", "Main.List[1]", "Main.Record.d"] {
        for form in &forms {
            let error = desk.write(&bench, path, form).unwrap_err();
            let ServiceError::Conflict(text) = error else {
                panic!("{path} {form}: {error:?}")
            };
            assert!(
                text.contains(path) && text.contains("only the program can write it"),
                "{text}"
            );
        }
    }
    // Nor with what is around it.
    for path in ["Main.List", "Main.Record"] {
        for form in &forms {
            let error = desk.write(&bench, path, form).unwrap_err();
            assert!(
                matches!(error, ServiceError::Invalid(_)),
                "{path} {form}: {error:?}"
            );
        }
    }
    assert_eq!(shown(&desk, &bench), before);
    // What stands next to them can be written, and doesn't touch them.
    desk.write(&bench, "Main.Record.n", &json!(-1)).unwrap();
    desk.write(&bench, "Main.Pumps[2].Speed", &json!(-1))
        .unwrap();
    assert_eq!(shown(&desk, &bench), before);
}

// R-19.4.1
#[test]
fn a_change_reports_what_is_null_now() {
    let (desk, bench) = Bench::new(&line(0, true), State::Run);
    bench.turn();
    let report = desk.change(&bench, &line(7, true)).unwrap();
    assert_eq!(report.cleared, [""; 0]);
    let all = [
        json!("Main.Pumps[2]"),
        json!("Main.Belt"),
        Json::Null,
        Json::Null,
        json!("Main.Belt.Speed"),
    ];
    assert_eq!(values(shown(&desk, &bench)), all);

    let report = desk.change(&bench, &line(3, false)).unwrap();
    let gone = ["Main.List[2]", "Main.r"];
    assert_eq!(report.cleared, gone);
    assert_eq!(
        report.lost,
        [
            "Main.Extra3",
            "Main.Extra4",
            "Main.Extra5",
            "Main.Extra6",
            "Main.Belt"
        ]
    );
    // The events get the same.
    let told: Vec<_> = desk
        .take_changes()
        .into_iter()
        .map(|(_, report)| report.cleared)
        .collect();
    assert_eq!(told, [vec![], gone.map(str::to_string).to_vec()]);
    let all = [
        json!("Main.Pumps[2]"),
        Json::Null,
        Json::Null,
        Json::Null,
        Json::Null,
    ];
    assert_eq!(values(shown(&desk, &bench)), all);
}

/// The service takes the finished changes for its events, maybe before the one who asked for the
/// change looks at it.
struct Hurried<'a>(&'a Desk, &'a Bench);

impl Scan for Hurried<'_> {
    fn now(&self) -> ProgramFrame {
        self.1.now()
    }

    fn wait(&self, done: &dyn Fn(&ProgramFrame) -> bool) -> Result<ProgramFrame> {
        let frame = self.1.wait(done);
        self.0.update_alarms();
        assert!(self.0.take_changes().len() <= 1);
        frame
    }

    fn write(&self, write: Write) -> Result<Outcome> {
        self.1.write(write)
    }

    fn acknowledge(&self, what: Acknowledge) -> Result<(Outcome, usize)> {
        self.1.acknowledge(what)
    }

    fn has_ended(&self) -> bool {
        self.1.has_ended()
    }
}

#[test]
fn a_change_has_its_report_also_when_the_events_were_first() {
    let (desk, bench) = Bench::new(&line(0, true), State::Run);
    bench.turn();
    let hurried = Hurried(&desk, &bench);
    let report = desk.change(&hurried, &line(3, false)).unwrap();
    assert_eq!(report.cleared, ["Main.List[2]", "Main.r"]);
    let report = desk.change(&hurried, &line(0, true)).unwrap();
    assert_eq!(report.cleared, [""; 0]);
    assert!(desk.take_changes().is_empty());
}

// R-19.4.3
#[test]
fn a_restart_leads_to_the_same_variables() {
    let folder = std::env::temp_dir().join(format!("plc-links-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("retain.bin");
    let file = || RetainFile::new(path.clone(), "Test".to_string());
    let (desk, bench) = Bench::new(&line(0, true), State::Run);
    bench.turn();
    file().save(
        &desk.values(&bench).unwrap(),
        Occasion::Last,
        Instant::now(),
    );

    for (extra, has_belt) in [(0, true), (5, true), (5, false)] {
        let program = line(extra, has_belt);
        let mut started = machine(&program);
        let (report, told) = file().restore(&program, &mut started);
        let (desk, bench) = Bench::starting(&program, started, State::Stop);
        let belt = |path: &str| if has_belt { json!(path) } else { Json::Null };
        let all = [
            json!("Main.Pumps[2]"),
            belt("Main.Belt"),
            Json::Null,
            Json::Null,
            belt("Main.Belt.Speed"),
        ];
        assert_eq!(values(shown(&desk, &bench)), all, "{extra} {has_belt}");
        let gone: &[&str] = if has_belt {
            &[]
        } else {
            &["Main.List[2]", "Main.r"]
        };
        assert_eq!(report.unwrap().cleared, gone);
        let text = &told.events[0].1;
        assert_eq!(
            text.contains("2 NULL now (Main.List[2], Main.r)"),
            !has_belt,
            "{text}"
        );
    }

    // A file with other bits in it: each of them ends at a variable of the right type or at NULL.
    let good = std::fs::read(&path).unwrap();
    let program = line(5, true);
    let value = link(at(&line(0, true).symbols, "Main.Pumps[2]"), 1).to_le_bytes();
    let place = good.windows(8).position(|bytes| bytes == value).unwrap();
    let mut seed = 5u64;
    let mut found = 0;
    for round in 0..1_000u64 {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let bits = match round % 4 {
            0 => seed,
            1 => (seed >> 40) & 0x7_0000_0000 | (seed >> 50) & 0x3FF,
            _ => (1 + (seed >> 60) % 4) << 32 | (192 + (seed >> 40) % 24 * 4),
        };
        let mut file = good.clone();
        file[place..place + 8].copy_from_slice(&bits.to_le_bytes());
        let end = file.len() - 4;
        let crc = crc32(&file[..end]);
        file[end..].copy_from_slice(&crc.to_le_bytes());
        check_bytes(&file).unwrap();
        std::fs::write(&path, &file).unwrap();
        let mut started = Machine::new(program.program.clone());
        RetainFile::new(path.clone(), "Test".to_string()).restore(&program, &mut started);
        let leaf = program.symbols.find("Main.List[1]").unwrap();
        let value = program.symbols.read(&leaf, started.data()).unwrap();
        let plc_vm::Value::Path(to) = value else {
            panic!("{value:?}")
        };
        let is_right = |to: &str| ["Main.Pumps[1]", "Main.Pumps[2]", "Main.Belt"].contains(&to);
        assert!(to.as_deref().is_none_or(is_right), "{bits:#x}: {to:?}");
        found += usize::from(to.is_some());
    }
    assert!((10..900).contains(&found), "{found}");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The file of a PLC without references is still read.
#[test]
fn a_file_of_version_3_is_read() {
    use crate::bench::counting;
    let folder = std::env::temp_dir().join(format!("plc-links-old-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("retain.bin");
    let program = counting(1, 0);
    let (desk, bench) = Bench::new(&program, State::Run);
    for _ in 0..5 {
        bench.turn();
    }
    let values = desk.values(&bench).unwrap();
    RetainFile::new(path.clone(), "Test".to_string()).save(&values, Occasion::Last, Instant::now());
    let new = std::fs::read(&path).unwrap();
    // Version 3 had no list of numbers at the end of the symbols: 4 bytes less.
    let symbols = program.symbols.encode();
    let start = new
        .windows(symbols.len())
        .position(|bytes| bytes == symbols)
        .unwrap();
    let len = (symbols.len() as u32 - 4).to_le_bytes();
    let mut old = [
        &new[..start - 4],
        &len[..],
        &symbols[..symbols.len() - 4],
        &new[start + symbols.len()..new.len() - 4],
    ]
    .concat();
    old[4..6].copy_from_slice(&3u16.to_le_bytes());
    old.extend(crc32(&old).to_le_bytes());
    std::fs::write(&path, &old).unwrap();
    let mut started = machine(&program);
    let (report, _) = RetainFile::new(path, "Test".to_string()).restore(&program, &mut started);
    assert!(report.is_some_and(|report| report.lost.is_empty() && report.kept > 2));
    let count = program.symbols.find("Main.Count").unwrap();
    assert_eq!(
        program.symbols.read(&count, started.data()),
        program.symbols.read(&count, &values.data)
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A slow task takes the address out of `Main.r`, and a copy of `Main.r` into its frame. It works
/// for many scans, writes 77 through the address, and then 1 through the copy. A task is only put
/// aside between two statements, so there is never one of them on its stack (R-16.3.1).
fn slow(extra: u32) -> Artifact {
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    let to_dint = n.add(TypeDef::Reference { to: dint });
    for i in 0..extra {
        n.var(&format!("Extra{i}"), dint, NONE);
    }
    n.var("x", dint, NONE);
    n.var("r", to_dint, NONE);
    n.var("n", dint, NONE);
    n.number(dint, &[]);
    let made = artifact(n, "src/slow.st", |b, s| {
        b.block_info(4, &[0]);
        b.op(Op::Ret);
        b.function("Fast", 0);
        let (x, r, n) = (at(s, "Main.x"), at(s, "Main.r"), at(s, "Main.n"));
        let (link, dint) = (MemType::I64, MemType::I32);
        b.op(Op::Addr { at: x })
            .op(Op::AsBlock { block: 0 })
            .op(Op::ToRef);
        b.op(Op::Store { ty: link, at: r });
        b.op(Op::Load { ty: link, at: r })
            .op(Op::Deref { kind: 0, len: 4 });
        b.op(Op::RefSet { slot: 0 });
        b.reference(4);
        b.op(Op::Load { ty: link, at: r });
        b.op(Op::StoreFrame {
            ty: link,
            offset: 8,
        });
        for _ in 0..40 {
            b.mark()
                .op(Op::Load { ty: dint, at: n })
                .op(Op::PushI { value: 1 });
            b.op(Op::Add {
                ty: plc_vm::IntType::I32,
            })
            .op(Op::Store { ty: dint, at: n });
        }
        b.op(Op::PushI { value: 77 })
            .op(Op::RefGet { slot: 0 })
            .op(Op::StoreAt { ty: dint });
        // And once more, through the value that was in the frame all the time.
        b.op(Op::PushI { value: 1 }).op(Op::LoadFrame {
            ty: link,
            offset: 8,
        });
        b.op(Op::Deref { kind: 0, len: 4 });
        b.op(Op::StoreAt { ty: dint });
        b.op(Op::Ret);
    });
    change_program(&made, |p| {
        let mut fast = p.tasks[0].clone();
        fast.name = "fast".to_string();
        fast.programs = Box::new([0]);
        fast.written = [0; 80];
        fast.frames = 64;
        let mut slow = p.tasks[0].clone();
        slow.name = "slow".to_string();
        slow.every = 100;
        slow.frames -= 64;
        p.tasks = Box::new([fast, slow]);
        p.steps_per_slice = 20;
    })
}

/// An online change waits for a slow task, so no address of the old program is left in a frame,
/// in a reference of an open call or on the stack. A STOP drops the run first.
// R-16.7.1, R-19.4.1
#[test]
fn a_change_waits_for_a_run_that_holds_an_address() {
    for is_stopped in [false, true] {
        let old = slow(0);
        let (desk, bench) = Bench::new(&old, State::Run);
        let frame = bench.turn();
        assert!(frame.program.tasks[1].open_scans > 0);
        let number = |name: &str| desk.variable(&bench, name).unwrap().value;
        assert_eq!(
            (number("Main.r"), number("Main.x")),
            (json!("Main.x"), json!(0))
        );
        if is_stopped {
            bench.command(Command::Stop);
        }
        let report = desk.change(&bench, &slow(9)).unwrap();
        assert_eq!(report.cleared, [""; 0]);
        // The run has written through its address before the change, or never.
        let (x, n) = if is_stopped { (0, 1..40) } else { (1, 40..41) };
        assert_eq!(
            (number("Main.r"), number("Main.x")),
            (json!("Main.x"), json!(x))
        );
        assert!(
            n.contains(&number("Main.n").as_i64().unwrap()),
            "{}",
            number("Main.n")
        );
        for i in 0..9 {
            assert_eq!(number(&format!("Main.Extra{i}")), 0);
        }
    }
}

/// Program with both an `ALARM` (`Main.Fault`) and references/interfaces (`Main.List`, `Main.r`).
fn line_with_alarm(extra: u32, has_belt: bool) -> Artifact {
    let mut n = Names::new();
    let boolean = n.elementary(Elementary::Bool);
    let dint = n.elementary(Elementary::Dint);
    let alarm = n.standard(Block::Alarm);
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let to_dint = n.add(TypeDef::Reference { to: dint });
    let pump = n.structure("Pump", Kind::Block, &[("Speed", dint, NONE)]);
    let belt = n.structure(
        "Belt",
        Kind::Block,
        &[("Speed", dint, NONE), ("Long", dint, NONE)],
    );
    let pumps = n.array(&[(1, 2)], pump);
    let list = n.array(&[(1, 2)], device);
    for i in 0..extra {
        n.var(&format!("Extra{i}"), dint, NONE);
    }
    n.var("Trip", boolean, NONE);
    let fault_member = extra + 1;
    n.var("Fault", alarm, NONE);
    n.var("List", list, RETAIN);
    n.var("Pumps", pumps, NONE);
    if has_belt {
        n.var("Belt", belt, NONE);
    }
    n.var("r", to_dint, RETAIN);
    n.var("Started", dint, RETAIN);
    n.number(dint, &[]);
    n.number(pump, &[device]);
    n.number(belt, &[device]);
    let size = n.end - DATA_START;
    let symbols = n.build();
    let mut b = crate::vm::builder::Builder::new();
    b.var(&vec![0; size as usize]);
    for numbered in &symbols.numbered {
        let is: Vec<u16> = numbered.is.iter().map(|ty| ty.0 as u16).collect();
        b.block_info(symbols.size(numbered.ty), &is);
    }
    // Drive Main.Fault(Signal := Main.Trip) every scan.
    b.op(Op::Load {
        ty: MemType::Bool,
        at: at(&symbols, "Main.Trip"),
    })
    .op(Op::Store {
        ty: MemType::Bool,
        at: at(&symbols, "Main.Fault.Signal"),
    })
    .op(Op::Addr {
        at: at(&symbols, "Main.Fault"),
    })
    .op(Op::RunAlarm { needs_ack: true });

    let started = at(&symbols, "Main.Started");
    let end = b.label();
    b.op(Op::Load {
        ty: MemType::I32,
        at: started,
    })
    .op(Op::IToB)
    .op(Op::JumpT { to: end });
    let mut assign = |to: &str, target: &str, block: u16| {
        b.op(Op::Addr {
            at: at(&symbols, target),
        })
        .op(Op::AsBlock { block })
        .op(Op::ToRef);
        b.op(Op::Store {
            ty: MemType::I64,
            at: at(&symbols, to),
        });
    };
    assign("Main.List[1]", "Main.Pumps[2]", 1);
    if has_belt {
        assign("Main.List[2]", "Main.Belt", 2);
        assign("Main.r", "Main.Belt.Speed", 0);
    }
    b.op(Op::PushI { value: 1 }).op(Op::Store {
        ty: MemType::I32,
        at: started,
    });
    b.place(end);
    b.op(Op::Ret);
    let program = b.build();
    let main_ty = TypeId(symbols.types.len() as u32 - 1);
    let line = |pc: u32| LineEntry {
        pc,
        file: 0,
        line: pc + 1,
    };
    let built = Artifact {
        lines: Arc::new(Lines {
            files: vec!["src/line_alarm.st".to_string()],
            entries: (0..program.code.len() as u32).map(line).collect(),
        }),
        program: Arc::new(program),
        symbols: Arc::new(symbols),
        alarms: Arc::new(Alarms(vec![AlarmText {
            owner: Some(main_ty),
            member: fault_member,
            class: AlarmClass::Error,
            text: Arc::from("pump fault"),
        }])),
        source_hash: [0; 32],
    };
    Artifact::decode(&built.encode()).unwrap()
}

// A-2.1, R-19.4.1
#[test]
fn alarms_and_references_survive_online_change_together() {
    let (desk, bench) = Bench::new(&line_with_alarm(0, true), State::Run);
    desk.write(&bench, "Main.Trip", &json!(true)).unwrap();
    let before = desk
        .alarms(&bench, Which::Present, 0, 10)
        .unwrap()
        .alarms
        .into_iter()
        .find(|a| a.name == "Main.Fault")
        .unwrap();
    assert!(before.active && before.waiting);
    assert_eq!(
        values(shown(&desk, &bench)),
        [
            json!("Main.Pumps[2]"),
            json!("Main.Belt"),
            json!("Main.Belt.Speed"),
        ]
    );

    // Online change moves every variable and removes Main.Belt.
    let report = desk.change(&bench, &line_with_alarm(5, false)).unwrap();
    assert_eq!(report.cleared, ["Main.List[2]", "Main.r"]);
    assert_eq!(
        values(shown(&desk, &bench)),
        [json!("Main.Pumps[2]"), Json::Null, Json::Null]
    );

    // The alarm survived Follow intact with the exact same came_ms and came_cycle.
    let after = desk
        .alarms(&bench, Which::Present, 0, 10)
        .unwrap()
        .alarms
        .into_iter()
        .find(|a| a.name == "Main.Fault")
        .unwrap();
    assert!(after.active && after.waiting);
    assert_eq!(after.came_ms, before.came_ms);
    assert_eq!(after.came_cycle, before.came_cycle);

    // Acknowledging and clearing the alarm works cleanly without corrupting references.
    desk.acknowledge(&bench, Some("Main.Fault")).unwrap();
    desk.write(&bench, "Main.Trip", &json!(false)).unwrap();
    let changes: Vec<_> = desk
        .alarm_history(HISTORY)
        .iter()
        .map(HistoryView::from)
        .rev()
        .map(|e| format!("{} {}", e.change, e.name.unwrap_or_default()))
        .collect();
    assert_eq!(
        changes,
        [
            "came Main.Fault",
            "acknowledged Main.Fault",
            "gone Main.Fault",
        ]
    );
    assert_eq!(
        values(shown(&desk, &bench)),
        [json!("Main.Pumps[2]"), Json::Null, Json::Null]
    );
}

/// Converts a valid v4 retain file (for a program with no numbered types) into v3 format.
fn to_v3_retain(v4: &[u8], symbols: &[u8]) -> Vec<u8> {
    let start = v4
        .windows(symbols.len())
        .position(|bytes| bytes == symbols)
        .unwrap();
    let len = (symbols.len() as u32 - 4).to_le_bytes();
    let mut old = [
        &v4[..start - 4],
        &len[..],
        &symbols[..symbols.len() - 4],
        &v4[start + symbols.len()..v4.len() - 4],
    ]
    .concat();
    old[4..6].copy_from_slice(&3u16.to_le_bytes());
    old.extend(crc32(&old).to_le_bytes());
    old
}

/// A v3 retain file (from before references existed) restores cleanly into a v4 program that has
/// retained references and interfaces: old variables come back, new links start as NULL.
#[test]
fn a_v3_retain_file_restores_into_a_v4_program_with_links() {
    let folder = std::env::temp_dir().join(format!("plc-links-v3-to-v4-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("retain.bin");

    // Old program with no references/interfaces, only retained scalars.
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    n.var("Extra0", dint, RETAIN);
    n.var("Started", dint, RETAIN);
    let old_prog = artifact(n, "src/old.st", |b, _| {
        b.op(Op::Ret);
    });
    let (desk, bench) = Bench::new(&old_prog, State::Run);
    desk.write(&bench, "Main.Extra0", &json!(42)).unwrap();
    desk.write(&bench, "Main.Started", &json!(1)).unwrap();
    let values_old = desk.values(&bench).unwrap();
    RetainFile::new(path.clone(), "Test".to_string()).save(
        &values_old,
        Occasion::Last,
        Instant::now(),
    );
    let v3 = to_v3_retain(&std::fs::read(&path).unwrap(), &old_prog.symbols.encode());
    check_bytes(&v3).unwrap();
    std::fs::write(&path, &v3).unwrap();

    // New v4 program adds retained references and interfaces alongside Extra0 and Started.
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let to_dint = n.add(TypeDef::Reference { to: dint });
    let pump = n.structure("Pump", Kind::Block, &[("Speed", dint, NONE)]);
    n.var("Extra0", dint, RETAIN);
    n.var("Pump", pump, NONE);
    n.var("Link", device, RETAIN);
    n.var("r", to_dint, RETAIN);
    n.var("Started", dint, RETAIN);
    n.number(dint, &[]);
    n.number(pump, &[device]);
    let new_prog = artifact(n, "src/new.st", |b, s| {
        for numbered in &s.numbered {
            let is: Vec<u16> = numbered.is.iter().map(|ty| ty.0 as u16).collect();
            b.block_info(s.size(numbered.ty), &is);
        }
        b.op(Op::Ret);
    });

    let mut started = machine(&new_prog);
    let (report, _) = RetainFile::new(path, "Test".to_string()).restore(&new_prog, &mut started);
    let report = report.unwrap();
    assert!(report.lost.is_empty(), "{report:?}");
    assert!(report.cleared.is_empty(), "{report:?}");
    assert_eq!(report.kept, 2);
    let (desk, bench) = Bench::starting(&new_prog, started, State::Stop);
    assert_eq!(desk.variable(&bench, "Main.Extra0").unwrap().value, 42);
    assert_eq!(desk.variable(&bench, "Main.Started").unwrap().value, 1);
    assert_eq!(
        desk.variable(&bench, "Main.Link").unwrap().value,
        Json::Null
    );
    assert_eq!(desk.variable(&bench, "Main.r").unwrap().value, Json::Null);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Hostile and damaged v3 and v4 retain files (truncated, wrong magic/version, huge counts,
/// corrupted symbols) are refused cleanly without panicking or allocating excessive memory.
#[test]
fn hostile_and_damaged_v3_and_v4_retain_files_are_refused_cleanly() {
    let folder = std::env::temp_dir().join(format!("plc-links-hostile-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("retain.bin");

    let prog_v4 = line(0, true);
    let (desk, bench) = Bench::new(&prog_v4, State::Run);
    bench.turn();
    RetainFile::new(path.clone(), "Test".to_string()).save(
        &desk.values(&bench).unwrap(),
        Occasion::Last,
        Instant::now(),
    );
    let good_v4 = std::fs::read(&path).unwrap();

    let prog_v3 = crate::bench::counting(1, 0);
    let (desk3, bench3) = Bench::new(&prog_v3, State::Run);
    bench3.turn();
    RetainFile::new(path.clone(), "Test".to_string()).save(
        &desk3.values(&bench3).unwrap(),
        Occasion::Last,
        Instant::now(),
    );
    let good_v3 = to_v3_retain(&std::fs::read(&path).unwrap(), &prog_v3.symbols.encode());

    let sealed = |mut body: Vec<u8>| {
        body.extend_from_slice(&crc32(&body).to_le_bytes());
        body
    };
    let start_data = machine(&prog_v4).data().to_vec();
    let assert_refused = |label: &str, bytes: &[u8]| {
        assert!(check_bytes(bytes).is_err(), "{label}: accepted");
        std::fs::write(&path, bytes).unwrap();
        let mut m = machine(&prog_v4);
        let mut out = None;
        let work = allocation_counter::measure(|| {
            out = Some(RetainFile::new(path.clone(), "Test".to_string()).restore(&prog_v4, &mut m));
        });
        assert!(work.bytes_max < 20 << 20, "{label}: {}", work.bytes_max);
        let (report, told) = out.unwrap();
        assert_eq!(report, None, "{label}: restored");
        assert!(
            matches!(told.events.as_slice(), [(Severity::Warn, _)]),
            "{label}: {told:?}"
        );
        assert_eq!(m.data(), &start_data[..], "{label}: modified machine data");
    };

    // Wrong magic and wrong versions.
    for magic in [b"XXXX", b"PLCB", b"\0\0\0\0"] {
        let mut bad = good_v4.clone();
        bad[..4].copy_from_slice(magic);
        assert_refused("wrong magic", &bad);
    }
    for version in [0u16, 1, 2, 5, u16::MAX] {
        let mut body = good_v4[..good_v4.len() - 4].to_vec();
        body[4..6].copy_from_slice(&version.to_le_bytes());
        assert_refused(&format!("version {version}"), &sealed(body));
    }

    // Truncations of both v3 and v4.
    for (label, good) in [("v3", &good_v3), ("v4", &good_v4)] {
        for cut in [0, 1, 3, 4, 5, 6, 8, 12, 20, good.len() - 5, good.len() - 1] {
            assert_refused(&format!("{label} trunc {cut}"), &good[..cut]);
        }
    }

    // Hostile header fields with valid CRC-32 for both v3 and v4.
    // Layout after magic(4) + version(2) + project_len(2) + "Test"(4) = offset 12:
    // data_end(4) at 12..16, now_ns(8) at 16..24, symbols_len(4) at 24..28.
    for (label, good) in [("v3", &good_v3), ("v4", &good_v4)] {
        let base = &good[..good.len() - 4];

        // Huge project_len
        let mut bad = base.to_vec();
        bad[6..8].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_refused(&format!("{label} huge project_len"), &sealed(bad));

        // data_end > MAX_MEMORY_LEN and u32::MAX
        for data_end in [MAX_MEMORY_LEN + 1, u32::MAX] {
            let mut bad = base.to_vec();
            bad[12..16].copy_from_slice(&data_end.to_le_bytes());
            assert_refused(&format!("{label} data_end {data_end}"), &sealed(bad));
        }

        // Negative now_ns
        for now_ns in [-1i64, i64::MIN] {
            let mut bad = base.to_vec();
            bad[16..24].copy_from_slice(&now_ns.to_le_bytes());
            assert_refused(&format!("{label} now_ns {now_ns}"), &sealed(bad));
        }

        // Huge symbols_len
        let mut bad = base.to_vec();
        bad[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_refused(&format!("{label} huge symbols_len"), &sealed(bad));

        // Corrupted symbols: huge type count at offset 28..32
        let mut bad = base.to_vec();
        bad[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_refused(&format!("{label} huge type count"), &sealed(bad));
    }

    // Corrupted v4 symbols: out-of-bounds `numbered` type index with valid CRC.
    {
        let mut bad_syms = prog_v4.symbols.as_ref().clone();
        bad_syms.numbered[0].ty = TypeId(9999);
        let encoded = bad_syms.encode();
        let mut body = good_v4[..24].to_vec();
        body.extend_from_slice(&(encoded.len() as u32).to_le_bytes());
        body.extend_from_slice(&encoded);
        // Append retained payload from good_v4.
        let orig_syms_len = u32::from_le_bytes(good_v4[24..28].try_into().unwrap()) as usize;
        body.extend_from_slice(&good_v4[28 + orig_syms_len..good_v4.len() - 4]);
        assert_refused("v4 out-of-bounds numbered", &sealed(body));
    }

    // Verify peak memory stays bounded across all hostile cases.
    let mut bad = good_v4[..good_v4.len() - 4].to_vec();
    bad[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
    std::fs::write(&path, sealed(bad)).unwrap();
    let mut m = machine(&prog_v4);
    let work = allocation_counter::measure(|| {
        let _ = RetainFile::new(path.clone(), "Test".to_string()).restore(&prog_v4, &mut m);
    });
    assert!(work.bytes_max < 20 << 20, "{}", work.bytes_max);

    std::fs::remove_dir_all(&folder).unwrap();
}
