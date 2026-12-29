# AGENTS.md

A PLC on Linux. The program of a machine is text in a project folder; this repository is the PLC that runs it. [PLAN.md](PLAN.md) says where it goes, [docs/design/phase-1.md](docs/design/phase-1.md) is the contract between the crates, and [docs/design/language.md](docs/design/language.md) the design of the compiler and the VM. If code and these files disagree, fix one of them in the same change.

## Work on a PLC project

A project has `machine.toml`, `src/*.st`, `tags.toml` and `tests/*.toml`; see `examples/`. The language is standard Structured Text, exactly as in [docs/language.md](docs/language.md). No Rust is needed.

```bash
plcctl check DIR     # all errors with file, line, column, code and advice
plcctl test DIR      # runs the .toml files under tests/ in simulated time
plcctl build DIR     # writes build/program.plcb
plc-runtime --project DIR --fieldbus sim --no-rt
plcctl deploy DIR --plan    # which variables a change would keep, add and lose
plcctl deploy DIR    # test, then an online change of the running PLC
plcctl vars Main.Pump       # values, by full path
plcctl serve DIR     # all of this over HTTP, on http://127.0.0.1:8090/api/project
plcctl alarms               # active or waiting; `plcctl ack PATH` when a person has seen it
```

Every `plcctl` command has `--json`. A running PLC also has MCP tools, such as `plc_status`, `plc_set_inputs` and `plc_command`: over `POST http://127.0.0.1:8080/mcp`, or on stdin and stdout with `--mcp-stdio`, as in `.mcp.json`. That file runs an example project; build it first.

Emergency stop and guarding stay in hardwired or certified safety devices, never in the program.

## Work on this repository

Who builds the full language (tasks, methods, interfaces, references) starts with [docs/design/full-language-plan.md](docs/design/full-language-plan.md).

1. `cargo xtask ci` must pass. It is what CI runs.
2. No names of a machine in `crates/`. `cargo xtask names` checks some.
3. No allocation, lock, file or socket in the scan: `PlcProgram::step`, `Fieldbus::read_inputs` and `write_outputs`, and the engine loop. The tests in `crates/plc-runtime/tests/parts` and `crates/plc-vm/tests` count allocations, also while programs are exchanged.
4. Other threads reach the scan only through the lock-free buffers of `plc-rt`: `triple_buffer` for the latest value, `spsc_channel` for commands and programs.
5. HTTP, MCP and OPC UA hold no logic. It belongs in `plc_runtime::service`, or in `plc_runtime::desk` when it is about the program and its variables.
6. Tests write only to their own temporary folder, use a free port, and wait with a deadline instead of a fixed sleep.
7. Delete what you replace.
8. A test that proves a rule of [docs/language.md](docs/language.md) has its number in a comment right above `#[test]`, such as `// R-6.3.3`. Take the rule out of `docs/rules-pending.txt` in the same change; `cargo xtask rules` checks both.
