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
  if (type === "REAL" && typeof value === "number") return String(Number(value.toPrecision(12)));
  return String(value);
}

/** Turns typed text into a value of the given type. */
function parseValue(type, text) {
  const t = String(text).trim();
  if (type === "BOOL") {
    if (/^(true|1|on)$/i.test(t)) return { ok: true, value: true };
    if (/^(false|0|off)$/i.test(t)) return { ok: true, value: false };
    return { ok: false, error: "Type TRUE or FALSE." };
  }
  if (type === "INT") {
    const n = Number(t);
    if (!/^[+-]?\d+$/.test(t) || n < -2147483648 || n > 2147483647) {
      return { ok: false, error: "Type a whole number from -2147483648 to 2147483647." };
    }
    return { ok: true, value: n };
  }
  const n = Number(t);
  if (!/^[+-]?(\d+(\.\d*)?|\.\d+)(e[+-]?\d+)?$/i.test(t) || !Number.isFinite(n)) {
    return { ok: false, error: "Type a number, such as 12.5." };
  }
  return { ok: true, value: n };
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
function commandsFor(state, online) {
  return {
    start: online && state === "STOP",
    stop: online && state === "RUN",
    reset: online && state === "FAULT",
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
  ai: { prefix: "IW", bits: false, count: 8, input: true, title: "Analog inputs" },
  aq: { prefix: "QW", bits: false, count: 8, input: false, title: "Analog outputs" },
  encoders: { prefix: "ENC", bits: false, count: 4, input: true, title: "Encoders" },
};

/** Address without "%", such as IX1.2 or IW3. */
function pointAddress(kind, index) {
  const k = KINDS[kind];
  return k.bits ? `${k.prefix}${index >> 3}.${index & 7}` : `${k.prefix}${index}`;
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

/** Extracts simple boolean/assignment rungs from ST code for the read-only Ladder view. */
function extractLadderNetworks(code) {
  const nets = [];
  const lines = String(code || "").split(/\r?\n/);
  let curCond = null;
  let inElse = false;
  for (let i = 0; i < lines.length; i++) {
    const clean = lines[i].split("//")[0].trim();
    if (!clean) continue;
    const ifM = clean.match(/^IF\s+(.+?)\s+THEN$/i);
    if (ifM) { curCond = ifM[1].trim(); inElse = false; continue; }
    if (/^ELSE$/i.test(clean)) { inElse = true; continue; }
    if (/^END_IF;?$/i.test(clean)) { curCond = null; inElse = false; continue; }
    const asg = clean.match(/^([%A-Za-z_][A-Za-z0-9_.]*)\s*:=\s*(.+?);?$/);
    if (asg) {
      const target = asg[1];
      const rhs = asg[2].trim();
      const contacts = [];
      if (curCond) {
        const parts = curCond.split(/\bAND\b/i);
        for (const p of parts) {
          const t = p.trim().replace(/^\(|\)$/g, "");
          const neg = /^NOT\s+/i.test(t);
          const sym = neg ? t.replace(/^NOT\s+/i, "").trim() : t;
          contacts.push({ sym, nc: inElse ? !neg : neg });
        }
      }
      nets.push({ line: i + 1, contacts, target, rhs });
    }
  }
  return nets;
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
          name: "Safety_Interlocks [FC1]",
          code: [
            "// External safety relay status check",
            "VAR",
            "    SafetyOk : BOOL;",
            "END_VAR",
            "",
            "SafetyOk := %IX0.0;",
            "IF NOT SafetyOk THEN",
            "    %QX0.0 := FALSE;",
            "END_IF;",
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
          name: "Main [OB1]",
          code: [
            "// Main cyclic program logic",
            "VAR",
            "    Running : BOOL;",
            "    Counter : INT;",
            "END_VAR",
            "",
            "IF SafetyOk THEN",
            "    Running := TRUE;",
            "    Counter := Counter + 1;",
            "ELSE",
            "    Running := FALSE;",
            "END_IF;",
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
      const parsed = JSON.parse(stored("plc_program_tree_v1"));
      if (Array.isArray(parsed) && parsed.length) return parsed;
    } catch { /* fallback to default */ }
    return JSON.parse(JSON.stringify(DEFAULT_FOLDERS));
  }

  function saveProgramTree() {
    store("plc_program_tree_v1", JSON.stringify(state.programFolders));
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
    stViewMode: "edit", // "edit" | "monitor" | "ladder" | "compare" | "linked"
    stErrorLine: null,
    stStatus: { kind: "", text: "" },
    watchTables: loadWatchTables(),
    activeWatchIdx: 0,
    tagsDraft: null,
    tagsDirty: false,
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
    if (!btn) return;
    if (remoteChanged) {
      setClass(btn, "tb-btn sync-diff");
      setText($("syncDot"), "\u25d0");
      setText($("syncLabel"), "PLC changed");
    } else if (localChanged) {
      setClass(btn, "tb-btn sync-diff");
      setText($("syncDot"), "\u25d0");
      setText($("syncLabel"), "Offline differs");
    } else {
      setClass(btn, "tb-btn sync-ok");
      setText($("syncDot"), "\u25cf");
      setText($("syncLabel"), "In sync");
    }
  }

  function loadWatchTables() {
    try {
      const parsed = JSON.parse(stored("plc_watch_tables_v1"));
      if (Array.isArray(parsed) && parsed.length) return parsed;
    } catch { /* fallback */ }
    return [{ name: "Watch_table_1", items: [{ kind: "io", ref: "IX0.0" }, { kind: "io", ref: "QX0.0" }, { kind: "io", ref: "IW0" }, { kind: "io", ref: "ENC0" }] }];
  }

  function saveWatchTables() {
    store("plc_watch_tables_v1", JSON.stringify(state.watchTables));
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
      throw new Error((data && data.error) || plain || `HTTP ${response.status} ${response.statusText}`);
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
      if (view) {
        for (const [name, path] of Object.entries(view.paths())) {
          data[name] = await request("GET", path);
        }
      }
      if (state.drawerOpen && state.drawerTab === "events" && !data.events) {
        data.events = await request("GET", "/api/events");
      }
      if (state.simOpen && !data.io) {
        data.io = await request("GET", "/api/io");
      }
      if (current()) {
        if (data.events) state.lastEvents = data.events;
        if (data.variables) state.lastVariables = data.variables;
        if (data.tags) state.lastTags = data.tags;
        if (data.io) state.lastIo = data.io;
        if (view && state.monitor) view.update(data);
        if (state.drawerOpen && state.drawerTab === "events") renderDrawer();
        if (state.simOpen && data.io) syncSimPanel(data.io);
        showPollError("");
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

  function setOnline(online) {
    if (online) state.lastOk = new Date();
    if (online === state.online) return;
    state.online = online;
    document.body.classList.toggle("offline", !online);
    $("offlineBanner").hidden = online;
    setText(
      $("offlineBanner"),
      online
        ? ""
        : "No connection to the PLC. " +
            (state.lastOk ? `Values are from ${state.lastOk.toLocaleTimeString()}. ` : "") +
            "Trying again.",
    );
    setText($("sbLink"), online ? "Online: " + location.host : "Offline: " + location.host);
    if (!online) {
      setText($("stateBadge"), "\u2715 No connection");
      setClass($("stateBadge"), "state state-offline");
      $("outputsBadge").hidden = true;
      $("outputsWarnBanner").hidden = true;
      showCommands();
    }
  }

  function showStatus(status) {
    state.status = status;
    setText($("projectName"), status.name);
    setAttr($("projectName"), "title", status.name);
    const title = `${status.name} \u2013 PLC Workbench`;
    if (document.title !== title) document.title = title;

    const symbols = { RUN: "\u25b6", STOP: "\u25a0", FAULT: "\u25b2", STARTING: "\u25cc" };
    setText($("stateBadge"), `${symbols[status.state] || "?"} ${status.state}`);
    setClass($("stateBadge"), "state state-" + String(status.state).toLowerCase());

    const isStoppedOrFault = status.state === "STOP" || status.state === "FAULT";
    $("outputsBadge").hidden = !(isStoppedOrFault && status.outputs_off);
    $("outputsWarnBanner").hidden = !(isStoppedOrFault && !status.outputs_off);
    if (status.fault && !status.outputs_off) {
      setText($("outputsWarnText"), `FAULT ${status.fault.code}: ${status.fault.message}`);
    } else {
      setText($("outputsWarnText"), "Outputs off is not confirmed by all devices.");
    }

    const forces = Number(status.active_forces) || 0;
    $("forceBanner").hidden = forces === 0;
    setText($("forceText"), forces === 1 ? "1 point is forced." : `${forces} points are forced.`);

    setClass($("ledRun"), "led" + (status.state === "RUN" ? " on-ok" : ""));
    setClass($("ledStop"), "led" + (status.state === "STOP" ? " on-warn" : ""));
    setClass($("ledFault"), "led" + (status.state === "FAULT" ? " on-err" : ""));
    setClass($("ledForce"), "led" + (forces > 0 ? " on-warn" : ""));

    $("btnSim").hidden = status.fieldbus !== "sim";
    if (status.fieldbus !== "sim" && state.simOpen) toggleSimPanel(false);

    const crcText = formatCrc(status.program && status.program.crc);
    setText(
      $("onlineMeta"),
      `${status.state} | Cycle ${status.cycle} | Scan ${status.period_us} \u00b5s (Exec ${formatValue("REAL", status.timing.avg_exec_us)} \u00b5s) | Forces ${forces}`,
    );
    setText($("sbCycle"), "Cycle " + status.cycle);
    setText($("sbScan"), `Scan ${status.period_us} \u00b5s (p99 ${status.timing.p99_jitter_us} \u00b5s)`);
    setText($("sbCrc"), `CRC ${crcText}`);
    if (state.onlineBaselineCrc === null && status.program && status.program.crc !== undefined) {
      state.onlineBaselineCrc = status.program.crc;
    }
    updateSyncBadge();
    showCommands();
  }

  function showCommands() {
    const current = state.status && state.status.state;
    const allowed = commandsFor(current, Boolean(state.online && state.pollEnabled));
    for (const [name, id] of [["start", "cmdStart"], ["stop", "cmdStop"], ["reset", "cmdReset"]]) {
      setAttr($(id), "aria-disabled", !allowed[name]);
    }
  }

  // ---------- tabs & navigation

  const pages = {
    overview: { title: "Overview & health", short: "Overview", build: overviewPage },
    program: { title: "Program [main.st]", short: "Program (ST)", build: programPage },
    variables: { title: "Variables", short: "Variables", build: variablesPage },
    watch: { title: "Watch tables", short: "Watch tables", build: watchPage },
    io: { title: "I/O & force table", short: "I/O & Force", build: ioPage },
    tags: { title: "PLC tags", short: "PLC Tags", build: tagsPage },
    hardware: { title: "Device configuration", short: "Hardware", build: hardwarePage, flush: true },
    trace: { title: "Trace (1 kHz)", short: "Trace 1 kHz", build: tracePage },
    events: { title: "Diagnostics buffer", short: "Diagnostics", build: eventsPage },
  };

  function renderTabs() {
    const bar = $("tabBar");
    bar.replaceChildren();
    for (const id of state.openTabs) {
      const meta = pages[id];
      if (!meta) continue;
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
        el("span", null, meta.short),
      );
      if (state.openTabs.length > 1) {
        tab.append(el("button", {
          type: "button",
          class: "tab-close",
          "aria-label": "Close " + meta.short,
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
        el("span", null, folder.open ? "\u25be" : "\u25b8"),
        el("span", null, folder.name),
        el("span", { class: "pf-count" }, String(folder.blocks.length)),
      );
      host.append(fBtn);
      if (folder.open) {
        const list = el("div", { class: "pf-list" });
        for (const blk of folder.blocks) {
          const isAct = state.page === "program" && state.activeBlockId === blk.id;
          list.append(el("button", {
            type: "button",
            class: "pf-block" + (isAct ? " active" : ""),
            onclick: () => {
              state.activeBlockId = blk.id;
              if (state.stViewMode === "linked") state.stViewMode = "edit";
              if (state.page === "program") {
                const root = $("page");
                root.replaceChildren();
                state.view = programPage(root);
                renderProgramTree();
                poll();
              } else {
                openPage("program", false);
              }
            },
          }, el("span", { class: "t-tag t-st" }, "ST"), el("span", { class: "pf-block-name" }, blk.name)));
        }
        host.append(list);
      }
    }
  }

  function addProgramFolder() {
    const num = String(state.programFolders.length + 1).padStart(2, "0");
    const name = prompt("New folder name:", `${num}_Subsystem`);
    if (!name || !name.trim()) return;
    state.programFolders.push({ id: "f-" + Date.now(), name: name.trim(), open: true, blocks: [] });
    saveProgramTree();
    renderProgramTree();
    if (state.page === "program") {
      const root = $("page");
      root.replaceChildren();
      state.view = programPage(root);
    }
    addLog(`Created folder '${name.trim()}'`);
  }

  function addProgramBlock(targetFolderId) {
    const folder = state.programFolders.find((f) => f.id === targetFolderId)
      || (findBlock(state.activeBlockId) && findBlock(state.activeBlockId).folder)
      || state.programFolders[0];
    if (!folder) return;
    const name = prompt(`New ST block in '${folder.name}':`, `Logic_${folder.blocks.length + 1} [FC${folder.blocks.length + 1}]`);
    if (!name || !name.trim()) return;
    const blk = {
      id: "b-" + Date.now(),
      name: name.trim(),
      code: `// ${folder.name} / ${name.trim()}\nVAR\nEND_VAR\n\n`,
    };
    folder.open = true;
    folder.blocks.push(blk);
    state.activeBlockId = blk.id;
    state.stViewMode = "edit";
    saveProgramTree();
    renderProgramTree();
    if (state.page === "program") {
      const root = $("page");
      root.replaceChildren();
      state.view = programPage(root);
    } else {
      openPage("program", false);
    }
    addLog(`Created block '${blk.name}' in '${folder.name}'`);
  }

  function openPage(id, focus) {
    const pageId = Object.prototype.hasOwnProperty.call(pages, id) ? id : "overview";
    if (!state.openTabs.includes(pageId)) state.openTabs.push(pageId);
    if (location.hash !== "#" + pageId) {
      history.replaceState(null, "", "#" + pageId);
    }
    if (pageId === state.page) {
      renderTabs();
      renderProgramTree();
      return;
    }
    state.page = pageId;
    state.revision++;
    for (const link of document.querySelectorAll(".tree a")) {
      if (link.dataset.page === pageId) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    setText($("pageTitle"), pages[pageId].title);
    showPollError("");
    const root = $("page");
    root.classList.toggle("page-flush", Boolean(pages[pageId].flush));
    root.replaceChildren();
    root.scrollTop = 0;
    state.view = pages[pageId].build(root);
    renderTabs();
    renderProgramTree();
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

  const ST_KEYWORDS = new Set(["VAR", "END_VAR", "IF", "THEN", "ELSIF", "ELSE", "END_IF", "AND", "OR", "XOR", "NOT", "TRUE", "FALSE", "BOOL", "INT", "DINT", "REAL", "LREAL", "TON", "TOF", "R_TRIG", "F_TRIG", "PID"]);

  function buildHighlightedLine(lineText) {
    const frag = document.createDocumentFragment();
    const cmtIdx = lineText.indexOf("//");
    const codePart = cmtIdx >= 0 ? lineText.slice(0, cmtIdx) : lineText;
    const cmtPart = cmtIdx >= 0 ? lineText.slice(cmtIdx) : "";
    const parts = codePart.split(/(%[A-Za-z0-9_.]+|\b[A-Za-z_][A-Za-z0-9_]*\b)/g);
    for (const part of parts) {
      if (!part) continue;
      if (part.startsWith("%")) frag.append(el("span", { class: "tok-addr" }, part));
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
    const v = varMap.get(clean.toLowerCase());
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
        captureOnlineBaseline(newCrc);
        updateSyncBadge();
        const msg = `Online change active (${label}, CRC ${formatCrc(newCrc)}).`;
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

    plcbInput.addEventListener("change", async () => {
      const f = plcbInput.files && plcbInput.files[0];
      if (!f) return;
      const buf = await f.arrayBuffer();
      plcbInput.value = "";
      await deployPlcbBytes(buf, f.name);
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

    const modeSeg = el("div", { class: "seg" },
      ...[["edit", "Edit"], ["monitor", "Online monitor"], ["ladder", "Ladder (LAD)"], ["compare", "Compare (Diff)"], ["linked", "Linked"]].map(([m, lbl]) =>
        el("button", {
          type: "button",
          class: state.stViewMode === m ? "active" : "",
          onclick: () => { state.stViewMode = m; remountProgram(); },
        }, lbl),
      ),
    );

    const crcLabel = el("span", { class: "mono" }, "\u2014");
    const pathLabel = state.stViewMode === "linked"
      ? "Linked output (all folders combined in scan order)"
      : (activeFolder && activeBlock ? `${activeFolder.name} / ${activeBlock.name}` : "No block selected");

    root.append(
      fileInput,
      plcbInput,
      el("div", { class: "toolbar" },
        el("button", { type: "button", class: "sbtn sbtn-primary", onclick: () => plcbInput.click(), title: "Deploy compiled .plcb bytecode via PUT /api/program" }, "Deploy .plcb"),
        modeSeg,
        el("button", { type: "button", class: "sbtn", onclick: addProgramFolder }, "+ Folder"),
        el("button", { type: "button", class: "sbtn", onclick: () => addProgramBlock(activeFolder && activeFolder.id) }, "+ Block"),
        el("label", null, "Folder", folderSel),
        el("button", {
          type: "button",
          class: "sbtn",
          onclick: () => {
            if (!activeBlock) return;
            const next = prompt("Rename block:", activeBlock.name);
            if (!next || !next.trim()) return;
            activeBlock.name = next.trim();
            saveProgramTree();
            remountProgram();
          },
        }, "Rename"),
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
            remountProgram();
            addLog(`Deleted block '${activeBlock.name}'`);
          },
        }, "Delete"),
        el("button", { type: "button", class: "sbtn", onclick: () => fileInput.click() }, "Load .st"),
        el("button", { type: "button", class: "sbtn", onclick: saveLocal }, "Export .st"),
      ),
    );

    // MODE 1: LINE-BY-LINE ONLINE MONITOR (ZERO JUMP)
    if (state.stViewMode === "monitor") {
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
        const tokens = (line.split("//")[0].match(/%[A-Za-z0-9_.]+|\b[A-Za-z_][A-Za-z0-9_]*\b/g) || [])
          .filter((t) => !ST_KEYWORDS.has(t.toUpperCase()));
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
          const coilSvg = makeSvgElem("coil", false);
          const wEnd = el("div", { class: "l-wire" });
          body.append(wGrow, el("div", { class: "l-elem" }, el("span", { class: "l-lbl mono" }, `${n.target} := ${n.rhs}`), coilSvg), wEnd);
          host.append(el("div", { class: "lad-net" },
            el("div", { class: "lad-head" }, el("span", null, `Network ${idx + 1} (Line ${n.line})`), el("span", { class: "mono muted" }, n.target)),
            body,
          ));
          netRefs.push({ body, wStart, wGrow, wEnd, coilSvg, target: n.target, elems });
        });
      }
      root.append(host, statusBanner);
      return {
        paths: () => ({ variables: "/api/variables", io: "/api/io" }),
        update({ variables, io }) {
          const varMap = new Map((variables || []).map((v) => [v.name.toLowerCase(), v]));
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
            nr.coilSvg.setAttribute("class", "l-svg" + (coilOn ? " on" : ""));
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
          el("button", { type: "button", class: "sbtn sbtn-primary", onclick: () => plcbInput.click() }, "Deploy compiled .plcb"),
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
      root.append(impactBox, diffWrap, statusBanner);
      return {
        paths: () => ({ tags: "/api/tags" }),
        update() {},
      };
    }

    // MODE 3 & 4: EDIT (LINE-NUMBERED) OR LINKED PREVIEW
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

    const monList = el("div", { class: "st-mon-list" });
    const syncMon = keyed(monList);

    root.append(
      el("div", { class: "st-grid" },
        el("div", { class: "st-editor-wrap" },
          el("div", { class: "st-col-head" }, el("span", null, pathLabel), el("span", { class: "mono" }, "PLC CRC: ", crcLabel)),
          el("div", { class: "st-ed-body" }, gutter, textarea),
        ),
        el("div", null,
          el("div", { class: "st-col-head" }, el("span", null, "Online values (live)")),
          monList,
        ),
      ),
      statusBanner,
    );

    return {
      paths: () => ({ variables: "/api/variables" }),
      update({ variables }) {
        if (state.status) setText(crcLabel, formatCrc(state.status.program.crc));
        syncMon(
          variables,
          (v) => v.name,
          (v) => {
            const val = el("span", { class: "pill mono" }, "\u2014");
            const node = el("div", { class: "st-mon-row" }, el("span", { class: "mono name" }, v.name), val);
            return { node, val };
          },
          (row, v) => {
            setText(row.val, formatValue(v.type, v.value));
            const cls = v.type === "BOOL" ? (v.value ? "pill pill-ok mono" : "pill mono") : "pill mono";
            setClass(row.val, cls);
          },
        );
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

    const addIn = el("input", { class: "in-sm mono", placeholder: "Variable name or %IX0.0 / %QX0.0 / %IW0", style: "width:240px;", "aria-label": "Watch item" });
    const view = table("Watch table", ["Item", "Source", "Live value", "Status", "Actions"]);
    const sync = keyed(view.body);

    function addWatchItem() {
      const raw = addIn.value.trim();
      if (!raw) return;
      const isIo = raw.startsWith("%") || /^(IX|QX|IW|QW|ENC)\d/i.test(raw);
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
          onclick: () => {
            const name = prompt("New watch table name:", `Watch_table_${state.watchTables.length + 1}`);
            if (!name || !name.trim()) return;
            state.watchTables.push({ name: name.trim(), items: [] });
            state.activeWatchIdx = state.watchTables.length - 1;
            saveWatchTables();
            const p = $("page");
            p.replaceChildren();
            state.view = watchPage(p);
            poll();
          },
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
            if (it.kind === "io" && !it.ref.startsWith("ENC")) {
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
    const view = table("Variables", ["Name", "Type", "Value", "Retain"]);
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
      row.node.append(el("td", { class: "name mono" }, name), el("td", { class: "nowrap" }, type), valueCell, retain);
      row.retain = retain;
      return row;
    }

    root.append(
      el("div", { class: "toolbar" }, filterBox("variables", "Filter variables...", applyFilter), count),
      view.node,
      el("p", { class: "note" }, "Press Enter to write a value to the PLC. Press Escape to cancel."),
    );
    return {
      paths: () => ({ variables: "/api/variables" }),
      update({ variables }) {
        shown = [];
        sync(variables, (v) => JSON.stringify([v.name, v.type]), createRow, (row, v) => {
          row.value = v.value;
          row.show();
          setText(row.retain, v.retain ? "RETAIN" : "No");
          shown.push(row);
        });
        applyFilter();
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
        actWrap.append(relBtn);
        const node = el("tr", null, addrCell, tagCell, el("td", null, valPill), el("td", null, frcPill), el("td", null, actWrap));
        return { node, tagCell, valPill, frcPill, relBtn };
      }
      const node = el("tr", null, addrCell, tagCell, el("td", null, valPill), el("td", null, frcPill), el("td", { class: "muted" }, "Read-only"));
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

  // ---------- page: Device Configuration (3-Pane TIA Interactive Editor)

  const HW_CATALOG = [
    { module: "EK1100", part_number: "EtherCAT Coupler", role: "Bus Coupler", category: "Fieldbus", address_range: "E-Bus", description: "100BASE-TX EtherCAT coupler and E-bus power feed" },
    { module: "EL1008", part_number: "8x DI 24VDC", role: "Digital Input", category: "Digital I/O", address_range: "%IX1.0 .. %IX1.7", description: "8-channel 24VDC digital input terminal" },
    { module: "EL1809", part_number: "16x DI 24VDC", role: "Digital Input", category: "Digital I/O", address_range: "%IX1.0 .. %IX2.7", description: "16-channel 24VDC digital input terminal" },
    { module: "EL2008", part_number: "8x DO 24VDC", role: "Digital Output", category: "Digital I/O", address_range: "%QX1.0 .. %QX1.7", description: "8-channel 24VDC 0.5A digital output terminal" },
    { module: "EL2809", part_number: "16x DO 24VDC", role: "Digital Output", category: "Digital I/O", address_range: "%QX1.0 .. %QX2.7", description: "16-channel 24VDC 0.5A digital output terminal" },
    { module: "EL3004", part_number: "4x AI +/-10V / RTD", role: "Analog Input", category: "Analog I/O", address_range: "%IW0 .. %IW3", description: "4-channel 16-bit analog input terminal" },
    { module: "EL4004", part_number: "4x AO 0..10V", role: "Analog Output", category: "Analog I/O", address_range: "%QW0 .. %QW3", description: "4-channel 12-bit analog output terminal" },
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
      placeholder: "Filter modules...",
      value: state.hwCatFilter,
      "aria-label": "Filter hardware catalog",
    });
    const catList = el("div", { class: "cat-list" });
    const sidePane = el("aside", { id: "hwSidePane", class: "hw-side-pane" + (state.hwSideCollapsed ? " collapsed" : "") });
    const sideBtn = el("button", {
      type: "button",
      class: "icon-btn",
      "aria-label": "Collapse or expand hardware catalog",
      onclick: () => {
        state.hwSideCollapsed = !state.hwSideCollapsed;
        sidePane.classList.toggle("collapsed", state.hwSideCollapsed);
        setText(sideBtn, state.hwSideCollapsed ? "\u00ab" : "\u00bb");
      },
    }, state.hwSideCollapsed ? "\u00ab" : "\u00bb");
    sidePane.append(
      el("div", { class: "hw-pane-head" }, el("span", { class: "hw-pane-title" }, "Hardware catalog"), sideBtn),
      el("div", { class: "hw-cat-search" }, catSearch),
      catList,
    );

    const splitH = el("div", { class: "split-h" });
    const splitV = el("div", { class: "split-v" });
    bindDrag(splitH, (ev) => {
      if (state.hwPropsCollapsed) return;
      const rect = propsPane.parentElement.getBoundingClientRect();
      propsPane.style.height = Math.min(Math.max(rect.bottom - ev.clientY, 120), Math.max(220, rect.height - 160)) + "px";
    });
    bindDrag(splitV, (ev) => {
      if (state.hwSideCollapsed) return;
      const rect = sidePane.parentElement.getBoundingClientRect();
      sidePane.style.width = Math.min(Math.max(rect.right - ev.clientX, 220), 420) + "px";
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
            el("button", { type: "button", class: "sbtn sbtn-primary", onclick: exportMachineToml }, "Export machine.toml"),
            el("button", { type: "button", class: "sbtn", onclick: () => fileInput.click() }, "Load machine.toml"),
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
        ),
        splitH,
        propsPane,
      ),
      splitV,
      sidePane,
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
      dinSlots.replaceChildren();
      const okLed = state.status && state.status.state !== "FAULT";
      slots.forEach((m, i) => {
        const card = el("button", {
          type: "button",
          class: "slot-card" + (i === 0 ? " slot-cpu" : "") + (i === state.selectedSlot ? " sel" : ""),
          onclick: () => {
            state.selectedSlot = i;
            renderRail();
            renderProps();
          },
        },
          el("div", { class: "slot-top" }, el("span", null, "Slot " + i), el("i", { class: "led" + (okLed ? " on-ok" : " on-err") })),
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

  // ---------- bottom diagnostics drawer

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
    simAiInput = el("input", { class: "in-sm mono", type: "number", value: "0", "aria-label": "Simulated IW0" });
    simEncInput = el("input", { class: "in-sm mono", type: "number", value: "0", "aria-label": "Simulated ENC0" });
    body.append(
      grid,
      el("div", { class: "sim-row" },
        el("label", { class: "mono" }, "%IW0"),
        simAiInput,
        el("button", { type: "button", class: "sbtn", onclick: () => { state.simAi0 = Number(simAiInput.value) || 0; pushSimInputs(); } }, "Set"),
      ),
      el("div", { class: "sim-row" },
        el("label", { class: "mono" }, "%ENC0"),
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
    let di0 = 0;
    for (let b = 0; b < 8; b++) if (state.simBits[b]) di0 |= (1 << b);
    send("PUT", "/api/sim/inputs", { di: [di0], ai: [state.simAi0], encoders: [state.simEnc0] }, `Updated PLCSIM inputs (DI0=0x${di0.toString(16).toUpperCase()})`);
  }

  function toggleSimPanel(force) {
    state.simOpen = force !== undefined ? force : !state.simOpen;
    $("simPanel").hidden = !state.simOpen;
    if (state.simOpen) {
      if (!simBitButtons.length) buildSimPanel();
      if (state.lastIo) syncSimPanel(state.lastIo);
      poll();
    }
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
    $("btnOnline").classList.toggle("is-online", state.pollEnabled);
    document.body.classList.toggle("paused-online", !state.pollEnabled);
    showCommands();
    if (state.pollEnabled) poll();
    else clearTimeout(state.timer);
  });
  $("btnMonitor").addEventListener("click", () => {
    state.monitor = !state.monitor;
    $("btnMonitor").classList.toggle("is-monitor", state.monitor);
    if (state.monitor) poll();
  });
  $("btnSync").addEventListener("click", () => {
    state.stViewMode = "compare";
    if (state.page === "program") {
      const p = $("page");
      p.replaceChildren();
      state.view = programPage(p);
      poll();
    } else {
      openPage("program", true);
    }
  });
  $("btnDownload").addEventListener("click", () => openPage("program", true));
  $("btnSim").addEventListener("click", () => toggleSimPanel());
  $("btnSimClose").addEventListener("click", () => toggleSimPanel(false));
  $("btnPalette").addEventListener("click", openPalette);
  $("btnPaletteClose").addEventListener("click", closePalette);
  $("paletteInput").addEventListener("input", renderPalette);
  $("paletteBg").addEventListener("click", (e) => { if (e.target === $("paletteBg")) closePalette(); });

  $("btnCollapseTree").addEventListener("click", () => {
    const collapsed = $("paneTree").classList.toggle("collapsed");
    setText($("btnCollapseTree"), collapsed ? "\u00bb" : "\u00ab");
  });
  $("btnTreeMobile").addEventListener("click", () => $("paneTree").classList.toggle("mobile-hidden"));
  $("btnAddFolder").addEventListener("click", addProgramFolder);
  $("btnAddBlock").addEventListener("click", () => addProgramBlock());

  $("dTabEvents").addEventListener("click", () => {
    state.drawerTab = "events";
    $("dTabEvents").classList.add("active");
    $("dTabConsole").classList.remove("active");
    setDrawerOpen(true);
  });
  $("dTabConsole").addEventListener("click", () => {
    state.drawerTab = "console";
    $("dTabConsole").classList.add("active");
    $("dTabEvents").classList.remove("active");
    setDrawerOpen(true);
  });
  $("btnDrawerToggle").addEventListener("click", () => setDrawerOpen(!state.drawerOpen));

  $("forceClear").addEventListener("click", () => { $("content").focus(); send("DELETE", "/api/forces", undefined, "Cleared all forces"); });
  $("errorClose").addEventListener("click", () => { showError(""); $("content").focus(); });
  $("skipLink").addEventListener("click", (e) => { e.preventDefault(); $("content").focus(); });

  document.addEventListener("keydown", (e) => {
    if (e.ctrlKey && e.key.toLowerCase() === "k") { e.preventDefault(); openPalette(); }
    else if (e.ctrlKey && e.key.toLowerCase() === "d") { e.preventDefault(); openPage("program", true); }
    else if (e.key === "Escape" && !$("paletteBg").hidden) { closePalette(); }
    else if (e.key === "F7") { e.preventDefault(); $("btnOnline").click(); }
    else if (e.key === "F8") { e.preventDefault(); $("btnMonitor").click(); }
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
  renderProgramTree();
  openPage(location.hash.slice(1) || "overview", false);
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = {
    THEMES, SEVERITIES, KINDS, themeName, formatValue, parseValue, formatDuration, formatCrc,
    commandsFor, matchesFilter, normAddress, pointAddress, bitOf, ioValue, eventRank,
    filterEvents, signalInfo, allSignalIds, signalValue, defaultSignals, laneRange, cyclePosition,
    linkProgramBlocks, extractLadderNetworks, diffLines, analyzeDiffImpact,
  };
}
if (typeof document !== "undefined") main();
