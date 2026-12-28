//! What 5,000 alarms cost in the scan, besides their calls: `cargo bench -p plc-runtime`.

use std::hint::black_box;
use std::time::{Duration, Instant};

use plc_runtime::alarms::{queue, Event, Moment, Report, Watch};
use plc_vm::memory::MAX_ALARMS;
use plc_vm::{Alarm, AlarmClass};

const ROUNDS: usize = 2_000;
/// Bytes from one alarm to the next, as in an array of blocks with a few variables.
const STRIDE: u32 = 96;

fn show(name: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let us = |time: Duration| time.as_secs_f64() * 1e6;
    let (best, median) = (us(times[0]), us(times[times.len() / 2]));
    let worst = us(times[times.len() * 99 / 100]);
    println!("{name:<44} best {best:>6.1}  median {median:>6.1}  99 % {worst:>6.1} us");
}

fn main() {
    let alarms: Vec<Alarm> = (0..MAX_ALARMS)
        .map(|n| Alarm {
            path: format!("Main.Valves[{n}].Timeout"),
            active: 200 + n * STRIDE,
            waiting: 201 + n * STRIDE,
            class: AlarmClass::Error,
            text: "The valve did not open in time".into(),
        })
        .collect();
    let mut data = vec![0u8; (300 + MAX_ALARMS * STRIDE) as usize];
    let report = Report {
        event: Event::Missing(0),
        cycle: 1,
        unix_ms: 0,
        generation: 1,
        token: 0,
    };
    let (mut reporter, mut reports) = queue();
    let mut watch = Watch::new(&alarms, &data);

    let mut measure = |name: &str, change: &mut dyn FnMut(&mut [u8])| {
        let times = (0..ROUNDS)
            .map(|_| {
                change(&mut data);
                let start = Instant::now();
                watch.look(black_box(&data), &mut reporter, report);
                let time = start.elapsed();
                while reports.try_pop().is_some() {}
                time
            })
            .collect();
        show(name, times);
    };
    let write = |data: &mut [u8], offset: usize, value: u8| {
        for alarm in &alarms {
            data[alarm.active as usize + offset] = value;
        }
    };
    measure("at rest, none active", &mut |_| {});
    let mut is_on = false;
    measure("all come, all go", &mut |data| {
        is_on = !is_on;
        write(data, 0, is_on.into());
    });
    measure("all are acknowledged and come, all go", &mut |data| {
        is_on = !is_on;
        write(data, 0, is_on.into());
        write(data, 1, (!is_on).into());
    });
    measure("at rest, all active and waiting", &mut |data| {
        write(data, 0, 1);
        write(data, 1, 1);
    });

    let moments = watch.moments();
    let mut copy: Vec<Moment> = moments.to_vec();
    let times = (0..ROUNDS)
        .map(|_| {
            let start = Instant::now();
            copy.copy_from_slice(black_box(moments));
            black_box(&copy);
            start.elapsed()
        })
        .collect();
    show("their times, in a copy for readers", times);
}
