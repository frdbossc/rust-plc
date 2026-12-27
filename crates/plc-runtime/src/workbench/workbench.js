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

// ---------------------------------------------------------------- IDE application

function main() {
  const $ = (id) => document.getElementById(id);

  const DEFAULT_ST = [
    "// IEC 61131-3 Structured Text (ST)",
    "// Edit logic here and click Download (Hot-Reload) to push via PUT /api/program.",
    "",
    "VAR",
    "    Running : BOOL;",
    "    Counter : INT;",
    "END_VAR",
    "",
    "IF NOT %IX0.0 THEN",
    "    Running := FALSE;",
    "    %QX0.0 := FALSE;",
    "ELSE",
    "    Running := TRUE;",
    "    %QX0.0 := TRUE;",
    "    Counter := Counter + 1;",
    "END_IF;",
  ].join("\n");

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
    stSource: stored("plc_st_draft") || DEFAULT_ST,
    stStatus: { kind: "", text: "" },
  };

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

    const symbols = { RUN: "\u25b6", STOP: "\u25a0", FAULT: "\u25b2" };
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

  function openPage(id, focus) {
    const pageId = Object.prototype.hasOwnProperty.call(pages, id) ? id : "overview";
    if (!state.openTabs.includes(pageId)) state.openTabs.push(pageId);
    if (location.hash !== "#" + pageId) {
      history.replaceState(null, "", "#" + pageId);
    }
    if (pageId === state.page) {
      renderTabs();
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
        ["Fieldbus", (s) => s.fieldbus],
        ["Outputs confirmed off", (s) => (s.outputs_off ? "Yes" : "No")],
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

  // ---------- page: Program (ST Editor + Live Online Values + Hot-Reload)

  function programPage(root) {
    const fileInput = el("input", { type: "file", accept: ".st,.scl,.txt", hidden: true });
    const textarea = el("textarea", {
      class: "st-ta",
      spellcheck: "false",
      "aria-label": "Structured Text source",
    });
    textarea.value = state.stSource;
    textarea.addEventListener("input", () => {
      state.stSource = textarea.value;
      store("plc_st_draft", state.stSource);
    });

    fileInput.addEventListener("change", async () => {
      const f = fileInput.files && fileInput.files[0];
      if (!f) return;
      state.stSource = await f.text();
      textarea.value = state.stSource;
      store("plc_st_draft", state.stSource);
      addLog(`Loaded ${f.name} into ST editor`);
      fileInput.value = "";
    });

    const statusBanner = el("div", { class: "st-status", hidden: !state.stStatus.text }, state.stStatus.text);
    if (state.stStatus.kind) statusBanner.classList.add(state.stStatus.kind);

    function setStStatus(kind, text) {
      state.stStatus = { kind, text };
      statusBanner.hidden = !text;
      setClass(statusBanner, "st-status" + (kind ? " " + kind : ""));
      setText(statusBanner, text);
    }

    async function downloadProgram() {
      setStStatus("", "Compiling and downloading to PLC...");
      state.revision++;
      try {
        const res = await request("PUT", "/api/program", { source: textarea.value });
        const crc = res && res.program ? formatCrc(res.program.crc) : formatCrc(res && res.crc);
        const msg = `Hot-reload active (CRC ${crc}).`;
        setStStatus("ok", msg);
        addLog(msg);
        showError("");
      } catch (e) {
        setStStatus("err", "Download rejected: " + e.message);
        addLog("Download failed: " + e.message);
      }
      state.revision++;
      poll();
    }

    function saveLocal() {
      const href = "data:text/plain;charset=utf-8," + encodeURIComponent(textarea.value);
      const a = el("a", { href, download: "main.st" });
      a.click();
      addLog("Saved main.st locally");
    }

    const monList = el("div", { class: "st-mon-list" });
    const syncMon = keyed(monList);
    const crcLabel = el("span", { class: "mono" }, "\u2014");

    root.append(
      fileInput,
      el("div", { class: "toolbar" },
        el("button", { type: "button", class: "sbtn sbtn-primary", onclick: downloadProgram }, "Download (Hot-Reload)"),
        el("button", { type: "button", class: "sbtn", onclick: () => fileInput.click() }, "Load .st file"),
        el("button", { type: "button", class: "sbtn", onclick: saveLocal }, "Save .st"),
        el("span", { class: "note" }, "Active PLC CRC: ", crcLabel),
      ),
      el("div", { class: "st-grid" },
        el("div", { class: "st-editor-wrap" },
          el("div", { class: "st-col-head" }, el("span", null, "ST / SCL Source"), el("span", null, "Ctrl+D to Download")),
          textarea,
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

  // ---------- page: PLC Tags

  function tagsPage(root) {
    const view = table("PLC tags", ["Name", "Address", "Type", "Safety", "Live value", "Comment"]);
    const sync = keyed(view.body);
    const count = el("span", { class: "note", role: "status" });
    let rows = [];

    function applyFilter() {
      let visible = 0;
      for (const r of rows) {
        r.node.hidden = !matchesFilter(r.search, state.filters.tags);
        if (!r.node.hidden) visible++;
      }
      setText(count, `${visible} of ${rows.length} tags`);
    }

    root.append(
      el("div", { class: "toolbar" }, filterBox("tags", "Filter tag name or address...", applyFilter), count),
      view.node,
    );
    return {
      paths: () => ({ tags: "/api/tags" }),
      update({ tags }) {
        rows = [];
        sync(
          tags,
          (t) => t.name + ":" + t.address,
          (t) => {
            const valPill = el("span", { class: "pill mono" }, "\u2014");
            const safeCell = el("td", null, t.safety ? el("span", { class: "pill pill-warn" }, "SAFETY") : el("span", { class: "muted" }, "Standard"));
            const node = el("tr", null,
              el("td", { class: "name" }, t.name),
              el("td", { class: "mono nowrap" }, t.address),
              el("td", { class: "mono nowrap" }, t.type),
              safeCell,
              el("td", null, valPill),
              el("td", { class: "muted" }, t.comment || ""),
            );
            return { node, valPill, search: `${t.name} ${t.address} ${t.comment || ""}` };
          },
          (row, t) => {
            setText(row.valPill, formatValue(t.type, t.value));
            setClass(row.valPill, "pill mono" + (t.type === "BOOL" && t.value ? " pill-ok" : ""));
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
  openPage(location.hash.slice(1) || "overview", false);
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = {
    THEMES, SEVERITIES, KINDS, themeName, formatValue, parseValue, formatDuration, formatCrc,
    commandsFor, matchesFilter, normAddress, pointAddress, bitOf, ioValue, eventRank,
    filterEvents, signalInfo, allSignalIds, signalValue, defaultSignals, laneRange, cyclePosition,
  };
}
if (typeof document !== "undefined") main();
