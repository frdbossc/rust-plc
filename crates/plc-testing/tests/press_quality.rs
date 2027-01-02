//! Random-input, multi-scan invariant and preemption tests for `examples/press-quality`.
//!
//! Runs the real two-task project (`Press` at 1 ms, `Quality` at 20 ms) across thousands of scans,
//! multiple deterministic seeds, and tight `steps_per_slice` budgets that preempt `Quality`
//! mid-`FOR`-loop while `Press` keeps sampling.
//!
//! The Rust reference oracle is completely decoupled from `Press`'s internal sampling index: it
//! derives expected debounced strokes, `Highest`, and `Work` purely from external I/O inputs and
//! the external `PressEnable` output (`%QX0.0`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use plc_lang::{compile_tasks, Limits, SourceFile, TaskSpec};
use plc_project::Project;
use plc_vm::{plan, Artifact, Filter, IoBytes, Machine, Value};

const ZERO_RAW_FORCE: i16 = 1000;
const MIN_RAW_FORCE: i16 = 500;
const MAX_RAW_FORCE: i16 = 13000;

/// Simple deterministic SplitMix64 PRNG (no extra crate dependency).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
        (self.next_u64() % denominator) < numerator
    }

    fn range_usize(&mut self, low: usize, high_inclusive: usize) -> usize {
        low + (self.next_u64() as usize % (high_inclusive - low + 1))
    }

    fn range_i16(&mut self, low: i16, high_inclusive: i16) -> i16 {
        let span = (i32::from(high_inclusive) - i32::from(low) + 1) as u64;
        (i32::from(low) + (self.next_u64() % span) as i32) as i16
    }
}

/// Independent Rust model of the 3 ms symmetric switch debounce filter (purely from `%IX0.1`).
#[derive(Default)]
struct DebounceOracle {
    state: bool,
    on_ms: Option<u32>,
    off_ms: Option<u32>,
}

impl DebounceOracle {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn step(&mut self, raw_signal: bool) -> bool {
        let on_in = raw_signal && !self.state;
        let on_q = if on_in {
            let next = match self.on_ms {
                None => 0,
                Some(t) => (t + 1).min(3),
            };
            self.on_ms = Some(next);
            next >= 3
        } else {
            self.on_ms = None;
            false
        };

        let off_in = !raw_signal && self.state;
        let off_q = if off_in {
            let next = match self.off_ms {
                None => 0,
                Some(t) => (t + 1).min(3),
            };
            self.off_ms = Some(next);
            next >= 3
        } else {
            self.off_ms = None;
            false
        };

        if on_q {
            self.state = true;
        } else if off_q {
            self.state = false;
        }
        self.state
    }
}

fn compile_example(steps_per_slice: u32) -> (Artifact, u64) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/press-quality");
    let project = Project::load(&dir).unwrap_or_else(|e| panic!("failed to load example: {e}"));
    let sources = project
        .sources()
        .unwrap_or_else(|e| panic!("failed to read sources: {e}"));
    let files: Vec<SourceFile> = sources
        .into_iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    let limits = Limits {
        memory: project.config.limits.memory_kib * 1024,
        steps_per_scan: project.config.limits.steps_per_scan,
        steps_per_slice,
        scan_us: project.config.plc.scan_period_us as u32,
        call_memory: project.config.limits.call_memory_kib * 1024,
    };
    let tasks: Vec<TaskSpec> = project
        .config
        .tasks
        .iter()
        .map(|t| TaskSpec {
            name: t.name.clone(),
            every_scans: t.every_scans,
            programs: t.programs.iter().map(|p| p.name.clone()).collect(),
        })
        .collect();
    let output = compile_tasks(&files, &limits, &tasks);
    assert!(
        output.diagnostics.is_empty(),
        "expected zero diagnostics, got {:?}",
        output.diagnostics
    );
    let artifact = output.artifact.expect("example should compile");
    let roundtrip = Artifact::decode(&artifact.encode()).expect("artifact decodes");
    (roundtrip, project.config.plc.scan_period_us)
}

#[derive(Copy, Clone, Debug)]
struct Inputs {
    safety_ok: bool,
    is_down: bool,
    start_button: bool,
    stop_ok: bool,
    reset_button: bool,
    sensor: i16,
}

impl Inputs {
    fn write_to(&self, io: &mut IoBytes) {
        let bits = u8::from(self.safety_ok)
            | (u8::from(self.is_down) << 1)
            | (u8::from(self.start_button) << 2)
            | (u8::from(self.stop_ok) << 3)
            | (u8::from(self.reset_button) << 4);
        io.inputs[0] = bits;
        io.inputs[64..66].copy_from_slice(&self.sensor.to_le_bytes());
    }
}

#[derive(Copy, Clone, Debug)]
struct Outputs {
    press_enable: bool,
    reject_valve: bool,
    alarm_lamp: bool,
    run_lamp: bool,
}

impl Outputs {
    fn read_from(io: &IoBytes) -> Self {
        let bits = io.outputs[0];
        Self {
            press_enable: (bits & 1) != 0,
            reject_valve: ((bits >> 1) & 1) != 0,
            alarm_lamp: ((bits >> 2) & 1) != 0,
            run_lamp: ((bits >> 3) & 1) != 0,
        }
    }
}

/// Publicly observable status, fault, handoff, and retained counter handles.
/// Intentionally excludes internal sampling index `Press.i`.
struct Handles {
    any_fault: plc_vm::Leaf,
    stuck_fault: plc_vm::Leaf,
    sensor_fault: plc_vm::Leaf,
    overrun_fault: plc_vm::Leaf,
    strokes_total: plc_vm::Leaf,
    strokes_good: plc_vm::Leaf,
    strokes_rejected: plc_vm::Leaf,
    last_stroke_num: plc_vm::Leaf,
    last_stroke_count: plc_vm::Leaf,
    last_verdict_num: plc_vm::Leaf,
    last_verdict_good: plc_vm::Leaf,
    last_verdict_highest: plc_vm::Leaf,
    last_verdict_work: plc_vm::Leaf,
}

impl Handles {
    fn resolve(artifact: &Artifact) -> Self {
        let find = |path: &str| {
            artifact
                .symbols
                .find(path)
                .unwrap_or_else(|| panic!("missing symbol {path}"))
        };
        Self {
            any_fault: find("Press.AnyFault"),
            stuck_fault: find("Press.StuckFault.Q1"),
            sensor_fault: find("Press.SensorFault.Q1"),
            overrun_fault: find("Press.QualityOverrunFault.Q1"),
            strokes_total: find("Press.StrokesTotal"),
            strokes_good: find("Press.StrokesGood"),
            strokes_rejected: find("Press.StrokesRejected"),
            last_stroke_num: find("LastStroke.Number"),
            last_stroke_count: find("LastStroke.Count"),
            last_verdict_num: find("LastVerdict.Number"),
            last_verdict_good: find("LastVerdict.IsGood"),
            last_verdict_highest: find("LastVerdict.Highest"),
            last_verdict_work: find("LastVerdict.Work"),
        }
    }

    fn read_bool(&self, artifact: &Artifact, machine: &Machine, leaf: plc_vm::Leaf) -> bool {
        match artifact.symbols.read(&leaf, machine.data()).unwrap() {
            Value::Bool(v) => v,
            other => panic!("expected Bool, got {other:?}"),
        }
    }

    fn read_int(&self, artifact: &Artifact, machine: &Machine, leaf: plc_vm::Leaf) -> i16 {
        match artifact.symbols.read(&leaf, machine.data()).unwrap() {
            Value::Int(v) => v.try_into().unwrap(),
            other => panic!("expected Int, got {other:?}"),
        }
    }

    fn read_udint(&self, artifact: &Artifact, machine: &Machine, leaf: plc_vm::Leaf) -> u32 {
        match artifact.symbols.read(&leaf, machine.data()).unwrap() {
            Value::Uint(v) => v.try_into().unwrap(),
            other => panic!("expected Uint, got {other:?}"),
        }
    }

    fn read_real(&self, artifact: &Artifact, machine: &Machine, leaf: plc_vm::Leaf) -> f32 {
        match artifact.symbols.read(&leaf, machine.data()).unwrap() {
            Value::Real(v) => v,
            other => panic!("expected Real, got {other:?}"),
        }
    }
}

#[derive(Copy, Clone, Debug)]
struct ExpectedVerdict {
    count: usize,
    highest: f32,
    work: f32,
    is_good: bool,
}

#[derive(Copy, Clone, Debug)]
enum StrokeProfile {
    Good,
    HighForce,
    LowWork,
    Overlength,
    NegativeOffset,
    BounceGlitch,
    FastOverrun,
}

#[derive(Default)]
struct Stats {
    strokes_completed: u64,
    verdicts_checked: u64,
    good_verdicts: u64,
    bad_verdicts: u64,
    reject_pulses_fired: u64,
    stuck_faults_seen: u64,
    sensor_faults_seen: u64,
    overrun_faults_seen: u64,
    stop_restarts: u64,
    power_restarts: u64,
    quality_preemptions: u64,
}

fn simulate_seed(
    artifact: &Artifact,
    handles: &Handles,
    period_us: u64,
    seed: u64,
    total_scans: usize,
) -> Stats {
    let mut rng = Rng::new(seed);
    let mut machine = Machine::new(Arc::clone(&artifact.program));
    let mut io = IoBytes::default();
    let mut stats = Stats::default();

    // Input generator state.
    let mut safety_ok = true;
    let mut stop_ok = true;
    let mut start_button = rng.chance(1, 2); // sometimes stuck at power-up
    let mut reset_button = rng.chance(1, 3);
    let mut down_remaining: usize = 0;
    let mut gap_remaining: usize = 5;
    let mut profile = StrokeProfile::Good;
    let mut base_raw: i16 = 6000;
    let mut sensor_fault_remaining: usize = 0;
    let mut fault_raw: i16 = ZERO_RAW_FORCE;
    let mut bounce_dropout_remaining: usize = 0;
    let mut fast_followup = false;

    // Decoupled Rust oracle state (never reads Press.i).
    let mut debounce = DebounceOracle::default();
    let mut prev_press_enable = false;
    let mut prev_start_button = false;
    let mut just_restarted = true;
    let mut prev_total: u32 = 0;
    let mut prev_good: u32 = 0;
    let mut prev_rejected: u32 = 0;
    let mut prev_stroke_num: u32 = 0;
    let mut prev_verdict_num: u32 = 0;
    let mut reject_on_streak: u32 = 0;
    let mut oracle_samples: Vec<i16> = Vec::with_capacity(200);
    let mut recorded_strokes: HashMap<u32, ExpectedVerdict> = HashMap::new();

    for scan in 1..=total_scans {
        if machine.is_open() {
            stats.quality_preemptions += 1;
        }

        if scan > 20 && rng.chance(1, 900) {
            let power_cycle = rng.chance(1, 3);
            io.outputs.fill(0);
            if power_cycle {
                let before_total = handles.read_udint(artifact, &machine, handles.strokes_total);
                let before_good = handles.read_udint(artifact, &machine, handles.strokes_good);
                let before_rejected =
                    handles.read_udint(artifact, &machine, handles.strokes_rejected);
                let old =
                    std::mem::replace(&mut machine, Machine::new(Arc::clone(&artifact.program)));
                let (mut restore_plan, _) =
                    plan(&artifact.symbols, &artifact.symbols, Filter::Retained).unwrap();
                machine.restore(old.data(), old.now_ns(), &mut restore_plan);

                assert_eq!(
                    handles.read_udint(artifact, &machine, handles.strokes_total),
                    before_total,
                    "seed={seed} scan={scan}: StrokesTotal lost across power restart"
                );
                assert_eq!(
                    handles.read_udint(artifact, &machine, handles.strokes_good),
                    before_good,
                    "seed={seed} scan={scan}: StrokesGood lost across power restart"
                );
                assert_eq!(
                    handles.read_udint(artifact, &machine, handles.strokes_rejected),
                    before_rejected,
                    "seed={seed} scan={scan}: StrokesRejected lost across power restart"
                );
                debounce.reset();
                prev_stroke_num = 0;
                prev_verdict_num = 0;
                oracle_samples.clear();
                recorded_strokes.clear();
                stats.power_restarts += 1;
            } else {
                machine.drop_runs();
                stats.stop_restarts += 1;
            }
            prev_press_enable = false;
            just_restarted = true;
            reject_on_streak = 0;
            if rng.chance(1, 3) {
                start_button = true;
            }
            if rng.chance(1, 3) {
                reset_button = true;
            }
        } else {
            if !safety_ok {
                if rng.chance(1, 20) {
                    safety_ok = true;
                }
            } else if rng.chance(1, 800) {
                safety_ok = false;
            }

            if !stop_ok {
                if rng.chance(1, 15) {
                    stop_ok = true;
                }
            } else if rng.chance(1, 700) {
                stop_ok = false;
            }

            let any_fault_before = handles.read_bool(artifact, &machine, handles.any_fault);

            if reset_button {
                if rng.chance(2, 3) {
                    reset_button = false;
                }
            } else if (any_fault_before && rng.chance(1, 6)) || rng.chance(1, 120) {
                reset_button = true;
            }

            if start_button {
                if rng.chance(2, 3) {
                    start_button = false;
                }
            } else if (!prev_press_enable
                && safety_ok
                && stop_ok
                && !any_fault_before
                && rng.chance(1, 5))
                || rng.chance(1, 90)
            {
                start_button = true;
            }
        }

        // Update press ram-down (`RawIsDown`) and load-cell (`Sensor`) signals.
        let mut raw_is_down = false;
        if down_remaining > 0 {
            down_remaining -= 1;
            if bounce_dropout_remaining > 0 {
                bounce_dropout_remaining -= 1;
                raw_is_down = false;
            } else if down_remaining > 6 && rng.chance(1, 140) {
                // Inject a 1-2 ms contact dropout mid-stroke to exercise SwitchFilter.
                bounce_dropout_remaining = rng.range_usize(1, 2) - 1;
                raw_is_down = false;
            } else {
                raw_is_down = true;
            }
            if down_remaining == 0 {
                gap_remaining = if matches!(profile, StrokeProfile::FastOverrun) {
                    fast_followup = !fast_followup;
                    4 // immediately follow with another short stroke to test QualityOverrunFault
                } else {
                    fast_followup = false;
                    rng.range_usize(24, 55)
                };
            }
        } else if gap_remaining > 0 {
            gap_remaining -= 1;
        } else if prev_press_enable || rng.chance(1, 35) {
            if fast_followup {
                profile = StrokeProfile::FastOverrun;
                down_remaining = rng.range_usize(4, 5);
                base_raw = rng.range_i16(5000, 7000);
            } else {
                let roll = rng.next_u64() % 100;
                (profile, down_remaining, base_raw) = if roll < 38 {
                    (
                        StrokeProfile::Good,
                        rng.range_usize(50, 110),
                        rng.range_i16(5800, 8800), // 480..780 N
                    )
                } else if roll < 58 {
                    (
                        StrokeProfile::HighForce,
                        rng.range_usize(35, 80),
                        rng.range_i16(10200, 12500), // 920..1150 N (>= 900 N bad)
                    )
                } else if roll < 73 {
                    (
                        StrokeProfile::LowWork,
                        rng.range_usize(10, 35),
                        rng.range_i16(1500, 5200), // 50..420 N (low work bad)
                    )
                } else if roll < 82 {
                    (
                        StrokeProfile::Overlength,
                        rng.range_usize(206, 235), // > 200 ms -> trips StuckFault!
                        rng.range_i16(5500, 7500),
                    )
                } else if roll < 88 {
                    (
                        StrokeProfile::FastOverrun,
                        rng.range_usize(4, 5), // back-to-back short pair -> triggers QualityOverrunFault
                        rng.range_i16(5000, 7000),
                    )
                } else if roll < 94 {
                    (
                        StrokeProfile::NegativeOffset,
                        rng.range_usize(15, 35),
                        rng.range_i16(MIN_RAW_FORCE, ZERO_RAW_FORCE - 1), // -50..-0.1 N
                    )
                } else {
                    (
                        StrokeProfile::BounceGlitch,
                        rng.range_usize(1, 2), // 1-2 ms bounce -> filtered out!
                        rng.range_i16(5000, 8000),
                    )
                };
            }
            bounce_dropout_remaining = 0;
            raw_is_down = true;
        }

        // Compute live-zero load-cell reading (1000 = 0 N, 500..13000 valid, < 500 or > 13000 fault).
        let sensor = if sensor_fault_remaining > 0 {
            sensor_fault_remaining -= 1;
            fault_raw
        } else if rng.chance(1, 1000) {
            sensor_fault_remaining = rng.range_usize(1, 10);
            fault_raw = if rng.chance(1, 2) {
                rng.range_i16(MAX_RAW_FORCE + 1, 25000) // overload
            } else {
                rng.range_i16(0, MIN_RAW_FORCE - 1) // open wire (0 V) or under-range
            };
            fault_raw
        } else if raw_is_down {
            let jitter = rng.range_i16(-200, 200);
            let raw = i32::from(base_raw) + i32::from(jitter);
            match profile {
                StrokeProfile::NegativeOffset => {
                    raw.clamp(i32::from(MIN_RAW_FORCE), i32::from(ZERO_RAW_FORCE - 1)) as i16
                }
                StrokeProfile::HighForce => raw.clamp(10050, i32::from(MAX_RAW_FORCE - 100)) as i16,
                _ => raw.clamp(i32::from(ZERO_RAW_FORCE), 9800) as i16,
            }
        } else {
            rng.range_i16(980, 1020) // healthy idle around live-zero 1000 (0 N +/- 2 N)
        };

        let verdict_num_before_scan =
            handles.read_udint(artifact, &machine, handles.last_verdict_num);

        let inputs = Inputs {
            safety_ok,
            is_down: raw_is_down,
            start_button,
            stop_ok,
            reset_button,
            sensor,
        };
        inputs.write_to(&mut io);

        // Execute one 1 ms scan and assert zero VM faults (Invariant 7).
        machine
            .scan(period_us * 1000, &mut io)
            .unwrap_or_else(|fault| {
                panic!(
                    "VM fault at seed={seed} scan={scan}: {}",
                    fault.message(&artifact.program, &artifact.symbols, &artifact.lines)
                )
            });

        let debounced_is_down = debounce.step(raw_is_down);

        let out = Outputs::read_from(&io);
        let any_fault = handles.read_bool(artifact, &machine, handles.any_fault);
        let stuck_fault = handles.read_bool(artifact, &machine, handles.stuck_fault);
        let sensor_fault = handles.read_bool(artifact, &machine, handles.sensor_fault);
        let overrun_fault = handles.read_bool(artifact, &machine, handles.overrun_fault);
        let strokes_total = handles.read_udint(artifact, &machine, handles.strokes_total);
        let strokes_good = handles.read_udint(artifact, &machine, handles.strokes_good);
        let strokes_rejected = handles.read_udint(artifact, &machine, handles.strokes_rejected);
        let last_stroke_num = handles.read_udint(artifact, &machine, handles.last_stroke_num);
        let last_stroke_count = handles.read_int(artifact, &machine, handles.last_stroke_count);
        let last_verdict_num = handles.read_udint(artifact, &machine, handles.last_verdict_num);
        let last_verdict_good = handles.read_bool(artifact, &machine, handles.last_verdict_good);
        let last_verdict_highest =
            handles.read_real(artifact, &machine, handles.last_verdict_highest);
        let last_verdict_work = handles.read_real(artifact, &machine, handles.last_verdict_work);

        assert!(
            out.run_lamp,
            "seed={seed} scan={scan}: RunLamp must always be ON after a scan"
        );

        // Invariant 1: Safety & Stop immediately kill PressEnable and RejectValve.
        if !safety_ok || !stop_ok {
            assert!(
                !out.press_enable && !out.reject_valve,
                "seed={seed} scan={scan}: safety_ok={safety_ok} stop_ok={stop_ok} => out={out:?}"
            );
        }

        // Invariant 2: AnyFault immediately kills PressEnable & RejectValve and lights AlarmLamp.
        assert_eq!(
            any_fault,
            stuck_fault || sensor_fault || overrun_fault,
            "seed={seed} scan={scan}: AnyFault mismatch"
        );
        assert_eq!(
            out.alarm_lamp, any_fault,
            "seed={seed} scan={scan}: AlarmLamp must match AnyFault"
        );
        if any_fault {
            assert!(
                !out.press_enable && !out.reject_valve,
                "seed={seed} scan={scan}: AnyFault active => out={out:?}"
            );
        }
        if stuck_fault {
            stats.stuck_faults_seen += 1;
        }
        if sensor_fault {
            stats.sensor_faults_seen += 1;
        }
        if overrun_fault {
            stats.overrun_faults_seen += 1;
        }

        // Invariant 3: PressEnable NEVER turns on without a genuine Start rising edge after scan 1,
        // AND NEVER turns on while RawIsDown or debounced IsDown is active!
        if !prev_press_enable && out.press_enable {
            assert!(
                !just_restarted,
                "seed={seed} scan={scan}: PressEnable turned on during first scan after restart"
            );
            assert!(
                start_button && !prev_start_button,
                "seed={seed} scan={scan}: PressEnable turned on without StartButton rising edge"
            );
            assert!(
                safety_ok && stop_ok && !any_fault && !raw_is_down && !debounced_is_down,
                "seed={seed} scan={scan}: PressEnable turned on while unsafe, faulted, or ram down \
                 (raw_down={raw_is_down}, debounced_down={debounced_is_down})"
            );
        }

        // Invariant 4: RejectValve never fires before first stroke or when disabled, is bounded to
        // a 150 ms pulse per bad verdict, and every StrokesRejected increment fires RejectValve.
        if last_stroke_num == 0 || last_verdict_num == 0 || !out.press_enable {
            assert!(
                !out.reject_valve,
                "seed={seed} scan={scan}: RejectValve ON with stroke={last_stroke_num}, \
                 verdict={last_verdict_num}, enable={}",
                out.press_enable
            );
        }
        let rejected_delta = strokes_rejected - prev_rejected;
        assert!(
            rejected_delta <= 1,
            "seed={seed} scan={scan}: StrokesRejected jumped by {rejected_delta}"
        );
        if rejected_delta == 1 {
            assert!(
                out.reject_valve && out.press_enable,
                "seed={seed} scan={scan}: StrokesRejected incremented without firing RejectValve!"
            );
            stats.reject_pulses_fired += 1;
            reject_on_streak = 1;
        } else if out.reject_valve {
            reject_on_streak += 1;
            assert!(
                reject_on_streak <= 152,
                "seed={seed} scan={scan}: RejectValve stayed ON for {reject_on_streak} ms without a new bad verdict"
            );
        } else {
            reject_on_streak = 0;
        }

        // Decoupled Rust oracle for stroke recording (uses ONLY external inputs & PressEnable).
        let mut oracle_submitted = false;
        if !out.press_enable {
            oracle_samples.clear();
        } else if debounced_is_down {
            // StuckTimer (PT = 200 ms) must trip BEFORE sample 201 can ever be dropped!
            assert!(
                oracle_samples.len() < 200,
                "seed={seed} scan={scan}: sample 201 reached without StuckFault tripping!"
            );
            oracle_samples.push(sensor);
        } else if !oracle_samples.is_empty() {
            oracle_submitted = true;
            // Must NEVER silently overwrite an unevaluated previous stroke.
            assert!(
                prev_stroke_num == 0 || verdict_num_before_scan == prev_stroke_num,
                "seed={seed} scan={scan}: stroke submitted while previous stroke {prev_stroke_num} \
                 was unevaluated (verdict={verdict_num_before_scan})"
            );
            let next_num = prev_stroke_num + 1;
            assert_eq!(
                last_stroke_num, next_num,
                "seed={seed} scan={scan}: expected LastStroke.Number={next_num}, got {last_stroke_num}"
            );
            assert_eq!(
                usize::try_from(last_stroke_count).unwrap(),
                oracle_samples.len(),
                "seed={seed} scan={scan}: stroke {next_num} count mismatch"
            );
            let first_force = f32::from(oracle_samples[0] - ZERO_RAW_FORCE) * 0.1_f32;
            let mut highest = first_force;
            let mut work = 0.0_f32;
            for &raw in &oracle_samples {
                let force = f32::from(raw - ZERO_RAW_FORCE) * 0.1_f32;
                highest = highest.max(force);
                work += force;
            }
            let is_good = highest < 900.0_f32 && work > 20000.0_f32;
            recorded_strokes.insert(
                next_num,
                ExpectedVerdict {
                    count: oracle_samples.len(),
                    highest,
                    work,
                    is_good,
                },
            );
            oracle_samples.clear();
            stats.strokes_completed += 1;
            prev_stroke_num = next_num;
        }
        if !oracle_submitted {
            assert_eq!(
                last_stroke_num,
                prev_stroke_num,
                "seed={seed} scan={scan}: Press submitted unexpected stroke {last_stroke_num} \
                 (oracle had {} samples)",
                oracle_samples.len()
            );
        }

        // Invariant 5: Every published verdict matches the decoupled Rust oracle (zero torn reads,
        // zero stale array tail, zero aborted or bounced strokes).
        if last_verdict_num != prev_verdict_num {
            assert!(
                last_verdict_num > prev_verdict_num && last_verdict_num <= last_stroke_num,
                "seed={seed} scan={scan}: verdict number {last_verdict_num} out of order \
                 (prev={prev_verdict_num}, stroke={last_stroke_num})"
            );
            let expected = recorded_strokes.get(&last_verdict_num).unwrap_or_else(|| {
                panic!(
                    "seed={seed} scan={scan}: verdict for unknown/aborted stroke {last_verdict_num}"
                )
            });
            assert!(
                (last_verdict_highest - expected.highest).abs() <= 1e-3,
                "seed={seed} scan={scan}: stroke {last_verdict_num} (count={}) Highest mismatch: \
                 got {last_verdict_highest}, expected {}",
                expected.count,
                expected.highest
            );
            assert!(
                (last_verdict_work - expected.work).abs() <= 0.05,
                "seed={seed} scan={scan}: stroke {last_verdict_num} (count={}) Work mismatch: \
                 got {last_verdict_work}, expected {}",
                expected.count,
                expected.work
            );
            if (expected.work - 20000.0_f32).abs() > 0.1
                && (expected.highest - 900.0_f32).abs() > 0.01
            {
                assert_eq!(
                    last_verdict_good, expected.is_good,
                    "seed={seed} scan={scan}: stroke {last_verdict_num} IsGood mismatch: \
                     got {last_verdict_good}, expected {} (highest={last_verdict_highest}, work={last_verdict_work})",
                    expected.is_good
                );
            }
            stats.verdicts_checked += 1;
            if last_verdict_good {
                stats.good_verdicts += 1;
            } else {
                stats.bad_verdicts += 1;
            }
            prev_verdict_num = last_verdict_num;
        }

        // Invariant 6: Retained counters are monotonic and consistent.
        assert!(
            strokes_total >= prev_total
                && strokes_good >= prev_good
                && strokes_rejected >= prev_rejected,
            "seed={seed} scan={scan}: retained counters decreased: \
             ({prev_total},{prev_good},{prev_rejected}) -> ({strokes_total},{strokes_good},{strokes_rejected})"
        );
        assert!(
            strokes_good + strokes_rejected <= strokes_total,
            "seed={seed} scan={scan}: Good ({strokes_good}) + Rejected ({strokes_rejected}) > Total ({strokes_total})"
        );
        prev_total = strokes_total;
        prev_good = strokes_good;
        prev_rejected = strokes_rejected;

        prev_press_enable = out.press_enable;
        prev_start_button = start_button;
        just_restarted = false;
    }

    // Drain with idle healthy scans: any pending stroke MUST be evaluated (never stranded).
    let idle = Inputs {
        safety_ok: true,
        is_down: false,
        start_button: false,
        stop_ok: true,
        reset_button: false,
        sensor: ZERO_RAW_FORCE,
    };
    for _ in 0..250 {
        idle.write_to(&mut io);
        machine.scan(period_us * 1000, &mut io).unwrap();
    }
    assert_eq!(
        handles.read_udint(artifact, &machine, handles.last_verdict_num),
        handles.read_udint(artifact, &machine, handles.last_stroke_num),
        "seed={seed}: pending stroke was stranded after idle drain"
    );

    stats
}

#[test]
fn random_inputs_preserve_all_safety_and_quality_invariants_across_slices() {
    for &slice in &[40_u32, 500, 1_000, 100_000] {
        let (artifact, period_us) = compile_example(slice);
        let handles = Handles::resolve(&artifact);
        let mut total = Stats::default();

        for seed in 1_u64..=6 {
            let s = simulate_seed(
                &artifact,
                &handles,
                period_us,
                seed * 101 + u64::from(slice),
                4_000,
            );
            total.strokes_completed += s.strokes_completed;
            total.verdicts_checked += s.verdicts_checked;
            total.good_verdicts += s.good_verdicts;
            total.bad_verdicts += s.bad_verdicts;
            total.reject_pulses_fired += s.reject_pulses_fired;
            total.stuck_faults_seen += s.stuck_faults_seen;
            total.sensor_faults_seen += s.sensor_faults_seen;
            total.overrun_faults_seen += s.overrun_faults_seen;
            total.stop_restarts += s.stop_restarts;
            total.power_restarts += s.power_restarts;
            total.quality_preemptions += s.quality_preemptions;
        }

        assert!(
            total.strokes_completed >= 40,
            "slice={slice}: expected >= 40 strokes, got {}",
            total.strokes_completed
        );
        assert!(
            total.good_verdicts >= 10 && total.bad_verdicts >= 10,
            "slice={slice}: expected both good and bad verdicts, got good={} bad={}",
            total.good_verdicts,
            total.bad_verdicts
        );
        assert!(
            total.reject_pulses_fired >= 10,
            "slice={slice}: expected >= 10 RejectValve pulses, got {}",
            total.reject_pulses_fired
        );
        assert!(
            total.stuck_faults_seen > 0
                && total.sensor_faults_seen > 0
                && total.overrun_faults_seen > 0,
            "slice={slice}: expected all three fault types, got stuck={} sensor={} overrun={}",
            total.stuck_faults_seen,
            total.sensor_faults_seen,
            total.overrun_faults_seen
        );
        assert!(
            total.stop_restarts > 0 && total.power_restarts > 0,
            "slice={slice}: expected both STOP and power restarts"
        );
        if slice == 40 {
            assert!(
                total.quality_preemptions >= 20,
                "slice=40: expected Quality to be preempted mid-loop many times, got {}",
                total.quality_preemptions
            );
        }
    }
}

#[test]
fn stop_start_mid_quality_loop_never_loses_pending_verdict() {
    // Tight 40-step slice guarantees Quality pauses inside its 183-iteration FOR loop.
    let (artifact, period_us) = compile_example(40);
    let handles = Handles::resolve(&artifact);
    let mut machine = Machine::new(Arc::clone(&artifact.program));
    let mut io = IoBytes::default();

    let step = |machine: &mut Machine, io: &mut IoBytes, inputs: Inputs| {
        inputs.write_to(io);
        machine.scan(period_us * 1000, io).unwrap();
    };

    let idle = Inputs {
        safety_ok: true,
        is_down: false,
        start_button: false,
        stop_ok: true,
        reset_button: false,
        sensor: ZERO_RAW_FORCE,
    };

    // Scan 1: power-up guard; Scan 2: press Start.
    step(&mut machine, &mut io, idle);
    step(
        &mut machine,
        &mut io,
        Inputs {
            start_button: true,
            ..idle
        },
    );

    // 183 ms down at 500.0 N (raw 6000): 3 ms debounce + 180 samples at 500 N -> Work = 90000.0.
    for _ in 0..183 {
        step(
            &mut machine,
            &mut io,
            Inputs {
                is_down: true,
                sensor: 6000,
                ..idle
            },
        );
    }
    // 4 ms up to pass the 3 ms off-delay debounce and submit stroke 1.
    for _ in 0..4 {
        step(&mut machine, &mut io, idle);
    }
    assert_eq!(
        handles.read_udint(&artifact, &machine, handles.last_stroke_num),
        1
    );

    // Run until Quality starts and pauses mid-loop (is_open() == true, verdict not yet published).
    let mut paused = false;
    for _ in 0..25 {
        step(&mut machine, &mut io, idle);
        if machine.is_open() {
            paused = true;
            break;
        }
    }
    assert!(paused, "Quality should pause mid-loop with 40-step slice");
    assert_eq!(
        handles.read_udint(&artifact, &machine, handles.last_verdict_num),
        0
    );

    // Simulate PLC STOP/START right while Quality is paused mid-loop!
    io.outputs.fill(0);
    machine.drop_runs();
    assert!(!machine.is_open());

    // After START, PressEnable stays off, and Quality must still evaluate stroke 1 cleanly
    // instead of returning early with a stale Result.Number.
    for _ in 0..220 {
        step(&mut machine, &mut io, idle);
    }
    assert!(!machine.is_open(), "Quality should have finished stroke 1");
    let out = Outputs::read_from(&io);
    assert!(!out.press_enable);
    assert!(!out.reject_valve);
    assert_eq!(
        handles.read_udint(&artifact, &machine, handles.last_verdict_num),
        1
    );
    assert!(handles.read_bool(&artifact, &machine, handles.last_verdict_good));
    assert!(
        (handles.read_real(&artifact, &machine, handles.last_verdict_highest) - 500.0).abs() < 0.01
    );
    assert!(
        (handles.read_real(&artifact, &machine, handles.last_verdict_work) - 90000.0).abs() < 0.1
    );
    // Because the press was stopped before the verdict arrived, pre-stop strokes are dismissed
    // rather than counted as active production outputs.
    assert_eq!(
        handles.read_udint(&artifact, &machine, handles.strokes_total),
        1
    );
    assert_eq!(
        handles.read_udint(&artifact, &machine, handles.strokes_good),
        0
    );
    assert_eq!(
        handles.read_udint(&artifact, &machine, handles.strokes_rejected),
        0
    );
}

#[test]
fn quality_reports_true_negative_highest_when_all_samples_are_negative() {
    let (artifact, period_us) = compile_example(1_000);
    let handles = Handles::resolve(&artifact);
    let mut machine = Machine::new(Arc::clone(&artifact.program));
    let mut io = IoBytes::default();

    let step = |machine: &mut Machine, io: &mut IoBytes, inputs: Inputs| {
        inputs.write_to(io);
        machine.scan(period_us * 1000, io).unwrap();
    };

    // Keep sensor at 700 (-30.0 N, valid live-zero drift) throughout the stroke and its off-delay.
    let neg_idle = Inputs {
        safety_ok: true,
        is_down: false,
        start_button: false,
        stop_ok: true,
        reset_button: false,
        sensor: 700,
    };

    step(&mut machine, &mut io, neg_idle);
    step(
        &mut machine,
        &mut io,
        Inputs {
            start_button: true,
            ..neg_idle
        },
    );

    // 10 ms down + 4 ms up at -30.0 N -> all 10 recorded samples are -30.0 N.
    for _ in 0..10 {
        step(
            &mut machine,
            &mut io,
            Inputs {
                is_down: true,
                ..neg_idle
            },
        );
    }
    for _ in 0..35 {
        step(&mut machine, &mut io, neg_idle);
    }

    assert_eq!(
        handles.read_udint(&artifact, &machine, handles.last_verdict_num),
        1
    );
    assert!(!handles.read_bool(&artifact, &machine, handles.last_verdict_good));
    // Must report true max (-30.0 N), not 0.0 N!
    assert!(
        (handles.read_real(&artifact, &machine, handles.last_verdict_highest) - (-30.0)).abs()
            < 0.01
    );
    assert!(
        (handles.read_real(&artifact, &machine, handles.last_verdict_work) - (-300.0)).abs() < 0.1
    );
}
