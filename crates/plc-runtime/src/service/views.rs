//! The answers of the service, in the shapes of `docs/design/phase-1.md`.

use plc_project::Address;
use plc_vm::{Artifact, ChangeReport};
use serde::Serialize;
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
    pub uptime_s: u64,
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
            period_us: service.period.as_micros() as u64,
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
}
