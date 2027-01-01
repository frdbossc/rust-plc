//! Chapter 17 across a whole project: what calls what, tasks, the order of files and parts, what
//! people bring from other PLCs, and words that are left out.

use std::collections::BTreeSet;

use plc_lang::tree::{Checked, PouId, PouRole, StatementKind, Target};
use plc_lang::{analyze, analyze_tasks, Severity, SourceFile, TaskSpec};

use crate::support::*;

fn checked(text: &str) -> Checked {
    let analysis = analyze(&[source("src/a.st", text)]);
    let found = short(&analysis.diagnostics);
    assert!(
        found.iter().all(|(code, _)| code.starts_with('W')),
        "{found:?}\n{text}"
    );
    analysis.checked
}

/// `Motor.Start` for a method, `Motor.Speed.GET` for a part of a property.
fn name(checked: &Checked, pou: PouId) -> String {
    let info = &checked.pous[pou.0 as usize];
    let owner = |owner: PouId| &checked.pous[owner.0 as usize].name;
    match info.role {
        PouRole::TopLevel => info.name.clone(),
        PouRole::Method { owner: o, .. } => format!("{}.{}", owner(o), info.name),
        PouRole::PropertyGet { owner: o, .. } => format!("{}.{}.GET", owner(o), info.name),
        PouRole::PropertySet { owner: o, .. } => format!("{}.{}.SET", owner(o), info.name),
    }
}

/// What a PROGRAM reaches, in the order of the alphabet.
fn reached(checked: &Checked, program: &str) -> Vec<String> {
    let at = checked.pous.iter().position(|pou| pou.name == program);
    let all = checked.reached[at.unwrap()].iter();
    let all: BTreeSet<String> = all.map(|pou| name(checked, *pou)).collect();
    all.into_iter().collect()
}

fn in_tasks(text: &str) -> Vec<(&'static str, u32)> {
    let task = |name: &str, every_scans, program: &str| TaskSpec {
        name: name.to_string(),
        every_scans,
        programs: vec![program.to_string()],
    };
    let tasks = [task("fast", 1, "P"), task("slow", 10, "Q")];
    short(&analyze_tasks(&[source("src/a.st", text)], &tasks).diagnostics)
}

const DEVICES: &str = "FUNCTION_BLOCK Base
METHOD Run Work(); END_METHOD
METHOD Work END_METHOD
END_FUNCTION_BLOCK
FUNCTION_BLOCK One EXTENDS Base
METHOD OVERRIDE Work %QX0.0 := TRUE; END_METHOD
END_FUNCTION_BLOCK
FUNCTION_BLOCK Two EXTENDS Base
METHOD OVERRIDE Work %QX0.1 := TRUE; END_METHOD
END_FUNCTION_BLOCK
";

/// `Run` of the base block calls `Work` of the instance, and not that of every block.
// R-16.3.4
#[test]
fn a_program_reaches_only_the_versions_of_its_own_blocks() {
    let text = format!(
        "{DEVICES}PROGRAM P VAR one : One; END_VAR one.Run(); END_PROGRAM
        PROGRAM Q VAR two : Two; END_VAR two.Run(); END_PROGRAM"
    );
    let analysis = analyze_tasks(&[source("src/a.st", &text)], &[]);
    assert_eq!(
        reached(&analysis.checked, "P"),
        ["Base.Run", "One.Work", "P"]
    );
    assert_eq!(
        reached(&analysis.checked, "Q"),
        ["Base.Run", "Q", "Two.Work"]
    );
    assert_eq!(in_tasks(&text), []);

    // The same output in both: with its own version, through SUPER, and in a property.
    let same = text.replace("%QX0.1", "%QX0.0");
    assert_eq!(in_tasks(&same), [("E0314", 9)]);
    let text = "FUNCTION_BLOCK A METHOD W %QX0.0 := TRUE; END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE W SUPER.W(); END_METHOD END_FUNCTION_BLOCK
        PROGRAM P VAR a : A; END_VAR a.W(); END_PROGRAM PROGRAM Q VAR b : B; END_VAR b.W(); END_PROGRAM";
    assert_eq!(in_tasks(text), [("E0314", 1)]);
    let text = "FUNCTION_BLOCK A PROPERTY On : BOOL SET %QX0.0 := On; END_SET END_PROPERTY END_FUNCTION_BLOCK
        PROGRAM P VAR a : A; END_VAR a.On := TRUE; END_PROGRAM PROGRAM Q VAR b : A; END_VAR b.On := FALSE; END_PROGRAM";
    assert_eq!(in_tasks(text), [("E0314", 1)]);

    // Through a VAR_IN_OUT every block that fits and has an instance counts.
    let text = format!(
        "{DEVICES}FUNCTION Any VAR_IN_OUT d : Base; END_VAR d.Run(); END_FUNCTION
        PROGRAM P VAR one : One; END_VAR Any(one); END_PROGRAM PROGRAM Q END_PROGRAM"
    );
    let all = ["Any", "Base.Run", "One.Work", "P"];
    assert_eq!(
        reached(&analyze(&[source("src/a.st", &text)]).checked, "P"),
        all
    );
    let text = text.replace("one : One;", "one : One; two : Two;");
    let all = ["Any", "Base.Run", "One.Work", "P", "Two.Work"];
    assert_eq!(
        reached(&analyze(&[source("src/a.st", &text)]).checked, "P"),
        all
    );
}

/// A PRIVATE method is in every block that extends its own, though nobody there can name it.
// R-17.1.6
#[test]
fn a_private_method_runs_in_a_block_that_extends_its_own() {
    let text = "FUNCTION_BLOCK A METHOD PRIVATE Secret %QX0.0 := TRUE; END_METHOD METHOD Run Secret(); END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A END_FUNCTION_BLOCK
        PROGRAM P VAR b : B; END_VAR b.Run(); END_PROGRAM";
    assert_eq!(reached(&checked(text), "P"), ["A.Run", "A.Secret", "P"]);
}

// R-16.3.4, R-16.3.3
#[test]
fn one_instance_in_two_tasks() {
    let block = "FUNCTION_BLOCK B VAR n : INT; END_VAR
        METHOD Inc n := n + 1; END_METHOD PROPERTY N2 : INT GET N2 := n; END_GET END_PROPERTY END_FUNCTION_BLOCK VAR_GLOBAL one : B; END_VAR ";
    let with = |p: &str, q: &str| {
        in_tasks(&format!(
            "{block}\nPROGRAM P {p} END_PROGRAM\nPROGRAM Q VAR x : INT; END_VAR {q} END_PROGRAM"
        ))
    };
    assert_eq!(with("one.Inc();", "x := one.N2;"), [("E0314", 4)]);
    assert_eq!(with("one.Inc();", "x := 1;"), []);
    // A method writes its VAR_IN_OUT, or only reads it.
    let text = |body: &str| {
        format!("FUNCTION_BLOCK C METHOD M VAR_IN_OUT v : INT; END_VAR VAR x : INT; END_VAR {body} END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK D EXTENDS C METHOD OVERRIDE M VAR_IN_OUT v : INT; END_VAR END_METHOD METHOD Go M(g); END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK E EXTENDS D METHOD OVERRIDE M VAR_IN_OUT v : INT; END_VAR VAR x : INT; END_VAR {body} END_METHOD END_FUNCTION_BLOCK
        VAR_GLOBAL g : INT; END_VAR
        PROGRAM P VAR e : E; END_VAR e.Go(); END_PROGRAM
        PROGRAM Q g := 2; END_PROGRAM")
    };
    let codes = |body| {
        in_tasks(&text(body))
            .into_iter()
            .map(|(code, _)| code)
            .collect::<Vec<_>>()
    };
    assert_eq!(codes("v := 1;"), ["W0106"]);
    assert_eq!(codes("x := v;"), [""; 0]);
}

/// Only the last of the versions writes, and it stands behind the method that calls it.
// R-16.3.3
#[test]
fn every_version_counts_for_what_a_call_writes() {
    let text = "VAR_GLOBAL g : INT; END_VAR
        FUNCTION_BLOCK C METHOD M VAR_IN_OUT v : INT; END_VAR END_METHOD METHOD Go VAR_IN_OUT w : INT; END_VAR M(w); END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK D EXTENDS C METHOD OVERRIDE M VAR_IN_OUT v : INT; END_VAR v := 1; END_METHOD END_FUNCTION_BLOCK
        PROGRAM P VAR d : D; END_VAR d.Go(g); END_PROGRAM
        PROGRAM Q g := 2; END_PROGRAM";
    let codes = |text: &str| {
        in_tasks(text)
            .iter()
            .map(|(code, _)| *code)
            .collect::<Vec<_>>()
    };
    assert_eq!(codes(text), ["W0106"]);
    assert_eq!(codes(&text.replace("v := 1;", "")), [""; 0]);
}

/// A VAR_IN_OUT is the same one in each version, wherever it stands among the variables, and in
/// the body that SUPER() runs.
// R-16.3.3
#[test]
fn a_var_in_out_is_found_by_its_name() {
    let codes = |blocks: &str, call: &str| {
        let text = format!(
            "VAR_GLOBAL g : INT; END_VAR {blocks} PROGRAM P {call} END_PROGRAM PROGRAM Q g := 2; END_PROGRAM"
        );
        in_tasks(&text)
            .iter()
            .map(|(code, _)| *code)
            .collect::<Vec<_>>()
    };
    // The VAR in front shifts the positions of the second version.
    let blocks = |body: &str| {
        format!(
            "FUNCTION_BLOCK C METHOD M VAR_IN_OUT v : INT; END_VAR END_METHOD METHOD Go VAR_IN_OUT w : INT; END_VAR M(w); END_METHOD END_FUNCTION_BLOCK
            FUNCTION_BLOCK D EXTENDS C METHOD OVERRIDE M VAR x, y : INT; END_VAR VAR_IN_OUT v : INT; END_VAR {body} END_METHOD END_FUNCTION_BLOCK"
        )
    };
    let call = "VAR d : D; END_VAR d.Go(g);";
    assert_eq!(codes(&blocks("v := 1;"), call), ["W0106"]);
    assert_eq!(codes(&blocks("x := v;"), call), [""; 0]);
    let blocks = |body: &str| {
        format!(
            "FUNCTION F VAR_IN_OUT b : B; i : INT; END_VAR b(v := i); END_FUNCTION
            FUNCTION_BLOCK A VAR_TEMP t : INT; END_VAR VAR_IN_OUT v : INT; END_VAR {body} END_FUNCTION_BLOCK
            FUNCTION_BLOCK B EXTENDS A SUPER(); END_FUNCTION_BLOCK"
        )
    };
    let call = "VAR b : B; END_VAR F(b, g);";
    assert_eq!(codes(&blocks("v := 1;"), call), ["W0106"]);
    assert_eq!(codes(&blocks("t := v;"), call), [""; 0]);
}

/// A call is direct when only one version can run: through SUPER, and through a VAR_IN_OUT of
/// which the method has one version. What is called stands first, in any order of the source.
// R-17.4.2
#[test]
fn a_known_version_is_called_directly() {
    let text = "FUNCTION Use VAR_IN_OUT a : A; END_VAR a.M(); a.N(); END_FUNCTION
        FUNCTION_BLOCK B EXTENDS A VAR x : INT; END_VAR METHOD OVERRIDE N SUPER.N(); END_METHOD
        PROPERTY OVERRIDE Q : INT SET SUPER.Q := Q; END_SET END_PROPERTY END_FUNCTION_BLOCK
        FUNCTION_BLOCK A METHOD M END_METHOD METHOD N END_METHOD PROPERTY Q : INT SET END_SET END_PROPERTY END_FUNCTION_BLOCK
        PROGRAM P VAR b : B; END_VAR Use(b); END_PROGRAM";
    let result = checked(text);
    check_order(&result);
    let versions = |caller: &str| -> Vec<Option<String>> {
        let at = (0..result.pous.len()).find(|i| name(&result, PouId(*i as u32)) == caller);
        let calls = result.pous[at.unwrap()]
            .body
            .iter()
            .filter_map(|s| match &s.kind {
                StatementKind::Call(call) => Some(&call.target),
                _ => None,
            });
        calls
            .map(|target| match target {
                Target::Method { version, .. } => version.map(|pou| name(&result, pou)),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(versions("Use"), [Some("A.M".to_string()), None]);
    assert_eq!(versions("B.N"), [Some("A.N".to_string())]);
    assert_eq!(versions("B.Q.SET"), [Some("A.Q.SET".to_string())]);
}

/// The numbers behind each `mark` in the printed body of a POU, so also those of calls in
/// nested statements, in expressions and in indexes.
fn numbers(body: &str, mark: &str) -> Vec<usize> {
    let behind = body.split(mark).skip(1);
    behind
        .map(|rest| rest[..rest.find(')').unwrap()].parse().unwrap())
        .collect()
}

/// Each call with a known version goes to a POU that stands before the caller. Only one that can
/// come back goes through the table. Gives the number of calls with a known version.
fn check_order(checked: &Checked) -> usize {
    assert_eq!(checked.order.len(), checked.pous.len());
    let count = checked.pous.len();
    let mut position = vec![0; count];
    for (at, pou) in checked.order.iter().enumerate() {
        position[pou.0 as usize] = at;
    }
    let bodies = checked.pous.iter().map(|pou| format!("{:?}", pou.body));
    let bodies: Vec<String> = bodies.collect();
    let known: Vec<Vec<usize>> = bodies
        .iter()
        .map(|body| {
            let marks = [
                "Function(PouId(",
                "Block(PouId(",
                "SuperBody(PouId(",
                "version: Some(PouId(",
            ];
            marks.iter().flat_map(|mark| numbers(body, mark)).collect()
        })
        .collect();
    // Everything that a call can run, with all versions of a family.
    let can_run = |pou: usize| {
        let families = numbers(&bodies[pou], "family: FamilyId(").into_iter();
        let versions = families.flat_map(|family| &checked.families[family].versions);
        let versions = versions.map(|(_, callee)| callee.0 as usize);
        known[pou]
            .iter()
            .copied()
            .chain(versions)
            .collect::<Vec<_>>()
    };
    let mut is_reached = vec![false; count];
    for pou in checked.reached.iter().flatten() {
        is_reached[pou.0 as usize] = true;
    }
    for caller in (0..count).filter(|pou| is_reached[*pou]) {
        for &callee in &known[caller] {
            if position[callee] < position[caller] {
                continue;
            }
            let (mut seen, mut open) = (vec![false; count], vec![callee]);
            while let Some(pou) = open.pop() {
                if !std::mem::replace(&mut seen[pou], true) {
                    open.extend(can_run(pou));
                }
            }
            let is_listed = checked
                .comes_back
                .iter()
                .any(|(pou, _)| pou.0 as usize == caller);
            assert!(
                seen[caller] && is_listed,
                "{} calls {}, which stands behind it",
                name(checked, PouId(caller as u32)),
                name(checked, PouId(callee as u32))
            );
        }
    }
    known.iter().map(Vec::len).sum()
}

/// `M1`, `M2` and `M3` call each other in a ring only when one block had all versions.
// R-17.6.1
#[test]
fn versions_of_different_blocks_are_no_ring() {
    let text = "FUNCTION_BLOCK A METHOD M1 M2(); END_METHOD METHOD M2 END_METHOD METHOD M3 END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE M2 M3(); END_METHOD END_FUNCTION_BLOCK
        FUNCTION_BLOCK C EXTENDS A METHOD OVERRIDE M3 M1(); END_METHOD END_FUNCTION_BLOCK
        PROGRAM P VAR b : B; c : C; END_VAR b.M1(); c.M3(); END_PROGRAM";
    let result = checked(text);
    assert!(!result.has_dynamic_recursion && result.comes_back.is_empty());
    check_order(&result);
    // A block with both is one.
    let ring = text.replace("C EXTENDS A", "C EXTENDS B");
    let found = errors(&ring);
    assert!(
        !found.is_empty() && found.iter().all(|(code, _)| *code == "E0312"),
        "{found:?}"
    );
}

// R-17.6.1
#[test]
fn a_call_that_can_come_back_is_known() {
    let text = "FUNCTION_BLOCK Node VAR n : INT; END_VAR
METHOD Visit VAR_IN_OUT next : Node; END_VAR
    n := n + 1;
    IF n < 3 THEN next.Visit(next := next); END_IF;
END_METHOD
END_FUNCTION_BLOCK
PROGRAM P VAR a, b : Node; END_VAR a.Visit(b); END_PROGRAM";
    let result = checked(text);
    assert!(result.has_dynamic_recursion);
    assert_eq!(result.comes_back.len(), 1);
    check_order(&result);
    // Nothing fits that has an instance, so nothing can come back.
    let result = checked(&text.replace("a, b : Node;", "").replace("a.Visit(b);", ""));
    assert!(!result.has_dynamic_recursion);
    check_order(&result);
}

/// A row that is too deep is an error also next to a call that can come back.
// R-12.1.4
#[test]
fn a_deep_row_next_to_a_call_that_comes_back() {
    let row = |count: usize| {
        let mut text = "FUNCTION_BLOCK N METHOD V VAR_IN_OUT o : N; END_VAR o.V(o); END_METHOD END_FUNCTION_BLOCK
            FUNCTION_BLOCK B METHOD M1 END_METHOD\n".to_string();
        for i in 2..=count {
            text += &format!("METHOD M{i} M{}(); END_METHOD\n", i - 1);
        }
        text + &format!("END_FUNCTION_BLOCK PROGRAM P VAR a, b : N; c : B; END_VAR a.V(b); c.M{count}(); END_PROGRAM")
    };
    assert_eq!(errors(&row(31)), []);
    let found = errors(&row(32));
    assert_eq!(
        found.iter().map(|(code, _)| *code).collect::<Vec<_>>(),
        ["E0604"]
    );
}

/// What people write who come from TwinCAT or TIA: the error, and a word of the help or message.
// R-17.1.1, R-17.1.5
#[test]
fn habits_from_other_plcs() {
    let block = "FUNCTION_BLOCK Motor VAR_OUTPUT Running : BOOL; END_VAR VAR Raw : REAL; END_VAR
METHOD Start : BOOL VAR_INPUT Speed : REAL; END_VAR Start := TRUE; END_METHOD
PROPERTY Speed : REAL GET Speed := Raw; END_GET END_PROPERTY
END_FUNCTION_BLOCK\n";
    let in_main = |statement: &str| {
        format!("{block}PROGRAM P VAR m : Motor; ms : ARRAY[1..2] OF Motor; x : REAL; ok : BOOL; END_VAR\n{statement}\nEND_PROGRAM")
    };
    let in_block = |part: &str| {
        format!("{block}FUNCTION_BLOCK Belt EXTENDS Motor\n{part}\nEND_FUNCTION_BLOCK PROGRAM P END_PROGRAM")
    };
    let cases = [
        // OVERRIDE is free in TwinCAT.
        (in_block("METHOD Start : BOOL VAR_INPUT Speed : REAL; END_VAR END_METHOD"), "E0315", 6, "OVERRIDE"),
        (in_block("METHOD FB_init : BOOL VAR_INPUT bInitRetains, bInCopyCode : BOOL; END_VAR END_METHOD"), "E0204", 6, "start values"),
        (in_block("METHOD FB_EXIT END_METHOD"), "E0204", 6, "start values"),
        (in_block("METHOD M VAR_INST t : INT; END_VAR END_METHOD"), "E0204", 6, "VAR of its block"),
        (in_block("METHOD M VAR t : TON; END_VAR t(); END_METHOD"), "E0305", 6, "keeps nothing"),
        (in_main("m.Start;"), "E0201", 6, "write m.Start();"),
        (in_main("ok := m.Start;"), "E0401", 6, "brackets"),
        (in_main("x := m.Speed();"), "E0501", 6, "PROPERTY"),
        (in_main("m.Speed := 5.0;"), "E0402", 6, "no SET"),
        (in_main("m.Raw := 5.0;"), "E0412", 6, "VAR"),
        (in_main("ms.Start(1.0);"), "E0412", 6, ""),
        (in_main("Motor.Start(1.0);"), "E0401", 6, "declare an instance"),
        (in_main("m.Stop();"), "E0412", 6, "Start"),
        (in_main("x := THIS^.x;"), "E0301", 6, "FUNCTION_BLOCK"),
        (in_main("m^.Start(1.0);"), "E0204", 6, "pointers"),
    ];
    for (text, code, line, part) in cases {
        let found = check(&text);
        let found: Vec<_> = found
            .iter()
            .filter(|d| d.severity() == Severity::Error)
            .collect();
        assert_eq!(found.len(), 1, "{text}\n{found:#?}");
        assert_eq!(
            (found[0].code, found[0].line),
            (code, line),
            "{text}\n{found:#?}"
        );
        let all = format!(
            "{} {}",
            found[0].message,
            found[0].help.as_deref().unwrap_or_default()
        );
        assert!(all.contains(part), "{text}\n{all}");
    }
    // A property with the name of a global variable would take its place without a word.
    let text = format!("VAR_GLOBAL Speed : REAL; END_VAR\n{block}PROGRAM P VAR m : Motor; END_VAR m.Start(1.0); END_PROGRAM");
    let warnings: Vec<_> = check(&text).iter().map(|d| (d.code, d.line)).collect();
    assert_eq!(warnings, [("W0105", 3), ("W0101", 4)]);
}

/// `THIS()` runs the body of the instance that there is.
// R-17.4.1, R-17.4.3, R-17.5.2
#[test]
fn the_own_body_through_this() {
    let text = "FUNCTION_BLOCK A VAR_INPUT i : INT; END_VAR METHOD Go THIS(i := 1); THIS^(i := 2); END_METHOD ; END_FUNCTION_BLOCK
FUNCTION_BLOCK B EXTENDS A SUPER(); END_FUNCTION_BLOCK
PROGRAM P VAR b : B; END_VAR b.Go(); END_PROGRAM";
    assert_eq!(reached(&checked(text), "P"), ["A", "A.Go", "B", "P"]);
    assert_eq!(
        errors(&text.replace("B EXTENDS A", "B EXTENDS A VAR_IN_OUT v : INT; END_VAR")),
        [("E0501", 1), ("E0501", 1)]
    );
    assert_eq!(
        errors("FUNCTION_BLOCK A\nTHIS();\nEND_FUNCTION_BLOCK PROGRAM P END_PROGRAM"),
        [("E0312", 2)]
    );
}

/// A program with everything of the chapter.
/// Blank lines stand between its parts.
const ALL: &str = include_str!("../programs/objects.st");

/// Everything that counts of a checked program, without places in the text.
fn summary(checked: &Checked) -> Vec<String> {
    let without_places = |text: String| {
        let mut out = String::new();
        let mut rest = &text[..];
        while let Some(at) = rest.find("Span { start: ") {
            out += &rest[..at];
            rest = &rest[at..];
            rest = &rest[rest.find('}').unwrap() + 1..];
        }
        out + rest
    };
    let mut all: Vec<String> = Vec::new();
    for (i, pou) in checked.pous.iter().enumerate() {
        let variables: Vec<_> = pou
            .variables
            .iter()
            .map(|v| (&v.name, v.class, checked.types.name(v.ty)))
            .collect();
        let base = pou.extends.map(|base| name(checked, base));
        all.push(format!(
            "{} {variables:?} {base:?} {} {} {}",
            name(checked, PouId(i as u32)),
            pou.is_abstract,
            pou.is_final,
            pou.body.len()
        ));
    }
    for family in &checked.families {
        let versions = family
            .versions
            .iter()
            .map(|(block, pou)| format!("{}:{}", name(checked, *block), name(checked, *pou)));
        let versions: BTreeSet<String> = versions.collect();
        all.push(format!(
            "{}.{} {versions:?}",
            name(checked, family.root),
            family.name
        ));
    }
    all.push(format!("{:?}", reached(checked, "Main")));
    all.iter_mut()
        .for_each(|line| *line = without_places(std::mem::take(line)));
    all.sort();
    all
}

// R-2.1.2, R-17.3.1
#[test]
fn files_and_parts_in_any_order() {
    let expected = {
        let result = checked(ALL);
        let calls = check_order(&result);
        assert_eq!(calls, 15);
        summary(&result)
    };
    assert!(
        expected
            .iter()
            .any(|line| line.contains("Pump:Pump.IsOn") && line.contains("Valve:Valve.IsOn")),
        "{expected:#?}"
    );
    let all: Vec<&str> = ALL.split("\n\n").collect();
    let wrong = ALL
        .replace("METHOD FINAL Clear", "METHOD FINAL OVERRIDE Clear")
        .replace("EXTENDS Valve", "EXTENDS Valve2");
    let wrong: Vec<&str> = wrong.split("\n\n").collect();
    let codes = |files: &[SourceFile]| {
        let mut codes: Vec<_> = analyze(files).diagnostics.iter().map(|d| d.code).collect();
        codes.sort_unstable();
        codes
    };
    let expected_codes = codes(&[source("src/a.st", &wrong.join("\n"))]);
    assert!(
        expected_codes.contains(&"E0315") && expected_codes.contains(&"E0305"),
        "{expected_codes:?}"
    );
    let mut seed = 7u64;
    let mut below = |n: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % n
    };
    for round in 0..150 {
        let parts = if round % 3 == 0 { &wrong[..] } else { &all[..] };
        let mut order: Vec<usize> = (0..parts.len()).collect();
        for i in (1..order.len()).rev() {
            order.swap(i, below(i + 1));
        }
        let mut files = vec![String::new(); 1 + below(3)];
        for part in order {
            let file = below(files.len());
            files[file] += parts[part];
            files[file] += "\n";
        }
        let files: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(i, text)| source(&format!("src/{i}.st"), text))
            .collect();
        if round % 3 == 0 {
            assert_eq!(codes(&files), expected_codes);
        } else {
            let analysis = analyze(&files);
            assert_eq!(short(&analysis.diagnostics), [], "{files:?}");
            check_order(&analysis.checked);
            assert_eq!(summary(&analysis.checked), expected);
        }
    }
}

/// Each word left out or doubled: an error, or the program isn't the same any more. Only the
/// words that forbid something can go without a trace in the program.
// R-17.1.10
#[test]
fn every_word_of_a_block_counts() {
    let valid = ALL;
    let tree = |text: &str| {
        let analysis = analyze(&[source("src/a.st", text)]);
        let is_right = analysis
            .diagnostics
            .iter()
            .all(|d| d.severity() == Severity::Warning);
        is_right.then(|| {
            let bodies: Vec<_> = analysis
                .checked
                .pous
                .iter()
                .map(|pou| format!("{:?}", pou.body))
                .collect();
            let mut text = format!("{:?} {bodies:?}", summary(&analysis.checked));
            while let Some(at) = text.find("Span { start: ") {
                let end = at + text[at..].find('}').unwrap() + 1;
                text.replace_range(at..end, "");
            }
            let starts: Vec<_> = analysis
                .checked
                .pous
                .iter()
                .flat_map(|pou| {
                    pou.variables
                        .iter()
                        .map(|v| (v.start.clone(), v.alarm.clone(), v.retain))
                })
                .collect();
            format!("{text} {starts:?}")
        })
    };
    let expected = tree(valid);
    assert!(expected.is_some());
    let mut count = 0;
    let mut at = 0;
    while at < valid.len() {
        let rest = &valid[at..];
        let len = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(rest.len())
            .max(1);
        let word = &rest[..len];
        if !word.trim().is_empty() {
            count += 1;
            for other in [String::new(), format!("{word} {word}")] {
                let changed = format!("{}{other}{}", &valid[..at], &rest[len..]);
                let found = tree(&changed);
                let before = valid[..at].trim_end();
                let is_free = match word {
                    // Who can use it is checked and not a part of the program.
                    "PRIVATE" | "PROTECTED" => other.is_empty(),
                    // A `;` behind an END, or a second one.
                    ";" => {
                        !other.is_empty()
                            || before.ends_with("END_IF")
                            || before.ends_with("END_FOR")
                    }
                    // `THIS` and `SUPER` mean the same without it.
                    "^" => other.is_empty(),
                    // `n + + 1`
                    "+" => !other.is_empty(),
                    _ => false,
                };
                assert!(
                    found != expected || is_free,
                    "{word:?} -> {other:?} behind {:?}",
                    &before[before.len().saturating_sub(40)..]
                );
            }
        }
        at += len;
    }
    assert!(count > 400, "{count}");
}
