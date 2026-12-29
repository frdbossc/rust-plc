//! The list of the alarms that are there now, out of one copy of the variables.

use std::cmp::Reverse;
use std::sync::Arc;

use plc_vm::Alarm;
use serde::Serialize;

use super::{Acknowledged, Entry, Moment};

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

/// One entry of the history.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistoryView {
    /// Goes up by one for each entry since the start of the process.
    pub seq: u64,
    /// `null` when changes are missing here.
    pub name: Option<String>,
    /// `came`, `gone`, `acknowledged`, `removed` or `missing`.
    pub change: &'static str,
    pub class: Option<&'static str>,
    pub text: String,
    pub cycle: u64,
    pub unix_ms: u64,
}

impl From<&Entry> for HistoryView {
    fn from(entry: &Entry) -> Self {
        let alarm = entry.alarm.as_ref();
        Self {
            seq: entry.seq,
            name: alarm.map(|alarm| alarm.path.clone()),
            change: entry.change,
            class: alarm.map(|alarm| alarm.class.name()),
            text: match alarm {
                Some(alarm) => alarm.text.to_string(),
                None => entry.missing_text(),
            },
            cycle: entry.cycle,
            unix_ms: entry.unix_ms,
        }
    }
}

/// An alarm that a request has acknowledged, as it was at that moment.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AcknowledgedView {
    pub name: String,
    pub class: &'static str,
    pub text: String,
    /// It is still wrong, so it stays in the list.
    pub active: bool,
}

impl From<&Acknowledged> for AcknowledgedView {
    fn from(done: &Acknowledged) -> Self {
        Self {
            name: done.alarm.path.clone(),
            class: done.alarm.class.name(),
            text: done.alarm.text.to_string(),
            active: done.is_active,
        }
    }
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

/// For a message about an alarm that doesn't exist: the one that somebody may have meant.
pub fn nearest<'a>(alarms: &'a [Arc<Alarm>], path: &str) -> Option<&'a str> {
    let wanted = path.to_ascii_lowercase();
    let mut best: Option<(usize, &str)> = None;
    for alarm in alarms {
        let known = alarm.path.to_ascii_lowercase();
        // A part of the path is enough, such as the name without the block around it.
        let difference = match known.contains(&wanted) {
            true => 0,
            false => difference(known.as_bytes(), wanted.as_bytes()),
        };
        let is_near = difference <= wanted.len() / 3;
        if is_near && best.is_none_or(|(least, _)| difference < least) {
            best = Some((difference, &alarm.path));
        }
    }
    best.map(|(_, path)| path)
}

/// How much is left of the longer one without the same start and the same end.
fn difference(a: &[u8], b: &[u8]) -> usize {
    let start = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let (a, b) = (&a[start..], &b[start..]);
    let ends = a.iter().rev().zip(b.iter().rev());
    let end = ends.take_while(|(a, b)| a == b).count();
    a.len().max(b.len()) - end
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
    alarms: &[Arc<Alarm>],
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
    let view = |(alarm, moment): &(&Arc<Alarm>, &Moment)| {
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
