//! With a PLC that is off, or that misbehaves. The real one is in `real_plc.rs`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::commands::plc_that_needs;
use crate::common::{Folder, SOURCE};
use crate::{Reply, Service, DEADLINE, NO_PLC};

/// Answers every request with this, and gives what it got: the head and the body.
fn plc_that_says(answer: &'static str) -> (String, Receiver<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (send, seen) = channel();
    // The thread ends with the test process.
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                if reader.read_line(&mut head).unwrap() == 0 {
                    break;
                }
            }
            let length = head.lines().find_map(|line| {
                let line = line.to_ascii_lowercase();
                line.strip_prefix("content-length: ")?.parse().ok()
            });
            let mut body = vec![0; length.unwrap_or(0)];
            reader.read_exact(&mut body).unwrap();
            let _ = send.send((head, body));
            // The service may have enough before the end.
            let _ = reader.into_inner().write_all(answer.as_bytes());
        }
    });
    (url, seen)
}

pub fn online(service: &Service) -> Value {
    let reply = service.get("/api/project/online");
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.json()
}

// S-4.1, S-4.2, S-4.3
#[test]
fn online_tells_whether_the_plc_runs_these_files() {
    let folder = Folder::tested();
    let stub = plc_that_needs(Duration::ZERO);
    let service = Service::start(folder.path(), &stub.url);
    let before = online(&service);
    assert_eq!(before["state"], "different");
    assert_eq!(
        (&before["plc_crc"], &before["reason"]),
        (&json!(1), &json!(null))
    );
    // It writes nothing.
    assert!(!folder.path().join("build").exists());

    let deploy = service.send("POST", "/api/project/deploy", "").json();
    assert_eq!(deploy["ok"], true, "{deploy}");
    let crc = &deploy["crc"];
    let same = json!({"state": "same", "crc": crc, "plc_crc": crc, "reason": null});
    assert_eq!(online(&service), same);

    // Only a comment, and still another program.
    folder.write("src/main.st", &format!("{SOURCE}// comment\n"));
    let different = online(&service);
    assert_eq!(different["state"], "different");
    assert_eq!(&different["plc_crc"], crc);
    assert_ne!(&different["crc"], crc);

    let unknown = |service: &Service, reason: &str| {
        let answer = online(service);
        assert_eq!(answer["state"], "unknown");
        assert_eq!(
            (&answer["crc"], &answer["plc_crc"]),
            (&json!(null), &json!(null))
        );
        let text = answer["reason"].as_str().unwrap();
        assert!(text.contains(reason), "{text}");
    };
    let without = Service::start(folder.path(), NO_PLC);
    unknown(&without, "cannot reach the PLC");
    folder.write("src/broken.st", "nonsense");
    unknown(&service, "mistakes: src/broken.st:1");
}

// S-1.3
#[test]
fn a_plc_that_is_off_is_502() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let reply = service.get("/api/status");
    assert_eq!(reply.status, 502);
    let error = reply.error();
    assert!(
        error.contains("cannot reach the PLC at http://127.0.0.1:1"),
        "{error}"
    );
    assert_eq!(service.get("/api/project").status, 200);
    let check = service.send("POST", "/api/project/check", "").json();
    assert_eq!(check["ok"], true);
    let deploy = service.send("POST", "/api/project/deploy", r#"{"skip_tests": true}"#);
    assert_eq!((deploy.status, &deploy.json()["ok"]), (200, &json!(false)));
}

// S-1.3, S-1.6
#[test]
fn a_request_for_the_plc_goes_on_unchanged() {
    let folder = Folder::project();
    let (url, seen) = plc_that_says(
        "HTTP/1.1 422 X\r\nContent-Type: text/csv\r\nContent-Length: 6\r\nConnection: close\r\n\
         Set-Cookie: a=1\r\nAccess-Control-Allow-Origin: *\r\nKeep-Alive: timeout=5\r\n\r\na;b\r\nc",
    );
    let service = Service::start(folder.path(), &url);
    let plc = url.strip_prefix("http://").unwrap();
    let own = service.address;
    let headers = format!(
        "Origin: http://{own}\r\nReferer: http://{own}/\r\nCookie: secret=1\r\n\
         Authorization: Basic x\r\nX-Hop: 1\r\nTE: trailers\r\nKeep-Alive: timeout=5\r\n\
         Upgrade: h2c\r\nX-Forwarded-For: 1.2.3.4\r\nContent-Type: application/x-test\r\n"
    );
    let body = b"\0\xff{\"value\": 1}\r\n";
    for (method, path, body) in [
        (
            "PUT",
            "/api/variables/Main.a%5B1%2C2%5D?x=%20y&&z",
            &body[..],
        ),
        ("POST", "/api/a//b/../c/%2e%2e/%2F?", b"1"),
        ("PATCH", "/api/projects", b"1"),
        ("PURGE", "/api/x", b"1"),
        ("GET", "/api/status", b""),
        ("DELETE", "/api/forces", b""),
        ("POST", "/api/trace/rearm", b""),
    ] {
        let reply = service.send_with(method, path, &headers, body);
        assert_eq!((reply.status, reply.body.as_str()), (422, "a;b\r\nc"));
        let head = &reply.head;
        assert!(head.contains("content-type: text/csv\r\n"), "{head}");
        for name in ["set-cookie", "access-control", "keep-alive"] {
            assert!(!head.contains(name), "{head}");
        }
        // What the PLC sends can't be a page with a script that writes files here.
        assert!(head.contains("security-policy: sandbox;"), "{head}");
        assert!(head.contains("nosniff"), "{head}");

        let (head, sent) = seen.recv_timeout(DEADLINE).unwrap();
        let first = head.lines().next().unwrap();
        assert_eq!(first, format!("{method} {path} HTTP/1.1"));
        assert_eq!(sent, body);
        let head = head.to_ascii_lowercase();
        let lines = head.lines().skip(1);
        let mut names: Vec<_> = lines
            .filter_map(|line| Some(line.split_once(':')?.0))
            .filter(|name| *name != "content-length")
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["accept", "content-type", "host", "user-agent"]);
        assert!(head.contains(&format!("host: {plc}\r\n")), "{head}");
        assert!(head.contains("content-type: application/x-test"), "{head}");
    }
    // Not of the PLC, and not of the project either.
    for path in [
        "/api/project/nope",
        "/api/project/",
        "/mcp",
        "/metrics",
        "/api",
    ] {
        assert_eq!(service.send("POST", path, "").status, 404, "{path}");
    }
    assert!(seen.try_recv().is_err());
}

// S-1.3
#[test]
fn an_answer_that_leads_elsewhere_is_not_followed() {
    let folder = Folder::project();
    let (url, seen) = plc_that_says(
        "HTTP/1.1 302 X\r\nLocation: /api/other\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    let service = Service::start(folder.path(), &url);
    let reply = service.get("/api/status");
    assert_eq!(reply.status, 302);
    assert!(!reply.head.contains("location"), "{}", reply.head);
    assert!(seen.try_recv().is_ok());
    assert!(seen.try_recv().is_err());
}

// S-1.3
#[test]
fn an_answer_of_the_plc_has_a_limit() {
    const LIMIT: usize = 16 * 1024 * 1024;
    let folder = Folder::project();
    for (length, status) in [(LIMIT, 200), (LIMIT + 1, 502)] {
        let body = "x".repeat(length);
        let answer = format!(
            "HTTP/1.1 200 X\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        );
        let (url, _seen) = plc_that_says(answer.leak());
        let service = Service::start(folder.path(), &url);
        let reply = service.get("/api/variables");
        assert_eq!(reply.status, status);
        assert_eq!(reply.body.len() == length, status == 200);
    }
}

// S-1.3
#[test]
fn a_plc_that_hangs_does_not_hold_up_the_project() {
    let folder = Folder::project();
    // It takes connections, and reads nothing.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    let service = Service::start(folder.path(), &url);
    let start = Instant::now();
    let request = "GET /api/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    // More than there are connections. One after the other, so that each gets as far as it can.
    let (mut waiting, mut arrived) = (Vec::new(), Vec::new());
    for i in 0..80 {
        let mut stream = service.connect();
        stream.write_all(request.as_bytes()).unwrap();
        waiting.push(stream);
        if i < 32 {
            arrived.push(silent.accept().unwrap());
        }
        assert_eq!(service.get("/api/project").status, 200);
    }
    for _ in 0..5 {
        let asked = Instant::now();
        assert_eq!(service.get("/api/project").status, 200);
        let check = service.send("POST", "/api/project/check", "").json();
        assert_eq!(check["ok"], true);
        assert!(asked.elapsed() < Duration::from_secs(5));
    }
    assert!(start.elapsed() < Duration::from_secs(9), "too late to say");
    assert_eq!(online(&service)["state"], "unknown");

    // Some had to make room for a newer one. The others get an answer.
    let answers = waiting.into_iter().filter_map(Reply::read_any);
    let states: Vec<_> = answers.map(|reply| reply.status).collect();
    assert!(states.contains(&502), "{states:?}");
    assert!(states.iter().all(|s| [502, 503].contains(s)), "{states:?}");
    assert!(start.elapsed() < Duration::from_secs(30));
}
