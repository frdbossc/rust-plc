# rust-plc: plan to a stable, open, text-based PLC stack

Written 27 December 2026 against commit `23e0ec5`, from reading the code. A ticked box is built, and its tests run in `cargo xtask ci`. Nothing has run on EtherCAT hardware yet.

## 1. Goal

An open-source PLC on Linux where the whole machine is text in a git repository. People and AI agents write it, test it, deploy it and monitor it through the same commands.

**It is good enough when** someone can clone an empty template, describe the I/O, write the logic, prove it in simulation, merge a pull request, deploy to an industrial PC and watch it live, without changing any Rust.

**Not in this stack**
- Machine logic. That lives in machine repositories.
- Safety functions. Emergency stop and guarding stay in hardwired or certified safety devices.

**Left out for now, at your request**
- Login and access rights.
- Rules around forcing I/O, including the E-stop input.

Until those are done, the API stays on `127.0.0.1` by default. Reach it remotely through SSH or a VPN.

## 2. Main decisions

| # | Decision | Why |
|---|---|---|
| D1 | **Keep our own language: compiler and VM.** Rebuild them properly in phase 3, on a written specification. | Decided on 27 December 2026. We control the language, the memory layout, online change and speed, without depending on another project's pace. The price is that phase 3 is the largest phase in this plan. |
| D2 | **Standard Structured Text (IEC 61131-3), no dialect of our own.** Anything outside the standard is listed in the specification. | People already know it, agents have seen a lot of it, and existing code can be reused. Today's `TON(0, in, 20)` is our own invention. |
| D3 | **Programs may use names and addresses.** A tag name is the normal way. `%IX0.0` and `AT %IX0.0` also work. Both read the same memory. Addresses count in bytes, as in TIA: `%IW2` is bytes 2 and 3. | Decided on 27 December 2026. Addresses are familiar and quick for tests and small projects. With names, moving a terminal doesn't touch the logic, so the template and examples use names. |
| D4 | **One definition for each thing.** I/O, HMI, retain and alarm data come from the project files. Nothing about a machine is written in Rust. | Today the tags exist three times: in Rust, in `tags.toml` and in the web UI. |
| D5 | **One API, several front ends.** CLI, MCP, HTTP, OPC UA and the web UI all call the same service layer. | An agent can do exactly what a person can do, and a feature is built once. |
| D6 | **The PLC process stays alive in every fault.** It goes to FAULT, keeps outputs safe and stays reachable. | You need the diagnostics most at the moment something fails. |
| D7 | **Use proven libraries outside the real-time loop** (`serde`, `toml`, `serde_json`, `axum`). Keep the scan loop free of allocation, locks and blocking calls. | The hand-written JSON, TOML and HTTP code causes bugs and gives nothing back. |
| D8 | **Breaking changes are fine until 1.0.** | Assumption: nobody runs this in production. |

**Risk of D1.** A PLC language is a large job. For comparison, the open-source [IronPLC](https://github.com/ironplc/ironplc) has about 1,400 Rust files after four years; our compiler and VM are two files and 1,385 lines. Three things keep this under control:
1. A fixed scope for 1.0, in phase 3. Object-oriented features come later.
2. A specification where every rule has a test.
3. The same test programs also run through IronPLC and [RuSTy](https://github.com/PLC-lang/rusty), as a check only. A different result is a bug in ours until explained.

## 3. Target architecture

```mermaid
flowchart TB
  subgraph repo["Machine repository (text)"]
    ST["src/*.st"]
    CFG["plc.toml, hardware.toml, tags.toml"]
    T["tests/, sim/"]
  end
  repo --> BUILD["plcctl build: check, compile, test, package"]
  BUILD --> PKG["machine.plcpkg (source, bytecode, hashes, test report)"]
  PKG --> SVC
  subgraph ipc["Industrial PC"]
    SVC["Service layer: one API"]
    RT["Real-time engine: scan, tasks, retain, online change"]
    IO["Drivers: EtherCAT, Modbus TCP, simulator"]
    SVC <-->|"lock-free buffers"| RT
    RT <--> IO
  end
  CLI["plcctl"] --> SVC
  MCP["MCP for agents"] --> SVC
  WEB["Web UI"] --> SVC
  OPC["OPC UA"] --> SVC
```

| Crate | Job | Comes from |
|---|---|---|
| `plc-core` | Types, process image, function blocks, CiA 402 | Now, minus `vm.rs` |
| `plc-project` | Load, check and version project files. The only loader. | New, replaces `project_store.rs`, `tags.rs` |
| `plc-lang` | Compiler: reading, checking, bytecode, formatter, language server. Runs in the tools, not in the PLC process. | `st_compiler.rs`, rebuilt in phase 3 |
| `plc-vm` | Runs the bytecode inside the scan. No allocation. | `vm.rs` and `vm_runner.rs`, rebuilt in phase 3 |
| `plc-rt` | Scan engine, watchdog, timing, buffers | Now |
| `plc-io` | Driver interface, EtherCAT, Modbus TCP | Now `plc-fieldbus` |
| `plc-motion` | Axes and PLCopen motion | Out of `plc-core` |
| `plc-sim` | Simulated I/O, drives and simple process models | Rewritten, generic |
| `plc-service` | The one API: state, tags, trace, alarms, deploy | New, replaces `supervisory.rs` |
| `plc-runtime` | The program on the IPC. Starts things, contains no logic. | Reduced |
| `plc-cli` | `plcctl` | Now |
| `plc-testing` | Fast-time test runner for machine projects | Now, extended |

## 4. What a machine project looks like

```text
my-machine/
├── plc.toml          # name, stack version, tasks and scan times
├── hardware.toml     # buses, terminals, drives, expected identity
├── tags.toml         # I/O, HMI and retain tags
├── src/*.st          # logic
├── tests/*.toml      # test scenarios
├── sim/plant.toml    # how the simulated machine reacts
├── AGENTS.md         # instructions for agents, from the template
└── .github/workflows/plc.yml
```

```toml
# hardware.toml
[[terminal]]
id = "di1"
bus = "ecat0"
position = 1
type = "EL1008"
input_start = 0             # optional: this terminal is %IB0

# tags.toml
[[tag]]
name = "PartSensor"
type = "BOOL"
io = "di1.1"                # terminal di1, channel 1, here the same as %IX0.0
comment = "Infeed photoeye"

[[tag]]
name = "SpeedSetpoint"
type = "REAL"
unit = "m/min"
access = "hmi_write"
min = 0.0
max = 60.0
retain = true
```

`plcctl` generates the ST global variables from `tags.toml`, so names and types can't drift apart.

**How names and addresses work together**
- `io` may hold a channel (`"di1.1"`) or an address (`"%IX0.0"`).
- A terminal without a start address can only be reached by name.
- Start addresses are written in the file, never derived from the slot order. Inserting a terminal therefore doesn't shift the others.
- If two terminals overlap, or an address has no hardware behind it, `plcctl check` gives an error.

**The daily loop, the same for people and agents**

```text
plcctl new my-machine      create a project from the template
plcctl fmt                 format the ST files
plcctl check               syntax, types, tags, hardware; errors with file, line and code
plcctl test                run the scenarios in fast simulated time
plcctl sim                 run it live on the simulator
plcctl build               make the package
plcctl deploy --plan       show what will change on the PLC, and what restarts
plcctl deploy              install it, keep the previous version for rollback
plcctl watch / trace / alarms / logs
```

Every command has `--json`, fixed exit codes and a matching MCP tool.

## 5. Phases

Each phase ends with a **gate**: checks a machine runs, in CI. A phase is finished when its gate is green, not when a commit message says so.

```mermaid
flowchart LR
  P0["0 Foundation"] --> P1["1 Run the project's program"]
  P1 --> P2["2 Reliable runtime"]
  P1 --> P3["3 Language"]
  P3 --> P4["4 Project model and tags"]
  P4 --> P5["5 I/O"]
  P4 --> P6["6 Service API and monitoring"]
  P2 --> P6
  P6 --> P7["7 Test, package, deploy"]
  P5 --> P8["8 Motion and libraries"]
  P6 --> P9["9 Web UI"]
  P2 --> P10["10 Hardware proof and 1.0"]
  P5 --> P10
  P7 --> P10
  P8 --> P10
  P9 --> P10
```

### Phase 0: Foundation

**Result:** `main` is always green and every claim can be checked.

- [x] 0.1 Run `cargo fmt --all`, then fix whatever clippy and the tests show. They haven't run in CI since the first commit.
- [x] 0.2 Pin the compiler in `rust-toolchain.toml`, so local and CI results match.
- [x] 0.3 Add `cargo xtask ci`. It runs exactly what CI runs.
- [x] 0.4 Split CI into parallel jobs: format, clippy, tests, EtherCAT build, smoke run. A format error then no longer hides the test results.
- [x] 0.5 Protect `main`: pull requests only, CI required. *Configured on GitHub (`main` branch protection: PR required, required status checks `fmt`/`names`/`rules`/`clippy`/`test`/`ethercat`/`web`/`smoke`/`deny`, `enforce_admins`, no force-pushes or deletions).*
- [x] 0.6 Add `cargo deny` (licences, known vulnerabilities) and Dependabot. Update `actions/checkout`, which still targets the outdated Node 20.
- [x] 0.7 Remove the EL1904 and other safety terminals from the hardware catalog. They are now read as ordinary inputs.
- [x] 0.8 Correct the README: it describes a `project/` folder and 32 tests that no longer match.

**Gate 0:** CI green on `main`, with every job run and none skipped.

### Phase 1: Run the project's program

**Result:** the stack contains no machine, `--project` really runs that project, and agents can test it. This phase uses the current compiler with its bugs fixed. Phase 3 rebuilds it.

- [x] 1.1 Move the compiler to `plc-lang` and the VM to `plc-vm`. The runtime talks to them through one small interface: load, run a scan, read and write a variable by name, list variables, report errors. Phase 3 can then replace the inside without touching the runtime.
- [x] 1.2 Fix the known bugs, each with a test that fails first:
  - `<=` and `>=` on REAL behave like `<` and `>`
  - dividing the lowest INT by -1 crashes the process
  - two timers can share one ID without a warning
  - addresses that don't exist, such as `%QX20.0`, are accepted
  - deeply nested source overflows the stack
  - names are case-sensitive, and a name declared twice is accepted
- [x] 1.3 Make `plc-runtime` start the project's program. Today it compiles `main.st` and discards the result.
- [x] 1.4 Compile outside the PLC process and load only checked bytecode, so a bad source file can't crash a running PLC.
- [x] 1.5 Replace the simulator with plain I/O that a test can set and read. No heater, photoeye or fixed buttons.
- [x] 1.6 Delete the demo everywhere, in one go: `app.rs`, `sequence_spec.rs`, `program_spec.rs`, `examples/packaging-cell`, their tests, and the demo fields and pages in tags, retain, trace, diagnostics, OPC UA, MCP, CLI and web UI. Keep only generic data: state, timing, bus status and raw I/O. Phases 4, 6 and 9 build the full versions.
- [x] 1.7 Without a project, stop with a clear error. No fallback to a demo or to a path from the build machine.
- [x] 1.8 Correct the examples: no `--vm`, and scaled temperature in `thermal-skid` instead of raw counts.
- [x] 1.9 Refuse an online change when the variable list differs. Phase 7 adds the version that keeps values by name.
- [x] 1.10 First version of `plcctl check` and `plcctl test --json`: set inputs, wait, expect outputs, on the project's own program. Agents need this feedback for all later work.
- [x] 1.11 Tests use temporary folders. Today `cargo test` overwrites a project file.
- [x] 1.12 Update `.mcp.json`, `AGENTS.md` and the Makefile, which still start or describe the demo.

**Gate 1**
- `git grep -iE "packaging|conveyor|heater|sealing" -- crates` finds nothing. Tests in `crates/` run over every folder in `examples/` without naming one.
- CI runs `plcctl test` on both examples and starts `plc-runtime --project` for each.
- Changing one line in `main.st` changes the behaviour, proven by a test.

### Phase 2: Reliable runtime

**Result:** the PLC behaves predictably when something goes wrong.

- [x] 2.1 Add runtime states that don't depend on the machine: `STARTING`, `STOP`, `RUN`, `FAULT`. Write the allowed transitions in one table and test every one. *Proof: `state.rs`, `exactly_the_transitions_of_the_table_are_allowed`.*
- [x] 2.2 On a bus fault: outputs safe, state `FAULT`, process and API stay up, bus reconnects, restart on command or automatically if configured. Today the whole process exits with code 0. A web or OPC UA port that can't open is only an alarm; today it stops the PLC. *Proof: `tests/recovery.rs`, `tests/restarts.rs`, `ethercat/line_tests.rs`.*
- [x] 2.3 A program error (division, array bounds, endless loop) latches `FAULT`. It doesn't simply run again next scan. The engine then applies the safe state: each output goes to its configured safe value (off by default) and axes stop. File and line of the error follow in 3.10. *Proof: `crates/plc-project/src/parse/tests.rs` (`safe_outputs_are_parsed_and_validated`), `crates/plc-runtime/tests/parts/host.rs` (`program_errors_latch_fault_do_not_rerun_apply_safe_outputs_and_stop_axes`), `crates/plc-runtime/tests/program.rs` (`program_fault_latches_and_applies_configured_safe_outputs`).*
- [x] 2.4 Measure the scan itself. Today the watchdog is reset at scan end, so a long scan is never seen. Turn the overrun limit on by default. *Proof: `a_scan_that_takes_too_long_ends_with_the_measured_time`.*
- [x] 2.5 Add an independent watchdog thread for a scan that never returns. It stops the process, and the terminals fall back through their own EtherCAT watchdog. Set and test that watchdog. *Proof: `tests/hang.rs`, `the_devices_turn_their_outputs_off_when_the_plc_is_gone`.*
- [x] 2.6 Never wait 100 ms for a lost EtherCAT frame inside a 1 ms scan. Tie the timeout to the scan time and count lost frames. *Proof: `a_lost_or_late_frame_is_one_error_and_no_more`.*
- [x] 2.7 Report failed real-time settings at start, not at shutdown. Add `--require-rt`, which refuses RUN without them. *Proof: `crates/plc-runtime/src/args.rs` (`require_rt_is_parsed_and_conflicts_with_no_rt`), `crates/plc-runtime/tests/api.rs` (`require_rt_reports_warnings_at_start_and_refuses_run`).*
- [x] 2.8 One scan time, from `plc.toml`, used by the engine and by EtherCAT distributed clocks.
- [x] 2.9 Timers use real elapsed time, so they stay correct after an overrun. *Proof: `crates/plc-runtime/src/scan/tests.rs` (`timers_use_real_elapsed_time_after_an_overrun`), `crates/plc-runtime/tests/parts/host.rs` (`overrun_elapsed_time_advances_timers_only_while_running`).*
- [x] 2.10 Replace the hand-written JSON and HTTP code. Limit size and nesting depth, so a request can't crash the PLC. Refuse requests from foreign web pages (`Origin` and `Host` check, no `Access-Control-Allow-Origin: *`). Listening on `127.0.0.1` alone doesn't stop a web page open on that PC.
- [x] 2.11 Correct the systemd service: project path, fieldbus, hardware watchdog, restart policy, `sd_notify`. *Proof: `crates/plc-runtime/src/systemd.rs` (`systemd_unit_configures_notify_project_watchdog_and_restart`, `sends_ready_watchdog_and_stopping_datagrams_to_notify_socket`).*
- [ ] 2.12 Run several tasks with their own scan time and priority, as set in `machine.toml`. Part of the full language, see 3.19.
- [x] 2.13 Add tools for the critical parts: `loom` and `miri` for the lock-free buffers, `cargo fuzz` for every parser. *Proof: `verification/loom/` (`spsc`, `triple_buffer`), `crates/plc-rt/src/{spsc,triple_buffer}.rs` (Miri-checked), `fuzz/fuzz_targets/` (`lang_compile`, `vm_decode`, `project_parse`, `scenario_parse`, `retain_decode`), `.github/workflows/ci.yml` (`verify` job).*

**Gate 2**
- Fault tests in CI: bus loss, slow scan, stuck scan, program error, malformed request, request from a foreign web page. Each ends in the documented state, and the API still answers (except for the stuck scan, which must restart cleanly).
- One hour at 1 ms in CI without a crash or memory growth.

### Phase 3: Language

**Result:** standard Structured Text that is complete enough for real machines, fast, and proven correct.

*Specification*
- [x] 3.1 Write `docs/language.md`: what 1.0 supports, and exact behaviour where the standard leaves room (overflow, division by zero, REAL to INT rounding, evaluation order, string length, addresses and byte order). Every rule gets a number, and CI fails if a rule has no test.

*Compiler*
- [x] 3.2 New front end with a real syntax tree that keeps positions in the source. Today bytecode is written while reading, so there is nothing to check, format or show.
- [x] 3.3 Type checker without silent conversions that lose data. It reports all errors at once, with code, file, line and a suggested fix. `plcctl explain E0123` gives the full explanation. *Proof: `crates/plc-lang/src/explain.rs`, `crates/plc-cli/tests/local.rs` (`explain_describes_every_code_and_refuses_unknown_ones`).*
- [x] 3.4 Data types: all integer sizes, `BYTE` to `LWORD`, `REAL`, `LREAL`, `TIME`, `STRING`, enumerations, structures, arrays.
- [x] 3.5 `PROGRAM`, `FUNCTION` and `FUNCTION_BLOCK` with named instances, all `VAR` kinds, constants, start values, global variables, several files. Addresses for bit, byte, word and double word (`%IX`, `%IB`, `%IW`, `%ID` and the same for `%Q`), used directly or with `AT`. Outputs can be read back.
- [x] 3.6 `CASE`, `FOR`, `WHILE`, `REPEAT`, `EXIT`, `RETURN`, `T#` times, `(* *)` comments.
- [x] 3.7 Standard blocks and functions: `TON`, `TOF`, `TP`, `R_TRIG`, `F_TRIG`, `SR`, `RS`, counters, math, conversion, selection, strings.

*VM*
- [x] 3.8 Bytecode version 2: typed instructions and a fixed memory layout set by the compiler. Memory is allocated once at load, so the 512-instruction limit goes away. The project sets its own limits.
- [x] 3.9 Check the bytecode fully at load: stack depth, types, memory ranges, jumps. Refuse it if anything is wrong.
- [x] 3.10 Every run-time error (array bounds, division, too many instructions) stops with file and line.
- [x] 3.11 A symbol table with name, type and place of every variable, including those inside function blocks. Monitoring, trace, retain and online change all use it.
- [x] 3.12 Copy all state by name into a changed program, including the elapsed time of a running timer. Report what was kept, new or lost.

*Proof*
- [ ] 3.13 Run the same test programs through our compiler, IronPLC and RuSTy, and compare every variable. Use them as separate tools in CI only, never as part of the product.
- [x] 3.14 Fuzz the compiler and VM with random text and random valid programs. No input may crash either.
- [x] 3.15 Benchmark in CI, and fail on a clear slowdown. *Proof: `xtask/src/main.rs` (`bench`), `crates/plc-vm/benches/scan.rs`, `crates/plc-lang/benches/compile.rs`, `.github/workflows/ci.yml`.*

*Tools*
- [x] 3.16 `plcctl fmt`: one fixed layout, so git shows only real changes. *Proof: `crates/plc-lang/src/format.rs` (`formats_all_test_programs_and_examples_idempotently`, `preserves_leading_trailing_and_multiline_comments`), `crates/plc-cli/src/fmt.rs`, `crates/plc-cli/tests/local.rs` (`fmt_checks_formats_and_refuses_syntax_errors`).*
- [ ] 3.17 Language server and a VS Code extension: errors while typing, completion, go to definition, rename.
- [x] 3.18 Rewrite both examples in standard ST, then remove the old dialect. That includes `%ENC0`, and `%IW2` meaning channel 2 instead of byte 2.

- [ ] 3.19 The full language: several PROGRAMs and tasks, methods, properties, inheritance, interfaces, references, namespaces and dates. The plan, step by step, with how each one is tested: [docs/design/full-language-plan.md](docs/design/full-language-plan.md). *Step 1.1, frames for calls, is written.*

*After 1.0:* import of TIA SCL and TwinCAT files, translation to native code if the VM turns out too slow.

**Gate 3**
- Every rule in `docs/language.md` has a passing test.
- No unexplained difference with IronPLC and RuSTy on the shared test programs.
- 10,000 statements stay under 500 µs worst case on a Linux PC, and no memory is allocated during a scan. This is a chosen target, half of a 1 ms scan. Repeat it on the real IPC in phase 10.
- One night of fuzzing without a crash.

### Phase 4: Project model and tags

**Result:** the project files are the only source of truth.

- [x] 4.1 Build `plc-project` with typed files, a format version and precise errors. The runtime, CLI and tests all use it. *Proof: `crates/plc-project/src/lib.rs` (`FORMAT_VERSION`), `crates/plc-project/src/parse/tests.rs` (`format_version_defaults_to_current_and_rejects_unsupported_versions`), `crates/plc-project/tests/schemas.rs`.*
- [x] 4.2 Publish JSON Schemas for each file, so editors and agents get completion and checks. *Proof: `schemas/machine.schema.json`, `schemas/tags.schema.json`, `schemas/scenario.schema.json`, `crates/plc-project/tests/schemas.rs`.*
- [ ] 4.3 Generate the ST globals from `tags.toml`. Move the examples to names. Names and addresses share the same memory.
- [ ] 4.4 Give the process image a size set by the project at load time, instead of 8/8/8/8 and 2 axes. Allocate once, before RUN.
- [ ] 4.5 Retain any tag marked `retain`, stored by name with a checksum, written safely, with two copies.
- [x] 4.6 Alarms: a block `ALARM` in the program instead of an `alarms.toml`, with one list, acknowledging, times and a history in the PLC. See [alarms.md](docs/design/alarms.md). Open: parts of the list that leave nothing out while alarms go, and `plcctl` that fetches all of them; the number of lost changes in the log when it is at its limit; a mark and an entry for alarms that were there before the start; `plcctl deploy` that names the present alarms a change removes.
- [ ] 4.7 Feed telemetry, trace and diagnostics from the tag table. No input has a fixed meaning any more; a project marks its own power-fail tag, for example.
- [x] 4.8 Reject mistakes at `plcctl check`: unknown tag, wrong type, value out of range, overlapping terminals, an address without hardware, an output written by two programs (also when one uses the name and the other the address). Unused hardware is a warning. *Proof: `crates/plc-project/src/rack.rs` (overlapping `address_range`), `crates/plc-cli/src/hardware.rs` (missing hardware, duplicate output writes, `W0003` unused hardware), `crates/plc-cli/tests/check_hardware.rs`.*

**Gate 4**
- Adding a tag to `tags.toml` makes it visible in the CLI, API and trace without a Rust change, proven by a test.
- A test writes an output by name and reads it by address, and the other way round.
- Inserting a terminal between two others changes no existing address, proven by a test.
- Pulling the power during a retain write never loses both copies, proven by a test that kills the process at random moments.

### Phase 5: I/O

**Result:** real terminals are configured in text and checked at start.

- [ ] 5.1 Describe terminals in data files, generated from the manufacturers' ESI files, with process data layout and identity. Adding a terminal needs no Rust. Check the ESI licence before publishing them.
- [x] 5.2 Compare the real bus with `hardware.toml` at start: position, vendor, product and revision. Report exactly what differs. *Proof: `crates/plc-project/src/parse/tests.rs`, `crates/plc-fieldbus/src/line_check.rs` (`check_identities`), `crates/plc-fieldbus/src/ethercat/line_tests.rs` (`a_device_with_wrong_identity_is_refused_with_exact_diff`).*
- [x] 5.3 `plcctl hw scan` writes a first `hardware.toml` from the connected bus, with start addresses filled in. *Proof: `crates/plc-fieldbus/src/scan.rs`, `crates/plc-cli/src/hw.rs`, `crates/plc-cli/tests/hw_scan.rs`.*
- [x] 5.4 Compare the EtherCAT working counter with the expected value, not only with zero. *Proof: `crates/plc-fieldbus/src/line_check.rs` (`expected_wkc`), `crates/plc-fieldbus/src/status.rs` (`wkc_counters_are_tracked_atomically`), `crates/plc-fieldbus/src/ethercat/line_tests.rs` (`a_working_counter_below_expected_causes_a_fault`).*
- [x] 5.5 Pass terminal status to the program: wire break, over-range, encoder error. Each tag gets a quality. *Proof: `crates/plc-core/src/types.rs` (`ChannelStatus`, `IoQuality`), `crates/plc-fieldbus/src/ethercat.rs` (`decode_beckhoff_analog_status`, `unpack_analog_inputs_with_status`), `crates/plc-runtime/tests/terminal_status.rs`.*
- [ ] 5.6 Scale in the tag definition (`raw`, `scaled`, unit), with the right full scale for each terminal. Beckhoff normally uses 32767, not 27648.
- [ ] 5.7 Set the process data layout of analog and encoder terminals explicitly, not by assumption.
- [ ] 5.8 Give an error when hardware doesn't fit. Today a third 4-channel analog card is silently ignored.
- [ ] 5.9 Run several buses at once. Modbus TCP gets multiple devices and configurable registers.
- [ ] 5.10 Document and measure the delay from input to output. Today outputs leave one scan later.

**Gate 5**
- A test bench with EK1100, EL1008, EL2008, EL3004, EL4004 and EL5101 runs nightly from CI. The repo is public, so this runner only works on `main` or on a schedule, never on pull requests from others.
- Swapping two terminals, unplugging one and breaking an analog wire each give the right message.

### Phase 6: Service API and monitoring

**Result:** everything the PLC knows is available to people, agents and other systems, live.

- [ ] 6.1 Build `plc-service` as the only way in. HTTP, MCP, OPC UA and CLI become thin layers on top.
- [ ] 6.2 Describe the HTTP API in OpenAPI. Stream live values over WebSocket, instead of polling.
- [ ] 6.3 Read any tag or program variable by name. Write tags marked `hmi_write`, with limits.
- [ ] 6.4 OPC UA from the tag table, with writing, on a configurable address. Today it is read-only and only works on the same PC.
- [ ] 6.5 Trace any variables with triggers and pre-trigger, exported as CSV and Parquet. Keep the last seconds before every fault automatically.
- [ ] 6.6 Event log on disk: state changes, writes, deployments, alarms, each with the time and the name given by the person or agent.
- [ ] 6.7 Prometheus metrics for scan time, jitter, bus errors and tags you select, with an example Grafana dashboard.
- [ ] 6.8 MQTT publishing, optional.
- [ ] 6.9 MCP tools for the full loop: read and edit project files, check, test, build, deploy, start, stop, read, write, trace, explain a fault.

**Gate 6**
- A test compares the CLI, MCP and HTTP functions and fails if one is missing somewhere.
- An agent, given only the MCP server and `AGENTS.md`, finds and fixes a prepared fault in an example project.

### Phase 7: Test, package, deploy

**Result:** PLC software gets the same CI/CD as other software.

- [ ] 7.1 Extend the scenarios from 1.10 with rules that must always hold, fault injection and several tasks.
- [ ] 7.2 Simple plant models in `sim/plant.toml`: cylinder with end switches, motor with feedback, first-order temperature, belt with sensor. More complex models can be written in ST.
- [x] 7.3 Results as JUnit XML, statement coverage and a trace of each failed test. *Proof: `crates/plc-vm/src/{run,machine}.rs` (`scan_with_coverage`), `crates/plc-testing/src/{report,runner,junit}.rs`, `crates/plc-cli/src/testing.rs` (`--junit`), `crates/plc-cli/tests/junit.rs`.*
- [ ] 7.4 `plcctl build` gives the same package for the same source, with source, bytecode, git commit, hashes and test report.
- [ ] 7.5 `plcctl deploy --plan` shows changes in logic, tags, hardware, addresses and retained values before anything happens.
- [ ] 7.6 Online change **by name**, using 3.12: same variables keep their value, new ones get their start value, and anything that can't be kept is listed first. Swap between two scans.
- [ ] 7.7 Rollback to any of the last versions. Return automatically if the new version faults within a set time.
- [ ] 7.8 `plcctl diff` compares the running PLC with the repository. `plcctl pull` gets the source back from the PLC.
- [ ] 7.9 Provide a reusable GitHub Action and a template repository: check, test, build, summary on the pull request, deploy after approval through a runner on site.
- [ ] 7.10 Release the stack itself: version numbers, changelog, `.deb` package, container image for simulation.

**Gate 7**
- A new project from the template goes from empty to a green pull request and a deployed simulator, fully in CI.
- Online change test: insert a variable above a running counter, and the counter keeps its value.
- A package with a failing test can't be deployed without an explicit override, which is logged.

### Phase 8: Motion and libraries

**Result:** servo machines are possible in ST.

- [ ] 8.1 Define axes in the project: drive, scaling to real units, limits, homing method. Any number of axes.
- [ ] 8.2 Make PLCopen blocks available in ST: `MC_Power`, `MC_Home`, `MC_MoveAbsolute`, `MC_MoveRelative`, `MC_MoveVelocity`, `MC_Stop`, `MC_Halt`, `MC_Reset`.
- [ ] 8.3 Real homing with a switch, index pulse or the drive's own homing mode. Today `McHome` only moves to position zero.
- [ ] 8.4 Later: gearing, cams and registration.
- [ ] 8.5 Application library in ST: scaling, filters, PID with manual mode and smooth takeover, valve and motor blocks. Every block has tests.
- [ ] 8.6 Libraries as git dependencies with a lock file, so machines can share blocks. A PackML state model fits here as an optional library.

**Gate 8:** a two-axis example runs in simulation and on one real drive, including homing, stop, drive fault and restart.

### Phase 9: Web UI

**Result:** a generic workbench that works for any project.

- [ ] 9.1 Show the real source with live values beside it.
- [ ] 9.2 Editor with completion and errors, using the language server from 3.17.
- [ ] 9.3 Pages built from the project: hardware with live status, tags, watch tables, alarms, trace, event log, versions.
- [ ] 9.4 Save to a git branch, not straight to the running PLC.
- [ ] 9.5 Simple operator screens described in text, or a clear guide to use an external HMI through OPC UA.
- [ ] 9.6 Browser tests in CI with both example projects.

**Gate 9:** the same UI build works with two different projects, without a name from either in its code.

### Phase 10: Hardware proof and 1.0

- [ ] 10.1 Publish a tested setup: IPC, network card, kernel, BIOS settings. Add `plcctl doctor`, which checks them.
- [ ] 10.2 Measure timing at 1 ms under full CPU, disk and network load for 7 days. Target: no missed scan, wake-up jitter under 100 µs.
- [ ] 10.3 Run fault tests on the bench: cable, power, drive fault, full disk, killed process.
- [ ] 10.4 Documentation: first machine in an hour, language guide, hardware list, fault codes, moving from TIA or TwinCAT.
- [ ] 10.5 Finish the parts left out (section 7) before 1.0.
- [ ] 10.6 Run one real, non-critical machine for a month.

**Gate 10:** all earlier gates green on the release version, plus the 7-day and one-month runs.

## 6. Every known problem and where it is solved

| Problem found | Solved in |
|---|---|
| CI red on formatting, tests not running | 0.1 to 0.5 |
| Safety terminal EL1904 read as a normal input | 0.7 |
| README and agent instructions out of date | 0.8, 1.12 |
| `main.st` compiled, then discarded | 1.3 |
| Demo machine inside runtime, simulator, web UI and tests | 1.5, 1.6 |
| Falls back to the demo without a project | 1.7 |
| Example commands use `--vm`; thermal example uses raw counts | 1.8 |
| `cargo test` overwrites a project file | 1.11 |
| `<=` and `>=` on REAL are wrong | 1.2 |
| Dividing the lowest INT by -1 crashes | 1.2, 2.3 |
| Reused timer IDs and unknown addresses accepted silently | 1.2, 4.8 |
| 512-instruction limit, no FB instances, `CASE`, loops, `T#`, arrays, UDTs | 3.4 to 3.8 |
| Hot reload mixes up variables | 1.9, 3.12, 7.6 |
| Download check tests the demo, not the project | 1.10, 7.4 |
| Deeply nested request can crash the PLC | 1.2, 1.4, 2.10 |
| Any web page may call the API | 2.10 |
| Program error doesn't latch a fault | 2.3, 3.10 |
| Own ST dialect instead of standard ST | 3.5 to 3.7, 3.18 |
| Bus fault ends the process with exit code 0 | 2.2 |
| Failed web or OPC UA port stops the PLC | 2.2 |
| Watchdog misses a long scan; overrun limit off | 2.4, 2.5 |
| 100 ms EtherCAT timeout inside the scan | 2.6 |
| Real-time setup failures only shown at shutdown | 2.7 |
| Two different scan-time settings | 2.8 |
| Timers count nominal time | 2.9 |
| systemd service starts the simulator | 2.11 |
| Tags, retain, trace, telemetry, diagnostics fixed in Rust | 1.6, 4.3 to 4.7 |
| I/O size and axis count fixed | 4.4, 8.1 |
| Swapped terminals not detected; weak working-counter check | 5.2, 5.4 |
| Sensor errors not visible to the program | 5.5 |
| Analog scaling wrong for Beckhoff | 5.6 |
| Analog and encoder data layout assumed | 5.7 |
| Extra analog cards silently ignored | 5.8 |
| Modbus: one device, fixed registers | 5.9 |
| `address_range` is only text; addresses follow slot order | D3, 4.1, 4.8, 5.3 |
| OPC UA read-only and local only; no HMI input to ST | 6.3, 6.4 |
| Homing only moves to zero; no axis control in ST | 8.2, 8.3 |
| Web UI shows drawings of the demo | 1.6, 9.1, 9.3 |

## 7. Left out for now

| Item | Do it before |
|---|---|
| Login and access rights | The API is reachable from another PC |
| Rules for forcing I/O, including the E-stop input | A machine that can hurt someone or break something |

Section 5 keeps the places for these open: all access goes through `plc-service` (6.1), and every change is already logged with a name (6.6).

## 8. Rules for agents working on this plan

1. One checkbox is one pull request where possible, with its number in the title, such as `2.4 Measure scan time`.
2. Write the failing test first. The pull request shows it failing before and passing after.
3. Run `cargo xtask ci` before pushing. Never merge red.
4. Tick the box in the same pull request, with a link to the test that proves it.
5. Don't write "done", "passing" or a test count unless CI shows it.
6. No machine names in `crates/`. CI checks this from phase 1.
7. No allocation, lock, file or network call in the scan loop. A test checks this.
8. Delete what you replace, in the same pull request.
9. Record a decision that is hard to undo as a short file in `docs/adr/`.
10. If the plan turns out to be wrong, change the plan in a pull request first.

## 9. Start here

| Step | Work | Depends on |
|---|---|---|
| 1 | 0.1 to 0.4: green, split CI with a pinned compiler | None |
| 2 | 0.7 and 0.8: remove safety terminals, correct the README | 1 |
| 3 | 1.1 and 1.2: separate compiler and VM, fix their bugs | 1 |
| 4 | 1.3 to 1.5, 1.10: run and test the project's program on a plain simulator | 3 |
| 5 | 1.6 to 1.9, 1.11, 1.12: delete the demo | 4 |
| 6 | 2.1 to 2.4: states, bus fault, program fault, scan time | 5 |
| 7 | 3.1 to 3.3: language specification and new front end | 5 |

These are steps, not single pull requests; split them per checkbox where that works.

After step 5, phases 2 and 3 can run side by side, because they touch different crates.

## 10. What you need to arrange

- **A test bench.** Phases 5, 8 and 10 need an IPC, the listed terminals and later one drive. Phases 1 to 4 only need a Linux PC.
