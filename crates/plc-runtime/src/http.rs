//! Zero-dependency HTTP server for the non-RT supervisory plane:
//! - `GET  /`                -> Live Industrial Dark-Mode Web HMI (with 1 kHz Scope & IO Forcing)
//! - `GET  /api/telemetry`   -> Real-time JSON snapshot (wait-free TripleBuffer)
//! - `GET  /api/tags`        -> Symbolic tag catalog & EtherCAT topology JSON
//! - `GET  /api/diagnostics` -> Root-cause fault & RT health report JSON
//! - `GET  /api/forces`      -> Active IO commissioning forces JSON
//! - `POST /api/forces`      -> Set or clear IO commissioning forces
//! - `GET  /api/trace`       -> 1 kHz Black-Box Digital Oscilloscope JSON waveform
//! - `GET  /api/trace.csv`   -> Downloadable 1 kHz Oscilloscope CSV waveform
//! - `POST /api/command`     -> Safety-guarded JSON command endpoint
//! - `POST /api/verify`      -> On-demand fast-time Digital Twin verification
//! - `GET  /metrics`         -> Prometheus / OpenMetrics exposition format
//! - `POST /mcp`             -> HTTP JSON-RPC 2.0 Model Context Protocol endpoint

use core::sync::atomic::{AtomicBool, Ordering};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::events::EventSeverity;
use crate::json::{escape_json, parse_json, JsonValue};
use crate::mcp::{handle_mcp_request, run_virtual_commissioning_scenario};
use crate::project_store::{
    append_tag_to_toml, list_and_read_files_json, load_hardware_json, save_hardware_from_json,
    save_project_file, validate_all_project_files,
};
use crate::supervisory::SupervisoryPlane;

const WORKBENCH_HTML: &str = include_str!("workbench/index.html");
const WORKBENCH_CSS: &str = include_str!("workbench/workbench.css");
const WORKBENCH_JS: &str = include_str!("workbench/workbench.js");

pub fn spawn_http_server(
    bind_addr: &str,
    plane: Arc<SupervisoryPlane>,
    stop_flag: Arc<AtomicBool>,
) -> io::Result<thread::JoinHandle<()>> {
    let listener = TcpListener::bind(bind_addr)?;
    listener.set_nonblocking(true)?;

    thread::Builder::new()
        .name("plc-http-hmi".into())
        .spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let p = Arc::clone(&plane);
                        let _ = handle_connection(stream, &p);
                    }
                    Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(15));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        })
}

fn handle_connection(mut stream: TcpStream, plane: &SupervisoryPlane) -> io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");

    let mut content_length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            break;
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0).min(64 * 1024);
            }
        }
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }
    let body_str = String::from_utf8_lossy(&body);

    match (method, path) {
        ("OPTIONS", _) => write_response(&mut stream, 204, "text/plain", "", None),
        ("HEAD", "/") | ("HEAD", "/index.html") => {
            write_response(&mut stream, 200, "text/html; charset=utf-8", "", None)
        }
        ("GET", "/") | ("GET", "/index.html") => write_response(
            &mut stream,
            200,
            "text/html; charset=utf-8",
            WORKBENCH_HTML,
            None,
        ),
        ("GET", "/workbench.css") => write_response(
            &mut stream,
            200,
            "text/css; charset=utf-8",
            WORKBENCH_CSS,
            None,
        ),
        ("GET", "/workbench.js") => write_response(
            &mut stream,
            200,
            "application/javascript; charset=utf-8",
            WORKBENCH_JS,
            None,
        ),
        ("GET", "/api/project") => {
            let json = plane.project_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("GET", "/api/hardware") => {
            let json = load_hardware_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("POST", "/api/hardware") => {
            let parsed = match parse_json(&body_str) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&e));
                    return write_response(&mut stream, 400, "application/json", &msg, None);
                }
            };
            match save_hardware_from_json(&parsed) {
                Ok((msg, hw_json)) => {
                    let cyc = plane.latest_telemetry().cycle;
                    plane.record_event(cyc, EventSeverity::Info, "Hardware", &msg);
                    let resp = format!(
                        "{{\"ok\":true,\"message\":\"{}\",\"hardware\":{}}}",
                        escape_json(&msg),
                        hw_json
                    );
                    write_response(&mut stream, 200, "application/json", &resp, None)
                }
                Err(err) => {
                    let resp = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err));
                    write_response(&mut stream, 400, "application/json", &resp, None)
                }
            }
        }
        ("GET", "/api/project/files") => {
            let json = list_and_read_files_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("POST", "/api/project/files") => {
            let parsed = match parse_json(&body_str) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&e));
                    return write_response(&mut stream, 400, "application/json", &msg, None);
                }
            };
            let name = parsed.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let content = parsed.get("content").and_then(|v| v.as_str()).unwrap_or("");
            match save_project_file(name, content) {
                Ok(msg) => {
                    let cyc = plane.latest_telemetry().cycle;
                    plane.record_event(cyc, EventSeverity::Info, "Project", &msg);
                    let resp = format!("{{\"ok\":true,\"message\":\"{}\"}}", escape_json(&msg));
                    write_response(&mut stream, 200, "application/json", &resp, None)
                }
                Err(err) => {
                    let resp = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err));
                    write_response(&mut stream, 400, "application/json", &resp, None)
                }
            }
        }
        ("POST", "/api/project/tags") => {
            let parsed = match parse_json(&body_str) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&e));
                    return write_response(&mut stream, 400, "application/json", &msg, None);
                }
            };
            let name = parsed.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let addr = parsed.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let dtype = parsed
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("BOOL");
            let safety = matches!(parsed.get("safety"), Some(JsonValue::Bool(true)));
            let comment = parsed.get("comment").and_then(|v| v.as_str()).unwrap_or("");
            match append_tag_to_toml(name, addr, dtype, safety, comment) {
                Ok(msg) => {
                    let cyc = plane.latest_telemetry().cycle;
                    plane.record_event(cyc, EventSeverity::Info, "Tags", &msg);
                    let resp = format!("{{\"ok\":true,\"message\":\"{}\"}}", escape_json(&msg));
                    write_response(&mut stream, 200, "application/json", &resp, None)
                }
                Err(err) => {
                    let resp = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err));
                    write_response(&mut stream, 400, "application/json", &resp, None)
                }
            }
        }
        ("POST", "/api/vm/compile") => {
            let src = match parse_json(&body_str) {
                Ok(v) => v
                    .get("source")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                Err(e) => {
                    let msg = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&e));
                    return write_response(&mut stream, 400, "application/json", &msg, None);
                }
            };
            match plc_lang::compile(&src) {
                Ok(out) => {
                    let resp = format!(
                        "{{\"ok\":true,\"ops\":{},\"symbols\":{},\"crc32\":\"0x{:08X}\",\"max_steps\":{}}}",
                        out.program.len,
                        out.symbols.len(),
                        out.program.crc32,
                        out.program.max_steps_per_scan
                    );
                    write_response(&mut stream, 200, "application/json", &resp, None)
                }
                Err(errors) => {
                    let resp = format!(
                        "{{\"ok\":false,\"error\":\"{}\"}}",
                        escape_json(&errors[0].to_string())
                    );
                    write_response(&mut stream, 400, "application/json", &resp, None)
                }
            }
        }
        ("GET", "/api/plc/upload") => {
            let cyc = plane.latest_telemetry().cycle;
            plane.record_event(
                cyc,
                EventSeverity::Info,
                "Upload",
                "Uploaded active project bundle from PLC",
            );
            let json = plane.upload_bundle_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("POST", "/api/plc/hot-reload") => {
            let source_opt = parse_json(&body_str).ok().and_then(|v| {
                v.get("program_toml")
                    .and_then(|s| s.as_str())
                    .map(str::to_string)
            });
            match plane.hot_reload_program(source_opt.as_deref()) {
                Ok(resp) => write_response(&mut stream, 200, "application/json", &resp, None),
                Err(err) => {
                    let resp = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err));
                    write_response(&mut stream, 400, "application/json", &resp, None)
                }
            }
        }
        ("POST", "/api/project/download") => {
            let check = match validate_all_project_files() {
                Ok(m) => m,
                Err(err) => {
                    let resp = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err));
                    return write_response(&mut stream, 400, "application/json", &resp, None);
                }
            };
            match run_virtual_commissioning_scenario("all") {
                Ok(twin_json) => match plane.hot_reload_program(None) {
                    Ok(hr_json) => {
                        let cyc = plane.latest_telemetry().cycle;
                        plane.record_event(
                            cyc,
                            EventSeverity::Info,
                            "Download",
                            &format!("Downloaded & hot-reloaded verified project ({check})"),
                        );
                        let resp = format!(
                            "{{\"ok\":true,\"message\":\"Project verified & hot-reloaded ({})\",\"hot_reload\":{hr_json},\"twin\":{twin_json}}}",
                            escape_json(&check)
                        );
                        write_response(&mut stream, 200, "application/json", &resp, None)
                    }
                    Err(err) => {
                        let resp = format!(
                            "{{\"ok\":false,\"error\":\"Hot-reload validation failed: {}\"}}",
                            escape_json(&err)
                        );
                        write_response(&mut stream, 400, "application/json", &resp, None)
                    }
                },
                Err(err) => {
                    let resp = format!(
                        "{{\"ok\":false,\"error\":\"Digital Twin safety gate blocked download: {}\"}}",
                        escape_json(&err)
                    );
                    write_response(&mut stream, 409, "application/json", &resp, None)
                }
            }
        }
        ("GET", "/api/events") => {
            let json = plane.events_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("GET", "/api/telemetry") => {
            let json = plane.telemetry_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("GET", "/api/tags") => {
            let json = plane.tags_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("GET", "/api/logic") => {
            let json = plane.logic_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("GET", "/api/diagnostics") => {
            let json = plane.diagnostics_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("GET", "/api/forces") => {
            let json = plane.forces_json();
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("POST", "/api/forces") => {
            let parsed = match parse_json(&body_str) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!(
                        "{{\"ok\":false,\"error\":\"invalid JSON: {}\"}}",
                        escape_json(&e)
                    );
                    return write_response(&mut stream, 400, "application/json", &msg, None);
                }
            };
            if matches!(parsed.get("clear_all"), Some(JsonValue::Bool(true))) {
                let msg = plane.clear_all_forces();
                let resp = format!("{{\"ok\":true,\"message\":\"{}\"}}", escape_json(&msg));
                return write_response(&mut stream, 200, "application/json", &resp, None);
            }
            let target = parsed.get("target").and_then(|v| v.as_str()).unwrap_or("");
            let index = parsed.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let bit = parsed.get("bit").and_then(|v| v.as_u64()).map(|b| b as u8);
            let forced = match parsed.get("forced") {
                Some(JsonValue::Bool(b)) => *b,
                _ => true,
            };
            let value = parsed
                .get("value")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .round() as i32;

            match plane.set_force(target, index, bit, forced, value) {
                Ok(msg) => {
                    let resp = format!("{{\"ok\":true,\"message\":\"{}\"}}", escape_json(&msg));
                    write_response(&mut stream, 200, "application/json", &resp, None)
                }
                Err(err) => {
                    let resp = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err));
                    write_response(&mut stream, 400, "application/json", &resp, None)
                }
            }
        }
        ("GET", "/api/trace") => {
            let json = plane.trace_json(256);
            write_response(&mut stream, 200, "application/json", &json, None)
        }
        ("GET", "/api/trace.csv") => {
            let csv = plane.trace_csv();
            write_response(
                &mut stream,
                200,
                "text/csv; charset=utf-8",
                &csv,
                Some("Content-Disposition: attachment; filename=\"plc_trace_1khz.csv\"\r\n"),
            )
        }
        ("GET", "/metrics") => {
            let metrics = plane.prometheus_metrics();
            write_response(
                &mut stream,
                200,
                "text/plain; version=0.0.4; charset=utf-8",
                &metrics,
                None,
            )
        }
        ("POST", "/api/command") => {
            let parsed = match parse_json(&body_str) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!(
                        "{{\"ok\":false,\"error\":\"invalid JSON: {}\"}}",
                        escape_json(&e)
                    );
                    return write_response(&mut stream, 400, "application/json", &msg, None);
                }
            };
            let cmd = parsed
                .get("cmd")
                .or_else(|| parsed.get("command"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let val = parsed.get("value").and_then(|v| v.as_f64());

            match plane.execute_command(cmd, val) {
                Ok(msg) => {
                    let resp = format!("{{\"ok\":true,\"message\":\"{}\"}}", escape_json(&msg));
                    write_response(&mut stream, 200, "application/json", &resp, None)
                }
                Err(err) => {
                    let resp = format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err));
                    write_response(&mut stream, 409, "application/json", &resp, None)
                }
            }
        }
        ("POST", "/api/verify") => {
            let scenario = parse_json(&body_str)
                .ok()
                .and_then(|v| v.get("scenario").and_then(|s| s.as_str()).map(String::from))
                .unwrap_or_else(|| "all".to_string());
            match run_virtual_commissioning_scenario(&scenario) {
                Ok(report) => write_response(&mut stream, 200, "application/json", &report, None),
                Err(err) => {
                    let resp = format!("{{\"passed\":false,\"error\":\"{}\"}}", escape_json(&err));
                    write_response(&mut stream, 500, "application/json", &resp, None)
                }
            }
        }
        ("POST", "/mcp") => match handle_mcp_request(plane, body_str.trim()) {
            Some(resp) => write_response(&mut stream, 200, "application/json", &resp, None),
            None => write_response(&mut stream, 202, "application/json", "", None),
        },
        _ => write_response(
            &mut stream,
            404,
            "application/json",
            "{\"error\":\"not found\"}",
            None,
        ),
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &str,
    extra_header: Option<&str>,
) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Internal Server Error",
    };
    let bytes = body.as_bytes();
    let extra = extra_header.unwrap_or("");
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{extra}Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, HEAD, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nConnection: close\r\n\r\n",
        bytes.len()
    )?;
    stream.write_all(bytes)?;
    stream.flush()
}
