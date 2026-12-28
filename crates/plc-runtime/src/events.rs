//! The event log: the last events in memory, and each one as a line on stderr.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::{lock, log};

const MAX_EVENTS: usize = 200;
/// Bytes of one message. Names of variables can be thousands of characters long.
const MAX_MESSAGE: usize = 2000;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Severity {
    Info,
    Warn,
    Fault,
}

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub seq: u64,
    pub unix_ms: u64,
    pub cycle: u64,
    pub severity: Severity,
    pub source: &'static str,
    pub message: String,
}

/// The number of the last event, and the events.
#[derive(Default)]
pub struct EventLog(Mutex<(u64, VecDeque<Event>)>);

impl EventLog {
    /// Never waits for stderr.
    pub fn push(&self, cycle: u64, severity: Severity, source: &'static str, mut message: String) {
        if message.len() > MAX_MESSAGE {
            message.truncate(message.floor_char_boundary(MAX_MESSAGE));
            message.push_str("...");
        }
        let label = match severity {
            Severity::Info => "INFO",
            Severity::Warn => "WARN",
            Severity::Fault => "FAULT",
        };
        log::line(format!("{label} {source}: {message}"));

        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let (last_seq, events) = &mut *lock(&self.0);
        *last_seq += 1;
        if events.len() >= MAX_EVENTS {
            events.pop_front();
        }
        events.push_back(Event {
            seq: *last_seq,
            unix_ms,
            cycle,
            severity,
            source,
            message,
        });
    }

    /// Newest last.
    pub fn list(&self) -> Vec<Event> {
        lock(&self.0).1.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_is_cut_between_two_characters() {
        let log = EventLog::default();
        log.push(0, Severity::Info, "Test", "é".repeat(MAX_MESSAGE));
        let message = &log.list()[0].message;
        assert_eq!(*message, format!("{}...", "é".repeat(MAX_MESSAGE / 2)));
    }

    #[test]
    fn keeps_the_newest_events_in_order() {
        let log = EventLog::default();
        for i in 0..MAX_EVENTS as u64 + 5 {
            log.push(i, Severity::Info, "Test", i.to_string());
        }
        let events = log.list();
        assert_eq!(events.len(), MAX_EVENTS);
        assert_eq!(events[0].seq, 6);
        assert_eq!(events[MAX_EVENTS - 1].message, "204");
        assert!(events.windows(2).all(|w| w[0].seq + 1 == w[1].seq));
    }
}
