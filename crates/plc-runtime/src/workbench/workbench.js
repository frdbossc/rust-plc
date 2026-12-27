/* OpenPLC Workbench Client Controller (Zero Dependencies) */

const TAB_META = {
  "device-config": { title: "Device Configuration", icon: "&#9635;" },
  "online-diag": { title: "Online & Diagnostics", icon: "&#9888;" },
  "ob1": { title: "OB1 [Main_Cyclic]", icon: "OB1" },
  "fb1": { title: "FB1 [Packaging_Sequence]", icon: "FB1" },
  "fb2": { title: "FB2 [Heater_PID]", icon: "FB2" },
  "db1": { title: "DB1 [Retain_Counters]", icon: "DB1" },
  "plc-tags": { title: "PLC Tags", icon: "&#9776;" },
  "watch-table": { title: "Watch & Force Table 1", icon: "&#128083;" },
  "axis0": { title: "Axis0_Conveyor", icon: "TO" },
  "axis1": { title: "Axis1_SealingPress", icon: "TO" },
  "trace-1khz": { title: "Trace_1kHz", icon: "&#8767;" },
};

const state = {
  online: true,
  monitor: true,
  openTabs: ["device-config", "fb1", "watch-table", "trace-1khz"],
  activeTab: "fb1",
  bottomTab: "events",
  selectedSlot: 0,
  tagFilter: "",
  consoleLog: ["[INFO] OpenPLC Workbench ready. Connected to Packaging_Cell_1."],
  project: null,
  tags: [],
  telemetry: null,
  logic: null,
  diagnostics: null,
  forces: null,
  trace: null,
  events: [],
  tempHistory: [],
};

/* ---------------- PREFERENCES & LAYOUT ---------------- */

function initPreferences() {
  const savedTheme = localStorage.getItem("plc_theme") || "tia-light";
  document.documentElement.setAttribute("data-theme", savedTheme);
  const sel = document.getElementById("themeSelect");
  if (sel) sel.value = savedTheme;
}

function setTheme(theme) {
  document.documentElement.setAttribute("data-theme", theme);
  localStorage.setItem("plc_theme", theme);
  logConsole(`[UI] Switched theme to '${theme}'`);
}

function togglePane(which) {
  const shell = document.getElementById("workbenchShell");
  if (which === "inspector") shell.classList.toggle("hide-inspector");
  if (which === "bottom") shell.classList.toggle("hide-bottom");
}

function toggleOnline() {
  state.online = !state.online;
  const btn = document.getElementById("btnOnline");
  const stripe = document.getElementById("onlineStripe");
  if (state.online) {
    btn.classList.add("active-online");
    btn.innerHTML = "&#9679; Online";
    stripe.classList.remove("offline");
    logConsole("[ONLINE] Connected to PLC runtime.");
    pollAll();
  } else {
    btn.classList.remove("active-online");
    btn.innerHTML = "&#9675; Offline";
    stripe.classList.add("offline");
    document.getElementById("onlineStripText").textContent = "OFFLINE — Viewing local project configuration";
    logConsole("[OFFLINE] Disconnected from live polling.");
  }
}

function toggleMonitor() {
  state.monitor = !state.monitor;
  const btn = document.getElementById("btnMonitor");
  if (state.monitor) {
    btn.classList.add("active-monitor");
    btn.innerHTML = "&#128083; Monitor ON";
  } else {
    btn.classList.remove("active-monitor");
    btn.innerHTML = "&#128083; Monitor OFF";
  }
  renderActiveTab();
}

/* ---------------- TABS & NAVIGATION ---------------- */

function openTab(id) {
  if (!state.openTabs.includes(id)) state.openTabs.push(id);
  state.activeTab = id;
  renderTabs();
  highlightTree();
  renderActiveTab();
  updateInspectorForTab(id);
}

function closeTab(id, evt) {
  if (evt) evt.stopPropagation();
  if (state.openTabs.length <= 1) return;
  state.openTabs = state.openTabs.filter((t) => t !== id);
  if (state.activeTab === id) {
    state.activeTab = state.openTabs[state.openTabs.length - 1];
  }
  renderTabs();
  highlightTree();
  renderActiveTab();
}

function renderTabs() {
  const bar = document.getElementById("tabBar");
  bar.innerHTML = state.openTabs
    .map((id) => {
      const m = TAB_META[id] || { title: id };
      const cls = id === state.activeTab ? "tab active" : "tab";
      return `<div class="${cls}" onclick="openTab('${id}')">
        <span>${m.title}</span>
        <span class="tab-close" onclick="closeTab('${id}', event)">&times;</span>
      </div>`;
    })
    .join("");
}

function highlightTree() {
  document.querySelectorAll(".tree-item").forEach((el) => {
    el.classList.toggle("active", el.getAttribute("data-tab") === state.activeTab);
  });
}

function setBottomTab(id) {
  state.bottomTab = id;
  document.querySelectorAll(".btab").forEach((b) => {
    b.classList.toggle("active", b.getAttribute("data-btab") === id);
  });
  renderBottom();
}

function logConsole(msg) {
  const ts = new Date().toTimeString().slice(0, 8);
  state.consoleLog.unshift(`[${ts}] ${msg}`);
  if (state.consoleLog.length > 80) state.consoleLog.pop();
  document.getElementById("bottomStatus").textContent = msg;
  if (state.bottomTab === "console") renderBottom();
}

/* ---------------- PLC COMMANDS & FORCING ---------------- */

async function sendCmd(cmd, value) {
  try {
    const body = value !== undefined ? { cmd, value } : { cmd };
    const res = await fetch("/api/command", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    const d = await res.json();
    logConsole(d.ok ? `[CMD] ${d.message}` : `[BLOCKED] ${d.error}`);
    pollAll();
  } catch (e) {
    logConsole(`[ERROR] Command failed: ${e}`);
  }
}

async function setForce(target, index, bit, forced, value) {
  try {
    const res = await fetch("/api/forces", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ target, index, bit, forced, value }),
    });
    const d = await res.json();
    logConsole(d.ok ? `[FORCE] ${d.message}` : `[ERROR] ${d.error}`);
    pollAll();
  } catch (e) {
    logConsole(`[ERROR] Force failed: ${e}`);
  }
}

async function clearForces() {
  try {
    const res = await fetch("/api/forces", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ clear_all: true }),
    });
    const d = await res.json();
    logConsole(`[FORCE] ${d.message}`);
    pollAll();
  } catch (_) {}
}

async function verifyTwin() {
  setBottomTab("console");
  logConsole("[TWIN] Running fast-time Digital Twin S-curve & safety invariant proofs...");
  try {
    const res = await fetch("/api/verify", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ scenario: "all" }),
    });
    const d = await res.json();
    if (d.passed) {
      logConsole(
        `[TWIN PASS] ${d.virtual_cycles_executed} virtual cycles verified in ${d.wall_time_ms} ms (${d.speedup_factor}x real-time)`
      );
      (d.results || []).forEach((r) => logConsole(`  ✓ ${r}`));
    } else {
      logConsole(`[TWIN FAIL] ${d.error}`);
    }
  } catch (e) {
    logConsole(`[TWIN ERROR] ${e}`);
  }
}

function applyHeaterSetpoint(inputId) {
  const el = document.getElementById(inputId);
  if (!el) return;
  const v = parseFloat(el.value);
  if (!Number.isNaN(v)) sendCmd("set_heater_setpoint", v);
}

/* ---------------- VIEW RENDERERS ---------------- */

function renderActiveTab() {
  const host = document.getElementById("workspaceView");
  switch (state.activeTab) {
    case "device-config": renderDeviceConfig(host); break;
    case "online-diag": renderOnlineDiag(host); break;
    case "ob1": renderOb1(host); break;
    case "fb1": renderFb1(host); break;
    case "fb2": renderFb2(host); break;
    case "db1": renderDb1(host); break;
    case "plc-tags": renderPlcTags(host); break;
    case "watch-table": renderWatchTable(host); break;
    case "axis0": renderAxisView(host, 0); break;
    case "axis1": renderAxisView(host, 1); break;
    case "trace-1khz": renderTraceView(host); break;
  }
}

function renderDeviceConfig(host) {
  const rack = (state.project && state.project.rack) || [];
  const t = state.telemetry;
  const mon = state.online && state.monitor && t;

  const slotLed = (slot) => {
    if (!mon) return "";
    if (slot === 0) return t.machine_state === "FAULT" ? "red" : t.machine_state === "AUTO_RUNNING" ? "green" : "amber";
    if (slot === 2) return t.estop_ok ? "green" : "red";
    if (slot === 3) return (t.io.dq0_byte & 0x02) ? "red" : (t.io.dq0_byte & 0x01) ? "green" : "";
    if (slot === 5) return t.axes[0].state === "OPERATION_ENABLED" ? "green" : t.axes[0].state === "FAULT" ? "red" : "amber";
    if (slot === 6) return t.axes[1].state === "OPERATION_ENABLED" ? "green" : t.axes[1].state === "FAULT" ? "red" : "amber";
    return "green";
  };

  const cards = rack
    .map((m) => {
      const sel = m.slot === state.selectedSlot ? " selected" : "";
      const led = slotLed(m.slot);
      return `<div class="rack-card${sel}" onclick="selectRackSlot(${m.slot})">
        <div class="rack-slot"><span>Slot ${m.slot}</span><i class="cpu-led ${led}"></i></div>
        <div>
          <div class="rack-name">${m.module}</div>
          <div class="rack-part">${m.part}</div>
        </div>
        <div class="rack-addr">${m.addr}</div>
      </div>`;
    })
    .join("");

  const activeMod = rack.find((m) => m.slot === state.selectedSlot) || rack[0];
  let detailHtml = "";
  if (activeMod) {
    detailHtml = `<div style="margin-top:10px;">
      <h3 style="font-size:13px; margin-bottom:6px;">Slot ${activeMod.slot}: ${activeMod.module} (${activeMod.part})</h3>
      <p class="muted" style="margin-bottom:10px;">${activeMod.desc}</p>
      ${renderSlotLiveTable(activeMod.slot)}
    </div>`;
  }

  host.innerHTML = `
    <div class="view-title">
      <h2>Device Configuration — Hardware Rack (project/machine.toml)</h2>
      <span class="muted">Click any DIN-rail module to inspect live channels &amp; wiring</span>
    </div>
    <div class="din-rail-wrap">
      <div class="din-rail-bar"></div>
      <div class="rack-modules">${cards}</div>
    </div>
    ${detailHtml}`;
}

function renderSlotLiveTable(slot) {
  const t = state.telemetry;
  if (!t || !state.monitor) return `<div class="muted">Enable Monitor (Glasses) to inspect live module channels.</div>`;
  if (slot === 2) {
    const names = ["Safety.EStopHealthy", "Operator.StartBtn", "Operator.StopBtn", "Operator.ResetBtn", "Conveyor.HomeSensor", "Press.UpperLimitSensor", "Conveyor.PartPresentEye", "System.PowerGood24V"];
    return `<table class="plc-table"><thead><tr><th>Ch</th><th>Address</th><th>Tag</th><th>Live Value</th></tr></thead><tbody>` +
      names.map((n, i) => `<tr><td>DI ${i}</td><td class="mono">%IX0.${i}</td><td>${n}</td><td><span class="val-pill ${t.io.di0_bits[i] ? "true" : "false"}">${t.io.di0_bits[i] ? "TRUE (24V)" : "FALSE (0V)"}</span></td></tr>`).join("") +
      `</tbody></table>`;
  }
  if (slot === 3) {
    const names = ["StackLight.RunGreen", "StackLight.FaultRed", "Press.ClampSolenoid", "Spare.DO3"];
    return `<table class="plc-table"><thead><tr><th>Ch</th><th>Address</th><th>Tag</th><th>Live Value</th></tr></thead><tbody>` +
      names.map((n, i) => `<tr><td>DO ${i}</td><td class="mono">%QX0.${i}</td><td>${n}</td><td><span class="val-pill ${t.io.dq0_bits[i] ? "true" : "false"}">${t.io.dq0_bits[i] ? "ON (24V)" : "OFF (0V)"}</span></td></tr>`).join("") +
      `</tbody></table>`;
  }
  if (slot === 5 || slot === 6) {
    const ax = t.axes[slot === 5 ? 0 : 1];
    return `<table class="plc-table"><thead><tr><th>Parameter</th><th>Value</th></tr></thead><tbody>
      <tr><td>CiA 402 State</td><td><span class="val-pill ${ax.state === "OPERATION_ENABLED" ? "true" : "false"}">${ax.state}</span></td></tr>
      <tr><td>Actual Position (0x6064)</td><td class="mono">${ax.position} counts</td></tr>
      <tr><td>Actual Velocity (0x606C)</td><td class="mono">${ax.velocity} counts/s</td></tr>
      <tr><td>CSP Following Error</td><td class="mono">${ax.following_error} counts</td></tr>
    </tbody></table>`;
  }
  return `<table class="plc-table"><thead><tr><th>Property</th><th>Live Value</th></tr></thead><tbody>
    <tr><td>PLC Mode</td><td><span class="val-pill ${t.machine_state === "AUTO_RUNNING" ? "true" : "false"}">${t.machine_state}</span></td></tr>
    <tr><td>Scan Period / Avg Exec</td><td class="mono">${t.period_us} us / ${t.jitter.avg_exec_us} us</td></tr>
    <tr><td>Heater PV / SP / CV</td><td class="mono">${t.heater.pv_c} C / ${t.heater.sp_c} C / ${t.heater.cv_pct} %</td></tr>
  </tbody></table>`;
}

function selectRackSlot(slot) {
  state.selectedSlot = slot;
  renderActiveTab();
  const rack = (state.project && state.project.rack) || [];
  const m = rack.find((x) => x.slot === slot);
  if (m) {
    document.getElementById("inspProps").innerHTML =
      `<strong>Slot ${m.slot}: ${m.module}</strong><br/>Part: ${m.part}<br/>Role: ${m.role}<br/>Address: <code>${m.addr}</code><br/><span class="muted">${m.desc}</span>`;
  }
}

function renderFb1(host) {
  const l = state.logic;
  const t = state.telemetry;
  const mon = state.online && state.monitor && l && t;

  const steps = (l && l.steps) || [];
  const mainSteps = steps.filter((s) => s.id <= 5);
  const sideSteps = steps.filter((s) => s.id > 5);

  const box = (s) => {
    let cls = "sfc-box";
    if (mon && s.id === l.active_step_id) {
      if (s.group === "fault") cls += " active-fault";
      else if (s.group === "hold" || s.group === "standby") cls += " active-hold";
      else cls += " active";
    }
    return `<div class="${cls}" title="${s.action}"><div class="sn">STEP ${s.id}</div><div class="st">${s.name}</div></div>`;
  };

  const sfcHtml =
    mainSteps.map((s, i) => box(s) + (i < mainSteps.length - 1 ? '<span class="muted" style="font-weight:700;">&rarr;</span>' : "")).join("") +
    '<span class="muted" style="margin:0 8px;">|</span>' +
    sideSteps.map(box).join("");

  const condsHtml = mon
    ? (l.conditions || [])
        .map((c) => {
          const val = c.unit === "bool" ? (c.satisfied ? "TRUE" : "FALSE") : `${c.current_val} / ${c.target_val} ${c.unit}`;
          return `<div class="cond-card ${c.satisfied ? "ok" : ""}">
            <span><strong>${c.satisfied ? "&#10003;" : "&#9719;"} ${c.label}</strong> <span class="muted">(${c.tag})</span></span>
            <strong class="mono">${val}</strong>
          </div>`;
        })
        .join("")
    : `<div class="muted">Monitor is OFF. Click &#128083; Monitor ON in the toolbar to view live transition power-flow.</div>`;

  const v = (ok, txt) => (mon ? `<span class="st-inline-val ${ok ? "" : "off"}">${txt}</span>` : "");
  const ln = (stepId, content) => `<div class="${mon && l.active_step_id === stepId ? "st-line-active" : ""}">${content}</div>`;

  host.innerHTML = `
    <div class="view-title">
      <h2>FB1 [Packaging_Sequence] — Sequential Function Chart &amp; Structured Text</h2>
      <span class="mono muted">${mon ? `Step.T: ${(l.step_elapsed_ms / 1000).toFixed(2)} s | Dwell TON: ${l.timer_elapsed_ms}/${l.timer_preset_ms || 200} ms` : "Offline / Monitor OFF"}</span>
    </div>

    <div class="sfc-chain">${sfcHtml}</div>

    ${mon ? `<div class="status-strip">
      <span><strong>Active:</strong> [${l.active_step_name}] ${l.active_action}</span>
      <span style="color:var(--accent); font-weight:700;">${l.waiting_on}</span>
    </div>` : ""}

    <div style="font-size:11px; font-weight:700; text-transform:uppercase; color:var(--muted); margin-bottom:6px;">
      Next Transition Conditions (Online Power-Flow)
    </div>
    <div class="cond-list">${condsHtml}</div>

    <div style="font-size:11px; font-weight:700; text-transform:uppercase; color:var(--muted); margin-bottom:6px;">
      Readable IEC Structured Text View (Auto-Synced With Compiled RT Rust)
    </div>
    <div class="st-editor">
      <div><span class="st-cmt">// Safety Interlock SR-01 (evaluated every 1 ms scan)</span></div>
      <div><span class="st-kw">IF NOT</span> Safety.EStopHealthy ${v(t && t.estop_ok, t ? String(t.estop_ok).toUpperCase() : "")} <span class="st-kw">THEN</span> State := FAULT(16#E500); Heater.PowerCV := 0.0; <span class="st-kw">END_IF</span>;</div>
      <div style="height:6px;"></div>
      ${ln(0, `<span class="st-kw">STEP 0 IDLE:</span>          <span class="st-kw">IF</span> Operator.StartBtn <span class="st-kw">AND</span> Safety.EStopHealthy <span class="st-kw">THEN</span> GOTO HOMING;`)}
      ${ln(1, `<span class="st-kw">STEP 1 HOMING:</span>        MC_Power(Axis0, Axis1); MC_Home(0); <span class="st-kw">WHEN</span> BothHomed <span class="st-kw">THEN</span> GOTO INDEX_CONVEYOR;`)}
      ${ln(2, `<span class="st-kw">STEP 2 INDEX_CONVEYOR:</span> MC_MoveAbsolute(Axis0, +40000) ${v(true, t ? `Pos=${t.axes[0].position} Err=${t.axes[0].following_error}` : "")}; <span class="st-kw">WHEN</span> InPos <span class="st-kw">AND</span> Standstill <span class="st-kw">THEN</span> GOTO PRESS_DOWN;`)}
      ${ln(3, `<span class="st-kw">STEP 3 PRESS_DOWN:</span>     Press.ClampSolenoid := TRUE; MC_MoveAbsolute(Axis1, 20000) ${v(true, t ? `Pos=${t.axes[1].position}` : "")}; <span class="st-kw">WHEN</span> InPos <span class="st-kw">THEN</span> GOTO PRESS_DWELL;`)}
      ${ln(4, `<span class="st-kw">STEP 4 PRESS_DWELL:</span>    TON_Seal(IN := TRUE, PT := T#200ms) ${v(l && l.timer_elapsed_ms > 0, l ? `ET=${l.timer_elapsed_ms}ms` : "")}; <span class="st-kw">WHEN</span> TON_Seal.Q <span class="st-kw">THEN</span> GOTO PRESS_UP;`)}
      ${ln(5, `<span class="st-kw">STEP 5 PRESS_UP:</span>       MC_MoveAbsolute(Axis1, 0); <span class="st-kw">WHEN</span> InPos <span class="st-kw">THEN</span> Retain.TotalParts += 1 ${v(true, t ? `Parts=${t.counters.total_parts}` : "")}; GOTO INDEX_CONVEYOR;`)}
    </div>`;
}

function renderOb1(host) {
  const t = state.telemetry;
  host.innerHTML = `
    <div class="view-title">
      <h2>OB1 [Main_Cyclic] — Deterministic 1 ms Real-Time Scan Organization Block</h2>
      <span class="mono muted">Period: ${t ? t.period_us : 1000} us</span>
    </div>
    <div class="st-editor">
      <div><span class="st-cmt">// Organization Block OB1 executes deterministically on isolated RT core via TIMER_ABSTIME</span></div>
      <div><span class="st-kw">NETWORK 1:</span> Fieldbus.ReadInputs(ProcessImage); <span class="st-cmt">// EtherCAT io_uring PDI or Simulator</span></div>
      <div><span class="st-kw">NETWORK 2:</span> ForceTable.ApplyInputs(ProcessImage); <span class="st-cmt">// Active forces: ${t ? t.active_forces : 0}</span></div>
      <div><span class="st-kw">NETWORK 3:</span> <span class="st-kw">CALL</span> FB1_Packaging_Sequence(IO := ProcessImage, Retain := DB1);</div>
      <div><span class="st-kw">NETWORK 4:</span> <span class="st-kw">CALL</span> FB2_Heater_PID(PV := %IW0, SP := DB1.HeaterSetpointC, CV =&gt; %QW0);</div>
      <div><span class="st-kw">NETWORK 5:</span> ForceTable.ApplyOutputs(ProcessImage); Fieldbus.WriteOutputs(ProcessImage);</div>
      <div><span class="st-kw">NETWORK 6:</span> Watchdog.Kick(); Trace_1kHz.RecordSample();</div>
    </div>`;
}

function renderFb2(host) {
  const t = state.telemetry;
  host.innerHTML = `
    <div class="view-title">
      <h2>FB2 [Heater_PID] — Thermal Sealing Zone Controller (%IW0 &rarr; %QW0)</h2>
      <div>
        <span class="muted">Setpoint (&deg;C):</span>
        <input id="fb2Sp" class="search-input" style="width:90px;" type="number" min="0" max="180" step="5" value="${t ? t.heater.sp_c.toFixed(1) : 85}" />
        <button class="btn btn-primary" onclick="applyHeaterSetpoint('fb2Sp')">Modify Setpoint</button>
      </div>
    </div>
    <div class="kpi-strip">
      <div class="kpi-card"><div class="k-lbl">Process Value (PV)</div><div class="k-val mono">${t ? t.heater.pv_c.toFixed(1) : "--"} &deg;C</div></div>
      <div class="kpi-card"><div class="k-lbl">Setpoint (SP)</div><div class="k-val mono">${t ? t.heater.sp_c.toFixed(1) : "--"} &deg;C</div></div>
      <div class="kpi-card"><div class="k-lbl">Control Output (CV)</div><div class="k-val mono">${t ? t.heater.cv_pct.toFixed(1) : "--"} %</div></div>
      <div class="kpi-card"><div class="k-lbl">PID Gains</div><div class="k-val mono" style="font-size:13px;">Kp=4.0 Ki=0.45 Kd=0.5</div></div>
    </div>
    <canvas id="pidCanvas" class="scope"></canvas>`;
  drawPidCanvas();
}

function renderDb1(host) {
  const t = state.telemetry;
  host.innerHTML = `
    <div class="view-title">
      <h2>DB1 [Retain_Counters] — CRC32-Protected Retentive Data Block</h2>
      <span class="muted">Persisted atomically with fsync &amp; instant flush on 24V power drop (%IX0.7)</span>
    </div>
    <table class="plc-table">
      <thead><tr><th>Name</th><th>Address</th><th>Data Type</th><th>Retain</th><th>Monitor Value</th><th>Modify Value</th></tr></thead>
      <tbody>
        <tr>
          <td><strong>TotalPartsProduced</strong></td><td class="mono">%MR0</td><td class="mono">ULINT</td><td><span class="val-pill true">RETAIN</span></td>
          <td class="mono"><strong>${t ? t.counters.total_parts : "--"}</strong> parts</td><td class="muted">read-only</td>
        </tr>
        <tr>
          <td><strong>TotalRuntimeCycles</strong></td><td class="mono">%MR8</td><td class="mono">ULINT</td><td><span class="val-pill true">RETAIN</span></td>
          <td class="mono">${t ? t.counters.total_runtime_cycles : "--"} cycles</td><td class="muted">read-only</td>
        </tr>
        <tr>
          <td><strong>HeaterSetpointC</strong></td><td class="mono">%MR16</td><td class="mono">LREAL</td><td><span class="val-pill true">RETAIN</span></td>
          <td class="mono"><strong>${t ? t.heater.sp_c.toFixed(1) : "--"}</strong> &deg;C</td>
          <td>
            <input id="db1Sp" class="search-input" style="width:85px;" type="number" min="0" max="180" value="${t ? t.heater.sp_c.toFixed(1) : 85}" />
            <button class="btn btn-primary" onclick="applyHeaterSetpoint('db1Sp')">Apply</button>
          </td>
        </tr>
      </tbody>
    </table>`;
}

function renderPlcTags(host) {
  const q = state.tagFilter.toLowerCase();
  const rows = state.tags.filter(
    (t) => !q || t.name.toLowerCase().includes(q) || t.address.toLowerCase().includes(q) || t.description.toLowerCase().includes(q)
  );
  host.innerHTML = `
    <div class="view-title">
      <h2>PLC Tags — Default Tag Table (project/tags.toml)</h2>
      <input class="search-input" type="text" placeholder="Filter by tag, address, comment..." value="${state.tagFilter}" oninput="state.tagFilter=this.value; renderActiveTab();" />
    </div>
    <table class="plc-table">
      <thead><tr><th>Name</th><th>Address</th><th>Data Type</th><th>Direction</th><th>Safety</th><th>Comment</th></tr></thead>
      <tbody>
        ${rows.map((t) => `<tr>
          <td><strong>${t.name}</strong></td>
          <td class="mono">${t.address}</td>
          <td class="mono">${t.type}</td>
          <td>${t.direction}</td>
          <td>${t.safety_critical ? '<span class="val-pill force">SAFETY</span>' : "std"}</td>
          <td class="muted">${t.description}</td>
        </tr>`).join("")}
      </tbody>
    </table>`;
}

function renderWatchTable(host) {
  const t = state.telemetry;
  const f = state.forces;
  const mon = state.online && state.monitor && t && f;

  const diRows = [
    ["Safety.EStopHealthy", "%IX0.0", 0],
    ["Operator.StartBtn", "%IX0.1", 1],
    ["Operator.StopBtn", "%IX0.2", 2],
    ["Operator.ResetBtn", "%IX0.3", 3],
    ["Conveyor.HomeSensor", "%IX0.4", 4],
    ["Press.UpperLimitSensor", "%IX0.5", 5],
    ["Conveyor.PartPresentEye", "%IX0.6", 6],
    ["System.PowerGood24V", "%IX0.7", 7],
  ];
  const dqRows = [
    ["StackLight.RunGreen", "%QX0.0", 0],
    ["StackLight.FaultRed", "%QX0.1", 1],
    ["Press.ClampSolenoid", "%QX0.2", 2],
    ["Spare.DO3", "%QX0.3", 3],
  ];

  const makeRow = (name, addr, target, bit) => {
    const val = mon ? (target === "di" ? t.io.di0_bits[bit] : t.io.dq0_bits[bit]) : false;
    const isF = mon ? (target === "di" ? f.di0_forced[bit] : f.dq0_forced[bit]) : false;
    const fVal = mon ? (target === "di" ? f.di0_values[bit] : f.dq0_values[bit]) : false;
    return `<tr>
      <td><strong>${name}</strong></td>
      <td class="mono">${addr}</td>
      <td class="mono">BOOL</td>
      <td>${mon ? `<span class="val-pill ${val ? "true" : "false"}">${val ? "TRUE" : "FALSE"}</span>` : "--"}</td>
      <td>${isF ? `<span class="val-pill force">FORCED ${fVal ? "1" : "0"}</span>` : '<span class="muted">Normal</span>'}</td>
      <td>
        <button class="btn" onclick="setForce('${target}',0,${bit},true,1)">Force 1</button>
        <button class="btn" onclick="setForce('${target}',0,${bit},true,0)">Force 0</button>
        <button class="btn" onclick="setForce('${target}',0,${bit},false,0)">Release</button>
      </td>
    </tr>`;
  };

  host.innerHTML = `
    <div class="view-title">
      <h2>Watch &amp; Force Table 1 — Live Commissioning Override Table</h2>
      <button class="btn btn-stop" onclick="clearForces()">Clear All Forces (${f ? f.active_count : 0} Active)</button>
    </div>
    <table class="plc-table">
      <thead><tr><th>Tag Name</th><th>Address</th><th>Type</th><th>Monitor Value</th><th>Force Status</th><th>Force Controls</th></tr></thead>
      <tbody>
        ${diRows.map(([n, a, b]) => makeRow(n, a, "di", b)).join("")}
        ${dqRows.map(([n, a, b]) => makeRow(n, a, "dq", b)).join("")}
      </tbody>
    </table>`;
}

function renderAxisView(host, axisIdx) {
  const t = state.telemetry;
  const ax = t ? t.axes[axisIdx] : null;
  const title = axisIdx === 0 ? "Axis0_Conveyor (Indexing Pitch: 40,000 cts)" : "Axis1_SealingPress (Stroke: 20,000 cts)";
  const pct = ax
    ? axisIdx === 0
      ? ((((ax.position % 40000) + 40000) % 40000) / 400).toFixed(1)
      : Math.min(Math.max(ax.position / 200, 0), 100).toFixed(1)
    : 0;

  host.innerHTML = `
    <div class="view-title">
      <h2>Technology Object — ${title}</h2>
      <span class="val-pill ${ax && ax.state === "OPERATION_ENABLED" ? "true" : "false"}">${ax ? ax.state : "--"}</span>
    </div>
    <div class="kpi-strip">
      <div class="kpi-card"><div class="k-lbl">Actual Position (0x6064)</div><div class="k-val mono">${ax ? ax.position : "--"} cts</div></div>
      <div class="kpi-card"><div class="k-lbl">Target Setpoint (0x607A)</div><div class="k-val mono">${ax ? ax.target : "--"} cts</div></div>
      <div class="kpi-card"><div class="k-lbl">Actual Velocity (0x606C)</div><div class="k-val mono">${ax ? ax.velocity : "--"} cts/s</div></div>
      <div class="kpi-card"><div class="k-lbl">CSP Following Error</div><div class="k-val mono">${ax ? ax.following_error : "--"} cts</div></div>
    </div>
    <div style="margin-bottom:14px;">
      <div style="display:flex; justify-content:space-between; font-size:12px; margin-bottom:4px;">
        <span>Motion Stroke / Pitch Progress</span><span class="mono">${pct}%</span>
      </div>
      <div class="bar-bg"><div class="bar-fg" style="width:${pct}%;"></div></div>
    </div>
    <table class="plc-table">
      <thead><tr><th>S-Curve Motion Parameter</th><th>Configured Value</th><th>Mode</th></tr></thead>
      <tbody>
        <tr><td>CiA 402 Operating Mode</td><td class="mono">Cyclic Synchronous Position (0x08)</td><td>1 kHz Interpolated</td></tr>
        <tr><td>Max Velocity</td><td class="mono">${axisIdx === 0 ? "200,000" : "160,000"} cts/s</td><td>PLCopen MC_MoveAbsolute</td></tr>
        <tr><td>Max Acceleration / Deceleration</td><td class="mono">${axisIdx === 0 ? "850,000" : "950,000"} cts/s&sup2;</td><td>S-Curve Bounded</td></tr>
        <tr><td>Max Jerk</td><td class="mono">${axisIdx === 0 ? "18,000,000" : "20,000,000"} cts/s&sup3;</td><td>Zero-Overshoot</td></tr>
        <tr><td>Drive Following Error Fault Limit</td><td class="mono">${axisIdx === 0 ? "5,000" : "4,000"} cts</td><td>Trips CiA 402 0x8611</td></tr>
      </tbody>
    </table>`;
}

function renderTraceView(host) {
  const tr = state.trace;
  host.innerHTML = `
    <div class="view-title">
      <h2>Traces — Trace_1kHz (Black-Box Digital Oscilloscope)</h2>
      <div style="display:flex; gap:6px; align-items:center;">
        <span class="val-pill ${tr && tr.frozen ? "fault" : "true"}">${tr && tr.frozen ? `FROZEN @ CYC ${tr.trigger_cycle} (${tr.trigger_fault_hex})` : "LIVE RECORDING (1 kHz)"}</span>
        <button class="btn" onclick="sendCmd('rearm_trace')">Re-Arm Trigger</button>
        <a class="btn btn-primary" href="/api/trace.csv" style="text-decoration:none;">Export CSV</a>
      </div>
    </div>
    <canvas id="traceCanvas" class="scope"></canvas>
    <div style="display:flex; justify-content:space-between; font-size:12px; margin-top:8px;" class="muted">
      <span><strong style="color:#0284c7;">&#9473;</strong> Axis 0 Velocity (cts/s) &nbsp;&nbsp; <strong style="color:#16a34a;">&#9473;</strong> Axis 1 Press Stroke (cts) &nbsp;&nbsp; <strong style="color:#dc2626;">&#9475;</strong> Fault Trigger</span>
      <span class="mono">${tr ? `${tr.captured_samples} samples @ 1 ms` : ""}</span>
    </div>`;
  drawTraceCanvas();
}

function renderOnlineDiag(host) {
  const t = state.telemetry;
  const d = state.diagnostics;
  host.innerHTML = `
    <div class="view-title">
      <h2>Online &amp; Diagnostics — CPU Health &amp; RT Determinism</h2>
      <span class="val-pill ${d && d.severity === "fault" ? "fault" : "true"}">${d ? d.title : "--"}</span>
    </div>
    <div class="kpi-strip">
      <div class="kpi-card"><div class="k-lbl">Total Scan Cycles</div><div class="k-val mono">${t ? t.jitter.cycles : "--"}</div></div>
      <div class="kpi-card"><div class="k-lbl">Avg / Max Exec Time</div><div class="k-val mono">${t ? `${t.jitter.avg_exec_us} / ${t.jitter.max_exec_us} us` : "--"}</div></div>
      <div class="kpi-card"><div class="k-lbl">Avg / p99 Wakeup Jitter</div><div class="k-val mono">${t ? `${t.jitter.avg_abs_us} / <=${t.jitter.p99_us} us` : "--"}</div></div>
      <div class="kpi-card"><div class="k-lbl">Deadline Overruns</div><div class="k-val mono">${t ? t.jitter.overruns : "--"}</div></div>
    </div>
    <table class="plc-table">
      <thead><tr><th>Diagnostic Field</th><th>Status</th></tr></thead>
      <tbody>
        <tr><td>Summary</td><td>${d ? d.summary : "--"}</td></tr>
        <tr><td>RT Timing Notes</td><td>${d ? d.rt_health_notes.join(" | ") : "--"}</td></tr>
        <tr><td>Probable Causes</td><td>${d && d.probable_causes.length ? d.probable_causes.join("; ") : "None (Healthy)"}</td></tr>
        <tr><td>Recommended Recovery</td><td>${d && d.recommended_actions.length ? d.recommended_actions.join(" -> ") : "None required"}</td></tr>
      </tbody>
    </table>`;
}

/* ---------------- CANVAS CHARTS ---------------- */

function drawTraceCanvas() {
  const c = document.getElementById("traceCanvas");
  const tr = state.trace;
  if (!c || !tr || !tr.samples || tr.samples.length < 2) return;
  const rect = c.getBoundingClientRect();
  if (rect.width > 0) c.width = rect.width;
  c.height = 220;
  const ctx = c.getContext("2d");
  ctx.clearRect(0, 0, c.width, c.height);

  // Subtle oscilloscope grid
  ctx.strokeStyle = "rgba(128,145,165,0.22)";
  ctx.lineWidth = 1;
  for (let i = 1; i < 4; i++) {
    const y = (i / 4) * c.height;
    ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(c.width, y); ctx.stroke();
  }

  const pts = tr.samples;
  // Axis 0 Velocity
  ctx.beginPath(); ctx.strokeStyle = "#0284c7"; ctx.lineWidth = 2;
  pts.forEach((s, i) => {
    const x = (i / (pts.length - 1)) * c.width;
    const norm = (s.a0v + 210000) / 420000;
    const y = c.height - Math.min(Math.max(norm, 0.04), 0.96) * c.height;
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();

  // Axis 1 Press Stroke
  ctx.beginPath(); ctx.strokeStyle = "#16a34a"; ctx.lineWidth = 2;
  pts.forEach((s, i) => {
    const x = (i / (pts.length - 1)) * c.width;
    const norm = s.a1p / 22000;
    const y = c.height - Math.min(Math.max(norm, 0.05), 0.95) * c.height;
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();

  if (tr.trigger_cycle !== null) {
    const idx = pts.findIndex((s) => s.c >= tr.trigger_cycle);
    if (idx >= 0) {
      const tx = (idx / (pts.length - 1)) * c.width;
      ctx.beginPath(); ctx.strokeStyle = "#dc2626"; ctx.lineWidth = 2;
      ctx.moveTo(tx, 0); ctx.lineTo(tx, c.height); ctx.stroke();
    }
  }
}

function drawPidCanvas() {
  const c = document.getElementById("pidCanvas");
  if (!c || state.tempHistory.length < 2) return;
  const rect = c.getBoundingClientRect();
  if (rect.width > 0) c.width = rect.width;
  c.height = 180;
  const ctx = c.getContext("2d");
  ctx.clearRect(0, 0, c.width, c.height);

  const plot = (key, color) => {
    ctx.beginPath(); ctx.strokeStyle = color; ctx.lineWidth = 2;
    state.tempHistory.forEach((pt, i) => {
      const x = (i / Math.max(state.tempHistory.length - 1, 1)) * c.width;
      const y = c.height - Math.min(Math.max(pt[key] / 180, 0), 1) * (c.height - 16) - 8;
      if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
    });
    ctx.stroke();
  };
  plot("sp", "#d97706");
  plot("pv", "#0284c7");
}

/* ---------------- BOTTOM DRAWER & TOP CHROME ---------------- */

function renderBottom() {
  const host = document.getElementById("bottomContent");
  if (state.bottomTab === "events") {
    host.innerHTML = `<table class="plc-table"><thead><tr><th>#</th><th>Time</th><th>Cycle</th><th>Level</th><th>Source</th><th>Event Message</th></tr></thead><tbody>` +
      state.events.slice(0, 30).map((e) => {
        const ts = new Date(e.unix_ms).toTimeString().slice(0, 8);
        const cls = e.severity === "FAULT" ? "fault" : e.severity === "WARN" ? "force" : "true";
        return `<tr><td class="mono">${e.seq}</td><td class="mono">${ts}</td><td class="mono">${e.cycle}</td><td><span class="val-pill ${cls}">${e.severity}</span></td><td class="mono">${e.source}</td><td>${e.message}</td></tr>`;
      }).join("") + `</tbody></table>`;
  } else if (state.bottomTab === "console") {
    host.innerHTML = `<div class="mono" style="line-height:1.6;">${state.consoleLog.map((l) => `<div>${l}</div>`).join("")}</div>`;
  } else if (state.bottomTab === "safety") {
    const rules = (state.logic && state.logic.safety_rules) || [];
    host.innerHTML = `<table class="plc-table"><thead><tr><th>ID</th><th>Condition</th><th>Guaranteed RT Reaction</th></tr></thead><tbody>` +
      rules.map((r) => `<tr><td><span class="val-pill force">${r.id}</span></td><td><strong>${r.rule}</strong></td><td>${r.reaction}</td></tr>`).join("") + `</tbody></table>`;
  }
}

function updateChrome() {
  const t = state.telemetry;
  const d = state.diagnostics;
  if (!t) return;

  const isRun = t.machine_state === "AUTO_RUNNING" || t.machine_state === "HOMING";
  const isFault = t.machine_state === "FAULT" || !t.estop_ok;
  document.getElementById("ledRun").className = "cpu-led" + (isRun ? " green" : "");
  document.getElementById("ledStop").className = "cpu-led" + (!isRun && !isFault ? " amber" : "");
  document.getElementById("ledErr").className = "cpu-led" + (isFault ? " red" : "");
  document.getElementById("ledForce").className = "cpu-led" + (t.active_forces > 0 ? " amber" : "");

  if (state.online) {
    document.getElementById("onlineStripText").textContent =
      `ONLINE — Packaging_Cell_1 | Mode: ${t.machine_state} | Scan: ${t.period_us} us (Avg Exec: ${t.jitter.avg_exec_us} us) | Monitor: ${state.monitor ? "ON" : "OFF"}`;
    document.getElementById("onlineStripRight").textContent =
      `Cycle: ${t.cycle} | Parts: ${t.counters.total_parts} | E-Stop: ${t.estop_ok ? "OK" : "TRIPPED"} | Forces: ${t.active_forces}`;
  }

  if (d) {
    const card = document.getElementById("inspDiagCard");
    card.className = "insp-diag" + (d.severity === "fault" ? " fault" : d.severity === "warning" ? " warn" : "");
    const next = d.recommended_actions && d.recommended_actions.length ? `<br/><strong>Action:</strong> ${d.recommended_actions[0]}` : "";
    card.innerHTML = `<strong>${d.title}</strong><br/>${d.summary}${next}`;
  }
}

function updateInspectorForTab(id) {
  const m = TAB_META[id];
  if (m && id !== "device-config") {
    document.getElementById("inspProps").innerHTML =
      `<strong>${m.title}</strong><br/>Workspace Tab: <code>${id}</code><br/><span class="muted">100% text-based configuration under <code>project/</code>.</span>`;
  }
}

/* ---------------- POLLING LOOP ---------------- */

async function loadStaticProject() {
  try {
    const [projRes, tagsRes] = await Promise.all([fetch("/api/project"), fetch("/api/tags")]);
    state.project = await projRes.json();
    const tagsData = await tagsRes.json();
    state.tags = tagsData.tags || [];
    renderActiveTab();
  } catch (_) {}
}

async function pollAll() {
  if (!state.online) return;
  try {
    const [telR, logR, diagR, frcR, trR, evR] = await Promise.all([
      fetch("/api/telemetry"),
      fetch("/api/logic"),
      fetch("/api/diagnostics"),
      fetch("/api/forces"),
      fetch("/api/trace"),
      fetch("/api/events"),
    ]);
    const [tel, lg, dg, fr, tr, ev] = await Promise.all([
      telR.json(), logR.json(), diagR.json(), frcR.json(), trR.json(), evR.json(),
    ]);
    state.telemetry = tel;
    state.logic = lg;
    state.diagnostics = dg;
    state.forces = fr;
    state.trace = tr;
    state.events = ev.events || [];

    state.tempHistory.push({ pv: tel.heater.pv_c, sp: tel.heater.sp_c });
    if (state.tempHistory.length > 120) state.tempHistory.shift();

    updateChrome();
    const focused = document.activeElement && document.activeElement.tagName;
    if (focused !== "INPUT" && focused !== "SELECT") {
      renderActiveTab();
    }
    renderBottom();
  } catch (_) {}
}

initPreferences();
renderTabs();
highlightTree();
loadStaticProject();
pollAll();
setInterval(pollAll, 250);
