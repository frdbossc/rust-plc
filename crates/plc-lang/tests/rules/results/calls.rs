//! Chapter 8.

use plc_vm::Value;

use crate::run::*;

const PARTS: &str = "TYPE S : STRUCT a : INT; t : STRING[5]; END_STRUCT; END_TYPE
VAR_GLOBAL g : INT := 1; count : INT; END_VAR
FUNCTION Both : INT VAR_INPUT x : INT; END_VAR VAR_OUTPUT double, triple : INT; name : STRING[10]; END_VAR
    double := 2 * x; triple := 3 * x; name := INT_TO_STRING(x); Both := x + 1; END_FUNCTION
FUNCTION Next : INT count := count + 1; Next := count; END_FUNCTION
FUNCTION Change : INT VAR_INPUT s : S; a : ARRAY[1..2] OF INT; t : STRING; END_VAR VAR_TEMP u : S; END_VAR
    u := s; u.a := 100; Change := u.a + s.a + a[2] + LEN(t); END_FUNCTION
FUNCTION Swap VAR_IN_OUT a, b : INT; END_VAR VAR t : INT; END_VAR t := a; a := b; b := t; END_FUNCTION
FUNCTION Add2 VAR_IN_OUT a, b : INT; END_VAR a := a + 1; b := b + 1; END_FUNCTION
FUNCTION See : INT VAR_IN_OUT a : INT; END_VAR a := 50; See := g; END_FUNCTION
FUNCTION Defaults : INT VAR_INPUT a : INT := 5; b : INT; m : ARRAY[1..2] OF INT := [10, 20]; t : STRING := 'abc'; s : S := (a := 7); END_VAR
    Defaults := a * 1000 + b * 100 + m[1] + m[2] + LEN(t) + s.a; END_FUNCTION
FUNCTION_BLOCK Sum VAR_INPUT x : INT; first : INT := 3; END_VAR VAR_OUTPUT total : INT; calls : INT; END_VAR VAR old : INT; END_VAR
    IF calls = 0 THEN total := first; END_IF; calls := calls + 1; old := total; total := total + x; END_FUNCTION_BLOCK";

// R-8.1.1
#[test]
fn an_array_of_instances_is_no_instance() {
    let parts = "FUNCTION Twice : INT VAR_INPUT n : INT; END_VAR Twice := 2 * n; END_FUNCTION";
    let mut plc = Plc::with(
        parts,
        "twice : ARRAY[1..2] OF TON; left : STRING := 'abc'; x : INT; Abs : TON;",
        "x := Twice(4); left := LEFT(left, 1); twice[1](IN := TRUE); Abs(IN := TRUE);",
    );
    plc.scan();
    let all = ["Main.x", "Main.left", "Main.twice[1].IN", "Main.Abs.IN"];
    assert_eq!(plc.show_all(&all), "8 'a' TRUE TRUE");
}

// R-8.1.3
#[test]
fn values_without_names_go_in_the_order_of_declaration() {
    let parts = "FUNCTION F : DINT
        VAR_INPUT a : INT := 1; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT b : INT; END_VAR VAR n : INT := 5; END_VAR VAR_INPUT c, d : INT := 2; END_VAR
            F := a * 1000 + b * 100 + c * 10 + d; b := b + n; o := n; END_FUNCTION
        FUNCTION G : INT VAR_INPUT a : INT := 3; b : INT := 4; END_VAR G := a * 10 + b; END_FUNCTION";
    let mut plc = Plc::with(
        parts,
        "v : INT := 2; x, y : DINT; z, w : INT;",
        "x := F(1, v, 3, 4); y := F(d := 1, c := 2, b := v, a := 3); z := G(); w := G(7, 8);",
    );
    plc.scan();
    let all = ["Main.x", "Main.y", "Main.v", "Main.z", "Main.w"];
    assert_eq!(plc.show_all(&all), "1234 3721 12 34 78");
}

// R-8.1.6
#[test]
fn outputs_are_copied_after_the_call() {
    let mut plc = Plc::with(
        PARTS,
        "a, b, r, i : INT; m : ARRAY[0..9] OF INT; d : DINT; s : STRING[3]; q : Sum; w : BYTE;",
        "r := Both(x := 5, double => a, triple => d, name => s);
        i := 1; Both(x := 2, double => i, triple => m[i]);
        q(x := 4, total => b);
        Both(x := 1, double => m[Both(4)], triple => m[Next()]);",
    );
    plc.scan();
    let all = [
        "Main.r",
        "Main.a",
        "Main.d",
        "Main.s",
        "Main.i",
        "Main.m[4]",
        "Main.b",
    ];
    // The index of `m[i]` is evaluated after `i` got its value.
    assert_eq!(plc.show_all(&all), "6 10 15 '5' 4 6 7");
    // What the call gave stays, although the first index calls the same function.
    assert_eq!(plc.show_all(&["Main.m[5]", "Main.m[1]"]), "2 3");
}

// R-8.1.7
#[test]
fn inputs_are_copies() {
    let mut plc = Plc::with(
        PARTS,
        "s : S := (a := 5); m : ARRAY[1..2] OF INT := [1, 2]; t : STRING[3] := 'abc'; r : INT;",
        "r := Change(s, m, t);",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.r", "Main.s.a", "Main.m[2]"]),
        "110 5 2"
    );
    // Inputs that read each other's old value.
    let parts = "FUNCTION_BLOCK B VAR_INPUT p, q : STRING[5]; m, n : ARRAY[1..2] OF INT; END_VAR END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "b : B := (p := 'p', q := 'q', m := [1, 2], n := [3, 4]);",
        "b(p := b.q, q := b.p, m := b.n, n := b.m);",
    );
    plc.scan();
    let all = ["Main.b.p", "Main.b.q", "Main.b.m[1]", "Main.b.n[1]"];
    assert_eq!(plc.show_all(&all), "'q' 'p' 3 1");
}

// R-8.2.1
#[test]
fn an_in_out_is_the_variable_of_the_caller() {
    let mut plc = Plc::with(
        PARTS,
        "x : INT := 1; y : INT := 2; m : ARRAY[1..2] OF S; r : INT;",
        "Swap(x, y); Swap(m[1].a, x); r := See(g);",
    );
    plc.scan();
    let all = ["Main.x", "Main.y", "Main.m[1].a", "Main.r", "g"];
    assert_eq!(plc.show_all(&all), "0 1 2 50 50");
    // Through two POUs, and an instance.
    let parts = "FUNCTION Inner VAR_IN_OUT t : TON; n : INT; END_VAR t(IN := TRUE, PT := T#1s); n := n + 1; END_FUNCTION
        FUNCTION_BLOCK Outer VAR_IN_OUT t : TON; n : INT; END_VAR Inner(t := t, n := n); n := n * 10; END_FUNCTION_BLOCK";
    let mut plc = Plc::with(parts, "t : TON; n : INT; o : Outer;", "o(t := t, n := n);");
    plc.scan().scan();
    assert_eq!(plc.show_all(&["Main.n", "Main.t.ET"]), "110 10000000ns");
}

// R-8.2.5
#[test]
fn the_index_of_an_in_out_is_evaluated_once() {
    let parts = "VAR_GLOBAL i : INT := 1; END_VAR
        FUNCTION Set VAR_IN_OUT a : INT; END_VAR i := 2; a := 7; END_FUNCTION";
    let mut plc = Plc::with(parts, "a : ARRAY[1..2] OF INT;", "Set(a[i]);");
    plc.scan();
    assert_eq!(plc.show_all(&["Main.a[1]", "Main.a[2]"]), "7 0");
}

// R-8.2.6
#[test]
fn the_same_variable_twice() {
    let mut plc = Plc::with(PARTS, "x : INT := 1;", "Add2(x, x);");
    plc.scan();
    assert_eq!(plc.show("Main.x"), "3");
}

// R-8.3.1
#[test]
fn a_function_as_a_value_and_as_a_statement() {
    let mut plc = Plc::with(
        PARTS,
        "x : INT;",
        "Next(); x := Next() * 10 + Next(); Next();",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["count", "Main.x"]), "4 23");
}

// R-8.3.2
#[test]
fn inputs_that_are_left_out() {
    gives_after(
        PARTS,
        "",
        "",
        &[
            ("Defaults()", "5040"),
            ("Defaults(b := 1)", "5140"),
            ("Defaults(t := 'x', a := 1)", "1038"),
        ],
    );
}

// R-8.4.1
#[test]
fn all_arguments_go_before_the_inputs() {
    let mut plc = Plc::with(
        PARTS,
        "s : Sum := (x := 5, first := 2); a : ARRAY[1..2] OF INT; n : INT := 3;",
        "s(x := s.first, first := s.x);\ns(x := 100, first := a[n]);",
    );
    let message = "F0001: index 3 is outside 1..2, at src/a.st:20 in Main";
    assert_eq!(plc.fault(), message);
    // The second call set nothing.
    let all = ["Main.s.x", "Main.s.first", "Main.s.total", "Main.s.calls"];
    assert_eq!(plc.show_all(&all), "2 5 7 1");
}

// R-8.4.1
#[test]
fn an_instance_with_two_names() {
    // `c` is `g`, so its old `R` counts, also when `CU` is written first.
    let parts = "VAR_GLOBAL g : CTU := (PV := 5); n : INT; END_VAR
        FUNCTION F VAR_IN_OUT c : CTU; pv : INT; END_VAR
            c(CU := TRUE, R := FALSE, PV := 1); c(CU := FALSE, R := g.CU, PV := 2); n := g.CV;
            c(PV := 7, R := pv = 7, CU := FALSE);
        END_FUNCTION";
    let mut plc = Plc::with(parts, "", "F(g, g.PV);");
    plc.scan();
    assert_eq!(plc.show_all(&["n", "g.CV", "g.R", "g.PV"]), "0 0 FALSE 7");
}

// R-8.4.2, R-8.4.3, R-8.4.4, R-8.4.5
#[test]
fn inputs_and_outputs_of_an_instance() {
    let mut plc = Plc::with(
        PARTS,
        "s : Sum; a, b, c, d, e : INT;",
        "a := s.total; b := s.first; s(x := 5); s(); c := s.total; s.x := 1; d := s.x; s(); e := s.total;",
    );
    plc.scan();
    let all = [
        "Main.a",
        "Main.b",
        "Main.c",
        "Main.d",
        "Main.e",
        "Main.s.calls",
    ];
    assert_eq!(plc.show_all(&all), "0 3 13 1 14 3");
}

// R-8.4.6
#[test]
fn an_instance_that_is_not_called() {
    let mut plc = Plc::with(
        PARTS,
        "run : BOOL := TRUE; s : Sum; t : TON; q : TON;",
        "IF run THEN s(x := 1); t(IN := TRUE, PT := T#1s); END_IF; q(IN := TRUE, PT := T#1s);",
    );
    plc.scan().scan();
    let all = ["Main.s.total", "Main.t.ET", "Main.q.ET"];
    assert_eq!(plc.show_all(&all), "5 10000000ns 10000000ns");
    plc.set("Main.run", Value::Bool(false)).scan().scan();
    assert_eq!(plc.show_all(&all), "5 10000000ns 30000000ns");
    plc.set("Main.run", Value::Bool(true)).scan();
    assert_eq!(plc.show_all(&all), "6 40000000ns 40000000ns");
}

// R-8.4.7
#[test]
fn instances_have_their_own_memory() {
    let parts = format!("{PARTS} FUNCTION_BLOCK Two VAR_OUTPUT p, q : INT; END_VAR VAR a, b : Sum; END_VAR a(x := 1); b(x := 2); p := a.total; q := b.total; END_FUNCTION_BLOCK");
    let mut plc = Plc::with(
        &parts,
        "x, y : Two; z : ARRAY[1..2] OF Two;",
        "x(); x(); y(); z[2]();",
    );
    plc.scan();
    let all = [
        "Main.x.p",
        "Main.x.q",
        "Main.y.p",
        "Main.y.q",
        "Main.z[1].p",
        "Main.z[2].q",
    ];
    assert_eq!(plc.show_all(&all), "5 7 4 5 0 5");
}

// R-8.4.8
#[test]
fn an_element_is_called_with_its_index() {
    let parts = "VAR_GLOBAL i : INT := 1; END_VAR
        FUNCTION Two : INT i := 2; Two := 5; END_FUNCTION
        FUNCTION_BLOCK B VAR_INPUT x : INT; END_VAR VAR_OUTPUT y : INT; END_VAR i := 3; y := x; END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "b : ARRAY[1..3] OF B; r : INT; t : ARRAY[1..2, 0..1] OF TON; k : INT := 2;",
        "b[i](x := Two(), y => r); t[k, k - 1](IN := TRUE);",
    );
    plc.scan();
    let all = [
        "Main.b[1].y",
        "Main.b[2].y",
        "Main.b[3].y",
        "Main.r",
        "Main.t[2,1].IN",
    ];
    assert_eq!(plc.show_all(&all), "5 0 0 5 TRUE");
}

/// The result of a call stays until the statement is done, also when the same FUNCTION is
/// called again: in its own arguments, next to it, in an index, and for its outputs.
// R-6.9.1, R-8.1.6
#[test]
fn another_call_does_not_change_a_result() {
    let parts = "TYPE S : STRUCT a, b : INT; t : STRING[8]; END_STRUCT; END_TYPE
        FUNCTION T : STRING[20] VAR_INPUT s : STRING[20]; n : INT := 9; END_VAR VAR w : STRING[20]; END_VAR
            w := CONCAT(s, INT_TO_STRING(n)); T := w; END_FUNCTION
        FUNCTION Make : S VAR_INPUT n : INT; old : S; END_VAR VAR_OUTPUT twice : INT; copy : S; END_VAR
            copy := old; Make.a := n; Make.b := old.a; Make.t := T(old.t, n); twice := 2 * n; END_FUNCTION
        FUNCTION Get : INT VAR_INPUT s : S; m : INT; END_VAR Get := s.a * 100 + s.b * 10 + m; END_FUNCTION";
    let mut plc = Plc::with(
        parts,
        "a, b, c : STRING[30]; d, e : BOOL; x, y, z : S; m : ARRAY[0..9] OF INT; n : INT; o : ARRAY[0..9] OF S;",
        "a := CONCAT(T('a', 1), T('b', 2), T(s := T(T('c', 3), 4)));
        b := REPLACE(T('xyz', 1), T('-', 2), LEN(T('', 7)), LEN(T('q', 8)));
        d := T('a', 1) = T(T('', n), 1); e := T('a', 1) = T('a', LEN(T('', 1)));
        c := SEL(T('', 0) = '0', T('no', 1), T('yes', LEN(T('ab', 34))));
        x := Make(3, Make(2, Make(1, y)));
        n := Get(Make(1, Make(2, y)), Get(Make(0, y), 7));
        z := Make(n := 4, old := x, twice => m[Get(y, LEN(T('ab', 3)))], copy => o[Get(m := 2, s := Make(0, y))]);",
    );
    plc.scan();
    let all =
        ["a", "b", "c", "d", "e", "x.a", "x.b", "x.t", "n"].map(|name| format!("Main.{name}"));
    let all: Vec<_> = all.iter().map(String::as_str).collect();
    let expected = "'a1b2c349' 'x-2z1' 'yes4' FALSE TRUE 3 2 '123' 127";
    assert_eq!(plc.show_all(&all), expected);
    let all = [
        "Main.z.a",
        "Main.z.b",
        "Main.z.t",
        "Main.m[3]",
        "Main.o[2].a",
        "Main.o[2].t",
    ];
    assert_eq!(plc.show_all(&all), "4 3 '1234' 8 3 '123'");
}

/// Outputs of an instance call stay those of that call when an index on the right of `=>` calls
/// the same instance again.
// R-8.1.6
#[test]
fn another_call_does_not_change_instance_outputs() {
    let parts = "FUNCTION_BLOCK Box
            VAR_INPUT x : INT; END_VAR
            VAR_OUTPUT n, twice : INT; s : STRING[8]; END_VAR
            n := x; twice := 2 * x; s := INT_TO_STRING(x);
        END_FUNCTION_BLOCK
        VAR_GLOBAL g : Box; END_VAR
        FUNCTION Again : INT
            g(x := 99);
            Again := 1;
        END_FUNCTION";
    let mut plc = Plc::with(
        parts,
        "nums : ARRAY[1..2] OF INT; texts : ARRAY[1..2] OF STRING[8]; a, b : INT;",
        "g(x := 2, s => texts[Again()], twice => a);
        g(x := 3, n => nums[Again()], twice => b);",
    );
    plc.scan();
    let all = [
        "Main.texts[1]",
        "Main.a",
        "Main.nums[1]",
        "Main.b",
        "g.n",
        "g.twice",
        "g.s",
    ];
    assert_eq!(plc.show_all(&all), "'2' 4 3 6 99 198 '99'");
}

/// A FUNCTION whose VAR or VAR_TEMP stands before VAR_OUTPUT still initializes every local,
/// temporary, result and output on every call, regardless of section order.
// R-2.4.5, R-3.1.3, R-3.4.1
#[test]
fn function_start_values_do_not_depend_on_section_order() {
    let parts = "FUNCTION Dirty : INT
            VAR a, b, c, d : INT; END_VAR
            a := 1111; b := 2222; c := 3333; d := 4444;
            Dirty := a;
        END_FUNCTION
        FUNCTION VarBeforeOutput : INT
            VAR x : INT; END_VAR
            VAR_TEMP t : INT; END_VAR
            VAR_OUTPUT q : INT; END_VAR
            q := x + t;
            VarBeforeOutput := x + t;
            x := 77; t := 88;
        END_FUNCTION
        FUNCTION VoidAroundOutput
            VAR a : INT; END_VAR
            VAR_OUTPUT q : INT; END_VAR
            VAR b : INT; END_VAR
            a := 1; b := 1;
            q := q + 10;
        END_FUNCTION
        FUNCTION VoidDintBeforeOutput
            VAR a : DINT; END_VAR
            VAR_OUTPUT q : INT; END_VAR
            q := DINT_TO_INT(a) + 5;
            a := 99;
        END_FUNCTION
        FUNCTION VoidIntBeforeOutput
            VAR a : INT; END_VAR
            VAR_OUTPUT q : INT; END_VAR
            q := a + 3;
            a := 55;
        END_FUNCTION";
    let mut plc = Plc::with(
        parts,
        "d, r1, r2, q1, q2, v1, v2, w1, w2 : INT;",
        "d := Dirty();
        r1 := VarBeforeOutput(q => q1);
        r2 := VarBeforeOutput(q => q2);
        VoidAroundOutput(q => v1);
        VoidAroundOutput(q => v2);
        VoidDintBeforeOutput(q => w1);
        VoidIntBeforeOutput(q => w2);",
    );
    plc.scan().scan();
    let all = [
        "Main.d", "Main.r1", "Main.r2", "Main.q1", "Main.q2", "Main.v1", "Main.v2", "Main.w1",
        "Main.w2",
    ];
    assert_eq!(plc.show_all(&all), "1111 0 0 0 0 10 10 5 3");
}

/// Calls in unreachable code to a POU with a larger frame still compile cleanly.
#[test]
fn unreachable_call_to_large_frame_pou_compiles() {
    let parts = "FUNCTION Big : INT
            VAR buf : ARRAY[1..100] OF DINT; END_VAR
            Big := DINT_TO_INT(buf[1]);
        END_FUNCTION
        FUNCTION_BLOCK BigTemp
            VAR_OUTPUT y : INT; END_VAR
            VAR_TEMP buf : ARRAY[1..100] OF DINT; END_VAR
            y := DINT_TO_INT(buf[1]);
        END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "r, i : INT; fb : BigTemp;",
        "FOR i := 1 TO 2 DO
            EXIT;
            r := Big();
        END_FOR;
        RETURN;
        r := Big();
        fb(y => r);",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.r", "Main.i"]), "0 1");
}
