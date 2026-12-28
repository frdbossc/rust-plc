//! Section 1: who gets an answer, and how much they may send.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::common::{plcctl, Folder, Stub};
use crate::{Reply, Service, NO_PLC};

// S-1.1
#[test]
fn it_listens_on_this_pc_only() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let port = service.address.port();
    assert_eq!(service.address.ip().to_string(), "127.0.0.1");
    // On Linux this is another address of this PC.
    assert!(TcpStream::connect(("127.0.0.2", port)).is_err());

    assert!(plcctl(&["serve", "--help"]).stdout.contains("8090"));
    for option in ["--host", "--http", "--bind", "--listen"] {
        let run = plcctl(&["serve", folder.arg(), option, "0.0.0.0"]);
        assert_eq!(run.code, 2, "{option}");
    }
}

// S-1.1
#[test]
fn what_it_can_not_open_is_an_error() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let port = service.address.port().to_string();
    let other = Folder::project();
    let run = plcctl(&["serve", other.arg(), "--port", &port, "--json"]);
    assert_eq!(run.code, 1);
    let error = run.json()["error"].as_str().unwrap().to_string();
    assert!(error.contains(&format!("127.0.0.1:{port}")), "{error}");
    let run = plcctl(&["serve", "no-such-folder"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("not a folder"), "{}", run.stderr);
}

// S-1.7
#[test]
fn a_folder_has_one_service() {
    let folder = Folder::project();
    let mut service = Service::start(folder.path(), NO_PLC);
    let same = folder.path().join("src").join("..");
    for path in [folder.path(), &same] {
        let run = plcctl(&["serve", path.to_str().unwrap(), "--port", "0", "--json"]);
        assert_eq!(run.code, 1, "{}", run.stdout);
        let error = run.json()["error"].as_str().unwrap().to_string();
        assert!(error.contains("another plcctl serve has"), "{error}");
    }
    let other = Folder::project();
    Service::start(other.path(), NO_PLC);
    // Nobody has to clean up after a crash.
    service.kill();
    Service::start(&same, NO_PLC);
}

// S-1.2, S-1.5
#[test]
fn the_page_is_that_of_the_plc_and_needs_none() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    for (path, file, kind) in [
        ("/", "index.html", "text/html"),
        ("/workbench.css", "workbench.css", "text/css"),
        ("/workbench.js", "workbench.js", "text/javascript"),
    ] {
        let reply = service.get(path);
        assert_eq!(reply.status, 200);
        assert!(reply.head.contains(kind), "{}", reply.head);
        let root = env!("CARGO_MANIFEST_DIR");
        let source = format!("{root}/../plc-runtime/src/workbench/{file}");
        assert!(reply.body == fs::read_to_string(source).unwrap(), "{file}");
        // No other page can show it in a frame.
        let policy = "content-security-policy: frame-ancestors 'none'";
        assert!(reply.head.contains(policy), "{}", reply.head);
    }
}

// S-1.5
#[test]
fn another_web_page_is_refused() {
    let folder = Folder::tested();
    let stub = Stub::start(|_| (200, "{}".to_string()));
    let service = Service::start(folder.path(), &stub.url);
    let hash = service.hash("src/main.st");
    let write = json!({"text": "x", "hash": hash}).to_string();
    let rename = json!({"from": "src/main.st", "to": "src/x.st", "hash": hash}).to_string();
    let delete = format!("/api/project/files/src/main.st?hash={hash}");
    let port = service.address.port();
    for (method, path, body) in [
        ("GET", "/", ""),
        ("GET", "/api/project", ""),
        ("GET", "/api/project/files/src/main.st", ""),
        ("PUT", "/api/project/files/src/main.st", write.as_str()),
        ("DELETE", delete.as_str(), ""),
        ("POST", "/api/project/rename", rename.as_str()),
        ("POST", "/api/project/check", ""),
        ("POST", "/api/project/build", ""),
        ("POST", "/api/project/test", ""),
        ("POST", "/api/project/plan", ""),
        ("POST", "/api/project/deploy", ""),
        ("GET", "/api/project/online", ""),
        ("GET", "/api/status", ""),
        ("POST", "/api/command", r#"{"command":"stop"}"#),
        ("OPTIONS", "/api/command", ""),
        ("GET", "/nope", ""),
    ] {
        for origin in [
            "http://evil.example".to_string(),
            format!("http://127.0.0.1:{}", port ^ 1),
            format!("http://localhost:{port}"),
            format!("https://127.0.0.1:{port}"),
            "null".to_string(),
        ] {
            let header = format!("Origin: {origin}\r\n");
            let reply = service.send_with(method, path, &header, body.as_bytes());
            assert_eq!(reply.status, 403, "{method} {path} {origin}");
            assert!(!reply.head.contains("access-control"), "{}", reply.head);
        }
        // DNS rebinding: Origin and Host agree.
        let evil = format!("evil.example:{port}");
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {evil}\r\nOrigin: http://{evil}\r\n\
             Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let reply = service.raw(request.as_bytes());
        assert_eq!(reply.status, 403, "{method} {path} {evil}");
    }
    assert_eq!(stub.seen(), [""; 0]);
    assert_eq!(service.hash("src/main.st"), hash);
    assert!(!folder.path().join("build").exists());

    // No answer stays in the browser, wherever it comes from.
    for path in ["/", "/api/project", "/api/status", "/nope"] {
        let head = service.get(path).head;
        assert!(head.contains("cache-control: no-store"), "{path}: {head}");
        assert!(head.contains("frame-ancestors 'none'"), "{path}: {head}");
    }
    // The page itself is allowed.
    let header = format!("Origin: http://{}\r\n", service.address);
    let path = "/api/project/files/src/main.st";
    let reply = service.send_with("PUT", path, &header, write.as_bytes());
    assert_eq!(reply.status, 200, "{}", reply.body);
}

// S-1.5
#[test]
fn a_body_has_a_limit() {
    const KIB: usize = 1024;
    let folder = Folder::project();
    let stub = Stub::start(|request| (200, request.body.len().to_string()));
    let service = Service::start(folder.path(), &stub.url);
    for (method, path, limit) in [
        ("POST", "/api/project/deploy", 16 * KIB),
        ("POST", "/api/project/rename", 16 * KIB),
        ("PUT", "/api/project/files/src/x.st", 4096 * KIB),
        ("PUT", "/api/program", 40 * 1024 * KIB),
    ] {
        let reply = service.send(method, path, &" ".repeat(limit + 1));
        assert_eq!(reply.status, 413, "{path}: {}", reply.body);
        assert!(reply.error().contains(&limit.to_string()), "{}", reply.body);
        assert_eq!(stub.seen().len(), 0);
        let reply = service.send(method, path, &" ".repeat(limit));
        assert_ne!(reply.status, 413, "{path}");
    }
    assert_eq!(stub.seen().len(), 1);
    // One that doesn't say how long it is.
    let head = "POST /api/project/check HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
                Transfer-Encoding: chunked\r\n\r\n4001\r\n";
    let request = format!("{head}{}\r\n0\r\n\r\n", " ".repeat(0x4001));
    assert_eq!(service.raw(request.as_bytes()).status, 413);

    // One that doesn't arrive.
    let start = Instant::now();
    let request =
        "POST /api/project/check HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 9\r\n\r\n";
    assert_eq!(service.raw(request.as_bytes()).status, 408);
    assert!(start.elapsed() < Duration::from_secs(9));
}

// S-1.5
#[test]
fn there_is_one_long_body_for_the_plc_at_a_time() {
    let folder = Folder::project();
    let stub = Stub::start(|request| (200, request.body.len().to_string()));
    let service = Service::start(folder.path(), &stub.url);
    let long = "x".repeat(20_000);
    let mut first = service.connect();
    let head = "PUT /api/program HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
                Content-Length: 20001\r\n\r\n";
    first
        .write_all((head.to_string() + &long).as_bytes())
        .unwrap();
    // The first one may still be on its way.
    let start = Instant::now();
    while service.send("PUT", "/api/program", &long).status != 503 {
        assert!(start.elapsed() < Duration::from_secs(20));
    }
    assert_eq!(service.send("PUT", "/api/x", "short").body, "5");
    first.write_all(b"x").unwrap();
    assert_eq!(Reply::read(first).body, "20001");
    assert_eq!(service.send("PUT", "/api/program", &long).body, "20000");
}

// S-1.5
#[test]
fn clients_that_do_nothing_keep_nobody_out() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let idle: Vec<_> = (0..100).map(|_| service.connect()).collect();
    assert_eq!(service.get("/api/project").status, 200);
    let open = idle.iter().filter(|stream| {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(5)));
        // A closed one is at its end, or reset. An open one has nothing to read.
        let mut stream: &TcpStream = stream;
        let read = stream.read(&mut [0]).map_err(|e| e.kind());
        matches!(read, Err(ErrorKind::WouldBlock | ErrorKind::TimedOut))
    });
    let open = open.count();
    assert!((1..=64).contains(&open), "{open} connections");
}
