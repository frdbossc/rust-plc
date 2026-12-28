//! No client decides how much memory the PLC takes. When the system has none left it ends the
//! process, and then nothing turns the outputs off.

mod common;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use common::{compile, Project};
use serde_json::{json, Value as Json};

const MIB: usize = 1024 * 1024;

/// A connection that sends the head of a request with a body of `len` bytes, and `sent` of them.
fn begin(at: SocketAddr, method: &str, path: &str, len: usize, sent: usize) -> TcpStream {
    let mut stream = TcpStream::connect(at).unwrap();
    stream
        .set_write_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let head = format!("{method} {path} HTTP/1.1\r\nHost: {at}\r\nContent-Length: {len}\r\n\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    let chunk = vec![b' '; MIB];
    let mut left = sent;
    while left > 0 {
        // The PLC may stop reading or close the connection.
        let Ok(n) = stream.write(&chunk[..left.min(MIB)]) else {
            break;
        };
        left -= n;
    }
    stream
}

/// The status of the answer.
fn status(mut stream: TcpStream) -> u16 {
    stream.set_read_timeout(Some(common::DEADLINE)).unwrap();
    let mut head = [0; 12];
    stream.read_exact(&mut head).unwrap();
    std::str::from_utf8(&head[9..]).unwrap().parse().unwrap()
}

#[cfg(target_os = "linux")]
fn memory() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    let kib: usize = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    kib * 1024
}

/// Names of 120 characters, one inside the other, so that a page is large.
fn long_names() -> String {
    let name = |c: &str| c.repeat(120);
    let mut types = format!(
        "T0 : STRUCT {} : ARRAY[1..100] OF INT; END_STRUCT; ",
        name("a")
    );
    for n in 1..20 {
        types += &format!("T{n} : STRUCT {} : T{}; END_STRUCT; ", name("b"), n - 1);
    }
    format!("TYPE {types} END_TYPE PROGRAM Main VAR x : ARRAY[1..100] OF T19; END_VAR END_PROGRAM")
}

#[cfg(target_os = "linux")]
#[test]
fn many_large_requests_take_little_memory() {
    let project = Project::new(&long_names());
    let plc = project.start();
    let at = plc.address;
    let before = memory();
    let check = |what: &str, most: usize| {
        let more = memory().saturating_sub(before) / MIB;
        assert!(more < most, "{what}: {more} MiB more");
        assert_eq!(plc.state(), "RUN", "{what}");
    };

    // All but the last byte, so none of them is ever complete.
    for (method, path) in [
        ("PUT", "/api/program"),
        ("POST", "/api/program/plan"),
        ("PUT", "/api/programx"),
        ("PUT", "/api/program/x"),
        ("POST", "/api/program"),
        ("PUT", "/nothing/here"),
    ] {
        let clients: Vec<_> = (0..30)
            .map(|_| begin(at, method, path, 20 * MIB, 20 * MIB - 1))
            .collect();
        check(path, 150);
        drop(clients);
    }
    let clients: Vec<_> = (0..30)
        .map(|_| begin(at, "POST", "/mcp", MIB, MIB - 1))
        .collect();
    check("messages", 150);
    drop(clients);

    // Clients that ask for a lot and don't take it.
    let page = "/api/variables?limit=10000";
    let clients: Vec<_> = (0..60).map(|_| begin(at, "GET", page, 0, 0)).collect();
    std::thread::sleep(Duration::from_secs(1));
    check("answers", 110);
    drop(clients);
}

#[test]
fn one_program_at_a_time() {
    let project = Project::new("VAR a : INT; END_VAR a := 1;");
    let plc = project.start();
    let first = begin(plc.address, "PUT", "/api/program", MIB, MIB - 1);
    let program = compile("VAR a : INT; END_VAR a := 2;").encode();
    let base64 = {
        use base64::prelude::*;
        BASE64_STANDARD.encode(&program)
    };
    let over_mcp = || {
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "plc_change_program", "arguments": { "plcb_base64": base64 } } });
        plc.post("/mcp", call).json()["result"].clone()
    };
    // It takes a moment before the first one is seen.
    let start = std::time::Instant::now();
    while plc.call("POST", "/api/program/plan", &program).status != 503 {
        assert!(start.elapsed() < common::DEADLINE);
    }
    // At once, and also when the client sends everything before it looks at the answer.
    let start = std::time::Instant::now();
    let large = vec![b' '; 8 * MIB];
    for (method, path) in [("PUT", "/api/program"), ("POST", "/api/program/plan")] {
        let text = plc.call(method, path, &large).refused(503);
        assert!(text.contains("another program"), "{text}");
    }
    assert!(over_mcp()["isError"] == true);
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(first);
    let start = std::time::Instant::now();
    while plc.call("PUT", "/api/program", &program).status != 200 {
        assert!(start.elapsed() < common::DEADLINE);
    }
    assert_eq!(over_mcp()["isError"], false);
    assert_eq!(plc.variable("Main.a"), 2);
}

#[test]
fn the_limit_for_a_program_follows_the_project() {
    let project = Project::new("VAR a : INT; END_VAR a := 1;");
    let machine = format!("{}\n[limits]\nmemory_kib = 64\n", common::MACHINE);
    project.write("machine.toml", machine.as_bytes());
    let plc = project.start();
    let limit = 64 * 1024 + 24 * MIB;
    plc.call("PUT", "/api/program", &vec![b' '; limit])
        .refused(422);
    let text = plc
        .call("PUT", "/api/program", &vec![b' '; limit + 1])
        .refused(413);
    assert!(text.contains(&limit.to_string()), "{text}");

    let large = compile("VAR a : ARRAY[1..100000] OF BYTE; END_VAR a[1] := 1;").encode();
    for (method, path) in [("PUT", "/api/program"), ("POST", "/api/program/plan")] {
        let text = plc.call(method, path, &large).refused(409);
        let expected = "needs 98 KiB of memory, and this PLC has started with a limit of 64 KiB";
        assert!(text.contains(expected), "{text}");
    }
    assert_eq!(plc.variable("Main.a"), 1);
}

#[test]
fn a_page_of_long_names_is_shorter_and_the_rest_follows() {
    let project = Project::new(&long_names());
    let plc = project.start();
    let page = |offset: usize| {
        let path = format!("/api/variables?limit=10000&offset={offset}");
        let answer = plc.call("GET", &path, b"");
        answer.ok();
        assert!(answer.text.len() < 3 * MIB, "{}", answer.text.len());
        answer.json()
    };
    let mut names = Vec::new();
    loop {
        let page = page(names.len());
        assert_eq!(page["total"], 10_000);
        let list = page["variables"].as_array().unwrap();
        if list.is_empty() {
            break;
        }
        names.extend(list.iter().map(|v| v["name"].clone()));
    }
    let count = names.len();
    names.dedup();
    assert_eq!((count, names.len()), (10_000, 10_000));
}

#[test]
fn an_mcp_message_has_a_limit_on_its_values_and_a_batch_on_its_answers() {
    let project = Project::new(&long_names());
    let plc = project.start();
    let many = format!("[{}{{}}]", "{\"a\":0},".repeat(20_000));
    let answer = plc.call("POST", "/mcp", many.as_bytes()).json();
    let text = answer["error"]["message"].as_str().unwrap();
    assert!(text.contains("10000 values"), "{text}");

    let call = |id: u32, name: &str, arguments: Json| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": { "name": name, "arguments": arguments } })
    };
    let mut batch: Vec<_> = (0..30)
        .map(|id| call(id, "plc_variables", json!({ "limit": 10_000 })))
        .collect();
    batch.push(call(30, "plc_command", json!({ "command": "stop" })));
    let answer = plc.post("/mcp", Json::Array(batch));
    assert!(answer.text.len() < 8 * MIB, "{}", answer.text.len());
    let answers = answer.json();
    let answers = answers.as_array().unwrap();
    assert_eq!(answers.len(), 31, "each one has an answer");
    assert_eq!(answers[0]["result"]["isError"], false);
    let text = answers[30]["error"]["message"].as_str().unwrap();
    assert!(text.contains("was not done"), "{text}");
    assert_eq!(plc.state(), "RUN");
}

#[test]
fn a_program_that_is_too_large_for_mcp_is_told_where_to_go() {
    let project = Project::new("VAR a : INT; END_VAR");
    let plc = project.start();
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "plc_change_program", "arguments": { "plcb_base64": "A".repeat(2 * MIB) } } });
    let text = plc.post("/mcp", call).refused(413);
    assert!(text.contains("1048576 bytes"), "{text}");
    assert!(text.contains("PUT /api/program"), "{text}");
}

#[test]
fn status_of_a_refused_upload_can_be_read() {
    let project = Project::new("VAR a : INT; END_VAR");
    let plc = project.start();
    let stream = begin(plc.address, "PUT", "/api/sim/inputs", 4 * MIB, 4 * MIB);
    assert_eq!(status(stream), 413);
}

#[test]
fn only_a_few_long_mcp_messages_at_a_time() {
    let project = Project::new("VAR a : INT; END_VAR");
    let plc = project.start();
    let ping = |len: usize| {
        let ping = r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#;
        format!("{ping}{}", " ".repeat(len - ping.len()))
    };
    let send = |len: usize| plc.call("POST", "/mcp", ping(len).as_bytes());
    let long = 16 * 1024 + 1;
    let held: Vec<_> = (0..4)
        .map(|_| begin(plc.address, "POST", "/mcp", long, long - 1))
        .collect();
    let start = std::time::Instant::now();
    while send(long).status != 503 {
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "they give up after 5 s"
        );
    }
    // Short ones don't wait for them.
    send(long - 1).ok();
    drop(held);
    let start = std::time::Instant::now();
    while send(long).status != 200 {
        assert!(start.elapsed() < common::DEADLINE);
    }
}
