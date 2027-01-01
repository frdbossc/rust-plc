//! Random and damaged text: the compiler never panics, always comes to an end, and loses
//! nothing of the text. What it accepts passes the verifier.

#[path = "shared/attributes.rs"]
mod attributes;
#[path = "shared/printer.rs"]
mod printer;

use std::time::Instant;

use plc_lang::lexer::{tokenize, TokenKind};
use plc_lang::{
    analyze, compile, parse, Diagnostic, FileId, Limits, Severity, SourceFile, MAX_FILE_BYTES,
};

/// SplitMix64. The same seed gives the same sequence.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Pieces that are likely to meet in a wrong way.
const PIECES: &[&str] = &[
    " ", "\n", "\r", "\r\n", "\t", ";", ":", "=", ":=", "?=", "=>", "<", ">", "<>", "*", "**", "/",
    "//", "(*", "*)", "/*", "*/", "(", ")", "[", "]", ",", ".", "..", "+", "-", "&", "#", "%", "'",
    "\"", "$", "{", "}", "^", "?", "_", "0", "1", "9", "42", "16#", "2#", "1.5", "E", "e-", "1E3",
    "INT#", "T#", "5s", "1h", "ms", "BOOL#", "%IX0.0", "%QW", "%M", "X3", "a", "b1", "Mode",
    "Auto", "é", "€", "\u{feff}", "\u{200b}", "\0", "\u{e000}", "😀",
];

fn random_text(rng: &mut Rng) -> String {
    let count = rng.below(40);
    (0..count)
        .map(|_| PIECES[rng.below(PIECES.len())])
        .collect()
}

fn check_tokens(text: &str) {
    let lexed = tokenize(FileId(0), text);
    let mut end = 0;
    for token in &lexed.tokens {
        assert_eq!(token.start as usize, end, "{text:?}");
        end += token.len as usize;
        assert!(text.is_char_boundary(end), "{text:?}");
        assert_eq!(token.len == 0, token.kind == TokenKind::End, "{text:?}");
    }
    assert_eq!(end, text.len(), "{text:?}");
    let last = lexed.tokens.last().map(|token| token.kind);
    assert_eq!(last, Some(TokenKind::End));
    // What is wrong always has an error.
    let wrong = |kind| matches!(kind, TokenKind::Unknown(_) | TokenKind::Bad(_));
    if lexed.tokens.iter().any(|token| wrong(token.kind)) {
        assert!(!lexed.problems.is_empty(), "{text:?}");
    }
    for problem in lexed.problems.iter() {
        assert!(problem.span.end as usize <= text.len(), "{text:?}");
        assert!(
            text.is_char_boundary(problem.span.start as usize),
            "{text:?}"
        );
    }
}

#[test]
fn the_tokens_of_random_text_are_that_text() {
    let mut rng = Rng(1);
    for _ in 0..200_000 {
        check_tokens(&random_text(&mut rng));
    }
}

/// Words of whole programs, so that random text gets deep into the parser.
const WORDS: &[&str] = &[
    "PROGRAM",
    "END_PROGRAM",
    "FUNCTION",
    "END_FUNCTION",
    "FUNCTION_BLOCK",
    "END_FUNCTION_BLOCK",
    "TYPE",
    "END_TYPE",
    "STRUCT",
    "END_STRUCT",
    "VAR",
    "VAR_INPUT",
    "VAR_IN_OUT",
    "VAR_GLOBAL",
    "CONSTANT",
    "RETAIN",
    "END_VAR",
    "AT",
    "ARRAY",
    "OF",
    "STRING",
    "INT",
    "REAL",
    "BOOL",
    "TIME",
    "IF",
    "THEN",
    "ELSIF",
    "ELSE",
    "END_IF",
    "CASE",
    "END_CASE",
    "FOR",
    "TO",
    "BY",
    "DO",
    "END_FOR",
    "WHILE",
    "END_WHILE",
    "REPEAT",
    "UNTIL",
    "END_REPEAT",
    "EXIT",
    "RETURN",
    "AND",
    "OR",
    "NOT",
    "MOD",
    "TRUE",
    "INTERFACE",
    "END_INTERFACE",
    "METHOD",
    "END_METHOD",
    "PROPERTY",
    "END_PROPERTY",
    "GET",
    "END_GET",
    "SET",
    "END_SET",
    "EXTENDS",
    "IMPLEMENTS",
    "PUBLIC",
    "PRIVATE",
    "PROTECTED",
    "INTERNAL",
    "OVERRIDE",
    "FINAL",
    "ABSTRACT",
    "THIS",
    "SUPER",
    "NULL",
    "UNION",
    "POINTER",
    "a",
    "b",
    "M",
    "t",
    "1",
    "2",
    "1.5",
    "T#5s",
    "'x'",
    "%IX0.0",
    ":=",
    "?=",
    "=>",
    "^",
    ":",
    ";",
    ";",
    ";",
    ",",
    ".",
    "..",
    "(",
    ")",
    "[",
    "]",
    "+",
    "-",
    "*",
    "**",
    "=",
    "<",
    "#",
    "\n",
    "\n",
    "(*",
    "*)",
    "//",
    "?",
];

fn random_words(rng: &mut Rng) -> String {
    let count = rng.below(80);
    let words = (0..count).map(|_| WORDS[rng.below(WORDS.len())]);
    words.collect::<Vec<_>>().join(" ")
}

/// Reads the text and checks what must always hold.
fn check_parser(text: &str) {
    let parsed = parse(FileId(0), text);
    let starts = parsed.problems.iter().map(|p| p.span.start);
    assert!(starts.max().unwrap_or(0) as usize <= text.len(), "{text:?}");
    if let Some(different) = printer::difference(text) {
        panic!("{different}\n{text}");
    }
    // Text that isn't read has an error.
    let words = parsed.tokens.iter().filter(|t| !t.kind.is_blank()).count();
    if parsed.parts.is_empty() && words > 1 {
        let start: String = text.chars().take(200).collect();
        assert!(!parsed.problems.is_empty(), "{start:?}");
    }
}

#[test]
fn random_words_are_read_to_the_end() {
    let mut rng = Rng(2);
    for _ in 0..200_000 {
        let text = random_words(&mut rng);
        check_parser(&text);
        check_all(&text);
        check_parser(&random_text(&mut rng));
    }
}

/// Checks the text, and that the program is complete when there are no errors.
fn check_all(text: &str) {
    let file = SourceFile {
        path: "src/a.st".to_string(),
        text: text.as_bytes().to_vec(),
    };
    let files = [file];
    let analysis = analyze(&files);
    let found = &analysis.diagnostics;
    // Not even next to an error of the source.
    assert!(found.iter().all(|d| d.code != "E0901"), "{found:?}\n{text}");
    if found.iter().any(|d| d.severity() == Severity::Error) {
        return;
    }
    let shown = format!("{:?}", analysis.checked);
    // The type of something with an error.
    assert!(!shown.contains("TypeId(0)"), "{text}");
    assert_eq!(analysis.checked.order.len(), analysis.checked.pous.len());
    if let Some(different) = attributes::difference(&files) {
        panic!("{different}\n{text}");
    }
    compiles(&files);
}

/// A checked program can only be too large. Everything else that `compile` finds, such as a
/// program that the verifier refuses, is a mistake in the compiler. Gives the code.
fn compiles(files: &[SourceFile]) -> Option<&'static str> {
    let output = compile(files, &Limits::default());
    let error = output
        .diagnostics
        .iter()
        .find(|d| d.severity() == Severity::Error);
    // Until step 2.3, methods can be checked and not compiled.
    let is_later = |e: &Diagnostic| e.code == "E0204" && e.message.ends_with("compiled yet");
    let is_size =
        error.is_none_or(|e| ["E0601", "E0602", "E0603"].contains(&e.code) || is_later(e));
    assert!(
        is_size,
        "{error:?}\n{}",
        String::from_utf8_lossy(&files[0].text)
    );
    assert_eq!(output.artifact.is_none(), error.is_some());
    error.map(|e| e.code)
}

/// Valid programs: with every kind of part and statement, and with constants and types that need
/// each other.
const VALID: [&str; 3] = [
    include_str!("programs/all_statements.st"),
    include_str!("programs/constants.st"),
    include_str!("programs/objects.st"),
];

/// Valid syntax covering Chapters 17 & 18 (methods, properties, inheritance, interfaces,
/// modifiers, THIS/THIS^, SUPER/SUPER^, NULL, ?=).
const OOP_SYNTAX: &str = "
INTERFACE BaseDevice
    METHOD Start : BOOL
    END_METHOD
    PROPERTY Ready : BOOL
        GET
        END_GET
    END_PROPERTY
END_INTERFACE

INTERFACE Device EXTENDS BaseDevice
    METHOD Stop
    END_METHOD
    METHOD Run
    VAR_INPUT
        Reset : BOOL;
    END_VAR
    END_METHOD
    PROPERTY Speed : REAL
        GET
        END_GET
        SET
        END_SET
    END_PROPERTY
END_INTERFACE

FUNCTION_BLOCK ABSTRACT Motor IMPLEMENTS Device
VAR_OUTPUT
    Running : BOOL;
END_VAR
VAR
    Raw : REAL;
    Starts : UDINT;
END_VAR

METHOD PUBLIC Start : BOOL
VAR_INPUT
    Speed : REAL := 50.0;
END_VAR
    IF Speed <= 0.0 THEN
        RETURN;
    END_IF;
    THIS.Running := TRUE;
    THIS^.Starts := THIS^.Starts + 1;
    Start := TRUE;
END_METHOD

METHOD PRIVATE Log
    ;
END_METHOD

METHOD PROTECTED ABSTRACT IsRunning : BOOL
END_METHOD

PROPERTY PUBLIC Speed : REAL
GET
    Speed := Raw / 10.0;
END_GET
SET PRIVATE
VAR_TEMP
    Clamped : REAL;
END_VAR
    Clamped := Speed;
    Raw := Clamped * 10.0;
END_SET
END_PROPERTY

PROPERTY Ready : BOOL
GET INTERNAL
    Ready := Running;
END_GET
END_PROPERTY
    THIS.Log();
END_FUNCTION_BLOCK

FUNCTION_BLOCK FINAL Belt EXTENDS Motor IMPLEMENTS Device, BaseDevice
VAR
    Length : REAL := 2.0;
    Other : Device;
END_VAR

METHOD PUBLIC OVERRIDE Start : BOOL
VAR_INPUT
    Speed : REAL := 50.0;
END_VAR
    Start := SUPER.Start(Speed := Speed * 0.5);
    IF Other <> NULL THEN
        Other.Stop();
    END_IF;
END_METHOD

METHOD PROTECTED FINAL OVERRIDE IsRunning : BOOL
    IsRunning := SUPER^.Start(Speed := 1.0);
END_METHOD

    SUPER();
    SUPER^();
    Other ?= THIS;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    B : Belt;
    D : Device;
    H : BaseDevice;
    Public : INT;
    Private : INT;
    Get : INT;
    Set : INT;
END_VAR
    D := B;
    H ?= D;
    IF H <> NULL THEN
        B.Start(Speed := 25.0);
    END_IF;
    Public := Private + Get + Set;
END_PROGRAM
";

#[test]
fn damaged_programs_are_read_to_the_end() {
    std::thread::scope(|scope| {
        for valid in VALID {
            scope.spawn(|| damage(valid));
        }
        scope.spawn(|| damage(OOP_SYNTAX));
    });
}

fn damage(valid: &str) {
    assert_eq!(parse(FileId(0), valid).problems, []);
    let mut rng = Rng(3);
    let bounds: Vec<usize> = (0..=valid.len())
        .filter(|i| valid.is_char_boundary(*i))
        .collect();
    for _ in 0..20_000 {
        let mut text = valid.to_string();
        let (a, b) = (
            bounds[rng.below(bounds.len())],
            bounds[rng.below(bounds.len())],
        );
        match rng.below(4) {
            // Cut a piece out, of any size or a few characters.
            0 => text.replace_range(a.min(b)..a.max(b), ""),
            1 => {
                let end = bounds.iter().copied().find(|i| *i >= a + rng.below(8));
                text.replace_range(a..end.unwrap_or(a).max(a), "");
            }
            2 => text.insert_str(a, WORDS[rng.below(WORDS.len())]),
            _ => {
                let piece = valid[a.min(b)..a.max(b)].to_string();
                text.insert_str(a, &piece[..piece.floor_char_boundary(200)]);
            }
        }
        check_parser(&text);
        check_all(&text);
    }
}

/// The syntax tree without the places in the source.
fn tree_of(text: &str) -> Option<String> {
    let parsed = parse(FileId(0), text);
    if !parsed.problems.is_empty() {
        return None;
    }
    // A span is shown as `12..15`.
    let shown = format!("{:?}", parsed.parts);
    let words = shown
        .split("span: ")
        .map(|part| match part.find([',', ' ', '}']) {
            Some(end) => &part[end..],
            None => part,
        });
    Some(words.collect())
}

/// The parser must not pass over a word without a message. So a program with one word less, or
/// with one word twice, has an error or another tree.
#[test]
fn every_word_counts() {
    for (valid, min_words) in [(VALID[0], 500), (VALID[1], 500), (OOP_SYNTAX, 200)] {
        let tokens = tokenize(FileId(0), valid).tokens;
        let words: Vec<_> = tokens
            .iter()
            .filter(|t| !t.kind.is_blank() && t.kind != TokenKind::End)
            .map(|t| t.span().range())
            .collect();
        let expected = tree_of(valid);
        assert!(expected.is_some() && words.len() > min_words);
        for word in &words {
            let once = &valid[word.clone()];
            for text in [String::new(), format!("{once} {once}")] {
                let mut changed = valid.to_string();
                changed.replace_range(word.clone(), &text);
                // Behind END_STRUCT, END_CASE and the like a `;` may be left out.
                let start = word.start.saturating_sub(40);
                let is_free = once == ";" && valid[start..word.start].contains("END_");
                let is_same = tree_of(&changed) == expected;
                assert!(
                    !is_same || is_free,
                    "{:?}",
                    &changed[start..(word.end + 10).min(changed.len())]
                );
            }
        }
    }
}

/// Text that makes a careless parser look at everything again for each word.
#[test]
fn long_text_of_any_kind_is_read_in_bounded_time() {
    for piece in [
        "x := 5; ",
        "x := ",
        "(",
        ")",
        "[",
        "a ",
        "a.",
        "a,",
        "1 ",
        "1,",
        "- ",
        ";",
        ":",
        "\n",
        "IF a THEN ",
        "END_IF ",
        "ELSE ",
        "CASE a OF 1: ",
        "1: ",
        "METHOD x ",
        "END_METHOD ",
        "PROPERTY x : INT ",
        "END_PROPERTY ",
        "GET ",
        "END_GET ",
        "SET ",
        "END_SET ",
        "INTERFACE I ",
        "END_INTERFACE ",
        "IMPLEMENTS ",
        "h ?= ",
        "a^",
        "VAR x := 5; ",
        "VAR a : INT; ",
        "TYPE A : ",
        "TYPE A : STRUCT ",
        "STRUCT ",
        "UNION ",
        "PROGRAM ",
        "PROGRAM P VAR x := 1; END_VAR ",
        "GOTO x; ",
        "(* ",
        "'",
        "\"",
        "#a ",
        "é ",
        "?",
        "%",
        "{",
        "a : (",
        "ARRAY[1..2] OF ",
        "f(a := ",
        "POINTER TO ",
        "a : POINTER ",
        "1.",
        "16#",
        "T#1h",
        "a**",
        "NOT ",
        "REPEAT ",
        "UNTIL ",
        "EXTENDS ",
        "a AT ",
        "IF b THEN ; END_IF; ",
        "FOR a := 1 TO 2 DO ",
        "{\n",
        "a(b :=\n",
        "a(b, ",
        "a(1): ",
        "1..",
        "a AND ",
        "VAR END_VAR ",
        "VAR END_VAR; ",
        "TYPE END_TYPE; ",
        "/* ",
        "'$",
    ] {
        for front in [
            "",
            "PROGRAM P\n",
            "PROGRAM P VAR ",
            "TYPE ",
            "PROGRAM P\nCASE a OF 1: ",
        ] {
            let text = format!("{front}{}", piece.repeat(200_000 / piece.len()));
            let start = Instant::now();
            check_parser(&text);
            check_all(&text);
            let seconds = start.elapsed().as_secs_f64();
            assert!(seconds < 2.0, "{front:?} {piece:?} took {seconds} s");
        }
    }
}

/// One word of a valid program becomes another word of it. That often leaves a program that can
/// be read, so this reaches the checker.
#[test]
fn programs_with_exchanged_words_are_checked_to_the_end() {
    std::thread::scope(|scope| {
        for valid in VALID {
            scope.spawn(|| exchange_words(valid));
        }
    });
}

fn exchange_words(valid: &str) {
    let tokens = tokenize(FileId(0), valid).tokens;
    let words: Vec<_> = tokens
        .iter()
        .filter(|t| !t.kind.is_blank())
        .map(|t| t.span().range())
        .collect();
    let mut rng = Rng(4);
    let mut without_errors = 0;
    for _ in 0..20_000 {
        let (at, other) = (
            words[rng.below(words.len())].clone(),
            words[rng.below(words.len())].clone(),
        );
        let mut text = valid.to_string();
        text.replace_range(at, &valid[other]);
        check_all(&text);
        without_errors += usize::from(parse(FileId(0), &text).problems.is_empty());
    }
    assert!(
        without_errors > 2_000,
        "only {without_errors} could be read"
    );
}

/// Programs at the limit of a file that make a careless checker look at everything again for each
/// line.
#[test]
fn a_file_at_its_limit_is_checked_in_bounded_time() {
    let lines = |front: &str, line: &dyn Fn(usize) -> String, back: &str| {
        let mut text = front.to_string();
        let mut i = 0;
        while text.len() + back.len() + 2_000 < MAX_FILE_BYTES {
            text += &line(i);
            i += 1;
        }
        text + back
    };
    let end = "END_PROGRAM";
    let cases: Vec<(&str, String)> = vec![
        (
            "undeclared names",
            lines("PROGRAM P\n", &|i| format!("n{i} := m{i};\n"), end),
        ),
        (
            "many variables",
            lines(
                "PROGRAM P VAR\n",
                &|i| format!("v{i} : INT := {};\n", i % 100),
                "END_VAR END_PROGRAM",
            ),
        ),
        (
            "double names",
            lines(
                "PROGRAM P VAR\n",
                &|_| "v : INT;\n".into(),
                "END_VAR END_PROGRAM",
            ),
        ),
        (
            "a long expression",
            lines(
                "PROGRAM P VAR a : INT; END_VAR a := a",
                &|_| " + a".into(),
                ";\nEND_PROGRAM",
            ),
        ),
        (
            "a long constant",
            lines(
                "PROGRAM P VAR a : INT; END_VAR a := 1 / (INT#1",
                &|_| " + INT#0".into(),
                ");\nEND_PROGRAM",
            ),
        ),
        ("many members", {
            let half = lines(
                "TYPE S : STRUCT\n",
                &|i| {
                    if i < 20_000 {
                        format!("m{i} : INT;\n")
                    } else {
                        format!("x{i} : S{i};\n")
                    }
                },
                "",
            );
            let half: String = half.lines().take(20_001).collect::<Vec<_>>().join("\n");
            lines(
                &format!("{half} END_STRUCT END_TYPE PROGRAM P VAR s : S; END_VAR\n"),
                &|i| format!("s.m{} := s.n{i};\n", i % 20_000),
                end,
            )
        }),
        (
            "many labels",
            lines(
                "PROGRAM P VAR a : DINT; END_VAR CASE a OF\n",
                &|i| format!("{i}: ;\n"),
                "END_CASE; END_PROGRAM",
            ),
        ),
        (
            "many functions",
            lines(
                "",
                &|i| format!("FUNCTION F{i} F{}(); END_FUNCTION\n", i + 1),
                "PROGRAM P END_PROGRAM",
            ),
        ),
        ("many arguments", {
            let inputs: String = (0..20_000).map(|i| format!("i{i} : INT; ")).collect();
            let front = format!("FUNCTION_BLOCK B VAR_INPUT {inputs} END_VAR END_FUNCTION_BLOCK PROGRAM P VAR b : B; END_VAR\n");
            lines(
                &front,
                &|i| format!("b(i{} := 1, j{i} := 2);\n", i % 20_000),
                end,
            )
        }),
        ("many values", {
            let values: Vec<_> = (0..20_000).map(|i| format!("e{i}")).collect();
            let front = format!(
                "TYPE M : ({}); END_TYPE PROGRAM P VAR m : M; END_VAR\n",
                values.join(", ")
            );
            lines(
                &front,
                &|i| format!("m := M#e{}; m := f{i};\n", i % 20_000),
                end,
            )
        }),
        (
            "many types",
            lines(
                "TYPE\n",
                &|i| format!("T{i} : ARRAY[0..{i}] OF INT;\n"),
                "END_TYPE PROGRAM P END_PROGRAM",
            ),
        ),
        (
            "a large start value",
            lines(
                "PROGRAM P VAR a : ARRAY[1..1000000] OF INT := [0",
                &|i| format!(", {}", i % 100),
                "]; END_VAR END_PROGRAM",
            ),
        ),
        ("inputs that are left out", {
            let inputs: String = (0..20_000).map(|i| format!("i{i} : INT := 1; ")).collect();
            let front = format!("FUNCTION F VAR_INPUT {inputs} END_VAR END_FUNCTION PROGRAM P\n");
            lines(&front, &|_| "F();\n".into(), end)
        }),
        (
            "a large input that is left out",
            lines(
                "FUNCTION F VAR_INPUT a : ARRAY[1..400000] OF BYTE := [1]; b : ARRAY[1..400000] OF BYTE; END_VAR END_FUNCTION PROGRAM P\n",
                &|_| "F();\n".into(),
                end,
            ),
        ),
        (
            "many strings",
            lines(
                "PROGRAM P VAR s, t : STRING; END_VAR\n",
                &|i| format!("s := CONCAT('a{i}', t, 'b{i}');\n"),
                end,
            ),
        ),
        ("many methods", {
            let methods = lines(
                "FUNCTION_BLOCK B\n",
                &|i| match i % 30 {
                    0 => format!("METHOD M{i} END_METHOD\n"),
                    _ => format!("METHOD M{i} M{}(); END_METHOD\n", i - 1),
                },
                "",
            );
            format!("{methods}END_FUNCTION_BLOCK PROGRAM P VAR b : B; END_VAR b.M9(); END_PROGRAM")
        }),
        (
            "many blocks that extend one",
            lines(
                "FUNCTION F VAR_IN_OUT a : A; END_VAR a.M(); END_FUNCTION FUNCTION_BLOCK A METHOD M END_METHOD METHOD N M(); END_METHOD END_FUNCTION_BLOCK\n",
                &|i| format!("FUNCTION_BLOCK B{i} EXTENDS A METHOD OVERRIDE M N2(); END_METHOD METHOD N2 END_METHOD END_FUNCTION_BLOCK VAR_GLOBAL g{i} : B{i}; END_VAR\n"),
                "PROGRAM P F(g1); END_PROGRAM",
            ),
        ),
        ("many calls through a VAR_IN_OUT", {
            let blocks: String = (0..1_500)
                .map(|i| format!("FUNCTION_BLOCK B{i} EXTENDS A METHOD OVERRIDE M END_METHOD END_FUNCTION_BLOCK VAR_GLOBAL g{i} : B{i}; END_VAR\n"))
                .collect();
            lines(
                &format!("FUNCTION_BLOCK A METHOD M END_METHOD END_FUNCTION_BLOCK {blocks}PROGRAM P F(g1); END_PROGRAM FUNCTION F VAR_IN_OUT a : A; END_VAR\n"),
                &|_| "a.M();\n".into(),
                "END_FUNCTION",
            )
        }),
        ("blocks of many sizes", {
            let all = |part: &dyn Fn(usize) -> String| (1..4_000).map(part).collect::<String>();
            let blocks = all(&|i| {
                format!("FUNCTION_BLOCK B{i} VAR a : ARRAY[1..{}] OF BYTE; END_VAR END_FUNCTION_BLOCK\n", i % 200 + 1)
            });
            let variables = all(&|i| format!("b{i} : ARRAY[0..1] OF B{i};\n"));
            let front = format!("{blocks}PROGRAM P VAR n : INT; {variables} END_VAR\n");
            lines(&front, &|i| format!("b{}[n]();\n", i % 3_999 + 1), end)
        }),
        (
            "deep calls with long arguments",
            lines(
                "FUNCTION F : INT VAR_INPUT a, b : INT; END_VAR END_FUNCTION PROGRAM P VAR n : INT; END_VAR\n",
                &|_| format!("n := {}n{};\n", "F(n + n + n + n + n, ".repeat(60), ")".repeat(60)),
                end,
            ),
        ),
        ("calls with many local variables", {
            let locals: String = (0..40_000).map(|i| format!("v{i} : INT; ")).collect();
            let front = format!("FUNCTION F VAR_INPUT a : INT; END_VAR VAR {locals} END_VAR END_FUNCTION PROGRAM P\n");
            lines(&front, &|i| format!("F();F(a:={i});\n"), end)
        }),
        ("calls without their VAR_IN_OUT", {
            let names: String = (0..20_000).map(|i| format!("v{i} : INT; ")).collect();
            let front = format!("FUNCTION F VAR_IN_OUT {names} END_VAR END_FUNCTION PROGRAM P\n");
            lines(&front, &|_| "F();\n".into(), end)
        }),
        ("calls of an instance without names", {
            let names: String = (0..20_000).map(|i| format!("v{i} : INT; ")).collect();
            let front = format!("FUNCTION_BLOCK F VAR_INPUT {names} END_VAR END_FUNCTION_BLOCK PROGRAM P VAR f : F; END_VAR\n");
            lines(&front, &|_| "f(1);\n".into(), end)
        }),
        ("many constant arrays", {
            let all = |part: &dyn Fn(usize) -> String| (0..9_000).map(part).collect::<String>();
            let constants = all(&|i| format!("c{i} : ARRAY[1..15000000] OF BYTE := [{}, {}];\n", i % 250, i / 250));
            let uses = all(&|i| format!("b := c{i}[n];\n"));
            format!("VAR_GLOBAL CONSTANT\n{constants}END_VAR PROGRAM P VAR b : BYTE; n : INT; END_VAR\n{uses}{end}")
        }),
        ("many functions with a call", {
            let all = |part: &dyn Fn(usize) -> String| (0..11_000).map(part).collect::<String>();
            let functions = all(&|i| format!("FUNCTION F{i} VAR_INPUT a : INT; END_VAR END_FUNCTION\n"));
            let calls = all(&|i| format!("F{i}(a := {i});\n"));
            format!("{functions}PROGRAM P\n{calls}{end}")
        }),
        (
            "one declaration with many names",
            lines("PROGRAM P VAR v", &|i| format!(", v{i}"), " : INT := 5; END_VAR END_PROGRAM"),
        ),
        (
            "a long row of constants",
            lines(
                "VAR_GLOBAL CONSTANT\n",
                &|i| format!("c{i} : INT := c{};\n", i + 1),
                "END_VAR PROGRAM P END_PROGRAM",
            ),
        ),
        (
            "a long row of constants and types",
            lines(
                "",
                &|i| format!("TYPE T{i} : ARRAY[1..c{i}] OF INT; END_TYPE VAR_GLOBAL CONSTANT c{i} : INT := 1; d{i} : T{i} := [d{}]; END_VAR\n", i + 1),
                "PROGRAM P END_PROGRAM",
            ),
        ),
        ("double labels of an enumeration", {
            let values: Vec<_> = (0..30_000).map(|i| format!("e{i}")).collect();
            let front = format!(
                "TYPE M : ({}); END_TYPE PROGRAM P VAR m : M; END_VAR CASE m OF\n",
                values.join(", ")
            );
            lines(&front, &|_| "M#e29999: ;\n".into(), "END_CASE; END_PROGRAM")
        }),
        ("variables of other files", {
            let globals: String = (0..25_000).map(|i| format!("g{i} : INT;\n")).collect();
            lines(
                &format!("VAR_GLOBAL\n{globals}END_VAR PROGRAM P VAR_EXTERNAL\n"),
                &|i| format!("g{i} : INT;\n"),
                "END_VAR END_PROGRAM",
            )
        }),
        (
            "a normal program",
            lines(
                "PROGRAM P VAR a, b : INT; t : TON; r : ARRAY[1..9] OF REAL; END_VAR\n",
                &|i| {
                    format!("IF a > {} THEN r[{}] := r[a] * 2.0 + b; END_IF; t(IN := a = b, PT := T#5s);\n", i % 100, i % 9 + 1)
                },
                end,
            ),
        ),
    ];
    for (name, text) in cases {
        assert!(
            text.len() <= MAX_FILE_BYTES && text.len() > MAX_FILE_BYTES / 2,
            "{name}: {}",
            text.len()
        );
        let start = Instant::now();
        let file = SourceFile {
            path: "src/a.st".to_string(),
            text: text.into_bytes(),
        };
        let files = [file];
        let diagnostics = analyze(&files).diagnostics;
        let is_right = diagnostics.iter().all(|d| d.severity() != Severity::Error);
        let result = if is_right {
            compiles(&files)
        } else {
            Some("not checked")
        };
        let seconds = start.elapsed().as_secs_f64();
        let count = diagnostics.len();
        println!(
            "{name}: {seconds:.3} s, {count} problems, {}",
            result.unwrap_or("compiled")
        );
        assert!(seconds < 5.0, "{name} took {seconds} s");
    }
}
