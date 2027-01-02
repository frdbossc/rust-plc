//! Variables, retained variables and the online change. The [`Desk`] does the work.

use std::panic::resume_unwind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use plc_project::Tag;
use plc_vm::memory::DATA_START;
use plc_vm::{Artifact, ArtifactError, Symbols, TypeDef};
use serde_json::Value as Json;

use crate::desk::{Page, Scan, Values, VariableView};
use crate::events::Severity;
use crate::host::{Command, Frame};
use crate::lock;
use crate::program::{Acknowledge, Outcome, ProgramFrame, Write};
use crate::retain::{summary, Occasion, Told};

use super::{no_answer, ChangeView, Result, Service, ServiceError, LARGEST_PAGE};

/// How long `PUT /api/program` waits while an online change is held by open task runs (R-16.7.1).
const CHANGE_WAIT_LIMIT: Duration = Duration::from_secs(8);

/// What a `.plcb` file has besides the start values of the variables: at most 1,000,000
/// instructions, their lines, and the names, in 24 MiB; and 5,000 texts of alarms, which have 254
/// characters of two bytes.
const REST_OF_PROGRAM: usize = 27 * 1024 * 1024;

impl Scan for Service {
    fn now(&self) -> ProgramFrame {
        self.frame().program
    }

    /// Goes on while the process stops: the end of the scan makes a last copy of the values.
    fn wait(&self, done: &dyn Fn(&ProgramFrame) -> bool) -> Result<ProgramFrame> {
        self.wait_until(|frame| done(&frame.program), || self.died.get().is_some())
            .map(|frame| frame.program)
    }

    fn wait_change(&self, generation: u32) -> Result<ProgramFrame> {
        let start = Instant::now();
        let patience = self.patience();
        let pause = (self.period / 4).clamp(Duration::from_micros(100), Duration::from_millis(5));
        let mut last_turn = (self.frame().program.turn, start);
        loop {
            let ended = self.died.get().is_some()
                || self.is_stopping()
                || self.scan_is_over.load(Ordering::Acquire);
            let frame = self.frame();
            if frame.program.generation == generation {
                return Ok(frame.program);
            }
            if frame.program.turn != last_turn.0 {
                last_turn = (frame.program.turn, Instant::now());
            }
            if ended {
                self.check_scan()?;
                return Err(no_answer());
            }
            if frame.program.change_waiting {
                if last_turn.1.elapsed() >= patience {
                    return Err(no_answer());
                }
                if start.elapsed() >= CHANGE_WAIT_LIMIT {
                    return Err(self.waiting_change_timeout(&frame));
                }
            } else if start.elapsed() >= patience {
                return Err(no_answer());
            }
            thread::sleep(pause);
        }
    }

    fn write(&self, write: Write) -> Result<Outcome> {
        self.request(Command::Write(write))
            .map(|(_, answer)| answer.outcome)
    }

    fn acknowledge(&self, what: Acknowledge) -> Result<(Outcome, usize)> {
        let command = Command::Acknowledge(what);
        self.request(command)
            .map(|(_, answer)| (answer.outcome, answer.alarms.into()))
    }

    fn has_ended(&self) -> bool {
        self.scan_is_over.load(Ordering::Acquire)
    }
}

/// Runs `work` on a thread that has nothing else to do. The memory allocator keeps freed memory for
/// the thread that had it, and a program would leave tens of megabytes behind in each thread of
/// the web server.
fn on_one_thread<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    let thread = thread::Builder::new().name("plc-program".to_string());
    thread::scope(|scope| match thread.spawn_scoped(scope, work) {
        Ok(thread) => thread.join().unwrap_or_else(|bug| resume_unwind(bug)),
        Err(e) => panic!("cannot start a thread: {e}"), // as `thread::spawn` does
    })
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
        on_one_thread(|| self.change_to(plcb))
    }

    fn change_to(&self, plcb: &[u8]) -> Result<ChangeView> {
        let new = self.decode(plcb)?;
        self.check_scan()?;
        // The new program may not have all of them.
        self.save_retained(Occasion::Last);
        let report = self.desk.change(self, &new)?;
        self.log_changes();
        self.save_retained(Occasion::Often);
        Ok(ChangeView::new(&new, report))
    }

    /// Puts each exchange of programs into the events, when it has happened. That can be long
    /// after the request, which got no answer then.
    pub(super) fn log_changes(&self) {
        for (program, report) in self.desk.take_changes() {
            let text = format!(
                "Online change to program 0x{program:08X}: {}. A restart loads the one in the \
                 project folder",
                summary(&report)
            );
            self.log(Severity::Info, "Program", text);
            self.check_tags();
        }
    }

    /// A tag without an address needs a variable with its name. Without one it has no value, and
    /// with another type it is not what `tags.toml` says.
    pub fn check_tags(&self) {
        let symbols = self.artifact().symbols;
        let wrong = |tag: &Tag| {
            let is_right = symbols.find(&tag.name).is_some_and(|leaf| {
                symbols.get(leaf.ty).is_some_and(|ty| match ty {
                    TypeDef::Elementary(ty) => tag.data_type == ty.name(),
                    TypeDef::Text { .. } | TypeDef::Enumeration { .. } => tag.data_type == "STRING",
                    TypeDef::Structure { .. }
                    | TypeDef::Array { .. }
                    | TypeDef::Reference { .. }
                    | TypeDef::Interface { .. } => false,
                })
            });
            (tag.address.is_empty() && !is_right)
                .then(|| format!("{} ({})", tag.name, tag.data_type))
        };
        let wrong: Vec<_> = self.tags.iter().filter_map(wrong).collect();
        if !wrong.is_empty() {
            let text = format!(
                "The program has no variable with the name and type of these tags: {}",
                wrong.join(", ")
            );
            self.log(Severity::Warn, "Tags", text);
        }
    }

    /// What [`Service::change_program`] would do with the variables. Nothing changes.
    pub fn plan_change(&self, _: &Upload, plcb: &[u8]) -> Result<ChangeView> {
        on_one_thread(|| {
            let new = self.decode(plcb)?;
            let report = self.desk.plan(self, &new)?;
            Ok(ChangeView::new(&new, report))
        })
    }

    /// A program that can run here.
    fn decode(&self, plcb: &[u8]) -> Result<Artifact> {
        let new = Artifact::decode(plcb)
            .map_err(|e: ArtifactError| ServiceError::BadProgram(e.to_string()))?;
        let period_us = self.period.as_micros() as u64;
        if u64::from(new.program.scan_us) != period_us {
            return Err(ServiceError::Conflict(format!(
                "the program was built for a scan time of {} us, and this PLC runs at {} us",
                new.program.scan_us, period_us
            )));
        }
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

    fn waiting_change_timeout(&self, frame: &Frame) -> ServiceError {
        let tasks = self.desk.task_info(frame.program.generation);
        let count = usize::from(frame.program.task_count).min(tasks.len());
        let names: Vec<&str> = tasks[..count]
            .iter()
            .enumerate()
            .filter(|(i, _)| (frame.program.change_waits_mask & (1u16 << i)) != 0)
            .map(|(_, (name, _))| name.as_str())
            .collect();
        let text = if names.is_empty() {
            "the online change is waiting for open runs; a STOP takes it at once. \
             The change may still happen later"
                .to_string()
        } else {
            format!(
                "the online change waits for {}; a STOP takes it at once. \
                 The change may still happen later",
                names.join(", ")
            )
        };
        ServiceError::NoAnswer(text)
    }

    /// `None` when nothing is retained. The scan doesn't need to make a copy then.
    fn values_to_save(&self, symbols: &Symbols) -> Result<Option<Values>> {
        match symbols.retained().is_empty() {
            true => Ok(None),
            false => self.values().map(Some),
        }
    }

    /// Saves the retained variables. False when that is not possible.
    pub fn save_retained(&self, occasion: Occasion) -> bool {
        // Before the values are read. Otherwise somebody with older ones could be the last.
        let mut file = lock(&self.retain);
        let symbols = self.artifact().symbols;
        let told = match self.values_to_save(&symbols) {
            Ok(None) => file.look_at_program(&symbols),
            Ok(Some(values)) => file.save(&values, occasion, Instant::now()),
            // The scan is busy or hangs. The next time is soon, or never.
            Err(ServiceError::NoAnswer(_)) if occasion == Occasion::Often => return true,
            Err(e) => {
                let mut told = Told::default();
                file.fail(e.text(), occasion, &mut told);
                told
            }
        };
        drop(file);
        for (severity, text) in told.events {
            self.log(severity, "Retain", text);
        }
        !told.is_failed
    }
}

#[cfg(test)]
impl Service {
    /// Holds the lock that everything needs, also the log.
    pub(crate) fn lock_frames_for_test(&self) -> impl Drop + '_ {
        lock(&self.frames)
    }

    /// Holds the lock of a save that takes long.
    pub(crate) fn lock_retain_for_test(&self) -> impl Drop + '_ {
        lock(&self.retain)
    }

    /// Holds the lock that most reads need.
    pub(crate) fn lock_program_for_test(&self) -> impl Drop + '_ {
        self.desk.lock_for_test()
    }
}
