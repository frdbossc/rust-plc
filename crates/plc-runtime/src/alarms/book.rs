//! The part outside the scan: names, the history and the log.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use plc_vm::Alarm;
use serde::Serialize;

use super::{Event, Report, Reports};
use crate::{lock, log};

/// Changes that the PLC remembers.
pub const HISTORY: usize = 1_000;
/// Lines in the log in one second. After these there is one with the number of the others.
const LINES: u32 = 50;
const SECOND: Duration = Duration::from_secs(1);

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

/// An alarm that a request has acknowledged, as it was at that moment.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AcknowledgedView {
    pub name: String,
    pub class: &'static str,
    pub text: String,
    /// It is still wrong, so it stays in the list.
    pub active: bool,
}

/// The alarms of the programs whose changes can still be on their way.
struct Lists(Vec<(u32, Arc<[Alarm]>)>);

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
    history: VecDeque<HistoryView>,
    last_seq: u64,
    limit: LineLimit,
    last_token: u32,
    /// Requests that wait for the names of what they acknowledged.
    asked: Vec<(u32, Vec<AcknowledgedView>)>,
}

pub struct Book(Mutex<Inner>);

impl Lists {
    fn find(&self, generation: u32, number: u16) -> Option<&Alarm> {
        let (_, list) = self.0.iter().find(|(known, _)| *known == generation)?;
        list.get(usize::from(number))
    }
}

impl Book {
    pub fn new(reports: Reports, generation: u32, alarms: Arc<[Alarm]>) -> Self {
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
    pub fn add_program(&self, generation: u32, alarms: Arc<[Alarm]>) {
        lock(&self.0).lists.0.push((generation, alarms));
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
    pub fn history(&self, limit: usize) -> Vec<HistoryView> {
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
    pub fn acknowledged_by(&self, token: u32) -> Vec<AcknowledgedView> {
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
        while let Some(report) = self.reports.try_pop() {
            self.enter(&report);
        }
    }

    fn enter(&mut self, report: &Report) {
        let (change, number) = match report.event {
            Event::Came(number) => ("came", number),
            Event::Gone(number) => ("gone", number),
            Event::Acknowledged { alarm, .. } => ("acknowledged", alarm),
            Event::Removed(number) => ("removed", number),
            Event::Missing(count) => return self.enter_missing(report, count),
        };
        // The list of each program is there before the program is.
        let Some(alarm) = self.lists.find(report.generation, number) else {
            return self.enter_missing(report, 1);
        };
        if let Event::Acknowledged { is_active, .. } = report.event {
            let mut asked = self.asked.iter_mut();
            if let Some((_, list)) = asked.find(|(token, _)| *token == report.token) {
                list.push(AcknowledgedView {
                    name: alarm.path.clone(),
                    class: alarm.class.name(),
                    text: alarm.text.to_string(),
                    active: is_active,
                });
            }
        }
        let entry = HistoryView {
            seq: 0,
            name: Some(alarm.path.clone()),
            change,
            class: Some(alarm.class.name()),
            text: alarm.text.to_string(),
            cycle: report.cycle,
            unix_ms: report.unix_ms,
        };
        if self.limit.is_allowed() {
            let (path, class) = (&alarm.path, alarm.class.name());
            log::line(format!("ALARM {change}: {path}, {class}: {}", alarm.text));
        }
        self.remember(entry);
    }

    fn enter_missing(&mut self, report: &Report, count: u32) {
        let text = format!("{count} changes came too fast and are missing here");
        log::line(format!("ALARM {text}"));
        self.remember(HistoryView {
            seq: 0,
            name: None,
            change: "missing",
            class: None,
            text,
            cycle: report.cycle,
            unix_ms: report.unix_ms,
        });
    }

    fn remember(&mut self, entry: HistoryView) {
        self.last_seq += 1;
        if self.history.len() >= HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(HistoryView {
            seq: self.last_seq,
            ..entry
        });
    }
}

#[cfg(test)]
mod tests;
