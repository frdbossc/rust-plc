//! The tools: name, description, JSON Schema of the arguments, and the call.

use base64::prelude::{Engine, BASE64_STANDARD};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value as Json};

use crate::service::{
    Result as ServiceResult, Service, DEFAULT_HISTORY, DEFAULT_PAGE, LARGEST_PAGE,
};

/// Samples of a trace when the agent doesn't say how many. All of them are a lot of text.
const TRACE_SAMPLES: usize = 50;

const ADDRESS: &str = "%IXb.n or %QXb.n (byte and bit 0 to 7), %IW64 to %IW78 or %QW64 to %QW78 (every second byte), %ID80, %ID84, %ID88 or %ID92 (encoders); the % is optional";
const PATH: &str = "Full path with the PROGRAM, such as Main.Count, Main.Delay.ET or Main.Motors[2].Speed. Upper and lower case are the same";
const VALUE: &str = "true or false for BOOL, a number for integers, bit strings and reals, text for STRING, for TIME such as T#1m30s, and for an enumeration the name of the value";

pub fn list() -> Json {
    let tool = |name: &str, read_only: bool, text: &str, properties: Json, required: &[&str]| {
        json!({
            "name": name,
            "description": text,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
            "annotations": { "readOnlyHint": read_only },
        })
    };
    let read = |name, text| tool(name, true, text, json!({}), &[]);
    let value = json!({
        "type": ["boolean", "number", "string"],
        "description": VALUE,
    });
    let path = json!({ "type": "string", "description": PATH });
    let address = json!({ "type": "string", "description": ADDRESS });
    json!([
        read(
            "plc_status",
            "State (STARTING, STOP, RUN or FAULT), fault, recovery, scan timing, program and fieldbus"
        ),
        tool(
            "plc_variables",
            true,
            "The variables of the program with type and value, and how many there are in total",
            json!({
                "prefix": {
                    "type": "string",
                    "description": "Only this variable and what is inside it, such as Main.Motors",
                },
                "offset": { "type": "integer", "minimum": 0 },
                "limit": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": LARGEST_PAGE,
                    "description": "1000 when left out",
                },
            }),
            &[],
        ),
        tool(
            "plc_write_variable",
            false,
            "Writes a variable of the program. The program may write it again in the next scan",
            json!({ "name": path, "value": value }),
            &["name", "value"],
        ),
        tool(
            "plc_alarms",
            true,
            "The alarms that are active or that nobody has acknowledged yet, the newest first",
            json!({
                "all": {
                    "type": "boolean",
                    "description": "true: every alarm of the program, in the order of the variables",
                },
                "history": {
                    "type": "boolean",
                    "description": "true: the last changes instead: came, gone, acknowledged or \
removed, the newest first. Not together with all or offset",
                },
                "offset": { "type": "integer", "minimum": 0 },
                "limit": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": LARGEST_PAGE,
                    "description": "1000 when left out. For the history 100, and 1000 at most",
                },
            }),
            &[],
        ),
        tool(
            "plc_acknowledge",
            false,
            "Tells the PLC that a person has seen an alarm. Do it only when that is so. The answer \
             has the alarms that were waiting",
            json!({
                "name": path,
                "all": {
                    "type": "boolean",
                    "description": "true, and no name: all alarms that are waiting",
                },
            }),
            &[],
        ),
        read(
            "plc_io",
            "The process image, with forces applied. Bit n of byte b in di is %IXb.n"
        ),
        tool(
            "plc_set_inputs",
            false,
            "Sets simulated inputs. They stay until they are set again. Only with the simulator",
            json!({ "inputs": {
                "type": "object",
                "description": "Address to value, such as {\"%IX0.0\": true, \"%IW64\": 5}",
                "additionalProperties": { "type": ["boolean", "integer"] },
            } }),
            &["inputs"],
        ),
        read("plc_tags", "The tags of the project with their value"),
        read("plc_hardware", "The rack of the project"),
        read("plc_forces", "The forced points"),
        tool(
            "plc_force",
            false,
            "Forces an input or output to a value until it is removed. It counts for outputs \
             only in RUN, and in FAULT an output can't be forced",
            json!({ "address": address, "value": {
                "type": ["boolean", "integer"],
                "description": "true or false for IX and QX, a whole number for the others",
            } }),
            &["address", "value"],
        ),
        tool(
            "plc_unforce",
            false,
            "Removes the force on one address, or all forces when address is left out",
            json!({ "address": address }),
            &[],
        ),
        tool(
            "plc_command",
            false,
            "start (from STOP), stop (from RUN, STARTING or FAULT: turns all outputs off, also those \
             of safe_outputs that stay on after a program error; FAULT stays) or reset \
             (from FAULT, goes to STOP and starts the fieldbus first when it is stopped)",
            json!({ "command": { "type": "string", "enum": ["start", "stop", "reset"] } }),
            &["command"],
        ),
        tool(
            "plc_change_program",
            false,
            "Online change to a compiled program. Variables with the same path and type keep their value, also running timers. The answer says how many are kept, and which are new, lost or have another type",
            json!({
                "plcb_base64": {
                    "type": "string",
                    "description": "Content of build/program.plcb in base64, of a file up to 750 KB. \
Use `plcctl deploy` or PUT /api/program for a larger one",
                },
                "only_plan": {
                    "type": "boolean",
                    "description": "true: only tell what would happen, and change nothing",
                },
            }),
            &["plcb_base64"],
        ),
        tool(
            "plc_trace",
            true,
            "The process image of the last scans, oldest first. It holds still after a fault",
            json!({ "samples": {
                "type": "integer",
                "minimum": 1,
                "description": "How many of the newest samples, 50 when left out",
            } }),
            &[],
        ),
        tool(
            "plc_rearm_trace",
            false,
            "Starts an empty trace",
            json!({}),
            &[]
        ),
        read("plc_events", "The event log, newest last"),
    ])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteVariable {
    name: String,
    value: Json,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetInputs {
    inputs: Map<String, Json>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Force {
    address: String,
    value: Json,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unforce {
    address: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    command: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AlarmPart {
    #[serde(default)]
    all: bool,
    #[serde(default)]
    history: bool,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Acknowledge {
    name: Option<String>,
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeProgram {
    plcb_base64: String,
    #[serde(default)]
    only_plan: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trace {
    samples: Option<usize>,
}

/// `None` when there is no such tool.
pub fn call(service: &Service, name: &str, arguments: &Json) -> Option<Result<Json, String>> {
    Some(match name {
        "plc_status" => read(arguments, || service.status()),
        "plc_variables" => variables(service, arguments),
        "plc_write_variable" => change(arguments, |a: WriteVariable| {
            service.write_variable(&a.name, &a.value)
        }),
        "plc_alarms" => alarms(service, arguments),
        "plc_acknowledge" => acknowledge(service, arguments),
        "plc_io" => read_or_fail(arguments, || service.io()),
        "plc_set_inputs" => change(arguments, |a: SetInputs| service.set_inputs(&a.inputs)),
        "plc_tags" => read_or_fail(arguments, || service.tags()),
        "plc_hardware" => read(arguments, || service.hardware()),
        "plc_forces" => read(arguments, || service.forces()),
        "plc_force" => change(arguments, |a: Force| service.force(&a.address, &a.value)),
        "plc_unforce" => change(arguments, |a: Unforce| {
            service.unforce(a.address.as_deref())
        }),
        "plc_command" => change(arguments, |a: Command| service.command(&a.command)),
        "plc_change_program" => change_program(service, arguments),
        "plc_trace" => trace(service, arguments),
        "plc_rearm_trace" => change(arguments, |_: Nothing| service.rearm_trace()),
        "plc_events" => read(arguments, || service.events()),
        _ => return None,
    })
}

fn parse<T: DeserializeOwned>(arguments: &Json) -> Result<T, String> {
    T::deserialize(arguments).map_err(|e| format!("wrong arguments: {e}"))
}

fn to_json(value: impl Serialize) -> Result<Json, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

fn read<T: Serialize>(arguments: &Json, get: impl FnOnce() -> T) -> Result<Json, String> {
    let Nothing {} = parse(arguments)?;
    to_json(get())
}

fn read_or_fail<T: Serialize>(
    arguments: &Json,
    get: impl FnOnce() -> ServiceResult<T>,
) -> Result<Json, String> {
    let Nothing {} = parse(arguments)?;
    allowed(get())
}

fn change<A: DeserializeOwned>(
    arguments: &Json,
    act: impl FnOnce(A) -> ServiceResult<()>,
) -> Result<Json, String> {
    act(parse(arguments)?).map_err(|e| e.text().to_string())?;
    Ok(json!("ok"))
}

fn change_program(service: &Service, arguments: &Json) -> Result<Json, String> {
    let ChangeProgram {
        plcb_base64,
        only_plan,
    } = parse(arguments)?;
    let plcb = BASE64_STANDARD
        .decode(plcb_base64)
        .map_err(|e| format!("plcb_base64 is not base64: {e}"))?;
    allowed(service.begin_upload().and_then(|upload| match only_plan {
        true => service.plan_change(&upload, &plcb),
        false => service.change_program(&upload, &plcb),
    }))
}

fn allowed(result: ServiceResult<impl Serialize>) -> Result<Json, String> {
    to_json(result.map_err(|e| e.text().to_string())?)
}

fn variables(service: &Service, arguments: &Json) -> Result<Json, String> {
    let part: Part = parse(arguments)?;
    let limit = part.limit.unwrap_or(DEFAULT_PAGE);
    allowed(service.variables(&part.prefix, part.offset, limit))
}

fn alarms(service: &Service, arguments: &Json) -> Result<Json, String> {
    let AlarmPart {
        all,
        history,
        offset,
        limit,
    } = parse(arguments)?;
    match history {
        true if all || offset > 0 => {
            Err("wrong arguments: history does not go together with all or offset".to_string())
        }
        true => allowed(service.alarm_history(limit.unwrap_or(DEFAULT_HISTORY))),
        false => allowed(service.alarms(all, offset, limit.unwrap_or(DEFAULT_PAGE))),
    }
}

fn acknowledge(service: &Service, arguments: &Json) -> Result<Json, String> {
    let Acknowledge { name, all } = parse(arguments)?;
    match (name, all) {
        (Some(name), false) => allowed(service.acknowledge(Some(&name))),
        (None, true) => allowed(service.acknowledge(None)),
        // Not everything because a name was forgotten.
        _ => Err("wrong arguments: give either a name, or all as true".to_string()),
    }
}

fn trace(service: &Service, arguments: &Json) -> Result<Json, String> {
    let Trace { samples } = parse(arguments)?;
    let mut trace = service.trace();
    let extra = trace
        .samples
        .len()
        .saturating_sub(samples.unwrap_or(TRACE_SAMPLES));
    trace.samples.drain(..extra);
    to_json(trace)
}
