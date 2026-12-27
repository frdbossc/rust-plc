# AGENTS.md — AI-Native PLC Engineering Guide

`rust-plc` replaces proprietary binary PLC toolchains (e.g., TIA Portal `.ap19` blobs) with plain-text Rust crates, deterministic fast-time Digital-Twin verification, and native **Model Context Protocol (MCP)** introspection.

Follow these architectural invariants whenever creating or modifying machine control programs, function blocks, or fieldbus drivers.

---

## 1. Hard Real-Time Rules (`plc-core` & `PlcProgram::step`)

1. **Zero Heap Allocations in the Scan Loop**:
   - `plc-core` is `#![no_std]` with zero `alloc`.
   - Inside `PlcProgram::step()` and `Fieldbus::{read_inputs, write_outputs}`, **never** allocate (`Vec`, `String`, `Box`, `format!`), **never** lock a `Mutex`/`RwLock`, and **never** make blocking OS syscalls (file I/O, sockets, `println!`).
2. **Wait-Free RT <-> Non-RT Boundary**:
   - Telemetry flows **RT -> Supervisory** exclusively via `plc_rt::triple_buffer` (`TripleBufferWriter::publish` is wait-free and non-blocking).
   - Commands flow **Supervisory -> RT** exclusively via `plc_rt::spsc_channel` (`SpscConsumer::try_pop` is wait-free and bounded per scan).
3. **Fail-Safe Energy Cutoff**:
   - Every `PlcProgram` must monitor its E-stop input(s) on every scan and drop hazardous outputs (heaters, solenoids, CiA 402 drive torque/enable) on the **same scan cycle**.
   - Keep SIL/PLe functional safety (physical E-stop loops, Safe Torque Off) in certified hardware relays or FSoE slaves.

---

## 2. How Agents Author & Verify New PLC Logic

1. **Define or Extend Symbolic Tags**:
   - Document `%I`, `%Q`, `%IW`, `%QW`, and CiA 402 axes in `crates/plc-runtime/src/tags.rs` (`CELL_TAGS`) with engineering units and `safety_critical` flags so Web HMI, REST, and MCP automatically discover them.
2. **Implement `PlcProgram`**:
   - Compose zero-allocation IEC 61131-3 blocks from `plc_core::fb` (`RTrig`, `FTrig`, `Ton`, `Tof`, `Tp`, `Sr`, `Rs`, `Hysteresis`, `Pid`) and `plc_core::cia402::AxisController`.
3. **Prove Safety Invariants in Fast-Time CI (`plc-testing`)**:
   - Before deploying to hardware, add a test in `crates/plc-runtime/tests/virtual_commissioning.rs` using `DigitalTwinHarness`.
   - Register per-cycle physical safety invariants via `twin.add_invariant(...)` (e.g., zero-energy cutoff on E-stop, mechanical collision interlocks).
   - Run the full verification pipeline:
     ```bash
     cargo fmt --all -- --check
     cargo clippy --workspace --all-targets -- -D warnings
     cargo test --workspace
     ```

---

## 3. Interacting with a Live PLC via MCP

AI agents can connect directly to a running `plc-runtime` via `.mcp.json` (`--mcp-stdio`) or `POST http://<host>:8080/mcp`:

- `plc_list_tags` — inspect IO addresses, engineering units, safety flags, and EtherCAT bus topology.
- `plc_get_telemetry` — read live `%I`/`%Q` bits, CiA 402 axis positions/velocities, PID loops, and wakeup jitter histograms.
- `plc_diagnose` — decode CiA 402 error codes (`0x2310`, `0x3210`, `0x7300`, `0x8611`, `0xE500`) and check `PREEMPT_RT` timing health.
- `plc_send_command` — issue safety-guarded commands (`start`, `stop`, `reset`, `set_heater_setpoint`). Unsafe requests (such as starting while E-stop is tripped) are automatically blocked by `SupervisoryPlane`.
- `plc_run_virtual_commissioning` — execute thousands of virtual scan cycles with per-cycle invariant checks in milliseconds.
