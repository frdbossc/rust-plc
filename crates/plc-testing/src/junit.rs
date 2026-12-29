//! Renders scenario results, load errors and statement coverage as JUnit XML.

use std::fmt::Write as _;

use super::report::{Coverage, ScenarioResult, TraceEntry};

/// Renders one JUnit XML document for a test run.
pub fn render(
    suite_name: &str,
    results: &[ScenarioResult],
    load_errors: &[(String, Vec<String>)],
    coverage: Option<&Coverage>,
) -> String {
    let tests = results.len() + load_errors.len();
    let failures = results
        .iter()
        .filter(|r| r.error.is_none() && !r.failures.is_empty())
        .count();
    let errors = results.iter().filter(|r| r.error.is_some()).count() + load_errors.len();
    let total_secs: f64 = results.iter().map(|r| r.simulated_ms / 1000.0).sum();

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        xml,
        "<testsuites tests=\"{tests}\" failures=\"{failures}\" errors=\"{errors}\" time=\"{total_secs:.3}\">"
    );
    let _ = writeln!(
        xml,
        "  <testsuite name=\"{}\" tests=\"{tests}\" failures=\"{failures}\" errors=\"{errors}\" time=\"{total_secs:.3}\">",
        escape_xml(suite_name)
    );

    if let Some(cov) = coverage {
        xml.push_str("    <properties>\n");
        let _ = writeln!(
            xml,
            "      <property name=\"coverage.lines_covered\" value=\"{}\"/>",
            cov.covered_lines
        );
        let _ = writeln!(
            xml,
            "      <property name=\"coverage.lines_total\" value=\"{}\"/>",
            cov.total_lines
        );
        let _ = writeln!(
            xml,
            "      <property name=\"coverage.percent\" value=\"{:.2}\"/>",
            cov.percent
        );
        xml.push_str("    </properties>\n");
    }

    for result in results {
        let classname = escape_xml(&result.file);
        let name = escape_xml(&result.name);
        let secs = result.simulated_ms / 1000.0;
        if result.passed {
            let _ = writeln!(
                xml,
                "    <testcase classname=\"{classname}\" name=\"{name}\" time=\"{secs:.3}\"/>"
            );
            continue;
        }
        let _ = writeln!(
            xml,
            "    <testcase classname=\"{classname}\" name=\"{name}\" time=\"{secs:.3}\">"
        );
        if let Some(err) = &result.error {
            let escaped = escape_xml(err);
            let _ = writeln!(xml, "      <error message=\"{escaped}\">{escaped}</error>");
        } else if !result.failures.is_empty() {
            let details: Vec<String> = result
                .failures
                .iter()
                .map(|f| {
                    let mut line = format!(
                        "{}:{}: step {}: {} is {}, expected {}",
                        result.file, f.line, f.step, f.target, f.actual, f.expected
                    );
                    if let Some(note) = &f.note {
                        let _ = write!(line, " ({note})");
                    }
                    line
                })
                .collect();
            let message = if details.len() == 1 {
                details[0].clone()
            } else {
                format!(
                    "{} checks failed at step {}",
                    details.len(),
                    result.failures[0].step
                )
            };
            let _ = writeln!(
                xml,
                "      <failure message=\"{}\">{}</failure>",
                escape_xml(&message),
                escape_xml(&details.join("\n"))
            );
        }
        if !result.trace.is_empty() {
            let trace = format_trace(&result.trace);
            let _ = writeln!(
                xml,
                "      <system-out>{}</system-out>",
                escape_xml(trace.trim_end_matches('\n'))
            );
        }
        xml.push_str("    </testcase>\n");
    }

    for (file, messages) in load_errors {
        let escaped_file = escape_xml(file);
        let body = escape_xml(&messages.join("\n"));
        let _ = writeln!(
            xml,
            "    <testcase classname=\"{escaped_file}\" name=\"{escaped_file}\" time=\"0.000\">"
        );
        let _ = writeln!(xml, "      <error message=\"not run\">{body}</error>");
        xml.push_str("    </testcase>\n");
    }

    xml.push_str("  </testsuite>\n");
    xml.push_str("</testsuites>\n");
    xml
}

fn format_trace(trace: &[TraceEntry]) -> String {
    let mut out = String::new();
    for entry in trace {
        let di = format_hex_bytes(&entry.di);
        let dq = format_hex_bytes(&entry.dq);
        let ai = format_i16s(&entry.ai);
        let aq = format_i16s(&entry.aq);
        let _ = writeln!(
            out,
            "scan={} time_ms={:.3} DI=[{di}] DQ=[{dq}] AI=[{ai}] AQ=[{aq}]",
            entry.scan, entry.time_ms
        );
    }
    out
}

fn format_hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn format_i16s(values: &[i16]) -> String {
    let mut out = String::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(out, "{value}");
    }
    out
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use plc_vm::Plain;

    use super::*;
    use crate::report::{Failure, FileCoverage, Reading};

    #[test]
    fn renders_pass_fail_error_load_error_and_coverage() {
        let trace = vec![TraceEntry {
            scan: 1,
            time_ms: 1.0,
            di: vec![1, 0, 0, 0, 0, 0, 0, 0],
            dq: vec![0, 0, 0, 0, 0, 0, 0, 0],
            ai: vec![12, 0, 0, 0, 0, 0, 0, 0],
            aq: vec![-5, 0, 0, 0, 0, 0, 0, 0],
        }];
        let results = vec![
            ScenarioResult {
                file: "tests/pass.toml".to_string(),
                name: "passes".to_string(),
                passed: true,
                simulated_ms: 2.0,
                failures: vec![],
                error: None,
                trace: vec![],
                left_out: vec![],
            },
            ScenarioResult {
                file: "tests/fail.toml".to_string(),
                name: "check fails".to_string(),
                passed: false,
                simulated_ms: 5.0,
                failures: vec![Failure {
                    step: 1,
                    line: 4,
                    target: "%QX0.0".to_string(),
                    expected: Reading(Plain::Bool(true)),
                    actual: Reading(Plain::Bool(false)),
                    note: None,
                }],
                error: None,
                trace: trace.clone(),
                left_out: vec![],
            },
            ScenarioResult {
                file: "tests/fault.toml".to_string(),
                name: "vm fault".to_string(),
                passed: false,
                simulated_ms: 1.0,
                failures: vec![],
                error: Some("the program stopped at 1 ms: F0002: division by zero".to_string()),
                trace,
                left_out: vec![],
            },
        ];
        let load_errors = vec![(
            "tests/bad.toml".to_string(),
            vec!["tests/bad.toml:3: [E0002] bad value".to_string()],
        )];
        let coverage = Coverage {
            covered_lines: 3,
            total_lines: 4,
            percent: 75.0,
            files: vec![FileCoverage {
                file: "src/main.st".to_string(),
                covered_lines: 3,
                total_lines: 4,
                percent: 75.0,
                uncovered: vec![8],
            }],
        };

        let xml = render("Demo", &results, &load_errors, Some(&coverage));
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
        assert!(xml.contains("<testsuites tests=\"4\" failures=\"1\" errors=\"2\" time=\"0.008\">"));
        assert!(xml.contains(
            "<testsuite name=\"Demo\" tests=\"4\" failures=\"1\" errors=\"2\" time=\"0.008\">"
        ));
        assert!(xml.contains("<property name=\"coverage.lines_covered\" value=\"3\"/>"));
        assert!(xml.contains("<property name=\"coverage.lines_total\" value=\"4\"/>"));
        assert!(xml.contains("<property name=\"coverage.percent\" value=\"75.00\"/>"));
        assert!(xml
            .contains("<testcase classname=\"tests/pass.toml\" name=\"passes\" time=\"0.002\"/>"));
        assert!(xml.contains(
            "<failure message=\"tests/fail.toml:4: step 1: %QX0.0 is false, expected true\">"
        ));
        assert!(xml.contains("scan=1 time_ms=1.000 DI=[01,00,00,00,00,00,00,00] DQ=[00,00,00,00,00,00,00,00] AI=[12,0,0,0,0,0,0,0] AQ=[-5,0,0,0,0,0,0,0]"));
        assert!(xml
            .contains("<error message=\"the program stopped at 1 ms: F0002: division by zero\">"));
        assert!(xml.contains(
            "<testcase classname=\"tests/bad.toml\" name=\"tests/bad.toml\" time=\"0.000\">"
        ));
        assert!(
            xml.contains("<error message=\"not run\">tests/bad.toml:3: [E0002] bad value</error>")
        );
    }

    #[test]
    fn escapes_xml_special_characters() {
        let results = vec![ScenarioResult {
            file: "tests/a&b.toml".to_string(),
            name: "x < y & \"z\" 'w'".to_string(),
            passed: false,
            simulated_ms: 1.0,
            failures: vec![Failure {
                step: 1,
                line: 2,
                target: "Main.Msg".to_string(),
                expected: Reading(Plain::Text("a<b&c>\"d\"'e'".to_string())),
                actual: Reading(Plain::Text("ok".to_string())),
                note: Some("PROGRAM Main (task \"main\") has not ended a run in this step".into()),
            }],
            error: None,
            trace: vec![],
            left_out: vec![],
        }];
        let load_errors = vec![(
            "tests/<bad>.toml".to_string(),
            vec!["bad & 'broken' \"quote\" <tag>".to_string()],
        )];

        let xml = render("A & <B> \"C\" 'D'", &results, &load_errors, None);
        assert!(xml.contains("name=\"A &amp; &lt;B&gt; &quot;C&quot; &apos;D&apos;\""));
        assert!(xml.contains("classname=\"tests/a&amp;b.toml\""));
        assert!(xml.contains("name=\"x &lt; y &amp; &quot;z&quot; &apos;w&apos;\""));
        assert!(xml.contains("a&lt;b&amp;c&gt;\\&quot;d\\&quot;&apos;e&apos;"));
        assert!(xml.contains("classname=\"tests/&lt;bad&gt;.toml\""));
        assert!(xml.contains("bad &amp; &apos;broken&apos; &quot;quote&quot; &lt;tag&gt;"));
        assert!(
            xml.contains("(PROGRAM Main (task &quot;main&quot;) has not ended a run in this step)")
        );
        assert!(!xml.contains("A & <B>"));
        assert!(!xml.contains("<bad>"));
    }
}
