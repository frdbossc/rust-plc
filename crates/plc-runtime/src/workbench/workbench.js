/* OpenPLC Portal — Zero-Jump In-Place DOM Patching Controller */

const TAB_META = {
  "device-config": { title: "Device configuration" },
  "online-diag": { title: "Online & diagnostics" },
  "ob1": { title: "Main [OB1]" },
  "fb1": { title: "Packaging_Cell [FB1]" },
  "fb2": { title: "Heater_PID [FB2]" },
  "db1": { title: "Retain_Data [DB1]" },
  "plc-tags": { title: "Default tag table" },
  "watch-table": { title: "Watch table_1" },
  "axis0": { title: "Axis0_Conveyor" },
  "axis1": { title: "Axis1_SealingPress" },
  "trace-1khz": { title: "Trace_1kHz" },
  "file-program": { title: "project/program.toml", file: "program.toml" },
  "file-machine": { title: "project/machine.toml", file: "machine.toml" },
  "file-tags": { title: "project/tags.toml", file: "tags.toml" },
};

const state = {
  online: true,
  monitor: true,
  fb1View: "scl", // Default to clean TIA SCL Code + Right Monitor Column ("scl" | "lad")
  openTabs: ["fb1", "device-config", "watch-table", "trace-1khz"],
  activeTab: "fb1",
  builtTabKey: "", // Tracks which static DOM template is currently mounted (NEVER rebuilt on poll!)
  drawerTab: "events",
  drawerOpen: false,
  selectedSlot: 0,
  tagFilter: "",
  catFilter: "",
  hw: null,
  hwDirty: false,
  hwPropsCollapsed: false,
  hwCatCollapsed: false,
  plcs: [{ name: "PLC_1 (Local)", baseUrl: "" }],
  activePlcIdx: 0,
  logs: ["Ready. Connected to PLC_1 (127.0.0.1:8080)."],
  project: null,
  files: {},
  tags: [],
  tel: null,
  logic: null,
  diag: null,
  forces: null,
  trace: null,
  events: [],
};

const api = (p) => ((state.plcs[state.activePlcIdx] || state.plcs[0]).baseUrl || "") + p;
const setText = (id, v) => { const el = document.getElementById(id); if (el && el.textContent !== String(v)) el.textContent = String(v); };
const setClass = (id, c) => { const el = document.getElementById(id); if (el && el.className !== c) el.className = c; };

/* ---------------- MENUS, SHORTCUTS & SPLITTERS ---------------- */

function toggleMenu(id, e) {
  e.stopPropagation();
  document.querySelectorAll(".menu-drop").forEach((m) => { if (m.id !== id) m.classList.remove("open"); });
  document.getElementById(id).classList.toggle("open");
}
document.addEventListener("click", () => document.querySelectorAll(".menu-drop").forEach((m) => m.classList.remove("open")));

document.addEventListener("keydown", (e) => {
  if (e.ctrlKey && e.key.toLowerCase() === "b") { e.preventDefault(); verifyTwin(); }
  else if (e.ctrlKey && e.key.toLowerCase() === "d") { e.preventDefault(); downloadToPlc(); }
  else if (e.ctrlKey && e.key.toLowerCase() === "s") { e.preventDefault(); saveActiveFile(); }
  else if (e.key === "F7") { e.preventDefault(); toggleOnline(); }
  else if (e.key === "F8") { e.preventDefault(); toggleMonitor(); }
  else if (e.key === "F5" && !e.shiftKey) { e.preventDefault(); sendCmd("start"); }
  else if (e.key === "F5" && e.shiftKey) { e.preventDefault(); sendCmd("stop"); }
});

function initSplitters() {
  const tree = document.getElementById("paneTree");
  const drawer = document.getElementById("bottomDrawer");
  const drag = (el, fn) => {
    el.addEventListener("mousedown", (e) => {
      e.preventDefault();
      const mv = (ev) => fn(ev);
      const up = () => { window.removeEventListener("mousemove", mv); window.removeEventListener("mouseup", up); };
      window.addEventListener("mousemove", mv);
      window.addEventListener("mouseup", up);
    });
  };
  drag(document.getElementById("splitLeft"), (ev) => {
    tree.style.width = Math.min(Math.max(ev.clientX, 170), 380) + "px";
  });
  drag(document.getElementById("splitBottom"), (ev) => {
    if (state.drawerOpen) drawer.style.height = Math.min(Math.max(window.innerHeight - ev.clientY - 22, 90), 360) + "px";
  });
}

function setTheme(t) {
  document.documentElement.setAttribute("data-theme", t);
  localStorage.setItem("plc_theme", t);
  document.getElementById("themeSelect").value = t;
}

function togglePlcSim() {
  const p = document.getElementById("plcsimPanel");
  p.classList.toggle("hidden");
  document.getElementById("btnSim").classList.toggle("is-active", !p.classList.contains("hidden"));
}

function toggleBottomDrawer(forceOpen) {
  state.drawerOpen = forceOpen !== undefined ? forceOpen : !state.drawerOpen;
  const d = document.getElementById("bottomDrawer");
  d.classList.toggle("collapsed", !state.drawerOpen);
  document.getElementById("btnDrawerToggle").innerHTML = state.drawerOpen ? "&#9660;" : "&#9650;";
  if (state.drawerOpen) renderDrawer();
}

function openDrawerTab(tab) {
  state.drawerTab = tab;
  document.querySelectorAll(".dtab").forEach((b) => b.classList.toggle("active", b.getAttribute("data-dtab") === tab));
  toggleBottomDrawer(true);
}

function toggleOnline() {
  state.online = !state.online;
  document.getElementById("btnOnline").classList.toggle("is-online", state.online);
  document.getElementById("editorOnlineBar").classList.toggle("offline", !state.online);
  document.getElementById("treeHeader").classList.toggle("online-head", state.online);
  if (state.online) poll();
  else setText("edLiveMeta", "OFFLINE");
}

function toggleMonitor() {
  state.monitor = !state.monitor;
  document.getElementById("btnMonitor").classList.toggle("is-monitor", state.monitor);
  patchActiveTab();
}

function logMsg(msg) {
  const ts = new Date().toTimeString().slice(0, 8);
  state.logs.unshift(`[${ts}] ${msg}`);
  if (state.logs.length > 60) state.logs.pop();
  setText("drawerHint", msg);
  if (state.drawerOpen && state.drawerTab === "console") renderDrawer();
}

/* ---------------- TABS ---------------- */

function openTab(id) {
  if (!state.openTabs.includes(id)) state.openTabs.push(id);
  state.activeTab = id;
  renderTabs();
  document.querySelectorAll(".t-row").forEach((r) => r.classList.toggle("active", r.getAttribute("data-tab") === id));
  mountActiveTab(true);
}

function closeTab(id, e) {
  if (e) e.stopPropagation();
  if (state.openTabs.length <= 1) return;
  state.openTabs = state.openTabs.filter((t) => t !== id);
  if (state.activeTab === id) state.activeTab = state.openTabs[state.openTabs.length - 1];
  renderTabs();
  mountActiveTab(true);
}

function renderTabs() {
  document.getElementById("tabBar").innerHTML = state.openTabs
    .map((id) => `<div class="tab ${id === state.activeTab ? "active" : ""}" onclick="openTab('${id}')">
      <span>${(TAB_META[id] || { title: id }).title}</span>
      <span class="tab-x" onclick="closeTab('${id}', event)">&times;</span>
    </div>`)
    .join("");
}

function setFb1View(mode) {
  state.fb1View = mode;
  mountActiveTab(true);
}

/* ---------------- COMMANDS ---------------- */

async function sendCmd(cmd, value) {
  const body = value !== undefined ? { cmd, value } : { cmd };
  const res = await fetch(api("/api/command"), { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  const d = await res.json();
  logMsg(d.ok ? d.message : `Blocked: ${d.error}`);
  poll();
}

async function setForce(target, index, bit, forced, value) {
  const res = await fetch(api("/api/forces"), {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ target, index, bit, forced, value }),
  });
  const d = await res.json();
  logMsg(d.ok ? d.message : d.error);
  poll();
}

async function clearForces() {
  const res = await fetch(api("/api/forces"), { method: "POST", headers: { "Content-Type": "application/json" }, body: '{"clear_all":true}' });
  const d = await res.json();
  logMsg(d.message);
  poll();
}

async function verifyTwin() {
  openDrawerTab("console");
  logMsg("Compiling & running Digital Twin safety verification...");
  const res = await fetch(api("/api/verify"), { method: "POST", body: '{"scenario":"all"}' });
  const d = await res.json();
  if (d.passed) logMsg(`PASS: 0 errors — ${d.virtual_cycles_executed} virtual cycles verified in ${d.wall_time_ms} ms`);
  else logMsg(`FAIL: ${d.error}`);
}

async function downloadToPlc() {
  openDrawerTab("console");
  if (state.hwDirty && state.hw) {
    const ok = await downloadHardwareConfig(true);
    if (!ok) return;
  }
  const res = await fetch(api("/api/project/download"), { method: "POST", body: "{}" });
  const d = await res.json();
  logMsg(d.ok ? d.message : `Download blocked: ${d.error}`);
  poll();
}

async function uploadFromPlc() {
  openDrawerTab("console");
  logMsg("Uploading active project bundle from PLC...");
  const res = await fetch(api("/api/plc/upload"));
  const d = await res.json();
  if (!d.ok) { logMsg(`Upload failed: ${d.error || "unknown"}`); return; }
  if (d.files) {
    Object.keys(d.files).forEach((name) => { state.files[name] = d.files[name]; });
  }
  await reloadHardwareConfig();
  logMsg(`Uploaded '${d.plc_name}' rev #${d.program_rev} (CRC ${d.program_crc}, parts=${d.retain ? d.retain.total_parts : 0})`);
  if (TAB_META[state.activeTab] && TAB_META[state.activeTab].file) mountActiveTab(true);
  poll();
}

async function downloadHardwareConfig(quiet = false) {
  if (!state.hw) return false;
  const res = await fetch(api("/api/hardware"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ plc: state.hw.plc, slots: state.hw.slots }),
  });
  const d = await res.json();
  if (d.ok) {
    state.hw = d.hardware;
    state.hwDirty = false;
    logMsg(d.message);
    try {
      const fR = await fetch(api("/api/project/files"));
      ((await fR.json()).files || []).forEach((f) => { state.files[f.name] = f.content; });
    } catch (_) {}
    if (!quiet) mountActiveTab(true);
    poll();
    return true;
  }
  logMsg(`Hardware error: ${d.error}`);
  return false;
}

async function reloadHardwareConfig() {
  try {
    const r = await fetch(api("/api/hardware"));
    state.hw = await r.json();
    state.hwDirty = false;
    if (state.selectedSlot >= state.hw.slots.length) state.selectedSlot = 0;
    logMsg("Reloaded hardware configuration from project/machine.toml");
    mountActiveTab(true);
  } catch (_) {}
}

function updatePlcField(field, val) {
  if (!state.hw) return;
  state.hw.plc[field] = val;
  state.hwDirty = true;
  setHwDirtyUi();
}

function updateSlotField(field, val) {
  if (!state.hw || !state.hw.slots[state.selectedSlot]) return;
  state.hw.slots[state.selectedSlot][field] = val;
  state.hwDirty = true;
  setHwDirtyUi();
  if (field === "module" || field === "part_number" || field === "address_range") {
    const idx = state.selectedSlot;
    setText(`slot-mod-${idx}`, state.hw.slots[idx].module || "(unnamed)");
    setText(`slot-part-${idx}`, state.hw.slots[idx].part_number);
    setText(`slot-addr-${idx}`, state.hw.slots[idx].address_range);
  }
}

function setHwDirtyUi() {
  const b = document.getElementById("hwDirtyBadge");
  if (b) b.style.display = state.hwDirty ? "inline-block" : "none";
}

function addCatalogModule(catIdx) {
  if (!state.hw || !state.hw.catalog || !state.hw.catalog[catIdx]) return;
  const item = state.hw.catalog[catIdx];
  const nextSlot = state.hw.slots.length;
  let addr = item.default_addr || "";
  if (item.module.startsWith("CiA402")) {
    const axisCount = state.hw.slots.filter((s) => s.role.toLowerCase().includes("axis")).length;
    addr = `EtherCAT.Slave${nextSlot}`;
    state.hw.slots.push({
      slot: nextSlot,
      module: `CiA402-Axis${axisCount}`,
      part_number: item.part_number,
      role: `Motion Axis ${axisCount}`,
      address_range: addr,
      description: item.description,
    });
  } else {
    state.hw.slots.push({
      slot: nextSlot,
      module: item.module,
      part_number: item.part_number,
      role: item.role,
      address_range: addr,
      description: item.description,
    });
  }
  state.selectedSlot = nextSlot;
  state.hwDirty = true;
  logMsg(`Added ${state.hw.slots[nextSlot].module} to Slot ${nextSlot} (click Download to save to machine.toml)`);
  mountActiveTab(true);
}

function moveSelectedSlot(delta) {
  if (!state.hw) return;
  const i = state.selectedSlot;
  const j = i + delta;
  if (i <= 0 || j <= 0 || j >= state.hw.slots.length) return;
  const arr = state.hw.slots;
  [arr[i], arr[j]] = [arr[j], arr[i]];
  arr.forEach((s, idx) => { s.slot = idx; });
  state.selectedSlot = j;
  state.hwDirty = true;
  mountActiveTab(true);
}

function removeSelectedSlot() {
  if (!state.hw || state.selectedSlot <= 0) return;
  const removed = state.hw.slots.splice(state.selectedSlot, 1)[0];
  state.hw.slots.forEach((s, idx) => { s.slot = idx; });
  state.selectedSlot = Math.min(state.selectedSlot, state.hw.slots.length - 1);
  state.hwDirty = true;
  logMsg(`Removed ${removed.module} from rack (click Download to save to machine.toml)`);
  mountActiveTab(true);
}

async function saveActiveFile() {
  const m = TAB_META[state.activeTab];
  if (!m || !m.file) return;
  const ta = document.getElementById("fileEditorTa");
  if (!ta) return;
  const res = await fetch(api("/api/project/files"), {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: m.file, content: ta.value }),
  });
  const d = await res.json();
  if (d.ok) {
    state.files[m.file] = ta.value;
    logMsg(d.message);
    if (m.file === "machine.toml") await reloadHardwareConfig();
  } else logMsg(d.error);
}

async function addTag() {
  const name = document.getElementById("ntName").value.trim();
  const address = document.getElementById("ntAddr").value.trim();
  const type = document.getElementById("ntType").value;
  const comment = document.getElementById("ntCmt").value.trim();
  if (!name || !address) return;
  const res = await fetch(api("/api/project/tags"), {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, address, type, safety: false, comment }),
  });
  const d = await res.json();
  if (d.ok) {
    state.tags.push({ name, address, type, direction: address.startsWith("%I") ? "input" : "output", safety_critical: false, description: comment });
    logMsg(d.message);
    mountActiveTab(true);
  }
}

/* ==========================================================================
   STATIC TAB MOUNTING (RUNS ONCE PER TAB SWITCH — NEVER ON 250ms POLL!)
   ========================================================================== */

function mountActiveTab(force = false) {
  const key = state.activeTab + ":" + state.fb1View + ":" + state.selectedSlot;
  if (!force && state.builtTabKey === key) return;
  state.builtTabKey = key;

  const host = document.getElementById("workspace");
  host.classList.toggle("workspace-flush", state.activeTab === "device-config");
  setText("edTitle", (TAB_META[state.activeTab] || { title: state.activeTab }).title);

  const meta = TAB_META[state.activeTab];
  if (meta && meta.file) {
    host.innerHTML = `
      <div class="ws-head">
        <h2>project/${meta.file}</h2>
        <button class="sbtn" onclick="saveActiveFile()">Save (Ctrl+S)</button>
      </div>
      <textarea id="fileEditorTa" class="code-ta" spellcheck="false"></textarea>`;
    document.getElementById("fileEditorTa").value = state.files[meta.file] || "";
    return;
  }

  switch (state.activeTab) {
    case "fb1": mountFb1(host); break;
    case "ob1": mountOb1(host); break;
    case "fb2": mountFb2(host); break;
    case "db1": mountDb1(host); break;
    case "device-config": mountDeviceConfig(host); break;
    case "plc-tags": mountPlcTags(host); break;
    case "watch-table": mountWatchTable(host); break;
    case "axis0": mountAxis(host, 0); break;
    case "axis1": mountAxis(host, 1); break;
    case "trace-1khz": mountTrace(host); break;
    case "online-diag": mountOnlineDiag(host); break;
  }
  patchActiveTab();
}

function mountFb1(host) {
  const header = `
    <div class="ws-head">
      <h2>Packaging_Cell [FB1] &mdash; <span id="fb1StepTitle" class="muted">--</span></h2>
      <div class="seg">
        <button class="${state.fb1View === "scl" ? "active" : ""}" onclick="setFb1View('scl')">SCL (Structured Text)</button>
        <button class="${state.fb1View === "lad" ? "active" : ""}" onclick="setFb1View('lad')">LAD (Ladder Diagram)</button>
      </div>
    </div>`;

  if (state.fb1View === "scl") {
    const lines = [
      { r: true, c: `<span class="cmt">// REGION 1: Safety Interlock (SR-01 — checked every 1 ms)</span>`, m: "" },
      { c: `<span class="kw">IF NOT</span> "Safety.EStopHealthy" <span class="kw">THEN</span>`, mid: "m-estop" },
      { c: `    #State := FAULT;  #FaultCode := 16#E500;`, mid: "m-fault" },
      { c: `    "Heater.PowerCV" := 0.0;`, mid: "m-hcv" },
      { c: `<span class="kw">END_IF</span>;`, m: "" },
      { r: true, c: `<span class="cmt">// REGION 2: Main Machine Sequence</span>`, m: "" },
      { c: `<span class="kw">CASE</span> #State <span class="kw">OF</span>`, mid: "m-state" },
      { step: 0, c: `    <span class="kw">0:</span> <span class="cmt">// IDLE — waiting for START command</span>`, mid: "m-s0" },
      { step: 0, c: `        <span class="kw">IF</span> "Operator.StartBtn" <span class="kw">AND</span> "Safety.EStopHealthy" <span class="kw">THEN</span>`, m: "" },
      { step: 0, c: `            #State := HOMING;`, m: "" },
      { step: 0, c: `        <span class="kw">END_IF</span>;`, m: "" },
      { step: 1, c: `    <span class="kw">1:</span> <span class="cmt">// HOMING — power on both servo axes and home to 0</span>`, mid: "m-s1" },
      { step: 1, c: `        MC_Power(Axis0, Axis1);  MC_Home(Position := 0);`, m: "" },
      { step: 2, c: `    <span class="kw">2:</span> <span class="cmt">// INDEX_CONVEYOR — advance conveyor by 40,000 counts</span>`, mid: "m-s2" },
      { step: 2, c: `        MC_MoveAbsolute(Axis := Axis0, Position := +40000);`, mid: "m-ax0" },
      { step: 2, c: `        <span class="kw">IF</span> Axis0.InPosition <span class="kw">AND</span> Axis0.Standstill <span class="kw">THEN</span>`, mid: "m-ax0v" },
      { step: 2, c: `            #Step := PRESS_DOWN;`, m: "" },
      { step: 2, c: `        <span class="kw">END_IF</span>;`, m: "" },
      { step: 3, c: `    <span class="kw">3:</span> <span class="cmt">// PRESS_DOWN — clamp product and lower sealing bar</span>`, mid: "m-s3" },
      { step: 3, c: `        "Press.ClampSolenoid" := TRUE;`, mid: "m-clamp" },
      { step: 3, c: `        MC_MoveAbsolute(Axis := Axis1, Position := 20000);`, mid: "m-ax1" },
      { step: 4, c: `    <span class="kw">4:</span> <span class="cmt">// PRESS_DWELL — hold sealing bar for 200 ms</span>`, mid: "m-s4" },
      { step: 4, c: `        TON_SealDwell(IN := TRUE, PT := T#200ms);`, mid: "m-dwell" },
      { step: 5, c: `    <span class="kw">5:</span> <span class="cmt">// PRESS_UP — retract sealing bar and count +1 part</span>`, mid: "m-s5" },
      { step: 5, c: `        MC_MoveAbsolute(Axis := Axis1, Position := 0);`, mid: "m-parts" },
      { c: `<span class="kw">END_CASE</span>;`, m: "" },
    ];

    host.innerHTML = `${header}
      <div class="scl-wrap">
        <div class="scl-header"><div>#</div><div>SCL Program Code (FB1)</div><div>Online Value (Live)</div></div>
        ${lines.map((l, idx) => `
          <div class="scl-row ${l.r ? "region-row" : ""}" ${l.step !== undefined ? `data-step="${l.step}"` : ""}>
            <div class="scl-ln">${String(idx + 1).padStart(2, "0")}</div>
            <div class="scl-code">${l.c}</div>
            <div class="scl-mon" ${l.mid ? `id="${l.mid}"` : ""}>${l.m || ""}</div>
          </div>`).join("")}
      </div>`;
  } else {
    const svgNO = `<svg class="l-svg" id="ID" viewBox="0 0 54 26"><line x1="0" y1="13" x2="20" y2="13"/><line x1="20" y1="3" x2="20" y2="23"/><line x1="34" y1="3" x2="34" y2="23"/><line x1="34" y1="13" x2="54" y2="13"/></svg>`;
    const svgCoil = `<svg class="l-svg" id="ID" viewBox="0 0 54 26"><line x1="0" y1="13" x2="14" y2="13"/><path d="M20 3 C13 8, 13 18, 20 23"/><path d="M34 3 C41 8, 41 18, 34 23"/><line x1="40" y1="13" x2="54" y2="13"/></svg>`;

    host.innerHTML = `${header}
      <div class="lad-net">
        <div class="lad-title"><span>Network 1: Safety Interlock &amp; Machine Run Output</span><span class="muted">SR-01</span></div>
        <div id="ladNet1" class="lad-body">
          <div id="w1a" class="l-wire"></div>
          <div class="l-elem"><div class="l-name">Safety.EStopHealthy</div>${svgNO.replace("ID", "c-estop")}<div class="l-addr">%IX0.0</div></div>
          <div id="w1b" class="l-wire"></div>
          <div class="l-elem"><div class="l-name">AutoCycle.Running</div>${svgNO.replace("ID", "c-run")}<div class="l-addr">FB1.Run</div></div>
          <div id="w1c" class="l-wire grow"></div>
          <div class="l-elem"><div class="l-name">StackLight.RunGreen</div>${svgCoil.replace("ID", "q-run")}<div class="l-addr">%QX0.0</div></div>
        </div>
      </div>

      <div class="lad-net">
        <div class="lad-title"><span>Network 2: Conveyor Indexing (Axis 0 — S-Curve CSP)</span><span class="muted">STEP 2</span></div>
        <div id="ladNet2" class="lad-body">
          <div id="w2a" class="l-wire"></div>
          <div class="l-elem"><div class="l-name">Step.INDEX</div>${svgNO.replace("ID", "c-idx")}<div class="l-addr">STEP 2</div></div>
          <div id="w2b" class="l-wire"></div>
          <div id="fb-ax0" class="l-fb">
            <div class="l-fb-h">MC_MoveAbsolute [Axis0]</div>
            <div class="l-fb-b">
              <div class="l-fb-line"><span>Position</span><span id="l-ax0p">0 cts</span></div>
              <div class="l-fb-line"><span>Velocity</span><span id="l-ax0v">0 cts/s</span></div>
              <div class="l-fb-line"><span>FollowErr</span><span id="l-ax0e">0 cts</span></div>
            </div>
          </div>
          <div id="w2c" class="l-wire grow"></div>
          <div class="l-elem"><div class="l-name">Axis0.Powered</div>${svgCoil.replace("ID", "q-ax0")}<div class="l-addr">0x6041.OP</div></div>
        </div>
      </div>

      <div class="lad-net">
        <div class="lad-title"><span>Network 3: Sealing Press &amp; Mechanical Interlock</span><span class="muted">SR-02</span></div>
        <div id="ladNet3" class="lad-body">
          <div id="w3a" class="l-wire"></div>
          <div class="l-elem"><div class="l-name">Axis0.Standstill</div>${svgNO.replace("ID", "c-still")}<div class="l-addr">|Vel| &lt; 1000</div></div>
          <div id="w3b" class="l-wire"></div>
          <div id="fb-ax1" class="l-fb">
            <div class="l-fb-h">MC_MoveAbs [Axis1] + TON</div>
            <div class="l-fb-b">
              <div class="l-fb-line"><span>Stroke</span><span id="l-ax1p">0 / 20000</span></div>
              <div class="l-fb-line"><span>Dwell ET</span><span id="l-dwell">0 / 200 ms</span></div>
              <div class="l-fb-line"><span>Parts</span><span id="l-parts">0</span></div>
            </div>
          </div>
          <div id="w3c" class="l-wire grow"></div>
          <div class="l-elem"><div class="l-name">Press.ClampSolenoid</div>${svgCoil.replace("ID", "q-clamp")}<div class="l-addr">%QX0.2</div></div>
        </div>
      </div>`;
  }
}

function mountOb1(host) {
  host.innerHTML = `
    <div class="ws-head"><h2>Main [OB1] &mdash; 1 ms Deterministic Cyclic Organization Block</h2></div>
    <div class="scl-wrap">
      <div class="scl-header"><div>#</div><div>OB1 Cyclic Execution Order</div><div>Status</div></div>
      <div class="scl-row"><div class="scl-ln">01</div><div class="scl-code">Fieldbus.ReadInputs(ProcessImage);</div><div class="scl-mon v-true">OK</div></div>
      <div class="scl-row"><div class="scl-ln">02</div><div class="scl-code">ForceTable.ApplyInputs(ProcessImage);</div><div class="scl-mon" id="ob1-frc">0 forces</div></div>
      <div class="scl-row"><div class="scl-ln">03</div><div class="scl-code"><span class="kw">CALL</span> "Packaging_Cell" [FB1];</div><div class="scl-mon" id="ob1-st">--</div></div>
      <div class="scl-row"><div class="scl-ln">04</div><div class="scl-code"><span class="kw">CALL</span> "Heater_PID" [FB2];</div><div class="scl-mon" id="ob1-pid">--</div></div>
      <div class="scl-row"><div class="scl-ln">05</div><div class="scl-code">ForceTable.ApplyOutputs();  Fieldbus.WriteOutputs();</div><div class="scl-mon v-true">OK</div></div>
      <div class="scl-row"><div class="scl-ln">06</div><div class="scl-code">Watchdog.Kick();  Trace_1kHz.Record();</div><div class="scl-mon" id="ob1-ex">-- us</div></div>
    </div>`;
}

function mountFb2(host) {
  host.innerHTML = `
    <div class="ws-head">
      <h2>Heater_PID [FB2]</h2>
      <div>
        <span class="muted">Setpoint (&deg;C):</span>
        <input id="fb2SpIn" class="in-sm" style="width:76px;" type="number" min="0" max="180" value="85" />
        <button class="sbtn" onclick="sendCmd('set_heater_setpoint', parseFloat(document.getElementById('fb2SpIn').value))">Apply</button>
      </div>
    </div>
    <div class="kpi-row">
      <div class="kpi"><div class="kl">Actual Temp (PV)</div><div class="kv" id="k-pv">--</div></div>
      <div class="kpi"><div class="kl">Setpoint (SP)</div><div class="kv" id="k-sp">--</div></div>
      <div class="kpi"><div class="kl">SSR Output (CV)</div><div class="kv" id="k-cv">--</div></div>
      <div class="kpi"><div class="kl">Tuning</div><div class="kv" style="font-size:13px;">Kp 4.0 / Ki 0.45</div></div>
    </div>`;
}

function mountDb1(host) {
  host.innerHTML = `
    <div class="ws-head"><h2>Retain_Data [DB1] &mdash; CRC32 Retentive Variables</h2></div>
    <table class="t-grid">
      <thead><tr><th>Name</th><th>Address</th><th>Type</th><th>Retain</th><th>Monitor Value</th><th>Modify</th></tr></thead>
      <tbody>
        <tr><td><strong>TotalPartsProduced</strong></td><td class="mono">%MR0</td><td class="mono">ULINT</td><td><span class="pill on">RETAIN</span></td><td class="mono" id="db-parts">--</td><td class="muted">read-only</td></tr>
        <tr><td><strong>TotalRuntimeCycles</strong></td><td class="mono">%MR8</td><td class="mono">ULINT</td><td><span class="pill on">RETAIN</span></td><td class="mono" id="db-cyc">--</td><td class="muted">read-only</td></tr>
        <tr><td><strong>HeaterSetpointC</strong></td><td class="mono">%MR16</td><td class="mono">LREAL</td><td><span class="pill on">RETAIN</span></td><td class="mono" id="db-sp">--</td>
          <td><input id="dbSpIn" class="in-sm" style="width:72px;" type="number" min="0" max="180" value="85" /> <button class="sbtn" onclick="sendCmd('set_heater_setpoint', parseFloat(document.getElementById('dbSpIn').value))">Modify</button></td>
        </tr>
      </tbody>
    </table>`;
}

function escAttr(s) {
  return String(s == null ? "" : s).replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
}

function renderCatalogRows() {
  const el = document.getElementById("hwCatList");
  if (!el || !state.hw) return;
  const q = state.catFilter.toLowerCase();
  const cat = (state.hw.catalog || []).map((c, idx) => ({ ...c, idx }))
    .filter((c) => !q || c.module.toLowerCase().includes(q) || c.part_number.toLowerCase().includes(q) || c.category.toLowerCase().includes(q));
  el.innerHTML = cat.map((c) => `<div class="cat-item">
    <div>
      <div><strong>${escAttr(c.module)}</strong> <span class="muted">&mdash; ${escAttr(c.part_number)}</span></div>
      <div class="cat-meta">${escAttr(c.category)} &middot; <span class="mono">${escAttr(c.default_addr)}</span></div>
    </div>
    <button class="sbtn" onclick="addCatalogModule(${c.idx})">+ Add</button>
  </div>`).join("");
}

function initHwSplitters() {
  const props = document.getElementById("hwPropsPane");
  const cat = document.getElementById("hwCatPane");
  const splitH = document.getElementById("hwSplitH");
  const splitV = document.getElementById("hwSplitV");
  const drag = (el, fn) => {
    if (!el) return;
    el.addEventListener("mousedown", (e) => {
      e.preventDefault();
      const mv = (ev) => fn(ev);
      const up = () => { window.removeEventListener("mousemove", mv); window.removeEventListener("mouseup", up); };
      window.addEventListener("mousemove", mv);
      window.addEventListener("mouseup", up);
    });
  };
  drag(splitH, (ev) => {
    if (!props || state.hwPropsCollapsed) return;
    const rect = props.parentElement.getBoundingClientRect();
    props.style.height = Math.min(Math.max(rect.bottom - ev.clientY, 120), Math.max(220, rect.height - 180)) + "px";
  });
  drag(splitV, (ev) => {
    if (!cat || state.hwCatCollapsed) return;
    const rect = cat.parentElement.getBoundingClientRect();
    cat.style.width = Math.min(Math.max(rect.right - ev.clientX, 210), 440) + "px";
  });
}

function toggleHwProps() {
  state.hwPropsCollapsed = !state.hwPropsCollapsed;
  const p = document.getElementById("hwPropsPane");
  if (p) p.classList.toggle("collapsed", state.hwPropsCollapsed);
  const b = document.getElementById("hwPropsBtn");
  if (b) b.textContent = state.hwPropsCollapsed ? "\u25B2" : "\u25BC";
}

function toggleHwCat() {
  state.hwCatCollapsed = !state.hwCatCollapsed;
  const p = document.getElementById("hwCatPane");
  if (p) p.classList.toggle("collapsed", state.hwCatCollapsed);
  const b = document.getElementById("hwCatBtn");
  if (b) b.textContent = state.hwCatCollapsed ? "\u00AB" : "\u00BB";
}

function mountDeviceConfig(host) {
  if (!state.hw) {
    host.innerHTML = `<div class="hw-center"><div class="hw-canvas"><div class="ws-head"><h2>Device configuration &mdash; DIN-Rail Rack</h2></div><p class="muted">Loading project/machine.toml...</p></div></div>`;
    return;
  }
  const plc = state.hw.plc;
  const rack = state.hw.slots || [];
  if (state.selectedSlot >= rack.length) state.selectedSlot = 0;
  const sel = rack[state.selectedSlot] || rack[0];
  const q = state.catFilter.toLowerCase();
  const cat = (state.hw.catalog || []).map((c, idx) => ({ ...c, idx }))
    .filter((c) => !q || c.module.toLowerCase().includes(q) || c.part_number.toLowerCase().includes(q) || c.category.toLowerCase().includes(q));

  host.innerHTML = `
    <div class="hw-center">
      <div class="hw-canvas">
        <div class="ws-head">
          <div style="display:flex; align-items:center; gap:10px;">
            <h2>Device configuration &mdash; DIN-Rail Rack</h2>
            <span id="hwDirtyBadge" class="pill warn" style="display:${state.hwDirty ? "inline-block" : "none"};">Unsaved changes</span>
          </div>
          <div style="display:flex; gap:6px;">
            <button class="sbtn sbtn-primary" onclick="downloadHardwareConfig()">Download to PLC (Save)</button>
            <button class="sbtn" onclick="reloadHardwareConfig()">Reload</button>
            <button class="sbtn" onclick="openTab('file-machine')">View machine.toml</button>
          </div>
        </div>
        <div class="din-wrap">
          <div class="din-bar"></div>
          <div class="din-slots">
            ${rack.map((m, i) => `<div class="slot-card ${i === 0 ? "slot-cpu" : ""} ${i === state.selectedSlot ? "sel" : ""}" onclick="state.selectedSlot=${i}; mountActiveTab(true);">
              <div style="display:flex; justify-content:space-between; font-size:10.5px;" class="muted"><span>Slot ${i}</span><i id="slot-led-${i}" class="led green"></i></div>
              <div>
                <div id="slot-mod-${i}" style="font-weight:700; margin-top:4px;">${escAttr(m.module)}</div>
                <div id="slot-part-${i}" style="font-size:11px;" class="muted">${escAttr(m.part_number)}</div>
              </div>
              <div id="slot-addr-${i}" class="mono" style="font-size:10.5px; color:var(--tia-blue); white-space:nowrap; overflow:hidden; text-overflow:ellipsis;">${escAttr(m.address_range || m.role)}</div>
            </div>`).join("")}
          </div>
        </div>
      </div>

      <div id="hwSplitH" class="split-h"></div>

      <section id="hwPropsPane" class="hw-props-pane ${state.hwPropsCollapsed ? "collapsed" : ""}">
        <div class="hw-pane-head">
          <div style="display:flex; align-items:center; gap:12px;">
            <span class="hw-pane-tab">Properties</span>
            <span class="muted" style="font-weight:500;">Slot ${state.selectedSlot}: ${sel ? escAttr(sel.module) : ""} &mdash; ${state.selectedSlot === 0 ? "CPU & Fieldbus" : "I/O / Drive Module"}</span>
          </div>
          <button id="hwPropsBtn" class="drawer-toggle" title="Collapse/Expand Properties" onclick="toggleHwProps()">${state.hwPropsCollapsed ? "\u25B2" : "\u25BC"}</button>
        </div>
        <div class="hw-pane-body">
          ${state.selectedSlot === 0 ? `
            <div class="hw-form">
              <label>PLC Name</label><input class="in-sm" value="${escAttr(plc.name)}" oninput="updatePlcField('name', this.value)" />
              <label>Controller Model</label><input class="in-sm" value="${escAttr(plc.model)}" oninput="updatePlcField('model', this.value)" />
              <label>Scan Cycle (us)</label><input class="in-sm mono" type="number" min="250" max="100000" step="250" value="${plc.scan_period_us}" oninput="updatePlcField('scan_period_us', parseInt(this.value,10)||1000)" />
              <label>Fieldbus</label>
              <select class="in-sm" onchange="updatePlcField('fieldbus', this.value)">
                <option value="ethercat" ${plc.fieldbus === "ethercat" ? "selected" : ""}>EtherCAT (CoE / CiA 402)</option>
                <option value="modbus_tcp" ${plc.fieldbus === "modbus_tcp" ? "selected" : ""}>Modbus TCP</option>
                <option value="sim" ${plc.fieldbus === "sim" ? "selected" : ""}>Simulation (Digital Twin)</option>
              </select>
              <label>NIC Interface</label><input class="in-sm mono" value="${escAttr(plc.interface)}" oninput="updatePlcField('interface', this.value)" />
              <label>DC SYNC0 Clock</label>
              <label style="display:flex; align-items:center; gap:6px; color:var(--text); font-weight:400;">
                <input type="checkbox" ${plc.dc_sync0 ? "checked" : ""} onchange="updatePlcField('dc_sync0', this.checked)" /> Enable Distributed Clocks sync
              </label>
              <label>Slot 0 Description</label><input class="in-sm" value="${escAttr(sel ? sel.description : "")}" oninput="updateSlotField('description', this.value)" />
            </div>
          ` : `
            <div class="hw-form">
              <label>Module Name</label><input class="in-sm" value="${escAttr(sel.module)}" oninput="updateSlotField('module', this.value)" />
              <label>Part Number</label><input class="in-sm" value="${escAttr(sel.part_number)}" oninput="updateSlotField('part_number', this.value)" />
              <label>Role</label><input class="in-sm" value="${escAttr(sel.role)}" oninput="updateSlotField('role', this.value)" />
              <label>Address Range</label><input class="in-sm mono" value="${escAttr(sel.address_range)}" oninput="updateSlotField('address_range', this.value)" />
              <label>Description</label><input class="in-sm" value="${escAttr(sel.description)}" oninput="updateSlotField('description', this.value)" />
            </div>
            <div class="hw-actions">
              <button class="sbtn" ${state.selectedSlot <= 1 ? "disabled" : ""} onclick="moveSelectedSlot(-1)">&larr; Move Left</button>
              <button class="sbtn" ${state.selectedSlot >= rack.length - 1 ? "disabled" : ""} onclick="moveSelectedSlot(1)">Move Right &rarr;</button>
              <button class="sbtn sbtn-red" style="margin-left:auto;" onclick="removeSelectedSlot()">Remove Module</button>
            </div>
          `}
        </div>
      </section>
    </div>

    <div id="hwSplitV" class="split-v"></div>

    <aside id="hwCatPane" class="hw-catalog-pane ${state.hwCatCollapsed ? "collapsed" : ""}">
      <div class="hw-pane-head">
        <span class="hw-pane-title">Hardware catalog</span>
        <button id="hwCatBtn" class="drawer-toggle" title="Collapse/Expand Hardware Catalog" onclick="toggleHwCat()">${state.hwCatCollapsed ? "\u00AB" : "\u00BB"}</button>
        <span class="hw-cat-vlabel" onclick="toggleHwCat()">Hardware catalog</span>
      </div>
      <div class="hw-cat-search">
        <input class="in-sm" placeholder="Filter modules..." value="${escAttr(state.catFilter)}" oninput="state.catFilter=this.value; renderCatalogRows();" />
      </div>
      <div id="hwCatList" class="cat-list">
        ${cat.map((c) => `<div class="cat-item">
          <div>
            <div><strong>${escAttr(c.module)}</strong> <span class="muted">&mdash; ${escAttr(c.part_number)}</span></div>
            <div class="cat-meta">${escAttr(c.category)} &middot; <span class="mono">${escAttr(c.default_addr)}</span></div>
          </div>
          <button class="sbtn" onclick="addCatalogModule(${c.idx})">+ Add</button>
        </div>`).join("")}
      </div>
    </aside>`;
  initHwSplitters();
}

function mountPlcTags(host) {
  const q = state.tagFilter.toLowerCase();
  const rows = state.tags.filter((t) => !q || t.name.toLowerCase().includes(q) || t.address.toLowerCase().includes(q));
  host.innerHTML = `
    <div class="ws-head">
      <h2>Default tag table (project/tags.toml)</h2>
      <input class="in-sm" style="width:200px;" placeholder="Filter tags..." value="${state.tagFilter}" oninput="state.tagFilter=this.value; mountActiveTab(true);" />
    </div>
    <div style="display:flex; gap:6px; margin-bottom:10px; flex-wrap:wrap;">
      <input id="ntName" class="in-sm" placeholder="New tag name" style="width:160px;" />
      <input id="ntAddr" class="in-sm mono" placeholder="%IX1.0" style="width:80px;" />
      <select id="ntType" class="in-sm"><option>BOOL</option><option>INT</option><option>REAL</option></select>
      <input id="ntCmt" class="in-sm" placeholder="Comment" style="flex:1; min-width:140px;" />
      <button class="sbtn" onclick="addTag()">+ Add Tag</button>
    </div>
    <table class="t-grid">
      <thead><tr><th>Name</th><th>Address</th><th>Data type</th><th>Safety</th><th>Comment</th></tr></thead>
      <tbody>
        ${rows.map((t) => `<tr><td><strong>${t.name}</strong></td><td class="mono">${t.address}</td><td class="mono">${t.type}</td><td>${t.safety_critical ? '<span class="pill warn">SAFETY</span>' : 'std'}</td><td class="muted">${t.description}</td></tr>`).join("")}
      </tbody>
    </table>`;
}

function mountWatchTable(host) {
  const rows = [
    ["Safety.EStopHealthy", "%IX0.0", "di", 0], ["Operator.StartBtn", "%IX0.1", "di", 1],
    ["Operator.StopBtn", "%IX0.2", "di", 2], ["Operator.ResetBtn", "%IX0.3", "di", 3],
    ["Conveyor.HomeSensor", "%IX0.4", "di", 4], ["Press.UpperLimitSensor", "%IX0.5", "di", 5],
    ["Conveyor.PartPresentEye", "%IX0.6", "di", 6], ["System.PowerGood24V", "%IX0.7", "di", 7],
    ["StackLight.RunGreen", "%QX0.0", "dq", 0], ["StackLight.FaultRed", "%QX0.1", "dq", 1],
    ["Press.ClampSolenoid", "%QX0.2", "dq", 2], ["Spare.DO3", "%QX0.3", "dq", 3],
  ];
  host.innerHTML = `
    <div class="ws-head">
      <h2>Watch table_1</h2>
      <button class="sbtn sbtn-amber" onclick="clearForces()">Unforce All (<span id="wt-fc">0</span> active)</button>
    </div>
    <table class="t-grid">
      <thead><tr><th>Name</th><th>Address</th><th>Monitor value</th><th>Force status</th><th>Action</th></tr></thead>
      <tbody>
        ${rows.map(([n, a, tgt, b]) => `<tr>
          <td><strong>${n}</strong></td>
          <td class="mono">${a}</td>
          <td><span id="wt-v-${tgt}-${b}" class="pill">--</span></td>
          <td><span id="wt-f-${tgt}-${b}" class="muted">Normal</span></td>
          <td>
            <button class="sbtn" onclick="setForce('${tgt}',0,${b},true,1)">Force 1</button>
            <button class="sbtn" onclick="setForce('${tgt}',0,${b},true,0)">Force 0</button>
            <button class="sbtn" onclick="setForce('${tgt}',0,${b},false,0)">Release</button>
          </td>
        </tr>`).join("")}
      </tbody>
    </table>`;
}

function mountAxis(host, idx) {
  host.innerHTML = `
    <div class="ws-head">
      <h2>${idx === 0 ? "Axis0_Conveyor" : "Axis1_SealingPress"} &mdash; Technology Object (CiA 402 CSP)</h2>
      <span id="ax-st" class="pill">--</span>
    </div>
    <div class="kpi-row">
      <div class="kpi"><div class="kl">Actual Position</div><div class="kv" id="ax-pos">--</div></div>
      <div class="kpi"><div class="kl">Target Position</div><div class="kv" id="ax-tgt">--</div></div>
      <div class="kpi"><div class="kl">Actual Velocity</div><div class="kv" id="ax-vel">--</div></div>
      <div class="kpi"><div class="kl">Following Error</div><div class="kv" id="ax-err">--</div></div>
    </div>`;
}

function mountTrace(host) {
  host.innerHTML = `
    <div class="ws-head">
      <h2>Trace_1kHz &mdash; Black-Box Oscilloscope</h2>
      <div style="display:flex; gap:8px; align-items:center;">
        <span id="tr-badge" class="pill on">LIVE 1 kHz</span>
        <button class="sbtn" onclick="sendCmd('rearm_trace')">Re-Arm</button>
        <a class="sbtn" href="${api("/api/trace.csv")}" style="text-decoration:none;">Export CSV</a>
      </div>
    </div>
    <canvas id="traceCanvas" class="scope"></canvas>
    <div style="margin-top:8px; font-size:12px;" class="muted">
      <strong style="color:#006494;">&mdash;</strong> Axis 0 Velocity &nbsp;&nbsp; <strong style="color:#00994d;">&mdash;</strong> Axis 1 Press Stroke &nbsp;&nbsp; <strong style="color:#c62828;">|</strong> Fault Trigger
    </div>`;
}

function mountOnlineDiag(host) {
  host.innerHTML = `
    <div class="ws-head"><h2>Online &amp; diagnostics</h2><span id="od-title" class="pill">--</span></div>
    <div class="kpi-row">
      <div class="kpi"><div class="kl">Total Cycles</div><div class="kv" id="od-cyc">--</div></div>
      <div class="kpi"><div class="kl">Avg / Max Exec</div><div class="kv" id="od-ex">--</div></div>
      <div class="kpi"><div class="kl">Avg / p99 Jitter</div><div class="kv" id="od-jit">--</div></div>
      <div class="kpi"><div class="kl">Overruns</div><div class="kv" id="od-ovr">--</div></div>
    </div>
    <div id="od-summary" class="muted"></div>`;
}

/* ==========================================================================
   IN-PLACE LIVE VALUE PATCHING (ZERO DOM REBUILD, ZERO LAYOUT SHIFT!)
   ========================================================================== */

function patchActiveTab() {
  const t = state.tel;
  const l = state.logic;
  const f = state.forces;
  const d = state.diag;
  const mon = state.online && state.monitor && t && l;

  if (state.activeTab === "fb1") {
    setText("fb1StepTitle", mon ? `${l.active_step_name} (${(l.step_elapsed_ms / 1000).toFixed(2)} s)` : "Monitor OFF");
    if (state.fb1View === "scl") {
      document.querySelectorAll(".scl-row[data-step]").forEach((row) => {
        row.classList.toggle("active-step", mon && Number(row.getAttribute("data-step")) === l.active_step_id);
      });
      if (mon) {
        setText("m-estop", t.estop_ok ? "TRUE" : "FALSE");
        setClass("m-estop", "scl-mon " + (t.estop_ok ? "v-true" : "v-fault"));
        setText("m-fault", t.fault_hex);
        setClass("m-fault", "scl-mon " + (t.fault_code ? "v-fault" : ""));
        setText("m-hcv", `${t.heater.cv_pct.toFixed(1)} %`);
        setText("m-state", t.machine_state);
        setClass("m-state", "scl-mon " + (t.machine_state === "AUTO_RUNNING" ? "v-true" : t.machine_state === "FAULT" ? "v-fault" : ""));
        setText("m-ax0", `Pos = ${t.axes[0].position} cts`);
        setClass("m-ax0", "scl-mon v-num");
        setText("m-ax0v", `Vel = ${t.axes[0].velocity} cts/s`);
        setText("m-clamp", t.io.dq0_bits[2] ? "TRUE" : "FALSE");
        setClass("m-clamp", "scl-mon " + (t.io.dq0_bits[2] ? "v-true" : ""));
        setText("m-ax1", `Pos = ${t.axes[1].position} cts`);
        setClass("m-ax1", "scl-mon v-num");
        setText("m-dwell", `ET = ${l.timer_elapsed_ms} / 200 ms`);
        setText("m-parts", `Parts = ${t.counters.total_parts}`);
        setClass("m-parts", "scl-mon v-num");
      }
    } else if (mon) {
      const estop = t.estop_ok;
      const run = t.machine_state === "AUTO_RUNNING";
      const idx = l.active_step_id === 2;
      const press = l.active_step_id >= 3 && l.active_step_id <= 5;
      const still = Math.abs(t.axes[0].velocity) < 1000;
      const clamp = t.io.dq0_bits[2];

      setClass("ladNet1", "lad-body" + (estop ? " energized" : ""));
      setClass("w1a", "l-wire" + (estop ? " on" : ""));
      setClass("c-estop", "l-svg" + (estop ? " on" : " fault"));
      setClass("w1b", "l-wire" + (estop ? " on" : ""));
      setClass("c-run", "l-svg" + (run ? " on" : ""));
      setClass("w1c", "l-wire grow" + (run ? " on" : ""));
      setClass("q-run", "l-svg" + (run ? " on" : ""));

      setClass("ladNet2", "lad-body" + (idx ? " energized" : ""));
      setClass("w2a", "l-wire" + (run ? " on" : ""));
      setClass("c-idx", "l-svg" + (idx ? " on" : ""));
      setClass("w2b", "l-wire" + (idx ? " on" : ""));
      setClass("fb-ax0", "l-fb" + (idx ? " on" : ""));
      setClass("w2c", "l-wire grow" + (idx ? " on" : ""));
      setClass("q-ax0", "l-svg" + (t.axes[0].state === "OPERATION_ENABLED" ? " on" : ""));
      setText("l-ax0p", `${t.axes[0].position} cts`);
      setText("l-ax0v", `${t.axes[0].velocity} cts/s`);
      setText("l-ax0e", `${t.axes[0].following_error} cts`);

      setClass("ladNet3", "lad-body" + (press ? " energized" : ""));
      setClass("w3a", "l-wire" + (press ? " on" : ""));
      setClass("c-still", "l-svg" + (still ? " on" : ""));
      setClass("w3b", "l-wire" + (press && still ? " on" : ""));
      setClass("fb-ax1", "l-fb" + (press ? " on" : ""));
      setClass("w3c", "l-wire grow" + (clamp ? " on" : ""));
      setClass("q-clamp", "l-svg" + (clamp ? " on" : ""));
      setText("l-ax1p", `${t.axes[1].position} / 20000`);
      setText("l-dwell", `${l.timer_elapsed_ms} / 200 ms`);
      setText("l-parts", `${t.counters.total_parts}`);
    }
  } else if (state.activeTab === "ob1" && mon) {
    setText("ob1-frc", `${t.active_forces} active`);
    setText("ob1-st", l.active_step_name);
    setText("ob1-pid", `${t.heater.pv_c.toFixed(1)} / ${t.heater.sp_c.toFixed(1)} C`);
    setText("ob1-ex", `${t.jitter.avg_exec_us} us`);
  } else if (state.activeTab === "fb2" && mon) {
    setText("k-pv", `${t.heater.pv_c.toFixed(1)} °C`);
    setText("k-sp", `${t.heater.sp_c.toFixed(1)} °C`);
    setText("k-cv", `${t.heater.cv_pct.toFixed(1)} %`);
  } else if (state.activeTab === "db1" && mon) {
    setText("db-parts", t.counters.total_parts);
    setText("db-cyc", t.counters.total_runtime_cycles);
    setText("db-sp", `${t.heater.sp_c.toFixed(1)} °C`);
  } else if (state.activeTab === "watch-table" && mon && f) {
    setText("wt-fc", f.active_count);
    for (let b = 0; b < 8; b++) {
      setText(`wt-v-di-${b}`, t.io.di0_bits[b] ? "TRUE" : "FALSE");
      setClass(`wt-v-di-${b}`, "pill " + (t.io.di0_bits[b] ? "on" : ""));
      setText(`wt-f-di-${b}`, f.di0_forced[b] ? `FORCED ${f.di0_values[b] ? 1 : 0}` : "Normal");
      setClass(`wt-f-di-${b}`, f.di0_forced[b] ? "pill warn" : "muted");
    }
    for (let b = 0; b < 4; b++) {
      setText(`wt-v-dq-${b}`, t.io.dq0_bits[b] ? "TRUE" : "FALSE");
      setClass(`wt-v-dq-${b}`, "pill " + (t.io.dq0_bits[b] ? "on" : ""));
      setText(`wt-f-dq-${b}`, f.dq0_forced[b] ? `FORCED ${f.dq0_values[b] ? 1 : 0}` : "Normal");
      setClass(`wt-f-dq-${b}`, f.dq0_forced[b] ? "pill warn" : "muted");
    }
  } else if ((state.activeTab === "axis0" || state.activeTab === "axis1") && mon) {
    const ax = t.axes[state.activeTab === "axis0" ? 0 : 1];
    setText("ax-st", ax.state);
    setClass("ax-st", "pill " + (ax.state === "OPERATION_ENABLED" ? "on" : ax.state === "FAULT" ? "err" : ""));
    setText("ax-pos", `${ax.position} cts`);
    setText("ax-tgt", `${ax.target} cts`);
    setText("ax-vel", `${ax.velocity} cts/s`);
    setText("ax-err", `${ax.following_error} cts`);
  } else if (state.activeTab === "trace-1khz" && state.trace) {
    setText("tr-badge", state.trace.frozen ? `FROZEN @ ${state.trace.trigger_cycle}` : "LIVE 1 kHz");
    setClass("tr-badge", "pill " + (state.trace.frozen ? "err" : "on"));
    drawTrace();
  } else if (state.activeTab === "online-diag" && mon && d) {
    setText("od-title", d.title);
    setClass("od-title", "pill " + (d.severity === "fault" ? "err" : "on"));
    setText("od-cyc", t.jitter.cycles);
    setText("od-ex", `${t.jitter.avg_exec_us} / ${t.jitter.max_exec_us} us`);
    setText("od-jit", `${t.jitter.avg_abs_us} / <=${t.jitter.p99_us} us`);
    setText("od-ovr", t.jitter.overruns);
    setText("od-summary", d.summary);
  }
}

function drawTrace() {
  const c = document.getElementById("traceCanvas");
  const tr = state.trace;
  if (!c || !tr || !tr.samples || tr.samples.length < 2) return;
  const r = c.getBoundingClientRect();
  if (r.width > 0 && c.width !== Math.round(r.width)) c.width = Math.round(r.width);
  c.height = 240;
  const ctx = c.getContext("2d");
  ctx.clearRect(0, 0, c.width, c.height);
  ctx.strokeStyle = "rgba(130,145,165,0.22)";
  for (let i = 1; i < 4; i++) { const y = (i / 4) * c.height; ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(c.width, y); ctx.stroke(); }
  const pts = tr.samples;
  ctx.beginPath(); ctx.strokeStyle = "#006494"; ctx.lineWidth = 2;
  pts.forEach((s, i) => { const x = (i / (pts.length - 1)) * c.width; const y = c.height - Math.min(Math.max((s.a0v + 210000) / 420000, 0.05), 0.95) * c.height; if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y); });
  ctx.stroke();
  ctx.beginPath(); ctx.strokeStyle = "#00994d"; ctx.lineWidth = 2;
  pts.forEach((s, i) => { const x = (i / (pts.length - 1)) * c.width; const y = c.height - Math.min(Math.max(s.a1p / 22000, 0.05), 0.95) * c.height; if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y); });
  ctx.stroke();
  if (tr.trigger_cycle !== null) {
    const idx = pts.findIndex((s) => s.c >= tr.trigger_cycle);
    if (idx >= 0) { const tx = (idx / (pts.length - 1)) * c.width; ctx.beginPath(); ctx.strokeStyle = "#c62828"; ctx.lineWidth = 2; ctx.moveTo(tx, 0); ctx.lineTo(tx, c.height); ctx.stroke(); }
  }
}

function renderDrawer() {
  const b = document.getElementById("drawerBody");
  if (state.drawerTab === "events") {
    b.innerHTML = `<table class="t-grid"><thead><tr><th>#</th><th>Time</th><th>Cycle</th><th>Level</th><th>Source</th><th>Message</th></tr></thead><tbody>` +
      state.events.slice(0, 20).map((e) => `<tr><td class="mono">${e.seq}</td><td class="mono">${new Date(e.unix_ms).toTimeString().slice(0, 8)}</td><td class="mono">${e.cycle}</td><td><span class="pill ${e.severity === "FAULT" ? "err" : e.severity === "WARN" ? "warn" : "on"}">${e.severity}</span></td><td class="mono">${e.source}</td><td>${e.message}</td></tr>`).join("") +
      `</tbody></table>`;
  } else if (state.drawerTab === "console") {
    b.innerHTML = `<div class="mono" style="line-height:1.6;">${state.logs.map((x) => `<div>${x}</div>`).join("")}</div>`;
  } else {
    const rules = (state.logic && state.logic.safety_rules) || [];
    b.innerHTML = `<table class="t-grid"><tbody>${rules.map((r) => `<tr><td><span class="pill warn">${r.id}</span></td><td><strong>${r.rule}</strong></td><td>${r.reaction}</td></tr>`).join("")}</tbody></table>`;
  }
}

function openPlcModal() {
  document.getElementById("modalTitle").textContent = "Target PLCs";
  document.getElementById("modalBody").innerHTML = `
    <div style="display:flex; gap:6px; margin-bottom:10px;">
      <input id="pName" class="in-sm" placeholder="PLC_2" style="flex:1;" />
      <input id="pUrl" class="in-sm" placeholder="http://192.168.1.50:8080" style="flex:1;" />
      <button class="sbtn" onclick="const n=document.getElementById('pName').value,u=document.getElementById('pUrl').value; if(n&&u){state.plcs.push({name:n,baseUrl:u}); closeModal();}">Add</button>
    </div>
    <table class="t-grid"><tbody>${state.plcs.map((p, i) => `<tr><td><strong>${p.name}</strong></td><td class="mono">${p.baseUrl || "127.0.0.1:8080"}</td><td><button class="sbtn" onclick="state.activePlcIdx=${i}; closeModal(); poll();">Select</button></td></tr>`).join("")}</tbody></table>`;
  document.getElementById("modalBg").classList.remove("hidden");
}
function closeModal() { document.getElementById("modalBg").classList.add("hidden"); }

async function loadStatic() {
  try {
    const [pR, tR, fR, hR] = await Promise.all([
      fetch(api("/api/project")),
      fetch(api("/api/tags")),
      fetch(api("/api/project/files")),
      fetch(api("/api/hardware")),
    ]);
    state.project = await pR.json();
    state.tags = (await tR.json()).tags || [];
    ((await fR.json()).files || []).forEach((f) => { state.files[f.name] = f.content; });
    state.hw = await hR.json();
    mountActiveTab(true);
  } catch (_) {}
}

async function poll() {
  if (!state.online) return;
  try {
    const [tR, lR, dR, fR, trR, eR] = await Promise.all([
      fetch(api("/api/telemetry")), fetch(api("/api/logic")), fetch(api("/api/diagnostics")),
      fetch(api("/api/forces")), fetch(api("/api/trace")), fetch(api("/api/events")),
    ]);
    const [t, l, d, f, tr, e] = await Promise.all([tR.json(), lR.json(), dR.json(), fR.json(), trR.json(), eR.json()]);
    state.tel = t; state.logic = l; state.diag = d; state.forces = f; state.trace = tr; state.events = e.events || [];

    const run = t.machine_state === "AUTO_RUNNING" || t.machine_state === "HOMING";
    const err = t.machine_state === "FAULT" || !t.estop_ok;
    setClass("ledRun", "led" + (run ? " green" : ""));
    setClass("ledStop", "led" + (!run && !err ? " amber" : ""));
    setClass("ledErr", "led" + (err ? " red" : ""));
    setClass("ledForce", "led" + (t.active_forces > 0 ? " amber" : ""));

    const revStr = t.program ? `  |  Rev #${t.program.rev} (${t.program.crc32})` : "";
    setText("edLiveMeta", `Mode: ${t.machine_state}  |  Parts: ${t.counters.total_parts}  |  E-Stop: ${t.estop_ok ? "OK" : "TRIPPED"}  |  Forces: ${t.active_forces}${revStr}`);
    setText("sbCycle", `Cycle: ${t.cycle}`);
    setText("sbScan", `Scan: ${(t.period_us / 1000).toFixed(2)} ms (Exec ${t.jitter.avg_exec_us} us)`);
    setText("sbFault", `Status: ${d.title}`);
    setText("simDiagText", `${d.title} — ${d.summary}`);

    patchActiveTab();
    if (state.drawerOpen && state.drawerTab === "events") renderDrawer();
  } catch (_) {}
}

setTheme(localStorage.getItem("plc_theme") || "tia-light");
initSplitters();
renderTabs();
mountActiveTab(true);
loadStatic();
poll();
setInterval(poll, 250);
