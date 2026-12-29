//! Project tasks. CI runs the same steps: `cargo xtask <step>`.

mod rules;

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

type Step = fn(&Path) -> Result<(), String>;

const CI: &[(&str, Step)] = &[
    ("fmt", fmt),
    ("names", names),
    ("rules", rules::check),
    ("clippy", clippy),
    ("test", test),
    ("ethercat", ethercat),
    ("bench", bench),
    ("web", web),
    ("smoke", smoke),
];

fn main() -> ExitCode {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace root");
    let args: Vec<String> = env::args().skip(1).collect();
    let name = match args.as_slice() {
        [name] => name.as_str(),
        _ => return usage(),
    };
    if name == "ci" {
        return ci(root);
    }
    let Some((_, step)) = CI.iter().find(|(n, _)| *n == name) else {
        return usage();
    };
    match step(root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{name}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: cargo xtask <ci|fmt|names|rules|clippy|test|ethercat|bench|web|smoke>");
    ExitCode::from(2)
}

/// Runs every step, also after a failure.
fn ci(root: &Path) -> ExitCode {
    let mut summary = Vec::new();
    let mut failed = false;
    for (name, step) in CI {
        println!("\n=== {name}");
        let start = Instant::now();
        let result = step(root);
        let secs = start.elapsed().as_secs_f64();
        if let Err(e) = &result {
            eprintln!("{name}: {e}");
            failed = true;
        }
        let status = if result.is_ok() { "PASS" } else { "FAIL" };
        summary.push(format!("{status} {name:<8} {secs:>6.1} s"));
    }
    println!("\n{}", summary.join("\n"));
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn run(command: &mut Command) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|e| format!("cannot start {command:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{command:?} failed with {status}"))
    }
}

fn cargo(root: &Path, args: &str) -> Result<(), String> {
    let program = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    run(Command::new(program)
        .args(args.split_whitespace())
        .current_dir(root))
}

fn fmt(root: &Path) -> Result<(), String> {
    cargo(root, "fmt --all -- --check")
}

fn clippy(root: &Path) -> Result<(), String> {
    // Default features first: code behind `not(feature = ...)` is only checked here.
    cargo(root, "clippy --workspace --all-targets -- -D warnings")?;
    cargo(
        root,
        "clippy --workspace --all-features --all-targets -- -D warnings",
    )
}

fn test(root: &Path) -> Result<(), String> {
    cargo(root, "test --workspace --all-features")
}

/// Tests the web page and the mock of its API. Needs Node 18 or newer.
fn web(root: &Path) -> Result<(), String> {
    let dir = root.join("tests").join("web");
    let entries = fs::read_dir(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut tests: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| name.ends_with(".test.mjs") || name.ends_with(".test.js"))
        })
        .collect();
    tests.sort();
    if tests.is_empty() {
        return Err(format!("no web test files found in {}", dir.display()));
    }
    run(Command::new("node")
        .arg("--test")
        .args(&tests)
        .current_dir(root))
}

fn ethercat(root: &Path) -> Result<(), String> {
    cargo(root, "build -p plc-runtime --features ethercat")
}

/// Runs the VM and compiler benchmarks and fails on a clear slowdown.
fn bench(root: &Path) -> Result<(), String> {
    cargo(root, "bench -p plc-vm --bench scan -- --check")?;
    cargo(root, "bench -p plc-lang --bench compile -- --check")
}

/// Tests, builds and runs each example project with the release programs.
fn smoke(root: &Path) -> Result<(), String> {
    cargo(root, "build --release --bin plcctl --bin plc-runtime")?;
    // A relative CARGO_TARGET_DIR counts from the root, where cargo ran.
    let target = env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into());
    let release = root.join(target).join("release");
    let program = |name| Command::new(release.join(format!("{name}{}", env::consts::EXE_SUFFIX)));

    let examples = root.join("examples");
    let entries =
        fs::read_dir(&examples).map_err(|e| format!("cannot read {}: {e}", examples.display()))?;
    let mut projects: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.join("machine.toml").is_file())
        .collect();
    projects.sort();
    if projects.is_empty() {
        return Err("no example project".to_string());
    }
    for project in projects {
        println!("--- {}", project.display());
        // A copy, so nothing is left in the examples.
        let dir = env::temp_dir().join(format!("plc-smoke-{}", std::process::id()));
        let result = copy_folder(&project, &dir)
            .map_err(|e| format!("cannot copy {}: {e}", project.display()))
            .and_then(|()| run(program("plcctl").arg("test").arg(&dir)))
            .and_then(|()| run(program("plcctl").arg("build").arg(&dir)))
            .and_then(|()| {
                run(program("plc-runtime")
                    .arg("--project")
                    .arg(&dir)
                    .args("--fieldbus sim --no-rt --http off --duration-s 2".split(' ')))
            });
        let _ = fs::remove_dir_all(&dir);
        result?;
    }
    Ok(())
}

fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

const DEMO_WORDS: [&str; 4] = ["packaging", "conveyor", "heater", "sealing"];
const TEXT_EXTENSIONS: [&str; 6] = ["rs", "toml", "html", "css", "js", "md"];
const MAX_HITS_SHOWN: usize = 20;

fn has_demo_word(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    DEMO_WORDS.iter().any(|word| line.contains(word))
}

/// Fails when `crates/` still names the demo machine.
fn names(root: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    collect_text_files(&root.join("crates"), &mut files)
        .map_err(|e| format!("cannot walk crates/: {e}"))?;
    files.sort();
    let mut hits = 0;
    for file in files {
        let bytes = fs::read(&file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        for (index, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
            if has_demo_word(line) {
                hits += 1;
                if hits <= MAX_HITS_SHOWN {
                    let path = file.strip_prefix(root).unwrap_or(&file);
                    println!("{}:{}", path.display(), index + 1);
                }
            }
        }
    }
    if hits == 0 {
        Ok(())
    } else {
        Err(format!("{hits} lines name the demo machine"))
    }
}

fn collect_text_files(dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect_text_files(&path, files)?;
        } else if path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| TEXT_EXTENSIONS.iter().any(|t| ext.eq_ignore_ascii_case(t)))
        {
            files.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::has_demo_word;

    #[test]
    fn finds_demo_words_in_any_case() {
        assert!(has_demo_word("let x = Conveyor::new();"));
        assert!(has_demo_word("examples/PACKAGING-cell"));
        assert!(has_demo_word("heater_on, SealingBar"));
        assert!(!has_demo_word(
            "let axis = Axis::new(); // seal, heat, pack"
        ));
        assert!(!has_demo_word(""));
    }
}
