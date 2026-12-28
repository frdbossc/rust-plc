//! The PID of the thermal example alone, with every parameter. It is the block that people will copy.

use std::fs;
use std::path::Path;

use plc_lang::{compile, Limits, SourceFile};
use plc_testing::{runner, scenario};

/// Its inputs come from analog inputs, so a scenario can set them.
const PROGRAM: &str = "
PROGRAM Main
VAR
    Enable AT %IX0.0 : BOOL;
    Skip AT %IX0.1 : BOOL;
    Actual AT %IW64 : INT;
    Kp AT %IW66 : INT;
    Ki AT %IW68 : INT;
    Kd AT %IW70 : INT;
    Setpoint AT %IW72 : INT;
    Broken AT %IX0.2 : BOOL;
    Zero, Value : REAL;
    p : PID := (Low := -50.0, High := 50.0);
END_VAR
    Value := Actual;
    IF Broken THEN Value := Zero / Zero; END_IF;
    IF NOT Skip THEN
        p(Enable := Enable, Setpoint := Setpoint, Actual := Value, Kp := Kp, Ki := Ki, Kd := Kd);
    END_IF;
END_PROGRAM
";

/// With scans of 100 ms.
#[track_caller]
fn check(name: &str, steps: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/thermal-skid/src/pid.st");
    let file = |path: &str, text: Vec<u8>| SourceFile {
        path: path.to_string(),
        text,
    };
    let files = [
        file("src/pid.st", fs::read(path).unwrap()),
        file("src/main.st", PROGRAM.into()),
    ];
    let output = compile(&files, &Limits::default());
    let artifact = output
        .artifact
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics));
    let text = format!("name = \"{name}\"\n{steps}");
    let scenario = scenario::parse(name, &text, &artifact).unwrap();
    let result = runner::run(&scenario, &artifact, 100_000);
    assert!(result.passed, "{result:#?}");
}

#[test]
fn each_part_alone() {
    check(
        "proportional",
        r#"
[[step]]
set = { "%IX0.0" = true, "%IW72" = 10, "%IW64" = 4, "%IW66" = 2 }
run_ms = 1000
expect = { "Main.p.Output" = 12.0 }
"#,
    );
    check(
        "integral: 3 % for each unit and second, from the second call on",
        r#"
[[step]]
set = { "%IX0.0" = true, "%IW72" = 10, "%IW64" = 8, "%IW68" = 3 }
expect = { "Main.p.Output" = 0.0 }
[[step]]
run_ms = 1000
expect = { "Main.p.Output" = 6.0 }
[[step]]
set = { "%IW64" = 11 }
run_ms = 1000
expect = { "Main.p.Output" = 3.0 }
"#,
    );
    check(
        "derivative: of the actual value, not of the setpoint",
        r#"
[[step]]
set = { "%IX0.0" = true, "%IW64" = 5, "%IW70" = 1 }
expect = { "Main.p.Output" = 0.0 }
[[step]]
set = { "%IW64" = 6 }
expect = { "Main.p.Output" = -10.0 }
[[step]]
set = { "%IW72" = 100 }
expect = { "Main.p.Output" = 0.0 }
"#,
    );
}

#[test]
fn limits_hold_the_integral_back_on_both_sides() {
    // The integral stops where the output reaches its limit: at 40 of the 50 %.
    for (setpoint, limit, back) in [(10, "50.0", "30.0"), (-10, "-50.0", "-30.0")] {
        let steps = format!(
            r#"
[[step]]
set = {{ "%IX0.0" = true, "%IW72" = {setpoint}, "%IW66" = 1, "%IW68" = 10 }}
run_ms = 60000
expect = {{ "Main.p.Output" = {limit} }}
[[step]]
set = {{ "%IW64" = {twice}, "%IW68" = 0 }}
expect = {{ "Main.p.Output" = {back} }}
"#,
            twice = 2 * setpoint,
        );
        check("limits", &steps);
    }
}

#[test]
fn a_pause_between_two_calls_counts_and_a_restart_forgets() {
    check(
        "the time between two calls",
        r#"
[[step]]
set = { "%IX0.0" = true, "%IW72" = 1, "%IW68" = 1 }
expect = { "Main.p.Output" = 0.0 }
[[step]]
set = { "%IX0.1" = true }
run_ms = 4900
expect = { "Main.p.Output" = 0.0 }
[[step]]
set = { "%IX0.1" = false }
expect = { "Main.p.Output" = 5.0 }
[[step]]
set = { "%IX0.0" = false }
expect = { "Main.p.Output" = 0.0 }
[[step]]
set = { "%IX0.0" = true }
expect = { "Main.p.Output" = 0.0 }
[[step]]
run_ms = 1000
expect = { "Main.p.Output" = 1.0 }
"#,
    );
}

#[test]
fn a_value_that_is_no_number_leaves_no_trace() {
    check(
        "no number",
        r#"
[[step]]
set = { "%IX0.0" = true, "%IW72" = 10, "%IW68" = 1 }
run_ms = 1100
expect = { "Main.p.Output" = 10.0 }
[[step]]
set = { "%IX0.2" = true }
run_ms = 500
expect = { "Main.p.Output" = 10.0, "Main.p.Integral" = 10.0 }
[[step]]
set = { "%IX0.2" = false, "%IW64" = 10 }
expect = { "Main.p.Output" = 10.0 }
"#,
    );
}
