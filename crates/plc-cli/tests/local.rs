//! The commands that need no PLC, run through the real binary.

mod common;

use std::fs;
use std::path::Path;

use common::{plcctl, Folder, FAILING, PASSING, SOURCE};

#[test]
fn check_accepts_a_good_project() {
    let project = Folder::project();
    let run = plcctl(&["check", project.arg()]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert!(run.stdout.starts_with("ok: Demo: "), "{}", run.stdout);
    let json = plcctl(&["check", project.arg(), "--json"]).json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["problems"], serde_json::json!([]));
}

#[test]
fn check_names_file_line_and_code() {
    let project = Folder::project();
    project.write("src/main.st", "PROGRAM Main\n    Nope := 1;\nEND_PROGRAM\n");
    // In another file, and the check goes on after an error.
    project.write(
        "src/pump.st",
        "FUNCTION_BLOCK Pump\nVAR a : INT; END_VAR\n    a := TRUE;\nEND_FUNCTION_BLOCK\n",
    );
    let run = plcctl(&["check", project.arg()]);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    let lines: Vec<_> = run.stderr.lines().filter(|l| l.contains(": [E")).collect();
    assert_eq!(lines.len(), 2, "{}", run.stderr);
    assert!(
        lines[0].starts_with("src/main.st:2:5: [E0301] "),
        "{lines:?}"
    );
    assert!(lines[1].starts_with("src/pump.st:3:10: [E"), "{lines:?}");

    let run = plcctl(&["--json", "check", project.arg()]);
    assert_eq!(run.code, 1);
    let json = run.json();
    assert_eq!(json["ok"], false);
    assert!(json["error"].as_str().unwrap().contains("has errors"));
    let problem = &json["problems"][0];
    assert_eq!(problem["severity"], "error");
    assert_eq!(problem["file"], "src/main.st");
    assert_eq!(problem["line"], 2);
    assert_eq!(problem["column"], 5);
    assert_eq!(problem["code"], "E0301");
}

#[test]
fn check_gives_help_and_warnings() {
    let project = Folder::project();
    let source = SOURCE.replace("Count + 1", "Cuont + 1");
    project.write("src/main.st", &source);
    let run = plcctl(&["check", project.arg()]);
    assert!(run.stderr.contains("\n    help: "), "{}", run.stderr);
    let json = plcctl(&["check", project.arg(), "--json"]).json();
    let help = json["problems"][0]["help"].as_str().unwrap();
    assert!(help.contains("Count"), "{help}");

    let source = SOURCE.replace("Count : INT;", "Count : INT; Spare : TON;");
    project.write("src/main.st", &source);
    let run = plcctl(&["check", project.arg()]);
    assert_eq!(run.code, 0);
    let text = "src/main.st:3:18: [W0102] warning: ";
    assert!(run.stderr.starts_with(text), "{}", run.stderr);
}

#[test]
fn check_reports_project_files_and_a_missing_folder() {
    let project = Folder::project();
    project.write("machine.toml", "[plc]\nname = \"a\"\nspeed = 1\n");
    let run = plcctl(&["check", project.arg()]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.starts_with("machine.toml:3: [E0001] "),
        "{}",
        run.stderr
    );

    let nowhere = project.path().join("nowhere");
    let run = plcctl(&["check", nowhere.to_str().unwrap()]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("machine.toml: [E0001] file not found"));
}

#[test]
fn a_shared_tag_address_is_a_warning() {
    let project = Folder::project();
    let tag = |name: &str, address: &str| {
        format!("[[tags]]\nname = \"{name}\"\naddress = \"{address}\"\ntype = \"BOOL\"\n")
    };
    project.write("tags.toml", &(tag("A", "%IX0.0") + &tag("B", "ix0.0")));
    let run = plcctl(&["check", project.arg()]);
    assert_eq!(run.code, 0);
    assert_eq!(
        run.stderr,
        "tags.toml:6: [W0001] warning: tags \"A\" and \"B\" both use %IX0.0\n"
    );
    let json = plcctl(&["check", project.arg(), "--json"]).json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["problems"][0]["severity"], "warning");
    assert_eq!(json["problems"][0]["line"], 6);
}

#[test]
fn a_tag_that_does_not_fit_its_variable_is_a_warning() {
    let project = Folder::project();
    let source = "TYPE Step : (Off, On); END_TYPE
TYPE Motor : STRUCT Speed : REAL; END_STRUCT; END_TYPE
PROGRAM Main
VAR
    Count : INT; Mode : Step; Name : STRING[9]; Pump : Motor; List : ARRAY[1..3] OF Motor;
END_VAR
    Count := 1;
END_PROGRAM
";
    project.write("src/main.st", source);
    for (name, ty, warning, help) in [
        ("Main.Count", "INT", "", ""),
        ("main.pump.speed", "REAL", "", ""),
        ("Main.List[3].Speed", "REAL", "", ""),
        ("Main.Mode", "STRING", "", ""),
        ("Main.Name", "STRING", "", ""),
        (
            "Main.Count",
            "DINT",
            "is DINT, but the variable is INT",
            "write type = \"INT\"",
        ),
        (
            "Main.Pump",
            "REAL",
            "a variable of type Motor",
            "only its parts have a value",
        ),
        (
            "Main.Cuont",
            "INT",
            "there is no variable Main.Cuont",
            "did you mean Main.Count?",
        ),
        (
            "Count",
            "INT",
            "there is no variable Count",
            "did you mean Main.Count?",
        ),
        (
            "Main.Pumpe.Speed",
            "REAL",
            "no variable",
            "did you mean Main.Pump.Speed?",
        ),
        (
            "Main.List[2].Sped",
            "REAL",
            "no variable",
            "did you mean Main.List[2].Speed?",
        ),
        (
            "Pumpe.Speed",
            "REAL",
            "no variable",
            "did you mean Main.Pump.Speed?",
        ),
        (
            "Mian.Count",
            "INT",
            "no variable",
            "did you mean Main.Count?",
        ),
        ("Main.List[4].Speed", "REAL", "no variable", ""),
        ("Pressure", "REAL", "no variable", ""),
    ] {
        let tag = format!("# A comment\n\n[[tags]]\ntype = \"{ty}\"\nname = \"{name}\"\n");
        project.write("tags.toml", &tag);
        let run = plcctl(&["check", project.arg(), "--json"]);
        assert_eq!(run.code, 0, "{name}: {}", run.stderr);
        let problems = &run.json()["problems"];
        if warning.is_empty() {
            assert_eq!(*problems, serde_json::json!([]), "{name}");
            continue;
        }
        let problem = &problems[0];
        assert_eq!(problem["code"], "W0002");
        assert_eq!(problem["severity"], "warning");
        assert_eq!(
            (&problem["file"], &problem["line"]),
            (&"tags.toml".into(), &5.into())
        );
        let message = problem["message"].as_str().unwrap();
        assert!(message.contains(warning), "{message}");
        assert_eq!(problem["help"].as_str().unwrap_or(""), help, "{name}");
    }
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn building_twice_gives_the_same_bytes() {
    let project = Folder::project();
    let artifact = project.path().join("build").join("program.plcb");
    let run = plcctl(&["build", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let first = fs::read(&artifact).unwrap();
    assert_eq!(run.json()["bytes"], first.len());
    assert_eq!(plcctl(&["build", project.arg()]).code, 0);
    assert_eq!(fs::read(&artifact).unwrap(), first);
    assert!(first.starts_with(b"PLCB"));
    // No temporary file stays behind.
    assert_eq!(files_in(&project.path().join("build")), ["program.plcb"]);
}

/// git can give the same commit other line ends on another PC.
#[test]
fn line_ends_make_no_other_program() {
    let build = |source: &str| {
        let project = Folder::project();
        project.write("src/main.st", source);
        let run = plcctl(&["build", project.arg()]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        fs::read(project.path().join("build/program.plcb")).unwrap()
    };
    let source = SOURCE.replace("    Edge(", "    (* two\n lines *) Edge(");
    let bytes = build(&source);
    assert!(bytes == build(&source.replace('\n', "\r\n")));
    assert!(bytes != build(&source.replace("two", "2")));
}

#[test]
fn a_failed_build_writes_nothing() {
    let project = Folder::project();
    project.write("src/main.st", "oops");
    assert_eq!(plcctl(&["build", project.arg()]).code, 1);
    assert!(!project.path().join("build").exists());

    // `build` is a file, so the folder can't be made.
    project.write("src/main.st", SOURCE);
    project.write("build", "");
    let run = plcctl(&["build", project.arg(), "--json"]);
    assert_eq!(run.code, 1);
    assert!(run.json()["error"]
        .as_str()
        .unwrap()
        .contains("cannot write"));
}

#[test]
fn test_runs_the_files_in_name_order() {
    let project = Folder::project();
    project.write("tests/b.toml", PASSING);
    project.write("tests/a.toml", PASSING);
    project.write("tests/notes.txt", "not a test");
    let run = plcctl(&["test", project.arg()]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stdout);
    assert_eq!(
        run.stdout,
        "PASS  tests/a.toml: follows the input (1 ms)\n\
         PASS  tests/b.toml: follows the input (1 ms)\n\
         2 passed, 0 failed\n"
    );
}

#[test]
fn test_shows_what_failed_and_runs_the_other_files() {
    let project = Folder::tested();
    project.write("tests/a.toml", FAILING);
    project.write(
        "tests/b.toml",
        "name = \"x\"\n[[step]]\nrun_ms = -1\n\
         expect = { \"Main.Count\" = 0 }\n",
    );
    let run = plcctl(&["test", project.arg()]);
    assert_eq!(run.code, 1);
    let expected = "FAIL  tests/a.toml: wrong on purpose (5 ms)\n      \
                    tests/a.toml:4: step 1: %QX0.0 is false, expected true\n\
                    FAIL  tests/b.toml: not run\n      \
                    tests/b.toml:3: [E0002] run_ms is -1, it must be 0 to 3600000\n\
                    PASS  tests/follow.toml: follows the input (1 ms)\n\
                    1 passed, 2 failed\n";
    assert_eq!(run.stdout, expected);
    assert!(run.stderr.contains("2 of 3 scenario files failed"));

    let json = plcctl(&["test", project.arg(), "--json"]).json();
    assert_eq!(json["ok"], false);
    assert_eq!(json["problems"][0]["file"], "tests/b.toml");
    let failed = &json["scenarios"][0];
    assert_eq!(failed["passed"], false);
    assert_eq!(failed["simulated_ms"], 5.0);
    assert_eq!(
        failed["failures"][0],
        serde_json::json!({
            "step": 1, "line": 4, "target": "%QX0.0", "expected": true, "actual": false
        })
    );
    assert_eq!(json["scenarios"][1]["passed"], true);
}

#[test]
fn test_without_tests_fails() {
    let project = Folder::project();
    for folder_exists in [false, true] {
        if folder_exists {
            project.write("tests/readme.md", "");
        }
        let run = plcctl(&["test", project.arg()]);
        assert_eq!(run.code, 1);
        assert!(run.stderr.contains("no tests: "), "{}", run.stderr);
        assert_eq!(
            plcctl(&["test", project.arg(), "--json"]).json()["ok"],
            false
        );
    }
}

#[test]
fn test_stops_on_a_project_that_does_not_compile() {
    let project = Folder::tested();
    project.write("src/main.st", "oops");
    let run = plcctl(&["test", project.arg(), "--json"]);
    assert_eq!(run.code, 1);
    assert_eq!(run.json()["problems"][0]["file"], "src/main.st");
}

#[test]
fn wrong_usage_is_exit_code_2() {
    let cases: [&[&str]; 11] = [
        &[],
        &["nothing"],
        &["check"],
        &["set", "Count"],
        &["unforce"],
        &["unforce", "IX0.0", "--all"],
        &["force", "IX9.0", "1"],
        &["force", "IW1", "1"],
        &["deploy", ".", "--plan", "--skip-tests"],
        &["trace", "--csv", "--rearm"],
        &["status", "--port", "1"],
    ];
    for args in cases {
        let run = plcctl(args);
        assert_eq!((run.code, run.stdout.as_str()), (2, ""), "{args:?}");
        assert!(!run.stderr.is_empty(), "{args:?}");

        let mut with_json = args.to_vec();
        with_json.push("--json");
        let run = plcctl(&with_json);
        assert_eq!(run.code, 2, "{args:?}");
        assert_eq!(run.json()["ok"], false, "{args:?}");
    }
}

#[test]
fn help_and_version() {
    let run = plcctl(&["--help"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("deploy"));
    let run = plcctl(&["--version", "--json"]);
    assert_eq!(run.code, 0);
    assert!(run.json()["help"].as_str().unwrap().starts_with("plcctl "));
}

#[test]
fn the_examples_pass_their_tests() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut tested = 0;
    for entry in fs::read_dir(examples).unwrap() {
        let dir = entry.unwrap().path();
        let run = plcctl(&["test", dir.to_str().unwrap()]);
        assert_eq!(
            run.code,
            0,
            "{}\n{}{}",
            dir.display(),
            run.stdout,
            run.stderr
        );
        assert_eq!(run.stderr, "", "{}", dir.display());
        tested += 1;
    }
    assert!(tested >= 2);
}

// R-2.1.1
#[test]
fn all_files_in_src_are_one_program() {
    let project = Folder::project();
    let source = SOURCE.replace("Edge : R_TRIG;", "Edge : PartEdge;");
    project.write("src/main.st", &source);
    let run = plcctl(&["check", project.arg()]);
    assert!(run.stderr.contains("PartEdge"), "{}", run.stderr);
    // The type is in one more file, in a folder inside another one.
    project.write(
        "src/blocks/edges/part.ST",
        "FUNCTION_BLOCK PartEdge VAR_INPUT CLK : BOOL; END_VAR VAR_OUTPUT Q : BOOL; END_VAR
         VAR Inside : R_TRIG; END_VAR
         Inside(CLK := CLK); Q := Inside.Q; END_FUNCTION_BLOCK",
    );
    // These don't belong to it.
    for name in [
        "src/notes.txt",
        "src/old.st.bak",
        "other/part.st",
        "part.st",
    ] {
        project.write(name, "this is no program");
    }
    project.write("tests/a.toml", PASSING);
    let run = plcctl(&["test", project.arg()]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stdout);
}

// R-2.1.4
#[test]
fn a_project_needs_a_program_in_src() {
    let project = Folder::empty();
    project.write("machine.toml", common::MACHINE);
    project.write("src/notes.txt", "");
    let run = plcctl(&["check", project.arg()]);
    assert_eq!(run.code, 1);
    let text = "src: [E0001] there is no .st file in this folder";
    assert!(run.stderr.starts_with(text), "{}", run.stderr);
    // As it was in phase 1.
    project.write("main.st", "%QX0.0 := TRUE;");
    let run = plcctl(&["check", project.arg()]);
    assert_eq!(run.code, 1);
    let text = "main.st: [E0001] the program belongs in the folder src now: move this file to \
                src/main.st";
    assert!(run.stderr.starts_with(text), "{}", run.stderr);
}

/// The code of the only problem, or nothing when all is well.
fn code_of(project: &Folder) -> String {
    let json = plcctl(&["check", project.arg(), "--json"]).json();
    let problems = json["problems"].as_array().unwrap();
    assert!(problems.len() < 2, "{json}");
    problems.first().map_or(String::new(), |p| {
        let line = p["line"].as_u64().unwrap();
        format!("{} {line}", p["code"].as_str().unwrap())
    })
}

// R-12.2.1
#[test]
fn the_memory_of_a_program_has_a_limit() {
    let project = Folder::project();
    let code = |limit: &str, kib: usize| {
        project.write("machine.toml", &format!("{}{limit}", common::MACHINE));
        // The other variables and the inputs and outputs stand in the last KiB.
        let array = format!("Large : ARRAY[1..{}] OF BYTE;", kib * 1024 - 1024);
        let source = SOURCE.replace("Edge : R_TRIG;", &format!("Edge : R_TRIG; {array}"));
        project.write("src/main.st", &source);
        code_of(&project)
    };
    for (limit, kib) in [("", 1_024), ("64", 64), ("16384", 16_384)] {
        let line = match limit {
            "" => String::new(),
            limit => format!("[limits]\nmemory_kib = {limit}\n"),
        };
        assert_eq!(code(&line, kib), "", "{limit}");
        assert!(code(&line, kib + 1).starts_with("E0603 "), "{limit}");
    }
    for limit in ["63", "16385"] {
        let line = format!("[limits]\nmemory_kib = {limit}\n");
        assert_eq!(code(&line, 64), "E0001 5", "{limit}");
    }
}

// R-12.2.2
#[test]
fn a_scan_has_a_limit_of_steps() {
    let project = Folder::project();
    let run = |limit: &str, passes: u32| {
        project.write("machine.toml", &format!("{}{limit}", common::MACHINE));
        let source = "PROGRAM Main
VAR i, Sum : DINT; END_VAR
    FOR i := 1 TO PASSES DO Sum := Sum + i; END_FOR;
END_PROGRAM";
        project.write(
            "src/main.st",
            &source.replace("PASSES", &passes.to_string()),
        );
        let text = "name = \"one scan\"\n[[step]]\nexpect = { \"%QX0.0\" = false }\n";
        project.write("tests/a.toml", text);
        let run = plcctl(&["test", project.arg()]);
        format!("{}{}", run.stdout, run.stderr)
    };
    let of = |steps: &str| format!("[limits]\nsteps_per_scan = {steps}\n");
    let text = "F0004: the program took too many steps in one scan, at src/main.st:3 in Main";
    // A pass takes some more steps than its 4 operations. How many isn't promised.
    for (limit, few, many) in [
        (String::new(), 50_000, 1_000_000),
        (of("1000"), 50, 1_000),
        (of("100000000"), 1_000_000, 100_000_000),
    ] {
        let good = run(&limit, few);
        assert!(good.contains("1 passed, 0 failed"), "{limit}: {good}");
        let bad = run(&limit, many);
        assert!(bad.contains(text), "{limit}: {bad}");
    }
    for limit in ["999", "100000001"] {
        let refused = run(&of(limit), 1);
        assert!(refused.contains("machine.toml:5: [E0001] "), "{refused}");
    }
}

#[test]
fn explain_describes_every_code_and_refuses_unknown_ones() {
    let run = plcctl(&["explain", "E0401"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert!(
        run.stdout
            .starts_with("E0401 (error): a value of the wrong type\n"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.lines().count() > 3, "{}", run.stdout);

    // Case-insensitive and JSON output.
    let run = plcctl(&["explain", "w0102", "--json"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let json = run.json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["code"], "W0102");
    assert_eq!(json["kind"], "warning");
    assert_eq!(json["summary"], "an instance that is never called");
    assert!(!json["explanation"].as_str().unwrap().trim().is_empty());

    // Project, runtime fault and retired codes.
    for (code, kind) in [
        ("E0001", "error"),
        ("E0002", "error"),
        ("W0001", "warning"),
        ("W0002", "warning"),
        ("F0001", "fault"),
        ("F0005", "fault"),
        ("E0304", "retired"),
        ("E0504", "retired"),
    ] {
        let run = plcctl(&["explain", code, "--json"]);
        assert_eq!(run.code, 0, "{code}: {}", run.stderr);
        let json = run.json();
        assert_eq!(json["ok"], true, "{code}");
        assert_eq!(json["code"], code);
        assert_eq!(json["kind"], kind, "{code}");
        assert!(
            !json["explanation"].as_str().unwrap().trim().is_empty(),
            "{code}"
        );
    }

    // Unknown code fails with exit code 1.
    let run = plcctl(&["explain", "E9999"]);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    assert!(run.stderr.contains("E9999"), "{}", run.stderr);

    let run = plcctl(&["explain", "E9999", "--json"]);
    assert_eq!(run.code, 1);
    let json = run.json();
    assert_eq!(json["ok"], false);
    assert!(json["error"].as_str().unwrap().contains("E9999"));
}

#[test]
fn fmt_checks_formats_and_refuses_syntax_errors() {
    let project = Folder::tested();
    let messy = "program Main\nvar\nCount:int;\nend_var\n// keep comment\nif %ix0.0 then Count:=Count+1;%qx0.0:=true;else %qx0.0:=false;end_if;\nend_program\n";
    project.write("src/main.st", messy);

    // --check reports the unformatted file without modifying it.
    let run = plcctl(&["fmt", project.arg(), "--check", "--json"]);
    assert_eq!(run.code, 1);
    let json = run.json();
    assert_eq!(json["ok"], false);
    assert_eq!(json["check"], true);
    assert_eq!(json["checked"], 1);
    assert_eq!(json["changed"], serde_json::json!(["src/main.st"]));
    assert_eq!(
        std::fs::read_to_string(project.path().join("src/main.st")).unwrap(),
        messy
    );

    // Format in place, then --check passes and scenarios still pass.
    let run = plcctl(&["fmt", project.arg(), "--json"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let json = run.json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["check"], false);
    assert_eq!(json["changed"], serde_json::json!(["src/main.st"]));

    let formatted = std::fs::read_to_string(project.path().join("src/main.st")).unwrap();
    assert!(formatted.contains("PROGRAM Main"), "{formatted}");
    assert!(formatted.contains("// keep comment"), "{formatted}");

    // Second run is a no-op and --check passes.
    let run = plcctl(&["fmt", project.arg(), "--check", "--json"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert_eq!(run.json()["changed"], serde_json::json!([]));

    let run = plcctl(&["test", project.arg()]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stdout);

    // Syntax errors are refused without overwriting the file.
    let broken = "PROGRAM Main\nVAR\n    x : ;\nEND_VAR\nEND_PROGRAM\n";
    project.write("src/main.st", broken);
    let run = plcctl(&["fmt", project.arg(), "--json"]);
    assert_eq!(run.code, 1);
    let json = run.json();
    assert_eq!(json["ok"], false);
    assert!(!json["problems"].as_array().unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(project.path().join("src/main.st")).unwrap(),
        broken
    );
}

#[test]
fn multi_task_project_checks_builds_and_tests_and_reports_task_mismatches() {
    let project = Folder::empty();
    project.write(
        "machine.toml",
        r#"[plc]
name = "Multi"
scan_period_us = 1000

[[tasks]]
name = "fast"
every_ms = 1
programs = ["Fast"]

[[tasks]]
name = "slow"
every_ms = 5
programs = ["Slow"]
"#,
    );
    project.write(
        "src/fast.st",
        r#"PROGRAM Fast
VAR
    Ticks : DINT;
    Out AT %QX0.0 : BOOL;
END_VAR
    Ticks := Ticks + 1;
    Out := %IX0.0;
END_PROGRAM
"#,
    );
    project.write(
        "src/slow.st",
        r#"PROGRAM Slow
VAR
    Runs : DINT;
    SlowOut AT %QX0.1 : BOOL;
END_VAR
    Runs := Runs + 1;
    SlowOut := Runs >= 2;
END_PROGRAM
"#,
    );
    project.write(
        "tests/tasks.toml",
        r#"name = "fast and slow tasks"

[[step]]
set = { "%IX0.0" = true }
run_ms = 4
expect = { "Fast.Ticks" = 4, "%QX0.0" = true, "Slow.Runs" = 1, "%QX0.1" = false }

[[step]]
run_ms = 2
expect = { "Fast.Ticks" = 6, "Slow.Runs" = 2, "%QX0.1" = true }
"#,
    );

    let run = plcctl(&["check", project.arg()]);
    assert_eq!(
        (run.code, run.stderr.as_str()),
        (0, ""),
        "{}{}",
        run.stdout,
        run.stderr
    );

    let run = plcctl(&["build", project.arg()]);
    assert_eq!(
        (run.code, run.stderr.as_str()),
        (0, ""),
        "{}{}",
        run.stdout,
        run.stderr
    );
    assert!(project.path().join("build/program.plcb").is_file());

    let run = plcctl(&["test", project.arg()]);
    assert_eq!(
        (run.code, run.stderr.as_str()),
        (0, ""),
        "{}{}",
        run.stdout,
        run.stderr
    );

    // Unknown or missing PROGRAM in [[tasks]] is E0001 with machine.toml line number (R-16.1.4).
    project.write(
        "machine.toml",
        r#"[plc]
name = "Multi"
scan_period_us = 1000

[[tasks]]
name = "fast"
every_ms = 1
programs = ["Fast", "Ghost"]
"#,
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 1);
    let problems = run.json()["problems"].as_array().unwrap().clone();
    assert!(
        problems.iter().any(|p| p["code"] == "E0001"
            && p["file"] == "machine.toml"
            && p["line"] == 8
            && p["message"].as_str().unwrap().contains("Ghost")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p["code"] == "E0001"
            && p["file"] == "machine.toml"
            && p["message"].as_str().unwrap().contains("Slow")),
        "{problems:?}"
    );
}
