//! Chapters 3 and 4.

use plc_vm::v2::Value;

use crate::run::*;

const TYPES: &str = "TYPE
    Speed : REAL := 1.5;
    Mode : (Off, Hand, Auto := 10, Test);
    Late : (First, Second) := Second;
    Drive : STRUCT Run : BOOL; Actual : Speed; Count : INT := 7; Mode : Mode; Late : Late; Name : STRING[5] := 'abc'; END_STRUCT;
    Row : ARRAY[1..3] OF INT := [10, 20, 30];
    Pair : STRUCT a, b : Drive := (Count := 8); r : Row; END_STRUCT;
END_TYPE
FUNCTION_BLOCK Pump VAR_INPUT speed : Speed; limit : INT := 9; END_VAR VAR d : Drive := (Run := TRUE); t : TON := (PT := T#3s); END_VAR VAR_OUTPUT o : INT := 4; END_VAR END_FUNCTION_BLOCK";

/// The start values of a variable, before the first scan.
fn starts(declaration: &str, paths: &[&str]) -> String {
    let plc = Plc::with(TYPES, declaration, ";");
    let paths: Vec<_> = paths.iter().map(|path| format!("Main.{path}")).collect();
    let paths: Vec<_> = paths.iter().map(String::as_str).collect();
    plc.show_all(&paths)
}

// R-3.3.1
#[test]
fn start_values_of_the_types() {
    let all = "b : BOOL; w : WORD; i : INT; r : REAL; t : TIME; s : STRING; m : Mode; l : Late; v : Speed; d : Drive; x : Row; p : Pair; q : Pump; a : ARRAY[0..2] OF Drive;";
    let found = starts(all, &["b", "w", "i", "r", "t", "s", "m", "l", "v"]);
    assert_eq!(found, "FALSE 0 0 0.0 0ns '' #0 #1 1.5");
    let found = starts(
        all,
        &["d.Run", "d.Actual", "d.Count", "d.Mode", "d.Late", "d.Name"],
    );
    assert_eq!(found, "FALSE 1.5 7 #0 #1 'abc'");
    let found = starts(
        all,
        &[
            "x[1]",
            "x[3]",
            "p.a.Count",
            "p.b.Count",
            "p.a.Actual",
            "p.r[2]",
        ],
    );
    assert_eq!(found, "10 30 8 8 1.5 20");
    let found = starts(
        all,
        &[
            "q.speed",
            "q.limit",
            "q.d.Run",
            "q.d.Count",
            "q.t.PT",
            "q.t.Q",
            "q.o",
        ],
    );
    assert_eq!(found, "1.5 9 TRUE 7 3000000000ns FALSE 4");
    let found = starts(all, &["a[0].Count", "a[2].Name", "a[2].Late"]);
    assert_eq!(found, "7 'abc' #1");
}

// R-3.3.3, R-3.3.4
#[test]
fn start_values_of_arrays() {
    let elements = ["a[1]", "a[2]", "a[3]", "a[4]", "a[5]"];
    for (list, found) in [
        ("[1, 3(0), 2]", "1 0 0 0 2"),
        ("[1, 2]", "1 2 0 0 0"),
        ("[2(1), 2(-1)]", "1 1 -1 -1 0"),
    ] {
        assert_eq!(
            starts(&format!("a : ARRAY[1..5] OF INT := {list};"), &elements),
            found
        );
    }
    let elements = ["a[1,1]", "a[1,2]", "a[1,3]", "a[2,1]", "a[2,2]", "a[2,3]"];
    let found = starts(
        "a : ARRAY[1..2, 1..3] OF INT := [1, 2, 3, 4, 5, 6];",
        &elements,
    );
    assert_eq!(found, "1 2 3 4 5 6");
    let elements = ["a[1][1]", "a[1][2]", "a[2][1]", "a[2][2]", "a[3][1]"];
    let found = starts(
        "a : ARRAY[1..3] OF ARRAY[1..2] OF INT := [2([1, 2])];",
        &elements,
    );
    assert_eq!(found, "1 2 1 2 0");
    // The last elements have the start value of their type.
    let found = starts(
        "a : ARRAY[1..3] OF Speed := [2.0];",
        &["a[1]", "a[2]", "a[3]"],
    );
    assert_eq!(found, "2.0 1.5 1.5");
}

// R-3.3.5
#[test]
fn start_values_of_structures() {
    let found = starts(
        "d : Drive := (Run := TRUE, Actual := 2.0); a : ARRAY[1..3] OF Drive := [(Run := TRUE), (Actual := 3.0)]; p : Pair := (a := (Mode := Mode#Auto));",
        &["d.Run", "d.Actual", "d.Count", "a[1].Run", "a[1].Actual", "a[2].Actual", "a[3].Actual", "a[3].Count"],
    );
    assert_eq!(found, "TRUE 2.0 7 TRUE 1.5 3.0 1.5 7");
    // The names in brackets replace the start value of the member as a whole: `Count` is that of
    // `Drive` in `a`, and that of `Pair` in `b`.
    let found = starts(
        "p : Pair := (a := (Mode := Mode#Auto));",
        &["p.a.Mode", "p.a.Count", "p.b.Count"],
    );
    assert_eq!(found, "#10 7 8");
}

// R-3.3.6
#[test]
fn start_values_of_instances() {
    let found = starts(
        "t : TON := (PT := T#5s); p : Pump := (limit := 1); c : ARRAY[1..2] OF CTU := [(PV := 3)];",
        &[
            "t.PT", "t.IN", "p.limit", "p.speed", "p.o", "c[1].PV", "c[2].PV",
        ],
    );
    assert_eq!(found, "5000000000ns FALSE 1 1.5 4 3 0");
}

#[test]
fn a_scan_does_not_set_start_values_again() {
    let mut plc = Plc::main("n : INT := 5;", "n := n + 1;");
    plc.scan().scan();
    assert_eq!(plc.show("Main.n"), "7");
}

// R-3.6.1, R-3.6.2, R-3.6.3, R-3.6.4
#[test]
fn paths() {
    let parts = format!("{TYPES} VAR_GLOBAL Total : INT := 1; END_VAR VAR_GLOBAL CONSTANT K : INT := 1; END_VAR
        FUNCTION F : INT VAR_INPUT i : INT; END_VAR END_FUNCTION
        FUNCTION_BLOCK B VAR_IN_OUT io : INT; END_VAR VAR_TEMP temp : INT; END_VAR VAR CONSTANT c : INT := 1; END_VAR VAR v : INT; END_VAR END_FUNCTION_BLOCK
        PROGRAM Main VAR Count : INT := 2; t1 : TON; a : ARRAY[1..5] OF INT; m : ARRAY[-1..1, 0..2] OF Drive; b : B; END_VAR
        VAR CONSTANT k2 : INT := 3; END_VAR VAR_TEMP tmp : INT; END_VAR
            a[3] := 3; m[-1, 2].Count := 5; b(io := Count); END_PROGRAM");
    let mut plc = Plc::new(&parts);
    plc.scan();
    let all = [
        "Total",
        "Main.Count",
        "Main.t1.ET",
        "Main.a[3]",
        "Main.m[-1,2].Count",
        "Main.b.v",
        "main.COUNT",
    ];
    assert_eq!(plc.show_all(&all), "1 2 0ns 3 5 0 2");
    let symbols = &plc.artifact.symbols;
    for path in [
        "Count",
        "K",
        "Main.k2",
        "Main.tmp",
        "Main.b.io",
        "Main.b.temp",
        "Main.b.c",
        "F",
        "F.i",
        "Main.a[03]",
        "Main.a[ 3]",
        "Main.a[6]",
        "Main.m[-1, 2].Count",
        "Main.m[-1][2]",
        "Main.t1.$IN",
    ] {
        assert_eq!(symbols.find(path), None, "{path}");
    }
}

// R-3.7.1
#[test]
fn a_name_for_an_address() {
    let mut plc = Plc::with(
        "VAR_GLOBAL Lamp AT %QX0.1 : BOOL; END_VAR",
        "Sensor AT %IX0.0 : BOOL; Level AT %IW64 : INT; Out AT %QW64 : INT; Same AT %QB0 : BYTE; x : BYTE;",
        "Lamp := Sensor; Out := Level * 2; x := %QB0; %QX0.7 := TRUE;",
    );
    plc.io.inputs[0] = 1;
    plc.io.inputs[64..66].copy_from_slice(&(-300i16).to_le_bytes());
    plc.scan();
    let all = [
        "Lamp",
        "Main.Sensor",
        "Main.Level",
        "Main.Out",
        "Main.Same",
        "Main.x",
    ];
    assert_eq!(plc.show_all(&all), "TRUE TRUE -300 -600 130 2");
    assert_eq!(plc.io.outputs[64..66], (-600i16).to_le_bytes());
}

// R-4.1.2
#[test]
fn a_time_has_nanoseconds() {
    let variables = "t : TIME := T#1ms;";
    gives(
        variables,
        &[
            ("T#100us > T#0s", "TRUE"),
            ("t + T#1ns > t", "TRUE"),
            ("t + T#1ns", "1000001ns"),
        ],
    );
}

// R-4.2.2
#[test]
fn a_string_holds_every_byte() {
    gives(
        "s : STRING[10] := '$00a$00$FF';",
        &[
            ("LEN(s)", "4"),
            ("LEN(CONCAT(s, s))", "8"),
            ("s", "'\0a\0\u{ff}'"),
            ("FIND(s, '$FF')", "4"),
            ("s = '$00a'", "FALSE"),
        ],
    );
}

// R-4.3.4, R-4.3.6
#[test]
fn enumerations() {
    let mut plc = Plc::with(
        TYPES,
        "m : Mode; l : Late; i, j, k : INT; m2 : Mode;",
        "i := Mode_TO_INT(m); j := Late_TO_INT(l); m := Mode#Test; k := Mode_TO_INT(m); m2 := SEL(l = Late.Second, Mode#Off, m);",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.i", "Main.j", "Main.k", "Main.m2"]),
        "0 1 11 #11"
    );
    assert_eq!(plc.get("Main.m"), Value::Enumeration(11));
}

// R-4.5.3, R-11.2.1
#[test]
fn an_index_outside_the_array() {
    let variables = "a : ARRAY[-2..3, 1..4] OF INT; i, j : INT; l : LINT; x : INT;";
    for (i, j, message) in [
        (
            4,
            1,
            "F0001: index 4 is outside -2..3, at src/a.st:7 in Main",
        ),
        (
            -3,
            1,
            "F0001: index -3 is outside -2..3, at src/a.st:7 in Main",
        ),
        (
            0,
            0,
            "F0001: index 0 is outside 1..4, at src/a.st:7 in Main",
        ),
        (
            0,
            5,
            "F0001: index 5 is outside 1..4, at src/a.st:7 in Main",
        ),
    ] {
        let statements = format!("i := {i};\nj := {j};\na[i, j] := 1;");
        assert_eq!(Plc::main(variables, &statements).fault(), message);
    }
    let mut plc = Plc::main(variables, "l := 4294967296;\nx := a[0, l + 1];");
    assert_eq!(
        plc.fault(),
        "F0001: index 4294967297 is outside 1..4, at src/a.st:6 in Main"
    );
    // Every element has its own place, and all bounds are inside.
    let mut plc = Plc::main(
        "a : ARRAY[-2..3, 1..4] OF INT; i, j, x, y : INT; ok : BOOL := TRUE;",
        "FOR i := -2 TO 3 DO FOR j := 1 TO 4 DO a[i, j] := i * 10 + j; END_FOR; END_FOR;
        FOR i := -2 TO 3 DO FOR j := 1 TO 4 DO ok := ok AND a[i, j] = i * 10 + j; END_FOR; END_FOR;
        i := 2; j := 3; x := a[2, j] + a[i, 3]; y := a[-2, 1] + a[3, 4];",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.ok", "Main.x", "Main.y", "Main.a[-1,4]"]),
        "TRUE 46 15 -6"
    );
}

// R-4.5.4
#[test]
fn an_array_of_instances() {
    let mut plc = Plc::main(
        "t : ARRAY[1..4] OF TON; i : INT; n : INT;",
        "FOR i := 1 TO 4 DO t[i](IN := i > 2, PT := T#10ms); IF t[i].Q THEN n := n + 1; END_IF; END_FOR;",
    );
    plc.scan();
    assert_eq!(plc.show("Main.n"), "0");
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.n", "Main.t[1].ET", "Main.t[4].ET"]),
        "2 0ns 10000000ns"
    );
}
