//! The alarms over the HTTP API and MCP, of a whole PLC. The rules about the scan are tested in
//! `tests/parts/alarms.rs`.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use common::{compile, has_event, Plc, Project};
use serde_json::{json, Value as Json};

const SOURCE: &str = "
FUNCTION_BLOCK Valve
VAR_INPUT Open : BOOL; END_VAR
VAR
    Timeout : ALARM := (Text := 'The valve did not open in time');
    Slow : ALARM := (Text := 'The valve is slow', Class := AlarmClass#Warning);
END_VAR
    Timeout(Signal := Open);
    Slow(Signal := Open);
END_FUNCTION_BLOCK
PROGRAM Main
VAR Valves : ARRAY[1..3] OF Valve; END_VAR
    Valves[1](Open := %IX0.0);
    Valves[2](Open := %IX0.1);
    Valves[3](Open := %IX0.2);
END_PROGRAM";

fn names(page: &Json) -> Vec<&str> {
    let alarms = page["alarms"].as_array().unwrap().iter();
    alarms.map(|a| a["name"].as_str().unwrap()).collect()
}

fn acknowledge(plc: &Plc, name: &str) -> Json {
    let answer = plc.call("POST", &format!("/api/alarms/{name}/ack"), b"");
    answer.ok();
    answer.json()
}

#[test]
fn the_api_has_the_shapes_of_the_contract() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    assert_eq!(plc.get("/api/alarms"), json!({ "total": 0, "alarms": [] }));
    assert_eq!(plc.get("/api/alarms/history"), json!([]));
    let counts = |active: u32, waiting: u32| {
        let status = plc.get("/api/status");
        assert_eq!(
            status["alarms"],
            json!({ "active": active, "waiting": waiting })
        );
    };
    counts(0, 0);
    plc.set_inputs(json!({ "%IX0.1": true }));
    counts(2, 1);

    let page = plc.get("/api/alarms");
    let came = (
        &page["alarms"][0]["came_ms"],
        &page["alarms"][0]["came_cycle"],
    );
    assert!(came.0.as_u64() > Some(1_700_000_000_000) && came.1.as_u64() > Some(0));
    let alarm = |name: &str, waiting: bool, class: &str, text: &str| {
        json!({ "name": name, "active": true, "waiting": waiting, "class": class, "text": text,
                "came_ms": came.0, "came_cycle": came.1, "gone_ms": null })
    };
    let timeout = "The valve did not open in time";
    let expected = json!({ "total": 2, "alarms": [
        alarm("Main.Valves[2].Timeout", true, "Error", timeout),
        alarm("Main.Valves[2].Slow", false, "Warning", "The valve is slow"),
    ] });
    assert_eq!(page, expected);

    // The newest first, and in parts.
    plc.set_inputs(json!({ "%IX0.0": true, "%IX0.1": false }));
    let present = plc.get("/api/alarms");
    let first = [
        "Main.Valves[1].Timeout",
        "Main.Valves[1].Slow",
        "Main.Valves[2].Timeout",
    ];
    assert_eq!(names(&present), first);
    assert!(present["alarms"][2]["gone_ms"].as_u64() >= came.0.as_u64());
    let part = plc.get("/api/alarms?offset=1&limit=1");
    assert_eq!((names(&part), &part["total"]), (vec![first[1]], &json!(3)));
    let all = plc.get("/api/alarms?all=true&offset=4&limit=5");
    let expected = ["Main.Valves[3].Timeout", "Main.Valves[3].Slow"];
    assert_eq!((names(&all), &all["total"]), (expected.to_vec(), &json!(6)));
    assert_eq!(all["alarms"][0]["came_ms"], Json::Null);
    assert_eq!(all["alarms"][0]["came_cycle"], Json::Null);

    // Acknowledged, also with the characters of an array encoded.
    let done = acknowledge(&plc, "main.valves%5B1%5D.timeout");
    let one = |name: &str, active: bool| json!({ "name": name, "class": "Error", "text": timeout, "active": active });
    let expected = json!({ "count": 1, "acknowledged": [one(first[0], true)] });
    assert_eq!(done, expected);
    let nothing = json!({ "count": 0, "acknowledged": [] });
    assert_eq!(acknowledge(&plc, first[0]), nothing);
    // The web page sends an empty object.
    let answer = plc.call("POST", "/api/alarms/ack", b"{}");
    answer.ok();
    let expected = json!({ "count": 1, "acknowledged": [one(first[2], false)] });
    assert_eq!(answer.json(), expected);
    counts(2, 0);

    let history = plc.get("/api/alarms/history?limit=3");
    let changes: Vec<_> = history.as_array().unwrap().iter().collect();
    let change = |n: usize| (&changes[n]["change"], &changes[n]["name"]);
    assert_eq!(change(0), (&json!("acknowledged"), &json!(first[2])));
    assert_eq!(change(1), (&json!("acknowledged"), &json!(first[0])));
    assert_eq!(change(2), (&json!("gone"), &json!("Main.Valves[2].Slow")));
    let mut keys: Vec<_> = changes[0].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        ["change", "class", "cycle", "name", "seq", "text", "unix_ms"]
    );
    let metrics = plc.call("GET", "/metrics", b"").text;
    assert!(metrics.contains("\nplc_alarms_active 2\n"), "{metrics}");
}

#[test]
fn wrong_requests_say_what_is_wrong() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    for (path, part) in [
        // Another element, a typing mistake, a part of the path, and too much.
        (
            "Main.Valves[4].Timeout",
            ", but there is Main.Valves[1].Timeout",
        ),
        (
            "main.valves[3].timeuot",
            ", but there is Main.Valves[3].Timeout",
        ),
        ("Slow", ", but there is Main.Valves[1].Slow"),
        ("Main.Valves[2]", ", but there is Main.Valves[2].Timeout"),
        (
            "Main.Valves[2].Slow.Active",
            ", but there is Main.Valves[2].Slow",
        ),
    ] {
        let path = format!("/api/alarms/{path}/ack");
        let text = plc.call("POST", &path, b"").refused(404);
        assert!(text.contains(part), "{text}");
    }
    // Nothing is like this one.
    let text = plc
        .call("POST", "/api/alarms/Main.Pump/ack", b"")
        .refused(404);
    assert_eq!(text, "there is no alarm \"Main.Pump\"");
    for query in [
        "/api/alarms?limit=10001",
        "/api/alarms?al=true",
        "/api/alarms/history?limit=1001",
        "/api/alarms/history?all=true",
    ] {
        plc.call("GET", query, b"").refused(400);
    }
    plc.call("GET", "/api/alarms/ack", b"").refused(405);
    plc.call("PUT", "/api/alarms/history", b"").refused(405);
}

#[test]
fn the_same_over_mcp() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let call = |name: &str, arguments: Json| {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": { "name": name, "arguments": arguments } });
        let result = plc.post("/mcp", body).json()["result"].clone();
        let text = result["content"][0]["text"].as_str().unwrap().to_string();
        match result["isError"] == true {
            true => Err(text),
            false => Ok(serde_json::from_str::<Json>(&text).unwrap()),
        }
    };
    plc.set_inputs(json!({ "%IX0.0": true, "%IX0.2": true }));
    let page = call("plc_alarms", json!({})).unwrap();
    assert_eq!(page["total"], 4);
    let all = call("plc_alarms", json!({ "all": true, "limit": 1 })).unwrap();
    assert_eq!((&all["total"], names(&all).len()), (&json!(6), 1));
    // Not everything because of a forgotten name.
    for wrong in [
        json!({}),
        json!({ "name": "Main.Valves[1].Timeout", "all": true }),
    ] {
        let text = call("plc_acknowledge", wrong).unwrap_err();
        assert!(text.contains("either a name, or all"), "{text}");
    }
    let one = json!({ "name": "Main.Valves[1].Timeout" });
    assert_eq!(call("plc_acknowledge", one).unwrap()["count"], 1);
    let all = call("plc_acknowledge", json!({ "all": true })).unwrap();
    assert_eq!(all["acknowledged"][0]["name"], "Main.Valves[3].Timeout");
    let history = call("plc_alarms", json!({ "history": true, "limit": 2 })).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 2);
    call("plc_alarms", json!({ "history": true, "all": true })).unwrap_err();
}

// A-3.4
#[test]
fn a_nervous_alarm_pushes_nothing_out_of_the_events() {
    let source = "PROGRAM Main VAR n : DINT; a : ALARM := (Text := 'nervous'); END_VAR
        a(Signal := n MOD 2 = 0); n := n + 1; END_PROGRAM";
    let project = Project::new(source);
    let plc = project.start();
    plc.wait_for("/api/alarms/history?limit=1", |h| {
        h[0]["seq"].as_u64() > Some(300)
    });
    let events = plc.get("/api/events");
    assert!(has_event(&events, "INFO", "starts in RUN"));
    assert!(!events.to_string().contains("nervous"));
    assert_eq!(
        plc.get("/api/alarms/history?limit=1000")[0]["text"],
        "nervous"
    );
}

/// While the scan stands still nobody may say that an alarm is acknowledged.
#[test]
fn an_acknowledgement_that_the_scan_takes_late_happens_later() {
    let project = Project::new(SOURCE);
    let pause = project.path().join("pause");
    let file = pause.clone();
    let runtime = plc_runtime::Runtime::start_with(project.options(), |bus| {
        let time = Duration::from_millis(2_500);
        Box::new(common::PausingBus::new(bus, file, time))
    })
    .unwrap();
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    plc.wait_for("/api/status", |s| s["state"] == "RUN");
    plc.set_inputs(json!({ "%IX0.0": true }));
    project.write("pause", b"");
    let start = Instant::now();
    while pause.exists() {
        assert!(start.elapsed() < common::DEADLINE);
    }
    let text = plc.call("POST", "/api/alarms/ack", b"").refused(503);
    assert!(text.contains("may still happen"), "{text}");
    assert_eq!(plc.get("/api/status")["alarms"]["waiting"], 1, "not yet");
    plc.call("GET", "/api/alarms", b"").refused(503);
    plc.wait_for("/api/status", |s| s["alarms"]["waiting"] == 0);
    let entry = &plc.get("/api/alarms/history?limit=1")[0];
    assert_eq!(
        (&entry["change"], &entry["name"]),
        (&json!("acknowledged"), &json!("Main.Valves[1].Timeout"))
    );
}

/// 200 alarms that come and go, people who acknowledge from several sides, readers, and online
/// changes, all at the same time.
#[test]
fn many_sides_at_the_same_time() {
    let source = |text: &str, extra: &str| {
        format!(
            "FUNCTION_BLOCK B VAR_INPUT S : BOOL; END_VAR
             VAR t : ALARM := (Text := '{text}'); END_VAR t(Signal := S); END_FUNCTION_BLOCK
             PROGRAM Main
             VAR {extra} b : ARRAY[1..200] OF B; Was : ARRAY[1..200] OF BOOL; On : BOOL; i : INT; n : DINT; Came : LINT; END_VAR
             FOR i := 1 TO 200 DO
                 On := (n / 8 + i) MOD 5 = 0;
                 IF On AND NOT Was[i] THEN Came := Came + 1; END_IF;
                 Was[i] := On;
                 b[i](S := On);
             END_FOR;
             n := n + 1;
             END_PROGRAM"
        )
    };
    let programs = [
        source("one", ""),
        source("two", "x : LINT; e : ALARM := (Text := 'e');"),
    ];
    let project = Project::new(&programs[0]);
    let programs = programs.map(|text| compile(&text).encode());
    let plc = project.start();
    let done = AtomicBool::new(false);
    let is_done = || done.load(Ordering::Relaxed);
    let acknowledged: u64 = thread::scope(|scope| {
        let mut people = Vec::new();
        for person in 0..4 {
            let (plc, is_done) = (&plc, &is_done);
            people.push(scope.spawn(move || {
                let mut count = 0;
                while !is_done() {
                    let answer = match person {
                        0 => plc.call("POST", "/api/alarms/ack", b""),
                        n => plc.call("POST", &format!("/api/alarms/Main.b[{n}].t/ack"), b""),
                    };
                    if answer.status == 409 {
                        // A program came between each of its attempts. It did nothing.
                        assert!(answer.text.contains("exchanged"), "{}", answer.text);
                        continue;
                    }
                    answer.ok();
                    let answer = answer.json();
                    let list = answer["acknowledged"].as_array().unwrap();
                    assert_eq!(answer["count"], list.len());
                    count += list.len() as u64;
                }
                count
            }));
        }
        scope.spawn(|| {
            while !is_done() {
                let page = plc.get("/api/alarms?limit=10000");
                for alarm in page["alarms"].as_array().unwrap() {
                    assert!(alarm["active"] == true || alarm["waiting"] == true);
                    assert_eq!(
                        alarm["active"] == true,
                        alarm["gone_ms"].is_null(),
                        "{alarm}"
                    );
                }
            }
        });
        scope.spawn(|| {
            for program in programs.iter().cycle() {
                plc.call("PUT", "/api/program", program).ok();
                if is_done() {
                    return;
                }
            }
        });
        thread::sleep(Duration::from_secs(4));
        done.store(true, Ordering::Relaxed);
        people.into_iter().map(|p| p.join().unwrap()).sum()
    });
    assert!(acknowledged > 100, "{acknowledged}");
    // Nothing got lost and nothing was counted twice: each time that it came was seen once.
    plc.command("stop").ok();
    let history = plc.get("/api/alarms/history?limit=1000");
    let history = history.as_array().unwrap();
    assert!(history.iter().all(|entry| entry["change"] != "missing"));
    let seq = history[0]["seq"].as_u64().unwrap();
    let came: u64 = plc.variable("Main.Came").as_str().unwrap().parse().unwrap();
    let status = plc.get("/api/status");
    let count = |what: &str| status["alarms"][what].as_u64().unwrap();
    let gone = came - count("active");
    assert_eq!(seq, came + gone + acknowledged, "{status}");
    assert_eq!(history.last().unwrap()["seq"], seq - 999);
    // Each alarm in the history comes and goes in turn.
    for n in 1..=200 {
        let name = format!("Main.b[{n}].t");
        let changes = history.iter().filter(|e| e["name"] == name.as_str());
        let changes: Vec<_> = changes
            .map(|e| e["change"].as_str().unwrap())
            .filter(|change| *change != "acknowledged")
            .collect();
        assert!(
            changes.windows(2).all(|two| two[0] != two[1]),
            "{name}: {changes:?}"
        );
    }
}

// A-2.4, A-2.5
#[test]
fn acknowledging_over_http_works_in_stop_and_fault() {
    let source = "PROGRAM Main VAR z : INT := 1; n : INT; a, b : ALARM := (Text := 'x'); END_VAR
        a(Signal := TRUE); b(Signal := TRUE); n := 1 / z; END_PROGRAM";
    let project = Project::new(source);
    let plc = project.start();
    let state = |state: &str| plc.wait_for("/api/status", |s| s["state"] == state);
    plc.command("stop").ok();
    state("STOP");
    assert_eq!(acknowledge(&plc, "Main.a")["count"], 1);
    assert_eq!(plc.get("/api/alarms")["alarms"][0]["waiting"], false);
    plc.command("start").ok();
    state("RUN");
    plc.put("/api/variables/Main.z", json!({ "value": 0 })).ok();
    state("FAULT");
    let answer = plc.call("POST", "/api/alarms/ack", b"");
    answer.ok();
    assert_eq!(answer.json()["acknowledged"][0]["name"], "Main.b");
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "FAULT");
    assert_eq!(status["alarms"], json!({ "active": 2, "waiting": 0 }));
    assert_eq!(
        plc.get("/api/alarms/history?limit=1")[0]["change"],
        "acknowledged"
    );
}

// A-2.7
#[test]
fn after_a_new_start_only_retained_alarms_are_there() {
    let source = "PROGRAM Main VAR b : ALARM := (Text := 'b'); END_VAR
        VAR RETAIN a : ALARM := (Text := 'a'); END_VAR
        a(Signal := %IX0.0); b(Signal := %IX0.0); END_PROGRAM";
    let project = Project::new(source);
    let plc = project.start();
    plc.set_inputs(json!({ "%IX0.0": true }));
    let old = plc.get("/api/alarms");
    assert_eq!(old["total"], 2);
    plc.command("stop").ok();
    assert!(plc.runtime.shutdown());
    // The input is off after the start, so the alarm goes in the first scan and still waits.
    let plc = project.start();
    let page = plc.get("/api/alarms");
    assert_eq!(names(&page), ["Main.a"]);
    let alarm = &page["alarms"][0];
    assert_eq!(
        (&alarm["active"], &alarm["waiting"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(alarm["came_cycle"], 0);
    let old = old["alarms"].as_array().unwrap().iter();
    let old = old.map(|a| a["came_ms"].as_u64()).max().unwrap();
    assert!(alarm["came_ms"].as_u64() >= old);
}
