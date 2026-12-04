// Plain JS, no build step (no Node/npm needed on the target machine).
// Backend calls go through Tauri v1's global API (tauri.conf.json: withGlobalTauri),
// or, in a plain browser, to `mlsweb` (amsplan/src/bin/mlsweb.rs) over HTTP.
// Every command maps 1:1 to a method of amsplan::app::App (amsplan/src/app.rs).
// Keep it to what Firefox 60 ESR (RHEL 7.6) understands: no `?.`, no `??`.
"use strict";

// mlsweb prints the URL with its token in the fragment (#t=...), which the
// browser never sends anywhere; every command carries it in a header.
const WEB_TOKEN = new URLSearchParams(location.hash.slice(1)).get("t") || "";

async function webInvoke(cmd, args) {
  const r = await fetch(`/api/${cmd}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Mlsweb-Token": WEB_TOKEN },
    body: JSON.stringify(args || {}),
  });
  if (!r.ok) throw `mlsweb: ${r.status} ${await r.text()} (open the URL mlsweb printed, with its #t=...)`;
  const j = await r.json();
  if ("err" in j) throw j.err;
  return j.ok;
}

const invoke = window.__TAURI__ ? (cmd, args) => window.__TAURI__.tauri.invoke(cmd, args) : webInvoke;
const $ = (id) => document.getElementById(id);
const MAX_ROWS = 2000; // keep the DOM small on big chips; filter to narrow down
const DIR_LABEL = { to_analog: "MLS → analog (d2a)", from_analog: "analog → MLS (a2d)", bidir: "both", undriven: "no driver" };

const state = {
  summary: null,
  target: "",
  suggestion: null,
  before: new Set(),
  after: new Set(),
  partition: null,
};

function setStatus(msg, isError) {
  $("status").textContent = msg;
  $("status").className = isError ? "error" : "muted";
}

function splitList(s) {
  return s.split(/[\n,]/).map((x) => x.trim()).filter(Boolean);
}

function el(tag, text, cls) {
  const e = document.createElement(tag);
  if (text !== undefined) e.textContent = text;
  if (cls) e.className = cls;
  return e;
}

function fillList(id, items) {
  const ul = $(id);
  ul.innerHTML = "";
  for (const t of items) ul.appendChild(el("li", t));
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

// ---------------------------------------------------------------- 1. analyze
async function analyze() {
  const req = {
    netlists: splitList($("netlists").value),
    top: $("top").value.trim(),
    clocks: splitList($("clocks").value),
    rules: $("rules").value.trim(),
    allow_undefined: $("allowUndefined").checked,
  };
  $("undefined").hidden = true;
  $("analyze").disabled = true;
  setStatus("analyzing…");
  try {
    const t0 = performance.now();
    state.summary = await invoke("analyze", { req });
    Object.assign(state, { target: "", suggestion: null, partition: null });
    state.before.clear();
    state.after.clear();
    setStatus(`done in ${((performance.now() - t0) / 1000).toFixed(2)} s`);
    renderSummary();
  } catch (err) {
    const msg = String(err);
    // undefined cells: the full list and a rules-file stub to fill in
    if (msg.includes("stopped before the analysis")) {
      setStatus("cells without a definition: add their netlist or a rule (list below), or tick the black-box option", true);
      $("undefined").textContent = msg;
      $("undefined").hidden = false;
    } else {
      setStatus(msg, true);
    }
  } finally {
    $("analyze").disabled = false;
  }
}

function renderSummary() {
  const s = state.summary;
  $("pick").hidden = false;
  $("region").hidden = true;
  $("gen").hidden = true;
  $("stats").textContent =
    `${s.mos} MOS, ${s.nets} nets, clock roots [${s.clock_roots.join(", ")}], ` +
    `${s.clock_nets} clock nets, ${s.latches.length} latches, ${s.instances.length} instances`;
  $("report").textContent = s.report_text;
  $("target").textContent = "(none)";
  $("sugInfo").textContent = "";
  renderInstances();
  renderLatches();
}

// ---------------------------------------------------------------- 2. target + latches
function renderInstances() {
  const f = $("instFilter").value.trim();
  const sel = $("instances");
  sel.innerHTML = "";
  const list = state.summary.instances.filter((i) => !f || i.includes(f)).slice(0, MAX_ROWS);
  for (const i of list) {
    const o = el("option", i);
    o.value = i;
    o.selected = i === state.target;
    sel.appendChild(o);
  }
}

async function chooseTarget(t) {
  state.target = t;
  $("target").textContent = t || "(none)";
  state.suggestion = null;
  if (!t) return;
  try {
    const g = await invoke("suggest", { target: t });
    state.suggestion = g;
    $("sugInfo").textContent =
      `inputs: ${g.target_inputs.join(" ") || "-"} | outputs: ${g.target_outputs.join(" ") || "-"}` +
      (g.top_ports.length ? ` | open to TOP ports: ${g.top_ports.join(" ")}` : "") +
      (g.clocks.length ? ` | clocks: ${g.clocks.join(" ")}` : "") +
      (g.black_boxes.length ? ` | stops at black boxes: ${g.black_boxes.join(" ")}` : "");
    useSuggested();
  } catch (err) {
    $("sugInfo").textContent = String(err);
  }
}

function useSuggested() {
  if (!state.suggestion) return;
  state.before = new Set(state.suggestion.before);
  state.after = new Set(state.suggestion.after);
  renderLatches();
  refreshPartition();
}

function renderLatches() {
  const f = $("latchFilter").value.trim();
  const near = new Set(state.suggestion ? [...state.suggestion.before, ...state.suggestion.after] : []);
  const onlyNear = $("onlyNear").checked && state.suggestion;
  const body = $("latches");
  body.innerHTML = "";
  const rows = state.summary.latches
    .filter((l) => !onlyNear || near.has(l.id) || state.before.has(l.id) || state.after.has(l.id))
    .filter((l) => !f || l.instance.includes(f) || l.class.includes(f) || l.nets.some((n) => n.includes(f)))
    .slice(0, MAX_ROWS);
  for (const l of rows) {
    const tr = document.createElement("tr");
    tr.appendChild(checkCell(l.id, state.before, state.after));
    tr.appendChild(checkCell(l.id, state.after, state.before));
    tr.appendChild(el("td", near.has(l.id) ? "★" : "", "star"));
    for (const [text, cls] of [[l.id], [l.instance || "(top)"], [l.class], [l.clocks.join(" ")], [l.nets.join(" "), "nets"]]) {
      const td = el("td", text, cls);
      if (cls) td.title = text;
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
    refreshPartition();
  };
  td.appendChild(cb);
  return td;
}

function currentPlan() {
  return {
    target: state.target,
    latches_before: [...state.before],
    latches_after: [...state.after],
    latch_side: $("latchSide").value,
  };
}

// ---------------------------------------------------------------- 3. region preview
let refreshSeq = 0;
async function refreshPartition() {
  if (!state.target) return;
  const seq = ++refreshSeq;
  try {
    const p = await invoke("partition", { plan: currentPlan() });
    if (seq !== refreshSeq) return; // a newer request is on its way
    state.partition = p;
    renderPartition();
  } catch (err) {
    if (seq !== refreshSeq) return;
    $("region").hidden = false;
    fillList("regionWarn", [String(err)]);
  }
}

function renderPartition() {
  const p = state.partition;
  $("region").hidden = false;
  $("gen").hidden = false;
  const n = (d) => p.boundary.filter((b) => b.dir === d).length;
  $("regionStats").textContent =
    `${p.analog_insts.length} analog instances, ${p.analog_devices} devices; boundary: ` +
    `${n("to_analog")} d2a, ${n("from_analog")} a2d, ${n("bidir")} both, ${n("undriven")} undriven` +
    (p.latches_inside.length ? `; latches inside: ${p.latches_inside.join(" ")}` : "");
  fillList("regionWarn", p.warnings);
  fillList("analogInsts", p.analog_insts);
  fillList("supplies", p.supplies.map((x) => `${x.net}  (${x.rail || "rail ?"})`));
  const body = $("boundary");
  body.innerHTML = "";
  for (const b of p.boundary.slice(0, MAX_ROWS)) {
    const tr = document.createElement("tr");
    tr.appendChild(el("td", DIR_LABEL[b.dir] || b.dir, `dir-${b.dir}`));
    tr.appendChild(el("td", b.net));
    const notes = [b.clock && "clock", b.top_port && "TOP port", b.latch && `latch ${b.latch}`].filter(Boolean);
    tr.appendChild(el("td", notes.join(", ")));
    tr.appendChild(el("td", b.insts.join(" "), "nets"));
    body.appendChild(tr);
  }
}

// ---------------------------------------------------------------- 4. generate
async function generate() {
  const ul = $("written");
  ul.innerHTML = "";
  try {
    const g = await invoke("generate", { plan: currentPlan(), outDir: $("outDir").value });
    for (const f of g.files) ul.appendChild(el("li", f));
    for (const w of g.warnings) ul.appendChild(el("li", `warning: ${w}`, "error"));
  } catch (err) {
    ul.appendChild(el("li", String(err), "error"));
  }
}

$("analyze").onclick = analyze;
$("generate").onclick = generate;
$("useSuggested").onclick = useSuggested;
$("latchSide").onchange = refreshPartition;
$("instFilter").oninput = renderInstances;
$("latchFilter").oninput = renderLatches;
$("onlyNear").onchange = renderLatches;
$("instances").onchange = (e) => chooseTarget(e.target.value);
showEnv();
