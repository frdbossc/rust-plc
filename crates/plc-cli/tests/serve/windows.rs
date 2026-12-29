//! What Windows does with names and files, and Linux doesn't.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::os::windows::fs::{symlink_dir, symlink_file, OpenOptionsExt};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::commands::plc_that_needs;
use crate::common::{Folder, MACHINE, SOURCE};
use crate::files::{all, paths, HASH_OF_ABC};
use crate::{Reply, Service, NO_PLC};

/// What others may do with a file while it is open.
const SHARE_NOTHING: u32 = 0;
const SHARE_READ: u32 = 1;

/// Needs no rights, unlike a symbolic link.
fn junction(link: &Path, target: &Path) {
    // For `cmd` a `/` begins an option.
    let [link, target] = [link, target].map(|path| path.display().to_string().replace('/', "\\"));
    let made = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link, target])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

/// The short name of a file or folder, such as `LONGNA~1.ST`. `None` when the drive has none.
fn short_name(path: &Path) -> Option<String> {
    let list = Command::new("cmd")
        .args([
            "/C",
            "for",
            "%I",
            "in",
            "(*)",
            "do",
            "@echo",
            "%~nxI/%~snxI",
        ])
        .args([
            "&",
            "for",
            "/D",
            "%I",
            "in",
            "(*)",
            "do",
            "@echo",
            "%~nxI/%~snxI",
        ])
        .current_dir(path.parent().unwrap())
        .output()
        .unwrap();
    let list = String::from_utf8(list.stdout).unwrap();
    let name = path.file_name().unwrap().to_str().unwrap();
    let mut names = list.lines().filter_map(|line| line.trim().split_once('/'));
    let (_, short) = names.find(|(long, _)| *long == name).expect("it is there");
    if short == name {
        println!("not tested, because this drive has no short names");
        return None;
    }
    Some(short.to_string())
}

fn rename(service: &Service, from: &str, to: &str, hash: &str) -> Reply {
    let body = json!({"from": from, "to": to, "hash": hash}).to_string();
    service.send("POST", "/api/project/rename", &body)
}

/// Every way to read or change the file at `path`.
fn every_request(service: &Service, path: &str) -> Vec<Reply> {
    let hash = service.hash("src/main.st");
    let url = format!("/api/project/files/{path}");
    vec![
        service.get(&url),
        service.put(path, "x", None),
        service.put(path, "x", Some(HASH_OF_ABC)),
        service.send("DELETE", &format!("{url}?hash={HASH_OF_ABC}"), ""),
        rename(service, path, "src/new.st", HASH_OF_ABC),
        rename(service, "src/main.st", path, &hash),
    ]
}

#[track_caller]
fn links_are_refused(folder: &Folder, outside: &Folder, links: &[&str], closed: &[&str]) {
    let before = (all(outside.path()), all(folder.path()));
    let service = Service::start(folder.path(), NO_PLC);
    for path in links {
        for reply in every_request(&service, path) {
            assert_eq!(reply.status, 400, "{path}: {}", reply.body);
            assert!(reply.error().contains("is a link"), "{}", reply.body);
        }
    }
    assert!(before == (all(outside.path()), all(folder.path())));
    let answer = service.get("/api/project").json();
    assert_eq!(paths(&answer["files"]), ["machine.toml", "src/main.st"]);
    assert_eq!(paths(&answer["closed"]), closed);
}

// S-2.1, S-2.7
#[test]
fn junctions_are_not_followed() {
    let outside = Folder::empty();
    outside.write("x.st", "abc");
    outside.write("sub/x.toml", "abc");
    // The start removes nothing behind a link.
    outside.write(".program.1.tmp", "abc");
    let folder = Folder::project();
    folder.write("inside/x.st", "abc");
    let at = |path: &str| folder.path().join(path);
    junction(&at("src/out"), outside.path());
    junction(&at("src/inside"), &at("inside"));
    junction(&at("src/x.st"), outside.path());
    junction(&at("tests"), outside.path());
    let links = [
        "src/out/x.st",
        "src/out/new.st",
        "src/out/new/x.st",
        "src/inside/x.st",
        "src/x.st",
        "tests/x.toml",
        "tests/sub/x.toml",
    ];
    let closed = ["src/inside", "src/out", "src/x.st", "tests"];
    links_are_refused(&folder, &outside, &links, &closed);
}

// S-2.1, S-2.7
#[test]
fn symbolic_links_are_not_followed() {
    let outside = Folder::empty();
    outside.write("x.st", "abc");
    let folder = Folder::project();
    let at = |path: &str| folder.path().join(path);
    // ERROR_PRIVILEGE_NOT_HELD: only for administrators, or in the mode for developers.
    match symlink_file(outside.path().join("x.st"), at("src/file.st")) {
        Err(e) if e.raw_os_error() == Some(1314) => {
            println!("not tested, because this user can't make symbolic links");
            return;
        }
        made => made.unwrap(),
    }
    symlink_file(outside.path().join("new.st"), at("src/broken.st")).unwrap();
    symlink_dir(outside.path(), at("src/out")).unwrap();
    let links = ["src/file.st", "src/broken.st", "src/out/x.st"];
    let closed = ["src/broken.st", "src/file.st", "src/out"];
    links_are_refused(&folder, &outside, &links, &closed);
}

// S-2.1: Windows opens a file under these names too, and would give it that name.
#[test]
fn a_file_has_one_name() {
    let folder = Folder::project();
    folder.write("src/Long name of a pump.st", "abc");
    folder.write("src/Long folder name/x.st", "abc");
    let short_file = short_name(&folder.path().join("src/Long name of a pump.st"));
    let short_folder = short_name(&folder.path().join("src/Long folder name"));
    let mut other_names = vec![
        "src/long name of a pump.st".to_string(),
        "src/LONG NAME OF A PUMP.ST".to_string(),
        "src/long folder name/x.st".to_string(),
        "src/Long folder name/X.st".to_string(),
    ];
    other_names.extend(short_file.map(|name| format!("src/{name}")));
    other_names.extend(short_folder.map(|name| format!("src/{name}/x.st")));
    let service = Service::start(folder.path(), NO_PLC);
    let before = all(folder.path());
    for path in &other_names {
        let real = fs::read(folder.path().join(path)).unwrap();
        assert_eq!(real, b"abc", "{path} is no other name");
        let path = path.replace(' ', "%20");
        let replies: Vec<_> = every_request(&service, &path);
        let states: Vec<_> = replies.iter().map(|reply| reply.status).collect();
        assert_eq!(states[..4], [404, 409, 409, 404], "{path}: {replies:?}");
        assert!(replies[1].error().contains("almost the same name"));
        assert_eq!(replies[2].json()["hash"], Value::Null);
    }
    // In JSON nothing is encoded.
    let hash = service.hash("src/main.st");
    for path in &other_names {
        let reply = rename(&service, path, "src/new.st", HASH_OF_ABC);
        assert_eq!(reply.status, 404, "{path}: {}", reply.body);
        let reply = rename(&service, "src/main.st", path, &hash);
        assert_eq!(reply.status, 409, "{path}: {}", reply.body);
    }
    for path in ["SRC/main.st", "Machine.toml"] {
        let reply = service.get(&format!("/api/project/files/{path}"));
        assert_eq!(reply.status, 400, "{path}: {}", reply.body);
    }
    assert!(before == all(folder.path()));
}

// S-2.6
#[test]
fn a_rename_can_change_only_the_case() {
    let folder = Folder::project();
    folder.write("src/pump.st", "abc");
    folder.write("src/É.st", "abc");
    folder.write("src/lib/x.st", "abc");
    let service = Service::start(folder.path(), NO_PLC);
    for (from, to) in [("src/pump.st", "src/Pump.ST"), ("src/É.st", "src/é.st")] {
        let reply = rename(&service, from, to, HASH_OF_ABC);
        assert_eq!(reply.status, 200, "{}", reply.body);
    }
    // Another file in the way stays, and a folder keeps its name.
    for (from, to) in [
        ("src/Pump.ST", "src/MAIN.st"),
        ("src/Pump.ST", "src/lib/X.st"),
        ("src/lib/x.st", "src/Lib/x.st"),
    ] {
        let reply = rename(&service, from, to, HASH_OF_ABC);
        assert_eq!(reply.status, 409, "{}", reply.body);
    }
    let answer = service.get("/api/project").json();
    let expected = [
        "machine.toml",
        "src/Pump.ST",
        "src/lib/x.st",
        "src/main.st",
        "src/é.st",
    ];
    assert_eq!(paths(&answer["files"]), expected);
    assert_eq!(service.hash("src/Pump.ST"), HASH_OF_ABC);
}

// S-2.7: the compiler finds these.
#[test]
fn a_part_of_the_project_in_another_case_is_closed() {
    let folder = Folder::empty();
    folder.write("Machine.toml", MACHINE);
    folder.write("Src/main.st", SOURCE);
    let service = Service::start(folder.path(), NO_PLC);
    let check = service.send("POST", "/api/project/check", "").json();
    assert_eq!(check["ok"], true, "{check}");
    let answer = service.get("/api/project").json();
    assert_eq!(answer["files"], json!([]));
    assert_eq!(paths(&answer["closed"]), ["machine.toml", "src"]);
    let reason = "its name is in another case";
    assert_eq!(answer["closed"][0]["reason"], reason);
}

// S-2.1
#[test]
fn devices_and_streams_are_no_files() {
    let folder = Folder::project();
    let stream = folder.path().join("src/main.st:x.st");
    fs::write(&stream, "abc").unwrap();
    let service = Service::start(folder.path(), NO_PLC);
    let before = all(folder.path());
    for path in [
        "src/main.st:x.st",
        "src/main.st:new.st",
        "src/main.st::$DATA",
        "src/new.st:x.st",
        "src/nul.st",
        "src/NUL",
        "src/con.st",
        "src/COM1.st",
        "src/aux/x.st",
        "src/conin$.st",
    ] {
        for reply in every_request(&service, path) {
            assert_eq!(reply.status, 400, "{path}: {}", reply.body);
            assert!(reply.error().contains("can't be used"), "{}", reply.body);
        }
    }
    assert!(before == all(folder.path()));
    assert_eq!(fs::read_to_string(&stream).unwrap(), "abc");
    let added = File::open(folder.path().join("src/main.st:new.st"));
    assert_eq!(added.unwrap_err().kind(), ErrorKind::NotFound);
}

fn open(file: &Path, share: u32) -> File {
    let mut options = File::options();
    options.read(true).write(true).share_mode(share);
    options.open(file).unwrap()
}

// S-2.2, S-2.3
#[test]
fn a_file_that_an_editor_keeps_open_is_not_changed() {
    let folder = Folder::project();
    let file = folder.path().join("src/main.st");
    let service = Service::start(folder.path(), NO_PLC);
    let hash = service.hash("src/main.st");
    let delete = format!("/api/project/files/src/main.st?hash={hash}");
    for share in [SHARE_NOTHING, SHARE_READ] {
        let editor = open(&file, share);
        // While somebody has it open for writing, others can't read it either.
        let read = service.get("/api/project/files/src/main.st");
        for reply in [
            read,
            service.put("src/main.st", "mine", Some(&hash)),
            service.send("DELETE", &delete, ""),
            rename(&service, "src/main.st", "src/b.st", &hash),
        ] {
            // Rust itself opens files so that others may write in them.
            if reply.status == 200 {
                assert_eq!(
                    (share, reply.json()["text"].as_str()),
                    (SHARE_READ, Some(SOURCE))
                );
                continue;
            }
            assert_eq!(reply.status, 409, "{}", reply.body);
            let error = reply.error();
            let text = "src/main.st: another program has it open";
            assert!(error.contains(text), "{error}");
        }
        drop(editor);
        assert_eq!(fs::read_to_string(&file).unwrap(), SOURCE);
        assert_eq!(all(&folder.path().join("src")).len(), 1);
    }
    // Most editors let others replace the file.
    let editor = File::open(&file).unwrap();
    let reply = service.put("src/main.st", "mine", Some(&hash));
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    drop(editor);
}

// S-2.2
#[test]
fn a_file_that_is_open_for_a_moment_is_waited_for() {
    let folder = Folder::project();
    let file = folder.path().join("src/main.st");
    let service = Service::start(folder.path(), NO_PLC);
    let for_a_moment = |saves: Option<&'static str>| {
        let mut other = open(&file, SHARE_NOTHING);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            if let Some(text) = saves {
                other.set_len(0).unwrap();
                other.write_all(text.as_bytes()).unwrap();
            }
        })
    };
    // A virus scanner.
    let hash = service.hash("src/main.st");
    let scanner = for_a_moment(None);
    let reply = service.put("src/main.st", "mine", Some(&hash));
    scanner.join().unwrap();
    assert_eq!(reply.status, 200, "{}", reply.body);
    // An editor. What it saves in this moment must not be lost.
    let hash = service.hash("src/main.st");
    let editor = for_a_moment(Some("abc"));
    let reply = service.put("src/main.st", "again", Some(&hash));
    editor.join().unwrap();
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(reply.json()["hash"], HASH_OF_ABC);
    assert_eq!(fs::read_to_string(&file).unwrap(), "abc");
}

// S-3.1
#[test]
fn a_program_file_that_is_open_is_an_error_with_the_reason() {
    let folder = Folder::tested();
    folder.write("build/program.plcb", "old");
    let file = folder.path().join("build/program.plcb");
    let stub = plc_that_needs(Duration::ZERO);
    let service = Service::start(folder.path(), &stub.url);
    let send = |command: &str| {
        let path = format!("/api/project/{command}");
        service.send("POST", &path, "").json()
    };
    let reader = open(&file, SHARE_READ);
    for (command, text) in [
        ("build", "another program has it open"),
        ("deploy", "the PLC has the new program, but"),
    ] {
        let answer = send(command);
        assert_eq!(answer["ok"], false);
        let error = answer["error"].as_str().unwrap();
        assert!(error.contains(text), "{error}");
        assert!(error.contains("another program has it open"), "{error}");
    }
    drop(reader);
    assert_eq!(fs::read_to_string(&file).unwrap(), "old");
    assert_eq!(files_of_build(&folder), 1);
    for command in ["build", "deploy"] {
        assert_eq!(send(command)["ok"], true);
    }
}

fn files_of_build(folder: &Folder) -> usize {
    fs::read_dir(folder.path().join("build")).unwrap().count()
}

// S-2.1
#[test]
fn a_path_can_be_longer_than_260_characters() {
    let folder = Folder::project();
    let service = Service::start(folder.path(), NO_PLC);
    let deep = format!("src/{0}/{0}", "x".repeat(120));
    let (old, new) = (
        format!("{deep}/{}.st", "y".repeat(100)),
        format!("{deep}/z.st"),
    );
    assert!(folder.path().join(&new).as_os_str().len() > 260);
    let text = "FUNCTION_BLOCK Deep\r\nEND_FUNCTION_BLOCK\r\n";
    let reply = service.put(&old, text, None);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let hash = service.hash(&old);
    assert_eq!(rename(&service, &old, &new, &hash).status, 200);
    let reply = service.put(&new, &(text.to_string() + "\r\n"), Some(&hash));
    assert_eq!(reply.status, 200, "{}", reply.body);
    let answer = service.get("/api/project").json();
    assert_eq!(
        paths(&answer["files"]),
        ["machine.toml", "src/main.st", &new]
    );
    let check = service.send("POST", "/api/project/check", "").json();
    assert_eq!(
        (&check["ok"], &check["problems"]),
        (&json!(true), &json!([]))
    );
    let hash = service.hash(&new);
    let delete = format!("/api/project/files/{new}?hash={hash}");
    assert_eq!(service.send("DELETE", &delete, "").status, 200);
}

// S-2.3
#[test]
fn a_project_with_crlf_works() {
    let folder = Folder::empty();
    let crlf = |text: &str| text.replace('\n', "\r\n");
    folder.write("machine.toml", &crlf(MACHINE));
    folder.write("tests/follow.toml", &crlf(crate::common::PASSING));
    let service = Service::start(folder.path(), NO_PLC);
    let source = crlf(SOURCE);
    assert_eq!(service.put("src/main.st", &source, None).status, 200);
    let written = fs::read(folder.path().join("src/main.st")).unwrap();
    assert_eq!(written, source.as_bytes());
    let answer = service.get("/api/project/files/src/main.st").json();
    assert_eq!(answer["text"], source);
    let test = service.send("POST", "/api/project/test", "").json();
    assert_eq!(test["ok"], true, "{test}");
}
