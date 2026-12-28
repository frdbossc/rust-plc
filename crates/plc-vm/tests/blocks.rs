//! The standard blocks, against the tables of the language and a second implementation.

mod rng;

use plc_vm::blocks::{run, run_alarm};
use plc_vm::Block;
use rng::Rng;

const MS: i64 = 1_000_000;

/// One instance, with its members by name.
struct Instance {
    block: Block,
    memory: Vec<u8>,
}

impl Instance {
    fn new(block: Block) -> Self {
        Self {
            block,
            memory: vec![0; block.size() as usize],
        }
    }

    fn range(&self, name: &str) -> std::ops::Range<usize> {
        let member = self
            .block
            .members()
            .iter()
            .find(|m| m.name == name)
            .unwrap();
        let start = member.offset as usize;
        start..start + member.ty.size() as usize
    }

    fn set(&mut self, name: &str, value: i64) {
        let range = self.range(name);
        let len = range.len();
        self.memory[range].copy_from_slice(&value.to_le_bytes()[..len]);
    }

    fn get(&self, name: &str) -> i64 {
        let bytes = &self.memory[self.range(name)];
        match bytes.len() {
            1 => i64::from(bytes[0]),
            2 => i64::from(i16::from_le_bytes(bytes.try_into().unwrap())),
            _ => i64::from_le_bytes(bytes.try_into().unwrap()),
        }
    }

    fn q(&self, name: &str) -> bool {
        match self.get(name) {
            0 => false,
            1 => true,
            other => panic!("{name} is {other}"),
        }
    }

    fn run(&mut self, now_ns: i64) {
        run(self.block, &mut self.memory, now_ns);
    }

    /// A call of a timer: `IN` and `PT` in ms. Gives `Q` and `ET` in ms.
    fn timer(&mut self, input: bool, pt: i64, now_ms: i64) -> (bool, i64) {
        self.set("IN", i64::from(input));
        self.set("PT", pt * MS);
        self.run(now_ms * MS);
        let et = self.get("ET");
        assert_eq!(et % MS, 0);
        (self.q("Q"), et / MS)
    }
}

#[test]
fn r_9_2_1_the_scan_in_which_each_timer_switches() {
    // PT in ms, then the scan in which TON comes on, TOF goes off and TP goes off.
    for (pt, ton, tof, tp) in [
        (0, 1, 1, None),
        (10, 2, 2, Some(2)),
        (15, 3, 3, Some(3)),
        (20, 3, 3, Some(3)),
    ] {
        let mut timer = Instance::new(Block::Ton);
        let on = (1..=9).find(|scan| timer.timer(true, pt, (scan - 1) * 10).0);
        assert_eq!(on, Some(ton), "TON {pt} ms");

        // The edge of IN is in scan 1; in the scan before it IN is TRUE.
        let mut timer = Instance::new(Block::Tof);
        assert_eq!(timer.timer(true, pt, 0), (true, 0));
        let off = (1..=9).find(|scan| !timer.timer(false, pt, scan * 10).0);
        assert_eq!(off, Some(tof), "TOF {pt} ms");

        let mut timer = Instance::new(Block::Tp);
        let pulse = [0, 10, 20, 30].map(|now| timer.timer(true, pt, now).0);
        let expected = [1, 2, 3, 4].map(|scan| tp.is_some_and(|off| scan < off));
        assert_eq!(pulse, expected, "TP {pt} ms");
    }
}

/// Runs a timer with a scan of 10 ms, and `IN` and `PT` for each scan.
fn scans(block: Block, calls: &[(bool, i64)]) -> Vec<(bool, i64)> {
    let mut timer = Instance::new(block);
    let call = |(scan, &(input, pt))| timer.timer(input, pt, scan as i64 * 10);
    calls.iter().enumerate().map(call).collect()
}

fn at_20ms(inputs: [bool; 5]) -> Vec<(bool, i64)> {
    inputs.map(|input| (input, 20)).to_vec()
}

#[test]
fn r_9_2_2_to_r_9_2_4_the_table_of_five_scans() {
    const T: bool = true;
    const F: bool = false;
    for (block, inputs, expected) in [
        (
            Block::Ton,
            [T, T, T, T, F],
            [(F, 0), (F, 10), (T, 20), (T, 20), (F, 0)],
        ),
        (
            Block::Tof,
            [T, F, F, F, F],
            [(T, 0), (T, 0), (T, 10), (F, 20), (F, 20)],
        ),
        (
            Block::Tp,
            [T, F, F, T, T],
            [(T, 0), (T, 10), (F, 0), (T, 0), (T, 10)],
        ),
    ] {
        assert_eq!(scans(block, &at_20ms(inputs)), expected, "{block:?}");
    }
}

#[test]
fn r_9_2_3_a_tof_that_never_saw_in_true() {
    assert_eq!(scans(Block::Tof, &[(false, 20); 4]), [(false, 0); 4]);
}

#[test]
fn r_9_2_4_edges_during_and_after_a_pulse() {
    const T: bool = true;
    const F: bool = false;
    let tp = |pt, inputs: &[bool]| {
        let calls: Vec<_> = inputs.iter().map(|&input| (input, pt)).collect();
        scans(Block::Tp, &calls)
    };
    // An edge during the pulse is ignored, and ET stays at PT while IN is TRUE.
    assert_eq!(
        tp(30, &[T, F, T, T, T, F]),
        [(T, 0), (T, 10), (T, 20), (F, 30), (F, 30), (F, 0)]
    );
    // An edge in the call in which the pulse ends starts a new one.
    assert_eq!(tp(20, &[T, F, T, T]), [(T, 0), (T, 10), (T, 0), (T, 10)]);
}

#[test]
fn r_9_2_5_et_stops_at_pt() {
    assert_eq!(
        scans(Block::Ton, &[(true, 15); 4]),
        [(false, 0), (false, 10), (true, 15), (true, 15)]
    );
}

#[test]
fn r_9_2_6_a_changed_pt() {
    const T: bool = true;
    const F: bool = false;
    // Shorter counts at once, longer lets ET go on, also after TON has come on.
    assert_eq!(
        scans(
            Block::Ton,
            &[
                (T, 50),
                (T, 50),
                (T, 50),
                (T, 15),
                (T, 40),
                (T, 40),
                (T, 40)
            ]
        ),
        [(F, 0), (F, 10), (F, 20), (T, 15), (F, 25), (F, 35), (T, 40)]
    );
    // TOF: shorter and longer while it runs, nothing after its end.
    assert_eq!(
        scans(
            Block::Tof,
            &[(T, 50), (F, 50), (F, 50), (F, 50), (F, 15), (F, 99), (F, 1)]
        ),
        [(T, 0), (T, 0), (T, 10), (T, 20), (F, 15), (F, 15), (F, 15)]
    );
    assert_eq!(
        scans(Block::Tof, &[(T, 20), (F, 20), (F, 20), (F, 50), (F, 50)]),
        [(T, 0), (T, 0), (T, 10), (T, 20), (T, 30)]
    );
    // TP: the same, and ET keeps its value while IN stays TRUE.
    assert_eq!(
        scans(
            Block::Tp,
            &[(T, 50), (T, 50), (T, 50), (T, 15), (T, 99), (T, 1), (F, 1)]
        ),
        [(T, 0), (T, 10), (T, 20), (F, 15), (F, 15), (F, 15), (F, 0)]
    );
    assert_eq!(
        scans(Block::Tp, &[(T, 20), (T, 20), (T, 50), (T, 50)]),
        [(T, 0), (T, 10), (T, 20), (T, 30)]
    );
}

#[test]
fn r_9_2_7_a_negative_pt_counts_as_0() {
    for pt in [-1, -20] {
        assert_eq!(scans(Block::Ton, &[(true, pt); 2]), [(true, 0); 2]);
        assert_eq!(
            scans(Block::Tof, &[(true, pt), (false, pt)]),
            [(true, 0), (false, 0)]
        );
        assert_eq!(scans(Block::Tp, &[(true, pt); 2]), [(false, 0); 2]);
        // It also ends a timer that runs.
        assert_eq!(
            scans(Block::Tp, &[(true, 50), (true, 50), (true, pt)]),
            [(true, 0), (true, 10), (false, 0)]
        );
    }
    let mut timer = Instance::new(Block::Ton);
    timer.set("IN", 1);
    timer.set("PT", i64::MIN);
    timer.run(0);
    assert_eq!((timer.get("Q"), timer.get("ET")), (1, 0));
}

#[test]
fn r_9_1_4_two_calls_in_a_scan_and_scans_without_a_call() {
    let mut ton = Instance::new(Block::Ton);
    assert_eq!(ton.timer(true, 100, 0), (false, 0));
    assert_eq!(ton.timer(true, 100, 10), (false, 10));
    assert_eq!(ton.timer(true, 100, 10), (false, 10));
    // Three scans without a call: the next one adds four.
    assert_eq!(ton.timer(true, 100, 50), (false, 50));

    for block in [Block::Tof, Block::Tp] {
        let mut timer = Instance::new(block);
        let tof = block == Block::Tof;
        timer.timer(true, 100, 0);
        assert_eq!(timer.timer(!tof, 100, 10).1, if tof { 0 } else { 10 });
        assert_eq!(timer.timer(!tof, 100, 10).1, if tof { 0 } else { 10 });
        assert_eq!(timer.timer(!tof, 100, 50).1, if tof { 40 } else { 50 });
    }
}

#[test]
fn a_program_time_that_goes_back_adds_nothing() {
    let mut ton = Instance::new(Block::Ton);
    ton.timer(true, 100, 50);
    ton.timer(true, 100, 60);
    assert_eq!(ton.timer(true, 100, 20), (false, 10));
    assert_eq!(ton.timer(true, 100, 30), (false, 20));
    // The extremes don't overflow.
    let mut ton = Instance::new(Block::Ton);
    ton.set("IN", 1);
    ton.set("PT", i64::MAX);
    ton.run(i64::MIN);
    ton.run(i64::MAX);
    assert_eq!((ton.get("Q"), ton.get("ET")), (1, i64::MAX));
    ton.run(i64::MIN);
    assert_eq!(ton.get("ET"), i64::MAX);
}

/// IN, then now and the time that is stored after the call, in ms.
type Calls = &'static [(bool, i64, i64)];

#[test]
fn a_timer_that_rests_keeps_its_time() {
    const RUNS: &[(Block, Calls)] = &[
        (
            Block::Ton,
            &[
                (false, 10, 0),
                (true, 20, 20),
                (true, 90, 90),
                (false, 99, 90),
            ],
        ),
        (
            Block::Tof,
            &[
                (false, 10, 0),
                (true, 20, 20),
                (true, 25, 20),
                (false, 30, 30),
                (false, 40, 40),
                (false, 90, 90),
                (false, 99, 90),
                (true, 120, 120),
            ],
        ),
        (
            Block::Tp,
            &[
                (false, 10, 0),
                (true, 20, 20),
                (true, 30, 30),
                (true, 90, 90),
                (true, 99, 90),
                (false, 120, 120),
                (false, 130, 120),
            ],
        ),
    ];
    for &(block, calls) in RUNS {
        let mut timer = Instance::new(block);
        for &(input, now, stored) in calls {
            timer.timer(input, 15, now);
            assert_eq!(timer.get("$TIME"), stored * MS, "{block:?} at {now}");
        }
    }
}

/// A second implementation, straight from the text of the rules: it keeps the time of every
/// call and says in words where the timer is.
struct Model {
    block: Block,
    was_in: bool,
    called_at: i128,
    et: i128,
    phase: Phase,
}

#[derive(Copy, Clone, PartialEq)]
enum Phase {
    /// TOF: nothing to do. TP: no pulse since IN was FALSE.
    Idle,
    /// TOF: IN is TRUE.
    Held,
    /// TOF: after IN went FALSE. TP: the pulse.
    Running,
    /// TOF and TP: ended.
    Ended,
}

impl Model {
    fn call(&mut self, input: bool, pt: i64, now: i64) -> (bool, i64) {
        let pt = i128::from(pt).max(0);
        let passed = (i128::from(now) - self.called_at).max(0);
        self.called_at = i128::from(now);
        let rising = input && !self.was_in;
        let q = match self.block {
            Block::Ton => {
                self.et = if !input || rising {
                    0
                } else {
                    (self.et + passed).min(pt)
                };
                input && self.et >= pt
            }
            Block::Tof => {
                if input {
                    self.phase = Phase::Held;
                    self.et = 0;
                } else if self.phase == Phase::Held {
                    self.phase = if pt > 0 { Phase::Running } else { Phase::Ended };
                } else if self.phase == Phase::Running {
                    self.et = (self.et + passed).min(pt);
                    if self.et == pt {
                        self.phase = Phase::Ended;
                    }
                }
                matches!(self.phase, Phase::Held | Phase::Running)
            }
            _ => {
                if self.phase == Phase::Running {
                    self.et = (self.et + passed).min(pt);
                    if self.et == pt {
                        self.phase = Phase::Ended;
                    }
                }
                if self.phase != Phase::Running {
                    if rising {
                        self.et = 0;
                        self.phase = if pt > 0 { Phase::Running } else { Phase::Ended };
                    } else if !input {
                        self.et = 0;
                        self.phase = Phase::Idle;
                    }
                }
                self.phase == Phase::Running
            }
        };
        self.was_in = input;
        (q, self.et as i64)
    }
}

#[test]
fn the_timers_agree_with_a_second_implementation() {
    let mut rng = Rng(9);
    for run_number in 0..30_000 {
        let block = [Block::Ton, Block::Tof, Block::Tp][run_number % 3];
        let mut timer = Instance::new(block);
        let mut model = Model {
            block,
            was_in: false,
            called_at: 0,
            et: 0,
            phase: Phase::Idle,
        };
        let mut now = rng.below(100) as i64;
        let mut pt = rng.below(60) as i64;
        let mut input = false;
        for call in 0..60 {
            now = match rng.below(20) {
                0 => now - rng.below(30) as i64,
                1 => now.saturating_add((rng.next() >> 1) as i64),
                2..=6 => now,
                _ => now.saturating_add(rng.below(20) as i64),
            };
            pt = match rng.below(30) {
                0 => -(rng.below(50) as i64),
                1 => i64::MIN,
                2 => i64::MAX,
                3..=8 => rng.below(60) as i64,
                _ => pt,
            };
            if rng.below(4) == 0 {
                input = !input;
            }
            timer.set("IN", i64::from(input));
            timer.set("PT", pt);
            timer.run(now);
            assert_eq!(
                (timer.q("Q"), timer.get("ET")),
                model.call(input, pt, now),
                "{block:?} run {run_number} call {call}: IN {input} PT {pt} now {now}"
            );
        }
    }
}

#[test]
fn r_9_3_1_and_r_9_3_2_edges() {
    let clk = [true, true, false, false, true, false];
    for (block, expected) in [
        (Block::RTrig, [true, false, false, false, true, false]),
        (Block::FTrig, [false, false, true, false, false, true]),
    ] {
        let mut edge = Instance::new(block);
        let q = clk.map(|clk| {
            edge.set("CLK", i64::from(clk));
            edge.run(0);
            edge.q("Q")
        });
        assert_eq!(q, expected, "{block:?}");
    }
    // FALSE in the first call is no edge.
    let mut edge = Instance::new(Block::FTrig);
    edge.run(0);
    assert!(!edge.q("Q"));
}

#[test]
fn r_9_3_3_and_r_9_3_4_latches() {
    for bits in 0..8 {
        let [set, reset, old] = [0, 1, 2].map(|n| bits >> n & 1 != 0);
        for (block, names, expected) in [
            (Block::Sr, ["S1", "R"], set || (!reset && old)),
            (Block::Rs, ["S", "R1"], !reset && (set || old)),
        ] {
            let mut latch = Instance::new(block);
            latch.set(names[0], i64::from(set));
            latch.set(names[1], i64::from(reset));
            latch.set("Q1", i64::from(old));
            latch.run(0);
            assert_eq!(latch.q("Q1"), expected, "{block:?} {set} {reset} {old}");
        }
    }
}

/// Calls a counter once for each row: the inputs, then the outputs that are expected.
#[track_caller]
fn count(counter: &mut Instance, inputs: &[&str], outputs: &[&str], rows: &[(&[i64], &[i64])]) {
    for (row, &(given, expected)) in rows.iter().enumerate() {
        for (name, &value) in inputs.iter().zip(given) {
            counter.set(name, value);
        }
        counter.run(0);
        let got: Vec<i64> = outputs.iter().map(|name| counter.get(name)).collect();
        assert_eq!(got, expected, "row {row}");
    }
}

#[test]
fn r_9_4_1_and_r_9_4_2_ctu() {
    let mut ctu = Instance::new(Block::Ctu);
    count(
        &mut ctu,
        &["CU", "R", "PV"],
        &["CV", "Q"],
        &[
            (&[0, 0, 2], &[0, 0]),
            (&[1, 0, 2], &[1, 0]),
            (&[1, 0, 2], &[1, 0]),
            (&[0, 0, 2], &[1, 0]),
            (&[1, 0, 2], &[2, 1]),
            (&[0, 1, 2], &[0, 0]),
            // An edge during the reset is seen but not counted.
            (&[1, 1, 2], &[0, 0]),
            (&[1, 0, 2], &[0, 0]),
            (&[0, 0, 0], &[0, 1]),
            (&[0, 0, -32768], &[0, 1]),
            (&[0, 1, -1], &[0, 1]),
        ],
    );
    ctu.set("CV", 32766);
    count(
        &mut ctu,
        &["CU", "R", "PV"],
        &["CV", "Q"],
        &[
            (&[1, 0, 32767], &[32767, 1]),
            (&[0, 0, 32767], &[32767, 1]),
            (&[1, 0, 32767], &[32767, 1]),
        ],
    );
}

#[test]
fn r_9_4_1_and_r_9_4_3_ctd() {
    let mut ctd = Instance::new(Block::Ctd);
    count(
        &mut ctd,
        &["CD", "LD", "PV"],
        &["CV", "Q"],
        &[
            (&[0, 0, 2], &[0, 1]),
            (&[0, 1, 2], &[2, 0]),
            (&[1, 0, 2], &[1, 0]),
            (&[1, 0, 2], &[1, 0]),
            (&[0, 0, 2], &[1, 0]),
            (&[1, 0, 2], &[0, 1]),
            (&[0, 0, 2], &[0, 1]),
            (&[1, 0, 2], &[-1, 1]),
            // An edge during the load is seen but not counted.
            (&[0, 1, 5], &[5, 0]),
            (&[1, 1, 5], &[5, 0]),
            (&[1, 0, 5], &[5, 0]),
        ],
    );
    ctd.set("CV", -32767);
    count(
        &mut ctd,
        &["CD", "LD", "PV"],
        &["CV", "Q"],
        &[
            (&[0, 0, 0], &[-32767, 1]),
            (&[1, 0, 0], &[-32768, 1]),
            (&[0, 0, 0], &[-32768, 1]),
            (&[1, 0, 0], &[-32768, 1]),
        ],
    );
}

#[test]
fn r_9_4_4_ctud() {
    let inputs = ["CU", "CD", "R", "LD", "PV"];
    let outputs = ["CV", "QU", "QD"];
    let mut ctud = Instance::new(Block::Ctud);
    count(
        &mut ctud,
        &inputs,
        &outputs,
        &[
            (&[1, 0, 0, 0, 2], &[1, 0, 0]),
            (&[0, 0, 0, 0, 2], &[1, 0, 0]),
            (&[1, 0, 0, 0, 2], &[2, 1, 0]),
            (&[0, 1, 0, 0, 2], &[1, 0, 0]),
            (&[0, 0, 0, 0, 2], &[1, 0, 0]),
            // Both edges together change nothing.
            (&[1, 1, 0, 0, 2], &[1, 0, 0]),
            // R goes before LD, and LD before counting.
            (&[0, 0, 1, 1, 2], &[0, 0, 1]),
            (&[0, 0, 0, 1, 2], &[2, 1, 0]),
            (&[1, 0, 0, 1, 2], &[2, 1, 0]),
            (&[1, 0, 0, 0, 2], &[2, 1, 0]),
            (&[0, 0, 0, 0, 2], &[2, 1, 0]),
            (&[0, 1, 1, 0, 2], &[0, 0, 1]),
            (&[0, 1, 0, 0, 2], &[0, 0, 1]),
            (&[0, 0, 0, 0, 0], &[0, 1, 1]),
        ],
    );
    ctud.set("CV", 32767);
    count(
        &mut ctud,
        &inputs,
        &outputs,
        &[
            (&[1, 0, 0, 0, 32767], &[32767, 1, 0]),
            (&[0, 0, 0, 0, 32767], &[32767, 1, 0]),
            (&[1, 1, 0, 0, 32767], &[32767, 1, 0]),
        ],
    );
    ctud.set("CV", -32768);
    count(
        &mut ctud,
        &inputs,
        &outputs,
        &[
            (&[0, 0, 0, 0, -32768], &[-32768, 1, 1]),
            (&[0, 1, 0, 0, -32768], &[-32768, 1, 1]),
        ],
    );
}

/// One call of an alarm. Gives `Active` and `Waiting`.
fn alarm(
    m: &mut Instance,
    (signal, ack): (bool, bool),
    delay: i64,
    now: i64,
    needs_ack: bool,
) -> (bool, bool) {
    m.set("Signal", i64::from(signal));
    m.set("Ack", i64::from(ack));
    m.set("Delay", delay);
    run_alarm(&mut m.memory, now, needs_ack);
    (m.q("Active"), m.q("Waiting"))
}

#[test]
fn an_alarm_comes_goes_and_is_acknowledged() {
    // The table of chapter 9.10: a call each 10 ms, with 20 ms.
    let mut waits = Instance::new(Block::Alarm);
    let mut informs = Instance::new(Block::Alarm);
    for (scan, (signal, ack, active, waiting)) in [
        (true, false, false, false),
        (true, false, false, false),
        (true, false, true, true),
        (false, false, false, true),
        (false, true, false, false),
        (true, true, false, false),
        (true, true, false, false),
        (true, true, true, true),
        (true, false, true, true),
        (true, true, true, false),
    ]
    .into_iter()
    .enumerate()
    {
        let now = scan as i64 * 10 * MS;
        let found = alarm(&mut waits, (signal, ack), 20 * MS, now, true);
        assert_eq!(found, (active, waiting), "scan {}", scan + 1);
        let found = alarm(&mut informs, (signal, ack), 20 * MS, now, false);
        assert_eq!(found, (active, false), "scan {}", scan + 1);
    }
}

/// Against a `TON` and a memory of what came, for random signals, times and delays.
#[test]
fn an_alarm_is_a_ton_that_somebody_acknowledges() {
    let mut rng = Rng(21);
    for _ in 0..2_000 {
        let mut one = Instance::new(Block::Alarm);
        let mut ton = Instance::new(Block::Ton);
        let needs_ack = rng.below(4) > 0;
        let (mut now, mut waiting, mut last_ack, mut last_q) = (0, false, false, false);
        let (mut signal, mut ack, mut delay) = (false, false, 0);
        for call in 0..40 {
            signal ^= rng.below(4) == 0;
            ack ^= rng.below(3) == 0;
            if rng.below(8) == 0 {
                delay = (rng.below(6) as i64 - 1) * 10;
            }
            let (active, _) = ton.timer(signal, delay, now);
            if ack && !last_ack {
                waiting = false;
            }
            waiting |= active && !last_q && needs_ack;
            (last_ack, last_q) = (ack, active);
            let found = alarm(&mut one, (signal, ack), delay * MS, now * MS, needs_ack);
            assert_eq!(found, (active, waiting), "call {call}");
            now += rng.below(3) as i64 * 10;
        }
    }
}

#[test]
fn every_byte_that_is_not_0_is_true() {
    let mut ctu = Instance::new(Block::Ctu);
    ctu.set("CU", 2);
    ctu.run(0);
    ctu.set("CU", 255);
    ctu.run(0);
    assert_eq!(ctu.get("CV"), 1);
    let mut sr = Instance::new(Block::Sr);
    sr.set("S1", 128);
    sr.run(0);
    assert!(sr.q("Q1"));
}

#[test]
fn any_memory_is_accepted_and_inputs_stay() {
    let mut rng = Rng(13);
    for _ in 0..100_000 {
        let block = Block::ALL[rng.below(Block::ALL.len() as u64) as usize];
        let mut memory = [0u8; 40];
        for byte in &mut memory {
            *byte = match rng.below(3) {
                0 => 0,
                _ => rng.next() as u8,
            };
        }
        let len = match rng.below(4) {
            0 => rng.below(40) as usize,
            _ => block.size() as usize,
        };
        let before = memory;
        match block {
            Block::Alarm => run_alarm(&mut memory[..len], rng.next() as i64, rng.below(2) == 0),
            _ => run(block, &mut memory[..len], rng.next() as i64),
        }
        let size = block.size() as usize;
        if len < size {
            assert_eq!(memory, before, "{block:?} with {len} bytes");
            continue;
        }
        assert_eq!(memory[size..], before[size..], "{block:?}");
        for member in block.members().iter().filter(|m| m.flags.input) {
            let start = member.offset as usize;
            let end = start + member.ty.size() as usize;
            assert_eq!(
                memory[start..end],
                before[start..end],
                "{block:?} {}",
                member.name
            );
        }
    }
}
