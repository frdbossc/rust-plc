//! Every example must load as it is.

use std::fs;
use std::path::Path;

use plc_project::Project;

#[test]
fn all_examples_load() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut loaded = 0;
    for entry in fs::read_dir(&examples).unwrap() {
        let dir = entry.unwrap().path();
        let project = Project::load(&dir).unwrap_or_else(|e| panic!("{}:\n{e}", dir.display()));
        assert!(!project.sources().unwrap().is_empty());
        loaded += 1;
    }
    assert!(loaded > 0, "no example");
}
