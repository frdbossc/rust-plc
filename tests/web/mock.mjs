// Mock PLC for the web page: serves the three real workbench files and the HTTP
// API of docs/design/phase-1.md with a small changing state. No dependencies.
//
//   node tests/web/mock.mjs [--port 8080] [--hostile] [--fieldbus ethercat]
//
// Mock only, not part of the API: POST /mock/fault puts the PLC in FAULT.

import http from "node:http";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const PAGE = new URL("../../crates/plc-runtime/src/workbench/", import.meta.url);
const FILES = {
  "/": ["index.html", "text/html; charset=utf-8"],
  "/workbench.css": ["workbench.css", "text/css; charset=utf-8"],
  "/workbench.js": ["workbench.js", "text/javascript; charset=utf-8"],
};
export const HOSTILE = '<img src=x onerror="window.__pwned=1">';
const BODY_LIMIT = 1024 * 1024;
const PERIOD_US = 1000;
const SAMPLES = 256;

class ApiError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

/** "IX0.1", "IW64", "QW66", or "ID80" (with or without "%") -> { area, index, bit } or null. */
export function parseAddress(text) {
  const a = String(text).replace(/^%/, "").toUpperCase();
  let m = /^([IQ])X([0-7])\.([0-7])$/.exec(a);
  if (m) return { area: m[1] === "I" ? "di" : "dq", index: Number(m[2]), bit: Number(m[3]), name: a };
  m = /^([IQ])W(\d+)$/.exec(a);
  if (m) {
    const byte = Number(m[2]);
    if (byte >= 64 && byte <= 78 && byte % 2 === 0) {
      return { area: m[1] === "I" ? "ai" : "aq", index: (byte - 64) / 2, name: a };
    }
    return null;
  }
  m = /^ID(\d+)$/.exec(a);
  if (m) {
    const byte = Number(m[1]);
    if (byte >= 80 && byte <= 92 && byte % 4 === 0) {
      return { area: "encoders", index: (byte - 80) / 4, name: a };
    }
  }
  return null;
}

export function createPlc({ hostile = false, fieldbus = "sim", start = "RUN" } = {}) {
  const variables = [
    { name: "Main.Running", type: "BOOL", value: false, retain: false },
    { name: "Main.SortedParts", type: "UDINT", value: 0, retain: true },
    { name: "Main.Level", type: "REAL", value: 0, retain: false },
    { name: "Main.Setpoint", type: "REAL", value: 62.5, retain: true },
    { name: "Main.Enable", type: "BOOL", value: true, retain: false },
    { name: "Main.BatchSize", type: "INT", value: 12, retain: true },
    { name: "Main.PushTime", type: "TIME", value: "T#150ms", retain: false },
    { name: "Main.Mode", type: "MachineMode", value: "Auto", retain: false },
    { name: "Main.TotalTicks", type: "ULINT", value: "9007199254740993", retain: false },
  ];
  const tags = [
    { name: "Safety.EStopHealthy", address: "%IX0.0", type: "BOOL", safety: true, comment: "Contact of the safety relay" },
    { name: "Operator.Start", address: "%IX0.1", type: "BOOL", safety: false, comment: "Start button" },
    { name: "Lamp.Run", address: "%QX0.0", type: "BOOL", safety: false, comment: "Green lamp" },
    { name: "Tank.LevelRaw", address: "%IW64", type: "INT", safety: false, comment: "Level sensor" },
    { name: "Valve.Command", address: "%QW64", type: "INT", safety: false, comment: "0..10 V valve" },
    { name: "Drive.Position", address: "%ID80", type: "DINT", safety: false, comment: "" },
    { name: "Main.Setpoint", address: "", type: "REAL", safety: false, comment: "Not on the process image" },
  ];
  const hardware = [
    { slot: 0, module: "IPC-CPU", part_number: "Linux-RT-x64", role: "CPU", address_range: "", description: "Scan engine" },
    { slot: 1, module: "EK1100", part_number: "Coupler", role: "Bus coupler", address_range: "", description: "EtherCAT coupler" },
    { slot: 2, module: "EL1008", part_number: "8x DI 24VDC", role: "Digital input", address_range: "%IX0.0 .. %IX0.7", description: "Switches" },
    { slot: 3, module: "EL2008", part_number: "8x DO 24VDC", role: "Digital output", address_range: "%QX0.0 .. %QX0.7", description: "Lamps" },
  ];
  let name = "Demo_Cell_1";
  let crc = 0x9a3f1c07; // of the program that runs
  if (hostile) {
    name = `${HOSTILE} Plant_with_a_very_long_project_name_that_has_no_place_to_break_${"x".repeat(80)}`;
    variables.push({ name: HOSTILE, type: "INT", value: 1, retain: false });
    variables.push({ name: "Long_" + "abcdefghij".repeat(20), type: "REAL", value: 1.5, retain: false });
    tags.push({ name: HOSTILE, address: "%IX1.0", type: "BOOL", safety: false, comment: HOSTILE + "y".repeat(200) });
    hardware.push({ slot: 4, module: HOSTILE, part_number: "z".repeat(120), role: HOSTILE, address_range: "", description: HOSTILE });
  }

  const image = () => ({ di: Array(8).fill(0), dq: Array(8).fill(0), ai: Array(8).fill(0), aq: Array(8).fill(0), encoders: Array(4).fill(0) });
  const inputs = image(); // what the simulator drives, before forces
  inputs.di[0] = 1;
  const forces = new Map();
  const events = [];
  const alarmHistory = [];
  let alarmSeq = 0;
  const alarms = [
    {
      name: "Main.HighLevel",
      active: true,
      waiting: true,
      class: "Alarm",
      text: "Tank level above high threshold",
      came_ms: Date.now() - 5000,
      came_cycle: 100,
      gone_ms: null,
    },
    {
      name: "Main.LowFlow",
      active: false,
      waiting: false,
      class: "Warning",
      text: "Supply flow below nominal",
      came_ms: null,
      came_cycle: null,
      gone_ms: null,
    },
  ];
  alarmHistory.push({
    seq: ++alarmSeq,
    name: "Main.HighLevel",
    change: "came",
    class: "Alarm",
    text: "Tank level above high threshold",
    cycle: 100,
    unix_ms: Date.now() - 5000,
  });
  let samples = [];
  let plcState = start;
  let fault = null;
  let recovery = null;
  let lostFrames = 0;
  let cycle = 0;
  let overruns = 0;
  let trigger = null;
  let frozen = false;
  let seq = 0;
  let actual = image();
  const started = Date.now();

  function log(severity, source, message) {
    events.push({ seq: ++seq, unix_ms: Date.now(), cycle, severity, source, message });
    if (events.length > 120) events.shift();
  }

  function applyForces(io, areas) {
    for (const [address, value] of forces) {
      const a = parseAddress(address);
      if (!areas.includes(a.area)) continue;
      if (a.bit === undefined) io[a.area][a.index] = value;
      else io[a.area][a.index] = value ? io[a.area][a.index] | (1 << a.bit) : io[a.area][a.index] & ~(1 << a.bit);
    }
  }

  /** The process image as the program leaves it: forces on inputs before, on outputs after. */
  function scan() {
    const io = image();
    for (const key of ["di", "ai", "encoders"]) io[key] = inputs[key].slice();
    applyForces(io, ["di", "ai", "encoders"]);
    if (plcState === "RUN") {
      const healthy = io.di[0] & 1;
      io.dq[0] = (healthy ? 1 : 0) | (variables[0].value ? 2 : 0) | ((cycle >> 9) & 1 ? 4 : 0);
      io.aq[0] = Math.round(variables[3].value * 100);
      applyForces(io, ["dq", "aq"]);
    }
    actual = io;
  }

  /** Moves time on by `ms` milliseconds. */
  function tick(ms = 100) {
    cycle += Math.round((ms * 1000) / PERIOD_US);
    inputs.ai[0] = 8000 + Math.round(3000 * Math.sin(cycle / 900));
    inputs.encoders[0] += 25;
    inputs.di[0] = (inputs.di[0] & ~0b100) | ((cycle >> 10) & 1 ? 0b100 : 0);
    if (plcState === "RUN") {
      variables[0].value = variables[4].value && Boolean(inputs.di[0] & 1);
      if ((cycle >> 10) % 2 === 0) variables[1].value += 1;
      variables[2].value = Math.round((inputs.ai[0] / 27648) * 100000) / 1000;
    }
    scan();
    if (!frozen) {
      samples.push({
        cycle,
        di: actual.di.slice(),
        dq: actual.dq.slice(),
        ai: actual.ai.slice(),
        aq: actual.aq.slice(),
        fault_code: fault ? fault.code : 0,
        wakeup_jitter_us: 4 + (cycle % 13),
        exec_us: 18 + (cycle % 7),
      });
      if (samples.length > SAMPLES) samples.shift();
    }
  }

  function trip(message = "Step budget exceeded at instruction 42") {
    if (plcState === "FAULT") return;
    plcState = "FAULT";
    fault = { code: 3, message };
    trigger = cycle;
    tick(100);
    frozen = true;
    log("FAULT", "CPU", message);
  }

  log("INFO", "CPU", "Runtime started");
  for (let i = 0; i < 80; i++) tick(100);
  log("WARN", "Scan", "Wakeup jitter above 50 us");
  if (hostile) log("INFO", HOSTILE, HOSTILE);

  function typed(type, value) {
    if (type === "BOOL") return typeof value === "boolean";
    if (type === "INT") return Number.isInteger(value) && value >= -32768 && value <= 32767;
    if (type === "DINT") return Number.isInteger(value) && value >= -2147483648 && value <= 2147483647;
    if (type === "UDINT") return Number.isInteger(value) && value >= 0 && value <= 4294967295;
    if (type === "LINT" || type === "ULINT" || type === "LWORD" || type === "TIME" || type.startsWith("STRING")) {
      return typeof value === "string";
    }
    if (type === "REAL" || type === "LREAL") return typeof value === "number" && Number.isFinite(value);
    return typeof value === "string" && value.length > 0;
  }

  function point(text) {
    const a = parseAddress(text);
    if (!a) throw new ApiError(404, `"${text}" is not an address.`);
    return a;
  }

  function pointValue(a, value) {
    const type = a.bit === undefined ? (a.area === "encoders" ? "DINT" : "INT") : "BOOL";
    if (!typed(type, value)) throw new ApiError(400, `%${a.name} takes a ${type} value.`);
    return value;
  }

  const api = {
    status: () => ({
      name,
      state: plcState,
      fault,
      outputs_off: [...actual.dq, ...actual.aq].every((value) => value === 0),
      recovery,
      cycle,
      period_us: PERIOD_US,
      fieldbus,
      lost_frames: lostFrames,
      active_forces: forces.size,
      program: { crc, ops: 214, layout_symbols: variables.length },
      alarms: {
        active: alarms.filter((a) => a.active).length,
        waiting: alarms.filter((a) => a.waiting).length,
      },
      timing: { avg_exec_us: 19.6, max_exec_us: 41, p99_jitter_us: 22, max_jitter_us: 63, overruns },
      uptime_s: Math.floor((Date.now() - started) / 1000) + 93784,
    }),
    variables(params) {
      const prefix = (params && params.get("prefix")) || "";
      const offset = Math.max(0, Number((params && params.get("offset")) || 0) || 0);
      const limit = Math.min(10000, Math.max(1, Number((params && params.get("limit")) || 1000) || 1000));
      const matched = prefix
        ? variables.filter((v) => v.name.toLowerCase() === prefix.toLowerCase() || v.name.toLowerCase().startsWith(prefix.toLowerCase() + "."))
        : variables;
      if (prefix && !matched.length) throw new ApiError(404, `No variables under "${prefix}".`);
      return { total: matched.length, variables: matched.slice(offset, offset + limit) };
    },
    variable(variableName) {
      const variable = variables.find((v) => v.name.toLowerCase() === variableName.toLowerCase());
      if (!variable) throw new ApiError(404, `No variable named "${variableName}".`);
      return variable;
    },
    planProgram(body) {
      if (body.length < 8 || body.subarray(0, 4).toString() !== "PLCB") throw new ApiError(422, "Not a program file.");
      const nextCrc = body.readUInt32LE(body.length - 4);
      return { crc: nextCrc, kept: variables.length, new: [], lost: [], retyped: [], left_out: 0 };
    },
    setProgram(body) {
      const report = api.planProgram(body);
      crc = report.crc;
      return report;
    },
    setVariable(variableName, body) {
      const variable = variables.find((v) => v.name.toLowerCase() === variableName.toLowerCase());
      if (!variable) throw new ApiError(404, `No variable named "${variableName}".`);
      if (!typed(variable.type, body.value)) throw new ApiError(400, `${variable.name} is ${variable.type}.`);
      variable.value = body.value;
    },
    io: () => actual,
    setInputs(body) {
      if (fieldbus !== "sim") throw new ApiError(409, "Inputs can only be set with the simulator.");
      const changes = Object.entries(body).map(([key, value]) => {
        const a = point(key);
        if (a.area === "dq" || a.area === "aq") throw new ApiError(400, `%${a.name} is not an input.`);
        return [a, pointValue(a, value)];
      });
      for (const [a, value] of changes) {
        if (a.bit === undefined) inputs[a.area][a.index] = value;
        else inputs.di[a.index] = value ? inputs.di[a.index] | (1 << a.bit) : inputs.di[a.index] & ~(1 << a.bit);
      }
      scan();
    },
    tags: () =>
      tags.map((tag) => {
        let value = null;
        const a = tag.address && parseAddress(tag.address);
        if (a) value = a.bit === undefined ? actual[a.area][a.index] : Boolean((actual[a.area][a.index] >> a.bit) & 1);
        else value = variables.find((v) => v.name === tag.name)?.value ?? null;
        return { ...tag, value };
      }),
    hardware: () => hardware,
    forces: () => [...forces].map(([address, value]) => ({ address, value })),
    force(address, body) {
      const a = point(address);
      forces.set(a.name, pointValue(a, body.value));
      log("WARN", "Force", `%${a.name} forced to ${body.value}`);
      scan();
    },
    unforce(address) {
      if (address === undefined) forces.clear();
      else forces.delete(point(address).name);
      log("INFO", "Force", address === undefined ? "All forces removed" : `Force on %${point(address).name} removed`);
      scan();
    },
    command(body) {
      if (!["start", "stop", "reset"].includes(body.command)) throw new ApiError(400, "Unknown command.");
      const ok =
        (body.command === "start" && plcState === "STOP") ||
        (body.command === "stop" && (plcState === "RUN" || plcState === "STARTING" || (plcState === "FAULT" && recovery !== null))) ||
        (body.command === "reset" && plcState === "FAULT");
      if (!ok) {
        throw new ApiError(409, `Cannot ${body.command} while the PLC is in ${plcState}.`);
      }
      plcState = body.command === "start" ? "RUN" : "STOP";
      if (body.command === "reset") { fault = null; recovery = null; }
      if (body.command === "stop") recovery = null;
      log("INFO", "CPU", `${body.command}: now ${plcState}`);
      scan();
    },
    trace: () => ({ frozen, trigger_cycle: trigger, samples }),
    traceCsv() {
      const areas = ["di", "dq", "ai", "aq"];
      const columns = areas.flatMap((area) => samples[0][area].map((_, i) => area + i));
      return [["cycle", ...columns, "fault_code", "wakeup_jitter_us", "exec_us"]]
        .concat(samples.map((s) => [s.cycle, ...areas.flatMap((area) => s[area]), s.fault_code, s.wakeup_jitter_us, s.exec_us]))
        .map((row) => row.join() + "\n")
        .join("");
    },
    rearm() {
      frozen = false;
      trigger = null;
      samples = [];
      tick(100);
    },
    events: () => events,
    alarms(params) {
      const all = params && params.get("all") === "true";
      const offset = Math.max(0, Number((params && params.get("offset")) || 0) || 0);
      const limit = Math.min(10000, Math.max(1, Number((params && params.get("limit")) || 1000) || 1000));
      const matched = all ? alarms : alarms.filter((a) => a.active || a.waiting);
      return { total: matched.length, alarms: matched.slice(offset, offset + limit) };
    },
    alarmHistory(params) {
      const limit = Math.min(1000, Math.max(1, Number((params && params.get("limit")) || 100) || 100));
      return alarmHistory.slice(-limit);
    },
    ackAlarm(alarmPath) {
      const found = alarms.find((a) => a.name.toLowerCase() === alarmPath.toLowerCase());
      if (!found) throw new ApiError(404, `No alarm named "${alarmPath}".`);
      if (found.waiting) {
        found.waiting = false;
        alarmHistory.push({
          seq: ++alarmSeq,
          name: found.name,
          change: "ack",
          class: found.class,
          text: found.text,
          cycle,
          unix_ms: Date.now(),
        });
      }
      return { acked: found.name };
    },
    ackAllAlarms() {
      let count = 0;
      for (const a of alarms) {
        if (a.waiting) {
          a.waiting = false;
          count++;
          alarmHistory.push({
            seq: ++alarmSeq,
            name: a.name,
            change: "ack",
            class: a.class,
            text: a.text,
            cycle,
            unix_ms: Date.now(),
          });
        }
      }
      return { acked: count };
    },
  };
  return { api, tick, trip };
}

function send(response, status, body, type = "application/json") {
  const text = typeof body === "string" ? body : JSON.stringify(body);
  response.writeHead(status, { "Content-Type": type, "Cache-Control": "no-store" });
  response.end(text);
}

function readBody(request) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    request.on("data", (chunk) => {
      size += chunk.length;
      if (size <= BODY_LIMIT) chunks.push(chunk);
    });
    request.on("end", () =>
      size > BODY_LIMIT ? reject(new ApiError(413, "Body is larger than 1 MiB.")) : resolve(Buffer.concat(chunks)));
    request.on("error", reject);
  });
}

function json(buffer) {
  try {
    const value = JSON.parse(buffer.toString("utf8"));
    if (value && typeof value === "object" && !Array.isArray(value)) return value;
  } catch { /* reported below */ }
  throw new ApiError(400, "The body is not a JSON object.");
}

/** The Host and Origin rules of the contract. */
function checkSender(request) {
  const host = request.headers.host || "";
  const hostname = host.startsWith("[") ? host.slice(1, host.indexOf("]")) : host.split(":")[0];
  if (!(hostname === "localhost" || /^\d+\.\d+\.\d+\.\d+$/.test(hostname) || hostname.includes(":"))) {
    throw new ApiError(403, "Host not allowed.");
  }
  const origin = request.headers.origin;
  if (origin !== undefined && origin !== `http://${host}`) throw new ApiError(403, "Origin not allowed.");
}

async function handle(plc, request, response) {
  checkSender(request);
  const url = new URL(request.url, "http://mock");
  const path = url.pathname;
  const method = request.method;
  const route = `${method} ${path}`;
  const { api } = plc;

  if (method === "GET" && Object.hasOwn(FILES, path)) {
    const [file, type] = FILES[path];
    return send(response, 200, readFileSync(new URL(file, PAGE), "utf8"), type);
  }
  const body = await readBody(request);
  const done = () => send(response, 200, {});
  if (route === "GET /api/variables") return send(response, 200, api.variables(url.searchParams));
  if (route === "GET /api/alarms") return send(response, 200, api.alarms(url.searchParams));
  if (route === "GET /api/alarms/history") return send(response, 200, api.alarmHistory(url.searchParams));
  if (route === "POST /api/alarms/ack") return send(response, 200, api.ackAllAlarms());
  const alarmAckMatch = /^\/api\/alarms\/(.+)\/ack$/.exec(path);
  if (alarmAckMatch && method === "POST") {
    return send(response, 200, api.ackAlarm(decodeURIComponent(alarmAckMatch[1])));
  }
  const get = {
    "/api/status": api.status,
    "/api/io": api.io,
    "/api/tags": api.tags,
    "/api/hardware": api.hardware,
    "/api/forces": api.forces,
    "/api/trace": api.trace,
    "/api/events": api.events,
  };
  if (method === "GET" && Object.hasOwn(get, path)) return send(response, 200, get[path]());
  if (route === "GET /api/trace.csv") return send(response, 200, api.traceCsv(), "text/csv; charset=utf-8");
  if (route === "GET /metrics") {
    return send(response, 200, `plc_cycle_total ${api.status().cycle}\n`, "text/plain; version=0.0.4");
  }

  let match = /^\/api\/variables\/([^/]+)$/.exec(path);
  if (match && method === "GET") {
    return send(response, 200, api.variable(decodeURIComponent(match[1])));
  }
  if (match && method === "PUT") {
    api.setVariable(decodeURIComponent(match[1]), json(body));
    return done();
  }
  if (route === "PUT /api/sim/inputs") {
    api.setInputs(json(body));
    return done();
  }
  match = /^\/api\/forces\/([^/]+)$/.exec(path);
  if (match && method === "PUT") {
    api.force(decodeURIComponent(match[1]), json(body));
    return done();
  }
  if (match && method === "DELETE") {
    api.unforce(decodeURIComponent(match[1]));
    return done();
  }
  if (route === "DELETE /api/forces") {
    api.unforce();
    return done();
  }
  if (route === "POST /api/command") {
    api.command(json(body));
    return done();
  }
  if (route === "POST /api/program/plan") {
    return send(response, 200, api.planProgram(body));
  }
  if (route === "PUT /api/program") {
    return send(response, 200, api.setProgram(body));
  }
  if (route === "POST /api/trace/rearm") {
    api.rearm();
    return done();
  }
  if (route === "POST /mcp") {
    return send(response, 200, { jsonrpc: "2.0", id: json(body).id ?? null, error: { code: -32601, message: "Not in the mock." } });
  }
  if (route === "POST /mock/fault") {
    plc.trip();
    return done();
  }
  throw new ApiError(404, "not found");
}

export function createMock(options) {
  const plc = createPlc(options);
  const server = http.createServer((request, response) => {
    handle(plc, request, response).catch((e) => {
      const status = e instanceof ApiError ? e.status : e instanceof URIError ? 400 : 500;
      send(response, status, { error: e.message });
    });
  });
  return { plc, server };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  const option = (name, fallback) => (args.includes(name) ? args[args.indexOf(name) + 1] : fallback);
  const { plc, server } = createMock({ hostile: args.includes("--hostile"), fieldbus: option("--fieldbus", "sim") });
  setInterval(() => plc.tick(100), 100);
  server.listen(Number(option("--port", 8080)), "127.0.0.1", () => {
    console.log(`Mock PLC on http://127.0.0.1:${server.address().port}/  (process ${process.pid})`);
  });
}
