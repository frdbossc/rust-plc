//! The commands that talk to a PLC.

mod show;

use plc_project::Address;
use serde_json::{json, Value};

use crate::args::Remote;
use crate::client::{segment, Plc};
use crate::output::Outcome;

pub fn run(command: Remote) -> Outcome {
    match command {
        Remote::Status(plc) => read(&Plc::new(&plc.url), "/api/status", show::status),
        Remote::Vars(plc) => read(&Plc::new(&plc.url), "/api/variables", show::variables),
        Remote::Io(plc) => read(&Plc::new(&plc.url), "/api/io", show::io),
        Remote::Events(plc) => read(&Plc::new(&plc.url), "/api/events", show::events),
        Remote::Set { name, value, plc } => set(&Plc::new(&plc.url), &name, &value),
        Remote::Start(plc) => mode(&Plc::new(&plc.url), "start"),
        Remote::Stop(plc) => mode(&Plc::new(&plc.url), "stop"),
        Remote::Reset(plc) => mode(&Plc::new(&plc.url), "reset"),
        Remote::Force {
            address,
            value,
            plc,
        } => force(&Plc::new(&plc.url), address, &value),
        Remote::Unforce { address, plc, .. } => unforce(&Plc::new(&plc.url), address),
        Remote::Trace { csv, rearm, plc } => trace(&Plc::new(&plc.url), csv, rearm),
    }
}

fn read(plc: &Plc, path: &str, show: fn(&Value) -> String) -> Outcome {
    match plc.get(path) {
        Ok(data) => Outcome::ok().text(show(&data)).field("data", data),
        Err(e) => Outcome::failed(e),
    }
}

/// An action: sends it to a PLC, which accepts it or gives the reason why not.
fn change(plc: &Plc, send: impl FnOnce() -> Result<(), String>, line: String) -> Outcome {
    match plc.status().and_then(|_| send()) {
        Ok(()) => Outcome::ok().text(line),
        Err(e) => Outcome::failed(e),
    }
}

fn mode(plc: &Plc, command: &str) -> Outcome {
    let send = || plc.post_json("/api/command", &json!({ "command": command }));
    change(plc, send, format!("ok: {command}"))
}

fn set(plc: &Plc, name: &str, text: &str) -> Outcome {
    let variables = match plc.status().and_then(|_| plc.get("/api/variables")) {
        Ok(variables) => variables,
        Err(e) => return Outcome::failed(e),
    };
    let found = variables.as_array().into_iter().flatten().find_map(|v| {
        let known = v["name"].as_str()?;
        let ty = v["type"].as_str()?;
        known.eq_ignore_ascii_case(name).then_some((known, ty))
    });
    let Some((name, ty)) = found else {
        return Outcome::failed(format!("the PLC has no variable \"{name}\""));
    };
    let value = match ty {
        "BOOL" => boolean(text).map(Value::from),
        "INT" => text.parse::<i32>().ok().map(Value::from),
        // JSON has no NaN or infinity.
        "REAL" => text
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Value::from),
        _ => None,
    };
    let Some(value) = value else {
        return Outcome::failed(format!("{name} is {ty}, \"{text}\" is not a {ty} value"));
    };
    let path = format!("/api/variables/{}", segment(name));
    let result = plc.put_json(&path, &json!({ "value": value }));
    match result {
        Ok(()) => Outcome::ok()
            .text(format!("{name} = {value}"))
            .field("data", json!({ "name": name, "type": ty, "value": value })),
        Err(e) => Outcome::failed(e),
    }
}

fn boolean(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

/// The API wants an address without `%`.
fn force_path(address: Address) -> String {
    let text = address.to_string();
    format!("/api/forces/{}", segment(text.trim_start_matches('%')))
}

fn force(plc: &Plc, address: Address, text: &str) -> Outcome {
    let is_bit = matches!(address, Address::Di { .. } | Address::Dq { .. });
    let value = if is_bit {
        boolean(text).map(Value::from)
    } else {
        text.parse::<i32>().ok().map(Value::from)
    };
    let Some(value) = value else {
        let wanted = if is_bit {
            "true, false, 1 or 0"
        } else {
            "a whole number"
        };
        return Outcome::usage(format!("{address} takes {wanted}, not \"{text}\""));
    };
    let send = || plc.put_json(&force_path(address), &json!({ "value": value }));
    change(plc, send, format!("{address} forced to {value}"))
}

/// Without an address: all forces.
fn unforce(plc: &Plc, address: Option<Address>) -> Outcome {
    match address {
        Some(address) => change(
            plc,
            || plc.delete(&force_path(address)),
            format!("force on {address} removed"),
        ),
        None => change(
            plc,
            || plc.delete("/api/forces"),
            "all forces removed".to_string(),
        ),
    }
}

fn trace(plc: &Plc, csv: bool, rearm: bool) -> Outcome {
    if rearm {
        let send = || plc.post_empty("/api/trace/rearm");
        return change(plc, send, "trace is recording again".to_string());
    }
    if !csv {
        return read(plc, "/api/trace", show::trace);
    }
    match plc.get_text("/api/trace.csv") {
        Ok(text) => Outcome::ok()
            .text(&text)
            .field("data", json!({ "csv": text })),
        Err(e) => Outcome::failed(e),
    }
}
