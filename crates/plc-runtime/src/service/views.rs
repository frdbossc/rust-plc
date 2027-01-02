//! The answers of the service, in the shapes of `docs/design/phase-1.md`.

use std::fmt;

use plc_project::Address;
use plc_rt::monotonic_now_ns;
use plc_vm::{Artifact, ChangeReport};
use serde::{Serialize, Serializer};
use serde_json::Value as Json;

use crate::host::Frame;
use crate::state::State;
use crate::Image;

use super::{Service, NOT_CONFIRMED};

/// Bytes of all names in one [`ChangeView`].
const NAMES_IN_VIEW: usize = 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct StatusView {
    pub name: String,
    pub state: &'static str,
    pub fault: Option<FaultView>,
    /// The devices have confirmed that every output is off.
    pub outputs_off: bool,
    /// The outputs that are on because `[safe_outputs]` says so.
    pub safe_outputs: Vec<String>,
    /// What the PLC does by itself. `null` when it waits for a command or runs.
    pub recovery: Option<RecoveryView>,
    pub cycle: u64,
    pub period_us: u64,
    pub fieldbus: &'static str,
    /// Exchanges with the bus that got no answer in time, since the start of the process.
    pub lost_frames: u64,
    pub active_forces: usize,
    pub alarms: AlarmCountView,
    pub program: ProgramView,
    pub timing: TimingView,
    pub tasks: Vec<TaskView>,
    pub full_slice_us: Option<u32>,
    pub change: Option<WaitingChangeView>,
    pub uptime_s: u64,
}

/// Milliseconds derived from a scan count and `scan_us`. Whole milliseconds serialize as an
/// integer (e.g. `1`, `20`, `43`); fractional ones serialize as a float (e.g. `0.5`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Ms {
    us: u64,
}

impl Ms {
    pub fn from_scans(scans: u64, scan_us: u64) -> Self {
        Self {
            us: scans.saturating_mul(scan_us),
        }
    }

    pub fn as_seconds(self) -> f64 {
        self.us as f64 / 1_000_000.0
    }
}

impl Serialize for Ms {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.us.is_multiple_of(1_000) {
            serializer.serialize_u64(self.us / 1_000)
        } else {
            serializer.serialize_f64(self.us as f64 / 1_000.0)
        }
    }
}

impl fmt::Display for Ms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.us.is_multiple_of(1_000) {
            write!(f, "{}", self.us / 1_000)
        } else {
            write!(f, "{}", self.us as f64 / 1_000.0)
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TaskView {
    pub name: String,
    pub every_ms: Ms,
    pub starts: u64,
    pub ends: u64,
    pub left_out: u64,
    pub open_ms: Option<Ms>,
    pub longest_ms: Ms,
    pub longest_steps: u64,
}

#[derive(Debug, Serialize)]
pub struct WaitingChangeView {
    pub waits_for: Vec<String>,
    pub since_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct FaultView {
    pub code: u16,
    pub message: String,
}

/// How many alarms there are now.
#[derive(Debug, Serialize)]
pub struct AlarmCountView {
    pub active: u16,
    /// Nobody has acknowledged these yet.
    pub waiting: u16,
}

#[derive(Debug, Serialize)]
pub struct RecoveryView {
    /// STOP or RUN: the state after the fieldbus has started.
    pub then: &'static str,
    /// Until the next attempt. `null` while the fieldbus starts.
    pub in_s: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct ProgramView {
    pub crc: u32,
    pub ops: usize,
    pub layout_symbols: usize,
}

#[derive(Debug, Serialize)]
pub struct TimingView {
    pub avg_exec_us: f64,
    pub max_exec_us: f64,
    pub p99_jitter_us: u64,
    pub max_jitter_us: f64,
    pub overruns: u64,
}

fn us(ns: u64) -> f64 {
    ns as f64 / 1_000.0
}

fn safe_outputs(frame: &Frame) -> Vec<String> {
    let image = &frame.image;
    let is_on = |address: &Address| match *address {
        Address::Dq { byte, bit } => image.dq.get(byte.into(), bit),
        Address::Aq(channel) => image.aq[usize::from(channel)] != 0,
        _ => false,
    };
    match frame.has_safe_outputs {
        true => Address::all()
            .filter(is_on)
            .map(|a| a.to_string())
            .collect(),
        false => Vec::new(),
    }
}

impl StatusView {
    pub(super) fn new(
        service: &Service,
        frame: &Frame,
        active_forces: usize,
        artifact: &Artifact,
    ) -> Self {
        let outputs_off = service.are_outputs_off(frame);
        let safe_outputs = safe_outputs(frame);
        let fault = frame.fault.map(|fault| {
            let mut message = service.describe(fault);
            if !safe_outputs.is_empty() {
                message = format!("{message}. On by safe_outputs: {}", safe_outputs.join(", "));
            } else if frame.state == State::Fault && !outputs_off {
                message = format!("{message}. {NOT_CONFIRMED}");
            }
            FaultView {
                code: fault.cause.code(),
                message,
            }
        });
        let period_us = service.period.as_micros() as u64;
        let task_count = usize::from(frame.program.task_count).min(artifact.program.tasks.len());
        let tasks: Vec<TaskView> = artifact.program.tasks[..task_count]
            .iter()
            .zip(&frame.program.tasks[..task_count])
            .map(|(info, state)| TaskView {
                name: info.name.clone(),
                every_ms: Ms::from_scans(u64::from(info.every), period_us),
                starts: state.starts,
                ends: state.ends,
                left_out: state.left_out,
                open_ms: (state.open_scans > 0)
                    .then(|| Ms::from_scans(u64::from(state.open_scans), period_us)),
                longest_ms: Ms::from_scans(u64::from(state.longest_scans), period_us),
                longest_steps: state.longest_steps,
            })
            .collect();
        let change = frame.program.change_waiting.then(|| {
            let waits_for = artifact.program.tasks[..task_count]
                .iter()
                .enumerate()
                .filter(|(i, _)| (frame.program.change_waits_mask & (1u16 << i)) != 0)
                .map(|(_, info)| info.name.clone())
                .collect();
            let since_ms =
                monotonic_now_ns().saturating_sub(frame.program.change_since_ns) / 1_000_000;
            WaitingChangeView {
                waits_for,
                since_ms,
            }
        });
        Self {
            name: service.name.clone(),
            state: frame.state.as_str(),
            fault,
            outputs_off,
            safe_outputs,
            recovery: frame.next.map(|next| RecoveryView {
                then: next.as_str(),
                in_s: frame.retry_in.map(|left| left.as_secs_f64()),
            }),
            cycle: frame.cycle,
            period_us,
            fieldbus: service.bus.as_str(),
            lost_frames: service.lost_frames(),
            active_forces,
            alarms: AlarmCountView {
                active: frame.program.alarms_active,
                waiting: frame.program.alarms_waiting,
            },
            program: ProgramView {
                crc: artifact.program.id,
                ops: artifact.program.code.len(),
                layout_symbols: artifact.symbols.count(""),
            },
            timing: TimingView {
                avg_exec_us: us(frame.jitter.avg_exec_ns),
                max_exec_us: us(frame.jitter.max_exec_ns),
                p99_jitter_us: frame.jitter.p99_abs_jitter_us,
                max_jitter_us: us(frame.jitter.max_abs_jitter_ns),
                overruns: frame.jitter.overruns,
            },
            tasks,
            full_slice_us: frame.program.full_slice_us,
            change,
            uptime_s: service.started.elapsed().as_secs(),
        }
    }

    /// The Prometheus text format.
    pub fn metrics(&self) -> String {
        let mut out = String::new();
        let mut add = |name: &str, kind: &str, help: &str, value: String| {
            out += &format!("# HELP {name} {help}\n# TYPE {name} {kind}\n{name} {value}\n");
        };
        add(
            "plc_lost_frames_total",
            "counter",
            "Exchanges with the bus without an answer in time",
            self.lost_frames.to_string(),
        );
        for (name, help, count) in [
            (
                "plc_alarms_active",
                "Alarms that are active",
                self.alarms.active,
            ),
            (
                "plc_alarms_waiting",
                "Alarms that nobody has acknowledged yet",
                self.alarms.waiting,
            ),
        ] {
            add(name, "gauge", help, count.to_string());
        }
        let running = u8::from(self.state == "RUN");
        let fault = self.fault.as_ref().map_or(0, |fault| fault.code);
        let t = &self.timing;
        add(
            "plc_running",
            "gauge",
            "1 in RUN, otherwise 0",
            running.to_string(),
        );
        add(
            "plc_fault_code",
            "gauge",
            "0 without a fault",
            fault.to_string(),
        );
        add(
            "plc_outputs_off",
            "gauge",
            "1 when the devices have confirmed that every output is off",
            u8::from(self.outputs_off).to_string(),
        );
        add(
            "plc_cycles_total",
            "counter",
            "Scans since the start",
            self.cycle.to_string(),
        );
        add(
            "plc_overruns_total",
            "counter",
            "Scans that took too long",
            t.overruns.to_string(),
        );
        add(
            "plc_period_us",
            "gauge",
            "Scan time as set",
            self.period_us.to_string(),
        );
        add(
            "plc_exec_avg_us",
            "gauge",
            "Average time a scan needs",
            t.avg_exec_us.to_string(),
        );
        add(
            "plc_exec_max_us",
            "gauge",
            "Longest time a scan needed",
            t.max_exec_us.to_string(),
        );
        add(
            "plc_jitter_p99_us",
            "gauge",
            "99 % of the scans started within this time",
            t.p99_jitter_us.to_string(),
        );
        add(
            "plc_jitter_max_us",
            "gauge",
            "Largest error in the start of a scan",
            t.max_jitter_us.to_string(),
        );
        add(
            "plc_active_forces",
            "gauge",
            "Forced points",
            self.active_forces.to_string(),
        );
        add(
            "plc_uptime_seconds",
            "gauge",
            "Time since the start",
            self.uptime_s.to_string(),
        );
        if !self.tasks.is_empty() {
            out += "# HELP plc_task_left_out_total Starts of a task that were left out because its last run had not ended\n";
            out += "# TYPE plc_task_left_out_total counter\n";
            for task in &self.tasks {
                out += &format!(
                    "plc_task_left_out_total{{task=\"{}\"}} {}\n",
                    task.name, task.left_out
                );
            }
            out += "# HELP plc_task_longest_seconds Longest run of a task\n";
            out += "# TYPE plc_task_longest_seconds gauge\n";
            for task in &self.tasks {
                out += &format!(
                    "plc_task_longest_seconds{{task=\"{}\"}} {}\n",
                    task.name,
                    task.longest_ms.as_seconds()
                );
            }
        }
        out
    }
}

/// What an online change does with the variables. What isn't named keeps its value.
#[derive(Debug, Serialize)]
pub struct ChangeView {
    /// Of the new program.
    pub crc: u32,
    /// How many values are kept.
    pub kept: usize,
    /// These start with their start value.
    pub new: Vec<String>,
    /// The values of these are gone.
    pub lost: Vec<String>,
    /// These have another type now, and their start value.
    pub retyped: Vec<RetypedView>,
    /// References and interfaces that are `NULL` now, because what they pointed to is gone. A
    /// plan can't know them.
    pub cleared: Vec<String>,
    /// Names that are not in these lists, because there are too many.
    pub left_out: usize,
}

#[derive(Debug, Serialize)]
pub struct RetypedView {
    pub name: String,
    pub old: String,
    pub new: String,
}

impl ChangeView {
    pub(super) fn new(program: &Artifact, report: ChangeReport) -> Self {
        // A name can have thousands of characters.
        let mut room = NAMES_IN_VIEW;
        let mut left_out = report.left_out;
        let mut fits = |bytes: usize| {
            let rest = room.checked_sub(bytes);
            room = rest.unwrap_or(0);
            left_out += usize::from(rest.is_none());
            rest.is_some()
        };
        let names = |names: Vec<String>, fits: &mut dyn FnMut(usize) -> bool| {
            let names = names.into_iter().filter(|name| fits(name.len()));
            names.collect()
        };
        let lost = names(report.lost, &mut fits);
        let new = names(report.new, &mut fits);
        let cleared = names(report.cleared, &mut fits);
        let retyped = report.retyped.into_iter();
        let retyped = retyped
            .filter(|v| fits(v.path.len() + v.old.len() + v.new.len()))
            .map(|variable| RetypedView {
                name: variable.path,
                old: variable.old,
                new: variable.new,
            })
            .collect();
        Self {
            crc: program.program.id,
            kept: report.kept,
            new,
            lost,
            retyped,
            cleared,
            left_out,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct IoView {
    pub di: [u8; 8],
    pub dq: [u8; 8],
    pub ai: [i32; 8],
    pub aq: [i32; 8],
    pub encoders: [i32; 4],
}

impl From<&Image> for IoView {
    fn from(image: &Image) -> Self {
        Self {
            di: *image.di.as_bytes(),
            dq: *image.dq.as_bytes(),
            ai: image.ai,
            aq: image.aq,
            encoders: image.encoders_in.map(|encoder| encoder.position),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TagView {
    pub name: String,
    pub address: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub safety: bool,
    pub comment: String,
    /// `null` when the tag has no address and no variable has its name.
    pub value: Json,
    /// `"good"`, `"uncertain"`, or `"bad"`.
    pub quality: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ForceView {
    /// Without `%`.
    pub address: String,
    pub value: Json,
}

#[derive(Debug, Serialize)]
pub struct TraceView {
    pub frozen: bool,
    pub trigger_cycle: Option<u64>,
    /// Oldest first.
    pub samples: Vec<SampleView>,
}

#[derive(Debug, Serialize)]
pub struct SampleView {
    pub cycle: u64,
    pub di: [u8; 8],
    pub dq: [u8; 8],
    pub ai: [i32; 8],
    pub aq: [i32; 8],
    pub fault_code: u16,
    pub wakeup_jitter_us: i32,
    pub exec_us: u32,
    pub tasks_run: u16,
}

#[cfg(test)]
mod tests {
    use super::Ms;

    #[test]
    fn ms_serializes_whole_as_integer_and_fractional_as_float() {
        assert_eq!(
            serde_json::to_string(&Ms::from_scans(1, 1_000)).unwrap(),
            "1"
        );
        assert_eq!(
            serde_json::to_string(&Ms::from_scans(20, 1_000)).unwrap(),
            "20"
        );
        assert_eq!(
            serde_json::to_string(&Ms::from_scans(43, 1_000)).unwrap(),
            "43"
        );
        assert_eq!(
            serde_json::to_string(&Ms::from_scans(1, 500)).unwrap(),
            "0.5"
        );
        assert_eq!(
            serde_json::to_string(&Ms::from_scans(3, 250)).unwrap(),
            "0.75"
        );
        assert_eq!(serde_json::to_string(&Ms::from_scans(4, 250)).unwrap(), "1");
        assert_eq!(Ms::from_scans(20, 1_000).to_string(), "20");
        assert_eq!(Ms::from_scans(1, 500).to_string(), "0.5");
    }
}
