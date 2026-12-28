//! Loads the compiled program of a project.

use std::fs;
use std::io::ErrorKind;

use plc_project::Project;
use plc_vm::memory::DATA_START;
use plc_vm::{source_hash, Artifact};

/// The error is for the user: what is wrong and what to do about it.
pub fn load(project: &Project) -> Result<Artifact, String> {
    let path = project.artifact_path();
    let shown = path.display();
    let build = format!("Run: plcctl build {}", project.root.display());
    let bytes = fs::read(&path).map_err(|e| match e.kind() {
        ErrorKind::NotFound => format!("{shown} does not exist. {build}"),
        _ => format!("cannot read {shown}: {e}"),
    })?;
    let artifact = Artifact::decode(&bytes).map_err(|e| format!("{shown}: {e}. {build}"))?;
    let sources = project.sources().map_err(|e| e.to_string())?;
    if artifact.source_hash != source_hash(&sources) {
        return Err(format!(
            "{shown} is not made from the files in src. {build}"
        ));
    }
    // The limits are in machine.toml, so the hash of the sources doesn't tell. The rest of the
    // program is the same with another memory limit, when it fits in it.
    let limits = &project.config.limits;
    if artifact.program.steps_per_scan != limits.steps_per_scan {
        return Err(format!(
            "{shown} is made for {} steps in a scan, and machine.toml has {} now. {build}",
            artifact.program.steps_per_scan, limits.steps_per_scan
        ));
    }
    let needed = artifact.program.memory_len.saturating_sub(DATA_START);
    if needed > limits.memory_kib.saturating_mul(1024) {
        return Err(format!(
            "{shown} needs {} KiB of memory, and memory_kib of machine.toml is {} now. {build}",
            needed.div_ceil(1024),
            limits.memory_kib
        ));
    }
    Ok(artifact)
}
