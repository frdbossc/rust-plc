//! `alarms` and `ack`: the list of alarms as text for people, and what was acknowledged.

use jiff::tz::{Offset, TimeZone};
use jiff::Timestamp;
use serde_json::Value;

use super::show::{items, word};
use crate::client::{segment, Plc};
use crate::output::Outcome;

/// Most alarms in one answer of the PLC. No program has more.
const LIST: usize = 10_000;
/// All that the PLC remembers.
const HISTORY: usize = 1_000;

pub fn list(plc: &Plc, all: bool, history: bool) -> Outcome {
    let (path, show): (_, fn(&Value) -> String) = match (history, all) {
        (true, _) => (format!("/api/alarms/history?limit={HISTORY}"), changes),
        (false, true) => (format!("/api/alarms?all=true&limit={LIST}"), of_program),
        (false, false) => (format!("/api/alarms?limit={LIST}"), present),
    };
    let (state, data) = match plc.status().and_then(|s| Ok((s.state, plc.get(&path)?))) {
        Ok(found) => found,
        Err(e) => return Outcome::failed(e),
    };
    let mut outcome = Outcome::ok();
    if state != "RUN" && !history {
        outcome = outcome.text(format!("the PLC is in {state}: no alarm comes or goes"));
    }
    outcome
        .text(show(&data))
        .field("state", state)
        .field("data", data)
}

/// Without a name: all that are waiting.
pub fn acknowledge(plc: &Plc, name: Option<&str>) -> Outcome {
    let path = match name {
        Some(name) => format!("/api/alarms/{}/ack", segment(name)),
        None => "/api/alarms/ack".to_string(),
    };
    let answer = match plc.status().and_then(|_| plc.post(&path)) {
        Ok(answer) => answer,
        Err(e) => return Outcome::failed(e),
    };
    let done = items(&answer["acknowledged"]);
    let mut outcome = Outcome::ok();
    for alarm in done {
        let still = match alarm["active"] == true {
            true => " (still active)",
            false => "",
        };
        let (name, text) = (word(&alarm["name"]), word(&alarm["text"]));
        outcome = outcome.text(format!("acknowledged {name}{still}: {text}"));
    }
    let count = answer["count"].as_u64().unwrap_or(0) as usize;
    match (name, count - done.len().min(count)) {
        (_, 0) => {}
        // The PLC could not store what happened, but it did.
        (Some(name), _) => outcome = outcome.text(format!("acknowledged {name}")),
        (None, more) => outcome = outcome.text(format!("acknowledged {more} more")),
    }
    if count == 0 {
        // Not an error: somebody else may have been faster.
        outcome = outcome.text(match name {
            Some(name) => {
                let active = plc.get(&format!("/api/variables/{}.Active", segment(name)));
                let still = match active.is_ok_and(|variable| variable["value"] == true) {
                    true => ", and is still active",
                    false => "",
                };
                format!("{name} was not waiting for anybody{still}")
            }
            None => "no alarm was waiting for anybody".to_string(),
        });
    }
    outcome.field("data", answer)
}

fn present(page: &Value) -> String {
    table(page, "no alarms")
}

fn of_program(page: &Value) -> String {
    table(page, "the program has no alarms")
}

fn table(page: &Value, nothing: &str) -> String {
    let list = items(&page["alarms"]);
    if list.is_empty() {
        return nothing.to_string();
    }
    let clock = Clock::local();
    let mut lines = vec![format!(
        "{:<20} {:<15} {:<8} {}",
        format!("came (UTC{})", clock.0),
        "state",
        "class",
        "alarm"
    )];
    for alarm in list {
        let state = match (alarm["active"] == true, alarm["waiting"] == true) {
            (true, true) => "active, waiting",
            (true, false) => "active",
            (false, true) => "gone, waiting",
            (false, false) => "-",
        };
        lines.push(format!(
            "{:<20} {state:<15} {:<8} {}: {}",
            clock.show(&alarm["came_ms"]),
            word(&alarm["class"]),
            word(&alarm["name"]),
            word(&alarm["text"])
        ));
    }
    let total = page["total"].as_u64().unwrap_or(0) as usize;
    if total > list.len() {
        lines.push(format!("... {} of {total}", list.len()));
    }
    lines.join("\n")
}

fn changes(history: &Value) -> String {
    let list = items(history);
    if list.is_empty() {
        return "no alarm has changed since the PLC started".to_string();
    }
    let clock = Clock::local();
    let mut lines = vec![format!(
        "{:<20} {:<12} {:<8} {}",
        format!("time (UTC{})", clock.0),
        "change",
        "class",
        "alarm"
    )];
    for entry in list {
        let name = match &entry["name"] {
            Value::Null => String::new(),
            name => format!("{}: ", word(name)),
        };
        lines.push(format!(
            "{:<20} {:<12} {:<8} {name}{}",
            clock.show(&entry["unix_ms"]),
            word(&entry["change"]),
            word(&entry["class"]),
            word(&entry["text"])
        ));
    }
    lines.join("\n")
}

/// The times of one table. All of them have the offset of now, which is in the header, so no hour
/// of the year is there twice.
struct Clock(Offset);

impl Clock {
    /// Of this computer, as the clock on the wall.
    fn local() -> Self {
        Self(TimeZone::system().to_offset(Timestamp::now()))
    }

    /// Milliseconds since 1970 as `2026-12-28 15:04:05`.
    fn show(&self, ms: &Value) -> String {
        let time = ms.as_i64().map(Timestamp::from_millisecond);
        time.and_then(Result::ok).map_or("-".to_string(), |time| {
            let time = self.0.to_datetime(time);
            time.strftime("%Y-%m-%d %H:%M:%S").to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_have_the_offset_of_the_header() {
        let show =
            |seconds, ms: i64| Clock(Offset::from_seconds(seconds).unwrap()).show(&ms.into());
        assert_eq!(show(0, 1_798_478_000_999), "2026-12-28 17:13:20");
        assert_eq!(show(3_600, 1_798_478_000_000), "2026-12-28 18:13:20");
        assert_eq!(show(-34_200, 0), "1969-12-31 14:30:00");
        assert_eq!(Clock::local().show(&Value::Null), "-");
        assert_eq!(show(0, i64::MAX), "-");
    }
}
