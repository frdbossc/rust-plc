//! The commands that talk to a PLC.

mod alarms;
pub mod show;

use plc_project::Address;
use plc_vm::{Elementary, Plain, TypeDef, Value as PlcValue};
use serde_json::{json, Value};

use crate::args::Remote;
use crate::client::{segment, Plc, Status};
use crate::output::Outcome;
use crate::watch;

/// Most variables in one answer of the PLC.
const PAGE: usize = 10_000;

pub fn run(command: Remote) -> Outcome {
    match command {
        Remote::Status(plc) => read(&Plc::new(&plc.url), "/api/status", show::status),
        Remote::Vars { prefix, plc } => variables(&Plc::new(&plc.url), prefix.as_deref()),
        Remote::Io(plc) => read(&Plc::new(&plc.url), "/api/io", show::io),
        Remote::Events(plc) => read(&Plc::new(&plc.url), "/api/events", show::events),
        Remote::Alarms { all, history, plc } => alarms::list(&Plc::new(&plc.url), all, history),
        Remote::Ack { name, plc, .. } => alarms::acknowledge(&Plc::new(&plc.url), name.as_deref()),
        Remote::Set { name, value, plc } => set(&Plc::new(&plc.url), &name, &value),
        Remote::Start(plc) => mode(&Plc::new(&plc.url), "start", watch::some_scans),
        Remote::Stop(plc) => mode(&Plc::new(&plc.url), "stop", watch::for_outputs_off),
        Remote::Reset(plc) => mode(&Plc::new(&plc.url), "reset", watch::for_bus),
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

/// `result` waits for what the command leads to, because the PLC only says that it took it.
fn mode(plc: &Plc, command: &str, result: fn(&Plc) -> Result<Status, String>) -> Outcome {
    let send = |_| plc.post_json("/api/command", &json!({ "command": command }));
    let after = match plc.status().and_then(send).and_then(|()| result(plc)) {
        Ok(status) => status,
        Err(e) => return Outcome::failed(e),
    };
    let outcome = Outcome::ok()
        .field("state", &after.state)
        .field("fault", &after.fault);
    let state = &after.state;
    match (command, state.as_str()) {
        ("start" | "reset", "FAULT") => {
            let fault = after.fault_text();
            outcome.fail(format!(
                "after the {command} the PLC went to FAULT: {fault}"
            ))
        }
        ("start", "STOP" | "STARTING") => {
            outcome.fail(format!("after the start the PLC is in {state}"))
        }
        _ => outcome.text(format!("ok: {command}, the PLC is in {state}")),
    }
}

/// All of them, or as many as the PLC gives at once.
fn variables(plc: &Plc, prefix: Option<&str>) -> Outcome {
    let prefix = segment(prefix.unwrap_or_default());
    let path = format!("/api/variables?limit={PAGE}&prefix={prefix}");
    read(plc, &path, show::variables)
}

fn set(plc: &Plc, name: &str, text: &str) -> Outcome {
    let path = format!("/api/variables/{}", segment(name));
    let variable = match plc.status().and_then(|_| plc.get(&path)) {
        Ok(variable) => variable,
        Err(e) => return Outcome::failed(e),
    };
    let (Some(name), Some(ty)) = (variable["name"].as_str(), variable["type"].as_str()) else {
        return Outcome::failed("the PLC did not answer with a variable");
    };
    let known = type_of(ty);
    let is_enumeration = known.is_none();
    let value = match known {
        Some(known) => match value_of(&known, text) {
            Some(value) => value,
            None => {
                let wanted = known.wanted();
                let message = format!("{name} is {ty} and takes {wanted}, not \"{text}\"");
                return Outcome::failed(message);
            }
        },
        // An enumeration. The PLC knows its values.
        None => text.into(),
    };
    let sent = plc.put_json(&path, &json!({ "value": value }));
    let now = match sent.and_then(|()| plc.get(&path)) {
        Ok(variable) => variable["value"].clone(),
        Err(e) => return Outcome::failed(e),
    };
    let mut outcome = Outcome::ok()
        .text(format!("{name} = {}", show::word(&now)))
        .field(
            "data",
            json!({ "name": name, "type": ty, "value": now, "sent": value }),
        );
    // Not an error: a counter goes on, and a program takes a command back when it has seen it.
    let is_same = match (value.as_str(), now.as_str()) {
        // The PLC gives the name of the value as it is declared.
        (Some(value), Some(now)) if is_enumeration => value.eq_ignore_ascii_case(now),
        _ => value == now,
    };
    if !is_same {
        let value = show::word(&value);
        outcome.note(&format!(
            "warning: the PLC took {value}, but the program has written {name} since"
        ));
    }
    outcome
}

/// The type with this name in the API. `None` for an enumeration.
fn type_of(name: &str) -> Option<TypeDef> {
    let is_it = |ty: &&Elementary| ty.name() == name;
    let elementary = Elementary::ALL.iter().find(is_it);
    let text = || {
        let max = name.strip_prefix("STRING[")?.strip_suffix(']')?;
        Some(TypeDef::Text {
            max: max.parse().ok()?,
        })
    };
    elementary.map(|ty| TypeDef::Elementary(*ty)).or_else(text)
}

/// What somebody typed as a value of this type, in the form of the API.
fn value_of(ty: &TypeDef, text: &str) -> Option<Value> {
    let plain = match ty {
        TypeDef::Elementary(Elementary::Bool) => Plain::Bool(boolean(text)?),
        TypeDef::Elementary(Elementary::Real | Elementary::Lreal) => {
            Plain::Real(text.parse().ok()?)
        }
        TypeDef::Elementary(Elementary::Time) | TypeDef::Text { .. } => Plain::Text(text.into()),
        _ => Plain::Integer(text.parse().ok()?),
    };
    Some(match PlcValue::from_plain(ty, &plain)?.to_plain(ty) {
        Plain::Bool(value) => value.into(),
        Plain::Integer(value) => i64::try_from(value).ok()?.into(),
        Plain::Real(value) => value.into(),
        Plain::Text(value) => value.into(),
        Plain::Nothing => return None,
    })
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
    let ty = TypeDef::Elementary(match address.size() {
        1 => Elementary::Bool,
        2 => Elementary::Int,
        _ => Elementary::Dint,
    });
    let Some(value) = value_of(&ty, text) else {
        let wanted = ty.wanted();
        return Outcome::usage(format!("{address} takes {wanted}, not \"{text}\""));
    };
    let send = |_| plc.put_json(&force_path(address), &json!({ "value": value }));
    let status = match plc.status().and_then(send).and_then(|()| plc.status()) {
        Ok(status) => status,
        Err(e) => return Outcome::failed(e),
    };
    let state = &status.state;
    let mut outcome = Outcome::ok()
        .text(format!("{address} forced to {value}"))
        .field("state", state);
    if !address.is_input() && !status.is_in("RUN") {
        outcome.note(&format!(
            "warning: the PLC is in {state}, so {address} stays off until it is in RUN"
        ));
    }
    outcome
}

/// Without an address: all forces.
fn unforce(plc: &Plc, address: Option<Address>) -> Outcome {
    let forces = match plc.status().and_then(|_| plc.get("/api/forces")) {
        Ok(forces) => forces,
        Err(e) => return Outcome::failed(e),
    };
    let forces = forces.as_array().map_or(&[][..], Vec::as_slice);
    let (path, count, text) = match address {
        Some(address) => {
            let is_it = |force: &&Value| {
                let text = force["address"].as_str();
                text.and_then(|text| text.parse().ok()) == Some(address)
            };
            let count = forces.iter().filter(is_it).count();
            let text = format!("force on {address} removed");
            (force_path(address), count, text)
        }
        None => {
            let text = format!("all forces removed: {}", forces.len());
            ("/api/forces".to_string(), forces.len(), text)
        }
    };
    match (plc.delete(&path), count, address) {
        (Err(e), ..) => Outcome::failed(e),
        (Ok(()), 0, Some(address)) => Outcome::ok().text(format!("{address} was not forced")),
        (Ok(()), ..) => Outcome::ok().text(text),
    }
}

fn trace(plc: &Plc, csv: bool, rearm: bool) -> Outcome {
    if rearm {
        let sent = plc
            .status()
            .and_then(|_| plc.post_empty("/api/trace/rearm"));
        return match sent {
            Ok(()) => Outcome::ok().text("trace is recording again"),
            Err(e) => Outcome::failed(e),
        };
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
