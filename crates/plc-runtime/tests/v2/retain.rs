//! The file with the retained variables, and starting again with it.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use plc_runtime::state::State;
use plc_runtime::v2::retain::RetainFile;
use plc_runtime::v2::{Desk, Scan};
use plc_vm::v2::{crc32, Artifact, ChangeReport, Elementary, Kind, Op, TypeDef, Value};
use serde_json::{json, Value as Json};

use crate::bench::{artifact, counting, machine, Bench, PERIOD_NS};
use crate::vm::names::{Names, NONE, RETAIN};

/// An empty folder that is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("plc-retain2-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> PathBuf {
        self.0.join("retain.bin")
    }

    fn file(&self) -> RetainFile {
        RetainFile::new(self.path())
    }

    fn save(&self, desk: &Desk, scan: &dyn Scan) {
        self.file().save(&desk.values(scan).unwrap()).unwrap();
    }

    /// A PLC that starts with this file, before its first scan.
    fn start(&self, artifact: &Artifact) -> (Desk, Bench, Option<ChangeReport>) {
        let mut machine = machine(artifact);
        let report = self.file().restore(artifact, &mut machine).unwrap();
        let (desk, bench) = Bench::starting(artifact, machine, State::Run);
        (desk, bench, report)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn value(desk: &Desk, bench: &Bench, path: &str) -> Json {
    desk.variable(bench, path).unwrap().value
}

/// Retained: `Main.a`, all of `Main.Whole`, and `Hours` of `Main.Part`. `inside` is what a block
/// `Motor` has besides `Hours`.
fn motors(inside: &[(&'static str, Elementary)], retain_a: bool) -> Artifact {
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    let mut members = vec![("Hours", dint, RETAIN)];
    for (name, ty) in inside {
        members.push((name, n.elementary(*ty), NONE));
    }
    let motor = n.structure("Motor", Kind::Block, &members);
    n.var("a", dint, if retain_a { RETAIN } else { NONE });
    n.var("b", dint, NONE);
    n.var("Whole", motor, RETAIN);
    n.var("Part", motor, NONE);
    artifact(n, "src/motors.st", |b, _| {
        b.op(Op::Ret);
    })
}

// R-3.5.2
#[test]
fn retained_variables_come_back_and_all_others_start_again() {
    let program = motors(&[("Speed", Elementary::Dint)], true);
    let folder = Folder::new();
    let (desk, bench) = Bench::new(&program, State::Run);
    let paths: Vec<_> = program.symbols.leaves("").map(|(path, _)| path).collect();
    for (path, number) in paths.iter().zip(1..) {
        desk.write(&bench, path, &json!(number)).unwrap();
    }
    folder.save(&desk, &bench);

    let (desk, bench, report) = folder.start(&program);
    let found: Vec<_> = paths
        .iter()
        .map(|path| (path.as_str(), value(&desk, &bench, path)))
        .collect();
    let expected = [
        ("Main.a", 1),
        ("Main.b", 0),
        ("Main.Whole.Hours", 3),
        ("Main.Whole.Speed", 4),
        ("Main.Part.Hours", 5),
        ("Main.Part.Speed", 0),
    ];
    assert_eq!(found, expected.map(|(path, number)| (path, json!(number))));
    let expected = ChangeReport {
        kept: 4,
        ..ChangeReport::default()
    };
    assert_eq!(report, Some(expected));
}

// R-3.5.3
#[test]
fn a_saved_value_is_used_when_it_is_the_same_variable_and_retained_in_both() {
    let old = motors(
        &[("Speed", Elementary::Dint), ("Old", Elementary::Dint)],
        true,
    );
    let new = motors(
        &[("New", Elementary::Dint), ("Speed", Elementary::Int)],
        false,
    );
    let folder = Folder::new();
    let (desk, bench) = Bench::new(&old, State::Run);
    for path in [
        "Main.a",
        "Main.Whole.Hours",
        "Main.Whole.Speed",
        "Main.Whole.Old",
    ] {
        desk.write(&bench, path, &json!(9)).unwrap();
    }
    folder.save(&desk, &bench);
    let (desk, bench, report) = folder.start(&new);
    for (path, expected) in [
        ("Main.a", 0), // no longer RETAIN
        ("Main.Whole.Hours", 9),
        ("Main.Whole.Speed", 0), // another type
        ("Main.Whole.New", 0),
    ] {
        assert_eq!(value(&desk, &bench, path), expected, "{path}");
    }
    let report = report.unwrap();
    assert_eq!(report.kept, 2);
    assert_eq!(report.new, ["Main.Whole.New"]);
    assert_eq!(report.lost, ["Main.a", "Main.Whole.Old"]);
    assert_eq!(report.retyped[0].path, "Main.Whole.Speed");
}

// R-3.5.4
#[test]
fn a_running_timer_goes_on_with_the_time_it_had() {
    // The second program has everything at another place.
    let (first, second) = (counting(1, 0), counting(1, 7));
    let folder = Folder::new();
    let (desk, bench) = Bench::new(&first, State::Run);
    for _ in 0..20 {
        bench.turn();
    }
    let values = desk.values(&bench).unwrap();
    folder.file().save(&values).unwrap();
    let count = (values.cycle + 1) as i64;
    let period = PERIOD_NS as i64;
    assert_eq!(values.now_ns, (count - 1) * period);

    let (desk, bench, _) = folder.start(&second);
    let elapsed = |desk: &Desk, bench: &Bench| {
        let values = desk.values(bench).unwrap();
        let leaf = values.artifact.symbols.find("Main.t.ET").unwrap();
        let Value::Time(ns) = values.artifact.symbols.read(&leaf, &values.data).unwrap() else {
            unreachable!()
        };
        (ns / period, values.now_ns / period)
    };
    assert_eq!(elapsed(&desk, &bench), (count - 1, count - 1));
    bench.lock().host.bus_started();
    // The first scan adds nothing to the program time, so nothing counts for the pause either.
    bench.turn();
    let before = bench.lock().cycle;
    let found = elapsed(&desk, &bench);
    let scans = (bench.lock().cycle - before) as i64;
    assert_eq!(found, (count - 1 + scans, count - 1 + scans));
    let total: i64 = value(&desk, &bench, "Main.Count")
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(total, count + 1 + scans + 1, "one more for this question");
}

#[test]
fn nothing_is_written_without_a_change() {
    let folder = Folder::new();
    let mut file = folder.file();
    let program = counting(1, 0);
    let (desk, bench) = Bench::new(&program, State::Stop);
    let mut save = |desk: &Desk, bench: &Bench| {
        let _ = fs::remove_file(folder.path());
        file.save(&desk.values(bench).unwrap()).unwrap();
        folder.path().exists()
    };
    assert!(save(&desk, &bench));
    assert!(!save(&desk, &bench));
    desk.write(&bench, "Main.Kept", &json!(1)).unwrap();
    assert!(save(&desk, &bench));
    assert!(!save(&desk, &bench));
    // Other variables in the table are a change too.
    desk.change(&bench, &counting(1, 1).encode()).unwrap();
    assert!(save(&desk, &bench));
    assert!(!save(&desk, &bench));

    // Only the program time moves here.
    let resting = motors(&[], true);
    let (desk, bench) = Bench::new(&resting, State::Run);
    assert!(save(&desk, &bench));
    assert!(!save(&desk, &bench));

    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    n.var("a", int, NONE);
    let without = artifact(n, "src/a.st", |b, _| {
        b.op(Op::Ret);
    });
    let (desk, bench) = Bench::new(&without, State::Run);
    assert!(!save(&desk, &bench), "no retained variables");
}

#[test]
fn a_missing_file_is_normal() {
    let folder = Folder::new();
    assert_eq!(folder.start(&counting(1, 0)).2, None);
}

#[test]
fn any_damage_is_found_and_nothing_is_restored() {
    let folder = Folder::new();
    let program = motors(&[("Speed", Elementary::Dint)], true);
    let (desk, bench) = Bench::new(&program, State::Run);
    desk.write(&bench, "Main.a", &json!(-1)).unwrap();
    folder.save(&desk, &bench);
    let good = fs::read(folder.path()).unwrap();
    let start = machine(&program).data().to_vec();
    let error = |bytes: &[u8]| {
        fs::write(folder.path(), bytes).unwrap();
        let mut machine = machine(&program);
        let error = folder.file().restore(&program, &mut machine).unwrap_err();
        assert_eq!((machine.data(), machine.now_ns()), (&start[..], 0));
        assert!(
            error.starts_with(&folder.path().display().to_string()),
            "{error}"
        );
        error
    };
    let is_damaged = |bytes: &[u8]| assert!(error(bytes).ends_with(" is damaged"));
    for at in 0..good.len() {
        if !(4..6).contains(&at) {
            let mut bad = good.clone();
            bad[at] ^= 0x10;
            is_damaged(&bad);
        }
        is_damaged(&good[..at]);
    }
    // A right checksum doesn't make up for a wrong content.
    let sealed = |mut body: Vec<u8>| {
        body.extend_from_slice(&crc32(&body).to_le_bytes());
        body
    };
    let body = &good[..good.len() - 4];
    for at in 6..body.len() {
        for value in [0, 1, 0x7F, 0xFF] {
            let mut bad = body.to_vec();
            bad[at] = value;
            fs::write(folder.path(), sealed(bad)).unwrap();
            // Fine or refused, but never a panic or a lot of memory.
            let mut machine = machine(&program);
            let work = allocation_counter::measure(|| {
                let _ = folder.file().restore(&program, &mut machine);
            });
            assert!(work.bytes_max < 20 << 20, "{at}: {}", work.bytes_max);
        }
    }
    is_damaged(&sealed([body, &[0]].concat()));
    is_damaged(&sealed(body[..body.len() - 1].to_vec()));
}

/// Two variables at one place: nothing that the compiler would make.
#[test]
fn symbols_that_are_not_valid_are_refused() {
    let folder = Folder::new();
    let program = motors(&[], true);
    let (desk, bench) = Bench::new(&program, State::Run);
    let mut values = desk.values(&bench).unwrap();
    let symbols = Arc::make_mut(&mut values.artifact.symbols);
    let Some(TypeDef::Structure { members, .. }) = symbols.types.last_mut() else {
        unreachable!()
    };
    members[1].place = members[0].place;
    folder.file().save(&values).unwrap();
    let result = folder.file().restore(&program, &mut machine(&program));
    assert!(result.unwrap_err().ends_with("is damaged"));
}

#[test]
fn a_file_of_version_1_gets_its_own_message() {
    let folder = Folder::new();
    let program = counting(1, 0);
    // One INT with the name Count, as phase 1 wrote it.
    let mut old = b"PLCR\x01\x00\x01\x00\x00\x00\x01\x05Count".to_vec();
    old.extend_from_slice(&7u64.to_le_bytes());
    old.extend_from_slice(&crc32(&old).to_le_bytes());
    fs::write(folder.path(), &old).unwrap();
    let mut machine = machine(&program);
    let error = folder.file().restore(&program, &mut machine).unwrap_err();
    assert!(error.contains("before the paths of variables"), "{error}");
    old[4] = 3;
    fs::write(folder.path(), &old).unwrap();
    let error = folder.file().restore(&program, &mut machine).unwrap_err();
    assert!(error.contains("has version 3"), "{error}");
}

#[test]
fn a_failing_disk_is_reported_once() {
    let folder = Folder::new();
    let missing = folder.0.join("missing");
    let mut file = RetainFile::new(missing.join("retain.bin"));
    let (desk, bench) = Bench::new(&counting(1, 0), State::Stop);
    let values = desk.values(&bench).unwrap();
    assert!(file.save(&values).is_err());
    assert!(file.save(&values).is_ok());
    fs::create_dir(&missing).unwrap();
    assert!(file.save(&values).is_ok());
    assert!(missing.join("retain.bin").exists());
}
