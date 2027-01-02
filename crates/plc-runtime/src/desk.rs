//! The program as everybody outside the scan sees it: its variables, and the online change.
//!
//! The methods block until the scan has answered. Never call them from the scan.
//!
//! Two locks, always taken in this order, and never held while something waits for the scan:
//! `state`, then `texts`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use plc_rt::TripleBufferReader;
use plc_vm::{
    plan, Alarm, Artifact, ChangeReport, Filter, Leaf, Machine, Place, Symbols, TypeDef, Value,
    VmFault,
};
use serde::Serialize;
use serde_json::Value as Json;

use crate::lock;
use crate::service::ServiceError;

use crate::alarms::{self, Acknowledged, AlarmPage, Book, Entry, Follow, List, Which};
use crate::json::{from_json, to_json};
use crate::program::{
    Acknowledge, Change, Loaded, Outcome, ProgramFrame, ProgramLines, ScanProgram, Snapshot, Write,
    MAX_VALUE,
};

pub type Result<T> = std::result::Result<T, ServiceError>;

/// What the desk needs from the scan. The service has it.
pub trait Scan {
    /// Of the newest frame.
    fn now(&self) -> ProgramFrame;
    /// Waits until `done` is true. An error when the scan doesn't answer in time, or when no
    /// scan will ever answer.
    fn wait(&self, done: &dyn Fn(&ProgramFrame) -> bool) -> Result<ProgramFrame>;
    /// Waits for an online change to `generation`. May wait longer than [`wait`](Self::wait)
    /// while open task runs are finishing (R-16.7.1).
    fn wait_change(&self, generation: u32) -> Result<ProgramFrame> {
        self.wait(&|frame| frame.generation == generation)
    }
    /// Gives a value to the scan and waits.
    fn write(&self, write: Write) -> Result<Outcome>;
    /// Acknowledges alarms and waits. Gives also how many it were.
    fn acknowledge(&self, what: Acknowledge) -> Result<(Outcome, usize)>;
    /// The scan thread has ended, and has made its last copy of the values.
    fn has_ended(&self) -> bool;
}

/// One variable of an elementary type, STRING or enumeration.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VariableView {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub value: Json,
    pub retain: bool,
}

impl VariableView {
    /// About as many bytes as it has in JSON. Characters that need more there are rare.
    fn size(&self) -> usize {
        let value = self.value.as_str().map_or(8, str::len);
        self.name.len() + self.ty.len() + value + 48
    }
}

/// A part of the list of variables.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Page {
    /// How many there are, also outside this part.
    pub total: usize,
    pub variables: Vec<VariableView>,
}

/// The values of one moment. What belongs together is from one scan.
pub struct Values {
    /// Another number means another program, perhaps with other variables.
    pub generation: u32,
    pub artifact: Artifact,
    pub cycle: u64,
    /// See [`Snapshot::runs`].
    pub runs: bool,
    /// The program time.
    pub now_ns: i64,
    /// The memory of the program from address 0.
    pub data: Vec<u8>,
}

/// A program that the scan has or gets.
struct Version {
    generation: u32,
    artifact: Artifact,
    alarms: List,
    copies: TripleBufferReader<Snapshot>,
}

/// What a reader gets to see: a copy of the variables, and the program that it belongs to.
pub struct Seen<'a> {
    pub generation: u32,
    pub artifact: &'a Artifact,
    pub alarms: &'a [Arc<Alarm>],
    pub copy: &'a Snapshot,
}

struct State {
    lines: ProgramLines,
    active: Version,
    /// On its way to the scan, with what it does to the variables.
    sent: Option<(Version, ChangeReport)>,
    /// What the scan has taken and nobody has told about yet: the numbers of the programs, and
    /// what became of the variables.
    changes: Vec<(u32, ChangeReport)>,
    /// The newest exchange, by generation. The one who sent it asks for it here, because somebody
    /// else may have taken it out of `changes` already.
    last_change: Option<(u32, ChangeReport)>,
    last_generation: u32,
}

/// The program that a fault belongs to is needed for its text, and it may be exchanged since.
struct Texts {
    /// The newest programs with their generation, at most two.
    programs: Vec<(u32, Artifact)>,
    /// The text of the last fault that somebody asked for.
    known: Option<((u32, VmFault), String)>,
}

pub struct Desk {
    state: Mutex<State>,
    texts: Mutex<Texts>,
    /// Held during an online change, so that there is one at a time.
    changing: Mutex<()>,
    wanted: Arc<AtomicBool>,
    /// The changes of the alarms.
    book: Book,
}

const FIRST_GENERATION: u32 = 1;

impl Desk {
    /// `machine` runs the program of `artifact`, and may have retained values already. The
    /// second part goes to the scan.
    pub fn new(artifact: Artifact, machine: Machine) -> (Self, ScanProgram) {
        let alarms = list_alarms(&artifact);
        let (loaded, copies) =
            Loaded::with_symbols(machine, &alarms, &artifact.symbols, FIRST_GENERATION);
        let (scan, lines, reports) = ScanProgram::new(loaded);
        let desk = Self {
            book: Book::new(reports, FIRST_GENERATION, Arc::clone(&alarms)),
            wanted: Arc::clone(&lines.wanted),
            texts: Mutex::new(Texts {
                programs: vec![(FIRST_GENERATION, artifact.clone())],
                known: None,
            }),
            state: Mutex::new(State {
                lines,
                active: Version {
                    generation: FIRST_GENERATION,
                    artifact,
                    alarms,
                    copies,
                },
                sent: None,
                changes: Vec::new(),
                last_change: None,
                last_generation: FIRST_GENERATION,
            }),
            changing: Mutex::new(()),
        };
        (desk, scan)
    }

    /// Takes back what the scan has finished with, and frees it here. The service calls this now
    /// and then: a change that nobody waits for any more would otherwise block the next one.
    pub fn collect(&self) {
        let mut done = Vec::new();
        let mut refused = Vec::new();
        let mut state = lock(&self.state);
        while let Some(returned) = state.lines.returned.try_pop() {
            // There is one change at a time, so this is the one that was sent.
            let Some((version, mut report)) = state.sent.take() else {
                continue;
            };
            let old = if returned.accepted {
                // Only the scan knows what the references pointed to.
                report.cleared = returned.change.plan.links.cleared_paths();
                state.last_change = Some((version.generation, report.clone()));
                state.changes.push((version.artifact.program.id, report));
                std::mem::replace(&mut state.active, version)
            } else {
                refused.push(version.generation);
                version
            };
            done.push((returned, old));
        }
        drop(state);
        for generation in refused {
            self.book.remove_program(generation);
        }
        // Freeing a large program takes time, so it happens without the lock.
        drop(done);
    }

    /// Takes the changes of the alarms out of the scan. The service calls this now and then.
    pub fn update_alarms(&self) {
        self.collect();
        // A scan reports everything about an old program before it gives it back.
        let active = lock(&self.state).active.generation;
        self.book.update(active);
    }

    /// The exchanges since the last call.
    pub fn take_changes(&self) -> Vec<(u32, ChangeReport)> {
        std::mem::take(&mut lock(&self.state).changes)
    }

    /// The program that the scan runs now.
    pub fn artifact(&self, scan: &dyn Scan) -> Artifact {
        self.active(scan, |version| version.artifact.clone())
    }

    fn active<R>(&self, scan: &dyn Scan, read: impl FnOnce(&mut Version) -> R) -> R {
        let start = Instant::now();
        loop {
            // Asked before the frame, so that the last one is seen. A scan that breaks off in the
            // turn of an exchange never sends the frame that is missing here.
            let is_last = scan.has_ended() || start.elapsed() > FRAME_LIMIT;
            let generation = scan.now().generation;
            self.collect();
            let mut state = lock(&self.state);
            let State { active, sent, .. } = &mut *state;
            if active.generation == generation || is_last {
                return read(active);
            }
            if let Some((sent, _)) = sent.as_mut().filter(|(v, _)| v.generation == generation) {
                return read(sent);
            }
            // The program was exchanged since the frame, so there will be a newer one.
            drop(state);
            std::thread::sleep(NEXT_FRAME);
        }
    }

    /// The scan makes one as soon as it has the time.
    pub fn ask_for_a_copy(&self) {
        self.wanted.store(true, Ordering::Release);
    }

    /// Reads from a copy that is newer than the newest frame, so everything that was written
    /// before this call is in it. When nothing changes any more it is the last copy.
    fn read<R>(&self, scan: &dyn Scan, read: impl FnOnce(&Seen) -> R) -> Result<R> {
        if !scan.has_ended() {
            let seen = scan.now().turn;
            self.ask_for_a_copy();
            let waited = scan.wait(&|frame| frame.data_turn > seen);
            if !scan.has_ended() {
                waited?;
            }
        }
        self.active(scan, |version| {
            let copy = version.copies.read();
            // The scan broke off in the turn of the exchange. The start values that are here must
            // never be taken for real ones, or they would be saved.
            if copy.turn == 0 && version.generation != FIRST_GENERATION {
                let text = "the scan ended during the online change, so the values are gone";
                return Err(ServiceError::Conflict(text.to_string()));
            }
            Ok(read(&Seen {
                generation: version.generation,
                artifact: &version.artifact,
                alarms: &version.alarms,
                copy,
            }))
        })
    }

    /// Reads from the copy itself. `look` must not call the desk again.
    pub fn look<R>(&self, scan: &dyn Scan, look: impl FnOnce(&Seen) -> R) -> Result<R> {
        self.read(scan, look)
    }

    /// Everything, for the file with the retained variables and for OPC UA. This is a copy of all
    /// variables, so it is not for what clients ask.
    pub fn values(&self, scan: &dyn Scan) -> Result<Values> {
        self.read(scan, |seen| Values {
            generation: seen.generation,
            artifact: seen.artifact.clone(),
            cycle: seen.copy.cycle,
            runs: seen.copy.runs,
            now_ns: seen.copy.now_ns,
            data: seen.copy.data.to_vec(),
        })
    }

    /// The variables at or inside `prefix`, all of them when it is empty. Fewer than `limit` when
    /// they would make a page of more than [`PAGE_BYTES`].
    pub fn variables(
        &self,
        scan: &dyn Scan,
        prefix: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        self.read(scan, |Seen { artifact, copy, .. }| {
            let symbols = &artifact.symbols;
            if !prefix.is_empty() && symbols.find(prefix).is_none() {
                return Err(unknown(symbols, prefix));
            }
            let leaves = symbols.leaves_from(prefix, offset).take(limit);
            let mut room = PAGE_BYTES;
            let mut variables = Vec::new();
            for (name, leaf) in leaves {
                let variable = view(symbols, name, &leaf, &copy.data);
                let size = variable.size();
                if size > room && !variables.is_empty() {
                    break;
                }
                room = room.saturating_sub(size);
                variables.push(variable);
            }
            Ok(Page {
                total: symbols.count(prefix),
                variables,
            })
        })?
    }

    /// One variable. A structure, array or instance has no value of its own.
    pub fn variable(&self, scan: &dyn Scan, path: &str) -> Result<VariableView> {
        self.read(scan, |Seen { artifact, copy, .. }| {
            let symbols = &artifact.symbols;
            find(symbols, path)?;
            // This gives the name as it is declared.
            let (name, leaf) = symbols
                .leaves(path)
                .next()
                .ok_or_else(|| unknown(symbols, path))?;
            Ok(view(symbols, name, &leaf, &copy.data))
        })?
    }

    pub fn write(&self, scan: &dyn Scan, path: &str, value: &Json) -> Result<()> {
        // When the program is exchanged in between, the place is looked up again.
        for _ in 0..MAX_ATTEMPTS {
            let write = self.active(scan, |version| {
                let symbols = &version.artifact.symbols;
                let (leaf, ty) = find(symbols, path)?;
                if ty.is_link() {
                    return Err(ServiceError::Conflict(format!(
                        "{path} is {} and takes {}",
                        symbols.type_name(leaf.ty),
                        ty.wanted()
                    )));
                }
                let refused = || {
                    let (name, wanted) = (symbols.type_name(leaf.ty), ty.wanted());
                    let text = format!("{path} is {name} and takes {wanted}, not {value}");
                    ServiceError::Invalid(text)
                };
                let plain = from_json(value).ok_or_else(refused)?;
                let value = Value::from_plain(ty, &plain).ok_or_else(refused)?;
                let bytes = value.to_bytes(ty).ok_or_else(refused)?;
                let at = match leaf.place {
                    Place::Byte(at) if at >= plc_vm::memory::DATA_START => at,
                    _ => {
                        return Err(ServiceError::Conflict(format!(
                            "{path} has an address. Use a force or a simulated input"
                        )));
                    }
                };
                let mut write = Write {
                    generation: version.generation,
                    at,
                    len: bytes.len() as u8,
                    bytes: [0; MAX_VALUE],
                };
                write.bytes[..bytes.len()].copy_from_slice(&bytes);
                Ok(write)
            })?;
            match scan.write(write)? {
                Outcome::Accepted => return Ok(()),
                Outcome::Outdated => {}
                Outcome::Refused => {
                    let text = format!("{path} can't be written");
                    return Err(ServiceError::Conflict(text));
                }
            }
        }
        Err(exchanged())
    }

    /// What [`Desk::change`] would do with the variables. Nothing changes.
    pub fn plan(&self, scan: &dyn Scan, new: &Artifact) -> Result<ChangeReport> {
        let old = self.artifact(scan);
        plan(&old.symbols, &new.symbols, Filter::All)
            .map(|(_, report)| report)
            .map_err(|e| ServiceError::Conflict(e.to_string()))
    }

    /// Online change to another program. Gives what became of the variables.
    pub fn change(&self, scan: &dyn Scan, artifact: &Artifact) -> Result<ChangeReport> {
        let _one_at_a_time = lock(&self.changing);
        self.collect();
        let (from, old, old_alarms, generation) = {
            let mut state = lock(&self.state);
            if state.sent.is_some() {
                let text = "the scan has not taken the last change yet. Try again later";
                return Err(ServiceError::Conflict(text.to_string()));
            }
            state.last_generation = state.last_generation.wrapping_add(1);
            let active = &state.active;
            (
                active.generation,
                Arc::clone(&active.artifact.symbols),
                Arc::clone(&active.alarms),
                state.last_generation,
            )
        };
        // All of this can take long, and others go on.
        let (plan, report) = plan(&old, &artifact.symbols, Filter::All)
            .map_err(|e| ServiceError::Conflict(e.to_string()))?;
        let alarms = list_alarms(artifact);
        let machine = Machine::new(artifact.program.clone());
        let (program, copies) =
            Loaded::with_symbols(machine, &alarms, &artifact.symbols, generation);
        let change = Box::new(Change {
            program,
            alarms: Follow::new(&old_alarms, &alarms, &plan),
            plan,
            from,
        });
        self.book.add_program(generation, Arc::clone(&alarms));

        let mut state = lock(&self.state);
        let version = Version {
            generation,
            artifact: artifact.clone(),
            alarms,
            copies,
        };
        state.sent = Some((version, report.clone()));
        let full = state.lines.changes.try_push(change).is_err();
        if full {
            // Can't happen with one at a time. Better a refusal than a change that waits forever.
            state.sent = None;
            self.book.remove_program(generation);
            let text = "too many changes are on their way".to_string();
            return Err(ServiceError::Conflict(text));
        }
        let mut texts = lock(&self.texts);
        texts.programs.retain(|(known, _)| *known == from);
        texts.programs.push((generation, artifact.clone()));
        drop(texts);
        drop(state);

        // After an error the change may still happen. `sent` waits for that.
        scan.wait_change(generation)?;
        self.collect();
        let done = lock(&self.state).last_change.take();
        let done = done.filter(|(changed, _)| *changed == generation);
        Ok(done.map_or(report, |(_, report)| report))
    }

    /// The program belonging to `generation`, so callers pairing a [`ProgramFrame`] with its
    /// [`Artifact`] never mix two generations across an online change.
    pub fn artifact_for(&self, generation: u32) -> Option<Artifact> {
        let texts = lock(&self.texts);
        if let Some((_, artifact)) = texts.programs.iter().find(|(g, _)| *g == generation) {
            return Some(artifact.clone());
        }
        drop(texts);
        let state = lock(&self.state);
        if state.active.generation == generation {
            return Some(state.active.artifact.clone());
        }
        if let Some((sent, _)) = &state.sent {
            if sent.generation == generation {
                return Some(sent.artifact.clone());
            }
        }
        None
    }

    /// Task names and `every` (in scans) for `generation`, without calling back into [`Scan`].
    pub fn task_info(&self, generation: u32) -> Vec<(String, u32)> {
        self.artifact_for(generation)
            .map(|artifact| {
                artifact
                    .program
                    .tasks
                    .iter()
                    .map(|t| (t.name.clone(), t.every))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The number of an alarm in the program that runs.
    fn alarm(&self, scan: &dyn Scan, path: &str) -> Result<(u32, u16)> {
        self.active(scan, |version| {
            let mut numbers = (0u16..).zip(version.alarms.iter());
            match numbers.find(|(_, alarm)| alarm.path.eq_ignore_ascii_case(path)) {
                Some((number, _)) => Ok((version.generation, number)),
                None => {
                    let hint = match alarms::nearest(&version.alarms, path) {
                        Some(near) => format!(", but there is {near}"),
                        None => String::new(),
                    };
                    let text = format!("there is no alarm {path:?}{hint}");
                    Err(ServiceError::NotFound(text))
                }
            }
        })
    }

    /// Acknowledges the alarm with this path, or all that are waiting. Gives how many it were,
    /// and which.
    pub fn acknowledge(
        &self,
        scan: &dyn Scan,
        path: Option<&str>,
    ) -> Result<(usize, Vec<Acknowledged>)> {
        for _ in 0..MAX_ATTEMPTS {
            let alarm = path.map(|path| self.alarm(scan, path)).transpose()?;
            let token = self.book.ask();
            let answer = scan.acknowledge(Acknowledge { alarm, token });
            let views = self.book.acknowledged_by(token);
            match answer? {
                (Outcome::Accepted, count) => return Ok((count, views)),
                // The number was one of the program before.
                (Outcome::Outdated | Outcome::Refused, _) => {}
            }
        }
        Err(exchanged())
    }

    /// A part of the list of alarms, from the same copy as the variables.
    pub fn alarms(
        &self,
        scan: &dyn Scan,
        which: Which,
        offset: usize,
        limit: usize,
    ) -> Result<AlarmPage> {
        self.read(scan, |Seen { alarms, copy, .. }| {
            let part = (offset, limit);
            alarms::page(alarms, &copy.data, &copy.alarms, which, part, PAGE_BYTES)
        })
    }

    /// The newest first.
    pub fn alarm_history(&self, limit: usize) -> Vec<Entry> {
        self.update_alarms();
        self.book.history(limit)
    }

    /// The text of R-11.1.2. It stays the same when the program is exchanged afterwards.
    pub fn fault_text(&self, fault: &VmFault, generation: u32) -> String {
        let mut texts = lock(&self.texts);
        let key = (generation, *fault);
        if let Some((_, text)) = texts.known.as_ref().filter(|(known, _)| *known == key) {
            return text.clone();
        }
        let program = texts
            .programs
            .iter()
            .find(|(known, _)| *known == generation);
        let Some((_, artifact)) = program else {
            // The PLC has had two other programs since, and nobody asked in all that time.
            return format!("{}: {}", fault.error.code(), fault.error);
        };
        let text = fault.message(&artifact.program, &artifact.symbols, &artifact.lines);
        texts.known = Some((key, text.clone()));
        text
    }
}

/// Of the names, types and values in one [`Page`]. 10,000 variables with names of 100 characters
/// fit in it.
pub const PAGE_BYTES: usize = 2 * 1024 * 1024;
/// Between two looks for a frame of the program that was just exchanged.
const NEXT_FRAME: Duration = Duration::from_micros(200);
/// It comes at the end of the same scan.
const FRAME_LIMIT: Duration = Duration::from_secs(1);
/// How often a write looks up its place again.
const MAX_ATTEMPTS: usize = 3;

/// In the order of the variables.
fn list_alarms(artifact: &Artifact) -> List {
    let alarms = artifact.alarms.list(&artifact.symbols);
    alarms.into_iter().map(Arc::new).collect()
}

fn exchanged() -> ServiceError {
    let text = "the program was exchanged at the same time. Try again";
    ServiceError::Conflict(text.to_string())
}

fn unknown(symbols: &Symbols, path: &str) -> ServiceError {
    let meant = symbols.meant(path);
    let hint = meant.map_or_else(String::new, |meant| format!(", but there is {meant}"));
    ServiceError::NotFound(format!("there is no variable {path:?}{hint}"))
}

/// A variable with a value of its own.
fn find<'a>(symbols: &'a Symbols, path: &str) -> Result<(Leaf, &'a TypeDef)> {
    let leaf = symbols.find(path).ok_or_else(|| unknown(symbols, path))?;
    let ty = symbols.get(leaf.ty).ok_or_else(|| unknown(symbols, path))?;
    if matches!(ty, TypeDef::Structure { .. } | TypeDef::Array { .. }) {
        let name = symbols.type_name(leaf.ty);
        let text = format!("{path} is {name}. Only its parts have a value");
        return Err(ServiceError::Invalid(text));
    }
    Ok((leaf, ty))
}

fn view(symbols: &Symbols, name: String, leaf: &Leaf, data: &[u8]) -> VariableView {
    let value = symbols.read(leaf, data).zip(symbols.get(leaf.ty));
    VariableView {
        name,
        ty: symbols.type_name(leaf.ty),
        value: value.map_or(Json::Null, |(value, ty)| to_json(value.to_plain(ty))),
        retain: leaf.flags.retain,
    }
}

#[cfg(test)]
impl Desk {
    /// Holds the lock that most reads need.
    pub(crate) fn lock_for_test(&self) -> impl Drop + '_ {
        lock(&self.state)
    }
}
