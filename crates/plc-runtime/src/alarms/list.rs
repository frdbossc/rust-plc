//! The list of the alarms that are there now, out of one copy of the variables.

use std::cmp::Reverse;

use plc_vm::Alarm;
use serde::Serialize;

use super::{AcknowledgedView, HistoryView, Moment};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AlarmView {
    pub name: String,
    pub active: bool,
    /// Nobody has acknowledged it yet.
    pub waiting: bool,
    pub class: &'static str,
    pub text: String,
    /// The last time that it came. `null` when it never did.
    pub came_ms: Option<u64>,
    pub came_cycle: Option<u64>,
    /// When it went after that. `null` while it is active.
    pub gone_ms: Option<u64>,
}

/// A part of the list of alarms.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AlarmPage {
    /// How many there are, also outside this part.
    pub total: usize,
    pub alarms: Vec<AlarmView>,
}

/// About as many bytes as an alarm has in JSON, besides its name and text.
const REST: usize = 160;

/// For the limit on the length of an answer.
pub trait Size {
    fn size(&self) -> usize;
}

impl Size for AlarmView {
    fn size(&self) -> usize {
        self.name.len() + self.text.len() + REST
    }
}

impl Size for AcknowledgedView {
    fn size(&self) -> usize {
        self.name.len() + self.text.len() + REST
    }
}

impl Size for HistoryView {
    fn size(&self) -> usize {
        self.name.as_ref().map_or(0, String::len) + self.text.len() + REST
    }
}

/// As many from the front as fit in `room` bytes, and at least one.
pub fn fitting<T: Size>(items: impl Iterator<Item = T>, mut room: usize) -> Vec<T> {
    let mut fitting = Vec::new();
    for item in items {
        if item.size() > room && !fitting.is_empty() {
            break;
        }
        room = room.saturating_sub(item.size());
        fitting.push(item);
    }
    fitting
}

/// Which alarms somebody wants to see.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Which {
    /// Those that are active or waiting, the newest first.
    Present,
    /// All of the program, in the order of the variables.
    All,
}

/// `data` and `moments` are from the same copy.
pub fn page(
    alarms: &[Alarm],
    data: &[u8],
    moments: &[Moment],
    which: Which,
    (offset, limit): (usize, usize),
    room: usize,
) -> AlarmPage {
    let is_on = |at: u32| data.get(at as usize).is_some_and(|byte| *byte != 0);
    let is_shown =
        |alarm: &Alarm| which == Which::All || is_on(alarm.active) || is_on(alarm.waiting);
    let mut found: Vec<_> = alarms.iter().zip(moments).collect();
    found.retain(|(alarm, _)| is_shown(alarm));
    if which == Which::Present {
        // By the scan, because the clock of the PC can go back. Those of one scan stay in order.
        found.sort_by_key(|(_, moment)| Reverse(moment.came_cycle));
    }
    let view = |(alarm, moment): &(&Alarm, &Moment)| {
        let has_come = moment.came_ms != 0;
        AlarmView {
            name: alarm.path.clone(),
            active: is_on(alarm.active),
            waiting: is_on(alarm.waiting),
            class: alarm.class.name(),
            text: alarm.text.to_string(),
            came_ms: has_come.then_some(moment.came_ms),
            came_cycle: has_come.then_some(moment.came_cycle),
            gone_ms: (moment.gone_ms != 0).then_some(moment.gone_ms),
        }
    };
    let part = found.iter().skip(offset).take(limit).map(view);
    AlarmPage {
        total: found.len(),
        alarms: fitting(part, room),
    }
}
