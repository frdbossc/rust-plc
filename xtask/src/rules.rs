//! Ties the rules of `docs/language.md` to tests, and its codes to those of the compiler.
//!
//! A test proves a rule when the line above `#[test]` is a comment with its number, or with
//! several: `// R-6.3.3, R-6.4.2`. Rules without a test are in `docs/rules-pending.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;

const LANGUAGE: &str = "docs/language.md";
const PENDING: &str = "docs/rules-pending.txt";
const DIAGNOSTICS: &str = "crates/plc-lang/src/diag.rs";
/// The chapter with the table of all codes.
const CODES_CHAPTER: &str = "## 13.";
/// Codes of the project files. The compiler doesn't use them.
const PROJECT_CODES: [&str; 4] = ["E0001", "E0002", "W0001", "W0002"];

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Rule([u32; 3]);

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "R-{a}.{b}.{c}")
    }
}

impl Rule {
    /// `text` must be a number and nothing else.
    fn parse(text: &str) -> Option<Rule> {
        let mut parts = text.strip_prefix("R-")?.split('.');
        let mut number = || {
            let part = parts.next()?;
            let digits = part.bytes().all(|b| b.is_ascii_digit());
            part.parse().ok().filter(|_| digits)
        };
        let rule = Rule([number()?, number()?, number()?]);
        parts.next().is_none().then_some(rule)
    }
}

/// Fails when a rule has no test and isn't pending, and on every other mismatch.
pub fn check(root: &Path) -> Result<(), String> {
    let read = |file: &str| {
        fs::read_to_string(root.join(file)).map_err(|e| format!("cannot read {file}: {e}"))
    };
    let language = read(LANGUAGE)?;
    let mut problems = Vec::new();

    let rules = definitions(&language, &mut problems);
    let pending = pending(&read(PENDING)?, &rules, &mut problems);
    let mut files = Vec::new();
    crate::collect_text_files(&root.join("crates"), &mut files)
        .map_err(|e| format!("cannot walk crates/: {e}"))?;
    files.sort();
    let mut proven = BTreeSet::new();
    for file in files {
        if file.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let name = file.strip_prefix(root).unwrap_or(&file).display();
        let text = fs::read_to_string(&file).map_err(|e| format!("cannot read {name}: {e}"))?;
        citations(&name.to_string(), &text, &rules, &mut proven, &mut problems);
    }
    compare(&rules, &pending, &proven, &mut problems);
    codes(&language, &read(DIAGNOSTICS)?, &mut problems);

    println!(
        "{} rules: {} with a test, {} pending",
        rules.len(),
        proven.len(),
        pending.len()
    );
    if problems.is_empty() {
        return Ok(());
    }
    for problem in &problems {
        println!("{problem}");
    }
    Err(format!("{} problems", problems.len()))
}

/// The rules that the text defines, each with its line: a bold number at the start of a line, a
/// list item or a table row.
fn definitions(text: &str, problems: &mut Vec<String>) -> BTreeMap<Rule, usize> {
    let mut rules = BTreeMap::new();
    for (line, content) in (1..).zip(text.lines()) {
        let start = content.trim_start().trim_start_matches(['-', '|']);
        let bold = start.trim_start().strip_prefix("**R-");
        let Some((number, _)) = bold.and_then(|rest| rest.split_once("**")) else {
            continue;
        };
        match Rule::parse(&format!("R-{number}")) {
            None => problems.push(format!(
                "{LANGUAGE}:{line}: R-{number} is not a rule number"
            )),
            Some(rule) => {
                if let Some(first) = rules.insert(rule, line) {
                    problems.push(format!("{LANGUAGE}:{line}: {rule} is also on line {first}"));
                }
            }
        }
    }
    rules
}

/// One number on each line. `#` starts a comment.
fn pending(
    text: &str,
    rules: &BTreeMap<Rule, usize>,
    problems: &mut Vec<String>,
) -> BTreeSet<Rule> {
    let mut pending = BTreeSet::new();
    for (line, content) in (1..).zip(text.lines()) {
        let content = content.trim();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        let problem = match Rule::parse(content) {
            None => "is not a rule number",
            Some(rule) if !rules.contains_key(&rule) => "is not in the language",
            Some(rule) if !pending.insert(rule) => "is in the list twice",
            Some(_) => continue,
        };
        problems.push(format!("{PENDING}:{line}: {content} {problem}"));
    }
    pending
}

/// The numbers in a comment that has nothing else. `None` for every other line.
fn cited(line: &str) -> Option<Vec<&str>> {
    let list = line.trim().strip_prefix("// ")?;
    let starts_with_rule = list
        .strip_prefix("R-")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    starts_with_rule.then(|| list.split(',').map(str::trim).collect())
}

/// Adds the rules that tests in this file prove.
fn citations(
    file: &str,
    text: &str,
    rules: &BTreeMap<Rule, usize>,
    proven: &mut BTreeSet<Rule>,
    problems: &mut Vec<String>,
) {
    let lines: Vec<&str> = text.lines().collect();
    for (index, content) in lines.iter().enumerate() {
        let Some(numbers) = cited(content) else {
            continue;
        };
        let mut problem = |text: String| problems.push(format!("{file}:{}: {text}", index + 1));

        // Several comments may follow each other. Then comes `#[test]`, and the attributes up to
        // the function.
        let mut below = lines[index + 1..]
            .iter()
            .skip_while(|line| cited(line).is_some());
        if below.next().is_none_or(|line| line.trim() != "#[test]") {
            problem("a comment with rules must stand right above #[test]".to_string());
            continue;
        }
        let mut attributes = below.take_while(|line| line.trim_start().starts_with("#["));
        if attributes.any(|line| line.trim_start().starts_with("#[ignore")) {
            problem("an ignored test proves nothing".to_string());
            continue;
        }
        for number in numbers {
            match Rule::parse(number) {
                Some(rule) if rules.contains_key(&rule) => {
                    proven.insert(rule);
                }
                _ => problem(format!("{number} is not a rule of the language")),
            }
        }
    }
}

fn compare(
    rules: &BTreeMap<Rule, usize>,
    pending: &BTreeSet<Rule>,
    proven: &BTreeSet<Rule>,
    problems: &mut Vec<String>,
) {
    for (rule, line) in rules {
        match (pending.contains(rule), proven.contains(rule)) {
            (false, false) => problems.push(format!("{LANGUAGE}:{line}: {rule} has no test")),
            (true, true) => problems.push(format!(
                "{PENDING}: {rule} has a test now, so take it out of the list"
            )),
            _ => {}
        }
    }
}

/// Compares the table of codes with the codes in the compiler.
fn codes(language: &str, diagnostics: &str, problems: &mut Vec<String>) {
    let mut documented = BTreeSet::new();
    let mut retired = BTreeSet::new();
    let chapter = language
        .lines()
        .skip_while(|line| !line.starts_with(CODES_CHAPTER))
        .skip(1)
        .take_while(|line| !line.starts_with("## "));
    for line in chapter {
        let mut cells = line.split('|').skip(1).map(str::trim);
        let (Some(first), Some(meaning)) = (cells.next(), cells.next()) else {
            continue;
        };
        let set = if meaning.starts_with("retired") {
            &mut retired
        } else {
            &mut documented
        };
        set.extend(first.split(", ").filter(|text| is_code(text)));
    }
    for code in PROJECT_CODES {
        documented.remove(code);
    }
    // In Rust each code is a string of its own.
    let used: BTreeSet<&str> = diagnostics.split('"').filter(|t| is_code(t)).collect();

    if documented.is_empty() {
        problems.push(format!("{LANGUAGE}: no codes found in chapter 13"));
    }
    for code in documented.difference(&used) {
        problems.push(format!("{DIAGNOSTICS}: {code} is missing"));
    }
    for code in used.difference(&documented) {
        let why = if retired.contains(code) {
            "is retired"
        } else {
            "is not in chapter 13"
        };
        problems.push(format!("{DIAGNOSTICS}: {code} {why}"));
    }
}

/// Such as `E0101` or `W0101`.
fn is_code(text: &str) -> bool {
    text.strip_prefix(['E', 'W'])
        .is_some_and(|digits| digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str =
        "See **R-9.9.9**.\n- **R-1.1.1** One\n| **R-1.1.2** | Two |\n**R-1.2.1** R-1.1.1";

    fn rules() -> BTreeMap<Rule, usize> {
        let mut problems = Vec::new();
        let rules = definitions(TEXT, &mut problems);
        assert_eq!(problems, [""; 0]);
        rules
    }

    #[test]
    fn a_bold_number_at_the_start_defines_a_rule() {
        let found: Vec<_> = rules().keys().map(Rule::to_string).collect();
        assert_eq!(found, ["R-1.1.1", "R-1.1.2", "R-1.2.1"]);

        let mut problems = Vec::new();
        definitions("**R-1.1.1** a\n- **R-1.1.1** b\n**R-1.1** c", &mut problems);
        assert_eq!(
            problems,
            [
                "docs/language.md:2: R-1.1.1 is also on line 1",
                "docs/language.md:3: R-1.1 is not a rule number",
            ]
        );
    }

    #[test]
    fn numbers_of_rules() {
        assert_eq!(Rule::parse("R-10.2.13"), Some(Rule([10, 2, 13])));
        for text in [
            "R-1.1",
            "R-1.1.1.1",
            "R-1.1.",
            "R-1.1.+1",
            "R-1.1.1 ",
            "1.1.1",
            "R-",
        ] {
            assert_eq!(Rule::parse(text), None, "{text:?}");
        }
    }

    fn cite(text: &str) -> (Vec<String>, Vec<String>) {
        let (mut proven, mut problems) = (BTreeSet::new(), Vec::new());
        citations("a.rs", text, &rules(), &mut proven, &mut problems);
        (proven.iter().map(Rule::to_string).collect(), problems)
    }

    #[test]
    fn a_comment_above_a_test_proves_rules() {
        let (proven, problems) =
            cite("    // R-1.1.1, R-1.1.2\n    // R-1.2.1\n    #[test]\n    fn a() {}");
        assert_eq!(proven, ["R-1.1.1", "R-1.1.2", "R-1.2.1"]);
        assert_eq!(problems, [""; 0]);
        // Text that only names a rule means nothing.
        let (proven, problems) =
            cite("// See R-1.1.1\nlet a = 1; // R-1.1.1\n/// R-1.1.1\nfn a() {}");
        assert_eq!((proven.len(), problems.len()), (0, 0));
    }

    #[test]
    fn comments_that_prove_nothing_are_problems() {
        for (text, problem) in [
            (
                "// R-1.1.1\nfn a() {}",
                "a.rs:1: a comment with rules must stand right above #[test]",
            ),
            (
                "// R-1.1.1",
                "a.rs:1: a comment with rules must stand right above #[test]",
            ),
            (
                "// R-1.1.1\n#[test]\n#[ignore = \"slow\"]\nfn a() {}",
                "a.rs:1: an ignored test proves nothing",
            ),
            (
                "// R-7.7.7\n#[test]\nfn a() {}",
                "a.rs:1: R-7.7.7 is not a rule of the language",
            ),
            (
                "// R-1.1.1 and more\n#[test]\nfn a() {}",
                "a.rs:1: R-1.1.1 and more is not a rule of the language",
            ),
        ] {
            assert_eq!(cite(text), (vec![], vec![problem.to_string()]), "{text}");
        }
    }

    #[test]
    fn a_rule_is_proven_or_pending_and_never_both() {
        let mut problems = Vec::new();
        let list = "# comment\n\nR-1.1.1\nR-1.1.2\nR-1.1.1\nR-7.7.7\nhello\n";
        let pending = pending(list, &rules(), &mut problems);
        assert_eq!(
            problems,
            [
                "docs/rules-pending.txt:5: R-1.1.1 is in the list twice",
                "docs/rules-pending.txt:6: R-7.7.7 is not in the language",
                "docs/rules-pending.txt:7: hello is not a rule number",
            ]
        );
        problems.clear();
        compare(
            &rules(),
            &pending,
            &BTreeSet::from([Rule([1, 1, 1])]),
            &mut problems,
        );
        assert_eq!(
            problems,
            [
                "docs/rules-pending.txt: R-1.1.1 has a test now, so take it out of the list",
                "docs/language.md:4: R-1.2.1 has no test",
            ]
        );
    }

    #[test]
    fn codes_are_the_same_in_the_language_and_the_compiler() {
        let language = "| E0999 | before |\n## 13. Codes\n| Code | Meaning |\n|---|---|\n\
            | E0001, E0002 | project |\n| E0101 | a |\n| E0102 | b |\n| E0103, E0104 | retired |\n\
            ## 14. Next\n| E0998 | after |";
        let mut problems = Vec::new();
        codes(
            language,
            r#"A = "E0101", "text E0102"; B = "E0102", "b";"#,
            &mut problems,
        );
        assert_eq!(problems, [""; 0]);
        codes(language, r#""E0101" "E0104" "E0500""#, &mut problems);
        let file = "crates/plc-lang/src/diag.rs";
        assert_eq!(
            problems,
            [
                format!("{file}: E0102 is missing"),
                format!("{file}: E0104 is retired"),
                format!("{file}: E0500 is not in chapter 13"),
            ]
        );
    }
}
