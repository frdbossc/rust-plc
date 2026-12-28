//! `alarms` and `ack`: the list of alarms as text for people, and what was acknowledged.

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
    super::read(plc, &path, show)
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
            Some(name) => format!("{name} was not waiting for anybody"),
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
    let mut lines = vec![format!(
        "{:<20} {:<15} {:<8} {}",
        "came (UTC)", "state", "class", "alarm"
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
            time(&alarm["came_ms"]),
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
    let mut lines = vec![format!(
        "{:<20} {:<12} {:<8} {}",
        "time (UTC)", "change", "class", "alarm"
    )];
    for entry in list {
        let name = match &entry["name"] {
            Value::Null => String::new(),
            name => format!("{}: ", word(name)),
        };
        lines.push(format!(
            "{:<20} {:<12} {:<8} {name}{}",
            time(&entry["unix_ms"]),
            word(&entry["change"]),
            word(&entry["class"]),
            word(&entry["text"])
        ));
    }
    lines.join("\n")
}

/// Milliseconds since 1970 as `2026-12-28 15:04:05`. The PLC can be in another time zone than
/// this computer, so it is the time of no zone.
fn time(ms: &Value) -> String {
    let Some(ms) = ms.as_i64() else {
        return "-".to_string();
    };
    let seconds = ms.div_euclid(1_000);
    let (days, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = date(days);
    let (hour, minute, second) = (second / 3_600, second / 60 % 60, second % 60);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

/// The date of a day, counted from 1 January 1970. The years here begin in March, so that a leap
/// day is the last one of a year.
fn date(days: i64) -> (i64, i64, i64) {
    const DAYS_OF_400_YEARS: i64 = 146_097;
    let days = days + 719_468; // from 1 March of the year 0
    let era = days.div_euclid(DAYS_OF_400_YEARS);
    let day = days.rem_euclid(DAYS_OF_400_YEARS);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    (year + era * 400 + next, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_dates_of_the_calendar() {
        for (seconds, expected) in [
            (0_i64, "1970-01-01 00:00:00"),
            (951_782_399, "2000-02-28 23:59:59"),
            (951_782_400, "2000-02-29 00:00:00"),
            (951_868_800, "2000-03-01 00:00:00"),
            (1_735_689_599, "2024-12-31 23:59:59"),
            (1_798_478_000, "2026-12-28 17:13:20"),
            (4_107_542_400, "2100-03-01 00:00:00"),
            (-1, "1969-12-31 23:59:59"),
        ] {
            assert_eq!(time(&Value::from(seconds * 1_000)), expected);
        }
        assert_eq!(time(&Value::Null), "-");
        // Every day is the one after the day before.
        let mut last = date(-1);
        for day in 0..80_000 {
            let next = date(day);
            let is_next_day = (next.0, next.1) == (last.0, last.1) && next.2 == last.2 + 1;
            let is_next_month = next.2 == 1 && (next.1 == last.1 % 12 + 1) && last.2 >= 28;
            assert!(is_next_day || is_next_month, "{last:?} {next:?}");
            last = next;
        }
    }
}
