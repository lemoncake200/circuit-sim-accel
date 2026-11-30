// Plain JS, no build step (no Node/npm needed on the company machine).
// Backend calls go through Tauri v1's global API (tauri.conf.json: withGlobalTauri).
"use strict";

const invoke = (cmd, args) => window.__TAURI__.tauri.invoke(cmd, args);
const $ = (id) => document.getElementById(id);
const MAX_ROWS = 2000; // keep the DOM small on big chips; filter to narrow down

const state = { summary: null, target: "", before: new Set(), after: new Set() };

function setStatus(msg, isError) {
  $("status").textContent = msg;
  $("status").className = isError ? "error" : "muted";
}

function splitList(s) {
  return s.split(/[\n,]/).map((x) => x.trim()).filter(Boolean);
}

async function showEnv() {
  try {
    const e = await invoke("env_info");
    $("env").textContent = e.error ? `env: ${e.dir} (${e.error})` : `env: ${e.name} (${e.dir})`;
    $("env").className = e.error ? "error" : "muted";
  } catch (err) {
    $("env").textContent = String(err);
  }
}

async function analyze() {
  const req = {
    netlists: splitList($("netlists").value),
    top: $("top").value.trim(),
    clocks: splitList($("clocks").value),
    rules: $("rules").value.trim(),
  };
  $("analyze").disabled = true;
  setStatus("analyzing…");
  try {
    const t0 = performance.now();
    state.summary = await invoke("analyze", { req });
    state.target = "";
    state.before.clear();
    state.after.clear();
    setStatus(`done in ${((performance.now() - t0) / 1000).toFixed(2)} s`);
    renderSummary();
  } catch (err) {
    setStatus(String(err), true);
  } finally {
    $("analyze").disabled = false;
  }
}

function renderSummary() {
  const s = state.summary;
  $("pick").hidden = false;
  $("gen").hidden = false;
  $("stats").textContent =
    `${s.mos} MOS, ${s.nets} nets, clock roots [${s.clock_roots.join(", ")}], ` +
    `${s.clock_nets} clock nets, ${s.latches.length} storage cores, ${s.instances.length} instances`;
  $("report").textContent = s.report_text;
  $("target").textContent = "(none)";
  renderInstances();
  renderLatches();
}

function renderInstances() {
  const f = $("instFilter").value.trim();
  const sel = $("instances");
  sel.innerHTML = "";
  const list = state.summary.instances.filter((i) => !f || i.includes(f)).slice(0, MAX_ROWS);
  for (const i of list) {
    const o = document.createElement("option");
    o.value = o.textContent = i;
    o.selected = i === state.target;
    sel.appendChild(o);
  }
}

function renderLatches() {
  const f = $("latchFilter").value.trim();
  const body = $("latches");
  body.innerHTML = "";
  const rows = state.summary.latches
    .filter((l) => !f || l.instance.includes(f) || l.class.includes(f) || l.nets.some((n) => n.includes(f)))
    .slice(0, MAX_ROWS);
  for (const l of rows) {
    const tr = document.createElement("tr");
    tr.appendChild(checkCell(l.id, state.before, state.after));
    tr.appendChild(checkCell(l.id, state.after, state.before));
    for (const [text, cls] of [[l.id], [l.instance || "(top)"], [l.class], [l.clocks.join(" ")], [l.nets.join(" "), "nets"]]) {
      const td = document.createElement("td");
      td.textContent = text;
      if (cls) { td.className = cls; td.title = text; }
      tr.appendChild(td);
    }
    body.appendChild(tr);
  }
}

// One latch can be either before or after the target, not both.
function checkCell(id, mine, other) {
  const td = document.createElement("td");
  const cb = document.createElement("input");
  cb.type = "checkbox";
  cb.checked = mine.has(id);
  cb.onchange = () => {
    if (cb.checked) { mine.add(id); other.delete(id); } else { mine.delete(id); }
    renderLatches();
  };
  td.appendChild(cb);
  return td;
}

async function generate() {
  const plan = { target: state.target, latches_before: [...state.before], latches_after: [...state.after] };
  const ul = $("written");
  ul.innerHTML = "";
  try {
    const files = await invoke("generate", { plan, outDir: $("outDir").value });
    for (const f of files) {
      const li = document.createElement("li");
      li.textContent = f;
      ul.appendChild(li);
    }
  } catch (err) {
    const li = document.createElement("li");
    li.className = "error";
    li.textContent = String(err);
    ul.appendChild(li);
  }
}

$("analyze").onclick = analyze;
$("generate").onclick = generate;
$("instFilter").oninput = renderInstances;
$("latchFilter").oninput = renderLatches;
$("instances").onchange = (e) => {
  state.target = e.target.value;
  $("target").textContent = state.target || "(none)";
};
showEnv();
