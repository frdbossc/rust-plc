# rust-plc — Open-Source, Agent-Native Linux `PREEMPT_RT` Soft-PLC & Engineering Workbench

An open-source, Linux-native Rust soft-PLC stack built to replace proprietary vendor PLCs (like a Siemens S7-1500) with **deterministic real-time execution, a web page for any project, plain-text project files, a scriptable `plcctl` CLI, scenario tests in simulated time, and a built-in Model Context Protocol (MCP) server for AI agents**.

> **Functional Safety Notice:** A Linux `PREEMPT_RT` soft-PLC is **not** SIL/PLe safety-certified. Always wire E-stops, Safe Torque Off (STO), and hard safety interlocks through certified safety relays, a safety PLC, or an FSoE slave device.

---

## Highlights

- **Web page**
  - State, variables, I/O with forces, tags, hardware, trace and events of any project, on `http://127.0.0.1:8080`.
- **Deterministic Zero-Allocation RT Core (`plc-core` + `plc-rt`)**
  - `#![no_std]` zero-alloc process image, IEC 61131-3 function blocks (`RTrig`, `FTrig`, `Ton`, `Tof`, `Tp`, `Sr`, `Rs`, `Pid`), jerk-limited S-curve motion kernel & PLCopen blocks (`McPower`, `McHome`, `McMoveAbsolute`, `McMoveVelocity`, `McStop`), CiA 402 drive state machine, and IO `ForceTable`.
  - Linux `PREEMPT_RT` engine with `SCHED_FIFO`, CPU pinning, `mlockall`, `TIMER_ABSTIME`, `/dev/watchdog`, 1 kHz black-box oscilloscope trace (`TraceRecorder`), wait-free SPSC/TripleBuffer IPC, and 32-bucket jitter histograms.
- **Real Industrial Fieldbus Stack (`plc-fieldbus`)**
  - **EtherCAT** (`--features plc-fieldbus/ethercat`): `ethercrab 0.7.1` + Linux `io_uring` raw sockets, CoE SDO CiA 402 PDO auto-mapping, Distributed Clocks (`DC SYNC0`), and a PI phase-lock drift controller (`DcClockPi`).
  - **Modbus TCP**: RFC-compliant MBAP client (`FC 01..06, 0F, 10`) on a `TCP_NODELAY` worker bridged to the RT loop via wait-free `TripleBuffer`s.
- **Plain-text project folders**
  - `machine.toml`, `main.st`, `tags.toml` and `tests/*.toml`; see `examples/`.
- **Agent & CI/CD Native (`plcctl`, MCP, `plc-testing`)**
  - **`plcctl` CLI** with `--json` on every command (`check`, `build`, `test`, `deploy`, `status`, `vars`, `set`, `io`, `start`, `stop`, `reset`, `force`, `unforce`, `events`, `trace`).
  - **Built-in MCP JSON-RPC 2.0 server** (`--mcp-stdio` via `.mcp.json` and `POST /mcp`).
  - **Scenario tests (`plc-testing`)** run a project's own program in simulated time.

---

## Workspace Layout

```text
rust-plc/
├── examples/                # Projects: hardware, program, tags and tests as text
├── crates/
│   ├── plc-core/            # #![no_std] process image, IEC FBs, S-curve PLCopen motion, CiA 402, ForceTable
│   ├── plc-vm/              # #![no_std] bytecode verifier and VM, `.plcb` file format
│   ├── plc-lang/            # Structured Text compiler
│   ├── plc-rt/              # Linux PREEMPT_RT engine, /dev/watchdog, 1 kHz trace scope, jitter stats, wait-free IPC
│   ├── plc-sim/             # Simulated I/O and 2 servo drives
│   ├── plc-fieldbus/        # ethercrab io_uring EtherCAT + DC PI sync + wait-free Modbus TCP driver
│   ├── plc-testing/         # Runs the scenario files of a project
│   ├── plc-runtime/         # The PLC process: scan, web page, HTTP API, MCP, OPC UA
│   └── plc-cli/             # `plcctl` engineering & AI-agent CLI
├── deploy/                  # Linux PREEMPT_RT kernel-cmdline.txt, sysctl-rt.conf, systemd service
├── .github/workflows/ci.yml # Automated fmt, clippy (--all-features), tests, smoke run
├── AGENTS.md                # Guide for AI coding & operations agents
└── .mcp.json                # Zero-config MCP server manifest
```

---

## Quickstart

```bash
# Everything CI checks
make check

# Build an example project and run it on the simulator
make run PROJECT=examples/conveyor-sorter
```

Open **`http://127.0.0.1:8080`** in your browser, or use `plcctl` in another terminal:

```bash
cargo build --release
./target/release/plcctl test examples/thermal-skid
./target/release/plcctl status
./target/release/plcctl vars
./target/release/plcctl events
```
