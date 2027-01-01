//! Chapter 17: methods, properties, inheritance, THIS/SUPER, and calls that come back.

use plc_lang::tree::{Base, Class, ExpressionKind, PouRole, StatementKind, Target};
use plc_lang::{analyze, compile, Limits, Severity};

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

fn assert_all_error(text: &str, code: &str) {
    let found = error_codes(text);
    assert!(
        !found.is_empty() && found.iter().all(|c| *c == code),
        "expected only {code}, got {found:?}\n{text}\n{:#?}",
        check(text)
    );
}

fn assert_no_errors(text: &str) {
    let found = error_codes(text);
    assert_eq!(found, Vec::<&str>::new(), "{text}\n{:#?}", check(text));
}

// R-17.1.1
#[test]
fn methods_stand_in_function_blocks_between_sections_and_body() {
    // Methods only (no body), body only (no methods), multiple methods + body, intermixed with
    // properties.
    accepted(
        "FUNCTION_BLOCK OnlyMethods
        VAR
            Count : INT;
        END_VAR
        METHOD Inc
            Count := Count + 1;
        END_METHOD
        METHOD GetCount : INT
            GetCount := Count;
        END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK BothParts
        VAR
            Value : INT;
        END_VAR
        METHOD SetVal
        VAR_INPUT
            v : INT;
        END_VAR
            Value := v;
        END_METHOD
        PROPERTY Cur : INT
        GET
            Cur := Value;
        END_GET
        END_PROPERTY
        METHOD Clear
            Value := 0;
        END_METHOD
            Value := Value + 1;
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            a : OnlyMethods;
            b : BothParts;
            n : INT;
        END_VAR
            a.Inc();
            n := a.GetCount();
            b();
            b.SetVal(v := n);
            n := b.Cur;
            b.Clear();
        END_PROGRAM",
    );

    // METHOD or PROPERTY after body statements -> E0201.
    assert_error(
        "FUNCTION_BLOCK Bad1
        VAR x : INT; END_VAR
            x := 1;
        METHOD M
            x := 2;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0201",
    );
    assert_error(
        "FUNCTION_BLOCK Bad2
        VAR x : INT; END_VAR
            x := 1;
        PROPERTY P : INT
        GET
            P := x;
        END_GET
        END_PROPERTY
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0201",
    );
    // Variable section after METHOD -> E0201.
    assert_error(
        "FUNCTION_BLOCK Bad3
        METHOD M
        END_METHOD
        VAR x : INT; END_VAR
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0201",
    );

    // METHOD and PROPERTY in PROGRAM or FUNCTION -> E0204.
    assert_error(
        "PROGRAM Main
        METHOD M
        END_METHOD
        END_PROGRAM",
        "E0204",
    );
    assert_error(
        "FUNCTION F : INT
        METHOD M
        END_METHOD
            F := 1;
        END_FUNCTION
        PROGRAM Main END_PROGRAM",
        "E0204",
    );
    assert_error(
        "PROGRAM Main
        PROPERTY P : INT
        GET
            P := 1;
        END_GET
        END_PROPERTY
        END_PROGRAM",
        "E0204",
    );
    assert_error(
        "FUNCTION F : INT
        PROPERTY P : INT
        GET
            P := 1;
        END_GET
        END_PROPERTY
            F := 1;
        END_FUNCTION
        PROGRAM Main END_PROGRAM",
        "E0204",
    );
}

// R-17.1.2
#[test]
fn method_result_and_void_methods() {
    let text = "
        TYPE
            Pair : STRUCT a, b : INT; END_STRUCT;
            Mode : (Off, On);
            Row : ARRAY[1..2] OF INT;
        END_TYPE

        FUNCTION_BLOCK Motor
        VAR
            Running : BOOL;
        END_VAR
        METHOD Start : BOOL
            Start := NOT Running;
            Running := Start OR Running;
        END_METHOD
        METHOD Stop
            Running := FALSE;
        END_METHOD
        METHOD MakePair : Pair
            MakePair.a := 1;
            MakePair.b := 2;
        END_METHOD
        METHOD GetMode : Mode
            GetMode := Mode#On;
        END_METHOD
        METHOD GetRow : Row
            GetRow[1] := 10;
        END_METHOD
        METHOD Label : STRING[8]
            Label := 'M1';
        END_METHOD
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            m : Motor;
            ok : BOOL;
            p : Pair;
            md : Mode;
            r : Row;
            s : STRING[8];
        END_VAR
            ok := m.Start();
            m.Start();
            m.Stop();
            p := m.MakePair();
            md := m.GetMode();
            r := m.GetRow();
            s := m.Label();
        END_PROGRAM
    ";
    let analysis = analyze(&[source("src/a.st", text)]);
    assert_eq!(analysis.diagnostics, []);
    let start_pou = analysis
        .checked
        .pous
        .iter()
        .find(|p| matches!(p.role, PouRole::Method { .. }) && p.name == "Start")
        .expect("Start method POU");
    assert_eq!(start_pou.variables[0].name, "Start");
    assert_eq!(start_pou.variables[0].class, Class::Result);

    // Void method cannot be used as a value -> E0401.
    for stmt in [
        "ok := m.Stop();",
        "x := 1 + m.Stop();",
        "IF m.Stop() THEN END_IF;",
        "x := MAX(m.Stop(), 1);",
    ] {
        let src = format!(
            "FUNCTION_BLOCK Motor
            METHOD Stop
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main
            VAR m : Motor; ok : BOOL; x : INT; END_VAR
                {stmt}
            END_PROGRAM"
        );
        assert_error(&src, "E0401");
    }

    // Returning a block (standard, user FB, or array of blocks) -> E0305.
    for ret in [
        "TON",
        "Helper",
        "ARRAY[1..2] OF TON",
        "ARRAY[1..2] OF Helper",
    ] {
        let src = format!(
            "FUNCTION_BLOCK Helper END_FUNCTION_BLOCK
            FUNCTION_BLOCK Bad
            METHOD Get : {ret}
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0305");
    }
}

// R-17.1.3
#[test]
fn method_sections_and_forbidden_storage() {
    // All 7 allowed sections, plus VAR_IN_OUT of standard and user block types.
    accepted(
        "VAR_GLOBAL
            g_scale : INT := 2;
        END_VAR
        FUNCTION_BLOCK Helper
        VAR
            v : INT;
        END_VAR
        METHOD Bump
            v := v + 1;
        END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Worker
        METHOD Run : INT
        VAR_INPUT
            a : INT := 1;
        END_VAR
        VAR_OUTPUT
            doubled : INT := 0;
        END_VAR
        VAR_IN_OUT
            io : INT;
            t : TON;
            h : Helper;
        END_VAR
        VAR
            local_v : INT := 3;
        END_VAR
        VAR_TEMP
            tmp : INT := 4;
        END_VAR
        VAR CONSTANT
            K : INT := 5;
        END_VAR
        VAR_EXTERNAL
            g_scale : INT;
        END_VAR
            t(IN := TRUE, PT := T#1s);
            h.Bump();
            doubled := (a + local_v + tmp + K) * g_scale;
            io := doubled;
            Run := io;
        END_METHOD
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            w : Worker;
            h : Helper;
            t : TON;
            x, y, r : INT;
        END_VAR
            r := w.Run(a := 2, io := x, t := t, h := h, doubled => y);
        END_PROGRAM",
    );

    // RETAIN in a method -> E0309.
    assert_error(
        "FUNCTION_BLOCK B
        METHOD M
        VAR RETAIN
            x : INT;
        END_VAR
            x := 1;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0309",
    );

    // VAR_INST in a method -> E0204.
    let var_inst_codes = error_codes(
        "FUNCTION_BLOCK B
        METHOD M
        VAR_INST
            x : INT;
        END_VAR
            x := 1;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
    );
    assert!(
        var_inst_codes.contains(&"E0204"),
        "expected E0204 for VAR_INST, got {var_inst_codes:?}"
    );

    // Instance variable (standard block, user FB, or array of blocks) in method VAR / VAR_INPUT /
    // VAR_OUTPUT / VAR_TEMP -> E0305.
    for section in ["VAR", "VAR_INPUT", "VAR_OUTPUT", "VAR_TEMP"] {
        for ty in ["TON", "Helper", "ARRAY[1..2] OF TON"] {
            let src = format!(
                "FUNCTION_BLOCK Helper END_FUNCTION_BLOCK
                FUNCTION_BLOCK B
                METHOD M
                {section}
                    inst : {ty};
                END_VAR
                END_METHOD
                END_FUNCTION_BLOCK
                PROGRAM Main END_PROGRAM"
            );
            assert_error(&src, "E0305");
        }
    }
}

// R-17.1.4
#[test]
fn method_access_to_block_members() {
    // Method reads VAR_INPUT and VAR CONSTANT, reads/writes VAR_OUTPUT and VAR, calls block
    // methods and reads/writes block properties without a prefix.
    accepted(
        "FUNCTION_BLOCK Motor
        VAR_INPUT
            MaxSpeed : REAL := 100.0;
        END_VAR
        VAR_OUTPUT
            Running : BOOL;
        END_VAR
        VAR
            Raw : REAL;
            Timer : TON;
        END_VAR
        VAR CONSTANT
            Scale : REAL := 10.0;
        END_VAR
        PROPERTY Speed : REAL
        GET
            Speed := Raw / Scale;
        END_GET
        SET
            Raw := Speed * Scale;
        END_SET
        END_PROPERTY
        METHOD PRIVATE Touch
            Timer(IN := Running, PT := T#1s);
        END_METHOD
        METHOD Start : REAL
            IF MaxSpeed > 0.0 THEN
                Running := TRUE;
                Speed := MaxSpeed;
                Touch();
            END_IF;
            Start := Speed;
        END_METHOD
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            m : Motor;
            s : REAL;
        END_VAR
            s := m.Start();
        END_PROGRAM",
    );

    // Writing block VAR_INPUT from a method -> E0402.
    for stmt in ["MaxSpeed := 10.0;", "THIS.MaxSpeed := 10.0;"] {
        let src = format!(
            "FUNCTION_BLOCK Motor
            VAR_INPUT MaxSpeed : REAL; END_VAR
            METHOD Bad
                {stmt}
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0402");
    }

    // Writing block VAR CONSTANT from a method -> E0402.
    assert_error(
        "FUNCTION_BLOCK Motor
        VAR CONSTANT K : INT := 1; END_VAR
        METHOD Bad
            K := 2;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0402",
    );

    // Accessing block VAR_TEMP or VAR_IN_OUT from a method (read or write, bare or via THIS) ->
    // E0412.
    for stmt in [
        "x := tmp;",
        "tmp := 1;",
        "x := THIS.tmp;",
        "THIS.tmp := 1;",
        "x := io;",
        "io := 1;",
        "x := THIS.io;",
        "THIS.io := 1;",
    ] {
        let src = format!(
            "FUNCTION_BLOCK Motor
            VAR_TEMP tmp : INT; END_VAR
            VAR_IN_OUT io : INT; END_VAR
            METHOD Bad
            VAR x : INT; END_VAR
                {stmt}
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0412");
    }
}

// R-17.1.5
#[test]
fn block_member_name_collisions_and_method_shadowing() {
    // Duplicate names within the same block across variables, methods, and properties -> E0302.
    let duplicates = [
        "FUNCTION_BLOCK B VAR Foo : INT; END_VAR METHOD Foo END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B VAR_INPUT Foo : INT; END_VAR METHOD foo END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B VAR_OUTPUT Foo : INT; END_VAR PROPERTY Foo : INT GET Foo := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B VAR_TEMP Foo : INT; END_VAR METHOD Foo END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B VAR_IN_OUT Foo : INT; END_VAR PROPERTY Foo : INT GET Foo := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B METHOD Foo END_METHOD PROPERTY foo : INT GET foo := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B METHOD Foo END_METHOD METHOD FOO END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B PROPERTY Foo : INT GET Foo := 1; END_GET END_PROPERTY PROPERTY foo : INT GET foo := 2; END_GET END_PROPERTY END_FUNCTION_BLOCK",
    ];
    for fb in duplicates {
        let src = format!("{fb}\nPROGRAM Main END_PROGRAM");
        assert_error(&src, "E0302");
    }

    // Method local variable hiding a block variable -> W0105, and THIS.Name reaches the hidden
    // block member (proven by distinct types: local is INT, block field is REAL).
    let shadow_var = "
        FUNCTION_BLOCK B
        VAR
            Speed : REAL;
        END_VAR
        METHOD SetBoth
        VAR_INPUT
            Speed : INT;
        END_VAR
            THIS.Speed := INT_TO_REAL(Speed);
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR b : B; END_VAR
            b.SetBoth(Speed := 42);
        END_PROGRAM
    ";
    assert_no_errors(shadow_var);
    assert_eq!(warning_codes(shadow_var), ["W0105"]);

    // Method local variable hiding a block method and a block property -> W0105 each, while
    // THIS.Ping() and THIS.Level still reach the hidden members.
    let shadow_members = "
        FUNCTION_BLOCK B
        VAR
            v : INT;
        END_VAR
        METHOD Ping : INT
            Ping := v;
        END_METHOD
        PROPERTY Level : INT
        GET
            Level := v;
        END_GET
        END_PROPERTY
        METHOD Check : INT
        VAR
            Ping : INT := 1;
            level : INT := 2;
        END_VAR
            Check := Ping + level + THIS.Ping() + THIS.Level;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR b : B; r : INT; END_VAR
            r := b.Check();
        END_PROGRAM
    ";
    assert_no_errors(shadow_members);
    assert_eq!(warning_codes(shadow_members), ["W0105", "W0105"]);
}

// R-17.1.6
#[test]
fn visibility_public_protected_private_internal() {
    // Default (no word), PUBLIC, and INTERNAL are callable from PROGRAM, FUNCTION, unrelated FB,
    // derived FB, and own FB. PROTECTED is callable from own FB and derived FB. PRIVATE is
    // callable from own FB.
    accepted(
        "FUNCTION_BLOCK Base
        VAR x : INT; END_VAR
        METHOD Def : INT Def := 1; END_METHOD
        METHOD PUBLIC Pub : INT Pub := 2; END_METHOD
        METHOD INTERNAL IntM : INT IntM := 3; END_METHOD
        METHOD PROTECTED Prot : INT Prot := 4; END_METHOD
        METHOD PRIVATE Priv : INT Priv := 5; END_METHOD
        PROPERTY PROTECTED ProtProp : INT
        GET ProtProp := x; END_GET
        SET x := ProtProp; END_SET
        END_PROPERTY
        PROPERTY PRIVATE PrivProp : INT
        GET PrivProp := x; END_GET
        SET x := PrivProp; END_SET
        END_PROPERTY
        METHOD UseOwn : INT
            PrivProp := Priv();
            UseOwn := Def() + Pub() + IntM() + Prot() + Priv() + ProtProp + PrivProp;
        END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Derived EXTENDS Base
        METHOD UseInherited : INT
            ProtProp := Prot();
            UseInherited := Def() + Pub() + IntM() + Prot() + THIS.Prot() + SUPER.Prot() + ProtProp;
        END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK GrandChild EXTENDS Derived
        METHOD UseGrand : INT
            UseGrand := Prot() + ProtProp;
        END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Unrelated
        VAR b : Base; END_VAR
        METHOD UseOther : INT
            UseOther := b.Def() + b.Pub() + b.IntM();
        END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION CallFromFn : INT
        VAR_IN_OUT b : Base; END_VAR
            CallFromFn := b.Def() + b.Pub() + b.IntM();
        END_FUNCTION

        PROGRAM Main
        VAR
            b : Base;
            d : Derived;
            g : GrandChild;
            u : Unrelated;
            r : INT;
        END_VAR
            r := b.Def() + b.Pub() + b.IntM() + b.UseOwn();
            r := d.UseInherited() + g.UseGrand() + u.UseOther() + CallFromFn(b);
        END_PROGRAM",
    );

    let base = "
        FUNCTION_BLOCK Base
        VAR x : INT; END_VAR
        METHOD PROTECTED Prot : INT Prot := 1; END_METHOD
        METHOD PRIVATE Priv : INT Priv := 2; END_METHOD
        PROPERTY PROTECTED ProtProp : INT
        GET ProtProp := x; END_GET
        SET x := ProtProp; END_SET
        END_PROPERTY
        PROPERTY PRIVATE PrivProp : INT
        GET PrivProp := x; END_GET
        SET x := PrivProp; END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK
    ";

    // PROTECTED refused (E0412) from PROGRAM, FUNCTION, and unrelated FUNCTION_BLOCK.
    for caller in [
        "PROGRAM Main VAR b : Base; r : INT; END_VAR r := b.Prot(); END_PROGRAM",
        "PROGRAM Main VAR b : Base; r : INT; END_VAR r := b.ProtProp; END_PROGRAM",
        "PROGRAM Main VAR b : Base; END_VAR b.ProtProp := 1; END_PROGRAM",
        "FUNCTION F : INT VAR_IN_OUT b : Base; END_VAR F := b.Prot(); END_FUNCTION PROGRAM Main END_PROGRAM",
        "FUNCTION_BLOCK Other VAR b : Base; END_VAR METHOD M : INT M := b.Prot(); END_METHOD END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
    ] {
        assert_error(&format!("{base}\n{caller}"), "E0412");
    }

    // PRIVATE refused (E0412) from derived block (bare, THIS, SUPER) and from PROGRAM / FUNCTION /
    // unrelated FB.
    for caller in [
        "FUNCTION_BLOCK Der EXTENDS Base METHOD M : INT M := Priv(); END_METHOD END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "FUNCTION_BLOCK Der EXTENDS Base METHOD M : INT M := THIS.Priv(); END_METHOD END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "FUNCTION_BLOCK Der EXTENDS Base METHOD M : INT M := SUPER.Priv(); END_METHOD END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "FUNCTION_BLOCK Der EXTENDS Base METHOD M : INT M := PrivProp; END_METHOD END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "FUNCTION_BLOCK Der EXTENDS Base METHOD M PrivProp := 1; END_METHOD END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "PROGRAM Main VAR b : Base; r : INT; END_VAR r := b.Priv(); END_PROGRAM",
        "PROGRAM Main VAR b : Base; r : INT; END_VAR r := b.PrivProp; END_PROGRAM",
        "FUNCTION F : INT VAR_IN_OUT b : Base; END_VAR F := b.Priv(); END_FUNCTION PROGRAM Main END_PROGRAM",
        "FUNCTION_BLOCK Other VAR b : Base; END_VAR METHOD M : INT M := b.Priv(); END_METHOD END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
    ] {
        assert_error(&format!("{base}\n{caller}"), "E0412");
    }
}

// R-17.1.9
#[test]
fn method_or_property_call_counts_as_instance_use_for_w0102() {
    let fb = "
        FUNCTION_BLOCK Motor
        VAR_OUTPUT
            Running : BOOL;
        END_VAR
        VAR
            v : INT;
        END_VAR
        METHOD Start
            Running := TRUE;
        END_METHOD
        PROPERTY Speed : INT
        GET Speed := v; END_GET
        SET v := Speed; END_SET
        END_PROPERTY
            Running := TRUE;
        END_FUNCTION_BLOCK
    ";

    // Only method called -> NO W0102.
    accepted(&format!(
        "{fb}
        PROGRAM Main
        VAR m : Motor; END_VAR
            m.Start();
        END_PROGRAM"
    ));

    // Only property read -> NO W0102.
    accepted(&format!(
        "{fb}
        PROGRAM Main
        VAR m : Motor; x : INT; END_VAR
            x := m.Speed;
        END_PROGRAM"
    ));

    // Only property written -> NO W0102.
    accepted(&format!(
        "{fb}
        PROGRAM Main
        VAR m : Motor; END_VAR
            m.Speed := 10;
        END_PROGRAM"
    ));

    // Untouched instance still triggers W0102.
    let untouched = format!(
        "{fb}
        PROGRAM Main
        VAR m : Motor; END_VAR
        END_PROGRAM"
    );
    assert_no_errors(&untouched);
    assert_eq!(warning_codes(&untouched), ["W0102"]);

    // Reading only a VAR_OUTPUT without calling body, method, or property still triggers W0102.
    let read_only_output = format!(
        "{fb}
        PROGRAM Main
        VAR m : Motor; r : BOOL; END_VAR
            r := m.Running;
        END_PROGRAM"
    );
    assert_no_errors(&read_only_output);
    assert_eq!(warning_codes(&read_only_output), ["W0102"]);
}

// R-17.1.10
#[test]
fn contextual_words_reserved_end_get_set_and_modifier_combinations() {
    // All 9 contextual words usable as variable names, POU names, and method/property names.
    accepted(
        "FUNCTION Public : INT
        VAR_INPUT
            Private, Protected, Internal, Override, Final, Abstract, Get, Set : INT;
        END_VAR
            Public := Private + Protected + Internal + Override + Final + Abstract + Get + Set;
        END_FUNCTION

        FUNCTION_BLOCK Abstract
        VAR
            Public, Private, Protected, Internal, Override, Get, Set : INT;
        END_VAR
        METHOD Final : INT
            Final := Public + Private + Protected + Internal + Override + Get + Set;
        END_METHOD
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            a : Abstract;
            Override : INT;
        END_VAR
            Override := a.Final() + Public(1, 2, 3, 4, 5, 6, 7, 8);
        END_PROGRAM",
    );

    // END_GET and END_SET are reserved words -> E0303.
    for word in ["END_GET", "END_SET", "end_get", "end_set"] {
        assert_error(
            &format!("PROGRAM Main VAR {word} : INT; END_VAR END_PROGRAM"),
            "E0303",
        );
        assert_error(&format!("PROGRAM {word} END_PROGRAM"), "E0303");
    }

    // Modifiers in any order are accepted.
    accepted(
        "FUNCTION_BLOCK ABSTRACT Base
        METHOD PROTECTED ABSTRACT A : INT END_METHOD
        METHOD ABSTRACT PROTECTED B : INT END_METHOD
        METHOD PROTECTED C : INT C := 1; END_METHOD
        METHOD PUBLIC D : INT D := 2; END_METHOD
        PROPERTY PROTECTED P : INT
        GET P := 1; END_GET
        END_PROPERTY
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Child EXTENDS Base
        METHOD OVERRIDE PROTECTED A : INT A := 10; END_METHOD
        METHOD PROTECTED OVERRIDE B : INT B := 20; END_METHOD
        METHOD FINAL OVERRIDE PROTECTED C : INT C := 30; END_METHOD
        METHOD OVERRIDE PUBLIC FINAL D : INT D := 40; END_METHOD
        PROPERTY OVERRIDE FINAL PROTECTED P : INT
        GET P := 50; END_GET
        END_PROPERTY
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR c : Child; x : INT; END_VAR
            x := c.D();
        END_PROGRAM",
    );

    // Duplicate modifier or two visibility modifiers -> E0315.
    let bad_mods = [
        "FUNCTION_BLOCK B METHOD PUBLIC PUBLIC M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B METHOD FINAL FINAL M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT B METHOD ABSTRACT ABSTRACT M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A METHOD M END_METHOD END_FUNCTION_BLOCK FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE OVERRIDE M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK FINAL FINAL B END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT ABSTRACT B END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B METHOD PUBLIC PRIVATE M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B METHOD PROTECTED INTERNAL M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B METHOD PRIVATE PROTECTED M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B METHOD PUBLIC INTERNAL M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B PROPERTY PUBLIC PRIVATE P : INT GET P := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B PROPERTY PRIVATE PRIVATE P : INT GET P := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK",
    ];
    for decls in bad_mods {
        let src = format!("{decls}\nPROGRAM Main END_PROGRAM");
        assert_error(&src, "E0315");
    }
}

// R-17.2.2
#[test]
fn property_get_and_set_implicit_variable() {
    // GET assigns (and may read) the property name; SET reads the property name (case-insensitive).
    accepted(
        "FUNCTION_BLOCK Tank
        VAR
            raw : REAL;
        END_VAR
        PROPERTY Level : REAL
        GET
            Level := Level + raw / 10.0;
        END_GET
        SET
            raw := LIMIT(0.0, level, 100.0) * 10.0;
        END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR t : Tank; x : REAL; END_VAR
            t.Level := 50.0;
            x := t.Level;
        END_PROGRAM",
    );

    // Writing the property name inside SET -> E0402.
    assert_error(
        "FUNCTION_BLOCK Tank
        VAR raw : REAL; END_VAR
        PROPERTY Level : REAL
        SET
            Level := 0.0;
            raw := Level;
        END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0402",
    );

    // Output target `=>` on property name inside SET -> E0402.
    assert_error(
        "FUNCTION Produce VAR_OUTPUT out : INT; END_VAR out := 1; END_FUNCTION
        FUNCTION_BLOCK Tank
        PROPERTY Level : INT
        SET
            Produce(out => Level);
        END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0402",
    );
}

// R-17.2.3
#[test]
fn property_missing_get_or_set_read_only_and_write_only() {
    // Empty property (neither GET nor SET) -> E0201.
    assert_error(
        "FUNCTION_BLOCK B
        PROPERTY Empty : INT
        END_PROPERTY
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0201",
    );

    let fb = "
        FUNCTION_BLOCK Device
        VAR v : INT; END_VAR
        PROPERTY ReadOnly : INT
        GET
            ReadOnly := v;
        END_GET
        END_PROPERTY
        PROPERTY WriteOnly : INT
        SET
            v := WriteOnly;
        END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK
    ";

    // Read-only can be read; write-only can be written.
    accepted(&format!(
        "{fb}
        PROGRAM Main
        VAR d : Device; x : INT; END_VAR
            d.WriteOnly := 7;
            x := d.ReadOnly;
        END_PROGRAM"
    ));

    // Writing a read-only property -> E0402 (outside and inside block).
    assert_error(
        &format!(
            "{fb}
            PROGRAM Main
            VAR d : Device; END_VAR
                d.ReadOnly := 1;
            END_PROGRAM"
        ),
        "E0402",
    );
    assert_error(
        "FUNCTION_BLOCK Device
        VAR v : INT; END_VAR
        PROPERTY ReadOnly : INT
        GET ReadOnly := v; END_GET
        END_PROPERTY
        METHOD Bad
            ReadOnly := 1;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0402",
    );

    // Reading a write-only property -> E0412 (outside and inside block).
    assert_error(
        &format!(
            "{fb}
            PROGRAM Main
            VAR d : Device; x : INT; END_VAR
                x := d.WriteOnly;
            END_PROGRAM"
        ),
        "E0412",
    );
    assert_error(
        "FUNCTION_BLOCK Device
        VAR v : INT; END_VAR
        PROPERTY WriteOnly : INT
        SET v := WriteOnly; END_SET
        END_PROPERTY
        METHOD Bad : INT
            Bad := WriteOnly;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0412",
    );
}

// R-17.2.4
#[test]
fn property_accessor_sections_and_visibility_restriction() {
    // GET and SET allow VAR, VAR_TEMP, VAR CONSTANT; restricting visibility on GET/SET works.
    accepted(
        "FUNCTION_BLOCK Motor
        VAR raw : REAL; END_VAR
        PROPERTY PUBLIC Speed : REAL
        GET
        VAR a : REAL := 1.0; END_VAR
        VAR_TEMP t : REAL := 2.0; END_VAR
        VAR CONSTANT K : REAL := 10.0; END_VAR
            Speed := (raw + a - a + t - t) / K;
        END_GET
        SET PRIVATE
        VAR a : REAL := 1.0; END_VAR
        VAR_TEMP t : REAL := 2.0; END_VAR
        VAR CONSTANT K : REAL := 10.0; END_VAR
            raw := (Speed + a - a + t - t) * K;
        END_SET
        END_PROPERTY

        PROPERTY PUBLIC LimitVal : REAL
        GET
            LimitVal := raw;
        END_GET
        SET PROTECTED
            raw := LimitVal;
        END_SET
        END_PROPERTY

        METHOD SetInternal
            Speed := 25.0;
            THIS.Speed := 30.0;
        END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK SubMotor EXTENDS Motor
        METHOD Adjust
            LimitVal := Speed + 1.0;
        END_METHOD
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR m : Motor; s : SubMotor; x : REAL; END_VAR
            m.SetInternal();
            x := m.Speed;
            s.Adjust();
            x := s.LimitVal;
        END_PROGRAM",
    );

    // Forbidden sections in GET/SET: VAR_INPUT, VAR_OUTPUT, VAR_IN_OUT, VAR RETAIN -> E0309.
    for section in ["VAR_INPUT", "VAR_OUTPUT", "VAR_IN_OUT", "VAR RETAIN"] {
        let in_get = format!(
            "FUNCTION_BLOCK B
            PROPERTY P : INT
            GET
            {section} x : INT; END_VAR
                P := 1;
            END_GET
            END_PROPERTY
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&in_get, "E0309");

        let in_set = format!(
            "FUNCTION_BLOCK B
            VAR v : INT; END_VAR
            PROPERTY P : INT
            SET
            {section} x : INT; END_VAR
                v := P;
            END_SET
            END_PROPERTY
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&in_set, "E0309");
    }

    // Calling restricted SET PRIVATE from PROGRAM or derived block -> E0412.
    let prop_priv_set = "
        FUNCTION_BLOCK Motor
        VAR raw : REAL; END_VAR
        PROPERTY PUBLIC Speed : REAL
        GET Speed := raw; END_GET
        SET PRIVATE raw := Speed; END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK
    ";
    assert_error(
        &format!(
            "{prop_priv_set}
            PROGRAM Main VAR m : Motor; END_VAR m.Speed := 1.0; END_PROGRAM"
        ),
        "E0412",
    );
    assert_error(
        &format!(
            "{prop_priv_set}
            FUNCTION_BLOCK Sub EXTENDS Motor
            METHOD M Speed := 1.0; END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        ),
        "E0412",
    );

    // Calling restricted GET PRIVATE from PROGRAM -> E0412.
    assert_error(
        "FUNCTION_BLOCK Motor
        VAR raw : REAL; END_VAR
        PROPERTY PUBLIC Speed : REAL
        GET PRIVATE Speed := raw; END_GET
        SET raw := Speed; END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK
        PROGRAM Main VAR m : Motor; x : REAL; END_VAR x := m.Speed; END_PROGRAM",
        "E0412",
    );

    // Widening visibility on GET/SET relative to PROPERTY -> E0315.
    let widen_cases = [
        "PROPERTY PROTECTED P : INT GET PUBLIC P := 1; END_GET END_PROPERTY",
        "PROPERTY PROTECTED P : INT SET INTERNAL v := P; END_SET END_PROPERTY",
        "PROPERTY PRIVATE P : INT GET PUBLIC P := 1; END_GET END_PROPERTY",
        "PROPERTY PRIVATE P : INT GET PROTECTED P := 1; END_GET END_PROPERTY",
        "PROPERTY PRIVATE P : INT SET INTERNAL v := P; END_SET END_PROPERTY",
        "PROPERTY INTERNAL P : INT GET PUBLIC P := 1; END_GET END_PROPERTY",
    ];
    for prop in widen_cases {
        let src = format!(
            "FUNCTION_BLOCK B VAR v : INT; END_VAR {prop} END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0315");
    }
}

// R-17.2.5
#[test]
fn property_types_and_no_chaining_on_property() {
    // Elementary, STRING, STRUCT, ARRAY, ENUM property types are accepted; assigning to a local
    // variable first allows reading members/elements/bits.
    accepted(
        "TYPE
            Limits : STRUCT MinVal, MaxVal : INT; END_STRUCT;
            Row : ARRAY[1..3] OF INT;
            State : (Idle, Active);
        END_TYPE
        FUNCTION_BLOCK Box
        VAR
            lim : Limits;
            arr : Row;
            st : State;
            bits : WORD;
            txt : STRING[12];
        END_VAR
        PROPERTY P_Lim : Limits GET P_Lim := lim; END_GET SET lim := P_Lim; END_SET END_PROPERTY
        PROPERTY P_Arr : Row GET P_Arr := arr; END_GET SET arr := P_Arr; END_SET END_PROPERTY
        PROPERTY P_St : State GET P_St := st; END_GET SET st := P_St; END_SET END_PROPERTY
        PROPERTY P_Bits : WORD GET P_Bits := bits; END_GET SET bits := P_Bits; END_SET END_PROPERTY
        PROPERTY P_Txt : STRING[12] GET P_Txt := txt; END_GET SET txt := P_Txt; END_SET END_PROPERTY
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            b : Box;
            l : Limits;
            a : Row;
            w : WORD;
            s : State;
            t : STRING[12];
            n : INT;
            f : BOOL;
        END_VAR
            l := b.P_Lim;
            n := l.MaxVal;
            a := b.P_Arr;
            n := a[1];
            w := b.P_Bits;
            f := w.0;
            s := b.P_St;
            t := b.P_Txt;
        END_PROGRAM",
    );

    // Block type on property -> E0305.
    for ty in ["TON", "Other", "ARRAY[1..2] OF TON", "ARRAY[1..2] OF Other"] {
        let src = format!(
            "FUNCTION_BLOCK Other END_FUNCTION_BLOCK
            FUNCTION_BLOCK Bad
            PROPERTY P : {ty}
            GET END_GET
            END_PROPERTY
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0305");
    }

    // Chaining member, element, or bit directly on a property -> E0201 (outside and inside block,
    // both read and write).
    let defs = "
        TYPE
            Limits : STRUCT MinVal, MaxVal : INT; END_STRUCT;
            Row : ARRAY[1..3] OF INT;
        END_TYPE
        FUNCTION_BLOCK Box
        VAR
            lim : Limits;
            arr : Row;
            bits : WORD;
        END_VAR
        PROPERTY LimitsP : Limits GET LimitsP := lim; END_GET SET lim := LimitsP; END_SET END_PROPERTY
        PROPERTY ArrP : Row GET ArrP := arr; END_GET SET arr := ArrP; END_SET END_PROPERTY
        PROPERTY BitsP : WORD GET BitsP := bits; END_GET SET bits := BitsP; END_SET END_PROPERTY
        END_FUNCTION_BLOCK
    ";
    for stmt in [
        "n := b.LimitsP.MaxVal;",
        "b.LimitsP.MaxVal := 1;",
        "n := b.ArrP[1];",
        "b.ArrP[1] := 1;",
        "f := b.BitsP.0;",
        "b.BitsP.0 := TRUE;",
    ] {
        let src = format!(
            "{defs}
            PROGRAM Main
            VAR b : Box; n : INT; f : BOOL; END_VAR
                {stmt}
            END_PROGRAM"
        );
        assert_error(&src, "E0201");
    }

    // Also inside the block itself (bare property name and THIS.Prop).
    for stmt in [
        "n := LimitsP.MaxVal;",
        "n := THIS.ArrP[1];",
        "f := BitsP.0;",
    ] {
        let src = format!(
            "TYPE
                Limits : STRUCT MinVal, MaxVal : INT; END_STRUCT;
                Row : ARRAY[1..3] OF INT;
            END_TYPE
            FUNCTION_BLOCK Box
            VAR lim : Limits; arr : Row; bits : WORD; END_VAR
            PROPERTY LimitsP : Limits GET LimitsP := lim; END_GET END_PROPERTY
            PROPERTY ArrP : Row GET ArrP := arr; END_GET END_PROPERTY
            PROPERTY BitsP : WORD GET BitsP := bits; END_GET END_PROPERTY
            METHOD Bad
            VAR n : INT; f : BOOL; END_VAR
                {stmt}
            END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0201");
    }
}

// R-17.2.6
#[test]
fn property_is_not_a_variable_for_in_out_output_target_or_for_loop() {
    let defs = "
        FUNCTION Inc
        VAR_IN_OUT x : INT; END_VAR
            x := x + 1;
        END_FUNCTION
        FUNCTION Produce
        VAR_OUTPUT out : INT; END_VAR
            out := 5;
        END_FUNCTION
        FUNCTION_BLOCK Box
        VAR v : INT; END_VAR
        PROPERTY Val : INT
        GET Val := v; END_GET
        SET v := Val; END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK
    ";

    // Passing property as VAR_IN_OUT -> E0509.
    assert_error(
        &format!(
            "{defs}
            PROGRAM Main VAR b : Box; END_VAR Inc(b.Val); END_PROGRAM"
        ),
        "E0509",
    );
    assert_error(
        "FUNCTION Inc VAR_IN_OUT x : INT; END_VAR x := x + 1; END_FUNCTION
        FUNCTION_BLOCK Box
        VAR v : INT; END_VAR
        PROPERTY Val : INT GET Val := v; END_GET SET v := Val; END_SET END_PROPERTY
        METHOD Bad Inc(Val); END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0509",
    );

    // Using property as `=>` output target -> E0402.
    assert_error(
        &format!(
            "{defs}
            PROGRAM Main VAR b : Box; END_VAR Produce(out => b.Val); END_PROGRAM"
        ),
        "E0402",
    );
    assert_error(
        "FUNCTION Produce VAR_OUTPUT out : INT; END_VAR out := 5; END_FUNCTION
        FUNCTION_BLOCK Box
        VAR v : INT; END_VAR
        PROPERTY Val : INT GET Val := v; END_GET SET v := Val; END_SET END_PROPERTY
        METHOD Bad Produce(out => Val); END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0402",
    );

    // Using property as FOR loop variable -> E0413.
    assert_error(
        &format!(
            "{defs}
            PROGRAM Main VAR b : Box; END_VAR FOR b.Val := 1 TO 3 DO ; END_FOR; END_PROGRAM"
        ),
        "E0413",
    );
    assert_error(
        "FUNCTION_BLOCK Box
        VAR v : INT; END_VAR
        PROPERTY Val : INT GET Val := v; END_GET SET v := Val; END_SET END_PROPERTY
        METHOD Bad FOR Val := 1 TO 3 DO ; END_FOR; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0413",
    );
}

// R-17.3.1
#[test]
fn inheritance_chain_forbidden_bases_cycles_and_depth_limit() {
    // Out-of-order declaration across files works.
    let files = [
        source(
            "src/child.st",
            "FUNCTION_BLOCK Child EXTENDS Base END_FUNCTION_BLOCK",
        ),
        source(
            "src/base.st",
            "FUNCTION_BLOCK Base VAR x : INT; END_VAR END_FUNCTION_BLOCK",
        ),
        source(
            "src/main.st",
            "PROGRAM Main VAR c : Child; END_VAR c(); END_PROGRAM",
        ),
    ];
    assert_eq!(analyze(&files).diagnostics, []);

    // Extending standard block or non-FB (PROGRAM, FUNCTION, TYPE, unknown) -> E0305.
    for (extra, base) in [
        ("", "TON"),
        ("", "R_TRIG"),
        ("", "ALARM"),
        ("", "Main"),
        ("FUNCTION Helper : INT END_FUNCTION", "Helper"),
        ("TYPE Speed : REAL; END_TYPE", "Speed"),
        ("TYPE Rec : STRUCT a : INT; END_STRUCT; END_TYPE", "Rec"),
        ("", "DoesNotExist"),
    ] {
        let src = format!(
            "{extra}
            FUNCTION_BLOCK Bad EXTENDS {base}
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0305");
    }

    // Self-inheritance and mutual cycles -> E0308.
    assert_all_error(
        "FUNCTION_BLOCK A EXTENDS A END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0308",
    );
    assert_all_error(
        "FUNCTION_BLOCK A EXTENDS B END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0308",
    );
    assert_all_error(
        "FUNCTION_BLOCK A EXTENDS C END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A END_FUNCTION_BLOCK
        FUNCTION_BLOCK C EXTENDS B END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0308",
    );

    // Chain of 16 blocks accepted; 17th block -> E0203.
    let make_chain = |n: usize, instantiate: bool| {
        let mut src = String::from("FUNCTION_BLOCK B1 END_FUNCTION_BLOCK\n");
        for i in 2..=n {
            src += &format!(
                "FUNCTION_BLOCK B{i} EXTENDS B{} END_FUNCTION_BLOCK\n",
                i - 1
            );
        }
        if instantiate {
            src + &format!("PROGRAM Main VAR inst : B{n}; END_VAR inst(); END_PROGRAM")
        } else {
            src + "PROGRAM Main END_PROGRAM"
        }
    };
    accepted(&make_chain(16, true));
    assert_error(&make_chain(17, false), "E0203");
}

// R-17.3.2
#[test]
fn derived_block_inherits_variables_and_parameters_except_var_temp() {
    let text = "
        FUNCTION_BLOCK Base
        VAR_INPUT
            Enable : BOOL;
        END_VAR
        VAR_OUTPUT
            Active : BOOL;
        END_VAR
        VAR_IN_OUT
            Shared : INT;
        END_VAR
        VAR
            Count : INT;
            Delay : TON;
        END_VAR
        VAR CONSTANT
            Step : INT := 2;
        END_VAR
        VAR_TEMP
            BaseTmp : INT;
        END_VAR
            BaseTmp := Shared;
            Count := BaseTmp;
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Derived EXTENDS Base
        VAR_INPUT
            Factor : INT := 1;
        END_VAR
        VAR_OUTPUT
            Total : INT;
        END_VAR
            SUPER();
            Delay(IN := Enable, PT := T#1s);
            IF Enable THEN
                Count := Count + Step * Factor;
                Shared := Count;
            END_IF;
            Active := Delay.Q;
            Total := Count;
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            d : Derived := (Enable := TRUE, Factor := 3);
            s : INT;
            act : BOOL;
            tot : INT;
        END_VAR
            d(Enable := TRUE, Factor := 4, Shared := s, Active => act, Total => tot);
            act := d.Active;
            tot := d.Total;
        END_PROGRAM
    ";
    let analysis = analyze(&[source("src/a.st", text)]);
    assert_eq!(analysis.diagnostics, []);
    let base_idx = analysis
        .checked
        .pous
        .iter()
        .position(|p| p.name == "Base")
        .expect("Base");
    let der = analysis
        .checked
        .pous
        .iter()
        .find(|p| p.name == "Derived")
        .expect("Derived");
    assert_eq!(der.extends.map(|id| id.0 as usize), Some(base_idx));
    assert!(der.inherited_vars > 0);

    // Derived accessing base's VAR_TEMP -> E0412 (in body, in method, and via THIS).
    for use_site in [
        "METHOD M x := BaseTmp; END_METHOD",
        "x := BaseTmp;",
        "x := THIS.BaseTmp;",
    ] {
        let src = format!(
            "FUNCTION_BLOCK Base
            VAR_TEMP BaseTmp : INT; END_VAR
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK Derived EXTENDS Base
            VAR x : INT; END_VAR
                {use_site}
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0412");
    }

    // Derived writing base's VAR_INPUT -> E0402.
    assert_error(
        "FUNCTION_BLOCK Base
        VAR_INPUT Enable : BOOL; END_VAR
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
            Enable := TRUE;
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0402",
    );

    // Missing base's VAR_IN_OUT when calling derived body -> E0506.
    assert_error(
        "FUNCTION_BLOCK Base
        VAR_IN_OUT Shared : INT; END_VAR
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
        VAR_INPUT Factor : INT; END_VAR
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR d : Derived; END_VAR
            d(Factor := 1);
        END_PROGRAM",
        "E0506",
    );
}

// R-17.3.3
#[test]
fn derived_block_cannot_collide_with_base_variable_or_member_names() {
    let cases = [
        // Variable vs base variable (various sections, case-insensitive)
        ("VAR Foo : INT; END_VAR", "VAR Foo : INT; END_VAR"),
        ("VAR_INPUT Foo : INT; END_VAR", "VAR foo : BOOL; END_VAR"),
        (
            "VAR_OUTPUT Foo : INT; END_VAR",
            "VAR_INPUT FOO : INT; END_VAR",
        ),
        (
            "VAR CONSTANT Foo : INT := 1; END_VAR",
            "VAR_TEMP Foo : INT; END_VAR",
        ),
        // Derived variable vs base method or property
        ("METHOD Foo END_METHOD", "VAR Foo : INT; END_VAR"),
        (
            "PROPERTY Foo : INT GET Foo := 1; END_GET END_PROPERTY",
            "VAR foo : INT; END_VAR",
        ),
        // Derived method or property vs base variable
        ("VAR Foo : INT; END_VAR", "METHOD Foo END_METHOD"),
        (
            "VAR Foo : INT; END_VAR",
            "PROPERTY Foo : INT GET Foo := 1; END_GET END_PROPERTY",
        ),
    ];
    for (base_body, derived_body) in cases {
        let src = format!(
            "FUNCTION_BLOCK Base {base_body} END_FUNCTION_BLOCK
            FUNCTION_BLOCK Derived EXTENDS Base {derived_body} END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0302");
    }

    // Multi-level collision: grandchild variable colliding with grandparent variable -> E0302.
    assert_error(
        "FUNCTION_BLOCK A VAR Root : INT; END_VAR END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A END_FUNCTION_BLOCK
        FUNCTION_BLOCK C EXTENDS B VAR root : INT; END_VAR END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0302",
    );
}

// R-17.3.4
#[test]
fn super_body_call_no_arguments_and_w0104_warning() {
    // Base has statements and derived calls SUPER() -> 0 errors, 0 warnings.
    accepted(
        "FUNCTION_BLOCK Base
        VAR count : INT; END_VAR
            count := count + 1;
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
            SUPER();
        END_FUNCTION_BLOCK
        PROGRAM Main VAR d : Derived; END_VAR d(); END_PROGRAM",
    );

    // Base has empty body and derived omits SUPER() -> 0 warnings (no W0104).
    accepted(
        "FUNCTION_BLOCK Base
        VAR count : INT; END_VAR
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
            count := count + 1;
        END_FUNCTION_BLOCK
        PROGRAM Main VAR d : Derived; END_VAR d(); END_PROGRAM",
    );

    // Base has statements and derived never calls SUPER() -> W0104.
    let missing_super = "
        FUNCTION_BLOCK Base
        VAR count : INT; END_VAR
            count := count + 1;
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
            count := count + 2;
        END_FUNCTION_BLOCK
        PROGRAM Main VAR d : Derived; END_VAR d(); END_PROGRAM
    ";
    assert_no_errors(missing_super);
    assert_eq!(warning_codes(missing_super), ["W0104"]);

    // Base has statements and derived has an empty body (never calls SUPER()) -> W0104.
    let empty_derived = "
        FUNCTION_BLOCK Base
        VAR count : INT; END_VAR
            count := count + 1;
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
        END_FUNCTION_BLOCK
        PROGRAM Main VAR d : Derived; END_VAR d(); END_PROGRAM
    ";
    assert_no_errors(empty_derived);
    assert_eq!(warning_codes(empty_derived), ["W0104"]);

    // SUPER(...) with arguments -> E0507.
    for call in ["SUPER(x := 1);", "SUPER(1);"] {
        let src = format!(
            "FUNCTION_BLOCK Base
            VAR_INPUT x : INT; END_VAR
            END_FUNCTION_BLOCK
            FUNCTION_BLOCK Derived EXTENDS Base
                {call}
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0507");
    }
}

// R-17.3.5
#[test]
fn method_and_property_override_signature_and_visibility_rules() {
    // Valid overrides: explicit matching visibility, omitted visibility inheriting base's
    // visibility, and PROPERTY OVERRIDE omitting SET to inherit base's SET.
    accepted(
        "FUNCTION_BLOCK Base
        VAR raw : REAL; END_VAR
        METHOD PUBLIC Start : BOOL
        VAR_INPUT Speed : REAL := 50.0; END_VAR
        VAR_OUTPUT Actual : REAL; END_VAR
        VAR_IN_OUT Acc : INT; END_VAR
            Actual := Speed;
            Acc := Acc + 1;
            Start := TRUE;
        END_METHOD
        METHOD PROTECTED Helper : INT
        VAR_INPUT a : INT := 1; b : REAL := 2.0; END_VAR
            Helper := a;
        END_METHOD
        PROPERTY Velocity : REAL
        GET Velocity := raw; END_GET
        SET raw := Velocity; END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Derived EXTENDS Base
        METHOD PUBLIC OVERRIDE Start : BOOL
        VAR_INPUT speed : REAL := 50.0; END_VAR
        VAR_OUTPUT actual : REAL; END_VAR
        VAR_IN_OUT acc : INT; END_VAR
            Start := SUPER.Start(Speed := speed, Actual => actual, Acc := acc);
        END_METHOD
        METHOD OVERRIDE Helper : INT
        VAR_INPUT a : INT := 1; b : REAL := 2.0; END_VAR
            Helper := SUPER.Helper(a := a, b := b) + 1;
        END_METHOD
        PROPERTY OVERRIDE Velocity : REAL
        GET
            Velocity := SUPER.Velocity * 2.0;
        END_GET
        END_PROPERTY
        METHOD UseHelper : INT
            UseHelper := Helper();
        END_METHOD
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR d : Derived; ok : BOOL; act, sp : REAL; acc, h : INT; END_VAR
            ok := d.Start(Speed := 10.0, Acc := acc, Actual => act);
            d.Velocity := 20.0;
            sp := d.Velocity;
            h := d.UseHelper();
        END_PROGRAM",
    );

    // Omitted visibility on OVERRIDE inherits base's PROTECTED visibility, so PROGRAM still gets
    // E0412 when calling it.
    assert_error(
        "FUNCTION_BLOCK Base
        METHOD PROTECTED Secret : INT Secret := 1; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
        METHOD OVERRIDE Secret : INT Secret := 2; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main VAR d : Derived; x : INT; END_VAR x := d.Secret(); END_PROGRAM",
        "E0412",
    );

    // Signature mismatches on OVERRIDE -> E0316.
    let base_sig = "
        FUNCTION_BLOCK Base
        METHOD Work : BOOL
        VAR_INPUT a : INT := 5; b : REAL := 1.0; END_VAR
        VAR_OUTPUT o : INT; END_VAR
        VAR_IN_OUT io : DINT; END_VAR
            Work := TRUE;
        END_METHOD
        PROPERTY Level : REAL
        GET Level := 0.0; END_GET
        END_PROPERTY
        END_FUNCTION_BLOCK
    ";
    let bad_overrides = [
        // Different parameter name
        "METHOD OVERRIDE Work : BOOL VAR_INPUT x : INT := 5; b : REAL := 1.0; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT io : DINT; END_VAR END_METHOD",
        // Different parameter type
        "METHOD OVERRIDE Work : BOOL VAR_INPUT a : DINT := 5; b : REAL := 1.0; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT io : DINT; END_VAR END_METHOD",
        // Different parameter order
        "METHOD OVERRIDE Work : BOOL VAR_INPUT b : REAL := 1.0; a : INT := 5; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT io : DINT; END_VAR END_METHOD",
        // Different start value
        "METHOD OVERRIDE Work : BOOL VAR_INPUT a : INT := 6; b : REAL := 1.0; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT io : DINT; END_VAR END_METHOD",
        // Missing start value
        "METHOD OVERRIDE Work : BOOL VAR_INPUT a : INT; b : REAL := 1.0; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT io : DINT; END_VAR END_METHOD",
        // Different result type
        "METHOD OVERRIDE Work : INT VAR_INPUT a : INT := 5; b : REAL := 1.0; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT io : DINT; END_VAR END_METHOD",
        // Missing result type (void vs BOOL)
        "METHOD OVERRIDE Work VAR_INPUT a : INT := 5; b : REAL := 1.0; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT io : DINT; END_VAR END_METHOD",
        // Different output type
        "METHOD OVERRIDE Work : BOOL VAR_INPUT a : INT := 5; b : REAL := 1.0; END_VAR VAR_OUTPUT o : DINT; END_VAR VAR_IN_OUT io : DINT; END_VAR END_METHOD",
        // Different VAR_IN_OUT type
        "METHOD OVERRIDE Work : BOOL VAR_INPUT a : INT := 5; b : REAL := 1.0; END_VAR VAR_OUTPUT o : INT; END_VAR VAR_IN_OUT io : INT; END_VAR END_METHOD",
        // Mismatched property type
        "PROPERTY OVERRIDE Level : LREAL GET Level := 0.0; END_GET END_PROPERTY",
    ];
    for member in bad_overrides {
        let src = format!(
            "{base_sig}
            FUNCTION_BLOCK Derived EXTENDS Base
                {member}
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0316");
    }

    // Visibility changes, missing OVERRIDE, OVERRIDE without base method, OVERRIDE of PRIVATE ->
    // E0315.
    let e0315_cases = [
        // Changing visibility on OVERRIDE
        "FUNCTION_BLOCK A METHOD PUBLIC M END_METHOD END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A METHOD PROTECTED OVERRIDE M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A METHOD PROTECTED M END_METHOD END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A METHOD PUBLIC OVERRIDE M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A METHOD PUBLIC M END_METHOD END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A METHOD PRIVATE OVERRIDE M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A PROPERTY PROTECTED P : INT GET P := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A PROPERTY PUBLIC OVERRIDE P : INT GET P := 2; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        // Missing OVERRIDE when base has same method or property
        "FUNCTION_BLOCK A METHOD M END_METHOD END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A METHOD M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A PROPERTY P : INT GET P := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A PROPERTY P : INT GET P := 2; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        // OVERRIDE when base has no such method/property, or no EXTENDS
        "FUNCTION_BLOCK A END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE Missing END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B METHOD OVERRIDE Missing END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A PROPERTY OVERRIDE Missing : INT GET Missing := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        // OVERRIDE when base method/property is PRIVATE
        "FUNCTION_BLOCK A METHOD PRIVATE Secret END_METHOD END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE Secret END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A PROPERTY PRIVATE Secret : INT GET Secret := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A PROPERTY OVERRIDE Secret : INT GET Secret := 2; END_GET END_PROPERTY END_FUNCTION_BLOCK",
    ];
    for decls in e0315_cases {
        let src = format!("{decls}\nPROGRAM Main END_PROGRAM");
        assert_error(&src, "E0315");
    }
}

// R-17.3.6
#[test]
fn final_and_abstract_enforcement() {
    // Valid: abstract intermediate block implements one method, concrete subclass implements the
    // remaining abstract method and property.
    accepted(
        "FUNCTION_BLOCK ABSTRACT Base
        METHOD ABSTRACT M1 : INT END_METHOD
        METHOD PROTECTED ABSTRACT M2 : INT END_METHOD
        PROPERTY ABSTRACT Val : INT
        GET END_GET
        SET END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK ABSTRACT Middle EXTENDS Base
        METHOD OVERRIDE M1 : INT M1 := 1; END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Concrete EXTENDS Middle
        VAR v : INT; END_VAR
        METHOD PROTECTED OVERRIDE M2 : INT M2 := 2; END_METHOD
        PROPERTY OVERRIDE Val : INT
        GET Val := v; END_GET
        SET v := Val; END_SET
        END_PROPERTY
        METHOD Both : INT Both := M1() + M2(); END_METHOD
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR c : Concrete; x : INT; END_VAR
            c.Val := 10;
            x := c.Both() + c.Val;
        END_PROGRAM",
    );

    // E0315 cases: extending FINAL block, overriding FINAL method/property, FINAL+ABSTRACT,
    // ABSTRACT+PRIVATE, ABSTRACT with statements.
    let e0315_cases = [
        "FUNCTION_BLOCK FINAL A END_FUNCTION_BLOCK FUNCTION_BLOCK B EXTENDS A END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A METHOD FINAL M END_METHOD END_FUNCTION_BLOCK FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A METHOD M END_METHOD END_FUNCTION_BLOCK FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE FINAL M END_METHOD END_FUNCTION_BLOCK FUNCTION_BLOCK C EXTENDS B METHOD OVERRIDE M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK A PROPERTY FINAL P : INT GET P := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK FUNCTION_BLOCK B EXTENDS A PROPERTY OVERRIDE P : INT GET P := 2; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK FINAL ABSTRACT A END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A METHOD FINAL ABSTRACT M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A PROPERTY FINAL ABSTRACT P : INT GET END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A METHOD ABSTRACT PRIVATE M END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A PROPERTY ABSTRACT PRIVATE P : INT GET END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A METHOD ABSTRACT M : INT M := 1; END_METHOD END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A PROPERTY ABSTRACT P : INT GET P := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A VAR v : INT; END_VAR PROPERTY ABSTRACT P : INT SET v := P; END_SET END_PROPERTY END_FUNCTION_BLOCK",
    ];
    for decls in e0315_cases {
        let src = format!("{decls}\nPROGRAM Main END_PROGRAM");
        assert_error(&src, "E0315");
    }

    // E0316 cases: concrete block failing to implement inherited ABSTRACT method or property
    // GET/SET.
    let e0316_cases = [
        "FUNCTION_BLOCK ABSTRACT A METHOD ABSTRACT M END_METHOD END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A PROPERTY ABSTRACT P : INT GET END_GET END_PROPERTY END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A PROPERTY ABSTRACT P : INT GET END_GET SET END_SET END_PROPERTY END_FUNCTION_BLOCK
         FUNCTION_BLOCK B EXTENDS A PROPERTY OVERRIDE P : INT GET P := 1; END_GET END_PROPERTY END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK ABSTRACT A METHOD ABSTRACT M END_METHOD END_FUNCTION_BLOCK
         FUNCTION_BLOCK ABSTRACT B EXTENDS A END_FUNCTION_BLOCK
         FUNCTION_BLOCK C EXTENDS B END_FUNCTION_BLOCK",
    ];
    for decls in e0316_cases {
        let src = format!("{decls}\nPROGRAM Main END_PROGRAM");
        assert_error(&src, "E0316");
    }
}

// R-17.3.7
#[test]
fn abstract_block_declaration_and_instantiation_rules() {
    // Concrete block declaring an ABSTRACT method or property without FUNCTION_BLOCK ABSTRACT ->
    // E0315.
    assert_error(
        "FUNCTION_BLOCK NotAbstract
        METHOD ABSTRACT M END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0315",
    );
    assert_error(
        "FUNCTION_BLOCK NotAbstract
        PROPERTY ABSTRACT P : INT GET END_GET END_PROPERTY
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0315",
    );

    // Declaring a variable, member, or array of an abstract block type -> E0305.
    let abs = "FUNCTION_BLOCK ABSTRACT Base METHOD ABSTRACT M END_METHOD END_FUNCTION_BLOCK";
    for bad in [
        "PROGRAM Main VAR b : Base; END_VAR END_PROGRAM",
        "VAR_GLOBAL b : Base; END_VAR PROGRAM Main END_PROGRAM",
        "FUNCTION_BLOCK Holder VAR b : Base; END_VAR END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "PROGRAM Main VAR arr : ARRAY[1..3] OF Base; END_VAR END_PROGRAM",
    ] {
        assert_error(&format!("{abs}\n{bad}"), "E0305");
    }

    // VAR_IN_OUT of an abstract block type is allowed in FUNCTION, FUNCTION_BLOCK, and METHOD.
    accepted(
        "FUNCTION_BLOCK ABSTRACT Base
        METHOD ABSTRACT Run : INT END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Impl EXTENDS Base
        METHOD OVERRIDE Run : INT Run := 7; END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION RunViaFn : INT
        VAR_IN_OUT dev : Base; END_VAR
            RunViaFn := dev.Run();
        END_FUNCTION

        FUNCTION_BLOCK Runner
        VAR_IN_OUT dev : Base; END_VAR
        VAR_OUTPUT res : INT; END_VAR
        METHOD RunViaMethod : INT
        VAR_IN_OUT other : Base; END_VAR
            RunViaMethod := other.Run();
        END_METHOD
            res := dev.Run();
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            i : Impl;
            r : Runner;
            x : INT;
        END_VAR
            x := RunViaFn(i);
            r(dev := i);
            x := r.RunViaMethod(other := i);
        END_PROGRAM",
    );
}

// R-17.3.8
#[test]
fn derived_instance_substitutability_for_var_in_out_and_array_invariance() {
    let hierarchy = "
        FUNCTION_BLOCK A
        METHOD Ping : INT Ping := 1; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A END_FUNCTION_BLOCK
        FUNCTION_BLOCK C EXTENDS B END_FUNCTION_BLOCK
        FUNCTION_BLOCK U END_FUNCTION_BLOCK

        FUNCTION UseA : INT
        VAR_IN_OUT x : A; END_VAR
            UseA := x.Ping();
        END_FUNCTION
        FUNCTION UseB : INT
        VAR_IN_OUT x : B; END_VAR
            UseB := UseA(x);
        END_FUNCTION
        FUNCTION UseArrA
        VAR_IN_OUT xs : ARRAY[1..3] OF A; END_VAR
            xs[1].Ping();
        END_FUNCTION
    ";

    // Passing B, C, or element of ARRAY OF B to VAR_IN_OUT A is accepted.
    accepted(&format!(
        "{hierarchy}
        PROGRAM Main
        VAR
            b : B;
            c : C;
            bs : ARRAY[1..3] OF B;
            r : INT;
        END_VAR
            r := UseA(b) + UseA(c) + UseA(bs[1]) + UseB(b) + UseB(c);
        END_PROGRAM"
    ));

    // Passing ARRAY OF B to VAR_IN_OUT ARRAY OF A -> E0509.
    assert_error(
        &format!(
            "{hierarchy}
            PROGRAM Main
            VAR bs : ARRAY[1..3] OF B; END_VAR
                UseArrA(bs);
            END_PROGRAM"
        ),
        "E0509",
    );

    // Passing unrelated U to VAR_IN_OUT A -> E0509.
    assert_error(
        &format!(
            "{hierarchy}
            PROGRAM Main
            VAR u : U; r : INT; END_VAR
                r := UseA(u);
            END_PROGRAM"
        ),
        "E0509",
    );

    // Passing base A to VAR_IN_OUT B -> E0509.
    assert_error(
        &format!(
            "{hierarchy}
            PROGRAM Main
            VAR a : A; r : INT; END_VAR
                r := UseB(a);
            END_PROGRAM"
        ),
        "E0509",
    );
}

// R-17.4.1
#[test]
fn this_inside_blocks_and_refused_outside_or_as_write_target() {
    let text = "
        FUNCTION_BLOCK Base
        VAR
            Value : INT;
        END_VAR
        METHOD GetVal : INT
            GetVal := THIS.Value;
        END_METHOD
        END_FUNCTION_BLOCK

        FUNCTION AcceptBase : INT
        VAR_IN_OUT b : Base; END_VAR
            AcceptBase := b.GetVal();
        END_FUNCTION

        FUNCTION AcceptDerived : INT
        VAR_IN_OUT d : Derived; END_VAR
            AcceptDerived := d.GetVal();
        END_FUNCTION

        FUNCTION_BLOCK Derived EXTENDS Base
        PROPERTY Prop : INT
        GET
            Prop := THIS.Value + AcceptBase(THIS);
        END_GET
        SET
            THIS.Value := Prop + AcceptDerived(THIS);
        END_SET
        END_PROPERTY
        METHOD SelfCheck : INT
            THIS.Value := 5;
            THIS.Prop := 1;
            SelfCheck := THIS.GetVal() + THIS.Prop + AcceptBase(THIS) + AcceptDerived(THIS);
        END_METHOD
            THIS.Value := AcceptBase(THIS) + AcceptDerived(THIS);
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR d : Derived; r : INT; END_VAR
            d();
            r := d.SelfCheck();
        END_PROGRAM
    ";
    let analysis = analyze(&[source("src/a.st", text)]);
    assert_eq!(analysis.diagnostics, []);
    // Verify Checked uses Base::This inside GetVal.
    let get_val = analysis
        .checked
        .pous
        .iter()
        .find(|p| p.name == "GetVal")
        .expect("GetVal");
    let StatementKind::Assign { value, .. } = &get_val.body[0].kind else {
        panic!("expected assignment in GetVal");
    };
    let ExpressionKind::Load(place) = &value.kind else {
        panic!("expected Load(THIS.Value)");
    };
    assert_eq!(place.base, Base::This);

    // THIS in PROGRAM or FUNCTION -> E0301.
    for src in [
        "PROGRAM Main VAR x : INT; END_VAR x := THIS.x; END_PROGRAM",
        "FUNCTION F : INT VAR x : INT; END_VAR F := THIS.x; END_FUNCTION PROGRAM Main END_PROGRAM",
    ] {
        assert_error(src, "E0301");
    }

    // Assigning to THIS -> E0402.
    assert_error(
        "FUNCTION_BLOCK B
        METHOD Bad
        VAR_IN_OUT other : B; END_VAR
            THIS := other;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0402",
    );
}

// R-17.4.2
#[test]
fn super_method_property_and_body_calls_and_refusals() {
    // SUPER.Method, SUPER.Property (read & write), SUPER(), and multi-level SUPER lookup.
    accepted(
        "FUNCTION_BLOCK Grand
        VAR v : INT; END_VAR
        METHOD Calc : INT Calc := v + 1; END_METHOD
        PROPERTY Val : INT
        GET Val := v; END_GET
        SET v := Val; END_SET
        END_PROPERTY
            v := v + 1;
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Parent EXTENDS Grand
            SUPER();
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Child EXTENDS Parent
        METHOD OVERRIDE Calc : INT
            SUPER.Val := SUPER.Val + 1;
            Calc := SUPER.Calc() + SUPER.Val;
        END_METHOD
            SUPER();
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR c : Child; r : INT; END_VAR
            c();
            r := c.Calc();
        END_PROGRAM",
    );

    // SUPER without EXTENDS, or in PROGRAM / FUNCTION -> E0301.
    for src in [
        "FUNCTION_BLOCK Solo METHOD M END_METHOD SUPER(); END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "FUNCTION_BLOCK Solo METHOD M END_METHOD METHOD N SUPER.M(); END_METHOD END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "PROGRAM Main SUPER(); END_PROGRAM",
        "FUNCTION F SUPER(); END_FUNCTION PROGRAM Main END_PROGRAM",
    ] {
        assert_error(src, "E0301");
    }

    // SUPER.Var (variable of base block) -> E0412 (read and write).
    for stmt in ["x := SUPER.base_v;", "SUPER.base_v := 1;"] {
        let src = format!(
            "FUNCTION_BLOCK Base VAR base_v : INT; END_VAR END_FUNCTION_BLOCK
            FUNCTION_BLOCK Derived EXTENDS Base
            METHOD Bad VAR x : INT; END_VAR {stmt} END_METHOD
            END_FUNCTION_BLOCK
            PROGRAM Main END_PROGRAM"
        );
        assert_error(&src, "E0412");
    }

    // SUPER.AbstractMethod() -> E0501.
    assert_error(
        "FUNCTION_BLOCK ABSTRACT Base
        METHOD ABSTRACT Work : INT END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
        METHOD OVERRIDE Work : INT
            Work := SUPER.Work();
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0501",
    );
}

// R-17.4.3
#[test]
fn twincat_deref_forms_on_this_and_super() {
    // THIS^.Name, THIS^.Start(), THIS^.Prop, SUPER^.Start(), SUPER^.Prop, SUPER^() all accepted
    // with the same semantics as without `^` (including satisfying W0104 and reaching shadowed
    // fields).
    accepted(
        "FUNCTION_BLOCK Base
        VAR
            v : INT;
        END_VAR
        METHOD Start : INT
            THIS^.v := THIS^.v + 1;
            Start := THIS^.v;
        END_METHOD
        PROPERTY Level : INT
        GET Level := THIS^.v; END_GET
        SET THIS^.v := Level; END_SET
        END_PROPERTY
            THIS^.v := THIS^.v + 1;
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Derived EXTENDS Base
        METHOD OVERRIDE Start : INT
            SUPER^.Level := SUPER^.Level + 2;
            Start := SUPER^.Start() + THIS^.Level;
        END_METHOD
            SUPER^();
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR d : Derived; r : INT; END_VAR
            d();
            r := d.Start();
        END_PROGRAM",
    );

    // Same error semantics with `^`: SUPER^.Var -> E0412, THIS^.x in PROGRAM -> E0301,
    // SUPER^() without EXTENDS -> E0301, SUPER^(x := 1) -> E0507.
    assert_error(
        "FUNCTION_BLOCK Base VAR v : INT; END_VAR END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base
        METHOD Bad : INT Bad := SUPER^.v; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0412",
    );
    assert_error(
        "PROGRAM Main VAR x : INT; END_VAR x := THIS^.x; END_PROGRAM",
        "E0301",
    );
    assert_error(
        "FUNCTION_BLOCK Solo SUPER^(); END_FUNCTION_BLOCK PROGRAM Main END_PROGRAM",
        "E0301",
    );
    assert_error(
        "FUNCTION_BLOCK Base VAR_INPUT x : INT; END_VAR END_FUNCTION_BLOCK
        FUNCTION_BLOCK Derived EXTENDS Base SUPER^(x := 1); END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0507",
    );
}

// R-17.5.2
#[test]
fn polymorphic_body_call_refused_when_subclass_adds_var_in_out() {
    // Calling body m() through VAR_IN_OUT m : A when subclass B adds only VAR_INPUT / VAR_OUTPUT /
    // VAR (no new VAR_IN_OUT) is accepted.
    accepted(
        "FUNCTION_BLOCK A
        VAR_IN_OUT base_io : INT; END_VAR
        VAR_INPUT x : INT; END_VAR
            base_io := base_io + x;
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK B EXTENDS A
        VAR_INPUT extra_in : INT := 1; END_VAR
        VAR_OUTPUT extra_out : INT; END_VAR
            SUPER();
            extra_out := base_io + extra_in;
        END_FUNCTION_BLOCK

        FUNCTION RunA
        VAR_IN_OUT m : A; io : INT; END_VAR
            m(x := 2, base_io := io);
        END_FUNCTION

        PROGRAM Main
        VAR b : B; v : INT; END_VAR
            RunA(b, v);
        END_PROGRAM",
    );

    // Calling a METHOD through VAR_IN_OUT m : A is still allowed even when B adds a VAR_IN_OUT.
    accepted(
        "FUNCTION_BLOCK A
        METHOD Ping : INT Ping := 1; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A
        VAR_IN_OUT extra : INT; END_VAR
        END_FUNCTION_BLOCK
        FUNCTION CallMethod : INT
        VAR_IN_OUT m : A; END_VAR
            CallMethod := m.Ping();
        END_FUNCTION
        PROGRAM Main
        VAR a : A; r : INT; END_VAR
            r := CallMethod(a);
        END_PROGRAM",
    );

    // Calling body m() through VAR_IN_OUT m : A when direct subclass B adds a VAR_IN_OUT -> E0501
    // naming B.
    let direct_sub = "
        FUNCTION_BLOCK A
        VAR x : INT; END_VAR
            x := x + 1;
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK SpecialBelt EXTENDS A
        VAR_IN_OUT extra : INT; END_VAR
            SUPER();
            extra := x;
        END_FUNCTION_BLOCK
        FUNCTION RunA
        VAR_IN_OUT m : A; END_VAR
            m();
        END_FUNCTION
        PROGRAM Main
        VAR a : A; END_VAR
            RunA(a);
        END_PROGRAM
    ";
    let diags = check(direct_sub);
    assert_eq!(error_codes(direct_sub), ["E0501"]);
    assert!(
        diags[0].message.contains("SpecialBelt"),
        "expected error message to name SpecialBelt, got: {}",
        diags[0].message
    );

    // Grandchild C EXTENDS B EXTENDS A adding VAR_IN_OUT -> E0501 naming C.
    let grand_sub = "
        FUNCTION_BLOCK A
        VAR x : INT; END_VAR
            x := x + 1;
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK Middle EXTENDS A
            SUPER();
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK DeepChild EXTENDS Middle
        VAR_IN_OUT extra : INT; END_VAR
            SUPER();
            extra := x;
        END_FUNCTION_BLOCK
        FUNCTION RunA
        VAR_IN_OUT m : A; END_VAR
            m();
        END_FUNCTION
        PROGRAM Main
        VAR a : A; END_VAR
            RunA(a);
        END_PROGRAM
    ";
    let diags = check(grand_sub);
    assert_eq!(error_codes(grand_sub), ["E0501"]);
    assert!(
        diags[0].message.contains("DeepChild"),
        "expected error message to name DeepChild, got: {}",
        diags[0].message
    );
}

// R-17.6.1
#[test]
fn static_recursion_refused_per_block_while_var_in_out_recursion_allowed() {
    // Direct self-recursion of method (bare and via THIS) -> E0312.
    assert_all_error(
        "FUNCTION_BLOCK A
        METHOD M M(); END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0312",
    );
    assert_all_error(
        "FUNCTION_BLOCK A
        METHOD M THIS.M(); END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0312",
    );

    // Direct self-recursion of property GET/SET through THIS -> E0312.
    assert_all_error(
        "FUNCTION_BLOCK A
        PROPERTY P : INT
        GET P := THIS.P; END_GET
        END_PROPERTY
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0312",
    );

    // Indirect static recursion via FUNCTION calling a named global instance -> E0312.
    assert_all_error(
        "VAR_GLOBAL g : A; END_VAR
        FUNCTION F g.M(); END_FUNCTION
        FUNCTION_BLOCK A
        METHOD M F(); END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0312",
    );

    // Per-block THIS recursion: A.M1 -> THIS.M2 (empty in A, no cycle on A alone), but
    // B EXTENDS A overrides M2 -> M1, forming a cycle on B -> E0312!
    assert_all_error(
        "FUNCTION_BLOCK A
        METHOD M1 THIS.M2(); END_METHOD
        METHOD M2 END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A
        METHOD OVERRIDE M2 M1(); END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0312",
    );

    // Per-block SUPER + THIS recursion: A.M1 -> THIS.Helper; B overrides M1 -> SUPER.M1() and
    // overrides Helper -> M1() -> E0312!
    assert_all_error(
        "FUNCTION_BLOCK A
        METHOD M1 THIS.Helper(); END_METHOD
        METHOD Helper END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A
        METHOD OVERRIDE M1 SUPER.M1(); END_METHOD
        METHOD OVERRIDE Helper M1(); END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main END_PROGRAM",
        "E0312",
    );

    // Non-recursive SUPER override is NOT a cycle and has_dynamic_recursion is false.
    let non_rec = "
        FUNCTION_BLOCK A
        METHOD M : INT M := 1; END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A
        METHOD OVERRIDE M : INT M := SUPER.M() + 1; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main VAR b : B; r : INT; END_VAR r := b.M(); END_PROGRAM
    ";
    let analysis = analyze(&[source("src/a.st", non_rec)]);
    assert_eq!(analysis.diagnostics, []);
    assert!(!analysis.checked.has_dynamic_recursion);

    // Allowed recursion through VAR_IN_OUT sets has_dynamic_recursion = true and emits 0 errors.
    let dyn_self = "
        FUNCTION_BLOCK Node
        VAR_INPUT stop : BOOL; END_VAR
        METHOD Step : INT
        VAR_IN_OUT next : Node; END_VAR
            IF stop THEN
                Step := 0;
            ELSE
                Step := 1 + next.Step(next := next);
            END_IF;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR a, b : Node; r : INT; END_VAR
            r := a.Step(next := b);
        END_PROGRAM
    ";
    let analysis = analyze(&[source("src/a.st", dyn_self)]);
    assert_eq!(analysis.diagnostics, []);
    assert!(analysis.checked.has_dynamic_recursion);

    // Mutual dynamic recursion through VAR_IN_OUT is also allowed and sets has_dynamic_recursion.
    let dyn_mutual = "
        FUNCTION_BLOCK A
        VAR_INPUT done : BOOL; END_VAR
        METHOD Ping : INT
        VAR_IN_OUT b : B; END_VAR
            IF done THEN Ping := 0; ELSE Ping := b.Pong(a := THIS); END_IF;
        END_METHOD
        END_FUNCTION_BLOCK
        FUNCTION_BLOCK B
        VAR_INPUT done : BOOL; END_VAR
        METHOD Pong : INT
        VAR_IN_OUT a : A; END_VAR
            IF done THEN Pong := 1; ELSE Pong := a.Ping(b := THIS); END_IF;
        END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR a : A; b : B; r : INT; END_VAR
            r := a.Ping(b := b);
        END_PROGRAM
    ";
    let analysis = analyze(&[source("src/a.st", dyn_mutual)]);
    assert_eq!(analysis.diagnostics, []);
    assert!(analysis.checked.has_dynamic_recursion);
}

#[test]
fn chapter_17_doc_examples_analyze_cleanly_and_compile_returns_e0204() {
    // Exact Motor (17.1), Speed property (17.2), and Belt (17.3) examples from docs/language.md.
    let doc_example = "
        FUNCTION_BLOCK Motor
        VAR_OUTPUT
            Running : BOOL;
        END_VAR
        VAR
            Starts : UDINT;
        END_VAR

        METHOD Start : BOOL
        VAR_INPUT
            Speed : REAL := 50.0;
        END_VAR
            IF Speed <= 0.0 THEN
                RETURN;
            END_IF;
            Running := TRUE;
            Starts := Starts + 1;
            Start := TRUE;
        END_METHOD

        METHOD PRIVATE Log
            ;
        END_METHOD

            Log();
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Belt EXTENDS Motor
        VAR
            Length : REAL := 2.0;
        END_VAR

        METHOD OVERRIDE Start : BOOL
        VAR_INPUT
            Speed : REAL := 50.0;
        END_VAR
            Start := SUPER.Start(Speed := Speed * 0.5);
        END_METHOD

            SUPER();
        END_FUNCTION_BLOCK

        FUNCTION_BLOCK Drive
        VAR
            Raw : REAL;
        END_VAR

        PROPERTY Speed : REAL
        GET
            Speed := Raw / 10.0;
        END_GET
        SET
            Raw := LIMIT(0.0, Speed, 100.0) * 10.0;
        END_SET
        END_PROPERTY
        END_FUNCTION_BLOCK

        PROGRAM Main
        VAR
            m : Motor;
            b : Belt;
            d : Drive;
            ok : BOOL;
            s : REAL;
        END_VAR
            ok := m.Start(Speed := 30.0);
            d.Speed := 25.0;
            s := d.Speed;
            ok := b.Start();
            b();
        END_PROGRAM
    ";

    let files = [source("src/a.st", doc_example)];
    let analysis = analyze(&files);
    assert_eq!(analysis.diagnostics, []);

    // Verify checked tree contains families and virtual/static dispatch metadata.
    assert!(!analysis.checked.families.is_empty());
    let main_pou = analysis
        .checked
        .pous
        .iter()
        .find(|p| p.name == "Main")
        .expect("Main");
    assert!(main_pou.body.iter().any(|s| matches!(
        &s.kind,
        StatementKind::Assign {
            value,
            ..
        } if matches!(&value.kind, ExpressionKind::Call(c) if matches!(c.target, Target::Method { .. }))
    )));

    // Until Step 2.3 (emitter), compile() on a valid Chapter 17 program returns clean E0204
    // (never E0901 or panic).
    let output = compile(&files, &Limits::default());
    assert!(output.artifact.is_none());
    assert!(
        output.diagnostics.iter().all(|d| d.code != "E0901"),
        "unexpected E0901: {:#?}",
        output.diagnostics
    );
    assert!(
        output.diagnostics.iter().any(|d| d.code == "E0204"),
        "expected E0204 from compile() until Step 2.3, got: {:#?}",
        output.diagnostics
    );
}
