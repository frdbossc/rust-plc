# rust-plc

An open-source PLC for Linux, written in Rust. A machine is a folder of text files: hardware, program, tags and tests. You check, test, build and deploy it from the command line, by hand, by an AI agent or in CI.

**Status: early development.** It runs Structured Text programs on a built-in simulator. EtherCAT and Modbus TCP drivers exist, but have not been tested on real hardware since the runtime was rebuilt. Don't use it on a machine yet. [PLAN.md](PLAN.md) shows what is done and what comes next.

> **Safety:** this is not a safety PLC. Wire emergency stops, guards and Safe Torque Off through certified safety devices, never through this program.

## Try it

You need Rust; `rust-toolchain.toml` picks the version. The simulator also runs without a real-time kernel.

```bash
cargo build --release
export PATH="$PWD/target/release:$PATH"

plcctl test examples/conveyor-sorter      # run the project's tests, no PLC needed
plcctl build examples/conveyor-sorter     # compile to build/program.plcb
plc-runtime --project examples/conveyor-sorter --fieldbus sim --no-rt
```

Then open <http://127.0.0.1:8080>, or use another terminal:

```bash
plcctl status
plcctl vars
plcctl vars Main.Pusher                   # one block of the program
plcctl alarms                             # what is wrong, and what nobody has seen yet
plcctl deploy examples/conveyor-sorter    # test, then change the running program
```

`deploy` sends nothing to a PLC with another name or scan time than the project, unless you add `--other-machine`.

## Work on a project in the browser

```bash
plcctl serve examples/conveyor-sorter --url http://127.0.0.1:8080
```

This opens the project on <http://127.0.0.1:8090>, next to your editor and git: the web page of the PLC, and an API to read, change, check, test and deploy the files. The page doesn't use the files yet; agents and scripts can. It also works while the PLC is off. It listens on this computer only, because nobody has to log in. [docs/design/serve.md](docs/design/serve.md) has all requests.

### On Windows

`plcctl` also runs on Windows; the PLC itself needs Linux. Install Rust with [rustup](https://rustup.rs) and Microsoft's C++ build tools, which its installer offers. Then, in PowerShell:

```powershell
cargo build --release -p plc-cli
.\target\release\plcctl.exe serve examples\conveyor-sorter --url http://ADDRESS-OF-THE-PLC:8080
```

## A project

```text
my-machine/
├── machine.toml      # name, scan time, fieldbus and terminals
├── src/*.st          # the program, in Structured Text
├── tags.toml         # names for inputs and outputs
└── tests/*.toml      # what the program must do
```

A test sets inputs, lets time pass and checks the result:

```toml
name = "The belt needs the start button"

[[step]]
set = { "%IX0.0" = true, "%IX0.3" = true }
expect = { "%QX0.0" = false }

[[step]]
set = { "%IX0.2" = true }
run_ms = 100
expect = { "%QX0.0" = true, "%QX0.2" = false }
```

It runs in simulated time against your own compiled program. When a check fails, `plcctl` names the file, line, step and value, and exits with code 1, so CI can use it directly.

## What you get

- **Standard Structured Text.** All integer types, REAL, LREAL, TIME, STRING, structures, enumerations and arrays; functions and function blocks; the standard timers, counters and functions of IEC 61131-3. [docs/language.md](docs/language.md) says exactly what each part does, and a test proves each rule.
- **Checked programs.** The compiler reports all mistakes at once, with file, line, column and advice. The runtime checks the compiled program completely before it runs it. An error while running, such as an index outside an array, stops the PLC with file and line.
- **Clear states.** `STARTING`, `STOP`, `RUN` and `FAULT`. Outside RUN the PLC turns all outputs off, also when they are forced. Only after a program error can chosen outputs stay on, with `[safe_outputs]` in `machine.toml`; a stop turns those off too, and it is no safety function. The status tells whether the device has confirmed it.
- **Recovery.** After a bus fault a reset starts the fieldbus again, or the PLC does that by itself with `after_bus_fault = "restart"` in `machine.toml`. Values are kept.
- **Online change.** A new program takes over between two scans. Every variable with the same name and type keeps its value, also a running timer. `plcctl deploy` shows which ones are new or lost, and `--plan` shows it without changing anything.
- **A web page for any project:** variables, inputs and outputs with forcing, tags, hardware, trace and events.
- **The same functions everywhere:** `plcctl` with `--json`, an HTTP API, and MCP for AI agents. OPC UA shows values, read-only.
- **Real-time scan** that doesn't allocate memory or wait for locks, with SCHED_FIFO, a fixed CPU core and locked memory on Linux.

## If the PLC itself fails

After a crash, SIGKILL or a power failure, nothing here can turn an output off any more. Turn on the communication watchdog of every device with outputs.

## Not there yet

- No interfaces, references or namespaces in the language yet. Methods, properties, `EXTENDS` and several tasks are there.
- The program tab of the web page shows blocks that are stored in the browser, not the program of the PLC. Don't trust its "Code in sync", its compare view and its safety check yet. Use `plcctl deploy --plan`, which asks the PLC.
- Programs can't move servo axes.
- The API has no login. It listens on this computer only, unless you change that. Don't open it to a network.

## In this repository

| Folder | Content |
|---|---|
| `examples/` | Complete projects: a sorter, a heater, a press with two tasks, and a line of devices with a base block |
| `crates/plc-lang` | Compiler |
| `crates/plc-vm` | Checks and runs compiled programs |
| `crates/plc-project` | Reads the project files |
| `crates/plc-testing` | Runs the test files |
| `crates/plc-cli` | `plcctl` |
| `crates/plc-runtime` | The PLC process: scan, web page, API |
| `crates/plc-http` | What the web servers of `plc-runtime` and `plcctl` share |
| `crates/plc-rt` | Real-time scan loop and buffers between threads |
| `crates/plc-core` | Inputs and outputs, timers, motion |
| `crates/plc-fieldbus`, `crates/plc-sim` | EtherCAT and Modbus TCP; simulated I/O |
| `deploy/` | systemd service and kernel settings |

`cargo xtask ci` runs what CI runs on Linux; it needs Node 18 or newer for the web page tests. The design is in [docs/design/](docs/design/), and [AGENTS.md](AGENTS.md) has the rules for working here.

## Licence

MIT, see [LICENSE](LICENSE).
