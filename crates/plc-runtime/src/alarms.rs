//! The alarms of the program (`docs/design/alarms.md`).
//!
//! ```text
//! scan:     Watch  compares each alarm with the scan before, and keeps its times
//!             |  Reports: a queue of changes
//! service:  Book   gives them their names, keeps the history and writes the lines of the log
//! ```
//!
//! The list of the alarms that are there now is read from the copy of the variables.

mod book;
mod list;
mod scan;

use std::sync::Arc;

use plc_rt::{spsc_channel, SpscConsumer, SpscProducer};
use plc_vm::{Alarm, CopyPlan};

pub use book::{Acknowledged, Book, Entry, HISTORY};
pub use list::{
    fitting, nearest, page, AcknowledgedView, AlarmPage, AlarmView, HistoryView, Which,
};
pub use scan::{Moment, Watch};

/// All alarms of a program, in the order of the variables. Paths can be long, so everybody shares
/// them.
pub type List = Arc<[Arc<Alarm>]>;

/// Room for changes that nobody has taken yet. In one scan each of 5,000 alarms can be
/// acknowledged, go and come again.
const QUEUE: usize = 16_384;

/// Of an alarm in the program with the generation of its [`Report`]: its number in the list.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Came(u16),
    Gone(u16),
    Acknowledged {
        alarm: u16,
        is_active: bool,
    },
    /// The program that came doesn't have it.
    Removed(u16),
    /// So many changes found no room in the queue.
    Missing(u32),
}

/// One change, on its way out of the scan.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub event: Event,
    pub cycle: u64,
    /// The time of day, in milliseconds since 1970.
    pub unix_ms: u64,
    pub generation: u32,
    /// The request that acknowledged it. 0: the program, or somebody who wrote the variable.
    pub token: u32,
}

pub type Reports = SpscConsumer<Report, QUEUE>;

/// The scan's end of the queue. It never waits for room.
pub struct Reporter {
    queue: SpscProducer<Report, QUEUE>,
    missing: u32,
}

pub fn queue() -> (Reporter, Reports) {
    let (mut queue, mut reports) = spsc_channel();
    // Uses each place once, so the scan never waits for a page of memory.
    let nothing = Report {
        event: Event::Missing(0),
        cycle: 0,
        unix_ms: 0,
        generation: 0,
        token: 0,
    };
    while queue.try_push(nothing).is_ok() {}
    while reports.try_pop().is_some() {}
    (Reporter { queue, missing: 0 }, reports)
}

impl Reporter {
    fn push(&mut self, report: Report) {
        self.push_missing(&report);
        if self.missing > 0 || self.queue.try_push(report).is_err() {
            self.missing = self.missing.saturating_add(1);
        }
    }

    /// Says how many are missing as soon as there is room, and before what comes after them.
    fn push_missing(&mut self, at: &Report) {
        let event = Event::Missing(self.missing);
        if self.missing > 0 && self.queue.try_push(Report { event, ..*at }).is_ok() {
            self.missing = 0;
        }
    }

    /// The same when nothing comes after them. To be called once in a turn.
    pub fn tell_missing(&mut self, mut at: Report) {
        if self.missing > 0 {
            at.unix_ms = scan::unix_ms();
            self.push_missing(&at);
        }
    }
}

/// Which alarms of the old program are also in the new one. Made outside the scan.
#[derive(Debug, Default, PartialEq)]
pub struct Follow {
    /// For each alarm of the new program its number in the old one.
    from: Box<[Option<u16>]>,
    /// Alarms of the old program that the new one doesn't have.
    removed: Box<[u16]>,
}

impl Follow {
    /// An alarm is the same one when the variable is: then the plan copies its values. That needs
    /// the same path, and the same types on the way to it (R-14.1.1). An alarm with the same path
    /// in a block of another type starts again, so its times would be wrong.
    pub fn new(old: &[Arc<Alarm>], new: &[Arc<Alarm>], plan: &CopyPlan) -> Self {
        let mut ranges = plan.ranges.to_vec();
        ranges.sort_unstable_by_key(|range| range.to);
        let origin = |to: u32| {
            let after = ranges.partition_point(|range| range.to <= to);
            let range = ranges.get(after.checked_sub(1)?)?;
            let offset = to - range.to;
            (offset < range.len).then(|| range.from + offset)
        };
        let mut places: Vec<_> = (0u16..)
            .zip(old)
            .map(|(number, alarm)| ((alarm.active, alarm.waiting), number))
            .collect();
        places.sort_unstable();
        let number_of = |alarm: &Arc<Alarm>| {
            let place = (origin(alarm.active)?, origin(alarm.waiting)?);
            let found = places.binary_search_by_key(&place, |(place, _)| *place);
            Some(places[found.ok()?].1)
        };
        let from: Box<[_]> = new.iter().map(number_of).collect();
        let mut is_kept = vec![false; old.len()];
        for number in from.iter().flatten() {
            is_kept[usize::from(*number)] = true;
        }
        let removed = (0u16..).zip(is_kept).filter(|(_, is_kept)| !is_kept);
        Self {
            from,
            removed: removed.map(|(number, _)| number).collect(),
        }
    }
}
