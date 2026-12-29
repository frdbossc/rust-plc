//! What the PLC does after a change. "Accepted" doesn't say yet that it works.

use std::thread;
use std::time::{Duration, Instant};

use crate::client::{Plc, Status};

/// A program that has run this many scans doesn't fail in its first one.
const SCANS: u64 = 50;
/// Or as many scans as fit in this time, when they are long.
const SCANS_WITHIN: Duration = Duration::from_secs(2);
/// Longest time to wait for every task to end at least one run after a deploy.
const TASKS_WITHIN: Duration = Duration::from_secs(30);
/// Time for the PLC to report the program it was sent, and for a device to turn its outputs off.
const HAPPENS_WITHIN: Duration = Duration::from_secs(5);
/// Time for the fieldbus to start.
const STARTS_WITHIN: Duration = Duration::from_secs(30);
/// Time for one answer, also at the end of a wait.
const ANSWERS_WITHIN: Duration = Duration::from_secs(1);
const PAUSE: Duration = Duration::from_millis(20);

/// Result of waiting for scans and tasks after a deploy.
pub struct AfterDeploy {
    pub status: Status,
    /// Tasks that had not ended one run within `TASKS_WITHIN`.
    pub unseen_tasks: Vec<String>,
}

enum WaitOutcome {
    Done(Status),
    TimedOut(Box<Status>),
    Error(String),
}

/// Reads the status until `done`. `TimedOut` or `Error` has what was seen last.
fn wait(plc: &Plc, within: Duration, mut done: impl FnMut(&Status) -> bool) -> WaitOutcome {
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let seen = plc.status_within(left.max(ANSWERS_WITHIN));
        match seen {
            Ok(status) if done(&status) => return WaitOutcome::Done(status),
            Ok(status) if Instant::now() >= deadline => {
                return WaitOutcome::TimedOut(Box::new(status))
            }
            Err(e) if Instant::now() >= deadline => return WaitOutcome::Error(e),
            _ => thread::sleep(PAUSE),
        }
    }
}

/// Waits until the PLC reports the program with this checksum and no online change is still
/// waiting (`change == null`). Keeps waiting as long as `change` is non-null (F0008 bounds
/// open runs on the PLC).
pub fn for_program(plc: &Plc, crc: u32) -> Result<(), String> {
    for_program_within(plc, crc, HAPPENS_WITHIN, None)
}

fn for_program_within(
    plc: &Plc,
    crc: u32,
    idle_within: Duration,
    max_within: Option<Duration>,
) -> Result<(), String> {
    let start = Instant::now();
    let max_deadline = max_within.map(|limit| start + limit);
    let clamp = |deadline: Instant| max_deadline.map_or(deadline, |max| deadline.min(max));
    let mut idle_deadline = clamp(start + idle_within);
    let last = loop {
        let left = idle_deadline.saturating_duration_since(Instant::now());
        match plc.status_within(left.max(ANSWERS_WITHIN)) {
            Ok(status) if status.crc == u64::from(crc) && !status.change_waiting => return Ok(()),
            Ok(status) if status.change_waiting => {
                let now = Instant::now();
                if max_deadline.is_some_and(|max| now >= max) {
                    break Ok(status);
                }
                idle_deadline = clamp(now + idle_within);
            }
            seen if Instant::now() >= idle_deadline => break seen,
            _ => {}
        }
        thread::sleep(PAUSE);
    };
    let waited = start.elapsed().as_secs().max(idle_within.as_secs());
    let seen = match last {
        Ok(status) if status.change_waiting && !status.change_waits_for.is_empty() => format!(
            "an online change is still waiting for task(s): {}",
            status.change_waits_for.join(", ")
        ),
        Ok(status) if status.change_waiting => {
            "an online change is still waiting for open tasks to finish".to_string()
        }
        Ok(status) => format!("it reports crc {}, not {crc}", status.crc),
        Err(e) => e,
    };
    Err(format!(
        "the PLC at {} does not have the new program {waited} s after it was sent: {seen}",
        plc.url()
    ))
}

/// Lets the PLC run some scans when it is in RUN, and gives its state after that. In another
/// state no program runs, so there is nothing to wait for.
pub fn some_scans(plc: &Plc) -> Result<Status, String> {
    let start = plc.status()?;
    if !start.is_in("RUN") {
        return Ok(start);
    }
    let within = SCANS_WITHIN.max(start.few_scans());
    let last = wait(plc, within, |status| {
        !status.is_in("RUN") || status.cycle >= start.cycle + SCANS
    });
    match last {
        WaitOutcome::Done(status) => Ok(status),
        WaitOutcome::TimedOut(status) if status.cycle > start.cycle => Ok(*status),
        WaitOutcome::TimedOut(_) => Err(format!(
            "the PLC at {} is in RUN, but no scan has ended for {} s",
            plc.url(),
            within.as_secs()
        )),
        WaitOutcome::Error(e) => Err(e),
    }
}

/// Lets the PLC run some scans after a deploy and waits until every task has ended at least one
/// run, up to [`TASKS_WITHIN`] (30 s). Stops immediately if another program (`crc != expected_crc`)
/// replaces the deployed one. If some tasks have not ended a run in time, their names are returned
/// in [`AfterDeploy::unseen_tasks`].
pub fn some_scans_for_deploy(plc: &Plc, expected_crc: u32) -> Result<AfterDeploy, String> {
    some_scans_for_deploy_within(plc, expected_crc, SCANS_WITHIN, TASKS_WITHIN)
}

fn some_scans_for_deploy_within(
    plc: &Plc,
    expected_crc: u32,
    scans_within: Duration,
    tasks_within: Duration,
) -> Result<AfterDeploy, String> {
    let started_at = Instant::now();
    let expected = u64::from(expected_crc);
    let start = plc.status()?;
    if !start.is_in("RUN") || start.crc != expected {
        return Ok(AfterDeploy {
            status: start,
            unseen_tasks: Vec::new(),
        });
    }
    let within = scans_within.max(start.few_scans());
    let status = match wait(plc, within, |status| {
        !status.is_in("RUN") || status.crc != expected || status.cycle >= start.cycle + SCANS
    }) {
        WaitOutcome::Done(status) => status,
        WaitOutcome::TimedOut(status) if status.cycle > start.cycle => *status,
        WaitOutcome::TimedOut(_) => {
            return Err(format!(
                "the PLC at {} is in RUN, but no scan has ended for {} s",
                plc.url(),
                within.as_secs()
            ))
        }
        WaitOutcome::Error(e) => return Err(e),
    };
    if !status.is_in("RUN") || all_tasks_ended(&status) || status.crc != expected {
        return Ok(AfterDeploy {
            status,
            unseen_tasks: Vec::new(),
        });
    }
    let remaining = tasks_within.saturating_sub(started_at.elapsed());
    if remaining.is_zero() {
        let unseen_tasks = unseen_task_names(&status);
        return Ok(AfterDeploy {
            status,
            unseen_tasks,
        });
    }
    match wait(plc, remaining, |s| {
        !s.is_in("RUN") || all_tasks_ended(s) || s.crc != expected
    }) {
        WaitOutcome::Done(status) => Ok(AfterDeploy {
            status,
            unseen_tasks: Vec::new(),
        }),
        WaitOutcome::TimedOut(status) => {
            let unseen_tasks = unseen_task_names(&status);
            Ok(AfterDeploy {
                status: *status,
                unseen_tasks,
            })
        }
        WaitOutcome::Error(e) => Err(e),
    }
}

fn all_tasks_ended(status: &Status) -> bool {
    status.tasks.iter().all(|task| task.ends >= 1)
}

fn unseen_task_names(status: &Status) -> Vec<String> {
    status
        .tasks
        .iter()
        .filter(|task| task.ends == 0)
        .map(|task| task.name.clone())
        .collect()
}

/// Waits until the fieldbus has started or not, after a reset.
pub fn for_bus(plc: &Plc) -> Result<Status, String> {
    match wait(plc, STARTS_WITHIN, |status| !status.is_in("STARTING")) {
        WaitOutcome::Done(_) => some_scans(plc),
        WaitOutcome::TimedOut(_) => Err(format!(
            "the fieldbus has not started within {} s. The PLC goes on trying, see `plcctl status`",
            STARTS_WITHIN.as_secs()
        )),
        WaitOutcome::Error(e) => Err(e),
    }
}

/// Waits until the PLC has left RUN and its outputs are off, after a stop.
pub fn for_outputs_off(plc: &Plc) -> Result<Status, String> {
    let is_off = |status: &Status| !status.is_in("RUN") && status.outputs_off;
    match wait(plc, HAPPENS_WITHIN, is_off) {
        WaitOutcome::Done(status) => Ok(status),
        WaitOutcome::TimedOut(status) if status.is_in("RUN") => {
            Err("the PLC is still in RUN".to_string())
        }
        WaitOutcome::TimedOut(status) => Err(format!(
            "the PLC is in {}, but the device has not confirmed that its outputs are off",
            status.state
        )),
        WaitOutcome::Error(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    fn stub_server(
        body: impl Fn(usize) -> String + Send + 'static,
    ) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let mut count = 0usize;
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf);
                        let payload = body(count);
                        count += 1;
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        (format!("http://{addr}"), stop, handle)
    }

    #[test]
    fn for_program_waits_past_idle_window_while_change_is_pending() {
        let (url, stop, handle) = stub_server(|count| {
            let waiting = count < 8;
            let crc = if waiting { 1 } else { 42 };
            let change = if waiting {
                json!({"waits_for": ["quality"], "since_ms": 120})
            } else {
                serde_json::Value::Null
            };
            json!({
                "name": "Demo",
                "state": "RUN",
                "fault": null,
                "outputs_off": false,
                "cycle": 100 + count,
                "period_us": 1000,
                "program": {"crc": crc},
                "change": change,
            })
            .to_string()
        });
        let plc = Plc::new(&url);
        let res = for_program_within(
            &plc,
            42,
            Duration::from_millis(80),
            Some(Duration::from_secs(2)),
        );
        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
        assert!(res.is_ok(), "{res:?}");
    }

    #[test]
    fn for_program_waits_for_same_crc_while_change_is_still_pending() {
        let seen_polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let polls_ref = Arc::clone(&seen_polls);
        let (url, stop, handle) = stub_server(move |count| {
            polls_ref.store(count + 1, Ordering::Relaxed);
            let waiting = count < 4;
            let change = if waiting {
                json!({"waits_for": ["quality"], "since_ms": 50})
            } else {
                serde_json::Value::Null
            };
            json!({
                "name": "Demo",
                "state": "RUN",
                "fault": null,
                "outputs_off": false,
                "cycle": 100 + count,
                "period_us": 1000,
                "program": {"crc": 42},
                "change": change,
            })
            .to_string()
        });
        let plc = Plc::new(&url);
        let res = for_program_within(&plc, 42, Duration::from_millis(100), None);
        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
        assert!(res.is_ok(), "{res:?}");
        assert!(seen_polls.load(Ordering::Relaxed) >= 5);
    }

    #[test]
    fn for_program_timeout_names_waiting_tasks() {
        let (url, stop, handle) = stub_server(|_| {
            json!({
                "name": "Demo",
                "state": "RUN",
                "fault": null,
                "outputs_off": false,
                "cycle": 100,
                "period_us": 1000,
                "program": {"crc": 1},
                "change": {"waits_for": ["quality", "batch"], "since_ms": 500},
            })
            .to_string()
        });
        let plc = Plc::new(&url);
        let err = for_program_within(
            &plc,
            42,
            Duration::from_millis(40),
            Some(Duration::from_millis(120)),
        )
        .unwrap_err();
        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
        assert!(err.contains("quality, batch"), "{err}");
    }

    #[test]
    fn some_scans_for_deploy_reports_unseen_tasks_on_timeout_and_stops_on_wrong_crc() {
        let (url, stop, handle) = stub_server(|count| {
            json!({
                "name": "Demo",
                "state": "RUN",
                "fault": null,
                "outputs_off": false,
                "cycle": 100 + count * 100,
                "period_us": 1000,
                "program": {"crc": 42},
                "tasks": [
                    {"name": "press", "every_ms": 1, "starts": 100, "ends": 100, "left_out": 0, "open_ms": null, "longest_ms": 1, "longest_steps": 10},
                    {"name": "quality", "every_ms": 60000, "starts": 1, "ends": 0, "left_out": 0, "open_ms": 50, "longest_ms": 50, "longest_steps": 100},
                ],
            })
            .to_string()
        });
        let plc = Plc::new(&url);
        let after = some_scans_for_deploy_within(
            &plc,
            42,
            Duration::from_millis(80),
            Duration::from_millis(150),
        )
        .unwrap();
        assert_eq!(after.unseen_tasks, vec!["quality".to_string()]);
        // Mismatched initial CRC returns immediately without waiting for tasks.
        let started = std::time::Instant::now();
        let mismatch =
            some_scans_for_deploy_within(&plc, 99, Duration::from_secs(5), Duration::from_secs(30))
                .unwrap();
        assert_eq!(mismatch.status.crc, 42);
        assert!(started.elapsed() < Duration::from_secs(1));
        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }
}
