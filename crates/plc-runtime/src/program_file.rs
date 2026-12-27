//! Loads the compiled program of a project.

use std::fs;
use std::io::ErrorKind;

use plc_project::Project;
use plc_vm::v2::{source_hash, Artifact};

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
    Ok(artifact)
}
