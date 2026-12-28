// node --test tests/web/
import { after, before, describe, test } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { createMock, parseAddress } from "./mock.mjs";

const PAGE = new URL("../../crates/plc-runtime/src/workbench/", import.meta.url);
const read = (name) => readFileSync(new URL(name, PAGE), "utf8");
const page = createRequire(import.meta.url)("../../crates/plc-runtime/src/workbench/workbench.js");

describe("pure functions of workbench.js", () => {
  test("parseValue accepts each IEC type and refuses the rest", () => {
    assert.deepEqual(page.parseValue("BOOL", " TRUE "), { ok: true, value: true });
    assert.deepEqual(page.parseValue("BOOL", "0"), { ok: true, value: false });
    assert.equal(page.parseValue("BOOL", "yes").ok, false);
    assert.deepEqual(page.parseValue("INT", "-32768"), { ok: true, value: -32768 });
    assert.equal(page.parseValue("INT", "40000").ok, false);
    assert.deepEqual(page.parseValue("DINT", "-2147483648"), { ok: true, value: -2147483648 });
    for (const bad of ["", "1.5", "2147483648", "0x10", "1e3"]) assert.equal(page.parseValue("DINT", bad).ok, false, bad);
    assert.deepEqual(page.parseValue("ULINT", "9007199254740993"), { ok: true, value: "9007199254740993" });
    assert.deepEqual(page.parseValue("REAL", "-1.5e2"), { ok: true, value: -150 });
    for (const bad of ["", " ", "NaN", "Infinity", "1,5", "1e999"]) assert.equal(page.parseValue("REAL", bad).ok, false, bad);
    assert.deepEqual(page.parseValue("TIME", "T#150ms"), { ok: true, value: "T#150ms" });
    assert.equal(page.parseValue("TIME", "150ms").ok, false);
    assert.deepEqual(page.parseValue("STRING[80]", " hello "), { ok: true, value: " hello " });
    assert.deepEqual(page.parseValue("MachineMode", "Auto"), { ok: true, value: "Auto" });
  });

  test("values, times and checksums are formatted", () => {
    assert.equal(page.formatValue("BOOL", false), "FALSE");
    assert.equal(page.formatValue("REAL", 0.1 + 0.2), "0.3");
    assert.equal(page.formatValue("REAL", 1234567.89), "1234567.89");
    assert.equal(page.formatValue("INT", null), "\u2014");
    assert.equal(page.formatDuration(93784), "1 d 02:03:04");
    assert.equal(page.formatDuration(59), "00:00:59");
    assert.equal(page.formatCrc(255), "0x000000FF");
    assert.equal(page.formatCrc("abc"), "abc");
  });

  test("commands follow the state, recovery, and nothing works offline", () => {
    assert.deepEqual(page.commandsFor("STOP", true), { start: true, stop: false, reset: false });
    assert.deepEqual(page.commandsFor("RUN", true), { start: false, stop: true, reset: false });
    assert.deepEqual(page.commandsFor("STARTING", true), { start: false, stop: true, reset: false });
    assert.deepEqual(page.commandsFor("FAULT", true), { start: false, stop: false, reset: true });
    assert.deepEqual(page.commandsFor("FAULT", true, { then: "RUN", in_s: 3 }), { start: false, stop: true, reset: true });
    assert.deepEqual(page.commandsFor("RUN", false), { start: false, stop: false, reset: false });
  });

  test("addresses and bits", () => {
    assert.equal(page.pointAddress("di", 0), "IX0.0");
    assert.equal(page.pointAddress("dq", 63), "QX7.7");
    assert.equal(page.pointAddress("ai", 0), "IW64");
    assert.equal(page.pointAddress("aq", 1), "QW66");
    assert.equal(page.pointAddress("encoders", 3), "ID92");
    assert.equal(page.normAddress("%qx1.2"), "QX1.2");
    assert.equal(page.bitOf([0, 4], 10), 1);
    assert.equal(page.ioValue({ di: [2] }, "di", 1), 1);
    assert.equal(page.ioValue({ aq: [0, 7] }, "aq", 1), 7);
    assert.equal(page.ioValue(null, "aq", 1), null);
    // Every address the page builds is one the contract knows.
    for (const [kind, k] of Object.entries(page.KINDS)) {
      for (let i = 0; i < k.count; i++) assert.ok(parseAddress(page.pointAddress(kind, i)), `${kind} ${i}`);
    }
  });

  test("filters and event order", () => {
    assert.ok(page.matchesFilter("Tank.Level", " level "));
    assert.ok(!page.matchesFilter("Tank.Level", "valve"));
    const events = [{ seq: 1, severity: "INFO" }, { seq: 2, severity: "WARN" }, { seq: 3, severity: "fault" }];
    assert.deepEqual(page.filterEvents(events, 0).map((e) => e.seq), [3, 2, 1]);
    assert.deepEqual(page.filterEvents(events, 1).map((e) => e.seq), [3, 2]);
    assert.deepEqual(page.filterEvents(events, 2).map((e) => e.seq), [3]);
    assert.equal(events[0].seq, 1, "the input is not reordered");
  });

  test("trace signals, ranges and the trigger position", () => {
    const sample = (cycle, di0) => ({ cycle, di: [di0], dq: [0], ai: [5], aq: [6], fault_code: 0, wakeup_jitter_us: 3, exec_us: 9 });
    const samples = [sample(100, 0), sample(200, 2), sample(500, 0)];
    assert.equal(page.signalValue(samples[1], "di:1"), 1);
    assert.equal(page.signalValue(samples[1], "ai:0"), 5);
    assert.equal(page.signalValue(samples[1], "jitter"), 3);
    assert.equal(page.signalInfo("di:64"), null);
    assert.equal(page.signalInfo("toString"), null);
    assert.equal(page.allSignalIds().length, 64 + 64 + 8 + 8 + 3);
    assert.deepEqual(page.defaultSignals(samples), ["di:1"]);
    assert.deepEqual(page.defaultSignals([]), ["di:0", "dq:0", "exec"]);
    assert.deepEqual(page.laneRange([4, 4], false), [3, 5]);
    assert.deepEqual(page.laneRange([], false), [0, 1]);
    assert.deepEqual(page.laneRange([0, 0], true), [0, 1]);
    assert.equal(page.cyclePosition(samples, 200), 0.25);
    assert.equal(page.cyclePosition(samples, 99), null);
    assert.equal(page.cyclePosition(samples, null), null);
  });

  test("an unknown stored theme falls back to light", () => {
    assert.equal(page.themeName("slate-dark"), "slate-dark");
    assert.equal(page.themeName(null), "tia-light");
    assert.equal(page.themeName("x"), "tia-light");
  });

  test("rack validator mirrors runtime rules (safety terminals, unknown modules, capacity)", () => {
    const ok = page.validateHardwareRack({ fieldbus: "ethercat", interface: "enp2s0" }, [
      { slot: 0, module: "IPC-CPU" },
      { slot: 1, module: "EK1100" },
      { slot: 2, module: "EL1008" },
      { slot: 3, module: "EL2008" },
    ]);
    assert.equal(ok.ok, true);
    assert.equal(ok.used.di, 1);
    assert.equal(ok.used.dq, 1);

    const safeFail = page.validateHardwareRack({ fieldbus: "ethercat", interface: "enp2s0" }, [
      { slot: 0, module: "IPC-CPU" },
      { slot: 1, module: "EL1904" },
    ]);
    assert.equal(safeFail.ok, false);
    assert.match(safeFail.problems[0].message, /safety/i);

    const unkFail = page.validateHardwareRack({ fieldbus: "ethercat", interface: "enp2s0" }, [
      { slot: 0, module: "IPC-CPU" },
      { slot: 1, module: "UNKNOWN-99" },
    ]);
    assert.equal(unkFail.ok, false);
  });

  test("cross-reference finds reads, writes, alarms, and HMI bindings", () => {
    const refs = page.buildCrossReference("%IX0.0", {
      folders: [{ name: "01_Safety", blocks: [{ id: "b1", name: "FC1", code: "SafetyOk := %IX0.0;" }] }],
      tags: [{ name: "EStop", address: "%IX0.0", type: "BOOL", safety: true }],
      alarms: [{ id: 1001, trigger: "%IX0.0", area: "Safety", text: "Open" }],
      watchTables: [{ name: "WT1", items: [{ kind: "io", ref: "IX0.0" }] }],
      hmiScreens: [{ name: "Main", widgets: [{ id: "w1", type: "light", label: "OK", bind: "%IX0.0" }] }],
    });
    assert.equal(refs.length, 5);
  });
});

describe("the three files", () => {
  const sources = ["index.html", "workbench.css", "workbench.js"].map((f) => [f, read(f)]);

  test("never build HTML from text", () => {
    assert.doesNotMatch(read("workbench.js"), /innerHTML|outerHTML|insertAdjacentHTML|document\.write|\beval\(/);
  });

  test("load nothing from another origin and have no inline handlers or scripts", () => {
    for (const [file, text] of sources) assert.doesNotMatch(text, /https?:\/\/|@import|url\(/i, file);
    const html = read("index.html");
    assert.doesNotMatch(html, /\son[a-z]+=/i);
    assert.doesNotMatch(html, /<script(?![^>]*\ssrc=)/i);
  });

  test("do not name one machine", () => {
    const words = ["packag" + "ing", "convey" + "or", "heat" + "er", "seal" + "ing"];
    for (const [file, text] of sources) {
      for (const word of words) assert.ok(!text.toLowerCase().includes(word), `${file}: ${word}`);
    }
  });

  test("text has enough contrast in all three themes", () => {
    const css = read("workbench.css");
    const luminance = (hex) => {
      const [r, g, b] = [1, 3, 5].map((i) => {
        const c = parseInt(hex.slice(i, i + 2), 16) / 255;
        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const pairs = [
      ["text", "surface"], ["text", "chrome"], ["text", "tree"], ["text", "subtle"], ["text", "accent-soft"],
      ["muted", "surface"], ["muted", "tree"], ["muted", "subtle"], ["muted", "chrome"],
      ["accent", "surface"], ["accent", "subtle"], ["on-accent", "accent"], ["bar-text", "bar"],
      ["ok", "ok-bg"], ["warn", "warn-bg"], ["err", "err-bg"],
    ];
    for (const theme of page.THEMES) {
      const block = css.slice(css.indexOf(`[data-theme="${theme}"] {`)).split("}")[0];
      const colours = Object.fromEntries([...block.matchAll(/--([\w-]+):\s*(#[0-9a-f]{6})/gi)].map((m) => [m[1], m[2]]));
      for (const [front, back] of pairs) {
        const [a, b] = [luminance(colours[front]), luminance(colours[back])].sort((x, y) => y - x);
        const ratio = (a + 0.05) / (b + 0.05);
        assert.ok(ratio >= 4.5, `${theme}: ${front} on ${back} is ${ratio.toFixed(2)}`);
      }
    }
  });
});

/** Raw request: `fetch` cannot set Host. */
function call(port, method, path, { body, headers } = {}) {
  return new Promise((resolve, reject) => {
    const request = http.request({ host: "127.0.0.1", port, method, path, headers }, (response) => {
      const chunks = [];
      response.on("data", (c) => chunks.push(c));
      response.on("end", () => {
        const text = Buffer.concat(chunks).toString();
        const type = response.headers["content-type"] || "";
        resolve({
          status: response.statusCode,
          headers: response.headers,
          text,
          body: type.startsWith("application/json") ? JSON.parse(text) : null,
        });
      });
    });
    request.on("error", reject);
    request.end(body === undefined || typeof body === "string" || Buffer.isBuffer(body) ? body : JSON.stringify(body));
  });
}

async function serve(options) {
  const mock = createMock(options);
  await new Promise((done) => mock.server.listen(0, "127.0.0.1", done));
  const port = mock.server.address().port;
  return {
    ...mock,
    port,
    call: (method, path, extra) => call(port, method, path, extra),
    close: () => new Promise((done) => {
      mock.server.closeAllConnections();
      mock.server.close(done);
    }),
  };
}

const keys = (object) => Object.keys(object).sort();
const refused = (answer, status) => {
  assert.equal(answer.status, status, answer.text);
  assert.equal(typeof answer.body.error, "string");
};

describe("mock against the contract", () => {
  let mock;
  let get;
  before(async () => {
    mock = await serve();
    get = async (path) => (await mock.call("GET", path)).body;
  });
  after(() => mock.close());

  test("serves the three real files", async () => {
    for (const [path, file] of [["/", "index.html"], ["/workbench.css", "workbench.css"], ["/workbench.js", "workbench.js"]]) {
      const answer = await mock.call("GET", path);
      assert.equal(answer.status, 200);
      assert.equal(answer.text, read(file));
      assert.equal(answer.headers["access-control-allow-origin"], undefined);
    }
  });

  test("status, variables, io, tags, hardware, events and trace have the contract's fields", async () => {
    const status = await get("/api/status");
    assert.deepEqual(keys(status), ["active_forces", "alarms", "cycle", "fault", "fieldbus", "lost_frames", "name", "outputs_off", "period_us", "program", "recovery", "state", "timing", "uptime_s"]);
    assert.deepEqual(keys(status.alarms), ["active", "waiting"]);
    assert.deepEqual(keys(status.program), ["crc", "layout_symbols", "ops"]);
    assert.deepEqual(keys(status.timing), ["avg_exec_us", "max_exec_us", "max_jitter_us", "overruns", "p99_jitter_us"]);
    const varsPage = await get("/api/variables");
    assert.equal(typeof varsPage.total, "number");
    assert.ok(Array.isArray(varsPage.variables));
    for (const v of varsPage.variables) {
      assert.deepEqual(keys(v), ["name", "retain", "type", "value"]);
    }
    const io = await get("/api/io");
    assert.deepEqual(["di", "dq", "ai", "aq", "encoders"].map((k) => io[k].length), [8, 8, 8, 8, 4]);
    for (const tag of await get("/api/tags")) {
      assert.deepEqual(keys(tag), ["address", "comment", "name", "safety", "type", "value"]);
    }
    for (const slot of await get("/api/hardware")) {
      assert.deepEqual(keys(slot), ["address_range", "description", "module", "part_number", "role", "slot"]);
    }
    const events = await get("/api/events");
    assert.ok(events.length >= 2);
    assert.ok(events.every((e, i) => i === 0 || e.seq > events[i - 1].seq), "newest last");
    assert.deepEqual(keys(events[0]), ["cycle", "message", "seq", "severity", "source", "unix_ms"]);
    const trace = await get("/api/trace");
    assert.deepEqual(keys(trace), ["frozen", "samples", "trigger_cycle"]);
    assert.deepEqual(keys(trace.samples[0]), ["ai", "aq", "cycle", "di", "dq", "exec_us", "fault_code", "wakeup_jitter_us"]);
    const csv = await mock.call("GET", "/api/trace.csv");
    assert.match(csv.headers["content-type"], /^text\/csv/);
    const [columns, row] = csv.text.split("\n").map((line) => line.split(","));
    assert.deepEqual([columns.length, row.length], [36, 36]);
    assert.equal((await mock.call("GET", "/metrics")).status, 200);
  });

  test("writes a variable of the right type only", async () => {
    assert.equal((await mock.call("PUT", "/api/variables/Main.Setpoint", { body: { value: 70 } })).status, 200);
    assert.equal((await get("/api/variables/Main.Setpoint")).value, 70);
    refused(await mock.call("PUT", "/api/variables/Main.SortedParts", { body: { value: 1.5 } }), 400);
    refused(await mock.call("PUT", "/api/variables/Main.Running", { body: { value: 1 } }), 400);
    refused(await mock.call("PUT", "/api/variables/Nothing", { body: { value: 1 } }), 404);
    refused(await mock.call("PUT", "/api/variables/Main.Running", { body: "{" }), 400);
  });

  test("commands follow STOP, RUN and FAULT", async () => {
    const command = (name) => mock.call("POST", "/api/command", { body: { command: name } });
    const state = async () => (await get("/api/status")).state;
    assert.equal(await state(), "RUN");
    refused(await command("start"), 409);
    refused(await command("reset"), 409);
    assert.equal((await command("stop")).status, 200);
    assert.equal(await state(), "STOP");
    refused(await command("stop"), 409);
    assert.equal((await command("start")).status, 200);
    await mock.call("POST", "/mock/fault");
    const status = await get("/api/status");
    assert.equal(status.state, "FAULT");
    assert.deepEqual(keys(status.fault), ["code", "message"]);
    const trace = await get("/api/trace");
    assert.equal(trace.frozen, true);
    assert.equal(typeof trace.trigger_cycle, "number");
    refused(await command("start"), 409);
    assert.equal((await command("reset")).status, 200);
    assert.equal(await state(), "STOP");
    assert.equal((await get("/api/status")).fault, null);
    assert.equal((await mock.call("POST", "/api/trace/rearm")).status, 200);
    assert.equal((await get("/api/trace")).frozen, false);
    await command("start");
    refused(await command("jump"), 400);
  });

  test("forces apply to inputs and outputs, but outputs stay off in STOP", async () => {
    const force = (address, value) => mock.call("PUT", "/api/forces/" + address, { body: { value } });
    assert.equal((await force("QX1.3", true)).status, 200);
    assert.equal((await force("IW68", 123)).status, 200);
    let io = await get("/api/io");
    assert.equal(io.dq[1], 8);
    assert.equal(io.ai[2], 123);
    assert.equal((await get("/api/status")).active_forces, 2);
    assert.deepEqual(await get("/api/forces"), [{ address: "QX1.3", value: true }, { address: "IW68", value: 123 }]);
    await mock.call("POST", "/api/command", { body: { command: "stop" } });
    io = await get("/api/io");
    assert.ok(io.dq.every((b) => b === 0) && io.aq.every((v) => v === 0));
    await mock.call("POST", "/api/command", { body: { command: "start" } });
    assert.equal((await mock.call("DELETE", "/api/forces/IW68")).status, 200);
    assert.equal((await get("/api/forces")).length, 1);
    assert.equal((await mock.call("DELETE", "/api/forces")).status, 200);
    assert.equal((await get("/api/status")).active_forces, 0);
    refused(await force("IW0", 1), 404);
    refused(await force("IX0.0", 1), 400);
  });

  test("sets simulator inputs, all or nothing", async () => {
    const set = (body) => mock.call("PUT", "/api/sim/inputs", { body });
    assert.equal((await set({ "%IX1.1": true, "%IW66": 5, "%ID84": 100 })).status, 200);
    const io = await get("/api/io");
    assert.deepEqual([io.di[1], io.ai[1], io.encoders[1]], [2, 5, 100]);
    refused(await set({ "%IW66": 9, "%QX0.0": true }), 400);
    assert.equal((await get("/api/io")).ai[1], 5);
  });

  test("refuses foreign hosts and origins, large bodies and bad programs", async () => {
    refused(await mock.call("GET", "/api/status", { headers: { Host: "evil.example" } }), 403);
    refused(await mock.call("POST", "/api/trace/rearm", { headers: { Origin: "http://evil.example" } }), 403);
    const own = { Origin: `http://127.0.0.1:${mock.port}` };
    assert.equal((await mock.call("POST", "/api/trace/rearm", { headers: own })).status, 200);
    refused(await mock.call("PUT", "/api/program", { body: Buffer.alloc(1024 * 1024 + 1) }), 413);
    refused(await mock.call("PUT", "/api/program", { body: "nonsense" }), 422);
    // POST /api/program/plan returns change report without mutating CRC
    const file = Buffer.from("PLCB....\x01\x02\x03\x04", "latin1");
    const plan = await mock.call("POST", "/api/program/plan", { body: file });
    assert.equal(plan.status, 200);
    assert.equal(plan.body.crc, 0x04030201);
    assert.notEqual((await mock.call("GET", "/api/status")).body.program.crc, 0x04030201);
    // PUT /api/program applies the change and returns the report
    const applied = await mock.call("PUT", "/api/program", { body: file });
    assert.equal(applied.status, 200);
    assert.equal((await mock.call("GET", "/api/status")).body.program.crc, 0x04030201);
    refused(await mock.call("GET", "/api/nothing"), 404);
  });

  test("alarms list, history, and acknowledgement follow the contract", async () => {
    const active = await get("/api/alarms");
    assert.equal(active.total, 1);
    assert.equal(active.alarms[0].name, "Main.HighLevel");
    assert.equal(active.alarms[0].waiting, true);
    const all = await get("/api/alarms?all=true");
    assert.equal(all.total, 2);
    const ack = await mock.call("POST", "/api/alarms/Main.HighLevel/ack");
    assert.equal(ack.status, 200);
    const status = await get("/api/status");
    assert.equal(status.alarms.waiting, 0);
    const hist = await get("/api/alarms/history?limit=10");
    assert.ok(hist.some((h) => h.change === "ack" && h.name === "Main.HighLevel"));
    refused(await mock.call("POST", "/api/alarms/Nothing/ack"), 404);
    assert.equal((await mock.call("POST", "/api/alarms/ack")).status, 200);
  });

  test("answers 409 for inputs without the simulator, and keeps hostile names as data", async () => {
    const other = await serve({ fieldbus: "ethercat", hostile: true });
    try {
      refused(await other.call("PUT", "/api/sim/inputs", { body: { "%IX0.0": true } }), 409);
      const status = (await other.call("GET", "/api/status")).body;
      assert.match(status.name, /<img src=x onerror=/);
      const name = (await other.call("GET", "/api/variables")).body.variables.find((v) => v.name.startsWith("<img")).name;
      const put = await other.call("PUT", "/api/variables/" + encodeURIComponent(name), { body: { value: 7 } });
      assert.equal(put.status, 200, put.text);
    } finally {
      await other.close();
    }
  });
});
