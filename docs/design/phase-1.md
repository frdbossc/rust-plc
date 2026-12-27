# Phase 1 design: run the project's program

This is the contract between the crates for phase 1 of [PLAN.md](../../PLAN.md). If the code and this file disagree, fix one of them in the same change.

## Flow

```text
project folder --plcctl build--> build/program.plcb --plc-runtime--> scan loop
                (plc-lang)        (checked bytecode)   (plc-vm)
```

The compiler never runs inside `plc-runtime`. The runtime loads only a `.plcb` file and checks it completely before use.

## Crates and what they may depend on

| Crate | Depends on | `std` |
|---|---|---|
| `plc-core` | nothing | no |
| `plc-vm` | `plc-core` | no, but `alloc` for load and save |
| `plc-lang` | `plc-vm`, `plc-core` | yes |
| `plc-project` | nothing of ours | yes |
| `plc-rt`, `plc-fieldbus`, `plc-sim` | `plc-core` (fieldbus and sim also `plc-rt`) | yes |
| `plc-testing` | `plc-vm`, `plc-project`, `plc-core` (`plc-lang` for its tests) | yes |
| `plc-runtime` | all except `plc-lang` and `plc-testing` | yes |
| `plc-cli` | `plc-lang`, `plc-project`, `plc-testing`, `plc-vm` | yes |

`plc-runtime` uses `plc-lang` only as a dev-dependency, for its tests.

## plc-vm

```rust
/// Everything the runtime needs to run and show a program.
pub struct Artifact {
    pub program: VmProgram,      // fixed-size, Copy, no allocation in the scan
    pub symbols: Vec<Symbol>,    // in declaration order
    pub source_hash: [u8; 32],   // SHA-256 of main.st
}
/// SHA-256 of the bytes of main.st, to compare with `Artifact::source_hash`.
pub fn source_hash(source: &[u8]) -> [u8; 32];
pub enum VarType { Bool, Int, Real }
pub struct Symbol { pub name: String, pub ty: VarType, pub index: u8, pub retain: bool }

impl Artifact {
    /// Puts the parts together and sets `program.crc32`.
    pub fn new(program: VmProgram, symbols: Vec<Symbol>, source_hash: [u8; 32]) -> Artifact;
    pub fn encode(&self) -> Vec<u8>;
    /// Checks magic, format version, checksum, sizes, the bytecode (`VmProgram::verify`)
    /// and every symbol index. Never panics, whatever the input.
    pub fn decode(bytes: &[u8]) -> Result<Artifact, ArtifactError>;
    pub fn find(&self, name: &str) -> Option<&Symbol>;   // ignores case
    /// True when an online change keeps the meaning of every memory slot.
    pub fn same_layout(&self, other: &Artifact) -> bool; // same names, types, indexes, order, retain
}

#[derive(Copy, Clone)] pub struct VmProgram {
    pub crc32: u32,              // checksum of the .plcb file; differs when the program differs
    pub len: usize,
    pub max_steps_per_scan: u32, // 1 to 65536
    pub code: [Op; MAX_VM_OPS],
}
impl VmProgram {
    pub fn verify(&self) -> Result<(), VmFault>;
}

/// The values a program can hold, small enough to publish from the scan.
#[derive(Copy, Clone)] pub struct VarImage { pub bools: [bool; N], pub ints: [i32; N], pub reals: [f64; N] }
impl VarImage { pub fn read(&self, ty: VarType, index: u8) -> Option<Value>; }

impl VmState {
    // io: &mut ProcessImage<8, 8, 8, 8, AXES>, so the type guarantees the sizes that verify() checked
    pub fn execute<const AXES: usize>(&mut self, prog, period_ns, io) -> Result<(), VmFault>;
    pub fn vars(&self) -> VarImage;
    pub fn read(&self, ty: VarType, index: u8) -> Option<Value>;
    pub fn write(&mut self, ty: VarType, index: u8, v: Value) -> Result<(), VmError>; // type must match
}
/// Which error, and at which instruction.
pub struct VmFault { pub error: VmError, pub pc: u16 }
```

`verify()` also checks I/O addresses against the process image (8 bytes DI, 8 bytes DQ, 8 AI, 8 AQ, 4 encoders) and the maximum stack depth and operand types of the program, so none of these can fail at run time. A program that passes `verify()` can only stop on the step budget.

`crc32` tells which program is active. There is no revision number. The scan runs the program where the triple buffer holds it, so a program is never copied in the scan.

INT arithmetic saturates, also `-2147483648 / -1`. Division by zero gives 0. REAL to INT rounds to the nearest whole number, halves to the even one; it saturates outside the INT range and gives 0 for NaN.

The `.plcb` format is described in `crates/plc-vm/src/artifact.rs`.

### Timers

`TON`, `TOF` and `TP` follow IEC 61131-3: the elapsed time is 0 in the scan that sees the edge of the input, and every later scan adds the scan time. With a 10 ms scan and the edge in scan 1:

| Preset | `TON` comes on | `TOF` goes off | `TP` goes off |
|---|---|---|---|
| 0 ms | scan 1 | scan 1 | never on |
| 10 ms | scan 2 | scan 2 | scan 2 |
| 15 ms | scan 3 | scan 3 | scan 3 |
| 20 ms | scan 3 | scan 3 | scan 3 |

## plc-lang

```rust
pub fn compile(source: &str) -> Result<Artifact, Vec<Diagnostic>>;
pub struct Diagnostic { pub code: &'static str, pub line: u32, pub message: String }
```

`code` is stable, like `E0101`; `plc_lang::codes` lists them all. Phase 1 may stop at the first error; the list is there for phase 3.

`VAR RETAIN ... END_VAR` marks variables as retained.

CR, LF and CR LF each end a line, so a lone CR ends a `//` comment. Some characters make code look different from what the compiler reads; they are an error (`E0101`) everywhere, also in comments: control characters other than the tab (among them vertical tab, form feed and U+0085), U+2028 and U+2029, zero-width and other invisible characters (U+00AD, U+180E, U+200B to U+200D, U+2060 to U+206F, U+FEFF, the tag characters) and the direction controls (U+061C, U+200E, U+200F, U+202A to U+202E). So a byte order mark is refused too. Between words only spaces and tabs are blank.

## plc-project

Reads a project folder. The only code that parses project files.

```rust
pub struct Project { pub root: PathBuf, pub config: MachineConfig, pub tags: Vec<Tag> }
impl Project {
    pub fn load(dir: &Path) -> Result<Project, ProjectError>;  // machine.toml and main.st must exist
    pub fn source(&self) -> Result<String, ProjectError>;      // main.st
    pub fn artifact_path(&self) -> PathBuf;                    // build/program.plcb
}
```

Built on `serde` and `toml`. Unknown keys are errors that name the file and line.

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

- `plc-runtime --project DIR` needs `DIR/build/program.plcb`. If it is missing, or its `source_hash` differs from `main.st`, it stops with exit code 2 and says to run `plcctl build DIR`. Without `--project` it stops with exit code 2. There is no fallback.
- States: `STARTING`, `STOP`, `RUN`, `FAULT`. See [States](#states).
  - `STARTING`: the fieldbus starts. The program doesn't execute and all outputs are off.
  - `RUN`: the program executes.
  - `STOP`: the program doesn't execute and all outputs are off.
  - `FAULT`: like `STOP`, and it remembers the first fault.
  - A program error (`VmFault`) goes to `FAULT` in the same scan, with outputs off.
- The program runs from the first scan on that has read the inputs. Until then all outputs are off.
- Commands: `start`, `stop` and `reset`, as in the table of the states. Variables keep their values. The scan thread decides and answers, so a command never acts on an old state. A `stop` has its own way to the scan, so it waits behind no other request.
- Forces: inputs before the program, outputs after it. Encoders can be forced too. In every state but `RUN` outputs are off, also when forced. Forces are put on a copy of the process image: the program doesn't read back a forced output, and nothing of a force is left after it is removed.
- An online change (`PUT /api/program`) keeps variables, timers and outputs. It is allowed in every state and doesn't change it. It isn't stored: a restart loads the program in the project folder.
- The scan can end by itself: bus error, watchdog or overrun limit. Then the outputs go off, the bus is stopped and the state is `FAULT`. Everything but the outputs still works: reading, variables, forces, online change. `reset` starts the bus again. With `--duration-s` the process stops at once with code 1 when nothing but a person can go on.
- After a bug in the scan thread (fault 7) every change is refused with 409: "plc-runtime must be restarted".
- `--max-bus-errors N`: the `N`th scan or exchange in a row that fails ends the scan.
- The scan time is `scan_period_us` of the project, or `--period-us`. The engine, EtherCAT and the simulated drives use the same one.
- `--watchdog DEVICE` starts the hardware watchdog of the PC just before the first scan, and turns it off when the bus has stopped, also when the scan ended because it took too long. A bus that needs longer than 60 s to stop hangs, and then the PC gets a reset. A scan that hangs, or a bug in the scan, leaves it armed, so it resets the PC unless `plc-runtime` runs again within 5 s.
- The watchdog time is 20 periods, at least 20 ms, and with `--no-rt` at least 500 ms. A scan that takes longer, or that starts longer after the end of the last one, is fault 5 with the measured time. It is found at the end of that scan.
- `--max-overruns N`: a scan overruns when it ends after the next one should have started. `N` in a row are fault 6. The default is 20: with a scan every millisecond the PLC is then 20 ms behind. 0 means no limit. With `--no-rt` there is no limit by default, because another program can then hold up any number of scans.
- A scan that never returns can't be stopped. A separate thread notices that there was no sign of life for the watchdog time and another second (or twice the watchdog time, when that is longer). It has a higher priority than the scan, runs on CPU core 0 (or 1 when the scan is on 0) when `--cpu` is given, and shares no lock with the scan. It sets fault 8, lets the Modbus thread turn the outputs off, waits up to 5 s for the confirmation, and ends the process with exit code 3. Until then the API answers with `FAULT`. Retained variables are then as they were at the last save, 5 s ago at most.
- Retained variables are saved by name every 5 s when they changed, on `stop` and on exit, in a checksummed file that is replaced atomically: `retain.bin` in the project folder, or `--retain-path`. At start, a value is restored when name and type match. A damaged file gives start values and a `WARN` event.
- A web or OPC UA port that can't open, and real-time settings that don't work, are `WARN` events. The PLC runs.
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
| `FAULT` | the scan ended by itself | the scan runs | `FAULT`, with the first fault |

- The process begins in `STARTING`. `--start run` or `--start stop` says what follows.
- After a `reset` of a bus fault comes `STOP`, except when an attempt with `RUN` was planned already (see below). When the bus doesn't start, the state is `FAULT` again with the new reason.
- Variables, retained values, timers, forces and the last online change stay as they are through all of this.

`after_bus_fault` in the `[plc]` part of `machine.toml` says what happens after a bus fault:

- `"stay"`, the default: the PLC waits for a `reset`.
- `"restart"`: the PLC starts the bus again by itself, after 1 s, then 2, 4, 8, 16 and 30 s. It goes back to `RUN` only when it was in `RUN` before, or when the first start with `--start run` failed. A `stop` in between means `STOP`. A `reset` in between tries at once and changes nothing else. After 30 s without a fault the pauses begin at 1 s again. A watchdog fault, an overrun or a program error never restarts by itself.

The bus only starts again when it can't leave an output on: Modbus when the device has confirmed that its outputs are off, EtherCAT because the start puts every device back to INIT, which has no outputs.

### Outputs after the end of a scan

Outputs are off only when the device has said so. `/api/io` shows what the PLC wants; `outputs_off` in `/api/status` tells what the device has confirmed. It is `true` when every output is confirmed off and nothing was turned on since, in every state. It is `false` when an output is on, and also when nobody knows. In `FAULT` the fault text then ends with "The device has not confirmed that its outputs are off". An event tells when the confirmation comes after the end of the scan.

- **Modbus:** after the end of the scan, for any reason and also when the bus did not start, the PLC writes zeros to the coils and registers over new connections until the device has confirmed both, or until the process ends. While the scan runs, any error except a proper Modbus exception costs the connection. When the scan stands still for longer than the watchdog allows, the device gets zeros. Before and after the scan the device has 1 s for each answer, during the scan 50 ms.
- **EtherCAT:** the confirmation is that all devices are in SAFE-OP. When they can't be reached there are no more attempts, and the watchdog of each terminal turns its outputs off. The start sets that watchdog in every device with outputs to the watchdog time of the scan (6.5 s at most) and reads it back. A device that doesn't take it is fault 2. A device whose description has no watchdog for its outputs is a `WARN` event: its outputs stay on when the PLC fails.
- **Simulator:** always confirmed.

Nothing can turn outputs off after SIGKILL, a crash of the process or a power failure of the PC. Then only the communication watchdog of the device itself helps. **Turn it on in every device with outputs.**

### Stop

SIGTERM, SIGINT, SIGHUP and SIGQUIT stop the PLC, and so do `--duration-s` and the end of stdin with `--mcp-stdio`. `nohup` doesn't keep it running; use a service. In this order:

1. The scan ends, at most one scan later, and the outputs go off. The API still answers, but refuses every change with 409.
2. Retained variables are saved.
3. The PLC waits up to 5 s for the device to confirm that its outputs are off.
4. The web, MCP and OPC UA servers close.

The exit code is 0 after a normal end. It is 1 when no scan ran because of a fault, when the device did not confirm, and when the state is `FAULT` at the end of `--duration-s`. It is 2 when the PLC did not start: wrong usage, a wrong project, or a project or bus that is in use. It is 3 when the scan hung. `deploy/rust-plc.service` starts the PLC again after 1 and 3, but not after 2, and gives up after 5 times in 5 minutes.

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

A change waits until a scan has taken it, so the next `GET` shows it (a trace only every 50 ms). When the scan doesn't answer within 3 periods and 1 s, the answer is 503; the change may still happen later. A bug in one request gives 500, and the PLC goes on.

| Request | Result |
|---|---|
| `GET /api/status` | `{name, state, fault: null or {code, message}, outputs_off, recovery: null or {then, in_s}, cycle, period_us, fieldbus, lost_frames, active_forces, program: {crc, ops, layout_symbols}, timing: {avg_exec_us, max_exec_us, p99_jitter_us, max_jitter_us, overruns}, uptime_s}` |
| `GET /api/variables` | `[{name, type: "BOOL"/"INT"/"REAL", value, retain}]` |
| `PUT /api/variables/{name}` | body `{"value": ...}`; type must match, otherwise 400. The name ignores case; 404 when it doesn't exist |
| `GET /api/io` | `{di: [8 bytes], dq: [...], ai: [8], aq: [8], encoders: [4]}` as numbers |
| `PUT /api/sim/inputs` | body like `{"%IX0.0": true, "%IW1": 5, "%ENC0": 100}`; only with the simulator, otherwise 409. All are set or none, and one scan sees them together. 404 for an address that doesn't exist, 400 for an output or a wrong value |
| `GET /api/tags` | the project's tags, each with its current value: of its address, or without an address of the variable with its name. Otherwise null |
| `GET /api/hardware` | the rack from `machine.toml` |
| `GET /api/forces` | `[{address, value}]` |
| `PUT /api/forces/{address}` | body `{"value": ...}`; address without `%`, such as `IX0.0`. 404 and 400 as for inputs |
| `DELETE /api/forces/{address}`, `DELETE /api/forces` | remove one, remove all |
| `POST /api/command` | body `{"command": "start" / "stop" / "reset"}`; 409 when the state doesn't allow it |
| `PUT /api/program` | body: the raw `.plcb` file. Online change. 422 when it doesn't pass `decode`; 409 with the reason when `same_layout` is false |
| `GET /api/trace` | `{frozen, trigger_cycle, samples: [...]}`: the last 256 scans. When a fault appears it records 64 scans more and freezes, or freezes at once when the scan has ended |
| `GET /api/trace.csv` | the same as CSV, with a column for each byte and channel |
| `POST /api/trace/rearm` | starts an empty trace that waits for the next fault |
| `GET /api/events` | the last 200, newest last: `[{seq, unix_ms, cycle, severity, source, message}]` |
| `GET /metrics` | Prometheus text |
| `POST /mcp` | MCP JSON-RPC, same functions as above. A notification gets 202 and no body |
| `GET /`, `/workbench.css`, `/workbench.js` | web page |

Shapes the web page and its mock (`tests/web/mock.mjs`) rely on:

- Success is any 2xx; the page ignores the body of a `PUT`, `POST` or `DELETE`.
- `status.fault.code` and `status.program.crc` are a number or a string; the page shows either. `program.layout_symbols` is shown as a count. `fieldbus` is `"sim"` when the simulator is in use, and only then the page offers to set inputs.
- A `REAL` that JSON can't carry (NaN, infinity) is `null`.
- Bit `n` of byte `b` in `di` and `dq` is `%IXb.n` / `%QXb.n`.
- `/api/tags`: `[{name, address, type, safety, comment, value}]`, `address` as in `tags.toml` (may be empty).
- `/api/hardware`: a bare list, `[{slot, module, part_number, role, address_range, description}]`.
- Forces: `address` without `%`; `value` is a boolean for `IX`/`QX` and an integer otherwise. `active_forces` counts the entries of `/api/forces`.
- `/api/sim/inputs`: booleans for `%IX`, integers for `%IW` and `%ENC`.
- `status.state` is `"STARTING"`, `"STOP"`, `"RUN"` or `"FAULT"`.
- `status.recovery` is what the PLC does by itself. `null`: nothing. In `STARTING` it is `{"then": "RUN" or "STOP", "in_s": null}`. In `FAULT` with an attempt planned, `in_s` is the time until then in seconds, and `stop` is allowed besides `reset`.
- `status.lost_frames` counts exchanges with the bus that got no answer in time, since the start of the process. 0 with the simulator.
- Events: `severity` is `"INFO"`, `"WARN"` or `"FAULT"`.
- Trace: `samples` oldest first, each `{cycle, di: [8 bytes], dq: [8 bytes], ai: [8], aq: [8], fault_code, wakeup_jitter_us, exec_us}`; `trigger_cycle` is a cycle number or `null`.

Limits:

- Body 1 MiB, otherwise 413. It must arrive within 5 s, otherwise 408.
- 64 connections. A new one always gets in: the PLC closes the one that has kept it waiting for the longest time. A connection without a request that is being worked on closes after 10 s.
- 8 requests at the same time and 4 to `/mcp`; more wait. After 5 s the answer is 503. A `stop` doesn't wait for these.

A request with an `Origin` header that isn't this server is refused with 403, and so is a `Host` header that isn't an IP address, `localhost` or the host of `--http`. This counts for every path. No `Access-Control-Allow-*` headers.

### MCP

`POST /mcp`, or `--mcp-stdio` with one message per line; the PLC stops when stdin closes. Tools: `plc_status`, `plc_variables`, `plc_write_variable`, `plc_io`, `plc_set_inputs`, `plc_tags`, `plc_hardware`, `plc_forces`, `plc_force`, `plc_unforce`, `plc_command`, `plc_change_program` (the `.plcb` file in base64), `plc_trace` (the newest 50 samples unless `samples` says otherwise), `plc_rearm_trace` and `plc_events`. A batch has 50 messages at most, otherwise nothing of it is done. It ends early when the client closes the connection. A tool gives the JSON of the HTTP API as text. A request that the PLC refuses is a result with `isError`.

### OPC UA

With `--opcua-port PORT`, on `127.0.0.1` only, read-only, updated every 50 ms. Namespace `urn:rust-plc:runtime`.

| Name | Value |
|---|---|
| `PLC.State`, `PLC.Cycle`, `PLC.FaultCode`, `PLC.FaultText`, `PLC.Name`, `PLC.ActiveForces`, `PLC.ProgramCrc` | the status |
| `PLC.PeriodUs`, `PLC.AvgExecUs`, `PLC.MaxExecUs`, `PLC.P99JitterUs`, `PLC.MaxJitterUs`, `PLC.Overruns` | the timing |
| `Var.NAME` | a variable of the program |
| `Tag.NAME` | a tag that has a value |
| `IO.DI0` to `IO.DI7`, the same for `DQ`, `AI`, `AQ`, and `IO.ENC0` to `IO.ENC3` | the process image, digital as bytes |

## Test files

Every `.toml` file under `tests/` of a project, run by `plcctl test` against the project's own compiled program in simulated time. The extension may be in any case. Files in subfolders and linked folders run too, all in path order. A `.toml` entry or a subfolder that can't be read is a failure, and so are a broken link and a folder whose name ends in `.toml`.

```toml
name = "A part is counted once"

[[step]]
set = { "%IX0.0" = true, "%IX0.1" = true }
run_ms = 25
expect = { "%QX0.0" = true, "SortedParts" = 1 }

[[step]]
run_ms = 100
expect = { "SortedParts" = 1 }
```

A step sets inputs, runs, then checks. Keys are addresses or variable names. `set` accepts inputs only. REAL values compare with `tolerance` (default 0.001). Inputs keep their value until they are set again.

- `name` and at least one `[[step]]` are required. A step has `set`, `run_ms`, `expect` (at least one of them) and `tolerance`, which counts for that step only and is 0 or more.
- At least one step of a file has `expect`: a file that checks nothing is an error. An empty `set` or `expect` table is an error too.
- A key that starts with `%` is an address; any other key is a variable name, without regard to case. The same input or target twice in one table is an error.
- Values: `true` or `false` for BOOL, a whole number of 32 bits for INT and `%IW`, `%QW`, `%ENC`, a finite number for REAL (also a whole one).
- `run_ms` is a whole number from 0 to 3600000. The step takes `run_ms` divided by the scan period, rounded up, and at least one scan. Simulated time counts whole scans.
- Each file starts from fresh state. After the first step with a failed check the scenario stops; all failed checks of that step are reported.
- A file that can't be loaded counts as a failure; the other files still run.

## plcctl

| Command | Does | Exit code |
|---|---|---|
| `plcctl check DIR` | loads the project and compiles | 0 ok, 1 errors in the project |
| `plcctl build DIR` | check, then writes `build/program.plcb` | same |
| `plcctl test DIR` | runs the scenario files | 0 all passed, 1 failure or no tests |
| `plcctl deploy DIR` | build, test, then `PUT /api/program` | 1 when the PLC is another machine, refuses or doesn't run the program |
| `plcctl status`, `vars`, `set NAME VALUE`, `io`, `start`, `stop`, `reset`, `force`, `unforce`, `events`, `trace` | the HTTP API | 1 on an error from the PLC |

All take `--json`. Commands that talk to a PLC, and `deploy`, take `--url` (default `http://127.0.0.1:8080`; `http://` may be left out; there is no TLS and no proxy). Exit code 2 is wrong usage.

```text
plcctl deploy DIR [--skip-tests] [--other-machine]
                                     --skip-tests prints a warning
plcctl set NAME VALUE                asks the PLC for the type, refuses a wrong value without sending it
plcctl force ADDRESS VALUE           such as `force IX0.0 1`; the `%` is optional
plcctl unforce ADDRESS | --all
plcctl trace [--csv | --rearm]
```

- A value that is wrong without asking the PLC (a bad address, or `force IW0 true`) is exit code 2. A value that doesn't fit the type the PLC reports, or an unknown variable, is exit code 1.
- Before every change (`set`, `start`, `stop`, `reset`, `force`, `unforce`, `trace --rearm`, `deploy`) `plcctl` reads `/api/status`. A 2xx answer without a text `name`, a `state` of `STARTING`, `STOP`, `RUN` or `FAULT` and a number `program.crc` fails with "this is not a PLC", and nothing is sent.
- `deploy` sends nothing when the PLC's `name` or `period_us` differs from the project's `name` or `scan_period_us`; the error shows both. `--other-machine` sends the program anyway.
- After sending, `deploy` reads the status until `program.crc` is the one of the file it sent, and fails after 5 s.
- BOOL values are `true`, `false`, `1` or `0`.
- `test` without a scenario file fails. So does `deploy`, unless `--skip-tests` is given.
- `deploy` compiles once: the bytes it tests are the bytes it writes to `build/program.plcb` and sends.

### Problems

`check` prints one problem per line on stderr as `file:line: [CODE] text`, with the file relative to the project folder. The line is left out when it isn't known. `build`, `test` and `deploy` check first and report the same way.

| Code | Meaning |
|---|---|
| `E0001` | a project file (`machine.toml`, `tags.toml`) or a missing or unreadable `main.st` |
| `E0002` | a scenario file |
| `E0101` to `E0901` | the compiler, see `plc_lang::codes` |
| `W0001` | warning: a tag address that an earlier tag uses too. It has no line, because `plc-project` doesn't report where a tag is |

A warning is shown as `file: [W0001] warning: text` and leaves the exit code at 0.

### `--json`

stdout gets exactly one JSON object on one line, also on failure and on wrong usage; nothing else goes to stdout. Messages for people go to stderr. Every object has `ok` (true exactly when the exit code is 0); a failure has `error`, a text. A field is left out when the command didn't get that far.

A problem is `{"severity": "error"/"warning", "file", "line": number or null, "code", "message"}`.

| Command | Fields besides `ok` and `error` |
|---|---|
| `check` | `problems` |
| `build` | `problems`, `artifact` (path), `bytes`, `crc` |
| `test` | `problems` (project warnings and scenario files that didn't load), `scenarios` |
| `deploy` | those of `test` (only `problems` with `--skip-tests`), `skipped_tests`, `crc`, `url` |
| `status`, `vars`, `io`, `events`, `trace` | `data`: the body of the API answer |
| `trace --csv` | `data`: `{"csv": text}` |
| `set` | `data`: `{"name", "type", "value"}` |
| `start`, `stop`, `reset`, `force`, `unforce`, `trace --rearm` | none |
| `--help`, `--version` | `help` (text) |

One entry of `scenarios`: `{"file", "name", "passed", "simulated_ms", "failures": [{"step", "line", "target", "expected", "actual"}], "error": text or null}`. `step` counts from 1, `expected` and `actual` are booleans or numbers, and `error` is a run-time error of the program.
