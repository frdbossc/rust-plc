//! The text of a path. What is on the disk is tested in `tests/serve/files.rs`.

use std::fs;

use super::{claim, parts, Refused, MAX_NAME};

// S-2.1
#[test]
fn a_path_names_a_file_of_the_project() {
    for path in [
        "machine.toml",
        "tags.toml",
        "src/main.st",
        "src/MAIN.ST",
        "src/a/b c/d-e_f.g.st",
        "src/pömp.st",
        "src/console.st",
        "src/com10.st",
        "src/com.st",
        "src/a..b.st",
        "tests/a.toml",
        "tests/a/b.TOML",
    ] {
        let (mut found, file) = parts(path).unwrap();
        found.push(file);
        assert_eq!(found.join("/"), path);
    }
}

// S-2.1. All of this is refused on every system.
#[test]
fn every_other_path_is_refused_by_its_text() {
    for path in [
        // Not these files.
        "",
        "src",
        "tests",
        "src/x.toml",
        "tests/x.st",
        "x.st",
        "build/program.plcb",
        "src/st",
        "src/x.st.exe",
        "machine.toml/x.st",
        "src2/x.st",
        // Another case is another folder on Linux.
        "SRC/x.st",
        "Tests/x.toml",
        "MACHINE.toml",
        // To another folder.
        "..",
        "../src/x.st",
        "src/../x.st",
        "src/../../x.st",
        "src/./x.st",
        "./machine.toml",
        "src/.../x.st",
        "src/.. /x.st",
        "src/..\u{a0}/x.st",
        "/machine.toml",
        "/src/x.st",
        "//server/share/src/x.st",
        "src//x.st",
        "src/x.st/",
        r"\src\x.st",
        r"src\x.st",
        r"src/..\..\x.st",
        r"src/a\..\..\x.st",
        r"\\server\share\x.st",
        r"\\?\C:\x.st",
        "//?/C:/x.st",
        "//./pipe/x.st",
        "C:/x.st",
        "C:x.st",
        r"c:\x.st",
        "src/C:x.st",
        "file:///x.st",
        // Encoded once more than it was decoded.
        "src/%2e%2e/x.st",
        "src%2Fx.st",
        "src/%5c..%5cx.st",
        // Another stream of a file.
        "src/x.st:y.st",
        "src/x.st::$DATA",
        "src/x:y.st",
        "machine.toml::$DATA",
        // Hidden, or a name that Windows changes.
        ".git/config",
        "src/.x.st",
        "src/.git/x.st",
        ".st",
        "src/.st",
        "src/x.st.",
        "src/x.st ",
        "src/x.st. .",
        "src/ x.st",
        "src/a./x.st",
        "src/a /x.st",
        "src /x.st",
        "machine.toml ",
        // What else Windows doesn't take in a name.
        "src/*.st",
        "src/?.st",
        "src/<x>.st",
        "src/\"x\".st",
        "src/a|b.st",
        "src/a\0.st",
        "src/a\n.st",
        "src/a\u{7f}.st",
        "src/a\u{85}b.st",
    ] {
        assert!(parts(path).is_err(), "{path:?}");
    }
    for device in [
        "con", "PRN", "Aux", "nul", "COM0", "com1", "Com9", "lpt1", "LPT9", "COM¹", "lpt²", "COM³",
        "CONIN$", "conout$", "nul ", "nul.a",
    ] {
        for path in [format!("src/{device}.st"), format!("src/{device}.a/x.st")] {
            assert!(parts(&path).is_err(), "{path:?}");
        }
    }
    let name = "x".repeat(MAX_NAME - 3);
    assert!(parts(&format!("src/{name}.st")).is_ok());
    assert!(parts(&format!("src/{name}x.st")).is_err());
    assert!(parts(&format!("src/{}x.st", "x/".repeat(300))).is_err());
}

// S-2.2. Somebody else may make the file after the service has looked for it.
#[test]
fn a_name_for_a_new_file_is_taken_once() {
    let folder = std::env::temp_dir().join(format!("plcctl-claim-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let file = folder.join("x.st");
    assert!(claim(&file, "src/x.st").is_ok());
    fs::write(&file, "theirs").unwrap();
    let again = claim(&file, "src/x.st");
    let text = fs::read_to_string(&file).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    assert!(matches!(again, Err(Refused::Exists(_))), "{again:?}");
    assert_eq!(text, "theirs");
}
