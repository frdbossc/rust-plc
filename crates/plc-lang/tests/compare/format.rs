//! `plcctl fmt` must never change a program or lose a comment, wherever the comments stand.

use plc_lang::format;
use plc_lang::lexer::TokenKind;

use super::*;

/// The comments, without the blanks around their lines.
fn comments(text: &str) -> Vec<String> {
    let tokens = tokenize(FileId(0), text).tokens;
    let comments = tokens.iter().filter(|t| t.kind == TokenKind::Comment);
    let clean = |text: &str| {
        let lines = text.lines().map(str::trim);
        lines.collect::<Vec<_>>().join("\n")
    };
    comments.map(|t| clean(&text[t.span().range()])).collect()
}

/// Why the formatted text is wrong. `None` also for a text that is refused.
fn mistake(text: &str) -> Option<String> {
    let once = format("src/a.st", text).ok()?;
    let limits = Limits::default();
    let made = |text: &str| {
        let output = compile(&[file(text)], &limits);
        let codes: Vec<_> = output.diagnostics.iter().map(|d| d.code).collect();
        let program = output.artifact.map(|a| {
            let program = (a.program.code.clone(), a.program.image.clone());
            (program, a.symbols, a.alarms)
        });
        (program, codes)
    };
    if made(text) != made(&once) {
        return Some(format!("another program:\n{once}"));
    }
    if comments(text) != comments(&once) {
        return Some(format!("other comments:\n{once}"));
    }
    match format("src/a.st", &once) {
        Ok(twice) if twice == once => None,
        Ok(twice) => Some(format!("twice is not once:\n{once}\n--- twice\n{twice}")),
        Err(e) => Some(format!("its own result is refused: {e:?}\n{once}")),
    }
}

/// Puts comments of every kind in front of random words, blanks and signs.
fn with_comments(text: &str, rng: &mut Rng, count: usize) -> String {
    let tokens = tokenize(FileId(0), text).tokens;
    let mut places: Vec<usize> = (0..count)
        .map(|_| tokens[rng.below(tokens.len())].span().range().start)
        .collect();
    places.sort_unstable();
    let mut result = text.to_string();
    for (n, at) in places.into_iter().enumerate().rev() {
        let comment = match rng.below(4) {
            0 => format!(" // c{n}\n"),
            1 => format!("(* c{n}\n     two *)"),
            2 => format!("\n(* c{n} *)\n"),
            _ => format!(" (* c{n} *) "),
        };
        result.insert_str(at, &comment);
    }
    result
}

#[test]
fn comments_between_random_words_survive_the_formatter() {
    let mut rng = Rng(11);
    let mut seen = 0;
    let mut wrong: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut look = |text: String| {
        seen += usize::from(format("src/a.st", &text).is_ok());
        if let Some(why) = mistake(&text) {
            let kind = why.lines().next().unwrap_or_default().to_string();
            let shown = format!("{text}\n--- {why}");
            let (count, shortest) = wrong.entry(kind).or_insert((0, shown.clone()));
            *count += 1;
            if shown.len() < shortest.len() {
                *shortest = shown;
            }
        }
    };
    let small = [
        "PROGRAM Main\nVAR\n    w : WORD;\n    b : BOOL;\nEND_VAR\n    w.3 := w.%X4;\n    b := NOT w.15 AND %IX0.0;\nEND_PROGRAM\n",
        "TYPE\n    Mode : (Off, On := 5) := On;\n    P : STRUCT\n        x : ARRAY[1..3] OF INT := [1, 2(3)];\n    END_STRUCT;\nEND_TYPE\nPROGRAM Main\nVAR\n    p : P;\n    t : TON := (PT := T#1s);\n    m : Mode;\nEND_VAR\n    t(IN := TRUE, PT := T#2s);\n    CASE m OF\n        Mode#Off: ;\n        Mode#On: p.x[1] := -2 * (3 + p.x[2]);\n    ELSE\n        RETURN;\n    END_CASE;\nEND_PROGRAM\n",
        "FUNCTION F : INT\nVAR_INPUT\n    a, b : INT;\nEND_VAR\n    F := MAX(a, b);\nEND_FUNCTION\n\nPROGRAM Main\nVAR\n    i : INT;\n    q AT %QW64 : INT;\nEND_VAR\n    FOR i := 1 TO 10 BY 2 DO\n        IF i > 3 THEN\n            q := F(a := i, b := 2);\n        ELSIF i = 1 THEN\n            CONTINUE;\n        END_IF;\n    END_FOR;\n    REPEAT\n        i := i - 1;\n    UNTIL i < 0\n    END_REPEAT;\nEND_PROGRAM\n",
        "INTERFACE Dev EXTENDS Base\n    METHOD Start : BOOL\n    VAR_INPUT\n        Speed : REAL := 1.0;\n    END_VAR\n    END_METHOD\n    PROPERTY Ready : BOOL\n        GET\n        END_GET\n    END_PROPERTY\nEND_INTERFACE\n\nFUNCTION_BLOCK ABSTRACT Motor EXTENDS Root IMPLEMENTS Dev, Base\nVAR\n    Raw : REAL;\nEND_VAR\nMETHOD PUBLIC OVERRIDE Start : BOOL\n    THIS^.Raw := 1.0;\n    Start := SUPER.Start();\nEND_METHOD\nPROPERTY Speed : REAL\nGET PRIVATE\n    Speed := Raw;\nEND_GET\nSET\n    Raw := Speed;\nEND_SET\nEND_PROPERTY\n    SUPER^();\n    Raw ?= NULL;\nEND_FUNCTION_BLOCK\n",
    ];
    for _ in 0..number("TEXTS").unwrap_or(1_500) {
        for text in small {
            let count = 1 + rng.below(4);
            look(with_comments(text, &mut rng, count));
        }
    }
    for _ in 0..200 {
        for text in VALID {
            let count = 1 + rng.below(8);
            look(with_comments(text, &mut rng, count));
        }
    }
    for seed in 1..=400 {
        look(with_comments(&program(&mut Rng(seed)).text, &mut rng, 2));
    }
    assert!(seen > 4_000, "only {seen} texts can be formatted");
    let shown: Vec<_> = wrong
        .values()
        .map(|(n, text)| format!("{n} times:\n{text}"))
        .collect();
    assert!(shown.is_empty(), "{}", shown.join("\n=========\n"));
}
