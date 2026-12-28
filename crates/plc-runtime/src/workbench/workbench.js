"use strict";

// OpenPLC Workbench IDE. Plain script: the browser runs main(), Node only loads
// the pure functions at the top (see module.exports at the end).

// ---------------------------------------------------------------- pure functions

const THEMES = ["tia-light", "slate-dark", "high-contrast"];
const SEVERITIES = ["INFO", "WARN", "FAULT"];

function themeName(stored) {
  return THEMES.includes(stored) ? stored : THEMES[0];
}

function formatValue(type, value) {
  if (value === null || value === undefined) return "\u2014";
  if (type === "BOOL") return value ? "TRUE" : "FALSE";
  if ((type === "REAL" || type === "LREAL") && typeof value === "number") return String(Number(value.toPrecision(12)));
  return String(value);
}

const INT_RANGES = {
  SINT: [-128, 127],
  USINT: [0, 255],
  BYTE: [0, 255],
  INT: [-32768, 32767],
  UINT: [0, 65535],
  WORD: [0, 65535],
  DINT: [-2147483648, 2147483647],
  UDINT: [0, 4294967295],
  DWORD: [0, 4294967295],
};

const BIG_INT_RANGES = {
  LINT: [BigInt("-9223372036854775808"), BigInt("9223372036854775807")],
  ULINT: [BigInt(0), BigInt("18446744073709551615")],
  LWORD: [BigInt(0), BigInt("18446744073709551615")],
};

/** Turns typed text into a value of the given IEC 61131-3 type. */
function parseValue(type, text) {
  const upper = String(type || "").toUpperCase();
  if (upper === "STRING" || upper.startsWith("STRING[")) {
    return { ok: true, value: String(text) };
  }
  const t = String(text).trim();
  if (upper === "BOOL") {
    if (/^(true|1|on)$/i.test(t)) return { ok: true, value: true };
    if (/^(false|0|off)$/i.test(t)) return { ok: true, value: false };
    return { ok: false, error: "Type TRUE or FALSE." };
  }
  if (Object.prototype.hasOwnProperty.call(INT_RANGES, upper)) {
    const [lo, hi] = INT_RANGES[upper];
    const n = Number(t);
    if (!/^[+-]?\d+$/.test(t) || !Number.isSafeInteger(n) || n < lo || n > hi) {
      return { ok: false, error: `Type a whole number from ${lo} to ${hi}.` };
    }
    return { ok: true, value: n };
  }
  if (Object.prototype.hasOwnProperty.call(BIG_INT_RANGES, upper)) {
    const [lo, hi] = BIG_INT_RANGES[upper];
    if (!/^[+-]?\d+$/.test(t)) return { ok: false, error: `Type a whole number from ${lo} to ${hi}.` };
    const b = BigInt(t);
    if (b < lo || b > hi) return { ok: false, error: `Type a whole number from ${lo} to ${hi}.` };
    return { ok: true, value: b.toString() };
  }
  if (upper === "REAL" || upper === "LREAL") {
    const n = Number(t);
    if (!/^[+-]?(\d+(\.\d*)?|\.\d+)(e[+-]?\d+)?$/i.test(t) || !Number.isFinite(n)) {
      return { ok: false, error: "Type a number, such as 12.5." };
    }
    return { ok: true, value: n };
  }
  if (upper === "TIME") {
    if (!/^(T|TIME)#/i.test(t)) return { ok: false, error: "Type a duration such as T#150ms or T#1m30s." };
    return { ok: true, value: t };
  }
  // Enumeration or custom named type: validated server-side (400 lists valid members)
  if (!t) return { ok: false, error: `Type a valid ${type} value.` };
  return { ok: true, value: t };
}

/** Normalizes /api/variables responses: { total, variables } or legacy array. */
function extractVariables(resp) {
  if (Array.isArray(resp)) return { total: resp.length, variables: resp };
  if (resp && Array.isArray(resp.variables)) {
    return { total: typeof resp.total === "number" ? resp.total : resp.variables.length, variables: resp.variables };
  }
  return { total: 0, variables: [] };
}

function formatDuration(seconds) {
  const s = Math.max(0, Math.floor(Number(seconds) || 0));
  const d = Math.floor(s / 86400);
  const two = (n) => String(n).padStart(2, "0");
  const clock = `${two(Math.floor(s / 3600) % 24)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
  return d ? `${d} d ${clock}` : clock;
}

function formatCrc(crc) {
  if (typeof crc === "number") return "0x" + (crc >>> 0).toString(16).toUpperCase().padStart(8, "0");
  return crc === null || crc === undefined ? "\u2014" : String(crc);
}

/** Which header commands the state allows. */
function commandsFor(state, online, recovery) {
  return {
    start: Boolean(online && state === "STOP"),
    stop: Boolean(online && (state === "RUN" || state === "STARTING" || (state === "FAULT" && recovery))),
    reset: Boolean(online && state === "FAULT"),
  };
}

function matchesFilter(text, filter) {
  return String(text).toLowerCase().includes(String(filter).trim().toLowerCase());
}

/** "%ix0.3" and "IX0.3" are the same point. */
function normAddress(address) {
  return String(address).replace(/^%/, "").toUpperCase();
}

const KINDS = {
  di: { prefix: "IX", bits: true, count: 64, input: true, title: "Digital inputs" },
  dq: { prefix: "QX", bits: true, count: 64, input: false, title: "Digital outputs" },
  ai: { prefix: "IW", bits: false, count: 8, input: true, base: 64, stride: 2, title: "Analog inputs" },
  aq: { prefix: "QW", bits: false, count: 8, input: false, base: 64, stride: 2, title: "Analog outputs" },
  encoders: { prefix: "ID", bits: false, count: 4, input: true, base: 80, stride: 4, title: "Encoders" },
};

/** Byte-based address without "%", such as IX1.2, IW64, QW66, or ID80. */
function pointAddress(kind, index) {
  const k = KINDS[kind];
  if (k.bits) return `${k.prefix}${index >> 3}.${index & 7}`;
  return `${k.prefix}${k.base + index * k.stride}`;
}

function bitOf(bytes, index) {
  return ((Number(bytes && bytes[index >> 3]) || 0) >> (index & 7)) & 1;
}

function ioValue(io, kind, index) {
  if (!io || !io[kind]) return null;
  if (KINDS[kind].bits) return bitOf(io[kind], index);
  const v = io[kind][index];
  return v === undefined ? null : v;
}

function eventRank(severity) {
  const s = String(severity).toUpperCase();
  if (s.startsWith("WARN")) return 1;
  return s === "FAULT" || s === "ERROR" ? 2 : 0;
}

/** The server sends newest last; the table shows newest first. */
function filterEvents(events, minRank) {
  return events.filter((e) => eventRank(e.severity) >= minRank).reverse();
}

/** Signal ids: "di:0".."di:63", "dq:..", "ai:0".."ai:7", "aq:..", "jitter", "exec", "fault". */
function signalInfo(id) {
  const [kind, n] = String(id).split(":");
  const index = Number(n);
  if (KINDS[kind] && kind !== "encoders" && /^\d+$/.test(n || "") && index < KINDS[kind].count) {
    return { id, kind, index, digital: KINDS[kind].bits, label: "%" + pointAddress(kind, index) };
  }
  const other = { jitter: "Wakeup jitter (\u00b5s)", exec: "Execution time (\u00b5s)", fault: "Fault code" };
  if (Object.prototype.hasOwnProperty.call(other, id)) return { id, kind: id, digital: false, label: other[id] };
  return null;
}

function allSignalIds() {
  const ids = [];
  for (const kind of ["di", "dq", "ai", "aq"]) {
    for (let i = 0; i < KINDS[kind].count; i++) ids.push(`${kind}:${i}`);
  }
  return ids.concat("jitter", "exec", "fault");
}

function signalValue(sample, id) {
  const s = signalInfo(id);
  if (!s) return null;
  if (s.kind === "di" || s.kind === "dq") return bitOf(sample[s.kind], s.index);
  if (s.kind === "ai" || s.kind === "aq") return sample[s.kind][s.index];
  return sample[{ jitter: "wakeup_jitter_us", exec: "exec_us", fault: "fault_code" }[s.kind]];
}

/** Signals that change in the samples, or a few basic ones when nothing does. */
function defaultSignals(samples) {
  const changing = allSignalIds()
    .filter((id) => !["jitter", "exec", "fault"].includes(id))
    .filter((id) => samples.some((s) => signalValue(s, id) !== signalValue(samples[0], id)));
  return changing.length ? changing.slice(0, 6) : ["di:0", "dq:0", "exec"];
}

/** Vertical range of one lane; never of zero height. */
function laneRange(values, digital) {
  if (digital) return [0, 1];
  let min = Infinity;
  let max = -Infinity;
  for (const v of values) {
    if (typeof v !== "number") continue;
    if (v < min) min = v;
    if (v > max) max = v;
  }
  if (min > max) return [0, 1];
  return min === max ? [min - 1, max + 1] : [min, max];
}

/** Position 0..1 of a cycle in the sampled span, or null when outside it. */
function cyclePosition(samples, cycle) {
  if (cycle === null || cycle === undefined || !samples.length) return null;
  const first = samples[0].cycle;
  const last = samples[samples.length - 1].cycle;
  if (cycle < first || cycle > last) return null;
  return last === first ? 0 : (cycle - first) / (last - first);
}

/** Links structured folders/blocks of ST code into one valid ST program. */
function linkProgramBlocks(folders) {
  const vars = new Map();
  const varLines = [];
  const bodies = [];

  for (const folder of folders || []) {
    for (const block of folder.blocks || []) {
      const lines = String(block.code || "").split(/\r?\n/);
      let inVar = false;
      const bodyLines = [];
      for (const raw of lines) {
        const trimmed = raw.trim();
        const codeOnly = trimmed.split("//")[0].trim();
        if (!inVar && /^VAR$/i.test(codeOnly)) { inVar = true; continue; }
        if (inVar && /^END_VAR$/i.test(codeOnly)) { inVar = false; continue; }
        if (inVar) {
          if (!codeOnly) continue;
          const m = codeOnly.match(/^([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([A-Za-z_][A-Za-z0-9_]*)\s*;?$/);
          if (m) {
            const key = m[1].toLowerCase();
            const ty = m[2].toUpperCase();
            if (vars.has(key)) {
              if (vars.get(key) !== ty) {
                return { ok: false, error: `Conflicting type for variable '${m[1]}' (${vars.get(key)} vs ${ty}) in ${folder.name}/${block.name}` };
              }
            } else {
              vars.set(key, ty);
              varLines.push(`    ${m[1]} : ${ty};`);
            }
          } else {
            varLines.push("    " + trimmed);
          }
        } else {
          bodyLines.push(raw);
        }
      }
      const joined = bodyLines.join("\n").trim();
      if (joined) {
        bodies.push(`// === ${folder.name} / ${block.name} ===\n${joined}`);
      }
    }
  }

  const parts = ["// Linked ST program generated from Workbench folder tree"];
  if (varLines.length) parts.push("VAR\n" + varLines.join("\n") + "\nEND_VAR");
  if (bodies.length) parts.push(bodies.join("\n\n"));
  return { ok: true, source: parts.join("\n\n") + "\n", blockCount: bodies.length };
}

/** Extracts boolean/assignment rungs and FB/timer calls from IEC 61131-3 ST code for the Ladder view. */
function extractLadderNetworks(code) {
  const nets = [];
  const lines = String(code || "").split(/\r?\n/);
  let curCond = null;
  let inElse = false;
  for (let i = 0; i < lines.length; i++) {
    const clean = lines[i].split("//")[0].trim();
    if (!clean) continue;
    const ifM = clean.match(/^(?:IF|ELSIF)\s+(.+?)\s+THEN$/i);
    if (ifM) { curCond = ifM[1].trim(); inElse = false; continue; }
    if (/^ELSE$/i.test(clean)) { inElse = true; continue; }
    if (/^END_IF;?$/i.test(clean)) { curCond = null; inElse = false; continue; }

    const contacts = [];
    if (curCond) {
      for (const p of curCond.split(/\bAND\b/i)) {
        const t = p.trim().replace(/^\(|\)$/g, "");
        if (!t) continue;
        const neg = /^NOT\s+/i.test(t);
        const sym = neg ? t.replace(/^NOT\s+/i, "").trim() : t;
        contacts.push({ sym, nc: inElse ? !neg : neg });
      }
    }

    const fbCall = clean.match(/^([A-Za-z_][A-Za-z0-9_.]*)\s*\((.*)\)\s*;?$/);
    if (fbCall && !/^(IF|ELSIF|CASE|WHILE|FOR|RETURN|EXIT)$/i.test(fbCall[1])) {
      nets.push({ line: i + 1, kind: "fb", contacts, target: fbCall[1], args: fbCall[2].trim() });
      continue;
    }

    const asg = clean.match(/^([%A-Za-z_][A-Za-z0-9_.\[\],]*)\s*:=\s*(.+?);?$/);
    if (asg) {
      nets.push({ line: i + 1, kind: "coil", contacts, target: asg[1], rhs: asg[2].trim() });
    }
  }
  return nets;
}

/** Finds every Read, Write, Tag, Alarm, Watch, and HMI reference to a symbol or %I/%Q address. */
function buildCrossReference(symbol, { folders, tags, alarms, watchTables, hmiScreens }) {
  const query = String(symbol || "").trim();
  if (!query) return [];
  const normQ = query.startsWith("%") ? "%" + normAddress(query) : query.toLowerCase();
  const escaped = query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const wordRe = new RegExp(`(^|[^A-Za-z0-9_%.])${escaped}(?=$|[^A-Za-z0-9_.])`, "i");
  const refs = [];

  for (const folder of folders || []) {
    for (const blk of folder.blocks || []) {
      const lines = String(blk.code || "").split(/\r?\n/);
      lines.forEach((raw, idx) => {
        const code = raw.split("//")[0];
        if (!wordRe.test(code)) return;
        const asg = code.match(/^\s*([%A-Za-z_][A-Za-z0-9_.\[\],]*)\s*:=/);
        const isWrite = Boolean(asg && asg[1].toLowerCase() === normQ.toLowerCase());
        refs.push({
          where: "Program",
          location: `${folder.name} / ${blk.name} : L${idx + 1}`,
          access: isWrite ? "Write" : "Read",
          context: raw.trim(),
          jump: { page: "program", blockId: blk.id },
        });
      });
    }
  }

  for (const t of tags || []) {
    const matchName = String(t.name || "").toLowerCase() === normQ.toLowerCase();
    const matchAddr = t.address && ("%" + normAddress(t.address)).toLowerCase() === normQ.toLowerCase();
    if (matchName || matchAddr) {
      refs.push({
        where: "PLC Tag",
        location: `${t.name} (${t.address || "unmapped"})`,
        access: t.safety ? "Safety Tag" : "Tag",
        context: t.comment || `${t.type}`,
        jump: { page: "tags", filter: t.name },
      });
    }
  }

  for (const a of alarms || []) {
    const trig = String(a.trigger || "").trim();
    const matchTrig = trig.toLowerCase() === normQ.toLowerCase() || (trig.startsWith("%") && ("%" + normAddress(trig)).toLowerCase() === normQ.toLowerCase());
    if (matchTrig) {
      refs.push({
        where: "PLC Alarm",
        location: `Alarm #${a.id} (${a.area || "General"})`,
        access: "Trigger",
        context: a.text || "",
        jump: { page: "alarms" },
      });
    }
  }

  (watchTables || []).forEach((wt, idx) => {
    for (const it of wt.items || []) {
      const refStr = it.kind === "io" ? "%" + normAddress(it.ref) : String(it.ref || "");
      if (refStr.toLowerCase() === normQ.toLowerCase()) {
        refs.push({
          where: "Watch Table",
          location: wt.name,
          access: "Monitor",
          context: refStr,
          jump: { page: "watch", watchIdx: idx },
        });
      }
    }
  });

  (hmiScreens || []).forEach((scr, idx) => {
    for (const w of scr.widgets || []) {
      const bind = String(w.bind || "").trim();
      const matchBind = bind.toLowerCase() === normQ.toLowerCase() || (bind.startsWith("%") && ("%" + normAddress(bind)).toLowerCase() === normQ.toLowerCase());
      if (matchBind) {
        const isWrite = w.type === "button" || w.type === "toggle" || w.type === "input";
        refs.push({
          where: "HMI_1",
          location: `${scr.name} / ${w.label || w.type}`,
          access: isWrite ? "Read / Write" : "Display",
          context: `${w.type} bound to ${bind}`,
          jump: { page: "hmi", hmiIdx: idx, widgetId: w.id },
        });
      }
    }
  });

  return refs;
}

const RACK_COUPLERS = new Set(["EK1100", "EK1101", "EK1101-0080", "EK1110", "EK1122", "EK1521", "EK1541"]);
const RACK_TERMINALS = {
  EL1002: { di: 1 }, EL1004: { di: 1 }, EL1008: { di: 1 }, EL1012: { di: 1 }, EL1014: { di: 1 }, EL1018: { di: 1 },
  EL1809: { di: 2 }, EL1819: { di: 2 },
  EL2002: { dq: 1 }, EL2004: { dq: 1 }, EL2008: { dq: 1 }, EL2022: { dq: 1 }, EL2024: { dq: 1 },
  EL2809: { dq: 2 },
  EL3002: { ai: 2 }, EL3052: { ai: 2 }, EL3062: { ai: 2 }, EL3102: { ai: 2 }, EL3202: { ai: 2 },
  EL3004: { ai: 4 }, EL3054: { ai: 4 }, EL3064: { ai: 4 }, EL3104: { ai: 4 }, EL3204: { ai: 4 },
  EL3008: { ai: 8 }, EL3058: { ai: 8 }, EL3068: { ai: 8 },
  EL4002: { aq: 2 }, EL4032: { aq: 2 }, EL4102: { aq: 2 },
  EL4004: { aq: 4 }, EL4034: { aq: 4 }, EL4104: { aq: 4 },
  EL4008: { aq: 8 }, EL4038: { aq: 8 },
  EL5001: { enc: 1 }, EL5101: { enc: 1 },
};

/** Validates hardware rack slots against plc_project::rack and plc_runtime::rack rules. */
function validateHardwareRack(plc, slots) {
  const problems = [];
  const used = { di: 0, dq: 0, ai: 0, aq: 0, enc: 0, drives: 0 };
  if (!slots || !slots.length) {
    return { ok: false, problems: [{ slot: 0, message: "Rack has no slots. Slot 0 must be the CPU." }], used };
  }
  let hasEthercat = false;
  let modbusSlot = null;

  slots.forEach((s, idx) => {
    const slotNum = s.slot !== undefined ? Number(s.slot) : idx;
    if (slotNum !== idx) {
      problems.push({ slot: idx, message: `Slot ${slotNum}: slot numbers must be contiguous starting at 0 (expected ${idx}).` });
    }
    if (idx === 0) return; // Slot 0 is CPU
    const name = String(s.module || "").trim();
    const upper = name.toUpperCase();
    if (!name) {
      problems.push({ slot: idx, message: `Slot ${idx}: module name is empty.` });
      return;
    }
    const words = upper.split(/[^A-Z0-9]+/);
    if (words.some((w) => ["EK19", "EL19", "EL29", "EL69"].some((p) => w.startsWith(p)))) {
      problems.push({ slot: idx, message: `Slot ${idx} (${name}): safety terminals (TwinSAFE/FSoE) are refused. Use an external certified safety relay.` });
      return;
    }
    if (upper.includes("MODBUS")) {
      if (modbusSlot !== null) {
        problems.push({ slot: idx, message: `Slot ${idx} (${name}): only one Modbus TCP device is supported (already on slot ${modbusSlot}).` });
      }
      modbusSlot = idx;
      const addr = String(s.address_range || "").trim();
      if (!/^\d{1,3}(\.\d{1,3}){3}:\d{1,5}$/.test(addr)) {
        problems.push({ slot: idx, message: `Slot ${idx} (${name}): address_range "${addr}" must be IP:PORT (e.g. 192.168.1.50:502).` });
      }
      return;
    }
    hasEthercat = true;
    if (RACK_COUPLERS.has(upper)) return;
    if (upper.startsWith("CIA402")) {
      used.drives++;
      if (used.drives > 2) problems.push({ slot: idx, message: `Slot ${idx} (${name}): exceeds max 2 motion drives.` });
      return;
    }
    const base = upper.includes("-") && /^\d+$/.test(upper.split("-")[1]) ? upper.split("-")[0] : upper;
    const spec = RACK_TERMINALS[upper] || (RACK_TERMINALS[base] && !RACK_TERMINALS[base].ai && !RACK_TERMINALS[base].aq && !RACK_TERMINALS[base].enc ? RACK_TERMINALS[base] : null);
    if (!spec) {
      problems.push({ slot: idx, message: `Slot ${idx} (${name}): unknown module (ignoring it would shift downstream I/O addresses).` });
      return;
    }
    if (spec.di) { used.di += spec.di; if (used.di > 8) problems.push({ slot: idx, message: `Slot ${idx} (${name}): exceeds 8 digital input bytes (${used.di} used).` }); }
    if (spec.dq) { used.dq += spec.dq; if (used.dq > 8) problems.push({ slot: idx, message: `Slot ${idx} (${name}): exceeds 8 digital output bytes (${used.dq} used).` }); }
    if (spec.ai) { used.ai += spec.ai; if (used.ai > 8) problems.push({ slot: idx, message: `Slot ${idx} (${name}): exceeds 8 analog input channels (${used.ai} used).` }); }
    if (spec.aq) { used.aq += spec.aq; if (used.aq > 8) problems.push({ slot: idx, message: `Slot ${idx} (${name}): exceeds 8 analog output channels (${used.aq} used).` }); }
    if (spec.enc) { used.enc += spec.enc; if (used.enc > 4) problems.push({ slot: idx, message: `Slot ${idx} (${name}): exceeds 4 encoder channels (${used.enc} used).` }); }
  });

  if (plc && plc.fieldbus === "ethercat") {
    if (modbusSlot !== null) problems.push({ slot: modbusSlot, message: `Slot ${modbusSlot}: Modbus device cannot be used when fieldbus is ethercat.` });
    if (!String(plc.interface || "").trim()) problems.push({ slot: 0, message: "Slot 0 (CPU): EtherCAT fieldbus requires a NIC interface name (e.g. enp2s0)." });
  } else if (plc && plc.fieldbus === "modbus") {
    if (hasEthercat) problems.push({ slot: 0, message: "Fieldbus is modbus, but rack contains EtherCAT modules." });
    if (modbusSlot === null) problems.push({ slot: 0, message: "Fieldbus is modbus, but no Modbus TCP coupler is in the rack." });
  }

  return { ok: problems.length === 0, problems, used };
}

/** Line-by-line LCS diff for Online vs Offline ST comparison. */
function diffLines(oldText, newText) {
  const a = String(oldText || "").split(/\r?\n/);
  const b = String(newText || "").split(/\r?\n/);
  const n = a.length;
  const m = b.length;
  const dp = Array.from({ length: n + 1 }, () => new Int32Array(m + 1));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const out = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      out.push({ type: "eq", oldLine: i + 1, newLine: j + 1, text: a[i] });
      i++;
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      out.push({ type: "del", oldLine: i + 1, newLine: null, text: a[i] });
      i++;
    } else {
      out.push({ type: "add", oldLine: null, newLine: j + 1, text: b[j] });
      j++;
    }
  }
  while (i < n) { out.push({ type: "del", oldLine: i + 1, newLine: null, text: a[i] }); i++; }
  while (j < m) { out.push({ type: "add", oldLine: null, newLine: j + 1, text: b[j] }); j++; }
  return out;
}

/** Summarizes Safety and physical I/O impact of an ST diff (for AI agent review). */
function analyzeDiffImpact(ops, tags) {
  const safetyAddrs = new Set(["IX0.0"]);
  const safetyNames = new Set();
  for (const t of tags || []) {
    if (t.safety) {
      safetyAddrs.add(normAddress(t.address));
      safetyNames.add(String(t.name).toLowerCase());
    }
  }
  const outputs = new Set();
  const safety = new Set();
  let added = 0;
  let removed = 0;
  for (const op of ops || []) {
    if (op.type === "eq") continue;
    if (op.type === "add") added++;
    if (op.type === "del") removed++;
    const code = String(op.text).split("//")[0];
    for (const m of code.match(/%[A-Za-z0-9_.]+/g) || []) {
      const addr = normAddress(m);
      if (addr.startsWith("QX") || addr.startsWith("QW")) outputs.add("%" + addr);
      if (safetyAddrs.has(addr)) safety.add("%" + addr);
    }
    for (const w of code.match(/\b[A-Za-z_][A-Za-z0-9_]*\b/g) || []) {
      if (safetyNames.has(w.toLowerCase()) || /safety|estop/i.test(w)) safety.add(w);
    }
  }
  return { added, removed, outputsTouched: [...outputs], safetyTouched: [...safety] };
}

/** Infers TIA block kind (OB, FB, FC, DB) from explicit kind or block name. */
function inferBlockKind(block) {
  if (block && ["OB", "FB", "FC", "DB"].includes(String(block.kind || "").toUpperCase())) {
    return String(block.kind).toUpperCase();
  }
  const m = String((block && block.name) || "").match(/\[(OB|FB|FC|DB)\d*\]/i);
  return m ? m[1].toUpperCase() : "FC";
}

/** Parses VAR ... END_VAR variable declarations from a Data Block (DB). */
function parseDbDeclarations(code) {
  const decls = [];
  const lines = String(code || "").split(/\r?\n/);
  let inVar = false;
  for (const raw of lines) {
    const cmtIdx = raw.indexOf("//");
    const codeOnly = (cmtIdx >= 0 ? raw.slice(0, cmtIdx) : raw).trim();
    const comment = cmtIdx >= 0 ? raw.slice(cmtIdx + 2).trim() : "";
    if (!inVar && /^VAR$/i.test(codeOnly)) { inVar = true; continue; }
    if (inVar && /^END_VAR$/i.test(codeOnly)) { inVar = false; continue; }
    if (!inVar || !codeOnly) continue;
    const m = codeOnly.match(/^([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?::=\s*([^;]+))?;?$/);
    if (m) {
      decls.push({ name: m[1], type: m[2].toUpperCase(), initial: m[3] ? m[3].trim() : "", comment });
    }
  }
  return decls;
}

// ---------------------------------------------------------------- IDE application

function main() {
  const $ = (id) => document.getElementById(id);

  const DEFAULT_FOLDERS = [
    {
      id: "f-safety",
      name: "01_Safety",
      open: true,
      blocks: [
        {
          id: "b-fc1",
          kind: "FC",
          name: "Safety_Interlocks [FC1]",
          code: [
            "// External safety relay status check",
            "SafetyOk := %IX0.0;",
            "IF NOT SafetyOk THEN",
            "    %QX0.0 := FALSE;",
            "END_IF;",
          ].join("\n"),
        },
        {
          id: "b-db1",
          kind: "DB",
          name: "Safety_Data [DB1]",
          code: [
            "// Safety interlock data block",
            "VAR",
            "    SafetyOk : BOOL; // External safety relay OK",
            "END_VAR",
          ].join("\n"),
        },
      ],
    },
    {
      id: "f-main",
      name: "02_Main",
      open: true,
      blocks: [
        {
          id: "b-ob1",
          kind: "OB",
          name: "Main [OB1]",
          code: [
            "// Main cyclic program logic",
            "IF SafetyOk THEN",
            "    Running := TRUE;",
            "    Counter := Counter + 1;",
            "ELSE",
            "    Running := FALSE;",
            "END_IF;",
          ].join("\n"),
        },
        {
          id: "b-db2",
          kind: "DB",
          name: "Process_Data [DB2]",
          code: [
            "// Main process state data block",
            "VAR",
            "    Running : BOOL; // Cycle active",
            "    Counter : INT;  // Scan cycle counter",
            "END_VAR",
          ].join("\n"),
        },
      ],
    },
    {
      id: "f-out",
      name: "03_Outputs",
      open: true,
      blocks: [
        {
          id: "b-fb1",
          kind: "FB",
          name: "Output_Control [FB1]",
          code: [
            "// Energize process outputs when Running",
            "IF Running THEN",
            "    %QX0.0 := TRUE;",
            "END_IF;",
          ].join("\n"),
        },
      ],
    },
  ];

  function loadProgramTree() {
    try {
      const parsed = JSON.parse(stored("plc_program_tree_v2"));
      if (Array.isArray(parsed) && parsed.length) {
        for (const f of parsed) {
          for (const b of f.blocks || []) b.kind = inferBlockKind(b);
        }
        return parsed;
      }
    } catch { /* fallback to default */ }
    return JSON.parse(JSON.stringify(DEFAULT_FOLDERS));
  }

  function saveProgramTree() {
    store("plc_program_tree_v2", JSON.stringify(state.programFolders));
  }

  function findBlock(blockId) {
    for (const f of state.programFolders) {
      for (const b of f.blocks) {
        if (b.id === blockId) return { folder: f, block: b };
      }
    }
    const f0 = state.programFolders[0];
    return f0 && f0.blocks[0] ? { folder: f0, block: f0.blocks[0] } : null;
  }

  const DEFAULT_HMI_SCREENS = [
    {
      id: "scr-main",
      name: "Main_Overview",
      widgets: [
        { id: "w-hdr1", type: "label", label: "System Status & Controls", bind: "", action: "", x: 1, y: 1, w: 12, h: 1, min: 0, max: 100, unit: "", confirm: false },
        { id: "w-l1", type: "light", label: "Safety OK", bind: "%IX0.0", action: "", x: 1, y: 2, w: 3, h: 2, min: 0, max: 100, unit: "", confirm: false },
        { id: "w-l2", type: "light", label: "Process Output Q0.0", bind: "%QX0.0", action: "", x: 4, y: 2, w: 3, h: 2, min: 0, max: 100, unit: "", confirm: false },
        { id: "w-d1", type: "display", label: "Analog Input 0", bind: "%IW64", action: "", x: 7, y: 2, w: 3, h: 2, min: 0, max: 32767, unit: "cnt", confirm: false },
        { id: "w-d2", type: "display", label: "Encoder 0", bind: "%ID80", action: "", x: 10, y: 2, w: 3, h: 2, min: 0, max: 10000, unit: "pls", confirm: false },
        { id: "w-b1", type: "button", label: "Start CPU", bind: "", action: "cmd:start", x: 1, y: 4, w: 3, h: 2, min: 0, max: 100, unit: "", confirm: false },
        { id: "w-b2", type: "button", label: "Stop CPU", bind: "", action: "cmd:stop", x: 4, y: 4, w: 3, h: 2, min: 0, max: 100, unit: "", confirm: true },
        { id: "w-g1", type: "gauge", label: "Analog Channel 0", bind: "%IW64", action: "", x: 7, y: 4, w: 6, h: 2, min: 0, max: 32767, unit: "", confirm: false },
        { id: "w-a1", type: "alarms", label: "Active PLC Alarms", bind: "", action: "", x: 1, y: 6, w: 12, h: 3, min: 0, max: 100, unit: "", confirm: false },
      ],
    },
    {
      id: "scr-manual",
      name: "Manual_Control",
      widgets: [
        { id: "w-mh1", type: "label", label: "Manual Jog & Setpoints", bind: "", action: "", x: 1, y: 1, w: 12, h: 1, min: 0, max: 100, unit: "", confirm: false },
        { id: "w-mt1", type: "toggle", label: "Force Output %QX0.0", bind: "%QX0.0", action: "toggle", x: 1, y: 2, w: 4, h: 2, min: 0, max: 100, unit: "", confirm: false },
        { id: "w-mi1", type: "input", label: "Setpoint Variable", bind: "Main.Setpoint", action: "", x: 5, y: 2, w: 4, h: 2, min: 0, max: 1000, unit: "", confirm: false },
        { id: "w-mb1", type: "button", label: "Reset Fault", bind: "", action: "cmd:reset", x: 9, y: 2, w: 4, h: 2, min: 0, max: 100, unit: "", confirm: false },
      ],
    },
  ];

  const HMI_TOOLBOX = [
    { type: "light", title: "Pilot Light", desc: "BOOL indicator lamp", w: 3, h: 2, bind: "%IX0.0", action: "" },
    { type: "button", title: "Push Button", desc: "Write value or CPU cmd", w: 3, h: 2, bind: "", action: "cmd:start" },
    { type: "toggle", title: "Toggle Switch", desc: "Toggle BOOL var or I/O", w: 4, h: 2, bind: "%QX0.0", action: "toggle" },
    { type: "display", title: "Numeric Display", desc: "Live readout with unit", w: 3, h: 2, bind: "%IW64", action: "" },
    { type: "input", title: "Setpoint Input", desc: "Write INT/REAL to PLC", w: 4, h: 2, bind: "Main.Setpoint", action: "" },
    { type: "gauge", title: "Bar Gauge", desc: "Analog progress bar", w: 6, h: 2, bind: "%IW64", action: "" },
    { type: "alarms", title: "Alarm List", desc: "Live PLC alarms feed", w: 12, h: 3, bind: "", action: "" },
    { type: "label", title: "Section Header", desc: "Static title divider", w: 12, h: 1, bind: "", action: "" },
  ];

  function loadHmiScreens() {
    try {
      const parsed = JSON.parse(stored("plc_hmi_screens_v2"));
      if (Array.isArray(parsed) && parsed.length) return parsed;
    } catch { /* fallback */ }
    return JSON.parse(JSON.stringify(DEFAULT_HMI_SCREENS));
  }

  function saveHmiScreens() {
    store("plc_hmi_screens_v2", JSON.stringify(state.hmiScreens));
  }

  const DEFAULT_ALARM_CONFIG = {
    classes: [
      { id: "error", name: "Errors", severity: "FAULT", ack_required: true },
      { id: "warning", name: "Warnings", severity: "WARN", ack_required: false },
      { id: "info", name: "Operator info", severity: "INFO", ack_required: false },
    ],
    alarms: [
      {
        id: 1001,
        kind: "discrete",
        class: "error",
        trigger: "%IX0.7",
        when: true,
        operator: "==",
        limit: 0,
        deadband: 0,
        area: "Safety",
        text: "Emergency stop circuit open \u2014 check safety relay K1 and reset",
      },
      {
        id: 1002,
        kind: "discrete",
        class: "warning",
        trigger: "%IX0.6",
        when: true,
        operator: "==",
        limit: 0,
        deadband: 0,
        area: "Drives",
        text: "Drive thermal warning active \u2014 check cabinet cooling fan",
      },
      {
        id: 2001,
        kind: "analog",
        class: "warning",
        trigger: "%IW64",
        when: true,
        operator: ">",
        limit: 25000,
        deadband: 500,
        area: "Analog",
        text: "Analog input %IW64 exceeded high warning limit (25000)",
      },
    ],
  };

  function loadAlarmConfig() {
    try {
      const parsed = JSON.parse(stored("plc_alarms_v2"));
      if (parsed && Array.isArray(parsed.classes) && Array.isArray(parsed.alarms)) return parsed;
    } catch { /* fallback */ }
    return JSON.parse(JSON.stringify(DEFAULT_ALARM_CONFIG));
  }

  function saveAlarmConfig() {
    store("plc_alarms_v2", JSON.stringify(state.alarmConfig));
  }

  const state = {
    online: null,
    pollEnabled: true,
    monitor: true,
    status: null,
    lastOk: null,
    page: null,
    view: null,
    openTabs: ["overview", "program", "variables", "io", "hardware"],
    revision: 0,
    busy: false,
    timer: 0,
    filters: { variables: "", tags: "", io: "", ioKind: "di", events: 0 },
    signals: loadSignals(),
    selectedSlot: 0,
    hwPropsCollapsed: false,
    hwSideCollapsed: false,
    hwDraft: null,
    hwPlc: { name: "PLC_1", model: "Linux PREEMPT_RT Soft-PLC (x86_64)", scan_period_us: 1000, fieldbus: "ethercat", interface: "enp2s0", dc_sync0: false },
    hwDirty: false,
    hwCatFilter: "",
    drawerOpen: false,
    drawerTab: "events",
    consoleLogs: [],
    lastEvents: [],
    lastVariables: [],
    lastTags: [],
    lastIo: null,
    simOpen: false,
    simBits: [0, 0, 0, 0, 0, 0, 0, 0],
    simAi0: 0,
    simEnc0: 0,
    programFolders: loadProgramTree(),
    onlineFoldersSnapshot: null,
    onlineBaselineSource: "",
    onlineBaselineCrc: null,
    activeBlockId: "b-ob1",
    stViewMode: "edit", // "edit" | "ladder" | "compare" | "db-data" | "linked"
    stLiveMonitor: false,
    stErrorLine: null,
    stStatus: { kind: "", text: "" },
    watchTables: loadWatchTables(),
    activeWatchIdx: 0,
    tagsDraft: null,
    tagsDirty: false,
    hmiScreens: loadHmiScreens(),
    activeHmiIdx: 0,
    selectedWidgetId: null,
    hmiMode: "design", // "design" | "live"
    hmiPropsCollapsed: false,
    hmiSideCollapsed: false,
    kioskOpen: false,
    kioskUpdater: null,
    rightCollapsed: false,
    rightTab: "online", // "online" | "context" | "settings"
    hasContextCard: false,
    contextTitle: "Catalog",
    addModalKind: "FC",
    alarmConfig: loadAlarmConfig(),
    alarmTab: "active", // "active" | "discrete" | "analog" | "classes"
    alarmRuntime: new Map(), // id -> { active, acked, since_ms, since_cycle, liveText }
    activeAlarms: [],
    runtimeAlarmsMode: null,
    varsOffset: 0,
    varsLimit: 200,
    varsTotal: 0,
    varsPrefix: "",
    staleValues: false,
    pendingPlan: null, // { fileName, bytes, report }
  };

  function captureOnlineBaseline(crc) {
    const linked = linkProgramBlocks(state.programFolders);
    state.onlineFoldersSnapshot = JSON.parse(JSON.stringify(state.programFolders));
    state.onlineBaselineSource = linked.ok ? linked.source : "";
    if (crc !== undefined && crc !== null) state.onlineBaselineCrc = crc;
  }
  captureOnlineBaseline(null);

  function updateSyncBadge() {
    const linked = linkProgramBlocks(state.programFolders);
    const curSource = linked.ok ? linked.source : "";
    const localChanged = curSource !== state.onlineBaselineSource;
    const plcCrc = state.status && state.status.program ? state.status.program.crc : null;
    const remoteChanged = state.onlineBaselineCrc !== null && plcCrc !== null && plcCrc !== state.onlineBaselineCrc;
    const btn = $("btnSync");
    const treeDot = $("treeSyncDot");
    if (!btn) return;
    if (remoteChanged) {
      setClass(btn, "sync-link is-diff");
      setText($("syncDot"), "\u25d0");
      setText($("syncLabel"), "PLC changed \u2014 Compare");
      if (treeDot) { setClass(treeDot, "tree-sync diff"); setText(treeDot, "\u25d0"); }
    } else if (localChanged) {
      setClass(btn, "sync-link is-diff");
      setText($("syncDot"), "\u25d0");
      setText($("syncLabel"), "Code differs \u2014 Compare");
      if (treeDot) { setClass(treeDot, "tree-sync diff"); setText(treeDot, "\u25d0"); }
    } else {
      setClass(btn, "sync-link");
      setText($("syncDot"), "\u25cf");
      setText($("syncLabel"), "Code in sync");
      if (treeDot) { setClass(treeDot, "tree-sync ok"); setText(treeDot, "\u25cf"); }
    }
  }

  function loadWatchTables() {
    try {
      const parsed = JSON.parse(stored("plc_watch_tables_v2"));
      if (Array.isArray(parsed) && parsed.length) return parsed;
    } catch { /* fallback */ }
    return [{ name: "Watch_table_1", items: [{ kind: "io", ref: "IX0.0" }, { kind: "io", ref: "QX0.0" }, { kind: "io", ref: "IW64" }, { kind: "io", ref: "ID80" }] }];
  }

  function saveWatchTables() {
    store("plc_watch_tables_v2", JSON.stringify(state.watchTables));
  }

  // ---------- storage

  function stored(key) {
    try { return localStorage.getItem(key); } catch { return null; }
  }
  function store(key, value) {
    try { localStorage.setItem(key, value); } catch { /* ignore private mode */ }
  }
  function loadSignals() {
    try {
      const list = JSON.parse(stored("plc_trace_signals"));
      return Array.isArray(list) ? list.filter(signalInfo) : null;
    } catch {
      return null;
    }
  }

  // ---------- safe DOM helpers (never builds HTML from strings)

  function el(tag, attrs, ...children) {
    const node = document.createElement(tag);
    for (const [name, value] of Object.entries(attrs || {})) {
      if (name.startsWith("on")) node.addEventListener(name.slice(2), value);
      else if (value !== false && value !== null && value !== undefined) node.setAttribute(name, value);
    }
    for (const child of children) {
      if (child !== null && child !== undefined) node.append(child instanceof Node ? child : String(child));
    }
    return node;
  }
  function setText(node, value) {
    if (!node) return;
    const text = String(value);
    if (node.textContent !== text) node.textContent = text;
  }
  function setAttr(node, name, value) {
    if (!node) return;
    if (node.getAttribute(name) !== String(value)) node.setAttribute(name, value);
  }
  function setClass(node, value) {
    if (!node) return;
    if (node.className !== value) node.className = value;
  }

  function keyed(container) {
    const rows = new Map();
    return function (items, keyOf, create, update) {
      const wanted = new Map(items.map((item) => [keyOf(item), item]));
      for (const [key, row] of rows) {
        if (!wanted.has(key)) {
          row.node.remove();
          rows.delete(key);
        }
      }
      let index = 0;
      for (const [key, item] of wanted) {
        let row = rows.get(key);
        if (!row) {
          row = create(item);
          rows.set(key, row);
        }
        update(row, item);
        const at = container.children[index] || null;
        if (at !== row.node) container.insertBefore(row.node, at);
        index++;
      }
    };
  }

  function table(caption, headings) {
    const body = el("tbody");
    const node = el(
      "table",
      { "aria-label": caption },
      el("thead", null, el("tr", null, ...headings.map((h) => el("th", { scope: "col" }, h)))),
      body,
    );
    return { node, body };
  }

  function addLog(message) {
    const stamp = new Date().toTimeString().slice(0, 8);
    state.consoleLogs.unshift(`[${stamp}] ${message}`);
    if (state.consoleLogs.length > 80) state.consoleLogs.length = 80;
    setText($("drawerHint"), message);
    if (state.drawerOpen && state.drawerTab === "console") renderDrawer();
  }

  // ---------- server

  class Offline extends Error {}

  async function request(method, path, body) {
    const abort = new AbortController();
    const timeout = setTimeout(() => abort.abort(), 3000);
    let response;
    let text;
    try {
      response = await fetch(path, {
        method,
        cache: "no-store",
        signal: abort.signal,
        headers: body === undefined ? undefined : { "Content-Type": "application/json" },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      text = await response.text();
    } catch {
      throw new Offline("No connection to the PLC.");
    } finally {
      clearTimeout(timeout);
    }
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch { data = undefined; }
    if (!response.ok) {
      const plain = text.trim().slice(0, 240);
      const err = new Error((data && data.error) || plain || `HTTP ${response.status} ${response.statusText}`);
      err.status = response.status;
      throw err;
    }
    if (method === "GET" && (data === undefined || data === null)) {
      throw new Error(`The answer from ${path} is not JSON.`);
    }
    return data;
  }

  function showError(text) {
    $("errorBanner").hidden = !text;
    setText($("errorText"), text || "");
    if (text) addLog("ERROR: " + text);
  }

  async function send(method, path, body, logNote) {
    state.revision++;
    let ok = false;
    try {
      await request(method, path, body);
      showError("");
      if (logNote) addLog(logNote);
      ok = true;
    } catch (e) {
      showError(e.message);
    }
    state.revision++;
    poll();
    return ok;
  }

  // ---------- polling

  function schedule(delay) {
    clearTimeout(state.timer);
    if (!state.pollEnabled) return;
    state.timer = setTimeout(poll, delay === undefined ? (document.hidden ? 2000 : 250) : delay);
  }

  async function poll() {
    if (!state.pollEnabled || state.busy) return;
    state.busy = true;
    clearTimeout(state.timer);
    const revision = state.revision;
    const view = state.view;
    const current = () => revision === state.revision;
    try {
      const status = await request("GET", "/api/status");
      setOnline(true);
      if (current()) showStatus(status);
      const data = {};
      let sawStale = false;
      const fetchSafe = async (key, path) => {
        try {
          data[key] = await request("GET", path);
        } catch (err) {
          if (err && err.status === 503 && (key === "variables" || key === "tags")) {
            sawStale = true;
            data[key] = key === "variables" ? { total: state.varsTotal, variables: state.lastVariables } : state.lastTags;
          } else if (err && err.status === 404 && key === "variables" && path.includes("prefix=")) {
            data[key] = { total: 0, variables: [] };
          } else {
            throw err;
          }
        }
      };
      if (view) {
        for (const [name, path] of Object.entries(view.paths())) {
          await fetchSafe(name, path);
        }
      }
      if (state.drawerOpen && state.drawerTab === "events" && !data.events) {
        await fetchSafe("events", "/api/events");
      }
      const needSimIo = status.fieldbus === "sim" && !state.rightCollapsed && state.rightTab === "online";
      if (needSimIo && !data.io) {
        await fetchSafe("io", "/api/io");
      }
      if (status.alarms_enabled && !data.alarms) {
        await fetchSafe("alarms", "/api/alarms");
        state.runtimeAlarmsMode = true;
      } else {
        state.runtimeAlarmsMode = false;
        if (!data.variables) await fetchSafe("variables", "/api/variables?limit=1000");
        if (!data.io) await fetchSafe("io", "/api/io");
      }
      if (state.kioskOpen) {
        if (!data.variables) await fetchSafe("variables", "/api/variables?limit=1000");
        if (!data.io) await fetchSafe("io", "/api/io");
        if (!data.events) await fetchSafe("events", "/api/events");
      }
      if (current()) {
        state.staleValues = sawStale;
        if (data.events) state.lastEvents = data.events;
        if (data.variables) {
          const ex = extractVariables(data.variables);
          state.lastVariables = ex.variables;
          state.varsTotal = ex.total;
          data.variables = ex.variables;
          data.variablesTotal = ex.total;
        }
        if (data.tags) state.lastTags = data.tags;
        if (data.io) state.lastIo = data.io;
        refreshPlcAlarms(data);
        if (view && state.monitor) view.update(data);
        if (state.kioskOpen && state.kioskUpdater) state.kioskUpdater.update(data);
        if (state.drawerOpen && state.drawerTab === "events") renderDrawer();
        if (status.fieldbus === "sim" && data.io) syncSimPanel(data.io);
        showPollError(sawStale ? "Scan did not answer in time (503) \u2014 showing previous values as stale; retrying..." : "");
      }
    } catch (e) {
      if (e instanceof Offline) setOnline(false);
      else {
        setOnline(true);
        showPollError(e.message);
      }
    } finally {
      state.busy = false;
      schedule(current() ? undefined : 0);
    }
  }

  function showPollError(text) {
    $("pollError").hidden = !text;
    setText($("pollError"), text ? "Could not read from the PLC: " + text : "");
  }

  function syncConnectionUi() {
    const connected = Boolean(state.online && state.pollEnabled);
    document.body.classList.toggle("is-connected", connected);
    document.body.classList.toggle("offline", state.online === false);
    document.body.classList.toggle("paused-online", !state.pollEnabled);
    $("btnOnline").classList.toggle("is-online", state.pollEnabled);
    setText($("onlineLabel"), state.pollEnabled ? "Go offline" : "Go online");
    setText($("connStatus"), !state.pollEnabled ? "Offline \u2014 Local editing" : state.online ? "Online \u2014 Live PLC" : "Connecting...");
    if (!state.pollEnabled) {
      setText($("stateBadge"), "PLC: Offline");
      setClass($("stateBadge"), "state state-offline");
      setText($("tpStateTitle"), "OFFLINE");
      setClass($("tpStateTitle"), "cpu-state-big");
      setText($("tpStateHint"), "Workstation is offline. Click 'Go online' in the top bar to monitor or control the CPU.");
      setClass($("ledRun"), "led");
      setClass($("ledFault"), "led");
      setClass($("ledForce"), "led");
      $("outputsBadge").hidden = true;
      $("outputsWarnBanner").hidden = true;
      $("offlineBanner").hidden = true;
      setText($("sbLink"), "Offline (local session)");
    }
  }

  function setOnline(online) {
    if (online) state.lastOk = new Date();
    if (online === state.online) return;
    state.online = online;
    syncConnectionUi();
    $("offlineBanner").hidden = Boolean(online || !state.pollEnabled);
    setText(
      $("offlineBanner"),
      online || !state.pollEnabled
        ? ""
        : "Lost connection to PLC at " + location.host + ". " +
            (state.lastOk ? `Last update at ${state.lastOk.toLocaleTimeString()}. ` : "") +
            "Retrying automatically...",
    );
    setText($("sbLink"), online ? "Connected: " + location.host : "Disconnected: " + location.host);
    if (!online && state.pollEnabled) {
      setText($("stateBadge"), "PLC: No connection");
      setClass($("stateBadge"), "state state-fault");
      setText($("tpStateTitle"), "NO CONNECTION");
      setClass($("tpStateTitle"), "cpu-state-big is-fault");
      setText($("tpStateHint"), "Cannot reach PLC runtime over HTTP. Verify the runtime is running.");
      $("outputsBadge").hidden = true;
      $("outputsWarnBanner").hidden = true;
      showCommands();
    }
  }

  function showStatus(status) {
    state.status = status;
    syncConnectionUi();
    setText($("projectName"), status.name);
    setAttr($("projectName"), "title", status.name);
    setText($("treeDeviceName"), status.name || "PLC_1");
    setText($("kioskPlcName"), status.name || "PLC_1");
    const title = `${status.name} \u2013 PLC Workbench`;
    if (document.title !== title) document.title = title;

    const symbols = { RUN: "\u25cf", STOP: "\u25a0", FAULT: "\u25b2", STARTING: "\u25cc" };
    const badgeTxt = `CPU: ${symbols[status.state] || ""} ${status.state}`;
    const badgeCls = "state state-" + String(status.state).toLowerCase();
    if (state.pollEnabled) {
      setText($("stateBadge"), badgeTxt);
      setClass($("stateBadge"), badgeCls);
    }
    setText($("kioskState"), badgeTxt);
    setClass($("kioskState"), badgeCls);

    const isStoppedOrFault = status.state === "STOP" || status.state === "FAULT";
    $("outputsBadge").hidden = !(state.pollEnabled && isStoppedOrFault && status.outputs_off);
    $("outputsWarnBanner").hidden = !(state.pollEnabled && isStoppedOrFault && !status.outputs_off);
    if (status.fault && !status.outputs_off) {
      setText($("outputsWarnText"), `FAULT ${status.fault.code}: ${status.fault.message}`);
    } else {
      setText($("outputsWarnText"), "Outputs off is not confirmed by all devices.");
    }

    const forces = Number(status.active_forces) || 0;
    $("forceBanner").hidden = forces === 0;
    setText($("forceText"), forces === 1 ? "1 I/O point is forced on the PLC." : `${forces} I/O points are forced on the PLC.`);

    // Right-pane S7-1500 CPU Operator Panel
    if (state.pollEnabled) {
      setClass($("ledRun"), "led" + (status.state === "RUN" ? " on-ok" : status.state === "STOP" ? " on-warn" : ""));
      setClass($("ledFault"), "led" + (status.state === "FAULT" ? " on-err" : ""));
      setClass($("ledForce"), "led" + (forces > 0 ? " on-warn" : ""));
      setText($("tpStateTitle"), status.state);
      const stCls = status.state === "RUN" ? " is-run" : status.state === "STOP" ? " is-stop" : status.state === "FAULT" ? " is-fault" : "";
      setClass($("tpStateTitle"), "cpu-state-big" + stCls);
      const hints = {
        RUN: "Cyclic scan active \u2014 physical outputs enabled.",
        STOP: status.outputs_off
          ? "Program halted \u2014 all outputs confirmed safe (OFF)."
          : "Program halted \u2014 awaiting output-off confirmation.",
        FAULT: status.fault
          ? `Fault ${status.fault.code}: ${status.fault.message}. Click MRES to reset.`
          : "Fault active \u2014 resolve cause and click MRES to reset to STOP.",
        STARTING: "Starting fieldbus and bringing devices online...",
      };
      setText($("tpStateHint"), hints[status.state] || "Connected to PLC.");
    }

    // Right-pane Cycle Time & Scan Load
    const period = Number(status.period_us) || 1000;
    const avgExec = Number(status.timing && status.timing.avg_exec_us) || 0;
    const maxExec = Number(status.timing && status.timing.max_exec_us) || 0;
    const p99Jit = Number(status.timing && status.timing.p99_jitter_us) || 0;
    const maxJit = Number(status.timing && status.timing.max_jitter_us) || 0;
    const pct = Math.min(100, Math.max(0, (avgExec / period) * 100));
    setText($("tpLoadLabel"), `${pct.toFixed(1)}% (${avgExec.toFixed(1)} / ${period} \u00b5s)`);
    if ($("tpLoadFill")) $("tpLoadFill").style.width = Math.max(pct, 1.5).toFixed(1) + "%";
    setText($("tpPeriod"), `${period} \u00b5s`);
    setText($("tpExec"), `${avgExec.toFixed(1)} / ${Math.round(maxExec)} \u00b5s`);
    setText($("tpJitter"), `${Math.round(p99Jit)} / ${Math.round(maxJit)} \u00b5s`);
    setText($("tpOverruns"), String(status.timing.overruns));
    setText($("tpCycle"), String(status.cycle));
    setText($("tpUptime"), formatDuration(status.uptime_s));

    // Docked PLCSIM card inside Online tools when fieldbus === "sim"
    const isSim = status.fieldbus === "sim";
    $("tpSimCard").hidden = !isSim;
    if (isSim && !simBitButtons.length) buildSimPanel();

    // Calm, non-flickering footer
    const crcText = formatCrc(status.program && status.program.crc);
    setText($("sbFieldbus"), `Fieldbus: ${status.fieldbus}`);
    setText($("sbCrc"), `Program CRC: ${crcText}`);
    if (state.onlineBaselineCrc === null && status.program && status.program.crc !== undefined) {
      state.onlineBaselineCrc = status.program.crc;
    }
    updateSyncBadge();
    showCommands();
  }

  function showCommands() {
    const current = state.status && state.status.state;
    const recovery = state.status && state.status.recovery;
    const allowed = commandsFor(current, Boolean(state.online && state.pollEnabled), recovery);
    for (const [name, id] of [["start", "cmdStart"], ["stop", "cmdStop"], ["reset", "cmdReset"]]) {
      setAttr($(id), "aria-disabled", !allowed[name]);
    }
  }

  // ---------- right-hand TIA Task Cards sidepane

  function syncRightPaneUi() {
    const pane = $("rightPane");
    if (!pane) return;
    pane.classList.toggle("collapsed", state.rightCollapsed);
    $("btnRightPane").classList.toggle("active-pane", !state.rightCollapsed && state.rightTab === "online");
    const titles = { online: "Online tools", context: state.contextTitle, settings: "Options & search" };
    setText($("taskPaneTitle"), titles[state.rightTab] || "Online tools");
    $("tpOnline").hidden = state.rightTab !== "online";
    $("tpContext").hidden = state.rightTab !== "context";
    $("tpSettings").hidden = state.rightTab !== "settings";
    $("railContext").hidden = !state.hasContextCard;
    for (const [tab, id] of [["online", "railOnline"], ["context", "railContext"], ["settings", "railSettings"]]) {
      const btn = $(id);
      if (!btn) continue;
      const act = !state.rightCollapsed && state.rightTab === tab;
      btn.classList.toggle("active", act);
      setAttr(btn, "aria-selected", act ? "true" : "false");
    }
  }

  function openRightTab(tab) {
    if (!state.rightCollapsed && state.rightTab === tab) {
      state.rightCollapsed = true;
    } else {
      state.rightCollapsed = false;
      state.rightTab = tab;
    }
    syncRightPaneUi();
    if (!state.rightCollapsed && tab === "online") poll();
  }

  function clearContextTaskCard() {
    state.hasContextCard = false;
    $("tpContext").replaceChildren();
    $("tpContext").classList.remove("tp-flush");
    if (state.rightTab === "context") state.rightTab = "online";
    syncRightPaneUi();
  }

  function setContextTaskCard(railLabel, paneTitle, contentNode, flush) {
    state.hasContextCard = true;
    state.contextTitle = paneTitle;
    setText($("railContext"), railLabel);
    $("tpContext").classList.toggle("tp-flush", Boolean(flush));
    $("tpContext").replaceChildren(contentNode);
    if (!state.rightCollapsed) state.rightTab = "context";
    syncRightPaneUi();
  }

  // ---------- tabs & navigation

  const pages = {
    overview: {
      title: "Online & diagnostics",
      short: "Online & diag",
      desc: "Controller health, real-time scan performance, and active program diagnostics.",
      build: overviewPage,
    },
    program: {
      title: "Program blocks",
      short: "Program",
      desc: "Edit Structured Text (ST), monitor live values, view Ladder networks, or compare online vs. offline.",
      build: programPage,
    },
    variables: {
      title: "All live PLC variables",
      short: "Live variables",
      desc: "Inspect and modify every variable currently loaded in the running PLC program.",
      build: variablesPage,
    },
    watch: {
      title: "Watch tables",
      short: "Watch table",
      desc: "Pin custom combinations of variables and physical I/O points for live commissioning.",
      build: watchPage,
    },
    io: {
      title: "I/O & force table",
      short: "I/O & Force",
      desc: "Monitor physical input/output banks and apply or release commissioning forces.",
      build: ioPage,
    },
    tags: {
      title: "Default tag table",
      short: "PLC tags",
      desc: "Map symbolic names and safety flags to physical %IX / %QX / %IW / %QW addresses (tags.toml).",
      build: tagsPage,
    },
    alarms: {
      title: "PLC supervisions & alarms",
      short: "PLC alarms",
      desc: "Configure PLC-resident discrete & analog alarms, alarm classes, acknowledgment rules, and export alarms.toml.",
      build: alarmsPage,
    },
    hardware: {
      title: "Device configuration",
      short: "Device config",
      desc: "Configure controller scan cycle, fieldbus interface, and DIN-rail I/O modules (machine.toml).",
      build: hardwarePage,
      flush: true,
    },
    hmi: {
      title: "HMI_1 \u2014 Screen Designer",
      short: "HMI screen",
      desc: "Design declarative operator screens bound to PLC tags and test them live or in full-screen Kiosk.",
      build: hmiPage,
      flush: true,
    },
    trace: {
      title: "Traces (1 kHz)",
      short: "Trace 1 kHz",
      desc: "High-speed scan-by-scan oscilloscope capture for signals, execution time, and fault triggers.",
      build: tracePage,
    },
    events: {
      title: "Diagnostics buffer",
      short: "Diagnostics",
      desc: "Chronological controller event log of mode transitions, warnings, and faults.",
      build: eventsPage,
    },
  };

  function tabLabelFor(id) {
    if (id === "program") {
      const found = findBlock(state.activeBlockId);
      return found && found.block ? found.block.name : "Program";
    }
    if (id === "hmi") {
      const scr = state.hmiScreens[state.activeHmiIdx];
      return scr ? scr.name : "HMI screen";
    }
    if (id === "watch") {
      const wt = state.watchTables[state.activeWatchIdx];
      return wt ? wt.name : "Watch table";
    }
    return pages[id] ? pages[id].short : id;
  }

  function updateDocHeader() {
    const meta = pages[state.page];
    if (!meta) return;
    if (state.page === "program") {
      const found = findBlock(state.activeBlockId);
      if (found && found.block) {
        const kind = inferBlockKind(found.block);
        const kindDesc = {
          OB: "Organization block \u2014 top-level cyclic entry point executed every scan.",
          FB: "Function block \u2014 stateful subsystem control logic.",
          FC: "Function \u2014 reusable logic routine or safety interlock check.",
          DB: "Data block \u2014 structured variables shared across program blocks.",
        };
        setText($("pageTitle"), `${found.folder.name} \u203a ${found.block.name}`);
        setText($("pageDesc"), state.stViewMode === "compare" ? "Review line-by-line differences and safety impact before deploying to PLC." : (kindDesc[kind] || meta.desc));
        return;
      }
    } else if (state.page === "hmi") {
      const scr = state.hmiScreens[state.activeHmiIdx];
      if (scr) {
        setText($("pageTitle"), `HMI_1 \u203a Screens \u203a ${scr.name}`);
        setText($("pageDesc"), meta.desc);
        return;
      }
    } else if (state.page === "watch") {
      const wt = state.watchTables[state.activeWatchIdx];
      if (wt) {
        setText($("pageTitle"), `Commissioning \u203a ${wt.name}`);
        setText($("pageDesc"), meta.desc);
        return;
      }
    }
    setText($("pageTitle"), meta.title);
    setText($("pageDesc"), meta.desc);
  }

  function renderTabs() {
    const bar = $("tabBar");
    bar.replaceChildren();
    for (const id of state.openTabs) {
      const meta = pages[id];
      if (!meta) continue;
      const lbl = tabLabelFor(id);
      const tab = el(
        "div",
        {
          class: "tab" + (id === state.page ? " active" : ""),
          role: "tab",
          "aria-selected": id === state.page ? "true" : "false",
          tabindex: "0",
          onclick: () => openPage(id, false),
          onkeydown: (e) => { if (e.key === "Enter" || e.key === " ") openPage(id, false); },
        },
        el("span", null, lbl),
      );
      if (state.openTabs.length > 1) {
        tab.append(el("button", {
          type: "button",
          class: "tab-close",
          "aria-label": "Close " + lbl,
          onclick: (e) => {
            e.stopPropagation();
            state.openTabs = state.openTabs.filter((x) => x !== id);
            if (state.page === id) openPage(state.openTabs[0] || "overview", false);
            else renderTabs();
          },
        }, "\u00d7"));
      }
      bar.append(tab);
    }
  }

  function renderProgramTree() {
    const host = $("progTreeHost");
    if (!host) return;
    host.replaceChildren();
    for (const folder of state.programFolders) {
      const fBtn = el("button", {
        type: "button",
        class: "pf-head",
        onclick: () => {
          folder.open = !folder.open;
          saveProgramTree();
          renderProgramTree();
        },
      },
        el("span", { class: "tia-caret" }, folder.open ? "\u25be" : "\u25b8"),
        el("span", null, folder.name),
        el("span", { class: "pf-count" }, String(folder.blocks.length)),
      );
      host.append(fBtn);
      if (folder.open) {
        const list = el("div", { class: "pf-list" });
        for (const blk of folder.blocks) {
          const kind = inferBlockKind(blk);
          const tagCls = "t-tag t-" + kind.toLowerCase();
          const isAct = state.page === "program" && state.activeBlockId === blk.id;
          list.append(el("button", {
            type: "button",
            class: "pf-block" + (isAct ? " active" : ""),
            onclick: () => {
              const prevKind = inferBlockKind(findBlock(state.activeBlockId) && findBlock(state.activeBlockId).block);
              state.activeBlockId = blk.id;
              if (kind === "DB") {
                if (state.page !== "program" || prevKind !== "DB" || !["db-data", "edit", "compare", "linked"].includes(state.stViewMode)) {
                  state.stViewMode = "db-data";
                }
              } else {
                if (state.stViewMode === "db-data" || state.stViewMode === "linked") state.stViewMode = "edit";
              }
              if (state.page === "program") {
                const root = $("page");
                root.replaceChildren();
                state.view = programPage(root);
                updateDocHeader();
                renderTabs();
                renderProgramTree();
                poll();
              } else {
                openPage("program", false);
              }
            },
          }, el("span", { class: tagCls }, kind), el("span", { class: "pf-block-name" }, blk.name)));
        }
        host.append(list);
      }
    }
  }

  let watchFolderOpen = true;
  function renderWatchTree() {
    const host = $("watchTreeHost");
    if (!host) return;
    host.replaceChildren();
    const fBtn = el("button", {
      type: "button",
      class: "pf-head",
      onclick: () => {
        watchFolderOpen = !watchFolderOpen;
        renderWatchTree();
      },
    },
      el("span", { class: "tia-caret" }, watchFolderOpen ? "\u25be" : "\u25b8"),
      el("span", null, "Watch tables"),
      el("span", { class: "pf-count" }, String(state.watchTables.length)),
    );
    host.append(fBtn);
    if (watchFolderOpen) {
      const list = el("div", { class: "pf-list" });
      list.append(el("button", {
        type: "button",
        class: "tia-add-row",
        onclick: addWatchTable,
      }, el("span", { class: "tia-plus", "aria-hidden": "true" }, "+"), el("span", null, "Add new watch table")));
      state.watchTables.forEach((wt, idx) => {
        const isAct = state.page === "watch" && state.activeWatchIdx === idx;
        list.append(el("button", {
          type: "button",
          class: "pf-block" + (isAct ? " active" : ""),
          onclick: () => {
            state.activeWatchIdx = idx;
            if (state.page === "watch") {
              const root = $("page");
              root.replaceChildren();
              state.view = watchPage(root);
              updateDocHeader();
              renderTabs();
              renderWatchTree();
              poll();
            } else {
              openPage("watch", false);
            }
          },
        }, el("span", { class: "t-tag t-st" }, "WT"), el("span", { class: "pf-block-name" }, wt.name)));
      });
      host.append(list);
    }
  }

  function addWatchTable() {
    const name = prompt("New watch table name:", `Watch_table_${state.watchTables.length + 1}`);
    if (!name || !name.trim()) return;
    state.watchTables.push({ name: name.trim(), items: [] });
    state.activeWatchIdx = state.watchTables.length - 1;
    saveWatchTables();
    watchFolderOpen = true;
    renderWatchTree();
    if (state.page === "watch") {
      const p = $("page");
      p.replaceChildren();
      state.view = watchPage(p);
      poll();
    } else {
      openPage("watch", false);
    }
    addLog(`Created watch table '${name.trim()}'`);
  }

  function renderHmiTree() {
    const host = $("hmiTreeHost");
    if (!host) return;
    host.replaceChildren();
    state.hmiScreens.forEach((scr, idx) => {
      const isAct = state.page === "hmi" && state.activeHmiIdx === idx;
      host.append(el("button", {
        type: "button",
        class: "pf-block" + (isAct ? " active" : ""),
        onclick: () => {
          state.activeHmiIdx = idx;
          state.selectedWidgetId = null;
          if (state.page === "hmi") {
            const root = $("page");
            root.replaceChildren();
            state.view = hmiPage(root);
            updateDocHeader();
            renderTabs();
            renderHmiTree();
            poll();
          } else {
            openPage("hmi", false);
          }
        },
      }, el("span", { class: "t-tag t-hmi" }, "SC"), el("span", { class: "pf-block-name" }, scr.name)));
    });
  }

  function addHmiScreen() {
    const name = prompt("New HMI screen name:", `Screen_${state.hmiScreens.length + 1}`);
    if (!name || !name.trim()) return;
    state.hmiScreens.push({
      id: "scr-" + Date.now(),
      name: name.trim(),
      widgets: [
        { id: "w-" + Date.now(), type: "label", label: name.trim(), bind: "", action: "", x: 1, y: 1, w: 12, h: 1, min: 0, max: 100, unit: "", confirm: false },
      ],
    });
    state.activeHmiIdx = state.hmiScreens.length - 1;
    state.selectedWidgetId = null;
    saveHmiScreens();
    renderHmiTree();
    if (state.page === "hmi") {
      const root = $("page");
      root.replaceChildren();
      state.view = hmiPage(root);
      poll();
    } else {
      openPage("hmi", false);
    }
    addLog(`Created HMI screen '${name.trim()}'`);
  }

  // ---------- TIA "Add new block" modal

  function suggestNewBlockName(kind) {
    if (kind === "DIR") {
      const num = String(state.programFolders.length + 1).padStart(2, "0");
      return `${num}_Subsystem`;
    }
    const count = state.programFolders.reduce((n, f) => n + f.blocks.filter((b) => inferBlockKind(b) === kind).length, 0) + 1;
    const prefix = { OB: "MainCycle", FB: "Control", FC: "Logic", DB: "Data" }[kind] || "Logic";
    return `${prefix}_${count} [${kind}${count}]`;
  }

  function syncAddBlockModalUi() {
    const kind = state.addModalKind;
    for (const card of document.querySelectorAll("#blkTypeGrid .blk-card")) {
      card.classList.toggle("active", card.dataset.bkind === kind);
    }
    const isDir = kind === "DIR";
    $("newBlkFolderLbl").hidden = isDir;
    $("newBlkFolder").hidden = isDir;
    $("newBlkName").value = suggestNewBlockName(kind);
  }

  function openAddBlockModal(defaultKind) {
    state.addModalKind = defaultKind || "FC";
    const sel = $("newBlkFolder");
    sel.replaceChildren();
    for (const f of state.programFolders) sel.append(el("option", { value: f.id }, f.name));
    const found = findBlock(state.activeBlockId);
    if (found && found.folder) sel.value = found.folder.id;
    syncAddBlockModalUi();
    $("addBlockModal").hidden = false;
    $("newBlkName").focus();
    $("newBlkName").select();
  }

  function closeAddBlockModal() {
    $("addBlockModal").hidden = true;
  }

  function confirmAddBlockModal() {
    const name = $("newBlkName").value.trim();
    if (!name) return;
    const kind = state.addModalKind;
    if (kind === "DIR") {
      state.programFolders.push({ id: "f-" + Date.now(), name, open: true, blocks: [] });
      saveProgramTree();
      renderProgramTree();
      closeAddBlockModal();
      addLog(`Created folder '${name}'`);
      return;
    }
    const folder = state.programFolders.find((f) => f.id === $("newBlkFolder").value) || state.programFolders[0];
    if (!folder) return;
    const blk = {
      id: "b-" + Date.now(),
      kind,
      name,
      code: kind === "DB"
        ? `// ${folder.name} / ${name}\nVAR\n    Ready : BOOL;\n    Setpoint : INT;\nEND_VAR\n`
        : `// ${folder.name} / ${name}\n`,
    };
    folder.open = true;
    folder.blocks.push(blk);
    state.activeBlockId = blk.id;
    state.stViewMode = kind === "DB" ? "db-data" : "edit";
    state.stLiveMonitor = false;
    saveProgramTree();
    closeAddBlockModal();
    renderProgramTree();
    if (state.page === "program") {
      const root = $("page");
      root.replaceChildren();
      state.view = programPage(root);
      updateDocHeader();
      renderTabs();
      poll();
    } else {
      openPage("program", false);
    }
    addLog(`Created ${kind} '${blk.name}' in '${folder.name}'`);
  }

  function openPage(id, focus) {
    const pageId = Object.prototype.hasOwnProperty.call(pages, id) ? id : "overview";
    if (!state.openTabs.includes(pageId)) state.openTabs.push(pageId);
    if (location.hash !== "#" + pageId) {
      history.replaceState(null, "", "#" + pageId);
    }
    if (pageId === state.page) {
      updateDocHeader();
      renderTabs();
      renderProgramTree();
      renderWatchTree();
      renderHmiTree();
      return;
    }
    state.page = pageId;
    state.revision++;
    for (const link of document.querySelectorAll(".tree a")) {
      if (link.dataset.page === pageId) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    clearContextTaskCard();
    updateDocHeader();
    showPollError("");
    const root = $("page");
    root.classList.toggle("page-flush", Boolean(pages[pageId].flush));
    root.replaceChildren();
    root.scrollTop = 0;
    state.view = pages[pageId].build(root);
    renderTabs();
    renderProgramTree();
    renderWatchTree();
    renderHmiTree();
    $("paneTree").classList.add("mobile-hidden");
    if (focus) $("content").focus({ preventScroll: true });
    poll();
  }

  function filterBox(pageKey, placeholder, apply) {
    const input = el("input", {
      type: "search",
      value: state.filters[pageKey] || "",
      placeholder,
      autocomplete: "off",
      spellcheck: "false",
    });
    input.addEventListener("input", () => {
      state.filters[pageKey] = input.value;
      apply();
    });
    return el("label", null, "Filter", input);
  }

  // ---------- page: Overview

  function overviewPage(root) {
    const cards = [
      ["Controller", [
        ["Project", (s) => s.name],
        ["State", (s) => s.state],
        ["Fault", (s) => (s.fault ? `${s.fault.code}: ${s.fault.message}` : "None")],
        ["Recovery", (s) => (s.recovery ? `${s.recovery.then}${s.recovery.in_s != null ? ` in ${s.recovery.in_s} s` : ""}` : "None")],
        ["Fieldbus", (s) => s.fieldbus],
        ["Outputs confirmed off", (s) => (s.outputs_off ? "Yes" : "No")],
        ["Lost frames", (s) => (s.lost_frames !== undefined ? s.lost_frames : 0)],
        ["Forced points", (s) => s.active_forces],
        ["Uptime", (s) => formatDuration(s.uptime_s)],
        ["Cycle", (s) => s.cycle],
      ]],
      ["Real-time timing", [
        ["Scan period", (s) => `${s.period_us} \u00b5s`],
        ["Execution average", (s) => `${formatValue("REAL", s.timing.avg_exec_us)} \u00b5s`],
        ["Execution maximum", (s) => `${s.timing.max_exec_us} \u00b5s`],
        ["Jitter p99", (s) => `${s.timing.p99_jitter_us} \u00b5s`],
        ["Jitter maximum", (s) => `${s.timing.max_jitter_us} \u00b5s`],
        ["Overruns", (s) => s.timing.overruns],
      ]],
      ["Active program", [
        ["Checksum (CRC32)", (s) => formatCrc(s.program.crc)],
        ["Bytecode ops", (s) => s.program.ops],
        ["Variables", (s) => s.program.layout_symbols],
      ]],
    ];
    const fields = [];
    root.append(
      el("div", { class: "cards" }, ...cards.map(([title, rows]) => {
        const list = el("dl");
        for (const [label, read] of rows) {
          const value = el("dd", null, "\u2014");
          list.append(el("dt", null, label), value);
          fields.push([value, read]);
        }
        return el("section", { class: "card" }, el("h3", null, title), list);
      })),
    );
    return {
      paths: () => ({}),
      update() {
        if (state.status) for (const [node, read] of fields) setText(node, read(state.status));
      },
    };
  }

  // ---------- page: Program (Edit / Line-by-Line Online Monitor / SVG Ladder / Linked)

  const ST_KEYWORDS = new Set([
    "PROGRAM", "END_PROGRAM", "FUNCTION_BLOCK", "END_FUNCTION_BLOCK", "FUNCTION", "END_FUNCTION",
    "VAR", "VAR_INPUT", "VAR_OUTPUT", "VAR_IN_OUT", "VAR_GLOBAL", "RETAIN", "CONSTANT", "END_VAR",
    "TYPE", "STRUCT", "END_STRUCT", "END_TYPE", "AT",
    "IF", "THEN", "ELSIF", "ELSE", "END_IF", "CASE", "OF", "END_CASE",
    "FOR", "TO", "BY", "DO", "END_FOR", "WHILE", "END_WHILE", "REPEAT", "UNTIL", "END_REPEAT",
    "EXIT", "RETURN", "AND", "OR", "XOR", "NOT", "MOD", "TRUE", "FALSE",
    "BOOL", "SINT", "USINT", "BYTE", "INT", "UINT", "WORD", "DINT", "UDINT", "DWORD",
    "LINT", "ULINT", "LWORD", "REAL", "LREAL", "TIME", "STRING",
    "TON", "TOF", "TP", "R_TRIG", "F_TRIG", "CTU", "CTD", "CTUD", "SR", "RS", "PID",
  ]);

  function buildHighlightedLine(lineText) {
    const frag = document.createDocumentFragment();
    const cmtIdx = lineText.indexOf("//");
    const codePart = cmtIdx >= 0 ? lineText.slice(0, cmtIdx) : lineText;
    const cmtPart = cmtIdx >= 0 ? lineText.slice(cmtIdx) : "";
    const parts = codePart.split(/('(?:[^']|'')*'|\b(?:T|TIME)#[A-Za-z0-9_.]+\b|%[A-Za-z0-9_.]+|\b[A-Za-z_][A-Za-z0-9_]*\b)/gi);
    for (const part of parts) {
      if (!part) continue;
      if (part.startsWith("'")) frag.append(el("span", { class: "tok-str" }, part));
      else if (/^(T|TIME)#/i.test(part)) frag.append(el("span", { class: "tok-time" }, part));
      else if (part.startsWith("%")) frag.append(el("span", { class: "tok-addr" }, part));
      else if (ST_KEYWORDS.has(part.toUpperCase())) frag.append(el("span", { class: "tok-kw" }, part));
      else frag.append(document.createTextNode(part));
    }
    if (cmtPart) frag.append(el("span", { class: "tok-cmt" }, cmtPart));
    return frag;
  }

  function resolveSymbolValue(sym, varMap, io) {
    const clean = String(sym || "").trim();
    if (!clean) return null;
    if (clean.startsWith("%")) {
      const addr = normAddress(clean);
      for (const [k, meta] of Object.entries(KINDS)) {
        for (let i = 0; i < meta.count; i++) {
          if (pointAddress(k, i) === addr) {
            const v = ioValue(io, k, i);
            return { isBool: meta.bits, value: meta.bits ? Boolean(v) : v, text: meta.bits ? (v ? "TRUE" : "FALSE") : formatValue("INT", v) };
          }
        }
      }
      return null;
    }
    let v = varMap.get(clean.toLowerCase());
    if (!v) {
      const suffix = "." + clean.toLowerCase();
      for (const [k, item] of varMap) {
        if (k.endsWith(suffix)) { v = item; break; }
      }
    }
    if (!v) return null;
    return { isBool: v.type === "BOOL", value: v.value, text: formatValue(v.type, v.value) };
  }

  function makeSvgElem(kind, active) {
    const ns = ["http", "www.w3.org/2000/svg"].join("://");
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 52 24");
    svg.setAttribute("class", "l-svg" + (active ? " on" : ""));
    const addPath = (d) => {
      const p = document.createElementNS(ns, "path");
      p.setAttribute("d", d);
      svg.append(p);
    };
    if (kind === "no") addPath("M0 12 H18 M18 3 V21 M34 3 V21 M34 12 H52");
    else if (kind === "nc") addPath("M0 12 H18 M18 3 V21 M34 3 V21 M20 20 L32 4 M34 12 H52");
    else addPath("M0 12 H14 M20 3 A12 12 0 0 0 20 21 M32 3 A12 12 0 0 1 32 21 M38 12 H52");
    return svg;
  }

  function programPage(root) {
    const found = findBlock(state.activeBlockId);
    const activeFolder = found ? found.folder : null;
    const activeBlock = found ? found.block : null;
    if (activeBlock) state.activeBlockId = activeBlock.id;

    const fileInput = el("input", { type: "file", accept: ".st,.scl,.txt", hidden: true });
    const plcbInput = el("input", { type: "file", accept: ".plcb", hidden: true });
    const statusBanner = el("div", { class: "st-status", hidden: !state.stStatus.text }, state.stStatus.text);
    if (state.stStatus.kind) statusBanner.classList.add(state.stStatus.kind);

    function setStStatus(kind, text) {
      state.stStatus = { kind, text };
      statusBanner.hidden = !text;
      setClass(statusBanner, "st-status" + (kind ? " " + kind : ""));
      setText(statusBanner, text);
    }

    function remountProgram() {
      const pageRoot = $("page");
      pageRoot.replaceChildren();
      state.view = programPage(pageRoot);
      renderProgramTree();
      poll();
    }

    function formatChangeReport(rep) {
      if (!rep) return "";
      const bits = [
        `CRC ${formatCrc(rep.crc)}`,
        `${rep.kept ?? 0} kept`,
        `${(rep.new || []).length} new`,
        `${(rep.lost || []).length} lost`,
        `${(rep.retyped || []).length} retyped`,
      ];
      if (rep.left_out) bits.push(`${rep.left_out} omitted`);
      return bits.join(" \u00b7 ");
    }

    async function planPlcbBytes(bytes, label) {
      state.stErrorLine = null;
      setStStatus("", `Planning online change for ${label} (${bytes.byteLength} bytes)...`);
      try {
        const res = await fetch("/api/program/plan", {
          method: "POST",
          cache: "no-store",
          headers: { "Content-Type": "application/octet-stream" },
          body: bytes,
        });
        const text = await res.text();
        let data = null;
        try { data = text ? JSON.parse(text) : null; } catch { data = null; }
        if (!res.ok) {
          throw new Error((data && data.error) || text.trim().slice(0, 200) || `HTTP ${res.status}`);
        }
        state.pendingPlan = { fileName: label, bytes, report: data };
        setStStatus("ok", `Plan ready (${label}): ${formatChangeReport(data)}. Review below and click Apply Online Change.`);
        addLog(`Planned .plcb (${label}): ${formatChangeReport(data)}`);
        state.stViewMode = "compare";
        remountProgram();
      } catch (e) {
        setStStatus("err", "Plan rejected: " + e.message);
        addLog("Plan failed: " + e.message);
      }
    }

    async function deployPlcbBytes(bytes, label) {
      state.stErrorLine = null;
      setStStatus("", `Deploying compiled ${label} (${bytes.byteLength} bytes) to PLC...`);
      state.revision++;
      try {
        const res = await fetch("/api/program", {
          method: "PUT",
          cache: "no-store",
          headers: { "Content-Type": "application/octet-stream" },
          body: bytes,
        });
        const text = await res.text();
        let data = null;
        try { data = text ? JSON.parse(text) : null; } catch { data = null; }
        if (!res.ok) {
          throw new Error((data && data.error) || text.trim().slice(0, 200) || `HTTP ${res.status}`);
        }
        const newCrc = data && data.program ? data.program.crc : (data && data.crc);
        state.pendingPlan = null;
        captureOnlineBaseline(newCrc);
        updateSyncBadge();
        const detail = data && typeof data.kept === "number" ? formatChangeReport(data) : `CRC ${formatCrc(newCrc)}`;
        const msg = `Online change active (${label}: ${detail}).`;
        setStStatus("ok", msg);
        addLog(msg);
        showError("");
        if (state.stViewMode === "compare") remountProgram();
      } catch (e) {
        setStStatus("err", "Deploy rejected: " + e.message);
        addLog("Deploy failed: " + e.message);
      }
      state.revision++;
      poll();
    }

    let plcbActionMode = "plan";
    plcbInput.addEventListener("change", async () => {
      const f = plcbInput.files && plcbInput.files[0];
      if (!f) return;
      const buf = await f.arrayBuffer();
      plcbInput.value = "";
      if (plcbActionMode === "plan") await planPlcbBytes(buf, f.name);
      else await deployPlcbBytes(buf, f.name);
    });

    function saveLocal() {
      const linked = linkProgramBlocks(state.programFolders);
      const outText = state.stViewMode === "linked" && linked.ok ? linked.source : (activeBlock ? activeBlock.code : "");
      const fname = state.stViewMode === "linked" ? "main.st" : ((activeBlock ? activeBlock.name.replace(/[^A-Za-z0-9_-]/g, "_") : "block") + ".st");
      const href = "data:text/plain;charset=utf-8," + encodeURIComponent(outText);
      const a = el("a", { href, download: fname });
      a.click();
      addLog(`Exported ${fname}`);
    }

    fileInput.addEventListener("change", async () => {
      const f = fileInput.files && fileInput.files[0];
      if (!f || !activeBlock) return;
      activeBlock.code = await f.text();
      saveProgramTree();
      state.stViewMode = "edit";
      fileInput.value = "";
      remountProgram();
      addLog(`Loaded ${f.name} into ${activeFolder.name}/${activeBlock.name}`);
    });

    const folderSel = el("select", { class: "in-sm", "aria-label": "Move block to folder" });
    for (const f of state.programFolders) folderSel.append(el("option", { value: f.id }, f.name));
    if (activeFolder) folderSel.value = activeFolder.id;
    folderSel.addEventListener("change", () => {
      if (!activeFolder || !activeBlock || folderSel.value === activeFolder.id) return;
      const dest = state.programFolders.find((f) => f.id === folderSel.value);
      if (!dest) return;
      activeFolder.blocks = activeFolder.blocks.filter((b) => b.id !== activeBlock.id);
      dest.open = true;
      dest.blocks.push(activeBlock);
      saveProgramTree();
      remountProgram();
      addLog(`Moved '${activeBlock.name}' -> '${dest.name}'`);
    });

    const activeKind = inferBlockKind(activeBlock);
    const isDb = activeKind === "DB";
    if (isDb && !["db-data", "edit", "compare", "linked"].includes(state.stViewMode)) state.stViewMode = "db-data";
    if (!isDb && state.stViewMode === "db-data") state.stViewMode = "edit";
    if (state.stViewMode === "monitor") {
      state.stViewMode = "edit";
      state.stLiveMonitor = true;
    }

    const modeOptions = isDb
      ? [["db-data", "Data table"], ["edit", "Declaration (ST)"], ["compare", "Compare"]]
      : [["edit", "Code (ST)"], ["ladder", "Ladder (LAD)"], ["compare", "Compare"]];

    const modeSeg = el("div", { class: "seg" },
      ...modeOptions.map(([m, lbl]) =>
        el("button", {
          type: "button",
          class: state.stViewMode === m ? "active" : "",
          onclick: () => { state.stViewMode = m; updateDocHeader(); remountProgram(); },
        }, lbl),
      ),
    );

    const showMonitorToggle = !isDb && (state.stViewMode === "edit" || state.stViewMode === "ladder");
    const monBtn = showMonitorToggle
      ? el("button", {
          type: "button",
          class: "sbtn" + (state.stLiveMonitor ? " sbtn-ok" : ""),
          title: "Toggle live online value monitoring on code lines / ladder rungs (F8)",
          onclick: () => {
            state.stLiveMonitor = !state.stLiveMonitor;
            remountProgram();
          },
        }, state.stLiveMonitor ? "\u25c9 Monitor ON" : "\u25cb Monitor")
      : null;

    const crcLabel = el("span", { class: "mono" }, "\u2014");
    const pathLabel = state.stViewMode === "linked"
      ? "Linked output (all folders combined in scan order)"
      : (activeFolder && activeBlock ? `${activeFolder.name} / ${activeBlock.name}` : "No block selected");

    setAttr(folderSel, "title", "Move block to another folder");
    root.append(
      fileInput,
      plcbInput,
      el("div", { class: "toolbar" },
        modeSeg,
        monBtn,
        el("span", { class: "tb-spacer" }),
        folderSel,
        el("button", {
          type: "button",
          class: "sbtn",
          onclick: () => {
            if (!activeBlock) return;
            const next = prompt("Rename block:", activeBlock.name);
            if (!next || !next.trim()) return;
            activeBlock.name = next.trim();
            activeBlock.kind = inferBlockKind({ name: activeBlock.name });
            saveProgramTree();
            updateDocHeader();
            renderTabs();
            remountProgram();
          },
        }, "Rename"),
        el("button", { type: "button", class: "sbtn", onclick: () => fileInput.click(), title: "Import .st source into this block" }, "Import"),
        el("button", { type: "button", class: "sbtn", onclick: saveLocal, title: "Export block or linked .st source" }, "Export"),
        el("button", {
          type: "button",
          class: "sbtn sbtn-err",
          onclick: () => {
            if (!activeFolder || !activeBlock) return;
            const totalBlocks = state.programFolders.reduce((n, f) => n + f.blocks.length, 0);
            if (totalBlocks <= 1) { showError("At least one program block is required."); return; }
            activeFolder.blocks = activeFolder.blocks.filter((b) => b.id !== activeBlock.id);
            const nextFound = findBlock("");
            state.activeBlockId = nextFound ? nextFound.block.id : "";
            saveProgramTree();
            updateDocHeader();
            renderTabs();
            remountProgram();
            addLog(`Deleted block '${activeBlock.name}'`);
          },
        }, "Delete"),
      ),
    );

    // MODE 0: DATA BLOCK (DB) LIVE DATA TABLE
    if (isDb && state.stViewMode === "db-data") {
      const decls = parseDbDeclarations(activeBlock ? activeBlock.code : "");
      const view = table("Data block", ["Name", "Data type", "Online value", "Status", "Comment"]);
      const syncDb = keyed(view.body);
      const varPath = (name) => "/api/variables/" + encodeURIComponent(name);

      root.append(
        el("div", { class: "st-col-head" }, el("span", null, `${pathLabel} — Data Block`), el("span", { class: "mono" }, "PLC CRC: ", crcLabel)),
        view.node,
      );
      if (!decls.length) {
        root.append(el("p", { class: "note" }, "No VAR declarations in this Data Block yet. Switch to Declaration (Edit) to add variables."));
      }
      root.append(
        el("p", { class: "note" }, "Variables declared here are merged when linking the project. Online values reflect matching live PLC variables."),
        statusBanner,
      );

      return {
        paths: () => ({ variables: "/api/variables" }),
        update({ variables }) {
          if (state.status) setText(crcLabel, formatCrc(state.status.program.crc));
          const varMap = new Map((variables || []).map((v) => [v.name.toLowerCase(), v]));
          syncDb(
            decls,
            (d) => d.name + ":" + d.type,
            (d) => {
              const valCell = el("td");
              const stCell = el("td");
              const node = el("tr", null,
                el("td", { class: "name mono" }, d.name),
                el("td", { class: "mono nowrap" }, d.type),
                valCell,
                stCell,
                el("td", { class: "muted" }, d.comment || ""),
              );
              const row = { node, valCell, stCell, liveName: null, liveVal: null, ctrl: null };
              return row;
            },
            (row, d) => {
              const live = varMap.get(d.name.toLowerCase());
              if (!live) {
                row.liveName = null;
                row.ctrl = null;
                row.valCell.replaceChildren(el("span", { class: "pill mono" }, d.initial || "\u2014"));
                row.stCell.replaceChildren(el("span", { class: "muted" }, "Offline only"));
                return;
              }
              row.liveName = live.name;
              row.liveVal = live.value;
              row.stCell.replaceChildren(el("span", { class: "pill pill-ok" }, "Online"));
              if (live.type === "BOOL") {
                if (!row.ctrl || row.ctrl.tagName !== "BUTTON") {
                  const btn = el("button", { type: "button", class: "toggle" });
                  btn.addEventListener("click", () => send("PUT", varPath(row.liveName), { value: !row.liveVal }, `Set ${row.liveName} = ${!row.liveVal}`));
                  row.ctrl = btn;
                  row.valCell.replaceChildren(btn);
                }
                setText(row.ctrl, formatValue("BOOL", live.value));
                setClass(row.ctrl, "toggle" + (live.value ? " is-on" : ""));
              } else {
                if (!row.ctrl || row.ctrl.tagName !== "INPUT") {
                  const inp = el("input", { class: "value-input mono", title: "Enter writes to PLC", autocomplete: "off", spellcheck: "false" });
                  inp.addEventListener("keydown", async (ev) => {
                    if (ev.key === "Enter") {
                      const parsed = parseValue(live.type, inp.value);
                      if (!parsed.ok) { inp.setAttribute("aria-invalid", "true"); showError(`${live.name}: ${parsed.error}`); return; }
                      inp.removeAttribute("aria-invalid");
                      await send("PUT", varPath(live.name), { value: parsed.value }, `Set ${live.name} = ${parsed.value}`);
                    }
                  });
                  row.ctrl = inp;
                  row.valCell.replaceChildren(inp);
                }
                if (document.activeElement !== row.ctrl) row.ctrl.value = formatValue(live.type, live.value);
              }
            },
          );
        },
      };
    }

    // MODE 1: LINE-BY-LINE ONLINE MONITOR (ZERO JUMP — ACTIVATED WHEN Monitor values IS ON)
    if (!isDb && state.stViewMode === "edit" && state.stLiveMonitor) {
      const codeText = activeBlock ? activeBlock.code : "";
      const lines = codeText.split(/\r?\n/);
      const wrap = el("div", { class: "scl-wrap" },
        el("div", { class: "scl-head" }, el("div", null, "#"), el("div", null, pathLabel), el("div", null, "Online value (live)")),
      );
      const monRefs = [];
      lines.forEach((line, idx) => {
        const ln = idx + 1;
        const monCell = el("div", { class: "scl-mon" }, "");
        const row = el("div", { class: "scl-row" + (state.stErrorLine === ln ? " is-err" : "") },
          el("div", { class: "scl-ln" }, String(ln).padStart(2, "0")),
          el("div", { class: "scl-code" }, buildHighlightedLine(line)),
          monCell,
        );
        wrap.append(row);
        const tokens = (line.split("//")[0].match(/%[A-Za-z0-9_.]+|\b[A-Za-z_][A-Za-z0-9_.]*\b/g) || [])
          .filter((t) => !ST_KEYWORDS.has(t.toUpperCase()) && !/^(T|TIME)#/i.test(t));
        if (tokens.length) monRefs.push({ row, monCell, tokens });
      });
      root.append(wrap, statusBanner);
      return {
        paths: () => ({ variables: "/api/variables", io: "/api/io" }),
        update({ variables, io }) {
          if (state.status) setText(crcLabel, formatCrc(state.status.program.crc));
          const varMap = new Map((variables || []).map((v) => [v.name.toLowerCase(), v]));
          for (const ref of monRefs) {
            const parts = [];
            let anyTrue = false;
            for (const tok of ref.tokens) {
              const r = resolveSymbolValue(tok, varMap, io);
              if (r && !parts.some((p) => p.startsWith(tok + "="))) {
                parts.push(`${tok}=${r.text}`);
                if (r.isBool && r.value) anyTrue = true;
              }
            }
            setText(ref.monCell, parts.slice(0, 2).join("  "));
            setClass(ref.monCell, "scl-mon" + (anyTrue ? " v-on" : parts.length ? " v-num" : ""));
          }
        },
      };
    }

    // MODE 2: AUTO-GENERATED SVG LADDER VIEW
    if (state.stViewMode === "ladder") {
      const codeText = activeBlock ? activeBlock.code : "";
      const nets = extractLadderNetworks(codeText);
      const host = el("div");
      const netRefs = [];
      if (!nets.length) {
        host.append(el("p", { class: "note" }, "No IF / assignment rungs detected in this block. Switch to Edit to add logic."));
      } else {
        nets.forEach((n, idx) => {
          const body = el("div", { class: "lad-body" });
          const elems = [];
          const wStart = el("div", { class: "l-wire" });
          body.append(wStart);
          for (const c of n.contacts) {
            const svg = makeSvgElem(c.nc ? "nc" : "no", false);
            const wire = el("div", { class: "l-wire" });
            body.append(el("div", { class: "l-elem" }, el("span", { class: "l-lbl mono" }, (c.nc ? "/" : "") + c.sym), svg), wire);
            elems.push({ type: "contact", sym: c.sym, nc: c.nc, svg, wire });
          }
          const wGrow = el("div", { class: "l-wire grow" });
          const wEnd = el("div", { class: "l-wire" });
          let coilSvg = null;
          let fbBox = null;
          if (n.kind === "fb") {
            fbBox = el("div", { class: "l-fb" },
              el("div", { class: "l-fb-head mono" }, n.target),
              el("div", { class: "l-fb-arg mono" }, n.args || "()"),
            );
            body.append(wGrow, fbBox, wEnd);
          } else {
            coilSvg = makeSvgElem("coil", false);
            body.append(wGrow, el("div", { class: "l-elem" }, el("span", { class: "l-lbl mono" }, `${n.target} := ${n.rhs}`), coilSvg), wEnd);
          }
          host.append(el("div", { class: "lad-net" },
            el("div", { class: "lad-head" }, el("span", null, `Network ${idx + 1} (Line ${n.line})`), el("span", { class: "mono muted" }, n.target)),
            body,
          ));
          netRefs.push({ body, wStart, wGrow, wEnd, coilSvg, fbBox, target: n.target, elems });
        });
      }
      root.append(host, statusBanner);
      return {
        paths: () => ({ variables: "/api/variables?limit=1000", io: "/api/io" }),
        update({ variables, io }) {
          const list = Array.isArray(variables) ? variables : extractVariables(variables).variables;
          const varMap = new Map(list.map((v) => [v.name.toLowerCase(), v]));
          for (const nr of netRefs) {
            let power = true;
            for (const c of nr.elems) {
              const r = resolveSymbolValue(c.sym, varMap, io);
              const bit = r ? Boolean(r.value) : false;
              const pass = c.nc ? !bit : bit;
              power = power && pass;
              c.svg.setAttribute("class", "l-svg" + (pass ? " on" : ""));
              setClass(c.wire, "l-wire" + (power ? " on" : ""));
            }
            const tRes = resolveSymbolValue(nr.target, varMap, io);
            const coilOn = tRes ? Boolean(tRes.value) : power;
            setClass(nr.body, "lad-body" + (power ? " on" : ""));
            setClass(nr.wStart, "l-wire" + (power ? " on" : ""));
            setClass(nr.wGrow, "l-wire grow" + (power ? " on" : ""));
            setClass(nr.wEnd, "l-wire" + (coilOn ? " on" : ""));
            if (nr.coilSvg) nr.coilSvg.setAttribute("class", "l-svg" + (coilOn ? " on" : ""));
            if (nr.fbBox) setClass(nr.fbBox, "l-fb" + (power ? " on" : ""));
          }
        },
      };
    }

    // MODE 2B: ONLINE VS OFFLINE COMPARE & SAFETY IMPACT REVIEW GATE
    if (state.stViewMode === "compare") {
      const linked = linkProgramBlocks(state.programFolders);
      const proposed = linked.ok ? linked.source : "";
      const ops = diffLines(state.onlineBaselineSource, proposed);
      const impact = analyzeDiffImpact(ops, state.lastTags);
      const hasChanges = impact.added > 0 || impact.removed > 0;

      const impactBox = el("div", { class: "impact-box" + (impact.safetyTouched.length ? " has-safety" : "") },
        el("div", { class: "impact-row" },
          el("strong", null, hasChanges ? `Online vs. Offline Diff: +${impact.added} added, -${impact.removed} removed` : "Online and Offline programs are identical (0 differences)."),
          el("button", { type: "button", class: "sbtn sbtn-primary", onclick: () => { plcbActionMode = "plan"; plcbInput.click(); }, title: "Dry-run POST /api/program/plan to inspect variable impact before applying" }, "Plan .plcb change"),
          el("button", { type: "button", class: "sbtn", onclick: () => { plcbActionMode = "deploy"; plcbInput.click(); }, title: "Upload raw compiled .plcb directly via PUT /api/program" }, "Deploy .plcb"),
          el("button", { type: "button", class: "sbtn", onclick: saveLocal }, "Export .st"),
          el("button", {
            type: "button",
            class: "sbtn",
            onclick: () => {
              if (!state.onlineFoldersSnapshot) return;
              state.programFolders = JSON.parse(JSON.stringify(state.onlineFoldersSnapshot));
              saveProgramTree();
              updateSyncBadge();
              remountProgram();
              addLog("Reverted offline edits to Online baseline");
            },
          }, "Revert to Online"),
        ),
        impact.safetyTouched.length
          ? el("div", null, `SAFETY REVIEW REQUIRED: Touches safety-related signal(s): ${impact.safetyTouched.join(", ")}`)
          : el("div", { class: "muted" }, "Safety check: No safety-tagged inputs modified in this diff."),
        el("div", { class: "muted mono" },
          impact.outputsTouched.length
            ? `Physical outputs touched: ${impact.outputsTouched.join(", ")}`
            : "Physical outputs touched: None",
        ),
      );

      let planCard = null;
      if (state.pendingPlan && state.pendingPlan.report) {
        const rep = state.pendingPlan.report;
        const lostList = rep.lost || [];
        const newList = rep.new || [];
        const retypedList = rep.retyped || [];
        planCard = el("div", { class: "impact-box" + (lostList.length || retypedList.length ? " has-safety" : "") },
          el("div", { class: "impact-row" },
            el("strong", null, `PLC Online-Change Plan (${state.pendingPlan.fileName}): ${formatChangeReport(rep)}`),
            el("button", {
              type: "button",
              class: "sbtn sbtn-primary",
              onclick: () => deployPlcbBytes(state.pendingPlan.bytes, state.pendingPlan.fileName),
            }, "Apply Online Change"),
            el("button", {
              type: "button",
              class: "sbtn",
              onclick: () => { state.pendingPlan = null; remountProgram(); },
            }, "Discard plan"),
          ),
          newList.length ? el("div", { class: "mono" }, `New variables (${newList.length}): ${newList.join(", ")}`) : null,
          lostList.length ? el("div", { class: "mono" }, `Lost variables (${lostList.length}): ${lostList.join(", ")}`) : null,
          retypedList.length
            ? el("div", { class: "mono" }, `Retyped variables (${retypedList.length}): ${retypedList.map((r) => `${r.name} (${r.old} \u2192 ${r.new})`).join(", ")}`)
            : null,
        );
      }

      const diffWrap = el("div", { class: "diff-wrap" },
        el("div", { class: "diff-head" }, el("div", null, "On#"), el("div", null, "Off#"), el("div", null, ""), el("div", null, "Online (Running) vs. Offline (Proposed / AI Agent)")),
      );
      for (const op of ops) {
        const cls = op.type === "add" ? "diff-row d-add" : op.type === "del" ? "diff-row d-del" : "diff-row";
        const sig = op.type === "add" ? "+" : op.type === "del" ? "-" : " ";
        diffWrap.append(el("div", { class: cls },
          el("div", { class: "diff-ln" }, op.oldLine ? String(op.oldLine) : ""),
          el("div", { class: "diff-ln" }, op.newLine ? String(op.newLine) : ""),
          el("div", { class: "diff-sig" }, sig),
          el("div", { class: "diff-code" }, op.text),
        ));
      }
      root.append(impactBox);
      if (planCard) root.append(planCard);
      root.append(diffWrap, statusBanner);
      return {
        paths: () => ({ tags: "/api/tags" }),
        update() {},
      };
    }

    // MODE 3 & 4: FULL-WIDTH CLEAN LINE-NUMBERED EDITOR (ZERO SIDEBAR CLUTTER)
    const gutter = el("div", { class: "st-gutter" });
    const textarea = el("textarea", {
      class: "st-ta",
      spellcheck: "false",
      "aria-label": "Structured Text source",
    });

    function renderGutter() {
      const count = Math.max(1, textarea.value.split("\n").length);
      gutter.replaceChildren();
      for (let i = 1; i <= count; i++) {
        gutter.append(el("div", { class: state.stErrorLine === i ? "st-gutter-err" : "" }, String(i).padStart(2, "0")));
      }
    }

    if (state.stViewMode === "linked") {
      const linked = linkProgramBlocks(state.programFolders);
      textarea.value = linked.ok ? linked.source : "// Link error: " + linked.error;
      textarea.readOnly = true;
    } else {
      textarea.value = activeBlock ? activeBlock.code : "";
      textarea.readOnly = false;
    }
    renderGutter();

    textarea.addEventListener("input", () => {
      if (state.stViewMode === "linked" || !activeBlock) return;
      activeBlock.code = textarea.value;
      saveProgramTree();
      renderGutter();
      updateSyncBadge();
    });
    textarea.addEventListener("scroll", () => { gutter.scrollTop = textarea.scrollTop; });

    root.append(
      el("div", { class: "st-editor-only" },
        el("div", { class: "st-col-head" }, el("span", null, pathLabel), el("span", { class: "mono" }, "Active PLC CRC: ", crcLabel)),
        el("div", { class: "st-ed-body" }, gutter, textarea),
      ),
      statusBanner,
    );

    return {
      paths: () => ({}),
      update() {
        if (state.status) setText(crcLabel, formatCrc(state.status.program.crc));
      },
    };
  }

  // ---------- page: Custom Watch Tables

  function watchPage(root) {
    if (state.activeWatchIdx >= state.watchTables.length) state.activeWatchIdx = 0;
    const wt = state.watchTables[state.activeWatchIdx];
    const tableSel = el("select", { class: "in-sm", "aria-label": "Select watch table" });
    state.watchTables.forEach((t, i) => tableSel.append(el("option", { value: String(i) }, t.name)));
    tableSel.value = String(state.activeWatchIdx);
    tableSel.addEventListener("change", () => {
      state.activeWatchIdx = Number(tableSel.value) || 0;
      const p = $("page");
      p.replaceChildren();
      state.view = watchPage(p);
      poll();
    });

    const addIn = el("input", { class: "in-sm mono", placeholder: "Main.SortedParts or %IX0.0 / %QX0.0 / %IW64", style: "width:260px;", "aria-label": "Watch item" });
    const view = table("Watch table", ["Item", "Source", "Live value", "Status", "Actions"]);
    const sync = keyed(view.body);

    function addWatchItem() {
      const raw = addIn.value.trim();
      if (!raw) return;
      const isIo = raw.startsWith("%") || /^(IX|QX|IW|QW|ID|QD)\d/i.test(raw);
      const item = isIo ? { kind: "io", ref: normAddress(raw) } : { kind: "var", ref: raw };
      if (!wt.items.some((x) => x.kind === item.kind && x.ref.toLowerCase() === item.ref.toLowerCase())) {
        wt.items.push(item);
        saveWatchTables();
      }
      addIn.value = "";
      poll();
    }

    addIn.addEventListener("keydown", (e) => { if (e.key === "Enter") addWatchItem(); });

    root.append(
      el("div", { class: "toolbar" },
        el("label", null, "Table", tableSel),
        el("button", {
          type: "button",
          class: "sbtn",
          onclick: addWatchTable,
        }, "+ Table"),
        addIn,
        el("button", { type: "button", class: "sbtn sbtn-primary", onclick: addWatchItem }, "+ Watch"),
      ),
      view.node,
    );

    return {
      paths: () => ({ variables: "/api/variables", io: "/api/io", forces: "/api/forces" }),
      update({ variables, io, forces }) {
        const varMap = new Map((variables || []).map((v) => [v.name.toLowerCase(), v]));
        const forceMap = new Map((forces || []).map((f) => [normAddress(f.address), f]));
        sync(
          wt.items,
          (it) => it.kind + ":" + it.ref,
          (it) => {
            const valPill = el("span", { class: "pill mono" }, "\u2014");
            const stPill = el("span", { class: "muted" }, "Normal");
            const acts = el("div", { class: "inline-actions" });
            if (it.kind === "io" && !it.ref.startsWith("ID")) {
              if (it.ref.startsWith("IX") || it.ref.startsWith("QX")) {
                acts.append(
                  el("button", { type: "button", class: "sbtn", onclick: () => send("PUT", "/api/forces/" + it.ref, { value: true }, `Forced %${it.ref} = TRUE`) }, "Force 1"),
                  el("button", { type: "button", class: "sbtn", onclick: () => send("PUT", "/api/forces/" + it.ref, { value: false }, `Forced %${it.ref} = FALSE`) }, "Force 0"),
                );
              }
              acts.append(el("button", { type: "button", class: "sbtn", onclick: () => send("DELETE", "/api/forces/" + it.ref, undefined, `Released %${it.ref}`) }, "Release"));
            }
            acts.append(el("button", {
              type: "button",
              class: "sbtn sbtn-err",
              onclick: () => {
                wt.items = wt.items.filter((x) => !(x.kind === it.kind && x.ref === it.ref));
                saveWatchTables();
                poll();
              },
            }, "Remove"));
            const node = el("tr", null,
              el("td", { class: "mono name" }, it.kind === "io" ? "%" + it.ref : it.ref),
              el("td", { class: "muted" }, it.kind === "io" ? "Process I/O" : "VM Variable"),
              el("td", null, valPill),
              el("td", null, stPill),
              el("td", null, acts),
            );
            return { node, valPill, stPill };
          },
          (row, it) => {
            const r = resolveSymbolValue(it.kind === "io" ? "%" + it.ref : it.ref, varMap, io);
            setText(row.valPill, r ? r.text : "\u2014");
            setClass(row.valPill, "pill mono" + (r && r.isBool && r.value ? " pill-ok" : ""));
            const f = it.kind === "io" ? forceMap.get(it.ref) : null;
            if (f) {
              setText(row.stPill, "FORCED " + formatValue(r && r.isBool ? "BOOL" : "INT", f.value));
              setClass(row.stPill, "pill pill-warn mono");
            } else {
              setText(row.stPill, r ? "Live" : "Not found");
              setClass(row.stPill, "muted");
            }
          },
        );
      },
    };
  }

  // ---------- page: Variables

  function variablesPage(root) {
    const view = table("Variables", ["Name", "Type", "Value", "Retain", "Refs"]);
    const sync = keyed(view.body);
    const count = el("span", { class: "note", role: "status" });
    let shown = [];

    function applyFilter() {
      let visible = 0;
      for (const row of shown) {
        row.node.hidden = !matchesFilter(row.name, state.filters.variables);
        if (!row.node.hidden) visible++;
      }
      setText(count, `${visible} of ${shown.length} variables`);
    }

    const path = (name) => "/api/variables/" + encodeURIComponent(name);

    function createRow(variable) {
      const { name, type } = variable;
      const row = { name, node: el("tr"), value: null };
      const valueCell = el("td");
      if (type === "BOOL") {
        const button = el("button", { type: "button", class: "toggle" });
        button.addEventListener("click", () => send("PUT", path(name), { value: !row.value }, `Set ${name} = ${!row.value}`));
        row.show = () => {
          setText(button, formatValue(type, row.value));
          setClass(button, "toggle" + (row.value ? " is-on" : ""));
          const next = formatValue(type, !row.value);
          setAttr(button, "title", "Set " + next);
          setAttr(button, "aria-label", `${name} is ${formatValue(type, row.value)}. Set ${next}`);
        };
        valueCell.append(button);
      } else {
        const input = el("input", {
          class: "value-input mono",
          "aria-label": "Value of " + name,
          title: "Enter writes, Escape cancels",
          autocomplete: "off",
          spellcheck: "false",
        });
        let dirty = false;
        let held = false;
        row.show = () => {
          const text = formatValue(type, row.value);
          if (dirty || held || input.value === text) return;
          input.value = text;
          if (document.activeElement === input) input.select();
        };
        const release = () => {
          dirty = false;
          held = false;
          input.removeAttribute("aria-invalid");
          row.show();
        };
        input.addEventListener("focus", () => { held = true; input.select(); });
        input.addEventListener("blur", release);
        input.addEventListener("input", () => { dirty = true; input.removeAttribute("aria-invalid"); });
        input.addEventListener("keydown", async (event) => {
          if (event.key === "Escape") {
            release();
            input.select();
          } else if (event.key === "Enter") {
            if (!dirty) { release(); input.select(); return; }
            const parsed = parseValue(type, input.value);
            if (!parsed.ok) {
              input.setAttribute("aria-invalid", "true");
              showError(`${name}: ${parsed.error}`);
              return;
            }
            const sent = input.value;
            const ok = await send("PUT", path(name), { value: parsed.value }, `Set ${name} = ${parsed.value}`);
            if (input.value !== sent) return;
            if (ok) {
              row.value = parsed.value;
              release();
              if (document.activeElement === input) input.select();
            } else {
              input.setAttribute("aria-invalid", "true");
            }
          }
        });
        valueCell.append(input);
      }
      const retain = el("td", { class: "nowrap" });
      const refBtn = el("button", { type: "button", class: "xref-btn", title: "Find all usages in project", onclick: () => openCrossReference(name) }, "Refs");
      row.node.append(el("td", { class: "name mono" }, name), el("td", { class: "nowrap" }, type), valueCell, retain, el("td", null, refBtn));
      row.retain = retain;
      return row;
    }

    const prefixIn = el("input", {
      type: "search",
      class: "in-sm mono",
      value: state.varsPrefix,
      placeholder: "Prefix (e.g. Main.Pusher)",
      autocomplete: "off",
      spellcheck: "false",
      style: "width:190px;",
    });
    prefixIn.addEventListener("change", () => {
      state.varsPrefix = prefixIn.value.trim();
      state.varsOffset = 0;
      poll();
    });
    const prevBtn = el("button", {
      type: "button",
      class: "sbtn",
      onclick: () => {
        state.varsOffset = Math.max(0, state.varsOffset - state.varsLimit);
        poll();
      },
    }, "\u2190 Prev");
    const nextBtn = el("button", {
      type: "button",
      class: "sbtn",
      onclick: () => {
        if (state.varsOffset + state.varsLimit < state.varsTotal) {
          state.varsOffset += state.varsLimit;
          poll();
        }
      },
    }, "Next \u2192");

    root.append(
      el("div", { class: "toolbar" },
        el("label", null, "Prefix", prefixIn),
        filterBox("variables", "Filter page...", applyFilter),
        prevBtn,
        nextBtn,
        count,
      ),
      view.node,
      el("p", { class: "note" }, "Supports all IEC types (BOOL, INT..ULINT, REAL/LREAL, TIME, STRING, enums). Press Enter to write, Escape to cancel."),
    );
    return {
      paths: () => {
        const q = new URLSearchParams({ offset: String(state.varsOffset), limit: String(state.varsLimit) });
        if (state.varsPrefix) q.set("prefix", state.varsPrefix);
        return { variables: "/api/variables?" + q.toString() };
      },
      update({ variables, variablesTotal }) {
        const list = Array.isArray(variables) ? variables : extractVariables(variables).variables;
        const total = typeof variablesTotal === "number" ? variablesTotal : list.length;
        prevBtn.disabled = state.varsOffset <= 0;
        nextBtn.disabled = state.varsOffset + list.length >= total;
        shown = [];
        sync(list, (v) => JSON.stringify([v.name, v.type]), createRow, (row, v) => {
          row.value = v.value;
          row.show();
          setText(row.retain, v.retain ? "RETAIN" : "No");
          shown.push(row);
        });
        applyFilter();
        const from = total ? state.varsOffset + 1 : 0;
        const to = state.varsOffset + list.length;
        setText(count, `Showing ${from}\u2013${to} of ${total} variables` + (state.staleValues ? " (stale)" : ""));
      },
    };
  }

  // ---------- page: I/O & Force Table

  function ioPage(root) {
    const view = table("I/O points", ["Address", "Tag", "Value", "Force status", "Actions"]);
    const sync = keyed(view.body);
    const count = el("span", { class: "note", role: "status" });
    let lastData = null;

    const seg = el("div", { class: "seg", role: "group", "aria-label": "I/O bank" });
    const kindBtns = {};
    for (const [key, meta] of Object.entries(KINDS)) {
      const btn = el("button", {
        type: "button",
        class: state.filters.ioKind === key ? "active" : "",
        onclick: () => {
          state.filters.ioKind = key;
          for (const [k, b] of Object.entries(kindBtns)) setClass(b, k === key ? "active" : "");
          if (lastData) renderIo(lastData);
        },
      }, meta.title);
      kindBtns[key] = btn;
      seg.append(btn);
    }

    function createRow(item) {
      const addrCell = el("td", { class: "mono name nowrap" }, "%" + item.addr);
      const tagCell = el("td", null, "\u2014");
      const valPill = el("span", { class: "pill mono" }, "\u2014");
      const frcPill = el("span", { class: "muted" }, "Normal");
      const actWrap = el("div", { class: "inline-actions" });

      if (item.kind !== "encoders") {
        if (KINDS[item.kind].bits) {
          actWrap.append(
            el("button", { type: "button", class: "sbtn", onclick: () => send("PUT", "/api/forces/" + item.addr, { value: true }, `Forced %${item.addr} = TRUE`) }, "Force 1"),
            el("button", { type: "button", class: "sbtn", onclick: () => send("PUT", "/api/forces/" + item.addr, { value: false }, `Forced %${item.addr} = FALSE`) }, "Force 0"),
          );
        } else {
          const numIn = el("input", { class: "value-input mono", style: "width:84px;", placeholder: "INT", "aria-label": "Force value for " + item.addr });
          actWrap.append(
            numIn,
            el("button", {
              type: "button",
              class: "sbtn",
              onclick: () => {
                const parsed = parseValue("INT", numIn.value);
                if (!parsed.ok) { showError(parsed.error); return; }
                send("PUT", "/api/forces/" + item.addr, { value: parsed.value }, `Forced %${item.addr} = ${parsed.value}`);
              },
            }, "Force"),
          );
        }
        const relBtn = el("button", {
          type: "button",
          class: "sbtn",
          onclick: () => send("DELETE", "/api/forces/" + item.addr, undefined, `Released force on %${item.addr}`),
        }, "Release");
        actWrap.append(relBtn, el("button", { type: "button", class: "xref-btn", title: "Find all usages in project", onclick: () => openCrossReference("%" + item.addr) }, "Refs"));
        const node = el("tr", null, addrCell, tagCell, el("td", null, valPill), el("td", null, frcPill), el("td", null, actWrap));
        return { node, tagCell, valPill, frcPill, relBtn };
      }
      const encRef = el("button", { type: "button", class: "xref-btn", title: "Find all usages in project", onclick: () => openCrossReference("%" + item.addr) }, "Refs");
      const node = el("tr", null, addrCell, tagCell, el("td", null, valPill), el("td", null, frcPill), el("td", null, encRef));
      return { node, tagCell, valPill, frcPill, relBtn: null };
    }

    function renderIo(data) {
      const kind = state.filters.ioKind;
      const meta = KINDS[kind];
      const tagMap = new Map((data.tags || []).map((t) => [normAddress(t.address), t]));
      const forceMap = new Map((data.forces || []).map((f) => [normAddress(f.address), f]));
      const items = [];
      for (let i = 0; i < meta.count; i++) {
        const addr = pointAddress(kind, i);
        const tag = tagMap.get(addr);
        const label = tag ? tag.name : "";
        if (state.filters.io && !matchesFilter(addr + " " + label, state.filters.io)) continue;
        items.push({ kind, index: i, addr, tag, force: forceMap.get(addr) || null, value: ioValue(data.io, kind, i) });
      }
      sync(items, (it) => it.addr, createRow, (row, it) => {
        setText(row.tagCell, it.tag ? it.tag.name : "\u2014");
        const valText = meta.bits ? (it.value ? "TRUE" : "FALSE") : formatValue("INT", it.value);
        setText(row.valPill, valText);
        setClass(row.valPill, "pill mono" + (meta.bits && it.value ? " pill-ok" : ""));
        if (it.force) {
          setText(row.frcPill, "FORCED " + formatValue(meta.bits ? "BOOL" : "INT", it.force.value));
          setClass(row.frcPill, "pill pill-warn mono");
          if (row.relBtn) row.relBtn.hidden = false;
        } else {
          setText(row.frcPill, "Normal");
          setClass(row.frcPill, "muted");
          if (row.relBtn) row.relBtn.hidden = true;
        }
      });
      setText(count, `${items.length} of ${meta.count} points`);
    }

    root.append(
      el("div", { class: "toolbar" },
        seg,
        filterBox("io", "Filter address or tag...", () => { if (lastData) renderIo(lastData); }),
        el("button", { type: "button", class: "sbtn", onclick: () => send("DELETE", "/api/forces", undefined, "Cleared all forces") }, "Unforce all"),
        count,
      ),
      view.node,
    );

    return {
      paths: () => ({ io: "/api/io", tags: "/api/tags", forces: "/api/forces" }),
      update(data) {
        lastData = data;
        renderIo(data);
      },
    };
  }

  // ---------- page: Editable PLC Tags + Load / Export tags.toml

  function serializeTagsToml(tags) {
    const esc = (s) => String(s || "").replace(/\\/g, "\\\\").replace(/"/g, '\\"');
    const out = ["# Symbolic PLC I/O Tags (Plain Text / Git-Native)"];
    for (const t of tags) {
      out.push(
        "",
        "[[tags]]",
        `name = "${esc(t.name)}"`,
        `address = "${esc(t.address)}"`,
        `type = "${esc(t.type)}"`,
        `safety = ${t.safety ? "true" : "false"}`,
        `comment = "${esc(t.comment)}"`,
      );
    }
    return out.join("\n") + "\n";
  }

  function tagsPage(root) {
    const view = table("PLC tags", ["Name", "Address", "Type", "Safety", "Live value", "Comment", "Actions"]);
    const sync = keyed(view.body);
    const count = el("span", { class: "note", role: "status" });
    const dirtyBadge = el("span", { class: "pill pill-warn", hidden: !state.tagsDirty }, "Unsaved changes");
    let rows = [];

    const inName = el("input", { class: "in-sm", placeholder: "Tag name", style: "width:160px;" });
    const inAddr = el("input", { class: "in-sm mono", placeholder: "%IX1.0", style: "width:84px;" });
    const inType = el("select", { class: "in-sm" }, el("option", null, "BOOL"), el("option", null, "INT"), el("option", null, "REAL"));
    const inSafe = el("input", { type: "checkbox" });
    const inCmt = el("input", { class: "in-sm", placeholder: "Comment", style: "flex:1; min-width:140px;" });

    function applyFilter() {
      let visible = 0;
      for (const r of rows) {
        r.node.hidden = !matchesFilter(r.search, state.filters.tags);
        if (!r.node.hidden) visible++;
      }
      setText(count, `${visible} of ${rows.length} tags`);
    }

    function addTagRow() {
      const name = inName.value.trim();
      const address = inAddr.value.trim();
      if (!name || !address) { showError("Tag name and address are required."); return; }
      if (!state.tagsDraft) state.tagsDraft = [];
      state.tagsDraft.push({ name, address, type: inType.value, safety: inSafe.checked, comment: inCmt.value.trim(), value: null });
      state.tagsDirty = true;
      dirtyBadge.hidden = false;
      inName.value = "";
      inAddr.value = "";
      inCmt.value = "";
      inSafe.checked = false;
      poll();
      addLog(`Added tag '${name}' (${address})`);
    }

    function exportTagsToml() {
      const list = state.tagsDraft || [];
      const href = "data:text/plain;charset=utf-8," + encodeURIComponent(serializeTagsToml(list));
      const a = el("a", { href, download: "tags.toml" });
      a.click();
      addLog(`Exported tags.toml (${list.length} tags)`);
    }

    root.append(
      el("div", { class: "toolbar" },
        filterBox("tags", "Filter tag name or address...", applyFilter),
        dirtyBadge,
        el("button", { type: "button", class: "sbtn sbtn-primary", onclick: exportTagsToml }, "Export tags.toml"),
        el("button", {
          type: "button",
          class: "sbtn",
          onclick: () => { state.tagsDraft = null; state.tagsDirty = false; dirtyBadge.hidden = true; poll(); addLog("Reset tags to live PLC table"); },
        }, "Reset to PLC"),
        count,
      ),
      el("div", { class: "tag-add-row" },
        inName, inAddr, inType,
        el("label", { class: "hw-check" }, inSafe, "Safety"),
        inCmt,
        el("button", { type: "button", class: "sbtn", onclick: addTagRow }, "+ Add tag"),
      ),
      view.node,
    );
    return {
      paths: () => ({ tags: "/api/tags", io: "/api/io" }),
      update({ tags, io }) {
        if (!state.tagsDraft && tags) state.tagsDraft = tags.map((t) => ({ ...t }));
        const list = state.tagsDraft || tags || [];
        const liveMap = new Map((tags || []).map((t) => [normAddress(t.address), t.value]));
        rows = [];
        sync(
          list,
          (t) => t.name + ":" + t.address,
          (t) => {
            const valPill = el("span", { class: "pill mono" }, "\u2014");
            const safeCell = el("td", null, t.safety ? el("span", { class: "pill pill-warn" }, "SAFETY") : el("span", { class: "muted" }, "Standard"));
            const delBtn = el("button", {
              type: "button",
              class: "sbtn sbtn-err",
              onclick: () => {
                state.tagsDraft = (state.tagsDraft || []).filter((x) => !(x.name === t.name && x.address === t.address));
                state.tagsDirty = true;
                dirtyBadge.hidden = false;
                poll();
              },
            }, "Delete");
            const node = el("tr", null,
              el("td", { class: "name" }, t.name),
              el("td", { class: "mono nowrap" }, t.address),
              el("td", { class: "mono nowrap" }, t.type),
              safeCell,
              el("td", null, valPill),
              el("td", { class: "muted" }, t.comment || ""),
              el("td", null, delBtn),
            );
            return { node, valPill, search: `${t.name} ${t.address} ${t.comment || ""}` };
          },
          (row, t) => {
            const resolved = resolveSymbolValue(t.address, new Map(), io);
            const liveVal = resolved ? resolved.value : liveMap.get(normAddress(t.address));
            setText(row.valPill, formatValue(t.type, liveVal));
            setClass(row.valPill, "pill mono" + (t.type === "BOOL" && liveVal ? " pill-ok" : ""));
            rows.push(row);
          },
        );
        applyFilter();
      },
    };
  }

  // ---------- page: PLC Supervisions & Alarms (alarms.toml + ISA-18.2 Live Engine)

  function serializeAlarmsToml(cfg) {
    const esc = (s) => String(s || "").replace(/\\/g, "\\\\").replace(/"/g, '\\"');
    const out = ["# PLC-Resident Supervisions & Alarms (alarms.toml)"];
    for (const c of cfg.classes || []) {
      out.push(
        "",
        "[[classes]]",
        `id = "${esc(c.id)}"`,
        `name = "${esc(c.name)}"`,
        `severity = "${esc(c.severity)}"`,
        `ack_required = ${c.ack_required ? "true" : "false"}`,
      );
    }
    for (const a of cfg.alarms || []) {
      out.push(
        "",
        "[[alarms]]",
        `id = ${Number(a.id) || 1000}`,
        `kind = "${esc(a.kind || "discrete")}"`,
        `class = "${esc(a.class || "error")}"`,
        `trigger = "${esc(a.trigger)}"`,
      );
      if ((a.kind || "discrete") === "discrete") {
        out.push(`when = ${a.when !== false ? "true" : "false"}`);
      } else {
        out.push(
          `operator = "${esc(a.operator || ">")}"`,
          `limit = ${Number(a.limit) || 0}`,
          `deadband = ${Number(a.deadband) || 0}`,
        );
      }
      out.push(
        `area = "${esc(a.area || "General")}"`,
        `text = "${esc(a.text)}"`,
      );
    }
    return out.join("\n") + "\n";
  }

  function parseAlarmsToml(raw) {
    const classes = [];
    const alarms = [];
    let cur = null;
    const unq = (v) => {
      const t = v.trim();
      return t.startsWith('"') && t.endsWith('"') ? t.slice(1, -1).replace(/\\"/g, '"').replace(/\\\\/g, "\\") : t;
    };
    for (const line of String(raw).split(/\r?\n/)) {
      const t = line.split("#")[0].trim();
      if (!t) continue;
      if (t === "[[classes]]") {
        cur = { _sec: "cls", id: "error", name: "Errors", severity: "FAULT", ack_required: true };
        classes.push(cur);
        continue;
      }
      if (t === "[[alarms]]") {
        cur = { _sec: "alm", id: 1000 + alarms.length + 1, kind: "discrete", class: "error", trigger: "%IX0.0", when: true, operator: ">", limit: 0, deadband: 0, area: "General", text: "" };
        alarms.push(cur);
        continue;
      }
      if (t.startsWith("[")) { cur = null; continue; }
      const eq = t.indexOf("=");
      if (eq < 0 || !cur) continue;
      const k = t.slice(0, eq).trim();
      const v = t.slice(eq + 1).trim();
      if (cur._sec === "cls") {
        if (k === "id" || k === "name" || k === "severity") cur[k] = unq(v);
        else if (k === "ack_required") cur.ack_required = v === "true";
      } else if (cur._sec === "alm") {
        if (["kind", "class", "trigger", "operator", "area", "text"].includes(k)) cur[k] = unq(v);
        else if (k === "id") cur.id = parseInt(v, 10) || cur.id;
        else if (k === "when") cur.when = v === "true";
        else if (k === "limit" || k === "deadband") cur[k] = Number(v) || 0;
      }
    }
    for (const x of classes) delete x._sec;
    for (const x of alarms) delete x._sec;
    return { classes: classes.length ? classes : DEFAULT_ALARM_CONFIG.classes, alarms };
  }

  function evalSingleAlarmCondition(alarm, prevActive, varMap, io) {
    const res = resolveSymbolValue(alarm.trigger, varMap, io);
    if (!res) return { triggered: false, liveText: "Not found" };
    if ((alarm.kind || "discrete") === "discrete") {
      const bit = Boolean(res.value);
      return { triggered: bit === Boolean(alarm.when !== false), liveText: res.text };
    }
    const val = Number(res.value);
    if (!Number.isFinite(val)) return { triggered: false, liveText: res.text };
    const lim = Number(alarm.limit) || 0;
    const db = Math.max(0, Number(alarm.deadband) || 0);
    const op = alarm.operator || ">";
    let triggered = false;
    if (op === ">") triggered = prevActive ? val > lim - db : val > lim;
    else if (op === ">=") triggered = prevActive ? val >= lim - db : val >= lim;
    else if (op === "<") triggered = prevActive ? val < lim + db : val < lim;
    else if (op === "<=") triggered = prevActive ? val <= lim + db : val <= lim;
    return { triggered, liveText: res.text };
  }

  function refreshPlcAlarms(data) {
    if (state.runtimeAlarmsMode && Array.isArray(data && data.alarms)) {
      state.activeAlarms = data.alarms;
    } else {
      const variables = (data && data.variables) || state.lastVariables || [];
      const io = (data && data.io) || state.lastIo;
      const varMap = new Map(variables.map((v) => [v.name.toLowerCase(), v]));
      const clsMap = new Map((state.alarmConfig.classes || []).map((c) => [c.id, c]));
      const activeList = [];

      for (const a of state.alarmConfig.alarms || []) {
        const cls = clsMap.get(a.class) || { id: a.class, name: a.class, severity: "WARN", ack_required: false };
        let rt = state.alarmRuntime.get(a.id);
        if (!rt) {
          rt = { active: false, acked: true, since_ms: 0, since_cycle: 0, liveText: "\u2014" };
          state.alarmRuntime.set(a.id, rt);
        }
        const ev = evalSingleAlarmCondition(a, rt.active, varMap, io);
        rt.liveText = ev.liveText;
        if (ev.triggered && !rt.active) {
          rt.active = true;
          rt.acked = !cls.ack_required;
          rt.since_ms = Date.now();
          rt.since_cycle = state.status ? state.status.cycle : 0;
        } else if (!ev.triggered && rt.active) {
          rt.active = false;
          if (!cls.ack_required) rt.acked = true;
        }
        if (rt.active || (cls.ack_required && !rt.acked)) {
          const state_label = rt.active
            ? (rt.acked ? (cls.ack_required ? "Active (Acked)" : "Active") : "Incoming (Unacked)")
            : "Cleared (Unacked)";
          activeList.push({
            id: a.id,
            state_label,
            active: rt.active,
            acked: rt.acked,
            ack_required: Boolean(cls.ack_required),
            class_name: cls.name,
            severity: cls.severity || "WARN",
            area: a.area || "General",
            trigger: a.trigger,
            text: a.text,
            since_ms: rt.since_ms || Date.now(),
            since_cycle: rt.since_cycle,
          });
        }
      }
      activeList.sort((x, y) => eventRank(y.severity) - eventRank(x.severity) || y.since_ms - x.since_ms);
      state.activeAlarms = activeList;
    }

    const badge = $("treeAlarmCount");
    if (badge) {
      const count = state.activeAlarms.length;
      badge.hidden = count === 0;
      setClass(badge, "al-badge");
      setText(badge, String(count));
    }
  }

  async function acknowledgePlcAlarm(id) {
    if (state.runtimeAlarmsMode) {
      await send("POST", `/api/alarms/${encodeURIComponent(id)}/ack`, {}, `Acknowledged PLC alarm ${id}`);
      return;
    }
    const rt = state.alarmRuntime.get(id);
    if (rt) rt.acked = true;
    refreshPlcAlarms({});
    addLog(`Acknowledged PLC alarm #${id}`);
    if (state.page === "alarms" && state.view) state.view.update({});
    if (state.kioskOpen && state.kioskUpdater) {
      state.kioskUpdater.update({ variables: state.lastVariables, io: state.lastIo, events: state.lastEvents });
    }
  }

  async function acknowledgeAllPlcAlarms() {
    if (state.runtimeAlarmsMode) {
      await send("POST", "/api/alarms/ack", {}, "Acknowledged all PLC alarms");
      return;
    }
    for (const rt of state.alarmRuntime.values()) rt.acked = true;
    refreshPlcAlarms({});
    addLog("Acknowledged all PLC alarms");
    if (state.page === "alarms" && state.view) state.view.update({});
  }

  function alarmsPage(root) {
    const importInput = el("input", { type: "file", accept: ".toml,.txt", hidden: true });
    function remountAlarms() {
      const p = $("page");
      p.replaceChildren();
      state.view = alarmsPage(p);
      poll();
    }

    importInput.addEventListener("change", async () => {
      const f = importInput.files && importInput.files[0];
      if (!f) return;
      const parsed = parseAlarmsToml(await f.text());
      if (parsed.alarms.length) {
        state.alarmConfig = parsed;
        state.alarmRuntime.clear();
        saveAlarmConfig();
        refreshPlcAlarms({});
        remountAlarms();
        addLog(`Imported ${parsed.alarms.length} PLC alarms from ${f.name}`);
      } else {
        showError(`No [[alarms]] entries found in ${f.name}`);
      }
      importInput.value = "";
    });

    function exportAlarmsToml() {
      const href = "data:text/plain;charset=utf-8," + encodeURIComponent(serializeAlarmsToml(state.alarmConfig));
      el("a", { href, download: "alarms.toml" }).click();
      addLog(`Exported alarms.toml (${state.alarmConfig.alarms.length} alarms)`);
    }

    const tabs = [
      ["active", `Active alarms (${state.activeAlarms.length})`],
      ["discrete", "Discrete alarms"],
      ["analog", "Analog supervisions"],
      ["classes", "Alarm classes"],
    ];
    const seg = el("div", { class: "seg" },
      ...tabs.map(([k, lbl]) => el("button", {
        type: "button",
        class: state.alarmTab === k ? "active" : "",
        onclick: () => { state.alarmTab = k; remountAlarms(); },
      }, lbl)),
    );

    const ackAllBtn = state.alarmTab === "active"
      ? el("button", { type: "button", class: "sbtn sbtn-primary", onclick: acknowledgeAllPlcAlarms }, "Acknowledge all")
      : null;

    root.append(
      importInput,
      el("div", { class: "toolbar" },
        seg,
        ackAllBtn,
        el("span", { class: "tb-spacer" }),
        el("button", { type: "button", class: "sbtn", title: "Import alarms.toml", onclick: () => importInput.click() }, "Import"),
        el("button", { type: "button", class: "sbtn", title: "Export alarms.toml", onclick: exportAlarmsToml }, "Export .toml"),
      ),
    );

    // SUB-TAB 1: LIVE ACTIVE & LATCHED PLC ALARMS
    if (state.alarmTab === "active") {
      const activeBtnRef = seg.children[0];
      const view = table("Active PLC alarms", ["ID", "State", "Class", "Area", "Trigger", "Time / Cycle", "Alarm text", "Action"]);
      const emptyNote = el("p", { class: "note" }, "No active or unacknowledged PLC alarms. (Tip: toggle %IX0.7 or %IX0.6 or set %IW64 > 25000 in Online tools \u2192 PLCSIM to test live triggering & latching.)");
      root.append(view.node, emptyNote);

      function renderActive() {
        setText(activeBtnRef, `Active alarms (${state.activeAlarms.length})`);
        view.body.replaceChildren();
        emptyNote.hidden = state.activeAlarms.length > 0;
        for (const al of state.activeAlarms) {
          const rank = eventRank(al.severity);
          const clsPill = el("span", { class: "pill " + (rank === 2 ? "pill-err" : rank === 1 ? "pill-warn" : "pill-ok") }, al.class_name);
          const stPill = el("span", { class: "pill " + (!al.acked ? "pill-warn" : al.active ? "pill-err" : "") }, al.state_label);
          const ackCell = el("td");
          if (!al.acked) {
            ackCell.append(el("button", {
              type: "button",
              class: "sbtn sbtn-primary",
              onclick: () => acknowledgePlcAlarm(al.id),
            }, "Acknowledge"));
          } else {
            ackCell.append(el("span", { class: "muted" }, "Acked"));
          }
          view.body.append(el("tr", null,
            el("td", { class: "mono name" }, String(al.id)),
            el("td", null, stPill),
            el("td", null, clsPill),
            el("td", null, al.area),
            el("td", { class: "mono" }, al.trigger),
            el("td", { class: "mono nowrap" }, `${new Date(al.since_ms).toTimeString().slice(0, 8)} (cyc ${al.since_cycle})`),
            el("td", { class: "name" }, al.text),
            ackCell,
          ));
        }
      }
      renderActive();
      return {
        paths: () => ({ variables: "/api/variables", io: "/api/io" }),
        update() { renderActive(); },
      };
    }

    // SUB-TAB 2: DISCRETE ALARMS EDITOR
    if (state.alarmTab === "discrete") {
      const nextId = () => Math.max(1000, ...state.alarmConfig.alarms.map((a) => Number(a.id) || 0)) + 1;
      const inId = el("input", { class: "in-sm mono", type: "number", value: String(nextId()), style: "width:74px;", placeholder: "ID" });
      const inCls = el("select", { class: "in-sm" }, ...state.alarmConfig.classes.map((c) => el("option", { value: c.id }, c.name)));
      const inTrig = el("input", { class: "in-sm mono", placeholder: "Trigger (%IX0.2 or Var)", style: "width:155px;" });
      const inWhen = el("select", { class: "in-sm" },
        el("option", { value: "true" }, "When = TRUE"),
        el("option", { value: "false" }, "When = FALSE"),
      );
      const inArea = el("input", { class: "in-sm", placeholder: "Area (e.g. Safety)", style: "width:120px;" });
      const inText = el("input", { class: "in-sm", placeholder: "Operator alarm text...", style: "flex:1; min-width:180px;" });

      const addRow = el("div", { class: "tag-add-row" },
        inId, inCls, inTrig, inWhen, inArea, inText,
        el("button", {
          type: "button",
          class: "sbtn sbtn-primary",
          onclick: () => {
            if (!inTrig.value.trim() || !inText.value.trim()) { showError("Trigger and alarm text are required."); return; }
            state.alarmConfig.alarms.push({
              id: Number(inId.value) || nextId(),
              kind: "discrete",
              class: inCls.value,
              trigger: inTrig.value.trim(),
              when: inWhen.value === "true",
              operator: "==",
              limit: 0,
              deadband: 0,
              area: inArea.value.trim() || "General",
              text: inText.value.trim(),
            });
            saveAlarmConfig();
            refreshPlcAlarms({});
            remountAlarms();
            addLog(`Added discrete PLC alarm #${inId.value}`);
          },
        }, "+ Add alarm"),
      );

      const view = table("Discrete PLC alarms", ["ID", "Class", "Trigger", "Condition", "Area", "Alarm text", "Live signal", ""]);
      const liveCells = [];
      for (const a of state.alarmConfig.alarms.filter((x) => (x.kind || "discrete") === "discrete")) {
        const clsSel = el("select", { class: "in-sm" }, ...state.alarmConfig.classes.map((c) => el("option", { value: c.id }, c.name)));
        clsSel.value = a.class;
        clsSel.addEventListener("change", () => { a.class = clsSel.value; saveAlarmConfig(); refreshPlcAlarms({}); });

        const trigIn = el("input", { class: "in-sm mono", value: a.trigger, style: "width:120px;" });
        trigIn.addEventListener("change", () => { a.trigger = trigIn.value.trim(); saveAlarmConfig(); refreshPlcAlarms({}); });

        const whenSel = el("select", { class: "in-sm" }, el("option", { value: "true" }, "= TRUE"), el("option", { value: "false" }, "= FALSE"));
        whenSel.value = a.when !== false ? "true" : "false";
        whenSel.addEventListener("change", () => { a.when = whenSel.value === "true"; saveAlarmConfig(); refreshPlcAlarms({}); });

        const areaIn = el("input", { class: "in-sm", value: a.area || "", style: "width:100px;" });
        areaIn.addEventListener("change", () => { a.area = areaIn.value.trim(); saveAlarmConfig(); });

        const txtIn = el("input", { class: "in-sm", value: a.text || "", style: "width:100%; min-width:200px;" });
        txtIn.addEventListener("change", () => { a.text = txtIn.value; saveAlarmConfig(); refreshPlcAlarms({}); });

        const livePill = el("span", { class: "pill mono" }, "\u2014");
        liveCells.push([a, livePill]);

        view.body.append(el("tr", null,
          el("td", { class: "mono name" }, String(a.id)),
          el("td", null, clsSel),
          el("td", null, trigIn),
          el("td", null, whenSel),
          el("td", null, areaIn),
          el("td", null, txtIn),
          el("td", null, livePill),
          el("td", null, el("button", {
            type: "button",
            class: "sbtn sbtn-err",
            onclick: () => {
              state.alarmConfig.alarms = state.alarmConfig.alarms.filter((x) => x.id !== a.id);
              state.alarmRuntime.delete(a.id);
              saveAlarmConfig();
              refreshPlcAlarms({});
              remountAlarms();
            },
          }, "Delete")),
        ));
      }
      root.append(addRow, view.node);
      return {
        paths: () => ({ variables: "/api/variables", io: "/api/io" }),
        update() {
          for (const [a, pill] of liveCells) {
            const rt = state.alarmRuntime.get(a.id);
            setText(pill, rt ? rt.liveText : "\u2014");
            setClass(pill, "pill mono" + (rt && rt.active ? " pill-err" : ""));
          }
        },
      };
    }

    // SUB-TAB 3: ANALOG SUPERVISIONS EDITOR
    if (state.alarmTab === "analog") {
      const nextId = () => Math.max(2000, ...state.alarmConfig.alarms.map((a) => Number(a.id) || 0)) + 1;
      const inId = el("input", { class: "in-sm mono", type: "number", value: String(nextId()), style: "width:74px;" });
      const inCls = el("select", { class: "in-sm" }, ...state.alarmConfig.classes.map((c) => el("option", { value: c.id }, c.name)));
      const inTrig = el("input", { class: "in-sm mono", placeholder: "Signal (%IW64 or Var)", style: "width:140px;" });
      const inOp = el("select", { class: "in-sm mono" }, ...[">", ">=", "<", "<="].map((op) => el("option", { value: op }, op)));
      const inLim = el("input", { class: "in-sm mono", type: "number", value: "25000", style: "width:88px;", placeholder: "Limit" });
      const inDb = el("input", { class: "in-sm mono", type: "number", value: "500", style: "width:76px;", placeholder: "Deadband" });
      const inArea = el("input", { class: "in-sm", placeholder: "Area", style: "width:100px;" });
      const inText = el("input", { class: "in-sm", placeholder: "Operator alarm text...", style: "flex:1; min-width:160px;" });

      const addRow = el("div", { class: "tag-add-row" },
        inId, inCls, inTrig, inOp, inLim, inDb, inArea, inText,
        el("button", {
          type: "button",
          class: "sbtn sbtn-primary",
          onclick: () => {
            if (!inTrig.value.trim() || !inText.value.trim()) { showError("Signal and alarm text are required."); return; }
            state.alarmConfig.alarms.push({
              id: Number(inId.value) || nextId(),
              kind: "analog",
              class: inCls.value,
              trigger: inTrig.value.trim(),
              when: true,
              operator: inOp.value,
              limit: Number(inLim.value) || 0,
              deadband: Math.max(0, Number(inDb.value) || 0),
              area: inArea.value.trim() || "Analog",
              text: inText.value.trim(),
            });
            saveAlarmConfig();
            refreshPlcAlarms({});
            remountAlarms();
            addLog(`Added analog supervision #${inId.value}`);
          },
        }, "+ Add supervision"),
      );

      const view = table("Analog PLC supervisions", ["ID", "Class", "Signal", "Op", "Limit", "Deadband", "Area", "Alarm text", "Live", ""]);
      const liveCells = [];
      for (const a of state.alarmConfig.alarms.filter((x) => x.kind === "analog")) {
        const clsSel = el("select", { class: "in-sm" }, ...state.alarmConfig.classes.map((c) => el("option", { value: c.id }, c.name)));
        clsSel.value = a.class;
        clsSel.addEventListener("change", () => { a.class = clsSel.value; saveAlarmConfig(); refreshPlcAlarms({}); });

        const trigIn = el("input", { class: "in-sm mono", value: a.trigger, style: "width:105px;" });
        trigIn.addEventListener("change", () => { a.trigger = trigIn.value.trim(); saveAlarmConfig(); refreshPlcAlarms({}); });

        const opSel = el("select", { class: "in-sm mono" }, ...[">", ">=", "<", "<="].map((op) => el("option", { value: op }, op)));
        opSel.value = a.operator || ">";
        opSel.addEventListener("change", () => { a.operator = opSel.value; saveAlarmConfig(); refreshPlcAlarms({}); });

        const limIn = el("input", { class: "in-sm mono", type: "number", value: String(a.limit ?? 0), style: "width:82px;" });
        limIn.addEventListener("change", () => { a.limit = Number(limIn.value) || 0; saveAlarmConfig(); refreshPlcAlarms({}); });

        const dbIn = el("input", { class: "in-sm mono", type: "number", value: String(a.deadband ?? 0), style: "width:72px;" });
        dbIn.addEventListener("change", () => { a.deadband = Math.max(0, Number(dbIn.value) || 0); saveAlarmConfig(); refreshPlcAlarms({}); });

        const areaIn = el("input", { class: "in-sm", value: a.area || "", style: "width:92px;" });
        areaIn.addEventListener("change", () => { a.area = areaIn.value.trim(); saveAlarmConfig(); });

        const txtIn = el("input", { class: "in-sm", value: a.text || "", style: "width:100%; min-width:170px;" });
        txtIn.addEventListener("change", () => { a.text = txtIn.value; saveAlarmConfig(); refreshPlcAlarms({}); });

        const livePill = el("span", { class: "pill mono" }, "\u2014");
        liveCells.push([a, livePill]);

        view.body.append(el("tr", null,
          el("td", { class: "mono name" }, String(a.id)),
          el("td", null, clsSel),
          el("td", null, trigIn),
          el("td", null, opSel),
          el("td", null, limIn),
          el("td", null, dbIn),
          el("td", null, areaIn),
          el("td", null, txtIn),
          el("td", null, livePill),
          el("td", null, el("button", {
            type: "button",
            class: "sbtn sbtn-err",
            onclick: () => {
              state.alarmConfig.alarms = state.alarmConfig.alarms.filter((x) => x.id !== a.id);
              state.alarmRuntime.delete(a.id);
              saveAlarmConfig();
              refreshPlcAlarms({});
              remountAlarms();
            },
          }, "Delete")),
        ));
      }
      root.append(addRow, view.node);
      return {
        paths: () => ({ variables: "/api/variables", io: "/api/io" }),
        update() {
          for (const [a, pill] of liveCells) {
            const rt = state.alarmRuntime.get(a.id);
            setText(pill, rt ? rt.liveText : "\u2014");
            setClass(pill, "pill mono" + (rt && rt.active ? " pill-warn" : ""));
          }
        },
      };
    }

    // SUB-TAB 4: ALARM CLASSES EDITOR
    const inCid = el("input", { class: "in-sm mono", placeholder: "Class ID (e.g. safety)", style: "width:150px;" });
    const inCname = el("input", { class: "in-sm", placeholder: "Display name (e.g. Safety Fault)", style: "width:200px;" });
    const inCsev = el("select", { class: "in-sm" }, ...SEVERITIES.map((s) => el("option", { value: s }, s)));
    const inCack = el("input", { type: "checkbox" });
    inCack.checked = true;

    const addClsRow = el("div", { class: "tag-add-row" },
      inCid, inCname, inCsev,
      el("label", { class: "hw-check" }, inCack, "Operator acknowledgment required"),
      el("button", {
        type: "button",
        class: "sbtn sbtn-primary",
        onclick: () => {
          const id = inCid.value.trim().toLowerCase().replace(/[^a-z0-9_-]/g, "");
          if (!id || !inCname.value.trim()) { showError("Class ID and display name are required."); return; }
          if (state.alarmConfig.classes.some((c) => c.id === id)) { showError(`Class '${id}' already exists.`); return; }
          state.alarmConfig.classes.push({ id, name: inCname.value.trim(), severity: inCsev.value, ack_required: inCack.checked });
          saveAlarmConfig();
          remountAlarms();
          addLog(`Added alarm class '${id}'`);
        },
      }, "+ Add class"),
    );

    const clsView = table("PLC alarm classes", ["Class ID", "Display name", "Severity", "Acknowledgment", ""]);
    for (const c of state.alarmConfig.classes) {
      const nameIn = el("input", { class: "in-sm", value: c.name });
      nameIn.addEventListener("change", () => { c.name = nameIn.value.trim() || c.id; saveAlarmConfig(); refreshPlcAlarms({}); });

      const sevSel = el("select", { class: "in-sm" }, ...SEVERITIES.map((s) => el("option", { value: s }, s)));
      sevSel.value = c.severity || "WARN";
      sevSel.addEventListener("change", () => { c.severity = sevSel.value; saveAlarmConfig(); refreshPlcAlarms({}); });

      const ackChk = el("input", { type: "checkbox" });
      ackChk.checked = Boolean(c.ack_required);
      ackChk.addEventListener("change", () => { c.ack_required = ackChk.checked; saveAlarmConfig(); refreshPlcAlarms({}); });

      clsView.body.append(el("tr", null,
        el("td", { class: "mono name" }, c.id),
        el("td", null, nameIn),
        el("td", null, sevSel),
        el("td", null, el("label", { class: "hw-check" }, ackChk, "Require Ack (latch until acknowledged)")),
        el("td", null, state.alarmConfig.classes.length > 1
          ? el("button", {
              type: "button",
              class: "sbtn sbtn-err",
              onclick: () => {
                state.alarmConfig.classes = state.alarmConfig.classes.filter((x) => x.id !== c.id);
                saveAlarmConfig();
                remountAlarms();
              },
            }, "Delete")
          : el("span", { class: "muted" }, "Default")),
      ));
    }
    root.append(addClsRow, clsView.node);
    return {
      paths: () => ({}),
      update() {},
    };
  }

  // ---------- page: Device Configuration (3-Pane TIA Interactive Editor)

  const HW_CATALOG = [
    { module: "EK1100", part_number: "EtherCAT Coupler", role: "Bus Coupler", category: "Fieldbus", address_range: "E-Bus", description: "100BASE-TX EtherCAT coupler and E-bus power feed" },
    { module: "EL1008", part_number: "8x DI 24VDC", role: "Digital Input", category: "Digital I/O", address_range: "%IX1.0 .. %IX1.7", description: "8-channel 24VDC digital input terminal" },
    { module: "EL1809", part_number: "16x DI 24VDC", role: "Digital Input", category: "Digital I/O", address_range: "%IX1.0 .. %IX2.7", description: "16-channel 24VDC digital input terminal" },
    { module: "EL2008", part_number: "8x DO 24VDC", role: "Digital Output", category: "Digital I/O", address_range: "%QX1.0 .. %QX1.7", description: "8-channel 24VDC 0.5A digital output terminal" },
    { module: "EL2809", part_number: "16x DO 24VDC", role: "Digital Output", category: "Digital I/O", address_range: "%QX1.0 .. %QX2.7", description: "16-channel 24VDC 0.5A digital output terminal" },
    { module: "EL3004", part_number: "4x AI +/-10V / RTD", role: "Analog Input", category: "Analog I/O", address_range: "%IW64 .. %IW70", description: "4-channel 16-bit analog input terminal" },
    { module: "EL4004", part_number: "4x AO 0..10V", role: "Analog Output", category: "Analog I/O", address_range: "%QW64 .. %QW70", description: "4-channel 12-bit analog output terminal" },
    { module: "EL5101", part_number: "Incremental Encoder / HSC", role: "Encoder / Counter", category: "Encoders & HSC", address_range: "Encoder0 (32-bit ABZ)", description: "32-bit incremental ABZ encoder and high-speed counter" },
    { module: "EL5001", part_number: "SSI Absolute Encoder", role: "Encoder / Counter", category: "Encoders & HSC", address_range: "Encoder1 (SSI)", description: "1-channel SSI absolute encoder interface" },
    { module: "CiA402-Axis", part_number: "Servo Drive CSP", role: "Motion Axis", category: "Drives & Motion", address_range: "EtherCAT.Slave", description: "EtherCAT CiA 402 Cyclic Synchronous Position servo drive" },
    { module: "ModbusTCP-IO", part_number: "Modbus TCP Coupler", role: "Remote I/O", category: "Fieldbus", address_range: "192.168.1.50:502", description: "Remote Modbus TCP I/O coupler" },
  ];

  function serializeMachineToml(plc, slots) {
    const esc = (s) => String(s || "").replace(/\\/g, "\\\\").replace(/"/g, '\\"');
    const lines = [
      "# rust-plc Machine & Hardware Rack Specification (Plain Text / Git-Native)",
      "",
      "[plc]",
      `name = "${esc(plc.name)}"`,
      `model = "${esc(plc.model)}"`,
      `scan_period_us = ${Number(plc.scan_period_us) || 1000}`,
      `fieldbus = "${esc(plc.fieldbus)}"`,
      `interface = "${esc(plc.interface)}"`,
      `dc_sync0 = ${plc.dc_sync0 ? "true" : "false"}`,
    ];
    slots.forEach((m, i) => {
      lines.push(
        "",
        "[[rack.slots]]",
        `slot = ${i}`,
        `module = "${esc(m.module)}"`,
        `part_number = "${esc(m.part_number)}"`,
        `role = "${esc(m.role)}"`,
      );
      if (m.address_range) lines.push(`address_range = "${esc(m.address_range)}"`);
      lines.push(`description = "${esc(m.description)}"`);
    });
    return lines.join("\n") + "\n";
  }

  function parseMachineTomlClient(raw) {
    const plc = { name: "PLC_1", model: "Linux PREEMPT_RT Soft-PLC (x86_64)", scan_period_us: 1000, fieldbus: "ethercat", interface: "enp2s0", dc_sync0: false };
    const slots = [];
    let sec = "";
    const unq = (v) => {
      const t = v.trim();
      return t.startsWith('"') && t.endsWith('"') ? t.slice(1, -1).replace(/\\"/g, '"').replace(/\\\\/g, "\\") : t;
    };
    for (const line of String(raw).split(/\r?\n/)) {
      const t = line.trim();
      if (!t || t.startsWith("#")) continue;
      if (t === "[plc]") { sec = "plc"; continue; }
      if (t === "[[rack.slots]]") {
        sec = "slot";
        slots.push({ slot: slots.length, module: "", part_number: "", role: "", address_range: "", description: "" });
        continue;
      }
      if (t.startsWith("[")) { sec = ""; continue; }
      const eq = t.indexOf("=");
      if (eq < 0) continue;
      const k = t.slice(0, eq).trim();
      const v = t.slice(eq + 1).trim();
      if (sec === "plc") {
        if (k === "name" || k === "model" || k === "fieldbus" || k === "interface") plc[k] = unq(v);
        else if (k === "scan_period_us") plc.scan_period_us = parseInt(v, 10) || 1000;
        else if (k === "dc_sync0") plc.dc_sync0 = v === "true";
      } else if (sec === "slot" && slots.length) {
        const s = slots[slots.length - 1];
        if (k === "module" || k === "part_number" || k === "role" || k === "address_range" || k === "description") s[k] = unq(v);
      }
    }
    slots.forEach((s, i) => { s.slot = i; });
    return { plc, slots };
  }

  function hardwarePage(root) {
    const fileInput = el("input", { type: "file", accept: ".toml,.txt", hidden: true });
    const dirtyBadge = el("span", { class: "pill pill-warn", hidden: !state.hwDirty }, "Unsaved changes");
    const rackBanner = el("div", { class: "rack-check ok" }, "Checking hardware rack...");
    const dinSlots = el("div", { class: "din-slots" });
    const propsTitle = el("span", { class: "muted" }, "");
    const propsBody = el("div", { class: "hw-pane-body" });
    const propsPane = el("section", { id: "hwPropsPane", class: "hw-props-pane" + (state.hwPropsCollapsed ? " collapsed" : "") });
    const propsBtn = el("button", {
      type: "button",
      class: "icon-btn",
      "aria-label": "Collapse or expand properties",
      onclick: () => {
        state.hwPropsCollapsed = !state.hwPropsCollapsed;
        propsPane.classList.toggle("collapsed", state.hwPropsCollapsed);
        setText(propsBtn, state.hwPropsCollapsed ? "\u25b2" : "\u25bc");
      },
    }, state.hwPropsCollapsed ? "\u25b2" : "\u25bc");
    propsPane.append(
      el("div", { class: "hw-pane-head" }, el("div", null, el("span", { class: "hw-pane-tab" }, "Properties"), " ", propsTitle), propsBtn),
      propsBody,
    );

    const catSearch = el("input", {
      type: "search",
      class: "in-sm",
      placeholder: "Filter modules (e.g. EL1008, Analog)...",
      value: state.hwCatFilter,
      "aria-label": "Filter hardware catalog",
    });
    const catList = el("div", { class: "cat-list" });
    const catPane = el("div", { style: "display:flex; flex-direction:column; flex:1; min-height:0;" },
      el("div", { class: "hw-cat-search" }, catSearch),
      catList,
    );
    setContextTaskCard("Catalog", "Hardware catalog", catPane, true);

    const splitH = el("div", { class: "split-h" });
    bindDrag(splitH, (ev) => {
      if (state.hwPropsCollapsed) return;
      const rect = propsPane.parentElement.getBoundingClientRect();
      propsPane.style.height = Math.min(Math.max(rect.bottom - ev.clientY, 120), Math.max(220, rect.height - 160)) + "px";
    });

    function markDirty() {
      state.hwDirty = true;
      dirtyBadge.hidden = false;
    }

    function exportMachineToml() {
      if (!state.hwDraft) return;
      const text = serializeMachineToml(state.hwPlc, state.hwDraft);
      const href = "data:text/plain;charset=utf-8," + encodeURIComponent(text);
      const a = el("a", { href, download: "machine.toml" });
      a.click();
      addLog(`Exported machine.toml (${state.hwDraft.length} slots)`);
    }

    fileInput.addEventListener("change", async () => {
      const f = fileInput.files && fileInput.files[0];
      if (!f) return;
      const parsed = parseMachineTomlClient(await f.text());
      if (parsed.slots.length) {
        state.hwPlc = parsed.plc;
        state.hwDraft = parsed.slots;
        state.selectedSlot = 0;
        markDirty();
        renderRail();
        renderProps();
        addLog(`Loaded ${f.name} (${parsed.slots.length} slots)`);
      } else {
        showError("Could not find any [[rack.slots]] in " + f.name);
      }
      fileInput.value = "";
    });

    root.append(
      fileInput,
      el("div", { class: "hw-center" },
        el("div", { class: "hw-canvas" },
          el("div", { class: "toolbar" },
            el("strong", null, "DIN-Rail Rack"),
            dirtyBadge,
            el("span", { class: "tb-spacer" }),
            el("button", { type: "button", class: "sbtn", onclick: () => fileInput.click() }, "Import machine.toml"),
            el("button", { type: "button", class: "sbtn sbtn-primary", onclick: exportMachineToml }, "Export machine.toml"),
            el("button", {
              type: "button",
              class: "sbtn",
              onclick: () => {
                state.hwDraft = null;
                state.hwDirty = false;
                dirtyBadge.hidden = true;
                poll();
                addLog("Reset hardware rack to live PLC configuration");
              },
            }, "Reset to PLC"),
          ),
          el("div", { class: "din-wrap" }, el("div", { class: "din-bar" }), dinSlots),
          rackBanner,
        ),
        splitH,
        propsPane,
      ),
    );

    function renderCatalog() {
      catList.replaceChildren();
      const q = state.hwCatFilter;
      for (const item of HW_CATALOG) {
        if (q && !matchesFilter(`${item.module} ${item.part_number} ${item.category}`, q)) continue;
        catList.append(el("div", { class: "cat-item" },
          el("div", null,
            el("div", null, el("strong", null, item.module), el("span", { class: "muted" }, " \u2014 " + item.part_number)),
            el("div", { class: "cat-meta" }, item.category + " \u00b7 ", el("span", { class: "mono" }, item.address_range)),
          ),
          el("button", {
            type: "button",
            class: "sbtn",
            onclick: () => {
              if (!state.hwDraft) state.hwDraft = [];
              const idx = state.hwDraft.length;
              state.hwDraft.push({
                slot: idx,
                module: item.module,
                part_number: item.part_number,
                role: item.role,
                address_range: item.address_range,
                description: item.description,
              });
              state.selectedSlot = idx;
              markDirty();
              renderRail();
              renderProps();
              addLog(`Added ${item.module} to Slot ${idx}`);
            },
          }, "+ Add"),
        ));
      }
    }

    catSearch.addEventListener("input", () => {
      state.hwCatFilter = catSearch.value;
      renderCatalog();
    });
    renderCatalog();

    function renderRail() {
      const slots = state.hwDraft || [];
      const check = validateHardwareRack(state.hwPlc, slots);
      const errSlots = new Set(check.problems.map((p) => p.slot));
      rackBanner.replaceChildren();
      if (check.ok) {
        setClass(rackBanner, "rack-check ok");
        const u = check.used;
        rackBanner.append(el("div", null, `Rack valid \u2014 ${u.di}/8 DI bytes \u00b7 ${u.dq}/8 DQ bytes \u00b7 ${u.ai}/8 AI \u00b7 ${u.aq}/8 AQ \u00b7 ${u.enc}/4 encoders \u00b7 ${u.drives}/2 drives`));
      } else {
        setClass(rackBanner, "rack-check err");
        rackBanner.append(el("strong", null, `Rack validation failed (${check.problems.length} issue${check.problems.length === 1 ? "" : "s"}):`));
        for (const p of check.problems) rackBanner.append(el("div", null, "\u2022 " + p.message));
      }

      dinSlots.replaceChildren();
      const okLed = state.status && state.status.state !== "FAULT";
      slots.forEach((m, i) => {
        const isErr = errSlots.has(i);
        const card = el("button", {
          type: "button",
          class: "slot-card" + (i === 0 ? " slot-cpu" : "") + (i === state.selectedSlot ? " sel" : "") + (isErr ? " is-err" : ""),
          onclick: () => {
            state.selectedSlot = i;
            renderRail();
            renderProps();
          },
        },
          el("div", { class: "slot-top" }, el("span", null, "Slot " + i), el("i", { class: "led" + (isErr ? " on-err" : okLed ? " on-ok" : " on-err") })),
          el("div", null, el("div", { class: "slot-mod" }, m.module || "(unnamed)"), el("div", { class: "slot-part" }, m.part_number || "")),
          el("div", { class: "slot-addr mono" }, m.address_range || m.role || ""),
        );
        dinSlots.append(card);
      });
    }

    function fieldRow(form, labelText, inputEl) {
      form.append(el("label", null, labelText), inputEl);
    }

    function renderProps() {
      const slots = state.hwDraft || [];
      if (state.selectedSlot >= slots.length) state.selectedSlot = 0;
      const slot = slots[state.selectedSlot];
      propsBody.replaceChildren();
      if (!slot) {
        setText(propsTitle, "");
        propsBody.append(el("p", { class: "muted" }, "Loading hardware rack..."));
        return;
      }
      setText(propsTitle, `Slot ${state.selectedSlot}: ${slot.module} \u2014 ${state.selectedSlot === 0 ? "CPU & Fieldbus" : "Module Properties"}`);
      const form = el("div", { class: "hw-form" });

      if (state.selectedSlot === 0) {
        const inName = el("input", { class: "in-sm", value: state.hwPlc.name });
        inName.addEventListener("input", () => { state.hwPlc.name = inName.value; markDirty(); });
        const inModel = el("input", { class: "in-sm", value: state.hwPlc.model });
        inModel.addEventListener("input", () => { state.hwPlc.model = inModel.value; markDirty(); });
        const inPeriod = el("input", { class: "in-sm mono", type: "number", min: "250", max: "100000", step: "250", value: String(state.hwPlc.scan_period_us) });
        inPeriod.addEventListener("input", () => { state.hwPlc.scan_period_us = parseInt(inPeriod.value, 10) || 1000; markDirty(); });
        const selBus = el("select", { class: "in-sm" },
          el("option", { value: "ethercat" }, "EtherCAT"),
          el("option", { value: "modbus" }, "Modbus TCP"),
          el("option", { value: "sim" }, "Simulation"),
        );
        selBus.value = state.hwPlc.fieldbus;
        selBus.addEventListener("change", () => { state.hwPlc.fieldbus = selBus.value; markDirty(); });
        const inNic = el("input", { class: "in-sm mono", value: state.hwPlc.interface });
        inNic.addEventListener("input", () => { state.hwPlc.interface = inNic.value; markDirty(); });
        const chkDc = el("input", { type: "checkbox" });
        chkDc.checked = Boolean(state.hwPlc.dc_sync0);
        chkDc.addEventListener("change", () => { state.hwPlc.dc_sync0 = chkDc.checked; markDirty(); });
        const inDesc = el("input", { class: "in-sm", value: slot.description || "" });
        inDesc.addEventListener("input", () => { slot.description = inDesc.value; markDirty(); });

        fieldRow(form, "PLC name", inName);
        fieldRow(form, "Controller model", inModel);
        fieldRow(form, "Scan cycle (\u00b5s)", inPeriod);
        fieldRow(form, "Fieldbus", selBus);
        fieldRow(form, "NIC interface", inNic);
        fieldRow(form, "DC SYNC0", el("label", { class: "hw-check" }, chkDc, "Enable Distributed Clocks sync"));
        fieldRow(form, "Slot 0 description", inDesc);
        propsBody.append(form);
      } else {
        const makeText = (key, mono) => {
          const inp = el("input", { class: "in-sm" + (mono ? " mono" : ""), value: slot[key] || "" });
          inp.addEventListener("input", () => {
            slot[key] = inp.value;
            markDirty();
            renderRail();
            setText(propsTitle, `Slot ${state.selectedSlot}: ${slot.module} \u2014 Module Properties`);
          });
          return inp;
        };
        fieldRow(form, "Module name", makeText("module", false));
        fieldRow(form, "Part number", makeText("part_number", false));
        fieldRow(form, "Role", makeText("role", false));
        fieldRow(form, "Address range", makeText("address_range", true));
        fieldRow(form, "Description", makeText("description", false));

        const move = (delta) => {
          const i = state.selectedSlot;
          const j = i + delta;
          if (i <= 0 || j <= 0 || j >= slots.length) return;
          const tmp = slots[i];
          slots[i] = slots[j];
          slots[j] = tmp;
          slots.forEach((s, idx) => { s.slot = idx; });
          state.selectedSlot = j;
          markDirty();
          renderRail();
          renderProps();
        };
        const btnLeft = el("button", { type: "button", class: "sbtn", onclick: () => move(-1) }, "\u2190 Move left");
        if (state.selectedSlot <= 1) btnLeft.disabled = true;
        const btnRight = el("button", { type: "button", class: "sbtn", onclick: () => move(1) }, "Move right \u2192");
        if (state.selectedSlot >= slots.length - 1) btnRight.disabled = true;
        const btnDel = el("button", {
          type: "button",
          class: "sbtn sbtn-err",
          style: "margin-left:auto;",
          onclick: () => {
            const removed = slots.splice(state.selectedSlot, 1)[0];
            slots.forEach((s, idx) => { s.slot = idx; });
            state.selectedSlot = Math.min(state.selectedSlot, slots.length - 1);
            markDirty();
            renderRail();
            renderProps();
            addLog(`Removed ${removed.module} from rack`);
          },
        }, "Remove module");

        propsBody.append(form, el("div", { class: "hw-actions" }, btnLeft, btnRight, btnDel));
      }
    }

    if (state.hwDraft) {
      renderRail();
      renderProps();
    }

    return {
      paths: () => ({ hardware: "/api/hardware" }),
      update({ hardware }) {
        if (!state.hwDraft && hardware && hardware.length) {
          state.hwDraft = hardware.map((m, i) => ({
            slot: i,
            module: m.module || "",
            part_number: m.part_number || "",
            role: m.role || "",
            address_range: m.address_range || "",
            description: m.description || "",
          }));
          if (state.status) {
            state.hwPlc.name = state.status.name || state.hwPlc.name;
            state.hwPlc.scan_period_us = state.status.period_us || state.hwPlc.scan_period_us;
            state.hwPlc.fieldbus = state.status.fieldbus || state.hwPlc.fieldbus;
          }
          renderRail();
          renderProps();
        }
      },
    };
  }

  // ---------- page: HMI_1 Screen Designer & Operator Kiosk

  async function triggerHmiWidget(w, curVal) {
    if (w.confirm && !window.confirm(`Confirm HMI action: ${w.label}?`)) return;
    if (w.action && w.action.startsWith("cmd:")) {
      const cmd = w.action.slice(4);
      await send("POST", "/api/command", { command: cmd }, `HMI: Sent ${cmd.toUpperCase()}`);
      return;
    }
    const target = String(w.bind || "").trim();
    if (!target) return;
    const nextBool = w.action === "write_true" ? true : w.action === "write_false" ? false : !Boolean(curVal);
    if (target.startsWith("%")) {
      const addr = normAddress(target);
      await send("PUT", "/api/forces/" + addr, { value: nextBool }, `HMI: Forced %${addr} = ${nextBool}`);
    } else {
      await send("PUT", "/api/variables/" + encodeURIComponent(target), { value: nextBool }, `HMI: Set ${target} = ${nextBool}`);
    }
  }

  function buildHmiGrid(screen, opts) {
    const interactive = Boolean(opts && opts.interactive);
    const grid = el("div", { class: "hmi-grid" + (interactive ? "" : " is-design") });
    const refs = [];

    for (const w of screen.widgets || []) {
      const col = Math.max(1, Math.min(12, Number(w.x) || 1));
      const spanW = Math.max(1, Math.min(13 - col, Number(w.w) || 3));
      const row = Math.max(1, Math.min(24, Number(w.y) || 1));
      const spanH = Math.max(1, Math.min(8, Number(w.h) || 2));
      const isSel = !interactive && opts && opts.selectedId === w.id;
      const box = el("div", {
        class: "hmi-widget" + (isSel ? " sel" : ""),
        style: `grid-column: ${col} / span ${spanW}; grid-row: ${row} / span ${spanH};`,
      });
      if (!interactive && opts && opts.onSelect) {
        box.addEventListener("click", (e) => {
          e.stopPropagation();
          opts.onSelect(w.id);
        });
      }

      const ref = { w, box, curVal: null };
      if (w.type === "label") {
        box.append(el("div", { class: "hmi-sec-lbl" }, w.label || "Section"));
      } else if (w.type === "light") {
        const lamp = el("span", { class: "hmi-lamp" });
        const txt = el("span", { class: "hmi-lamp-txt mono" }, "\u2014");
        box.append(
          el("div", { class: "hmi-w-title" }, w.label || "Indicator"),
          el("div", { class: "hmi-light-row" }, lamp, txt),
        );
        if (!interactive) box.append(el("div", { class: "hmi-w-bind mono" }, w.bind || "(unbound)"));
        ref.lamp = lamp;
        ref.txt = txt;
      } else if (w.type === "display") {
        const val = el("div", { class: "hmi-val-big mono" }, "\u2014");
        box.append(el("div", { class: "hmi-w-title" }, w.label || "Display"), val);
        if (!interactive) box.append(el("div", { class: "hmi-w-bind mono" }, w.bind || "(unbound)"));
        ref.val = val;
      } else if (w.type === "gauge") {
        const val = el("span", { class: "mono name" }, "\u2014");
        const fill = el("div", { class: "hmi-gauge-fill" });
        box.append(
          el("div", { class: "impact-row" }, el("span", { class: "hmi-w-title" }, w.label || "Gauge"), val),
          el("div", { class: "hmi-gauge-track" }, fill),
        );
        if (!interactive) box.append(el("div", { class: "hmi-w-bind mono" }, `${w.bind || "(unbound)"} [${w.min}..${w.max}]`));
        ref.val = val;
        ref.fill = fill;
      } else if (w.type === "button" || w.type === "toggle") {
        const extraCls = w.action === "cmd:stop" ? " is-stop" : w.action === "cmd:reset" ? " is-err" : "";
        const btn = el("button", {
          type: "button",
          class: "hmi-btn-act" + extraCls,
          onclick: (e) => {
            if (!interactive) return;
            e.stopPropagation();
            triggerHmiWidget(w, ref.curVal);
          },
        }, w.label || "Button");
        box.append(btn);
        if (!interactive) box.append(el("div", { class: "hmi-w-bind mono" }, w.action || w.bind || "(no action)"));
        ref.btn = btn;
      } else if (w.type === "input") {
        const inp = el("input", { class: "in-sm mono", placeholder: "Value...", disabled: !interactive, "aria-label": w.label || "Setpoint" });
        const setBtn = el("button", {
          type: "button",
          class: "sbtn sbtn-primary",
          disabled: !interactive,
          onclick: async (e) => {
            if (!interactive) return;
            e.stopPropagation();
            const target = String(w.bind || "").trim();
            if (!target) return;
            const num = Number(inp.value);
            if (!Number.isFinite(num)) { showError(`${w.label}: enter a valid number.`); return; }
            if (w.confirm && !window.confirm(`Write ${num} to ${target}?`)) return;
            await send("PUT", "/api/variables/" + encodeURIComponent(target), { value: num }, `HMI: Set ${target} = ${num}`);
          },
        }, "Set");
        box.append(
          el("div", { class: "hmi-w-title" }, w.label || "Setpoint"),
          el("div", { class: "hmi-in-row" }, inp, setBtn),
        );
        if (!interactive) box.append(el("div", { class: "hmi-w-bind mono" }, w.bind || "(unbound)"));
        ref.inp = inp;
      } else if (w.type === "alarms") {
        const list = el("div", { class: "hmi-alarms-list" });
        box.append(el("div", { class: "hmi-w-title" }, w.label || "Alarms"), list);
        ref.list = list;
      }

      grid.append(box);
      refs.push(ref);
    }

    return {
      grid,
      update({ variables, io, events }) {
        const varMap = new Map((variables || []).map((v) => [v.name.toLowerCase(), v]));
        for (const r of refs) {
          const w = r.w;
          if (w.type === "alarms" && r.list) {
            r.list.replaceChildren();
            if (state.activeAlarms.length) {
              for (const al of state.activeAlarms.slice(0, 8)) {
                const rank = eventRank(al.severity);
                const row = el("div", { class: "hmi-alarm-row" },
                  el("span", { class: "pill " + (rank === 2 ? "pill-err" : rank === 1 ? "pill-warn" : "pill-ok") }, al.class_name),
                  el("span", { class: "mono muted" }, new Date(al.since_ms).toTimeString().slice(0, 8)),
                  el("span", { style: "flex:1;" }, `[${al.area || "PLC"}] ${al.text}`),
                );
                if (interactive && !al.acked) {
                  row.append(el("button", {
                    type: "button",
                    class: "sbtn",
                    onclick: (e) => { e.stopPropagation(); acknowledgePlcAlarm(al.id); },
                  }, "Ack"));
                }
                r.list.append(row);
              }
            } else {
              r.list.append(el("div", { class: "muted" }, "No active PLC alarms."));
            }
            continue;
          }
          if (!w.bind) continue;
          const res = resolveSymbolValue(w.bind, varMap, io);
          r.curVal = res ? res.value : null;
          if (w.type === "light" && r.lamp) {
            const on = Boolean(res && res.value);
            setClass(r.lamp, "hmi-lamp" + (on ? " on" : ""));
            setText(r.txt, res ? res.text : "\u2014");
          } else if (w.type === "display" && r.val) {
            const unit = w.unit ? " " + w.unit : "";
            setText(r.val, res ? res.text + unit : "\u2014");
          } else if (w.type === "gauge" && r.fill) {
            const num = res ? Number(res.value) : 0;
            const lo = Number(w.min) || 0;
            const hi = Number(w.max) || 100;
            const pct = hi > lo ? Math.max(0, Math.min(100, ((num - lo) / (hi - lo)) * 100)) : 0;
            r.fill.style.width = pct.toFixed(1) + "%";
            setText(r.val, res ? res.text + (w.unit ? " " + w.unit : "") : "\u2014");
          } else if (w.type === "toggle" && r.btn) {
            const on = Boolean(res && res.value);
            setText(r.btn, `${w.label}: ${on ? "ON" : "OFF"}`);
            setClass(r.btn, "hmi-btn-act" + (on ? " is-on" : ""));
          } else if (w.type === "input" && r.inp && document.activeElement !== r.inp) {
            if (res) r.inp.value = res.text;
          }
        }
      },
    };
  }

  function openHmiKiosk() {
    if (state.activeHmiIdx >= state.hmiScreens.length) state.activeHmiIdx = 0;
    state.kioskOpen = true;
    $("hmiKiosk").hidden = false;
    const nav = $("kioskNav");
    nav.replaceChildren();
    state.hmiScreens.forEach((scr, idx) => {
      nav.append(el("button", {
        type: "button",
        class: "sbtn" + (idx === state.activeHmiIdx ? " sbtn-primary" : ""),
        onclick: () => { state.activeHmiIdx = idx; openHmiKiosk(); },
      }, scr.name));
    });
    const scr = state.hmiScreens[state.activeHmiIdx];
    const built = buildHmiGrid(scr, { interactive: true });
    $("kioskBody").replaceChildren(built.grid);
    state.kioskUpdater = built;
    if (state.lastVariables.length || state.lastIo) {
      built.update({ variables: state.lastVariables, io: state.lastIo, events: state.lastEvents });
    }
    poll();
  }

  function closeHmiKiosk() {
    state.kioskOpen = false;
    state.kioskUpdater = null;
    $("hmiKiosk").hidden = true;
  }

  function hmiPage(root) {
    if (state.activeHmiIdx >= state.hmiScreens.length) state.activeHmiIdx = 0;
    const screen = state.hmiScreens[state.activeHmiIdx];
    if (state.selectedWidgetId && !screen.widgets.some((w) => w.id === state.selectedWidgetId)) {
      state.selectedWidgetId = null;
    }

    const importInput = el("input", { type: "file", accept: ".json", hidden: true });
    function remountHmi() {
      const p = $("page");
      p.replaceChildren();
      state.view = hmiPage(p);
      renderHmiTree();
      poll();
    }

    importInput.addEventListener("change", async () => {
      const f = importInput.files && importInput.files[0];
      if (!f) return;
      try {
        const parsed = JSON.parse(await f.text());
        if (Array.isArray(parsed)) {
          state.hmiScreens = parsed;
          state.activeHmiIdx = 0;
        } else if (parsed && Array.isArray(parsed.widgets)) {
          screen.widgets = parsed.widgets;
          if (parsed.name) screen.name = String(parsed.name);
        } else {
          throw new Error("Expected screen JSON with a 'widgets' array.");
        }
        saveHmiScreens();
        state.selectedWidgetId = null;
        remountHmi();
        addLog(`Imported HMI layout from ${f.name}`);
      } catch (e) {
        showError("HMI import failed: " + e.message);
      }
      importInput.value = "";
    });

    function exportScreenJson() {
      const href = "data:text/plain;charset=utf-8," + encodeURIComponent(JSON.stringify(state.hmiScreens, null, 2) + "\n");
      el("a", { href, download: "hmi_screens.json" }).click();
      addLog("Exported hmi_screens.json");
    }

    const modeSeg = el("div", { class: "seg" },
      ...[["design", "Design"], ["live", "Live Test"]].map(([m, lbl]) =>
        el("button", {
          type: "button",
          class: state.hmiMode === m ? "active" : "",
          onclick: () => { state.hmiMode = m; remountHmi(); },
        }, lbl),
      ),
    );

    const built = buildHmiGrid(screen, {
      interactive: state.hmiMode === "live",
      selectedId: state.selectedWidgetId,
      onSelect: (id) => {
        state.selectedWidgetId = id;
        remountHmi();
      },
    });

    const propsBody = el("div", { class: "hw-pane-body" });
    const selWidget = screen.widgets.find((w) => w.id === state.selectedWidgetId);
    if (!selWidget) {
      propsBody.append(el("p", { class: "note" }, "Click any widget on the canvas in Design mode to edit its label, PLC variable/I/O binding, grid position, and behavior — or add widgets from the HMI Toolbox on the right."));
    } else {
      const form = el("div", { class: "hw-form" });
      const addField = (label, inputNode) => { form.append(el("label", null, label), inputNode); };

      const inLabel = el("input", { class: "in-sm", value: selWidget.label || "" });
      inLabel.addEventListener("change", () => { selWidget.label = inLabel.value; saveHmiScreens(); remountHmi(); });
      addField("Label", inLabel);

      const inBind = el("input", { class: "in-sm mono", value: selWidget.bind || "", placeholder: "e.g. %IX0.0, %QX0.0, %IW64, Main.Setpoint" });
      inBind.addEventListener("change", () => { selWidget.bind = inBind.value.trim(); saveHmiScreens(); remountHmi(); });
      addField("PLC Binding", inBind);

      if (selWidget.type === "button" || selWidget.type === "toggle") {
        const selAct = el("select", { class: "in-sm" },
          el("option", { value: "toggle" }, "Toggle bound variable / I/O"),
          el("option", { value: "write_true" }, "Write TRUE to binding"),
          el("option", { value: "write_false" }, "Write FALSE to binding"),
          el("option", { value: "cmd:start" }, "PLC Command: Start CPU"),
          el("option", { value: "cmd:stop" }, "PLC Command: Stop CPU"),
          el("option", { value: "cmd:reset" }, "PLC Command: Reset Fault"),
        );
        selAct.value = selWidget.action || "toggle";
        selAct.addEventListener("change", () => { selWidget.action = selAct.value; saveHmiScreens(); remountHmi(); });
        addField("Action", selAct);
      }

      const posRow = el("div", { class: "inline-actions" });
      for (const [key, lbl, minV, maxV] of [["x", "Col", 1, 12], ["y", "Row", 1, 24], ["w", "W", 1, 12], ["h", "H", 1, 8]]) {
        const inp = el("input", { class: "in-sm mono", type: "number", min: String(minV), max: String(maxV), value: String(selWidget[key] || minV), style: "width:54px;" });
        inp.addEventListener("change", () => { selWidget[key] = Math.max(minV, Math.min(maxV, Number(inp.value) || minV)); saveHmiScreens(); remountHmi(); });
        posRow.append(el("span", { class: "muted" }, lbl), inp);
      }
      addField("Grid (12-col)", posRow);

      if (selWidget.type === "gauge" || selWidget.type === "display") {
        const rngRow = el("div", { class: "inline-actions" });
        const inMin = el("input", { class: "in-sm mono", type: "number", value: String(selWidget.min ?? 0), style: "width:70px;" });
        const inMax = el("input", { class: "in-sm mono", type: "number", value: String(selWidget.max ?? 100), style: "width:70px;" });
        const inUnit = el("input", { class: "in-sm", value: selWidget.unit || "", placeholder: "Unit", style: "width:70px;" });
        inMin.addEventListener("change", () => { selWidget.min = Number(inMin.value) || 0; saveHmiScreens(); remountHmi(); });
        inMax.addEventListener("change", () => { selWidget.max = Number(inMax.value) || 100; saveHmiScreens(); remountHmi(); });
        inUnit.addEventListener("change", () => { selWidget.unit = inUnit.value; saveHmiScreens(); remountHmi(); });
        rngRow.append(el("span", { class: "muted" }, "Min"), inMin, el("span", { class: "muted" }, "Max"), inMax, el("span", { class: "muted" }, "Unit"), inUnit);
        addField("Range / Unit", rngRow);
      }

      const chkConfirm = el("input", { type: "checkbox" });
      chkConfirm.checked = Boolean(selWidget.confirm);
      chkConfirm.addEventListener("change", () => { selWidget.confirm = chkConfirm.checked; saveHmiScreens(); });
      addField("Safety confirm", el("label", { class: "hw-check" }, chkConfirm, "Prompt operator before writing"));

      propsBody.append(
        form,
        el("div", { class: "hw-actions" },
          el("button", {
            type: "button",
            class: "sbtn sbtn-err",
            onclick: () => {
              screen.widgets = screen.widgets.filter((x) => x.id !== selWidget.id);
              state.selectedWidgetId = null;
              saveHmiScreens();
              remountHmi();
            },
          }, "Delete widget"),
        ),
      );
    }

    const propsPane = el("section", { class: "hw-props-pane" + (state.hmiPropsCollapsed ? " collapsed" : "") },
      el("div", { class: "hw-pane-head" },
        el("span", { class: "hw-pane-tab" }, selWidget ? `Properties — ${selWidget.label || selWidget.type}` : "Properties"),
        el("button", {
          type: "button",
          class: "icon-btn",
          title: "Collapse/Expand Properties",
          onclick: () => { state.hmiPropsCollapsed = !state.hmiPropsCollapsed; remountHmi(); },
        }, state.hmiPropsCollapsed ? "\u25b2" : "\u25bc"),
      ),
      propsBody,
    );

    const catList = el("div", { class: "cat-list" });
    for (const item of HMI_TOOLBOX) {
      catList.append(el("div", { class: "cat-item" },
        el("div", null, el("div", { class: "name" }, item.title), el("div", { class: "cat-meta" }, item.desc)),
        el("button", {
          type: "button",
          class: "sbtn",
          onclick: () => {
            const maxRow = screen.widgets.reduce((m, w) => Math.max(m, (Number(w.y) || 1) + (Number(w.h) || 1)), 1);
            const nw = {
              id: "w-" + Date.now(),
              type: item.type,
              label: item.title,
              bind: item.bind,
              action: item.action,
              x: 1,
              y: Math.min(20, maxRow),
              w: item.w,
              h: item.h,
              min: 0,
              max: 100,
              unit: "",
              confirm: false,
            };
            screen.widgets.push(nw);
            state.selectedWidgetId = nw.id;
            state.hmiMode = "design";
            saveHmiScreens();
            remountHmi();
            addLog(`Added ${item.title} to ${screen.name}`);
          },
        }, "+ Add"),
      ));
    }

    setContextTaskCard("Toolbox", "HMI toolbox", catList, true);

    const center = el("div", { class: "hw-center" },
      el("div", { class: "hw-canvas" },
        importInput,
        el("div", { class: "toolbar" },
          modeSeg,
          el("button", { type: "button", class: "sbtn sbtn-primary", onclick: openHmiKiosk }, "Launch Operator Kiosk"),
          el("span", { class: "tb-spacer" }),
          el("button", {
            type: "button",
            class: "sbtn",
            onclick: () => {
              const next = prompt("Rename HMI screen:", screen.name);
              if (!next || !next.trim()) return;
              screen.name = next.trim();
              saveHmiScreens();
              updateDocHeader();
              renderTabs();
              remountHmi();
            },
          }, "Rename"),
          el("button", { type: "button", class: "sbtn", onclick: () => importInput.click() }, "Import JSON"),
          el("button", { type: "button", class: "sbtn", onclick: exportScreenJson }, "Export JSON"),
          el("button", {
            type: "button",
            class: "sbtn sbtn-err",
            onclick: () => {
              if (state.hmiScreens.length <= 1) { showError("At least one HMI screen is required."); return; }
              state.hmiScreens.splice(state.activeHmiIdx, 1);
              state.activeHmiIdx = 0;
              state.selectedWidgetId = null;
              saveHmiScreens();
              updateDocHeader();
              renderTabs();
              remountHmi();
            },
          }, "Delete"),
        ),
        built.grid,
      ),
      propsPane,
    );

    root.append(center);
    return {
      paths: () => ({ variables: "/api/variables", io: "/api/io", events: "/api/events" }),
      update(data) { built.update(data); },
    };
  }

  // ---------- page: Trace (1 kHz Oscilloscope with Hover Crosshair)

  function tracePage(root) {
    const picker = el("select", { "aria-label": "Signal to add" });
    for (const id of allSignalIds()) {
      const s = signalInfo(id);
      picker.append(el("option", { value: id }, s.label));
    }
    const chips = el("div", { class: "chips" });
    const info = el("span", { class: "note mono" }, "");
    const canvas = el("canvas", { class: "trace-canvas" });
    const values = table("Signal values", ["Signal", "Cursor / Latest", "Min", "Max"]);
    const syncValues = keyed(values.body);
    let trace = null;
    let hoverIdx = null;

    function setSignals(list) {
      state.signals = list;
      store("plc_trace_signals", JSON.stringify(list));
      renderChips();
      draw();
    }

    function renderChips() {
      chips.replaceChildren();
      for (const id of state.signals || []) {
        const s = signalInfo(id);
        if (!s) continue;
        chips.append(el("span", { class: "chip mono" },
          s.label,
          el("button", { type: "button", "aria-label": "Remove " + s.label, onclick: () => setSignals(state.signals.filter((x) => x !== id)) }, "\u00d7"),
        ));
      }
    }

    canvas.addEventListener("mousemove", (ev) => {
      if (!trace || !trace.samples || trace.samples.length < 2) { hoverIdx = null; return; }
      const rect = canvas.getBoundingClientRect();
      const frac = Math.min(Math.max((ev.clientX - rect.left) / rect.width, 0), 1);
      hoverIdx = Math.round(frac * (trace.samples.length - 1));
      draw();
    });
    canvas.addEventListener("mouseleave", () => { hoverIdx = null; draw(); });

    function draw() {
      if (!trace) return;
      const samples = trace.samples || [];
      if (!state.signals && samples.length) {
        state.signals = defaultSignals(samples);
        renderChips();
      }
      const list = state.signals || defaultSignals(samples);
      const statusText = trace.frozen ? `FROZEN @ cycle ${trace.trigger_cycle}` : `LIVE (${samples.length} samples)`;
      const cursorSample = hoverIdx !== null && samples[hoverIdx] ? samples[hoverIdx] : samples[samples.length - 1];
      setText(info, cursorSample ? `${statusText} | Cycle ${cursorSample.cycle}` : statusText);

      const dpr = window.devicePixelRatio || 1;
      const rect = canvas.getBoundingClientRect();
      const w = Math.max(200, Math.round(rect.width));
      const h = 280;
      if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
        canvas.width = Math.round(w * dpr);
        canvas.height = Math.round(h * dpr);
      }
      const ctx = canvas.getContext("2d");
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, h);

      const cs = getComputedStyle(document.documentElement);
      const colGrid = cs.getPropertyValue("--border").trim();
      const colAccent = cs.getPropertyValue("--accent").trim();
      const colOk = cs.getPropertyValue("--ok").trim();
      const colErr = cs.getPropertyValue("--err").trim();
      const colText = cs.getPropertyValue("--text").trim();
      const palette = [colAccent, colOk, colErr, colText];

      const rows = [];
      if (samples.length >= 2 && list.length) {
        const laneH = h / list.length;
        list.forEach((id, li) => {
          const s = signalInfo(id);
          const vals = samples.map((pt) => signalValue(pt, id));
          const [lo, hi] = laneRange(vals, s.digital);
          const top = li * laneH + 6;
          const inner = laneH - 12;

          ctx.strokeStyle = colGrid;
          ctx.lineWidth = 1;
          ctx.beginPath();
          ctx.moveTo(0, (li + 1) * laneH);
          ctx.lineTo(w, (li + 1) * laneH);
          ctx.stroke();

          ctx.strokeStyle = palette[li % palette.length];
          ctx.lineWidth = 2;
          ctx.beginPath();
          vals.forEach((v, i) => {
            const x = (i / (samples.length - 1)) * w;
            const norm = (Number(v) - lo) / (hi - lo);
            const y = top + inner - norm * inner;
            if (i === 0) ctx.moveTo(x, y);
            else if (s.digital) {
              const prevNorm = (Number(vals[i - 1]) - lo) / (hi - lo);
              ctx.lineTo(x, top + inner - prevNorm * inner);
              ctx.lineTo(x, y);
            } else ctx.lineTo(x, y);
          });
          ctx.stroke();

          const curVal = cursorSample ? signalValue(cursorSample, id) : null;
          rows.push({ id, label: s.label, cur: curVal, lo, hi, digital: s.digital });
        });

        const trigPos = cyclePosition(samples, trace.trigger_cycle);
        if (trigPos !== null) {
          const tx = trigPos * w;
          ctx.strokeStyle = colErr;
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.moveTo(tx, 0);
          ctx.lineTo(tx, h);
          ctx.stroke();
        }
        if (hoverIdx !== null && samples.length > 1) {
          const cx = (hoverIdx / (samples.length - 1)) * w;
          ctx.strokeStyle = colText;
          ctx.lineWidth = 1;
          ctx.beginPath();
          ctx.moveTo(cx, 0);
          ctx.lineTo(cx, h);
          ctx.stroke();
        }
      }

      syncValues(
        rows,
        (r) => r.id,
        (r) => {
          const cVal = el("td", { class: "mono name" });
          const cMin = el("td", { class: "mono muted" });
          const cMax = el("td", { class: "mono muted" });
          const node = el("tr", null, el("td", { class: "mono" }, r.label), cVal, cMin, cMax);
          return { node, cVal, cMin, cMax };
        },
        (row, r) => {
          setText(row.cVal, r.digital ? (r.cur ? "TRUE" : "FALSE") : formatValue("REAL", r.cur));
          setText(row.cMin, r.digital ? "FALSE" : formatValue("REAL", r.lo));
          setText(row.cMax, r.digital ? "TRUE" : formatValue("REAL", r.hi));
        },
      );
    }

    renderChips();
    root.append(
      el("div", { class: "toolbar" },
        el("label", null, "Signal", picker),
        el("button", {
          type: "button",
          class: "sbtn",
          onclick: () => {
            const list = state.signals || [];
            if (!list.includes(picker.value)) setSignals(list.concat(picker.value));
          },
        }, "Add"),
        el("button", { type: "button", class: "sbtn", onclick: () => send("POST", "/api/trace/rearm", undefined, "Rearmed 1 kHz trace trigger") }, "Rearm trigger"),
        el("a", { class: "sbtn", href: "/api/trace.csv", download: "trace.csv" }, "Export CSV"),
        info,
      ),
      chips,
      canvas,
      values.node,
    );
    return {
      paths: () => ({ trace: "/api/trace" }),
      update(data) {
        trace = data.trace;
        draw();
      },
      redraw: draw,
    };
  }

  // ---------- page: Diagnostics Buffer (Events)

  function eventsPage(root) {
    const view = table("Diagnostics buffer", ["#", "Time", "Cycle", "Severity", "Source", "Message"]);
    const sync = keyed(view.body);
    const sevSel = el("select", { "aria-label": "Minimum severity" },
      el("option", { value: "0" }, "All (INFO+)"),
      el("option", { value: "1" }, "WARN & FAULT"),
      el("option", { value: "2" }, "FAULT only"),
    );
    sevSel.value = String(state.filters.events);
    let last = [];

    function render() {
      const list = filterEvents(last, state.filters.events);
      sync(
        list,
        (e) => String(e.seq),
        (e) => {
          const sev = el("span", { class: "pill" }, e.severity);
          const node = el("tr", null,
            el("td", { class: "mono" }, e.seq),
            el("td", { class: "mono nowrap" }, new Date(e.unix_ms).toTimeString().slice(0, 8)),
            el("td", { class: "mono" }, e.cycle),
            el("td", null, sev),
            el("td", { class: "mono" }, e.source),
            el("td", null, e.message),
          );
          return { node, sev };
        },
        (row, e) => {
          const r = eventRank(e.severity);
          setClass(row.sev, "pill " + (r === 2 ? "pill-err" : r === 1 ? "pill-warn" : "pill-ok"));
        },
      );
    }

    sevSel.addEventListener("change", () => {
      state.filters.events = Number(sevSel.value) || 0;
      render();
    });

    root.append(el("div", { class: "toolbar" }, el("label", null, "Severity", sevSel)), view.node);
    return {
      paths: () => ({ events: "/api/events" }),
      update({ events }) {
        last = events || [];
        render();
      },
    };
  }

  // ---------- bottom inspector drawer (Diagnostics / Cross-Reference / Activity Log)

  let xrefQuery = "%IX0.0";

  function openCrossReference(symbol) {
    xrefQuery = String(symbol || "").trim();
    state.drawerTab = "xref";
    $("dTabEvents").classList.remove("active");
    $("dTabXref").classList.add("active");
    $("dTabConsole").classList.remove("active");
    setDrawerOpen(true);
  }

  function jumpToRef(j) {
    if (!j) return;
    if (j.page === "program" && j.blockId) {
      state.activeBlockId = j.blockId;
      state.stViewMode = "edit";
      openPage("program", true);
    } else if (j.page === "hmi") {
      state.activeHmiIdx = j.hmiIdx || 0;
      state.selectedWidgetId = j.widgetId || null;
      openPage("hmi", true);
    } else if (j.page === "watch") {
      state.activeWatchIdx = j.watchIdx || 0;
      openPage("watch", true);
    } else if (j.page === "tags") {
      if (j.filter) state.filters.tags = j.filter;
      openPage("tags", true);
    } else {
      openPage(j.page, true);
    }
  }

  function renderDrawer() {
    const body = $("drawerBody");
    body.replaceChildren();
    if (state.drawerTab === "events") {
      const view = table("Recent events", ["#", "Time", "Cycle", "Severity", "Source", "Message"]);
      const list = filterEvents(state.lastEvents, 0).slice(0, 25);
      for (const e of list) {
        const r = eventRank(e.severity);
        view.body.append(el("tr", null,
          el("td", { class: "mono" }, e.seq),
          el("td", { class: "mono nowrap" }, new Date(e.unix_ms).toTimeString().slice(0, 8)),
          el("td", { class: "mono" }, e.cycle),
          el("td", null, el("span", { class: "pill " + (r === 2 ? "pill-err" : r === 1 ? "pill-warn" : "pill-ok") }, e.severity)),
          el("td", { class: "mono" }, e.source),
          el("td", null, e.message),
        ));
      }
      body.append(view.node);
    } else if (state.drawerTab === "xref") {
      const searchIn = el("input", {
        type: "search",
        class: "in-sm mono",
        value: xrefQuery,
        placeholder: "Symbol or address (e.g. %IX0.0, %QX0.0, Running, %IW64)...",
        style: "width:300px;",
      });
      const refs = buildCrossReference(xrefQuery, {
        folders: state.programFolders,
        tags: state.tagsDraft || state.lastTags,
        alarms: state.alarmConfig.alarms,
        watchTables: state.watchTables,
        hmiScreens: state.hmiScreens,
      });
      searchIn.addEventListener("change", () => { xrefQuery = searchIn.value.trim(); renderDrawer(); });
      searchIn.addEventListener("keydown", (e) => { if (e.key === "Enter") { xrefQuery = searchIn.value.trim(); renderDrawer(); } });

      const view = table("Cross-reference", ["Where", "Location", "Access", "Context"]);
      for (const r of refs) {
        const accCls = r.access === "Write" || r.access === "Read / Write" ? "pill pill-warn" : r.access === "Safety Tag" || r.access === "Trigger" ? "pill pill-err" : "pill";
        view.body.append(el("tr", null,
          el("td", { class: "nowrap name" }, r.where),
          el("td", null, el("button", { type: "button", class: "xref-btn mono", onclick: () => jumpToRef(r.jump) }, r.location)),
          el("td", null, el("span", { class: accCls }, r.access)),
          el("td", { class: "mono muted" }, r.context),
        ));
      }
      body.append(
        el("div", { class: "toolbar" },
          el("label", null, "Cross-reference for", searchIn),
          el("button", { type: "button", class: "sbtn", onclick: () => { xrefQuery = searchIn.value.trim(); renderDrawer(); } }, "Find usages"),
          el("span", { class: "note" }, `${refs.length} reference${refs.length === 1 ? "" : "s"} found`),
        ),
        view.node,
      );
    } else {
      const list = el("div", { class: "mono" });
      for (const line of state.consoleLogs) list.append(el("div", null, line));
      body.append(list);
    }
  }

  function setDrawerOpen(open) {
    state.drawerOpen = open;
    $("bottomDrawer").classList.toggle("collapsed", !open);
    setText($("btnDrawerToggle"), open ? "\u25bc" : "\u25b2");
    if (open) { renderDrawer(); poll(); }
  }

  // ---------- floating PLCSIM panel

  const simBitButtons = [];
  let simAiInput = null;
  let simEncInput = null;

  function buildSimPanel() {
    const body = $("simBody");
    body.replaceChildren();
    const grid = el("div", { class: "sim-bit-grid" });
    simBitButtons.length = 0;
    for (let b = 0; b < 8; b++) {
      const valSpan = el("span", { class: "mono" }, "0");
      const btn = el("button", {
        type: "button",
        class: "sim-bit",
        onclick: () => {
          const next = state.simBits[b] ? 0 : 1;
          state.simBits[b] = next;
          pushSimInputs();
        },
      }, el("span", { class: "mono" }, `%IX0.${b}`), valSpan);
      simBitButtons.push({ btn, valSpan });
      grid.append(btn);
    }
    simAiInput = el("input", { class: "in-sm mono", type: "number", value: "0", "aria-label": "Simulated IW64" });
    simEncInput = el("input", { class: "in-sm mono", type: "number", value: "0", "aria-label": "Simulated ID80" });
    body.append(
      grid,
      el("div", { class: "sim-row" },
        el("label", { class: "mono" }, "%IW64"),
        simAiInput,
        el("button", { type: "button", class: "sbtn", onclick: () => { state.simAi0 = Number(simAiInput.value) || 0; pushSimInputs(); } }, "Set"),
      ),
      el("div", { class: "sim-row" },
        el("label", { class: "mono" }, "%ID80"),
        simEncInput,
        el("button", { type: "button", class: "sbtn", onclick: () => { state.simEnc0 = Number(simEncInput.value) || 0; pushSimInputs(); } }, "Set"),
      ),
    );
  }

  function syncSimPanel(io) {
    for (let b = 0; b < 8; b++) {
      const bit = bitOf(io.di, b);
      state.simBits[b] = bit;
      if (simBitButtons[b]) {
        setText(simBitButtons[b].valSpan, bit ? "1" : "0");
        setClass(simBitButtons[b].btn, "sim-bit" + (bit ? " on" : ""));
      }
    }
    if (simAiInput && document.activeElement !== simAiInput && io.ai && io.ai[0] !== undefined) {
      simAiInput.value = String(io.ai[0]);
      state.simAi0 = io.ai[0];
    }
    if (simEncInput && document.activeElement !== simEncInput && io.encoders && io.encoders[0] !== undefined) {
      simEncInput.value = String(io.encoders[0]);
      state.simEnc0 = io.encoders[0];
    }
  }

  function pushSimInputs() {
    const payload = { "%IW64": state.simAi0, "%ID80": state.simEnc0 };
    for (let b = 0; b < 8; b++) payload[`%IX0.${b}`] = Boolean(state.simBits[b]);
    send("PUT", "/api/sim/inputs", payload, "Updated PLCSIM inputs");
  }

  // ---------- Ctrl+K Quick Jump Command Palette

  function openPalette() {
    $("paletteBg").hidden = false;
    $("paletteInput").value = "";
    renderPalette();
    $("paletteInput").focus();
  }

  function closePalette() {
    $("paletteBg").hidden = true;
  }

  function renderPalette() {
    const q = $("paletteInput").value;
    const list = $("paletteList");
    list.replaceChildren();
    const items = [
      ...Object.entries(pages).map(([id, p]) => ({ label: p.title, kind: "View", run: () => openPage(id, true) })),
      { label: "Start CPU (RUN)", kind: "Command", run: () => send("POST", "/api/command", { command: "start" }, "Sent START") },
      { label: "Stop CPU", kind: "Command", run: () => send("POST", "/api/command", { command: "stop" }, "Sent STOP") },
      { label: "Reset Fault", kind: "Command", run: () => send("POST", "/api/command", { command: "reset" }, "Sent RESET") },
      { label: "Unforce All I/O", kind: "Command", run: () => send("DELETE", "/api/forces", undefined, "Cleared all forces") },
      { label: "Rearm 1 kHz Trace", kind: "Command", run: () => send("POST", "/api/trace/rearm", undefined, "Rearmed trace") },
      ...state.lastVariables.map((v) => ({ label: v.name, kind: "Variable", run: () => { state.filters.variables = v.name; openPage("variables", true); } })),
      ...state.lastTags.map((t) => ({ label: `${t.name} (${t.address})`, kind: "Tag", run: () => { state.filters.tags = t.name; openPage("tags", true); } })),
    ].filter((it) => !q || matchesFilter(it.label + " " + it.kind, q)).slice(0, 18);

    for (const it of items) {
      list.append(el("button", {
        type: "button",
        class: "palette-item",
        onclick: () => { closePalette(); it.run(); },
      }, el("span", null, it.label), el("span", { class: "muted mono" }, it.kind)));
    }
  }

  // ---------- splitters & global bindings

  function bindDrag(elNode, fn) {
    if (!elNode) return;
    elNode.addEventListener("mousedown", (e) => {
      e.preventDefault();
      const mv = (ev) => fn(ev);
      const up = () => { window.removeEventListener("mousemove", mv); window.removeEventListener("mouseup", up); };
      window.addEventListener("mousemove", mv);
      window.addEventListener("mouseup", up);
    });
  }

  bindDrag($("splitLeft"), (ev) => {
    const tree = $("paneTree");
    if (!tree.classList.contains("collapsed")) {
      tree.style.width = Math.min(Math.max(ev.clientX, 170), 340) + "px";
    }
  });
  bindDrag($("splitBottom"), (ev) => {
    if (state.drawerOpen) {
      $("bottomDrawer").style.height = Math.min(Math.max(window.innerHeight - ev.clientY - 24, 90), 360) + "px";
    }
  });

  function setTheme(name) {
    const theme = themeName(name);
    document.documentElement.setAttribute("data-theme", theme);
    $("themeSelect").value = theme;
    store("plc_theme", theme);
    if (state.view && state.view.redraw) state.view.redraw();
  }

  $("themeSelect").addEventListener("change", (e) => setTheme(e.target.value));
  for (const [id, command] of [["cmdStart", "start"], ["cmdStop", "stop"], ["cmdReset", "reset"]]) {
    $(id).addEventListener("click", () => {
      if ($(id).getAttribute("aria-disabled") !== "true") send("POST", "/api/command", { command }, `Sent ${command.toUpperCase()}`);
    });
  }
  $("btnOnline").addEventListener("click", () => {
    state.pollEnabled = !state.pollEnabled;
    syncConnectionUi();
    showCommands();
    if (state.pollEnabled) poll();
    else clearTimeout(state.timer);
  });

  function openCompareAndDeploy() {
    state.stViewMode = "compare";
    if (state.page === "program") {
      updateDocHeader();
      const p = $("page");
      p.replaceChildren();
      state.view = programPage(p);
      poll();
    } else {
      openPage("program", true);
    }
  }
  $("btnSync").addEventListener("click", openCompareAndDeploy);
  $("btnDownload").addEventListener("click", openCompareAndDeploy);

  $("stateBadge").addEventListener("click", () => {
    state.rightCollapsed = false;
    state.rightTab = "online";
    syncRightPaneUi();
    poll();
  });
  $("btnRightPane").addEventListener("click", () => openRightTab("online"));
  $("btnCollapseRight").addEventListener("click", () => {
    state.rightCollapsed = true;
    syncRightPaneUi();
  });
  $("railOnline").addEventListener("click", () => openRightTab("online"));
  $("railContext").addEventListener("click", () => openRightTab("context"));
  $("railSettings").addEventListener("click", () => openRightTab("settings"));

  $("btnPalette").addEventListener("click", openPalette);
  $("btnPaletteClose").addEventListener("click", closePalette);
  $("paletteInput").addEventListener("input", renderPalette);
  $("paletteBg").addEventListener("click", (e) => { if (e.target === $("paletteBg")) closePalette(); });

  // TIA Add New Block modal bindings
  $("btnAddBlockModal").addEventListener("click", () => openAddBlockModal("FC"));
  $("btnAddBlockClose").addEventListener("click", closeAddBlockModal);
  $("btnAddBlockCancel").addEventListener("click", closeAddBlockModal);
  $("btnAddBlockCreate").addEventListener("click", confirmAddBlockModal);
  $("addBlockModal").addEventListener("click", (e) => { if (e.target === $("addBlockModal")) closeAddBlockModal(); });
  $("newBlkName").addEventListener("keydown", (e) => { if (e.key === "Enter") confirmAddBlockModal(); });
  for (const card of document.querySelectorAll("#blkTypeGrid .blk-card")) {
    card.addEventListener("click", () => {
      state.addModalKind = card.dataset.bkind || "FC";
      syncAddBlockModalUi();
      $("newBlkName").focus();
      $("newBlkName").select();
    });
  }

  function bindTreeToggle(btnId, bodyId) {
    const btn = $(btnId);
    const body = $(bodyId);
    if (!btn || !body) return;
    btn.addEventListener("click", () => {
      const open = body.hidden;
      body.hidden = !open;
      setAttr(btn, "aria-expanded", open ? "true" : "false");
      const caret = btn.querySelector(".tia-caret");
      if (caret) setText(caret, open ? "\u25be" : "\u25b8");
    });
  }
  bindTreeToggle("btnDeviceToggle", "tiaDeviceChildren");
  bindTreeToggle("btnSecProg", "secProgBody");
  bindTreeToggle("btnSecTags", "secTagsBody");
  bindTreeToggle("btnSecComm", "secCommBody");
  bindTreeToggle("btnHmiToggle", "tiaHmiChildren");
  bindTreeToggle("btnSecHmiScr", "secHmiScrBody");

  $("btnCollapseTree").addEventListener("click", () => {
    const collapsed = $("paneTree").classList.toggle("collapsed");
    setText($("btnCollapseTree"), collapsed ? "\u00bb" : "\u00ab");
  });
  $("btnTreeMobile").addEventListener("click", () => $("paneTree").classList.toggle("mobile-hidden"));
  $("btnAddHmiScreen").addEventListener("click", addHmiScreen);
  $("btnOpenKiosk").addEventListener("click", openHmiKiosk);
  $("btnKioskExit").addEventListener("click", closeHmiKiosk);

  $("dTabEvents").addEventListener("click", () => {
    state.drawerTab = "events";
    $("dTabEvents").classList.add("active");
    $("dTabXref").classList.remove("active");
    $("dTabConsole").classList.remove("active");
    setDrawerOpen(true);
  });
  $("dTabXref").addEventListener("click", () => {
    state.drawerTab = "xref";
    $("dTabXref").classList.add("active");
    $("dTabEvents").classList.remove("active");
    $("dTabConsole").classList.remove("active");
    setDrawerOpen(true);
  });
  $("dTabConsole").addEventListener("click", () => {
    state.drawerTab = "console";
    $("dTabConsole").classList.add("active");
    $("dTabEvents").classList.remove("active");
    $("dTabXref").classList.remove("active");
    setDrawerOpen(true);
  });
  $("btnDrawerToggle").addEventListener("click", () => setDrawerOpen(!state.drawerOpen));

  $("forceClear").addEventListener("click", () => { $("content").focus(); send("DELETE", "/api/forces", undefined, "Cleared all forces"); });
  $("errorClose").addEventListener("click", () => { showError(""); $("content").focus(); });
  $("skipLink").addEventListener("click", (e) => { e.preventDefault(); $("content").focus(); });

  document.addEventListener("keydown", (e) => {
    if (e.ctrlKey && e.key.toLowerCase() === "k") { e.preventDefault(); openPalette(); }
    else if (e.ctrlKey && e.key.toLowerCase() === "d") { e.preventDefault(); openCompareAndDeploy(); }
    else if (e.key === "Escape" && state.kioskOpen) { closeHmiKiosk(); }
    else if (e.key === "Escape" && !$("addBlockModal").hidden) { closeAddBlockModal(); }
    else if (e.key === "Escape" && !$("paletteBg").hidden) { closePalette(); }
    else if (e.key === "F7") { e.preventDefault(); $("btnOnline").click(); }
    else if (e.key === "F8") {
      e.preventDefault();
      if (state.page === "program") {
        state.stLiveMonitor = !state.stLiveMonitor;
        const p = $("page");
        p.replaceChildren();
        state.view = programPage(p);
        poll();
      }
    }
    else if (e.key === "F5" && !e.shiftKey) { e.preventDefault(); $("cmdStart").click(); }
    else if (e.key === "F5" && e.shiftKey) { e.preventDefault(); $("cmdStop").click(); }
  });

  window.addEventListener("hashchange", () => {
    const id = location.hash.slice(1);
    if (id && id !== "content") openPage(id, false);
  });
  window.addEventListener("resize", () => { if (state.view && state.view.redraw) state.view.redraw(); });
  document.addEventListener("visibilitychange", () => (document.hidden ? schedule() : poll()));

  addLog("Workbench IDE ready.");
  setTheme(stored("plc_theme"));
  syncConnectionUi();
  syncRightPaneUi();
  renderProgramTree();
  renderWatchTree();
  renderHmiTree();
  openPage(location.hash.slice(1) || "overview", false);
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = {
    THEMES, SEVERITIES, KINDS, themeName, formatValue, parseValue, formatDuration, formatCrc,
    commandsFor, matchesFilter, normAddress, pointAddress, bitOf, ioValue, eventRank,
    filterEvents, signalInfo, allSignalIds, signalValue, defaultSignals, laneRange, cyclePosition,
    linkProgramBlocks, extractLadderNetworks, diffLines, analyzeDiffImpact,
    inferBlockKind, parseDbDeclarations, extractVariables, buildCrossReference, validateHardwareRack,
  };
}
if (typeof document !== "undefined") main();
