//! Every example with a program must load as it is.

use std::fs;
use std::path::Path;

use plc_project::Project;

#[test]
fn all_examples_with_a_program_load() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut loaded = 0;
    for entry in fs::read_dir(&examples).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("main.st").is_file() {
            continue;
        }
        let project = Project::load(&dir).unwrap_or_else(|e| panic!("{}:\n{e}", dir.display()));
        assert!(!project.source().unwrap().is_empty());
        assert!(!project.config.slots.is_empty());
        assert!(!project.tags.is_empty());
        loaded += 1;
    }
    assert!(loaded > 0, "no example with a main.st");
}
