//! `plcctl` — Zero-dependency Engineering & AI-Agent CLI for `rust-plc`.
//!
//! Every command supports `--json` for deterministic script / AI-agent parsing
//! alongside crisp human-readable tables for shop-floor engineers.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::thread;
use std::time::Duration;

use plc_runtime::json::{escape_json, parse_json, JsonValue};

struct GlobalOpts {
    host: String,
    json: bool,
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.is_empty() || raw_args.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        return;
    }

    let mut host = std::env::var("PLC_HOST").unwrap_or_else(|_| "127.0.0.1:8080".to_string());
    let mut json = false;
    let mut cmd_args = Vec::new();

    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--host" => {
                if let Some(h) = raw_args.get(i + 1) {
                    host = h.clone();
                    i += 2;
                    continue;
                }
                eprintln!("error: missing value for --host");
                std::process::exit(2);
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other => {
                cmd_args.push(other.to_string());
                i += 1;
            }
        }
    }

    let opts = GlobalOpts { host, json };
    if let Err(err) = dispatch(&opts, &cmd_args) {
        if opts.json {
            println!(
                "{{\"ok\":false,\"error\":\"{}\"}}",
                err.replace('"', "\\\"")
            );
        } else {
            eprintln!("error: {err}");
        }
        std::process::exit(1);
    }
}

fn dispatch(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = if args.len() > 1 { &args[1..] } else { &[] };

    match sub {
        "status" => cmd_status(opts),
        "logic" => cmd_logic(opts),
        "tags" => cmd_tags(opts, rest.first().map(String::as_str)),
        "diag" => cmd_diag(opts),
        "events" => cmd_events(opts),
        "cmd" => cmd_operator(opts, rest),
        "force" => cmd_force(opts, rest),
        "trace" => cmd_trace(opts, rest),
        "verify" => cmd_verify(opts, rest),
        "watch" => cmd_watch(opts, rest),
        "project" => cmd_project(opts, rest),
        "download" => cmd_download(opts, rest),
        "upload" => cmd_upload(opts, rest),
        other => Err(format!(
            "unknown subcommand '{other}' (run `plcctl --help`)"
        )),
    }
}

fn cmd_status(opts: &GlobalOpts) -> Result<(), String> {
    let (_, body) = http_request(&opts.host, "GET", "/api/telemetry", None)?;
    if opts.json {
        println!("{body}");
        return Ok(());
    }
    let v = parse_json(&body)?;
    println!("PLC Status ({})", opts.host);
    println!("  State        : {}", s(&v, "machine_state"));
    println!(
        "  E-Stop       : {}",
        if b(&v, "estop_ok") {
            "HEALTHY"
        } else {
            "TRIPPED"
        }
    );
    println!("  Fault Code   : {}", s(&v, "fault_hex"));
    println!("  Active Forces: {}", n(&v, "active_forces") as u64);
    println!(
        "  Cycle / Rate : {} ({} us)",
        n(&v, "cycle") as u64,
        n(&v, "period_us") as u64
    );
    if let Some(c) = v.get("counters") {
        println!("  Parts Total  : {}", n(c, "total_parts") as u64);
    }
    if let Some(h) = v.get("heater") {
        println!(
            "  Heater PID   : PV={:.1} C  SP={:.1} C  CV={:.1} %",
            n(h, "pv_c"),
            n(h, "sp_c"),
            n(h, "cv_pct")
        );
    }
    if let Some(j) = v.get("jitter") {
        println!(
            "  RT Jitter    : avg={:.1} us  p99<={} us  max_exec={:.1} us  overruns={}",
            n(j, "avg_abs_us"),
            n(j, "p99_us") as u64,
            n(j, "max_exec_us"),
            n(j, "overruns") as u64
        );
    }
    Ok(())
}

fn cmd_logic(opts: &GlobalOpts) -> Result<(), String> {
    let (_, body) = http_request(&opts.host, "GET", "/api/logic", None)?;
    if opts.json {
        println!("{body}");
        return Ok(());
    }
    let v = parse_json(&body)?;
    println!(
        "Active SFC Step: [STEP {}] {}  (Step.T = {:.2} s)",
        n(&v, "active_step_id") as u64,
        s(&v, "active_step_name"),
        n(&v, "step_elapsed_ms") / 1000.0
    );
    println!("  Action    : {}", s(&v, "active_action"));
    println!("  Waiting On: {}", s(&v, "waiting_on"));
    println!("  Transition Conditions:");
    if let Some(JsonValue::Array(conds)) = v.get("conditions") {
        for c in conds {
            let mark = if b(c, "satisfied") { "OK  " } else { "WAIT" };
            let unit = s(c, "unit");
            let val = if unit == "bool" {
                if b(c, "satisfied") {
                    "TRUE".into()
                } else {
                    "FALSE".into()
                }
            } else {
                format!(
                    "{} / {} {unit}",
                    n(c, "current_val") as i64,
                    n(c, "target_val") as i64
                )
            };
            println!(
                "    [{mark}] {:<22} ({:<18}) -> {val}",
                s(c, "label"),
                s(c, "tag")
            );
        }
    }
    Ok(())
}

fn cmd_tags(opts: &GlobalOpts, filter: Option<&str>) -> Result<(), String> {
    let (_, body) = http_request(&opts.host, "GET", "/api/tags", None)?;
    if opts.json {
        println!("{body}");
        return Ok(());
    }
    let v = parse_json(&body)?;
    let needle = filter.unwrap_or("").to_lowercase();
    println!(
        "{:<28} {:<16} {:<12} {:<8} DESCRIPTION",
        "TAG", "ADDRESS", "TYPE", "SAFETY"
    );
    println!("{}", "-".repeat(92));
    if let Some(JsonValue::Array(tags)) = v.get("tags") {
        for t in tags {
            let name = s(t, "name");
            let addr = s(t, "address");
            let desc = s(t, "description");
            if !needle.is_empty()
                && !name.to_lowercase().contains(&needle)
                && !addr.to_lowercase().contains(&needle)
                && !desc.to_lowercase().contains(&needle)
            {
                continue;
            }
            let saf = if b(t, "safety_critical") {
                "SAFETY"
            } else {
                "std"
            };
            println!(
                "{:<28} {:<16} {:<12} {:<8} {}",
                name,
                addr,
                s(t, "type"),
                saf,
                desc
            );
        }
    }
    Ok(())
}

fn cmd_diag(opts: &GlobalOpts) -> Result<(), String> {
    let (_, body) = http_request(&opts.host, "GET", "/api/diagnostics", None)?;
    if opts.json {
        println!("{body}");
        return Ok(());
    }
    let v = parse_json(&body)?;
    println!(
        "[{}] {} ({})",
        s(&v, "severity").to_uppercase(),
        s(&v, "title"),
        s(&v, "fault_hex")
    );
    println!("  Summary: {}", s(&v, "summary"));
    if let Some(JsonValue::Array(actions)) = v.get("recommended_actions") {
        if !actions.is_empty() {
            println!("  Recommended Actions:");
            for a in actions {
                if let Some(txt) = a.as_str() {
                    println!("    - {txt}");
                }
            }
        }
    }
    Ok(())
}

fn cmd_events(opts: &GlobalOpts) -> Result<(), String> {
    let (_, body) = http_request(&opts.host, "GET", "/api/events", None)?;
    if opts.json {
        println!("{body}");
        return Ok(());
    }
    let v = parse_json(&body)?;
    println!(
        "{:<5} {:<8} {:<7} {:<12} MESSAGE",
        "SEQ", "CYCLE", "LEVEL", "SOURCE"
    );
    println!("{}", "-".repeat(78));
    if let Some(JsonValue::Array(evs)) = v.get("events") {
        for e in evs.iter().take(25) {
            println!(
                "{:<5} {:<8} {:<7} {:<12} {}",
                n(e, "seq") as u64,
                n(e, "cycle") as u64,
                s(e, "severity"),
                s(e, "source"),
                s(e, "message")
            );
        }
    }
    Ok(())
}

fn cmd_operator(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let action = args
        .first()
        .map(String::as_str)
        .ok_or("usage: plcctl cmd <start|stop|reset|estop|clear|fault|rearm|setpoint <C>>")?;

    let payload = match action {
        "start" | "stop" | "reset" => format!("{{\"cmd\":\"{action}\"}}"),
        "estop" => "{\"cmd\":\"sim_trip_estop\"}".into(),
        "clear" => "{\"cmd\":\"sim_clear_estop\"}".into(),
        "fault" => {
            let code = args
                .get(1)
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(0x2310);
            format!("{{\"cmd\":\"sim_inject_drive_fault\",\"value\":{code}}}")
        }
        "rearm" => "{\"cmd\":\"rearm_trace\"}".into(),
        "setpoint" => {
            let sp = args
                .get(1)
                .ok_or("usage: plcctl cmd setpoint <degrees_c>")?
                .parse::<f64>()
                .map_err(|_| "invalid setpoint number")?;
            format!("{{\"cmd\":\"set_heater_setpoint\",\"value\":{sp}}}")
        }
        other => return Err(format!("unknown operator command '{other}'")),
    };

    let (status, body) = http_request(&opts.host, "POST", "/api/command", Some(&payload))?;
    if opts.json {
        println!("{body}");
    } else {
        let v = parse_json(&body)?;
        if status == 200 {
            println!("OK: {}", s(&v, "message"));
        } else {
            return Err(s(&v, "error").to_string());
        }
    }
    Ok(())
}

fn cmd_force(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => {
            let (_, body) = http_request(&opts.host, "GET", "/api/forces", None)?;
            println!("{body}");
            Ok(())
        }
        "clear" => {
            let (_, body) = http_request(
                &opts.host,
                "POST",
                "/api/forces",
                Some("{\"clear_all\":true}"),
            )?;
            if opts.json {
                println!("{body}");
            } else {
                let v = parse_json(&body)?;
                println!("OK: {}", s(&v, "message"));
            }
            Ok(())
        }
        "set" => {
            // plcctl force set dq 0 3 1   OR   plcctl force set aq 0 13824
            let target = args
                .get(1)
                .map(String::as_str)
                .ok_or("usage: plcctl force set <di|dq|ai|aq> <idx> [bit] <val>")?;
            let index = args
                .get(2)
                .ok_or("missing byte/channel index")?
                .parse::<usize>()
                .map_err(|_| "invalid index")?;

            let payload = if target == "di" || target == "dq" {
                let bit = args
                    .get(3)
                    .ok_or("missing bit (0..7)")?
                    .parse::<u8>()
                    .map_err(|_| "invalid bit")?;
                let val = args
                    .get(4)
                    .ok_or("missing value (0 or 1)")?
                    .parse::<i32>()
                    .map_err(|_| "invalid value")?;
                format!(
                    "{{\"target\":\"{target}\",\"index\":{index},\"bit\":{bit},\"forced\":true,\"value\":{val}}}"
                )
            } else {
                let val = args
                    .get(3)
                    .ok_or("missing analog raw value")?
                    .parse::<i32>()
                    .map_err(|_| "invalid value")?;
                format!(
                    "{{\"target\":\"{target}\",\"index\":{index},\"forced\":true,\"value\":{val}}}"
                )
            };

            let (status, body) = http_request(&opts.host, "POST", "/api/forces", Some(&payload))?;
            if opts.json {
                println!("{body}");
            } else if status == 200 {
                let v = parse_json(&body)?;
                println!("OK: {}", s(&v, "message"));
            } else {
                return Err(body);
            }
            Ok(())
        }
        other => Err(format!(
            "unknown force subcommand '{other}' (use list|set|clear)"
        )),
    }
}

fn cmd_trace(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("export");
    if sub != "export" {
        return Err("usage: plcctl trace export [--out trace.csv]".into());
    }
    let mut out_path: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--out" {
            out_path = args.get(i + 1).cloned();
            i += 2;
        } else {
            i += 1;
        }
    }

    let (_, csv) = http_request(&opts.host, "GET", "/api/trace.csv", None)?;
    if let Some(path) = out_path {
        fs::write(&path, &csv).map_err(|e| format!("failed to write {path}: {e}"))?;
        let lines = csv.lines().count().saturating_sub(1);
        if opts.json {
            println!("{{\"ok\":true,\"path\":\"{path}\",\"samples\":{lines}}}");
        } else {
            println!("Exported {lines} samples (1 kHz) to {path}");
        }
    } else {
        print!("{csv}");
    }
    Ok(())
}

fn cmd_verify(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut scenario = "all".to_string();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--scenario" {
            if let Some(sc) = args.get(i + 1) {
                scenario = sc.clone();
                i += 2;
                continue;
            }
        }
        i += 1;
    }

    // Runs fast-time Digital Twin directly in-process (works offline in CI too!).
    let report = plc_runtime::mcp::run_virtual_commissioning_scenario(&scenario)?;
    if opts.json {
        println!("{report}");
        return Ok(());
    }
    let v = parse_json(&report)?;
    println!(
        "Digital Twin PASS: {} virtual cycles in {:.2} ms ({:.0}x real-time)",
        n(&v, "virtual_cycles_executed") as u64,
        n(&v, "wall_time_ms"),
        n(&v, "speedup_factor")
    );
    if let Some(JsonValue::Array(results)) = v.get("results") {
        for r in results {
            if let Some(txt) = r.as_str() {
                println!("  [PASS] {txt}");
            }
        }
    }
    Ok(())
}

fn cmd_watch(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut interval_ms = 500u64;
    let mut count = 5u64;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--interval-ms" => {
                interval_ms = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(500);
                i += 2;
            }
            "--count" => {
                count = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
                i += 2;
            }
            _ => i += 1,
        }
    }

    for k in 0..count {
        let (_, body) = http_request(&opts.host, "GET", "/api/telemetry", None)?;
        if opts.json {
            println!("{body}");
        } else {
            let v = parse_json(&body)?;
            let parts = v
                .get("counters")
                .map(|c| n(c, "total_parts") as u64)
                .unwrap_or(0);
            let pv = v.get("heater").map(|h| n(h, "pv_c")).unwrap_or(0.0);
            let ax0 = v.get("axes").and_then(|a| match a {
                JsonValue::Array(arr) => arr.first(),
                _ => None,
            });
            let ax0_pos = ax0.map(|a| n(a, "position") as i64).unwrap_or(0);
            let ax0_err = ax0.map(|a| n(a, "following_error") as i64).unwrap_or(0);
            println!(
                "[cyc {:>7}] {:<12} estop={} forces={} | Ax0 pos={:>8} err={:>3} | T={:>5.1}C | parts={}",
                n(&v, "cycle") as u64,
                s(&v, "machine_state"),
                if b(&v, "estop_ok") { "OK" } else { "TRIP" },
                n(&v, "active_forces") as u64,
                ax0_pos,
                ax0_err,
                pv,
                parts
            );
        }
        if k + 1 < count {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    Ok(())
}

fn cmd_project(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("check");
    if sub != "check" {
        return Err("usage: plcctl project check [--dir ./project]".into());
    }
    let mut dir = if Path::new("project").is_dir() {
        "project".to_string()
    } else {
        "examples/packaging-cell".to_string()
    };
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--dir" {
            if let Some(d) = args.get(i + 1) {
                dir = d.clone();
                i += 2;
                continue;
            }
        }
        i += 1;
    }

    let report = validate_project_dir(Path::new(&dir))?;
    if opts.json {
        println!("{report}");
    } else {
        println!("Project check PASS ({dir}): {report}");
    }
    Ok(())
}

pub fn validate_project_dir(dir: &Path) -> Result<String, String> {
    let required = ["machine.toml", "tags.toml"];
    for file in &required {
        let p = dir.join(file);
        if !p.exists() {
            return Err(format!("missing required project file: {}", p.display()));
        }
    }
    let prefs_path = dir.join("preferences.json");
    if prefs_path.exists() {
        let prefs_raw = fs::read_to_string(&prefs_path)
            .map_err(|e| format!("cannot read preferences.json: {e}"))?;
        let _ = parse_json(&prefs_raw).map_err(|e| format!("invalid preferences.json: {e}"))?;
    }

    let tags_raw = fs::read_to_string(dir.join("tags.toml"))
        .map_err(|e| format!("cannot read tags.toml: {e}"))?;
    let tag_count = tags_raw.matches("[[tags]]").count();
    let machine_raw = fs::read_to_string(dir.join("machine.toml"))
        .map_err(|e| format!("cannot read machine.toml: {e}"))?;
    let slot_count = machine_raw.matches("[[rack.slots]]").count();

    if tag_count == 0 || slot_count == 0 {
        return Err("project files must define at least 1 rack slot and 1 tag".into());
    }

    Ok(format!(
        "{{\"valid\":true,\"rack_slots\":{slot_count},\"tags\":{tag_count}}}"
    ))
}

fn cmd_download(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let path = args
        .first()
        .map(String::as_str)
        .unwrap_or("project/program.toml");
    let source = fs::read_to_string(path)
        .map_err(|e| format!("cannot read program file '{path}': {e}"))?;
    let payload = format!("{{\"program_toml\":\"{}\"}}", escape_json(&source));
    let (status, body) = http_request(&opts.host, "POST", "/api/plc/hot-reload", Some(&payload))?;
    if opts.json {
        println!("{body}");
        return if status == 200 { Ok(()) } else { Err(body) };
    }
    let v = parse_json(&body)?;
    if status != 200 || !b(&v, "ok") {
        return Err(s(&v, "error").to_string());
    }
    println!(
        "Hot-Reload OK: rev #{}  CRC={}  pitch={} cts  stroke={} cts  dwell={} ms",
        n(&v, "revision") as u64,
        s(&v, "crc32"),
        n(&v, "pitch_counts") as i64,
        n(&v, "stroke_counts") as i64,
        n(&v, "dwell_ms") as u64,
    );
    Ok(())
}

fn cmd_upload(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut out_dir = "uploaded_project".to_string();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--out" {
            if let Some(d) = args.get(i + 1) {
                out_dir = d.clone();
                i += 2;
                continue;
            }
            return Err("missing directory after --out".into());
        }
        i += 1;
    }

    let (status, body) = http_request(&opts.host, "GET", "/api/plc/upload", None)?;
    if status != 200 {
        return Err(format!("upload failed (HTTP {status}): {body}"));
    }
    let v = parse_json(&body)?;
    let out_path = Path::new(&out_dir);
    fs::create_dir_all(out_path)
        .map_err(|e| format!("cannot create output directory '{out_dir}': {e}"))?;

    let mut written = Vec::new();
    if let Some(files) = v.get("files").and_then(|f| f.as_object()) {
        for (name, content_val) in files {
            if let Some(content) = content_val.as_str() {
                if !content.is_empty() {
                    fs::write(out_path.join(name), content)
                        .map_err(|e| format!("cannot write {out_dir}/{name}: {e}"))?;
                    written.push(name.clone());
                }
            }
        }
    }
    fs::write(out_path.join("plc_upload_manifest.json"), &body)
        .map_err(|e| format!("cannot write manifest: {e}"))?;

    if opts.json {
        println!("{body}");
    } else {
        println!(
            "Uploaded from PLC '{}' (rev #{}, CRC={}) -> {}/",
            s(&v, "plc_name"),
            n(&v, "program_rev") as u64,
            s(&v, "program_crc"),
            out_dir
        );
        println!("  Files: {}", written.join(", "));
        if let Some(ret) = v.get("retain") {
            println!(
                "  Retain snapshot: parts={}  cycles={}  heater_sp={:.1} C",
                n(ret, "total_parts") as u64,
                n(ret, "total_runtime_cycles") as u64,
                n(ret, "heater_setpoint_c")
            );
        }
    }
    Ok(())
}

fn http_request(
    host: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let mut stream =
        TcpStream::connect(host).map_err(|e| format!("cannot connect to PLC at {host} ({e})"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let payload = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("HTTP write failed: {e}"))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("HTTP read failed: {e}"))?;

    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, String), String> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or("malformed HTTP response from PLC")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("missing HTTP status code")?;
    Ok((status, body.to_string()))
}

fn s<'a>(v: &'a JsonValue, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

fn n(v: &JsonValue, key: &str) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

fn b(v: &JsonValue, key: &str) -> bool {
    matches!(v.get(key), Some(JsonValue::Bool(true)))
}

fn print_help() {
    println!(
        "plcctl — OpenPLC Engineering & AI-Agent CLI

USAGE:
  plcctl [--host 127.0.0.1:8080] [--json] <COMMAND>

COMMANDS:
  status                         Show CPU mode, E-stop, parts, PID, and RT jitter
  logic                          Show active SFC step, Step.T, and live transition interlocks
  tags [filter]                  List or filter symbolic PLC tags (%IX/%QX/Axes)
  diag                           Run root-cause fault & RT health diagnosis
  events                         Print CPU Diagnostics Buffer event log
  cmd <start|stop|reset|estop|clear|fault|rearm|setpoint <C>>
                                 Send safety-guarded operator command
  force <list|clear|set ...>     Inspect, set, or clear commissioning IO forces
  trace export [--out file.csv]  Download 1 kHz black-box oscilloscope capture
  verify [--scenario all]        Run fast-time Digital Twin safety proofs (works offline!)
  watch [--interval-ms N --count K]
                                 Live terminal watch snapshots
  project check [--dir project]  Validate plain-text project/*.toml & preferences.json
  download [program.toml]        Bumplessly hot-reload program.toml onto the running PLC
  upload [--out <dir>]           Upload active project + retain snapshot from the running PLC"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_response_frames() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}";
        let (code, body) = parse_http_response(raw).unwrap();
        assert_eq!(code, 200);
        assert_eq!(body, "{\"ok\":true}");
    }

    #[test]
    fn validates_workspace_project_directory() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/packaging-cell");
        let report = validate_project_dir(&dir).expect("valid example project dir");
        assert!(report.contains("\"valid\":true"));
        assert!(report.contains("\"rack_slots\":7"));

        let sorter = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/conveyor-sorter");
        let s_rep = validate_project_dir(&sorter).expect("valid conveyor-sorter dir");
        assert!(s_rep.contains("\"valid\":true"));
    }
}
