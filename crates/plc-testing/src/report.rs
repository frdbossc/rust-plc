//! What a scenario run produced.

use std::collections::BTreeMap;
use std::fmt;

use plc_vm::memory::{Channels, ANALOG_INPUTS, ANALOG_OUTPUTS, DIGITAL_INPUTS, DIGITAL_OUTPUTS};
use plc_vm::{IoBytes, Lines, Plain};
use serde::{Serialize, Serializer};

/// Starts left out by one task during a scenario run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TaskLeftOut {
    pub task: String,
    pub count: u64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct ScenarioResult {
    pub file: String,
    pub name: String,
    pub passed: bool,
    pub simulated_ms: f64,
    /// The failed checks of the step that stopped the scenario.
    pub failures: Vec<Failure>,
    /// A run-time error of the program.
    pub error: Option<String>,
    /// The last scans before a failure or run-time error. Empty when the scenario passed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trace: Vec<TraceEntry>,
    /// Starts left out by tasks whose previous run had not ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<TaskLeftOut>,
}

/// Process image snapshot after one scan.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TraceEntry {
    pub scan: u64,
    pub time_ms: f64,
    pub di: Vec<u8>,
    pub dq: Vec<u8>,
    pub ai: Vec<i16>,
    pub aq: Vec<i16>,
}

impl TraceEntry {
    /// Captures the digital and analog process image channels from `io`.
    pub fn from_io(scan: u64, time_ms: f64, io: &IoBytes) -> Self {
        Self {
            scan,
            time_ms,
            di: read_bytes(&io.inputs, DIGITAL_INPUTS),
            dq: read_bytes(&io.outputs, DIGITAL_OUTPUTS),
            ai: read_i16s(&io.inputs, ANALOG_INPUTS),
            aq: read_i16s(&io.outputs, ANALOG_OUTPUTS),
        }
    }
}

fn read_bytes(area: &[u8], channels: Channels) -> Vec<u8> {
    let start = channels.start as usize;
    let count = channels.count as usize;
    area.get(start..start + count).unwrap_or(&[]).to_vec()
}

fn read_i16s(area: &[u8], channels: Channels) -> Vec<i16> {
    let start = channels.start as usize;
    let count = channels.count as usize;
    let size = channels.size as usize;
    (0..count)
        .filter_map(|index| {
            let offset = start + index * size;
            let bytes: [u8; 2] = area.get(offset..offset + 2)?.try_into().ok()?;
            Some(i16::from_le_bytes(bytes))
        })
        .collect()
}

/// Statement coverage for one source file.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FileCoverage {
    pub file: String,
    pub covered_lines: usize,
    pub total_lines: usize,
    pub percent: f64,
    pub uncovered: Vec<u32>,
}

/// Statement coverage aggregated across all source files of a program.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Coverage {
    pub covered_lines: usize,
    pub total_lines: usize,
    pub percent: f64,
    pub files: Vec<FileCoverage>,
}

impl Coverage {
    /// Summarizes which executable source lines ran based on executed instruction addresses.
    pub fn from_executed(lines: &Lines, executed_pcs: &[bool]) -> Self {
        let mut by_file: BTreeMap<&str, BTreeMap<u32, bool>> = BTreeMap::new();
        for (index, entry) in lines.entries.iter().enumerate() {
            let Some(file) = lines.files.get(usize::from(entry.file)) else {
                continue;
            };
            let start = entry.pc as usize;
            let next_pc = lines
                .entries
                .get(index + 1)
                .map_or(executed_pcs.len(), |next| next.pc as usize);
            let end = next_pc.min(executed_pcs.len());
            let hit = start < end && executed_pcs[start..end].iter().any(|&ran| ran);
            let slot = by_file
                .entry(file.as_str())
                .or_default()
                .entry(entry.line)
                .or_insert(false);
            *slot |= hit;
        }

        let mut total_lines = 0;
        let mut covered_lines = 0;
        let mut files = Vec::with_capacity(by_file.len());
        for (file, line_map) in by_file {
            let file_total = line_map.len();
            let mut file_covered = 0;
            let mut uncovered = Vec::new();
            for (line, hit) in line_map {
                if hit {
                    file_covered += 1;
                } else {
                    uncovered.push(line);
                }
            }
            total_lines += file_total;
            covered_lines += file_covered;
            files.push(FileCoverage {
                file: file.to_string(),
                covered_lines: file_covered,
                total_lines: file_total,
                percent: coverage_percent(file_covered, file_total),
                uncovered,
            });
        }

        Self {
            covered_lines,
            total_lines,
            percent: coverage_percent(covered_lines, total_lines),
            files,
        }
    }
}

fn coverage_percent(covered: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        covered as f64 * 100.0 / total as f64
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Failure {
    /// Counts from 1.
    pub step: usize,
    pub line: usize,
    pub target: String,
    pub expected: Reading,
    pub actual: Reading,
    /// Extra context, such as when the owning task did not end a run in this step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A value of the program, in JSON as in the API.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading(pub Plain);

impl Serialize for Reading {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Plain::Bool(v) => serializer.serialize_bool(*v),
            // Only numbers of up to 32 bits come as `Integer`.
            Plain::Integer(v) => serializer.serialize_i64(*v as i64),
            Plain::Real(v) => serializer.serialize_f64(*v),
            Plain::Text(v) => serializer.serialize_str(v),
            Plain::Nothing => serializer.serialize_none(),
        }
    }
}

impl fmt::Display for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Plain::Bool(v) => write!(f, "{v}"),
            Plain::Integer(v) => write!(f, "{v}"),
            Plain::Real(v) => write!(f, "{v:?}"),
            Plain::Text(v) => write!(f, "{v:?}"),
            Plain::Nothing => f.write_str("no number"),
        }
    }
}

#[cfg(test)]
mod tests {
    use plc_vm::LineEntry;

    use super::*;

    #[test]
    fn coverage_deduplicates_lines_and_lists_uncovered() {
        let lines = Lines {
            files: vec!["src/main.st".to_string(), "src/helper.st".to_string()],
            entries: vec![
                LineEntry {
                    pc: 0,
                    file: 0,
                    line: 5,
                },
                LineEntry {
                    pc: 2,
                    file: 0,
                    line: 6,
                },
                // Second entry for the same line (e.g. loop or split expression).
                LineEntry {
                    pc: 4,
                    file: 0,
                    line: 5,
                },
                LineEntry {
                    pc: 6,
                    file: 1,
                    line: 10,
                },
            ],
        };
        let executed = [false, false, false, false, true, false, false, true];
        let cov = Coverage::from_executed(&lines, &executed);
        assert_eq!(cov.total_lines, 3);
        assert_eq!(cov.covered_lines, 2);
        assert_eq!(cov.files.len(), 2);
        assert_eq!(cov.files[0].file, "src/helper.st");
        assert_eq!(cov.files[0].covered_lines, 1);
        assert_eq!(cov.files[0].total_lines, 1);
        assert_eq!(cov.files[0].uncovered, Vec::<u32>::new());
        assert_eq!(cov.files[1].file, "src/main.st");
        assert_eq!(cov.files[1].covered_lines, 1);
        assert_eq!(cov.files[1].total_lines, 2);
        assert_eq!(cov.files[1].uncovered, vec![6]);
    }
}
