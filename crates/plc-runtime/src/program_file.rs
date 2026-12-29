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
    // The limits, scan time and tasks are in machine.toml, so the hash of the sources doesn't
    // tell. The rest of the program is the same with another memory limit, when it fits in it.
    let limits = &project.config.limits;
    if artifact.program.steps_per_scan != limits.steps_per_scan {
        return Err(format!(
            "{shown} is made for {} steps in a scan, and machine.toml has {} now. {build}",
            artifact.program.steps_per_scan, limits.steps_per_scan
        ));
    }
    if artifact.program.steps_per_slice != limits.steps_per_slice {
        return Err(format!(
            "{shown} is made for {} steps in a slice, and machine.toml has {} now. {build}",
            artifact.program.steps_per_slice, limits.steps_per_slice
        ));
    }
    let scan_us = project.config.plc.scan_period_us;
    if u64::from(artifact.program.scan_us) != scan_us {
        return Err(format!(
            "{shown} is made for a scan time of {} us, and machine.toml has {} us now. {build}",
            artifact.program.scan_us, scan_us
        ));
    }
    check_tasks(&artifact, project, &shown.to_string(), &build)?;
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

fn check_tasks(
    artifact: &Artifact,
    project: &Project,
    shown: &str,
    build: &str,
) -> Result<(), String> {
    let built = &artifact.program.tasks;
    let configured = &project.config.tasks;
    if configured.is_empty() {
        let matches_default = built.len() == 1
            && built[0].every == 1
            && built[0].programs.len() == 1
            && artifact
                .program
                .functions
                .get(usize::from(built[0].programs[0]))
                .is_some_and(|f| built[0].name.eq_ignore_ascii_case(&f.name));
        if !matches_default {
            return Err(format!(
                "{shown} is made for [[tasks]], and machine.toml has none now. {build}"
            ));
        }
        return Ok(());
    }
    if built.len() != configured.len() {
        return Err(format!(
            "{shown} is made for {} task(s), and machine.toml has {} in [[tasks]] now. {build}",
            built.len(),
            configured.len()
        ));
    }
    for (got, want) in built.iter().zip(configured) {
        let same_programs = got.programs.len() == want.programs.len()
            && got.programs.iter().zip(&want.programs).all(|(&fn_idx, p)| {
                artifact
                    .program
                    .functions
                    .get(usize::from(fn_idx))
                    .is_some_and(|f| f.name.eq_ignore_ascii_case(&p.name))
            });
        if got.name != want.name || got.every != want.every_scans || !same_programs {
            return Err(format!(
                "{shown} is made for other [[tasks]] than machine.toml has now \
                 (task {:?} does not match {:?}). {build}",
                got.name, want.name
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use plc_lang::{Limits, SourceFile, TaskSpec};
    use plc_project::{parse_machine, Project};

    use super::load;

    fn temp_project(machine_toml: &str, st: &str, limits: &Limits, tasks: &[TaskSpec]) -> Project {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("plc-program-file-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("build")).unwrap();
        std::fs::write(root.join("src/main.st"), st).unwrap();
        let out = plc_lang::compile_tasks(
            &[SourceFile {
                path: "src/main.st".to_string(),
                text: st.as_bytes().to_vec(),
            }],
            limits,
            tasks,
        );
        let artifact = out
            .artifact
            .unwrap_or_else(|| panic!("{:#?}", out.diagnostics));
        std::fs::write(root.join("build/program.plcb"), artifact.encode()).unwrap();
        let config = parse_machine(machine_toml).unwrap();
        Project {
            root,
            config,
            tags: Vec::new(),
        }
    }

    fn cleanup(project: &Project) {
        let _ = std::fs::remove_dir_all(&project.root);
    }

    #[test]
    fn checks_steps_per_slice_scan_us_and_tasks() {
        let multi_st = "
PROGRAM Fast
VAR a : INT; END_VAR
    a := a + 1;
END_PROGRAM
PROGRAM Slow
VAR b : INT; END_VAR
    b := b + 1;
END_PROGRAM
";
        let multi_toml = r#"
[plc]
name = "P"
scan_period_us = 2000

[limits]
steps_per_slice = 50000

[[tasks]]
name = "fast"
every_ms = 2
programs = ["fast"]

[[tasks]]
name = "slow"
every_ms = 10
programs = ["SLOW"]

[[rack.slots]]
slot = 0
module = "CPU"
"#;
        let matching_limits = Limits {
            scan_us: 2_000,
            steps_per_slice: 50_000,
            ..Limits::default()
        };
        let matching_tasks = vec![
            TaskSpec {
                name: "fast".to_string(),
                every_scans: 1,
                programs: vec!["Fast".to_string()],
            },
            TaskSpec {
                name: "slow".to_string(),
                every_scans: 5,
                programs: vec!["Slow".to_string()],
            },
        ];

        // 1. Exact match (case-insensitive PROGRAM names) succeeds.
        let p = temp_project(multi_toml, multi_st, &matching_limits, &matching_tasks);
        assert!(load(&p).is_ok());

        // 2. Wrong steps_per_slice is refused.
        let mut p_slice = p.clone();
        p_slice.config.limits.steps_per_slice = 25_000;
        let err = load(&p_slice).unwrap_err();
        assert!(
            err.contains("50000 steps in a slice")
                && err.contains("25000")
                && err.contains("plcctl build"),
            "{err}"
        );

        // 3. Wrong scan_us is refused.
        let mut p_scan = p.clone();
        p_scan.config.plc.scan_period_us = 1_000;
        let err = load(&p_scan).unwrap_err();
        assert!(
            err.contains("2000 us") && err.contains("1000 us") && err.contains("plcctl build"),
            "{err}"
        );

        // 4. Task name mismatch is refused.
        let mut p_name = p.clone();
        p_name.config.tasks[1].name = "other".to_string();
        let err = load(&p_name).unwrap_err();
        assert!(
            err.contains("[[tasks]]") && err.contains("plcctl build"),
            "{err}"
        );

        // 5. Task every mismatch is refused.
        let mut p_every = p.clone();
        p_every.config.tasks[1].every_scans = 10;
        let err = load(&p_every).unwrap_err();
        assert!(
            err.contains("[[tasks]]") && err.contains("plcctl build"),
            "{err}"
        );

        // 6. Task program mismatch is refused.
        let mut p_prog = p.clone();
        p_prog.config.tasks[0].programs.swap(0, 0);
        p_prog.config.tasks[0].programs[0].name = "Slow".to_string();
        let err = load(&p_prog).unwrap_err();
        assert!(
            err.contains("[[tasks]]") && err.contains("plcctl build"),
            "{err}"
        );

        // 7. Task count mismatch is refused.
        let mut p_count = p.clone();
        p_count.config.tasks.pop();
        let err = load(&p_count).unwrap_err();
        assert!(
            err.contains("2 task(s)") && err.contains("1 in [[tasks]]"),
            "{err}"
        );

        // 8. Multi-task artifact loaded into a project without [[tasks]] is refused.
        let mut p_none = p.clone();
        p_none.config.tasks.clear();
        let err = load(&p_none).unwrap_err();
        assert!(
            err.contains("made for [[tasks]]") && err.contains("plcctl build"),
            "{err}"
        );
        cleanup(&p);

        // 9. Single-task artifact built with explicit task name != PROGRAM name is refused when
        //    machine.toml has no [[tasks]].
        let single_st = "PROGRAM Main VAR x : INT; END_VAR x := x + 1; END_PROGRAM";
        let single_toml = r#"
[plc]
name = "P"
scan_period_us = 1000

[[rack.slots]]
slot = 0
module = "CPU"
"#;
        let named_task = vec![TaskSpec {
            name: "fast".to_string(),
            every_scans: 1,
            programs: vec!["Main".to_string()],
        }];
        let p_named = temp_project(single_toml, single_st, &Limits::default(), &named_task);
        let err = load(&p_named).unwrap_err();
        assert!(
            err.contains("made for [[tasks]]") && err.contains("plcctl build"),
            "{err}"
        );
        cleanup(&p_named);
    }
}
