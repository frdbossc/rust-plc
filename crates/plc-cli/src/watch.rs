//! What the PLC does after a change. "Accepted" doesn't say yet that it works.

use std::thread;
use std::time::{Duration, Instant};

use crate::client::{Plc, Status};

/// A program that has run this many scans doesn't fail in its first one.
const SCANS: u64 = 50;
/// Or as many scans as fit in this time, when they are long.
const SCANS_WITHIN: Duration = Duration::from_secs(2);
/// Time for the PLC to report the program it was sent, and for a device to turn its outputs off.
const HAPPENS_WITHIN: Duration = Duration::from_secs(5);
/// Time for the fieldbus to start.
const STARTS_WITHIN: Duration = Duration::from_secs(30);
/// Time for one answer, also at the end of a wait.
const ANSWERS_WITHIN: Duration = Duration::from_secs(1);
const PAUSE: Duration = Duration::from_millis(20);

/// Reads the status until `done`. `Err` has what was seen last.
fn wait(
    plc: &Plc,
    within: Duration,
    mut done: impl FnMut(&Status) -> bool,
) -> Result<Status, Result<Status, String>> {
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let seen = plc.status_within(left.max(ANSWERS_WITHIN));
        match seen {
            Ok(status) if done(&status) => return Ok(status),
            seen if Instant::now() >= deadline => return Err(seen),
            _ => thread::sleep(PAUSE),
        }
    }
}

/// Waits until the PLC reports the program with this checksum.
pub fn for_program(plc: &Plc, crc: u32) -> Result<(), String> {
    let has_it = |status: &Status| status.crc == u64::from(crc);
    let last = match wait(plc, HAPPENS_WITHIN, has_it) {
        Ok(_) => return Ok(()),
        Err(last) => last,
    };
    let seen = match last {
        Ok(status) => format!("it reports crc {}, not {crc}", status.crc),
        Err(e) => e,
    };
    Err(format!(
        "the PLC at {} does not have the new program {} s after it was sent: {seen}",
        plc.url(),
        HAPPENS_WITHIN.as_secs()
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
        Ok(status) => Ok(status),
        Err(Ok(status)) if status.cycle > start.cycle => Ok(status),
        Err(Ok(_)) => Err(format!(
            "the PLC at {} is in RUN, but no scan has ended for {} s",
            plc.url(),
            within.as_secs()
        )),
        Err(Err(e)) => Err(e),
    }
}

/// Waits until the fieldbus has started or not, after a reset.
pub fn for_bus(plc: &Plc) -> Result<Status, String> {
    match wait(plc, STARTS_WITHIN, |status| !status.is_in("STARTING")) {
        Ok(_) => some_scans(plc),
        Err(Ok(_)) => Err(format!(
            "the fieldbus has not started within {} s. The PLC goes on trying, see `plcctl status`",
            STARTS_WITHIN.as_secs()
        )),
        Err(Err(e)) => Err(e),
    }
}

/// Waits until the PLC has left RUN and its outputs are off, after a stop.
pub fn for_outputs_off(plc: &Plc) -> Result<Status, String> {
    let is_off = |status: &Status| !status.is_in("RUN") && status.outputs_off;
    match wait(plc, HAPPENS_WITHIN, is_off) {
        Ok(status) => Ok(status),
        Err(Ok(status)) if status.is_in("RUN") => Err("the PLC is still in RUN".to_string()),
        Err(Ok(status)) => Err(format!(
            "the PLC is in {}, but the device has not confirmed that its outputs are off",
            status.state
        )),
        Err(Err(e)) => Err(e),
    }
}
