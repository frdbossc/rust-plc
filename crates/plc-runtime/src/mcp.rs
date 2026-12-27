//! MCP: the functions of [`Service`] as tools for agents, over JSON-RPC 2.0.
//!
//! `POST /mcp` and `--mcp-stdio` both use [`handle`].

mod tools;

use std::io::{self, BufRead, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde_json::{json, Value as Json};

use crate::service::Service;

/// Newest first.
const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

/// Each entry may wait for a few scans.
const MAX_BATCH: usize = 50;

struct RpcError {
    code: i32,
    message: String,
}

fn rpc_error(code: i32, message: impl Into<String>) -> RpcError {
    RpcError {
        code,
        message: message.into(),
    }
}

/// Answers one message, or a batch of them. `None` when there is nothing to answer. A batch ends
/// early when `client_has_gone`.
pub fn handle(
    service: &Service,
    message: &[u8],
    client_has_gone: impl Fn() -> bool,
) -> Option<Json> {
    match serde_json::from_slice(message) {
        Err(e) => Some(answer(
            Json::Null,
            Err(rpc_error(PARSE_ERROR, format!("not JSON: {e}"))),
        )),
        // Version 2025-03-26 has batches.
        Ok(Json::Array(batch)) if batch.len() > MAX_BATCH => {
            let text = format!("a batch has {MAX_BATCH} messages at most. Nothing was done");
            Some(answer(Json::Null, Err(rpc_error(INVALID_REQUEST, text))))
        }
        Ok(Json::Array(batch)) if !batch.is_empty() => {
            let answers: Vec<Json> = batch
                .iter()
                .take_while(|_| !client_has_gone())
                .filter_map(|m| single(service, m))
                .collect();
            (!answers.is_empty()).then_some(Json::Array(answers))
        }
        Ok(message) => single(service, &message),
    }
}

/// Whether this is one call that stops the PLC.
pub fn is_stop(message: &[u8]) -> bool {
    serde_json::from_slice::<Json>(message).is_ok_and(|message| {
        let params = &message["params"];
        message["method"] == "tools/call"
            && params["name"] == "plc_command"
            && params["arguments"]["command"] == "stop"
    })
}

fn single(service: &Service, message: &Json) -> Option<Json> {
    let id = message.get("id");
    let id_ok = id.is_none_or(|id| id.is_string() || id.is_number());
    let method = message.get("method").and_then(Json::as_str);
    let is_response = message.get("result").is_some() || message.get("error").is_some();
    if method.is_none() && is_response {
        return None; // we never ask anything, so this answers nothing
    }
    let (Some(method), true, true) = (method, id_ok, message["jsonrpc"] == "2.0") else {
        let id = id.filter(|_| id_ok).cloned().unwrap_or_default();
        let error = rpc_error(INVALID_REQUEST, "not a JSON-RPC 2.0 request");
        return Some(answer(id, Err(error)));
    };
    let id = id?.clone(); // without an ID it is a notification
    let params = &message["params"];
    let result =
        catch_unwind(AssertUnwindSafe(|| call(service, method, params))).unwrap_or_else(|_| {
            let text = "internal error in this request. The PLC goes on";
            Err(rpc_error(INTERNAL_ERROR, text))
        });
    Some(answer(id, result))
}

fn answer(id: Json, result: Result<Json, RpcError>) -> Json {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(e) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": e.code, "message": e.message },
        }),
    }
}

fn call(service: &Service, method: &str, params: &Json) -> Result<Json, RpcError> {
    match method {
        "initialize" => {
            let asked = params["protocolVersion"]
                .as_str()
                .ok_or_else(|| rpc_error(INVALID_PARAMS, "protocolVersion is missing"))?;
            let version = PROTOCOL_VERSIONS
                .into_iter()
                .find(|v| *v == asked)
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "plc-runtime", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "A running PLC. Start with plc_status. Changes act on real outputs \
                                 unless fieldbus is \"sim\".",
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools::list() })),
        "tools/call" => {
            let name = params["name"]
                .as_str()
                .ok_or_else(|| rpc_error(INVALID_PARAMS, "name is missing"))?;
            let empty = json!({});
            let arguments = params.get("arguments").unwrap_or(&empty);
            let result = tools::call(service, name, arguments)
                .ok_or_else(|| rpc_error(INVALID_PARAMS, format!("unknown tool {name:?}")))?;
            // An error of a tool is for the agent to read, so it is a normal result.
            let (text, is_error) = match result {
                Ok(value) => (value.to_string(), false),
                Err(text) => (text, true),
            };
            Ok(json!({
                "content": [{ "type": "text", "text": text }],
                "isError": is_error,
            }))
        }
        _ => Err(rpc_error(
            METHOD_NOT_FOUND,
            format!("unknown method {method:?}"),
        )),
    }
}

/// One message per line, until the input closes.
pub fn serve(service: &Service, input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    for line in input.split(b'\n') {
        let line = line?;
        if line.trim_ascii().is_empty() {
            continue;
        }
        if let Some(answer) = handle(service, &line, || false) {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
