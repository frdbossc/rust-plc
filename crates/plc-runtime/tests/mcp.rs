//! MCP: the protocol, and each tool on a running PLC.

mod common;

use base64::prelude::{Engine, BASE64_STANDARD};
use common::{compile, Project, SOURCE};
use plc_runtime::mcp;
use plc_runtime::service::Service;
use serde_json::{json, Value as Json};

fn ask(service: &Service, message: Json) -> Option<Json> {
    mcp::handle(service, message.to_string().as_bytes(), || false)
}

fn error_code(answer: Option<Json>) -> Json {
    let answer = answer.unwrap();
    assert!(answer["error"]["message"].is_string());
    assert!(answer.get("result").is_none());
    answer["error"]["code"].clone()
}

/// The text and whether it is an error.
fn tool(service: &Service, name: &str, arguments: Json) -> (String, bool) {
    let answer = ask(
        service,
        json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/call",
                "params": { "name": name, "arguments": arguments } }),
    )
    .unwrap();
    assert_eq!(answer["id"], "a");
    let result = &answer["result"];
    assert_eq!(result["content"][0]["type"], "text", "{answer}");
    let text = result["content"][0]["text"].as_str().unwrap();
    (text.to_string(), result["isError"].as_bool().unwrap())
}

#[track_caller]
fn ok(service: &Service, name: &str, arguments: Json) -> Json {
    let (text, is_error) = tool(service, name, arguments);
    assert!(!is_error, "{name}: {text}");
    serde_json::from_str(&text).unwrap()
}

#[track_caller]
fn fails(service: &Service, name: &str, arguments: Json) -> String {
    let (text, is_error) = tool(service, name, arguments);
    assert!(is_error, "{name}: {text}");
    text
}

#[test]
fn the_protocol() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let service = plc.runtime.service();
    let request = |method: &str, params: Json| {
        ask(
            service,
            json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }),
        )
    };

    for (asked, given) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-06-18", "2025-06-18"),
        ("1999-01-01", "2025-11-25"),
    ] {
        let answer = request("initialize", json!({ "protocolVersion": asked })).unwrap();
        assert_eq!(answer["jsonrpc"], "2.0");
        assert_eq!(answer["id"], 7);
        assert_eq!(answer["result"]["protocolVersion"], given);
        assert!(answer["result"]["capabilities"]["tools"].is_object());
        assert_eq!(answer["result"]["serverInfo"]["name"], "plc-runtime");
    }
    assert_eq!(request("ping", json!({})).unwrap()["result"], json!({}));
    let list = request("tools/list", json!({})).unwrap();
    assert!(list["result"]["tools"][0]["inputSchema"].is_object());

    assert_eq!(error_code(request("initialize", json!({}))), -32602);
    assert_eq!(error_code(request("resources/list", json!({}))), -32601);
    let unknown = json!({ "name": "plc_explode" });
    assert_eq!(error_code(request("tools/call", unknown)), -32602);
    assert_eq!(error_code(request("tools/call", json!({}))), -32602);
    assert_eq!(error_code(mcp::handle(service, b"{", || false)), -32700);
    for wrong in [
        json!({ "id": 1, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "id": 1 }),
        json!({ "jsonrpc": "2.0", "id": {}, "method": "ping" }),
        json!([]),
        json!("ping"),
    ] {
        assert_eq!(error_code(ask(service, wrong)), -32600);
    }

    // Notifications and answers get no answer.
    for silent in [
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 1, "result": {} }),
    ] {
        assert_eq!(ask(service, silent), None);
    }
    let batch = json!([
        { "jsonrpc": "2.0", "method": "notifications/initialized" },
        { "jsonrpc": "2.0", "id": 1, "method": "ping" },
    ]);
    let answer = ask(service, batch).unwrap();
    assert_eq!(answer, json!([{ "jsonrpc": "2.0", "id": 1, "result": {} }]));
}

#[test]
fn every_tool() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let service = plc.runtime.service();
    let none = json!({});

    assert_eq!(ok(service, "plc_status", none.clone())["state"], "RUN");
    let inputs = json!({ "inputs": { "%IX0.0": true, "%IW66": 5 } });
    ok(service, "plc_set_inputs", inputs);
    assert_eq!(ok(service, "plc_io", none.clone())["dq"][0], 1);
    ok(
        service,
        "plc_write_variable",
        json!({ "name": "Main.Count", "value": 3 }),
    );
    let all = ok(service, "plc_variables", none.clone());
    assert_eq!(
        (&all["total"], &all["variables"][5]["value"]),
        (&json!(10), &json!(3))
    );
    let part = json!({ "prefix": "Main.Edge", "offset": 1, "limit": 5 });
    let part = ok(service, "plc_variables", part);
    assert_eq!(part["variables"][0]["name"], "Main.Edge.Q");
    fails(service, "plc_variables", json!({ "prefix": "Nope" }));
    assert_eq!(ok(service, "plc_tags", none.clone())[0]["value"], true);
    assert_eq!(
        ok(service, "plc_hardware", none.clone())[1]["module"],
        "EL1008"
    );

    ok(
        service,
        "plc_force",
        json!({ "address": "%QX2.0", "value": true }),
    );
    ok(
        service,
        "plc_force",
        json!({ "address": "IW64", "value": 9 }),
    );
    assert_eq!(
        ok(service, "plc_forces", none.clone())[0]["address"],
        "QX2.0"
    );
    ok(service, "plc_unforce", json!({ "address": "QX2.0" }));
    assert_eq!(
        ok(service, "plc_forces", none.clone())[0]["address"],
        "IW64"
    );
    ok(service, "plc_unforce", none.clone());
    assert_eq!(ok(service, "plc_forces", none.clone()), json!([]));

    ok(service, "plc_command", json!({ "command": "stop" }));
    let text = fails(service, "plc_command", json!({ "command": "stop" }));
    assert!(text.contains("STOP"), "{text}");
    ok(service, "plc_command", json!({ "command": "start" }));

    let changed = compile(&SOURCE.replace("+ 1;", "+ 2;"));
    let plcb = BASE64_STANDARD.encode(changed.encode());
    let plan = json!({ "plcb_base64": plcb, "only_plan": true });
    let plan = ok(service, "plc_change_program", plan);
    let status = ok(service, "plc_status", none.clone());
    assert_ne!(status["program"]["crc"], changed.program.id);
    let plcb = json!({ "plcb_base64": plcb });
    let report = ok(service, "plc_change_program", plcb);
    assert_eq!((&report, &report["kept"]), (&plan, &json!(5)));
    let status = ok(service, "plc_status", none.clone());
    assert_eq!(status["program"]["crc"], changed.program.id);
    fails(service, "plc_change_program", json!({ "plcb_base64": "?" }));
    fails(
        service,
        "plc_change_program",
        json!({ "plcb_base64": "AAAA" }),
    );

    ok(service, "plc_rearm_trace", none.clone());
    plc.wait_for("/api/trace", |t| t["samples"].as_array().unwrap().len() > 3);
    let trace = ok(service, "plc_trace", json!({ "samples": 2 }));
    assert_eq!(trace["samples"].as_array().unwrap().len(), 2);
    assert_eq!(trace["frozen"], false);
    let events = ok(service, "plc_events", none.clone());
    assert!(events[0]["message"].is_string());

    // Wrong arguments are for the agent to read.
    fails(
        service,
        "plc_write_variable",
        json!({ "name": "Main.Count" }),
    );
    fails(service, "plc_status", json!({ "verbose": true }));
    fails(
        service,
        "plc_force",
        json!({ "address": "IX9.9", "value": true }),
    );
    fails(
        service,
        "plc_set_inputs",
        json!({ "inputs": { "%IX0.0": 1 } }),
    );
}
