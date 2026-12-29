//! The part outside the scan: names, the history and the log.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use plc_vm::Alarm;

use super::{Event, List, Report, Reports, QUEUE};
use crate::{lock, log};

/// Changes that the PLC remembers.
pub const HISTORY: usize = 1_000;
/// Lines in the log in one second. After these there is one with the number of the others.
const LINES: u32 = 50;
const SECOND: Duration = Duration::from_secs(1);

/// One entry of the history.
#[derive(Clone, Debug)]
pub struct Entry {
    pub seq: u64,
    /// `None` when changes are missing here.
    pub alarm: Option<Arc<Alarm>>,
    pub change: &'static str,
    /// How many are missing.
    pub missing: u32,
    pub cycle: u64,
    pub unix_ms: u64,
}

impl Entry {
    pub fn missing_text(&self) -> String {
        let count = self.missing;
        format!("{count} changes came too fast and are missing here")
    }
}

/// An alarm that a request has acknowledged.
#[derive(Clone, Debug)]
pub struct Acknowledged {
    pub alarm: Arc<Alarm>,
    pub is_active: bool,
}

/// The alarms of the programs whose changes can still be on their way.
struct Lists(Vec<(u32, List)>);

struct LineLimit {
    /// Of the present second.
    start: Instant,
    changes: u32,
}

impl LineLimit {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            changes: 0,
        }
    }

    /// Starts to count again when a second is over. Gives how many lines were left out in it.
    fn begin(&mut self, now: Instant) -> Option<u32> {
        if now.saturating_duration_since(self.start) < SECOND {
            return None;
        }
        let changes = std::mem::replace(self, Self::new(now)).changes;
        changes.checked_sub(LINES).filter(|more| *more > 0)
    }

    fn is_allowed(&mut self) -> bool {
        self.changes = self.changes.saturating_add(1);
        self.changes <= LINES
    }
}

struct Inner {
    reports: Reports,
    lists: Lists,
    history: VecDeque<Entry>,
    last_seq: u64,
    limit: LineLimit,
    last_token: u32,
    /// Requests that wait for the names of what they acknowledged.
    asked: Vec<(u32, Vec<Acknowledged>)>,
}

pub struct Book(Mutex<Inner>);

impl Lists {
    fn find(&self, generation: u32, number: u16) -> Option<&Arc<Alarm>> {
        let (_, list) = self.0.iter().find(|(known, _)| *known == generation)?;
        list.get(usize::from(number))
    }
}

impl Book {
    pub fn new(reports: Reports, generation: u32, alarms: List) -> Self {
        Self(Mutex::new(Inner {
            reports,
            lists: Lists(vec![(generation, alarms)]),
            history: VecDeque::new(),
            last_seq: 0,
            limit: LineLimit::new(Instant::now()),
            last_token: 0,
            asked: Vec::new(),
        }))
    }

    /// Before a program goes to the scan.
    pub fn add_program(&self, generation: u32, alarms: List) {
        lock(&self.0).lists.0.push((generation, alarms));
    }

    /// The scan has refused this program, or never got it.
    pub fn remove_program(&self, generation: u32) {
        let lists = &mut lock(&self.0).lists.0;
        lists.retain(|(known, _)| *known != generation);
    }

    /// Takes what the scan has reported. `active` is the program that the scan has taken for sure
    /// before this call, so nothing more comes about an older one.
    pub fn update(&self, active: u32) {
        let mut inner = lock(&self.0);
        inner.take(Instant::now());
        let lists = &mut inner.lists.0;
        if let Some(at) = lists.iter().position(|(known, _)| *known == active) {
            lists.drain(..at);
        }
    }

    /// The newest first.
    pub fn history(&self, limit: usize) -> Vec<Entry> {
        let inner = lock(&self.0);
        inner.history.iter().rev().take(limit).cloned().collect()
    }

    /// A number for a request, to find out afterwards what it acknowledged.
    pub fn ask(&self) -> u32 {
        let mut inner = lock(&self.0);
        // 0 stands for no request.
        inner.last_token = inner.last_token.checked_add(1).unwrap_or(1);
        let token = inner.last_token;
        inner.asked.push((token, Vec::new()));
        token
    }

    /// The answer to [`Book::ask`]. Also to be called when the request failed.
    pub fn acknowledged_by(&self, token: u32) -> Vec<Acknowledged> {
        let mut inner = lock(&self.0);
        inner.take(Instant::now());
        let at = inner.asked.iter().position(|(asked, _)| *asked == token);
        at.map(|at| inner.asked.swap_remove(at).1)
            .unwrap_or_default()
    }
}

impl Inner {
    fn take(&mut self, now: Instant) {
        if let Some(more) = self.limit.begin(now) {
            log::line(format!(
                "ALARM {more} more changes in one second, see the history"
            ));
        }
        // Everything that was there before this call. More can come all the time.
        for _ in 0..QUEUE {
            let Some(report) = self.reports.try_pop() else {
                break;
            };
            self.enter(&report);
        }
    }

    fn enter(&mut self, report: &Report) {
        let (change, number) = match report.event {
            Event::Came(number) => ("came", number),
            Event::Gone(number) => ("gone", number),
            Event::Acknowledged { alarm, .. } => ("acknowledged", alarm),
            Event::Removed(number) => ("removed", number),
            Event::Missing(count) => return self.remember("missing", None, count, report),
        };
        // The list of each program is there before the program is.
        let Some(alarm) = self.lists.find(report.generation, number) else {
            return self.remember("missing", None, 1, report);
        };
        let alarm = Arc::clone(alarm);
        if let Event::Acknowledged { is_active, .. } = report.event {
            let mut asked = self.asked.iter_mut();
            if let Some((_, list)) = asked.find(|(token, _)| *token == report.token) {
                let alarm = Arc::clone(&alarm);
                list.push(Acknowledged { alarm, is_active });
            }
        }
        self.remember(change, Some(alarm), 0, report);
    }

    /// In the history and the log.
    fn remember(
        &mut self,
        change: &'static str,
        alarm: Option<Arc<Alarm>>,
        missing: u32,
        report: &Report,
    ) {
        self.last_seq += 1;
        let entry = Entry {
            seq: self.last_seq,
            alarm,
            change,
            missing,
            cycle: report.cycle,
            unix_ms: report.unix_ms,
        };
        if self.limit.is_allowed() {
            log::line(match &entry.alarm {
                Some(alarm) => {
                    let (path, class) = (&alarm.path, alarm.class.name());
                    format!("ALARM {change}: {path}, {class}: {}", alarm.text)
                }
                None => format!("ALARM {}", entry.missing_text()),
            });
        }
        if self.history.len() >= HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(entry);
    }
}

#[cfg(test)]
mod tests;
