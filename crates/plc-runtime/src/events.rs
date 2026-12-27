//! Chronological CPU Diagnostics Event Buffer (mirrors TIA Portal's
//! Online & Diagnostics -> Diagnostics Buffer).

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::json::escape_json;

const MAX_EVENTS: usize = 120;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EventSeverity {
    Info,
    Warning,
    Fault,
}

impl EventSeverity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warning => "WARN",
            Self::Fault => "FAULT",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DiagnosticEvent {
    pub seq: u64,
    pub unix_ms: u64,
    pub cycle: u64,
    pub severity: EventSeverity,
    pub source: String,
    pub message: String,
}

pub struct EventBuffer {
    next_seq: u64,
    entries: VecDeque<DiagnosticEvent>,
}

impl Default for EventBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBuffer {
    pub fn new() -> Self {
        let mut buf = Self {
            next_seq: 1,
            entries: VecDeque::with_capacity(MAX_EVENTS),
        };
        buf.push(
            0,
            EventSeverity::Info,
            "CPU",
            "Linux PREEMPT_RT Soft-PLC runtime initialized",
        );
        buf
    }

    pub fn push(
        &mut self,
        cycle: u64,
        severity: EventSeverity,
        source: impl Into<String>,
        message: impl Into<String>,
    ) {
        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        if self.entries.len() >= MAX_EVENTS {
            self.entries.pop_front();
        }
        self.entries.push_back(DiagnosticEvent {
            seq: self.next_seq,
            unix_ms,
            cycle,
            severity,
            source: source.into(),
            message: message.into(),
        });
        self.next_seq += 1;
    }

    pub fn to_json(&self) -> String {
        let mut items = String::new();
        // Most recent events first (classic TIA Diagnostics Buffer order).
        for (i, e) in self.entries.iter().rev().enumerate() {
            if i > 0 {
                items.push(',');
            }
            items.push_str(&format!(
                "{{\"seq\":{},\"unix_ms\":{},\"cycle\":{},\"severity\":\"{}\",\"source\":\"{}\",\"message\":\"{}\"}}",
                e.seq,
                e.unix_ms,
                e.cycle,
                e.severity.as_str(),
                escape_json(&e.source),
                escape_json(&e.message),
            ));
        }
        format!(
            "{{\"count\":{},\"events\":[{}]}}",
            self.entries.len(),
            items
        )
    }
}
