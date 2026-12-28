//! Variables, retained variables and the online change. The [`Desk`] does the work.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use plc_vm::memory::DATA_START;
use plc_vm::{Artifact, ArtifactError, ChangeReport};
use serde_json::Value as Json;

use crate::desk::{Page, Scan, Values, VariableView};
use crate::events::Severity;
use crate::host::Command;
use crate::lock;
use crate::program::{Outcome, ProgramFrame, Write};

use super::{ChangeView, Result, Service, ServiceError, LARGEST_PAGE};

/// What a `.plcb` file has besides the start values of the variables: at most 1,000,000
/// instructions, their lines, and the names.
const REST_OF_PROGRAM: usize = 24 * 1024 * 1024;
/// Names of variables in one line of the log. The answer to the request has all of them.
const NAMES_IN_LOG: usize = 5;

impl Scan for Service {
    fn now(&self) -> ProgramFrame {
        self.frame().program
    }

    /// Goes on while the process stops: the end of the scan makes a last copy of the values.
    fn wait(&self, done: &dyn Fn(&ProgramFrame) -> bool) -> Result<ProgramFrame> {
        self.wait_until(|frame| done(&frame.program), || self.died.get().is_some())
            .map(|frame| frame.program)
    }

    fn write(&self, write: Write) -> Result<Outcome> {
        self.request(Command::Write(write))
            .map(|(_, outcome)| outcome)
    }

    fn has_ended(&self) -> bool {
        self.scan_is_over.load(Ordering::Acquire)
    }
}

/// The right to send a program. There is one at a time, because a program can take a lot of
/// memory. It is free again when this is dropped.
pub struct Upload(Arc<AtomicBool>);

impl Drop for Upload {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Service {
    /// To be called before the first byte of a program is taken.
    pub fn begin_upload(&self) -> Result<Upload> {
        if self.is_uploading.swap(true, Ordering::AcqRel) {
            let text = "the PLC takes another program at the moment. Try again later";
            return Err(ServiceError::Busy(text.to_string()));
        }
        Ok(Upload(Arc::clone(&self.is_uploading)))
    }

    /// The longest `.plcb` file that can fit in this PLC.
    pub fn program_limit(&self) -> usize {
        self.memory_limit as usize + REST_OF_PROGRAM
    }

    /// The program that runs.
    pub fn artifact(&self) -> Artifact {
        self.desk.artifact(self)
    }

    /// All values of one moment.
    pub fn values(&self) -> Result<Values> {
        self.desk.values(self)
    }

    /// The variables at or inside `prefix`, in the order of the declaration.
    pub fn variables(&self, prefix: &str, offset: usize, limit: usize) -> Result<Page> {
        if limit > LARGEST_PAGE {
            let text = format!("limit is {limit}, and at most {LARGEST_PAGE}");
            return Err(ServiceError::Invalid(text));
        }
        self.desk.variables(self, prefix, offset, limit)
    }

    pub fn variable(&self, path: &str) -> Result<VariableView> {
        self.desk.variable(self, path)
    }

    pub fn write_variable(&self, path: &str, value: &Json) -> Result<()> {
        self.check_scan()?;
        self.desk.write(self, path, value)
    }

    /// Online change to the program in `plcb`, the content of a `.plcb` file.
    pub fn change_program(&self, _: &Upload, plcb: &[u8]) -> Result<ChangeView> {
        let new = self.decode(plcb)?;
        self.check_scan()?;
        let report = self.desk.change(self, &new)?;
        let text = format!(
            "Online change to program 0x{:08X}: {}. A restart loads the one in the project folder",
            new.program.id,
            summary(&report)
        );
        self.log(Severity::Info, "Program", text);
        Ok(ChangeView::new(&new, report))
    }

    /// What [`Service::change_program`] would do with the variables. Nothing changes.
    pub fn plan_change(&self, _: &Upload, plcb: &[u8]) -> Result<ChangeView> {
        let new = self.decode(plcb)?;
        let report = self.desk.plan(self, &new)?;
        Ok(ChangeView::new(&new, report))
    }

    /// A program that can run here.
    fn decode(&self, plcb: &[u8]) -> Result<Artifact> {
        let new = Artifact::decode(plcb)
            .map_err(|e: ArtifactError| ServiceError::BadProgram(e.to_string()))?;
        let needed = new.program.memory_len.saturating_sub(DATA_START);
        if needed > self.memory_limit {
            return Err(ServiceError::Conflict(format!(
                "the program needs {} KiB of memory, and this PLC has started with a limit of \
                 {} KiB. It takes a new memory_kib of machine.toml only at a start",
                needed.div_ceil(1024),
                self.memory_limit / 1024
            )));
        }
        Ok(new)
    }

    /// Runs every few seconds. Asking for the program also frees the old one of an online change
    /// that took too long for its client.
    pub fn save_retained(&self) {
        if self.artifact().symbols.retained().is_empty() {
            return;
        }
        let values = self.values();
        let mut file = lock(&self.retain);
        let result = match values {
            Ok(values) => file.save(&values),
            // The scan is busy or hangs. The next time is soon, or never.
            Err(ServiceError::NoAnswer(_)) => return,
            Err(e) => file.fail(format!(
                "the retained variables are not saved: {}",
                e.text()
            )),
        };
        drop(file);
        if let Err(e) = result {
            self.log(Severity::Warn, "Retain", e);
        }
    }
}

/// For the log: `12 values kept, 1 new (Main.Speed), 0 lost, 0 with another type`.
pub(super) fn summary(report: &ChangeReport) -> String {
    let named = |count: usize, what: &str, names: &mut dyn Iterator<Item = &String>| {
        let mut shown: Vec<_> = names.take(NAMES_IN_LOG).cloned().collect();
        if count > shown.len() {
            shown.push("...".to_string());
        }
        let shown = shown.join(", ");
        match count {
            0 => format!("0 {what}"),
            _ => format!("{count} {what} ({shown})"),
        }
    };
    let retyped = &mut report.retyped.iter().map(|variable| &variable.path);
    let values = if report.kept == 1 { "value" } else { "values" };
    format!(
        "{} {values} kept, {}, {}, {}",
        report.kept,
        named(report.new.len(), "new", &mut report.new.iter()),
        named(report.lost.len(), "lost", &mut report.lost.iter()),
        named(report.retyped.len(), "with another type", retyped),
    )
}

#[cfg(test)]
impl Service {
    /// Holds the lock that everything needs, also the log.
    pub(crate) fn lock_frames_for_test(&self) -> impl Drop + '_ {
        lock(&self.frames)
    }

    /// Holds the lock that most reads need.
    pub(crate) fn lock_program_for_test(&self) -> impl Drop + '_ {
        self.desk.lock_for_test()
    }
}
