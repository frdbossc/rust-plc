//! Calls.

use plc_lang::tree::{Argument, StatementKind, Target};

use crate::support::*;

const POUS: &str = "FUNCTION Add : INT VAR_INPUT a, b : INT; c : INT := 5; END_VAR VAR_OUTPUT carry : BOOL; high : DINT; END_VAR END_FUNCTION
FUNCTION Swap VAR_IN_OUT x, y : INT; END_VAR END_FUNCTION
FUNCTION Mixed : INT VAR_INPUT i : INT; END_VAR VAR_IN_OUT io : INT; END_VAR VAR_INPUT j : REAL; END_VAR END_FUNCTION
FUNCTION None : INT END_FUNCTION
FUNCTION_BLOCK Pump VAR_INPUT on : BOOL; speed : INT; END_VAR VAR_OUTPUT busy : BOOL; END_VAR VAR_IN_OUT total : DINT; END_VAR VAR inner : TON; END_VAR inner(); END_FUNCTION_BLOCK
TYPE S : STRUCT m : INT; END_STRUCT END_TYPE
VAR_GLOBAL CONSTANT k : INT := 1; END_VAR\n";

const VARIABLES: &str = "a, b, i : INT; d : DINT; bo : BOOL; w : WORD; r : REAL; s : S; row : ARRAY[1..3] OF INT; p : Pump; t : TON; ts : ARRAY[1..3] OF TON; o AT %QX0.0 : BOOL; l AT %IW64 : INT; q AT %QW64 : INT;";

/// The statement is on line 12.
fn text(statement: &str) -> String {
    let used = "p(total := d); t(); ts[1]();";
    format!(
        "{POUS}{}",
        main_with(VARIABLES, &format!("{statement}\n{used}"))
    )
}

fn ok(statements: &[&str]) {
    for statement in statements {
        assert_eq!(check(&text(statement)), [], "{statement}");
    }
}

fn wrong(code: &str, statements: &[&str]) {
    for statement in statements {
        let found = check(&text(statement));
        assert_eq!(short(&found), [(code, 12)], "{statement}\n{found:#?}");
    }
}

// R-8.1.1
#[test]
fn an_instance_goes_before_a_function() {
    // `Left` is an instance here, and `Right` a variable that isn't one.
    accepted(
        "PROGRAM P VAR Left : TON; Right : STRING; Abs : TON; END_VAR
        Left(IN := TRUE); Abs(); Right := RIGHT('abc', 1); END_PROGRAM",
    );
    wrong(
        "E0501",
        &[
            "Nix();",
            "a := Nix(1);",
            "i();",
            "a := i(1);",
            "TON();",
            "Pump(on := TRUE);",
            "ts(IN := TRUE);",
            "s.m();",
            "row[1]();",
            "Add2(1);",
            "REAL_TO_WORD(r);",
        ],
    );
    let found = check(&text("a := Ad(1, 2, 3);"));
    assert_eq!(found[0].help, None);
    let found = check(&text("Mixd(1, a, 1);"));
    assert_eq!(found[0].help.as_deref(), Some("did you mean Mixed?"));
}

// R-8.1.2
#[test]
fn arguments_with_names() {
    ok(&[
        "a := Add(b := 1, A := 2, high => d, carry => bo);",
        "a := Add(a := 1);",
        "t(PT := T#5s, IN := bo, Q => bo);",
        "p(total := d, busy => o);",
        "Swap(y := a, x := b);",
    ]);
    wrong(
        "E0505",
        &["a := Add(a := 1, nix := 2);", "t(IN := bo, nix := 1);"],
    );
    wrong(
        "E0505",
        &[
            "a := Add(a := 1, carry := bo);",
            "a := Add(a => i);",
            "t(Q := bo);",
            "t(IN => bo);",
        ],
    );
    wrong(
        "E0507",
        &[
            "a := Add(a := 1, A := 2);",
            "t(IN := bo, IN := bo);",
            "t(Q => bo, Q => bo);",
        ],
    );
    // The inside of a block is no parameter.
    wrong("E0505", &["p(total := d, inner := t);"]);
}

/// Which parameter each argument goes to.
fn parameters(statement: &str) -> Vec<String> {
    let analysis = plc_lang::analyze(&[source("src/a.st", &text(statement))]);
    assert_eq!(analysis.diagnostics, [], "{statement}");
    let main = analysis.checked.pous.last().expect("Main");
    let StatementKind::Call(call) = &main.body[0].kind else {
        panic!("a call");
    };
    let Target::Function(pou) = call.target else {
        panic!("a function");
    };
    let variables = &analysis.checked.pous[pou.0 as usize].variables;
    let positions = call.arguments.iter().map(|argument| match argument {
        Argument::Input { variable, .. } | Argument::InOut { variable, .. } => *variable,
    });
    positions
        .map(|i| variables[i as usize].name.clone())
        .collect()
}

// R-8.1.3
#[test]
fn arguments_without_names() {
    assert_eq!(parameters("Add(1, 2, 3);"), ["a", "b", "c"]);
    assert_eq!(parameters("Mixed(1, a, 2.5);"), ["i", "io", "j"]);
    assert_eq!(
        parameters("Mixed(io := a, j := 1.0, i := 2);"),
        ["io", "j", "i"]
    );
    ok(&[
        "a := Add(1, 2, 3);",
        "Swap(a, b);",
        "a := Mixed(1, a, 2.5);",
        "a := None();",
        "None();",
        "a := Add();",
    ]);
    wrong(
        "E0506",
        &[
            "a := Add(1);",
            "a := Add(1, 2);",
            "Swap(a);",
            "a := Mixed(1);",
            "Swap();",
        ],
    );
    wrong(
        "E0507",
        &[
            "a := Add(1, 2, 3, 4);",
            "a := Add(1, 2, 3, bo, d);",
            "Swap(a, b, i);",
            "a := None(1);",
        ],
    );
}

// R-8.1.4
#[test]
fn names_for_all_or_none() {
    wrong(
        "E0508",
        &[
            "a := Add(1, b := 2);",
            "a := Add(a := 1, 2);",
            "t(bo, T#5s);",
            "p(TRUE);",
            "a := MAX(1, IN2 := 2);",
            "ts[1](bo);",
        ],
    );
    let found = check(&text("t(bo);"));
    assert_eq!(found[0].help.as_deref(), Some("write t(IN := ...)"));
}

// R-8.1.5
#[test]
fn arguments_convert_like_an_assignment() {
    ok(&[
        "a := Mixed(1, a, i);",
        "p(speed := 5, total := d);",
        "a := Add(a := 1, carry => w.1);",
    ]);
    wrong(
        "E0401",
        &[
            "a := Add(d, 1, 1);",
            "a := Add(a := 1.5);",
            "t(IN := 1);",
            "t(PT := 5);",
            "a := Add(a := 1, high => a);",
            "a := Add(a := 1, carry => a);",
        ],
    );
    wrong("E0404", &["a := Add(40000, 1, 1);"]);
}

// R-8.1.6
#[test]
fn the_target_of_an_output() {
    ok(&[
        "a := Add(a := 1, high => d);",
        "t(Q => %QX0.1);",
        "t(Q => o);",
        "t(ET => ts[2].PT);",
    ]);
    wrong(
        "E0402",
        &[
            "t(Q => %IX0.0);",
            "t(Q => TRUE);",
            "t(Q => NOT bo);",
            "t(Q => ts[1].Q);",
            "a := Add(a := 1, carry => bo AND bo);",
        ],
    );
}

// R-8.2.2
#[test]
fn an_in_out_is_always_given() {
    wrong(
        "E0506",
        &[
            "p();",
            "p(on := TRUE);",
            "Swap(x := a);",
            "a := Mixed(i := 1, j := 1.0);",
        ],
    );
    let found = check(&text("p(on := TRUE);"));
    assert!(found[0].message.contains("'total'"), "{}", found[0].message);
}

// R-8.2.3
#[test]
fn an_in_out_has_exactly_the_same_type() {
    ok(&["Swap(a, row[2]);", "Swap(row[i], s.m);", "Swap(q, a);"]);
    wrong(
        "E0509",
        &[
            "Swap(a, d);",
            "Swap(a, w);",
            "p(total := a);",
            "Swap(a, r);",
        ],
    );
    let strings = |length: &str| {
        format!("FUNCTION F VAR_IN_OUT s : STRING[10]; t : TON; END_VAR t(); END_FUNCTION PROGRAM P VAR x : STRING[{length}]; t : TON; END_VAR\nF(x, t);\nEND_PROGRAM")
    };
    accepted(&strings("10"));
    assert_eq!(errors(&strings("11")), [("E0509", 2)]);
}

// R-8.2.4
#[test]
fn what_an_in_out_does_not_take() {
    wrong(
        "E0509",
        &[
            "Swap(a, 1);",
            "Swap(a, a + b);",
            "Swap(a, (b));",
            "Swap(a, k);",
            "Swap(a, Add(1, 2, 3));",
            "Swap(a, l);",
            "Swap(a, %IW64);",
        ],
    );
    let bits = |argument: &str| {
        format!("FUNCTION F VAR_IN_OUT b : BOOL; END_VAR END_FUNCTION PROGRAM P VAR w : WORD; b : BOOL; o AT %QX0.0 : BOOL; t : TON; END_VAR\nF({argument});\nt(); END_PROGRAM")
    };
    accepted(&bits("b"));
    accepted(&bits("t.IN"));
    for argument in ["w.3", "%QX0.0", "o", "TRUE", "t.Q"] {
        assert_eq!(errors(&bits(argument)), [("E0509", 2)], "{argument}");
    }
    let input = "FUNCTION F VAR_IN_OUT x : INT; END_VAR END_FUNCTION
FUNCTION G VAR_INPUT i : INT; END_VAR
F(i);
END_FUNCTION PROGRAM P END_PROGRAM";
    assert_eq!(errors(input), [("E0509", 3)]);
}

// R-8.2.7
#[test]
fn an_in_out_only_exists_during_the_call() {
    wrong(
        "E0412",
        &[
            "d := p.total;",
            "p.total := d;",
            "d := p.inner.ET;",
            "p.inner(IN := TRUE);",
        ],
    );
}

// R-8.4.4
#[test]
fn inputs_and_outputs_of_an_instance() {
    ok(&[
        "bo := t.Q;",
        "t.IN := bo;",
        "bo := t.IN;",
        "p.speed := p.speed + 1;",
        "ts[i].PT := T#5s;",
        "bo := ts[i].Q;",
    ]);
    wrong("E0412", &["bo := t.Nix;"]);
    wrong("E0402", &["t.Q := bo;", "p.busy := bo;"]);
}

// R-8.4.9
#[test]
fn instances_that_nothing_calls() {
    let text = "FUNCTION F VAR_IN_OUT x : TON; END_VAR x(); END_FUNCTION
VAR_GLOBAL
g : TON;
h : TON;
END_VAR
FUNCTION_BLOCK B VAR
t : TON;
u : TON;
END_VAR
t(); h.PT := T#1s; END_FUNCTION_BLOCK
PROGRAM P VAR
a : ARRAY[1..3] OF TON;
b : ARRAY[1..3] OF TON;
c : TON;
d : B;
END_VAR
a[2](); F(c); d(); IF h.Q THEN END_IF; g(); END_PROGRAM";
    assert_eq!(errors(text), [("W0102", 4), ("W0102", 8), ("W0102", 13)]);
}

// R-8.4.9
#[test]
fn a_call_counts_when_the_program_has_it() {
    let with = |pous: &str, body: &str| {
        let globals = "VAR_GLOBAL g : TON; END_VAR";
        errors(&format!("{globals}\n{pous} PROGRAM P {body} END_PROGRAM"))
    };
    let block = "FUNCTION_BLOCK B VAR t : TON; END_VAR g(); t(); END_FUNCTION_BLOCK";
    let outer = "FUNCTION_BLOCK C VAR b : B; END_VAR b(); END_FUNCTION_BLOCK";
    let both = format!("{block} {outer}");
    let unused = [("W0102", 1)];
    // Nothing uses the block, so `g` never runs. `t` is as good as its block.
    assert_eq!(with(block, ""), unused);
    assert_eq!(with(&both, ""), unused);
    assert_eq!(with(&both, "VAR c : C; END_VAR c();"), []);
    assert_eq!(with(&both, "VAR b : B; END_VAR b();"), []);
    // A POU that nobody uses calls it as well.
    assert_eq!(with(&both, "g();"), []);
    // It is in the program, although it never runs.
    assert_eq!(with("", "RETURN; g();"), []);
    assert_eq!(with("", "IF FALSE THEN g(); END_IF;"), []);
}

#[test]
fn a_call_of_a_timer_as_in_tia() {
    for statement in [
        "t.TON(IN := b, PT := T#5s);",
        "t.IN();",
        "t.TON(IN := b, PT := T#5s, Q => b, ET => p);",
    ] {
        let found = check(&main_with("t : TON; b : BOOL; p : TIME;", statement));
        assert_eq!(short(&found), [("E0501", 5)], "{found:#?}");
        let help = "call it as t(IN := ..., PT := ...)";
        assert_eq!(found[0].help.as_deref(), Some(help));
    }
}
