//! How long a scan takes for programs of 10,000 statements: `cargo bench -p plc-vm`. The target
//! is 500 microseconds, so 50 ns for a statement (section 8 of `docs/design/language.md`).

use std::env;
use std::hint::black_box;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use plc_vm::memory::{MAX_LINKS, MAX_RUNS};
use plc_vm::plan::MAX_COPY_RANGES;
use plc_vm::{
    link, verify, Artifact, Block, Cmp, CopyPlan, CopyRange, Flags, IntType, IoBytes, Kind,
    LineEntry, Lines, LinkPlace, LinkPlan, Machine, Math2, MemType, Move, Op, Place, Program, Run,
    Symbol, Symbols, TypeDef, TypeId, VmError,
};

#[path = "../tests/vm/builder.rs"]
#[allow(dead_code)]
mod builder;
use builder::{call_fb, load, store, Builder};

const STATEMENTS: u32 = 10_000;
const SCANS: usize = 2_000;

const BOOL: MemType = MemType::Bool;
const DINT: MemType = MemType::I32;
const REAL: MemType = MemType::F32;
const I32: IntType = IntType::I32;

/// Writes a program without its last `RET`.
type Write = fn(&mut Builder);

/// Clear-slowdown ceilings (in microseconds, best of `SCANS`) for `--check` in CI.
/// Generous enough for shared CI runners while still catching multi-fold regressions.
struct Checker {
    enabled: bool,
    scale: f64,
    failures: Vec<String>,
}

impl Checker {
    fn from_args() -> Self {
        let mut enabled = false;
        let mut scale = 1.0;
        let mut args = env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--check" => enabled = true,
                "--scale" => {
                    let value = args.next().expect("--scale needs a positive number");
                    scale = value.parse::<f64>().expect("invalid --scale");
                    assert!(scale > 0.0 && scale.is_finite(), "invalid --scale");
                }
                "--bench" => {}
                other => panic!("unknown argument: {other}"),
            }
        }
        Self {
            enabled,
            scale,
            failures: Vec::new(),
        }
    }

    fn verify(&mut self, name: &str, best_us: f64, limit_us: f64) {
        if !self.enabled {
            return;
        }
        let budget = limit_us * self.scale;
        if best_us > budget {
            self.failures.push(format!(
                "{name}: best {best_us:.1} us exceeded budget {budget:.1} us"
            ));
        }
    }

    fn finish(self) -> ExitCode {
        if self.failures.is_empty() {
            ExitCode::SUCCESS
        } else {
            eprintln!("\nBenchmark slowdown detected:");
            for failure in &self.failures {
                eprintln!("  - {failure}");
            }
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let mut checker = Checker::from_args();
    println!(
        "{:<12} {:>10} {:>10}  for 10,000 statements",
        "", "best", "median"
    );
    println!(
        "{:<12} {:>10} {:>10} {:>12} {:>12}",
        "", "us", "us", "steps each", "ns per step"
    );
    let programs: [(&str, Write, f64); 9] = [
        ("integers", integers, 400.0),
        ("booleans", booleans, 600.0),
        ("reals", reals, 800.0),
        ("if", ifs, 350.0),
        ("for", loops, 1_500.0),
        ("case", cases, 1_500.0),
        ("blocks", blocks, 600.0),
        ("strings", strings, 800.0),
        ("mix", mix, 500.0),
    ];
    for (name, write, limit_us) in programs {
        let mut b = Builder::new();
        write(&mut b);
        b.op(Op::Ret);
        let best = report(name, b.build());
        checker.verify(name, best, limit_us);
    }
    for (name, rows) in [("link, 1 row", 1), ("link, 4,096 rows", 4_096)] {
        let best = report(name, through_a_link(rows));
        checker.verify(name, best, 2_500.0);
    }
    println!();
    let best = million_steps();
    checker.verify("1,000,000 steps", best, 10_000.0);
    let best = take_over("1 MiB in 1 range", 1, 1 << 20);
    checker.verify("1 MiB in 1 range", best, 500.0);
    let best = take_over("16,384 ranges of 64 bytes", MAX_COPY_RANGES as u32, 64);
    checker.verify("16,384 ranges of 64 bytes", best, 500.0);
    for (name, rows) in [
        ("4,096 references, 100 rows", 100),
        ("4,096 references, 262,144 rows", MAX_RUNS as u32),
    ] {
        let best = translate(name, rows);
        checker.verify(name, best, 5_000.0);
    }
    let best = load_file();
    checker.verify("decode of mix", best, 25_000.0);
    checker.finish()
}

/// Prints the best and the median time of `work`, returning the best in microseconds.
fn time(name: &str, times: usize, mut work: impl FnMut()) -> f64 {
    let mut found: Vec<f64> = (0..times)
        .map(|_| {
            let start = Instant::now();
            work();
            start.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    found.sort_by(f64::total_cmp);
    let (best, median) = (found[0], found[times / 2]);
    println!("{name:<40} best {best:>8.1} us, median {median:>8.1} us");
    best
}

/// A method with one statement, each time through another interface. Each row has one instance, and
/// they are far from each other.
fn through_a_link(rows: u32) -> Program {
    let links = 1_024;
    let mut b = Builder::new();
    let instances = b.var(&vec![0; rows as usize * 16]);
    let row = |n: u32| instances + n % rows * 16;
    let first = b.var(&[]);
    for n in 0..links {
        b.var(&link(row(n * 1_237), 0).to_le_bytes());
    }
    b.op(Op::LoadThis {
        ty: DINT,
        offset: 0,
    });
    b.op(Op::PushI { value: 1 }).op(Op::Add { ty: I32 });
    b.op(Op::StoreThis {
        ty: DINT,
        offset: 0,
    });
    b.op(Op::Ret);
    let method = b.function("Method", 8);
    b.block_info(8, &[0]);
    let family = b.family(&[], 0, &[method]);
    for n in 0..STATEMENTS {
        let at = first + n % links * 8;
        b.op(Op::Load {
            ty: MemType::I64,
            at,
        });
        b.op(Op::Deref { kind: 0, len: 8 });
        b.op(Op::CallV { family, by: 0 });
    }
    b.op(Op::Ret);
    let mut program = b.build();
    let run = |n| Run {
        start: row(n),
        stride: 8,
        count: 1,
    };
    program.blocks[0].at = (0..rows).map(run).collect();
    program
}

/// An endless loop, up to the step limit of a project that sets none.
fn million_steps() -> f64 {
    let mut b = Builder::new();
    let vars = dints(&mut b);
    let again = b.here();
    (0..100).for_each(|n| integer(&mut b, &vars, n));
    b.op(Op::Jump { to: again });
    let mut program = b.build();
    program.steps_per_scan = 1_000_000;
    verify(&program).expect("an endless loop");
    let mut machine = Machine::new(Arc::new(program));
    let mut io = IoBytes::default();
    time("1,000,000 steps", 200, || {
        let result = machine.scan(0, black_box(&mut io));
        assert!(result.is_err());
    })
}

/// The part of an online change that is in the scan.
fn take_over(name: &str, count: u32, len: u32) -> f64 {
    let mut b = Builder::new();
    let at = b.var(&vec![1; (count * (len + 8)) as usize]);
    b.op(Op::Ret);
    let program = Arc::new(b.build());
    let old = Machine::new(program.clone());
    let mut new = Machine::new(program);
    // From the other end, so that no range follows the one before.
    let range = |n| CopyRange {
        from: at + n * (len + 8),
        to: at + (count - 1 - n) * (len + 8),
        len,
    };
    let mut plan = CopyPlan {
        links: LinkPlan::default(),
        ranges: (0..count).map(range).collect(),
    };
    time(name, 500, || {
        new.take_over(black_box(&old), black_box(&mut plan))
    })
}

/// The part of an online change for references, with the most that a program can have. They are
/// far from each other, and so are the variables.
fn translate(name: &str, rows: u32) -> f64 {
    let links = MAX_LINKS as u32;
    let size = 8 * rows.max(links);
    let mut b = Builder::new();
    let at = b.var(&vec![0; size as usize]);
    b.op(Op::Ret);
    let program = Arc::new(b.build());
    let mut old = Machine::new(program.clone());
    let mut new = Machine::new(program);
    let place = |n: u32| at + n * (size / 8 / links) * 8;
    let mut row = 1u32;
    for n in 0..links {
        row = row.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        old.write(place(n), &link(at + row % rows * 8, 0).to_le_bytes());
    }
    let moved = |n: u32| Move {
        from: Run {
            start: at + n * 8,
            stride: 8,
            count: 1,
        },
        to: at + (rows - 1 - n) * 8,
        to_stride: 8,
        number: 0,
    };
    let is: Box<[TypeId]> = Box::new([TypeId(0), TypeId(1)]);
    let links = LinkPlan {
        places: (0..links)
            .map(|n| LinkPlace {
                at: place(n),
                kind: TypeId(1),
            })
            .collect(),
        paths: Box::default(),
        parts: Box::new([(0, rows)]),
        moves: (0..rows).map(moved).collect(),
        is: Box::new([is]),
        cleared: Vec::with_capacity(links as usize),
    };
    let range = CopyRange {
        from: at,
        to: at,
        len: size,
    };
    let only_copied = CopyPlan {
        ranges: Box::new([range]),
        links: LinkPlan::default(),
    };
    let copy = {
        let mut plan = only_copied.clone();
        let copy = || new.take_over(black_box(&old), black_box(&mut plan));
        time("  only the copy", 500, copy)
    };
    let mut plan = CopyPlan {
        links,
        ..only_copied
    };
    let best = time(name, 500, || {
        new.take_over(black_box(&old), black_box(&mut plan))
    });
    assert!(plan.links.cleared.is_empty());
    // A real change happens once, and nothing of it is in the cache of the processor then.
    let mut other = vec![0u8; 256 << 20];
    let mut cold: Vec<f64> = (0..40)
        .map(|n| {
            other.iter_mut().step_by(64).for_each(|byte| *byte ^= n);
            black_box(&other);
            let start = Instant::now();
            new.take_over(black_box(&old), black_box(&mut plan));
            start.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    cold.sort_by(f64::total_cmp);
    println!(
        "  not in the cache                       best {:>8.1} us, median {:>8.1} us, worst {:>8.1} us",
        cold[0], cold[20], cold[39]
    );
    best - copy
}

/// Outside the scan: reading and checking the file of the program `mix`.
fn load_file() -> f64 {
    let mut b = Builder::new();
    mix(&mut b);
    b.op(Op::Ret);
    let main = TypeDef::Structure {
        name: "Main".to_string(),
        kind: Kind::Program,
        size: 0,
        members: Vec::new(),
    };
    let root = Symbol {
        name: "Main".to_string(),
        ty: TypeId(0),
        place: Place::Byte(0),
        flags: Flags::NONE,
    };
    let artifact = Artifact {
        alarms: Arc::default(),
        program: Arc::new(b.build()),
        symbols: Arc::new(Symbols {
            types: vec![main],
            roots: vec![root],
            numbered: Vec::new(),
        }),
        lines: Arc::new(Lines {
            files: vec!["src/main.st".to_string()],
            entries: vec![LineEntry {
                pc: 0,
                file: 0,
                line: 1,
            }],
        }),
        source_hash: [0; 32],
    };
    let file = artifact.encode();
    let name = format!("decode of {} instructions", artifact.program.code.len());
    time(&name, 100, || {
        drop(black_box(Artifact::decode(&file)).expect("a valid file"))
    })
}

fn report(name: &str, mut program: Program) -> f64 {
    program.steps_per_scan = 10_000_000;
    verify(&program).expect(name);
    let steps = steps(&program);
    let mut machine = Machine::new(Arc::new(program));
    let mut io = IoBytes::default();
    let mut times: Vec<f64> = (0..SCANS)
        .map(|_| {
            let start = Instant::now();
            machine.scan(1_000_000, black_box(&mut io)).expect(name);
            start.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    times.sort_by(f64::total_cmp);
    let (best, median) = (times[0], times[SCANS / 2]);
    println!(
        "{name:<12} {best:>10.1} {median:>10.1} {:>12.1} {:>12.2}",
        f64::from(steps) / f64::from(STATEMENTS),
        best * 1e3 / f64::from(steps)
    );
    best
}

/// The lowest step limit with which one scan ends.
fn steps(program: &Program) -> u32 {
    let (mut low, mut high) = (0, program.steps_per_scan);
    while low + 1 < high {
        let mut program = program.clone();
        program.steps_per_scan = low.midpoint(high);
        let limit = program.steps_per_scan;
        let result = Machine::new(Arc::new(program)).scan(0, &mut IoBytes::default());
        match result {
            Ok(()) => high = limit,
            Err(fault) if fault.error == VmError::TooManySteps => low = limit,
            Err(fault) => panic!("{fault:?}"),
        }
    }
    high
}

/// 1,000 variables of 8 bytes, each with 1 as DINT.
struct Vars(u32);

impl Vars {
    fn new(b: &mut Builder, start: [u8; 4]) -> Self {
        let first = b.var(&start);
        for _ in 1..1_000 {
            b.var(&start);
        }
        Self(first)
    }

    /// Spread over the memory, as in a real program.
    fn at(&self, n: u32) -> u32 {
        self.0 + n * 7 % 1_000 * 8
    }
}

fn dints(b: &mut Builder) -> Vars {
    Vars::new(b, 1i32.to_le_bytes())
}

/// `a := b + c;`
fn integer(b: &mut Builder, vars: &Vars, n: u32) {
    b.op(load(DINT, vars.at(n))).op(load(DINT, vars.at(n + 1)));
    b.op(Op::Add { ty: I32 }).op(store(DINT, vars.at(n + 2)));
}

fn integers(b: &mut Builder) {
    let vars = dints(b);
    (0..STATEMENTS).for_each(|n| integer(b, &vars, n));
}

/// `q := (a OR q) AND NOT b;`
fn boolean(b: &mut Builder, vars: &Vars, n: u32) {
    let q = vars.at(n + 2);
    b.op(load(BOOL, vars.at(n))).op(load(BOOL, q)).op(Op::OrB);
    b.op(load(BOOL, vars.at(n + 1))).op(Op::NotB).op(Op::AndB);
    b.op(store(BOOL, q));
}

fn booleans(b: &mut Builder) {
    let vars = dints(b);
    (0..STATEMENTS).for_each(|n| boolean(b, &vars, n));
}

/// `r := a * 0.5 + b;`
fn real(b: &mut Builder, vars: &Vars, n: u32) {
    b.op(load(REAL, vars.at(n)));
    b.op(Op::PushF {
        bits: 0.5f32.to_bits(),
    })
    .op(Op::Math2F { math: Math2::Mul });
    b.op(load(REAL, vars.at(n + 1)))
        .op(Op::Math2F { math: Math2::Add });
    b.op(store(REAL, vars.at(n + 2)));
}

fn reals(b: &mut Builder) {
    let vars = Vars::new(b, 1f32.to_le_bytes());
    (0..STATEMENTS).for_each(|n| real(b, &vars, n));
}

/// `IF a > b THEN c := a; ELSE c := b; END_IF;` counts as two statements: the IF and one of the
/// assignments.
fn if_else(b: &mut Builder, vars: &Vars, n: u32) {
    let [other, end] = [0; 2].map(|_| b.label());
    let (x, y, target) = (vars.at(n), vars.at(n + 1), vars.at(n + 2));
    let cmp = Cmp::Gt;
    b.op(load(DINT, x)).op(load(DINT, y));
    b.op(Op::CmpI {
        cmp,
        unsigned: false,
    })
    .op(Op::JumpF { to: other });
    b.op(load(DINT, x))
        .op(store(DINT, target))
        .op(Op::Jump { to: end });
    b.place(other).op(load(DINT, y)).op(store(DINT, target));
    b.place(end);
}

fn ifs(b: &mut Builder) {
    let vars = dints(b);
    (0..STATEMENTS / 2).for_each(|n| if_else(b, &vars, n));
}

/// `FOR i := 1 TO passes DO a[i] := a[i] + i; END_FOR;`
fn for_loop(b: &mut Builder, array: u32, passes: i32) {
    let [i, limit, step] = [0; 3].map(|_| b.var(&[0; 8]));
    let element = b.index(1, 1_000, 4);
    let end = b.label();
    b.op(Op::PushI { value: 1 }).op(Op::PushI { value: passes });
    b.op(Op::PushI { value: 1 }).op(store(MemType::I64, step));
    b.op(store(DINT, limit)).op(store(DINT, i));
    let operands = [load(DINT, i), load(DINT, limit), load(MemType::I64, step)];
    b.ops(operands)
        .op(Op::LoopTest { ty: I32 })
        .op(Op::JumpF { to: end });
    let body = b.here();
    b.op(Op::Addr { at: array }).op(load(DINT, i)).op(element);
    b.op(Op::LoadAt { ty: DINT })
        .op(load(DINT, i))
        .op(Op::Add { ty: I32 });
    b.op(Op::Addr { at: array }).op(load(DINT, i)).op(element);
    b.op(Op::StoreAt { ty: DINT });
    b.ops(operands).op(Op::LoopNext { ty: I32 });
    b.op(store(DINT, i)).op(Op::JumpT { to: body });
    b.place(end);
}

fn loops(b: &mut Builder) {
    let array = b.var(&[0; 4_000]);
    (0..STATEMENTS / 1_000).for_each(|_| for_loop(b, array, 1_000));
}

/// A sequence with 100 steps. The CASE and the assignment in it are two statements.
fn case(b: &mut Builder, vars: &Vars, n: u32) {
    let step = b.var(&(n as i32 % 100).to_le_bytes());
    let end = b.label();
    let ranges: Vec<_> = (0..100).map(|step| (step, step, b.label())).collect();
    let case = b.case(false, &ranges, end);
    b.op(load(DINT, step)).op(case);
    for (_, _, label) in ranges {
        b.place(label).op(load(DINT, vars.at(n)));
        b.op(store(DINT, vars.at(n + 1))).op(Op::Jump { to: end });
    }
    b.place(end);
}

fn cases(b: &mut Builder) {
    let vars = dints(b);
    // 1,000 different ones, 5 times.
    let count = b.var(&[0; 4]);
    let [again, end] = [b.here(), b.label()];
    (0..1_000).for_each(|n| case(b, &vars, n));
    b.op(load(DINT, count))
        .op(Op::PushI { value: 1 })
        .op(Op::Add { ty: I32 });
    b.op(store(DINT, count))
        .op(load(DINT, count))
        .op(Op::PushI { value: 5 });
    b.op(Op::CmpI {
        cmp: Cmp::Lt,
        unsigned: false,
    })
    .op(Op::JumpT { to: again });
    b.place(end)
        .op(Op::PushI { value: 0 })
        .op(store(DINT, count));
}

/// The block `Motor`: `On`, `Busy` and a `TON`. Its body has 4 statements, among them the call
/// of the timer.
struct Motor {
    function: u16,
    /// A hidden reference of the PROGRAM.
    reference: u16,
}

const MOTOR_SIZE: u32 = 40;

impl Motor {
    fn new(b: &mut Builder) -> Self {
        let pt = b.number(5_000_000);
        let this = |ty, offset| Op::LoadThis { ty, offset };
        let set = |ty, offset| Op::StoreThis { ty, offset };
        // t(IN := On, PT := T#5ms);
        b.op(this(BOOL, 0)).op(set(BOOL, 8));
        b.op(Op::PushI64 { number: pt }).op(set(MemType::I64, 16));
        b.op(Op::AddrThis { offset: 8 })
            .op(Op::RunBlock { block: Block::Ton });
        // Busy := On AND NOT t.Q;  Count := Count + 1;
        b.op(this(BOOL, 0))
            .op(this(BOOL, 9))
            .op(Op::NotB)
            .op(Op::AndB)
            .op(set(BOOL, 1));
        b.op(this(DINT, 4))
            .op(Op::PushI { value: 1 })
            .op(Op::Add { ty: I32 });
        b.op(set(DINT, 4)).op(Op::Ret);
        Self {
            function: b.function("Motor", MOTOR_SIZE),
            reference: b.reference(MOTOR_SIZE),
        }
    }

    /// `m[i](On := a);`. With the body 4 statements.
    fn call(&self, b: &mut Builder, motors: u32, index: u32, on: u32) {
        let (slot, function) = (self.reference, self.function);
        let element = b.index(1, 100, MOTOR_SIZE);
        b.op(Op::Addr { at: motors })
            .op(load(DINT, index))
            .op(element);
        b.op(Op::RefSet { slot });
        b.op(load(BOOL, on))
            .op(Op::RefGet { slot })
            .op(Op::StoreAt { ty: BOOL });
        b.op(Op::RefGet { slot }).op(call_fb(function));
    }
}

fn blocks(b: &mut Builder) {
    let motor = Motor::new(b);
    let vars = dints(b);
    let motors = b.var(&[0; 100 * MOTOR_SIZE as usize]);
    let indexes: Vec<_> = (1..=100i32).map(|i| b.var(&i.to_le_bytes())).collect();
    for n in 0..STATEMENTS / 4 {
        motor.call(b, motors, indexes[n as usize % 100], vars.at(n));
    }
}

/// `s := CONCAT(t, 'abc');`
fn string(b: &mut Builder, from: u32, constant: u32, to: u32) {
    b.op(Op::Addr { at: from })
        .op(Op::Addr { at: constant })
        .op(Op::Addr { at: to });
    b.op(Op::StrConcat {
        dst: 80,
        a: 80,
        b: 3,
    });
}

fn strings(b: &mut Builder) {
    let from = b.text(80, "The number of parts is ");
    let constant = b.text(3, "abc");
    let to = b.text(80, "");
    (0..STATEMENTS).for_each(|_| string(b, from, constant, to));
}

/// Of 100 statements: 30 with integers, 30 with BOOL, 10 with REAL, 20 in an IF, 2 for a
/// CASE and 8 for calls of a block.
fn mix(b: &mut Builder) {
    let motor = Motor::new(b);
    let vars = dints(b);
    let motors = b.var(&[0; 100 * MOTOR_SIZE as usize]);
    let index = b.var(&3i32.to_le_bytes());
    for part in 0..STATEMENTS / 100 {
        let n = |k: u32| part * 100 + k;
        for k in 0..10 {
            for j in 0..3 {
                integer(b, &vars, n(k * 10 + j));
                boolean(b, &vars, n(k * 10 + 3 + j));
            }
            real(b, &vars, n(k * 10 + 6));
            if_else(b, &vars, n(k * 10 + 7));
        }
        case(b, &vars, n(98));
        motor.call(b, motors, index, vars.at(n(1)));
        motor.call(b, motors, index, vars.at(n(2)));
    }
}
