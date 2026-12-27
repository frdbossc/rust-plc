//! Every route of the HTTP API in `docs/design/phase-1.md`, against a running PLC.

mod common;

use common::{compile, send, Plc, Project, OFF, SOURCE};
use plc_runtime::bus::BusKind;
use serde_json::{json, Value as Json};

fn keys(object: &Json) -> Vec<&str> {
    let mut keys: Vec<&str> = object
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

#[test]
fn read_routes_have_the_fields_of_the_contract() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    plc.set_inputs(json!({ "%IX0.0": true, "%IW1": 7 }));

    let status = plc.get("/api/status");
    assert_eq!(
        keys(&status),
        [
            "active_forces",
            "cycle",
            "fault",
            "fieldbus",
            "lost_frames",
            "name",
            "outputs_off",
            "period_us",
            "program",
            "recovery",
            "state",
            "timing",
            "uptime_s"
        ]
    );
    assert_eq!(status["name"], "Test_PLC");
    assert_eq!(status["state"], "RUN");
    assert_eq!(status["fault"], Json::Null);
    assert_eq!(status["outputs_off"], false);
    assert_eq!(status["period_us"], 5000);
    assert_eq!(status["fieldbus"], "sim");
    let program = &status["program"];
    assert_eq!(keys(program), ["crc", "layout_symbols", "ops"]);
    let artifact = compile(SOURCE);
    assert_eq!(program["crc"], artifact.program.crc32);
    assert_eq!(program["ops"], artifact.program.len);
    assert_eq!(program["layout_symbols"], 3);
    assert_eq!(
        keys(&status["timing"]),
        [
            "avg_exec_us",
            "max_exec_us",
            "max_jitter_us",
            "overruns",
            "p99_jitter_us"
        ]
    );

    assert_eq!(
        plc.get("/api/variables"),
        json!([
            { "name": "Count", "type": "INT", "value": 0, "retain": true },
            { "name": "Level", "type": "REAL", "value": 3.5, "retain": false },
            { "name": "Enable", "type": "BOOL", "value": false, "retain": false },
        ])
    );
    assert_eq!(
        plc.get("/api/io"),
        json!({
            "di": [1, 0, 0, 0, 0, 0, 0, 0],
            "dq": [1, 0, 0, 0, 0, 0, 0, 0],
            "ai": [0, 7, 0, 0, 0, 0, 0, 0],
            "aq": [0, 8, 0, 0, 0, 0, 0, 0],
            "encoders": [0, 0, 0, 0],
        })
    );
    // A tag without an address has the value of the variable with its name, or null.
    assert_eq!(
        plc.get("/api/tags"),
        json!([
            { "name": "Lamp.On", "address": "%QX0.0", "type": "BOOL", "safety": false,
              "comment": "A lamp", "value": true },
            { "name": "count", "address": "", "type": "INT", "safety": false,
              "comment": "", "value": 0 },
            { "name": "Unused", "address": "", "type": "REAL", "safety": true,
              "comment": "", "value": null },
        ])
    );
    let hardware = plc.get("/api/hardware");
    assert_eq!(hardware.as_array().unwrap().len(), 2);
    assert_eq!(
        hardware[1],
        json!({ "slot": 1, "module": "EL1008", "part_number": "", "role": "Digital input",
                "address_range": "", "description": "" })
    );
    assert_eq!(plc.get("/api/forces"), json!([]));

    let events = plc.get("/api/events");
    let events = events.as_array().unwrap();
    assert_eq!(
        keys(&events[0]),
        ["cycle", "message", "seq", "severity", "source", "unix_ms"]
    );
    assert!(events
        .windows(2)
        .all(|w| w[0]["seq"].as_u64() < w[1]["seq"].as_u64()));

    let trace = plc.wait_for("/api/trace", |t| {
        t["samples"].as_array().is_some_and(|s| s.len() > 1)
    });
    assert_eq!(keys(&trace), ["frozen", "samples", "trigger_cycle"]);
    assert_eq!(trace["frozen"], false);
    assert_eq!(trace["trigger_cycle"], Json::Null);
    let first = &trace["samples"][0];
    assert_eq!(
        keys(first),
        [
            "ai",
            "aq",
            "cycle",
            "di",
            "dq",
            "exec_us",
            "fault_code",
            "wakeup_jitter_us"
        ]
    );
    assert!(first["cycle"].as_u64() < trace["samples"][1]["cycle"].as_u64());
    assert!(plc.runtime.shutdown());
}

#[test]
fn text_routes_and_the_page() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    for (path, content_type, part) in [
        ("/", "text/html", "<title>"),
        ("/workbench.css", "text/css", "{"),
        ("/workbench.js", "text/javascript", "function"),
        ("/metrics", "text/plain", "plc_running 1\n"),
    ] {
        let answer = plc.call("GET", path, b"");
        answer.ok();
        assert!(answer
            .headers
            .contains(&format!("content-type: {content_type}")));
        assert!(answer.headers.contains("cache-control: no-store"));
        assert!(!answer.headers.contains("access-control-allow"));
        assert!(answer.text.contains(part), "{path}");
    }

    plc.wait_for("/api/trace", |t| !t["samples"][0].is_null());
    let csv = plc.call("GET", "/api/trace.csv", b"");
    csv.ok();
    assert!(csv.headers.contains("content-type: text/csv"));
    let mut lines = csv.text.lines();
    let columns = lines.next().unwrap();
    assert!(columns.starts_with("cycle,di0,di1,"));
    assert!(columns.ends_with(",aq7,fault_code,wakeup_jitter_us,exec_us"));
    let count = |line: &str| line.split(',').count();
    assert_eq!(count(columns), 36);
    assert_eq!(count(lines.next().unwrap()), 36);
}

#[test]
fn an_input_changes_an_output() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    assert_eq!(plc.get("/api/io")["dq"][0], 0);
    // A change waits for the scan, so what follows sees it.
    plc.set_inputs(json!({ "%IX0.0": true, "%ENC0": -100 }));
    let io = plc.get("/api/io");
    assert_eq!(io["dq"][0], 1);
    assert_eq!(io["aq"][2], -100);
    plc.set_inputs(json!({ "ix0.0": false }));
    let io = plc.get("/api/io");
    assert_eq!(io["dq"][0], 0);
    assert_eq!(io["encoders"][0], -100, "other inputs stay");
}

#[test]
fn simulated_inputs_are_all_set_or_none() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let set = |body: Json| plc.put("/api/sim/inputs", body);
    let text = set(json!({ "%IW1": 9, "%QX0.0": true })).refused(400);
    assert!(text.contains("%QX0.0 is not an input"), "{text}");
    set(json!({ "%IW1": 9, "%IX0.0": 1 })).refused(400);
    set(json!({ "%IW1": 9, "%IW8": 1 })).refused(404);
    set(json!([1])).refused(400);
    assert_eq!(plc.get("/api/io")["ai"][1], 0);
}

#[test]
fn a_variable_takes_a_value_of_its_type_only() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let set = |name: &str, value: Json| {
        plc.put(&format!("/api/variables/{name}"), json!({ "value": value }))
    };
    set("Enable", json!(true)).ok();
    assert_eq!(plc.variable("Enable"), true);
    set("COUNT", json!(41)).ok();
    assert_eq!(plc.variable("Count"), 41);
    // The program writes this one in every scan.
    set("Level", json!(3)).ok();
    assert_eq!(plc.variable("Level"), 0.0);

    set("Enable", json!(1)).refused(400);
    set("Count", json!(1.5)).refused(400);
    set("Count", json!(3_000_000_000u32)).refused(400);
    set("Level", json!(null)).refused(400);
    let text = set("Nothing", json!(1)).refused(404);
    assert!(text.contains("\"Nothing\""), "{text}");
    let text = plc.put("/api/variables/Count", json!({})).refused(400);
    assert!(text.contains("\"value\""), "{text}");
}

#[test]
fn commands_follow_the_state() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    plc.set_inputs(json!({ "%IX0.0": true, "%IX0.1": true }));
    assert_eq!(plc.variable("Count"), 1);

    let text = plc.command("start").refused(409);
    assert!(text.contains("RUN"), "{text}");
    plc.command("reset").refused(409);
    plc.command("stop").ok();
    assert_eq!(plc.state(), "STOP");
    let io = plc.get("/api/io");
    assert_eq!(io["dq"][0], 0, "outputs are off in STOP");
    assert_eq!(io["aq"][1], 0);
    assert_eq!(io["di"][0], 3, "inputs still update");
    plc.command("stop").refused(409);
    plc.command("reset").refused(409);

    // The program doesn't run in STOP, and variables keep their value.
    plc.set_inputs(json!({ "%IX0.1": false }));
    plc.set_inputs(json!({ "%IX0.1": true }));
    assert_eq!(plc.variable("Count"), 1);
    plc.command("start").ok();
    assert_eq!(plc.state(), "RUN");
    assert_eq!(plc.variable("Count"), 1);
    assert_eq!(plc.get("/api/io")["dq"][0], 1);

    plc.command("jump").refused(400);
    plc.post("/api/command", json!({ "cmd": "stop" }))
        .refused(400);
    assert!(plc.has_event("INFO", "stop"));
}

#[test]
fn a_plc_can_start_in_stop() {
    let project = Project::new(SOURCE);
    let mut options = project.options();
    options.start = plc_runtime::state::State::Stop;
    let plc = Plc::start(options);
    plc.set_inputs(json!({ "%IX0.0": true }));
    assert_eq!(plc.state(), "STOP");
    assert_eq!(plc.get("/api/io")["dq"][0], 0);
    plc.command("start").ok();
    assert_eq!(plc.get("/api/io")["dq"][0], 1);
}

#[test]
fn forces_apply_in_run_and_leave_nothing_behind() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let force = |address: &str, value: Json| {
        plc.put(&format!("/api/forces/{address}"), json!({ "value": value }))
    };
    force("IX0.0", json!(true)).ok();
    force("QX1.3", json!(true)).ok();
    force("%25iw1", json!(-5)).ok(); // "%iw1" in a URL
    force("QW1", json!(700)).ok();
    force("ENC0", json!(12)).ok();
    assert_eq!(
        plc.get("/api/forces"),
        json!([
            { "address": "IX0.0", "value": true },
            { "address": "QX1.3", "value": true },
            { "address": "IW1", "value": -5 },
            { "address": "QW1", "value": 700 },
            { "address": "ENC0", "value": 12 },
        ])
    );
    assert_eq!(plc.get("/api/status")["active_forces"], 5);
    let io = plc.get("/api/io");
    assert_eq!(io["di"][0], 1);
    assert_eq!(io["dq"], json!([1, 8, 0, 0, 0, 0, 0, 0]));
    assert_eq!(io["ai"][1], -5);
    assert_eq!(
        io["aq"],
        json!([0, 700, 12, 0, 0, 0, 0, 0]),
        "the program sees forced inputs"
    );

    plc.command("stop").ok();
    let io = plc.get("/api/io");
    assert_eq!(io["dq"], json!(OFF), "forced outputs are off in STOP");
    assert_eq!(io["aq"], json!(OFF));
    assert_eq!(io["di"][0], 1, "forced inputs stay");
    plc.command("start").ok();
    assert_eq!(plc.get("/api/io")["dq"][1], 8);

    plc.call("DELETE", "/api/forces/QX1.3", b"").ok();
    plc.call("DELETE", "/api/forces/QX1.3", b"").ok();
    let io = plc.get("/api/io");
    assert_eq!(io["dq"], json!([1, 0, 0, 0, 0, 0, 0, 0]));
    assert_eq!(plc.get("/api/status")["active_forces"], 4);

    plc.call("DELETE", "/api/forces", b"").ok();
    assert_eq!(plc.get("/api/forces"), json!([]));
    let io = plc.get("/api/io");
    assert_eq!(io["dq"], json!(OFF));
    assert_eq!(io["aq"], json!([0, 1, 0, 0, 0, 0, 0, 0]));

    force("IW9", json!(1)).refused(404);
    force("Count", json!(1)).refused(404);
    force("IX0.0", json!(1)).refused(400);
    force("IW0", json!(true)).refused(400);
    plc.call("DELETE", "/api/forces/QX9.9", b"").refused(404);
    assert!(plc.has_event("WARN", "%QX1.3 is forced to true"));
}

#[test]
fn other_web_pages_are_refused() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let at = plc.address;
    let own_host = format!("Host: {at}");
    let own_origin = format!("Origin: http://{at}");
    let stop = br#"{"command": "stop"}"#;
    let foreign: [&[&str]; 5] = [
        &["Host: evil.example"],
        // DNS rebinding: the name of the site has the address of this PC.
        &[
            "Host: evil.example:8080",
            "Origin: http://evil.example:8080",
        ],
        &[&own_host, "Origin: http://evil.example"],
        &[&own_host, "Origin: null"],
        &[],
    ];
    for headers in foreign {
        send(at, "POST", "/api/command", headers, stop).refused(403);
        send(at, "POST", "/mcp", headers, b"{}").refused(403);
        send(at, "GET", "/", headers, b"").refused(403);
        send(at, "GET", "/nothing", headers, b"").refused(403);
    }
    assert_eq!(plc.state(), "RUN");
    send(at, "POST", "/api/command", &[&own_host, &own_origin], stop).ok();
    assert_eq!(plc.state(), "STOP");
    let localhost = format!("Host: localhost:{}", at.port());
    send(at, "GET", "/api/status", &[&localhost], b"").ok();
}

#[test]
fn every_error_is_json() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let text = plc.call("GET", "/api/nothing", b"").refused(404);
    assert!(text.contains("/api/nothing"), "{text}");
    let answer = plc.call("DELETE", "/api/status", b"");
    assert!(answer.headers.contains("allow: get"));
    let text = answer.refused(405);
    assert!(text.contains("DELETE /api/status"), "{text}");
    plc.call("GET", "/mcp", b"").refused(405);
    plc.call("POST", "/api/forces/IX0.0", b"").refused(405);
    for body in [&b"{"[..], b"", b"[]", b"\"stop\"", b"\xff\xfe"] {
        plc.call("POST", "/api/command", body).refused(400);
        plc.call("PUT", "/api/variables/Count", body).refused(400);
        plc.call("PUT", "/api/forces/IX0.0", body).refused(400);
        plc.call("PUT", "/api/sim/inputs", body).refused(400);
    }
    // A name that is not UTF-8 after decoding.
    plc.call("PUT", "/api/variables/%ff", b"{\"value\": 1}")
        .refused(400);
    // Deep nesting must not overflow a stack.
    let deep = "[".repeat(500_000);
    plc.call("PUT", "/api/sim/inputs", deep.as_bytes())
        .refused(400);
    assert_eq!(plc.state(), "RUN");
}

#[test]
fn a_body_has_at_most_one_mebibyte() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    const LIMIT: usize = 1024 * 1024;
    plc.call("PUT", "/api/program", &vec![0; LIMIT])
        .refused(422);
    plc.call("PUT", "/api/program", &vec![0; LIMIT + 1])
        .refused(413);
    assert_eq!(plc.state(), "RUN");
}

#[test]
fn a_port_in_use_is_a_warning_and_the_plc_runs() {
    let project = Project::new(SOURCE);
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut options = project.options();
    options.http = Some(taken.local_addr().unwrap().to_string());
    let runtime = plc_runtime::Runtime::start(options).unwrap();
    assert_eq!(runtime.http_address(), None);
    let service = runtime.service();
    service.command("stop").unwrap(); // the scan answers
    let events = serde_json::to_value(service.events()).unwrap();
    assert!(common::has_event(&events, "WARN", "cannot serve HTTP on"));
    assert!(runtime.shutdown());
}

#[test]
fn the_rack_is_checked_with_the_simulator_too() {
    let project = Project::new(SOURCE);
    let machine = common::MACHINE.replace("EL1008", "EL9999");
    project.write("machine.toml", machine.as_bytes());
    let error = plc_runtime::Runtime::start(project.options())
        .err()
        .unwrap();
    assert!(
        error.contains("slot 1: module \"EL9999\" is not known"),
        "{error}"
    );
}

#[test]
fn the_project_chooses_the_fieldbus_and_the_options_can_override_it() {
    let project = Project::new(SOURCE);
    let machine = common::MACHINE.replace("[plc]", "[plc]\nfieldbus = \"ethercat\"");
    project.write("machine.toml", machine.as_bytes());
    let mut options = project.options();
    options.bus.kind = None;
    let error = plc_runtime::Runtime::start(options.clone()).err().unwrap();
    // Which text depends on the build; both name the fieldbus of the project.
    assert!(error.contains("EtherCAT"), "{error}");
    options.bus.kind = Some(BusKind::Sim);
    let plc = Plc::start(options);
    assert_eq!(plc.get("/api/status")["fieldbus"], "sim");
}

#[test]
fn mcp_over_http() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let answer = plc.post(
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "plc_set_inputs", "arguments": { "inputs": { "%IX0.0": true } } } }),
    );
    answer.ok();
    assert_eq!(answer.json()["result"]["isError"], false);
    assert_eq!(plc.get("/api/io")["dq"][0], 1);

    let note = plc.post(
        "/mcp",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    );
    assert_eq!((note.status, note.text.as_str()), (202, ""));
    let bad = plc.call("POST", "/mcp", b"{");
    assert_eq!(bad.json()["error"]["code"], -32700);
}
