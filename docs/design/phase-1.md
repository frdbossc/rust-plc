# The contract between the crates

This began with phase 1 of [PLAN.md](../../PLAN.md) and is kept up to date. The language is in [docs/language.md](../language.md), and the design of its compiler and VM in [language.md](language.md). If the code and this file disagree, fix one of them in the same change.

## Flow

```text
project folder --plcctl build--> build/program.plcb --plc-runtime--> scan loop
                (plc-lang)        (checked program)    (plc-vm)
```

The compiler never runs inside `plc-runtime`. The runtime loads only a `.plcb` file and checks it completely before use.

## Crates and what they may depend on

| Crate | Depends on | `std` |
|---|---|---|
| `plc-core` | nothing | no |
| `plc-vm` | `plc-core` | no, but `alloc` |
| `plc-lang` | `plc-vm` | yes |
| `plc-project` | nothing of ours | yes |
| `plc-http` | nothing of ours, but it holds the web page of `plc-runtime` | yes |
| `plc-rt`, `plc-fieldbus`, `plc-sim` | `plc-core` (fieldbus and sim also `plc-rt`) | yes |
| `plc-testing` | `plc-vm`, `plc-project`, `plc-core` (`plc-lang` for its tests) | yes |
| `plc-runtime` | all except `plc-lang` and `plc-testing` | yes |
| `plc-cli` | `plc-fieldbus`, `plc-http`, `plc-lang`, `plc-project`, `plc-testing`, `plc-vm` | yes |

`plc-runtime` uses `plc-lang` only as a dev-dependency, for its tests, and `plc-cli` uses `plc-runtime` in the same way, on Linux only.

`plcctl` and the crates it uses also run on Windows, where CI tests them. `plc-runtime` is for Linux.

## plc-vm

Runs a compiled program. Its design is in [language.md](language.md), sections 5 to 10. What the others use:

```rust
pub struct Artifact { pub program: Arc<Program>, pub symbols: Arc<Symbols>, pub lines: Arc<Lines>, pub source_hash: [u8; 32] }
impl Artifact {
    pub fn encode(&self) -> Vec<u8>;                                  // the .plcb file, version 2
    /// Checks everything that the VM and the readers rely on. Never panics, whatever the input.
    pub fn decode(bytes: &[u8]) -> Result<Artifact, ArtifactError>;
}
/// SHA-256 over the paths and the bytes of all source files, to compare with `Artifact::source_hash`.
pub fn source_hash(files: &[(String, Vec<u8>)]) -> [u8; 32];

impl Machine {
    pub fn new(program: Arc<Program>) -> Machine;                     // with start values
    pub fn scan(&mut self, dt_ns: u64, io: &mut IoBytes) -> Result<(), VmFault>;
    pub fn take_over(&mut self, old: &Machine, plan: &CopyPlan);      // an online change
    pub fn data(&self) -> &[u8];
    pub fn write(&mut self, at: u32, bytes: &[u8]) -> bool;
}
impl VmFault { pub fn message(&self, program: &Program, symbols: &Symbols, lines: &Lines) -> String; }
```

`Program::id` is the checksum of the `.plcb` file and tells which program is active. It is 0 until the program has been in a file. A program that passes `decode` can only stop with F0001 to F0004 (chapter 11 of the language).

## plc-lang

```rust
pub struct SourceFile { pub path: String, pub text: Vec<u8> }         // the path from the project folder, with /
pub struct Limits { pub memory: u32, pub steps_per_scan: u32 }        // memory in bytes
pub struct Output { pub artifact: Option<Artifact>, pub diagnostics: Vec<Diagnostic> }
pub fn compile(files: &[SourceFile], limits: &Limits) -> Output;
pub fn format(path: &str, text: &str) -> Result<String, Vec<Diagnostic>>;
```

There is an artifact exactly when no diagnostic is an error. All errors come together. Codes are stable; chapter 13 of the language lists them.

## plc-project

Reads a project folder. The only code that parses project files.

```rust
pub struct Project { pub root: PathBuf, pub config: MachineConfig, pub tags: Vec<Tag> }
impl Project {
    pub fn load(dir: &Path) -> Result<Project, ProjectError>;  // machine.toml must exist
    pub fn sources(&self) -> Result<Vec<SourceFile>, SourceError>;  // all .st files under src/, in path order
    pub fn artifact_path(&self) -> PathBuf;                    // build/program.plcb
}
```

Built on `serde` and `toml`. Unknown keys are errors that name the file and line. `machine.toml` and `tags.toml` accept a top-level `format_version` (`plc_project::FORMAT_VERSION = 1`, defaulting to `1` when omitted) and reject unsupported versions with file and line. Which files under `src/` count, and how large they may be, is in chapter 12 of the language. A `main.st` in the project folder itself is an error that says where it belongs now.

`Address` is one of the points outside the program that a force, a simulated input, a tag or a scenario can name, see [language.md](language.md), section 10.

`tags.toml`: a tag with an `address` shows that point. Its `type` is BOOL for a bit, INT for `%IW` and `%QW`, DINT for `%ID`. A tag without an address shows the variable whose full path is the `name` of the tag, such as `Main.Pump.Speed`; its `type` is one of the language, STRING without a length, and STRING for an enumeration.

`[limits]` in `machine.toml`, all optional. A value outside the range of the language is an error.

| Limit | Default | Range |
|---|---|---|
| `memory_kib` | 1024 | 64 to 16384 |
| `steps_per_scan` | 1000000 | 1000 to 100000000 |
| `steps_per_slice` (R-16.2.4) | 100 for each microsecond of the scan time | 1000 to 100000000 |
| `call_memory_kib` (R-17.6.2) | 64 | 16 to 1024 |

The last two change nothing until the language has tasks and methods.

`[[tasks]]` (chapter 16.1 of the language) has `name`, `every_ms` and `programs`. `MachineConfig::tasks` gives them in the order of the file, with the time as a number of scans and the line of each name. The file alone can't tell which PROGRAMs there are, so `MachineConfig::check_programs(&["Main", "Vision"])` compares the tasks with those that the compiler found. Until step 1.3 of [language.md](language.md), section 20, `Project::load` refuses a project with tasks: a slow one would run in every scan, and nobody would notice.

`[safe_outputs]` in `machine.toml`, optional: maps output addresses (`%QXb.n` to a boolean, `%QW64`..`%QW78` to an `i16`) to the value that they get after a program error. The others go off, and all axes stop. It counts for nothing else, see [Outputs in FAULT](#outputs-in-fault).

JSON Schemas (Draft 2020-12) for editor and agent completion live in `schemas/` (`machine.schema.json`, `tags.schema.json`, `scenario.schema.json`), tested against every example project by `crates/plc-project/tests/schemas.rs`.

### Rack

`Project::load` checks the rack of `machine.toml`, so `check`, `build`, `test`, `deploy` and the runtime give the same answer, with file and line. `plc_project::rack::check` holds the table of known modules and every check; `plc-runtime` only turns the result into the configuration of a fieldbus.

- The rack may be empty. Otherwise the slot numbers count up from 0 without gaps or doubles.
- Slot 0 is the CPU: its `module` contains `CPU`. No other slot does.
- Slot `n` is the `n`th device on the EtherCAT line. One slot is one device. Addresses are given out in slot order.
- `module` must be known: a terminal from the table in `crates/plc-project/src/rack.rs`, a drive (starts with `CiA402`), a Modbus device (contains `Modbus`, with `IP:PORT` as `address_range`; only one) or a coupler. `role` and `description` are only text.
- Couplers are only those without I/O of their own: `EK1100`, `EK1101`, `EK1101-0080`, `EK1110`, `EK1122`, `EK1521`, `EK1541`. Others, such as `EK1814`, `EK1818` and `EK1828`, are refused.
- A suffix such as `-0010` is accepted only on plain digital terminals. Of other types the process data may differ.
- A module with a word that starts with `EK19`, `EL19`, `EL29` or `EL69` is a safety terminal and is refused.
- The modules must fit in the process image: 8 bytes DI, 8 bytes DQ, 8 AI, 8 AQ, 4 encoders, 2 drives.
- With the fieldbus `modbus` in the project there are no EtherCAT modules, and with `ethercat` no Modbus device.

## plc-runtime

- `plc-runtime --project DIR` needs `DIR/build/program.plcb`. If it is missing, or its `source_hash` differs from the files in `src/`, or it was made for another `steps_per_scan` or needs more than the `memory_kib` of `machine.toml`, or by a version of before phase 3, it stops with exit code 2 and says to run `plcctl build DIR`. Without `--project` it stops with exit code 2. There is no fallback.
- States: `STARTING`, `STOP`, `RUN`, `FAULT`. See [States](#states).
  - `STARTING`: the fieldbus starts. The program doesn't execute and all outputs are off.
  - `RUN`: the program executes.
  - `STOP`: the program doesn't execute and all outputs are off.
  - `FAULT`: like `STOP`, and it remembers the first fault. After a program error the outputs of `[safe_outputs]` are on.
  - A program error (`VmFault`) goes to `FAULT` in the same scan. The text has the file, the line and the instance.
- The program runs from the first scan on that has read the inputs. Until then all outputs are off.
- Commands: `start`, `stop` and `reset`, as in the table of the states. Variables keep their values. The scan thread decides and answers, so a command never acts on an old state. A `stop` has its own way to the scan, so it waits behind no other request.
- Forces: inputs before the program, outputs after it. Encoders can be forced too. A force on an output counts only in `RUN`, and in `FAULT` it is refused with 409. Forces are put on a copy of the process image: the program doesn't read back a forced output, and nothing of a force is left after it is removed.
- An online change (`PUT /api/program`) takes over between two scans. A variable with the same path and type keeps its value, also inside a running timer; the answer tells which are new, lost or have another type (chapter 14 of the language). It is allowed in every state and doesn't change it. The text of a fault stays that of the program that failed. The retained values of the old program are saved first. An event tells when the new program has taken over, also when that is after a request that got 503. It isn't stored: a restart loads the program in the project folder. A program that needs more memory than the `memory_kib` that the PLC started with is refused.
- The scan can end by itself: bus error, watchdog or overrun limit. Then the outputs go off, the bus is stopped and the state is `FAULT`. Everything but the outputs still works: reading, variables, forces, online change. `reset` starts the bus again. With `--duration-s` the process stops at once with code 1 when nothing but a person can go on.
- After a bug in the scan thread (fault 7) every change is refused with 409: "plc-runtime must be restarted".
- `--max-bus-errors N`: the `N`th scan or exchange in a row that fails ends the scan.
- The scan time is `scan_period_us` of the project, or `--period-us`. Scans start at fixed times. After an overrun the PLC goes on at the next of these that is still to come, and the program time counts the ones that were lost (R-9.1.2). The engine, EtherCAT and the simulated drives use the same one.
- `--watchdog DEVICE` starts the hardware watchdog of the PC just before the first scan, and turns it off when the bus has stopped, also when the scan ended because it took too long. A bus that needs longer than 60 s to stop hangs, and then the PC gets a reset. A scan that hangs, or a bug in the scan, leaves it armed, so it resets the PC unless `plc-runtime` runs again within 5 s.
- The watchdog time is 20 periods, at least 20 ms, and with `--no-rt` at least 500 ms. A scan that takes longer, or that starts longer after the end of the last one, is fault 5 with the measured time. It is found at the end of that scan.
- `--max-overruns N`: a scan overruns when it ends after the next one should have started. `N` in a row are fault 6. The default is 20: with a scan every millisecond the PLC is then 20 ms behind. 0 means no limit. With `--no-rt` there is no limit by default, because another program can then hold up any number of scans.
- A scan that never returns can't be stopped. A separate thread notices that there was no sign of life for the watchdog time and another second (or twice the watchdog time, when that is longer). It has a higher priority than the scan, runs on CPU core 0 (or 1 when the scan is on 0) when `--cpu` is given, and shares no lock with the scan. It sets fault 8, lets the Modbus thread turn the outputs off, waits up to 5 s for the confirmation, and ends the process with exit code 3. Until then the API answers with `FAULT`. Retained variables are then as they were at the last save.
- Retained variables are saved every 5 s when they changed, before an online change, on `stop` and on exit, in a checksummed file that is replaced atomically: `retain.bin` in the project folder, or `--retain-path`. The program time and the times in timers change in every scan; when only these changed, they are saved once a minute, and on `stop` and on exit. At start, a value is restored by the same rules as in an online change. An event tells how many; it is a `WARN` when a value is lost.
- A value in that file is only overwritten by a newer one of the same variable. The file is first kept under another name, `retain.bin.kept-N`, with the time in seconds since 1970 as `N`, when
  - it can't be used: damaged, not readable, or of another version. Then the start values count.
  - it was written by a project with another name. Its values are used.
  - the program doesn't retain a variable of the file any more, or with another type, at a start or after an online change.

  A `WARN` event has the reason, the variables and the name. To go back, stop the PLC and give the file its old name. There are 5 of these at most, and then the oldest one is deleted, which the event tells too. When the file can't be kept, nothing is saved.
- When saving fails, a `WARN` event tells it the first time, and again on `stop` and on exit. An `INFO` event tells when it works again. The answer to `stop` is still a good one, because the PLC has stopped.
- A web or OPC UA port that can't open, and real-time settings that don't work, are `WARN` events logged at startup (before `Runtime::start` returns). Normally the PLC still runs; with `--require-rt` (which conflicts with `--no-rt`), any failed real-time setting keeps the PLC in `STOP` with outputs off and refuses `start` with 409. The OPC UA port is tried again every 10 s.
- Scans that ended too late, and exchanges with the bus without an answer in time, are a `WARN` event with their number, at most once a minute. The program time counts the real elapsed time between scans while in RUN, so timers stay accurate after an overrun.
- A tag without an address, for which the program has no variable with its name and type, is a `WARN` event, at the start and after each online change.
- Each event is also a line on stderr. When nobody reads stderr, lines are dropped and counted, and nothing waits. Only `--mcp-stdio` uses stdout, for JSON-RPC and nothing else.
- Nothing in the runtime, simulator, trace, API or web page knows what a project does.

| Fault code | Meaning |
|---|---|
| 0 | no fault |
| 1 | program error |
| 2 | the fieldbus did not start |
| 3 | fieldbus error |
| 4 | connection to the fieldbus lost |
| 5 | watchdog: a scan took too long or started too late |
| 6 | too many scans in a row took too long (`--max-overruns`) |
| 7 | internal error: the scan thread stopped |
| 8 | the scan hangs; the process is about to end |

After 1 the scan goes on, and `reset` leads to `STOP`. After 2 to 6 no scan runs, and `reset` starts the bus. 2, 3 and 4 are bus faults. After 7 and 8 only a new process helps.

### States

This is every transition; anything else is refused. The same table is `TRANSITIONS` in `crates/plc-runtime/src/state.rs`.

| From | Event | Only when | To |
|---|---|---|---|
| `STARTING` | `stop` | | `STARTING`, and then `STOP` |
| `STARTING` | the bus has started | | `RUN` or `STOP`, as asked for |
| `STARTING` | the bus did not start | | `FAULT` |
| `STOP` | `start` | | `RUN` |
| `STOP` | the scan ended by itself | | `FAULT` |
| `RUN` | `stop` | | `STOP` |
| `RUN` | program error | | `FAULT` |
| `RUN` | the scan ended by itself | | `FAULT` |
| `FAULT` | `reset` | the scan runs | `STOP` |
| `FAULT` | `reset` | the bus is stopped | `STARTING` |
| `FAULT` | time for the next attempt | an attempt is planned | `STARTING` |
| `FAULT` | `stop` | an attempt is planned | `FAULT`, and later `STOP` |
| `FAULT` | `stop` | otherwise | `FAULT` with the same fault, and all outputs off |
| `FAULT` | the scan ended by itself | the scan runs | `FAULT`, with the first fault |

- The process begins in `STARTING`. `--start run` or `--start stop` says what follows.
- After a `reset` of a bus fault comes `STOP`, except when an attempt with `RUN` was planned already (see below). When the bus doesn't start, the state is `FAULT` again with the new reason.
- Variables, retained values, timers, forces and the last online change stay as they are through all of this.

`after_bus_fault` in the `[plc]` part of `machine.toml` says what happens after a bus fault:

- `"stay"`, the default: the PLC waits for a `reset`.
- `"restart"`: the PLC starts the bus again by itself, after 1 s, then 2, 4, 8, 16 and 30 s. It goes back to `RUN` only when it was in `RUN` before, or when the first start with `--start run` failed. A `stop` in between means `STOP`. A `reset` in between tries at once and changes nothing else. After 30 s without a fault the pauses begin at 1 s again. A watchdog fault, an overrun or a program error never restarts by itself.

The bus only starts again when it can't leave an output on: Modbus when the device has confirmed that its outputs are off, EtherCAT because the start puts every device back to INIT, which has no outputs.

### Outputs in FAULT

| What happened | Fault | Outputs |
|---|---|---|
| program error, as long as the bus runs | 1 | those of `[safe_outputs]` have their value, all others are off |
| the same, and then a `stop` | 1 | all off at once. The fault stays until a `reset` |
| the same, and then the bus is lost or a scan takes too long | 1 | all off |
| the bus did not start, is lost or has an error | 2, 3, 4 | all off |
| a scan too long or too late, too many overruns | 5, 6 | all off |
| the scan thread stopped | 7 | all off |
| the scan hangs | 8 | all off with Modbus. With EtherCAT the watchdog of each terminal turns them off |
| `STOP`, or the process ends normally | | all off |
| SIGKILL, a crash, no power | | nobody turns them off, see the next section |

**`[safe_outputs]` is no safety function.** What must stay on when something fails, such as cooling or a brake, needs hardware that does it without the PLC.

`safe_outputs` in `/api/status` lists the outputs that are on in this way, and the fault text ends with "On by safe_outputs: %QX0.1, %QW64".

### Outputs after the end of a scan

Outputs are off only when the device has said so. `/api/io` shows what the PLC wants; `outputs_off` in `/api/status` tells what the device has confirmed. It is `true` when every output is confirmed off and nothing was turned on since, in every state. It is `false` when an output is on, and also when nobody knows. In `FAULT` the fault text then ends with "The device has not confirmed that its outputs are off", except when they are on by `[safe_outputs]`. An event tells when the confirmation comes after the end of the scan.

- **Modbus:** after the end of the scan, for any reason and also when the bus did not start, the PLC writes zeros to the coils and registers over new connections until the device has confirmed both, or until the process ends. While the scan runs, any error except a proper Modbus exception costs the connection. When the scan stands still for longer than the watchdog allows, the device gets zeros. Before and after the scan the device has 1 s for each answer, during the scan 50 ms.
- **EtherCAT:** the confirmation is that all devices are in SAFE-OP. When they can't be reached there are no more attempts, and the watchdog of each terminal turns its outputs off. The start sets that watchdog in every device with outputs to the watchdog time of the scan (6.5 s at most) and reads it back. A device that doesn't take it is fault 2. A device whose description has no watchdog for its outputs is a `WARN` event: its outputs stay on when the PLC fails.
- **Simulator:** always confirmed.

Nothing can turn outputs off after SIGKILL, a crash of the process or a power failure of the PC. Then only the communication watchdog of the device itself helps. **Turn it on in every device with outputs.**

### Stop

SIGTERM, SIGINT, SIGHUP and SIGQUIT stop the PLC, and so do `--duration-s` and the end of stdin with `--mcp-stdio`. `nohup` doesn't keep it running; use a service. In this order:

1. The scan ends, at most one scan later, and the outputs go off. The API still answers, but refuses every change with 409.
2. Retained variables are saved. When that fails, the exit code is 1.
3. The PLC waits up to 5 s for the device to confirm that its outputs are off.
4. The web, MCP and OPC UA servers close.

The exit code is 0 after a normal end. It is 1 when no scan ran because of a fault, when the device did not confirm, when the retained variables could not be saved, and when the state is `FAULT` at the end of `--duration-s`. It is 2 when the PLC did not start: wrong usage, a wrong project, or a project or bus that is in use. It is 3 when the scan hung. `deploy/rust-plc.service` uses `Type=notify` (`plc-runtime` sends `READY=1`, `WATCHDOG=1` and `STOPPING=1` over `NOTIFY_SOCKET` when set), enables `--watchdog /dev/watchdog` and `WatchdogSec=15s` with `WatchdogSignal=SIGTERM`, so that a PLC that systemd doesn't hear any more gets the normal stop and turns its outputs off, starts the PLC again after 1 and 3, but not after 2, and gives up after 5 times in 5 minutes.

### One PLC per project and bus

Before anything opens the bus, the PLC takes a lock on the project folder, and one on the EtherCAT interface or the Modbus address (`/run/lock` and `/tmp`, in each that can be used). When another `plc-runtime` holds one, the start stops with exit code 2. The system removes the locks when the process ends, also after a crash; the files in `/run/lock` and `/tmp` stay and don't matter. The locks don't work between PCs or containers.

### Fieldbus and rack

The project chooses the fieldbus, `--fieldbus sim|ethercat|modbus` overrides it. The rack is checked when the project is loaded (see `plc-project`), with every fieldbus, also the simulator. A problem stops the start with exit code 2. So does an override that the rack doesn't fit: EtherCAT modules can't be used with the fieldbus `modbus`, nor a Modbus device with `ethercat`.

The command line can supply two things, so `check` accepts a project without them and the runtime may still refuse it: the `interface` for EtherCAT (`--interface`) and the Modbus device of a `modbus` project (`--modbus-addr`).

With EtherCAT, every slot must have a device on the line, and each device must have as many bytes of process data as the driver uses. This is checked before any output can go on. A difference is fault 2, with slot, module, and expected and found bytes in the text.

A scan waits half of the scan time for its EtherCAT frame, at least 0.2 ms, and with `--no-rt` at least 5 ms. A frame that isn't back by then is lost: one bus error, and the program goes on with the last inputs. When it comes later it is dropped.

When the error flag of an encoder changes, an event says so, at most once per second.

### HTTP API (`axum`, non-real-time threads)

On `127.0.0.1:8080` unless `--http HOST:PORT` or `--http off` is given. All bodies are JSON unless noted; the content type of a request doesn't matter. Every error has the body `{"error": "text"}`, also for an unknown path (404) or method (405).

A change waits until a scan has taken it, so the next `GET` shows it (a trace only every 50 ms). When the scan doesn't answer within 3 periods and 1 s, the answer is 503; the change may still happen later. Reading variables and tags also needs an answer of the scan, so that no old value is shown as a new one, and gives 503 too. `/api/io` gives 503 when the newest scan is older than that. After the scan has ended, the last values can be read. `/api/status` always answers.

To read variables, the scan makes a copy of all of them. All readers share it. While the bus runs, there is one in 10 ms at most, and copying takes about 2 % of the time at most, so a PLC with 16 MiB of variables makes one in about 100 ms. A scan after one that was too late makes none. So reading can't stop the PLC, and an answer can take that long. A bug in one request gives 500, and the PLC goes on.

| Request | Result |
|---|---|
| `GET /api/status` | `{name, state, fault: null or {code, message}, outputs_off, safe_outputs: [address], recovery: null or {then, in_s}, cycle, period_us, fieldbus, lost_frames, active_forces, alarms: {active, waiting}, program: {crc, ops, layout_symbols}, timing: {avg_exec_us, max_exec_us, p99_jitter_us, max_jitter_us, overruns}, uptime_s}` |
| `GET /api/variables?prefix=&offset=0&limit=1000` | `{total, variables: [{name, type, value, retain}]}`, all of one scan. `prefix` is a path and gives that variable and what is inside it; 404 when it doesn't exist. `total` counts everything under `prefix`. `limit` is at most 10000, otherwise 400. An answer has at most about 2 MiB of names and values, so with very long names it can have fewer variables than `limit`: go on at `offset` plus the number of variables in the answer. The form of each value is in [language.md](language.md), section 10 |
| `GET /api/variables/{path}` | one `{name, type, value, retain}`. The path ignores case. 404 when it doesn't exist, 400 when it is a structure, an array or an instance |
| `PUT /api/variables/{path}` | body `{"value": ...}` and nothing else. 400 for a value that the type doesn't take, 409 for a variable with an address (`AT`), 404 and 400 as above |
| `GET /api/io` | `{di: [8 bytes], dq: [...], ai: [8], aq: [8], encoders: [4]}` as numbers, of the newest scan. 503 when that is too long ago |
| `PUT /api/sim/inputs` | body like `{"%IX0.0": true, "%IW64": 5, "%ID80": 100}`; only with the simulator, otherwise 409. All are set or none, and one scan sees them together. 404 for an address that doesn't exist, 400 for an output or a wrong value |
| `GET /api/tags` | the project's tags, each with its current value: of its address, or without an address of the variable with its name as the path. Otherwise null. All values are from one scan. An output that is forced shows the forced value |
| `GET /api/hardware` | the rack from `machine.toml` |
| `GET /api/forces` | `[{address, value}]` |
| `PUT /api/forces/{address}` | body `{"value": ...}`; address without `%`, such as `IX0.0`. 404 and 400 as for inputs |
| `DELETE /api/forces/{address}`, `DELETE /api/forces` | remove one, remove all |
| `POST /api/command` | body `{"command": "start" / "stop" / "reset"}`; 409 when the state doesn't allow it |
| `PUT /api/program` | body: the raw `.plcb` file. Online change. The answer is the report: `{crc, kept, new: [path], lost: [path], retyped: [{name, old, new}], cleared: [path], left_out}`. `kept` counts values. `cleared` has the references and interfaces that are `NULL` now, because what they pointed to is gone; `POST /api/program/plan` can't know them. The lists name whole structures and instances, and ranges of elements; `left_out` counts names that didn't fit in the lists. 422 when it doesn't pass `decode`. 409 when there is too much to rearrange in one scan, when the scan has not taken an earlier change yet, or when the program needs more memory than `memory_kib`. 503 at once while the PLC takes another program |
| `POST /api/program/plan` | the same body and answer, but nothing changes: what `PUT` would do now |
| `GET /api/alarms?all=false&offset=0&limit=1000`, `POST /api/alarms/{path}/ack`, `POST /api/alarms/ack`, `GET /api/alarms/history?limit=100` | the alarms of the program, see section 4 of [alarms.md](alarms.md). The history compares the ends of two scans: an acknowledgement in the scan in which the alarm comes again is not in it, only `came` |
| `GET /api/trace` | `{frozen, trigger_cycle, samples: [...]}`: the last 256 scans. When a fault appears it records 64 scans more and freezes, or freezes at once when the scan has ended |
| `GET /api/trace.csv` | the same as CSV, with a column for each byte and channel |
| `POST /api/trace/rearm` | starts an empty trace that waits for the next fault |
| `GET /api/events` | the last 200, newest last: `[{seq, unix_ms, cycle, severity, source, message}]` |
| `GET /metrics` | Prometheus text |
| `POST /mcp` | MCP JSON-RPC, same functions as above. A notification gets 202 and no body |
| `GET /`, `/workbench.css`, `/workbench.js` | web page |

Shapes the web page and its mock (`tests/web/mock.mjs`) rely on:

- Success is any 2xx; the page ignores the body of a `PUT`, `POST` or `DELETE`.
- `status.fault.code` and `status.program.crc` are a number or a string; the page shows either. `program.layout_symbols` is shown as a count: the number of variables, the `total` of `/api/variables`. `fieldbus` is `"sim"` when the simulator is in use, and only then the page offers to set inputs.
- A `REAL` that JSON can't carry (NaN, infinity) is `null`.
- Bit `n` of byte `b` in `di` and `dq` is `%IXb.n` / `%QXb.n`.
- `/api/tags`: `[{name, address, type, safety, comment, value}]`, `address` as in `tags.toml` (may be empty).
- `/api/hardware`: a bare list, `[{slot, module, part_number, role, address_range, description}]`.
- Forces: `address` without `%`; `value` is a boolean for `IX`/`QX` and an integer otherwise. `active_forces` counts the entries of `/api/forces`.
- `/api/sim/inputs`: booleans for `%IX`, integers for `%IW` and `%ID`. Words have a sign: -32768 to 32767. The `ai`, `aq` and `encoders` of `/api/io` and of a trace are by channel: `ai[1]` is `%IW66`, `encoders[1]` is `%ID84`.
- `status.state` is `"STARTING"`, `"STOP"`, `"RUN"` or `"FAULT"`.
- `status.recovery` is what the PLC does by itself. `null`: nothing. In `STARTING` it is `{"then": "RUN" or "STOP", "in_s": null}`. In `FAULT` with an attempt planned, `in_s` is the time until then in seconds, and `stop` cancels it.
- `status.lost_frames` counts exchanges with the bus that got no answer in time, since the start of the process. 0 with the simulator.
- Events: `severity` is `"INFO"`, `"WARN"` or `"FAULT"`.
- Trace: `samples` oldest first, each `{cycle, di: [8 bytes], dq: [8 bytes], ai: [8], aq: [8], fault_code, wakeup_jitter_us, exec_us}`; `trigger_cycle` is a cycle number or `null`.

Limits:

- Body 16 KiB, otherwise 413. It must arrive within 5 s, otherwise 408. For `/mcp` 1 MiB, and at most 4 bodies above 16 KiB at the same time, otherwise 503.
- A program, for `PUT /api/program` and `POST /api/program/plan`: the `memory_kib` of the project plus 27 MiB, and 30 s. There is one at a time, from before its body is read until it is answered; for another one, also over MCP, the answer is 503 at once.
- The line and the headers of a request: 32 KiB.
- 16 answers of more than 64 KiB on their way at the same time, otherwise 503.
- 64 connections. A new one always gets in: the PLC closes the one that has kept it waiting for the longest time. A connection without a request that is being worked on closes after 10 s.
- 8 requests at the same time and 4 to `/mcp`; more wait. After 5 s the answer is 503. A `stop` doesn't wait for these.

**Memory.** When the system has no memory left, it ends the process, and nothing turns the outputs off. So every limit above also counts for the memory. Counted together at their worst:

| What | MiB |
|---|---|
| heads and bodies of 64 connections, 4 long MCP messages, and all of them as JSON | 50 |
| answers that are being made: 8 requests and 4 MCP messages | 120 |
| 16 large answers and 48 short ones on their way | 100 |
| the running program: 6 times `memory_kib`, its instructions, lines and names, and 5,000 alarms with the longest paths and their history | 6 × M + 60 |
| a new one: the same, the file, and the file taken apart | 9 × M + 100 |

Together that is about 450 MiB with the default `memory_kib` of 1024, and 670 MiB with the highest of 16384. Measured with clients that do all of this at the same time: 89 and 381 MiB without alarms, and 256 MiB with a `memory_kib` of 2048 and 5,000 alarms with paths of almost 4,000 characters. `--opcua-port` adds up to 200 MiB for 16 clients on this computer. A PLC that nobody asks for anything takes 10 MiB, and 86 with 16 MiB of variables.

A request with an `Origin` header that isn't this server is refused with 403, and so is a `Host` header that isn't an IP address, `localhost` or the host of `--http`. This counts for every path. No `Access-Control-Allow-*` headers. Every answer has `Content-Security-Policy: frame-ancestors 'none'`: another web page could show this one in a frame, and lead a click to its buttons.

### MCP

`POST /mcp`, or `--mcp-stdio` with one message per line; the PLC stops when stdin closes. Tools: `plc_status`, `plc_variables` (with `prefix`, `offset` and `limit`), `plc_write_variable`, `plc_alarms` (with `all`, `history`, `offset` and `limit`), `plc_acknowledge` (with `name`, or `all` as true), `plc_io`, `plc_set_inputs`, `plc_tags`, `plc_hardware`, `plc_forces`, `plc_force`, `plc_unforce`, `plc_command`, `plc_change_program` (the `.plcb` file in base64, and `only_plan` to change nothing), `plc_trace` (the newest 50 samples unless `samples` says otherwise), `plc_rearm_trace` and `plc_events`. A batch has 50 messages at most, otherwise nothing of it is done. When the answers in it have more than 2 MiB together, the rest gets an error and isn't done. A message has 1 MiB and 10,000 values at most. So `plc_change_program` takes a file of about 750 KB; a larger one goes through `PUT /api/program` or `plcctl deploy`. It ends early when the client closes the connection. A tool gives the JSON of the HTTP API as text. A request that the PLC refuses is a result with `isError`.

### OPC UA

With `--opcua-port PORT`, on `127.0.0.1` only, read-only, updated every 50 ms. Namespace `urn:rust-plc:runtime`.

| Name | Value |
|---|---|
| `PLC.State`, `PLC.Cycle`, `PLC.FaultCode`, `PLC.FaultText`, `PLC.Name`, `PLC.ActiveForces`, `PLC.ProgramCrc` | the status |
| `PLC.PeriodUs`, `PLC.AvgExecUs`, `PLC.MaxExecUs`, `PLC.P99JitterUs`, `PLC.MaxJitterUs`, `PLC.Overruns` | the timing |
| `Var.PATH` | a variable of the program, such as `Var.Main.Pump.Speed`; the first 10,000. Integers and bit strings have the OPC UA type of their size, TIME is a Double in milliseconds, an enumeration is an Int32 |
| `Tag.NAME` | a tag that has a value |
| `IO.DI0` to `IO.DI7`, the same for `DQ`, `AI`, `AQ`, and `IO.ENC0` to `IO.ENC3` | the process image, digital as bytes |

A variable whose name has more than 4,000 characters has no name here, and neither have those after the first 10,000; a `WARN` event tells how many. When an online change adds, removes or retypes a variable, or changes what a tag shows, the server closes and starts again on the same port with the new names. Clients have to connect again.

### What a client of the API must change

For clients of before phase 3. Everything that isn't here is as it was.

1. `GET /api/variables` gives an object, in parts of 1000 variables unless `limit` says otherwise. Show `total`, and use `prefix` and `offset` for the rest.

   ```json
   {"total": 53, "variables": [
     {"name": "Main.Pusher.PushTime", "type": "TIME", "value": "T#150ms", "retain": false},
     {"name": "Main.Pusher.Step", "type": "DiverterStep", "value": "Tracking", "retain": false},
     {"name": "Main.PartsSeen", "type": "UDINT", "value": 12, "retain": true}]}
   ```

2. Names are full paths: `Main.PartsSeen`, no longer `PartsSeen`. A path can have `.`, `[`, `]` and `,`. In a URL the last three may be percent-encoded.
3. `type` can be any type of the language: `BOOL`, `BYTE`, `WORD`, `DWORD`, `LWORD`, `SINT`, `USINT`, `INT`, `UINT`, `DINT`, `UDINT`, `LINT`, `ULINT`, `REAL`, `LREAL`, `TIME`, `STRING[80]`, and else it is the name of an enumeration. The names of its values aren't in the API; writing another one gives 400 with all names in the text.
4. A value is `true` or `false`, a number, a text, or `null` for a REAL that isn't a number. It is a text for STRING, TIME (`"T#1m30s"`), an enumeration (`"Auto"`) and the 64-bit types LINT, ULINT and LWORD (`"9007199254740993"`). `PUT` takes the same forms.
5. New: `GET /api/variables/{path}` gives one variable, `{"name": "Main.PartsSeen", "type": "UDINT", "value": 12, "retain": true}`. `PUT` on a variable with an address gives 409, `{"error": "Main.BeltRun has an address. Use a force or a simulated input"}`.
6. `PUT /api/program` accepts other variables now. The answer has a body, and `POST /api/program/plan` gives the same body without doing it:

   ```json
   {"crc": 2836419004, "kept": 17, "new": ["Main.Speed"], "lost": ["Main.Old"],
    "retyped": [{"name": "Main.Level", "old": "INT", "new": "REAL"}], "cleared": [], "left_out": 0}
   ```

7. Addresses count bytes. In forces, simulated inputs and tags `%IW0` to `%IW7` are now `%IW64`, `%IW66` to `%IW78`, the same for `%QW`, and `%ENC0` to `%ENC3` are `%ID80`, `%ID84`, `%ID88` and `%ID92`. The old ones give 404 with the new address in the text. The arrays of `/api/io` and the trace stay as they are.
8. A tag can have any elementary type, and STRING. Its value has the forms of point 4. Each tag in `GET /api/tags` also includes `quality` (`"good"`, `"uncertain"` on analog over/under-range, or `"bad"` on wire break / encoder error / fieldbus fault / missing variable). Optional `BOOL` arrays `IO_AI_ERROR[0..7]`, `IO_AI_OVERRANGE[0..7]`, `IO_AI_UNDERRANGE[0..7]`, and `IO_ENC_ERROR[0..3]` receive live terminal status before each scan.
9. `GET /api/variables`, `GET /api/tags` and `GET /api/io` can give 503 when the scan doesn't answer. Show that the values are old, and ask again.
10. A list of variables can have fewer than `limit` before the end, see `total`. A client that compares `offset` plus the number it got with `total` is right.
11. Bodies have 16 KiB at most, and may only have the fields that are listed here. `PUT /api/variables/{path}` with `{"value": 1, "x": 2}` gives 400.
12. While somebody else sends a program, `PUT /api/program` gives 503 at once. Try it again.
13. New: alarms. `GET /api/status` has `alarms: {active, waiting}`, and the list, the history and acknowledging have requests of their own, see section 4 of [alarms.md](alarms.md). They are not in `/api/events`. Show `waiting` until somebody acknowledges it, also when the alarm isn't active any more.

## Test files

Every `.toml` file under `tests/` of a project, run by `plcctl test` against the project's own compiled program in simulated time. The extension may be in any case. Files in subfolders and linked folders run too, all in path order. A `.toml` entry or a subfolder that can't be read is a failure, and so are a broken link and a folder whose name ends in `.toml`.

```toml
name = "A part is counted once"

[[step]]
set = { "%IX0.0" = true, "%IX0.1" = true }
run_ms = 25
expect = { "%QX0.0" = true, "Main.Parts" = 1 }

[[step]]
restart = "stop"
run_ms = 100
expect = { "Main.Parts" = 1 }
```

A step restarts the PLC when it says so, sets inputs, runs, then checks. Keys are addresses or full paths of variables. `set` accepts inputs only. REAL values compare with `tolerance` (default 0.001). Inputs keep their value until they are set again.

- `name` and at least one `[[step]]` are required. A step has `restart`, `set`, `run_ms`, `expect` (at least one of them) and `tolerance`, which counts for that step only and is 0 or more.
- At least one step of a file has `expect`: a file that checks nothing is an error. An empty `set` or `expect` table is an error too.
- A key that starts with `%` is an address; any other key is the path of a variable, without regard to case. The same input or target twice in one table is an error.
- Values have the forms of the API, see [language.md](language.md), section 10. A whole number is also good for REAL.
- `restart = "stop"` is a STOP and a START of the PLC before the step: the outputs go off, and the variables keep their values. `restart = "power"` is a new start of the process: only retained variables keep their values. The program time stands still in between.
- `run_ms` is a whole number from 0 to 3600000. The step takes `run_ms` divided by the scan period, rounded up, and at least one scan. Simulated time counts whole scans.
- Each file starts from fresh state. After the first step with a failed check the scenario stops; all failed checks of that step are reported.
- A file that can't be loaded counts as a failure; the other files still run.

## plcctl

| Command | Does | Exit code |
|---|---|---|
| `plcctl check DIR` | loads the project and compiles. Shows all errors and warnings | 0 ok, 1 errors in the project |
| `plcctl build DIR` | check, then writes `build/program.plcb` | same |
| `plcctl test DIR` | runs the scenario files | 0 all passed, 1 failure or no tests |
| `plcctl explain CODE` | prints the full explanation of a compiler, project or fault code (e.g. `E0401`, `W0102`, `F0002`) | 0 ok, 1 unknown code |
| `plcctl fmt DIR [--check]` | formats `.st` files under `src/` into the canonical layout | 0 ok, 1 errors or needs formatting (`--check`) |
| `plcctl hw scan --interface IF [-o FILE]` | scans an EtherCAT bus up to PRE-OP and writes `hardware.toml` (`[[rack.slots]]` with vendor/product/revision and IEC start addresses) | 0 ok, 1 scan error |
| `plcctl deploy DIR` | test, send the program to the PLC, write `build/program.plcb`, and look whether it runs. See [Deploy](#deploy) | 1 when the PLC is another machine, refuses the program or goes to FAULT with it |
| `plcctl serve DIR` | opens the project for the Workbench and for agents, on `127.0.0.1` only. See [Serve](#serve) | 1 when it can't start; otherwise it runs until it is stopped |
| `plcctl status`, `vars [PREFIX]`, `set NAME VALUE`, `io`, `start`, `stop`, `reset`, `force`, `unforce`, `alarms`, `ack`, `events`, `trace` | the HTTP API | 1 on an error from the PLC |

All take `--json`. Commands that talk to a PLC, `deploy` and `serve` take `--url` (default `http://127.0.0.1:8080`; `http://` may be left out; there is no TLS and no proxy). Exit code 2 is wrong usage.

```text
plcctl deploy DIR [--skip-tests] [--other-machine] [--crc N]
                                     --skip-tests prints a warning; --crc sends nothing when
                                     the files make another program than N, which --plan showed
plcctl deploy DIR --plan             only shows the report. Runs no tests, writes and sends nothing
plcctl serve DIR [--port 8090]       port 0 takes a free one
plcctl vars [PREFIX]                 such as `vars Main.Pump`; at most 10000
plcctl set NAME VALUE                asks the PLC for the type, refuses a wrong value without sending it
plcctl force ADDRESS VALUE           such as `force IX0.0 1`; the `%` is optional
plcctl unforce ADDRESS | --all
plcctl alarms [--all | --history]    those that are active or waiting, all, or the last 1000 changes; in the time of this computer
plcctl ack NAME | --all              such as `ack Main.Pump.Overload`; says when an alarm is still active
plcctl trace [--csv | --rearm]
```

- A value that is wrong without asking the PLC (a bad address, or `force IW64 true`) is exit code 2. A value that doesn't fit the type the PLC reports, or an unknown variable, is exit code 1.
- Before every change (`set`, `start`, `stop`, `reset`, `force`, `unforce`, `ack`, `trace --rearm`, `deploy`) `plcctl` reads `/api/status`. A 2xx answer without a text `name`, a `state` of `STARTING`, `STOP`, `RUN` or `FAULT` and a number `program.crc` fails with "this is not a PLC", and nothing is sent.
- The PLC only says that it took a command. `plcctl` then looks what comes of it, and shows the state:
  - `start`: exit code 1 when the PLC isn't in RUN after 50 scans, or after as many as fit in 2 s.
  - `reset`: waits up to 30 s for the fieldbus, then the same. Exit code 1 when the PLC is in FAULT again.
  - `stop`: waits up to 5 s until the PLC has left RUN and `outputs_off` is true, otherwise exit code 1. In FAULT it turns off the outputs of `[safe_outputs]`, and the state stays FAULT.
- `set` reads the variable again and shows the value that the PLC has then. When it isn't the one that was sent, because the program writes it too, that is a warning. A counter that goes on is no error.
- `force` warns when an output is forced while the PLC isn't in RUN: the output stays off. `unforce` says when there was no force.
- BOOL values are `true`, `false`, `1` or `0`. TIME is as in a program, `T#1m30s`. An enumeration takes the name of the value, and only the PLC knows if it exists.
- `test` without a scenario file fails. So does `deploy`, unless `--skip-tests` is given.

### Deploy

`deploy` compiles once: the bytes that it tests are the bytes that it sends and writes. In this order:

1. Compile, compare with `--crc`, and test.
2. Read the status. Nothing is sent when the PLC's `name` or `period_us` differs from the project's `name` or `scan_period_us`; the error shows both. `--other-machine` goes on anyway.
3. Ask the PLC what becomes of its variables, and show it.
4. `PUT /api/program`. After a refusal `deploy` stops. After a 503 or a lost connection nobody knows whether the change still happens, so that is a warning and `deploy` goes on; the report of step 3 is then the only one.
5. Read the status until `program.crc` is the one of the new program. After 5 s without it, `deploy` fails.
6. Write `build/program.plcb`. Not earlier: `plc-runtime` loads this file at its next start, and a program that the PLC refused must not run then. When the file can't be written, `deploy` fails and says that the PLC runs a program that a restart doesn't load.
7. When the PLC is in RUN, let it run 50 scans, or as many as fit in 2 s. Then show the state. When the PLC has another program by now, somebody else sent one, and `deploy` fails. A FAULT that wasn't there before step 4 is exit code 1 with the text of the fault. In another state the program doesn't run yet, and `deploy` says so with exit code 0.

A program can pass its tests and still stop in the PLC, because the PLC keeps the values of the old one and a scenario starts without them. The error then says how to find and correct such a value. The file is written also in this case: it is what the PLC has.

After a refusal `build/program.plcb` is still the old program, but the files in `src/` are the new ones. When that folder is also the one of `plc-runtime`, its next start stops with exit code 2 until somebody runs `plcctl build` or puts the old files back.

### Serve

`plcctl serve DIR` gives the web page of the PLC together with the files of the project, over HTTP: reading and writing them, and `check`, `build`, `test`, `plan`, `deploy` and `online`. These run the same functions as the commands here and give the same JSON. Every other request under `/api` goes on to the PLC. The rules, the requests and the limits are in [serve.md](serve.md).

It keeps nothing, so git and an editor can work in the folder at the same time. Each change and each result of a command is a line on stderr. `plc-http` holds what it shares with `plc-runtime`: the check of `Origin` and `Host`, the limits of bodies and connections, the form of an error, and the page.

### Problems

`check` prints each problem on stderr as `file:line:column: [CODE] text`, with the file relative to the project folder, and below it `help: text` when there is advice. Line and column are left out when they aren't known; only the program has columns. `build`, `test` and `deploy` check first and report the same way.

| Code | Meaning |
|---|---|
| `E0001` | a project file (`machine.toml`, `tags.toml`), or no readable program under `src/` |
| `E0002` | a scenario file |
| `E0101` to `E0901`, `W0101` and up | the program, see chapter 13 of the language |
| `W0001` | warning: a tag address that an earlier tag uses too |
| `W0002` | warning: a tag without an address whose name is no variable of the program, or whose `type` is another one. The help names the variable that looks most like it |
| `W0003` | warning: a module of the rack that nothing uses |
| `W0004` | warning: an output that more than one POU of the program writes |

A warning is shown as `file:line: [W0001] warning: text` and leaves the exit code at 0. For a tag it is the line of its name.

### `--json`

stdout gets exactly one JSON object on one line, also on failure and on wrong usage; nothing else goes to stdout. Messages for people go to stderr. Every object has `ok` (true exactly when the exit code is 0); a failure has `error`, a text. A field is left out when the command didn't get that far.

A problem is `{"severity": "error"/"warning", "file", "line": number or null, "column": number or null, "code", "message", "help": text or null}`.

| Command | Fields besides `ok` and `error` |
|---|---|
| `check` | `problems` |
| `build` | `problems`, `artifact` (path), `bytes`, `crc` |
| `test` | `problems` (project warnings and scenario files that didn't load), `scenarios` |
| `explain` | `code`, `kind` (`"error"`, `"warning"`, `"fault"` or `"retired"`), `summary`, `explanation` |
| `deploy` | those of `test` (only `problems` with `--skip-tests`), `skipped_tests`, `crc`, `url`, `change`: the report of the PLC (left out when it gave none), `state` and `fault`: as in the status, after the change |
| `deploy --plan` | `problems`, `crc` of the program, `url`, `change` |
| `serve` | `url` of the page, and `plc`: the URL of the PLC. One line when it is ready |
| `status`, `vars`, `io`, `events`, `trace` | `data`: the body of the API answer |
| `trace --csv` | `data`: `{"csv": text}` |
| `set` | `data`: `{"name", "type", "value", "sent"}`. `value` is what the PLC has afterwards |
| `start`, `stop`, `reset` | `state` and `fault`: as in the status, afterwards |
| `force` | `state` |
| `unforce`, `trace --rearm` | none |
| `--help`, `--version` | `help` (text) |

One entry of `scenarios`: `{"file", "name", "passed", "simulated_ms", "failures": [{"step", "line", "target", "expected", "actual"}], "error": text or null}`. `step` counts from 1, `expected` and `actual` are in the forms of the API, and `error` is a run-time error of the program.
