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
| `plc-rt`, `plc-fieldbus`, `plc-sim` | `plc-core` (fieldbus also `plc-rt`) | yes |
| `plc-testing` | `plc-vm`, `plc-project`, `plc-core` (`plc-lang` for its tests) | yes |
| `plc-runtime` | all except `plc-lang` and `plc-testing` | yes |
| `plc-cli` | `plc-lang`, `plc-project`, `plc-testing`, `plc-vm` | yes |

`plc-runtime` may use `plc-lang` as a dev-dependency, for its tests. Until the runtime loads `.plcb` files it's still a normal dependency.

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

To see whether a new program arrived, the runtime compares `crc32`. There is no revision number.

INT arithmetic saturates, also `-2147483648 / -1`. Division by zero gives 0. REAL to INT rounds to the nearest whole number, halves to the even one; it saturates outside the INT range and gives 0 for NaN.

The `.plcb` format is described in `crates/plc-vm/src/artifact.rs`.

## plc-lang

```rust
pub fn compile(source: &str) -> Result<Artifact, Vec<Diagnostic>>;
pub struct Diagnostic { pub code: &'static str, pub line: u32, pub message: String }
```

`code` is stable, like `E0101`; `plc_lang::codes` lists them all. Phase 1 may stop at the first error; the list is there for phase 3.

`VAR RETAIN ... END_VAR` marks variables as retained.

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

## plc-runtime

- `plc-runtime --project DIR` needs `DIR/build/program.plcb`. If it is missing, or its `source_hash` differs from `main.st`, it stops with exit code 2 and says to run `plcctl build DIR`. Without `--project` it stops with exit code 2. There is no fallback.
- States: `STOP`, `RUN`, `FAULT`. It starts in `RUN`, or in `STOP` with `--start stop`.
  - `RUN`: the program executes.
  - `STOP`: the program doesn't execute and all outputs are off.
  - `FAULT`: like `STOP`, and it remembers the first fault. `reset` goes to `STOP`. `start` is refused.
  - From `STOP`, `start` goes to `RUN`. Variables keep their values.
  - A program error (`VmFault`) goes to `FAULT` in the same scan, with outputs off.
- Forces apply as today: inputs before the program, outputs after it. In `STOP` and `FAULT`, outputs are off, also when forced.
- Retained variables are saved by name every 5 s, on stop and on exit, in a checksummed file that is replaced atomically. At start, a value is restored when name and type match.
- Nothing in the runtime, simulator, trace, API or web page knows what a project does.

### HTTP API (`axum`, non-real-time threads, default bind `127.0.0.1`)

All bodies are JSON unless noted. Errors: status 4xx with `{"error": "text"}`.

| Request | Result |
|---|---|
| `GET /api/status` | `{name, state, fault: null or {code, message}, cycle, period_us, fieldbus, active_forces, program: {crc, ops, layout_symbols}, timing: {avg_exec_us, max_exec_us, p99_jitter_us, max_jitter_us, overruns}, uptime_s}` |
| `GET /api/variables` | `[{name, type: "BOOL"/"INT"/"REAL", value, retain}]` |
| `PUT /api/variables/{name}` | body `{"value": ...}`; type must match |
| `GET /api/io` | `{di: [8 bytes], dq: [...], ai: [8], aq: [8], encoders: [4]}` as numbers |
| `PUT /api/sim/inputs` | body like `{"%IX0.0": true, "%IW1": 5, "%ENC0": 100}`; only with the simulator, otherwise 409 |
| `GET /api/tags` | the project's tags, each with its current value or null |
| `GET /api/hardware` | the rack from `machine.toml` |
| `GET /api/forces` | `[{address, value}]` |
| `PUT /api/forces/{address}` | body `{"value": ...}`; address without `%`, such as `IX0.0` |
| `DELETE /api/forces/{address}`, `DELETE /api/forces` | remove one, remove all |
| `POST /api/command` | body `{"command": "start" / "stop" / "reset"}`; 409 when the state doesn't allow it |
| `PUT /api/program` | body: the raw `.plcb` file. Online change. 422 when it doesn't pass `decode`; 409 with the reason when `same_layout` is false |
| `GET /api/trace` | `{frozen, trigger_cycle, samples: [...]}`; `GET /api/trace.csv`; `POST /api/trace/rearm` |
| `GET /api/events` | newest last: `[{seq, unix_ms, cycle, severity, source, message}]` |
| `GET /metrics` | Prometheus text |
| `POST /mcp` | MCP JSON-RPC, same functions as above |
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
- Events: `severity` is `"INFO"`, `"WARN"` or `"FAULT"`.
- Trace: `samples` oldest first, each `{cycle, di: [8 bytes], dq: [8 bytes], ai: [8], aq: [8], fault_code, wakeup_jitter_us, exec_us}`; `trigger_cycle` is a cycle number or `null`.

Limits: body 1 MiB. A request with an `Origin` header that isn't this server is refused with 403, and so is a `Host` header that isn't an IP address, `localhost` or the bind address. No `Access-Control-Allow-*` headers.

## Test files

`tests/*.toml` in a project, run by `plcctl test` against the project's own compiled program in simulated time:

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
| `plcctl test DIR` | runs `tests/*.toml` | 0 all passed, 1 failure or no tests |
| `plcctl deploy DIR` | build, test, then `PUT /api/program` | 1 when the PLC refuses |
| `plcctl status`, `vars`, `set NAME VALUE`, `io`, `start`, `stop`, `reset`, `force`, `unforce`, `events`, `trace` | the HTTP API | 1 on an error from the PLC |

All take `--json`. Commands that talk to a PLC, and `deploy`, take `--url` (default `http://127.0.0.1:8080`; `http://` may be left out; there is no TLS and no proxy). Exit code 2 is wrong usage.

```text
plcctl deploy DIR [--skip-tests]     --skip-tests prints a warning
plcctl set NAME VALUE                asks the PLC for the type, refuses a wrong value without sending it
plcctl force ADDRESS VALUE           such as `force IX0.0 1`; the `%` is optional
plcctl unforce ADDRESS | --all
plcctl trace [--csv | --rearm]
```

- A value that is wrong without asking the PLC (a bad address, or `force IW0 true`) is exit code 2. A value that doesn't fit the type the PLC reports, or an unknown variable, is exit code 1.
- BOOL values are `true`, `false`, `1` or `0`.
- `test` with no `tests/*.toml` fails. So does `deploy`, unless `--skip-tests` is given.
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
