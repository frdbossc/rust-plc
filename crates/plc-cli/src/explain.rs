//! `plcctl explain CODE`: full explanation of compiler, project and runtime fault codes.

use crate::diagnostic::{PROJECT_FILE, SCENARIO_FILE, SHARED_ADDRESS, WRONG_TAG};
use crate::output::Outcome;

struct Entry {
    code: &'static str,
    kind: &'static str,
    summary: &'static str,
    detail: &'static str,
}

const CLI_AND_VM: &[Entry] = &[
    Entry {
        code: PROJECT_FILE,
        kind: "error",
        summary: "a problem in a project file, or no readable program under src/",
        detail: "A project configuration file (`machine.toml` or `tags.toml`) could not be read,\n\
                 contained an unknown key, invalid value, or invalid rack/limit definition, or\n\
                 there is no readable `.st` program under `src/`.\n\n\
                 Note: `main.st` belongs inside `src/`, not directly next to `machine.toml`.\n\n\
                 Fix: check the file and line named in the diagnostic.\n\
                 See docs/design/phase-1.md: plc-project and Problems.",
    },
    Entry {
        code: SCENARIO_FILE,
        kind: "error",
        summary: "a problem in a scenario file",
        detail: "A `.toml` test scenario under `tests/` could not be read or failed validation.\n\n\
                 Each scenario needs `name`, at least one `[[step]]`, and at least one `expect`\n\
                 table across its steps. `set` may target inputs only, empty `set` or `expect`\n\
                 tables are refused, and duplicate keys in a table are refused.\n\n\
                 Fix: check the scenario file and line named in the diagnostic.\n\
                 See docs/design/phase-1.md: Test files.",
    },
    Entry {
        code: SHARED_ADDRESS,
        kind: "warning",
        summary: "two tags have the same address",
        detail: "Two entries in `tags.toml` point to the same I/O address (such as `%IX0.0`).\n\
                 Both tags still work and the build succeeds, but sharing one address across two\n\
                 tags is often a copy-paste mistake.\n\n\
                 Fix: assign distinct addresses or remove the duplicate tag if unintended.\n\
                 See docs/design/phase-1.md: Problems.",
    },
    Entry {
        code: WRONG_TAG,
        kind: "warning",
        summary: "a tag without an address names no variable, or one of another type",
        detail: "A tag in `tags.toml` without an `address` is bound by its `name` to a program\n\
                 variable (such as `Main.Pump.Speed`), and either no variable with that path exists\n\
                 or its type does not match the tag's `type`.\n\n\
                 Fix: update the tag name or `type` in `tags.toml` (the `help:` line suggests the\n\
                 closest variable name when available). For `STRING[n]` and enumerations, use\n\
                 `type = \"STRING\"`.\n\
                 See docs/design/phase-1.md: plc-project and Problems.",
    },
    Entry {
        code: "F0001",
        kind: "fault",
        summary: "an index is outside the array",
        detail: "While the program ran, a computed array index fell outside the declared lower or\n\
                 upper bound of the array. The PLC stopped the program at that instruction and\n\
                 entered FAULT in the same scan. Outputs go off, or to `[safe_outputs]`.\n\n\
                 Fix: guard or clamp the index before accessing the array (for example with\n\
                 `LIMIT`), then reset and start the PLC.\n\
                 See docs/language.md: R-4.5.3, R-11.2.1.",
    },
    Entry {
        code: "F0002",
        kind: "fault",
        summary: "division by zero",
        detail: "While the program ran, an integer or TIME division (`/`) or remainder (`MOD`)\n\
                 evaluated with a divisor of 0. The PLC stopped the program at that operator and\n\
                 entered FAULT in the same scan. Outputs go off, or to `[safe_outputs]`.\n\n\
                 Fix: check that the divisor is non-zero before dividing, then reset and start.\n\
                 See docs/language.md: R-6.4.6, R-6.5.2, R-11.2.2.",
    },
    Entry {
        code: "F0003",
        kind: "fault",
        summary: "the step of a FOR is 0",
        detail: "While the program ran, a `FOR ... BY step` loop evaluated a dynamic `step` of 0.\n\
                 This stops the program even if zero iterations would have run, and latches FAULT\n\
                 in the same scan. Outputs go off, or to `[safe_outputs]`.\n\n\
                 Fix: ensure the `BY` expression is never 0 before entering the `FOR` loop.\n\
                 See docs/language.md: R-7.5.6, R-11.2.3.",
    },
    Entry {
        code: "F0004",
        kind: "fault",
        summary: "the program took too many steps in one scan",
        detail: "The scan exceeded `[limits].steps_per_scan` from `machine.toml` (default\n\
                 1,000,000; range 1,000 to 100,000,000). This usually indicates an endless\n\
                 `WHILE`/`REPEAT` loop or a scan doing too much work.\n\n\
                 Fix: check loop termination conditions, reduce work per scan, or raise\n\
                 `steps_per_scan` under `[limits]` in `machine.toml` if the work is bounded.\n\
                 See docs/language.md: R-7.6.3, R-11.2.4, R-12.2.2.",
    },
    Entry {
        code: "F0005",
        kind: "fault",
        summary: "internal error in the PLC",
        detail: "The VM encountered a state that bytecode verification should have made\n\
                 impossible. The program stopped and the PLC entered FAULT. Outputs go off, or\n\
                 to `[safe_outputs]`.\n\n\
                 This is a bug in `rust-plc`, not in your Structured Text.\n\
                 Fix: please report the `.st` program and fault message as an issue.\n\
                 See docs/language.md: chapter 11.",
    },
    Entry {
        code: "F0006",
        kind: "fault",
        summary: "a reference or interface is NULL",
        detail: "While the program ran, a virtual call or dereference used a reference or\n\
                 interface variable whose value was `NULL`. The PLC stopped the program at that\n\
                 instruction and entered FAULT in the same scan. Outputs go off, or to\n\
                 `[safe_outputs]`.\n\n\
                 Fix: check that the reference or interface is not `NULL` before calling a\n\
                 method or dereferencing it, and make sure every reference is assigned before\n\
                 first use.\n\
                 See docs/language.md: R-18.2.4, R-19.1.6.",
    },
    Entry {
        code: "F0007",
        kind: "fault",
        summary: "too many calls are open",
        detail: "A virtual call (`CALL_V`) exceeded the runtime limit of 128 open calls, or ran\n\
                 out of per-task call frame memory (`call_memory_kib`) or reference slots. The\n\
                 PLC stopped the program at that call and entered FAULT in the same scan.\n\
                 Outputs go off, or to `[safe_outputs]`.\n\n\
                 Fix: break unbounded recursion across methods or interfaces, reduce call depth\n\
                 or frame size, or raise `call_memory_kib` under `[limits]` in `machine.toml`.\n\
                 See docs/language.md: R-17.6.2.",
    },
    Entry {
        code: "F0008",
        kind: "fault",
        summary: "a run of a task took too long",
        detail: "A task whose period is longer than the scan time did not finish its run within\n\
                 ten times its `every_ms` period (and at least 100 ms). The PLC stopped all tasks\n\
                 and entered FAULT. Outputs go off, or to `[safe_outputs]`.\n\n\
                 This usually indicates an endless loop in a slow task, or a slice (`steps_per_slice`)\n\
                 too small for the work scheduled in the task.\n\n\
                 Fix: check loop termination conditions in the task's PROGRAMs, reduce work per run,\n\
                 or raise `steps_per_slice` / `every_ms` in `machine.toml`.\n\
                 See docs/language.md: R-16.2.6.",
    },
];

fn lookup(code: &str) -> Option<Entry> {
    let trimmed = code.trim();
    if let Some(found) = CLI_AND_VM
        .iter()
        .find(|entry| entry.code.eq_ignore_ascii_case(trimmed))
    {
        return Some(Entry { ..*found });
    }
    plc_lang::explain(trimmed).map(|found| Entry {
        code: found.code,
        kind: found.kind.as_str(),
        summary: found.summary,
        detail: found.detail,
    })
}

pub fn explain_command(code: &str) -> Outcome {
    let Some(entry) = lookup(code) else {
        return Outcome::failed(format!("unknown code: {}", code.trim()));
    };
    let text = format!(
        "{} ({}): {}\n\n{}",
        entry.code, entry.kind, entry.summary, entry.detail
    );
    Outcome::ok()
        .field("code", entry.code)
        .field("kind", entry.kind)
        .field("summary", entry.summary)
        .field("explanation", entry.detail)
        .text(text)
}

#[cfg(test)]
mod tests {
    use plc_lang::codes;
    use plc_vm::VmError;

    use super::*;

    #[test]
    fn every_project_compiler_and_vm_code_is_explained() {
        for code in [PROJECT_FILE, SCENARIO_FILE, SHARED_ADDRESS, WRONG_TAG] {
            let entry = lookup(code).unwrap_or_else(|| panic!("missing {code}"));
            assert_eq!(entry.code, code);
            assert!(!entry.detail.trim().is_empty());
        }
        for &(code, _) in codes::ALL {
            let entry = lookup(code).unwrap_or_else(|| panic!("missing {code}"));
            assert_eq!(entry.code, code);
        }
        for error in VmError::ALL {
            let code = error.code();
            let entry = lookup(code).unwrap_or_else(|| panic!("missing {code}"));
            assert_eq!(entry.code, code);
            assert_eq!(entry.kind, "fault");
            assert_eq!(entry.summary, error.to_string());
        }
    }
}
