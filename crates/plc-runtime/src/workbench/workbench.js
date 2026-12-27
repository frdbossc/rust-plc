"use strict";

// Workbench page. A plain script: the browser runs main(), Node only loads the
// pure functions at the top (see the export at the end).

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

// ---------------------------------------------------------------- page

function main() {
  const $ = (id) => document.getElementById(id);

  const state = {
    online: null, // not known yet
    status: null,
    lastOk: null,
    page: null,
    view: null,
    revision: 0, // raised by page changes and writes: older answers are dropped
    busy: false,
    timer: 0,
    filters: { variables: "", tags: "", events: 0 },
    signals: loadSignals(),
  };

  // ---------- storage

  function stored(key) {
    try { return localStorage.getItem(key); } catch { return null; }
  }
  function store(key, value) {
    try { localStorage.setItem(key, value); } catch { /* private mode: keep for this visit only */ }
  }
  function loadSignals() {
    try {
      const list = JSON.parse(stored("plc_trace_signals"));
      return Array.isArray(list) ? list.filter(signalInfo) : null;
    } catch {
      return null;
    }
  }

  // ---------- DOM helpers (text from the server only ever becomes text nodes)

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
    const text = String(value);
    if (node.textContent !== text) node.textContent = text;
  }
  function setAttr(node, name, value) {
    if (node.getAttribute(name) !== String(value)) node.setAttribute(name, value);
  }
  function setClass(node, value) {
    if (node.className !== value) node.className = value;
  }

  /**
   * Brings the children of a container in line with a list, keeping the nodes of
   * items that stay, so focus, selection and scroll position survive.
   */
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
      const plain = text.trim().slice(0, 200);
      throw new Error((data && data.error) || plain || `HTTP ${response.status} ${response.statusText}`);
    }
    if (method === "GET" && (data === undefined || data === null)) throw new Error(`The answer from ${path} is not JSON.`);
    return data;
  }

  function showError(text) {
    $("errorBanner").hidden = !text;
    setText($("errorText"), text || "");
  }

  /** A change on the PLC. Returns true when the server accepted it. */
  async function send(method, path, body) {
    state.revision++;
    let ok = false;
    try {
      await request(method, path, body);
      showError("");
      ok = true;
    } catch (e) {
      showError(e.message);
    }
    state.revision++;
    poll();
    return ok;
  }

  // ---------- polling: one timer, one request at a time

  function schedule(delay) {
    clearTimeout(state.timer);
    state.timer = setTimeout(poll, delay === undefined ? (document.hidden ? 2000 : 250) : delay);
  }

  async function poll() {
    if (state.busy) return; // the running round schedules the next one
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
      for (const [name, path] of Object.entries(view.paths())) {
        data[name] = await request("GET", path);
      }
      if (current()) {
        view.update(data);
        showPollError("");
      }
    } catch (e) {
      if (e instanceof Offline) setOnline(false);
      else {
        // The server answered, so there is a connection.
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
    if (online === state.online) return; // starts as null, so the first answer is always shown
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
      showCommands();
    }
  }

  function showStatus(status) {
    state.status = status;
    setText($("projectName"), status.name);
    setAttr($("projectName"), "title", status.name);
    const title = `${status.name} \u2013 PLC workbench`;
    if (document.title !== title) document.title = title;
    const symbols = { RUN: "\u25b6", STOP: "\u25a0", FAULT: "\u25b2" };
    setText($("stateBadge"), `${symbols[status.state] || "?"} ${status.state}`);
    setClass($("stateBadge"), "state state-" + String(status.state).toLowerCase());
    setText($("sbCycle"), "Cycle " + status.cycle);
    setText($("sbScan"), `Scan ${status.period_us} \u00b5s`);
    const forces = Number(status.active_forces) || 0;
    $("forceBanner").hidden = forces === 0;
    setText($("forceText"), forces === 1 ? "1 point is forced." : `${forces} points are forced.`);
    showCommands();
  }

  function showCommands() {
    const current = state.status && state.status.state;
    const allowed = commandsFor(current, state.online);
    for (const [name, id] of [["start", "cmdStart"], ["stop", "cmdStop"], ["reset", "cmdReset"]]) {
      setAttr($(id), "aria-disabled", !allowed[name]);
    }
  }

  // ---------- pages
  // Each returns { paths(): {name: url}, update(data) } and builds into `root`.

  const pages = {
    overview: { title: "Overview", build: overviewPage },
    variables: { title: "Variables", build: variablesPage },
    io: { title: "I/O", build: ioPage },
    tags: { title: "Tags", build: tagsPage },
    hardware: { title: "Hardware", build: hardwarePage },
    trace: { title: "Trace", build: tracePage },
    events: { title: "Events", build: eventsPage },
  };

  function overviewPage(root) {
    const cards = [
      ["PLC", [
        ["Project", (s) => s.name],
        ["State", (s) => s.state],
        ["Fault", (s) => (s.fault ? `${s.fault.code}: ${s.fault.message}` : "None")],
        ["Fieldbus", (s) => s.fieldbus],
        ["Outputs confirmed off", (s) => (s.outputs_off ? "Yes" : "No")],
        ["Forced points", (s) => s.active_forces],
        ["Uptime", (s) => formatDuration(s.uptime_s)],
        ["Cycle", (s) => s.cycle],
      ]],
      ["Timing", [
        ["Scan time", (s) => `${s.period_us} \u00b5s`],
        ["Execution, average", (s) => `${formatValue("REAL", s.timing.avg_exec_us)} \u00b5s`],
        ["Execution, maximum", (s) => `${s.timing.max_exec_us} \u00b5s`],
        ["Jitter, p99", (s) => `${s.timing.p99_jitter_us} \u00b5s`],
        ["Jitter, maximum", (s) => `${s.timing.max_jitter_us} \u00b5s`],
        ["Overruns", (s) => s.timing.overruns],
      ]],
      ["Program", [
        ["Checksum", (s) => formatCrc(s.program.crc)],
        ["Instructions", (s) => s.program.ops],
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

  function filterBox(page, apply) {
    const input = el("input", { type: "search", value: state.filters[page], autocomplete: "off", spellcheck: "false" });
    input.addEventListener("input", () => {
      state.filters[page] = input.value;
      apply();
    });
    return el("label", null, "Filter by name", input);
  }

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
        button.addEventListener("click", () => send("PUT", path(name), { value: !row.value }));
        row.show = () => {
          setText(button, formatValue(type, row.value));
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
        let dirty = false; // typed and not yet written
        let held = false; // focused: keep the field still until Enter or Escape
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
        input.addEventListener("focus", () => {
          held = true;
          input.select();
        });
        input.addEventListener("blur", release);
        input.addEventListener("input", () => {
          dirty = true;
          input.removeAttribute("aria-invalid");
        });
        input.addEventListener("keydown", async (event) => {
          if (event.key === "Escape") {
            release();
            input.select();
          } else if (event.key === "Enter") {
            if (!dirty) {
              // Nothing typed: writing the frozen text could put an old value back.
              release();
              input.select();
              return;
            }
            const parsed = parseValue(type, input.value);
            if (!parsed.ok) {
              input.setAttribute("aria-invalid", "true");
              showError(`${name}: ${parsed.error}`);
              return;
            }
            const sent = input.value;
            const ok = await send("PUT", path(name), { value: parsed.value });
            if (input.value !== sent) return; // the user typed on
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
      el("div", { class: "toolbar" }, filterBox("variables", applyFilter), count),
      view.node,
      el("p", { class: "note" }, "Enter writes a value to the PLC. Escape cancels."),
    );
    return {
      paths: () => ({ variables: "/api/variables" }),
      update({ variables }) {
        shown = [];
        sync(variables, (v) => JSON.stringify([v.name, v.type]), createRow, (row, v) => {
          row.value = v.value;
          row.show();
          setText(row.retain, v.retain ? "Yes" : "No");
          shown.push(row);
        });
        applyFilter();
      },
    };
  }

  function ioPage(root) {
    const points = new Map(); // address -> { button, value, kind, index }
    let io = null;
    let forces = new Map();
    let tagNames = null;
    let selected = null;
    let editor = null;

    const column = el("div", { class: "io-points" });
    for (const [kind, k] of Object.entries(KINDS)) {
      const grid = el("div", { class: "io-grid " + (k.bits ? "io-bits" : "io-words") });
      for (let index = 0; index < k.count; index++) {
        const address = pointAddress(kind, index);
        if (k.bits && index % 8 === 0) grid.append(el("span", { class: "io-label mono" }, `%${k.prefix}${index / 8}`));
        const value = el("span", { class: "mono" }, "\u2014");
        const mark = el("small", null, k.bits ? "." + (index & 7) : "%" + address);
        const button = el("button", { type: "button", class: "point", "aria-pressed": "false" }, mark, value);
        button.addEventListener("click", (event) => {
          select(address);
          // detail 0: activated by keyboard, so take the focus along to the panel.
          if (event.detail === 0) detail.querySelector("button, input").focus();
        });
        grid.append(button);
        points.set(address, { kind, index, button, value, mark, label: mark.textContent });
      }
      column.append(el("section", null, el("h3", null, k.title), grid));
    }

    const detail = el("section", { class: "card", "aria-label": "Selected point" },
      el("h3", null, "Selected point"),
      el("p", { class: "note" }, "Pick a point to force it or, with the simulator, to set an input."));
    detail.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && selected) points.get(selected).button.focus();
    });
    const forceItems = el("ul", { class: "force-list" });
    const unforceAll = el("button", { type: "button", onclick: () => send("DELETE", "/api/forces") }, "Unforce all");
    const syncForces = keyed(forceItems);
    const noForces = el("p", { class: "note" }, "No forced points.");
    const side = el("div", { class: "io-side" },
      detail,
      el("section", { class: "card" },
        el("h3", null, "Forced points"),
        noForces,
        forceItems,
        el("div", { class: "row" }, unforceAll),
        el("p", { class: "note" }, "In STOP and FAULT the PLC turns all outputs off, also forced ones.")),
    );

    function forceText(kind, value) {
      return KINDS[kind].bits ? (value ? "1" : "0") : String(value);
    }

    function valueControls(address, kind, verb, write) {
      const row = el("div", { class: "row" });
      if (KINDS[kind].bits) {
        for (const v of [1, 0]) {
          row.append(el("button", { type: "button", onclick: () => write(v === 1) }, `${verb} ${v}`));
        }
        return row;
      }
      const input = el("input", { class: "mono", inputmode: "numeric", autocomplete: "off",
        "aria-label": `${verb}: value for %${address}` });
      const apply = () => {
        const parsed = parseValue("INT", input.value);
        input.setAttribute("aria-invalid", String(!parsed.ok));
        if (parsed.ok) write(parsed.value);
        else showError(`%${address}: ${parsed.error}`);
      };
      input.addEventListener("keydown", (e) => { if (e.key === "Enter") apply(); });
      row.append(input, el("button", { type: "button", onclick: apply }, verb));
      return row;
    }

    function select(address) {
      selected = address;
      const { kind } = points.get(address);
      const actual = el("dd", { class: "mono" });
      const forced = el("dd", { class: "mono" });
      const tags = el("dd");
      const unforce = el("button", { type: "button", onclick: () => {
        if (unforce.getAttribute("aria-disabled") !== "true") send("DELETE", "/api/forces/" + address);
      } }, "Unforce");
      const simRow = KINDS[kind].input
        ? el("div", null,
            el("p", { class: "note" }, "Simulator input"),
            valueControls(address, kind, "Set", (value) => send("PUT", "/api/sim/inputs", { ["%" + address]: value })))
        : null;
      detail.replaceChildren(
        el("h3", { class: "mono" }, "%" + address),
        el("dl", null, el("dt", null, "Tag"), tags, el("dt", null, "Value"), actual, el("dt", null, "Force"), forced),
        el("p", { class: "note" }, "Set a force"),
        valueControls(address, kind, "Force", (value) => send("PUT", "/api/forces/" + address, { value })),
        el("div", { class: "row" }, unforce),
        simRow || "",
      );
      editor = { actual, forced, tags, unforce, simRow };
      draw();
    }

    function draw() {
      for (const [address, p] of points) {
        const value = ioValue(io, p.kind, p.index);
        const force = forces.get(address);
        const isForced = force !== undefined;
        const bits = KINDS[p.kind].bits;
        setText(p.value, value === null ? "\u2014" : String(value));
        setText(p.mark, isForced ? p.label + " F" : p.label);
        setClass(p.button, "point" + (isForced ? " forced" : bits && value ? " on" : ""));
        setAttr(p.button, "aria-pressed", address === selected);
        const tag = tagNames && tagNames.get(address);
        const note = isForced ? `, forced to ${forceText(p.kind, force)}` : "";
        const label = `%${address}${tag ? " " + tag : ""}, value ${value === null ? "unknown" : value}${note}`;
        setAttr(p.button, "aria-label", label);
        setAttr(p.button, "title", label);
      }
      if (selected && editor) {
        const p = points.get(selected);
        const value = ioValue(io, p.kind, p.index);
        const force = forces.get(selected);
        setText(editor.actual, value === null ? "\u2014" : value);
        setText(editor.forced, force === undefined ? "Not forced" : "Forced to " + forceText(p.kind, force));
        setText(editor.tags, (tagNames && tagNames.get(selected)) || "\u2014");
        setAttr(editor.unforce, "aria-disabled", force === undefined);
        if (editor.simRow) editor.simRow.hidden = !state.status || state.status.fieldbus !== "sim";
      }
    }

    function createForce(force) {
      const address = normAddress(force.address);
      const text = el("span", { class: "mono" });
      const node = el("li", null, text,
        el("button", { type: "button", "aria-label": "Unforce %" + address,
          onclick: () => {
            unforceAll.focus(); // this row is about to go
            send("DELETE", "/api/forces/" + encodeURIComponent(address));
          } }, "Unforce"));
      return { node, text };
    }

    root.append(el("div", { class: "io-layout" }, column, side));
    return {
      paths: () => ({ io: "/api/io", forces: "/api/forces", tags: "/api/tags" }),
      update(data) {
        io = data.io;
        tagNames = new Map(data.tags.filter((t) => t.address).map((t) => [normAddress(t.address), t.name]));
        forces = new Map(data.forces.map((f) => [normAddress(f.address), f.value]));
        noForces.hidden = data.forces.length > 0;
        syncForces(data.forces, (f) => normAddress(f.address), createForce, (row, f) => {
          const bits = /^[IQ]X/.test(normAddress(f.address));
          setText(row.text, `F %${normAddress(f.address)} = ${bits ? Number(Boolean(f.value)) : f.value}`);
        });
        draw();
      },
    };
  }

  function tagsPage(root) {
    const view = table("Tags", ["Name", "Address", "Type", "Value", "Safety", "Comment"]);
    const sync = keyed(view.body);
    const count = el("span", { class: "note", role: "status" });
    let shown = [];

    function applyFilter() {
      let visible = 0;
      for (const row of shown) {
        row.node.hidden = !matchesFilter(row.name, state.filters.tags);
        if (!row.node.hidden) visible++;
      }
      setText(count, `${visible} of ${shown.length} tags`);
    }

    root.append(el("div", { class: "toolbar" }, filterBox("tags", applyFilter), count), view.node);
    return {
      paths: () => ({ tags: "/api/tags" }),
      update({ tags }) {
        shown = [];
        sync(tags, (t) => t.name, (tag) => {
          const cells = {
            address: el("td", { class: "mono nowrap" }),
            type: el("td", { class: "nowrap" }),
            value: el("td", { class: "mono nowrap" }),
            safety: el("td", { class: "nowrap" }),
            comment: el("td"),
          };
          const node = el("tr", null, el("td", { class: "name mono" }, tag.name), ...Object.values(cells));
          return { node, cells, name: tag.name };
        }, (row, tag) => {
          setText(row.cells.address, tag.address || "\u2014");
          setText(row.cells.type, tag.type);
          setText(row.cells.value, formatValue(tag.type, tag.value));
          if (Boolean(row.cells.safety.firstChild) !== Boolean(tag.safety)) {
            row.cells.safety.replaceChildren(...(tag.safety ? [el("span", { class: "tag tag-warn" }, "Safety")] : []));
          }
          setText(row.cells.comment, tag.comment);
          shown.push(row);
        });
        applyFilter();
      },
    };
  }

  function hardwarePage(root) {
    const view = table("Rack", ["Slot", "Module", "Part number", "Role", "Address range", "Description"]);
    const sync = keyed(view.body);
    const empty = el("p", { class: "note", hidden: "hidden" }, "No modules in machine.toml.");
    const names = ["slot", "module", "part_number", "role", "address_range", "description"];
    root.append(view.node, empty);
    return {
      paths: () => ({ rack: "/api/hardware" }),
      update({ rack }) {
        empty.hidden = rack.length > 0;
        sync(rack, (m) => m.slot, () => {
          const cells = names.map(() => el("td"));
          return { node: el("tr", null, ...cells), cells };
        }, (row, module) => names.forEach((n, i) => setText(row.cells[i], module[n] === "" ? "\u2014" : module[n])));
      },
    };
  }

  function eventsPage(root) {
    const view = table("Events", ["No.", "Time", "Cycle", "Severity", "Source", "Message"]);
    const sync = keyed(view.body);
    const count = el("span", { class: "note", role: "status" });
    const select = el("select", null,
      el("option", { value: "0" }, "All"),
      el("option", { value: "1" }, "Warnings and faults"),
      el("option", { value: "2" }, "Faults only"));
    select.value = String(state.filters.events);
    let events = [];

    function draw() {
      const list = filterEvents(events, state.filters.events);
      sync(list, (e) => `${e.seq}/${e.unix_ms}`, (e) => {
        const rank = eventRank(e.severity);
        const node = el("tr", null,
          el("td", { class: "nowrap" }, e.seq),
          el("td", { class: "nowrap" }, new Date(e.unix_ms).toLocaleString()),
          el("td", { class: "nowrap" }, e.cycle),
          el("td", { class: "nowrap" }, el("span", { class: "tag " + ["", "tag-warn", "tag-err"][rank] }, e.severity)),
          el("td", null, e.source),
          el("td", null, e.message));
        return { node };
      }, () => {});
      setText(count, `${list.length} of ${events.length} events, newest first`);
    }

    select.addEventListener("change", () => {
      state.filters.events = Number(select.value);
      draw();
    });
    root.append(el("div", { class: "toolbar" }, el("label", null, "Severity", select), count), view.node);
    return {
      paths: () => ({ events: "/api/events" }),
      update(data) {
        events = data.events;
        draw();
      },
    };
  }

  function tracePage(root) {
    let trace = null;
    let drawn = "";

    const picker = el("select", null);
    const groups = { di: "Digital inputs", dq: "Digital outputs", ai: "Analog inputs", aq: "Analog outputs" };
    for (const [kind, label] of [...Object.entries(groups), [null, "Other"]]) {
      const group = el("optgroup", { label });
      for (const id of allSignalIds()) {
        const s = signalInfo(id);
        if (kind ? s.kind === kind : !groups[s.kind]) group.append(el("option", { value: id }, s.label));
      }
      picker.append(group);
    }
    const chips = el("div", { class: "chips" });
    const syncChips = keyed(chips);
    const info = el("span", { class: "tag", role: "status" }, "\u2014");
    const canvas = el("canvas", { class: "trace-canvas", role: "img" });
    const values = table("Trace values", ["Signal", "Last", "Minimum", "Maximum"]);
    const syncValues = keyed(values.body);

    function setSignals(list) {
      state.signals = list;
      store("plc_trace_signals", JSON.stringify(list));
      draw();
    }

    function draw() {
      if (!trace) return;
      const samples = trace.samples;
      if (!state.signals && samples.length) state.signals = defaultSignals(samples);
      const signals = (state.signals || []).map(signalInfo);

      syncChips(signals, (s) => s.id, (s) => ({
        node: el("button", { type: "button", "aria-label": "Remove " + s.label,
          onclick: () => {
            setSignals(state.signals.filter((id) => id !== s.id));
            picker.focus();
          } }, s.label + " \u00d7"),
      }), () => {});

      const trigger = trace.trigger_cycle;
      let text = trace.frozen ? "Frozen" : "Recording";
      if (trigger !== null && trigger !== undefined) {
        text += `, trigger at cycle ${trigger}`;
        if (cyclePosition(samples, trigger) === null) text += " (outside these samples)";
      }
      setText(info, text);
      setClass(info, "tag " + (trace.frozen ? "tag-warn" : "tag-ok"));

      syncValues(signals, (s) => s.id, (s) => {
        const cells = [el("td", { class: "mono" }), el("td", { class: "mono" }), el("td", { class: "mono" })];
        return { node: el("tr", null, el("td", { class: "mono" }, s.label), ...cells), cells };
      }, (row, s) => {
        const list = samples.map((sample) => signalValue(sample, s.id));
        const known = list.filter((v) => typeof v === "number");
        setText(row.cells[0], list.length ? list[list.length - 1] : "\u2014");
        setText(row.cells[1], known.length ? Math.min(...known) : "\u2014");
        setText(row.cells[2], known.length ? Math.max(...known) : "\u2014");
      });

      paint(signals, samples);
    }

    function paint(signals, samples) {
      const theme = document.documentElement.getAttribute("data-theme");
      const width = canvas.clientWidth;
      const last = samples.length ? samples[samples.length - 1].cycle : 0;
      const signature = [theme, width, last, samples.length, trace.frozen, trace.trigger_cycle,
        signals.map((s) => s.id).join()].join("|");
      if (signature === drawn || !width) return;
      drawn = signature;

      const lane = (s) => (s.digital ? 36 : 80);
      const left = 170;
      const top = 18;
      const height = top + signals.reduce((sum, s) => sum + lane(s), 0) + 20;
      const ratio = window.devicePixelRatio || 1;
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
      canvas.style.height = height + "px";
      const g = canvas.getContext("2d");
      g.setTransform(ratio, 0, 0, ratio, 0, 0);
      g.clearRect(0, 0, width, height);
      const css = getComputedStyle(document.documentElement);
      const colour = (name) => css.getPropertyValue(name).trim();
      g.font = "12px Segoe UI, sans-serif";
      g.textBaseline = "middle";
      setAttr(canvas, "aria-label",
        `Trace of ${signals.map((s) => s.label).join(", ") || "no signals"}, ${samples.length} samples. ` +
        "The table below lists the values.");

      if (!signals.length || !samples.length) {
        g.fillStyle = colour("--muted");
        g.fillText(signals.length ? "No samples yet." : "Add a signal to plot.", 10, top);
        return;
      }

      const plot = Math.max(10, width - left - 10);
      const x = (cycle) => left + plot * cyclePosition(samples, cycle);
      let y = top;
      for (const s of signals) {
        const h = lane(s);
        const list = samples.map((sample) => signalValue(sample, s.id));
        const [min, max] = laneRange(list, s.digital);
        const at = (v) => y + h - 7 - ((v - min) / (max - min)) * (h - 14);
        g.strokeStyle = colour("--border");
        g.lineWidth = 1;
        g.beginPath();
        g.moveTo(0, y + h);
        g.lineTo(width, y + h);
        g.stroke();
        g.fillStyle = colour("--text");
        g.textAlign = "left";
        g.fillText(s.label, 8, y + h / 2);
        g.fillStyle = colour("--muted");
        g.textAlign = "right";
        g.fillText(String(max), left - 6, at(max));
        g.fillText(String(min), left - 6, at(min));
        g.strokeStyle = colour("--accent");
        g.lineWidth = 1.5;
        g.beginPath();
        let pen = false;
        list.forEach((v, i) => {
          if (typeof v !== "number") {
            pen = false;
            return;
          }
          const px = x(samples[i].cycle);
          if (!pen) g.moveTo(px, at(v));
          else {
            if (s.digital) g.lineTo(px, at(list[i - 1]));
            g.lineTo(px, at(v));
          }
          pen = true;
        });
        g.stroke();
        y += h;
      }
      g.fillStyle = colour("--muted");
      g.textAlign = "left";
      g.fillText("Cycle " + samples[0].cycle, left, y + 10);
      g.textAlign = "right";
      g.fillText("Cycle " + last, width - 10, y + 10);

      const position = cyclePosition(samples, trace.trigger_cycle);
      if (position !== null) {
        const px = left + plot * position;
        g.strokeStyle = colour("--err");
        g.lineWidth = 2;
        g.setLineDash([5, 3]);
        g.beginPath();
        g.moveTo(px, top - 4);
        g.lineTo(px, y);
        g.stroke();
        g.setLineDash([]);
        g.fillStyle = colour("--err");
        g.textAlign = position > 0.8 ? "right" : "left";
        g.fillText("Trigger", px + (position > 0.8 ? -5 : 5), 9);
      }
    }

    const add = el("button", { type: "button", onclick: () => {
      const list = state.signals || [];
      if (!list.includes(picker.value)) setSignals(list.concat(picker.value));
    } }, "Add");

    root.append(
      el("div", { class: "toolbar" },
        el("label", null, "Signal", picker), add,
        el("button", { type: "button", onclick: () => send("POST", "/api/trace/rearm") }, "Rearm trigger"),
        el("a", { href: "/api/trace.csv", download: "trace.csv" }, "Download CSV"),
        info),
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

  // ---------- navigation and start

  function open(focus) {
    const id = location.hash.slice(1);
    if (id === "content") return; // the skip link
    const page = Object.prototype.hasOwnProperty.call(pages, id) ? id : "overview";
    if (page === state.page) return;
    state.page = page;
    state.revision++;
    for (const link of document.querySelectorAll(".tree a")) {
      if (link.dataset.page === page) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    setText($("pageTitle"), pages[page].title);
    showPollError("");
    const root = $("page");
    root.replaceChildren();
    root.scrollTop = 0;
    state.view = pages[page].build(root);
    if (focus) $("content").focus({ preventScroll: true });
    poll();
  }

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
      if ($(id).getAttribute("aria-disabled") !== "true") send("POST", "/api/command", { command });
    });
  }
  // Both buttons disappear with their banner, so the focus moves to the page.
  $("forceClear").addEventListener("click", () => {
    $("content").focus();
    send("DELETE", "/api/forces");
  });
  $("errorClose").addEventListener("click", () => {
    showError("");
    $("content").focus();
  });
  $("skipLink").addEventListener("click", (e) => {
    e.preventDefault();
    $("content").focus();
  });
  window.addEventListener("hashchange", () => open(false));
  window.addEventListener("resize", () => state.view.redraw && state.view.redraw());
  document.addEventListener("visibilitychange", () => (document.hidden ? schedule() : poll()));

  setTheme(stored("plc_theme"));
  open(false);
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = {
    THEMES, SEVERITIES, KINDS, themeName, formatValue, parseValue, formatDuration, formatCrc,
    commandsFor, matchesFilter, normAddress, pointAddress, bitOf, ioValue, eventRank,
    filterEvents, signalInfo, allSignalIds, signalValue, defaultSignals, laneRange, cyclePosition,
  };
}
if (typeof document !== "undefined") main();
