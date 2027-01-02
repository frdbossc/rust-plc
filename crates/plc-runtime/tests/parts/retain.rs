//! The file with the retained variables, and starting again with it.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use plc_runtime::desk::{Desk, Scan, Values};
use plc_runtime::events::Severity;
use plc_runtime::retain::{Occasion, RetainFile, Told};
use plc_runtime::state::State;
use plc_vm::{crc32, Artifact, ChangeReport, Elementary, Kind, Machine, Op, TypeDef, Value};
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
        RetainFile::new(self.path(), "Test".to_string())
    }

    fn save(&self, desk: &Desk, scan: &dyn Scan) {
        save(&mut self.file(), &desk.values(scan).unwrap());
    }

    /// The names of the files.
    fn list(&self) -> Vec<String> {
        let files = fs::read_dir(&self.0).unwrap();
        let mut names: Vec<_> = files
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// What `restore` says about a file that can't be used.
    fn refusal(&self, program: &Artifact, machine: &mut Machine) -> String {
        let (report, told) = self.file().restore(program, machine);
        assert_eq!(report, None);
        let [(Severity::Warn, text)] = &told.events[..] else {
            panic!("{told:?}")
        };
        text.clone()
    }

    /// A PLC that starts with this file, before its first scan.
    fn start(&self, artifact: &Artifact) -> (Desk, Bench, Option<ChangeReport>) {
        let mut machine = machine(artifact);
        let report = self.file().restore(artifact, &mut machine).0;
        let (desk, bench) = Bench::starting(artifact, machine, State::Run);
        (desk, bench, report)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[track_caller]
fn save(file: &mut RetainFile, values: &Values) {
    let told = file.save(values, Occasion::Often, Instant::now());
    assert_eq!(told, Told::default());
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
    save(&mut folder.file(), &values);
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
    let is_written = |file: &mut RetainFile, desk: &Desk, bench: &Bench| {
        let _ = fs::remove_file(folder.path());
        save(file, &desk.values(bench).unwrap());
        folder.path().exists()
    };
    assert!(is_written(&mut file, &desk, &bench));
    assert!(!is_written(&mut file, &desk, &bench));
    desk.write(&bench, "Main.Kept", &json!(1)).unwrap();
    assert!(is_written(&mut file, &desk, &bench));
    assert!(!is_written(&mut file, &desk, &bench));
    // Other variables in the table are a change too.
    desk.change(&bench, &counting(1, 1)).unwrap();
    assert!(is_written(&mut file, &desk, &bench));
    assert!(!is_written(&mut file, &desk, &bench));

    // Only the program time moves here.
    let mut file = folder.file();
    let resting = motors(&[], true);
    let (desk, bench) = Bench::new(&resting, State::Run);
    assert!(is_written(&mut file, &desk, &bench));
    assert!(!is_written(&mut file, &desk, &bench));

    let mut file = folder.file();
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    n.var("a", int, NONE);
    let without = artifact(n, "src/a.st", |b, _| {
        b.op(Op::Ret);
    });
    let (desk, bench) = Bench::new(&without, State::Run);
    assert!(
        !is_written(&mut file, &desk, &bench),
        "no retained variables"
    );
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
        let error = folder.refusal(&program, &mut machine);
        assert_eq!((machine.data(), machine.now_ns()), (&start[..], 0));
        assert!(
            error.starts_with(&folder.path().display().to_string()),
            "{error}"
        );
        error
    };
    let is_damaged = |bytes: &[u8]| {
        let error = error(bytes);
        assert!(error.contains("retain.bin is damaged. Retained"), "{error}");
    };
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
    save(&mut folder.file(), &values);
    let error = folder.refusal(&program, &mut machine(&program));
    assert!(error.contains("is damaged"), "{error}");
}

#[test]
fn a_file_of_another_version_gets_its_own_message() {
    let folder = Folder::new();
    let program = counting(1, 0);
    // One INT with the name Count, as phase 1 wrote it.
    let mut old = b"PLCR\x01\x00\x01\x00\x00\x00\x01\x05Count".to_vec();
    old.extend_from_slice(&7u64.to_le_bytes());
    old.extend_from_slice(&crc32(&old).to_le_bytes());
    let mut machine = machine(&program);
    for (version, expected) in [
        (1, "older version"),
        (2, "older version"),
        (5, "has version 5"),
    ] {
        old[4] = version;
        fs::write(folder.path(), &old).unwrap();
        let error = folder.refusal(&program, &mut machine);
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn a_file_that_can_not_be_used_is_kept_before_it_is_overwritten() {
    let folder = Folder::new();
    let program = counting(1, 0);
    let (desk, bench) = Bench::new(&program, State::Run);
    let values = desk.values(&bench).unwrap();
    for (count, content) in (1..8).zip(["a", "bb", "ccc", "dddd", "eeeee", "ffffff", "ggggggg"]) {
        fs::write(folder.path(), content).unwrap();
        let mut file = folder.file();
        let (_, told) = file.restore(&program, &mut machine(&program));
        let names = folder.list();
        // Both names are there, and the text has the new one.
        assert_eq!(names.len(), 1 + count.min(5), "{names:?}");
        let kept = folder.0.join(names.last().unwrap());
        assert!(
            told.events[0].1.contains(&kept.display().to_string()),
            "{told:?}"
        );
        assert_eq!(fs::read_to_string(&kept).unwrap(), content);
        assert_eq!(
            told.events[0].1.contains("is deleted"),
            count > 5,
            "{told:?}"
        );
        // A start that ends before anything is saved doesn't push out the others.
        folder.file().restore(&program, &mut machine(&program));
        assert_eq!(folder.list(), names);

        save(&mut file, &values);
        assert_eq!(fs::read_to_string(&kept).unwrap(), content);
        assert!(fs::read(folder.path()).unwrap().starts_with(b"PLCR"));
        assert_eq!(folder.list(), names);
    }
}

/// A folder with the name of the file can't be linked, copied or replaced.
#[test]
fn nothing_is_overwritten_when_the_old_file_can_not_be_kept() {
    let folder = Folder::new();
    let program = counting(1, 0);
    let (desk, bench) = Bench::new(&program, State::Run);
    let values = desk.values(&bench).unwrap();
    // The folder is there, but no file with another name can be made in it.
    let long = folder.0.join("x".repeat(250));
    fs::write(&long, "important").unwrap();
    let mut file = RetainFile::new(long.clone(), "Test".to_string());
    let (_, told) = file.restore(&program, &mut machine(&program));
    assert!(
        told.events[0]
            .1
            .contains("Nothing is saved before that works"),
        "{told:?}"
    );
    let told = file.save(&values, Occasion::Often, Instant::now());
    assert!(told.is_failed);
    assert!(
        told.events[0]
            .1
            .contains("not saved: The file can't be kept"),
        "{told:?}"
    );
    assert_eq!(fs::read_to_string(&long).unwrap(), "important");
}

#[test]
fn values_that_the_program_does_not_have_any_more_are_kept() {
    let folder = Folder::new();
    let (first, second) = (counting(1, 0), motors(&[], true));
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    n.var("a", int, NONE);
    let without = artifact(n, "src/a.st", |b, _| {
        b.op(Op::Ret);
    });
    for third in [second, without] {
        let (desk, bench) = Bench::new(&first, State::Run);
        desk.write(&bench, "Main.Kept", &json!(4711)).unwrap();
        let mut file = folder.file();
        save(&mut file, &desk.values(&bench).unwrap());
        let good = fs::read(folder.path()).unwrap();
        desk.change(&bench, &third).unwrap();
        let values = desk.values(&bench).unwrap();
        let told = file.save(&values, Occasion::Often, Instant::now());
        let [(Severity::Warn, text)] = &told.events[..] else {
            panic!("{told:?}")
        };
        assert!(
            text.contains("3 variables (Main.Count, Main.Kept, Main.t)"),
            "{text}"
        );
        let kept = folder.0.join(folder.list().last().unwrap());
        assert!(text.contains(&kept.display().to_string()), "{text}");
        assert_eq!(fs::read(&kept).unwrap(), good);
        // Told once, and the way back doesn't lose them either.
        save(&mut file, &desk.values(&bench).unwrap());
        desk.change(&bench, &first).unwrap();
        file.save(
            &desk.values(&bench).unwrap(),
            Occasion::Often,
            Instant::now(),
        );
        assert_eq!(fs::read(&kept).unwrap(), good);
        fs::remove_file(kept).unwrap();
    }
}

#[test]
fn a_file_of_another_project_is_used_and_kept_and_told() {
    let folder = Folder::new();
    let program = counting(1, 0);
    let (desk, bench) = Bench::new(&program, State::Run);
    desk.write(&bench, "Main.Kept", &json!(5)).unwrap();
    let mut other = RetainFile::new(folder.path(), "Press \"2\"".to_string());
    save(&mut other, &desk.values(&bench).unwrap());
    let (report, told) = folder.file().restore(&program, &mut machine(&program));
    assert_eq!(report.unwrap().kept, 6);
    let [(Severity::Warn, text)] = &told.events[..] else {
        panic!("{told:?}")
    };
    let expected = "is from the project \"Press \\\"2\\\"\", and this is \"Test\". Retained";
    assert!(text.contains(expected), "{text}");
    assert!(text.contains("The file is kept as "), "{text}");
}

/// The program time and the times in timers change in every scan.
#[test]
fn a_time_alone_is_saved_once_a_minute_and_on_the_last_occasion() {
    let folder = Folder::new();
    let mut file = folder.file();
    let (desk, bench) = Bench::new(&motors(&[], true), State::Run);
    let start = Instant::now();
    let mut time_in_file = |occasion, seconds: u64| {
        bench.turn();
        let values = desk.values(&bench).unwrap();
        let told = file.save(&values, occasion, start + Duration::from_secs(seconds));
        assert_eq!(told, Told::default());
        let mut machine = machine(&values.artifact);
        folder
            .file()
            .restore(&values.artifact, &mut machine)
            .0
            .unwrap();
        (machine.now_ns(), values.now_ns)
    };
    let (first, now) = time_in_file(Occasion::Often, 0);
    assert_eq!(first, now);
    assert_eq!(time_in_file(Occasion::Often, 59).0, first);
    let (second, now) = time_in_file(Occasion::Often, 60);
    assert_eq!(second, now);
    assert_eq!(time_in_file(Occasion::Often, 119).0, second);
    let (last, now) = time_in_file(Occasion::Last, 119);
    assert_eq!(last, now);
}

#[test]
fn a_failing_disk_is_told_at_first_and_at_the_end_and_when_it_works_again() {
    let folder = Folder::new();
    let missing = folder.0.join("missing");
    let mut file = RetainFile::new(missing.join("retain.bin"), "Test".to_string());
    let (desk, bench) = Bench::new(&counting(1, 0), State::Stop);
    let values = desk.values(&bench).unwrap();
    let mut told = |occasion| {
        let told = file.save(&values, occasion, Instant::now());
        let texts: Vec<_> = told.events.into_iter().map(|(_, text)| text).collect();
        (told.is_failed, texts.join("; "))
    };
    let (is_failed, text) = told(Occasion::Often);
    assert!(
        is_failed && text.contains("are not saved: cannot write"),
        "{text}"
    );
    assert_eq!(told(Occasion::Often), (true, String::new()));
    assert_eq!(told(Occasion::Last), (true, text));
    fs::create_dir(&missing).unwrap();
    let (is_failed, text) = told(Occasion::Often);
    assert!(!is_failed && text.contains("saved again in"), "{text}");
    assert!(missing.join("retain.bin").exists());
    assert_eq!(told(Occasion::Last), (false, String::new()));
}

/// A `retain.bin` written by the pre-frame version (`origin/main`, commit `6799723`) for the
/// program in [`retain_file_matches_pre_frame_version`] after 5 scans of 10 ms with
/// `Main.Count = 42`, `Main.Label = 'pre-1.1'`, and `Main.Watch` running.
const PRE_FRAME_RETAIN: &[u8] = &[
    80, 76, 67, 82, 3, 0, 8, 0, 84, 101, 115, 116, 95, 80, 76, 67, 250, 0, 0, 0, 0, 90, 98, 2, 0,
    0, 0, 0, 244, 0, 0, 0, 7, 0, 0, 0, 0, 9, 1, 12, 0, 0, 0, 15, 3, 3, 0, 0, 0, 84, 79, 78, 1, 32,
    0, 0, 0, 6, 0, 0, 0, 2, 0, 0, 0, 73, 78, 2, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 0, 0, 0, 80, 84, 3,
    0, 0, 0, 0, 8, 0, 0, 0, 2, 1, 0, 0, 0, 81, 2, 0, 0, 0, 0, 1, 0, 0, 0, 4, 2, 0, 0, 0, 69, 84, 3,
    0, 0, 0, 0, 16, 0, 0, 0, 4, 3, 0, 0, 0, 36, 73, 78, 2, 0, 0, 0, 0, 2, 0, 0, 0, 8, 5, 0, 0, 0,
    36, 84, 73, 77, 69, 3, 0, 0, 0, 0, 24, 0, 0, 0, 24, 0, 7, 3, 4, 0, 0, 0, 77, 97, 105, 110, 2,
    0, 0, 0, 0, 4, 0, 0, 0, 5, 0, 0, 0, 67, 111, 117, 110, 116, 0, 0, 0, 0, 0, 192, 0, 0, 0, 1, 5,
    0, 0, 0, 76, 97, 98, 101, 108, 1, 0, 0, 0, 0, 196, 0, 0, 0, 1, 5, 0, 0, 0, 87, 97, 116, 99,
    104, 4, 0, 0, 0, 0, 216, 0, 0, 0, 1, 3, 0, 0, 0, 79, 117, 116, 5, 0, 0, 0, 0, 248, 0, 0, 0, 0,
    1, 0, 0, 0, 4, 0, 0, 0, 77, 97, 105, 110, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 42, 0, 0, 0, 7, 112,
    114, 101, 45, 49, 46, 49, 0, 0, 0, 0, 0, 1, 0, 160, 184, 48, 70, 3, 0, 0, 0, 0, 90, 98, 2, 0,
    0, 0, 0, 1, 0, 90, 98, 2, 0, 0, 0, 0, 133, 233, 107, 22,
];

#[test]
fn retain_file_matches_pre_frame_version() {
    let source = r#"
FUNCTION Helper : INT
    VAR_INPUT x : INT; END_VAR
    VAR local_buf : ARRAY[1..16] OF DINT; END_VAR
    local_buf[1] := x * 2;
    Helper := DINT_TO_INT(local_buf[1]);
END_FUNCTION

PROGRAM Main
    VAR RETAIN
        Count : DINT;
        Label : STRING[12];
        Watch : TON;
    END_VAR
    VAR
        Out : INT;
    END_VAR
    Out := Helper(DINT_TO_INT(Count));
    Watch(IN := TRUE, PT := T#1h);
END_PROGRAM
"#;
    let files = [plc_lang::SourceFile {
        path: "src/main.st".to_string(),
        text: source.as_bytes().to_vec(),
    }];
    let out = plc_lang::compile(&files, &plc_lang::Limits::default());
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let program = out.artifact.unwrap();

    // 1. Read a retain file written by the pre-frame version with this one.
    let folder = Folder::new();
    fs::write(folder.path(), PRE_FRAME_RETAIN).unwrap();
    let mut restored = machine(&program);
    let (report, told) =
        RetainFile::new(folder.path(), "Test_PLC".to_string()).restore(&program, &mut restored);
    assert_eq!(
        report,
        Some(ChangeReport {
            kept: 6,
            ..ChangeReport::default()
        })
    );
    assert_eq!(told.events.len(), 1, "{told:?}");
    assert_eq!(told.events[0].0, Severity::Info, "{told:?}");

    let read = |m: &Machine, path: &str| {
        let leaf = program.symbols.find(path).unwrap();
        program.symbols.read(&leaf, m.data()).unwrap()
    };
    assert_eq!(read(&restored, "Main.Count"), Value::Int(42));
    assert_eq!(
        read(&restored, "Main.Label"),
        Value::Text(b"pre-1.1".to_vec())
    );
    assert_eq!(read(&restored, "Main.Watch.ET"), Value::Time(40_000_000));
    assert_eq!(restored.now_ns(), 40_000_000);

    // 2. Write a retain file with this version for the same state. It differs in the version, the
    // length of the symbols and their empty list of types with a number, and in nothing else.
    let values = Values {
        generation: 1,
        artifact: program.clone(),
        cycle: 5,
        runs: true,
        now_ns: restored.now_ns(),
        data: restored.data().to_vec(),
    };
    let written_path = folder.0.join("written.bin");
    let mut out_file = RetainFile::new(written_path.clone(), "Test_PLC".to_string());
    assert_eq!(
        out_file.save(&values, Occasion::Last, Instant::now()),
        Told::default()
    );
    let written = fs::read(&written_path).unwrap();
    let symbols = program.symbols.encode();
    let found = written.windows(symbols.len()).position(|w| w == symbols);
    let (start, end) = (found.unwrap(), found.unwrap() + symbols.len());
    let mut old = written[..start - 4].to_vec();
    old[4] = 3;
    old.extend((symbols.len() as u32 - 4).to_le_bytes());
    old.extend(&symbols[..symbols.len() - 4]);
    old.extend(&written[end..written.len() - 4]);
    old.extend(crc32(&old).to_le_bytes());
    assert_eq!(old, PRE_FRAME_RETAIN);

    // Restored timer continues cleanly across further scans.
    let mut io = plc_vm::IoBytes::default();
    restored.scan(10_000_000, &mut io).unwrap();
    restored.scan(10_000_000, &mut io).unwrap();
    assert_eq!(read(&restored, "Main.Watch.ET"), Value::Time(50_000_000));
    assert_eq!(read(&restored, "Main.Out"), Value::Int(84));
}
