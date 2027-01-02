//! Chapter 18: interfaces, IMPLEMENTS, dynamic dispatch, casts, and limits (R-18.1.1..R-18.2.8,
//! R-19.3.3, R-19.4.4).

use plc_lang::{compile, compile_tasks, Limits, Severity, TaskSpec};
use plc_vm::{Filter, Value};

use crate::run::*;
use crate::support::*;

fn error_codes(text: &str) -> Vec<&'static str> {
    let diags = check(text);
    assert!(
        diags.iter().all(|d| d.code != "E0901"),
        "unexpected E0901:\n{text}\n{diags:#?}"
    );
    diags
        .into_iter()
        .filter(|d| d.severity() == Severity::Error)
        .map(|d| d.code)
        .collect()
}

fn warning_codes(text: &str) -> Vec<&'static str> {
    let diags = check(text);
    assert!(
        diags.iter().all(|d| d.code != "E0901"),
        "unexpected E0901:\n{text}\n{diags:#?}"
    );
    diags
        .into_iter()
        .filter(|d| d.severity() == Severity::Warning)
        .map(|d| d.code)
        .collect()
}

fn assert_error(text: &str, code: &str) {
    let found = error_codes(text);
    assert_eq!(found, [code], "{text}\n{:#?}", check(text));
}

fn assert_has_error(text: &str, code: &str) {
    let found = error_codes(text);
    assert!(
        found.contains(&code),
        "expected {code} in {found:?}\n{text}\n{:#?}",
        check(text)
    );
}

fn assert_no_errors(text: &str) {
    let found = error_codes(text);
    assert_eq!(found, Vec::<&str>::new(), "{text}\n{:#?}", check(text));
}

// R-18.1.1
#[test]
fn interface_declarations_and_forbidden_parts() {
    // Valid INTERFACE with methods (void & returning, inputs/outputs/VAR_IN_OUT) and properties
    // (GET only, SET only, GET + SET), plus an empty INTERFACE.
    accepted(
        "INTERFACE Empty
        END_INTERFACE

        INTERFACE Device
            METHOD Start : BOOL
            VAR_INPUT Speed : REAL := 10.0; END_VAR
            VAR_OUTPUT Started : BOOL; END_VAR
            VAR_IN_OUT Shared : INT; END_VAR
            END_METHOD
            METHOD Stop
            END_METHOD
            PROPERTY Ready : BOOL
                GET END_GET
            END_PROPERTY
            PROPERTY Setpoint : REAL
                GET END_GET
                SET END_SET
            END_PROPERTY
            PROPERTY Command : INT
                SET END_SET
            END_PROPERTY
        END_INTERFACE

        PROGRAM Main END_PROGRAM",
    );

    // VAR section in INTERFACE is refused.
    assert_has_error(
        "INTERFACE Bad
        VAR x : INT; END_VAR
        END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0201",
    );

    // VAR section in INTERFACE METHOD is refused (E0309).
    assert_has_error(
        "INTERFACE Bad
            METHOD M
            VAR x : INT; END_VAR
            END_METHOD
        END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0309",
    );

    // Statements in INTERFACE METHOD, GET, or SET are refused (E0201).
    assert_has_error(
        "INTERFACE Bad
            METHOD M
                IF TRUE THEN ; END_IF;
            END_METHOD
        END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0201",
    );
    assert_has_error(
        "INTERFACE Bad
            PROPERTY P : INT
                GET
                    P := 1;
                END_GET
            END_PROPERTY
        END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0201",
    );
    assert_has_error(
        "INTERFACE Bad
            PROPERTY P : INT
                SET
                    IF P > 0 THEN ; END_IF;
                END_SET
            END_PROPERTY
        END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0201",
    );

    // Access / inheritance modifiers on interface members are refused (E0315).
    for modifier in ["PRIVATE", "PROTECTED", "ABSTRACT", "FINAL", "OVERRIDE"] {
        let method_src = format!(
            "INTERFACE Bad
                METHOD {modifier} M
                END_METHOD
            END_INTERFACE
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&method_src, "E0315");
    }
    for modifier in ["PRIVATE", "PROTECTED", "ABSTRACT", "FINAL"] {
        let prop_src = format!(
            "INTERFACE Bad
                PROPERTY {modifier} P : INT
                    GET END_GET
                END_PROPERTY
            END_INTERFACE
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&prop_src, "E0315");
    }
}

// R-18.1.2
#[test]
fn interface_extends_multiple_diamond_conflict_cycle_depth_and_kind() {
    // Single, multiple, and diamond inheritance all work and run.
    let mut plc = Plc::with(
        "INTERFACE Root
            METHOD Id : INT END_METHOD
        END_INTERFACE
        INTERFACE BranchA EXTENDS Root
            METHOD L : INT END_METHOD
        END_INTERFACE
        INTERFACE BranchB EXTENDS Root
            METHOD R : INT END_METHOD
        END_INTERFACE
        INTERFACE Combined EXTENDS BranchA, BranchB
            METHOD Sum : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Unit IMPLEMENTS Combined
        METHOD Id : INT Id := 1; END_METHOD
        METHOD L : INT L := 2; END_METHOD
        METHOD R : INT R := 3; END_METHOD
        METHOD Sum : INT Sum := 6; END_METHOD
        END_FUNCTION_BLOCK",
        "u : Unit; c : Combined; r : Root; a, b, x, y : INT;",
        "c := u; r := c; a := r.Id(); b := c.L(); x := c.R(); y := c.Sum();",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.a", "Main.b", "Main.x", "Main.y"]),
        "1 2 3 6"
    );

    // Conflicting member signatures from extended interfaces -> E0316.
    assert_error(
        "INTERFACE A
            METHOD M : INT END_METHOD
        END_INTERFACE
        INTERFACE B
            METHOD M : DINT END_METHOD
        END_INTERFACE
        INTERFACE C EXTENDS A, B
        END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0316",
    );
    assert_error(
        "INTERFACE A
            METHOD M VAR_INPUT x : INT; END_VAR END_METHOD
        END_INTERFACE
        INTERFACE B EXTENDS A
            METHOD M VAR_INPUT x : REAL; END_VAR END_METHOD
        END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0316",
    );

    // Self-extension and mutual cycle -> E0308.
    assert_error(
        "INTERFACE A EXTENDS A
        END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0308",
    );
    assert_has_error(
        "INTERFACE A EXTENDS B END_INTERFACE
        INTERFACE B EXTENDS A END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0308",
    );

    // Depth 16 is accepted; depth 17 is refused (E0203).
    let make_chain = |depth: usize| {
        let mut src = String::from("INTERFACE I0 END_INTERFACE\n");
        for i in 1..=depth {
            src += &format!("INTERFACE I{i} EXTENDS I{} END_INTERFACE\n", i - 1);
        }
        src += "PROGRAM Main END_PROGRAM\n";
        src
    };
    assert_no_errors(&make_chain(15));
    assert_has_error(&make_chain(17), "E0203");

    // Extending a non-interface -> E0305.
    assert_error(
        "FUNCTION_BLOCK FB END_FUNCTION_BLOCK
        INTERFACE Bad EXTENDS FB END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0305",
    );
    assert_error(
        "TYPE S : STRUCT x : INT; END_STRUCT; END_TYPE
        INTERFACE Bad EXTENDS S END_INTERFACE
        PROGRAM Main END_PROGRAM",
        "E0305",
    );
}

// R-18.1.3
#[test]
fn function_block_implements_checks_and_abstract_blocks() {
    // Inheriting some members from base block, implementing others, and adding extra SET on a
    // read-only interface property is allowed.
    let mut plc = Plc::with(
        "INTERFACE Device
            METHOD Start : BOOL END_METHOD
            PROPERTY Level : INT GET END_GET END_PROPERTY
        END_INTERFACE
        INTERFACE Named
            METHOD Code : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Base
        VAR lvl : INT; END_VAR
        METHOD Start : BOOL Start := TRUE; END_METHOD
        PROPERTY Level : INT
            GET Level := lvl; END_GET
            SET lvl := Level; END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Pump EXTENDS Base IMPLEMENTS Device, Named
        METHOD Code : INT Code := 42; END_METHOD
        END_FUNCTION_BLOCK",
        "p : Pump; d : Device; n : Named; ok : BOOL; v, c : INT;",
        "p.Level := 7; d := p; n := p; ok := d.Start(); v := d.Level; c := n.Code();",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.ok", "Main.v", "Main.c"]), "TRUE 7 42");

    // Missing method -> E0316.
    assert_error(
        "INTERFACE I METHOD M END_METHOD END_INTERFACE
        FUNCTION_BLOCK B IMPLEMENTS I END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0316",
    );

    // Missing property SET -> E0316.
    assert_error(
        "INTERFACE I PROPERTY P : INT GET END_GET SET END_SET END_PROPERTY END_INTERFACE
        FUNCTION_BLOCK B IMPLEMENTS I
        PROPERTY P : INT GET P := 1; END_GET END_PROPERTY
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0316",
    );

    // Mismatched parameter name, type, order, start value, or result -> E0316.
    for bad_method in [
        "METHOD M : INT VAR_INPUT b : INT := 1; a : BOOL; END_VAR M := 0; END_METHOD",
        "METHOD M : INT VAR_INPUT x : INT := 1; b : BOOL; END_VAR M := 0; END_METHOD",
        "METHOD M : INT VAR_INPUT a : DINT := 1; b : BOOL; END_VAR M := 0; END_METHOD",
        "METHOD M : INT VAR_INPUT a : INT := 2; b : BOOL; END_VAR M := 0; END_METHOD",
        "METHOD M : DINT VAR_INPUT a : INT := 1; b : BOOL; END_VAR M := 0; END_METHOD",
    ] {
        let src = format!(
            "INTERFACE I
                METHOD M : INT VAR_INPUT a : INT := 1; b : BOOL; END_VAR END_METHOD
            END_INTERFACE
            FUNCTION_BLOCK B IMPLEMENTS I
                {bad_method}
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0316");
    }

    // Non-PUBLIC implementation -> E0316.
    for vis in ["PRIVATE", "PROTECTED"] {
        let src = format!(
            "INTERFACE I METHOD M END_METHOD END_INTERFACE
            FUNCTION_BLOCK B IMPLEMENTS I
                METHOD {vis} M END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0316");
    }

    // OVERRIDE on a method that only an interface asks for -> E0315.
    assert_error(
        "INTERFACE I METHOD M END_METHOD END_INTERFACE
        FUNCTION_BLOCK B IMPLEMENTS I
            METHOD OVERRIDE M END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0315",
    );

    // ABSTRACT block may leave interface members out; concrete subclass must implement them.
    let mut plc = Plc::with(
        "INTERFACE I
            METHOD A : INT END_METHOD
            METHOD B : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK ABSTRACT Partial IMPLEMENTS I
        METHOD A : INT A := 10; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Full EXTENDS Partial
        METHOD B : INT B := 20; END_METHOD
        END_FUNCTION_BLOCK",
        "f : Full; i : I; x, y : INT;",
        "i := f; x := i.A(); y := i.B();",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.x", "Main.y"]), "10 20");

    // Concrete subclass still missing an interface member -> E0316.
    assert_error(
        "INTERFACE I
            METHOD A : INT END_METHOD
            METHOD B : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK ABSTRACT Partial IMPLEMENTS I
        METHOD A : INT A := 10; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Incomplete EXTENDS Partial
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0316",
    );
}

// R-18.1.4
#[test]
fn derived_block_inherits_interfaces_of_base() {
    let mut plc = Plc::with(
        "INTERFACE Device
            METHOD Kind : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Base IMPLEMENTS Device
        METHOD Kind : INT Kind := 1; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
        METHOD OVERRIDE Kind : INT Kind := 2; END_METHOD
        END_FUNCTION_BLOCK",
        "b : Base; d : Derived; x, y : Device; r1, r2 : INT;",
        "x := b; y := d; r1 := x.Kind(); r2 := y.Kind();",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.r1", "Main.r2"]), "1 2");
}

// R-18.1.5
#[test]
fn one_method_serves_two_interfaces() {
    let mut plc = Plc::with(
        "INTERFACE A
            METHOD Tick : INT END_METHOD
        END_INTERFACE
        INTERFACE B
            METHOD Tick : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Dual IMPLEMENTS A, B
        VAR n : INT; END_VAR
        METHOD Tick : INT
            n := n + 1;
            Tick := n;
        END_METHOD
        END_FUNCTION_BLOCK",
        "u : Dual; a : A; b : B; x, y : INT;",
        "a := u; b := u; x := a.Tick(); y := b.Tick();",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.x", "Main.y"]), "1 2");
}

// R-18.1.6
#[test]
fn max_32_interfaces_per_block() {
    let make = |count: usize| {
        let mut src = String::new();
        for i in 0..count {
            src += &format!("INTERFACE I{i} END_INTERFACE\n");
        }
        let list: Vec<_> = (0..count).map(|i| format!("I{i}")).collect();
        src += &format!(
            "FUNCTION_BLOCK B IMPLEMENTS {} END_FUNCTION_BLOCK\nPROGRAM Main END_PROGRAM\n",
            list.join(", ")
        );
        src
    };
    assert_no_errors(&make(32));
    assert_error(&make(33), "E0601");

    // Also counts interfaces inherited via EXTENDS of interfaces.
    let mut transitive = String::from("INTERFACE I0 END_INTERFACE\n");
    for i in 1..=15 {
        transitive += &format!("INTERFACE I{i} EXTENDS I{} END_INTERFACE\n", i - 1);
    }
    transitive += "INTERFACE J0 END_INTERFACE\n";
    for i in 1..=15 {
        transitive += &format!("INTERFACE J{i} EXTENDS J{} END_INTERFACE\n", i - 1);
    }
    transitive += "INTERFACE Extra END_INTERFACE\n";
    transitive += "FUNCTION_BLOCK Ok32 IMPLEMENTS I15, J15 END_FUNCTION_BLOCK\n";
    transitive += "PROGRAM Main END_PROGRAM\n";
    assert_no_errors(&transitive);

    let too_many = transitive.replace("IMPLEMENTS I15, J15", "IMPLEMENTS I15, J15, Extra");
    assert_error(&too_many, "E0601");
}

// R-18.2.1
#[test]
fn interface_variable_positions_null_default_and_no_constant() {
    let mut plc = Plc::with(
        "INTERFACE Device
            METHOD Val : INT END_METHOD
        END_INTERFACE
        TYPE
            Slot : STRUCT Dev : Device; END_STRUCT;
        END_TYPE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR v : INT; END_VAR
        METHOD Val : INT Val := v; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION Pick : Device
        VAR_INPUT d : Device; END_VAR
            Pick := d;
        END_FUNCTION
        VAR_GLOBAL
            GDev : Device;
        END_VAR",
        "Line : ARRAY[1..2] OF Device; s : Slot; r : Device; is_null : BOOL;",
        "is_null := (Line[1] = NULL) AND (s.Dev = NULL) AND (GDev = NULL) AND (r = NULL);
         r := Pick(Line[2]);",
    );
    plc.scan();
    assert_eq!(plc.show("Main.is_null"), "TRUE");
    assert_eq!(plc.get("Main.r"), Value::Path(None));

    // No CONSTANT interface (R-19.1.7) -> E0305.
    assert_error(
        "INTERFACE Device END_INTERFACE
        PROGRAM Main
        VAR CONSTANT d : Device := NULL; END_VAR
        END_PROGRAM",
        "E0305",
    );
    assert_error(
        "INTERFACE Device END_INTERFACE
        TYPE Box : STRUCT d : Device; END_STRUCT; END_TYPE
        PROGRAM Main
        VAR CONSTANT b : Box; END_VAR
        END_PROGRAM",
        "E0305",
    );
}

// R-18.2.2
#[test]
fn interface_assignment_widening_this_e0317_and_cross_program_call() {
    // Widening (Sub -> Base), THIS -> interface, indexed instance, VAR_IN_OUT, and calling
    // through an interface variable owned by another PROGRAM.
    let src = "INTERFACE Base
            METHOD Get : INT END_METHOD
        END_INTERFACE
        INTERFACE Sub EXTENDS Base
            METHOD Bump END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Sub
        VAR n : INT; END_VAR
        METHOD Get : INT Get := n; END_METHOD
        METHOD Bump n := n + 1; END_METHOD
        METHOD AsBase : Base AsBase := THIS; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION Bind : Base
        VAR_IN_OUT p : Pump; END_VAR
            Bind := p;
        END_FUNCTION
        PROGRAM Other
        VAR
            p : Pump;
            Dev : Sub;
        END_VAR
            Dev := p;
        END_PROGRAM
        PROGRAM Main
        VAR
            pumps : ARRAY[1..2] OF Pump;
            s : Sub;
            b1, b2, b3 : Base;
            x, y : INT;
        END_VAR
            s := pumps[2];
            s.Bump();
            b1 := s;
            b2 := pumps[2].AsBase();
            b3 := Bind(pumps[2]);
            x := b1.Get() + b2.Get() + b3.Get();
            Other.Dev.Bump();
            y := Other.Dev.Get();
        END_PROGRAM";
    let tasks = [TaskSpec {
        name: "main".to_string(),
        every_scans: 1,
        programs: vec!["Other".to_string(), "Main".to_string()],
    }];
    let out = compile_tasks(&[source("src/a.st", src)], &Limits::default(), &tasks);
    let artifact = out
        .artifact
        .unwrap_or_else(|| panic!("{:#?}", out.diagnostics));
    let mut machine = plc_vm::Machine::new(artifact.program.clone());
    machine
        .scan(10 * MS as u64, &mut plc_vm::IoBytes::default())
        .expect("scan");
    let get = |path: &str| {
        let leaf = artifact.symbols.find(path).unwrap();
        text_of(&artifact.symbols.read(&leaf, machine.data()).unwrap())
    };
    assert_eq!(format!("{} {}", get("Main.x"), get("Main.y")), "3 1");

    // Wrong type on right side -> E0401.
    assert_error(
        "INTERFACE A END_INTERFACE
        FUNCTION_BLOCK Plain END_FUNCTION_BLOCK
        PROGRAM Main
        VAR a : A; p : Plain; END_VAR
            a := p;
        END_PROGRAM",
        "E0401",
    );
    assert_error(
        "INTERFACE A END_INTERFACE
        INTERFACE B END_INTERFACE
        PROGRAM Main
        VAR a : A; b : B; END_VAR
            a := b;
        END_PROGRAM",
        "E0401",
    );

    // Instance in another PROGRAM -> E0317.
    assert_has_error(
        "INTERFACE I END_INTERFACE
        FUNCTION_BLOCK P IMPLEMENTS I END_FUNCTION_BLOCK
        PROGRAM Other VAR p : P; END_VAR END_PROGRAM
        PROGRAM Main VAR d : I; END_VAR d := Other.p; END_PROGRAM",
        "E0317",
    );

    // VAR_TEMP and FUNCTION local instances cannot exist at all (E0305), so they can never be
    // assigned to an interface.
    assert_has_error(
        "INTERFACE I END_INTERFACE
        FUNCTION_BLOCK P IMPLEMENTS I END_FUNCTION_BLOCK
        PROGRAM Main
        VAR d : I; END_VAR
        VAR_TEMP t : P; END_VAR
            d := t;
        END_PROGRAM",
        "E0305",
    );
    assert_has_error(
        "INTERFACE I END_INTERFACE
        FUNCTION_BLOCK P IMPLEMENTS I END_FUNCTION_BLOCK
        FUNCTION F : I
        VAR p : P; END_VAR
            F := p;
        END_FUNCTION
        PROGRAM Main END_PROGRAM",
        "E0305",
    );
}

// R-18.2.3
#[test]
fn interface_start_values_and_scope_rules() {
    let mut plc = Plc::new(
        "INTERFACE Device
            METHOD Id : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR_INPUT Tag : INT; END_VAR
        METHOD Id : INT Id := Tag; END_METHOD
        END_FUNCTION_BLOCK
        VAR_GLOBAL
            G1 : Pump := (Tag := 10);
            GLink : Device := Main.Belts[2];
        END_VAR
        PROGRAM Main
        VAR
            Belts : ARRAY[1..2] OF Pump := [(Tag := 20), (Tag := 30)];
            Line : ARRAY[1..3] OF Device := [G1, Main.Belts[1], Main.Belts[2]];
            Empty : Device := NULL;
            s : INT;
            g : INT;
            z : BOOL;
        END_VAR
            s := Line[1].Id() + Line[2].Id() + Line[3].Id();
            g := GLink.Id();
            z := Empty = NULL;
        END_PROGRAM",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.s", "Main.g", "Main.z"]), "60 30 TRUE");

    // Non-constant index in start value -> E0403.
    assert_error(
        "INTERFACE I END_INTERFACE
        FUNCTION_BLOCK P IMPLEMENTS I END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            i : INT := 1;
            ps : ARRAY[1..2] OF P;
            d : I := Main.ps[i];
        END_VAR
        END_PROGRAM",
        "E0403",
    );

    // Other PROGRAM instance as start value in PROGRAM -> E0317.
    assert_has_error(
        "INTERFACE I END_INTERFACE
        FUNCTION_BLOCK P IMPLEMENTS I END_FUNCTION_BLOCK
        PROGRAM Other VAR p : P; END_VAR END_PROGRAM
        PROGRAM Main VAR d : I := Other.p; END_VAR END_PROGRAM",
        "E0317",
    );

    // PROGRAM instance as start value in FUNCTION_BLOCK -> E0317.
    assert_error(
        "INTERFACE I END_INTERFACE
        FUNCTION_BLOCK P IMPLEMENTS I END_FUNCTION_BLOCK
        FUNCTION_BLOCK Holder VAR d : I := Main.p; END_VAR END_FUNCTION_BLOCK
        PROGRAM Main VAR p : P; h : Holder; END_VAR END_PROGRAM",
        "E0317",
    );
}

// R-18.2.4
#[test]
fn interface_dispatch_null_fault_zero_instances_and_eval_order() {
    // 1. Dynamic dispatch of method and property GET/SET.
    let mut plc = Plc::with(
        "INTERFACE Device
            METHOD Add : INT VAR_INPUT n : INT; END_VAR END_METHOD
            PROPERTY Value : INT GET END_GET SET END_SET END_PROPERTY
        END_INTERFACE
        FUNCTION_BLOCK Fast IMPLEMENTS Device
        VAR v : INT; END_VAR
        METHOD Add : INT VAR_INPUT n : INT; END_VAR v := v + n * 2; Add := v; END_METHOD
        PROPERTY Value : INT GET Value := v; END_GET SET v := Value; END_SET END_PROPERTY
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Slow IMPLEMENTS Device
        VAR v : INT; END_VAR
        METHOD Add : INT VAR_INPUT n : INT; END_VAR v := v + n; Add := v; END_METHOD
        PROPERTY Value : INT GET Value := v; END_GET SET v := Value; END_SET END_PROPERTY
        END_FUNCTION_BLOCK",
        "f : Fast; s : Slow; d : Device; a, b : INT;",
        "d := f; d.Value := 5; a := d.Add(3);
         d := s; d.Value := 5; b := d.Add(3);",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.a", "Main.b"]), "11 8");

    // 2. Interface with 0 concrete instances compiles without E0901 and faults F0006 on NULL.
    let mut plc = Plc::with(
        "INTERFACE Ghost
            METHOD Ping VAR_INPUT x : INT; END_VAR END_METHOD
        END_INTERFACE",
        "g : Ghost;",
        "g.Ping(1);",
    );
    let msg = plc.fault();
    assert!(msg.contains("F0006"), "{msg}");

    // 3. F0006 fires BEFORE arguments run.
    let mut plc = Plc::with(
        "INTERFACE Device
            METHOD Take VAR_INPUT x : INT; END_VAR END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        METHOD Take VAR_INPUT x : INT; END_VAR END_METHOD
        END_FUNCTION_BLOCK
        VAR_GLOBAL ArgRan : BOOL; END_VAR
        FUNCTION Side : INT
            ArgRan := TRUE;
            Side := 1;
        END_FUNCTION",
        "p : Pump; d : Device;",
        "d.Take(Side());",
    );
    let msg = plc.fault();
    assert!(msg.contains("F0006"), "{msg}");
    assert_eq!(plc.show("ArgRan"), "FALSE");

    // 4. Argument mutating `d` does NOT change which instance is called.
    let mut plc = Plc::with(
        "INTERFACE Device
            METHOD SetX VAR_INPUT v : INT; END_VAR END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR X : INT; END_VAR
        METHOD SetX VAR_INPUT v : INT; END_VAR X := v; END_METHOD
        END_FUNCTION_BLOCK
        VAR_GLOBAL
            P1, P2 : Pump;
            Cur : Device;
        END_VAR
        FUNCTION Swap : INT
            Cur := P2;
            Swap := 99;
        END_FUNCTION",
        "",
        "Cur := P1; Cur.SetX(Swap());",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["P1.X", "P2.X"]), "99 0");
    assert_eq!(plc.get("Cur"), Value::Path(Some("P2".to_string())));

    // 5. `d.P := F()` evaluates `F()` BEFORE checking `d` (R-17.2.1): if `F()` binds `d` from NULL
    //    to `P1`, the write succeeds on `P1` without F0006.
    let mut plc = Plc::with(
        "INTERFACE Device
            PROPERTY Val : INT GET END_GET SET END_SET END_PROPERTY
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR v : INT; END_VAR
        PROPERTY Val : INT GET Val := v; END_GET SET v := Val; END_SET END_PROPERTY
        END_FUNCTION_BLOCK
        VAR_GLOBAL
            P1 : Pump;
            Cur : Device;
        END_VAR
        FUNCTION BindAndGive : INT
            Cur := P1;
            BindAndGive := 77;
        END_FUNCTION",
        "",
        "Cur.Val := BindAndGive();",
    );
    plc.scan();
    assert_eq!(plc.show("P1.v"), "77");

    // 6. Calling body through interface -> E0501; accessing field -> E0412; F().M() -> E0201.
    assert_error(
        "INTERFACE I METHOD M END_METHOD END_INTERFACE
        PROGRAM Main VAR d : I; END_VAR d(); END_PROGRAM",
        "E0501",
    );
    assert_error(
        "INTERFACE I METHOD M END_METHOD END_INTERFACE
        PROGRAM Main VAR d : I; x : INT; END_VAR x := d.Speed; END_PROGRAM",
        "E0412",
    );
    assert_has_error(
        "INTERFACE I METHOD M END_METHOD END_INTERFACE
        FUNCTION F : I END_FUNCTION
        PROGRAM Main F().M(); END_PROGRAM",
        "E0201",
    );
}

// R-18.2.5
#[test]
fn interface_equality_and_forbidden_comparisons() {
    let mut plc = Plc::with(
        "INTERFACE Base
            METHOD M : INT END_METHOD
        END_INTERFACE
        INTERFACE Sub EXTENDS Base
            METHOD N : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Sub
        METHOD M : INT M := 1; END_METHOD
        METHOD N : INT N := 2; END_METHOD
        METHOD IsMe : BOOL VAR_INPUT b : Base; END_VAR IsMe := b = THIS; END_METHOD
        END_FUNCTION_BLOCK",
        "p1, p2 : Pump; b1, b2 : Base; s : Sub;
         c1, c2, c3, c4, c5, c6, c7 : BOOL;",
        "c1 := (b1 = NULL) AND (b1 = b2) AND NOT (b1 <> NULL);
         b1 := p1; s := p1; b2 := p2;
         c2 := (b1 <> NULL) AND (NULL <> b1);
         c3 := b1 = s;
         c4 := b1 <> b2;
         c5 := b1 = p1;
         c6 := b1 <> p2;
         c7 := p1.IsMe(b1);",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&[
            "Main.c1", "Main.c2", "Main.c3", "Main.c4", "Main.c5", "Main.c6", "Main.c7"
        ]),
        "TRUE TRUE TRUE TRUE TRUE TRUE TRUE"
    );

    // Unrelated interfaces, integer 0, and ordering operators -> E0401.
    for expr in [
        "a = b", "a <> b", "a = 0", "a < a", "a <= a", "a > a", "a >= a",
    ] {
        let src = format!(
            "INTERFACE A END_INTERFACE
            INTERFACE B END_INTERFACE
            PROGRAM Main
            VAR a : A; b : B; ok : BOOL; END_VAR
                ok := {expr};
            END_PROGRAM"
        );
        assert_error(&src, "E0401");
    }
}

// R-18.2.6
#[test]
fn interface_narrowing_and_cross_cast() {
    let mut plc = Plc::with(
        "INTERFACE Device
            METHOD Id : INT END_METHOD
        END_INTERFACE
        INTERFACE Heater
            METHOD Power : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Boiler IMPLEMENTS Device, Heater
        METHOD Id : INT Id := 1; END_METHOD
        METHOD Power : INT Power := 500; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Fan IMPLEMENTS Device
        METHOD Id : INT Id := 2; END_METHOD
        END_FUNCTION_BLOCK",
        "b : Boiler; f : Fan; d : Device; h : Heater;
         ok1, ok2, ok3 : BOOL; pw : INT;",
        "d := b;
         h ?= d;
         ok1 := h <> NULL;
         IF h <> NULL THEN pw := h.Power(); END_IF;
         d := f;
         h ?= d;
         ok2 := h = NULL;
         d := NULL;
         h ?= d;
         ok3 := h = NULL;",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.ok1", "Main.pw", "Main.ok2", "Main.ok3"]),
        "TRUE 500 TRUE TRUE"
    );

    // Right side of ?= must be an interface -> E0401.
    assert_error(
        "INTERFACE Device END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device END_FUNCTION_BLOCK
        PROGRAM Main
        VAR p : Pump; d : Device; END_VAR
            d ?= p;
        END_PROGRAM",
        "E0401",
    );
    assert_error(
        "INTERFACE Device END_INTERFACE
        PROGRAM Main
        VAR d : Device; n : INT; END_VAR
            d ?= n;
        END_PROGRAM",
        "E0401",
    );
}

// R-18.2.7
#[test]
fn interface_assignment_and_start_count_as_use_for_w0102() {
    // Used only via assignment or start value -> no W0102 for p1 / p2.
    let diags = warning_codes(
        "INTERFACE Device METHOD M END_METHOD END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        METHOD M END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p1, p2 : Pump;
            d1 : Device := Main.p1;
            d2 : Device;
        END_VAR
            d2 := p2;
            d1.M();
            d2.M();
        END_PROGRAM",
    );
    assert_eq!(diags, Vec::<&str>::new());

    // Unused instance p_unused still gets W0102.
    let diags = check(
        "INTERFACE Device METHOD M END_METHOD END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        METHOD M END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p1, p_unused : Pump;
            d1 : Device := Main.p1;
        END_VAR
            d1.M();
        END_PROGRAM",
    );
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0].code, "W0102");
    assert!(diags[0].message.contains("p_unused"), "{diags:#?}");
}

// R-18.2.8
#[test]
fn interface_multi_task_retain_and_row_limit_message() {
    // 1. Two tasks: one binds an instance, the other reads/calls through an interface variable
    //    without false E0314 or W0106 (Trap 7).
    let src = "INTERFACE Device
            METHOD Tick END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR Count : INT; END_VAR
        METHOD Tick Count := Count + 1; END_METHOD
        END_FUNCTION_BLOCK
        VAR_GLOBAL
            P1 : Pump;
            Cur : Device := P1;
        END_VAR
        PROGRAM Fast
            Cur.Tick();
        END_PROGRAM
        PROGRAM Slow
            IF Cur <> NULL THEN
                Cur.Tick();
            END_IF;
        END_PROGRAM";
    let tasks = [
        TaskSpec {
            name: "fast".to_string(),
            every_scans: 1,
            programs: vec!["Fast".to_string()],
        },
        TaskSpec {
            name: "slow".to_string(),
            every_scans: 10,
            programs: vec!["Slow".to_string()],
        },
    ];
    let out = compile_tasks(&[source("src/a.st", src)], &Limits::default(), &tasks);
    assert!(out.artifact.is_some(), "{:#?}", out.diagnostics);
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.code != "E0314" && d.code != "W0106"),
        "{:#?}",
        out.diagnostics
    );

    // 2. Online change / RETAIN preserves an interface variable even when its target shifts in
    //    memory (and target itself is not RETAIN).
    let v1 = "INTERFACE Device METHOD Inc : INT END_METHOD END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR n : INT; END_VAR
        METHOD Inc : INT n := n + 1; Inc := n; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR RETAIN
            d : Device;
            init : BOOL;
        END_VAR
        VAR
            p : Pump;
            last : INT;
        END_VAR
            IF NOT init THEN d := p; init := TRUE; END_IF;
            last := d.Inc();
        END_PROGRAM";
    let v2 = v1.replace("p : Pump;", "pad : ARRAY[1..16] OF DINT; p : Pump;");
    let mut plc1 = Plc::new(v1);
    plc1.scan();
    assert_eq!(plc1.show("Main.last"), "1");

    let mut plc2 = plc1.change_to(Plc::new(&v2), Filter::Retained);
    plc2.scan();
    assert_eq!(plc2.get("Main.d"), Value::Path(Some("Main.p".to_string())));
    assert_eq!(plc2.show("Main.last"), "1");

    // 3. Trap 12 (R-12.1.12): blocks implementing an interface count toward the 262,144-row limit
    //    and the E0601 message mentions blocks that implement an interface.
    let big = "INTERFACE I METHOD M END_METHOD END_INTERFACE
        FUNCTION_BLOCK B IMPLEMENTS I
        METHOD M END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Pair
        VAR a, b : B; END_VAR
        METHOD M a.M(); b.M(); END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            x : ARRAY[1..140000] OF Pair;
        END_VAR
            x[1].M();
        END_PROGRAM";
    let out = compile(&[source("src/a.st", big)], &Limits::default());
    assert!(out.artifact.is_none());
    let err = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E0601")
        .unwrap_or_else(|| panic!("expected E0601, got {:#?}", out.diagnostics));
    assert!(
        err.message.contains("interface"),
        "expected E0601 message to mention interface: {}",
        err.message
    );
}

// R-19.3.3
#[test]
fn interface_target_has_no_deref_path_and_retain_flag_is_recorded() {
    let mut plc = Plc::new(
        "INTERFACE Device
            METHOD Read : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR Speed : INT := 42; END_VAR
        METHOD Read : INT Read := Speed; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR RETAIN
            d : Device;
        END_VAR
        VAR
            p : Pump;
        END_VAR
            d := p;
        END_PROGRAM",
    );
    plc.scan();
    let symbols = &plc.artifact.symbols;

    // `Main.d` exists, is retained, and reads as the real path `"Main.p"`.
    let leaf = symbols.find("Main.d").expect("Main.d");
    assert!(leaf.flags.retain);
    assert_eq!(plc.get("Main.d"), Value::Path(Some("Main.p".to_string())));

    // Dereferenced paths do not exist; the target is only under its real path.
    assert!(symbols.find("Main.d^").is_none());
    assert!(symbols.find("Main.d^.Speed").is_none());
    assert!(symbols.find("Main.d.Speed").is_none());
    assert!(symbols.find("Main.p.Speed").is_some());

    let leaves: Vec<_> = symbols.leaves("Main.d").map(|(p, _)| p).collect();
    assert_eq!(leaves, ["Main.d"]);
}

// R-19.4.4
#[test]
fn max_links_limit_is_4096() {
    let make = |n: usize| {
        format!(
            "INTERFACE Device END_INTERFACE
            PROGRAM Main
            VAR
                Line : ARRAY[1..{n}] OF Device;
            END_VAR
            END_PROGRAM"
        )
    };
    let ok = compile(&[source("src/a.st", &make(4096))], &Limits::default());
    assert!(ok.artifact.is_some(), "{:#?}", ok.diagnostics);

    let too_many = compile(&[source("src/a.st", &make(4097))], &Limits::default());
    assert!(too_many.artifact.is_none());
    assert!(
        too_many.diagnostics.iter().any(|d| d.code == "E0601"),
        "{:#?}",
        too_many.diagnostics
    );
}

#[test]
fn link_with_variable_index_is_not_plain_for_short_circuit() {
    // Trap 9: Link(Pumps[i]) with a runtime index can fault F0001, so AND/OR must short-circuit
    // instead of evaluating eagerly.
    let mut plc = Plc::with(
        "INTERFACE Device END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device END_FUNCTION_BLOCK",
        "Pumps : ARRAY[1..2] OF Pump; d : Device := Main.Pumps[1]; i : INT := 99; ok1 : BOOL; ok2 : BOOL;",
        "ok1 := (i >= 1 AND i <= 2) AND (d = Pumps[i]);
         ok2 := (i > 2) OR (d = Pumps[i]);",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.ok1", "Main.ok2"]), "FALSE TRUE");
}
