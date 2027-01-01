//! Chapter 17 in a program that runs. Most cases stand in `tests/tables/objects.txt`.

use plc_lang::{compile, compile_tasks, Limits, TaskSpec};
use plc_vm::{Filter, IoBytes, Machine, Value};

use crate::run::*;
use crate::support::source;

const MOTOR: &str = "FUNCTION_BLOCK Motor
VAR_OUTPUT Running : BOOL; END_VAR
VAR Starts, Bodies : INT; Last : REAL; END_VAR
METHOD Start : BOOL
VAR_INPUT Speed : REAL := 50.0; Times : INT := 1; END_VAR
    IF Speed <= 0.0 THEN RETURN; END_IF;
    Running := TRUE; Starts := Starts + Times; Last := Speed; Start := TRUE;
END_METHOD
METHOD Twice Start(10.0, 1); THIS.Start(Speed := 20.0); END_METHOD
METHOD Restart : BOOL Restart := Start(); END_METHOD
    Bodies := Bodies + 1;
END_FUNCTION_BLOCK
FUNCTION_BLOCK Belt EXTENDS Motor
METHOD OVERRIDE Start : BOOL
VAR_INPUT Speed : REAL := 50.0; Times : INT := 1; END_VAR
    Start := SUPER.Start(Speed := Speed * 0.5, Times := Times + 100);
END_METHOD
    SUPER();
END_FUNCTION_BLOCK";

// R-17.1.7
#[test]
fn ways_to_call_a_method() {
    let mut plc = Plc::with(
        MOTOR,
        "m : Motor; a, b : BOOL;",
        "a := m.Start(Speed := 30.0); m.Start(40.0, 2); b := m.Start(Speed := 0.0); m.Twice();",
    );
    plc.scan();
    let paths = [
        "Main.a",
        "Main.b",
        "Main.m.Starts",
        "Main.m.Last",
        "Main.m.Running",
        "Main.m.Bodies",
    ];
    assert_eq!(plc.show_all(&paths), "TRUE FALSE 5 20.0 TRUE 0");
}

/// The index is evaluated once, before the arguments, and not again for the outputs.
// R-17.1.8
#[test]
fn the_instance_is_found_once_and_first() {
    let parts = "VAR_GLOBAL n : INT; END_VAR
        FUNCTION Next : INT n := n + 1; Next := n; END_FUNCTION
        FUNCTION_BLOCK B VAR_OUTPUT x : INT; END_VAR METHOD M VAR_INPUT i : INT; END_VAR VAR_OUTPUT o : INT; END_VAR x := i; n := n + 10; o := i * 2; END_METHOD END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "b : ARRAY[1..3] OF B; o : INT;",
        "b[Next()].M(i := Next(), o => o);",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.b[1].x", "Main.b[2].x", "Main.o", "n"]),
        "2 0 4 12"
    );
}

// R-17.2.1
#[test]
fn a_property_runs_code() {
    let parts = "FUNCTION_BLOCK B VAR raw, gets, sets : INT; END_VAR PROPERTY P : INT
        GET gets := gets + 1; P := raw + 1; END_GET SET sets := sets + 1; raw := P * 2; END_SET END_PROPERTY END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "b : B; x : INT;",
        "b.P := 5; x := b.P; b.P := b.P + x;",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.x", "Main.b.raw", "Main.b.gets", "Main.b.sets"]),
        "11 44 2 2"
    );
}

/// The table of the rule.
// R-17.5.1
#[test]
fn the_instance_decides_which_version_runs() {
    let parts = format!(
        "{MOTOR} FUNCTION Via : BOOL VAR_IN_OUT m : Motor; END_VAR Via := m.Start(); END_FUNCTION"
    );
    for (statement, starts) in [
        ("c.Start();", "101"),
        ("Via(m := c);", "101"),
        ("c.Restart();", "101"),
        ("m.Start();", "1"),
        ("Via(m);", "1"),
        ("m.Restart();", "1"),
    ] {
        let mut plc = Plc::with(&parts, "m : Motor; c : Belt;", statement);
        plc.scan();
        let all = plc.show_all(&["Main.m.Starts", "Main.c.Starts"]);
        let expected = match statement.contains('c') {
            true => format!("0 {starts}"),
            false => format!("{starts} 0"),
        };
        assert_eq!(all, expected, "{statement}");
    }
}

/// What can run through a `VAR_IN_OUT` is in the program and counts for its outputs.
// R-17.5.3
#[test]
fn only_versions_with_an_instance_are_in_the_program() {
    let parts = "FUNCTION_BLOCK A METHOD M %QX0.0 := TRUE; END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE M %QX0.1 := TRUE; END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK C EXTENDS A METHOD OVERRIDE M %QX0.2 := TRUE; END_METHOD END_FUNCTION_BLOCK
        FUNCTION F VAR_IN_OUT a : A; END_VAR a.M(); END_FUNCTION";
    let plc = Plc::with(parts, "a : A; b : B;", "F(a);");
    let program = &plc.artifact.program;
    assert_eq!(program.written[0], 0b011);
    let names: Vec<_> = program.functions.iter().map(|f| f.name.as_str()).collect();
    assert!(
        names.contains(&"B.M") && !names.contains(&"C.M"),
        "{names:?}"
    );
}

/// `V` calls itself for the other node `left` times.
fn nodes(variables: &str, left: u32) -> String {
    format!(
        "FUNCTION_BLOCK N VAR k : INT; END_VAR METHOD V VAR_INPUT left : INT; END_VAR VAR_IN_OUT o : N; END_VAR {variables}
        k := k + 1; IF left > 1 THEN o.V(left - 1, THIS); END_IF; END_METHOD END_FUNCTION_BLOCK
        PROGRAM Main VAR a, b : N; END_VAR a.V({left}, b); END_PROGRAM"
    )
}

fn result(text: &str, limits: &Limits) -> Result<(), String> {
    let output = compile(&[source("src/a.st", text)], limits);
    let artifact = output
        .artifact
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics));
    let mut machine = Machine::new(artifact.program.clone());
    // Again after a fault: nothing of the calls stays.
    let mut last = Ok(());
    for _ in 0..3 {
        machine.drop_runs();
        last = machine
            .scan(1_000_000, &mut IoBytes::default())
            .map_err(|f| f.message(&artifact.program, &artifact.symbols, &artifact.lines));
    }
    last
}

// R-17.6.2
#[test]
fn how_many_calls_and_how_much_memory() {
    let limits = Limits::default();
    let too_deep = |result: Result<(), String>| {
        let message = result.expect_err("no fault");
        assert!(
            message.starts_with("F0007: too many calls are open, at src/a.st:2 in N.V (Main."),
            "{message}"
        );
    };
    assert_eq!(result(&nodes("", 127), &limits), Ok(()));
    too_deep(result(&nodes("", 128), &limits));

    // 1,000 bytes for each call: 64 KiB are for 60 and not for 70.
    let large = "VAR t : ARRAY[1..1000] OF BYTE; END_VAR";
    assert_eq!(result(&nodes(large, 60), &limits), Ok(()));
    too_deep(result(&nodes(large, 70), &limits));
    let more = Limits {
        call_memory: 130 * 1024,
        ..limits
    };
    assert_eq!(result(&nodes(large, 127), &more), Ok(()));
    let less = Limits {
        call_memory: 16 * 1024,
        ..limits
    };
    too_deep(result(&nodes(large, 20), &less));

    // It counts for the memory of the program, and only when something can come back.
    let small = Limits {
        memory: 64 * 1024,
        ..limits
    };
    let codes = |text: &str| -> Vec<_> {
        let output = compile(&[source("src/a.st", text)], &small);
        output.diagnostics.iter().map(|d| d.code).collect()
    };
    assert_eq!(codes(&nodes("", 3)), ["E0603"]);
    assert_eq!(
        codes(&nodes("", 3).replace("o.V(left - 1, THIS);", ";")),
        [""; 0]
    );

    // Each task that can reach it.
    let text = nodes("", 3);
    let program = &text[text.find("PROGRAM").unwrap()..];
    let other = program.replace("Main", "P");
    let two = format!("{text}\n{other}\nPROGRAM Small END_PROGRAM");
    let task = |name: &str, every_scans| TaskSpec {
        name: name.to_string(),
        every_scans,
        programs: vec![name.to_string()],
    };
    let tasks = [task("P", 1), task("Main", 5), task("Small", 10)];
    let output = compile_tasks(&[source("src/a.st", &two)], &limits, &tasks);
    let program = output
        .artifact
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics))
        .program
        .clone();
    let frames: Vec<_> = program.tasks.iter().map(|t| t.frames).collect();
    // On top of one call without the one that comes back.
    let is_for_calls = |bytes: u32| (64 * 1024..65 * 1024).contains(&bytes);
    assert!(
        is_for_calls(frames[0]) && is_for_calls(frames[1]) && frames[2] == 0,
        "{frames:?}"
    );

    // Large variables of the PROGRAM take nothing of it.
    let large_main = nodes(large, 60).replace(
        "a, b : N; END_VAR",
        "a, b : N; END_VAR VAR_TEMP t : ARRAY[1..60000] OF BYTE; END_VAR",
    );
    assert_eq!(result(&large_main, &limits), Ok(()));
}

/// The text for the one who builds it.
#[test]
fn the_compiler_tells_which_call_can_come_back() {
    let output = compile(&[source("src/a.st", &nodes("", 3))], &Limits::default());
    assert_eq!(
        output.comes_back,
        ["src/a.st:2: this call in N.V can come back to N.V"]
    );
}

/// Without a call through a VAR_IN_OUT a row has at most 32, also next to one that comes back.
// R-12.1.4
#[test]
fn a_long_row_inside_a_ring() {
    let row = |count: usize| {
        let mut text = "FUNCTION_BLOCK B VAR k : INT; END_VAR METHOD M1 VAR_IN_OUT o : B; END_VAR k := k + 1; IF k < 3 THEN o.Last(o); END_IF; END_METHOD\n".to_string();
        for i in 2..=count {
            text += &format!(
                "METHOD M{i} VAR_IN_OUT o : B; END_VAR M{}(o); END_METHOD\n",
                i - 1
            );
        }
        text + &format!("METHOD Last VAR_IN_OUT o : B; END_VAR M{count}(o); END_METHOD END_FUNCTION_BLOCK PROGRAM Main VAR a, b : B; END_VAR a.M1(b); END_PROGRAM")
    };
    assert_eq!(result(&row(30), &Limits::default()), Ok(()));
    let output = compile(&[source("src/a.st", &row(40))], &Limits::default());
    let codes: Vec<_> = output.diagnostics.iter().map(|d| d.code).collect();
    assert_eq!(codes, ["E0604"]);
}

// R-17.6.3
#[test]
fn each_open_call_has_its_own_variables() {
    let parts = "FUNCTION_BLOCK N VAR depth, sum : INT; END_VAR
        METHOD V : INT VAR_INPUT x : INT; END_VAR VAR_IN_OUT o : N; END_VAR VAR own : INT; END_VAR
        own := x; depth := depth + 1;
        IF x > 1 THEN V := o.V(x - 1, o); END_IF;
        // `depth` is that of the instance: all calls have added to it.
        sum := sum + own * depth; depth := depth - 1; V := V + own; END_METHOD END_FUNCTION_BLOCK";
    let mut plc = Plc::with(parts, "a : N; r : INT;", "r := a.V(3, a);");
    plc.scan();
    // 1 * 3, 2 * 2 and 3 * 1.
    assert_eq!(
        plc.show_all(&["Main.r", "Main.a.sum", "Main.a.depth"]),
        "6 10 0"
    );
}

/// A FUNCTION can't go through a table, so in a ring it stands before who calls it, whatever the
/// order of the source is.
// R-17.6.1
#[test]
fn a_function_in_a_ring() {
    let parts = [
        "FUNCTION Use VAR_IN_OUT a : A; n : INT; END_VAR n := n - 1; IF n > 0 THEN a.M(a, n); END_IF; END_FUNCTION",
        "FUNCTION_BLOCK A VAR k : INT; END_VAR METHOD M VAR_IN_OUT o : A; n : INT; END_VAR k := k + 1; Use(o, n); END_METHOD METHOD L VAR_IN_OUT o : A; n : INT; END_VAR Use(o, n); END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION First VAR_IN_OUT a : A; n : INT; END_VAR a.L(a, n); END_FUNCTION",
        "PROGRAM Main VAR a : A; n : INT := 5; END_VAR First(a, n); END_PROGRAM",
    ];
    for order in [
        [0, 1, 2, 3],
        [1, 0, 2, 3],
        [2, 1, 0, 3],
        [3, 2, 0, 1],
        [2, 0, 1, 3],
    ] {
        let text: Vec<_> = order.iter().map(|i| parts[*i]).collect();
        let mut plc = Plc::new(&text.join("\n"));
        plc.scan();
        assert_eq!(plc.show_all(&["Main.a.k", "Main.n"]), "4 0", "{order:?}");
    }
}

/// An output counts only when a way leads to the call, also behind a method.
// R-14.2.6
#[test]
fn a_call_that_no_way_leads_to_writes_nothing() {
    let parts = "FUNCTION_BLOCK A METHOD M : BOOL %QX0.0 := TRUE; M := TRUE; END_METHOD METHOD N : BOOL N := M(); END_METHOD METHOD L : BOOL L := M(); END_METHOD END_FUNCTION_BLOCK";
    let written = |statements: &str| {
        let plc = Plc::with(parts, "a : A;", statements);
        plc.artifact.program.written[0]
    };
    assert_eq!(written("REPEAT a.N(); UNTIL TRUE END_REPEAT;"), 1);
    assert_eq!(written("REPEAT RETURN; UNTIL a.N() END_REPEAT;"), 0);
    // One way is enough, whichever is looked at first.
    assert_eq!(written("a.N(); REPEAT RETURN; UNTIL a.L() END_REPEAT;"), 1);
    assert_eq!(written("a.L(); REPEAT RETURN; UNTIL a.N() END_REPEAT;"), 1);
}

/// Retained variables of a base block come back, each in its own instance. The rules of 17.7
/// have their tests in step 2.4.
#[test]
fn retained_variables_of_a_base_block() {
    let text = "FUNCTION_BLOCK A VAR RETAIN Hours : DINT; END_VAR VAR Lost : DINT; END_VAR VAR RETAIN t : TON; END_VAR
            METHOD Run Hours := Hours + 1; Lost := Lost + 1; t(IN := TRUE, PT := T#1s); END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A VAR RETAIN Own : DINT; END_VAR METHOD OVERRIDE Run SUPER.Run(); Own := Own + 10; END_METHOD END_FUNCTION_BLOCK
        PROGRAM Main VAR a, b : B; twice : BOOL; END_VAR a.Run(); IF twice THEN b.Run(); END_IF; END_PROGRAM";
    let mut plc = Plc::new(text);
    plc.scan();
    plc.step("Main.twice", Value::Bool(true), &[]);
    let paths = [
        "Main.a.Hours",
        "Main.a.Own",
        "Main.a.Lost",
        "Main.a.t.ET",
        "Main.b.Hours",
        "Main.b.Own",
        "Main.b.Lost",
        "Main.b.t.ET",
    ];
    assert_eq!(plc.show_all(&paths), "2 20 2 10000000ns 1 10 1 0ns");
    let mut plc = plc.change_to(Plc::new(text), Filter::Retained);
    assert_eq!(plc.show_all(&paths), "2 20 0 10000000ns 1 10 0 0ns");
    plc.scan();
    assert_eq!(plc.show_all(&paths[..4]), "3 30 1 20000000ns");
}

/// A device with another one of its base in it. The same methods run for both, and it ends.
// R-17.6.1
#[test]
fn a_device_in_a_device_of_the_same_base() {
    let text = "FUNCTION_BLOCK A VAR n : INT; END_VAR VAR_INPUT w : INT := 1; END_VAR
            METHOD Run : INT Run := Step() + 1; END_METHOD METHOD Step : INT n := n + w; Step := n; END_METHOD
            PROPERTY Sum : INT GET Sum := Step() * 10; END_GET END_PROPERTY n := n + Run(); END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A VAR inner : A := (w := 5); END_VAR
            METHOD OVERRIDE Step : INT Step := inner.Run() + SUPER.Step(); END_METHOD
            METHOD Body inner(); inner.w := inner.Sum; END_METHOD SUPER(); END_FUNCTION_BLOCK
        FUNCTION_BLOCK C EXTENDS B VAR more : ARRAY[1..2] OF B; END_VAR
            METHOD OVERRIDE Step : INT VAR i : INT; END_VAR FOR i := 1 TO 2 DO Step := Step + more[i].Run(); END_FOR; Step := Step + SUPER.Step(); END_METHOD SUPER(); END_FUNCTION_BLOCK
        PROGRAM Main VAR b : B; c : C; x, y : INT; END_VAR x := b.Run(); b.Body(); y := c.Run(); END_PROGRAM";
    // b: inner.n = 5, inner.Run = 6, b.n = 1, so x = 8. Each B in c gives 8 too, and its own part 7.
    let mut plc = Plc::new(text);
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.x", "Main.y", "Main.b.n", "Main.c.n"]),
        "8 24 1 1"
    );
    // inner(): n := 5 + (10 + 1) reads n first, and then Sum adds 5 more.
    assert_eq!(
        plc.show_all(&["Main.b.inner.n", "Main.b.inner.w"]),
        "21 210"
    );
    // Nothing of it needs memory for calls that come back.
    assert_eq!(
        compile(&[source("src/a.st", text)], &Limits::default()).comes_back,
        [""; 0]
    );

    // A real circle through two instances is still refused, and so is one that is 32 deep.
    let errors = crate::support::errors;
    let circle = "FUNCTION_BLOCK A METHOD M g.N(); END_METHOD END_FUNCTION_BLOCK FUNCTION_BLOCK B EXTENDS A METHOD N h.M(); END_METHOD END_FUNCTION_BLOCK
        VAR_GLOBAL g : B; h : A; END_VAR PROGRAM P h.M(); END_PROGRAM";
    assert!(!errors(circle).is_empty() && errors(circle).iter().all(|(code, _)| *code == "E0312"));
    let circle = circle.replace("h : A;", "h : B;");
    assert!(
        !errors(&circle).is_empty() && errors(&circle).iter().all(|(code, _)| *code == "E0312")
    );
    // Each device calls a global one of the block in front of it.
    let row = |count: usize| {
        let mut text = "FUNCTION_BLOCK B1 METHOD M END_METHOD END_FUNCTION_BLOCK VAR_GLOBAL g1 : B1; END_VAR\n".to_string();
        for i in 2..=count {
            // At most 16 blocks extend each other.
            let (base, word) = match i % 16 {
                1 => (String::new(), ""),
                _ => (format!(" EXTENDS B{}", i - 1), "OVERRIDE "),
            };
            text += &format!("FUNCTION_BLOCK B{i}{base} METHOD {word}M g{}.M(); END_METHOD END_FUNCTION_BLOCK VAR_GLOBAL g{i} : B{i}; END_VAR\n", i - 1);
        }
        text + &format!("PROGRAM P g{count}.M(); END_PROGRAM")
    };
    assert_eq!(result(&row(31), &Limits::default()), Ok(()));
    let codes: Vec<_> = errors(&row(32)).iter().map(|(code, _)| *code).collect();
    assert_eq!(codes, ["E0604"]);
}

// R-8.4.9, R-17.1.9
#[test]
fn an_alarm_that_only_an_unused_method_calls() {
    let warnings = |blocks: &str, call: &str| -> Vec<(&'static str, String)> {
        let text = format!("{blocks}\nPROGRAM P VAR x : B; END_VAR {call} END_PROGRAM");
        let found = crate::support::check(&text).into_iter();
        found.map(|d| (d.code, d.message)).collect()
    };
    let blocks = "FUNCTION_BLOCK A VAR Bad : ALARM := (Text := 'x'); t : TON; END_VAR METHOD Watch Bad(); Clock(); END_METHOD METHOD Clock t(); END_METHOD METHOD Other END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A PROPERTY P : BOOL GET Watch(); END_GET END_PROPERTY END_FUNCTION_BLOCK";
    let alarm = (
        "W0102",
        "the alarm 'Bad' is never called, so it can never come".to_string(),
    );
    let timer = (
        "W0102",
        "'t' is never called, so it does nothing".to_string(),
    );
    assert_eq!(warnings(blocks, "x.Watch();"), []);
    assert_eq!(warnings(blocks, "IF x.P THEN ; END_IF;"), []);
    assert_eq!(warnings(blocks, "x.Other();"), [alarm.clone(), timer]);
    assert_eq!(warnings(blocks, "x.Clock();"), [alarm]);
    // A block that nobody uses, such as one of a library, and an instance that isn't called.
    assert_eq!(warnings(&format!("{blocks} FUNCTION_BLOCK C VAR u : TON; END_VAR METHOD M u(); END_METHOD END_FUNCTION_BLOCK"), "x.Watch();"), []);
    assert_eq!(
        warnings(blocks, ""),
        [(
            "W0102",
            "'x' is never called, so it does nothing".to_string()
        )]
    );
}
