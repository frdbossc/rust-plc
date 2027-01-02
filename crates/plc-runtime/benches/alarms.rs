//! What 5,000 alarms cost in the scan, besides their calls: `cargo bench -p plc-runtime`.

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use plc_runtime::alarms::{queue, Event, Follow, Moment, Report, Reporter, Watch};
use plc_vm::memory::MAX_ALARMS;
use plc_vm::{Alarm, AlarmClass, CopyPlan, CopyRange, LinkPlan};

const ROUNDS: usize = 2_000;
/// Bytes from one alarm to the next, as in an array of blocks with a few variables.
const STRIDE: u32 = 96;
const REPORT: Report = Report {
    event: Event::Missing(0),
    cycle: 1,
    unix_ms: 0,
    generation: 1,
    token: 0,
};

/// `round` does one thing, and gives the time of the part that counts.
fn measure(name: &str, mut round: impl FnMut() -> Duration) {
    let mut times: Vec<_> = (0..ROUNDS).map(|_| round()).collect();
    times.sort_unstable();
    let us = |at: usize| times[at].as_secs_f64() * 1e6;
    let (best, median, worst) = (us(0), us(ROUNDS / 2), us(ROUNDS * 99 / 100));
    println!("{name:<44} best {best:>6.1}  median {median:>6.1}  99 % {worst:>6.1} us");
}

fn time(work: impl FnOnce()) -> Duration {
    let start = Instant::now();
    work();
    start.elapsed()
}

fn alarms(first: u32) -> Vec<Arc<Alarm>> {
    let alarm = |n| {
        Arc::new(Alarm {
            path: format!("Main.Valves[{n}].Timeout"),
            active: first + n * STRIDE,
            waiting: first + 1 + n * STRIDE,
            class: AlarmClass::Error,
            text: "The valve did not open in time".into(),
        })
    };
    (0..MAX_ALARMS).map(alarm).collect()
}

fn main() {
    let alarms = alarms(200);
    let memory = |active: u8, waiting: u8| {
        let mut data = vec![0u8; (300 + MAX_ALARMS * STRIDE) as usize];
        for alarm in &alarms {
            data[alarm.active as usize] = active;
            data[alarm.waiting as usize] = waiting;
        }
        data
    };
    let (rest, there, acknowledged) = (memory(0, 0), memory(1, 1), memory(1, 0));
    let gone = memory(0, 1);
    let (mut reporter, mut reports) = queue();
    let look = |data: &[u8], watch: &mut Watch, reporter: &mut Reporter| {
        time(|| watch.look(black_box(data), reporter, REPORT))
    };

    let watch = &mut Watch::new(&alarms, &rest);
    measure("nothing changes", || look(&rest, watch, &mut reporter));
    for (name, before, after) in [
        ("all come", &rest, &there),
        ("all go", &there, &gone),
        ("all are acknowledged", &there, &acknowledged),
        ("all are acknowledged and go", &there, &rest),
    ] {
        measure(name, || {
            look(before, watch, &mut reporter);
            while reports.try_pop().is_some() {}
            let time = look(after, watch, &mut reporter);
            while reports.try_pop().is_some() {}
            time
        });
    }
    // Nobody takes anything out of the queue.
    measure("all are acknowledged and go, queue full", || {
        look(&there, watch, &mut reporter);
        look(&rest, watch, &mut reporter)
    });
    while reports.try_pop().is_some() {}

    let others = self::alarms(208);
    let len = MAX_ALARMS * STRIDE;
    let all = CopyPlan {
        links: LinkPlan::default(),
        ranges: [CopyRange {
            from: 200,
            to: 208,
            len,
        }]
        .into(),
    };
    let old = Watch::new(&alarms, &there);
    for (name, plan) in [
        ("an online change that keeps all", all),
        ("an online change that removes all", CopyPlan::default()),
    ] {
        let follow = Follow::new(&alarms, &others, &plan);
        measure(name, || {
            let mut new = Watch::new(&others, &rest);
            let time = time(|| new.take_over(&old, &follow, &mut reporter, REPORT));
            while reports.try_pop().is_some() {}
            time
        });
    }

    let moments = old.moments();
    let mut copy: Vec<Moment> = moments.to_vec();
    measure("their times, in a copy for readers", || {
        time(|| black_box(&mut copy).copy_from_slice(black_box(moments)))
    });
}
