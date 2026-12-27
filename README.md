# rust-plc — Open-Source, Agent-Native Linux `PREEMPT_RT` Soft-PLC & Engineering Workbench

An open-source, Linux-native Rust soft-PLC stack built to replace proprietary vendor PLCs (like a Siemens S7-1500) with **deterministic real-time execution, a fast TIA-Portal-inspired 4-pane Web Workbench, 100% plain-text Git-native project files, a scriptable `plcctl` CLI, fast-time CI/CD Digital Twin safety proofs, and a built-in Model Context Protocol (MCP) server for AI agents**.

> **Functional Safety Notice:** A Linux `PREEMPT_RT` soft-PLC is **not** SIL/PLe safety-certified. Always wire E-stops, Safe Torque Off (STO), and hard safety interlocks through certified safety relays, a safety PLC, or an FSoE slave device.

---

## Highlights

- **OpenPLC Engineering Workbench (TIA-Inspired 4-Pane Web UI)**
  - Familiar Project Tree (`Device Configuration`, `Online & Diagnostics`, `OB1/FB1/FB2/DB1`, `PLC Tags`, `Watch & Force Table 1`, `Technology Objects`, `Trace_1kHz`), classic orange **ONLINE** strip, **Monitor (Glasses)** live values, CPU LEDs (`RUN`/`STOP`/`ERR`/`FORCE`), visual DIN-rail hardware rack, and chronological **Diagnostics Buffer**.
  - Instant browser load with 3 switchable themes: **TIA Classic Light**, **Modern Slate Dark**, and **High-Contrast Shop Floor**.
- **Deterministic Zero-Allocation RT Core (`plc-core` + `plc-rt`)**
  - `#![no_std]` zero-alloc process image, IEC 61131-3 function blocks (`RTrig`, `FTrig`, `Ton`, `Tof`, `Tp`, `Sr`, `Rs`, `Pid`), jerk-limited S-curve motion kernel & PLCopen blocks (`McPower`, `McHome`, `McMoveAbsolute`, `McMoveVelocity`, `McStop`), CiA 402 drive state machine, IO `ForceTable`, and live SFC introspection.
  - Linux `PREEMPT_RT` engine with `SCHED_FIFO`, CPU pinning, `mlockall`, `TIMER_ABSTIME`, `/dev/watchdog`, 1 kHz black-box oscilloscope trace (`TraceRecorder`), wait-free SPSC/TripleBuffer IPC, and 32-bucket jitter histograms.
- **Real Industrial Fieldbus Stack (`plc-fieldbus`)**
  - **EtherCAT** (`--features plc-fieldbus/ethercat`): `ethercrab 0.7.1` + Linux `io_uring` raw sockets, CoE SDO CiA 402 PDO auto-mapping, Distributed Clocks (`DC SYNC0`), and a PI phase-lock drift controller (`DcClockPi`).
  - **Modbus TCP**: RFC-compliant MBAP client (`FC 01..06, 0F, 10`) on a `TCP_NODELAY` worker bridged to the RT loop via wait-free `TripleBuffer`s.
- **100% Plain-Text Project Files (`project/`)**
  - `project/machine.toml`, `project/tags.toml`, `project/watch_table.toml`, and `project/preferences.json` — clean Git diffs, zero binary blobs.
- **Agent & CI/CD Native (`plcctl`, MCP, `plc-testing`)**
  - **`plcctl` CLI** with `--json` on every command (`status`, `logic`, `tags`, `diag`, `events`, `cmd`, `force`, `trace export`, `verify`, `watch`, `project check`).
  - **Built-in MCP JSON-RPC 2.0 server** (`--mcp-stdio` via `.mcp.json` and `POST /mcp`).
  - **Fast-time Digital Twin CI (`plc-testing`)** verifies thousands of 1 ms S-curve + E-stop + interlock cycles in ~3 ms on every push via GitHub Actions.

---

## Workspace Layout

```text
rust-plc/
├── project/                 # 100% plain-text hardware rack, tags, watch table & UI preferences
├── crates/
│   ├── plc-core/            # #![no_std] process image, IEC FBs, S-curve PLCopen motion, CiA 402, ForceTable, SFC
│   ├── plc-vm/              # #![no_std] bytecode verifier and VM, `.plcb` file format
│   ├── plc-lang/            # Structured Text compiler
│   ├── plc-rt/              # Linux PREEMPT_RT engine, /dev/watchdog, 1 kHz trace scope, jitter stats, wait-free IPC
│   ├── plc-sim/             # 2-axis CiA 402 servo physics (enforces 0x8611 following error) + thermal PID plant
│   ├── plc-fieldbus/        # ethercrab io_uring EtherCAT + DC PI sync + wait-free Modbus TCP driver
│   ├── plc-testing/         # Fast-time DigitalTwinHarness for CI/CD virtual commissioning
│   ├── plc-runtime/         # Main RT binary + OpenPLC 4-pane Workbench + REST/Prometheus/MCP server
│   └── plc-cli/             # `plcctl` engineering & AI-agent CLI
├── deploy/                  # Linux PREEMPT_RT kernel-cmdline.txt, sysctl-rt.conf, systemd service
├── .github/workflows/ci.yml # Automated fmt, clippy (--all-features), unit/Modbus/Digital-Twin tests
├── AGENTS.md                # Guide for AI coding & operations agents
└── .mcp.json                # Zero-config MCP server manifest
```

---

## Quickstart

```bash
# Run formatting, strict clippy (including ethercrab io_uring), and all 32 tests
make check && make test

# Launch the 1 ms PLC runtime + OpenPLC Workbench on http://127.0.0.1:8080
make hmi
```

Open **`http://127.0.0.1:8080`** in your browser, or drive it from the terminal / AI agents using `plcctl`:

```bash
cargo build --release
./target/release/plcctl project check
./target/release/plcctl verify
./target/release/plcctl cmd start
./target/release/plcctl status
./target/release/plcctl logic
./target/release/plcctl events
```
