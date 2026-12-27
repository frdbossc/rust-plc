//! Correct programs: what they do when they run.

use plc_core::ProcessImage;
use plc_lang::compile;
use plc_vm::{source_hash, Artifact, Value, VarType, VmState, MAX_VM_OPS};

const MS: u64 = 1_000_000;

struct Plc {
    artifact: Artifact,
    state: VmState,
    io: ProcessImage<8, 8, 8, 8, 0>,
}

impl Plc {
    fn new(source: &str) -> Self {
        let artifact = compile(source).unwrap_or_else(|e| panic!("{}\n{source}", e[0]));
        Self {
            artifact,
            state: VmState::new(),
            io: ProcessImage::new(),
        }
    }

    fn scan(&mut self) {
        self.state
            .execute(&self.artifact.program, MS, &mut self.io)
            .unwrap();
    }

    fn var(&self, name: &str) -> Value {
        let symbol = self.artifact.find(name).unwrap();
        self.state.read(symbol.ty, symbol.index).unwrap()
    }
}

/// Assigns the expression to `%QX0.0` and runs one scan.
fn bool_of(expression: &str) -> bool {
    let mut plc = Plc::new(&format!("%QX0.0 := {expression};"));
    plc.scan();
    plc.io.dq.get(0, 0)
}

/// Assigns the expression to `%QW0` and runs one scan.
fn int_of(expression: &str) -> i32 {
    let mut plc = Plc::new(&format!("%QW0 := {expression};"));
    plc.scan();
    plc.io.aq[0]
}

#[test]
fn compares_real_values() {
    for (expression, expected) in [
        ("1.5 <= 1.5", true),
        ("1.5 >= 1.5", true),
        ("1.5 < 1.5", false),
        ("1.5 > 1.5", false),
        ("1.5 = 1.5", true),
        ("1.5 = 2.5", false),
        ("1.5 <> 2.5", true),
        ("1.5 <> 1.5", false),
        ("1.5 <= 1.4", false),
        ("1.5 >= 1.6", false),
        // INT on either side becomes REAL.
        ("2 <= 2.0", true),
        ("2.0 >= 2", true),
        ("2 = 2.5", false),
        ("2.5 > 2", true),
        ("2 < 2.5", true),
    ] {
        assert_eq!(bool_of(expression), expected, "{expression}");
    }
}

#[test]
fn calculates() {
    for (expression, expected) in [
        ("1 + 2 * 3", 7),
        ("(1 + 2) * 3", 9),
        ("10 - 3 - 2", 5),
        ("7 / 2", 3),
        ("7 / 0", 0),
        ("-3 + 5", 2),
        ("2 - -3", 5),
        ("--4", 4),
        ("-(2 + 3)", -5),
        ("-2147483648", i32::MIN),
        ("- 2147483648", i32::MIN),
        ("--2147483648", i32::MAX),
        ("2147483647", i32::MAX),
        ("2147483647 + 1", i32::MAX),
        ("-2147483648 / -1", i32::MAX),
        // REAL as soon as one side is REAL.
        ("7 / 2.0", 4),
        ("7.0 / 2", 4),
        ("1 + 2 * 1.5", 4),
        ("10 - 1.5 * 2", 7),
        ("(1 + 2) * (3 + 0.5) - 1", 10),
        ("1 / 2 + 0.75", 1),
    ] {
        assert_eq!(int_of(expression), expected, "{expression}");
    }
}

#[test]
fn rounds_real_to_int() {
    for (expression, expected) in [
        ("2.4", 2),
        ("2.5", 2),
        ("2.7", 3),
        ("3.5", 4),
        ("-2.5", -2),
        ("-2.7", -3),
        ("3000000000.0", i32::MAX),
        ("-3000000000.0", i32::MIN),
    ] {
        assert_eq!(int_of(expression), expected, "{expression}");
        let mut plc = Plc::new(&format!("VAR a : INT; END_VAR a := {expression};"));
        plc.scan();
        assert_eq!(plc.var("a"), Value::Int(expected), "{expression}");
    }
}

#[test]
fn boolean_priority_is_not_and_xor_or() {
    for (expression, expected) in [
        ("TRUE OR TRUE AND FALSE", true),
        ("(TRUE OR TRUE) AND FALSE", false),
        ("TRUE XOR TRUE AND FALSE", true),
        ("TRUE OR TRUE XOR TRUE", true),
        ("NOT FALSE AND FALSE", false),
        ("NOT (FALSE AND FALSE)", true),
        ("not NOT True", true),
        ("1 < 2 AND 3 > 2", true),
    ] {
        assert_eq!(bool_of(expression), expected, "{expression}");
    }
}

#[test]
fn names_and_keywords_ignore_case() {
    let mut plc =
        Plc::new("var Abc : int; end_var\naBC := 5; if ABC = 5 then %qw0 := abc; end_if;");
    plc.scan();
    assert_eq!(plc.io.aq[0], 5);
    assert_eq!(plc.artifact.symbols[0].name, "Abc");
}

#[test]
fn symbols_are_in_declaration_order_with_their_retain_mark() {
    let source = "VAR a : INT; b : BOOL; END_VAR
        VAR RETAIN c : INT; d : REAL; END_VAR
        VAR e : BOOL; END_VAR";
    let artifact = compile(source).unwrap();
    let symbols: Vec<_> = artifact
        .symbols
        .iter()
        .map(|s| (s.name.as_str(), s.ty, s.index, s.retain))
        .collect();
    assert_eq!(
        symbols,
        [
            ("a", VarType::Int, 0, false),
            ("b", VarType::Bool, 0, false),
            ("c", VarType::Int, 1, true),
            ("d", VarType::Real, 0, true),
            ("e", VarType::Bool, 1, false),
        ]
    );
    assert_eq!(artifact.source_hash, source_hash(source.as_bytes()));
}

#[test]
fn all_variables_of_a_type_can_be_used() {
    for (ty, count) in [("BOOL", 64), ("INT", 64), ("REAL", 32)] {
        let variables: String = (0..count).map(|i| format!("v{i} : {ty};\n")).collect();
        let artifact = compile(&format!("VAR\n{variables}END_VAR")).unwrap();
        assert_eq!(artifact.symbols.len(), count);
    }
}

#[test]
fn outputs_can_be_read_back() {
    let mut plc = Plc::new("%QW1 := %QW0; %QW0 := %QW0 + 7; %QX0.1 := NOT %QX0.1;");
    plc.scan();
    assert_eq!(plc.io.aq[..2], [7, 0]);
    assert!(plc.io.dq.get(0, 1));
    plc.scan();
    assert_eq!(plc.io.aq[..2], [14, 7]);
    assert!(!plc.io.dq.get(0, 1));
}

#[test]
fn the_highest_addresses_work() {
    let mut plc = Plc::new("%QX7.7 := %IX7.7; %QW7 := %IW7; %QW6 := %ENC3;");
    plc.io.di.set(7, 7, true);
    plc.io.ai[7] = 11;
    plc.io.encoders_in[3].position = 12;
    plc.scan();
    assert!(plc.io.dq.get(7, 7));
    assert_eq!(plc.io.aq[6..], [12, 11]);
}

#[test]
fn if_takes_the_first_true_branch() {
    let mut plc = Plc::new(
        "IF %IW0 = 1 THEN
            %QW0 := 10;
        ELSIF %IW0 = 2 THEN
            IF %IX0.0 THEN %QW0 := 21; ELSE %QW0 := 20; END_IF;
        ELSIF %IW0 <= 3 THEN
            %QW0 := 30;
        ELSE
            %QW0 := 40;
        END_IF
        %QW1 := %QW1 + 1;",
    );
    for (input, bit, expected) in [
        (1, false, 10),
        (2, false, 20),
        (2, true, 21),
        (3, false, 30),
        (4, false, 40),
    ] {
        plc.io.ai[0] = input;
        plc.io.di.set(0, 0, bit);
        plc.scan();
        assert_eq!(plc.io.aq[0], expected, "{input} {bit}");
    }
    assert_eq!(plc.io.aq[1], 5, "code after END_IF always runs");
}

#[test]
fn delay_edge_and_position_work_together() {
    let mut plc = Plc::new(
        "VAR
            Present : BOOL;
            Edge    : BOOL;
            Count   : INT;
        END_VAR

        IF NOT %IX0.0 THEN
            %QX0.0 := FALSE;
            %QX0.1 := FALSE;
        ELSE
            %QX0.0 := TRUE;
            Present := TON(0, %IX0.1, 5);
            Edge := R_TRIG(0, Present);
            IF Edge THEN
                Count := Count + 1;
            END_IF;
            %QX0.1 := Present AND (%ENC0 >= 10000);
        END_IF;",
    );
    plc.io.di.set(0, 0, true);
    plc.io.di.set(0, 1, true);
    plc.io.encoders_in[0].position = 5_000;
    for _ in 0..5 {
        plc.scan();
        assert!(plc.io.dq.get(0, 0));
        assert_eq!(plc.var("Count"), Value::Int(0), "before the 5 ms");
    }
    plc.scan();
    assert_eq!(plc.var("Count"), Value::Int(1));
    assert!(!plc.io.dq.get(0, 1), "position not reached");

    plc.io.encoders_in[0].position = 10_000;
    plc.scan();
    assert!(plc.io.dq.get(0, 1));
    assert_eq!(plc.var("Count"), Value::Int(1), "an edge counts once");

    plc.io.di.set(0, 0, false);
    plc.scan();
    assert_eq!(plc.io.dq.byte(0), 0, "outputs go off in the same scan");
}

#[test]
fn off_delay_and_falling_edge() {
    let mut plc = Plc::new("%QX0.0 := TOF(7, %IX0.0, 2); %QX0.1 := F_TRIG(7, %IX0.0);");
    let mut seen = Vec::new();
    for input in [true, false, false, false] {
        plc.io.di.set(0, 0, input);
        plc.scan();
        seen.push(plc.io.dq.byte(0));
    }
    assert_eq!(seen, [0b01, 0b11, 0b01, 0b00]);
}

#[test]
fn code_after_a_lone_cr_is_not_part_of_the_comment() {
    let mut plc = Plc::new("%QX0.0 := TRUE; // all off\r%QX0.0 := FALSE;");
    plc.scan();
    assert!(!plc.io.dq.get(0, 0));
}

#[test]
fn pid_drives_the_output_with_int_and_real_arguments() {
    let mut plc = Plc::new(
        "VAR Out : REAL; END_VAR
        Out := PID(0, 100, %IW0, 0.5, 0, 0.0);
        %QW0 := Out * 10;
        %QW1 := PID(3, 20.0, %IW0, -1, 0.0, 0.0);",
    );
    plc.io.ai[0] = 50;
    plc.scan();
    assert_eq!(plc.var("Out"), Value::Real(25.0));
    assert_eq!(plc.io.aq[..2], [250, 30]);

    plc.io.ai[0] = -1_000;
    plc.scan();
    assert_eq!(plc.io.aq[..2], [1_000, 0], "limited to 0..100");
}

#[test]
fn each_kind_of_block_has_its_own_ids() {
    compile(
        "%QX0.0 := TON(0, %IX0.0, 1); %QX0.1 := TOF(0, %IX0.0, 1); %QX0.2 := R_TRIG(0, %IX0.0);
        %QX0.3 := F_TRIG(0, %IX0.0); %QW0 := PID(0, 1, 2, 1, 0, 0); %QX0.4 := TON(1, %IX0.0, 1);",
    )
    .unwrap();
}

#[test]
fn a_program_may_use_all_instructions() {
    let source = |n: usize| "%QX0.0 := TRUE;\n".repeat(n);
    let statements = (MAX_VM_OPS - 1) / 2;
    let artifact = compile(&source(statements)).unwrap();
    assert_eq!(artifact.program.len, statements * 2 + 1);
    assert!(compile(&source(statements + 1)).is_err());
}

#[test]
fn an_online_change_keeps_the_layout_only_with_the_same_variables() {
    let base = compile("VAR a : INT; b : BOOL; END_VAR a := 1;").unwrap();
    let same = compile("VAR A : INT; b : BOOL; END_VAR a := 2; b := TRUE;").unwrap();
    assert!(base.same_layout(&same));
    assert_ne!(base.program.crc32, same.program.crc32);
    for other in [
        "VAR b : BOOL; a : INT; END_VAR",
        "VAR a : INT; END_VAR",
        "VAR a : REAL; b : BOOL; END_VAR",
        "VAR RETAIN a : INT; b : BOOL; END_VAR",
        "VAR c : INT; b : BOOL; END_VAR",
    ] {
        assert!(!base.same_layout(&compile(other).unwrap()), "{other}");
    }
}

#[test]
fn a_file_without_statements_is_a_program_that_does_nothing() {
    for source in ["", "\n\n", "// text", "VAR END_VAR"] {
        assert_eq!(compile(source).unwrap().program.len, 1, "{source:?}");
    }
}
