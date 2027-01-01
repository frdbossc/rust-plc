//! Chapters 17 & 18 front-end tests: lexer, parser, AST round-trip printer, formatter, and
//! Step 2.1 checker E0204 refusal stubs.

#[path = "shared/printer.rs"]
mod printer;

use plc_lang::ast::{AccessorKind, Expr, Modifier, Part, PouKind, Step, Stmt, VarBase};
use plc_lang::lexer::{tokenize, Sym, TokenKind};
use plc_lang::names::Keyword;
use plc_lang::{analyze, compile, format, parse, FileId, Limits, LineIndex, Severity, SourceFile};

fn parse_ok(text: &str) -> Vec<Part> {
    let parsed = parse(FileId(0), text);
    assert_eq!(parsed.problems, [], "unexpected parse problems:\n{text}");
    assert_eq!(
        printer::difference(text),
        None,
        "printer round-trip mismatch:\n{text}"
    );
    parsed.parts
}

fn syntax_errors(text: &str) -> Vec<(&'static str, u32)> {
    let parsed = parse(FileId(0), text);
    let lines = LineIndex::new(text.as_bytes());
    parsed
        .problems
        .iter()
        .map(|p| (p.code, lines.line(p.span.start)))
        .collect()
}

fn check_codes(text: &str) -> Vec<&'static str> {
    let files = [SourceFile {
        path: "src/a.st".to_string(),
        text: text.as_bytes().to_vec(),
    }];
    let analysis = analyze(&files);
    assert!(
        analysis.diagnostics.iter().all(|d| d.code != "E0901"),
        "unexpected E0901 internal error: {:#?}\n{text}",
        analysis.diagnostics
    );
    analysis
        .diagnostics
        .iter()
        .filter(|d| d.severity() == Severity::Error)
        .map(|d| d.code)
        .collect()
}

fn assert_format_idempotent(name: &str, text: &str) -> String {
    let once = format(name, text).unwrap_or_else(|e| panic!("format failed on {name}: {e:#?}"));
    let twice = format(name, &once)
        .unwrap_or_else(|e| panic!("second format failed on {name}: {e:#?}\n{once}"));
    assert_eq!(
        once, twice,
        "formatter not idempotent on {name}:\n--- ONCE ---\n{once}\n--- TWICE ---\n{twice}"
    );
    assert_eq!(
        printer::difference(&once),
        None,
        "formatted output failed printer round-trip:\n{once}"
    );
    once
}

#[test]
fn lexes_cast_and_deref_symbols() {
    let lexed = tokenize(FileId(0), "h ?= d; THIS^.x; p^; ?");
    let syms: Vec<_> = lexed
        .tokens
        .iter()
        .filter_map(|t| match t.kind {
            TokenKind::Symbol(sym) => Some(sym),
            _ => None,
        })
        .collect();
    assert_eq!(
        syms,
        [
            Sym::Cast,
            Sym::Semicolon,
            Sym::Deref,
            Sym::Point,
            Sym::Semicolon,
            Sym::Deref,
            Sym::Semicolon,
        ]
    );
    // Standalone `?` is still E0101.
    assert_eq!(lexed.problems.len(), 1);
    assert_eq!(lexed.problems.iter().next().unwrap().code, "E0101");
}

#[test]
fn keywords_and_contextual_words() {
    // Reserved keywords of Ch. 17 & 18.
    for word in [
        "METHOD",
        "END_METHOD",
        "PROPERTY",
        "END_PROPERTY",
        "END_GET",
        "END_SET",
        "EXTENDS",
        "IMPLEMENTS",
        "INTERFACE",
        "END_INTERFACE",
        "THIS",
        "SUPER",
        "NULL",
    ] {
        assert!(
            matches!(Keyword::find(word), Some(k) if !matches!(k, Keyword::Unsupported(_))),
            "{word} should be a supported keyword"
        );
        // Declaring any of them as a variable name gives E0303.
        let src = format!("PROGRAM P\nVAR\n    {word} : INT;\nEND_VAR\nEND_PROGRAM\n");
        let errs = syntax_errors(&src);
        assert!(
            errs.contains(&("E0303", 3)),
            "{word} as name should give E0303, got {errs:?}"
        );
    }

    // Contextual words MUST NOT be reserved keywords (R-17.1.10).
    for word in [
        "PUBLIC",
        "PRIVATE",
        "PROTECTED",
        "INTERNAL",
        "OVERRIDE",
        "FINAL",
        "ABSTRACT",
        "GET",
        "SET",
    ] {
        assert_eq!(
            Keyword::find(word),
            None,
            "{word} must not be a reserved keyword"
        );
    }
}

#[test]
fn contextual_words_work_as_normal_names_everywhere() {
    // Using all 9 contextual words as variable names, FB names, method names, property names,
    // and statements inside GET/SET.
    let pure_st = "
PROGRAM Main
VAR
    Public : INT := 1;
    Private : INT := 2;
    Protected : INT := 3;
    Internal : INT := 4;
    Override : INT := 5;
    Final : INT := 6;
    Abstract : INT := 7;
    Get : INT := 8;
    Set : INT := 9;
END_VAR
    Public := Private + Protected + Internal + Override + Final + Abstract + Get + Set;
END_PROGRAM
";
    assert_eq!(check_codes(pure_st), Vec::<&str>::new());
    assert_format_idempotent("src/contextual.st", pure_st);

    // Contextual words as FB names, method names, property names, and statements in GET/SET!
    let oop_names = "
FUNCTION_BLOCK Abstract
VAR
    Private : INT;
    Public : INT;
    Set : INT;
    Get : INT;
END_VAR
METHOD Final : INT
    Final := Private;
END_METHOD
METHOD PUBLIC Private
    Private := 1;
END_METHOD
METHOD Override
    Public := 2;
END_METHOD
PROPERTY Get : INT
GET
    Private := 10;
    Get := Private;
END_GET
SET
    Set := Get;
    Public := Set;
END_SET
END_PROPERTY
PROPERTY PUBLIC Set : INT
GET PRIVATE
    Private := 3;
    Set := Private;
END_GET
SET INTERNAL
    Public := Set;
END_SET
END_PROPERTY
    Private := 0;
END_FUNCTION_BLOCK
";
    let parts = parse_ok(oop_names);
    let [Part::Pou(fb)] = parts.as_slice() else {
        panic!("expected one FUNCTION_BLOCK");
    };
    assert_eq!(fb.kind, PouKind::FunctionBlock);
    assert!(fb.modifiers.is_empty());
    assert_eq!(&*fb.name.text, "Abstract");
    assert_eq!(fb.methods.len(), 3);
    assert_eq!(&*fb.methods[0].name.text, "Final");
    assert!(fb.methods[0].modifiers.is_empty());
    assert_eq!(&*fb.methods[1].name.text, "Private");
    assert_eq!(fb.methods[1].modifiers.len(), 1);
    assert_eq!(fb.methods[1].modifiers[0].value, Modifier::Public);
    assert_eq!(&*fb.methods[2].name.text, "Override");
    assert!(fb.methods[2].modifiers.is_empty());

    assert_eq!(fb.properties.len(), 2);
    assert_eq!(&*fb.properties[0].name.text, "Get");
    assert!(fb.properties[0].modifiers.is_empty());
    assert_eq!(fb.properties[0].accessors.len(), 2);
    assert_eq!(fb.properties[0].accessors[0].kind, AccessorKind::Get);
    assert!(fb.properties[0].accessors[0].modifiers.is_empty());
    assert_eq!(fb.properties[0].accessors[0].body.len(), 2);
    assert_eq!(fb.properties[0].accessors[1].kind, AccessorKind::Set);
    assert!(fb.properties[0].accessors[1].modifiers.is_empty());
    assert_eq!(fb.properties[0].accessors[1].body.len(), 2);

    assert_eq!(&*fb.properties[1].name.text, "Set");
    assert_eq!(fb.properties[1].modifiers[0].value, Modifier::Public);
    assert_eq!(
        fb.properties[1].accessors[0].modifiers[0].value,
        Modifier::Private
    );
    assert_eq!(fb.properties[1].accessors[0].body.len(), 2);
    assert_eq!(
        fb.properties[1].accessors[1].modifiers[0].value,
        Modifier::Internal
    );
    assert_eq!(fb.properties[1].accessors[1].body.len(), 1);

    assert_format_idempotent("src/oop_names.st", oop_names);
}

#[test]
fn parses_chapter_17_and_18_doc_examples() {
    let ch17_18 = "
INTERFACE Device
    METHOD Start : BOOL
    END_METHOD
    METHOD Stop
    END_METHOD
    PROPERTY Ready : BOOL
        GET
        END_GET
    END_PROPERTY
END_INTERFACE

FUNCTION_BLOCK Motor
VAR_OUTPUT
    Running : BOOL;
END_VAR
VAR
    Starts : UDINT;
    Raw : REAL;
END_VAR

METHOD Start : BOOL                    // TRUE when it could start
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

PROPERTY Speed : REAL
GET
    Speed := Raw / 10.0;
END_GET
SET
    Raw := LIMIT(0.0, Speed, 100.0) * 10.0;
END_SET
END_PROPERTY

    // the body of the block
END_FUNCTION_BLOCK

FUNCTION_BLOCK Belt EXTENDS Motor IMPLEMENTS Device
VAR
    Length : REAL := 2.0;
END_VAR

METHOD OVERRIDE Start : BOOL
VAR_INPUT
    Speed : REAL := 50.0;
END_VAR
    Start := SUPER.Start(Speed := Speed * 0.5);
END_METHOD

METHOD Stop
    Running := FALSE;
END_METHOD

PROPERTY Ready : BOOL
GET
    Ready := Running;
END_GET
END_PROPERTY

    SUPER();          // runs the body of Motor
END_FUNCTION_BLOCK
";
    let parts = parse_ok(ch17_18);
    assert_eq!(parts.len(), 3);
    assert_format_idempotent("src/ch17_18.st", ch17_18);
}

#[test]
fn parses_section_21_fifty_device_line() {
    let fifty_devices = "
TYPE
    DeviceState : (Stopped, Starting, Running, Faulted);
END_TYPE

INTERFACE Device
    METHOD Start
    END_METHOD
    METHOD Stop
    END_METHOD
    METHOD Run
    VAR_INPUT
        Reset : BOOL;
    END_VAR
    END_METHOD
    PROPERTY State : DeviceState
        GET
        END_GET
    END_PROPERTY
END_INTERFACE

(* What every device does in the same way. A new kind only says how it knows that it runs. *)
FUNCTION_BLOCK ABSTRACT BaseDevice IMPLEMENTS Device
VAR_INPUT
    StartTime : TIME := T#3s;
END_VAR
VAR_OUTPUT
    Contactor : BOOL;
END_VAR
VAR
    Now : DeviceState;
    Late : TON;
    NotRunning : ALARM := (Text := 'The device stopped, or did not start in time');
END_VAR

METHOD Start
    IF Now = DeviceState#Stopped THEN
        Now := DeviceState#Starting;
    END_IF;
END_METHOD

METHOD Stop
    IF Now <> DeviceState#Faulted THEN
        Now := DeviceState#Stopped;
    END_IF;
END_METHOD

METHOD Run
VAR_INPUT
    Reset : BOOL;
END_VAR
    Late(IN := Now = DeviceState#Starting, PT := StartTime);
    CASE Now OF
        DeviceState#Starting:
            IF IsRunning() THEN
                Now := DeviceState#Running;
            ELSIF Late.Q THEN
                Now := DeviceState#Faulted;
            END_IF;
        DeviceState#Running:
            IF NOT IsRunning() THEN
                Now := DeviceState#Faulted;
            END_IF;
        DeviceState#Faulted:
            IF Reset THEN
                Now := DeviceState#Stopped;
            END_IF;
    END_CASE;
    Contactor := Now = DeviceState#Starting OR Now = DeviceState#Running;
    NotRunning(Signal := Now = DeviceState#Faulted, Ack := Reset);
END_METHOD

METHOD PROTECTED ABSTRACT IsRunning : BOOL
END_METHOD

PROPERTY State : DeviceState
GET
    State := Now;
END_GET
END_PROPERTY
END_FUNCTION_BLOCK

FUNCTION_BLOCK Belt EXTENDS BaseDevice
VAR_INPUT
    Contact : BOOL;                              // of the contactor
END_VAR

METHOD PROTECTED OVERRIDE IsRunning : BOOL
    IsRunning := Contact;
END_METHOD
END_FUNCTION_BLOCK

FUNCTION_BLOCK Drive EXTENDS BaseDevice
VAR_INPUT
    Speed, Wanted : REAL;
END_VAR

METHOD PROTECTED OVERRIDE IsRunning : BOOL
    IsRunning := Speed > 0.9 * Wanted;
END_METHOD
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    Belts : ARRAY[1..40] OF Belt;
    Drives : ARRAY[1..10] OF Drive;
    Line : ARRAY[1..50] OF Device;               // in the order of the machine
    RunLine, Reset : BOOL;
    AllRun : BOOL;
    i : INT;
END_VAR
    FOR i := 1 TO 40 DO
        Line[i] := Belts[i];
    END_FOR;
    FOR i := 1 TO 10 DO
        Line[40 + i] := Drives[i];
    END_FOR;

    AllRun := TRUE;
    FOR i := 50 TO 1 BY -1 DO
        IF RunLine AND AllRun THEN
            Line[i].Start();
        ELSE
            Line[i].Stop();
        END_IF;
        Line[i].Run(Reset := Reset);
        AllRun := AllRun AND Line[i].State = DeviceState#Running;
    END_FOR;
END_PROGRAM
";
    let parts = parse_ok(fifty_devices);
    assert_eq!(parts.len(), 6);
    assert_format_idempotent("src/line.st", fifty_devices);
    // Checker must refuse cleanly with E0204 (and never panic or emit E0901).
    let codes = check_codes(fifty_devices);
    assert!(codes.contains(&"E0204"), "expected E0204, got {codes:?}");
}

#[test]
fn parses_this_super_deref_null_and_cast() {
    let src = "
FUNCTION_BLOCK Demo
    x := THIS;
    x := THIS.Name;
    x := THIS^.Name;
    THIS.Start();
    THIS^.Start(a := 1);
    THIS.a[i].b := 1;
    SUPER();
    SUPER^();
    x := SUPER.Start();
    x := SUPER^.Start();
    x := r^;
    x := r^.Speed;
    x := r^[2];
    r^();
    r^.Start();
    d := NULL;
    IF d = NULL OR d <> NULL THEN
        h ?= d;
        THIS.h ?= d;
    END_IF;
END_FUNCTION_BLOCK
";
    let parts = parse_ok(src);
    let [Part::Pou(fb)] = parts.as_slice() else {
        panic!("expected FB");
    };
    // Spot-check AST variants.
    assert!(matches!(
        &fb.body[0].value,
        Stmt::Assign {
            value: plc_lang::ast::Node {
                value: Expr::Variable(v),
                ..
            },
            ..
        } if matches!(v.base, VarBase::This(_)) && v.steps.is_empty()
    ));
    assert!(matches!(
        &fb.body[2].value,
        Stmt::Assign {
            value: plc_lang::ast::Node {
                value: Expr::Variable(v),
                ..
            },
            ..
        } if matches!(v.base, VarBase::This(_))
            && matches!(v.steps.as_slice(), [s0, s1] if matches!(s0.value, Step::Deref) && matches!(s1.value, Step::Member(_)))
    ));
    assert!(matches!(
        &fb.body[7].value,
        Stmt::Call(c) if matches!(c.target.base, VarBase::Super(_))
            && matches!(c.target.steps.as_slice(), [s0] if matches!(s0.value, Step::Deref))
    ));
    assert!(matches!(
        &fb.body[15].value,
        Stmt::Assign {
            value: plc_lang::ast::Node {
                value: Expr::Null,
                ..
            },
            ..
        }
    ));
    let Stmt::If { branches, .. } = &fb.body[16].value else {
        panic!("expected IF");
    };
    assert!(matches!(&branches[0].1[0].value, Stmt::Cast { .. }));
    assert!(matches!(&branches[0].1[1].value, Stmt::Cast { .. }));

    assert_format_idempotent("src/exprs.st", src);
}

#[test]
fn preserves_intermixed_member_and_accessor_order() {
    let src = "
FUNCTION_BLOCK Mixed
PROPERTY First : INT
SET
    x := First;
END_SET
GET
    First := x;
END_GET
END_PROPERTY

METHOD Middle : BOOL
    Middle := TRUE;
END_METHOD

PROPERTY Last : BOOL
GET
    Last := FALSE;
END_GET
END_PROPERTY
END_FUNCTION_BLOCK
";
    let parts = parse_ok(src);
    let [Part::Pou(fb)] = parts.as_slice() else {
        panic!("expected FB");
    };
    assert_eq!(fb.properties[0].accessors[0].kind, AccessorKind::Set);
    assert_eq!(fb.properties[0].accessors[1].kind, AccessorKind::Get);
    let formatted = assert_format_idempotent("src/mixed.st", src);
    let first_pos = formatted.find("PROPERTY First").unwrap();
    let set_pos = formatted.find("SET").unwrap();
    let get_pos = formatted.find("GET").unwrap();
    let mid_pos = formatted.find("METHOD Middle").unwrap();
    let last_pos = formatted.find("PROPERTY Last").unwrap();
    assert!(first_pos < set_pos && set_pos < get_pos && get_pos < mid_pos && mid_pos < last_pos);
}

#[test]
fn syntax_errors_and_recovery() {
    // Missing END_METHOD, END_PROPERTY, END_GET, END_SET, END_INTERFACE
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B\nMETHOD M\n    x := 1;\nEND_FUNCTION_BLOCK\n"),
        [("E0202", 2)]
    );
    assert_eq!(
        syntax_errors(
            "FUNCTION_BLOCK B\nPROPERTY P : INT\nGET\n    P := 1;\nEND_GET\nEND_FUNCTION_BLOCK\n"
        ),
        [("E0202", 2)]
    );
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B\nPROPERTY P : INT\nGET\n    P := 1;\nSET\n    x := P;\nEND_SET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n"),
        [("E0202", 3)]
    );
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B\nPROPERTY P : INT\nSET\n    x := P;\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n"),
        [("E0202", 3)]
    );
    assert_eq!(
        syntax_errors("INTERFACE I\n    METHOD M\n    END_METHOD\nPROGRAM P\nEND_PROGRAM\n"),
        [("E0202", 1)]
    );

    // Empty property without GET or SET (R-17.2.3 -> E0201)
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B\nPROPERTY P : INT\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n"),
        [("E0201", 2)]
    );

    // METHOD / PROPERTY after body statement in FUNCTION_BLOCK (R-17.1.1 -> E0201)
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B\n    x := 1;\nMETHOD M\n    x := 2;\nEND_METHOD\nEND_FUNCTION_BLOCK\n"),
        [("E0201", 3)]
    );
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B\n    x := 1;\nPROPERTY P : INT\nGET\n    P := 1;\nEND_GET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n"),
        [("E0201", 3)]
    );

    // METHOD / PROPERTY in PROGRAM or FUNCTION (R-17.1.1 -> E0204)
    assert_eq!(
        syntax_errors("PROGRAM P\nMETHOD M\n    x := 1;\nEND_METHOD\nEND_PROGRAM\n"),
        [("E0204", 2)]
    );
    assert_eq!(
        syntax_errors("FUNCTION F : INT\nPROPERTY P : INT\nGET\n    P := 1;\nEND_GET\nEND_PROPERTY\nEND_FUNCTION\n"),
        [("E0204", 2)]
    );

    // Statements in INTERFACE method / property (R-18.1.1 -> E0201)
    assert_eq!(
        syntax_errors(
            "INTERFACE I\n    METHOD M\n        x := 1;\n    END_METHOD\nEND_INTERFACE\n"
        ),
        [("E0201", 3)]
    );
    assert_eq!(
        syntax_errors("INTERFACE I\n    PROPERTY P : INT\n        GET\n            P := 1;\n        END_GET\n    END_PROPERTY\nEND_INTERFACE\n"),
        [("E0201", 4)]
    );

    // Deref on function result is refused (R-19.1.6 -> E0201)
    assert_eq!(
        syntax_errors("PROGRAM P\n    x := F()^;\nEND_PROGRAM\n"),
        [("E0201", 2)]
    );

    // Inheritance header errors recover cleanly without panicking
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B EXTENDS\nEND_FUNCTION_BLOCK\n"),
        [("E0201", 1)]
    );
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B EXTENDS A, C\nEND_FUNCTION_BLOCK\n"),
        [("E0201", 1)]
    );
    assert_eq!(
        syntax_errors("FUNCTION_BLOCK B IMPLEMENTS I EXTENDS A\nEND_FUNCTION_BLOCK\n"),
        [("E0201", 1)]
    );

    // Duplicate/invalid modifier combinations are preserved verbatim in the AST for Step 2.2
    let parts = parse_ok(
        "FUNCTION_BLOCK FINAL ABSTRACT B\nMETHOD PUBLIC PRIVATE FINAL ABSTRACT M\nEND_METHOD\nEND_FUNCTION_BLOCK\n",
    );
    let [Part::Pou(fb)] = parts.as_slice() else {
        panic!("expected FB");
    };
    assert_eq!(
        fb.modifiers.iter().map(|m| m.value).collect::<Vec<_>>(),
        [Modifier::Final, Modifier::Abstract]
    );
    assert_eq!(
        fb.methods[0]
            .modifiers
            .iter()
            .map(|m| m.value)
            .collect::<Vec<_>>(),
        [
            Modifier::Public,
            Modifier::Private,
            Modifier::Final,
            Modifier::Abstract
        ]
    );

    // Nesting depth limit (R-12.1.1) inside METHOD and GET
    let deep = format!(
        "FUNCTION_BLOCK B\nMETHOD M\n{}x := 1;{}\nEND_METHOD\nEND_FUNCTION_BLOCK\n",
        "IF a THEN ".repeat(65),
        "END_IF; ".repeat(65)
    );
    assert_eq!(syntax_errors(&deep), [("E0203", 3)]);
    let deep_prop = format!(
        "FUNCTION_BLOCK B\nPROPERTY P : INT\nGET\n{}P := 1;{}\nEND_GET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n",
        "IF a THEN ".repeat(65),
        "END_IF; ".repeat(65)
    );
    assert_eq!(syntax_errors(&deep_prop), [("E0203", 4)]);
}

#[test]
fn checker_refuses_all_ch17_18_constructs_with_e0204() {
    // Chapter 18 & 19 constructs are still refused by analyze() with E0204 until Steps 3.1 / 4.1.
    let ch18_19_cases = [
        "INTERFACE I\nEND_INTERFACE\nPROGRAM P\nEND_PROGRAM\n",
        "FUNCTION_BLOCK B IMPLEMENTS I\nEND_FUNCTION_BLOCK\nPROGRAM P\nEND_PROGRAM\n",
        "PROGRAM P\nVAR p, x : INT; END_VAR\n    x := p^;\nEND_PROGRAM\n",
        "PROGRAM P\nVAR x : INT; END_VAR\n    x := NULL;\nEND_PROGRAM\n",
        "PROGRAM P\nVAR a, b : INT; END_VAR\n    a ?= b;\nEND_PROGRAM\n",
    ];
    for src in ch18_19_cases {
        let codes = check_codes(src);
        assert!(
            codes.contains(&"E0204"),
            "expected E0204, got {codes:?} for:\n{src}"
        );
    }

    // Chapter 17 constructs pass analyze() with 0 errors and return clean E0204 from compile()
    // until Step 2.3 (emitter).
    let ch17_cases = [
        "FUNCTION_BLOCK ABSTRACT B\nEND_FUNCTION_BLOCK\nPROGRAM P\nEND_PROGRAM\n",
        "FUNCTION_BLOCK A\nEND_FUNCTION_BLOCK\nFUNCTION_BLOCK B EXTENDS A\nEND_FUNCTION_BLOCK\nPROGRAM P\nEND_PROGRAM\n",
        "FUNCTION_BLOCK B\nMETHOD M\nEND_METHOD\nEND_FUNCTION_BLOCK\nPROGRAM P\nEND_PROGRAM\n",
        "FUNCTION_BLOCK B\nPROPERTY P : INT\nGET\n    P := 1;\nEND_GET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\nPROGRAM Main\nEND_PROGRAM\n",
    ];
    for src in ch17_cases {
        assert_eq!(
            check_codes(src),
            Vec::<&str>::new(),
            "expected analyze() to accept Chapter 17 construct:\n{src}"
        );
        let files = [SourceFile {
            path: "src/a.st".to_string(),
            text: src.as_bytes().to_vec(),
        }];
        let out = compile(&files, &Limits::default());
        assert!(
            out.artifact.is_none(),
            "expected compile() to refuse Chapter 17 until Step 2.3:\n{src}"
        );
        assert!(
            out.diagnostics.iter().all(|d| d.code != "E0901"),
            "unexpected E0901: {:#?}\n{src}",
            out.diagnostics
        );
        assert!(
            out.diagnostics.iter().any(|d| d.code == "E0204"),
            "expected E0204 from compile(), got {:?} for:\n{src}",
            out.diagnostics
        );
    }

    // THIS and SUPER outside a FUNCTION_BLOCK are now checked as E0301 (R-17.4.1, R-17.4.2).
    assert_eq!(
        check_codes("PROGRAM P\nVAR x : INT; END_VAR\n    x := THIS;\nEND_PROGRAM\n"),
        ["E0301"]
    );
    assert_eq!(
        check_codes("PROGRAM P\n    SUPER();\nEND_PROGRAM\n"),
        ["E0301"]
    );

    // Referencing an unsupported INTERFACE as a type emits only E0204, not a cascading E0305.
    let iface_use = "\
INTERFACE Device
    METHOD Start
    END_METHOD
END_INTERFACE
PROGRAM Main
VAR
    d : Device;
END_VAR
END_PROGRAM
";
    assert_eq!(check_codes(iface_use), ["E0204"]);
}

#[test]
fn review_regressions_accessor_semicolons_modifiers_and_header_comments() {
    // Finding 1: broken statement `Private;` inside GET must NOT be absorbed as Modifier::Private.
    assert_eq!(
        syntax_errors(
            "FUNCTION_BLOCK B\nPROPERTY P : INT\nGET\n    Private;\n    P := 1;\nEND_GET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n"
        ),
        [("E0201", 4)]
    );
    // Same-line semicolon behind GET/SET or its modifier is refused like METHOD/PROPERTY.
    assert_eq!(
        syntax_errors(
            "FUNCTION_BLOCK B\nPROPERTY P : INT\nGET; P := 1; END_GET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n"
        ),
        [("E0201", 3)]
    );
    assert_eq!(
        syntax_errors(
            "FUNCTION_BLOCK B\nPROPERTY P : INT\nGET PRIVATE; P := 1; END_GET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n"
        ),
        [("E0201", 3)]
    );
    // Empty statement on the next line inside GET stays valid.
    parse_ok(
        "FUNCTION_BLOCK B\nPROPERTY P : INT\nGET\n    ;\nEND_GET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n",
    );

    // Finding 4: `FUNCTION_BLOCK Public\n x = 1;` keeps `Public` as the block name and reports
    // the bad `=` assignment clearly; `PROPERTY PUBLIC INT : INT` reports E0303 on `INT`.
    let bad_assign = parse(
        FileId(0),
        "FUNCTION_BLOCK Public\n    x = 1;\nEND_FUNCTION_BLOCK\n",
    );
    assert!(
        bad_assign
            .problems
            .iter()
            .any(|p| p.code == "E0201" && p.message.contains(":=")),
        "{:?}",
        bad_assign.problems
    );
    assert_eq!(
        syntax_errors(
            "FUNCTION_BLOCK B\nPROPERTY PUBLIC INT : INT\nGET\nEND_GET\nEND_PROPERTY\nEND_FUNCTION_BLOCK\n"
        ),
        [("E0303", 2)]
    );

    // Multiline METHOD/PROPERTY headers with `//` comments between modifier and `Name : Type`
    // must still parse and format cleanly (R-1.1.4).
    let multiline_hdr = "\
FUNCTION_BLOCK B
METHOD PUBLIC // comment
    Foo : INT
    Foo := 1;
END_METHOD
PROPERTY PUBLIC // comment
    Bar : INT
GET
    Bar := 1;
END_GET
END_PROPERTY
END_FUNCTION_BLOCK
";
    let parts = parse_ok(multiline_hdr);
    let [Part::Pou(fb)] = parts.as_slice() else {
        panic!("expected FB");
    };
    assert_eq!(fb.methods[0].modifiers.len(), 1);
    assert_eq!(fb.methods[0].name.text.as_ref(), "Foo");
    assert_eq!(fb.properties[0].modifiers.len(), 1);
    assert_eq!(fb.properties[0].name.text.as_ref(), "Bar");
    let formatted_ml = format("a.st", multiline_hdr).unwrap();
    assert_eq!(format("a.st", &formatted_ml).unwrap(), formatted_ml);

    // Finding 3: inline `(* ... *)` and `//` comments in Ch. 17/18 headers format with single
    // spaces and 4-space indentation, never double spaces or 5-space indentation.
    let fb_block_comments = format(
        "a.st",
        "FUNCTION_BLOCK (* a *) ABSTRACT (* b *) Motor\nEND_FUNCTION_BLOCK\n",
    )
    .unwrap();
    assert_eq!(
        fb_block_comments,
        "FUNCTION_BLOCK (* a *) ABSTRACT (* b *) Motor\nEND_FUNCTION_BLOCK\n"
    );
    assert_eq!(
        format("a.st", &fb_block_comments).unwrap(),
        fb_block_comments
    );

    let fb_line_comment = format(
        "a.st",
        "FUNCTION_BLOCK Motor // header comment\nEXTENDS Base\nEND_FUNCTION_BLOCK\n",
    )
    .unwrap();
    assert_eq!(
        fb_line_comment,
        "FUNCTION_BLOCK Motor // header comment\n    EXTENDS Base\nEND_FUNCTION_BLOCK\n"
    );
    assert_eq!(format("a.st", &fb_line_comment).unwrap(), fb_line_comment);

    let iface_comment = format(
        "a.st",
        "INTERFACE (* a *) Dev // ext\nEXTENDS A, B\n    METHOD (* c1 *) PUBLIC (* c2 *) M : INT\n    END_METHOD\n    PROPERTY (* p1 *) P : INT\n        GET (* g1 *) PRIVATE\n        END_GET\n    END_PROPERTY\nEND_INTERFACE\n",
    )
    .unwrap();
    assert!(!iface_comment.contains("  ABSTRACT") && !iface_comment.contains("  PUBLIC"));
    assert!(!iface_comment.contains("     EXTENDS"), "{iface_comment}");
    assert!(!iface_comment.contains("(* a *)  "), "{iface_comment}");
    assert!(!iface_comment.contains("(* c1 *)  "), "{iface_comment}");
    assert!(!iface_comment.contains("(* g1 *)  "), "{iface_comment}");
    assert_eq!(format("a.st", &iface_comment).unwrap(), iface_comment);
}
