//! `examples/device-line` with random inputs over many scans, against a model of its own. The
//! motors follow their outputs after a while, get stuck, and fail. In between come STOP and START,
//! restarts with the retained values, and online changes to a program that declares the members of
//! a belt in another block.

use std::path::Path;
use std::sync::Arc;

use plc_lang::{compile, Limits, SourceFile};
use plc_project::Project;
use plc_vm::{plan, Artifact, Filter, IoBytes, Machine, Value};

const MS: u64 = 1_000_000;
/// In the direction of the parts. The others are belts.
const INFEED: usize = 0;
const INCLINE: usize = 4;
const NAMES: [&str; 8] = [
    "Infeed", "Belts[1]", "Belts[2]", "Belts[3]", "Incline", "Belts[4]", "Belts[5]", "Belts[6]",
];

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }

    fn once_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

fn is_drive(device: usize) -> bool {
    device == INFEED || device == INCLINE
}

/// The example, and the same with the contact of a belt in a block between `Belt` and its base.
fn programs() -> [Artifact; 2] {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/device-line");
    let sources = Project::load(&dir).unwrap().sources().unwrap();
    let made = |change: &dyn Fn(String) -> String| {
        let files = sources.iter().map(|(path, text)| SourceFile {
            path: path.clone(),
            text: change(String::from_utf8(text.clone()).unwrap()).into_bytes(),
        });
        let output = compile(&files.collect::<Vec<_>>(), &Limits::default());
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        Artifact::decode(&output.artifact.unwrap().encode()).unwrap()
    };
    let changed = |text: String| {
        let Some(from) = text.find("FUNCTION_BLOCK Belt EXTENDS BaseDevice") else {
            return text;
        };
        let to = from + text[from..].find("END_FUNCTION_BLOCK").unwrap();
        let belt = text[from..to].replace("FUNCTION_BLOCK Belt", "FUNCTION_BLOCK Contactor");
        let more =
            "VAR Hours : LREAL; Old : TON; END_VAR METHOD OVERRIDE Stop Old(IN := On, PT := T#1s); SUPER.Stop(); END_METHOD";
        format!(
            "{}{belt}END_FUNCTION_BLOCK\nFUNCTION_BLOCK Belt EXTENDS Contactor {more} {}",
            &text[..from],
            &text[to..]
        )
    };
    [made(&|text| text), made(&changed)]
}

#[derive(Copy, Clone, PartialEq, Debug)]
enum State {
    Stopped,
    Starting,
    Running,
    Faulted,
}

/// What the example says about a device, written again.
#[derive(Copy, Clone)]
struct Device {
    state: State,
    is_on: bool,
    did_not_run: bool,
    did_not_stop: bool,
    /// Milliseconds since it waits.
    late: Option<u32>,
    still: Option<u32>,
    starts: u64,
}

impl Device {
    const NEW: Self = Self {
        state: State::Stopped,
        is_on: false,
        did_not_run: false,
        did_not_stop: false,
        late: None,
        still: None,
        starts: 0,
    };

    fn step(&mut self, may_run: bool, runs: bool, reset: bool) {
        match (may_run, self.state) {
            (true, State::Stopped) => {
                self.state = State::Starting;
                self.starts += 1;
            }
            (false, State::Starting | State::Running) => self.state = State::Stopped,
            _ => {}
        }
        let wait = |is_on: bool, time: &mut Option<u32>| {
            *time = is_on.then(|| time.map_or(0, |t| t + 1));
            *time
        };
        let late = wait(self.state == State::Starting && !runs, &mut self.late);
        let still = wait(self.state == State::Stopped && runs, &mut self.still);
        match self.state {
            State::Stopped => self.did_not_stop = still >= Some(2_000),
            State::Starting if runs => self.state = State::Running,
            State::Starting => self.did_not_run = late >= Some(3_000),
            State::Running => self.did_not_run = !runs,
            State::Faulted if reset && !runs => {
                (self.did_not_run, self.did_not_stop) = (false, false);
                self.state = State::Stopped;
            }
            State::Faulted => {}
        }
        if self.did_not_run || self.did_not_stop {
            self.state = State::Faulted;
        }
        self.is_on = matches!(self.state, State::Starting | State::Running);
    }
}

/// A motor: whether it turns follows its output after some milliseconds.
#[derive(Copy, Clone, Default)]
struct Motor {
    turns: bool,
    wait: u64,
    /// It does nothing for so long.
    stuck: u64,
}

#[derive(Default, Debug)]
struct Seen {
    full_line: u64,
    did_not_run: u64,
    did_not_stop: u64,
    resets: u64,
    stops: u64,
    restarts: u64,
    changes: u64,
}

fn run(programs: &[Artifact; 2], seed: u64, scans: u64, seen: &mut Seen) {
    let mut rng = Rng(seed);
    let mut which = 0;
    let mut machine = Machine::new(Arc::clone(&programs[0].program));
    let mut io = IoBytes::default();
    let mut devices = [Device::NEW; 8];
    let mut motors = [Motor::default(); 8];
    let (mut safety, mut stop, mut start, mut reset) = (true, true, false, false);
    let (mut last_start, mut last_reset, mut line, mut any_fault) = (false, false, false, false);
    let mut is_first = true;
    for scan in 0..scans {
        // What happens between two scans.
        match rng.below(20_000) {
            0..3 => {
                io.outputs.fill(0);
                machine.drop_runs();
                is_first = true;
                seen.stops += 1;
            }
            3 => {
                let program = &programs[which];
                let (mut values, _) =
                    plan(&program.symbols, &program.symbols, Filter::Retained).unwrap();
                let old =
                    std::mem::replace(&mut machine, Machine::new(Arc::clone(&program.program)));
                machine.restore(old.data(), old.now_ns(), &mut values);
                io.outputs.fill(0);
                // Only the number of starts is retained.
                for device in &mut devices {
                    *device = Device {
                        starts: device.starts,
                        ..Device::NEW
                    };
                }
                (last_start, last_reset, line, any_fault) = (false, false, false, false);
                is_first = true;
                seen.restarts += 1;
            }
            4..12 => {
                let (old, new) = (&programs[which], &programs[1 - which]);
                let (mut values, report) = plan(&old.symbols, &new.symbols, Filter::All).unwrap();
                // Only what the other program has more.
                let more: Vec<_> = report.new.iter().chain(&report.lost).collect();
                assert!(
                    more.iter()
                        .all(|name| name.contains("Hours") || name.contains("Old")),
                    "{more:?}"
                );
                let mut next = Machine::new(Arc::clone(&new.program));
                next.take_over(&machine, &mut values);
                machine = next;
                which = 1 - which;
                seen.changes += 1;
            }
            _ => {}
        }
        // People.
        safety = if safety {
            !rng.once_in(15_000)
        } else {
            rng.once_in(200)
        };
        stop = if stop {
            !rng.once_in(9_000)
        } else {
            rng.once_in(200)
        };
        start = if start {
            !rng.once_in(100)
        } else {
            rng.once_in(800)
        };
        reset = if reset {
            !rng.once_in(100)
        } else {
            rng.once_in(1_500)
        };
        // The motors.
        for (i, (motor, device)) in motors.iter_mut().zip(&devices).enumerate() {
            let is_on = match i {
                INFEED => io.outputs[1] & 1 != 0,
                INCLINE => io.outputs[1] & 2 != 0,
                _ => io.outputs[0] >> (if i < INCLINE { i - 1 } else { i - 2 }) & 1 != 0,
            };
            // The model says the same as the output, or the check below has stopped the test.
            assert!(is_on == device.is_on || is_first);
            if rng.once_in(15_000) {
                motor.stuck = 1_000 + rng.below(4_000);
            }
            if motor.turns && rng.once_in(150_000) {
                motor.turns = false;
                motor.stuck = 500;
            }
            motor.stuck = motor.stuck.saturating_sub(1);
            if motor.turns == is_on || motor.stuck > 0 {
                motor.wait = rng.below(60);
            } else if motor.wait > 0 {
                motor.wait -= 1;
            } else {
                motor.turns = is_on;
            }
        }
        io.inputs[0] =
            u8::from(safety) | u8::from(start) << 1 | u8::from(stop) << 2 | u8::from(reset) << 3;
        io.inputs[1] = (1..8)
            .filter(|i| *i != INCLINE && motors[*i].turns)
            .fold(0, |bits, i| {
                bits | 1 << (if i < INCLINE { i - 1 } else { i - 2 })
            });
        for (device, at) in [(INFEED, 64), (INCLINE, 66)] {
            let speed: i16 = match motors[device].turns {
                true => 14_000 + rng.below(2_000) as i16,
                false => rng.below(500) as i16,
            };
            io.inputs[at..at + 2].copy_from_slice(&speed.to_le_bytes());
        }

        // The model.
        let start_pressed = start && !last_start && !is_first;
        let reset_pressed = reset && !last_reset && !is_first;
        (last_start, last_reset) = (start, reset);
        if is_first || !safety || !stop || any_fault {
            line = false;
        } else if start_pressed {
            line = true;
        }
        let before = devices;
        let mut next_runs = true;
        for (device, motor) in devices.iter_mut().zip(&motors).rev() {
            device.step(line && next_runs, motor.turns, reset_pressed);
            next_runs = device.state == State::Running;
        }
        any_fault = devices.iter().any(|d| d.state == State::Faulted);
        is_first = false;

        machine.scan(MS, &mut io).expect("no fault of the program");

        let bit = |device: usize| u8::from(devices[device].is_on);
        let belts = [1, 2, 3, 5, 6, 7]
            .iter()
            .enumerate()
            .fold(0, |bits, (i, d)| bits | bit(*d) << i);
        let others = bit(INFEED) | bit(INCLINE) << 1 | u8::from(any_fault) << 2 | 1 << 3;
        let place = || format!("seed {seed}, scan {scan}, program {which}");
        assert_eq!(
            (io.outputs[0], io.outputs[1]),
            (belts, others),
            "{}",
            place()
        );
        for (device, at) in [(INFEED, 64), (INCLINE, 66)] {
            let setpoint = i16::from_le_bytes([io.outputs[at], io.outputs[at + 1]]);
            assert_eq!(
                setpoint,
                if devices[device].is_on { 15_000 } else { 0 },
                "{}",
                place()
            );
        }
        // Without the model: nothing runs towards something that stands still, and nothing is on
        // without the safety relay and the stop button.
        for device in 0..8 {
            if devices[device].is_on {
                assert!(
                    safety && stop && motors[device + 1..].iter().all(|m| m.turns),
                    "{}",
                    place()
                );
            }
        }
        let program = &programs[which];
        let read = |path: String| {
            let leaf = program
                .symbols
                .find(&path)
                .unwrap_or_else(|| panic!("{path}"));
            program.symbols.read(&leaf, machine.data()).unwrap()
        };
        if devices.iter().zip(&before).any(|(a, b)| a.state != b.state) || scan % 1_000 == 0 {
            for (device, name) in devices.iter().zip(NAMES) {
                let alarm = |which: &str| read(format!("Main.{name}.{which}.Active"));
                assert_eq!(
                    alarm("NotRunning"),
                    Value::Bool(device.did_not_run),
                    "{} {name}",
                    place()
                );
                assert_eq!(
                    alarm("StillRunning"),
                    Value::Bool(device.did_not_stop),
                    "{} {name}",
                    place()
                );
                assert_eq!(
                    read(format!("Main.{name}.Starts")),
                    Value::Uint(device.starts),
                    "{}",
                    place()
                );
            }
        }
        seen.full_line += u64::from(devices.iter().all(|d| d.state == State::Running));
        for (now, old) in devices.iter().zip(&before) {
            seen.did_not_run += u64::from(now.did_not_run && !old.did_not_run);
            seen.did_not_stop += u64::from(now.did_not_stop && !old.did_not_stop);
            seen.resets += u64::from(old.state == State::Faulted && now.state == State::Stopped);
        }
    }
}

#[test]
fn random_inputs_do_what_the_example_says() {
    let programs = programs();
    assert_eq!(
        NAMES
            .iter()
            .enumerate()
            .filter(|(i, _)| is_drive(*i))
            .count(),
        2
    );
    let mut seen = Seen::default();
    for seed in 1..=10 {
        run(&programs, seed, 200_000, &mut seen);
    }
    println!("{seen:?}");
    assert!(seen.full_line > 100_000, "{seen:?}");
    let others = [
        seen.did_not_run,
        seen.did_not_stop,
        seen.resets,
        seen.stops,
        seen.restarts,
        seen.changes,
    ];
    assert!(others.iter().all(|count| *count > 20), "{seen:?}");
}
