//! The answers of the PLC as text for people.

use serde_json::Value;

/// Scans that `trace` lists; `--csv` gives all of them.
const TRACE_LINES: usize = 20;

/// A value as one short text. Control characters from the PLC are not passed to the terminal.
pub fn word(value: &Value) -> String {
    let text = match value {
        Value::Null => "-".to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub fn status(s: &Value) -> String {
    let fault = match &s["fault"] {
        Value::Null => "-".to_string(),
        fault => format!("{}: {}", word(&fault["code"]), word(&fault["message"])),
    };
    // What the PLC does by itself.
    let next = match (&s["recovery"]["then"], s["recovery"]["in_s"].as_f64()) {
        (Value::Null, _) => "-".to_string(),
        (then, None) => format!("{} when the fieldbus has started", word(then)),
        (then, Some(wait)) => format!("{}, next attempt in {wait:.0} s", word(then)),
    };
    let timing = &s["timing"];
    let mut lines = vec![
        format!("name      {}", word(&s["name"])),
        format!("state     {}", word(&s["state"])),
        format!("fault     {fault}"),
        format!("next      {next}"),
        format!(
            "cycle     {} (every {} us)",
            word(&s["cycle"]),
            word(&s["period_us"])
        ),
        format!("fieldbus  {}", word(&s["fieldbus"])),
        format!("forces    {}", word(&s["active_forces"])),
        format!(
            "alarms    {} active, {} waiting",
            word(&s["alarms"]["active"]),
            word(&s["alarms"]["waiting"])
        ),
        format!(
            "program   crc {}, {} instructions",
            word(&s["program"]["crc"]),
            word(&s["program"]["ops"])
        ),
        format!(
            "timing    exec {} us average, {} us max; jitter {} us max; {} overruns",
            word(&timing["avg_exec_us"]),
            word(&timing["max_exec_us"]),
            word(&timing["max_jitter_us"]),
            word(&timing["overruns"])
        ),
        format!("uptime    {} s", word(&s["uptime_s"])),
    ];
    if let Some(us) = s["full_slice_us"].as_u64() {
        lines.push(format!("slice     {us} us max full slice"));
    }
    if s["change"].is_object() {
        let waits_for: Vec<String> = items(&s["change"]["waits_for"]).iter().map(word).collect();
        let waited = if waits_for.is_empty() {
            "-".to_string()
        } else {
            waits_for.join(", ")
        };
        lines.push(format!(
            "change    waiting for {waited} ({} ms)",
            word(&s["change"]["since_ms"])
        ));
    }
    let tasks = items(&s["tasks"]);
    if !tasks.is_empty() {
        let width = tasks
            .iter()
            .map(|t| word(&t["name"]).chars().count())
            .max()
            .unwrap_or(0);
        lines.push("tasks".to_string());
        for task in tasks {
            let open = match &task["open_ms"] {
                Value::Null => String::new(),
                ms => format!(", open {} ms", word(ms)),
            };
            lines.push(format!(
                "  {:<width$}  every {} ms, {} starts, {} ends, {} left out, longest {} ms ({} steps){open}",
                word(&task["name"]),
                word(&task["every_ms"]),
                word(&task["starts"]),
                word(&task["ends"]),
                word(&task["left_out"]),
                word(&task["longest_ms"]),
                word(&task["longest_steps"]),
            ));
        }
    }
    lines.join("\n")
}

pub fn variables(page: &Value) -> String {
    let list = items(&page["variables"]);
    let width = |key: &str| list.iter().map(|v| word(&v[key]).chars().count()).max();
    let (name, ty) = (width("name").unwrap_or(0), width("type").unwrap_or(0));
    let mut lines: Vec<String> = list
        .iter()
        .map(|v| {
            let retain = if v["retain"] == true { "  retain" } else { "" };
            format!(
                "{:<name$}  {:<ty$}  {}{retain}",
                word(&v["name"]),
                word(&v["type"]),
                word(&v["value"])
            )
        })
        .collect();
    let total = page["total"].as_u64().unwrap_or(0);
    if lines.is_empty() {
        return "no variables".to_string();
    }
    if total > lines.len() as u64 {
        let shown = lines.len();
        lines.push(format!(
            "... {shown} of {total}. Give the start of a path to see others"
        ));
    }
    lines.join("\n")
}

/// What an online change does with the variables.
pub fn change(start: &str, change: &Value) -> String {
    let kept = match change["kept"].as_u64() {
        Some(1) => "1 value".to_string(),
        _ => format!("{} values", word(&change["kept"])),
    };
    let mut lines = vec![format!("{start} {kept}")];
    for v in items(&change["new"]) {
        lines.push(format!("  new      {}", word(v)));
    }
    for v in items(&change["lost"]) {
        lines.push(format!("  lost     {}", word(v)));
    }
    for v in items(&change["retyped"]) {
        let (old, new) = (word(&v["old"]), word(&v["new"]));
        lines.push(format!(
            "  changed  {}: {old} is now {new}, starts again",
            word(&v["name"])
        ));
    }
    for v in items(&change["cleared"]) {
        lines.push(format!(
            "  NULL     {}: what it pointed to is gone",
            word(v)
        ));
    }
    if let Some(more @ 1..) = change["left_out"].as_u64() {
        lines.push(format!("  and {more} more"));
    }
    lines.join("\n")
}

/// The addresses of the bits that are on.
fn bits_on(area: &str, bytes: &Value) -> String {
    let mut on = Vec::new();
    for (byte, value) in items(bytes).iter().enumerate() {
        let value = value.as_u64().unwrap_or(0);
        for bit in 0..8 {
            if value & (1 << bit) != 0 {
                on.push(format!("%{area}{byte}.{bit}"));
            }
        }
    }
    if on.is_empty() {
        return "none".to_string();
    }
    on.join(" ")
}

fn channels(values: &Value) -> String {
    items(values).iter().map(word).collect::<Vec<_>>().join(" ")
}

pub fn io(io: &Value) -> String {
    [
        format!("inputs on    {}", bits_on("IX", &io["di"])),
        format!("outputs on   {}", bits_on("QX", &io["dq"])),
        format!("%IW64..      {}", channels(&io["ai"])),
        format!("%QW64..      {}", channels(&io["aq"])),
        format!("%ID80..      {}", channels(&io["encoders"])),
    ]
    .join("\n")
}

pub fn events(list: &Value) -> String {
    let lines: Vec<String> = items(list)
        .iter()
        .map(|e| {
            format!(
                "{:>5}  cycle {:<10} {:<5} {}: {}",
                word(&e["seq"]),
                word(&e["cycle"]),
                word(&e["severity"]),
                word(&e["source"]),
                word(&e["message"])
            )
        })
        .collect();
    if lines.is_empty() {
        return "no events".to_string();
    }
    lines.join("\n")
}

pub fn trace(trace: &Value) -> String {
    let samples = items(&trace["samples"]);
    let mut lines = vec![format!(
        "{} samples, frozen {}, trigger cycle {}",
        samples.len(),
        word(&trace["frozen"]),
        word(&trace["trigger_cycle"])
    )];
    for s in &samples[samples.len().saturating_sub(TRACE_LINES)..] {
        let tasks = match s["tasks_run"].as_u64() {
            Some(mask) if mask != 0 => format!("  tasks 0x{mask:x}"),
            _ => String::new(),
        };
        lines.push(format!(
            "cycle {:<10} in {}  out {}  fault {}  exec {} us{tasks}",
            word(&s["cycle"]),
            bits_on("IX", &s["di"]),
            bits_on("QX", &s["dq"]),
            word(&s["fault_code"]),
            word(&s["exec_us"])
        ));
    }
    lines.join("\n")
}
