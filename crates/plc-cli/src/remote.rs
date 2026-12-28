//! The commands that talk to a PLC.

pub mod show;

use plc_project::Address;
use plc_vm::{Elementary, Plain, TypeDef, Value as PlcValue};
use serde_json::{json, Value};

use crate::args::Remote;
use crate::client::{segment, Plc};
use crate::output::Outcome;

/// Most variables in one answer of the PLC.
const PAGE: usize = 10_000;

pub fn run(command: Remote) -> Outcome {
    match command {
        Remote::Status(plc) => read(&Plc::new(&plc.url), "/api/status", show::status),
        Remote::Vars { prefix, plc } => variables(&Plc::new(&plc.url), prefix.as_deref()),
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
    let value = match type_of(ty) {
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
    match plc.put_json(&path, &json!({ "value": value })) {
        Ok(()) => Outcome::ok()
            .text(format!("{name} = {}", show::word(&value)))
            .field("data", json!({ "name": name, "type": ty, "value": value })),
        Err(e) => Outcome::failed(e),
    }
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
