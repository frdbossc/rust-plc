//! The part in the scan. Nothing here allocates, locks or waits.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use plc_vm::{Alarm, Machine};

use super::{Event, Follow, Report, Reporter};

/// When something happened to an alarm. 0 for a time that there isn't.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    /// The last time that it came.
    pub came_ms: u64,
    pub came_cycle: u64,
    /// When it went after that.
    pub gone_ms: u64,
}

/// Both bits of an alarm, as they were at the last look.
const ACTIVE: u8 = 1;
const WAITING: u8 = 2;

/// All alarms of one program.
pub struct Watch {
    /// Where `Active` and `Waiting` of each alarm are.
    places: Box<[(u32, u32)]>,
    seen: Box<[u8]>,
    moments: Box<[Moment]>,
    active: u16,
    waiting: u16,
}

pub fn unix_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |time| time.as_millis() as u64)
}

fn bits(data: &[u8], (active, waiting): (u32, u32)) -> u8 {
    let is_on = |at: u32| data.get(at as usize).is_some_and(|byte| *byte != 0);
    (u8::from(is_on(active)) * ACTIVE) | (u8::from(is_on(waiting)) * WAITING)
}

/// How a count changes.
fn count(number: &mut u16, was: bool, is: bool) {
    *number = number.saturating_add(is.into()).saturating_sub(was.into());
}

impl Watch {
    /// For a program that has not run yet. An alarm that is there already was retained. Nobody
    /// knows any more when it came, so it gets the time of now.
    pub fn new(alarms: &[Arc<Alarm>], data: &[u8]) -> Self {
        let places: Box<[_]> = alarms.iter().map(|a| (a.active, a.waiting)).collect();
        let seen: Box<[_]> = places.iter().map(|place| bits(data, *place)).collect();
        let now = unix_ms();
        let moment = |bits: &u8| match bits {
            0 => Moment::default(),
            _ => Moment {
                came_ms: now,
                came_cycle: 0,
                gone_ms: if bits & ACTIVE == 0 { now } else { 0 },
            },
        };
        let count = |bit: u8| seen.iter().filter(|bits| **bits & bit != 0).count() as u16;
        Self {
            moments: seen.iter().map(moment).collect(),
            active: count(ACTIVE),
            waiting: count(WAITING),
            places,
            seen,
        }
    }

    /// How many are active, and how many wait for somebody.
    pub fn counts(&self) -> (u16, u16) {
        (self.active, self.waiting)
    }

    pub fn moments(&self) -> &[Moment] {
        &self.moments
    }

    /// Reports what is different since the last look. `report` has the scan; the time and the
    /// event are filled in here.
    pub fn look(&mut self, data: &[u8], reporter: &mut Reporter, mut report: Report) {
        let mut now = 0;
        for (number, place) in self.places.iter().enumerate() {
            let is = bits(data, *place);
            let was = self.seen[number];
            if is == was {
                continue;
            }
            // One time for all of a scan, and only when there is something.
            if now == 0 {
                now = unix_ms();
                report.unix_ms = now;
            }
            self.seen[number] = is;
            count(&mut self.active, was & ACTIVE != 0, is & ACTIVE != 0);
            count(&mut self.waiting, was & WAITING != 0, is & WAITING != 0);
            let alarm = number as u16;
            let mut push = |event| reporter.push(Report { event, ..report });
            let (was_active, is_active) = (was & ACTIVE != 0, is & ACTIVE != 0);
            // Only an alarm that comes begins to wait. So it came, also when another call in the
            // same scan made it go again.
            let comes = is & !was != 0;
            // In the order in which it happened.
            if was & !is & WAITING != 0 {
                push(Event::Acknowledged { alarm, is_active });
            }
            let moment = &mut self.moments[number];
            if was_active && (comes || !is_active) {
                moment.gone_ms = now;
                push(Event::Gone(alarm));
            }
            if comes {
                *moment = Moment {
                    came_ms: now,
                    came_cycle: report.cycle,
                    gone_ms: 0,
                };
                push(Event::Came(alarm));
                if !is_active {
                    moment.gone_ms = now;
                    push(Event::Gone(alarm));
                }
            }
        }
    }

    /// Acknowledges one alarm, or all that wait. Gives how many did.
    pub fn acknowledge(
        &mut self,
        which: Option<u16>,
        machine: &mut Machine,
        reporter: &mut Reporter,
        report: Report,
    ) -> u16 {
        let before = self.waiting;
        let mut clear = |number: usize| {
            let waits = self.seen.get(number).is_some_and(|b| b & WAITING != 0);
            if let Some((_, waiting)) = self.places.get(number).filter(|_| waits) {
                machine.write(*waiting, &[0]);
            }
        };
        match which {
            Some(number) => clear(number.into()),
            None => (0..self.places.len()).for_each(clear),
        }
        self.look(machine.data(), reporter, report);
        before - self.waiting.min(before)
    }

    /// The program of `old` gives its place to the one of this watch, whose memory has the values
    /// already.
    pub fn take_over(
        &mut self,
        old: &Watch,
        follow: &Follow,
        reporter: &mut Reporter,
        mut report: Report,
    ) {
        for (number, from) in follow.from.iter().enumerate() {
            let Some(from) = from.map(usize::from) else {
                continue;
            };
            let (Some(seen), Some(moment)) =
                (self.seen.get_mut(number), self.moments.get_mut(number))
            else {
                continue;
            };
            let was = std::mem::replace(seen, old.seen.get(from).copied().unwrap_or(0));
            *moment = old.moments.get(from).copied().unwrap_or_default();
            count(&mut self.active, was & ACTIVE != 0, *seen & ACTIVE != 0);
            count(&mut self.waiting, was & WAITING != 0, *seen & WAITING != 0);
        }
        let mut now = 0;
        for alarm in &follow.removed {
            if old
                .seen
                .get(usize::from(*alarm))
                .is_some_and(|bits| *bits != 0)
            {
                if now == 0 {
                    now = unix_ms();
                    report.unix_ms = now;
                }
                let event = Event::Removed(*alarm);
                reporter.push(Report { event, ..report });
            }
        }
    }
}
