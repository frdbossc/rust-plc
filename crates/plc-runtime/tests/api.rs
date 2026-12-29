//! Every route of the HTTP API in `docs/design/phase-1.md`, against a running PLC.

mod common;

use std::time::Duration;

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
    plc.set_inputs(json!({ "%IX0.0": true, "%IW66": 7 }));

    let status = plc.get("/api/status");
    assert_eq!(
        keys(&status),
        [
            "active_forces",
            "alarms",
            "change",
            "cycle",
            "fault",
            "fieldbus",
            "full_slice_us",
            "lost_frames",
            "name",
            "outputs_off",
            "period_us",
            "program",
            "recovery",
            "safe_outputs",
            "state",
            "tasks",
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
    assert_eq!(program["crc"], artifact.program.id);
    assert_eq!(program["ops"], artifact.program.code.len());
    assert_eq!(program["layout_symbols"], 10);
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

    let variable = |name: &str, ty: &str, value: Json, retain: bool| json!({ "name": name, "type": ty, "value": value, "retain": retain });
    assert_eq!(
        plc.get("/api/variables"),
        json!({ "total": 10, "variables": [
            variable("Main.Lamp", "BOOL", json!(true), false),
            variable("Main.Raw", "INT", json!(7), false),
            variable("Main.Position", "DINT", json!(0), false),
            variable("Main.Level", "INT", json!(8), false),
            variable("Main.Follow", "INT", json!(0), false),
            variable("Main.Count", "INT", json!(0), true),
            variable("Main.Half", "REAL", json!(3.5), false),
            variable("Main.Enable", "BOOL", json!(false), false),
            variable("Main.Edge.CLK", "BOOL", json!(false), false),
            variable("Main.Edge.Q", "BOOL", json!(false), false),
        ] })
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
              "comment": "A lamp", "value": true, "quality": "good" },
            { "name": "main.count", "address": "", "type": "INT", "safety": false,
              "comment": "", "value": 0, "quality": "good" },
            { "name": "Unused", "address": "", "type": "REAL", "safety": true,
              "comment": "", "value": null, "quality": "bad" },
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
            "tasks_run",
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
        // No other page can show this one in a frame.
        assert!(answer.headers.contains("frame-ancestors 'none'"));
        assert!(answer.text.contains(part), "{path}");
    }

    plc.wait_for("/api/trace", |t| !t["samples"][0].is_null());
    let csv = plc.call("GET", "/api/trace.csv", b"");
    csv.ok();
    assert!(csv.headers.contains("content-type: text/csv"));
    let mut lines = csv.text.lines();
    let columns = lines.next().unwrap();
    assert!(columns.starts_with("cycle,di0,di1,"));
    assert!(columns.ends_with(",aq7,fault_code,wakeup_jitter_us,exec_us,tasks_run"));
    let count = |line: &str| line.split(',').count();
    assert_eq!(count(columns), 37);
    assert_eq!(count(lines.next().unwrap()), 37);
}

#[test]
fn an_input_changes_an_output() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    assert_eq!(plc.get("/api/io")["dq"][0], 0);
    // A change waits for the scan, so what follows sees it.
    plc.set_inputs(json!({ "%IX0.0": true, "%ID80": -100 }));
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
    let text = set(json!({ "%IW66": 9, "%QX0.0": true })).refused(400);
    assert!(text.contains("%QX0.0 is not an input"), "{text}");
    set(json!({ "%IW66": 9, "%IX0.0": 1 })).refused(400);
    let text = set(json!({ "%IW66": 9, "%IW64": 32768 })).refused(400);
    assert!(text.contains("from -32768 to 32767"), "{text}");
    let text = set(json!({ "%IW66": 9, "%IW1": 1 })).refused(404);
    assert!(text.contains("channel 1 is %IW66 now"), "{text}");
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
    set("Main.Enable", json!(true)).ok();
    assert_eq!(plc.variable("Main.Enable"), true);
    set("MAIN.COUNT", json!(41)).ok();
    assert_eq!(plc.variable("main.count"), 41);
    assert_eq!(
        plc.get("/api/variables/main.count"),
        json!({ "name": "Main.Count", "type": "INT", "value": 41, "retain": true })
    );
    // The program writes this one in every scan.
    set("Main.Half", json!(3)).ok();
    assert_eq!(plc.variable("Main.Half"), 0.0);

    set("Main.Enable", json!(1)).refused(400);
    set("Main.Count", json!(1.5)).refused(400);
    set("Main.Count", json!(40_000)).refused(400);
    set("Main.Half", json!(null)).refused(400);
    set("Main.Edge", json!(1)).refused(400);
    let text = set("Main.Level", json!(1)).refused(409);
    assert!(text.contains("has an address"), "{text}");
    let text = set("Count", json!(1)).refused(404);
    assert!(text.contains("but there is Main.Count"), "{text}");
    let text = plc.put("/api/variables/Main.Count", json!({})).refused(400);
    assert!(text.contains("\"value\""), "{text}");
    // What the PLC doesn't know may be a mistake.
    for path in ["/api/variables/Main.Count", "/api/forces/IX0.0"] {
        let text = plc
            .put(path, json!({ "value": 1, "force": true }))
            .refused(400);
        assert!(text.contains("has \"force\", and only"), "{text}");
    }
    let body = json!({ "command": "stop", "when": "later" });
    plc.post("/api/command", body).refused(400);
}

#[test]
fn the_list_of_variables_comes_in_parts() {
    let source =
        "VAR a : ARRAY[1..3, 0..1] OF INT; b : ARRAY[1..5000] OF TON; END_VAR a[2, 1] := 7;";
    let project = Project::new(source);
    let plc = project.start();
    let get = |query: &str| plc.get(&format!("/api/variables{query}"));
    let names = |page: &Json| -> Vec<String> {
        let list = page["variables"].as_array().unwrap().iter();
        list.map(|v| v["name"].as_str().unwrap().to_string())
            .collect()
    };
    let all = get("");
    assert_eq!(all["total"], 20_006);
    assert_eq!(names(&all).len(), 1_000);
    assert_eq!(names(&get("?limit=10000")).len(), 10_000);
    let page = get("?prefix=main.A&offset=2&limit=2");
    assert_eq!(page["total"], 6);
    assert_eq!(names(&page), ["Main.a[2,0]", "Main.a[2,1]"]);
    assert_eq!(page["variables"][1]["value"], 7);
    let last = get("?offset=20005");
    assert_eq!(names(&last), ["Main.b[5000].ET"]);
    assert_eq!(last["variables"][0]["value"], "T#0s");
    // Brackets and commas may stand in a URL as they are, or encoded.
    for path in ["Main.a[2,1]", "Main.a%5B2%2C1%5D"] {
        assert_eq!(plc.variable(path), 7, "{path}");
    }
    for (query, status) in [
        ("?limit=10001", 400),
        ("?limit=-1", 400),
        ("?count=5", 400),
        ("?prefix=Main.c", 404),
        ("/Main.a", 400),
        ("/Main.a[4,0]", 404),
    ] {
        let path = format!("/api/variables{query}");
        plc.call("GET", &path, b"").refused(status);
    }
}

#[test]
fn values_of_every_type_go_in_and_out() {
    let source = "
TYPE Step : (Idle, Busy := 5); END_TYPE
PROGRAM Main
VAR
    Mode : Step;
    Pause : TIME := T#1.5s;
    Name : STRING[5] := 'é';
    Big : ULINT := 18446744073709551615;
    Flags : WORD := 16#FFFF;
    Exact : LREAL := 0.1;
    Short : REAL := 0.1;
    Odd : REAL;
END_VAR
    IF Odd = 0.0 THEN Odd := 1.0 / Odd; END_IF;
END_PROGRAM";
    let project = Project::new(source);
    let plc = project.start();
    let expected = [
        ("Mode", "Step", json!("Idle"), json!("busy"), json!("Busy")),
        (
            "Pause",
            "TIME",
            json!("T#1s500ms"),
            json!("T#-90m"),
            json!("T#-1h30m"),
        ),
        ("Name", "STRING[5]", json!("é"), json!("a'$"), json!("a'$")),
        (
            "Big",
            "ULINT",
            json!("18446744073709551615"),
            json!(7),
            json!("7"),
        ),
        ("Flags", "WORD", json!(65_535), json!(1), json!(1)),
        ("Exact", "LREAL", json!(0.1), json!(1e300), json!(1e300)),
        ("Short", "REAL", json!(0.1), json!(0.3), json!(0.3)),
        ("Odd", "REAL", Json::Null, json!(2), json!(2.0)),
    ];
    for (name, ty, before, written, after) in expected {
        let path = format!("/api/variables/Main.{name}");
        let shown = plc.get(&path);
        assert_eq!((&shown["type"], &shown["value"]), (&json!(ty), &before));
        plc.put(&path, json!({ "value": written })).ok();
        assert_eq!(plc.get(&path)["value"], after, "{name}");
    }
    let refused = |name: &str, value: Json| {
        let path = format!("/api/variables/Main.{name}");
        plc.put(&path, json!({ "value": value })).refused(400)
    };
    let text = refused("Mode", json!("Stopped"));
    assert!(text.contains("one of Idle, Busy"), "{text}");
    refused("Mode", json!(5));
    refused("Pause", json!(5));
    refused("Name", json!("123456"));
    refused("Name", json!("€"));
    refused("Flags", json!(65_536));
    refused("Exact", Json::Null);
}

/// The program writes both in the same scan.
#[test]
fn tags_are_from_one_scan_and_show_what_is_forced() {
    let project = Project::new(
        "VAR Level AT %QW64 : INT; Copy : INT; END_VAR Copy := Level + 1; Level := Copy;",
    );
    let tag = |name: &str, address: &str| {
        format!("[[tags]]\nname = \"{name}\"\naddress = \"{address}\"\ntype = \"INT\"\n")
    };
    let tags = [
        tag("Out", "%QW64"),
        tag("Main.Copy", ""),
        tag("In", "%IW66"),
    ]
    .concat();
    project.write("tags.toml", tags.as_bytes());
    project.set_period_us(
        &std::fs::read_to_string(project.path().join("src/main.st")).unwrap(),
        250,
    );
    let mut options = project.options();
    options.period = Some(Duration::from_micros(250));
    let plc = Plc::start(options);
    let values = || {
        let tags = plc.get("/api/tags");
        [0, 1, 2].map(|n| tags[n]["value"].as_i64().unwrap())
    };
    for _ in 0..500 {
        let [out, copy, _] = values();
        assert_eq!(out, copy);
    }
    for (address, value) in [("QW64", -7), ("IW66", 9)] {
        let path = format!("/api/forces/{address}");
        plc.put(&path, json!({ "value": value })).ok();
    }
    let [out, copy, input] = values();
    assert_eq!((out, input), (-7, 9));
    assert_ne!(copy, -7);
    // Outside RUN all outputs are off, also when they are forced.
    plc.command("stop").ok();
    assert_eq!((values()[0], values()[2]), (0, 9));
}

#[test]
fn old_values_are_not_shown_as_new_ones() {
    let project = Project::new(SOURCE);
    let pause = project.path().join("pause");
    let file = pause.clone();
    let runtime = plc_runtime::Runtime::start_with(project.options(), |bus| {
        Box::new(common::PausingBus::new(
            bus,
            file,
            Duration::from_millis(2_500),
        ))
    })
    .unwrap();
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    plc.wait_for("/api/status", |s| s["state"] == "RUN");
    plc.get("/api/io");
    project.write("pause", b"");
    let start = std::time::Instant::now();
    let refused = loop {
        let answer = plc.call("GET", "/api/io", b"");
        if answer.status != 200 {
            break answer.refused(503);
        }
        assert!(start.elapsed() < common::DEADLINE);
    };
    assert!(
        refused.contains("the scan has not answered for 1."),
        "{refused}"
    );
    plc.wait_for("/api/status", |s| s["state"] == "RUN");
    let start = std::time::Instant::now();
    while plc.call("GET", "/api/io", b"").status != 200 {
        assert!(start.elapsed() < common::DEADLINE);
    }
}

#[test]
fn commands_follow_the_state() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    plc.set_inputs(json!({ "%IX0.0": true, "%IX0.1": true }));
    assert_eq!(plc.variable("Main.Count"), 1);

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
    assert_eq!(plc.variable("Main.Count"), 1);
    plc.command("start").ok();
    assert_eq!(plc.state(), "RUN");
    assert_eq!(plc.variable("Main.Count"), 1);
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
    force("%25iw66", json!(-5)).ok(); // "%iw66" in a URL
    force("QW66", json!(700)).ok();
    force("ID80", json!(12)).ok();
    assert_eq!(
        plc.get("/api/forces"),
        json!([
            { "address": "IX0.0", "value": true },
            { "address": "QX1.3", "value": true },
            { "address": "IW66", "value": -5 },
            { "address": "QW66", "value": 700 },
            { "address": "ID80", "value": 12 },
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
    force("IB0", json!(1)).refused(404);
    force("Count", json!(1)).refused(404);
    force("IX0.0", json!(1)).refused(400);
    force("IW64", json!(true)).refused(400);
    force("IW64", json!(40_000)).refused(400);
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
    for body in [
        &b"{"[..],
        b"",
        b"[]",
        b"[\"stop\"]",
        b"\"stop\"",
        b"\xff\xfe",
    ] {
        plc.call("POST", "/api/command", body).refused(400);
        plc.call("PUT", "/api/variables/Main.Count", body)
            .refused(400);
        plc.call("PUT", "/api/forces/IX0.0", body).refused(400);
        plc.call("PUT", "/api/sim/inputs", body).refused(400);
    }
    // A name that is not UTF-8 after decoding.
    plc.call("PUT", "/api/variables/%ff", b"{\"value\": 1}")
        .refused(400);
    // Deep nesting must not overflow a stack.
    let deep = "[".repeat(10_000);
    plc.call("PUT", "/api/sim/inputs", deep.as_bytes())
        .refused(400);
    assert_eq!(plc.state(), "RUN");
}

#[test]
fn a_body_has_at_most_16_kib_except_programs_and_mcp() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let blanks = |len: usize| vec![b' '; len];
    for (method, path) in [
        ("PUT", "/api/sim/inputs"),
        ("PUT", "/api/variables/Main.Count"),
        ("PUT", "/api/forces/IX0.0"),
        ("POST", "/api/command"),
    ] {
        plc.call(method, path, &blanks(16 * 1024)).refused(400);
        plc.call(method, path, &blanks(16 * 1024 + 1)).refused(413);
    }
    for (method, path) in [("PUT", "/api/program"), ("POST", "/api/program/plan")] {
        plc.call(method, path, &blanks(2 * 1024 * 1024))
            .refused(422);
    }
    let answer = plc.call("POST", "/mcp", &blanks(1024 * 1024)).json();
    assert_eq!(answer["error"]["code"], -32700);
    plc.call("POST", "/mcp", &blanks(1024 * 1024 + 1))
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

#[test]
fn require_rt_reports_warnings_at_start_and_refuses_run() {
    // Request real-time settings that cannot be applied without privileges (or on non-Linux).
    let rt = plc_rt::RtConfig {
        cpu_core: Some(9_999),
        fifo_priority: Some(80),
        lock_memory: true,
        prefault_stack_bytes: 0,
    };

    // With --require-rt: warnings are already logged before Runtime::start returns, the PLC
    // stays in STOP with outputs off, and `start` is refused with 409.
    let project = Project::new("%QX0.0 := TRUE;");
    let mut options = project.options();
    options.rt = rt.clone();
    options.require_rt = true;
    let runtime = plc_runtime::Runtime::start(options).unwrap();
    let startup_events = runtime.service().events();
    assert!(
        startup_events
            .iter()
            .any(|e| e.source == "Realtime" && e.message.contains("--require-rt refused RUN")),
        "{startup_events:?}"
    );
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    plc.wait_for("/api/status", |s| s["state"] != "STARTING");
    assert_eq!(plc.state(), "STOP");
    assert_eq!(plc.get("/api/io")["dq"], json!(OFF));
    let refused = plc.command("start").refused(409);
    assert!(refused.contains("--require-rt"), "{refused}");
    assert_eq!(plc.state(), "STOP");
    assert!(plc.runtime.shutdown());

    // Without --require-rt: failed RT settings are still logged at startup, and the PLC runs.
    let project = Project::new("%QX0.0 := TRUE;");
    let mut options = project.options();
    options.rt = rt;
    let runtime = plc_runtime::Runtime::start(options).unwrap();
    let startup_events = runtime.service().events();
    assert!(
        startup_events.iter().any(|e| e.source == "Realtime"),
        "{startup_events:?}"
    );
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    plc.wait_for("/api/status", |s| s["state"] == "RUN");
    assert!(plc.runtime.shutdown());
}
