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
    Endless AT %IX0.3 : BOOL;
    Zero, Value : REAL;
    p : PID := (Low := -50.0, High := 50.0);
END_VAR
    Value := Actual;
    IF Broken THEN Value := Zero / Zero; END_IF;
    IF Endless THEN Value := 1.0 / Zero; END_IF;
    IF NOT Skip THEN
        p(Enable := Enable, Setpoint := Setpoint, Actual := Value, Kp := Kp, Ki := Ki, Kd := Kd);
    END_IF;
END_PROGRAM
";

/// With scans of 100 ms.
#[track_caller]
fn check(name: &str, steps: &str) {
    check_with(PROGRAM, 100_000, name, steps);
}

#[track_caller]
fn check_with(program: &str, period_us: u64, name: &str, steps: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/thermal-skid/src/pid.st");
    let file = |path: &str, text: Vec<u8>| SourceFile {
        path: path.to_string(),
        text,
    };
    let files = [
        file("src/pid.st", fs::read(path).unwrap()),
        file("src/main.st", program.into()),
    ];
    let output = compile(&files, &Limits::default());
    let artifact = output
        .artifact
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics));
    let text = format!("name = \"{name}\"\n{steps}");
    let scenario = scenario::parse(name, &text, &artifact).unwrap();
    let result = runner::run(&scenario, &artifact, period_us);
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
fn without_a_number_the_output_is_0_and_the_next_one_starts_again() {
    for no_number in ["%IX0.2", "%IX0.3"] {
        let steps = r#"
[[step]]
set = { "%IX0.0" = true, "%IW72" = 10, "%IW66" = 1, "%IW68" = 1, "%IW70" = 1 }
run_ms = 1100
expect = { "Main.p.Output" = 20.0 }
[[step]]
set = { "NO" = true }
expect = { "Main.p.Output" = 0.0, "Main.p.Integral" = 0.0 }
[[step]]
run_ms = 500
expect = { "Main.p.Output" = 0.0, "Main.p.Integral" = 0.0 }
[[step]]
set = { "NO" = false, "%IW64" = 5 }
expect = { "Main.p.Output" = 5.0 }
[[step]]
run_ms = 1000
expect = { "Main.p.Output" = 10.0 }
"#;
        check("no number", &steps.replace("NO", no_number));
    }
}

#[test]
fn a_small_integral_reaches_its_end_in_short_scans() {
    // 0.01 * 0.1 * 0.001 = 0.000001 % in each scan. A REAL of 49 would stay as it is.
    let program = "
PROGRAM Main
VAR
    Enable AT %IX0.0 : BOOL;
    Close AT %IX0.1 : BOOL;
    Actual : REAL;
    p : PID := (Setpoint := 85.0, Kp := 1.0, Ki := 0.01);
END_VAR
    Actual := SEL(Close, 36.0, 84.9);
    p(Enable := Enable, Actual := Actual);
END_PROGRAM
";
    // At 36 the output goes to its limit with an integral of 51. Then 3.6 % more in an hour.
    let steps = r#"
[[step]]
set = { "%IX0.0" = true }
run_ms = 200000
tolerance = 0.01
expect = { "Main.p.Output" = 100.0, "Main.p.Integral" = 51.0 }
[[step]]
set = { "%IX0.1" = true }
run_ms = 3600000
tolerance = 0.02
expect = { "Main.p.Integral" = 54.6, "Main.p.Output" = 54.7 }
"#;
    check_with(program, 1000, "a small error", steps);
}
