//! Section 2: which files, and how they are read and written.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::common::{Folder, MACHINE, PASSING, SOURCE};
use crate::{Service, NO_PLC};

/// Of the text `abc`, by `sha256sum`.
pub const HASH_OF_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

pub fn paths(list: &Value) -> Vec<&str> {
    let list = list.as_array().unwrap();
    list.iter().map(|f| f["path"].as_str().unwrap()).collect()
}

/// Everything in a folder with its contents, to see that nothing changed.
pub fn all(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let kind = fs::symlink_metadata(&path).unwrap();
        let contents = match kind.is_file() {
            true => fs::read(&path).unwrap(),
            false => Vec::new(),
        };
        found.push((path.display().to_string(), contents));
        if kind.is_dir() {
            found.extend(all(&path));
        }
    }
    found.sort();
    found
}

// S-1.4, S-2.1, S-2.7
#[test]
fn the_project_lists_its_files() {
    let folder = Folder::tested();
    folder.write("src/lib/abc.ST", "abc");
    folder.write("src/notes.txt", "no source");
    folder.write("build/program.plcb", "x");
    folder.write("README.md", "x");
    let service = Service::start(folder.path(), NO_PLC);
    let answer = service.get("/api/project").json();
    assert_eq!(answer["name"], "Demo");
    assert_eq!(answer["root"], folder.arg());
    assert_eq!(answer["url"], NO_PLC);
    assert_eq!(answer["closed"], json!([]));
    let expected = [
        "machine.toml",
        "src/lib/abc.ST",
        "src/main.st",
        "tests/follow.toml",
    ];
    assert_eq!(paths(&answer["files"]), expected);
    let abc = json!({"path": "src/lib/abc.ST", "hash": HASH_OF_ABC, "size": 3});
    assert_eq!(answer["files"][1], abc);

    folder.write("machine.toml", "[plc");
    assert_eq!(service.get("/api/project").json()["name"], Value::Null);
}

// S-2.1. The text of a path is tested in src/serve/files.rs; this is about the way to it.
#[test]
fn a_path_leads_to_no_other_file() {
    let outer = Folder::empty();
    for file in ["machine.toml", "secret.st", "src/secret.st"] {
        outer.write(file, "secret");
    }
    outer.write("project/machine.toml", MACHINE);
    outer.write("project/src/main.st", SOURCE);
    outer.write("project/.git/config", "secret");
    outer.write("project/build/program.plcb", "secret");
    let service = Service::start(&outer.path().join("project"), NO_PLC);
    let before = all(outer.path());
    let absolute = outer.path().join("secret.st").display().to_string();
    let encoded = absolute.replace('/', "%2F");
    for path in [
        "../secret.st",
        "src/../../secret.st",
        "src/..%2F..%2Fsecret.st",
        "src/%2e%2e/%2e%2e/secret.st",
        "src/%2E%2E%2F%2E%2E%2Fsecret.st",
        "src/%252e%252e/%252e%252e/secret.st",
        "src/..%5C..%5Csecret.st",
        "src%5C..%5C..%5Csecret.st",
        "src/./main.st",
        "src//main.st",
        "/machine.toml",
        "%2e%2e/machine.toml",
        "%2Fetc%2Fpasswd",
        &absolute,
        &encoded,
        "C:%5Csecret.st",
        "C:/secret.st",
        "C:secret.st",
        "%5C%5Cserver%5Cshare%5Cx.st",
        "//server/share/x.st",
        "src/main.st::$DATA",
        "src/main.st%3Astream.st",
        "src/main.st%00.st",
        "src/main.st%0A",
        "src/main.st.",
        "src/main.st%20",
        "src/nul.st",
        "src/.hidden.st",
        ".git/config",
        "build/program.plcb",
        "SRC/main.st",
        "Machine.toml",
        "src",
        "src/",
    ] {
        let url = format!("/api/project/files/{path}");
        for (method, url, body) in [
            ("GET", url.clone(), Value::Null),
            ("PUT", url.clone(), json!({"text": "x", "hash": null})),
            ("DELETE", format!("{url}?hash=x"), Value::Null),
        ] {
            let reply = service.send(method, &url, &body.to_string());
            assert_eq!(reply.status, 400, "{method} {path}: {}", reply.body);
            let error = reply.error();
            assert!(error.contains("can't be used"), "{path}: {error}");
        }
    }
    // A name that is no text at all.
    let reply = service.get("/api/project/files/src/%ff.st");
    assert_eq!(reply.status, 400, "{}", reply.body);

    let hash = service.hash("src/main.st");
    for (from, to) in [
        ("src/main.st", "../stolen.st"),
        ("src/main.st", "src/../../stolen.st"),
        ("src/main.st", "build/program.plcb"),
        ("src/main.st", "src/main.st:stream.st"),
        ("../secret.st", "src/secret.st"),
        ("src\\main.st", "src/x.st"),
    ] {
        let body = json!({"from": from, "to": to, "hash": hash}).to_string();
        let reply = service.send("POST", "/api/project/rename", &body);
        assert_eq!(reply.status, 400, "{from} {to}: {}", reply.body);
    }
    assert!(before == all(outer.path()));

    // One decoding is right: a page encodes the whole path.
    let reply = service.get("/api/project/files/src%2Fmain.st");
    assert_eq!(reply.json()["text"], SOURCE);
}

// S-2.1, S-2.7
#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    use std::os::unix::fs::symlink;
    let outside = Folder::empty();
    outside.write("x.st", "secret");
    let folder = Folder::project();
    folder.write(".git/config", "secret");
    let at = |path: &str| folder.path().join(path);
    symlink(outside.path(), at("src/out")).unwrap();
    symlink(outside.path().join("x.st"), at("src/file.st")).unwrap();
    symlink("../.git/config", at("src/config.st")).unwrap();
    symlink("main.st", at("src/same.st")).unwrap();
    symlink(outside.path().join("new.st"), at("src/broken.st")).unwrap();
    // The compiler stops at this one: a part of the program could be behind it.
    symlink("/nowhere", at("src/notes")).unwrap();
    symlink(outside.path(), at("tests")).unwrap();
    symlink(outside.path().join("x.st"), at("tags.toml")).unwrap();
    let service = Service::start(folder.path(), NO_PLC);
    let before = (all(outside.path()), all(folder.path()));
    let hash = service.hash("src/main.st");
    let rename = |from: &str, to: &str| {
        let body = json!({"from": from, "to": to, "hash": hash}).to_string();
        service.send("POST", "/api/project/rename", &body)
    };
    for path in [
        "src/out/x.st",
        "src/out/new.st",
        "src/out/new/x.st",
        "src/file.st",
        "src/config.st",
        "src/same.st",
        "src/broken.st",
        "tests/x.toml",
        "tags.toml",
    ] {
        let url = format!("/api/project/files/{path}");
        for reply in [
            service.get(&url),
            service.put(path, "x", None),
            service.put(path, "x", Some(&hash)),
            service.send("DELETE", &format!("{url}?hash={hash}"), ""),
            rename(path, "src/new.st"),
            rename("src/main.st", path),
        ] {
            assert_eq!(reply.status, 400, "{path}: {}", reply.body);
            assert!(reply.error().contains("is a link"), "{}", reply.body);
        }
    }
    assert!(before == (all(outside.path()), all(folder.path())));

    // They are a part of the program, so the page has to know.
    let answer = service.get("/api/project").json();
    assert_eq!(paths(&answer["files"]), ["machine.toml", "src/main.st"]);
    let closed = [
        "src/broken.st",
        "src/config.st",
        "src/file.st",
        "src/notes",
        "src/out",
        "src/same.st",
        "tags.toml",
        "tests",
    ];
    assert_eq!(paths(&answer["closed"]), closed);
    for closed in answer["closed"].as_array().unwrap() {
        assert_eq!(closed["reason"], "links are not followed");
    }
}

// S-2.1, S-2.7
#[cfg(unix)]
#[test]
fn only_a_file_is_read_as_a_file() {
    let folder = Folder::project();
    folder.write("src/folder.st/x.st", "abc");
    let pipe = folder.path().join("src/pipe.st");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    folder.write("src/.hidden.st", "abc");
    folder.write("src/nul.st", "abc");
    fs::write(folder.path().join("src/latin.st"), b"\xe9").unwrap();
    folder.write("src/long.st", &"x".repeat(1024 * 1024 + 1));
    let service = Service::start(folder.path(), NO_PLC);
    for (path, status, text) in [
        ("src/folder.st", 400, "not a file"),
        ("src/pipe.st", 400, "not a file"),
        ("src/main.st/x.st", 400, "not a folder"),
        ("src/latin.st", 422, "not UTF-8"),
        ("src/long.st", 413, "more than 1048576 bytes"),
        ("src/nope.st", 404, "there is no src/nope.st"),
        ("src/nope/nope.st", 404, "there is no src/nope/nope.st"),
    ] {
        let reply = service.get(&format!("/api/project/files/{path}"));
        assert_eq!(reply.status, status, "{path}: {}", reply.body);
        assert!(reply.error().contains(text), "{path}: {}", reply.body);
    }
    assert_eq!(service.hash("src/folder.st/x.st"), HASH_OF_ABC);
    for path in ["src/folder.st", "src/pipe.st", "src/main.st/x.st"] {
        assert_eq!(service.put(path, "x", None).status, 400);
    }

    let answer = service.get("/api/project").json();
    let closed = [
        "src/.hidden.st",
        "src/latin.st",
        "src/long.st",
        "src/nul.st",
        "src/pipe.st",
    ];
    assert_eq!(paths(&answer["closed"]), closed);

    fs::rename(&pipe, folder.path().join("tags.toml")).unwrap();
    let answer = service.get("/api/project").json();
    assert_eq!(answer["name"], Value::Null);
    let closed = answer["closed"].as_array().unwrap();
    assert_eq!(closed.last().unwrap()["path"], "tags.toml");
    let check = service.send("POST", "/api/project/check", "").json();
    assert_eq!(check["problems"][0]["file"], "tags.toml");
}

// S-2.1
#[test]
fn a_file_has_a_limit() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let reply = service.put("src/new.st", &"x".repeat(1024 * 1024 + 1), None);
    assert_eq!(reply.status, 413, "{}", reply.body);
    assert!(!folder.path().join("src/new.st").exists());
    // One that is too long already. Without a hash, because `null` would say that it is gone.
    folder.write("src/long.st", &"x".repeat(1024 * 1024 + 1));
    let reply = service.put("src/long.st", "x", None);
    assert_eq!((reply.status, reply.json().get("hash")), (409, None));
    // Each character takes six in JSON when it is written like this.
    let encoded = r"\u0078".repeat(600 * 1024);
    let body = format!(r#"{{"text": "{encoded}", "hash": null}}"#);
    let reply = service.send("PUT", "/api/project/files/src/new.st", &body);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let written = fs::read(folder.path().join("src/new.st")).unwrap();
    assert!(written == "x".repeat(600 * 1024).as_bytes());
}

// S-2.2
#[test]
fn a_file_that_changed_is_not_overwritten() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let read = |path: &str| fs::read_to_string(folder.path().join(path)).unwrap();
    let seen = service.hash("src/main.st");

    // An editor saves in between.
    folder.write("src/main.st", "abc");
    let delete = format!("/api/project/files/src/main.st?hash={seen}");
    let rename = json!({"from": "src/main.st", "to": "src/b.st", "hash": seen}).to_string();
    for reply in [
        service.put("src/main.st", "mine", Some(&seen)),
        service.send("DELETE", &delete, ""),
        service.send("POST", "/api/project/rename", &rename),
    ] {
        assert_eq!((reply.status, read("src/main.st").as_str()), (409, "abc"));
        assert_eq!(reply.json()["hash"], HASH_OF_ABC);
        assert!(reply.error().contains("has changed"), "{}", reply.body);
    }
    let reply = service.put("src/main.st", "mine", Some(HASH_OF_ABC));
    assert_eq!((reply.status, read("src/main.st").as_str()), (200, "mine"));
    assert_eq!(reply.json()["hash"], service.hash("src/main.st"));

    // A new file, which is there already the second time. Its folder is made.
    let reply = service.put("tests/a/b.toml", "abc", None);
    let expected = json!({"path": "tests/a/b.toml", "hash": HASH_OF_ABC});
    assert_eq!((reply.status, reply.json()), (200, expected));
    let reply = service.put("tests/a/b.toml", "other", None);
    assert_eq!((reply.status, read("tests/a/b.toml")), (409, "abc".into()));
    assert_eq!(reply.json()["hash"], HASH_OF_ABC);

    // A file that is gone. It doesn't come back, and neither does its folder.
    fs::remove_dir_all(folder.path().join("tests")).unwrap();
    let reply = service.put("tests/a/b.toml", "other", Some(HASH_OF_ABC));
    assert_eq!((reply.status, &reply.json()["hash"]), (409, &Value::Null));
    assert!(!folder.path().join("tests").exists());
}

// S-2.2
#[test]
fn who_changes_a_file_says_what_they_have_seen() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let before = all(folder.path());
    for (method, path, body) in [
        ("PUT", "files/src/c.st", r#"{"text": "x"}"#),
        (
            "PUT",
            "files/src/c.st",
            r#"{"text": "x", "hash": null, "force": true}"#,
        ),
        ("PUT", "files/src/c.st", ""),
        ("DELETE", "files/src/main.st", ""),
        (
            "POST",
            "rename",
            r#"{"from": "src/main.st", "to": "src/c.st"}"#,
        ),
    ] {
        let reply = service.send(method, &format!("/api/project/{path}"), body);
        assert_eq!(reply.status, 400, "{method} {body}: {}", reply.body);
    }
    assert!(before == all(folder.path()));
}

// S-2.2
#[test]
fn of_writers_at_the_same_time_one_wins() {
    let folder = Folder::project();
    let service = Arc::new(Service::start(folder.path(), NO_PLC));
    let mut hash = None;
    // The first round makes the file, the others replace it.
    for round in 0..20 {
        let writers: Vec<_> = (0..8)
            .map(|i| {
                let (service, hash) = (Arc::clone(&service), hash.clone());
                thread::spawn(move || {
                    let text = format!("{round} {i}");
                    let reply = service.put("src/new.st", &text, hash.as_deref());
                    (reply.status, text)
                })
            })
            .collect();
        let replies: Vec<_> = writers.into_iter().map(|w| w.join().unwrap()).collect();
        let (won, lost): (Vec<_>, Vec<_>) = replies.iter().partition(|r| r.0 == 200);
        assert_eq!(won.len(), 1, "{replies:?}");
        assert!(lost.iter().all(|r| r.0 == 409), "{replies:?}");
        let text = fs::read_to_string(folder.path().join("src/new.st")).unwrap();
        assert_eq!(text, won[0].1);
        hash = Some(service.hash("src/new.st"));
    }
}

// S-2.3
#[test]
fn a_reader_sees_the_old_file_or_the_new_one() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let versions = ["a".repeat(500_000), "b".repeat(1_000_000)];
    let file = folder.path().join("src/main.st");
    fs::write(&file, &versions[0]).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let reader = {
        let (stop, versions) = (Arc::clone(&stop), versions.clone());
        thread::spawn(move || {
            let mut looks = 0;
            while !stop.load(Ordering::Relaxed) {
                let text = fs::read_to_string(&file).unwrap();
                assert!(versions.contains(&text), "{} bytes", text.len());
                looks += 1;
            }
            looks
        })
    };
    let mut hash = service.hash("src/main.st");
    for i in 1..50 {
        let reply = service.put("src/main.st", &versions[i % 2], Some(&hash));
        assert_eq!(reply.status, 200, "{}", reply.body);
        hash = reply.json()["hash"].as_str().unwrap().to_string();
    }
    stop.store(true, Ordering::Relaxed);
    assert!(reader.join().unwrap() > 0);
    // And nothing else is left.
    assert_eq!(all(&folder.path().join("src")).len(), 1);
}

// S-2.3
#[test]
fn a_service_that_is_killed_leaves_whole_files() {
    let folder = Folder::project();
    let src = folder.path().join("src");
    let versions = ["a".repeat(1_000_000), "b".repeat(1_000_000)];
    folder.write("src/main.st", &versions[0]);
    let mut hits = 0;
    for round in 0..30 {
        let mut service = Service::start(folder.path(), NO_PLC);
        // What the one before may have left is gone.
        assert_eq!(all(&src).len(), 1);
        let text = fs::read_to_string(src.join("main.st")).unwrap();
        assert!(versions.contains(&text), "{} bytes", text.len());
        let new = &versions[usize::from(text == versions[0])];
        let body = json!({"text": new, "hash": service.hash("src/main.st")}).to_string();
        let request = format!(
            "PUT /api/project/files/src/main.st HTTP/1.1\r\nHost: 127.0.0.1\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut client = service.connect();
        client.write_all(request.as_bytes()).unwrap();
        // From the begin of the write to somewhere after its end.
        let start = Instant::now();
        while fs::read_dir(&src).unwrap().count() == 1 && start.elapsed().as_millis() < 100 {}
        thread::sleep(Duration::from_micros(500 * round));
        service.kill();
        hits += usize::from(fs::read_dir(&src).unwrap().count() > 1);
    }
    assert!(hits > 0, "it was never killed in the middle of a write");
    println!("{hits} of 30 in the middle of a write");
}

// S-2.3
#[test]
fn what_a_killed_service_left_is_removed_at_the_start() {
    let folder = Folder::tested();
    let left = [
        ".program.1.tmp",
        "src/.program.4000000000.tmp",
        "src/lib/.program.22.tmp",
        "tests/.program.333.tmp",
    ];
    let kept = [
        ".program.x.tmp",
        "src/.program..tmp",
        "src/.program.1.tmp.st",
        "src/program.1.tmp",
        "build/.program.1.tmp",
        "docs/.program.1.tmp",
    ];
    for file in left.iter().chain(&kept) {
        folder.write(file, "x");
    }
    let _service = Service::start(folder.path(), NO_PLC);
    for file in left {
        assert!(!folder.path().join(file).exists(), "{file}");
    }
    for file in kept {
        assert!(folder.path().join(file).exists(), "{file}");
    }
}

// S-2.2
#[test]
fn a_read_only_file_is_not_changed() {
    let folder = Folder::project();
    let file = folder.path().join("src/main.st");
    let writable = fs::metadata(&file).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).unwrap();
    let service = Service::start(folder.path(), NO_PLC);
    let before = all(folder.path());
    let hash = service.hash("src/main.st");
    let delete = format!("/api/project/files/src/main.st?hash={hash}");
    let rename = json!({"from": "src/main.st", "to": "src/b.st", "hash": hash}).to_string();
    for reply in [
        service.put("src/main.st", "x", Some(&hash)),
        service.send("DELETE", &delete, ""),
        service.send("POST", "/api/project/rename", &rename),
    ] {
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert!(reply.error().contains("read-only"), "{}", reply.body);
    }
    assert!(before == all(folder.path()));
    fs::set_permissions(&file, writable).unwrap(); // so that the folder can be removed
}

// S-2.3
#[test]
fn text_is_written_as_it_came() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let text = "\u{feff}(* é 😀 *)\r\nPROGRAM Main\n\tx := 1;  \r\rEND_PROGRAM\n\n\"\\ \0";
    assert_eq!(service.put("src/text.st", text, None).status, 200);
    let file = folder.path().join("src/text.st");
    assert_eq!(fs::read(&file).unwrap(), text.as_bytes());
    let answer = service.get("/api/project/files/src/text.st").json();
    assert_eq!(answer["text"], text);
    assert_eq!(answer["path"], "src/text.st");
}

// S-2.3
#[cfg(unix)]
#[test]
fn a_file_keeps_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let file = folder.path().join("src/main.st");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o660)).unwrap();
    let hash = service.hash("src/main.st");
    assert_eq!(service.put("src/main.st", "x", Some(&hash)).status, 200);
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o660);
}

// S-2.4, S-2.5, S-3.1
#[test]
fn wrong_contents_are_saved_and_check_tells() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let hash = service.hash("src/main.st");
    let reply = service.put("src/main.st", "PROGRAM Main\n    x :=", Some(&hash));
    assert_eq!(reply.status, 200);
    let check = service.send("POST", "/api/project/check", "");
    assert_eq!(check.status, 200);
    let check = check.json();
    assert_eq!(check["ok"], false);
    assert_eq!(check["problems"][0]["file"], "src/main.st");

    // Somebody corrects it with an editor.
    folder.write("src/main.st", SOURCE);
    let check = service.send("POST", "/api/project/check", "").json();
    assert_eq!(check["ok"], true);
    let test = service.send("POST", "/api/project/test", "").json();
    assert_eq!(test["ok"], false);
    folder.write("tests/follow.toml", PASSING);
    let test = service.send("POST", "/api/project/test", "").json();
    assert_eq!(test["ok"], true);
}

// S-2.6
#[test]
fn a_file_gets_another_name() {
    let folder = Folder::project();
    folder.write("src/a.st", "abc");
    folder.write("src/b.st", "other");
    let service = Service::start(folder.path(), NO_PLC);
    let read = |path: &str| fs::read_to_string(folder.path().join(path)).unwrap();
    let rename = |from: &str, to: &str| {
        let body = json!({"from": from, "to": to, "hash": HASH_OF_ABC}).to_string();
        service.send("POST", "/api/project/rename", &body)
    };
    for to in ["src/b.st", "src/a.st"] {
        let reply = rename("src/a.st", to);
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert!(reply.error().contains("already"), "{}", reply.body);
    }
    assert_eq!(
        (read("src/a.st"), read("src/b.st")),
        ("abc".into(), "other".into())
    );

    let reply = rename("src/a.st", "src/new/c.st");
    let expected = json!({"path": "src/new/c.st", "hash": HASH_OF_ABC});
    assert_eq!((reply.status, reply.json()), (200, expected));
    assert_eq!(read("src/new/c.st"), "abc");
    assert!(!folder.path().join("src/a.st").exists());
    // On Windows this is the same file.
    let reply = rename("src/new/c.st", "src/new/C.st");
    assert_eq!(reply.status, 200, "{}", reply.body);
    let answer = service.get("/api/project").json();
    let expected = ["machine.toml", "src/b.st", "src/main.st", "src/new/C.st"];
    assert_eq!(paths(&answer["files"]), expected);
    assert_eq!(rename("src/a.st", "src/d.st").status, 404);

    let gone = format!("/api/project/files/src/new/C.st?hash={HASH_OF_ABC}");
    assert_eq!(service.send("DELETE", &gone, "").status, 200);
    assert!(!folder.path().join("src/new/C.st").exists());
    assert_eq!(service.send("DELETE", &gone, "").status, 404);
    service.logs("renamed src/a.st to src/new/c.st");
    service.logs("removed src/new/C.st");
}
