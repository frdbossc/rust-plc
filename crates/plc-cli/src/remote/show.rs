//! The answers of the PLC as text for people.

use serde_json::Value;

/// Scans that `trace` lists; `--csv` gives all of them.
const TRACE_LINES: usize = 20;

/// A value as one short text. Control characters from the PLC are not passed to the terminal.
fn word(value: &Value) -> String {
    let text = match value {
        Value::Null => "-".to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn items(value: &Value) -> &[Value] {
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
    [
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
    ]
    .join("\n")
}

pub fn variables(list: &Value) -> String {
    let mut lines = Vec::new();
    for v in items(list) {
        let retain = if v["retain"] == true { "  retain" } else { "" };
        lines.push(format!(
            "{:<24} {:<5} {}{retain}",
            word(&v["name"]),
            word(&v["type"]),
            word(&v["value"])
        ));
    }
    if lines.is_empty() {
        return "no variables".to_string();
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
        format!("%IW0..       {}", channels(&io["ai"])),
        format!("%QW0..       {}", channels(&io["aq"])),
        format!("%ENC0..      {}", channels(&io["encoders"])),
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
        lines.push(format!(
            "cycle {:<10} in {}  out {}  fault {}  exec {} us",
            word(&s["cycle"]),
            bits_on("IX", &s["di"]),
            bits_on("QX", &s["dq"]),
            word(&s["fault_code"]),
            word(&s["exec_us"])
        ));
    }
    lines.join("\n")
}
