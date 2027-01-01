//! Hardware-to-program and duplicate-output checks for `plcctl check`.

mod common;

use std::fs;
use std::path::Path;

use common::{plcctl, Folder};

fn rack_machine(slots: &str, extra: &str) -> String {
    format!(
        "[plc]\nname = \"Rig\"\nscan_period_us = 1000\nfieldbus = \"ethercat\"\n\n\
         [[rack.slots]]\nslot = 0\nmodule = \"IPC-CPU\"\n\n\
         [[rack.slots]]\nslot = 1\nmodule = \"EK1100\"\n\n\
         {slots}\n{extra}\n"
    )
}

const BASIC_SLOTS: &str = "[[rack.slots]]\nslot = 2\nmodule = \"EL1008\"\naddress_range = \"%IX0.0 .. %IX0.7\"\n\n\
                           [[rack.slots]]\nslot = 3\nmodule = \"EL2008\"\naddress_range = \"%QX0.0 .. %QX0.7\"\n";

const BASIC_ST: &str = "PROGRAM Main
VAR
    Start AT %IX0.0 : BOOL;
    Motor AT %QX0.0 : BOOL;
END_VAR
    IF Start THEN
        Motor := TRUE;
    ELSE
        Motor := FALSE;
    END_IF;
END_PROGRAM
";

#[test]
fn overlapping_terminal_address_ranges_are_rejected() {
    let project = Folder::empty();
    let slots = "[[rack.slots]]\nslot = 2\nmodule = \"EL1008\"\naddress_range = \"%IX0.0 .. %IX0.7\"\n\n\
                 [[rack.slots]]\nslot = 3\nmodule = \"EL1008\"\naddress_range = \"%IX0.4 .. %IX1.3\"\n\n\
                 [[rack.slots]]\nslot = 4\nmodule = \"EL2008\"\naddress_range = \"%QX0.0 .. %QX0.7\"\n";
    project.write("machine.toml", &rack_machine(slots, ""));
    project.write("src/main.st", BASIC_ST);

    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let json = run.json();
    assert_eq!(json["ok"], false);
    let problem = &json["problems"][0];
    assert_eq!(problem["code"], "E0001");
    assert_eq!(problem["file"], "machine.toml");
    assert!(
        problem["message"]
            .as_str()
            .unwrap()
            .contains("overlaps with slot 2"),
        "{problem}"
    );
}

#[test]
fn address_without_hardware_in_st_is_rejected() {
    let cases = [
        (
            "missing digital input byte",
            "PROGRAM Main\n    %QX0.0 := %IX1.0;\nEND_PROGRAM\n",
            "%IX1.0",
        ),
        (
            "missing digital output byte",
            "PROGRAM Main\n    %QX1.0 := %IX0.0;\nEND_PROGRAM\n",
            "%QX1.0",
        ),
        (
            "missing analog input",
            "PROGRAM Main\nVAR x : WORD; END_VAR\n    x := %IW64;\n    %QX0.0 := %IX0.0;\nEND_PROGRAM\n",
            "%IW64",
        ),
        (
            "missing analog output",
            "PROGRAM Main\n    %QW64 := WORD#10;\n    %QX0.0 := %IX0.0;\nEND_PROGRAM\n",
            "%QW64",
        ),
        (
            "missing encoder",
            "PROGRAM Main\nVAR p : DWORD; END_VAR\n    p := %ID80;\n    %QX0.0 := %IX0.0;\nEND_PROGRAM\n",
            "%ID80",
        ),
        (
            "unread AT binding without hardware",
            "PROGRAM Main\nVAR\n    Spare AT %IW64 : INT;\nEND_VAR\n    %QX0.0 := %IX0.0;\nEND_PROGRAM\n",
            "%IW64",
        ),
    ];

    for (label, source, expected_addr) in cases {
        let project = Folder::empty();
        project.write("machine.toml", &rack_machine(BASIC_SLOTS, ""));
        project.write("src/main.st", source);

        let run = plcctl(&["check", project.arg(), "--json"]);
        assert_eq!(run.code, 1, "{label}: {}", run.stdout);
        let json = run.json();
        assert_eq!(json["ok"], false, "{label}");
        let problems = json["problems"].as_array().unwrap();
        assert!(
            problems.iter().any(|p| p["code"] == "E0001"
                && p["severity"] == "error"
                && p["message"].as_str().unwrap().contains(expected_addr)),
            "{label}: {problems:?}"
        );
    }
}

/// The whole word is reported once, with the line of the call.
#[test]
fn an_output_without_hardware_as_var_in_out_is_rejected() {
    let project = Folder::empty();
    project.write("machine.toml", &rack_machine(BASIC_SLOTS, ""));
    project.write(
        "src/main.st",
        "FUNCTION Both
VAR_IN_OUT a : BOOL; b : WORD; END_VAR
    a := TRUE; b := 1;
END_FUNCTION
PROGRAM Main
VAR x : BOOL; END_VAR
    Both(x, %QW64);
    %QX0.0 := %IX0.0;
END_PROGRAM
",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let json = run.json();
    let problems = json["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    let message = problems[0]["message"].as_str().unwrap();
    assert!(
        message.starts_with("address %QW64 has no hardware"),
        "{message}"
    );
    assert_eq!(
        (&problems[0]["file"], &problems[0]["line"]),
        (&"src/main.st".into(), &7.into())
    );
}

#[test]
fn address_without_hardware_in_tags_and_safe_outputs_is_rejected() {
    // Tag references an AI channel that does not exist in the rack.
    let project = Folder::empty();
    project.write("machine.toml", &rack_machine(BASIC_SLOTS, ""));
    project.write("src/main.st", BASIC_ST);
    project.write(
        "tags.toml",
        "[[tags]]\nname = \"Tank.Pressure\"\naddress = \"%IW64\"\ntype = \"INT\"\n",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let json = run.json();
    let problem = &json["problems"][0];
    assert_eq!(problem["code"], "E0001");
    assert_eq!(problem["file"], "tags.toml");
    assert!(
        problem["message"].as_str().unwrap().contains("%IW64"),
        "{problem}"
    );

    // safe_outputs references an AQ channel that does not exist in the rack.
    let project = Folder::empty();
    project.write(
        "machine.toml",
        &rack_machine(BASIC_SLOTS, "[safe_outputs]\n\"%QW64\" = 0\n"),
    );
    project.write("src/main.st", BASIC_ST);
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let json = run.json();
    let problem = &json["problems"][0];
    assert_eq!(problem["code"], "E0001");
    assert_eq!(problem["file"], "machine.toml");
    assert!(
        problem["message"].as_str().unwrap().contains("%QW64"),
        "{problem}"
    );
}

#[test]
fn hardware_check_is_skipped_for_modbus_racks() {
    let project = Folder::empty();
    project.write(
        "machine.toml",
        "[plc]\nname = \"ModbusNode\"\nfieldbus = \"modbus\"\n\n\
         [[rack.slots]]\nslot = 0\nmodule = \"IPC-CPU\"\n\n\
         [[rack.slots]]\nslot = 1\nmodule = \"Modbus TCP\"\naddress_range = \"10.0.0.5:502\"\n",
    );
    project.write(
        "src/main.st",
        "PROGRAM Main\n    %QX0.0 := %IX0.0;\n    %QW64 := %IW64;\nEND_PROGRAM\n",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["problems"], serde_json::json!([]));
}

#[test]
fn unused_hardware_slot_emits_w0003_warning() {
    let project = Folder::empty();
    let slots = format!(
        "{BASIC_SLOTS}\n[[rack.slots]]\nslot = 4\nmodule = \"EL3004\"\naddress_range = \"%IW64 .. %IW70\"\n\n\
         [[rack.slots]]\nslot = 5\nmodule = \"EL5101\"\naddress_range = \"%ID80\"\n"
    );
    project.write("machine.toml", &rack_machine(&slots, ""));
    project.write("src/main.st", BASIC_ST);

    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let json = run.json();
    assert_eq!(json["ok"], true);
    let problems = json["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 2, "{problems:?}");
    for (problem, slot_text, module_text) in [
        (&problems[0], "slot 4", "EL3004"),
        (&problems[1], "slot 5", "EL5101"),
    ] {
        assert_eq!(problem["severity"], "warning");
        assert_eq!(problem["code"], "W0003");
        assert_eq!(problem["file"], "machine.toml");
        let msg = problem["message"].as_str().unwrap();
        assert!(
            msg.contains(slot_text) && msg.contains(module_text),
            "{msg}"
        );
    }

    // Referencing slot 4 in tags.toml clears its W0003 warning, leaving only slot 5.
    project.write(
        "tags.toml",
        "[[tags]]\nname = \"Tank.Temp\"\naddress = \"%IW64\"\ntype = \"INT\"\n",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let problems = run.json()["problems"].as_array().unwrap().clone();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0]["message"].as_str().unwrap().contains("EL5101"),
        "{problems:?}"
    );
}

#[test]
fn explain_supports_w0003() {
    let run = plcctl(&["explain", "W0003", "--json"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let json = run.json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["code"], "W0003");
    assert_eq!(json["kind"], "warning");
    assert!(!json["explanation"].as_str().unwrap().trim().is_empty());
}

#[test]
fn an_output_that_one_pou_writes_in_several_ways_is_no_problem() {
    for source in [
        "PROGRAM Main VAR Pump AT %QX0.0 : BOOL; END_VAR Pump := TRUE; %QX0.0 := FALSE; END_PROGRAM",
        "PROGRAM Main VAR A AT %QX0.0 : BOOL; B AT %QX0.0 : BOOL; END_VAR A := TRUE; B := FALSE; END_PROGRAM",
        // Clear a byte, and then set some bits.
        "PROGRAM Main VAR All AT %QB0 : BYTE; Valve AT %QX0.3 : BOOL; END_VAR All := 0; Valve := TRUE; END_PROGRAM",
        // Nothing calls `Old`, so it isn't in the program.
        "FUNCTION_BLOCK Old %QX0.0 := TRUE; END_FUNCTION_BLOCK PROGRAM Main %QX0.0 := FALSE; END_PROGRAM",
    ] {
        let project = Folder::project();
        project.write("src/main.st", source);
        let run = plcctl(&["check", project.arg(), "--json"]);
        assert_eq!(run.code, 0, "{source}: {}", run.stdout);
        assert_eq!(run.json()["problems"], serde_json::json!([]), "{source}");
    }
}

#[test]
fn an_output_that_two_pous_write_is_a_warning() {
    // One POU writes by global AT name, the other writes by raw address.
    let project = Folder::project();
    project.write(
        "src/main.st",
        "VAR_GLOBAL
    Motor AT %QX0.0 : BOOL;
END_VAR

FUNCTION_BLOCK Driver
    %QX0.0 := TRUE;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    D : Driver;
END_VAR
    D();
    Motor := FALSE;
END_PROGRAM
",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let problem = &run.json()["problems"][0];
    assert_eq!(problem["code"], "W0004");
    let msg = problem["message"].as_str().unwrap();
    assert!(
        msg.contains("%QX0.0") && msg.contains("Driver") && msg.contains("Main"),
        "{msg}"
    );

    // Output written via `=>` output argument in one POU and assignment in another.
    let project = Folder::project();
    project.write(
        "src/main.st",
        "FUNCTION_BLOCK Helper
VAR_OUTPUT
    Out : BOOL;
END_VAR
    Out := TRUE;
    %QX0.1 := TRUE;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    H : Helper;
END_VAR
    H(Out => %QX0.1);
END_PROGRAM
",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let problem = &run.json()["problems"][0];
    assert_eq!(problem["code"], "W0004");
    assert!(
        problem["message"].as_str().unwrap().contains("%QX0.1"),
        "{problem}"
    );
}

#[test]
fn writing_same_output_multiple_times_in_same_pou_is_allowed() {
    let project = Folder::empty();
    project.write("machine.toml", &rack_machine(BASIC_SLOTS, ""));
    project.write(
        "src/main.st",
        "VAR_GLOBAL
    GlobalOut AT %QX0.0 : BOOL;
END_VAR

PROGRAM Main
VAR
    Start AT %IX0.0 : BOOL;
    ReadOnlyAlias AT %QX0.0 : BOOL;
END_VAR
    IF Start THEN
        GlobalOut := TRUE;
    ELSIF ReadOnlyAlias THEN
        GlobalOut := FALSE;
    END_IF;
    IF NOT Start THEN
        %QX0.1 := FALSE;
    ELSE
        %QX0.1 := TRUE;
    END_IF;
END_PROGRAM
",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["problems"], serde_json::json!([]));

    // A local variable that shadows a global AT %Q... does not trigger a duplicate-output error.
    project.write(
        "src/main.st",
        "VAR_GLOBAL
    GlobalOut AT %QX0.0 : BOOL;
END_VAR

FUNCTION_BLOCK LocalShadow
VAR
    GlobalOut : BOOL;
END_VAR
    GlobalOut := TRUE;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    Start AT %IX0.0 : BOOL;
    Shadow : LocalShadow;
END_VAR
    Shadow();
    GlobalOut := Start;
END_PROGRAM
",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let problems = run.json()["problems"].as_array().unwrap().clone();
    assert!(
        problems.iter().all(|p| p["code"] == "W0101"),
        "{problems:?}"
    );
}

#[test]
fn an_output_that_is_passed_to_a_var_in_out_counts_as_written() {
    let project = Folder::project();
    project.write(
        "src/main.st",
        "FUNCTION Adjust : INT VAR_IN_OUT Target : INT; END_VAR
    Target := 10; Adjust := Target;
END_FUNCTION
FUNCTION_BLOCK Other
    %QW64 := WORD#5;
END_FUNCTION_BLOCK
PROGRAM Main VAR Cmd AT %QW64 : INT; Res : INT; o : Other; END_VAR
    Res := Adjust(Cmd); o();
END_PROGRAM
",
    );
    let run = plcctl(&["check", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let problem = &run.json()["problems"][0];
    assert_eq!(
        (&problem["code"], &problem["severity"]),
        (&"W0004".into(), &"warning".into())
    );
    let message = problem["message"].as_str().unwrap();
    assert!(message.contains("%QW64"), "{message}");
}

#[test]
fn outputs_in_methods_and_properties_count() {
    let block = "FUNCTION_BLOCK A METHOD On Set(%QB0); END_METHOD METHOD PRIVATE Set VAR_IN_OUT q : BYTE; END_VAR q := 1; END_METHOD
PROPERTY P : BOOL SET %QX0.1 := P; END_SET END_PROPERTY %QB0 := 0; END_FUNCTION_BLOCK
FUNCTION_BLOCK B EXTENDS A PROPERTY OVERRIDE P : BOOL SET %QX0.1 := NOT P; END_SET END_PROPERTY END_FUNCTION_BLOCK\n";
    for (statements, expected) in [
        (
            "b.On(); %QX0.0 := FALSE;",
            vec!["%QX0.0 is written in both A.On and Main"],
        ),
        (
            "b.P := TRUE; %QX0.1 := FALSE;",
            vec!["%QX0.1 is written in both B.P.SET and Main"],
        ),
        (
            "b.P := TRUE; a.P := TRUE;",
            vec!["%QX0.1 is written in both A.P.SET and B.P.SET"],
        ),
        ("b.On(); a.On();", vec![]),
        // One block: its methods, properties and body are one place.
        ("a.On(); a.P := TRUE; a();", vec![]),
    ] {
        let project = Folder::project();
        let main = format!("PROGRAM Main VAR a : A; b : B; END_VAR {statements} END_PROGRAM");
        project.write("src/main.st", &(block.to_string() + &main));
        let run = plcctl(&["check", project.arg(), "--json"]);
        assert_eq!(run.code, 0, "{}", run.stdout);
        let problems = run.json()["problems"].as_array().unwrap().clone();
        let shared = problems.iter().filter(|p| p["code"] == "W0004");
        let messages: Vec<_> = shared.map(|p| p["message"].as_str().unwrap()).collect();
        assert_eq!(messages.len(), expected.len(), "{statements}: {messages:?}");
        for (message, expected) in messages.iter().zip(expected) {
            assert!(message.contains(expected), "{message}");
        }
    }
}

#[test]
fn a_call_that_can_come_back_is_printed() {
    let project = Folder::project();
    let text =
        "FUNCTION_BLOCK N METHOD V VAR_IN_OUT o : N; END_VAR o.V(o); END_METHOD END_FUNCTION_BLOCK
PROGRAM Main VAR a, b : N; END_VAR IF FALSE THEN a.V(b); END_IF; END_PROGRAM";
    project.write("src/main.st", text);
    let run = plcctl(&["build", project.arg()]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let line = "note: src/main.st:1: this call in N.V can come back to N.V";
    assert!(run.stderr.contains(line), "{}", run.stderr);
    assert!(run.stderr.contains("64 KiB"), "{}", run.stderr);
}

#[test]
fn all_examples_pass_check_with_zero_errors_and_zero_warnings() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut checked = 0;
    for entry in fs::read_dir(examples).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("machine.toml").is_file() {
            continue;
        }
        let run = plcctl(&["check", dir.to_str().unwrap(), "--json"]);
        assert_eq!(
            run.code,
            0,
            "{}\n{}{}",
            dir.display(),
            run.stdout,
            run.stderr
        );
        let json = run.json();
        assert_eq!(json["ok"], true, "{}", dir.display());
        assert_eq!(
            json["problems"],
            serde_json::json!([]),
            "expected zero warnings/errors in {}",
            dir.display()
        );
        checked += 1;
    }
    assert!(checked >= 2);
}
