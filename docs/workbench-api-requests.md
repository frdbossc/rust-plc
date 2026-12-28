# Workbench IDE (`feat/workbench-ide`) — Handoff & Runtime API Requests

This file keeps the **Runtime** (`feat/generic-plc-stack`) and **Workbench IDE** (`feat/workbench-ide`) in sync when developed on separate machines.

## What `feat/workbench-ide` currently provides (zero Rust edits)
All IDE changes live strictly inside `crates/plc-runtime/src/workbench/{index.html, workbench.css, workbench.js}` and obey all invariants in `tests/web/web.test.mjs` (zero `innerHTML`, zero inline handlers, zero external URLs, zero machine-specific strings, WCAG AA contrast across Light / Dark / High Contrast, all pure helpers exported).

Implemented views:
- Multi-tab TIA-style shell (`Overview`, `Program (ST)`, `Variables`, `Watch tables`, `I/O & Force`, `PLC Tags`, `Hardware`, `Trace 1 kHz`, `Diagnostics buffer`)
- **Program blocks folder tree** (`+Dir`, `+ST`, rename, move, delete) with multi-block ST linker (`linkProgramBlocks`) feeding `PUT /api/program`
- **4 Program modes**: line-numbered `Edit`, syntax-highlighted line-by-line `Online monitor`, auto-generated SVG `Ladder (LAD)`, `Linked` preview, plus **Online/Offline Compare & Safety Impact Review Gate**
- **3-pane Device configuration**: DIN-Rail Rack, editable `Properties`, `Hardware catalog` (11 modules), Load/Export `machine.toml`
- **Custom Watch tables**, **Editable PLC Tags** (`Export tags.toml`), **1 kHz Trace** with hover cursor, floating **`PLCSIM`** (`PUT /api/sim/inputs`), and **`Ctrl+K`** Quick Jump.

## Optional small runtime endpoints requested from `feat/generic-plc-stack`

1. **`GET /api/program/source`** *(highest priority for AI-agent diffing)*
   - Returns `{ "source": "<active ST source>", "crc": 1285086311 }` (or `404` if booted from a precompiled `.plcb` without embedded source).
   - Lets the Workbench pull the exact ST source running on the PLC even when an AI agent or CLI pushed a change from another machine, powering true **Online vs. Offline Compare**.
2. **Optional `author` and `reason` fields on `PUT /api/program`**
   - Request body: `{ "source": "...", "author": "claude-agent", "reason": "Adjust debounce 20ms -> 30ms" }` (both optional).
   - Recorded in `/api/events` (Diagnostics buffer) so operators can audit every AI-agent online change.
3. **Optional `PUT /api/hardware` and `PUT /api/tags`** *(for direct save to PLC project folder)*
   - Allows the Workbench's **Device configuration** and **PLC tags** editors to save directly to `machine.toml` / `tags.toml` on the PLC instead of exporting locally.
