//! Expressions.

use plc_lang::v2::literal::Value;

use crate::support::*;

const ALL: &str = "b, b2 : BOOL; bt : BYTE; w : WORD; dw : DWORD; lw : LWORD; si : SINT; us : USINT; i, i2 : INT;
    u : UINT; d : DINT; ud : UDINT; l : LINT; ul : ULINT; r : REAL; lr : LREAL; t : TIME; s : STRING;";

/// `ALL` on one line, so that a statement is on line 5.
fn all() -> String {
    ALL.replace('\n', " ")
}

fn accepted_all(statements: &[&str]) {
    accepted_in(&all(), statements);
}

fn refused_all(code: &str, statements: &[&str]) {
    refused_in(&all(), code, statements);
}

/// The value of an expression of only untyped numbers, in a type that holds it.
fn value(ty: &str, expression: &str) -> Value {
    let text = format!("VAR_GLOBAL x : {ty} := {expression}; END_VAR PROGRAM P END_PROGRAM");
    let analysis = plc_lang::v2::analyze(&[source("src/a.st", &text)]);
    assert_eq!(analysis.diagnostics, [], "{expression}");
    match &analysis.checked.globals[0].start {
        plc_lang::v2::types::Start::Value(value) => value.clone(),
        other => panic!("{expression}: {other:?}"),
    }
}

// R-6.2.1
#[test]
fn numbers_without_a_type_are_calculated_by_the_compiler() {
    for (ty, expression, expected) in [
        ("INT", "7 / 2", Value::Int(3)),
        ("INT", "-7 / 2", Value::Int(-3)),
        ("INT", "7 MOD 4 + 2 * 3", Value::Int(9)),
        ("INT", "(1 + 2) * (3 - 5)", Value::Int(-6)),
        ("LREAL", "7 / 2.0", Value::Lreal(3.5)),
        ("LREAL", "1 / 2", Value::Lreal(0.0)),
        ("LREAL", "0.1 + 0.2", Value::Lreal(0.1 + 0.2)),
        ("REAL", "2.0 ** 3.0", Value::Real(8.0)),
        ("REAL", "2 ** 3", Value::Real(8.0)),
        (
            "ULINT",
            "18446744073709551615 - 1",
            Value::Int(u64::MAX as i128 - 1),
        ),
        (
            "LINT",
            "4294967296 * 2147483647",
            Value::Int(4_294_967_296 * 2_147_483_647),
        ),
    ] {
        assert_eq!(value(ty, expression), expected, "{expression}");
    }
    refused_all(
        "E0401",
        &[
            "i := 2 ** 3;",
            "i := 5.0 MOD 2;",
            "i := 4.0 / 2;",
            "i := 1 + 1.0;",
        ],
    );
}

// R-6.2.2
#[test]
fn the_lowest_int_and_a_large_product() {
    assert_eq!(value("INT", "-32768"), Value::Int(-32768));
    assert_eq!(value("DINT", "100 * 1000"), Value::Int(100_000));
    accepted_all(&[
        "i := -32768;",
        "i := i + -32768;",
        "l := -9223372036854775808;",
    ]);
}

// R-6.2.3
#[test]
fn limits_of_numbers_without_a_type() {
    refused_all(
        "E0404",
        &[
            "ul := 18446744073709551615 + 1;",
            "l := -9223372036854775808 - 1;",
            "l := -9223372036854775809;",
            "l := -18446744073709551615;",
            "ul := 18446744073709551615 * 18446744073709551615;",
            "lr := 1.0E308 * 10.0;",
            "lr := 10.0 ** 400.0;",
        ],
    );
    refused_all(
        "E0410",
        &[
            "i := 1 / 0;",
            "i := 1 MOD 0;",
            "lr := 1.0 / 0.0;",
            "lr := 1 / 0.0;",
            "i := 5 / (3 - 3);",
        ],
    );
}

// R-6.2.4
#[test]
fn an_integer_takes_the_type_next_to_it() {
    for (expression, ty) in [
        ("i + 1", "INT"),
        ("1 + i", "INT"),
        ("si * 100", "SINT"),
        ("ul + 18446744073709551615", "ULINT"),
        ("w AND 16#FFFF", "WORD"),
        ("16#F OR bt", "BYTE"),
        ("(1 + 2) + u", "UINT"),
    ] {
        assert_eq!(type_of(&all(), expression), ty, "{expression}");
    }
    refused_all(
        "E0404",
        &[
            "i := i + 40000;",
            "b := i > 40000;",
            "si := si + 128;",
            "u := u + -1;",
            "b := u = -1;",
            "w := w AND 16#1_0000;",
            "bt := bt OR 256;",
            "i := 40000;",
        ],
    );
    let found = check(&main_with(&all(), "d := i + 40000;"));
    assert!(
        found[0].help.as_ref().unwrap().contains("DINT#40000"),
        "{found:?}"
    );
    let found = check(&main_with(&all(), "w := w AND 16#1_0000;"));
    assert!(
        found[0].help.as_ref().unwrap().contains("DWORD#65536"),
        "{found:?}"
    );
}

// R-6.2.5
#[test]
fn a_number_next_to_a_real() {
    for (expression, ty) in [
        ("r * 0.1", "REAL"),
        ("lr * 0.1", "LREAL"),
        ("r + 1", "REAL"),
        ("2 - lr", "LREAL"),
    ] {
        assert_eq!(type_of(&all(), expression), ty, "{expression}");
    }
    assert_eq!(value("REAL", "REAL#1.0 * 0.1"), Value::Real(0.1));
    assert_eq!(value("REAL", "16777217"), Value::Real(16_777_216.0));
    // First to LREAL, and only then to REAL; with a type name only once.
    let middle = "1.00000005960464477539062500001";
    assert_eq!(value("REAL", middle), Value::Real(1.0));
    assert_eq!(
        value("REAL", &format!("REAL#{middle}")),
        Value::Real(1.0f32.next_up())
    );
    refused_all(
        "E0404",
        &["r := r + 1.0E39;", "r := 1.0E39;", "b := r > 3.5E38;"],
    );
    accepted_all(&["lr := lr + 1.0E39;"]);
}

// R-6.2.6
#[test]
fn a_real_next_to_an_integer() {
    for (expression, ty) in [
        ("i * 0.5", "REAL"),
        ("0.5 * u", "REAL"),
        ("si + 1.0", "REAL"),
        ("d * 0.5", "LREAL"),
        ("ud / 2.0", "LREAL"),
    ] {
        assert_eq!(type_of(&all(), expression), ty, "{expression}");
    }
    refused_all(
        "E0401",
        &[
            "lr := l * 0.5;",
            "lr := 0.5 + ul;",
            "b := l > 0.5;",
            "w := w AND 0.5;",
        ],
    );
}

// R-6.2.7
#[test]
fn a_number_takes_the_type_that_is_needed() {
    let variables = "i : INT; w : WORD; r : REAL; u : USINT;";
    accepted(&format!(
        "FUNCTION F VAR_INPUT a : INT; c : WORD; e : REAL; END_VAR END_FUNCTION {}",
        main_with(
            &format!("x : REAL := 5; {variables}"),
            "i := 5; w := 5; r := 5; F(5, 5, 5); CASE u OF 255: ; END_CASE; FOR u := 0 TO 255 DO END_FOR;"
        )
    ));
    refused_in(
        variables,
        "E0401",
        &[
            "i := 5.0;",
            "w := 5.0;",
            "CASE i OF 5.0: ; END_CASE;",
            "FOR i := 0.0 TO 5 DO END_FOR;",
            "FOR i := 0 TO 5.0 DO END_FOR;",
        ],
    );
    refused_in(
        variables,
        "E0404",
        &[
            "CASE u OF 256: ; END_CASE;",
            "FOR u := 0 TO 256 DO END_FOR;",
            "u := -1;",
        ],
    );
}

// R-6.2.8
#[test]
fn a_call_with_only_untyped_numbers() {
    for (expression, ty) in [
        ("i + ABS(-5)", "INT"),
        ("ABS(-5) + i", "INT"),
        ("i + SEL(b, 1, 2)", "INT"),
        ("i + ABS(MIN(-5, 3))", "INT"),
        ("i + SQRT(2)", "REAL"),
        ("d * MAX(1, 2.5)", "LREAL"),
        ("r + MAX(1, 2)", "REAL"),
        ("r + SQRT(2)", "REAL"),
        ("w AND MUX(i, 1, 2)", "WORD"),
        ("t * MAX(1, 2)", "TIME"),
        ("t * SQRT(2)", "TIME"),
        ("MAX(i, ABS(-5))", "INT"),
        ("MAX(ABS(-5), r)", "REAL"),
        ("MAX(us, SEL(b, 1, 2), 3)", "USINT"),
        ("TRUNC(SQRT(2))", "DINT"),
    ] {
        assert_eq!(type_of(&all(), expression), ty, "{expression}");
    }
    accepted_all(&[
        "i := ABS(-5);",
        "i := ABS(MIN(-5, 3));",
        "us := LIMIT(0, 5, 255);",
        "bt := SEL(b, 1, MOVE(16#FF));",
        "r := MAX(1, 0.5);",
        "r := SQRT(2);",
        "r := NORM_X(0, 5, 10);",
        "lr := SCALE_X(0.0, 0.5, ABS(-5));",
        "ul := MAX(1, 18446744073709551615);",
        "l := INT_TO_LINT(ABS(-5));",
        "b := i > ABS(-5);",
        "FOR i := MIN(1, 2) TO MAX(3, 4) BY ABS(-1) DO END_FOR",
    ]);
    refused_all(
        "E0404",
        &[
            "i := MAX(1, 40000);",
            "i := ABS(MIN(-5, 40000));",
            "us := MAX(1, -1);",
            "b := i > ABS(40000);",
            "i := i + SEL(b, 1, 40000);",
            "r := MAX(1, 1.0E300);",
            "ul := ABS(-1);",
        ],
    );
    refused_all(
        "E0401",
        &[
            "i := SQRT(4);",
            "i := MAX(1, 2.0);",
            "b := SEL(b, 1, 0);",
            "t := ABS(5);",
            "s := MOVE(5);",
            // An operator alone would be fine, but this isn't a number for ABS.
            "bt := ABS(5);",
            "w := w AND MAX(1, 2);",
        ],
    );
}

// R-6.2.11
#[test]
fn a_number_where_no_type_is_needed() {
    for (expression, ty) in [
        ("MAX(5, 3000000000)", "LINT"),
        ("MAX(5, ABS(9223372036854775808))", "ULINT"),
        ("SEL(b, 1, 2) * 10", "DINT"),
        ("10 * SEL(b, 1, 2)", "DINT"),
        ("-ABS(5)", "DINT"),
        ("ABS(5) > 3", "BOOL"),
        ("ABS(5) + ABS(3000000000)", "LINT"),
        ("ABS(5) * 0.5", "LREAL"),
        ("5", "DINT"),
        ("-5", "DINT"),
        ("ABS(-5)", "DINT"),
        ("LIMIT(0, 5, 9)", "DINT"),
        ("2147483647", "DINT"),
        ("2147483648", "LINT"),
        ("-2147483649", "LINT"),
        ("9223372036854775808", "ULINT"),
        ("0.5", "LREAL"),
        ("SQRT(4)", "LREAL"),
    ] {
        assert_eq!(type_of(&all(), expression), ty, "{expression}");
    }
    for function in ["SHL", "SHR", "ROL", "ROR"] {
        let statement = format!("w := {function}(1, 2);");
        refused_all("E0401", &[&statement]);
    }
    accepted_all(&[
        "CASE ABS(-5) OF 5: ; END_CASE",
        "ABS(-5);",
        "i := SEL(b, INT#1, 2) * 10;",
    ]);
    refused_all(
        "E0401",
        &[
            "i := SEL(b, 1, 2) * 10;",
            "b := MAX(-1, 18446744073709551615) > 0;",
        ],
    );
    refused_all("E0404", &["b := ABS(5) > 3000000000;"]);
    let found = check(&main_with(&all(), "i := SEL(b, 1, 2) * 10;"));
    let help = "give one of the numbers this type: INT#2";
    assert_eq!(found[0].help.as_deref(), Some(help));
}

// R-6.2.9
#[test]
fn numbers_without_a_type_compare_exactly() {
    for (expression, expected) in [
        ("5 > 4", true),
        ("1 = 1.0", true),
        ("1 <> 1.0", false),
        ("9007199254740993 > 9007199254740992.0", true),
        ("2 < 1.5", false),
        ("1.5 >= 1.5", true),
        ("-1 <= 0.0", true),
    ] {
        assert_eq!(
            typed("", expression),
            ("BOOL".to_string(), Some(Value::Bool(expected))),
            "{expression}"
        );
    }
}

// R-6.2.10
#[test]
fn numbers_without_a_type_have_no_bits() {
    refused_all(
        "E0401",
        &[
            "w := 1 AND 3;",
            "w := 1 OR 3;",
            "w := 1 XOR 3;",
            "w := NOT 1;",
            "b := 1 AND TRUE;",
        ],
    );
    accepted_all(&["bt := BYTE#16#F0 OR 16#0F;"]);
}

const NUMBERS: [&str; 10] = [
    "SINT", "USINT", "INT", "UINT", "DINT", "UDINT", "LINT", "ULINT", "REAL", "LREAL",
];
const BITS: [&str; 4] = ["BYTE", "WORD", "DWORD", "LWORD"];

fn holds(ty: &str, other: &str) -> bool {
    // Bits of whole numbers without loss, and whether there is a sign.
    let size = |ty: &str| match ty {
        "SINT" => (7, true, false),
        "USINT" => (8, false, false),
        "INT" => (15, true, false),
        "UINT" => (16, false, false),
        "DINT" => (31, true, false),
        "UDINT" => (32, false, false),
        "LINT" => (63, true, false),
        "ULINT" => (64, false, false),
        "REAL" => (24, true, true),
        _ => (53, true, true),
    };
    let ((bits, sign, real), (needed, needs_sign, needs_real)) = (size(ty), size(other));
    bits >= needed && (sign || !needs_sign) && (real || !needs_real)
}

// R-6.3.1, R-6.3.2
#[test]
fn the_common_type_of_two_operands() {
    for a in NUMBERS {
        for b in NUMBERS {
            let common = NUMBERS.into_iter().find(|ty| holds(ty, a) && holds(ty, b));
            let variables = format!("a : {a}; c : {b}; b : BOOL;");
            match common {
                Some(ty) => {
                    for op in ["+", "-", "*", "/"] {
                        assert_eq!(
                            type_of(&variables, &format!("a {op} c")),
                            ty,
                            "{a} {op} {b}"
                        );
                    }
                    assert_eq!(type_of(&variables, "a < c"), "BOOL");
                }
                None => refused_in(&variables, "E0401", &["b := a = c;", "b := (a + c) = c;"]),
            }
        }
    }
    for (i, a) in BITS.iter().enumerate() {
        for (j, b) in BITS.iter().enumerate() {
            let variables = format!("a : {a}; c : {b};");
            assert_eq!(type_of(&variables, "a AND c"), BITS[i.max(j)]);
            assert_eq!(type_of(&variables, "a = c"), "BOOL");
        }
        refused_in(
            &format!("a : {a}; c : INT; b : BOOL;"),
            "E0401",
            &["b := a = c;", "b := c < a;"],
        );
    }
    // The rows of the example.
    for (a, b, common) in [
        ("INT", "INT", Some("INT")),
        ("SINT", "USINT", Some("INT")),
        ("INT", "UINT", Some("DINT")),
        ("DINT", "UDINT", Some("LINT")),
        ("INT", "REAL", Some("REAL")),
        ("DINT", "REAL", Some("LREAL")),
        ("LINT", "ULINT", None),
        ("LINT", "LREAL", None),
    ] {
        let found = NUMBERS.into_iter().find(|ty| holds(ty, a) && holds(ty, b));
        assert_eq!(found, common, "{a} {b}");
    }
}

// R-6.3.3
#[test]
fn the_target_does_not_change_the_calculation() {
    // Without a conversion of the operands this is a product in INT.
    assert_eq!(type_of("a, c : INT;", "a * c"), "INT");
    assert_eq!(type_of("a, c : INT;", "INT_TO_DINT(a) * c"), "DINT");
    accepted_in(
        "a, c : INT; d : DINT;",
        &["d := a * c;", "d := INT_TO_DINT(a) * c;"],
    );
}

// R-6.4.1
#[test]
fn arithmetic_is_for_numbers() {
    refused_all(
        "E0401",
        &[
            "w := w + 1;",
            "w := w * w;",
            "b := b + b;",
            "s := s + s;",
            "s := s + 1;",
            "r := r MOD 2.0;",
            "r := r MOD r;",
            "i := i + b;",
            "i := 1 - w;",
            "lr := i MOD 0.5;",
        ],
    );
    accepted_all(&["i := i MOD 3;", "r := r / r;", "ul := ul MOD ul;"]);
    let found = check(&main_with(&all(), "s := s + s;"));
    assert!(found[0].help.as_ref().unwrap().contains("CONCAT"));
}

// R-6.4.6
#[test]
fn dividing_by_a_constant_zero() {
    refused_all(
        "E0410",
        &[
            "i := i / 0;",
            "i := i MOD 0;",
            "i := i / (2 - 2);",
            "i := i / INT#0;",
            "t := t / 0;",
            "i := i + i2 / 0 * 5;",
        ],
    );
    let constant = "VAR_GLOBAL CONSTANT zero : INT := 0; END_VAR ";
    let text = constant.to_string() + &main_with("i : INT;", "i := i / zero;");
    assert_eq!(errors(&text), [("E0410", 5)]);
    accepted_all(&["r := r / 0.0;", "i := i / i2;", "i := 0 / i;"]);
}

// R-6.4.8
#[test]
fn one_operand() {
    accepted_all(&[
        "i := -i;",
        "r := -r;",
        "t := -t;",
        "i := +i;",
        "u := +u;",
        "t := +t;",
        "b := NOT b;",
        "w := NOT w;",
        "si := - - si;",
    ]);
    refused_all(
        "E0401",
        &[
            "u := -u;",
            "ul := -ul;",
            "w := -w;",
            "b := -b;",
            "s := -s;",
            "b := +b;",
            "w := +w;",
            "i := NOT i;",
            "r := NOT r;",
            "t := NOT t;",
            "s := NOT s;",
        ],
    );
}

// R-6.4.9
#[test]
fn a_power_is_a_real() {
    for (expression, ty) in [
        ("i ** 2", "REAL"),
        ("2 ** i", "REAL"),
        ("d ** 2", "LREAL"),
        ("r ** i", "REAL"),
        ("r ** d", "LREAL"),
        ("lr ** 0.5", "LREAL"),
        ("EXPT(i, 2)", "REAL"),
    ] {
        assert_eq!(type_of(&all(), expression), ty, "{expression}");
    }
    refused_all(
        "E0401",
        &[
            "i := i ** 2;",
            "lr := l ** 2;",
            "lr := ul ** ul;",
            "w := w ** 2;",
        ],
    );
}

// R-6.5.5
#[test]
fn what_a_time_can_do() {
    for expression in [
        "t + t", "t - T#5s", "t * 2", "2 * t", "t * i", "l * t", "t / 3", "t * 0.5", "r * t",
        "t / lr", "-t", "t * us",
    ] {
        assert_eq!(type_of(&all(), expression), "TIME", "{expression}");
    }
    for expression in ["t = t", "t < T#5s", "t <> T#0s"] {
        assert_eq!(type_of(&all(), expression), "BOOL", "{expression}");
    }
    refused_all(
        "E0401",
        &[
            "t := t / t;",
            "t := T#1s + 5;",
            "t := 5 + t;",
            "t := t - i;",
            "t := 5 / t;",
            "t := t * t;",
            "t := t MOD 2;",
            "t := t ** 2;",
            "t := t * ul;",
            "t := t * w;",
            "t := t / b;",
            "b := t = 5;",
            "b := t > i;",
            "t := 5;",
            "i := t;",
            "t := t AND t;",
            "t := r / t;",
        ],
    );
}

// R-6.6.3
#[test]
fn comparing_booleans() {
    accepted_all(&["b := b = b2;", "b := b <> TRUE;"]);
    refused_all(
        "E0401",
        &[
            "b := b < b2;",
            "b := b >= TRUE;",
            "b := b = 1;",
            "b := b = i;",
            "b := b = w;",
        ],
    );
}

// R-6.6.4
#[test]
fn comparing_times() {
    for op in ["=", "<>", "<", "<=", ">", ">="] {
        accepted_all(&[&format!("b := t {op} T#5ms;")]);
        for other in ["5", "i", "r", "s", "b", "w"] {
            refused_all("E0401", &[&format!("b := t {op} {other};")]);
        }
    }
}

// R-6.6.6
#[test]
fn whole_structures_can_not_be_compared() {
    let text = |statement: &str| {
        format!(
            "TYPE S : STRUCT m : INT; END_STRUCT END_TYPE FUNCTION_BLOCK B END_FUNCTION_BLOCK {}",
            main_with(
                "a, c : S; x, y : ARRAY[1..2] OF INT; t, v : TON; f, g : B; b : BOOL;",
                statement
            )
        )
    };
    for statement in [
        "b := a = c;",
        "b := a <> c;",
        "b := x = y;",
        "b := x < y;",
        "b := t = v;",
        "b := f = g;",
        "b := a = 1;",
    ] {
        let found = errors(&text(statement));
        assert!(
            found.iter().all(|e| *e == ("E0401", 5)) && !found.is_empty(),
            "{statement} {found:?}"
        );
    }
}

// R-6.7.4
#[test]
fn logic_is_for_booleans_and_bits() {
    accepted_all(&[
        "b := b AND b2;",
        "w := w OR bt;",
        "b := b XOR NOT b2;",
        "w := INT_TO_WORD(i) AND 16#FF;",
        "dw := dw XOR 1;",
    ]);
    for op in ["AND", "OR", "XOR", "&"] {
        for pair in [
            "i {} i2", "i {} 1", "b {} w", "w {} b", "b {} 1", "r {} r", "s {} s", "w {} i",
            "b {} i",
        ] {
            let expression = pair.replace("{}", op);
            refused_all("E0401", &[&format!("b := {expression};")]);
        }
    }
    let found = check(&main_with(&all(), "i := i AND 1;"));
    assert!(found[0].help.as_ref().unwrap().contains("INT_TO_WORD"));
}

// R-6.8.3
#[test]
fn numbers_of_bits() {
    for (name, bits) in [("bt", 8), ("w", 16), ("dw", 32), ("lw", 64)] {
        for form in ["", "%X"] {
            accepted_all(&[
                &format!("b := {name}.{form}0;"),
                &format!("{name}.{form}{} := b;", bits - 1),
            ]);
            refused_all(
                "E0404",
                &[
                    &format!("b := {name}.{form}{bits};"),
                    &format!("b := {name}.{form}99999999999;"),
                ],
            );
        }
    }
    refused_all(
        "E0412",
        &[
            "b := i.3;",
            "b := b.0;",
            "b := r.0;",
            "b := s.0;",
            "b := w.3.4;",
            "b := t.0;",
            "b := w.x;",
        ],
    );
    assert_eq!(type_of(&all(), "w.3"), "BOOL");
    refused_all("E0401", &["w.3 := 1;", "w.3 := w;", "i := w.3;"]);
}

#[test]
fn undeclared_names() {
    let found = check(&main_with(
        "Speed : INT;",
        "Sped := 1; Sped := Sped + SPED; Nix := 2;",
    ));
    // Each name once.
    assert_eq!(short(&found), [("E0301", 5), ("E0301", 5)]);
    assert_eq!(found[0].help.as_deref(), Some("did you mean Speed?"));
    assert_eq!(found[1].help, None);
}

#[test]
fn an_instance_or_function_is_no_value() {
    let text = |statement: &str| {
        format!(
            "FUNCTION F : INT END_FUNCTION FUNCTION_BLOCK B VAR_OUTPUT q : INT; END_VAR END_FUNCTION_BLOCK {}",
            main_with("x : INT; f : B;", statement)
        )
    };
    accepted(&text("f(); x := f.q;"));
    for (statement, line) in [("x := f;", 5), ("x := B;", 5), ("x := f();", 5)] {
        assert_eq!(errors(&text(statement)), [("E0401", line)], "{statement}");
    }
    let function =
        "FUNCTION F : INT END_FUNCTION PROGRAM P VAR x : INT; END_VAR\nx := F;\nEND_PROGRAM";
    assert_eq!(errors(function), [("E0401", 2)]);
}
