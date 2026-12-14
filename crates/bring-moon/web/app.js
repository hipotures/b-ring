// B-Ring desktop UI. Talks only to the local bring-moon daemon; the daemon
// does the pairing, scanning and uploads. One page, hash routes:
//   #/ring/<id>   the Ring's files (what people open B-Ring for)
//   #/ring/<id>/files/<dir>  a folder inside them: thumbnails, preview
//   #/ring/<id>/settings  status details, watched folders, names, forget
//   #/ring/<id>/schemas   metadata schemas: which fields the Ring indexes
//   #/activity    syncs of all Rings
//   #/pair        pair a new Ring
//   #/settings    theme, about
// Wide screens get the sidebar shell; below 900px the sidebar becomes a
// horizontal bar of Ring tabs, as in the Android app.

import { init, toast, confirmDialog, setFieldError, anchorPopover, followAnchor } from "./vendor/the-mechanics/the-mechanics.js";

/* ---------- Small helpers -------------------------------------------- */

const $ = (sel, root = document) => root.querySelector(sel);
const esc = (v) =>
  String(v ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

const PATHS = {
  ring: "M8 14.5a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13zM8 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
  activity: "M1 8h3l2-5 4 10 2-5h3",
  plus: "M8 2.5v11M2.5 8h11",
  settings: "M2 4h7M12 4h2M2 8h2M7 8h7M2 12h9M14 12h0M9 2.5v3M4 6.5v3M11 10.5v3",
  folder: "M1.5 3h5l1.5 1.5h6.5v9h-13z",
  calendar: "M2 3.5h12v10H2zM2 6.5h12M5 2v3M11 2v3",
  pin: "M8 14.5s-4.5-4.2-4.5-7.5a4.5 4.5 0 0 1 9 0c0 3.3-4.5 7.5-4.5 7.5zM8 8.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3",
  trash: "M2.5 4h11M6 4V2.5h4V4M4 4l.7 9.5h6.6L12 4",
  share: "M1.5 6h3.5v4h-3.5zM11 1.5h3.5v4h-3.5zM11 10.5h3.5v4h-3.5zM5 7l6-3M5 9l6 3",
  shareAdd: "M6.7 8a1.7 1.7 0 1 1-3.4 0 1.7 1.7 0 0 1 3.4 0zM5 3.5v2.8M5 9.7v2.8M1.5 8h1.8M14.2 4a1.7 1.7 0 1 1-3.4 0 1.7 1.7 0 0 1 3.4 0zM14.2 12a1.7 1.7 0 1 1-3.4 0 1.7 1.7 0 0 1 3.4 0zM6.5 7.2l4.5-2.4M6.5 8.8l4.5 2.4",
  refresh: "M13 3v3.5H9.5M12.6 6.5A5 5 0 1 0 13 9",
  edit: "M10.5 2.5l3 3L6 13H3v-3zM9 4l3 3",
  arrowRight: "M3 8h10M9 4l4 4-4 4",
  chevronRight: "M6 3.5l4.5 4.5L6 12.5",
  chevronLeft: "M10 3.5L5.5 8l4.5 4.5",
  up: "M8 13V3M4 7l4-4 4 4",
  down: "M8 3v10M4 9l4 4 4-4",
  sort: "M5 2.5v11M2.5 11l2.5 2.5 2.5-2.5M11 13.5v-11M8.5 5l2.5-2.5 2.5 2.5",
  fields: "M2 4h12M4 8h8M6 12h4",
  home: "M2 7.5L8 2l6 5.5M3.5 6.5v7h9v-7",
  copy: "M5.5 5.5h8v8h-8zM10.5 5.5v-3h-8v8h3",
  check: "M3 8.5l3 3 7-7",
  file: "M3 1.5h7l3 3v10H3zM10 1.5v3h3",
  image: "M1.5 2.5h13v11h-13zM1.5 11l4-4 3 3 2-2 4 4M10.5 6h.01",
  video: "M1.5 3.5h9v9h-9zM10.5 6.5l4-2.5v8l-4-2.5",
  download: "M8 2v8.5M4.5 7L8 10.5 11.5 7M2.5 13.5h11",
  grid: "M2 2h5v5H2zM9 2h5v5H9zM2 9h5v5H2zM9 9h5v5H9z",
  list: "M2 4h12M2 8h12M2 12h12",
  info: "M8 14.5a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13zM8 7v4.5M8 4.5v.01",
  x: "M3.5 3.5l9 9M12.5 3.5l-9 9",
  search: "M7 12.5a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11zM11 11l3.5 3.5",
  tag: "M1.5 2.5v5l7 7 6-6-7-7h-5zM5 5.5h.01",
  select: "M2 2h2M6 2h2M10 2h2M14 2v2M14 6v2M14 10v2M14 14h-2M10 14h-2M6 14h-2M2 14v-2M2 10v-2M2 6v-2",
  pause: "M5 3v10M11 3v10",
  play: "M4.5 2.5v11l9-5.5z",
  more: "M3 8h.01M8 8h.01M13 8h.01",
};
const icon = (name, cls = "") =>
  `<svg class="tm-icon ${cls}" viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="${PATHS[name] || PATHS.ring}"/></svg>`;

function bytes(n) {
  if (!n) return "0 B";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n >= 100 || i === 0 ? Math.round(n) : n.toFixed(1)} ${u[i]}`;
}
const num = (n) => new Intl.NumberFormat().format(n);

const plural = (n, one, many) => `${num(n)} ${n === 1 ? one : many}`;

/* Dates everywhere on the page, in the format picked in Settings
   (this browser only). */
const DATE_FORMATS = [
  ["eu", "29.11.2026 14:05"],
  ["iso", "2026-11-29 14:05"],
  ["us", "11/29/2026 2:05 PM"],
  ["system", "Browser language"],
];
// (`pref` is defined further down; read the same key directly.)
let dateFormat = (() => { try { return localStorage.getItem("bm-date") || "eu"; } catch { return "eu"; } })();
const pad2 = (n) => String(n).padStart(2, "0");
/* The day of `secs` (Unix seconds). */
function fmtDay(secs) {
  const t = new Date(secs * 1000);
  const [y, m, d] = [t.getFullYear(), pad2(t.getMonth() + 1), pad2(t.getDate())];
  switch (dateFormat) {
    case "iso": return `${y}-${m}-${d}`;
    case "us": return `${m}/${d}/${y}`;
    case "system": return t.toLocaleDateString();
    default: return `${d}.${m}.${y}`;
  }
}
/* The time of day of `secs`. */
function fmtTime(secs, seconds = false) {
  const t = new Date(secs * 1000);
  if (dateFormat === "system") return t.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", ...(seconds ? { second: "2-digit" } : {}) });
  if (dateFormat === "us") {
    const h = t.getHours() % 12 || 12;
    return `${h}:${pad2(t.getMinutes())}${seconds ? `:${pad2(t.getSeconds())}` : ""} ${t.getHours() < 12 ? "AM" : "PM"}`;
  }
  return `${pad2(t.getHours())}:${pad2(t.getMinutes())}${seconds ? `:${pad2(t.getSeconds())}` : ""}`;
}
const fmtDate = (secs, seconds = false) => `${fmtDay(secs)} ${fmtTime(secs, seconds)}`;

/* Changes when the Moon got anything new from a Ring: a sync, or new files
   fetched as soon as the Ring reported them. */
const syncMark = (r) => `${r?.last_sync?.at ?? ""}/${r?.fetched_at ?? ""}`;

function ago(secs) {
  if (!secs) return "never";
  const d = Math.max(0, Date.now() / 1000 - secs);
  if (d < 45) return "just now";
  if (d < 3600) return `${Math.round(d / 60)} min ago`;
  if (d < 86400) return `${Math.round(d / 3600)} h ago`;
  return fmtDay(secs);
}
function clock(secs) {
  const today = new Date().toDateString() === new Date(secs * 1000).toDateString();
  return today ? `Today ${fmtTime(secs)}` : fmtDate(secs);
}
const dur = (ms) => (ms < 1000 ? `${ms} ms` : ms < 60000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.round(ms / 60000)} min`);
const mark = (state) => `<span class="tm-mark" data-state="${state}" aria-hidden="true"></span>`;
const status = (state, label, sm = false) => `<span class="tm-status${sm ? " tm-status--sm" : ""}">${mark(state)}${esc(label)}</span>`;
const tilde = (p) => {
  const h = state.status?.home;
  return h && (p === h || p.startsWith(h + "/")) ? "~" + p.slice(h.length) : p;
};
const basename = (p) => p.replace(/\/+$/, "").split("/").pop() || p;

/* ---------- API ------------------------------------------------------- */

class ApiError extends Error {
  constructor(status, message) { super(message); this.status = status; }
}

async function api(method, path, body, signal) {
  const opt = { method, headers: {}, credentials: "same-origin", signal };
  if (body !== undefined) {
    opt.headers["Content-Type"] = "application/json";
    opt.body = JSON.stringify(body);
  }
  let res;
  try {
    res = await fetch(path, opt);
  } catch (e) {
    if (e.name === "AbortError") throw e;
    throw new ApiError(0, "The bring-moon daemon is not running.");
  }
  if (res.status === 401) {
    session(false);
    throw new ApiError(401, "Session expired.");
  }
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = null; }
  if (!res.ok) throw new ApiError(res.status, data?.error || text || res.statusText);
  return data;
}

/* ---------- State ----------------------------------------------------- */

const state = {
  status: null,      // GET /api/status
  history: [],       // GET /api/activity
  historyAt: -1,     // newest last_sync.at the history was fetched for
  offline: false,
  lastStatusJson: "",
};

let view = null;      // { name, ring, render(), poll? }
let pollTimer = 0;

function ringById(id) {
  return state.status?.rings.find((r) => r.ring_id === id);
}

function ringState(r) {
  const s = state.status;
  if (!r.has_token) return { mark: "error", label: "Pair again", tone: "danger" };
  if (s.syncing === r.ring_id) return { mark: "active", label: "Syncing", tone: "info" };
  const last = r.last_sync;
  if (last && !last.ok) return { mark: "error", label: last.error ? "Unreachable" : "Failed", tone: "danger" };
  if (r.queued_files > 0) return { mark: "pending", label: `${num(r.queued_files)} queued`, tone: "pending" };
  if (!r.folders.length) return { mark: "none", label: "No folders", tone: "neutral" };
  if (last) return { mark: "complete", label: "Up to date", tone: "success" };
  return { mark: "pending", label: "Waiting", tone: "neutral" };
}

/* ---------- Session / offline screens --------------------------------- */

function session(ok) {
  if (ok) return;
  stopPoll();
  $("#nav").innerHTML = "";
  $("#top-status").innerHTML = "";
  $("#main").innerHTML = `<div class="bm-page bm-narrow"><div class="tm-state tm-state--warning" role="alert">
    <div class="tm-state__icon">${icon("ring")}</div>
    <h1 class="tm-state__title">Open B-Ring from the daemon</h1>
    <p class="tm-state__body">This page needs the link printed by <code class="tm-code">bring-moon open</code>.
    The link changes every time the daemon starts.</p></div></div>`;
}

function offline(on) {
  if (state.offline === on) return;
  state.offline = on;
  document.body.classList.toggle("bm-offline", on);
  if (on) {
    $("#top-status").innerHTML = `<span class="tm-badge tm-badge--danger">Daemon offline</span>`;
    lostToast = toast({ tone: "danger", title: "Lost the daemon", body: "bring-moon is not answering. Start it with “bring-moon serve” or “systemctl --user start bring-moon”." });
  } else {
    // Back: the warning no longer applies.
    lostToast?.remove();
    lostToast = null;
  }
}
let lostToast = null;

/* ---------- Polling --------------------------------------------------- */

async function refresh() {
  let s;
  try {
    s = await api("GET", "/api/status");
  } catch (e) {
    if (e.status === 0) offline(true);
    return false;
  }
  offline(false);
  // A new daemon version serves new page code: load it, or this window
  // would keep running the old page under the new version number.
  if (state.status && s.version !== state.status.version) { location.reload(); return false; }
  const json = JSON.stringify(s);
  const changed = json !== state.lastStatusJson;
  state.status = s;
  state.lastStatusJson = json;
  const newest = Math.max(0, ...s.rings.map((r) => r.last_sync?.at || 0));
  if (newest !== state.historyAt) {
    try {
      state.history = await api("GET", "/api/activity");
      state.historyAt = newest;
    } catch { /* keep the old list */ }
  }
  if (changed) {
    renderChrome();
    view?.update?.();
  }
  hiddenTick();
  return true;
}

/* ---------- Hidden files ---------------------------------------------- */

const hiddenMinutes = () => Math.max(1, parseInt(pref("bm-hidden-min", "10"), 10) || 10);
const hiddenShown = () => (state.status?.hidden_until || 0) > Date.now();
let hiddenWas = false, hiddenTimer = null;

/* Shows hidden files for the minutes set in Settings, or hides them now; the page reloads its view. */
async function setHidden(on) {
  const until = on ? Date.now() + hiddenMinutes() * 60000 : 0;
  try { await api("POST", "/api/hidden", { until }); } catch (e) { toast({ tone: "danger", title: "Not changed", body: e.message }); return; }
  if (state.status) state.status.hidden_until = until;
  hiddenTick();
}

/* The top bar's countdown while hidden files show; at its end (or a change) the view reloads. */
function hiddenTick() {
  clearTimeout(hiddenTimer);
  const b = $("#top-hidden");
  const left = (state.status?.hidden_until || 0) - Date.now();
  const shown = left > 0;
  if (b) {
    b.hidden = !shown;
    if (shown) {
      const sec = Math.ceil(left / 1000);
      b.textContent = `Hidden ${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, "0")}`;
    }
  }
  if (shown !== hiddenWas) {
    hiddenWas = shown;
    if (state.status && view) route();
  }
  if (shown) hiddenTimer = setTimeout(hiddenTick, 1000 - (Date.now() % 1000) || 1000);
}
$("#top-hidden")?.addEventListener("click", () => setHidden(false));

function schedule() {
  clearTimeout(pollTimer);
  const fast = state.status?.syncing || state.offline;
  pollTimer = setTimeout(async () => {
    // Hidden windows rest, except while the daemon is gone: then keep
    // knocking, so a restarted daemon sees this window (and does not open
    // another) and a new version reloads it.
    if (!document.hidden || state.offline) await refresh();
    schedule();
  }, fast ? 1000 : 3000);
}
function stopPoll() { clearTimeout(pollTimer); pollTimer = -1; }
document.addEventListener("visibilitychange", () => { if (!document.hidden && pollTimer !== -1) refresh(); });

/* ---------- Chrome: host, nav, top status ----------------------------- */

function renderChrome() {
  const s = state.status;
  $("#host").textContent = s.hostname;
  const route = location.hash.split("?")[0];
  const navItem = (href, ic, label, extra = "") => {
    const current = route === href || (href !== "#/" && route.startsWith(href + "/"));
    return `<li><a class="tm-nav__item" href="${href}" ${current ? 'aria-current="page"' : ""} data-tm-tip="${esc(label)}" data-tm-tip-collapsed>${ic}<span class="tm-nav__label">${esc(label)}</span>${extra}</a></li>`;
  };
  const rings = s.rings.map((r) => {
    const st = ringState(r);
    return navItem(`#/ring/${r.ring_id}`, mark(st.mark), r.name);
  });
  $("#nav").innerHTML = `
    <div class="tm-nav__group">
      <div class="tm-nav__section tm-label bm-hide-sm">Rings</div>
      <ul class="tm-nav">${rings.join("")}${navItem("#/pair", icon("plus"), s.rings.length ? "Add Ring" : "Pair a Ring")}</ul>
    </div>
    <div class="tm-nav__group">
      <div class="tm-nav__section tm-label bm-hide-sm">Daemon</div>
      <ul class="tm-nav">${navItem("#/activity", icon("activity"), "Activity")}${navItem("#/settings", icon("settings"), "Settings")}</ul>
    </div>
    <p class="tm-meta bm-version" data-tm-desktop-only>bring-moon ${esc(s.version)}</p>`;

  let top = "";
  if (s.syncing) {
    const r = ringById(s.syncing);
    const cur = s.current;
    const pct = cur && cur.total_bytes ? ` · ${Math.floor((100 * cur.sent_bytes) / cur.total_bytes)}%` : "";
    top = `<span class="tm-badge tm-badge--info" ${cur ? `data-tm-tip="${esc(cur.ring_path)} · ${bytes(cur.sent_bytes)} / ${bytes(cur.total_bytes)}"` : ""}>Syncing${r ? ` ${esc(r.name)}` : ""}${pct}</span>`;
  } else if (s.rings.some((r) => !r.has_token || (r.last_sync && !r.last_sync.ok))) {
    top = `<span class="tm-badge tm-badge--danger">Attention</span>`;
  }
  $("#top-status").innerHTML = top;
  $("#sync-all").disabled = !s.rings.length || !!s.syncing;
}

/* ---------- Router ---------------------------------------------------- */

/* The top bar's back arrow goes one level up, like an app: Ring settings
   -> its files, a folder -> its parent. Pages from the menu have no arrow. */
function upArrow(h) {
  let m;
  let to = "";
  let tip = "";
  if ((m = h.match(/^#\/ring\/([0-9a-f]+)\/(?:settings|trash|calendar|map)$/))) {
    to = filesHref(m[1]); tip = `Back to ${ringById(m[1])?.name || "files"}`;
  } else if ((m = h.match(/^#\/ring\/([0-9a-f]+)\/files\/(.+)$/))) {
    const parts = decodeDir(m[2]).split("/").filter(Boolean);
    parts.pop();
    to = filesHref(m[1], parts.join("/"));
    tip = `Back to ${parts.at(-1) || ringById(m[1])?.name || "files"}`;
  }
  const a = $("#nav-up");
  a.hidden = !to;
  if (to) { a.href = to; a.setAttribute("aria-label", tip); a.dataset.tmTip = tip; }
}

function route() {
  const s = state.status;
  // "#/ring/<id>/files/<dir>?open=<name>" opens that file's preview.
  const [h, query = ""] = location.hash.split("?");
  let m;
  let next;
  if ((m = h.match(/^#\/ring\/([0-9a-f]+)\/settings$/)) && ringById(m[1])) next = ringView(m[1]);
  else if ((m = h.match(/^#\/ring\/([0-9a-f]+)\/schemas$/)) && ringById(m[1])) next = schemasView(m[1]);
  else if ((m = h.match(/^#\/ring\/([0-9a-f]+)\/calendar$/)) && ringById(m[1])) next = calendarView(m[1]);
  else if ((m = h.match(/^#\/ring\/([0-9a-f]+)\/map$/)) && ringById(m[1])) next = mapView(m[1]);
  else if ((m = h.match(/^#\/ring\/([0-9a-f]+)\/trash$/)) && ringById(m[1])) next = filesView(m[1], "", null, null, true);
  else if ((m = h.match(/^#\/ring\/([0-9a-f]+)(?:\/files(?:\/(.*))?)?$/)) && ringById(m[1])) {
    const qs = new URLSearchParams(query);
    next = filesView(m[1], decodeDir(m[2] || ""), qs.get("open"), qs.get("show"));
  }
  else if (h === "#/activity") next = activityView();
  else if (h === "#/pair") next = pairView();
  else if (h === "#/settings") next = settingsView();
  else {
    history.replaceState(history.state, "", s.rings.length ? `#/ring/${s.rings[0].ring_id}` : "#/pair");
    return route();
  }
  upArrow(h);
  view?.leave?.();
  view = next;
  const main = $("#main");
  main.innerHTML = "";
  view.mount(main);
  renderChrome();
  if (!route.first) main.focus({ preventScroll: true });
  route.first = false;
  window.scrollTo(0, 0);
}
route.first = true;
window.addEventListener("hashchange", () => { if (state.status) route(); });



/* Re-renders `root`; the focused control (by data-act / data-id) keeps focus. */
function replaceKeepingFocus(root, html) {
  const a = document.activeElement;
  const key = root.contains(a) && a.dataset.act ? `[data-act="${a.dataset.act}"]${a.dataset.id ? `[data-id="${a.dataset.id}"]` : ""}` : null;
  // What is being typed or picked and not saved yet stays.
  const kept = unsavedControls(root);
  root.innerHTML = html;
  restoreControls(root, kept);
  if (key) $(key, root)?.focus({ preventScroll: true });
}

/* ---------- Ring status pieces (shared by files and settings) --------- */

/* Problems worth a banner; `link` adds a way to the settings page. */
function ringAlerts(r, link = false) {
  const s = state.status;
  const last = r.last_sync;
  const more = link ? ` <a href="${settingsHref(r.ring_id)}">Details</a>` : "";
  const alerts = [];
  if (!r.has_token) {
    alerts.push(`<div class="tm-alert tm-alert--danger" role="alert"><div class="tm-alert__body"><div class="tm-alert__title">This device has no token for ${esc(r.name)}</div>
      The token file lost it. Forget this Ring in its settings and pair again.${more}</div></div>`);
  }
  if (last && !last.ok && s.syncing !== r.ring_id) {
    const why = last.error
      ? esc(last.error)
      : `${plural(last.failed, "file", "files")} failed to upload; they will be retried.`;
    alerts.push(`<div class="tm-alert tm-alert--danger" role="alert"><div class="tm-alert__body"><div class="tm-alert__title">Last sync failed · ${esc(clock(last.at))}</div>${why}${more}</div></div>`);
  }
  if (last?.unavailable_folders) {
    alerts.push(`<div class="tm-alert tm-alert--warning" role="status"><div class="tm-alert__body"><div class="tm-alert__title">${plural(last.unavailable_folders, "watched folder is", "watched folders are")} missing or unreadable</div>
      Files from it stay on the Ring; nothing is deleted.${s.platform === "macos" ? " On macOS, allow bring-moon in System Settings → Privacy &amp; Security → Files and Folders." : ""}${more}</div></div>`);
  }
  return alerts.join("");
}

/* One quiet line: state, route, last sync. */
function ringMeta(r) {
  const st = ringState(r);
  const last = r.last_sync;
  const s = state.status;
  const cur = s.syncing === r.ring_id ? s.current : null;
  const when = s.syncing === r.ring_id
    ? (cur ? `uploading ${esc(cur.ring_path.split("/").pop())} · ${bytes(cur.sent_bytes)} / ${bytes(cur.total_bytes)}` : "scanning folders…")
    : !last ? "not synced yet" : last.ok ? `synced ${esc(ago(last.at))}` : `failed ${esc(ago(last.at))}`;
  return `${status(st.mark, st.label)}<span>${r.route === "wan" ? "WAN" : "LAN"}</span><span class="tm-truncate">${when}</span>`;
}

/* ---------- Ring settings view ---------------------------------------- */

function ringView(ringId) {
  let root;
  let lastHtml = "";
  let rules = null;
  let jobs = null;
  let jobsTimer = 0;
  const update = () => {
    const r = ringById(ringId);
    if (!r) { location.hash = "#/"; return; }
    const html = ringHtml(r, rules, jobs);
    if (html === lastHtml) return;
    lastHtml = html;
    replaceKeepingFocus(root, html);
  };
  return {
    mount(main) {
      root = document.createElement("div");
      root.className = "bm-page";
      main.append(root);
      root.addEventListener("change", async (e) => {
        const w = e.target.closest("[data-job-workers], #jobs-slots");
        if (w) {
          const n = Math.max(1, Math.min(16, parseInt(w.value, 10) || 1));
          const body = w.id === "jobs-slots" ? { slots: n } : { jobs: { [w.dataset.jobWorkers]: { workers: n } } };
          return setJobs(body);
        }
        const sw = e.target.closest("[data-switch]");
        if (!sw) return;
        const key = sw.dataset.switch, on = sw.checked;
        if (key === "show_trash" && !on) {
          let n = 0;
          try { n = (await api("GET", `/api/rings/${ringId}/browse?trash=true&limit=1`)).total_files; } catch { /* asked anyway below */ }
          if (n && !await confirmDialog({
            title: "Turn the Trash off?",
            body: `${plural(n, "file", "files")} in the Trash will show in their folders again. They stay marked, and go back to the Trash when it is on again.`,
            confirm: "Turn off",
          })) { sw.checked = true; return; }
        }
        sw.disabled = true;
        try {
          await api("POST", `/api/rings/${ringId}/settings`, { [key]: on });
          await refresh();
          toast({ tone: "success", title: `${key === "show_tags" ? "Tags" : "Trash"} ${on ? "on" : "off"}` });
        } catch (err) {
          sw.checked = !on;
          toast({ tone: "danger", title: "Not changed", body: err.message });
        } finally { sw.disabled = false; }
      });
      root.addEventListener("click", async (e) => {
        const pause = e.target.closest("[data-job-pause]");
        if (pause) return setJobs({ jobs: { [pause.dataset.jobPause]: { paused: pause.dataset.paused !== "true" } } });
        const pauseAll = e.target.closest("[data-job-pause-all]");
        if (pauseAll && jobs) {
          const paused = pauseAll.dataset.jobPauseAll === "true";
          return setJobs({ jobs: Object.fromEntries(jobs.jobs.map((j) => [j.id, { paused }])) });
        }
        if (e.target.closest("[data-job-more-all]") && jobs) return allErrorsDialog(ringId, jobs.jobs, loadJobs);
        const more = e.target.closest("[data-job-more]");
        if (more) return jobDialog(ringId, jobs?.jobs.find((j) => j.id === more.dataset.jobMore), loadJobs);
        const del = e.target.closest("[data-del-rule]");
        if (!del) return onRingClick(e, ringId);
        const ok = await confirmDialog({
          title: `Remove the ${del.dataset.what}?`,
          body: "Files keep the tag only where it was also given by hand.",
          confirm: "Remove",
          danger: true,
        });
        if (!ok) return;
        try {
          const c = await api("DELETE", `/api/rings/${ringId}/tags/rules/${del.dataset.delRule}`);
          toast({ tone: "success", title: `Removed: ${plural(c.changed, "file", "files")} lost the tag` });
        } catch (err) { toast({ tone: "danger", title: "Not removed", body: err.message }); }
        loadRules();
      });
      update();
      loadRules();
      loadJobs();
    },
    update,
    leave() { clearTimeout(jobsTimer); jobsTimer = -1; },
  };
  async function loadJobs() {
    clearTimeout(jobsTimer);
    try { jobs = await api("GET", `/api/rings/${ringId}/ring-api/jobs`); } catch { jobs = null; }
    if (jobsTimer === -1 || !root?.isConnected) return;
    update();
    jobsTimer = setTimeout(loadJobs, 3000);
  }
  async function setJobs(body) {
    try { jobs = await api("PUT", `/api/rings/${ringId}/ring-api/jobs`, body); }
    catch (err) { toast({ tone: "danger", title: "Not changed", body: err.message }); }
    lastHtml = "";
    update();
  }
  async function loadRules() {
    try { rules = await api("GET", `/api/rings/${ringId}/tags/rules`); } catch { rules = null; }
    if (root?.isConnected) update();
  }
}

/* What a tag rule matches, in words. */
function ruleText(r) {
  if (r.folder) return `everything in ${r.dir || "the top folder"}`;
  const kind = r.kind ? `${r.ext ? `.${r.ext} ` : ""}${r.kind === "image" ? "pictures" : `${r.kind}s`}` : "files";
  return `${kind}${r.name ? ` named *${r.name}*` : ""}${r.dir ? ` in ${r.dir}${r.deep ? " and below" : ""}` : ""}`;
}

function ringHtml(r, rules = null, jobs = null) {
  const s = state.status;
  const last = r.last_sync;

  const route = r.route === "wan" ? "WAN" : "LAN";
  const kpis = `<section class="tm-kpi-strip bm-kpis" aria-label="${esc(r.name)} in numbers">
    <div class="tm-kpi"><div class="tm-kpi__label">Queued</div><div class="tm-kpi__value tm-num">${num(r.queued_files)}</div><div class="tm-kpi__foot">${bytes(r.queued_bytes)}</div></div>
    <div class="tm-kpi"><div class="tm-kpi__label">Uploaded</div><div class="tm-kpi__value tm-num">${num(r.transferred_files)}</div><div class="tm-kpi__foot">${bytes(r.transferred_bytes)} total</div></div>
    <div class="tm-kpi"><div class="tm-kpi__label">Folders</div><div class="tm-kpi__value tm-num">${num(r.folders.length)}</div><div class="tm-kpi__foot">watched</div></div>
    <div class="tm-kpi"><div class="tm-kpi__label">Last sync</div><div class="tm-kpi__value bm-kpi-text">${esc(last ? ago(last.at) : "never")}</div><div class="tm-kpi__foot">${last?.route ? esc(last.route.toUpperCase()) : "—"}</div></div>
  </section>`;

  const folders = r.folders.length
    ? `<ul class="tm-list bm-folders">${r.folders.map((f) => `<li class="tm-row bm-folder">
        <span class="bm-folder__icon">${icon("folder")}</span>
        <span class="bm-folder__text"><span class="tm-truncate bm-folder__local" data-tm-tip="${esc(f.local_dir)}">${esc(tilde(f.local_dir))}</span>
          <span class="tm-meta tm-truncate">${icon("arrowRight", "tm-icon--sm")} ${esc(f.ring_folder)}</span></span>
        <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-act="remove-folder" data-id="${f.id}" data-dir="${esc(f.local_dir)}" aria-label="Stop watching ${esc(basename(f.local_dir))}" data-tm-tip="Stop watching">${icon("trash")}</button>
      </li>`).join("")}</ul>`
    : `<div class="tm-state"><div class="tm-state__icon">${icon("folder")}</div><h3 class="tm-state__title">No watched folders</h3>
        <p class="tm-state__body">Add a folder and its files go to ${esc(r.name)} under <span class="tm-mono">${esc(r.device_slug)}/</span>. Local files are never deleted.</p></div>`;

  const runs = state.history.filter((h) => h.ring_id === r.ring_id).slice(0, 6);
  const recent = runs.length
    ? `<ul class="tm-list">${runs.map((h) => runRow(h)).join("")}</ul>`
    : `<p class="tm-meta bm-pad">No syncs since the daemon started.</p>`;

  return `
  <header class="tm-page-head">
    <div class="tm-page-head__text">
      <nav aria-label="Path"><ol class="tm-breadcrumbs bm-crumbs"><li><a href="${filesHref(r.ring_id)}">${esc(r.name)}</a></li><li aria-current="page">Settings</li></ol></nav>
      <h1 class="tm-page-title">${esc(r.name)}</h1>
      <p class="tm-meta-row">${ringMeta(r)}</p>
    </div>
    <div class="bm-actions">
      <a class="tm-btn tm-btn--outline" href="${filesHref(r.ring_id)}">${icon("folder", "tm-icon--sm")}Files</a>
      <button class="tm-btn tm-btn--outline" type="button" data-act="sync" ${s.syncing ? "disabled" : ""}>${icon("refresh", "tm-icon--sm")}Sync now</button>
      <button class="tm-btn tm-btn--primary" type="button" data-act="add-folder" ${r.has_token ? "" : "disabled"}>${icon("plus", "tm-icon--sm")}Add folder</button>
    </div>
  </header>
  ${ringAlerts(r)}
  ${kpis}
  <div class="bm-grid">
    <section class="tm-panel bm-span" aria-labelledby="h-folders">
      <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-folders">Watched folders</h2><span class="tm-panel__meta">${plural(r.folders.length, "folder", "folders")}</span></header>
      <div class="tm-panel__body tm-panel__body--flush">${folders}</div>
    </section>
    <section class="tm-panel" aria-labelledby="h-recent">
      <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-recent">Recent syncs</h2><a class="tm-panel__meta" href="#/activity">All activity</a></header>
      <div class="tm-panel__body tm-panel__body--flush">${recent}</div>
    </section>
    <section class="tm-panel" aria-labelledby="h-overview">
      <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-overview">Overview</h2></header>
      <div class="tm-panel__body">
        <dl class="bm-kv">
          <dt>Ring name</dt><dd><span>${esc(r.name)}</span><button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-act="rename-ring" aria-label="Rename this Ring" data-tm-tip="Rename (local only)">${icon("edit")}</button></dd>
          <dt>Device folder</dt><dd><span class="tm-mono">${esc(r.device_slug)}/</span><button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-act="rename-device" aria-label="Rename this computer on the Ring" data-tm-tip="Rename this computer on the Ring">${icon("edit")}</button></dd>
          <dt>LAN</dt><dd class="tm-mono tm-wrap-anywhere">${esc(r.lan_url)}</dd>
          <dt>WAN</dt><dd class="tm-mono tm-wrap-anywhere">${r.wan_url ? esc(r.wan_url) : '<span class="tm-muted">none</span>'}</dd>
          <dt>Route</dt><dd>${route}</dd>
          <dt>Ring ID</dt><dd class="tm-mono" data-tm-tip="${esc(r.ring_id)}">${esc(r.ring_id.slice(0, 16))}…</dd>
          <dt>TLS key</dt><dd class="tm-mono" data-tm-tip="SHA-256 of the Ring's certificate, pinned at pairing">${esc(r.tls_cert_sha256.slice(0, 16))}…</dd>
          <dt>Local copies</dt><dd>Always kept</dd>
        </dl>
      </div>
    </section>
    ${jobsPanel(r, jobs)}
    <section class="tm-panel bm-span" aria-labelledby="h-shows">
      <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-shows">What ${esc(r.name)} shows</h2><span class="tm-panel__meta">On the Ring, for all its devices</span></header>
      <div class="tm-panel__body bm-switches">
        <label class="bm-switchrow"><input type="checkbox" class="tm-switch" role="switch" data-switch="show_tags" ${r.show_tags !== false ? "checked" : ""}><span>Tags <span class="tm-meta">· off hides them everywhere; folders, rules and sources still tag files</span></span></label>
        <label class="bm-switchrow"><input type="checkbox" class="tm-switch" role="switch" data-switch="show_trash" ${r.show_trash !== false ? "checked" : ""}><span>Trash <span class="tm-meta">· off shows files in the Trash in their folders again; they stay marked</span></span></label>
      </div>
    </section>
    ${r.show_tags === false ? "" : `<section class="tm-panel bm-span" aria-labelledby="h-tags">
      <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-tags">Tag rules</h2><span class="tm-panel__meta">${rules ? plural(rules.length, "rule", "rules") : ""}</span></header>
      <div class="tm-panel__body tm-panel__body--flush">${!rules
        ? `<p class="tm-meta bm-pad">The Ring's tag rules cannot be read now.</p>`
        : rules.length
          ? `<ul class="tm-list">${rules.map((t) => `<li class="tm-row bm-folder">
            <span class="bm-folder__icon" style="color:${tagColor(t.tag)}">${icon(t.folder ? "folder" : "tag")}</span>
            <span class="bm-folder__text"><span class="tm-truncate">${esc(t.tag)}</span><span class="tm-meta tm-truncate">${esc(ruleText(t))} · ${plural(t.files, "file", "files")}</span></span>
            <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-del-rule="${t.id}" data-what="${t.folder ? "folder tag" : "rule"} ${esc(t.tag)}" aria-label="Remove" data-tm-tip="Remove">${icon("trash")}</button></li>`).join("")}</ul>`
          : `<p class="tm-meta bm-pad">None. Tag a folder (Folder tags, in a folder) or tag search results with “Also files that match later”.</p>`}</div>
    </section>`}
    <section class="tm-panel bm-span" aria-labelledby="h-danger">
      <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-danger">Pairing</h2></header>
      <div class="tm-panel__body tm-danger-zone">
        <p>Forget ${esc(r.name)} on this computer. Files already on the Ring stay there; watched folders for it are dropped.</p>
        <button class="tm-btn tm-btn--danger-outline" type="button" data-act="forget">${icon("trash", "tm-icon--sm")}Forget Ring</button>
      </div>
    </section>
  </div>`;
}

/* ---------- Background jobs on the Ring ------------------------------ */

const JOB_STATE = {
  running: ["active", "Running"],
  queued: ["pending", "Queued"],
  paused: ["skipped", "Paused"],
  idle: ["complete", "Idle"],
};

function jobLine(j, ringId, counts) {
  const parts = [];
  const kind = j.id.startsWith("meta-") ? j.id.slice(5) : null;
  const sc = kind && counts?.[kind];
  const link = (text, state) => `<a href="${schemasHref(ringId)}" data-sc-kind="${esc(kind)}" data-sc-state="${state}">${text}</a>`;
  if (j.id === "hash") {
    parts.push(`${num(j.done)} done`);
    if (j.pending) parts.push(`${num(j.pending)} queued`);
  } else if (j.id === "library") {
    parts.push(plural(j.done, "file", "files"));
    if (j.pending) parts.push(`${plural(j.pending, "library", "libraries")} to scan`);
  } else {
    const all = j.done + j.pending + j.waiting + (j.ignored || 0) + j.errors;
    parts.push(`${num(j.done)} / ${num(all)}`);
    if (j.waiting) parts.push(link(`${num(j.waiting)} wait for a schema`, "new"));
    if (j.ignored) parts.push(link(`${num(j.ignored)} in ignored schemas`, "ignored"));
    if (sc?.all) {
      const extra = [sc.new ? `${num(sc.new)} new` : "", sc.new_fields ? `${num(sc.new_fields)} with new fields` : ""].filter(Boolean);
      parts.push(link(`${plural(sc.all, "schema", "schemas")}${extra.length ? ` (${extra.join(", ")})` : ""}`, sc.new ? "new" : "all"));
    }
  }
  if (j.per_minute) parts.push(`${num(j.per_minute)}/min`);
  if (j.errors) parts.push(`<span class="tm-text-danger">${plural(j.errors, "error", "errors")}</span>`);
  return parts.join(" · ");
}

function jobsPanel(r, jobs) {
  if (!jobs) {
    return `<section class="tm-panel bm-span" aria-labelledby="h-jobs">
      <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-jobs">Jobs</h2></header>
      <div class="tm-panel__body"><p class="tm-meta">The Ring's jobs cannot be read now.</p></div></section>`;
  }
  const rows = jobs.jobs.map((j) => {
    const [mk, label] = JOB_STATE[j.state] || ["none", j.state];
    return `<li class="tm-row bm-job">
      <span class="bm-job__state">${status(mk, label, true)}</span>
      <span class="bm-folder__text"><span class="tm-truncate">${esc(j.title)}</span><span class="tm-meta tm-truncate">${jobLine(j, r.ring_id, jobs.schemas)}</span></span>
      <input class="tm-input tm-input--sm tm-input--mono bm-job__workers" type="number" min="1" max="${j.id === "library" ? 1 : jobs.max_slots}" value="${j.workers}"${j.id === "library" ? " disabled" : ""} data-job-workers="${esc(j.id)}" aria-label="Workers for ${esc(j.title)}" data-tm-tip="Workers">
      <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-job-pause="${esc(j.id)}" data-paused="${j.paused}" aria-label="${j.paused ? "Resume" : "Pause"}" data-tm-tip="${j.paused ? "Resume" : "Pause"}">${icon(j.paused ? "play" : "pause")}</button>
      <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-job-more="${esc(j.id)}" aria-label="Errors and more" data-tm-tip="Errors and more">${icon("more")}</button>
    </li>`;
  }).join("");
  const fresh = jobs.new_schemas
    ? `<div class="tm-alert tm-alert--warning bm-jobs__alert" role="status"><div class="tm-alert__body"><div class="tm-alert__title">${plural(jobs.new_schemas, "new metadata schema", "new metadata schemas")}</div>
        <a href="${schemasHref(r.ring_id)}">Decide</a></div></div>`
    : "";
  return `<section class="tm-panel bm-span" aria-labelledby="h-jobs">
    <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-jobs">Jobs</h2>
      <span class="tm-panel__meta bm-jobs__slots"><a class="tm-btn tm-btn--secondary tm-btn--sm" href="${schemasHref(r.ring_id)}" data-sc-kind="all" data-sc-state="all">Schemas</a>
        <label for="jobs-slots">Workers in all</label><input class="tm-input tm-input--sm tm-input--mono bm-job__workers" id="jobs-slots" type="number" min="1" max="${jobs.max_slots}" value="${jobs.slots}">
        ${(() => { const run = jobs.jobs.some((j) => !j.paused); return `<button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-job-pause-all="${run}" aria-label="${run ? "Pause all" : "Resume all"}" data-tm-tip="${run ? "Pause all" : "Resume all"}">${icon(run ? "pause" : "play")}</button>`; })()}
        <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-job-more-all aria-label="All errors" data-tm-tip="All errors">${icon("more")}</button></span></header>
    ${fresh}
    <div class="tm-panel__body tm-panel__body--flush"><ul class="tm-list">${rows}</ul></div>
  </section>`;
}

/* Errors of every job in one list, newest first; Retry retries them all. */
async function allErrorsDialog(ringId, jobs, reload) {
  const base = (j) => `/api/rings/${ringId}/ring-api/jobs/${encodeURIComponent(j.id)}`;
  let errors = [];
  try {
    const per = await Promise.all(jobs.map((j) => api("GET", `${base(j)}/errors?limit=200`).then((l) => l.map((e) => ({ ...e, job: j.title })))));
    errors = per.flat().sort((a, b) => (b.at || 0) - (a.at || 0));
  } catch (err) { toast({ tone: "danger", title: "Errors cannot be read", body: err.message }); }
  const list = errors.length
    ? `<ul class="tm-list bm-errors">${errors.map((e) => `<li class="tm-row bm-run"><span class="bm-run__text"><span class="tm-mono tm-truncate" data-tm-tip="${esc(e.label)}">${esc(e.label)}</span><span class="tm-meta tm-text-danger">${esc(e.message)}</span><span class="tm-meta">${esc(e.job)} · ${esc(clock(e.at))}</span></span></li>`).join("")}</ul>`
    : `<p class="tm-meta">No errors.</p>`;
  const d = dialog(`<form method="dialog">
    <div class="tm-dialog__head"><h2 class="tm-dialog__title">All jobs</h2>
      <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" value="cancel" formnovalidate aria-label="Close">${icon("plus", "bm-x")}</button></div>
    <div class="tm-dialog__body">${list}</div>
    <div class="tm-dialog__foot">
      ${errors.length ? `<button class="tm-btn tm-btn--outline" type="button" data-do="retry">Retry errors</button>` : ""}
      <button class="tm-btn tm-btn--primary" value="cancel">Close</button></div>
  </form>`, { wide: true });
  d.addEventListener("click", async (e) => {
    if (!e.target.closest("[data-do=retry]")) return;
    let n = 0;
    try { for (const j of jobs.filter((j) => j.errors)) n += (await api("POST", `${base(j)}/retry`)).retried; }
    catch (err) { return toast({ tone: "danger", title: "Not retried", body: err.message }); }
    toast({ tone: "success", title: `${plural(n, "file", "files")} to retry` });
    d.close();
    reload();
  });
}

async function jobDialog(ringId, job, reload) {
  if (!job) return;
  const base = `/api/rings/${ringId}/ring-api/jobs/${encodeURIComponent(job.id)}`;
  let errors = [];
  try { errors = await api("GET", `${base}/errors?limit=200`); } catch (err) { toast({ tone: "danger", title: "Errors cannot be read", body: err.message }); }
  const list = errors.length
    ? `<ul class="tm-list bm-errors">${errors.map((e) => `<li class="tm-row bm-run"><span class="bm-run__text"><span class="tm-mono tm-truncate" data-tm-tip="${esc(e.label)}">${esc(e.label)}</span><span class="tm-meta tm-text-danger">${esc(e.message)}</span><span class="tm-meta">${esc(clock(e.at))}</span></span></li>`).join("")}</ul>`
    : `<p class="tm-meta">No errors.</p>`;
  const meta = job.id.startsWith("meta-");
  const d = dialog(`<form method="dialog">
    <div class="tm-dialog__head"><h2 class="tm-dialog__title">${esc(job.title)}</h2>
      <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" value="cancel" formnovalidate aria-label="Close">${icon("plus", "bm-x")}</button></div>
    <div class="tm-dialog__body">${list}</div>
    <div class="tm-dialog__foot">
      ${meta ? `<button class="tm-btn tm-btn--danger-outline" type="button" data-do="rebuild">Read all again</button>` : ""}
      ${errors.length ? `<button class="tm-btn tm-btn--outline" type="button" data-do="retry">Retry errors</button>` : ""}
      <button class="tm-btn tm-btn--primary" value="cancel">Close</button></div>
  </form>`, { wide: true });
  d.addEventListener("click", async (e) => {
    const b = e.target.closest("[data-do]");
    if (!b) return;
    if (b.dataset.do === "rebuild") {
      const all = job.done + job.pending + job.waiting + (job.ignored || 0) + job.errors;
      if (!await confirmDialog({ title: `Read ${plural(all, "file", "files")} again?`, confirm: "Read again", danger: true })) return;
      try { await api("POST", `${base}/rebuild`); toast({ tone: "success", title: "Reading again" }); }
      catch (err) { return toast({ tone: "danger", title: "Not started", body: err.message }); }
    } else {
      try { const r = await api("POST", `${base}/retry`); toast({ tone: "success", title: `${plural(r.retried, "file", "files")} to retry` }); }
      catch (err) { return toast({ tone: "danger", title: "Not retried", body: err.message }); }
    }
    d.close();
    reload();
  });
}

const META_STATUS = {
  done: "Indexed",
  pending: "Not read yet",
  waiting: "Waits for a schema decision",
  none: "Nothing in the file",
  error: "Cannot be read",
};
const META_LABEL = {
  taken_at: "Taken", make: "Make", model: "Model", lens: "Lens", width: "Width", height: "Height",
  lat: "Latitude", lon: "Longitude", iso: "ISO", exposure: "Exposure", fnumber: "F-number", focal_mm: "Focal length (mm)",
  title: "Title", artist: "Artist", album: "Album", album_artist: "Album artist", track: "Track", year: "Year", genre: "Genre",
  duration_ms: "Duration (ms)", codec: "Codec", fps: "FPS", bitrate: "Bitrate",
  description: "Description",
};
/* XMP properties inside a picture, by their local name (Subdicta's first). */
const XMP_LABEL = {
  Dictation: "Note", DictationLanguage: "Note language", SourceAppLabel: "App", SourceApp: "App package",
  OcrText: "Text on screen", OcrEngine: "OCR engine", CapturedAt: "Captured", OriginalSize: "Original size",
  Crop: "Crop", CropRect: "Crop area", ScrollFrames: "Screens", Format: "Format", Quality: "Quality",
  Version: "Subdicta version", CreateDate: "Created", CreatorTool: "Creator tool",
};
const XMP_ORDER = ["Dictation", "SourceAppLabel"];
const xmpLocal = (n) => n.slice(n.lastIndexOf(":") + 1);

function xmpHtml(rows) {
  if (!rows?.length) return "";
  const rank = (r) => { const i = XMP_ORDER.indexOf(xmpLocal(r.name)); return i < 0 ? XMP_ORDER.length : i; };
  const sorted = [...rows].sort((a, b) => rank(a) - rank(b));
  const long = (r) => ["Dictation", "OcrText"].includes(xmpLocal(r.name)) && r.value.length > 120;
  const val = (r) => `<span class="bm-copyval" role="button" tabindex="0" title="Copy">${esc(r.value)}</span>`;
  const row = (r) => `<dt>${esc(XMP_LABEL[xmpLocal(r.name)] || r.name)}</dt>${long(r)
    ? `<dd class="bm-kv__text bm-note bm-clamp"><div class="bm-clamp__text">${val(r)}</div><button type="button" class="tm-btn tm-btn--ghost tm-btn--sm bm-clamp__btn" data-expand aria-expanded="false">${icon("chevronRight", "tm-icon--sm")}<span class="tm-num">${num(r.value.length)} chars</span></button></dd>`
    : `<dd class="bm-kv__text${xmpLocal(r.name) === "Dictation" ? " bm-note" : ""}">${val(r)}</dd>`}`;
  return `<dl class="bm-kv bm-kv--stack">${sorted.map(row).join("")}</dl>`;
}
/* A long note or screen text opens and closes in place. */
document.addEventListener("click", (e) => {
  const b = e.target.closest?.("[data-expand]");
  if (!b) return;
  const open = b.closest(".bm-clamp").classList.toggle("bm-clamp--open");
  b.setAttribute("aria-expanded", String(open));
});

function metaHtml(m, ringId) {
  const notes = m.notes?.length ? `<dl class="bm-kv bm-kv--stack">${m.notes.map((r) => `<dt>${esc(META_LABEL[r.name] || r.name)}</dt><dd class="bm-kv__text bm-note"><span class="bm-copyval" role="button" tabindex="0" title="Copy">${esc(r.value)}</span></dd>`).join("")}</dl>` : "";
  if (!m.kind) return notes ? `<h2 class="tm-label">Metadata</h2>${notes}` : "";
  const ix = m.indexed;
  const kv = (rows, label = (n) => n) => `<dl class="bm-kv bm-kv--stack">${rows.map((r) => `<dt>${esc(label(r.name))}</dt><dd class="tm-wrap-anywhere"><span class="bm-copyval" role="button" tabindex="0" title="Copy">${esc(r.value)}</span></dd>`).join("")}</dl>`;
  const value = (r) => r.name === "taken_at" && /^\d+$/.test(r.value) ? { ...r, value: fmtDate(Number(r.value), true) } : r;
  const state = ix ? META_STATUS[ix.status] || ix.status : "Not read yet";
  const schema = m.schema_name ? ` · <a href="${schemasHref(ringId)}">${esc(m.schema_name)}</a>` : ix?.status === "waiting" ? ` · <a href="${schemasHref(ringId)}">Decide</a>` : "";
  const err = ix?.error || m.read_error;
  const at = (n) => ix?.values?.find((r) => r.name === n)?.value;
  const [lat, lon] = [Number(at("lat")), Number(at("lon"))];
  const place = at("lat") != null && at("lon") != null && Number.isFinite(lat) && Number.isFinite(lon)
    ? `<a class="tm-btn tm-btn--outline tm-btn--sm bm-meta-map" href="${mapHref(ringId)}" data-map-at="${lat},${lon}">${icon("pin", "tm-icon--sm")}On the map</a>` : "";
  return `<h2 class="tm-label">Metadata</h2>
    <p class="tm-meta bm-meta-state">${esc(state)}${schema}</p>
    ${err ? `<p class="tm-meta tm-text-danger">${esc(err)}</p>` : ""}
    ${notes}
    ${ix?.values?.length ? kv(ix.values.map(value), (n) => META_LABEL[n] || n) : ""}
    ${place}
    ${ix?.extras?.length ? kv(ix.extras) : ""}
    ${m.all.length ? `<details class="bm-meta-all"><summary class="tm-label">In the file · ${m.all.length}</summary>${kv(m.all)}</details>` : ""}`;
}

/* ---------- Metadata schemas view ------------------------------------- */

const KIND_LABEL = { image: "Photos", video: "Videos", audio: "Audio" };

document.addEventListener("click", (e) => {
  const a = e.target.closest?.("a[data-sc-kind]");
  if (!a) return;
  setPref("bm-schemas-kind", a.dataset.scKind);
  setPref("bm-schemas-state", a.dataset.scState);
  setPref("bm-schemas-grouped", "0");
}, true);
/* "On the map" of a file: the map opens there, the place ringed. */
document.addEventListener("click", (e) => {
  const a = e.target.closest?.("a[data-map-at]");
  if (!a) return;
  const ringId = a.getAttribute("href").split("/")[2];
  const [lat, lon] = a.dataset.mapAt.split(",").map(Number);
  try {
    localStorage.setItem(`bm-map-view-${ringId}`, JSON.stringify({ lat, lon, z: 17 }));
    sessionStorage.setItem(`bm-map-mark-${ringId}`, JSON.stringify({ lat, lon }));
  } catch { /* private mode */ }
}, true);

function schemasView(ringId) {
  let root;
  let data = null;
  let error = null;
  /* Files of a reset or merged schema are read again in the background:
     look again a few times while their new schemas show up. */
  let settleTimers = [];
  const settle = () => {
    settleTimers.forEach(clearTimeout);
    settleTimers = [2000, 5000, 10000, 20000, 40000].map((ms) => setTimeout(() => { if (root?.isConnected) load(true); }, ms));
  };
  let shownName = null, dataJson = null, touched = 0, laterTimer = null;
  const render = (keep = false) => {
    const r = ringById(ringId);
    if (!r) { location.hash = "#/"; return; }
    shownName = r.name;
    clearTimeout(laterTimer);
    const kept = keep ? unsavedControls(root) : new Map();
    root.innerHTML = schemasHtml(r, data, error, { sampleFiles, examples, kindShown, sortBy, stateShown, grouped, threshold, groupEdits });
    restoreControls(root, kept);
    watchSamples();
  };
  /* A look from the background does not pull a list open under the
     pointer or a choice being made: it waits for a quiet moment. */
  const renderWhenQuiet = () => {
    clearTimeout(laterTimer);
    const busy = Date.now() - touched < 4000 || (root.contains(document.activeElement) && document.activeElement.matches("select, input, textarea"));
    if (busy) laterTimer = setTimeout(() => { if (root?.isConnected) renderWhenQuiet(); }, 2000);
    else render(true);
  };
  // Which schemas are shown and in what order (kept per browser).
  let kindShown = pref("bm-schemas-kind", "all");
  let sortBy = pref("bm-schemas-sort", "files");
  let stateShown = pref("bm-schemas-state", "new");
  // Similar schemas shown as groups to merge: the threshold, and per group
  // (by its first main's id) what the owner changed: { main, off: Set, name }.
  let grouped = pref("bm-schemas-grouped", "0") === "1";
  let threshold = Number(pref("bm-schemas-threshold", "80")) || 80;
  const groupEdits = new Map();
  const edit = (key) => {
    if (!groupEdits.has(key)) groupEdits.set(key, { off: new Set() });
    return groupEdits.get(key);
  };
  const mergeGroups = async (keys) => {
    const all = similarGroups(data.schemas.filter((s) => kindShown === "all" || s.kind === kindShown), threshold, groupEdits);
    const todo = all.filter((g) => keys.includes(g.key)).map((g) => ({ ...g, from: g.members.filter((s) => s !== g.main && !g.off.has(s.id)) }))
      .filter((g) => g.from.length);
    const n = todo.reduce((a, g) => a + g.from.length, 0);
    if (!n) return;
    const title = todo.length === 1
      ? `Merge ${plural(n, "schema", "schemas")} into “${todo[0].name || `Schema ${todo[0].main.id}`}”?`
      : `Merge ${plural(n, "schema", "schemas")} in ${num(todo.length)} groups?`;
    if (!await confirmDialog({ title, confirm: "Merge" })) return;
    let merged = 0, files = 0;
    try {
      for (const g of todo) {
        for (const s of g.from) {
          const r = await api("POST", `/api/rings/${ringId}/ring-api/meta/schemas/${s.id}/merge`, { into: g.main.id });
          merged++; files += r.requeued;
        }
        if ((g.name || null) !== (g.main.name || null)) {
          await api("PATCH", `/api/rings/${ringId}/ring-api/meta/schemas/${g.main.id}`, { name: g.name || null, description: g.main.description || null });
        }
        groupEdits.delete(g.key);
      }
    } catch (err) { toast({ tone: "danger", title: "Not merged", body: err.message }); }
    if (merged) toast({ tone: "success", title: `Merged ${plural(merged, "schema", "schemas")} · ${plural(files, "file", "files")} to read` });
    await load();
  };
  // Example values from one of a schema's files: id -> { i, values: Map }.
  const examples = new Map();
  const showExample = async (panel, step) => {
    const id = Number(panel.dataset.schema);
    const files = sampleFiles.get(id);
    if (!files?.length) return;
    const cur = examples.get(id);
    const i = cur ? (cur.i + step + files.length) % files.length : (step > 0 ? 0 : files.length - 1);
    const f = files[i];
    let values;
    try {
      const m = await api("GET", `/api/rings/${ringId}/ring-api/files/${f.ring_file_id ?? f.id}/meta`);
      values = new Map(m.all.map((x) => [x.name, x.value]));
      if (m.read_error) toast({ tone: "danger", title: "Not read", body: m.read_error });
    } catch (err) { toast({ tone: "danger", title: "Not read", body: err.message }); return; }
    examples.set(id, { i, values });
    if (panel.isConnected) paintExample(panel, files, examples.get(id));
  };
  // A schema's files are fetched when it comes into view (up to 50 each).
  const sampleFiles = new Map();
  let seen = null;
  const watchSamples = () => {
    seen?.disconnect();
    seen = new IntersectionObserver((entries) => {
      for (const en of entries) {
        if (!en.isIntersecting) continue;
        seen.unobserve(en.target);
        loadSamples(en.target);
      }
    }, { rootMargin: "400px" });
    for (const el of root.querySelectorAll("[data-schema-files]")) {
      if (!sampleFiles.has(Number(el.closest("[data-schema]").dataset.schema))) seen.observe(el);
    }
  };
  const loadSamples = async (el) => {
    const id = Number(el.closest("[data-schema]").dataset.schema);
    const sc = data?.schemas.find((s) => s.id === id);
    if (!sc?.samples?.length) return;
    try {
      const files = await api("GET", `/api/rings/${ringId}/files/by-ring-id?ids=${sc.samples.join(",")}`);
      sampleFiles.set(id, files);
      if (el.isConnected) el.innerHTML = schemaFilesHtml(ringId, sc, files);
    } catch (err) {
      if (el.isConnected) el.innerHTML = `<p class="tm-meta bm-pad tm-text-danger">${esc(err.message)}</p>`;
    }
  };
  const load = async (background = false) => {
    try { data = await api("GET", `/api/rings/${ringId}/ring-api/meta/schemas`); error = null; }
    catch (err) { error = err.message; }
    const json = JSON.stringify([data, error]);
    const same = json === dataJson;
    dataJson = json;
    if (!root?.isConnected) return;
    if (!background) render();
    else if (!same) renderWhenQuiet();
    // Newer fields of decided schemas are new for this look only.
    for (const sc of data?.schemas || []) {
      if (sc.state !== "new" && sc.fields.some((f) => !f.decided)) {
        api("POST", `/api/rings/${ringId}/ring-api/meta/schemas/${sc.id}/seen`).catch(() => {});
      }
    }
  };
  const choices = (panel) => [...panel.querySelectorAll("[data-field]")].map((sel) => ({ name: sel.dataset.field, target: sel.value || null }));
  return {
    mount(main) {
      root = document.createElement("div");
      root.className = "bm-page";
      main.append(root);
      for (const ev of ["pointerdown", "keydown", "input", "change"]) root.addEventListener(ev, () => { touched = Date.now(); }, true);
      root.addEventListener("change", async (e) => {
        if (e.target.matches("[data-schemas-sort]")) { sortBy = e.target.value; setPref("bm-schemas-sort", sortBy); return render(); }
        if (e.target.matches('input[name="sc-kind"]')) { kindShown = e.target.value; setPref("bm-schemas-kind", kindShown); return render(); }
        if (e.target.matches("[data-grouped]")) { grouped = e.target.checked; setPref("bm-schemas-grouped", grouped ? "1" : "0"); return render(); }
        if (e.target.matches("[data-threshold]")) { threshold = Number(e.target.value); setPref("bm-schemas-threshold", String(threshold)); groupEdits.clear(); return render(); }
        const g = e.target.closest("[data-group]");
        if (g && e.target.matches("[data-group-main]")) { edit(Number(g.dataset.group)).main = Number(e.target.value); return render(); }
        if (g && e.target.matches("[data-group-member]")) {
          const ed = edit(Number(g.dataset.group));
          const id = Number(e.target.value);
          if (e.target.checked) ed.off.delete(id); else ed.off.add(id);
          return render();
        }
        if (g && e.target.matches("[data-group-name]")) { edit(Number(g.dataset.group)).name = e.target.value.trim(); return; }
        if (e.target.matches("[data-keep]")) {
          const sel = e.target.parentElement.querySelector("[data-field]");
          sel.value = e.target.checked ? "extra" : "";
          return pickShown(sel);
        }
        if (e.target.matches("[data-field]")) return pickShown(e.target);
        if (e.target.matches('input[name="sc-state"]')) { stateShown = e.target.value; setPref("bm-schemas-state", stateShown); return render(); }
        // Name and description are kept as typed; a new schema stays new.
        const label = e.target.closest("[data-schema-name], [data-schema-desc]");
        if (!label) return;
        const panel = label.closest("[data-schema]");
        const id = Number(panel.dataset.schema);
        const name = panel.querySelector("[data-schema-name]").value.trim() || null;
        const description = panel.querySelector("[data-schema-desc]").value.trim() || null;
        try {
          await api("PATCH", `/api/rings/${ringId}/ring-api/meta/schemas/${id}`, { name, description });
          const sc = data?.schemas.find((s) => s.id === id);
          if (sc) Object.assign(sc, { name, description });
          toast({ tone: "success", title: "Saved" });
        } catch (err) { toast({ tone: "danger", title: "Not saved", body: err.message }); }
      });
      root.addEventListener("click", async (e) => {
        const ig = e.target.closest("[data-schema-ignore], [data-ignore-ones]");
        if (ig) {
          const ids = ig.dataset.ignoreOnes ? ig.dataset.ignoreOnes.split(",").map(Number) : [Number(ig.closest("[data-schema]").dataset.schema)];
          const on = ig.dataset.schemaIgnore !== "0";
          if (ig.dataset.ignoreOnes && !await confirmDialog({ title: `Ignore ${plural(ids.length, "schema", "schemas")}?`, confirm: "Ignore" })) return;
          ig.disabled = true;
          try {
            await api("POST", `/api/rings/${ringId}/ring-api/meta/schemas/ignore`, { ids, ignored: on });
            toast({ tone: "success", title: on ? `Ignored ${plural(ids.length, "schema", "schemas")}` : "Restored" });
          } catch (err) { toast({ tone: "danger", title: "Not changed", body: err.message }); }
          finally { ig.disabled = false; }
          return load();
        }
        const mg = e.target.closest("[data-group-merge]");
        if (mg) return mergeGroups([Number(mg.closest("[data-group]").dataset.group)]);
        if (e.target.closest("[data-groups-merge-all]")) {
          return mergeGroups([...root.querySelectorAll("[data-group]")].map((g) => Number(g.dataset.group)));
        }
        const ex = e.target.closest("[data-example]");
        if (ex) return showExample(ex.closest("[data-schema]"), Number(ex.dataset.example));
        const open = e.target.closest("[data-sample]");
        if (open) {
          const files = sampleFiles.get(Number(open.closest("[data-schema]").dataset.schema)) || [];
          const i = Number(open.dataset.sample);
          if (files[i]) viewer(ringId, files.slice(), i, { has: () => false, load: async () => files, changed: () => {} });
          return;
        }
        const b = e.target.closest("[data-schema-act]");
        if (!b) return;
        const panel = b.closest("[data-schema]");
        const id = panel.dataset.schema;
        const base = `/api/rings/${ringId}/ring-api/meta/schemas/${id}`;
        b.disabled = true;
        try {
          switch (b.dataset.schemaAct) {
            case "save": {
              const name = panel.querySelector("[data-schema-name]").value.trim() || null;
              const r = await api("PUT", base, { name, fields: choices(panel) });
              toast({ tone: "success", title: r.requeued ? `${plural(r.requeued, "file", "files")} to read` : "Saved" });
              break;
            }
            case "merge": {
              const into = panel.querySelector("[data-merge-into]").value;
              if (!into) return;
              const r = await api("POST", `${base}/merge`, { into: Number(into) });
              toast({ tone: "success", title: `Merged · ${plural(r.requeued, "file", "files")} to read` });
              settle();
              break;
            }
            case "forget": {
              const sc = data?.schemas?.find((x) => String(x.id) === String(id));
              const n = sc ? ` · ${plural(sc.files, "file", "files")}` : "";
              if (!await confirmDialog({ title: `Drop its choices and joins${n}?`, confirm: "Reset", danger: true })) return;
              await api("DELETE", base);
              toast({ tone: "success", title: "Reset" });
              settle();
              break;
            }
            case "all": case "none": {
              for (const sel of panel.querySelectorAll("[data-field]")) {
                sel.value = b.dataset.schemaAct === "all" ? (sel.value || "extra") : "";
                pickShown(sel);
              }
              return;
            }
          }
          await load();
        } catch (err) {
          toast({ tone: "danger", title: "Not saved", body: err.message });
        } finally { b.disabled = false; }
      });
      render();
      load();
    },
    // The Moon's status changed: only the Ring's name is shown from it.
    update() {
      const r = ringById(ringId);
      if (!r) { location.hash = "#/"; return; }
      if ((data || error) && r.name !== shownName) renderWhenQuiet();
    },
  };
}

/* Form controls changed but not saved, keyed by where they are (schema or
   group panel) and their data- attributes, to survive a new render. */
function controlKey(el) {
  const scope = el.closest("[data-schema], [data-group]");
  const at = [...el.attributes].filter((a) => a.name.startsWith("data-") && a.name !== "data-tm-tip").map((a) => `${a.name}=${a.value}`).join("&");
  return `${scope ? `${scope.dataset.schema ?? ""}/${scope.dataset.group ?? ""}` : ""}|${el.id}|${el.name || ""}|${at}`;
}
function unsavedControls(root) {
  const kept = new Map();
  for (const el of root.querySelectorAll("select, input, textarea")) {
    if (el.type === "radio") continue;
    let v;
    if (el.type === "checkbox") { if (el.checked !== el.defaultChecked) v = el.checked; }
    else if (el.tagName === "SELECT") { const d = [...el.options].find((o) => o.defaultSelected) || el.options[0]; if (d && el.value !== d.value) v = el.value; }
    else if (el.value !== el.defaultValue) v = el.value;
    const focused = el === document.activeElement;
    if (v !== undefined || focused) kept.set(controlKey(el), { v: v ?? (el.type === "checkbox" ? el.checked : el.value), focused, sel: focused ? caret(el) : null });
  }
  return kept;
}
function caret(el) {
  try { return el.selectionStart == null ? null : [el.selectionStart, el.selectionEnd]; } catch { return null; }
}
function restoreControls(root, kept) {
  if (!kept.size) return;
  for (const el of root.querySelectorAll("select, input, textarea")) {
    const k = kept.get(controlKey(el));
    if (!k) continue;
    if (el.type === "checkbox") el.checked = k.v;
    else if (el.tagName === "SELECT") { if ([...el.options].some((o) => o.value === k.v)) el.value = k.v; else continue; }
    else el.value = k.v;
    if (el.matches("[data-field]")) pickShown(el);
    if (k.focused) {
      el.focus({ preventScroll: true });
      if (k.sel) try { el.setSelectionRange(...k.sel); } catch { /* not a text field */ }
    }
  }
}

function schemaFilesHtml(ringId, sc, files, on) {
  if (!files) return `<div class="tm-skeleton bm-schema__wait"></div>`;
  if (!files.length) return `<p class="tm-meta bm-pad">Not on this computer's list</p>`;
  const more = sc.files > files.length ? `<p class="tm-meta bm-schema__more">${num(files.length)} of ${num(sc.files)}</p>` : "";
  return `<ul class="bm-schema__list">${files.map((f, i) => {
    const t = thumbUrl(ringId, f);
    return `<li><button type="button" class="bm-schema__file${i === on ? " bm-schema__file--on" : ""}" data-sample="${i}" title="${esc(f.ring_path)}">${t ? `<img src="${esc(t)}" alt="" loading="lazy" decoding="async">` : `<span class="bm-schema__noimg">${icon("file", "tm-icon--sm")}</span>`}<span class="tm-truncate">${esc(f.name)}</span></button></li>`;
  }).join("")}</ul>${more}`;
}

/* A field's checkbox and row follow its choice. */
function pickShown(sel) {
  const keep = sel.parentElement.querySelector("[data-keep]");
  if (keep) keep.checked = sel.value === "extra";
  sel.closest("tr")?.classList.toggle("bm-schema__off", !sel.value);
}

/* Shows one file's values in the Example column and marks the file. */
function paintExample(panel, files, ex) {
  for (const td of panel.querySelectorAll("[data-sample-of]")) td.innerHTML = exampleCell(ex.values.get(td.dataset.sampleOf));
  const pos = panel.querySelector("[data-example-pos]");
  if (pos) pos.textContent = `${ex.i + 1} / ${files.length}`;
  for (const b of panel.querySelectorAll("[data-sample]")) {
    const on = Number(b.dataset.sample) === ex.i;
    b.classList.toggle("bm-schema__file--on", on);
    if (on) b.scrollIntoView({ block: "nearest" });
  }
}

const exampleCell = (v) => `<span class="tm-truncate" data-tm-tip="${esc(v ?? "")}">${v == null ? '<span class="tm-muted">—</span>' : esc(v)}</span>`;

function schemaPanel(sc, data, ringId, opt) {
  const { sampleFiles, examples } = opt;
  const ex = examples.get(sc.id);
  const files = sampleFiles.get(sc.id);
  const option = (id, label, cur) => `<option value="${id}" ${id === cur ? "selected" : ""}>${esc(label)}</option>`;
  const common = data.targets.filter((t) => t.id !== "extra");
  // The field under its own name is set by the checkbox (a hidden option
  // shows it); the list offers the common fields.
  const opts = (cur, name) => `<option value="">—</option><option value="extra" hidden ${cur === "extra" ? "selected" : ""}>${esc(name)}</option>${common.map((t) => option(t.id, t.label, cur)).join("")}`;
  const rows = sc.fields.map((f) => {
    const cur = f.target ?? (f.decided ? null : f.suggested);
    return `<tr class="${cur ? "" : "bm-schema__off"}">
      <td class="tm-mono tm-table__primary">${esc(f.name)}${!f.decided && sc.state === "active" ? ' <span class="tm-badge tm-badge--warning">new</span>' : ""}</td>
      <td class="bm-schema__sample" data-sample-of="${esc(f.name)}">${exampleCell(ex ? ex.values.get(f.name) : f.sample)}</td>
      <td><span class="bm-schema__pick"><input type="checkbox" class="tm-check" data-keep aria-label="Keep ${esc(f.name)}" ${cur === "extra" ? "checked" : ""}><select class="tm-select tm-input--sm" data-field="${esc(f.name)}" aria-label="${esc(f.name)}">${opts(cur, f.name)}</select></span></td></tr>`;
  }).join("");
  const others = data.schemas.filter((o) => o.kind === sc.kind && o.id !== sc.id);
  const picked = sc.fields.filter((f) => f.target ?? (f.decided ? null : f.suggested)).length;
  return `<section class="tm-panel bm-span" data-schema="${sc.id}" aria-label="${esc(sc.name || `Schema ${sc.id}`)}">
    <header class="tm-panel__head bm-schema__head">
      <input class="tm-input tm-input--sm bm-schema__name" data-schema-name value="${esc(sc.name ?? "")}" placeholder="Schema ${sc.id}" aria-label="Name" maxlength="80">
      <input class="tm-input tm-input--sm bm-schema__desc" data-schema-desc value="${esc(sc.description ?? "")}" placeholder="Description" aria-label="Description" maxlength="300">
      <span class="tm-badge">${esc(KIND_LABEL[sc.kind] || sc.kind)}</span>
      ${sc.state === "new" ? (sc.ignored ? '<span class="tm-badge">Ignored</span>' : '<span class="tm-badge tm-badge--warning">New</span>') : ""}
      <span class="tm-panel__meta">${plural(sc.files, "file", "files")}${sc.waiting ? ` · ${num(sc.waiting)} waiting` : ""} · ${picked}/${sc.fields.length} fields${sc.sets > 1 ? ` · ${sc.sets} sets` : ""}</span>
    </header>
    ${sc.closest ? `<p class="tm-meta bm-schema__like${sc.closest.very_like ? " bm-schema__like--very" : ""}">${sc.closest.shared} of ${sc.closest.all} fields like <strong>${esc(sc.closest.name || `Schema ${sc.closest.id}`)}</strong>${sc.closest.active ? "" : " (new)"}</p>` : ""}
    <div class="tm-panel__body tm-panel__body--flush bm-schema__body"><div class="tm-table-wrap tm-table-wrap--flush"><table class="tm-table bm-schema">
      <thead><tr><th>Field</th><th><span class="bm-schema__exhead">Example${sc.samples?.length > 1 ? `<button type="button" class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" data-example="-1" aria-label="Previous file's values" data-tm-tip="Previous file's values">${icon("chevronLeft", "tm-icon--sm")}</button><span class="tm-num tm-meta" data-example-pos>${ex ? `${ex.i + 1} / ${files?.length ?? 0}` : ""}</span><button type="button" class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" data-example="1" aria-label="Next file's values" data-tm-tip="Next file's values">${icon("chevronRight", "tm-icon--sm")}</button>` : ""}</span></th><th>Index as</th></tr></thead><tbody>${rows}</tbody></table></div>
      <div class="bm-schema__side"><div class="bm-schema__files" data-schema-files aria-label="Files">${schemaFilesHtml(ringId, sc, files, ex?.i)}</div></div></div>
    <footer class="tm-panel__foot bm-schema__foot">
      <button class="tm-btn tm-btn--primary tm-btn--sm" type="button" data-schema-act="save">${sc.state === "new" ? "Index" : "Save"}</button>
      <button class="tm-btn tm-btn--ghost tm-btn--sm" type="button" data-schema-act="all">All</button>
      <button class="tm-btn tm-btn--ghost tm-btn--sm" type="button" data-schema-act="none">None</button>
      <span class="tm-toolbar__spacer"></span>
      ${others.length ? `<select class="tm-select tm-input--sm" data-merge-into aria-label="Merge into"><option value="">Merge into…</option>${others.map((o) => `<option value="${o.id}" ${o.id === sc.closest?.id ? "selected" : ""}>${esc(o.name || `Schema ${o.id}`)}${o.state === "new" ? " (new)" : ""}</option>`).join("")}</select>
        <button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-schema-act="merge">Merge</button>` : ""}
      ${sc.state === "new" ? `<button class="tm-btn tm-btn--ghost tm-btn--sm" type="button" data-schema-ignore="${sc.ignored ? "0" : "1"}">${sc.ignored ? "Restore" : "Ignore"}</button>` : ""}
      ${sc.state === "new" ? "" : `<button class="tm-btn tm-btn--ghost tm-btn--sm" type="button" data-schema-act="forget" data-tm-tip="Drops its choices; its files wait for a decision again">${icon("refresh", "tm-icon--sm")}Reset</button>`}
    </footer>
  </section>`;
}

function schemasHtml(r, data, error, opt) {
  const head = `<header class="tm-page-head"><div class="tm-page-head__text">
      <nav aria-label="Path"><ol class="tm-breadcrumbs bm-crumbs"><li><a href="${filesHref(r.ring_id)}">${esc(r.name)}</a></li><li><a href="${settingsHref(r.ring_id)}">Settings</a></li><li aria-current="page">Schemas</li></ol></nav>
      <h1 class="tm-page-title">Metadata schemas</h1></div></header>`;
  if (error) return `${head}<div class="tm-alert tm-alert--danger" role="alert"><div class="tm-alert__body">${esc(error)}</div></div>`;
  if (!data) return `${head}<div class="tm-skeleton" style="height:12rem"></div>`;
  if (!data.schemas.length) {
    return `${head}<div class="tm-state"><div class="tm-state__icon">${icon("info")}</div><h3 class="tm-state__title">No schemas yet</h3></div>`;
  }
  const counts = { all: data.schemas.length };
  for (const s of data.schemas) counts[s.kind] = (counts[s.kind] || 0) + 1;
  const kinds = ["all", "image", "video", "audio"].filter((k) => k === "all" || counts[k]);
  const kindShown = counts[opt.kindShown] ? opt.kindShown : "all";
  const label = (s) => (s.name || `Schema ${s.id}`).toLocaleLowerCase();
  const order = opt.sortBy === "name"
    ? (a, b) => label(a).localeCompare(label(b), undefined, { numeric: true }) || a.id - b.id
    : (a, b) => b.files - a.files || a.id - b.id;
  const ofKind = data.schemas.filter((s) => kindShown === "all" || s.kind === kindShown);
  const stateOf = (s) => (s.state !== "new" ? "active" : s.ignored ? "ignored" : "new");
  const states = { new: 0, active: 0, ignored: 0, all: ofKind.length };
  for (const s of ofKind) states[stateOf(s)]++;
  const stateShown = states[opt.stateShown] !== undefined ? opt.stateShown : "new";
  const shown = ofKind.filter((s) => stateShown === "all" || stateOf(s) === stateShown).sort(order);
  const STATE_LABEL = { new: "New", active: "Indexed", ignored: "Ignored", all: "All" };
  const ones = shown.filter((s) => stateOf(s) === "new" && s.files <= 1);
  const bar = `<div class="tm-toolbar bm-schema__bar">
      <fieldset class="tm-segmented tm-segmented--sm" aria-label="Kind"><legend class="tm-sr-only">Kind</legend>${kinds.map((k) => `<label class="tm-segmented__option"><input type="radio" name="sc-kind" value="${k}" ${k === kindShown ? "checked" : ""}>${k === "all" ? "All" : KIND_LABEL[k]}&nbsp;<span class="tm-num tm-meta">${counts[k]}</span></label>`).join("")}</fieldset>
      ${opt.grouped ? "" : `<fieldset class="tm-segmented tm-segmented--sm" aria-label="State"><legend class="tm-sr-only">State</legend>${["new", "active", "ignored", "all"].map((k) => `<label class="tm-segmented__option"><input type="radio" name="sc-state" value="${k}" ${k === stateShown ? "checked" : ""}>${STATE_LABEL[k]}&nbsp;<span class="tm-num tm-meta">${states[k]}</span></label>`).join("")}</fieldset>`}
      <label class="bm-schema__sort"><input type="checkbox" class="tm-switch" role="switch" data-grouped ${opt.grouped ? "checked" : ""}><span>Group similar</span></label>
      ${opt.grouped ? `<label class="tm-meta bm-schema__sort">Fields alike <select class="tm-select tm-input--sm" data-threshold aria-label="Fields alike">${[50, 60, 70, 80, 90, 100].map((v) => `<option value="${v}" ${v === opt.threshold ? "selected" : ""}>${v}%</option>`).join("")}</select></label>` : ""}
      ${!opt.grouped && ones.length ? `<button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-ignore-ones="${ones.map((s) => s.id).join(",")}">Ignore all with 1 file (${num(ones.length)})</button>` : ""}
      <span class="tm-toolbar__spacer"></span>
      ${opt.grouped ? "" : `<label class="tm-meta bm-schema__sort">Sort <select class="tm-select tm-input--sm" data-schemas-sort aria-label="Sort"><option value="files" ${opt.sortBy !== "name" ? "selected" : ""}>Most files</option><option value="name" ${opt.sortBy === "name" ? "selected" : ""}>Name</option></select></label>`}
    </div>`;
  if (opt.grouped) return `${head}${bar}${groupsHtml(ofKind, opt)}`;
  const fresh = shown.filter((s) => stateOf(s) === "new");
  const known = shown.filter((s) => stateOf(s) === "active");
  const aside = shown.filter((s) => stateOf(s) === "ignored");
  const group = (title, list) => list.length ? `<h2 class="tm-eyebrow bm-schema__group">${title} · ${list.length}</h2><div class="bm-grid">${list.map((s) => schemaPanel(s, data, r.ring_id, opt)).join("")}</div>` : "";
  return `${head}${bar}${group("New", fresh)}${group("Indexed", known)}${group("Ignored", aside)}`;
}

/* Field names alike: shared / all names of the two. */
function fieldsAlike(a, b) {
  let shared = 0;
  for (const n of a) if (b.has(n)) shared++;
  const all = a.size + b.size - shared;
  return { shared, all, pct: all ? Math.round((100 * shared) / all) : 100 };
}

/* Schemas of one kind in groups: each is compared with its group's main
   only (no chains). The main is an indexed one, else the one with most
   files; the owner may pick another, leave members out and rename. */
function similarGroups(list, threshold, edits) {
  const names = new Map(list.map((s) => [s.id, new Set(s.fields.map((f) => f.name))]));
  const rank = (a, b) => (a.state === "new") - (b.state === "new") || b.files - a.files || a.id - b.id;
  const left = [...list].sort(rank);
  const taken = new Set();
  const groups = [];
  for (const head of left) {
    if (taken.has(head.id)) continue;
    taken.add(head.id);
    const members = [head];
    for (const o of left) {
      if (taken.has(o.id) || o.kind !== head.kind) continue;
      if (fieldsAlike(names.get(head.id), names.get(o.id)).pct >= threshold) { members.push(o); taken.add(o.id); }
    }
    if (members.length < 2) continue;
    const ed = edits.get(head.id) || { off: new Set() };
    const main = members.find((s) => s.id === ed.main) || head;
    const off = new Set([...ed.off].filter((id) => id !== main.id));
    const like = new Map(members.map((s) => [s.id, fieldsAlike(names.get(s.id), names.get(main.id))]));
    groups.push({ key: head.id, members, main, off, like, name: ed.name ?? main.name ?? "" });
  }
  return groups.sort((a, b) => b.members.reduce((n, s) => n + s.files, 0) - a.members.reduce((n, s) => n + s.files, 0));
}

function groupsHtml(list, opt) {
  const groups = similarGroups(list, opt.threshold, opt.groupEdits);
  const merging = groups.reduce((n, g) => n + g.members.filter((s) => s !== g.main && !g.off.has(s.id)).length, 0);
  const label = (s) => esc(s.name || `Schema ${s.id}`);
  const summary = `<p class="bm-schema__bulk"><strong class="tm-num">${num(list.length)}</strong> schemas → <strong class="tm-num">${num(list.length - merging)}</strong> after merging
    ${groups.length > 1 && merging ? `<button class="tm-btn tm-btn--outline tm-btn--sm bm-ml" type="button" data-groups-merge-all>Merge all groups (${num(groups.length)})</button>` : ""}</p>`;
  if (!groups.length) return `${summary}<p class="tm-meta">No schemas this alike.</p>`;
  return `${summary}<div class="bm-grid">${groups.map((g) => {
    const names = [...new Set(g.members.map((s) => s.name).filter(Boolean))];
    const files = g.members.reduce((n, s) => n + s.files, 0);
    const n = g.members.filter((s) => s !== g.main && !g.off.has(s.id)).length;
    const rows = g.members.map((s) => {
      const isMain = s === g.main;
      const l = g.like.get(s.id);
      return `<tr class="${!isMain && g.off.has(s.id) ? "bm-schema__off" : ""}">
        <td><input type="checkbox" class="tm-check" data-group-member value="${s.id}" aria-label="Merge ${label(s)}" ${isMain || !g.off.has(s.id) ? "checked" : ""} ${isMain ? "disabled" : ""}></td>
        <td><input type="radio" class="tm-radio" name="main-${g.key}" data-group-main value="${s.id}" aria-label="Keep ${label(s)}" ${isMain ? "checked" : ""}></td>
        <td class="tm-table__primary">${label(s)}${s.state === "new" ? ' <span class="tm-badge tm-badge--warning">New</span>' : ' <span class="tm-badge">Indexed</span>'}${s.description ? ` <span class="tm-meta">${esc(s.description)}</span>` : ""}</td>
        <td class="tm-num">${num(s.files)}</td>
        <td class="tm-num tm-meta">${isMain ? "main" : `${l.shared} of ${l.all} · ${l.pct}%`}</td></tr>`;
    }).join("");
    return `<section class="tm-panel bm-span" data-group="${g.key}" aria-label="Group ${label(g.main)}">
      <header class="tm-panel__head bm-schema__head">
        <input class="tm-input tm-input--sm bm-schema__name" data-group-name list="gn-${g.key}" value="${esc(g.name)}" placeholder="Schema ${g.main.id}" aria-label="Name after merging" maxlength="80">
        <datalist id="gn-${g.key}">${names.map((x) => `<option value="${esc(x)}"></option>`).join("")}</datalist>
        <span class="tm-badge">${esc(KIND_LABEL[g.main.kind] || g.main.kind)}</span>
        <span class="tm-panel__meta">${plural(g.members.length, "schema", "schemas")} · ${plural(files, "file", "files")}</span>
      </header>
      <div class="tm-panel__body tm-panel__body--flush"><div class="tm-table-wrap tm-table-wrap--flush"><table class="tm-table bm-sgroup">
        <thead><tr><th>Merge</th><th>Keep</th><th>Schema</th><th>Files</th><th>Fields alike</th></tr></thead><tbody>${rows}</tbody></table></div></div>
      <footer class="tm-panel__foot bm-schema__foot"><button class="tm-btn tm-btn--primary tm-btn--sm" type="button" data-group-merge ${n ? "" : "disabled"}>Merge ${plural(n, "schema", "schemas")} into this</button></footer>
    </section>`;
  }).join("")}</div>`;
}

const TRIGGER = { start: "Start", files: "Files changed", timer: "Timer", manual: "Manual" };

function runSummary(h) {
  if (h.error) return h.error;
  const parts = [];
  if (h.uploaded) parts.push(`${plural(h.uploaded, "file", "files")} up · ${bytes(h.uploaded_bytes)}`);
  if (h.deduplicated) parts.push(`${num(h.deduplicated)} already there`);
  if (h.failed) parts.push(`${num(h.failed)} failed`);
  if (h.remaining) parts.push(`${num(h.remaining)} left`);
  if (!parts.length) parts.push(h.new_files || h.changed ? "Scanned" : "No changes");
  return parts.join(" · ");
}

/* Phone: one row per sync, with the Ring name in front. */
const runList = (h) => runRow(h, true);

function runRow(h, withRing = false) {
  return `<li class="tm-row bm-run">
    ${status(h.ok ? "complete" : "error", h.ok ? "OK" : "Failed", true)}
    <span class="bm-run__text">${withRing ? `<strong class="tm-truncate">${esc(h.ring_name)}</strong>` : ""}<span class="${h.ok ? "tm-truncate" : "tm-text-danger"}">${esc(runSummary(h))}</span>
    <span class="tm-meta">${esc(clock(h.at))} · ${esc(TRIGGER[h.trigger] || h.trigger)}${h.route ? ` · ${esc(h.route.toUpperCase())}` : ""} · ${dur(h.duration_ms)}</span></span>
  </li>`;
}

async function onRingClick(e, ringId) {
  const b = e.target.closest("[data-act]");
  if (!b) return;
  const r = ringById(ringId);
  if (!r) return;
  switch (b.dataset.act) {
    case "sync": return syncNow(b);
    case "add-folder": return addFolder(r);
    case "remove-folder": {
      const ok = await confirmDialog({
        title: "Stop watching this folder?",
        body: `${b.dataset.dir} will no longer be uploaded to ${r.name}. Files already on the Ring stay there and nothing on this computer is deleted.`,
        confirm: "Stop watching",
        danger: true,
      });
      if (!ok) return;
      return act(() => api("DELETE", `/api/folders/${b.dataset.id}`), "Folder removed");
    }
    case "rename-ring": {
      const name = await askText({ title: "Rename Ring", label: "Ring name", value: r.name, hint: "Local only." });
      if (name) return act(() => api("POST", `/api/rings/${r.ring_id}/rename`, { name }), "Ring renamed");
      return;
    }
    case "rename-device": {
      const name = await askText({ title: "Rename device folder", label: "Device folder", value: r.device_slug, hint: "Renamed on the Ring." });
      if (name) return act(() => api("POST", `/api/rings/${r.ring_id}/device-name`, { name }), "Renamed on the Ring");
      return;
    }
    case "forget": {
      const ok = await confirmDialog({
        title: `Forget ${r.name}?`,
        body: "This computer stops uploading to it and drops its watched folders. Files on the Ring stay. To use it again you need a new pairing code.",
        confirm: "Forget Ring",
        danger: true,
      });
      if (!ok) return;
      await act(() => api("POST", `/api/rings/${r.ring_id}/forget`), `${r.name} forgotten`);
      location.hash = "#/";
    }
  }
}

async function act(fn, done) {
  try {
    await fn();
    if (done) toast({ tone: "success", title: done });
  } catch (e) {
    toast({ tone: "danger", title: "That did not work", body: e.message });
  }
  await refresh();
}

async function syncNow(btn) {
  if (btn) btn.disabled = true;
  await act(() => api("POST", "/api/sync"));
  schedule();
}

/* ---------- Dialogs --------------------------------------------------- */

function dialog(html, { wide = false } = {}) {
  const d = document.createElement("dialog");
  d.className = `tm-dialog${wide ? " bm-dialog--wide" : ""}`;
  d.innerHTML = html;
  document.body.append(d);
  const trigger = document.activeElement;
  d.addEventListener("close", () => {
    d.remove();
    if (trigger?.isConnected) trigger.focus();
  });
  d.addEventListener("click", (e) => { if (e.target === d) d.close("cancel"); });
  init(d);
  d.showModal();
  return d;
}

function askText({ title, label, value = "", hint = "" }) {
  return new Promise((resolve) => {
    const d = dialog(`<form method="dialog">
      <div class="tm-dialog__head"><h2 class="tm-dialog__title">${esc(title)}</h2>
        <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" value="cancel" formnovalidate aria-label="Close">${icon("plus", "bm-x")}</button></div>
      <div class="tm-dialog__body"><div class="tm-field"><label class="tm-field__label" for="ask-v">${esc(label)}</label>
        <input class="tm-input" id="ask-v" name="v" value="${esc(value)}" required maxlength="80" autocomplete="off">
        ${hint ? `<span class="tm-field__hint">${esc(hint)}</span>` : ""}</div></div>
      <div class="tm-dialog__foot"><button class="tm-btn tm-btn--outline" value="cancel" formnovalidate>Cancel</button><button class="tm-btn tm-btn--primary" value="ok">Save</button></div>
    </form>`);
    const input = $("#ask-v", d);
    input.select();
    d.addEventListener("close", () => {
      const v = input.value.trim();
      resolve(d.returnValue === "ok" && v && v !== value ? v : null);
    });
  });
}

async function copyShareLink(url) {
  try {
    await navigator.clipboard.writeText(url);
    toast({ tone: "success", title: "Link copied" });
  } catch {
    const d = dialog(`<form method="dialog"><div class="tm-dialog__head"><h2 class="tm-dialog__title">Copy link</h2></div>
      <div class="tm-dialog__body"><input class="tm-input" aria-label="Share link" readonly value="${esc(url)}"></div>
      <div class="tm-dialog__foot"><button class="tm-btn">Close</button></div></form>`);
    d.querySelector("input").select();
  }
}

const shareApi = (ring, method, suffix = "", body) =>
  api(method, `/api/rings/${ring}/ring-api/shares${suffix}`, body);

const shareActive = (s, now = Date.now()) =>
  !s.revoked && (s.expires_at == null || s.expires_at * 1000 > now);

const notifySharesChanged = (ringId) =>
  window.dispatchEvent(new CustomEvent("bm-shares-changed", { detail: { ringId } }));

async function shareItem(ringId, path, fileId = null) {
  try {
    const current = await shareApi(ringId, "GET");
    if (!current.public_url) { location.hash = "#/settings"; return; }
    const existing = current.shares.filter((s) =>
      shareActive(s) && s.path === path && (fileId == null ? s.file_id == null : s.file_id === fileId)
    ).length;
    const d = dialog(`<form method="dialog">
      <div class="tm-dialog__head"><h2 class="tm-dialog__title">Share ${esc(path.split("/").at(-1))}</h2></div>
      <div class="tm-dialog__body bm-stack">
        ${existing ? `<p class="tm-meta">${plural(existing, "active link", "active links")} already exist for this item. Creating another adds an independent link.</p>` : ""}
        <label class="tm-field"><span class="tm-label">Expires after</span>
        <select class="tm-select" name="expiry"><option value="86400">1 day</option><option value="604800" selected>7 days</option>
        <option value="2592000">30 days</option><option value="">Never</option></select></label></div>
      <div class="tm-dialog__foot"><button class="tm-btn tm-btn--outline" value="cancel">Cancel</button>
      <button class="tm-btn tm-btn--primary" value="create">Create link</button></div></form>`);
    d.addEventListener("close", async () => {
      if (d.returnValue !== "create") return;
      const seconds = Number(d.querySelector("select").value) || null;
      try {
        const share = await shareApi(ringId, "POST", "", { path, file_id: fileId, valid_for_seconds: seconds });
        notifySharesChanged(ringId);
        const link = dialog(`<form method="dialog"><div class="tm-dialog__head"><h2 class="tm-dialog__title">Share link</h2></div>
          <div class="tm-dialog__body">
            ${share.online ? "" : '<p class="tm-meta">Link saved. It will work once the Ring reconnects to the share service.</p>'}
            <input class="tm-input" aria-label="Share link" readonly value="${esc(share.url)}"></div>
          <div class="tm-dialog__foot"><button type="button" class="tm-btn tm-btn--primary" data-copy-link>Copy link</button>
          <button class="tm-btn tm-btn--outline">Close</button></div></form>`);
        link.querySelector("[data-copy-link]").onclick = () => copyShareLink(share.url);
        link.querySelector("input").select();
      } catch (e) { toast({ tone: "danger", title: "Link could not be created", body: e.message }); }
    });
  } catch (e) { toast({ tone: "danger", title: "Sharing is unavailable", body: e.message }); }
}

function shareStatsLine(s) {
  const parts = [];
  if (s.visitors) parts.push(plural(s.visitors, "visitor", "visitors"));
  if (s.views) parts.push(plural(s.views, "view", "views"));
  if (s.downloads) parts.push(plural(s.downloads, "download", "downloads"));
  if (s.bytes_sent) parts.push(bytes(s.bytes_sent));
  if (s.last_accessed_at) parts.push(`last ${clock(s.last_accessed_at)}`);
  return parts.length ? parts.join(" · ") : "No visits yet";
}

function shareRow(ringId, s) {
  const slash = s.path.lastIndexOf("/");
  const name = s.path.slice(slash + 1);
  const dir = slash < 0 ? "" : s.path.slice(0, slash);
  const expiry = s.revoked ? "Revoked"
    : s.expires_at == null ? "Never expires"
    : s.expires_at * 1000 <= Date.now() ? "Expired"
    : `Expires ${clock(s.expires_at)}`;
  const live = shareActive(s);
  const file = s.file_id != null;
  const href = file ? `${filesHref(ringId, dir)}?show=${encodeURIComponent(name)}` : filesHref(ringId, s.path);
  const hasStats = (s.views || 0) > 0 || (s.downloads || 0) > 0;
  return `<li data-share-id="${s.id}"><div class="tm-row bm-share-row${live ? "" : " bm-share-row--dead"}">
    <span class="bm-filerow__thumb"${file ? ` data-share-thumb="${s.file_id}"` : ""}>${file ? fileGlyph({ name }) : icon("folder")}</span>
    <div class="bm-filerow__name"><a class="bm-share-row__link" href="${href}">${fileName(name)}</a>
      ${dir ? `<span class="tm-meta tm-truncate" data-tm-tip="${esc(s.path)}">${esc(dir)}/</span>` : ""}
      <span class="tm-meta tm-num bm-share-row__stats">${esc(shareStatsLine(s))}</span></div>
    <span class="tm-meta tm-num bm-share-row__meta">${plural(s.file_count, "file", "files")} · ${esc(expiry)}</span>
    <div class="bm-actions bm-share-row__actions">
      ${hasStats ? '<button type="button" class="tm-btn tm-btn--ghost tm-btn--sm" data-stats aria-expanded="false">Activity</button>' : ""}
      ${live ? `<button type="button" class="tm-btn tm-btn--outline tm-btn--sm" data-copy>Copy link</button>
      <a class="tm-btn tm-btn--ghost tm-btn--sm" target="_blank" rel="noopener noreferrer" href="${esc(s.url)}">Open</a>
      <button type="button" class="tm-btn tm-btn--ghost tm-btn--sm" data-revoke>Revoke</button>`
      : '<button type="button" class="tm-btn tm-btn--ghost tm-btn--sm" data-purge>Delete</button>'}
    </div>
  </div><div class="bm-share-activity" data-share-activity hidden></div></li>`;
}

function bindShares(ringId, root, onUpdate) {
  const panel = $("#fv-sharing", root);
  const browse = $("#fv-browse", root);
  const toggle = $('[data-act="shares"]', root);
  let entries = new Map();
  let thumbnails = new Map();
  let revision = 0;

  function addThumbnail(slot) {
    const src = thumbnails.get(Number(slot.dataset.shareThumb));
    if (!src) return;
    const img = document.createElement("img");
    img.alt = "";
    img.loading = "lazy";
    img.decoding = "async";
    img.addEventListener("load", () => slot.replaceChildren(img), { once: true });
    img.addEventListener("error", () => img.remove(), { once: true });
    img.src = src;
    slot.append(img);
  }

  async function loadThumbnails(at) {
    const ids = [...new Set([...entries.values()].flatMap((s) => s.file_id == null ? [] : [s.file_id]))];
    for (let offset = 0; offset < ids.length && at === revision && panel.isConnected; offset += 100) {
      const chunk = ids.slice(offset, offset + 100);
      let files;
      try {
        files = await api("GET", `/api/rings/${ringId}/files/by-ring-id?ids=${chunk.join(",")}`);
      } catch {
        return; // File icons remain when the local index is unavailable.
      }
      if (at !== revision || !panel.isConnected) return;
      for (const file of files) {
        const src = thumbUrl(ringId, file);
        if (!src) continue;
        thumbnails.set(file.ring_file_id, src);
        for (const slot of panel.querySelectorAll(`[data-share-thumb="${Number(file.ring_file_id)}"]`)) addThumbnail(slot);
      }
    }
  }

  async function load() {
    const at = ++revision;
    entries = new Map();
    thumbnails = new Map();
    panel.innerHTML = '<div class="tm-skeleton bm-skel"></div>';
    try {
      const current = await shareApi(ringId, "GET");
      if (at !== revision || !panel.isConnected) return;
      onUpdate?.(current.shares);
      entries = new Map(current.shares.map((share) => [share.id, share]));
      const service = !current.public_url
        ? 'Sharing is not configured. <a href="#/settings">Settings</a>'
        : current.online ? "Share service connected" : "Share service unavailable";
      const activeCount = current.shares.filter((s) => shareActive(s)).length;
      panel.innerHTML = `<div class="bm-section-meta tm-meta bm-found-head"><span>${plural(activeCount, "active share", "active shares")}${entries.size > activeCount ? ` · ${num(entries.size)} total` : ""}</span><span>${service}</span></div>
        ${entries.size
          ? `<ul class="tm-list bm-filelist" aria-label="Share links">${current.shares.map((s) => shareRow(ringId, s)).join("")}</ul>`
          : `<div class="tm-state"><div class="tm-state__icon">${icon("share")}</div><h2 class="tm-state__title">No share links yet</h2><p class="tm-state__body">Open a folder or file to create a read-only share link.</p></div>`}`;
      loadThumbnails(at);
    } catch (e) {
      if (at !== revision || !panel.isConnected) return;
      panel.innerHTML = `<div class="tm-state tm-state--error" role="alert"><h2 class="tm-state__title">Cannot list share links</h2><p class="tm-state__body">${esc(e.message)}</p></div>`;
    }
  }

  panel.addEventListener("click", async (e) => {
    const button = e.target.closest("[data-copy], [data-revoke], [data-purge], [data-stats]");
    if (!button) return;
    const row = button.closest("[data-share-id]");
    const item = entries.get(Number(row.dataset.shareId));
    if (!item) return;
    if (button.hasAttribute("data-copy")) {
      copyShareLink(item.url);
      return;
    }
    if (button.hasAttribute("data-stats")) {
      const box = row.querySelector("[data-share-activity]");
      if (!box) return;
      const open = box.hidden;
      box.hidden = !open;
      button.setAttribute("aria-expanded", String(open));
      if (!open) return;
      box.innerHTML = '<p class="tm-meta bm-pad">Loading activity…</p>';
      try {
        const stats = await shareApi(ringId, "GET", `/${item.id}/stats`);
        if (!box.isConnected || box.hidden) return;
        box.innerHTML = stats.length
          ? `<ul class="tm-list bm-share-activity__list">${stats.map((f) => {
              const p = [];
              if (f.views) p.push(plural(f.views, "view", "views"));
              if (f.downloads) p.push(plural(f.downloads, "download", "downloads"));
              if (f.bytes_sent) p.push(bytes(f.bytes_sent));
              return `<li class="tm-row bm-share-activity__row"><span class="tm-truncate">${f.rel_dir ? `<span class="tm-meta">${esc(f.rel_dir)}/</span>` : ""}${esc(f.name)}</span>
                <span class="tm-meta tm-num">${esc(p.join(" · "))} · ${esc(clock(f.last_accessed_at))}</span></li>`;
            }).join("")}</ul>`
          : '<p class="tm-meta bm-pad">No individual file activity yet.</p>';
      } catch (err) {
        if (box.isConnected) box.innerHTML = `<p class="tm-meta tm-text-danger bm-pad">${esc(err.message)}</p>`;
      }
      return;
    }
    if (button.hasAttribute("data-purge")) {
      const ok = await confirmDialog({
        title: "Delete share record?",
        body: `Removes this expired or revoked link and its activity counters for ${item.path.split("/").at(-1)}.`,
        confirm: "Delete",
        tone: "danger",
      });
      if (!ok) return;
      button.disabled = true;
      try {
        await shareApi(ringId, "DELETE", `/${item.id}?purge=true`);
        entries.delete(item.id);
        row.remove();
        toast({ tone: "success", title: "Share record deleted" });
        notifySharesChanged(ringId);
      } catch (err) {
        toast({ tone: "danger", title: "Could not delete share record", body: err.message });
        button.disabled = false;
      }
      return;
    }
    button.disabled = true;
    try {
      await shareApi(ringId, "DELETE", `/${item.id}`);
      if (entries.get(item.id) !== item || !row.isConnected) return;
      item.revoked = true;
      row.outerHTML = shareRow(ringId, item);
      const thumb = panel.querySelector(`[data-share-id="${item.id}"] [data-share-thumb]`);
      if (thumb) addThumbnail(thumb);
      toast({ tone: "success", title: "Share link revoked" });
      notifySharesChanged(ringId);
    } catch (e) {
      toast({ tone: "danger", title: "Sharing could not be updated", body: e.message });
      button.disabled = false;
    }
  });

  toggle.addEventListener("click", () => {
    const showing = panel.hidden;
    panel.hidden = !showing;
    browse.hidden = showing;
    toggle.setAttribute("aria-pressed", String(showing));
    toggle.classList.toggle("tm-btn--primary", showing);
    toggle.classList.toggle("tm-btn--outline", !showing);
    if (showing) load();
    else revision++;
  });

  return { reload: () => { if (!panel.hidden) load(); } };
}

/* Folder picker: the daemon lists directories, because a browser never
   reveals a folder's full path. */
async function addFolder(r) {
  let places = [];
  try { places = await api("GET", "/api/places"); } catch { /* none */ }
  let listing = null;
  let custom = false;
  const d = dialog(`<form method="dialog" class="bm-picker">
    <div class="tm-dialog__head"><h2 class="tm-dialog__title">Add a folder to ${esc(r.name)}</h2>
      <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" value="cancel" formnovalidate aria-label="Close">${icon("plus", "bm-x")}</button></div>
    <div class="tm-dialog__body">
      <div class="bm-places" role="group" aria-label="Places">${places.map((p) => `<button type="button" class="tm-chip" data-path="${esc(p.path)}">${esc(p.label)}</button>`).join("")}</div>
      <div class="bm-crumb"><button type="button" class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" data-up aria-label="Parent folder" data-tm-tip="Parent folder">${icon("up")}</button>
        <input class="tm-input tm-input--sm tm-input--mono" id="pk-path" aria-label="Folder path" autocomplete="off" spellcheck="false"></div>
      <div class="bm-dirlist" id="pk-list" aria-live="polite"></div>
      <div class="tm-field bm-mt"><label class="tm-field__label" for="pk-ring">Folder on the Ring</label>
        <input class="tm-input tm-input--mono" id="pk-ring" autocomplete="off" spellcheck="false">
        <span class="tm-field__hint">Where the files land on ${esc(r.name)}. Local files are never deleted.</span></div>
    </div>
    <div class="tm-dialog__foot"><button class="tm-btn tm-btn--outline" value="cancel" formnovalidate>Cancel</button>
      <button class="tm-btn tm-btn--primary" value="ok" id="pk-ok">${icon("check", "tm-icon--sm")}Watch this folder</button></div>
  </form>`, { wide: true });
  const list = $("#pk-list", d);
  const pathInput = $("#pk-path", d);
  const ringInput = $("#pk-ring", d);

  const setRingDefault = () => {
    if (!custom && listing) ringInput.value = `${r.device_slug}/${basename(listing.path)}`;
  };
  ringInput.addEventListener("input", () => { custom = true; });

  async function go(path) {
    list.setAttribute("aria-busy", "true");
    try {
      listing = await api("GET", `/api/dirs${path ? `?path=${encodeURIComponent(path)}` : ""}`);
      setFieldError(pathInput, "");
    } catch (e) {
      setFieldError(pathInput, e.message);
      list.removeAttribute("aria-busy");
      return;
    }
    pathInput.value = listing.path;
    pathInput.scrollLeft = pathInput.scrollWidth;
    $("[data-up]", d).disabled = !listing.parent;
    list.innerHTML = listing.dirs.length
      ? `<ul class="tm-list">${listing.dirs.map((x) => `<li><button type="button" class="tm-row tm-row--interactive bm-dir" data-path="${esc(x.path)}">${icon("folder")}<span class="tm-truncate">${esc(x.name)}</span>${icon("chevronRight", "tm-icon--sm bm-dir__go")}</button></li>`).join("")}</ul>
         ${listing.truncated ? `<p class="tm-meta bm-pad">Only the first ${num(listing.dirs.length)} folders are shown; type a path above.</p>` : ""}`
      : `<p class="tm-meta bm-pad">No subfolders. Choose this folder or go up.</p>`;
    list.removeAttribute("aria-busy");
    list.scrollTop = 0;
    setRingDefault();
  }

  d.addEventListener("click", (e) => {
    const p = e.target.closest("[data-path]");
    if (p) go(p.dataset.path);
    if (e.target.closest("[data-up]") && listing?.parent) go(listing.parent);
  });
  pathInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") { e.preventDefault(); go(pathInput.value.trim()); }
  });
  $("#pk-ok", d).addEventListener("click", async (e) => {
    e.preventDefault();
    if (!listing) return;
    const btn = e.currentTarget;
    btn.disabled = true;
    try {
      await api("POST", "/api/folders", { dir: listing.path, ring: r.ring_id, ring_folder: ringInput.value.trim() || null });
      d.close("ok");
      toast({ tone: "success", title: "Folder added", body: `${listing.path} → ${ringInput.value.trim()}. Uploading starts now.` });
      await refresh();
      schedule();
    } catch (err) {
      setFieldError(ringInput, err.message);
      btn.disabled = false;
    }
  });
  go(places.find((p) => p.label === "Pictures")?.path || null);
}

/* ---------- Files view ------------------------------------------------ */

const encodeDir = (dir) => dir.split("/").filter(Boolean).map(encodeURIComponent).join("/");
function decodeDir(s) {
  try { return s.split("/").filter(Boolean).map(decodeURIComponent).join("/"); } catch { return ""; }
}
const filesHref = (ringId, dir = "") => (dir ? `#/ring/${ringId}/files/${encodeDir(dir)}` : `#/ring/${ringId}`);
const settingsHref = (ringId) => `#/ring/${ringId}/settings`;
const trashHref = (ringId) => `#/ring/${ringId}/trash`;
const calendarHref = (ringId) => `#/ring/${ringId}/calendar`;
const mapHref = (ringId) => `#/ring/${ringId}/map`;
const schemasHref = (ringId) => `#/ring/${ringId}/schemas`;
/* The Ring folder of a file ("" at the top). */
const fileDir = (f) => f.ring_path.slice(0, Math.max(0, f.ring_path.length - f.name.length - 1));
/* Its folder, with the file picked out. */
const showHref = (ringId, f) => `${filesHref(ringId, fileDir(f))}?show=${encodeURIComponent(f.name)}`;

/* Where a file came from: the Android app that created it (a package name)
   or the address it was downloaded from. Same names as the Android app
   (android/.../FileSources.kt). */
const SOURCES = {
  "com.twitter.android": "X (Twitter)", "com.instagram.android": "Instagram",
  "com.facebook.katana": "Facebook", "com.facebook.orca": "Messenger", "com.whatsapp": "WhatsApp",
  "org.telegram.messenger": "Telegram", "org.thoughtcrime.securesms": "Signal", "com.discord": "Discord",
  "com.reddit.frontpage": "Reddit", "com.zhiliaoapp.musically": "TikTok", "com.snapchat.android": "Snapchat",
  "com.google.android.youtube": "YouTube", "com.android.chrome": "Chrome", "org.mozilla.firefox": "Firefox",
  "com.sec.android.app.sbrowser": "Samsung Internet", "com.android.providers.downloads": "Downloads",
  "com.android.providers.downloads.ui": "Downloads", "com.google.android.apps.docs": "Google Drive",
  "com.openai.chatgpt": "ChatGPT", "dji.mimo": "DJI Mimo", "com.sec.android.app.voicenote": "Voice Recorder",
  "com.sec.android.app.camera": "Camera", "com.google.android.GoogleCamera": "Camera",
  "com.samsung.android.app.smartcapture": "Screenshot", "com.android.systemui": "Screenshot",
  "com.google.android.apps.photos": "Google Photos",
};
const SOURCE_HOSTS = [["twimg.com", "X (Twitter)"], ["x.com", "X (Twitter)"], ["twitter.com", "X (Twitter)"],
  ["cdninstagram.com", "Instagram"], ["instagram.com", "Instagram"], ["fbcdn.net", "Facebook"],
  ["redd.it", "Reddit"], ["reddit.com", "Reddit"], ["youtube.com", "YouTube"], ["googlevideo.com", "YouTube"]];
function sourceLabel(s) {
  if (s.includes("://")) {
    let host = "";
    try { host = new URL(s).hostname.replace(/^www\./, ""); } catch { return s; }
    return SOURCE_HOSTS.find(([h]) => host === h || host.endsWith(`.${h}`))?.[1] || host;
  }
  return SOURCES[s] || s;
}
function sourceHtml(s) {
  const label = sourceLabel(s);
  const web = /^https?:\/\//.test(s);
  return `${web ? `<a href="${esc(s)}" target="_blank" rel="noopener noreferrer" title="${esc(s)}">${esc(label)}</a>` : esc(label)}`
    + (label !== s && !web ? ` <span class="tm-meta"><span class="bm-copyval" role="button" tabindex="0" title="Copy">${esc(s)}</span></span>` : "");
}

/* Right-click menu of a file: one popover for the page, placed at the
   pointer (or under the file for the keyboard's menu key). */
function fileMenu(ringId, f, at, actions) {
  let m = document.getElementById("bm-ctx");
  if (!m) {
    m = document.createElement("div");
    m.id = "bm-ctx";
    m.className = "tm-menu bm-ctx";
    // Manual: an "auto" popover is light-dismissed by the very mouse-up of
    // the right click that opened it. Closed here on a press elsewhere,
    // Escape, scroll or leaving the window.
    m.setAttribute("popover", "manual");
    m.setAttribute("role", "menu");
    document.body.append(m);
    const close = () => { if (m.matches(":popover-open")) m.hidePopover(); };
    document.addEventListener("pointerdown", (e) => { if (!m.contains(e.target)) close(); }, true);
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && m.matches(":popover-open")) { e.preventDefault(); close(); } }, true);
    addEventListener("scroll", close, true);
    addEventListener("blur", close);
    addEventListener("hashchange", close);
  }
  const item = (act, ic, label) => `<button type="button" class="tm-menu__item" role="menuitem" data-ctx="${act}">${icon(ic, "tm-icon--sm")}${label}</button>`;
  m.innerHTML = item("open", "image", "Open")
    + (actions.folder ? item("folder", "folder", "Show in folder") : "")
    + `<a class="tm-menu__item" role="menuitem" href="${contentUrl(ringId, f, true)}" download data-ctx="download">${icon("download", "tm-icon--sm")}Download</a>`
    + (actions.tag && f.state !== "local" ? item("tag", "tag", "Add tag…") : "")
    + (actions.trash && f.state !== "local" ? item("trash", "trash", f.trashed ? "Restore from the Trash" : "Move to Trash") : "")
    + `<div class="tm-menu__sep" role="separator"></div>`
    + item("name", "copy", "Copy name") + item("path", "copy", "Copy path on the Ring");
  m.onclick = (e) => {
    const b = e.target.closest("[data-ctx]");
    if (!b) return;
    const act = b.dataset.ctx;
    m.hidePopover();
    if (act === "open") actions.open();
    else if (act === "tag") actions.tag();
    else if (act === "trash") actions.trash();
    else if (act === "folder") location.hash = showHref(ringId, f);
    else if (act === "name" || act === "path") {
      navigator.clipboard?.writeText(act === "name" ? f.name : f.ring_path)
        .then(() => toast({ tone: "success", title: "Copied", body: act === "name" ? f.name : f.ring_path }))
        .catch(() => toast({ tone: "danger", title: "Cannot copy here" }));
    }
  };
  m.onkeydown = (e) => {
    const items = [...m.querySelectorAll("[data-ctx]")];
    const k = items.indexOf(document.activeElement);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      items[(k + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length].focus();
    }
  };
  if (!m.matches(":popover-open")) m.showPopover();
  const w = m.offsetWidth, h = m.offsetHeight;
  m.style.left = `${Math.max(4, Math.min(at.x, innerWidth - w - 4))}px`;
  m.style.top = `${Math.max(4, Math.min(at.y, innerHeight - h - 4))}px`;
  if (at.keyboard) m.querySelector("[data-ctx]").focus();
}

/* ---------- Tags ------------------------------------------------------ */

const TAG_VIA = {
  user: "Given by hand",
  folder: "From a tagged folder",
  rule: "From a rule",
  source: "From where the file came from",
};

/* Tags' colors as the Ring gave them (0..7, the first eight tags all
   differ), by lowercased name; filled from every folder page. */
const TAG_COLORS = new Map();
function learnTagColors(pairs) {
  for (const [t, c] of pairs || []) TAG_COLORS.set(t.toLowerCase(), c);
}
/* A tag's color, one of the 8 chart colors: the Ring's, else (a tag it has
   not colored yet) one from its name; the Android app picks the same. */
function tagColor(name) {
  const key = name.toLowerCase();
  let c = TAG_COLORS.get(key);
  if (c === undefined) {
    let h = 0;
    for (let i = 0; i < key.length; i++) h = (Math.imul(h, 31) + key.charCodeAt(i)) | 0;
    c = ((h % 8) + 8) % 8;
  }
  return `var(--tm-chart-${c + 1})`;
}
/* A tag's group is what comes before its last "/" (people in people/Anna).
   Whether chips show it is this browser's choice (Settings → Tags); the
   name stays whole everywhere else (and in the chip's tip). */
const tagGroups = () => pref("bm-tag-groups", "show") !== "hide";
const tagLabel = (name) => (tagGroups() ? name : name.slice(name.lastIndexOf("/") + 1));
const tagDot = (name) => `<span class="bm-tag__dot" style="background:${tagColor(name)}" aria-hidden="true"></span>`;

/* A tag chip; `remove` adds a × button that carries data-untag. */
function tagChip(name, via = "user", remove = false) {
  return `<span class="tm-chip bm-tag" data-name="${esc(name)}" data-via="${via}" data-tm-tip="${esc((tagLabel(name) === name ? "" : `${name} · `) + (TAG_VIA[via] || ""))}">${tagDot(name)}${via === "user" ? "" : `<span class="bm-tag__via" aria-hidden="true">${via === "source" ? "↗" : via === "folder" ? "▸" : "≈"}</span>`}${esc(tagLabel(name))}${remove
    ? `<button type="button" class="bm-tag__x" data-untag="${esc(name)}" aria-label="Take ${esc(name)} off">${icon("x", "tm-icon--sm")}</button>`
    : ""}</span>`;
}

async function knownTags(ringId) {
  try { return (await api("GET", `/api/rings/${ringId}/tags`)).map(([t]) => t); } catch { return []; }
}

/* Asks for a tag name (with the Ring's tags to pick from); resolves to
   { tag, rule } or null. `rule`: offer "also files that match later". */
async function askTag({ ringId, title, body = "", action = "Add", rule = null, names = null }) {
  const known = (names || await knownTags(ringId)).filter((t) => t.toLowerCase() !== HIDDEN_TAG.toLowerCase());
  // Hidden is picked only while hidden files show (they would vanish unseen).
  const list = hiddenShown() ? [HIDDEN_TAG, ...known] : known;
  return new Promise((resolve) => {
    const d = dialog(`<form method="dialog">
      <div class="tm-dialog__head"><h2 class="tm-dialog__title">${esc(title)}</h2>
        <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" value="cancel" formnovalidate aria-label="Close">${icon("plus", "bm-x")}</button></div>
      <div class="tm-dialog__body">${body ? `<p>${esc(body)}</p>` : ""}<div class="tm-field"><label class="tm-field__label" for="tag-v">Tag</label>
        <input class="tm-input" id="tag-v" name="v" required maxlength="120" autocomplete="off" placeholder="holidays, people/Anna"
          role="combobox" aria-autocomplete="list" aria-expanded="false">
        <span class="tm-field__hint">A “/” groups tags: people/Anna, people/Tom.</span></div>
        ${rule ? `<label class="bm-switchrow bm-mt"><input type="checkbox" id="tag-rule" ${rule.ok ? "" : "disabled"}><span>Also files that match later${rule.ok ? "" : ` <span class="tm-meta">(${esc(rule.why)})</span>`}</span></label>` : ""}</div>
      <div class="tm-dialog__foot"><button class="tm-btn tm-btn--outline" value="cancel" formnovalidate>Cancel</button><button class="tm-btn tm-btn--primary" value="ok">${esc(action)}</button></div>
    </form>`);
    const input = $("#tag-v", d);
    // "Trash" is the Ring's Trash, not a tag to give by name.
    input.addEventListener("input", () => {
      const v = input.value.trim().toLowerCase();
      input.setCustomValidity(v === TRASH_TAG.toLowerCase() ? "That is the Ring's Trash: use Move to Trash."
        : v === HIDDEN_TAG.toLowerCase() && !hiddenShown() ? "Show hidden files in Settings first." : "");
    });
    tagSuggest(input, list);
    input.focus();
    d.addEventListener("close", () => {
      const v = input.value.trim();
      resolve(d.returnValue === "ok" && v ? { tag: v, rule: !!$("#tag-rule", d)?.checked } : null);
    });
  });
}

/* The Ring's tags that match what is typed, in a The Mechanics listbox under
   the field (a <datalist> popup is the browser's own and cannot be styled).
   ↓/↑ move, Enter or a click picks, Esc closes the list only. */
function tagSuggest(input, names) {
  let list = null, unfollow = null, at = -1;
  const items = () => (list ? [...list.querySelectorAll('[role="option"]')] : []);
  const close = () => {
    unfollow?.(); unfollow = null;
    list?.remove(); list = null; at = -1;
    input.setAttribute("aria-expanded", "false");
  };
  const mark = (i) => {
    at = i;
    items().forEach((b, j) => b.setAttribute("aria-selected", String(j === i)));
    items()[i]?.scrollIntoView({ block: "nearest" });
  };
  const pick = (t) => { input.value = t; close(); input.focus(); };
  const open = () => {
    const v = input.value.trim().toLowerCase();
    const hits = names.filter((t) => t.toLowerCase().includes(v) && t.toLowerCase() !== v).slice(0, 50);
    if (!hits.length) return close();
    if (!list) {
      list = document.createElement("div");
      list.className = "tm-menu tm-listbox";
      list.setAttribute("role", "listbox");
      list.setAttribute("popover", "manual");
      list.setAttribute("aria-label", "Tags on the Ring");
      // Keep the focus in the field while clicking the list.
      list.addEventListener("pointerdown", (e) => e.preventDefault());
      list.addEventListener("click", (e) => { const b = e.target.closest("[data-pick]"); if (b) pick(b.dataset.pick); });
      input.closest("dialog").append(list);
      list.showPopover();
      unfollow = followAnchor(list, input, close);
      input.setAttribute("aria-expanded", "true");
    }
    list.innerHTML = hits.map((t) => `<button type="button" tabindex="-1" class="tm-menu__item tm-listbox__option" role="option" aria-selected="false" data-pick="${esc(t)}">${tagDot(t)}${esc(t)}</button>`).join("");
    at = -1;
    list.style.minWidth = `${input.offsetWidth}px`;
    anchorPopover(list, input);
  };
  input.addEventListener("input", open);
  input.addEventListener("focus", open);
  input.addEventListener("blur", () => setTimeout(close, 0));
  input.addEventListener("keydown", (e) => {
    const n = items().length;
    if (e.key === "ArrowDown") { e.preventDefault(); if (!list) open(); else if (n) mark(Math.min(n - 1, at + 1)); }
    else if (e.key === "ArrowUp" && list) { e.preventDefault(); mark(Math.max(0, at - 1)); }
    else if (e.key === "Enter" && list && at >= 0) { e.preventDefault(); pick(items()[at].dataset.pick); }
    else if (e.key === "Escape" && list) { e.preventDefault(); e.stopPropagation(); close(); }
  });
  input.closest("dialog").addEventListener("close", close);
}

/* Sends a tag change and says what it did, with Undo when it can be. */
async function tagChange(ringId, path, body, title, after, undoFor = 12000) {
  let r;
  try {
    r = await api("POST", `/api/rings/${ringId}/tags/${path}`, body);
  } catch (e) {
    toast({ tone: "danger", title: "Tags not changed", body: e.message });
    return null;
  }
  const left = r.not_on_ring ? `${plural(r.not_on_ring, "file", "files")} left out: not on the Ring yet.` : "";
  const el = toast({ tone: "success", title: title(r), body: left, timeout: r.batch ? undoFor : 5000 });
  if (r.batch) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "tm-btn tm-btn--outline tm-btn--sm";
    b.textContent = "Undo";
    b.addEventListener("click", async () => {
      b.disabled = true;
      try {
        const u = await api("POST", `/api/rings/${ringId}/tags/undo`, { batch: r.batch });
        el.remove();
        toast({ tone: "success", title: `Undone: ${plural(u.changed, "file", "files")} as before` });
        after?.();
      } catch (e) {
        toast({ tone: "danger", title: "Cannot undo", body: e.message });
      }
    });
    b.classList.add("bm-mt-sm");
    el.querySelector(".tm-alert__title")?.parentElement.append(b);
  }
  after?.();
  return r;
}

/* ---------- Trash ------------------------------------------------------ */

/* The Trash is a tag on the Ring (files stay where they are; folders and
   search leave them out). Whether to ask first is this browser's choice
   (Settings): never, always, or from a number of files (10 unless set). */
const TRASH_TAG = "Trash";
const HIDDEN_TAG = "Hidden";

/* How tag chips filter, this browser's choice (Settings): "one" — a click
   shows the files with that tag, a click on another switches to it, a
   second click lets it go; "combine" — a click asks for files with the
   tag, a second for files without it, a third lets it go, and several tags
   work together. */
const tagPick = () => pref("bm-tag-pick", "combine");
const trashAsk = () => pref("bm-trash-ask", "many");
const trashMin = () => Math.max(1, parseInt(pref("bm-trash-min", "10"), 10) || 10);
const askBeforeTrash = (n) => trashAsk() === "always" || (trashAsk() === "many" && n >= trashMin());

/* Files into the Trash (`add`) or out of it, by id or every match of a
   filter; Undo for 5 s. Resolves to the change, or null. */
async function trashFiles(ringId, { ids = null, filter = null, n, name = "", ringIds = false }, add, after) {
  const what = n === 1 && name ? `“${name}”` : plural(n, "file", "files");
  if (add && askBeforeTrash(n) && !await confirmDialog({
    title: `Move ${what} to the Trash?`,
    confirm: "Move to Trash",
  })) return null;
  const body = ids ? { ids, tag: TRASH_TAG, add, ...(ringIds ? { ring_ids: true } : {}) } : { ...filter, tag: TRASH_TAG, add };
  return tagChange(ringId, ids ? "files" : "found", body,
    (r) => add ? `Moved to the Trash: ${n === 1 && name ? name : plural(r.changed, "file", "files")}` : `Restored: ${n === 1 && name ? name : plural(r.changed, "file", "files")}`,
    after, 5000);
}

const FILTERS = [["all", "Everywhere"], ["local", "Local only"], ["synced", "Synced"], ["remote", "Ring only"]];
const FILTER_TIP = {
  all: "Every file this computer and the Ring know about",
  local: "Only on this computer, not uploaded yet",
  synced: "On this computer and on the Ring",
  remote: "Only on the Ring",
};
const PAGE = 200;
/* File types the daemon tells apart (entries.kind), in chip order. */
const KINDS = [["image", "Photos"], ["video", "Videos"], ["audio", "Audio"], ["document", "Docs"], ["archive", "Archives"], ["other", "Other"]];
/* Sorts with the way each starts (true: largest/newest first); `null`: one way only. */
const SORTS = [["date", "Date", true], ["taken", "Taken", true], ["name", "Name", false], ["size", "Size", true], ["type", "Type", null], ["added", "Added", null]];
/* The sort and its direction as the browse API takes them. */
function sortParam(sort, desc) {
  if (sort.startsWith("field:")) return { sort, desc };
  return {
    date: { sort: desc ? "newest" : "oldest" },
    taken: { sort: "field:taken_at", desc },
    name: { sort: desc ? "name-desc" : "name" },
    size: { sort: desc ? "largest" : "smallest" },
    type: { sort: "type" },
    added: { sort: "added" },
  }[sort] || { sort: "newest" };
}
/* Sorts saved by earlier versions. */
const OLD_SORTS = { newest: ["date", true], oldest: ["date", false], "name-desc": ["name", true], largest: ["size", true], smallest: ["size", false] };
const fieldLabel = (n) => META_LABEL[n] || n;
/* Metadata values as shown: dates without seconds, long durations in minutes. */
function fieldValue(name, v) {
  if (name === "duration_ms" && /^\d+$/.test(v)) { const s = Math.round(+v / 1000); return s < 60 ? `${s} s` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; }
  return v;
}
/* Browsers show these themselves; anything else (HEIC, RAW…) only as a thumbnail. */
const SHOWABLE = /^image\/(jpeg|png|gif|webp|avif|bmp)$/;
const pref = (k, d) => { try { return localStorage.getItem(k) || d; } catch { return d; } };
const setPref = (k, v) => { try { localStorage.setItem(k, v); } catch { /* private mode */ } };
/* Debug mode (Settings): playback timing in the viewer, and the daemon
   times file requests. Kept in this browser; the daemon is told on load. */
const debugOn = () => pref("bm-debug", "0") === "1";
const tellDebug = () => api("POST", "/api/debug", { on: debugOn() }).catch(() => {});

// A photo's screen-size preview, kept by the Ring (files only on this
// computer have none: their original is read from the disk here).
// The Ring keeps a screen preview of every picture but SVG (drawn as is).
const previewUrl = (ringId, f) => (f.state !== "local" && kind(f) === "image" && f.mime !== "image/svg+xml" ? `/api/rings/${ringId}/files/${f.id}/preview` : null);
const contentUrl = (ringId, f, download = false) => `/api/rings/${ringId}/files/${f.id}/content${download ? "?download=1" : ""}`;
// A file only on the Ring without a thumbnail yet (a library's, say) gets
// one when first shown: the Ring makes it on request.
const thumbUrl = (ringId, f) => (f.thumb ? `/api/rings/${ringId}/thumbs/${f.thumb}`
  : f.state === "remote" && /^(image|video)\//.test(f.mime || "") ? `/api/rings/${ringId}/files/${f.id}/thumb`
  : null);
/* Picture for a tile: the Ring's thumbnail, or the local file itself for a
   small image that was not uploaded yet (no thumbnail exists then). */
function tileImage(ringId, f) {
  const t = thumbUrl(ringId, f);
  if (t) return t;
  if (f.local_path && SHOWABLE.test(f.mime || "") && f.size < 15 << 20) return contentUrl(ringId, f);
  return null;
}
/* Material Symbols (outlined) file-type glyphs, 24×24, the same paths as
   Android's ui/FileIcons.kt (Apache-2.0, fonts.google.com/icons). */
const FILE_GLYPHS = {
  image: "M21 19V5C21 3.9 20.1 3 19 3H5C3.9 3 3 3.9 3 5V19C3 20.1 3.9 21 5 21H19C20.1 21 21 20.1 21 19ZM19 19H5V5H19V19ZM8.5 13.5L11 16.51L14.5 12L19 18H5L8.5 13.5Z",
  video: "M4 6.47L5.76 10H20V18H4V6.47M22 4H18L20 8H17L15 4H13L15 8H12L10 4H8L10 8H7L5 4H4C2.9 4 2.01 4.9 2.01 6L2 18C2 19.1 2.9 20 4 20H20C21.1 20 22 19.1 22 18V4Z",
  audio: "M12 3V13.55C11.41 13.21 10.73 13 10 13C7.79 13 6 14.79 6 17C6 19.21 7.79 21 10 21C12.21 21 14 19.21 14 17V7H18V3H12ZM10 19C8.9 19 8 18.1 8 17C8 15.9 8.9 15 10 15C11.1 15 12 15.9 12 17C12 18.1 11.1 19 10 19Z",
  document: "M8 16H16V18H8ZM8 12H16V14H8ZM14 2H6C4.9 2 4 2.9 4 4V20C4 21.1 4.89 22 5.99 22H18C19.1 22 20 21.1 20 20V8L14 2ZM18 20H6V4H13V9H18V20Z",
  archive: "M20 2H4C3 2 2 2.9 2 4V7.01C2 7.73 2.43 8.35 3 8.7V20C3 21.1 4.1 22 5 22H19C19.9 22 21 21.1 21 20V8.7C21.57 8.35 22 7.73 22 7.01V4C22 2.9 21 2 20 2ZM19 20H5V9H19V20ZM20 7H4V4H20V7ZM9 12H15V14H9Z",
  code: "M9.4 16.6L4.8 12L9.4 7.4L8 6L2 12L8 18L9.4 16.6ZM14.6 16.6L19.2 12L14.6 7.4L16 6L22 12L16 18L14.6 16.6Z",
  generic: "M14 2H6C4.9 2 4.01 2.9 4.01 4L4 20C4 21.1 4.89 22 5.99 22H18C19.1 22 20 21.1 20 20V8L14 2ZM18 20H6V4H13V9H18V20Z",
};

/* File types as on Android (media/MediaKind.kt, ui/FileIcons.kt): by MIME
   type when the Ring sent one, else by extension. */
const IMAGE_EXT = new Set(["jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "dng"]);
const VIDEO_EXT = new Set(["mp4", "m4v", "mov", "mkv", "webm", "3gp", "avi", "ts"]);
const AUDIO_EXT = new Set(["mp3", "m4a", "aac", "ogg", "opus", "flac", "wav", "amr"]);
const DOC_EXT = new Set(["pdf", "doc", "docx", "odt", "rtf", "txt", "md", "csv", "xls", "xlsx", "ods", "ppt", "pptx", "epub"]);
const ARCHIVE_EXT = new Set(["zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "apk"]);
const ARCHIVE_MIME = new Set(["application/zip", "application/gzip", "application/zstd", "application/x-tar", "application/x-7z-compressed"]);
const CODE_EXT = new Set(["kt", "kts", "java", "rs", "py", "js", "ts", "tsx", "jsx", "json", "toml", "yaml", "yml", "xml", "html", "css", "sh", "sql", "gpx", "c", "cpp", "h", "go"]);

function extOf(name) {
  const base = name.split("/").pop();
  const dot = base.lastIndexOf(".");
  return dot <= 0 ? "" : base.slice(dot + 1).toLowerCase();
}
/* "image", "video", "audio" or "file". */
function kind(f) {
  const m = f.mime || "";
  if (m.startsWith("image/")) return "image";
  if (m.startsWith("video/")) return "video";
  if (m.startsWith("audio/")) return "audio";
  if (m && m !== "application/octet-stream") return "file";
  const e = extOf(f.name);
  return IMAGE_EXT.has(e) ? "image" : VIDEO_EXT.has(e) ? "video" : AUDIO_EXT.has(e) ? "audio" : "file";
}
function glyphName(f) {
  const k = kind(f);
  if (k !== "file") return k;
  const m = f.mime || "";
  const e = extOf(f.name);
  if (m === "application/pdf" || m === "application/epub+zip" || m.startsWith("text/") || DOC_EXT.has(e)) return "document";
  if (ARCHIVE_EXT.has(e) || ARCHIVE_MIME.has(m)) return "archive";
  if (CODE_EXT.has(e)) return "code";
  return "generic";
}
const fileGlyph = (f, cls = "") =>
  `<svg class="tm-icon bm-glyph ${cls}" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="${FILE_GLYPHS[glyphName(f)]}"/></svg>`;
/* Type glyph with the extension under it, as on Android's placeholder tiles. */
const filePlaceholder = (f, cls = "") => {
  const e = extOf(f.name).slice(0, 4).toUpperCase();
  return `${fileGlyph(f, cls)}${e ? `<span class="bm-ext">${esc(e)}</span>` : ""}`;
};
/* A file name that keeps its extension visible when the rest is cut short. */
function fileName(name) {
  const dot = name.lastIndexOf(".");
  if (dot <= 0 || name.length - dot > 8) return `<span class="bm-fname"><span class="bm-fname__stem">${esc(name)}</span></span>`;
  return `<span class="bm-fname"><span class="bm-fname__stem">${esc(name.slice(0, dot))}</span><span class="bm-fname__ext">${esc(name.slice(dot))}</span></span>`;
}
const STATE_LABEL = { local: "Only here", synced: "Synced", remote: "Only on Ring" };
const STATE_MARK = { local: "pending", synced: "complete", remote: "none" };

/* A folder of a Ring, or (`inTrash`) the files in its Trash, from all of it. */
function filesView(ringId, dir, open = null, show = null, inTrash = false) {
  let binFolders = [];
  let root;
  let data = null;
  let files = [];
  let sharedFolders = new Set();
  let sharedFileIds = new Set();
  let sharedFilePaths = new Set();
  let sharesPanel = null;
  let onSharesChanged = null;
  const isFolderShared = (path) => sharedFolders.has(path);
  const isFileShared = (f) => (f.ring_file_id != null && sharedFileIds.has(f.ring_file_id)) || sharedFilePaths.has(f.ring_path);
  function applyShareList(list) {
    const now = Date.now();
    const folders = new Set();
    const ids = new Set();
    const paths = new Set();
    let active = 0;
    for (const s of list || []) {
      if (!shareActive(s, now)) continue;
      active++;
      if (s.file_id == null) folders.add(s.path);
      else { ids.add(s.file_id); paths.add(s.path); }
    }
    sharedFolders = folders;
    sharedFileIds = ids;
    sharedFilePaths = paths;
    const badge = $("#fv-shares-n", root);
    if (badge) {
      badge.textContent = active ? num(active) : "";
      badge.hidden = !active;
      const btn = $('[data-act="shares"]', root);
      const tip = active ? `Shared: ${plural(active, "active link", "active links")}` : "Shared";
      if (btn) { btn.dataset.tmTip = tip; btn.setAttribute("aria-label", tip); }
    }
    const sf = $('[data-act="share-folder"]', root);
    if (sf && dir) {
      const tip = folders.has(dir) ? "Share folder (already shared)" : "Share folder";
      sf.dataset.tmTip = tip;
      sf.setAttribute("aria-label", tip);
    }
    if (data && root?.isConnected) render();
  }
  async function loadSharesMeta() {
    if (inTrash) return;
    try {
      const res = await shareApi(ringId, "GET");
      if (root?.isConnected) applyShareList(res.shares);
    } catch { /* older Ring or offline */ }
  }
  // Coming to pick out a file: every state, or it might be filtered away.
  let filter = show || inTrash ? "all" : pref("bm-filter", "all");
  // The list at the top of a Ring: by when files reached it, or by their
  // own dates (both matter: a file copied in today may be days old).
  let recentBy = pref("bm-recent", "added") === "newest" ? "newest" : "added";
  let layout = pref("bm-layout", "grid");
  let sort = pref("bm-sort", "date");
  let sortDesc = pref("bm-sort-desc", "") ? pref("bm-sort-desc", "1") === "1" : true;
  if (OLD_SORTS[sort]) [sort, sortDesc] = OLD_SORTS[sort];
  if (!sort.startsWith("field:") && !SORTS.some(([id]) => id === sort)) sort = "date";
  // Metadata the files must have: field → values (any of them).
  const fieldSel = new Map();
  let fieldsOpen = false;
  let fieldFacets = null;
  let fieldFind = "";
  let fieldsSeq = 0;
  const fieldLines = () => [...fieldSel].flatMap(([n, vs]) => [...vs].map((v) => `${n}=${v}`)).join("\n");
  const fieldCount = () => [...fieldSel.values()].reduce((n, vs) => n + vs.size, 0);
  // Type, extension and name: any of them lists matches from the whole
  // subtree instead of the folder.
  let kindSel = "";
  let extSel = null;
  let words = "";
  let typing = 0;
  // Tags the files must have, and must not have.
  const tagsIn = new Set();
  const tagsOut = new Set();
  let allTags = false;
  // Tag chips in the order they had before a tag was picked.
  let tagOrder = [];
  const finding = () => !!(inTrash || kindSel || words || tagsIn.size || tagsOut.size || fieldSel.size);
  // The Ring's switches (Ring settings): tags shown, a Trash.
  const showTags = () => ringById(ringId)?.show_tags !== false;
  const showTrash = () => ringById(ringId)?.show_trash !== false;
  const filterBody = () => ({
    dir,
    state: filter === "all" ? null : filter,
    kind: kindSel || null,
    ext: kindSel && extSel !== null ? extSel : null,
    q: words || null,
    tags: [...tagsIn].join("\n") || null,
    not: [...tagsOut].join("\n") || null,
    fields: fieldLines() || null,
    trash: inTrash,
  });
  let loading = false;
  let seq = 0;
  let observer = null;
  let lastSyncAt;
  let libTimer = 0;

  async function load(more = false) {
    if (loading && more) return;
    loading = true;
    const my = ++seq;
    const offset = more ? files.length : 0;
    const q = new URLSearchParams({ dir, offset, limit: PAGE });
    if (filter !== "all") q.set("state", filter);
    const sp = sortParam(sort, sortDesc);
    if (sp.sort !== "newest") q.set("sort", sp.sort);
    if (sp.desc) q.set("desc", "true");
    if (kindSel) q.set("kind", kindSel);
    if (kindSel && extSel !== null) q.set("ext", extSel);
    if (words) q.set("q", words);
    if (tagsIn.size) q.set("tags", [...tagsIn].join("\n"));
    if (tagsOut.size) q.set("not", [...tagsOut].join("\n"));
    if (fieldSel.size) q.set("fields", fieldLines());
    if (recentBy !== "added") q.set("recent", recentBy);
    if (inTrash) q.set("trash", "true");
    try {
      // The Trash: its folders, whole, above its files (null: the Ring cannot say).
      const bin = inTrash && !more ? api("GET", `/api/rings/${ringId}/trash/folders`).catch(() => null) : null;
      const d = await api("GET", `/api/rings/${ringId}/browse?${q}`);
      if (bin) binFolders = await bin;
      if (my !== seq) return;
      data = d;
      learnTagColors(d.tag_colors);
      files = more ? files.concat(d.files) : d.files;
      render();
      if (!more && fieldsOpen) loadFields();
      if (show) {
        const j = files.findIndex((f) => f.name === show);
        if (j >= 0) { show = null; pickOut(j); }
        else if (d.total_files > files.length && files.length < 5000) { loading = false; return load(true); }
        else show = null;
      }
      if (open) {
        const j = files.findIndex((f) => f.name === open);
        if (j >= 0) { open = null; openAt(j); }
        else if (d.total_files > files.length && files.length < 5000) { loading = false; return load(true); }
        else open = null;
      }
    } catch (e) {
      if (my !== seq) return;
      root.querySelector("#fv-body").innerHTML = `<div class="tm-state tm-state--error" role="alert"><div class="tm-state__icon">${icon("info")}</div>
        <h2 class="tm-state__title">Cannot list this folder</h2><p class="tm-state__body">${esc(e.message)}</p></div>`;
    } finally {
      if (my === seq) loading = false;
    }
  }

  /* Scroll to a file and mark it for a moment ("Show in folder"). */
  function pickOut(i) {
    const el = $(`[data-i="${i}"]`, root);
    if (!el) return;
    el.scrollIntoView({ block: "center" });
    el.focus({ preventScroll: true });
    el.classList.add("bm-picked");
    setTimeout(() => el.classList.remove("bm-picked"), 2500);
    history.replaceState(history.state, "", location.hash.split("?")[0]);
  }

  function openRecent(i) {
    viewer(ringId, data.recent.slice(), i, { has: () => false, load: async () => data.recent, changed: () => load() });
  }

  function openAt(i) {
    viewer(ringId, files, i, {
      has: () => data.total_files > files.length,
      load: () => load(true).then(() => files),
      changed: () => load(),
    });
  }

  /* Sort list, its direction, and the metadata fields of what is shown. */
  function sortControls() {
    const field = sort.startsWith("field:") ? sort.slice(6) : null;
    const opts = SORTS.map(([id, label]) => [id, label]).concat(field ? [[sort, fieldLabel(field)]] : []);
    const way = sort.startsWith("field:") ? true : SORTS.find(([id]) => id === sort)?.[2] ?? null;
    return `<span class="bm-sortbox"><select class="tm-select tm-input--sm bm-sort" id="fv-sort" aria-label="Sort files">${opts.map(([id, label]) => `<option value="${esc(id)}" ${id === sort ? "selected" : ""}>${esc(label)}</option>`).join("")}</select>
      <button type="button" class="tm-btn tm-btn--outline tm-btn--icon tm-btn--sm" id="fv-dir" ${way === null ? "disabled" : ""} aria-label="${sortDesc ? "Descending" : "Ascending"}" data-tm-tip="${sortDesc ? "Descending" : "Ascending"}">${icon(sortDesc ? "down" : "up", "tm-icon--sm")}</button></span>
      <button type="button" class="tm-btn tm-btn--outline tm-btn--sm bm-iconcount" id="fv-fields" aria-expanded="${fieldsOpen}" hidden>${icon("fields", "tm-icon--sm")}Fields<span class="tm-badge tm-badge--count" id="fv-fields-n" hidden></span></button>`;
  }
  function renderSort() {
    const box = $(".bm-sortbox", root);
    if (!box) return;
    const tmp = document.createElement("div");
    tmp.innerHTML = sortControls();
    box.replaceWith(tmp.firstElementChild);
    renderFieldsButton();
  }
  function setSort(id, desc) {
    sort = id;
    sortDesc = desc;
    setPref("bm-sort", sort);
    setPref("bm-sort-desc", sortDesc ? "1" : "0");
    renderSort();
    load();
  }
  function renderFieldsButton() {
    const b = $("#fv-fields", root);
    if (!b) return;
    const n = fieldCount();
    b.hidden = !n && !fieldsOpen && !data?.fields?.length;
    b.setAttribute("aria-expanded", String(fieldsOpen));
    b.classList.toggle("tm-btn--active", fieldsOpen);
    const badge = $("#fv-fields-n", root);
    badge.textContent = n ? num(n) : "";
    badge.hidden = !n;
  }
  function pickField(name, value) {
    const vs = fieldSel.get(name) || new Set();
    if (vs.has(value)) vs.delete(value); else vs.add(value);
    if (vs.size) fieldSel.set(name, vs); else fieldSel.delete(name);
    load();
  }
  async function loadFields() {
    const my = ++fieldsSeq;
    const q = new URLSearchParams({ dir, limit: 12 });
    if (filter !== "all") q.set("state", filter);
    if (kindSel) q.set("kind", kindSel);
    if (kindSel && extSel !== null) q.set("ext", extSel);
    if (words) q.set("q", words);
    if (tagsIn.size) q.set("tags", [...tagsIn].join("\n"));
    if (tagsOut.size) q.set("not", [...tagsOut].join("\n"));
    if (fieldSel.size) q.set("fields", fieldLines());
    if (inTrash) q.set("trash", "true");
    try {
      const f = await api("GET", `/api/rings/${ringId}/fields?${q}`);
      if (my !== fieldsSeq || !fieldsOpen) return;
      fieldFacets = f;
    } catch (e) {
      if (my !== fieldsSeq) return;
      fieldFacets = { error: e.message };
    }
    renderFieldPanel();
  }
  /* The fields panel: each field of what is shown, its most used values
     (or its range when nearly every file has its own), and sorting by it. */
  function renderFieldPanel() {
    const box = $("#fv-fieldpanel", root);
    if (!box) return;
    if (!fieldsOpen) { box.innerHTML = ""; return; }
    const head = `<div class="bm-fields__head"><div class="tm-input-group bm-search"><span class="tm-affix">${icon("search", "tm-icon--sm")}</span>
      <input class="tm-input tm-input--sm" type="search" id="fv-fieldfind" placeholder="Fields" aria-label="Find a field" autocomplete="off" value="${esc(fieldFind)}"></div></div>`;
    let rows;
    if (!fieldFacets) rows = `<div class="tm-skeleton bm-skel bm-skel--sm"></div>`;
    else if (fieldFacets.error) rows = `<p class="tm-meta" role="alert">${esc(fieldFacets.error)}</p>`;
    else {
      const want = fieldFind.trim().toLowerCase();
      const shown = fieldFacets.filter((f) => !want || f.name.toLowerCase().includes(want) || fieldLabel(f.name).toLowerCase().includes(want));
      rows = shown.length ? `<ul class="tm-list bm-fields__list">${shown.map(fieldRow).join("")}</ul>` : `<p class="tm-meta">—</p>`;
    }
    const html = `<section class="tm-panel bm-fields" aria-label="Fields"><div class="tm-panel__body">${head}${rows}</div></section>`;
    // Keep the field search being typed in.
    const typingIn = document.activeElement?.id === "fv-fieldfind";
    const caretAt = typingIn ? document.activeElement.selectionStart : null;
    box.innerHTML = html;
    if (typingIn) { const i = $("#fv-fieldfind", root); i.focus(); i.setSelectionRange(caretAt, caretAt); }
  }
  function fieldRow(f) {
    const picked = fieldSel.get(f.name) || new Set();
    const sorted = sort === `field:${f.name}` || (sort === "taken" && f.name === "taken_at");
    // Nearly a value per file (dates, sizes): its range says more than its values.
    const many = f.distinct > f.values.length && (/^\d{4}-\d\d-\d\d/.test(f.min || "") || f.values.every(([, c]) => c <= 2));
    const vals = many && !picked.size
      ? `<span class="tm-meta tm-num">${esc(fieldValue(f.name, f.min ?? ""))} – ${esc(fieldValue(f.name, f.max ?? ""))}</span>`
      : `<div class="bm-chips">${f.values.map(([v, c]) => `<button type="button" class="tm-chip tm-chip--toggle" data-field="${esc(f.name)}" data-value="${esc(v)}" aria-pressed="${picked.has(v)}">${esc(fieldValue(f.name, v))} <span class="tm-num tm-meta">${num(c)}</span></button>`).join("")}${f.distinct > f.values.length ? `<span class="tm-meta tm-num">+${num(f.distinct - f.values.length)}</span>` : ""}</div>`;
    return `<li class="tm-row bm-fields__row"><span class="bm-fields__name tm-truncate" title="${esc(f.name)}">${esc(fieldLabel(f.name))} <span class="tm-num tm-meta">${num(f.files)}</span></span>
      <div class="bm-fields__vals">${vals}</div>
      <button type="button" class="tm-btn tm-btn--${sorted ? "outline" : "ghost"} tm-btn--icon tm-btn--sm" data-sortfield="${esc(f.name)}" aria-pressed="${sorted}" aria-label="Sort by ${esc(fieldLabel(f.name))}" data-tm-tip="Sort by ${esc(fieldLabel(f.name))}">${icon(sorted ? (sortDesc ? "down" : "up") : "sort", "tm-icon--sm")}</button></li>`;
  }

  function head(r) {
    const parts = dir ? dir.split("/") : [];
    // The root is labelled "All files", not the Ring's name: a Ring named like
    // a device folder (e.g. "desktop / desktop / …") reads as a nested folder.
    const crumbs = [`<li><a href="${filesHref(ringId)}">${icon("home", "tm-icon--sm")}All files</a></li>`]
      .concat(parts.map((p, i) => i === parts.length - 1
        ? `<li><span aria-current="page">${esc(p)}</span></li>`
        : `<li><a href="${filesHref(ringId, parts.slice(0, i + 1).join("/"))}">${esc(p)}</a></li>`));
    if (inTrash) return `<header class="tm-page-head">
      <div class="tm-page-head__text"><div class="tm-eyebrow tm-truncate">Files on ${esc(r.name)}</div>
        <h1 class="tm-page-title">Trash</h1>
</div>
      <div class="bm-actions"><a class="tm-btn tm-btn--outline tm-btn--icon" href="${settingsHref(ringId)}" aria-label="Status and settings of ${esc(r.name)}" data-tm-tip="Status and settings">${icon("settings")}</a></div></header>
      <div class="tm-toolbar bm-filebar">
        <div class="tm-input-group bm-search"><span class="tm-affix">${icon("search", "tm-icon--sm")}</span>
          <input class="tm-input tm-input--sm" type="search" id="fv-q" placeholder="Search names in the Trash" aria-label="Search file names in the Trash" autocomplete="off"></div>
        <span class="tm-toolbar__spacer"></span>
        ${sortControls()}
        <fieldset class="tm-segmented tm-segmented--sm" aria-label="Layout"><legend class="tm-sr-only">Layout</legend>
          <label class="tm-segmented__option" data-tm-tip="Thumbnails"><input type="radio" name="fv-layout" value="grid" ${layout === "grid" ? "checked" : ""}>${icon("grid", "tm-icon--sm")}<span class="tm-sr-only">Thumbnails</span></label>
          <label class="tm-segmented__option" data-tm-tip="List"><input type="radio" name="fv-layout" value="list" ${layout === "list" ? "checked" : ""}>${icon("list", "tm-icon--sm")}<span class="tm-sr-only">List</span></label>
        </fieldset>
      </div>
      <div id="fv-fieldpanel"></div>
      <div id="fv-kinds" class="bm-kinds"></div>
      <div id="fv-tags" class="bm-kinds"></div>
      <div id="fv-body" aria-live="polite"><div class="tm-skeleton bm-skel"></div></div>`;
    return `<header class="tm-page-head">
      <div class="tm-page-head__text"><div class="tm-eyebrow tm-truncate">${parts.length ? `Files on ${esc(r.name)}` : "Files"}</div>
        <h1 class="tm-page-title tm-truncate">${esc(parts.at(-1) || r.name)}</h1>
        ${parts.length ? `<nav aria-label="Folder path"><ol class="tm-breadcrumbs bm-crumbs">${crumbs.join("")}</ol></nav>` : `<p class="tm-meta-row" id="fv-meta">${ringMeta(r)}</p>`}</div>
      <div class="bm-actions">
        <a class="tm-btn tm-btn--outline tm-btn--icon" href="${calendarHref(ringId)}" aria-label="Calendar of ${esc(r.name)}" data-tm-tip="Calendar">${icon("calendar")}</a>
        <a class="tm-btn tm-btn--outline tm-btn--icon" href="${mapHref(ringId)}" aria-label="Map of ${esc(r.name)}" data-tm-tip="Map">${icon("pin")}</a>
        ${r.show_trash !== false ? `<a class="tm-btn tm-btn--outline tm-btn--icon bm-iconcount" href="${trashHref(ringId)}" id="fv-trash" aria-label="Trash of ${esc(r.name)}" data-tm-tip="Trash">${icon("trash")}<span class="tm-badge tm-badge--count" id="fv-trash-n" hidden></span></a>` : ""}
        ${parts.length ? `<button class="tm-btn tm-btn--outline tm-btn--icon" type="button" data-act="share-folder" aria-label="Share folder" data-tm-tip="Share folder">${icon("shareAdd")}</button>` : ""}
        <button class="tm-btn tm-btn--outline tm-btn--icon bm-iconcount" type="button" data-act="shares" aria-pressed="false" aria-label="Shared" data-tm-tip="Shared">${icon("share")}<span class="tm-badge tm-badge--count" id="fv-shares-n" hidden></span></button>
        ${parts.length && r.show_tags !== false ? `<button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-act="folder-tags" data-tm-tip="Tags every file in this folder and below gets, now and later">${icon("tag", "tm-icon--sm")}Folder tags</button>` : ""}
        <a class="tm-btn tm-btn--outline tm-btn--icon" href="${settingsHref(ringId)}" aria-label="Status and settings of ${esc(r.name)}" data-tm-tip="Status and settings">${icon("settings")}</a>
      </div></header>
      <div id="fv-status">${ringAlerts(r, true)}</div>
      <section id="fv-sharing" class="bm-page" aria-label="Shared" aria-live="polite" hidden></section>
      <div id="fv-browse" class="bm-page">
      <div class="tm-toolbar bm-filebar">
        <div class="tm-input-group bm-search"><span class="tm-affix">${icon("search", "tm-icon--sm")}</span>
          <input class="tm-input tm-input--sm" type="search" id="fv-q" placeholder="Search names here and below" aria-label="Search file names in this folder and its subfolders" autocomplete="off"></div>
        <span class="tm-toolbar__spacer"></span>
        <select class="tm-select tm-input--sm bm-sort" id="fv-state" aria-label="Where the files are" data-tm-tip="Where the files are: on this computer, on the Ring, or both">${FILTERS.map(([id, label]) => `<option value="${id}" ${id === filter ? "selected" : ""}>${label}</option>`).join("")}</select>
        ${sortControls()}
        <fieldset class="tm-segmented tm-segmented--sm" aria-label="Layout"><legend class="tm-sr-only">Layout</legend>
          <label class="tm-segmented__option" data-tm-tip="Thumbnails"><input type="radio" name="fv-layout" value="grid" ${layout === "grid" ? "checked" : ""}>${icon("grid", "tm-icon--sm")}<span class="tm-sr-only">Thumbnails</span></label>
          <label class="tm-segmented__option" data-tm-tip="List"><input type="radio" name="fv-layout" value="list" ${layout === "list" ? "checked" : ""}>${icon("list", "tm-icon--sm")}<span class="tm-sr-only">List</span></label>
        </fieldset>
      </div>
      <div id="fv-libs"></div>
      <div id="fv-fieldpanel"></div>
      <div id="fv-kinds" class="bm-kinds"></div>
      <div id="fv-tags" class="bm-kinds"></div>
      <div id="fv-body" aria-live="polite"><div class="tm-skeleton bm-skel"></div></div></div>`;
  }

  function render() {
    const r = ringById(ringId);
    for (const [id, label] of FILTERS) {
      const o = root.querySelector(`#fv-state option[value="${id}"]`);
      const text = `${label} · ${num(data.counts[id])}`;
      if (o && o.textContent !== text) o.textContent = text;
    }
    renderKinds();
    renderTags();
    renderFieldsButton();
    const tn = $("#fv-trash-n", root);
    if (tn) {
      tn.textContent = data.trash_count ? num(data.trash_count) : "";
      tn.hidden = !data.trash_count;
      const tip = data.trash_count ? `Trash: ${plural(data.trash_count, "file", "files")}` : "Trash (empty)";
      $("#fv-trash", root).dataset.tmTip = tip;
      $("#fv-trash", root).setAttribute("aria-label", tip);
    }
    const found = data.found;
    const folders = data.folders.length
      ? `<ul class="tm-list bm-tree">${data.folders.map((f) => `<li><a class="tm-row tm-row--interactive bm-tree__row" href="${filesHref(ringId, f.path)}">
          ${icon("folder", f.library ? "bm-folder--full" : "")}<span class="tm-truncate bm-tree__name">${esc(f.name)}</span>
          ${isFolderShared(f.path) ? `<span class="bm-shared-mark" data-tm-tip="Shared" aria-label="Shared">${icon("share", "tm-icon--sm")}</span>` : ""}
          <span class="tm-meta tm-num">${plural(f.files, "file", "files")} · ${bytes(f.bytes)}</span>${icon("chevronRight", "tm-icon--sm bm-dir__go")}</a></li>`).join("")}</ul>`
      : "";
    const more = data.total_files > files.length
      ? `<div class="bm-more" id="fv-more"><button class="tm-btn tm-btn--outline" type="button" data-act="more">Show more (${num(data.total_files - files.length)} left)</button></div>`
      : "";
    let list = "";
    if (files.length) {
      list = layout === "grid"
        ? `<ul class="bm-tiles">${files.map((f, i) => tile(f, i)).join("")}</ul>`
        : `<ul class="tm-list bm-filelist">${files.map((f, i) => fileRow(f, i)).join("")}</ul>`;
    }
    const bin = !inTrash ? ""
      : binFolders === null
      ? `<p class="tm-meta bm-section-meta">Folders in the Trash: the Ring is not reachable.</p>`
      : binFolders.length
      ? `<ul class="tm-list bm-tree">${binFolders.map((f) => `<li><div class="tm-row bm-tree__row">
          ${icon("folder")}<span class="tm-truncate bm-tree__name">${esc(f.dir.split("/").pop())}</span>
          <span class="tm-meta tm-truncate">in ${esc(f.dir.includes("/") ? f.dir.slice(0, f.dir.lastIndexOf("/")) : r?.name || "")} · ${plural(f.files, "file", "files")}</span>
          <button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-act="restore-folder" data-rule="${f.id}" data-dir="${esc(f.dir)}">Restore</button></div></li>`).join("")}</ul>`
      : "";
    const empty = inTrash && !files.length && !binFolders?.length && !kindSel && !words && !tagsIn.size && !tagsOut.size && !fieldSel.size
      ? `<div class="tm-state"><div class="tm-state__icon">${icon("trash")}</div><h2 class="tm-state__title">The Trash is empty</h2>
          <p class="tm-state__body">Files moved to the Trash show up here, with the folder each is in.</p></div>`
      : inTrash && binFolders?.length && !files.length ? ""
      : !data.folders.length && !files.length && found
      ? `<div class="tm-state"><div class="tm-state__icon">${icon("search")}</div><h2 class="tm-state__title">No matching files</h2>
          <p class="tm-state__body">Nothing ${dir ? "in this folder or below it" : "on this Ring"} matches${words ? ` “${esc(words)}”` : ""}${kindSel ? ` among ${esc(kindLabel(kindSel).toLowerCase())}` : ""}.</p>
          <button class="tm-btn tm-btn--outline" type="button" data-act="clear">Clear filters</button></div>`
      : !data.folders.length && !files.length
      ? `<div class="tm-state"><div class="tm-state__icon">${icon("folder")}</div><h2 class="tm-state__title">${filter === "all" ? "Nothing here yet" : `No ${FILTERS.find(([id]) => id === filter)[1].toLowerCase()} files here`}</h2>
          <p class="tm-state__body">${filter === "all" ? `Add a watched folder to ${esc(r?.name || "this Ring")} or wait for the next sync.` : "Choose “All” to see every file."}</p>
          ${filter === "all" && !dir && r?.has_token ? `<button class="tm-btn tm-btn--primary" type="button" data-act="add-folder">${icon("plus", "tm-icon--sm")}Add folder</button>` : ""}</div>`
      : "";
    const fileHead = !files.length ? ""
      : inTrash
      ? `<div class="bm-section-meta tm-meta bm-found-head"><span>${plural(data.total_files, "file", "files")} in the Trash</span>
          <span class="bm-found-head__acts"><button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-act="restore-all">${icon("refresh", "tm-icon--sm")}Restore ${data.total_files === 1 ? "it" : "all"}</button></span></div>`
      : found
      ? `<div class="bm-section-meta tm-meta bm-found-head"><span>${plural(data.total_files, "match", "matches")} ${dir ? "in this folder and below" : "on this Ring"}</span>
          <span class="bm-found-head__acts">${showTags() ? `<button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-act="tag-all">${icon("tag", "tm-icon--sm")}Tag all…</button>
          ${data.tags.length ? `<button class="tm-btn tm-btn--ghost tm-btn--sm" type="button" data-act="untag-all">Remove a tag…</button>` : ""}` : ""}
          ${showTrash() ? `<button class="tm-btn tm-btn--ghost tm-btn--sm" type="button" data-act="trash-all">${icon("trash", "tm-icon--sm")}Move all to Trash</button>` : ""}</span></div>`
      : `<div class="bm-section-meta tm-meta">${plural(data.total_files, "file", "files")} in this folder${data.folders.length ? ` · ${plural(data.folders.length, "folder", "folders")}` : ""}</div>`;
    // The top of a Ring: what reached it last, under the device folders.
    const recent = data.recent?.length
      ? `<section class="bm-recent" aria-labelledby="fv-recent-h"><div class="bm-recent__head"><span class="bm-section-meta tm-meta" id="fv-recent-h">${recentBy === "added" ? "Recently added" : "Recently created"}</span>
          <fieldset class="tm-segmented tm-segmented--sm" aria-label="Order by"><legend class="tm-sr-only">Order by</legend>
            <label class="tm-segmented__option" data-tm-tip="When the files reached the Ring"><input type="radio" name="fv-recent" value="added" ${recentBy === "added" ? "checked" : ""}>Added</label>
            <label class="tm-segmented__option" data-tm-tip="The file's own date (when it was made or last changed)"><input type="radio" name="fv-recent" value="newest" ${recentBy === "newest" ? "checked" : ""}>Created</label>
          </fieldset></div>
          <div class="tm-panel"><div class="tm-panel__body tm-panel__body--flush"><ul class="tm-list bm-recentlist">${data.recent.map(recentRow).join("")}</ul></div></div></section>`
      : "";
    $("#fv-body", root).innerHTML = `${bin ? `<section class="tm-panel" aria-label="Folders in the Trash"><div class="tm-panel__body tm-panel__body--flush">${bin}</div></section>` : ""}${folders ? `<section class="tm-panel" aria-label="Folders"><div class="tm-panel__body tm-panel__body--flush">${folders}</div></section>` : ""}${recent}${fileHead}${list}${more}${empty}`;
    watchMore();
  }

  const kindLabel = (k) => KINDS.find(([id]) => id === k)?.[1] || k;
  /* Type chips with counts for this folder and below; with a type picked,
     its extensions on a second line. */
  function renderKinds() {
    const box = $("#fv-kinds", root);
    const kinds = new Map(data.kinds);
    const total = data.kinds.reduce((n, [, c]) => n + c, 0);
    const chip = (attr, on, label, count, tip = "") =>
      `<button type="button" class="tm-chip tm-chip--toggle" ${attr} aria-pressed="${on}" ${tip ? `data-tm-tip="${esc(tip)}"` : ""}>${label}${count === null ? "" : ` <span class="tm-num tm-meta">${num(count)}</span>`}</button>`;
    let html = "";
    if (total) {
      // One row: the types, and right after the picked one its extensions.
      const exts = kindSel && data.exts.length > 1
        ? data.exts.map(([x, c]) => chip(`data-ext="${esc(x)}"`, extSel === x, x ? esc(x) : "no extension", c, extSel === x ? "Show every extension again" : `Only .${x || "(none)"}`).replace("tm-chip--toggle", "tm-chip--toggle bm-chip--ext")).join("")
        : "";
      html = `<div class="bm-chips" role="group" aria-label="File type">${chip('data-kind=""', !kindSel, "All types", null)}${KINDS.filter(([id]) => kinds.get(id) || id === kindSel)
        .map(([id, label]) => (kindSel === id && exts ? '<span class="bm-chipgroup">' : "") + chip(`data-kind="${id}"`, kindSel === id, label, kinds.get(id) || 0, kindSel === id ? (extSel !== null ? `Every ${label.toLowerCase()} extension` : "Show every type again") : `${label} in this folder and below`) + (kindSel === id && exts ? `${exts}</span>` : "")).join("")}</div>`;
    }
    if (box.innerHTML !== html) box.innerHTML = html;
  }

  /* Tag chips: the tags of what is listed (of this folder and below when
     not searching), most used first. A click asks for files with the tag;
     what the next clicks do is the "Tag filter" setting (tagPick). */
  function renderTags() {
    const box = $("#fv-tags", root);
    const picked = [...fieldSel].flatMap(([n, vs]) => [...vs].map((v) => `<span class="tm-chip bm-tag bm-chip--field" aria-pressed="true">${esc(fieldLabel(n))}: ${esc(fieldValue(n, v))}<button type="button" class="bm-tag__x" data-unfield="${esc(n)}" data-value="${esc(v)}" aria-label="Remove ${esc(fieldLabel(n))}: ${esc(v)}">${icon("x", "tm-icon--sm")}</button></span>`)).join("");
    if (!showTags()) { const html = picked ? `<div class="bm-chips" role="group" aria-label="Fields">${picked}</div>` : ""; if (box.innerHTML !== html) box.innerHTML = html; return; }
    const counts = new Map(data.tags);
    // The order stays as it was before any tag was picked, so picking one
    // moves nothing: tags without matches now stay in place, dimmed.
    if (!tagsIn.size && !tagsOut.size) tagOrder = data.tags.map(([t]) => t);
    const known = new Set(tagOrder);
    const order = [...tagOrder, ...[...tagsIn, ...tagsOut, ...counts.keys()].filter((t) => !known.has(t))];
    const LIMIT = 24;
    // Picked tags are always shown, even past the limit.
    const shown = allTags ? order : order.filter((t, i) => i < LIMIT || tagsIn.has(t) || tagsOut.has(t));
    const hidden = order.length - shown.length;
    const chip = (t) => {
      const on = tagsIn.has(t), off = tagsOut.has(t);
      const none = !on && !off && !counts.has(t);
      const tip = on ? (tagPick() === "one" ? "Let it go" : "Only files without it") : off ? "Let it go" : none ? "No matches with this tag" : "Only files with this tag";
      return `<button type="button" class="tm-chip tm-chip--toggle${off ? " bm-chip--not" : ""}${none ? " bm-chip--none" : ""}" data-tag="${esc(t)}" aria-pressed="${on || off}" data-tm-tip="${esc(tagLabel(t) === t ? tip : `${t} · ${tip}`)}">${tagDot(t)}${off ? "not " : ""}${esc(tagLabel(t))}${counts.has(t) && !off ? ` <span class="tm-num tm-meta">${num(counts.get(t))}</span>` : ""}</button>`;
    };
    const html = shown.length || picked
      ? `<div class="bm-chips" role="group" aria-label="Tags">${picked}${shown.map(chip).join("")}${hidden > 0 || allTags && order.length > LIMIT
        ? `<button type="button" class="tm-chip" data-act="all-tags">${allTags ? "Fewer" : `${num(hidden)} more`}</button>` : ""}</div>`
      : "";
    if (box.innerHTML !== html) box.innerHTML = html;
  }

  /* Tags of this folder (and those it gets from folders above it). */
  async function folderTags() {
    let rules;
    try { rules = await api("GET", `/api/rings/${ringId}/tags/rules`); } catch (e) { toast({ tone: "danger", title: "Cannot read the Ring's tags", body: e.message }); return; }
    const own = rules.filter((r) => r.folder && r.dir === dir);
    const above = rules.filter((r) => r.folder && dir.startsWith(`${r.dir}/`));
    const d = dialog(`<form method="dialog">
      <div class="tm-dialog__head"><h2 class="tm-dialog__title">Folder tags</h2>
        <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" value="cancel" formnovalidate aria-label="Close">${icon("plus", "bm-x")}</button></div>
      <div class="tm-dialog__body"><p>Every file in <span class="tm-mono">${esc(dir)}</span> and below gets these tags, also files that come later.</p>
        <div class="bm-chips bm-mt" id="ft-own">${own.length ? own.map((r) => `<span class="tm-chip bm-tag" data-tm-tip="${esc(r.tag)}">${tagDot(r.tag)}${esc(tagLabel(r.tag))} <span class="tm-meta tm-num">${num(r.files)}</span><button type="button" class="bm-tag__x" data-rule="${r.id}" aria-label="Remove ${esc(r.tag)} from this folder">${icon("x", "tm-icon--sm")}</button></span>`).join("") : '<span class="tm-meta">None yet.</span>'}</div>
        ${above.length ? `<p class="tm-meta bm-mt">From folders above: ${above.map((r) => `${esc(r.tag)} (${esc(r.dir)})`).join(", ")}</p>` : ""}</div>
      <div class="tm-dialog__foot"><button class="tm-btn tm-btn--outline" value="cancel" formnovalidate>Close</button><button class="tm-btn tm-btn--primary" type="button" data-act="ft-add">${icon("plus", "tm-icon--sm")}Add a tag</button></div>
    </form>`);
    d.addEventListener("click", async (e) => {
      if (e.target.closest('[data-act="ft-add"]')) {
        d.close();
        const a = await askTag({ ringId, title: "Tag this folder", body: `Every file in ${dir} and below, now and later.` });
        if (a) await tagChange(ringId, "folder", { dir, tag: a.tag }, (r) => `${a.tag}: ${plural(r.changed, "file", "files")} tagged`, () => load());
      }
    });
    d.querySelectorAll("[data-rule]").forEach((b) => b.addEventListener("click", async (e) => {
      e.stopPropagation();
      d.close();
      try {
        const r = await api("DELETE", `/api/rings/${ringId}/tags/rules/${b.dataset.rule}`);
        toast({ tone: "success", title: `Folder tag removed from ${plural(r.changed, "file", "files")}` });
        load();
      } catch (err) { toast({ tone: "danger", title: "Not removed", body: err.message }); }
    }));
  }

  /* Every match, not just the loaded ones, gets (or loses) a tag. */
  async function tagAll(add) {
    const n = plural(data.total_files, "file", "files");
    const why = filter !== "all" ? "not with “where the files are” set"
      : tagsIn.size || tagsOut.size ? "not with tags picked"
      : fieldSel.size ? "not with fields picked"
      : words.split(/\s+/).filter(Boolean).length > 1 ? "only with one word of the name"
      : "";
    const a = await askTag({
      ringId,
      title: add ? `Tag all ${n}` : `Remove a tag from ${n}`,
      action: add ? "Tag" : "Remove",
      names: add ? null : data.tags.map(([t]) => t),
      rule: add ? { ok: !why, why } : null,
    });
    if (!a) return;
    await tagChange(ringId, "found", { ...filterBody(), tag: a.tag, add, rule: add && a.rule },
      (r) => a.rule ? `Rule added: ${plural(r.changed, "file", "files")} tagged ${a.tag}` : `${a.tag}: ${plural(r.changed, "file", "files")} ${add ? "tagged" : "untagged"}`,
      () => load());
  }

  /* One file into the Trash, or (in the Trash) back out. */
  function trashOne(f) {
    if (f.state === "local") return toast({ tone: "info", title: "Not on the Ring yet", body: "Only files on the Ring go to the Trash." });
    return trashFiles(ringId, { ids: [f.id], n: 1, name: f.name }, !f.trashed, () => load());
  }

  /* Every match (not just the loaded ones) into the Trash, or out of it. */
  function trashAll(add) {
    return trashFiles(ringId, { filter: filterBody(), n: data.total_files }, add, () => load());
  }

  async function tagOne(f) {
    const a = await askTag({ ringId, title: `Tag ${f.name}` });
    if (a) await tagChange(ringId, "files", { ids: [f.id], tag: a.tag, add: true }, () => `Tagged ${a.tag}`, () => load());
  }

  function tile(f, i) {
    const img = tileImage(ringId, f);
    const k = kind(f);
    return `<li><button type="button" class="bm-tile" data-i="${i}" title="${esc(f.name)}" aria-label="${esc(f.name)}, ${bytes(f.size)}${f.state === "synced" ? "" : `, ${STATE_LABEL[f.state]}`}">
      <span class="tm-media tm-media--square bm-tile__media">${img ? `<img src="${img}" alt="" loading="lazy" decoding="async">` : `<span class="bm-tile__icon">${filePlaceholder(f, "tm-icon--lg")}<span class="bm-tile__iconname">${esc(f.name)}</span></span>`}
        ${isFileShared(f) ? `<span class="bm-tile__shared" data-tm-tip="Shared" aria-label="Shared">${icon("share", "tm-icon--sm")}</span>` : ""}
        ${k === "video" ? `<span class="bm-tile__play">${icon("video", "tm-icon--sm")}</span>` : ""}
        ${f.state === "local" ? `<span class="tm-badge tm-badge--pending bm-tile__state">${STATE_LABEL.local}</span>` : ""}</span>
      <span class="bm-tile__name">${fileName(f.name)}</span>${data.found ? `<span class="bm-tile__dir tm-meta tm-truncate">${esc(folderOf(f))}</span>` : ""}</button></li>`;
  }

  /* One line per file: they all are on the Ring, so no state badge. */
  function recentRow(f, j) {
    const img = tileImage(ringId, f);
    return `<li><button type="button" class="tm-row tm-row--interactive bm-recentrow" data-r="${j}" title="${esc(f.ring_path)}">
      <span class="bm-recentrow__thumb">${img ? `<img src="${img}" alt="" loading="lazy" decoding="async">` : fileGlyph(f)}</span>
      <span class="tm-truncate bm-recentrow__name">${esc(f.name)}${isFileShared(f) ? ` <span class="bm-shared-mark" data-tm-tip="Shared" aria-label="Shared">${icon("share", "tm-icon--sm")}</span>` : ""}</span>
      <span class="tm-meta tm-truncate bm-recentrow__dir">${esc(fileDir(f) || "/")}</span>
      <span class="tm-meta tm-num bm-recentrow__size">${bytes(f.size)}</span>
      <span class="tm-meta tm-num bm-recentrow__date" title="${f.added ? `Added ${esc(ago(f.added))} · ` : ""}created ${esc(fmtDate(f.mtime))}">${recentBy === "added"
        ? (f.added ? esc(fmtDate(f.added)) : "")
        : esc(fmtDate(f.mtime))}</span></button></li>`;
  }

  function fileRow(f, i, at = "i", withDir = data.found) {
    const img = tileImage(ringId, f);
    const k = kind(f);
    return `<li><button type="button" class="tm-row tm-row--interactive bm-filerow" data-${at}="${i}" title="${esc(f.name)}">
      <span class="bm-filerow__thumb">${img ? `<img src="${img}" alt="" loading="lazy" decoding="async">` : fileGlyph(f)}</span>
      <span class="bm-filerow__name"><span class="bm-filerow__title">${fileName(f.name)}${isFileShared(f) ? `<span class="bm-shared-mark" data-tm-tip="Shared" aria-label="Shared">${icon("share", "tm-icon--sm")}</span>` : ""}</span>${withDir ? `<span class="tm-meta tm-truncate">${esc(folderOf(f))}</span>` : ""}${f.last_error ? `<span class="tm-meta tm-text-danger tm-truncate">${esc(f.last_error)}</span>` : ""}</span>
      <span class="tm-meta tm-num bm-filerow__size">${bytes(f.size)}</span>
      <span class="tm-meta tm-num bm-filerow__date">${esc(fmtDate(f.mtime))}</span>
      <span class="bm-filerow__state">${rowState(f)}</span></button></li>`;
  }

  /* Most files are only on the Ring: say nothing for those, like the
     tiles. A copy on this computer, or a file not sent yet, is the news. */
  function rowState(f) {
    if (f.state === "local") return `<span class="tm-badge tm-badge--pending">${STATE_LABEL.local}</span>`;
    if (f.state === "synced") return `<span class="tm-meta" title="A copy is on this computer too">On this computer</span>`;
    return "";
  }

  /* Where a match lives, relative to the folder being searched. */
  function folderOf(f) {
    const d = f.ring_path.slice(0, f.ring_path.length - f.name.length).replace(/\/$/, "");
    const rel = dir && d.startsWith(`${dir}/`) ? d.slice(dir.length + 1) : d === dir ? "" : d;
    return rel ? `${rel}/` : "this folder";
  }

  /* Keys on the files: arrows go file by file (in the grid also up and
     down a row), Home / End to the first / last file of the folder. */
  async function moveFocus(e) {
    const items = () => [...root.querySelectorAll("#fv-body [data-i]")];
    let all = items();
    const at = all.indexOf(e.target.closest("[data-i]"));
    let to;
    const grid = layout === "grid" && !!e.target.closest(".bm-tiles");
    const cols = () => {
      const top = all[0].getBoundingClientRect().top;
      const n = all.findIndex((el) => el.getBoundingClientRect().top !== top);
      return n < 1 ? all.length : n;
    };
    switch (e.key) {
      case "ArrowRight": if (!grid) return; to = at + 1; break;
      case "ArrowLeft": if (!grid) return; to = at - 1; break;
      case "ArrowDown": to = at + (grid ? cols() : 1); break;
      case "ArrowUp": to = at - (grid ? cols() : 1); break;
      case "Home": to = 0; break;
      case "End": to = Infinity; break;
      default: return;
    }
    e.preventDefault();
    if (to === Infinity || to >= all.length) {
      // The rest of the folder first (pages load as you scroll).
      for (let n = 0; data && data.total_files > files.length && n < 50; n++) {
        const had = files.length;
        await load(true);
        if (files.length === had) break;
        if (to !== Infinity) break;
      }
      all = items();
    }
    to = Math.max(0, Math.min(all.length - 1, to === Infinity ? all.length - 1 : to));
    all[to]?.focus({ preventScroll: true });
    all[to]?.scrollIntoView({ block: "nearest" });
  }

  function watchMore() {
    observer?.disconnect();
    const m = $("#fv-more", root);
    if (!m || !("IntersectionObserver" in window)) return;
    observer = new IntersectionObserver((es) => { if (es.some((e) => e.isIntersecting)) load(true); }, { rootMargin: "600px" });
    observer.observe(m);
  }

  return {
    mount(main) {
      const r = ringById(ringId);
      root = document.createElement("div");
      root.className = "bm-page";
      root.innerHTML = head(r);
      main.append(root);
      if (!inTrash) {
        sharesPanel = bindShares(ringId, root, applyShareList);
        onSharesChanged = (e) => {
          if (e.detail?.ringId !== ringId) return;
          loadSharesMeta();
          sharesPanel?.reload();
        };
        window.addEventListener("bm-shares-changed", onSharesChanged);
      }
      root.addEventListener("change", (e) => {
        if (e.target.id === "fv-state") { filter = e.target.value; setPref("bm-filter", filter); load(); }
        if (e.target.name === "fv-layout") { layout = e.target.value; setPref("bm-layout", layout); render(); }
        if (e.target.name === "fv-recent") { recentBy = e.target.value; setPref("bm-recent", recentBy); load(); }
        if (e.target.id === "fv-sort") {
          const id = e.target.value;
          setSort(id, id.startsWith("field:") ? sortDesc : SORTS.find(([s]) => s === id)?.[2] ?? true);
        }
      });
      root.addEventListener("contextmenu", (e) => {
        const b = e.target.closest("[data-i], [data-r]");
        if (!b) return;
        e.preventDefault();
        const rec = b.dataset.r !== undefined;
        const i = +(rec ? b.dataset.r : b.dataset.i);
        const kb = e.button !== 2 && !e.clientX && !e.clientY;
        const r = b.getBoundingClientRect();
        fileMenu(ringId, rec ? data.recent[i] : files[i], kb ? { x: r.left + 8, y: r.top + 24, keyboard: true } : { x: e.clientX, y: e.clientY }, {
          open: () => (rec ? openRecent(i) : openAt(i)),
          folder: rec || data.found,
          tag: showTags() && (() => tagOne(rec ? data.recent[i] : files[i])),
          trash: (showTrash() || inTrash) && (() => trashOne(rec ? data.recent[i] : files[i])),
        });
      });
      root.addEventListener("input", (e) => {
        if (e.target.id === "fv-fieldfind") { fieldFind = e.target.value; renderFieldPanel(); return; }
        if (e.target.id !== "fv-q") return;
        clearTimeout(typing);
        typing = setTimeout(() => {
          const w = e.target.value.trim();
          if (w !== words) { words = w; load(); }
        }, 250);
      });
      root.addEventListener("keydown", (e) => {
        // Delete: the focused file into the Trash (not out of it: Restore does that).
        const on = e.target.closest?.("#fv-body [data-i], #fv-body [data-r]");
        if (on && e.key === "Delete" && !inTrash && showTrash() && !e.altKey && !e.ctrlKey && !e.metaKey) {
          e.preventDefault();
          const f = on.dataset.r !== undefined ? data.recent[+on.dataset.r] : files[+on.dataset.i];
          if (f && !f.trashed) trashOne(f);
          return;
        }
        if (e.target.closest?.("#fv-body [data-i]") && !e.altKey && !e.ctrlKey && !e.metaKey) return moveFocus(e);
        if (e.target.id === "fv-q" && e.key === "Escape" && e.target.value) {
          e.preventDefault(); e.stopPropagation();
          e.target.value = ""; clearTimeout(typing);
          if (words) { words = ""; load(); }
        }
      });
      root.addEventListener("click", (e) => {
        if (e.target.closest("#fv-dir")) return setSort(sort, !sortDesc);
        if (e.target.closest("#fv-fields")) {
          fieldsOpen = !fieldsOpen;
          fieldFacets = null;
          renderFieldsButton();
          renderFieldPanel();
          if (fieldsOpen) loadFields();
          return;
        }
        const fv = e.target.closest("[data-field]");
        if (fv) return pickField(fv.dataset.field, fv.dataset.value);
        const fx = e.target.closest("[data-unfield]");
        if (fx) return pickField(fx.dataset.unfield, fx.dataset.value);
        const sf = e.target.closest("[data-sortfield]");
        if (sf) {
          const id = sf.dataset.sortfield === "taken_at" ? "taken" : `field:${sf.dataset.sortfield}`;
          return setSort(id, sort === id ? !sortDesc : id === "taken");
        }
        const t = e.target.closest("[data-tag]");
        if (t) {
          const name = t.dataset.tag;
          if (tagPick() === "one") {
            const was = tagsIn.has(name) || tagsOut.has(name);
            tagsIn.clear(); tagsOut.clear();
            if (!was) tagsIn.add(name);
          } else if (tagsIn.has(name)) { tagsIn.delete(name); tagsOut.add(name); }
          else if (tagsOut.has(name)) tagsOut.delete(name);
          else tagsIn.add(name);
          load();
          return;
        }
        const c = e.target.closest("[data-kind], [data-ext]");
        if (c) {
          if (c.dataset.kind !== undefined) {
            if (kindSel === c.dataset.kind && extSel !== null) extSel = null;
            else { kindSel = kindSel === c.dataset.kind ? "" : c.dataset.kind; extSel = null; }
          }
          else extSel = extSel === c.dataset.ext ? null : c.dataset.ext;
          load();
          return;
        }
        const b = e.target.closest("[data-i], [data-r], [data-act]");
        if (!b) return;
        if (b.dataset.act === "lib-hide") { setPref(b.dataset.key, b.dataset.at); loadLibs(); return; }
        if (b.dataset.act === "all-tags") { allTags = !allTags; renderTags(); return; }
        if (b.dataset.act === "tag-all") return tagAll(true);
        if (b.dataset.act === "untag-all") return tagAll(false);
        if (b.dataset.act === "folder-tags") return folderTags();
        if (b.dataset.act === "share-folder") return shareItem(ringId, dir);
        if (b.dataset.act === "shares") return;
        if (b.dataset.act === "trash-all") return trashAll(true);
        if (b.dataset.act === "restore-all") return trashAll(false);
        if (b.dataset.act === "restore-folder") {
          b.disabled = true;
          return api("DELETE", `/api/rings/${ringId}/tags/rules/${b.dataset.rule}`)
            .then(() => toast({ tone: "success", title: `Restored: ${b.dataset.dir.split("/").pop()}` }))
            .catch((err) => toast({ tone: "danger", title: "Not restored", body: err.message }))
            .finally(() => load());
        }
        if (b.dataset.act === "clear") {
          kindSel = ""; extSel = null; words = ""; tagsIn.clear(); tagsOut.clear(); fieldSel.clear();
          const box = $("#fv-q", root); if (box) box.value = "";
          load();
        } else if (b.dataset.act === "add-folder") { const r = ringById(ringId); if (r) addFolder(r); }
        else if (b.dataset.act === "more") load(true);
        else if (b.dataset.r !== undefined) openRecent(+b.dataset.r);
        else openAt(+b.dataset.i);
      });
      lastSyncAt = syncMark(ringById(ringId));
      load();
      loadLibs();
      loadSharesMeta();
    },
    /* Poll tick: refresh the status line and banners; reload the listing
       once a sync finished, since it may have brought new files. */
    update() {
      const r = ringById(ringId);
      if (!r) { location.hash = "#/"; return; }
      const meta = $("#fv-meta", root);
      if (meta) meta.innerHTML = ringMeta(r);
      const box = $("#fv-status", root);
      const html = ringAlerts(r, true);
      if (box && box.innerHTML !== html) box.innerHTML = html;
      const at = syncMark(r);
      if (at !== lastSyncAt) { lastSyncAt = at; load(); }
    },
    leave() {
      observer?.disconnect();
      seq++;
      clearTimeout(libTimer);
      if (onSharesChanged) window.removeEventListener("bm-shares-changed", onSharesChanged);
    },
  };

  /* External libraries of this Ring, at its top: progress while one is
     being indexed, then its summary for an hour or until closed (or until
     it is fixed, when it failed). Polled only while indexing runs. */
  async function loadLibs() {
    clearTimeout(libTimer);
    if (dir || inTrash) return;
    let libs;
    try { libs = await api("GET", `/api/rings/${ringId}/libraries`); } catch { libs = []; }
    const box = root?.isConnected && $("#fv-libs", root);
    if (!box) return;
    const now = Date.now() / 1000;
    // A finished scan's summary stays for an hour, until closed.
    const shown = libs.filter((l) => l.state !== "done" || (now - (l.scan_finished_at || 0) < 3600 && pref(libKey(l), "") !== String(l.scan_finished_at)));
    const html = shown.length ? `<section class="tm-panel bm-libs" aria-label="External libraries"><div class="tm-panel__body tm-panel__body--flush"><ul class="tm-list">${shown.map(libRow).join("")}</ul></div></section>` : "";
    if (box.innerHTML !== html) box.innerHTML = html;
    if (libs.some((l) => l.state === "scanning")) libTimer = setTimeout(loadLibs, 2000);
    else if (box.dataset.was === "scanning") load(); // its files are in now
    box.dataset.was = libs.some((l) => l.state === "scanning") ? "scanning" : "";
  }
}

const duration = (s) => (s < 60 ? `${Math.max(0, Math.round(s))} s` : s < 3600 ? `${Math.floor(s / 60)} min` : `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`);

/* Remembers which finished scan of a library was closed. */
const libKey = (l) => `bm-lib-closed:${l.ring_path}`;

function libRow(l) {
  const started = l.scan_started_at || l.created_at;
  const counts = `${num(l.files)} files · ${bytes(l.bytes)}${l.added || l.removed || l.changed ? ` · +${num(l.added)} new${l.changed ? `, ${num(l.changed)} changed` : ""}${l.removed ? `, −${num(l.removed)} gone` : ""}` : ""}`;
  const errs = l.errors ? ` · <span class="bm-libs__err" data-tm-tip="${esc(l.last_error || "")} — bring library errors ${esc(l.name)}">${plural(l.errors, "error", "errors")}</span>` : "";
  let state, line;
  if (l.state === "scanning") {
    state = `<span class="tm-badge tm-badge--info">Indexing</span>`;
    line = `${counts}${errs} · ${duration(Date.now() / 1000 - started)}`;
  } else if (l.state === "failed") {
    state = `<span class="tm-badge tm-badge--danger">Failed</span>`;
    line = `${esc(l.last_error || "Indexing stopped")}`;
  } else {
    state = `<span class="tm-badge tm-badge--success">Indexed</span>`;
    line = `${counts}${errs} · took ${duration((l.scan_finished_at || started) - started)} · ${esc(fmtDate(l.scan_finished_at))}`;
  }
  return `<li class="tm-row bm-libs__row"><span class="bm-libs__name"><strong>${esc(l.ring_path)}</strong> ${state}</span>
    <span class="tm-meta bm-libs__line" title="${esc(l.root)}">${line}</span>
    ${l.state === "done" ? `<button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm bm-libs__x" type="button" data-act="lib-hide" data-key="${esc(libKey(l))}" data-at="${l.scan_finished_at}" aria-label="Close" data-tm-tip="Close">${icon("x")}</button>` : ""}
    ${l.state === "scanning" ? `<progress class="tm-progress tm-progress--sm bm-libs__bar" aria-label="Indexing ${esc(l.name)}"></progress>` : ""}</li>`;
}

/* Full-window preview: images as they are, other files as a card with
   download. ← → and swipes move between files, Esc closes. */
function viewer(ringId, files, start, more) {
  let i = start;
  const d = document.createElement("dialog");
  d.className = "tm-dialog bm-viewer";
  d.setAttribute("aria-label", "File preview");
  d.innerHTML = `<div class="bm-viewer__bar">
      <span class="bm-viewer__title"><span class="tm-truncate" id="vw-name"></span><span class="tm-meta tm-num" id="vw-pos"></span></span>
      <button class="tm-btn tm-btn--ghost tm-btn--icon" type="button" data-v="info" aria-label="Details" aria-pressed="false" data-tm-tip="Details (i)">${icon("info")}</button>
      <button class="tm-btn tm-btn--ghost" type="button" data-v="share">Share</button>
      <a class="tm-btn tm-btn--ghost tm-btn--icon" id="vw-dl" aria-label="Download" data-tm-tip="Download">${icon("download")}</a>
      <button class="tm-btn tm-btn--ghost tm-btn--icon" type="button" data-v="close" aria-label="Close" data-tm-tip="Close (Esc)">${icon("x")}</button></div>
    <div class="bm-viewer__main">
      <button class="tm-btn tm-btn--outline tm-btn--icon bm-viewer__nav bm-viewer__prev" type="button" data-v="prev" aria-label="Previous">${icon("chevronLeft")}</button>
      <div class="bm-viewer__stage" id="vw-stage" tabindex="-1"></div>
      <button class="tm-btn tm-btn--outline tm-btn--icon bm-viewer__nav bm-viewer__next" type="button" data-v="next" aria-label="Next">${icon("chevronRight")}</button>
      <aside class="bm-viewer__info" id="vw-info" hidden></aside>
    </div>`;
  document.body.append(d);
  const trigger = document.activeElement;
  const stage = $("#vw-stage", d);
  // A link out of the viewer (a schema, the map) closes it, not opens under it.
  d.addEventListener("click", (e) => { if (e.target.closest?.('#vw-meta a[href^="#/"]')) d.close(); });

  /* Stop a playing video/audio and drop its connection before the stage
     changes; a detached element would otherwise keep downloading. */
  function stopMedia() {
    for (const m of stage.querySelectorAll("video, audio")) {
      m.pause();
      m.removeAttribute("src");
      m.load();
    }
  }

  /* Volume and mute carry over from file to file (and across visits). */
  function keepVolume(m) {
    const apply = () => {
      const v = Number(pref("bm-volume", "0.5"));
      m.volume = Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : 0.5;
      m.muted = pref("bm-muted", "0") === "1";
    };
    apply();
    // Some browsers reset the volume while loading; set it again then, and
    // only remember changes made once the player is running.
    let ready = false;
    m.addEventListener("loadedmetadata", () => {
      // Native controls only repaint on a change event, and a value set
      // before they existed raised none: change it, then set it back.
      const want = m.volume;
      m.volume = want > 0.5 ? want - 0.01 : want + 0.01;
      m.muted = !m.muted;
      apply();
      setTimeout(() => { ready = true; }, 0);
    }, { once: true });
    m.addEventListener("volumechange", () => {
      if (!ready) return;
      setPref("bm-volume", String(m.volume));
      setPref("bm-muted", m.muted ? "1" : "0");
    });
  }

  /* Debug only (Settings): start time, steps and stalls of the current
     player, shown in Details. */
  let playback = null;
  function watchPlayback(m, f) {
    if (!debugOn()) return;
    const pb = playback = { id: f.id, t0: performance.now(), start: null, stalls: 0, stalled: 0, since: null, meta: null, url: new URL(contentUrl(ringId, f), location.href).href };
    m.addEventListener("loadedmetadata", () => { pb.meta = performance.now() - pb.t0; }, { once: true });
    // When each step of the start happened, and how long the page itself was
    // busy (a timer that fires late means the tab's main thread was blocked).
    pb.steps = [];
    for (const ev of ["loadstart", "loadedmetadata", "loadeddata", "canplay", "playing"])
      m.addEventListener(ev, () => pb.steps.push(`${ev} ${ms(performance.now() - pb.t0)}`), { once: true });
    pb.busy = 0;
    let tick = performance.now();
    const probe = () => {
      const now = performance.now();
      pb.busy = Math.max(pb.busy, now - tick - 20);
      tick = now;
      if (pb.start === null && playback === pb && now - pb.t0 < 15000) setTimeout(probe, 20);
    };
    setTimeout(probe, 20);
    const paint = () => { if (playback === pb) { const el = $("#vw-playback", d); if (el) el.textContent = playbackText(pb); } };
    m.addEventListener("playing", () => {
      const now = performance.now();
      if (pb.start === null) {
        pb.start = now - pb.t0;
        if (pb.start >= 500) serverTiming(pb, f).then(paint);
      }
      if (pb.since !== null) { pb.stalled += now - pb.since; pb.since = null; }
      paint();
    });
    m.addEventListener("waiting", () => {
      if (pb.start === null || pb.since !== null) return;
      pb.stalls++; pb.since = performance.now(); paint();
    });
  }
  const browserName = () => (/Firefox\//.test(navigator.userAgent) ? "Firefox" : /Edg\//.test(navigator.userAgent) ? "Edge" : /Chrome\//.test(navigator.userAgent) ? "Chrome" : "browser");
  const ms = (x) => (x < 1000 ? `${Math.round(x)} ms` : `${(x / 1000).toFixed(1)} s`);
  function playbackText(pb) {
    if (pb.start === null) return "starting…";
    const stall = pb.stalls ? ` · ${pb.stalls} stall${pb.stalls > 1 ? "s" : ""} (${ms(pb.stalled + (pb.since !== null ? performance.now() - pb.since : 0))})` : " · no stalls";
    return `started in ${ms(pb.start)}${stall}${pb.start >= 500 ? ` (${timeline(pb)})` : ""}`;
  }
  /* The daemon's view of this file's requests (same clock as the page):
     when each reached it and when its first bytes went out. */
  async function serverTiming(pb, f) {
    try {
      const res = await api("GET", `/api/rings/${encodeURIComponent(ringId)}/files/${f.id}/timing`);
      const click = performance.timeOrigin + pb.t0;
      pb.server = res.filter((r) => r.arrived >= click - 50 && r.client === "browser")
        .map((r) => `daemon got ${r.range || "request"} at ${ms(r.arrived - click)}, sent ${r.first_byte != null ? ms(r.arrived - click + r.first_byte) : "-"}`);
    } catch { pb.server = ["daemon timing unavailable"]; }
  }
  /* Where a slow start went: the browser holding the request, the daemon
     or Ring, or the browser's own media steps (with how long the page's
     main thread was blocked meanwhile). */
  function timeline(pb) {
    const parts = [browserName()];
    const e = performance.getEntriesByName(pb.url).find((x) => x.startTime >= pb.t0 - 50);
    if (e && e.requestStart > 0) {
      parts.push(`queued ${ms(e.requestStart - e.startTime)}`);
      if (e.responseStart > 0) parts.push(`first byte ${ms(e.responseStart - pb.t0)}`);
    }
    if (pb.server) parts.push(...pb.server);
    parts.push(`steps: ${pb.steps.join(", ")}`, `page busy up to ${ms(Math.max(0, pb.busy))} at a time`);
    return parts.join(", ");
  }

  /* Warm the start of the next videos on the Ring (the daemon keeps file
     starts in memory), so paging through videos starts them faster. */
  const warmed = new Set();
  function warmNext() {
    for (const n of files.slice(i + 1, i + 3)) {
      if (!n || warmed.has(n.id) || n.local_path || !["video", "audio"].includes(kind(n))) continue;
      warmed.add(n.id);
      fetch(contentUrl(ringId, n), { headers: { Range: "bytes=0-262143" }, credentials: "same-origin" })
        .then((r) => r.arrayBuffer()).catch(() => warmed.delete(n.id));
    }
  }

  /* The previous picture (or the last frame of the previous video) stays on
     screen until the next one has something to show, so paging does not
     flash an empty stage. */
  function holdOld() {
    for (const v of stage.querySelectorAll("video")) {
      if (v.readyState < 2 || !v.videoWidth) continue;
      const c = document.createElement("canvas");
      c.width = v.videoWidth; c.height = v.videoHeight; c.className = v.className;
      try { c.getContext("2d").drawImage(v, 0, 0); v.before(c); } catch { /* no frame to hold */ }
    }
    // Stop every player while it is still on the stage, then drop it: a
    // detached player would keep downloading (holding one of the browser's
    // 6 connections) and could report a late error.
    stopMedia();
    for (const m of stage.querySelectorAll("video, audio")) m.remove();
    const old = [...stage.children].filter((e) => e.matches(".bm-viewer__img, canvas"));
    for (const e of stage.children) if (!old.includes(e)) e.remove();
    for (const e of old) e.classList.add("bm-viewer__held");
    return old;
  }
  function place(html, ready, old) {
    stage.insertAdjacentHTML("beforeend", html);
    const el = stage.lastElementChild;
    const drop = () => { for (const e of old) e.remove(); };
    if (!old.length || !ready) drop();
    else {
      el.addEventListener(ready, drop, { once: true });
      setTimeout(drop, 1500);
    }
    return el;
  }

  /* Pictures around the open one (3 back, 3 ahead), fetched and decoded
     ahead, so paging swaps in a ready picture in one frame: no stretched
     thumbnail first, no jump. */
  const pics = new Map();
  let shown = 0;
  function picture(url) {
    let im = pics.get(url);
    if (!im) {
      im = new Image();
      im.decoding = "async";
      im.src = url;
      im.ready = im.decode().then(() => true, () => false);
      pics.set(url, im);
    }
    return im;
  }
  const pictureUrl = (f) => (kind(f) !== "image" ? null
    : previewUrl(ringId, f) || (SHOWABLE.test(f.mime || "") ? contentUrl(ringId, f) : null));
  function warmPictures() {
    for (let j = Math.max(0, i - 3); j <= i + 3 && j < files.length; j++) {
      const u = pictureUrl(files[j]);
      // Originals (files only here, no preview) can be big: just the next one.
      if (u && (previewUrl(ringId, files[j]) || j === i || j === i + 1)) picture(u);
    }
    // Let go of pictures well behind or ahead (some slack, so going back
    // and forth does not fetch them again).
    const keep = new Set();
    for (let j = Math.max(0, i - 6); j <= i + 6 && j < files.length; j++) keep.add(pictureUrl(files[j]));
    for (const u of [...pics.keys()]) if (!keep.has(u)) pics.delete(u);
  }
  function showPicture(f, url, old, retry) {
    const my = shown;
    const im = picture(url);
    // When the picture is slow (first look: the Ring makes its preview),
    // the previous one stays, dimmed, with a spinner; never a stretched,
    // blurry thumbnail.
    let stand = null;
    const slow = setTimeout(() => {
      if (my !== shown) return;
      for (const e of old) e.classList.add("bm-viewer__waiting");
      stand = place(`<span class="tm-spinner tm-spinner--lg bm-viewer__spin" role="status" aria-label="Loading"></span>`, null, []);
    }, 300);
    im.ready.then((ok) => {
      clearTimeout(slow);
      if (my !== shown) return;
      if (!ok) {
        pics.delete(url);
        stand?.remove();
        if (retry) return showPicture(f, retry, old, null);
        carry = null;
        for (const e of old) e.remove();
        return fallback(f, "This image could not be loaded.");
      }
      im.className = "bm-viewer__img";
      im.alt = f.name;
      for (const e of old) if (e !== im) e.remove();
      stand?.remove();
      stage.append(im);
      if (carry) { const c = carry; carry = null; startZoom({ restore: c }); }
    });
  }

  /* Zoom. The first zoom gesture moves the picture into OpenSeadragon,
     starting from what is on screen (the preview). For a picture on the
     Ring, the Ring then cuts the original into tiles, kept for this Moon
     only while it stays on this picture, and full resolution fills in where
     you look. Leaving the picture frees them on the Ring at once.
     While zoomed in nothing leaves the picture by accident: arrows, Home/End
     and swipes move the view, Esc only zooms out; Previous, Next and Close
     still leave. */
  let zoom = null;
  /* PageUp / PageDown while zoomed in: the next picture opens zoomed the
     same way. Kept relative to the picture: the same share of its width
     on screen and the same point (as a fraction of width and height) in
     the middle; a picture of another size shows the same part of its
     frame. */
  let carry = null;
  function zoomState() {
    const it = zoom?.osd?.world.getItemAt(0);
    if (!it || !zoomed()) return null;
    const vp = zoom.osd.viewport;
    const c = vp.getCenter();
    return { zoom: vp.getZoom(), cx: c.x, cy: c.y / it.getBounds().height };
  }
  const zoomed = () => !!zoom?.osd && zoom.osd.viewport.getZoom() > zoom.osd.viewport.getHomeZoom() * 1.01;
  const dpr = () => window.devicePixelRatio || 1;
  const zoomImg = () => stage.querySelector(":scope > img.bm-viewer__img:not(.bm-viewer__held)");
  function topItem() {
    const w = zoom?.osd?.world;
    return w && w.getItemCount() ? w.getItemAt(w.getItemCount() - 1) : null;
  }
  // `at`: a point in the window (a pointer event), or the middle.
  function zoomPoint(at) {
    if (!at || !zoom?.box) return undefined;
    const r = zoom.box.getBoundingClientRect();
    return zoom.osd.viewport.pointFromPixel(new OpenSeadragon.Point(at.x - r.left, at.y - r.top));
  }
  function zoomApply(how) {
    if (!zoom) return;
    if (zoom.pending) { zoom.pending.push(how); return; }
    const vp = zoom.osd.viewport;
    const at = zoomPoint(how.at);
    if (how.home) vp.goHome();
    else if (how.restore) {
      const r = how.restore;
      const it = zoom.osd.world.getItemAt(0);
      // Up to the carried zoom even before the original's tiles set the limit.
      vp.maxZoomLevel = Math.max(vp.getMaxZoom(), r.zoom);
      vp.zoomTo(r.zoom, null, true);
      vp.panTo(new OpenSeadragon.Point(r.cx, r.cy * it.getBounds().height), true);
      vp.applyConstraints(true);
      return zoomLevel();
    } else if (how.full) {
      const it = topItem();
      if (it) vp.zoomTo(it.imageToViewportZoom(1 / dpr()), at);
    } else vp.zoomBy(how.by, at);
    vp.applyConstraints();
  }
  async function startZoom(how) {
    if (zoom) return zoomApply(how);
    const f = files[i];
    const img = zoomImg();
    if (!img?.naturalWidth || kind(f) !== "image") return;
    const my = shown;
    const z = zoom = { f, osd: null, box: null, deep: false, pending: [how] };
    if (!window.OpenSeadragon) {
      try {
        await new Promise((ok, fail) => {
          const s = document.createElement("script");
          s.src = "vendor/openseadragon/openseadragon.min.js";
          s.onload = ok; s.onerror = fail;
          document.head.append(s);
        });
      } catch { if (zoom === z) zoom = null; return; }
    }
    if (zoom !== z || my !== shown) return;
    const box = document.createElement("div");
    box.className = "bm-zoom";
    box.innerHTML = `<span class="bm-zoom__level tm-num" hidden></span>
      <span class="tm-spinner bm-zoom__spin" role="status" aria-label="Loading full resolution" hidden></span>`;
    stage.append(box);
    const osd = OpenSeadragon({
      element: box,
      tileSources: { type: "image", url: img.currentSrc || img.src },
      showNavigationControl: false,
      animationTime: 0.3,
      visibilityRatio: 1,
      constrainDuringPan: true,
      minZoomImageRatio: 1,
      maxZoomPixelRatio: 2,
      // Sharp: a level is good enough only when it has (nearly) as many
      // pixels as the screen; the default 0.5 shows half resolution at 100%.
      minPixelRatio: 0.9,
      zoomPerScroll: 1.25,
      imageLoaderLimit: 6,
      gestureSettingsMouse: { clickToZoom: false, dblClickToZoom: false },
      gestureSettingsTouch: { clickToZoom: false, dblClickToZoom: false, pinchToZoom: true, flickEnabled: true },
    });
    z.osd = osd; z.box = box;
    // Our keys, not OpenSeadragon's (it would rotate on "r", flip on "f").
    osd.addHandler("canvas-key", (e) => { e.preventDefaultAction = true; });
    osd.addHandler("canvas-double-click", (e) => {
      e.preventDefaultAction = true;
      if (zoomed()) osd.viewport.goHome();
      else {
        const it = topItem();
        if (it) osd.viewport.zoomTo(it.imageToViewportZoom(1 / dpr()), osd.viewport.pointFromPixel(e.position));
      }
    });
    // During the animation too: "zoom" fires once, at its start.
    osd.addHandler("animation", zoomLevel);
    osd.addHandler("animation-finish", zoomLevel);
    osd.addOnceHandler("open", () => {
      const it = osd.world.getItemAt(0);
      const ready = () => {
        if (zoom !== z) return;
        img.style.visibility = "hidden";
        const todo = z.pending;
        z.pending = null;
        for (const h of todo) zoomApply(h);
      };
      if (it.getFullyLoaded()) ready(); else it.addOnceHandler("fully-loaded-change", ready);
      fullResolution(z);
    });
  }
  async function fullResolution(z) {
    const f = z.f;
    // Without a Ring preview the picture on screen is the original already.
    if (!previewUrl(ringId, f)) return;
    const spin = $(".bm-zoom__spin", z.box);
    const slow = setTimeout(() => { spin.hidden = false; }, 250);
    let info;
    try {
      info = await api("POST", `/api/rings/${ringId}/files/${f.id}/zoom`);
    } catch (e) {
      clearTimeout(slow);
      spin.hidden = true;
      if (zoom === z) zoomNote(e.status === 503 ? "The Ring is busy with other zooms; this is the preview." : "Full resolution is not available; this is the preview.");
      return;
    }
    if (zoom !== z) { releaseZoom(); return; } // left while the Ring cut it
    z.deep = true;
    z.osd.addTiledImage({
      tileSource: {
        width: info.width, height: info.height, tileSize: info.tile_size, tileOverlap: 0,
        minLevel: 0, maxLevel: info.max_level,
        getTileUrl: (l, x, y) => `/api/rings/${ringId}/files/${f.id}/zoom/${l}/${x}/${y}`,
      },
      x: 0, y: 0, width: 1,
      success: (ev) => {
        // The zoom limit came from the preview; now the original sets it
        // (up to 2 photo pixels per screen pixel).
        z.osd.viewport.maxZoomLevel = ev.item.imageToViewportZoom(2 / dpr());
        z.osd.viewport.applyConstraints();
        const done = () => { clearTimeout(slow); spin.hidden = true; };
        if (ev.item.getFullyLoaded()) done(); else ev.item.addOnceHandler("fully-loaded-change", done);
        zoomLevel();
      },
      error: () => { clearTimeout(slow); spin.hidden = true; },
    });
  }
  function zoomNote(text) {
    if (!zoom?.box) return;
    let n = $(".bm-zoom__note", zoom.box);
    if (!n) { n = document.createElement("span"); n.className = "bm-zoom__note"; zoom.box.append(n); }
    n.textContent = text;
  }
  // "100%": one pixel of the photo on one pixel of the screen.
  function zoomLevel() {
    const el = zoom?.box && $(".bm-zoom__level", zoom.box);
    const it = topItem();
    if (!el || !it) return;
    el.hidden = !zoomed();
    el.textContent = `${Math.round(it.viewportToImageZoom(zoom.osd.viewport.getZoom(true)) * dpr() * 100)}%`;
  }
  function zoomPan(key) {
    const vp = zoom.osd.viewport;
    const b = vp.getBounds();
    const all = zoom.osd.world.getHomeBounds();
    const p = new OpenSeadragon.Point(0, 0);
    if (key === "ArrowLeft") p.x = -b.width * 0.2;
    else if (key === "ArrowRight") p.x = b.width * 0.2;
    else if (key === "ArrowUp") p.y = -b.height * 0.2;
    else if (key === "ArrowDown") p.y = b.height * 0.2;
    else if (key === "Home") p.x = all.x - b.x;
    else if (key === "End") p.x = all.x + all.width - (b.x + b.width);
    vp.panBy(p);
    vp.applyConstraints();
  }
  function releaseZoom() {
    fetch(`/api/rings/${ringId}/zoom`, { method: "DELETE", credentials: "same-origin", keepalive: true }).catch(() => {});
  }
  function endZoom() {
    const z = zoom;
    if (!z) return;
    zoom = null;
    z.osd?.destroy();
    z.box?.remove();
    for (const im of stage.querySelectorAll(".bm-viewer__img")) im.style.visibility = "";
    if (z.deep) releaseZoom();
  }
  stage.addEventListener("wheel", (e) => {
    if (zoom || e.deltaY >= 0 || !zoomImg()) return;
    e.preventDefault();
    startZoom({ by: 1.25, at: { x: e.clientX, y: e.clientY } });
  }, { passive: false });
  stage.addEventListener("dblclick", (e) => {
    if (zoom || e.target !== zoomImg()) return;
    startZoom({ full: true, at: { x: e.clientX, y: e.clientY } });
  });
  addEventListener("pagehide", endZoom);

  function show() {
    shown++;
    endZoom();
    const old = holdOld();
    playback = null;
    // Thumbnail requests would fill the timing buffer (250 entries).
    performance.clearResourceTimings();
    probeAbort?.abort();
    const f = files[i];
    if (kind(f) !== "image") carry = null;
    // The address names the open file, so it can be copied or bookmarked.
    history.replaceState(history.state, "", `${location.hash.split("?")[0]}?open=${encodeURIComponent(f.name)}`);
    $("#vw-name", d).textContent = f.name;
    $("#vw-pos", d).textContent = `${num(i + 1)} / ${num(files.length)}`;
    const dl = $("#vw-dl", d);
    dl.href = contentUrl(ringId, f, true);
    dl.setAttribute("download", f.name);
    $("[data-v=prev]", d).disabled = i === 0;
    $("[data-v=next]", d).disabled = i === files.length - 1 && !more.has();
    const k = kind(f);
    const pv = previewUrl(ringId, f);
    if (k === "image" && (pv || SHOWABLE.test(f.mime || ""))) {
      // The Ring's screen-size preview; the original only when there is no
      // preview (and Download).
      showPicture(f, pv || contentUrl(ringId, f), old, pv && SHOWABLE.test(f.mime || "") ? contentUrl(ringId, f) : null);
    } else if (k === "image" && f.thumb) {
      for (const e of old) e.remove();
      stage.innerHTML = `<figure class="bm-viewer__fig"><img class="bm-viewer__img" alt="${esc(f.name)}" src="${thumbUrl(ringId, f)}">
        <figcaption class="tm-meta">Browsers cannot show ${esc((f.mime || "this type").replace("image/", "").toUpperCase())}; this is the Ring's thumbnail. Download for the original.</figcaption></figure>`;
    } else if (k === "video") {
      const t = thumbUrl(ringId, f);
      const v = place(`<video class="bm-viewer__img bm-viewer__video" controls autoplay playsinline preload="metadata" ${t ? `poster="${t}"` : ""} aria-label="${esc(f.name)}"></video>`, "loadeddata", old);
      keepVolume(v);
      watchPlayback(v, f);
      const cannot = () => {
        if (files[i] !== f || !v.isConnected) return; // an earlier file's late error
        fallback(f, "This browser cannot play this video (format or codec). Download to watch it.");
        nameCodec(f);
      };
      // A failed read (network, Ring) also ends in "error": try once more
      // before blaming the format, and say what the browser reported.
      let retried = false;
      v.addEventListener("error", () => {
        if (files[i] !== f || !v.isConnected) return;
        const err = v.error;
        if (!retried && err && err.code !== 4) { retried = true; v.load(); v.play().catch(() => {}); return; }
        if (!retried && err) { retried = true; v.src = contentUrl(ringId, f); return; }
        fallback(f, err && err.code !== 4
          ? `The video could not be read (${["", "aborted", "network error", "decode error"][err.code] || "error"}${err.message ? `: ${err.message}` : ""}). Try again or download it.`
          : `This browser cannot play this video (format or codec${err?.message ? `: ${err.message}` : ""}). Download to watch it.`);
        if (!err || err.code === 4) nameCodec(f);
      });
      // Some codecs (e.g. HEVC in Firefox) load with sound but no picture.
      v.addEventListener("loadedmetadata", () => { if (!v.videoWidth) { stopMedia(); cannot(); } }, { once: true });
      v.src = contentUrl(ringId, f);
    } else if ((f.mime || "").startsWith("audio/")) {
      for (const e of old) e.remove();
      stage.innerHTML = `<div class="bm-viewer__card"><span class="bm-viewer__cardicon">${filePlaceholder(f, "tm-icon--lg")}</span>
        <audio controls autoplay preload="metadata" aria-label="${esc(f.name)}"></audio></div>`;
      const a = $("audio", stage);
      keepVolume(a);
      watchPlayback(a, f);
      a.addEventListener("error", () => fallback(f, "This browser cannot play this audio file. Download to listen."), { once: true });
      a.src = contentUrl(ringId, f);
    } else {
      fallback(f, "No preview for this type of file.");
    }
    renderInfo(f);
    if (!d.contains(document.activeElement)) stage.focus({ preventScroll: true });
    // After the current video starts, so the two do not compete.
    const player = $("video, audio", stage);
    if (player) {
      const begun = () => {
        if (files[i] !== f) return;
        started = f.id;
        warmNext();
        if (!$("#vw-info", d).hidden) loadMedia(f);
      };
      player.addEventListener("playing", begun, { once: true });
      player.addEventListener("error", begun, { once: true });
    } else warmNext();
    warmPictures();
  }

  /* Says which codec the browser refused (e.g. HEVC, which Chrome on Linux
     plays only with hardware decoding). */
  async function nameCodec(f) {
    try {
      const m = mediaCache.get(f.id) || await api("GET", `/api/rings/${encodeURIComponent(ringId)}/files/${f.id}/media`);
      mediaCache.set(f.id, m);
      const codec = m.sections?.find((s) => s.title === "Video")?.rows.find((r) => r.label === "Codec")?.value;
      const p = $(".bm-viewer__card .tm-meta", stage);
      if (codec && p && files[i] === f) p.textContent = `This browser cannot play this video's codec: ${codec.split(" · ")[0]}. Download to watch it, or try another browser.`;
    } catch { /* keep the generic text */ }
  }

  function fallback(f, why) {
    const t = thumbUrl(ringId, f);
    stage.innerHTML = `<div class="bm-viewer__card">
      ${t ? `<img class="bm-viewer__cardimg" alt="" src="${t}">` : `<span class="bm-viewer__cardicon">${filePlaceholder(f, "tm-icon--lg")}</span>`}
      <p class="tm-meta">${esc(why)}</p>
      <a class="tm-btn tm-btn--primary" href="${contentUrl(ringId, f, true)}" download="${esc(f.name)}">${icon("download", "tm-icon--sm")}Download · ${bytes(f.size)}</a></div>`;
  }

  /* Details: the basics, and everything else under "Advanced" (a
     checkbox, remembered). Debug mode adds where the file is on this
     computer and the playback timing. */
  const copyable = (v, copyAs) => `<span class="bm-copyval" role="button" tabindex="0" title="Copy"${copyAs ? ` data-copy="${esc(copyAs)}"` : ""}>${esc(v)}</span>`;
  function renderInfo(f) {
    const media = ["video", "audio"].includes(kind(f));
    const adv = pref("bm-info-advanced", "0") === "1";
    $("#vw-info", d).innerHTML = `<h2 class="tm-label">Details</h2><dl class="bm-kv bm-kv--stack">
      <dt>Name</dt><dd class="tm-wrap-anywhere">${copyable(f.name)}</dd>
      ${f.title ? `<dt>Title</dt><dd class="bm-kv__text">${copyable(f.title)}</dd>` : ""}
      ${f.description ? `<dt>Description</dt><dd class="bm-kv__text bm-note">${copyable(f.description)}</dd>` : ""}
      <dt>Folder</dt><dd><button type="button" class="bm-folderlink" data-v="folder" title="Go to ${esc(fileDir(f) || "the top folder")}" data-tm-tip="Show in folder">${icon("folder", "tm-icon--sm")}<span class="bm-folderlink__path"><span dir="ltr">${esc(fileDir(f) || "All files")}</span></span></button></dd>
      <dt>Size</dt><dd class="tm-num">${bytes(f.size)}</dd>
      ${media ? `<dt>Duration</dt><dd class="tm-num" id="vw-duration">…</dd>` : ""}
      <dt>Modified</dt><dd>${esc(fmtDate(f.mtime, true))}</dd>
      ${f.added ? `<dt>Added to the Ring</dt><dd>${esc(fmtDate(f.added, true))}</dd>` : ""}
      <dt>Type</dt><dd>${esc(f.mime || "unknown")}</dd>
      ${f.source ? `<dt>Source</dt><dd class="tm-wrap-anywhere bm-kv__text">${sourceHtml(f.source)}</dd>` : ""}
      ${f.trashed ? `<dt>Trash</dt><dd><span class="tm-badge">In the Trash</span> <button type="button" class="tm-btn tm-btn--outline tm-btn--sm" data-act="vw-restore">${icon("refresh", "tm-icon--sm")}Restore</button></dd>` : ""}
      ${f.state !== "local" && ringById(ringId)?.show_tags !== false ? `<dt>Tags</dt><dd><div class="bm-chips">${(f.tags || []).map(([t, via]) => tagChip(t, via, true)).join("")}
        <button type="button" class="tm-chip" data-act="vw-tag">${icon("plus", "tm-icon--sm")}Tag</button></div></dd>` : ""}
      <dt>State</dt><dd>${status(STATE_MARK[f.state], STATE_LABEL[f.state], true)}</dd>
      ${f.last_error ? `<dt>Last error</dt><dd class="tm-text-danger">${esc(f.last_error)}</dd>` : ""}
      ${debugOn() ? `<dt>On this computer</dt><dd class="tm-wrap-anywhere">${f.local_path ? copyable(tilde(f.local_path), f.local_path) : '<span class="tm-muted">no copy</span>'}</dd>
        ${media ? `<dt>Playback</dt><dd id="vw-playback">${playback && playback.id === f.id ? playbackText(playback) : "starting…"}</dd>` : ""}` : ""}
    </dl>
    <div id="vw-xmp"></div>
    <label class="bm-switchrow bm-mt"><input type="checkbox" id="vw-adv" ${adv ? "checked" : ""}><span>Advanced</span></label>
    <div id="vw-advanced" ${adv ? "" : "hidden"}><dl class="bm-kv bm-kv--stack">
      <dt>On the Ring</dt><dd class="tm-wrap-anywhere">${copyable(f.ring_path)}</dd>
      <dt>Bytes</dt><dd class="tm-num">${num(f.size)} B</dd></dl><div id="vw-media"></div><div id="vw-meta"></div></div>
    <div id="vw-copy"></div>`;
    $("#vw-adv", d).addEventListener("change", (e) => {
      setPref("bm-info-advanced", e.target.checked ? "1" : "0");
      $("#vw-advanced", d).hidden = !e.target.checked;
    });
    if (!$("#vw-info", d).hidden) mediaWhenReady(f);
  }

  /* Codec, resolution, duration… from ffprobe, fetched only while Details
     is open; kept per file for this viewer. */
  const mediaCache = new Map();
  let probeAbort = null;
  let started = null; // id of the file whose player has started (or failed)
  // A playing video's probe waits for its start (see watchPlayback).
  function mediaWhenReady(f) {
    const playing = ["video", "audio"].includes(kind(f)) && $("video, audio", stage);
    if (!playing || started === f.id || mediaCache.has(f.id)) loadMedia(f);
    else { const box = $("#vw-media", d); if (box && box.dataset.id !== String(f.id)) box.innerHTML = `<p class="tm-meta">Details after the start…</p>`; }
  }
  async function loadMedia(f) {
    const box = $("#vw-media", d);
    if (!box || box.dataset.id === String(f.id)) return;
    box.dataset.id = String(f.id);
    const k = kind(f);
    $("#vw-copy", d).innerHTML = copyBar();
    if (k === "file") return;
    box.innerHTML = `<p class="tm-meta">Reading ${k} details…</p>`;
    let m = mediaCache.get(f.id);
    if (!m) {
      try {
        // Paging on aborts this; the daemon then stops its ffprobe.
        probeAbort = new AbortController();
        m = await api("GET", `/api/rings/${encodeURIComponent(ringId)}/files/${f.id}/media`, undefined, probeAbort.signal);
        mediaCache.set(f.id, m);
      } catch (e) {
        if (e.name === "AbortError") return;
        m = { error: e.message };
      }
    }
    if (files[i] !== f || box.dataset.id !== String(f.id)) return;
    // Duration goes to the basics; the rest stays under Advanced.
    const dur = $("#vw-duration", d);
    const duration = (m.sections || []).flatMap((s) => s.rows).find((r) => r.label === "Duration");
    if (dur) dur.textContent = duration ? duration.value : "unknown";
    const sections = (m.sections || []).map((s) => ({ ...s, rows: s.rows.filter((r) => r.label !== "Duration") })).filter((s) => s.rows.length).map((s) => `<h2 class="tm-label">${esc(s.title)}</h2><dl class="bm-kv bm-kv--stack">
      ${s.rows.map((r) => `<dt>${esc(r.label)}</dt><dd class="tm-wrap-anywhere"><span class="bm-copyval" role="button" tabindex="0" title="Copy">${esc(r.value)}</span></dd>`).join("")}</dl>`).join("");
    const note = m.error ? `<p class="tm-meta">${esc(m.error)}</p>`
      : m.available === false ? `<p class="tm-meta">Install ffmpeg (ffprobe) for codec, resolution and duration.</p>` : "";
    box.innerHTML = sections + note;
    if (f.state !== "local") loadRingMeta(f);
  }

  /* What the Ring indexed from the file (Exif, tags), and all the file says. */
  const metaCache = new Map();
  async function loadRingMeta(f) {
    const box = $("#vw-meta", d);
    if (!box) return;
    let m = metaCache.get(f.id);
    if (!m) {
      try { m = await api("GET", `/api/rings/${encodeURIComponent(ringId)}/ring-api/files/${f.ring_file_id ?? f.id}/meta`); metaCache.set(f.id, m); }
      catch { return; }
    }
    if (files[i] !== f || !box.isConnected) return;
    box.innerHTML = metaHtml(m, ringId);
    const xmp = $("#vw-xmp", d);
    if (xmp) xmp.innerHTML = xmpHtml(m.xmp);
  }
  const copyBar = () => `<button type="button" class="tm-btn tm-btn--sm bm-copyall">${icon("copy", "tm-icon--sm")}<span>Copy details</span></button>`;

  /* All of Details as "Label: value" lines. */
  function detailsText() {
    const f = files[i];
    const lines = [];
    for (const el of $("#vw-info", d).querySelectorAll("h2, dt")) {
      if (el.tagName === "H2") { lines.push((lines.length ? "\n" : "") + `[${el.textContent.trim()}]`); continue; }
      const dd = el.nextElementSibling;
      const v = dd.querySelector(".bm-tag") ? [...dd.querySelectorAll(".bm-tag")].map((t) => t.dataset.name).join(", ") : dd.textContent.trim().replace(/\s+/g, " ");
      if (v) lines.push(`${el.textContent.trim()}: ${v}`);
    }
    return lines.join("\n");
  }
  async function copy(text, el, done) {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const ta = document.createElement("textarea");
      ta.value = text; d.append(ta); ta.select(); document.execCommand("copy"); ta.remove();
    }
    el.classList.add("is-copied");
    const label = el.querySelector("span");
    const before = label && label.textContent;
    if (label && done) label.textContent = done;
    setTimeout(() => { el.classList.remove("is-copied"); if (label && done) label.textContent = before; }, 1200);
  }
  /* A tag on or off the file shown; the list is reloaded behind it. */
  async function tagShown(tag, add) {
    const f = files[i];
    const r = await tagChange(ringId, "files", { ids: [f.id], tag, add }, () => (add ? `Tagged ${tag}` : `${tag} taken off`));
    if (!r) return;
    const rest = (f.tags || []).filter(([t]) => t.toLowerCase() !== tag.toLowerCase());
    f.tags = add ? [...rest, [tag, "user"]].sort((a, b) => a[0].localeCompare(b[0])) : rest;
    if (files[i] === f) renderInfo(f);
  }
  /* The file shown into the Trash (then on to the next one) or out of it. */
  async function trashShown(add) {
    const f = files[i];
    if (f.state === "local") return;
    const r = await trashFiles(ringId, { ids: [f.id], n: 1, name: f.name }, add, () => more.changed?.());
    if (!r) return;
    f.trashed = add;
    if (files[i] === f) renderInfo(f);
    if (add) go(1);
  }
  $("#vw-info", d).addEventListener("click", async (e) => {
    const x = e.target.closest("[data-untag]");
    if (x) return tagShown(x.dataset.untag, false);
    if (e.target.closest('[data-act="vw-restore"]')) return trashShown(false);
    if (e.target.closest('[data-act="vw-tag"]')) {
      const a = await askTag({ ringId, title: `Tag ${files[i].name}` });
      if (a) tagShown(a.tag, true);
      return;
    }
    const all = e.target.closest(".bm-copyall");
    if (all) return copy(detailsText(), all, "Copied");
    const v = e.target.closest(".bm-copyval");
    if (v) copy(v.dataset.copy || v.textContent, v);
  });
  $("#vw-info", d).addEventListener("keydown", (e) => {
    const v = e.target.closest(".bm-copyval");
    if (v && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); e.stopPropagation(); copy(v.dataset.copy || v.textContent, v); }
  });

  async function go(step) {
    if (step > 0 && i === files.length - 1) {
      if (!more.has()) return;
      files = await more.load();
    }
    const j = i + step;
    if (j < 0 || j >= files.length) return;
    i = j;
    show();
  }
  /* Home / End: the first or the last file of the folder. */
  async function jump(last) {
    if (last) {
      for (let n = 0; more.has() && n < 50; n++) files = await more.load();
    }
    const j = last ? files.length - 1 : 0;
    if (j === i || j < 0) return;
    i = j;
    show();
  }
  function toggleInfo() {
    const info = $("#vw-info", d);
    info.hidden = !info.hidden;
    if (!info.hidden) mediaWhenReady(files[i]);
    $("[data-v=info]", d).setAttribute("aria-pressed", String(!info.hidden));
    setPref("bm-viewer-info", info.hidden ? "0" : "1");
  }

  d.addEventListener("click", (e) => {
    const b = e.target.closest("[data-v]");
    if (!b) return;
    ({
      prev: () => go(-1), next: () => go(1), close: () => d.close(), info: toggleInfo,
      share: () => {
        const f = files[i];
        if (f.ring_file_id == null) {
          toast({ tone: "danger", title: "Upload this file to the Ring first." });
          return;
        }
        shareItem(ringId, f.ring_path, f.ring_file_id);
      },
      folder: () => { const to = showHref(ringId, files[i]); d.close(); location.hash = to; },
    })[b.dataset.v]();
  });
  // Capture phase: runs before a focused player or button sees the key, so
  // ←/→ always page and Space always plays/pauses (a clicked video would
  // otherwise take the arrows for seeking, and a focused button would take
  // Space as a click). On the document, not the dialog: paging removes a
  // clicked video, and focus then falls out of the dialog.
  const onKey = (e) => {
    // Text fields keep their keys; a clicked checkbox (Advanced) keeps only
    // Space, so ←/→ still page after it.
    if (!d.open || e.target.closest?.("textarea, select, input:not([type=checkbox]):not([type=radio])") || e.altKey || e.ctrlKey || e.metaKey) return;
    const box = e.target.matches?.("input");
    const m = $("video, audio", stage);
    if (e.key === " " && box) return;
    if (e.key === "PageDown" || e.key === "PageUp") {
      e.preventDefault(); e.stopPropagation();
      carry = zoomState();
      return go(e.key === "PageDown" ? 1 : -1);
    }
    if (zoom || zoomImg()) {
      const k = e.key;
      if (zoomed() && ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(k)) {
        e.preventDefault(); e.stopPropagation(); return zoomPan(k);
      }
      if (zoomed() && k === "Escape") { e.preventDefault(); e.stopPropagation(); return zoomApply({ home: true }); }
      if (k === "+" || k === "=") { e.preventDefault(); e.stopPropagation(); return startZoom({ by: 1.5 }); }
      if (k === "1") { e.preventDefault(); e.stopPropagation(); return startZoom({ full: true }); }
      if (zoom && (k === "-" || k === "_")) { e.preventDefault(); e.stopPropagation(); return zoomApply({ by: 1 / 1.5 }); }
      if (zoom && k === "0") { e.preventDefault(); e.stopPropagation(); return zoomApply({ home: true }); }
    }
    if (e.key === " " && m && !e.target.closest(".bm-copyval")) {
      e.preventDefault(); e.stopPropagation();
      if (!e.repeat) { if (m.paused) m.play(); else m.pause(); }
    } else if (e.key === "ArrowLeft") { e.preventDefault(); e.stopPropagation(); go(-1); }
    else if (e.key === "ArrowRight") { e.preventDefault(); e.stopPropagation(); go(1); }
    else if ((e.key === "Home" || e.key === "End") && !m) { e.preventDefault(); e.stopPropagation(); jump(e.key === "End"); }
    else if (e.key === "i" && !e.shiftKey) toggleInfo();
    else if (e.key === "Delete" && ringById(ringId)?.show_trash !== false && !files[i].trashed) { e.preventDefault(); e.stopPropagation(); trashShown(true); }
  };
  document.addEventListener("keydown", onKey, true);
  // A focused button fires its click on Space *up*; keep that from closing
  // the viewer or paging while a player is open.
  const onKeyUp = (e) => {
    if (d.open && e.key === " " && $("video, audio", stage)) { e.preventDefault(); e.stopPropagation(); }
  };
  document.addEventListener("keyup", onKeyUp, true);
  let touch = null;
  // Swipes on a player are scrubbing, not paging.
  stage.addEventListener("touchstart", (e) => {
    touch = e.touches.length === 1 && !zoomed() && !e.target.closest("video, audio") ? e.touches[0].clientX : null;
    // Two fingers on a picture: hand it to the zoom viewer.
    if (e.touches.length === 2 && !zoom && zoomImg()) startZoom({ by: 1 });
  }, { passive: true });
  stage.addEventListener("touchend", (e) => {
    if (touch === null) return;
    const dx = e.changedTouches[0].clientX - touch;
    if (Math.abs(dx) > 50) go(dx < 0 ? 1 : -1);
    touch = null;
  });
  // Esc while zoomed in only zooms out (the dialog would close otherwise).
  d.addEventListener("cancel", (e) => { if (zoomed()) { e.preventDefault(); zoomApply({ home: true }); } });
  d.addEventListener("close", () => {
    endZoom();
    removeEventListener("pagehide", endZoom);
    document.removeEventListener("keydown", onKey, true);
    document.removeEventListener("keyup", onKeyUp, true);
    stopMedia();
    probeAbort?.abort();
    // Only drop our own "?open=" (not a "?show=" the Folder link just set).
    if (location.hash.includes("?open=")) history.replaceState(history.state, "", location.hash.split("?")[0]);
    d.remove();
    if (trigger?.isConnected) trigger.focus();
  });
  if (pref("bm-viewer-info", "0") === "1") toggleInfo();
  init(d);
  show();
  d.showModal();
  stage.focus({ preventScroll: true });
}

/* ---------- Calendar view --------------------------------------------- */

/* Files taken per day. On top a row of twelve months per year; one year at
   a time opens as day squares (Monday first), and a day opens its files
   below it, a page at a time. Dates are the files' own capture dates, read
   by the Ring; files without one are only counted. */
const CAL_KINDS = [["all", "All", -1], ["image", "Photos", 0], ["video", "Videos", 1], ["audio", "Audio", 2]];
const CAL_WORDS = [["photo", "photos"], ["video", "videos"], ["recording", "recordings"]];
const CAL_PAGE = 240;
const calCount = (n, k) => `${num(n)} ${CAL_WORDS[k][n === 1 ? 0 : 1]}`;
const calDate = (d, opt) => new Date(`${d}T00:00:00Z`).toLocaleDateString(undefined, { timeZone: "UTC", ...opt });
const calMonths = () => [...Array(12)].map((_, m) => new Date(Date.UTC(2000, m, 1)).toLocaleDateString(undefined, { timeZone: "UTC", month: "short" }));

function calendarView(ringId) {
  let root;
  let data = null;
  let error = null;
  let kind = pref("bm-cal-kind", "all");
  let year = null; // the open year; the newest when null
  // The open day: { date, total, files, offset (ids asked so far), done, loading, error }.
  let day = null;
  const slot = () => CAL_KINDS.find((k) => k[0] === kind)?.[2] ?? -1;
  const render = () => {
    const r = ringById(ringId);
    if (!r) { location.hash = "#/"; return; }
    root.innerHTML = calendarHtml(r, data, error, kind, slot(), year, day);
  };
  const dayTotal = (date) => {
    const row = data?.days.find((d) => d[0] === date);
    const k = slot();
    return row ? (k < 0 ? row[1] + row[2] + row[3] : row[k + 1]) : 0;
  };
  /* The next page of the open day: appended in place, so the list keeps
     its scroll position. */
  const loadMore = async () => {
    const d = day;
    if (!d || d.done || d.loading) return d?.loading;
    d.loading = (async () => {
      try {
        const ids = await api("GET", `/api/rings/${ringId}/ring-api/meta/day?date=${d.date}&kind=${kind}&offset=${d.offset}&limit=${CAL_PAGE}`);
        const files = ids.length ? await api("GET", `/api/rings/${ringId}/files/by-ring-id?ids=${ids.join(",")}`) : [];
        if (day !== d) return;
        const from = d.files?.length || 0;
        d.files = [...(d.files || []), ...files];
        d.offset += ids.length;
        d.done = ids.length !== CAL_PAGE; // an older Ring answers the whole day at once
        const list = root?.isConnected && $(".bm-cal__files", root);
        if (list && from) {
          list.insertAdjacentHTML("beforeend", calTiles(ringId, d.files, from));
          const n = $("#cal-day-n", root);
          if (n) n.textContent = calDayCount(d);
        } else if (root?.isConnected) render();
        // A tall window can show the whole page: ask for the next one.
        const l = root?.isConnected && $(".bm-cal__files", root);
        if (l && !d.done && nearEnd(l)) setTimeout(loadMore);
      } catch (err) {
        if (day !== d) return;
        d.error = err.message;
        d.done = true;
        if (root?.isConnected) render();
      } finally {
        d.loading = null;
      }
    })();
    return d.loading;
  };
  const nearEnd = (list) => list.scrollTop + list.clientHeight > list.scrollHeight - 600;
  const openDay = (date) => {
    if (day?.date === date) { day = null; return render(); }
    day = { date, total: dayTotal(date), files: null, offset: 0, done: false, loading: null };
    render();
    loadMore();
  };
  const closeDay = () => { day = null; render(); };
  const load = async () => {
    try { data = await api("GET", `/api/rings/${ringId}/ring-api/meta/calendar`); error = null; }
    catch (err) { error = err.message; }
    if (root?.isConnected) render();
  };
  const onKey = (e) => {
    if (!root.isConnected) { document.removeEventListener("keydown", onKey); return; }
    if (e.key !== "Escape" || !day || e.defaultPrevented || document.querySelector("dialog[open]")) return;
    e.preventDefault();
    closeDay();
  };
  return {
    mount(main) {
      root = document.createElement("div");
      root.className = "bm-page";
      main.append(root);
      root.addEventListener("change", (e) => {
        if (e.target.matches('input[name="cal-kind"]')) { kind = e.target.value; setPref("bm-cal-kind", kind); day = null; render(); }
      });
      root.addEventListener("click", (e) => {
        const y = e.target.closest("[data-year]");
        if (y) {
          const ny = Number(y.dataset.year);
          if (ny !== year) { year = ny; day = null; render(); }
          $(".bm-cal__year", root)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
          return;
        }
        const d = e.target.closest("[data-day]");
        if (d) return openDay(d.dataset.day);
        const f = e.target.closest("[data-cal-file]");
        if (f && day?.files) {
          const d0 = day;
          viewer(ringId, d0.files.slice(), Number(f.dataset.calFile), {
            has: () => day === d0 && !d0.done,
            load: async () => { await loadMore(); return d0.files.slice(); },
            changed: () => {},
          });
        }
        if (e.target.closest("[data-cal-close]")) closeDay();
      });
      // Scroll events do not bubble: listen while capturing.
      root.addEventListener("scroll", (e) => {
        if (e.target.matches?.(".bm-cal__files") && nearEnd(e.target)) loadMore();
      }, true);
      document.addEventListener("keydown", onKey);
      render();
      load();
    },
    update() {},
  };
}

function calendarHtml(r, data, error, kind, k, year, day) {
  const head = `<header class="tm-page-head"><div class="tm-page-head__text"><div class="tm-eyebrow tm-truncate">Files on ${esc(r.name)}</div>
    <h1 class="tm-page-title">Calendar</h1></div></header>`;
  if (error) return `${head}<div class="tm-alert tm-alert--danger" role="alert"><div class="tm-alert__body">${esc(error)}</div></div>`;
  if (!data) return `${head}<div class="tm-skeleton bm-skel"></div>`;
  const count = (row) => (k < 0 ? row[1] + row[2] + row[3] : row[k + 1]);
  const byDay = new Map();
  const byMonth = new Map(); // "YYYY-MM" -> [photos, videos, audio]
  for (const row of data.days) {
    if (!count(row)) continue;
    byDay.set(row[0], row);
    const m = byMonth.get(row[0].slice(0, 7)) || [0, 0, 0];
    for (let i = 0; i < 3; i++) m[i] += row[i + 1];
    byMonth.set(row[0].slice(0, 7), m);
  }
  const undated = k < 0 ? data.undated.reduce((a, b) => a + b, 0) : data.undated[k];
  const dated = [...byDay.values()].reduce((a, row) => a + count(row), 0);
  // Four shades, split at the quarters of the busy days (months).
  const levels = (ns) => {
    const s = ns.slice().sort((a, b) => a - b);
    const q = [0.25, 0.5, 0.75].map((f) => s[Math.floor(f * (s.length - 1))] || 0);
    return (n) => (!n ? 0 : n <= q[0] ? 1 : n <= q[1] ? 2 : n <= q[2] ? 3 : 4);
  };
  const level = levels([...byDay.values()].map(count));
  const mcount = (m) => (k < 0 ? m[0] + m[1] + m[2] : m[k]);
  const mlevel = levels([...byMonth.values()].map(mcount));
  const dYears = [...byDay.keys()].map((d) => Number(d.slice(0, 4)));
  const newest = dYears.length ? Math.max(...dYears) : null;
  const oldest = dYears.length ? Math.min(...dYears) : null;
  if (year === null || year > newest || year < oldest) year = newest;
  const kinds = (parts) => (k < 0 ? [0, 1, 2] : [k]).filter((i) => parts[i]).map((i) => calCount(parts[i], i)).join(" · ");
  const months = calMonths();

  // One row per year, newest first, years with nothing included.
  const yearRows = [];
  for (let y = newest; y !== null && y >= oldest; y--) {
    let total = 0;
    const cells = months.map((name, m) => {
      const key = `${y}-${String(m + 1).padStart(2, "0")}`;
      const parts = byMonth.get(key);
      const n = parts ? mcount(parts) : 0;
      total += n;
      if (!n) return `<i class="bm-cal__d bm-cal__m"></i>`;
      const t = `${name} ${y} · ${kinds(parts)}`;
      return `<button type="button" class="bm-cal__d bm-cal__m bm-cal__d--${mlevel(n)}" data-year="${y}" data-tm-tip="${esc(t)}" aria-label="${esc(t)}"></button>`;
    }).join("");
    yearRows.push(`<button type="button" class="bm-cal__oy tm-num${y === year ? " bm-cal__oy--on" : ""}" data-year="${y}" ${y === year ? 'aria-current="true"' : ""}>${y}</button>
      <span class="bm-cal__on tm-meta tm-num">${total ? num(total) : ""}</span>${cells}`);
  }
  const overview = `<div class="bm-cal__over"><span></span><span></span>${months.map((m) => `<span class="bm-cal__month">${esc(m)}</span>`).join("")}${yearRows.join("")}</div>`;

  const tip = (date, row) => `${calDate(date, { day: "numeric", month: "short", year: "numeric", weekday: "short" })} · ${kinds([row[1], row[2], row[3]])}`;
  const yearHtml = (y) => {
    const jan1 = Date.UTC(y, 0, 1);
    const lead = (new Date(jan1).getUTCDay() + 6) % 7; // Monday first
    const cells = [];
    const monthCols = [];
    let total = 0;
    for (let i = 0; i < lead; i++) cells.push(`<i class="bm-cal__pad"></i>`);
    for (let t = jan1; new Date(t).getUTCFullYear() === y; t += 86400000) {
      const dt = new Date(t);
      const date = dt.toISOString().slice(0, 10);
      if (dt.getUTCDate() === 1) monthCols.push([dt.getUTCMonth(), Math.floor(cells.length / 7)]);
      const row = byDay.get(date);
      const n = row ? count(row) : 0;
      total += n;
      cells.push(n
        ? `<button type="button" class="bm-cal__d bm-cal__d--${level(n)}${day?.date === date ? " bm-cal__d--on" : ""}" data-day="${date}" data-tm-tip="${esc(tip(date, row))}" aria-label="${esc(tip(date, row))}"></button>`
        : `<i class="bm-cal__d"></i>`);
    }
    const open = day && day.date.startsWith(`${y}-`) ? calDayHtml(r, day) : "";
    return `<section class="bm-cal__year">
      <h2 class="bm-cal__title"><span class="tm-num">${y}</span><span class="tm-meta tm-num">${num(total)}</span></h2>
      <div class="bm-cal__scroll"><div class="bm-cal__grid">
        ${monthCols.map(([m, c]) => `<span class="bm-cal__month" style="grid-column:${c + 2}">${esc(months[m])}</span>`).join("")}
        <span class="bm-cal__wd" style="grid-row:2">${esc(calWeekday(0))}</span><span class="bm-cal__wd" style="grid-row:4">${esc(calWeekday(2))}</span><span class="bm-cal__wd" style="grid-row:6">${esc(calWeekday(4))}</span>
        <div class="bm-cal__days">${cells.join("")}</div>
      </div></div>${open}</section>`;
  };
  const toolbar = `<div class="tm-toolbar">
    <fieldset class="tm-segmented tm-segmented--sm" aria-label="Kind"><legend class="tm-sr-only">Kind</legend>
      ${CAL_KINDS.map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="cal-kind" value="${id}" ${id === kind ? "checked" : ""}>${label}</label>`).join("")}
    </fieldset>
    <span class="tm-toolbar__spacer"></span>
    <span class="tm-meta tm-num">${num(dated)} dated${undated ? ` · ${num(undated)} without a date` : ""}</span>
    <span class="bm-cal__legend tm-meta" aria-hidden="true">Less ${[0, 1, 2, 3, 4].map((l) => `<i class="bm-cal__d bm-cal__d--${l}"></i>`).join("")} More</span>
  </div>`;
  const body = year !== null ? `${overview}${yearHtml(year)}`
    : `<div class="tm-empty"><div class="tm-empty__title">No dated files${kind === "all" ? "" : " of this kind"}</div><p class="tm-empty__text">Dates come from the metadata of indexed schemas.</p></div>`;
  return `${head}${toolbar}${body}`;
}

const calWeekday = (i) => new Date(Date.UTC(2024, 0, 1 + i)).toLocaleDateString(undefined, { timeZone: "UTC", weekday: "short" });

const calTiles = (ringId, files, from) => files.slice(from).map((f, j) => {
  const t = thumbUrl(ringId, f);
  return `<li><button type="button" class="bm-cal__file" data-cal-file="${from + j}" data-tm-tip="${esc(f.ring_path)}" aria-label="${esc(f.name)}">${t ? `<img src="${esc(t)}" alt="" loading="lazy" decoding="async">` : `<span class="bm-schema__noimg">${icon(f.kind === "video" ? "video" : f.kind === "image" ? "image" : "file")}</span>`}</button></li>`;
}).join("");

/* "1,234", or "200 of 1,234 here" once some asked files are not on this
   computer's list. */
const calDayCount = (d) => {
  const missing = d.offset - (d.files?.length || 0);
  return missing > 0 ? `${num(d.total - missing)} of ${num(d.total)} here` : num(d.total);
};

function calDayHtml(r, day) {
  const title = calDate(day.date, { weekday: "long", day: "numeric", month: "long", year: "numeric" });
  let body;
  if (day.error && !day.files?.length) body = `<p class="tm-meta tm-text-danger bm-pad">${esc(day.error)}</p>`;
  else if (!day.files) body = `<div class="tm-skeleton bm-schema__wait"></div>`;
  else if (!day.files.length && day.done) body = `<p class="tm-meta bm-pad">Not on this computer's list</p>`;
  else body = `<ul class="bm-cal__files">${calTiles(r.ring_id, day.files, 0)}</ul>`;
  return `<div class="tm-panel bm-cal__day"><div class="bm-cal__dayhead"><strong>${esc(title)}</strong><span class="tm-meta tm-num" id="cal-day-n">${calDayCount(day)}</span><span class="tm-toolbar__spacer"></span>
    <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-cal-close aria-label="Close" data-tm-tip="Close (Esc)">${icon("x", "tm-icon--sm")}</button></div>${body}</div>`;
}

/* ---------- Map view -------------------------------------------------- */

/* Where files were taken: groups with a count that split as the map zooms
   in (Supercluster), down to single files. A group that cannot split (all
   taken in one spot) opens its files below the map. Leaflet and
   Supercluster are loaded with the page, not with the app. */
let mapLibs = null;
function loadMapLibs() {
  if (mapLibs) return mapLibs;
  const css = document.createElement("link");
  css.rel = "stylesheet";
  css.href = "vendor/leaflet/leaflet.css";
  document.head.append(css);
  const script = (src) => new Promise((ok, fail) => {
    const s = document.createElement("script");
    s.src = src;
    s.onload = ok;
    s.onerror = () => fail(new Error(`Could not load ${src}`));
    document.head.append(s);
  });
  mapLibs = Promise.all([script("vendor/leaflet/leaflet.js"), script("vendor/supercluster/supercluster.min.js")])
    .catch((err) => { mapLibs = null; throw err; });
  return mapLibs;
}

const MAP_LAYERS = {
  map: ["https://tile.openstreetmap.org/{z}/{x}/{y}.png", '&copy; <a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noopener">OpenStreetMap</a> contributors', 19],
  sat: ["https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}", "Imagery &copy; Esri, Maxar, Earthstar Geographics", 19],
};
const MAP_MAX = 19;
/* A place with more files than this offers a picker of their dates. */
const MAP_PICK = 300;
/* Files closer than this (metres) are one spot: GPS wanders a few metres
   between shots in one room. This browser's choice (Settings); 0 = off. */
const mapGroupM = () => { const v = parseInt(pref("bm-map-group", "30"), 10); return Number.isFinite(v) ? Math.min(1000, Math.max(0, v)) : 30; };

/* Points (indexes into lat/lon) as spots within `r` metres of their first
   point: [{ lat, lon, members }], the place being the members' average. */
function mapSpots(lat, lon, idx, r) {
  const spots = [];
  if (r <= 0) {
    for (const i of idx) spots.push({ lat: lat[i], lon: lon[i], members: [i] });
    return spots;
  }
  const xy = (i) => [lon[i] * 111320 * Math.cos(lat[i] * Math.PI / 180), lat[i] * 110540];
  const grid = new Map();
  for (const i of idx) {
    const [x, y] = xy(i);
    const cx = Math.floor(x / r);
    const cy = Math.floor(y / r);
    let hit = null;
    for (let dx = -1; dx <= 1 && !hit; dx++) {
      for (let dy = -1; dy <= 1 && !hit; dy++) {
        for (const sp of grid.get(`${cx + dx},${cy + dy}`) || []) {
          if ((sp.x - x) ** 2 + (sp.y - y) ** 2 <= r * r) { hit = sp; break; }
        }
      }
    }
    if (hit) { hit.members.push(i); continue; }
    const sp = { x, y, members: [i] };
    spots.push(sp);
    const key = `${cx},${cy}`;
    if (!grid.has(key)) grid.set(key, []);
    grid.get(key).push(sp);
  }
  return spots.map((sp) => ({
    lat: sp.members.reduce((a, i) => a + lat[i], 0) / sp.members.length,
    lon: sp.members.reduce((a, i) => a + lon[i], 0) / sp.members.length,
    members: sp.members,
  }));
}

function mapView(ringId) {
  let root;
  let data = null;
  let error = null;
  let kind = pref("bm-map-kind", "all");
  let layerId = pref("bm-map-layer", "map");
  let map = null;
  let tiles = null;
  let markers = null;
  let index = null;
  let spot = null; // { ids, files, error, picked } of the open group or picked area
  let picking = false; // the next drag picks an area
  let area = null; // the picked area on the map (an L.rectangle)
  let pickedAt = 0; // when the last drag-pick ended (its own click must not undo it)
  let tById = new Map(); // Ring file id -> when taken (seconds, local time as UTC)
  const viewKey = `bm-map-view-${ringId}`;
  const slot = () => CAL_KINDS.find((k) => k[0] === kind)?.[2] ?? -1;

  const head = () => {
    const r = ringById(ringId);
    return `<header class="tm-page-head"><div class="tm-page-head__text"><div class="tm-eyebrow tm-truncate">Files on ${esc(r.name)}</div>
      <h1 class="tm-page-title">Map</h1></div></header>`;
  };
  const toolbar = (n) => `<div class="tm-toolbar">
    <fieldset class="tm-segmented tm-segmented--sm" aria-label="Kind"><legend class="tm-sr-only">Kind</legend>
      ${CAL_KINDS.map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="map-kind" value="${id}" ${id === kind ? "checked" : ""}>${label}</label>`).join("")}
    </fieldset>
    <fieldset class="tm-segmented tm-segmented--sm" aria-label="Map"><legend class="tm-sr-only">Map</legend>
      <label class="tm-segmented__option"><input type="radio" name="map-layer" value="map" ${layerId === "map" ? "checked" : ""}>Map</label>
      <label class="tm-segmented__option"><input type="radio" name="map-layer" value="sat" ${layerId === "sat" ? "checked" : ""}>Satellite</label>
    </fieldset>
    <button type="button" class="tm-btn tm-btn--outline tm-btn--sm" id="map-pick" aria-pressed="false" data-tm-tip="Drag over the map to pick its files (or Shift + drag)">${icon("select", "tm-icon--sm")}Select</button>
    <span class="tm-toolbar__spacer"></span>
    <span class="tm-meta tm-num" id="map-n">${n == null ? "" : `${num(n)} with a place`}</span>
  </div>`;

  const setLayer = () => {
    const [url, attribution, maxNativeZoom] = MAP_LAYERS[layerId] || MAP_LAYERS.map;
    if (tiles) tiles.remove();
    tiles = L.tileLayer(url, { attribution, maxNativeZoom, maxZoom: MAP_MAX, referrerPolicy: "origin", crossOrigin: false }).addTo(map);
    map.getContainer().classList.toggle("bm-map--street", (MAP_LAYERS[layerId] ? layerId : "map") === "map");
  };
  /* The shown points: indexes into data, of the picked kind. */
  const shown = () => {
    const k = slot();
    const idx = [];
    for (let i = 0; i < data.ids.length; i++) if (k < 0 || data.kind[i] === k) idx.push(i);
    return idx;
  };
  const build = () => {
    tById = new Map();
    for (let i = 0; i < data.ids.length; i++) tById.set(data.ids[i], data.t?.[i] ?? null);
    const idx = shown();
    const features = mapSpots(data.lat, data.lon, idx, mapGroupM()).map((sp) => ({
      type: "Feature",
      properties: { ids: sp.members.map((i) => data.ids[i]) },
      geometry: { type: "Point", coordinates: [sp.lon, sp.lat] },
    }));
    index = new Supercluster({
      radius: 60, maxZoom: MAP_MAX - 1,
      map: (p) => ({ n: p.ids.length }),
      reduce: (acc, p) => { acc.n += p.n; },
    });
    index.load(features);
    const n = root.querySelector("#map-n");
    if (n) n.textContent = `${num(idx.length)} with a place`;
    return features;
  };
  const paint = () => {
    if (!map || !index) return;
    const b = map.getBounds();
    const z = Math.round(map.getZoom());
    const items = index.getClusters([b.getWest() - 1, Math.max(-85, b.getSouth() - 1), b.getEast() + 1, Math.min(85, b.getNorth() + 1)], z);
    markers.clearLayers();
    for (const f of items) {
      const [lon, lat] = f.geometry.coordinates;
      const n = f.properties.cluster ? f.properties.n : f.properties.ids.length;
      const size = n === 1 ? 16 : Math.round(26 + Math.min(26, Math.log10(n) * 9));
      const html = n === 1 ? "" : `<span>${n >= 10000 ? `${Math.round(n / 1000)}k` : n >= 1000 ? `${(n / 1000).toFixed(1)}k` : n}</span>`;
      const m = L.marker([lat, lon], {
        icon: L.divIcon({ className: `bm-map__pt${n === 1 ? " bm-map__pt--one" : ""}`, html, iconSize: [size, size] }),
        keyboard: true, title: n === 1 ? "1 file" : `${num(n)} files`,
      });
      m.on("click", () => openGroup(f));
      markers.addLayer(m);
    }
  };
  const openGroup = (f) => {
    if (f.properties.cluster) {
      const zoom = index.getClusterExpansionZoom(f.properties.cluster_id);
      if (zoom <= MAP_MAX - 1 && zoom > map.getZoom()) {
        map.flyTo([f.geometry.coordinates[1], f.geometry.coordinates[0]], zoom, { duration: 0.5 });
        return;
      }
      return openSpot(index.getLeaves(f.properties.cluster_id, Infinity).flatMap((x) => x.properties.ids));
    }
    openSpot(f.properties.ids);
  };
  const clearArea = () => { area?.remove(); area = null; };
  /* The files below the map, newest first (or oldest), a page at a time.
     Over MAP_PICK of them a picker of their months (then days) narrows them. */
  const tOf = (id) => tById.get(id) ?? null;
  const sortIds = (ids, order) => ids.slice().sort((x, y) => {
    const a = tOf(x);
    const b = tOf(y);
    if (a === null || b === null) return a === null ? (b === null ? 0 : 1) : -1;
    return order === "oldest" ? a - b : b - a;
  });
  const ymd = (t) => new Date(t * 1000).toISOString().slice(0, 10);
  const spotSel = () => {
    const { y, m, d } = spot;
    if (y === null) return spot.all;
    return spot.all.filter((id) => {
      const t = tOf(id);
      if (y === "none") return t === null;
      if (t === null) return false;
      const s = ymd(t);
      return s.startsWith(String(y)) && (m === null || s.slice(5, 7) === m) && (d === null || s.slice(8, 10) === d);
    });
  };
  const openSpot = (ids, picked = false) => {
    if (!picked) clearArea();
    // One file opens at once.
    if (!picked && ids.length === 1) {
      spot = null;
      paintSpot();
      api("GET", `/api/rings/${ringId}/files/by-ring-id?ids=${ids[0]}`).then((files) => {
        if (files.length) viewer(ringId, files, 0, { has: () => false, load: async () => files, changed: () => {} });
        else { spot = { all: ids, picked, y: null, m: null, d: null, order: "newest" }; restartSpot(); }
      }).catch(() => {});
      return;
    }
    spot = { all: sortIds(ids, pref("bm-map-order", "newest")), picked, y: null, m: null, d: null, order: pref("bm-map-order", "newest") };
    restartSpot();
  };
  /* The picked dates or order changed: the first page again. */
  const restartSpot = () => {
    if (!spot) return;
    spot.sel = spotSel();
    spot.files = null;
    spot.offset = 0;
    spot.done = !spot.sel.length;
    spot.error = null;
    if (!spot.sel.length) spot.files = [];
    paintSpot();
    moreSpot();
  };
  const moreSpot = async () => {
    const sp = spot;
    if (!sp || sp.done || sp.loading) return sp?.loading;
    sp.loading = (async () => {
      try {
        const want = sp.sel.slice(sp.offset, sp.offset + CAL_PAGE);
        const files = await api("GET", `/api/rings/${ringId}/files/by-ring-id?ids=${want.join(",")}`);
        if (spot !== sp) return;
        const from = sp.files?.length || 0;
        sp.files = [...(sp.files || []), ...files];
        sp.offset += want.length;
        sp.done = sp.offset >= sp.sel.length;
        const list = root?.isConnected && $("#map-spot .bm-cal__files", root);
        if (list && from) {
          list.insertAdjacentHTML("beforeend", calTiles(ringId, sp.files, from).replaceAll("data-cal-file=", "data-map-file="));
          const n = $("#map-spot-n", root);
          if (n) n.textContent = spotCount(sp);
        } else paintSpot();
        const l = root?.isConnected && $("#map-spot .bm-cal__files", root);
        if (l && !sp.done && l.scrollTop + l.clientHeight > l.scrollHeight - 600) setTimeout(moreSpot);
      } catch (err) {
        if (spot !== sp) return;
        sp.error = err.message;
        sp.done = true;
        paintSpot();
      } finally {
        sp.loading = null;
      }
    })();
    return sp.loading;
  };
  const spotCount = (sp) => {
    const missing = sp.offset - (sp.files?.length || 0);
    const n = sp.sel.length;
    return missing > 0 ? `${num(n - missing)} of ${plural(n, "file", "files")} here` : plural(n, "file", "files");
  };
  const closeSpot = () => { spot = null; clearArea(); paintSpot(); };
  /* Months of the spot's files (and the days of the picked month). */
  const spotPicker = (sp) => {
    const byMonth = new Map();
    let none = 0;
    for (const id of sp.all) {
      const t = tOf(id);
      if (t === null) { none++; continue; }
      const k = ymd(t).slice(0, 7);
      byMonth.set(k, (byMonth.get(k) || 0) + 1);
    }
    const ys = [...new Set([...byMonth.keys()].map((k) => Number(k.slice(0, 4))))].sort((a, b) => b - a);
    const months = calMonths();
    const vals = [...byMonth.values()].sort((a, b) => a - b);
    const q = [0.25, 0.5, 0.75].map((f) => vals[Math.floor(f * (vals.length - 1))] || 0);
    const lv = (n) => (!n ? 0 : n <= q[0] ? 1 : n <= q[1] ? 2 : n <= q[2] ? 3 : 4);
    const rows = ys.map((y) => {
      let total = 0;
      const cells = months.map((name, i) => {
        const key = `${y}-${String(i + 1).padStart(2, "0")}`;
        const n = byMonth.get(key) || 0;
        total += n;
        if (!n) return `<i class="bm-cal__d bm-cal__m"></i>`;
        const on = sp.y === y && sp.m === key.slice(5);
        return `<button type="button" class="bm-cal__d bm-cal__m bm-cal__d--${lv(n)}${on ? " bm-cal__d--on" : ""}" data-sp-ym="${key}" data-tm-tip="${esc(`${name} ${y} · ${plural(n, "file", "files")}`)}" aria-label="${esc(`${name} ${y}, ${plural(n, "file", "files")}`)}"></button>`;
      }).join("");
      return `<button type="button" class="bm-cal__oy tm-num${sp.y === y && sp.m === null ? " bm-cal__oy--on" : ""}" data-sp-y="${y}">${y}</button><span class="bm-cal__on tm-meta tm-num">${num(total)}</span>${cells}`;
    }).join("");
    let days = "";
    if (sp.m !== null) {
      const dim = new Date(Date.UTC(sp.y, Number(sp.m), 0)).getUTCDate();
      const byDay = new Map();
      for (const id of sp.all) {
        const t = tOf(id);
        if (t === null) continue;
        const s = ymd(t);
        if (s.startsWith(`${sp.y}-${sp.m}`)) byDay.set(s.slice(8, 10), (byDay.get(s.slice(8, 10)) || 0) + 1);
      }
      const dv = [...byDay.values()].sort((a, b) => a - b);
      const dq = [0.25, 0.5, 0.75].map((f) => dv[Math.floor(f * (dv.length - 1))] || 0);
      const dl = (n) => (!n ? 0 : n <= dq[0] ? 1 : n <= dq[1] ? 2 : n <= dq[2] ? 3 : 4);
      days = `<div class="bm-spot__days">${[...Array(dim)].map((_, i) => {
        const dd = String(i + 1).padStart(2, "0");
        const n = byDay.get(dd) || 0;
        const tip = `${calDate(`${sp.y}-${sp.m}-${dd}`, { day: "numeric", month: "short", year: "numeric" })} · ${plural(n, "file", "files")}`;
        return n ? `<button type="button" class="bm-cal__d bm-spot__day bm-cal__d--${dl(n)}${sp.d === dd ? " bm-cal__d--on" : ""}" data-sp-d="${dd}" data-tm-tip="${esc(tip)}" aria-label="${esc(tip)}"><span>${i + 1}</span></button>`
          : `<i class="bm-cal__d bm-spot__day"><span>${i + 1}</span></i>`;
      }).join("")}</div>`;
    }
    return `<div class="bm-spot__pick"><div class="bm-spot__chips">
        <button type="button" class="tm-btn tm-btn--outline tm-btn--sm" data-sp-y="" aria-pressed="${sp.y === null}">All dates</button>
        ${none ? `<button type="button" class="tm-btn tm-btn--outline tm-btn--sm" data-sp-y="none" aria-pressed="${sp.y === "none"}">No date · ${num(none)}</button>` : ""}</div>
      <div class="bm-cal__over bm-spot__over"><span></span><span></span>${months.map((m) => `<span class="bm-cal__month">${esc(m)}</span>`).join("")}${rows}</div>${days}</div>`;
  };
  const paintSpot = () => {
    const el = root?.querySelector("#map-spot");
    if (!el) return;
    if (!spot) { el.innerHTML = ""; return; }
    const r = ringById(ringId);
    const sp = spot;
    let body;
    if (sp.error && !sp.files?.length) body = `<p class="tm-meta tm-text-danger bm-pad">${esc(sp.error)}</p>`;
    else if (!sp.files) body = `<div class="tm-skeleton bm-schema__wait"></div>`;
    else if (!sp.sel.length) body = "";
    else if (!sp.files.length && sp.done) body = `<p class="tm-meta bm-pad">Not on this computer's list</p>`;
    else body = `<ul class="bm-cal__files">${calTiles(r.ring_id, sp.files, 0).replaceAll("data-cal-file=", "data-map-file=")}</ul>`;
    const n = sp.sel.length;
    const acts = n ? `${r.show_tags !== false ? `<button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-map-act="tag">${icon("tag", "tm-icon--sm")}Tag…</button>` : ""}
      <button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-map-act="hide">Hide</button>
      ${r.show_trash !== false ? `<button class="tm-btn tm-btn--outline tm-btn--sm" type="button" data-map-act="trash">${icon("trash", "tm-icon--sm")}Trash</button>` : ""}` : "";
    const order = sp.all.length > 1 ? `<fieldset class="tm-segmented tm-segmented--sm" aria-label="Order"><legend class="tm-sr-only">Order</legend>
      ${[["newest", "Newest"], ["oldest", "Oldest"]].map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="map-order" value="${id}" ${id === sp.order ? "checked" : ""}>${label}</label>`).join("")}</fieldset>` : "";
    el.innerHTML = `<div class="tm-panel bm-cal__day"><div class="bm-cal__dayhead"><strong>${sp.picked ? "Picked" : "In this place"}</strong><span class="tm-meta tm-num" id="map-spot-n">${spotCount(sp)}</span><span class="tm-toolbar__spacer"></span>
      ${order}${acts}<button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-map-close aria-label="Close" data-tm-tip="Close (Esc)">${icon("x", "tm-icon--sm")}</button></div>
      ${sp.all.length > MAP_PICK ? spotPicker(sp) : ""}${body}</div>`;
    if (!sp.keepScroll) el.scrollIntoView({ block: "nearest", behavior: "smooth" });
  };
  /* After a change the files may have left the map (Trash, hidden). */
  const reload = async () => {
    try { data = await api("GET", `/api/rings/${ringId}/ring-api/meta/points`); } catch { return; }
    if (!root?.isConnected || !map) return;
    build();
    paint();
  };
  const act = async (what) => {
    const ids = spot?.sel;
    if (!ids?.length) return;
    const n = ids.length;
    const done = () => { closeSpot(); reload(); };
    if (what === "trash") {
      await trashFiles(ringId, { ids, n, ringIds: true }, true, done);
    } else if (what === "hide") {
      await tagChange(ringId, "files", { ids, tag: HIDDEN_TAG, add: true, ring_ids: true }, (r) => `Hidden: ${plural(r.changed, "file", "files")}`, done, 5000);
    } else if (what === "tag") {
      const a = await askTag({ ringId, title: `Tag ${plural(n, "file", "files")}` });
      if (a) await tagChange(ringId, "files", { ids, tag: a.tag, add: true, ring_ids: true }, (r) => `${a.tag}: ${plural(r.changed, "file", "files")} tagged`, done);
    }
  };
  const setPicking = (on) => {
    picking = on;
    const b = root?.querySelector("#map-pick");
    if (b) { b.setAttribute("aria-pressed", String(on)); b.classList.toggle("tm-btn--active", on); }
    map?.getContainer().classList.toggle("bm-map--pick", on);
  };
  /* Drag a rectangle (Select on, or Shift held): its files open below. */
  const pickByDrag = () => {
    const box = map.getContainer();
    map.boxZoom.disable();
    let from = null;
    let dragging = false;
    box.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || !(picking || e.shiftKey) || e.target.closest(".leaflet-control")) return;
      e.preventDefault();
      e.stopPropagation();
      dragging = map.dragging.enabled();
      map.dragging.disable();
      box.setPointerCapture(e.pointerId);
      from = map.mouseEventToLatLng(e);
      clearArea();
      area = L.rectangle([from, from], { className: "bm-map__area", weight: 2, dashArray: "4 3", fillOpacity: 0.12, interactive: false }).addTo(map);
    }, true);
    box.addEventListener("pointermove", (e) => {
      if (!from) return;
      area.setBounds(L.latLngBounds(from, map.mouseEventToLatLng(e)));
    }, true);
    const end = (e) => {
      if (!from) return;
      pickedAt = Date.now();
      const b = L.latLngBounds(from, map.mouseEventToLatLng(e));
      from = null;
      if (dragging) map.dragging.enable();
      setPicking(false);
      const p1 = map.latLngToContainerPoint(b.getNorthWest());
      const p2 = map.latLngToContainerPoint(b.getSouthEast());
      if (Math.abs(p1.x - p2.x) < 6 || Math.abs(p1.y - p2.y) < 6) { clearArea(); return; }
      area.setBounds(b);
      const ids = shown().filter((i) => b.contains([data.lat[i], data.lon[i]])).map((i) => data.ids[i]);
      openSpot(ids, true);
    };
    box.addEventListener("pointerup", end, true);
    box.addEventListener("pointercancel", end, true);
  };
  const onKey = (e) => {
    if (e.key !== "Escape" || e.defaultPrevented || document.querySelector("dialog[open]")) return;
    if (picking) { setPicking(false); e.preventDefault(); return; }
    if (spot || area) { e.preventDefault(); closeSpot(); }
  };

  const start = async () => {
    try {
      const [points] = await Promise.all([api("GET", `/api/rings/${ringId}/ring-api/meta/points`), loadMapLibs()]);
      data = points;
    } catch (err) { error = err.message; }
    if (!root?.isConnected) return;
    if (error) {
      root.querySelector("#map-box").outerHTML = `<div class="tm-alert tm-alert--danger" role="alert"><div class="tm-alert__body">${esc(error)}</div></div>`;
      return;
    }
    const box = root.querySelector("#map-box");
    box.classList.remove("tm-skeleton");
    map = L.map(box, { worldCopyJump: true, maxZoom: MAP_MAX, minZoom: 2 });
    setLayer();
    markers = L.layerGroup().addTo(map);
    pickByDrag();
    const features = build();
    let saved = null;
    try { saved = JSON.parse(localStorage.getItem(viewKey) || "null"); } catch { /* private mode */ }
    let mark = null;
    try { mark = JSON.parse(sessionStorage.getItem(`bm-map-mark-${ringId}`) || "null"); sessionStorage.removeItem(`bm-map-mark-${ringId}`); } catch { /* private mode */ }
    if (mark) L.circleMarker([mark.lat, mark.lon], { radius: 22, className: "bm-map__mark", interactive: false }).addTo(map);
    if (saved) map.setView([saved.lat, saved.lon], saved.z);
    else if (features.length) {
      const lats = features.map((f) => f.geometry.coordinates[1]);
      const lons = features.map((f) => f.geometry.coordinates[0]);
      map.fitBounds([[Math.min(...lats), Math.min(...lons)], [Math.max(...lats), Math.max(...lons)]], { padding: [30, 30], maxZoom: 15 });
    } else map.setView([30, 10], 2);
    // A click on the map (not on a group) lets the picked area go.
    map.on("click", () => { if (area && Date.now() - pickedAt > 400) closeSpot(); });
    map.on("moveend", () => {
      paint();
      const c = map.getCenter();
      try { localStorage.setItem(viewKey, JSON.stringify({ lat: c.lat, lon: c.lng, z: map.getZoom() })); } catch { /* private mode */ }
    });
    paint();
  };

  return {
    mount(main) {
      root = document.createElement("div");
      root.className = "bm-page";
      main.append(root);
      root.innerHTML = `${head()}${toolbar(null)}<div id="map-box" class="bm-map tm-skeleton"></div><div id="map-spot"></div>`;
      root.addEventListener("change", (e) => {
        if (e.target.matches('input[name="map-order"]') && spot) {
          spot.order = e.target.value; setPref("bm-map-order", spot.order);
          spot.all = sortIds(spot.all, spot.order);
          spot.keepScroll = true;
          restartSpot();
          spot.keepScroll = false;
        } else if (e.target.matches('input[name="map-kind"]')) {
          kind = e.target.value; setPref("bm-map-kind", kind);
          closeSpot();
          if (data && map) { build(); paint(); }
        } else if (e.target.matches('input[name="map-layer"]')) {
          layerId = e.target.value; setPref("bm-map-layer", layerId);
          if (map) setLayer();
        }
      });
      root.addEventListener("click", (e) => {
        const f = e.target.closest("[data-map-file]");
        if (f && spot?.files) {
          const sp = spot;
          viewer(ringId, sp.files.slice(), Number(f.dataset.mapFile), {
            has: () => spot === sp && !sp.done,
            load: async () => { await moreSpot(); return sp.files.slice(); },
            changed: () => {},
          });
        }
        const py = e.target.closest("[data-sp-y]");
        const pym = e.target.closest("[data-sp-ym]");
        const pd = e.target.closest("[data-sp-d]");
        if (spot && (py || pym || pd)) {
          if (py) { const v = py.dataset.spY; spot.y = v === "" ? null : v === "none" ? "none" : Number(v); spot.m = null; spot.d = null; }
          if (pym) {
            const [y, m] = pym.dataset.spYm.split("-");
            if (spot.y === Number(y) && spot.m === m) { spot.m = null; } else { spot.y = Number(y); spot.m = m; }
            spot.d = null;
          }
          if (pd) spot.d = spot.d === pd.dataset.spD ? null : pd.dataset.spD;
          spot.keepScroll = true;
          restartSpot();
          spot.keepScroll = false;
        }
        if (e.target.closest("[data-map-close]")) closeSpot();
        const a = e.target.closest("[data-map-act]");
        if (a) act(a.dataset.mapAct);
        if (e.target.closest("#map-pick")) setPicking(!picking);
      });
      // Scroll events do not bubble: listen while capturing.
      root.addEventListener("scroll", (e) => {
        const l = e.target;
        if (l.matches?.("#map-spot .bm-cal__files") && l.scrollTop + l.clientHeight > l.scrollHeight - 600) moreSpot();
      }, true);
      document.addEventListener("keydown", onKey);
      start();
    },
    update() {},
    leave() { document.removeEventListener("keydown", onKey); map?.remove(); map = null; },
  };
}

/* ---------- Activity view --------------------------------------------- */

function activityView() {
  let root;
  let lastHtml = "";
  const update = () => {
    const html = activityHtml();
    if (html === lastHtml) return;
    lastHtml = html;
    replaceKeepingFocus(root, html);
  };
  return {
    mount(main) {
      root = document.createElement("div");
      root.className = "bm-page";
      main.append(root);
      update();
    },
    update,
  };
}

function activityHtml() {
  const s = state.status;
  const h = state.history;
  const queued = s.rings.reduce((a, r) => a + r.queued_files, 0);
  const queuedB = s.rings.reduce((a, r) => a + r.queued_bytes, 0);
  const up = h.reduce((a, x) => a + x.uploaded, 0);
  const upB = h.reduce((a, x) => a + x.uploaded_bytes, 0);
  const failed = h.filter((x) => !x.ok).length;
  const lastAt = Math.max(0, ...h.map((x) => x.at));
  const rows = h.map((x) => `<tr>
      <td>${status(x.ok ? "complete" : "error", x.ok ? "OK" : "Failed", true)}</td>
      <td class="tm-table__primary">${esc(x.ring_name)}</td>
      <td class="${x.ok ? "" : "tm-text-danger"}">${esc(runSummary(x))}</td>
      <td>${esc(TRIGGER[x.trigger] || x.trigger)}</td>
      <td>${x.route ? esc(x.route.toUpperCase()) : "—"}</td>
      <td class="tm-col-num tm-num">${dur(x.duration_ms)}</td>
      <td class="tm-col-num tm-num">${esc(clock(x.at))}</td>
    </tr>`).join("");
  return `
  <header class="tm-page-head"><div class="tm-page-head__text"><div class="tm-eyebrow">All Rings</div><h1 class="tm-page-title">Activity</h1>
    <p class="tm-meta-row"><span>Since the daemon started</span><span>Watches folders and syncs every 15 min</span></p></div></header>
  <section class="tm-kpi-strip bm-kpis" aria-label="All Rings in numbers">
    <div class="tm-kpi"><div class="tm-kpi__label">Queued</div><div class="tm-kpi__value tm-num">${num(queued)}</div><div class="tm-kpi__foot">${bytes(queuedB)}</div></div>
    <div class="tm-kpi"><div class="tm-kpi__label">Uploaded</div><div class="tm-kpi__value tm-num">${num(up)}</div><div class="tm-kpi__foot">${bytes(upB)}</div></div>
    <div class="tm-kpi"><div class="tm-kpi__label">Failed syncs</div><div class="tm-kpi__value tm-num ${failed ? "tm-text-danger" : ""}">${num(failed)}</div><div class="tm-kpi__foot">of ${num(h.length)}</div></div>
    <div class="tm-kpi"><div class="tm-kpi__label">Last check</div><div class="tm-kpi__value bm-kpi-text">${esc(lastAt ? ago(lastAt) : "never")}</div><div class="tm-kpi__foot">${lastAt ? esc(clock(lastAt)) : "—"}</div></div>
  </section>
  <section class="tm-panel" aria-labelledby="h-syncs">
    <header class="tm-panel__head"><h2 class="tm-panel__title" id="h-syncs">Syncs</h2><span class="tm-panel__meta">newest first · last ${num(h.length)}</span></header>
    <div class="tm-panel__body tm-panel__body--flush">${
      h.length
        ? `<div class="tm-table-wrap tm-table-wrap--flush"><table class="tm-table bm-wide-only"><thead><tr><th>Result</th><th>Ring</th><th>What happened</th><th>Trigger</th><th>Route</th><th class="tm-col-num">Took</th><th class="tm-col-num">When</th></tr></thead><tbody>${rows}</tbody></table></div><ul class="tm-list bm-narrow-only">${h.map(runList).join("")}</ul>`
        : `<div class="tm-state"><div class="tm-state__icon">${icon("activity")}</div><h3 class="tm-state__title">No syncs yet</h3><p class="tm-state__body">${s.rings.length ? "The first sync runs right after the daemon starts." : "Pair a Ring first."}</p></div>`
    }</div>
  </section>`;
}

/* ---------- Pair view ------------------------------------------------- */

function pairView() {
  let cancelled = false;
  let pairing = false;
  return {
    mount(main) {
      const s = state.status;
      const root = document.createElement("div");
      root.className = "bm-page bm-narrow";
      root.innerHTML = `
      <header class="tm-page-head"><div class="tm-page-head__text"><div class="tm-eyebrow">${s.rings.length ? "Add Ring" : "Welcome"}</div><h1 class="tm-page-title">Pair with a Ring</h1>
        <p class="tm-meta-row"><span>Create a pairing code in the Ring's web panel or with <span class="tm-mono">bring pair</span>.</span></p></div></header>
      <form class="tm-panel" id="pair-form" novalidate>
        <div class="tm-panel__body bm-stack">
          <h2 class="tm-label">1. Pairing code</h2>
          <div class="tm-field"><label class="tm-field__label" for="pair-code">Pairing code</label>
            <textarea class="tm-textarea tm-input--mono" id="pair-code" rows="3" required autocomplete="off" spellcheck="false" placeholder="bring1:…"></textarea>
            <span class="tm-field__hint">Paste the whole code; it holds the Ring's address and a one-time secret.</span></div>
          <h2 class="tm-label">2. Names</h2>
          <div class="tm-field"><label class="tm-field__label" for="pair-device">This computer on the Ring</label>
            <input class="tm-input" id="pair-device" placeholder="${esc(s.hostname)}" maxlength="80" autocomplete="off">
            <span class="tm-field__hint">Its files go to a folder with this name. Empty = ${esc(s.hostname)}.</span></div>
          <div class="tm-field"><label class="tm-field__label" for="pair-ring">Ring name on this computer</label>
            <input class="tm-input" id="pair-ring" placeholder="e.g. Home Ring" maxlength="80" autocomplete="off">
            <span class="tm-field__hint">The Ring does not send a name; empty = its address (like 192.168.1.100). You can rename it later.</span></div>
        </div>
        <div class="tm-panel__foot bm-foot"><button class="tm-btn tm-btn--primary" id="pair-go" type="submit">Pair</button></div>
      </form>
      <section class="tm-panel" id="pair-sas" hidden aria-live="polite"></section>`;
      main.append(root);
      const form = $("#pair-form", root);
      const sasBox = $("#pair-sas", root);
      form.addEventListener("submit", async (e) => {
        e.preventDefault();
        const code = $("#pair-code", root).value.trim();
        if (!code) { setFieldError($("#pair-code", root), "Paste the pairing code."); return; }
        setFieldError($("#pair-code", root), "");
        const go = $("#pair-go", root);
        go.disabled = true;
        go.setAttribute("aria-busy", "true");
        let sas;
        try {
          sas = await api("POST", "/api/pair/start", { code, name: $("#pair-device", root).value.trim() || null });
        } catch (err) {
          setFieldError($("#pair-code", root), err.message);
          go.disabled = false;
          go.removeAttribute("aria-busy");
          return;
        }
        pairing = true;
        form.hidden = true;
        sasBox.hidden = false;
        sasBox.innerHTML = `<header class="tm-panel__head"><h2 class="tm-panel__title">3. Compare and approve</h2><span class="tm-panel__meta tm-mono">${esc(sas.ring_url)}</span></header>
          <div class="tm-panel__body bm-stack">
            <p>The Ring shows a code. Approve there only if it is the same as this one:</p>
            <p class="bm-sas tm-num" aria-label="Verification code ${esc(sas.sas.split("").join(" "))}">${esc(sas.sas)}</p>
            <span class="tm-status" id="pair-state">${mark("active")}Waiting for approval on the Ring…</span>
          </div>
          <div class="tm-panel__foot bm-foot"><button class="tm-btn tm-btn--outline" type="button" id="pair-cancel">Cancel</button></div>`;
        $("#pair-cancel", root).addEventListener("click", async () => {
          cancelled = true;
          pairing = false;
          try { await api("POST", "/api/pair/cancel"); } catch { /* gone anyway */ }
          location.hash = "#/";
        });
        const ringName = $("#pair-ring", root).value.trim() || null;
        while (!cancelled) {
          let res;
          try {
            res = await api("POST", "/api/pair/finish", { ring_name: ringName });
          } catch (err) {
            pairing = false;
            if (cancelled) return;
            $("#pair-state", root).outerHTML = `<div class="tm-alert tm-alert--danger" role="alert"><div class="tm-alert__body"><div class="tm-alert__title">Pairing failed</div>${esc(err.message)}</div></div>`;
            $("#pair-cancel", root).textContent = "Start over";
            return;
          }
          if (res.state === "paired") {
            pairing = false;
            toast({ tone: "success", title: `Paired with ${res.name}`, body: `This computer's files go to ${res.device_slug}/ on it.` });
            await refresh();
            location.hash = `#/ring/${res.ring_id}`;
            return;
          }
        }
      });
    },
    leave() {
      if (pairing) {
        cancelled = true;
        api("POST", "/api/pair/cancel").catch(() => {});
      }
    },
  };
}

/* ---------- Settings view --------------------------------------------- */

function settingsView() {
  return {
    mount(main) {
      const s = state.status;
      const cur = window.bmTheme.get();
      const themes = [["system", "System"], ["light", "Light"], ["dark", "Dark"], ["coffee", "Coffee"]];
      const root = document.createElement("div");
      root.className = "bm-page bm-narrow";
      root.innerHTML = `
      <header class="tm-page-head"><div class="tm-page-head__text"><div class="tm-eyebrow">Daemon</div><h1 class="tm-page-title">Settings</h1></div></header>
      <section class="tm-panel" aria-labelledby="h-rings"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-rings">Rings</h2>
          <button type="button" class="tm-btn tm-btn--outline tm-btn--sm" id="rings-check">Check again</button></header>
        <div class="tm-panel__body bm-stack"><p class="tm-meta">The Rings this computer is paired with: where they are, whether they answer, their version and their devices.</p>
          <div class="bm-stack" id="rings-list"></div></div></section>
      <section class="tm-panel" aria-labelledby="h-sharing"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-sharing">Sharing</h2></header>
        <form id="sharing-setup" class="tm-panel__body bm-stack">
          <label class="tm-field"><span class="tm-label">Sharing service address</span>
            <input name="address" class="tm-input" type="url" autocomplete="off" spellcheck="false" required disabled>
          </label>
          <p class="tm-meta" role="status">Reading sharing settings…</p>
          <div class="bm-actions"><button class="tm-btn tm-btn--primary" disabled>Save</button></div>
        </form></section>
      <section class="tm-panel" aria-labelledby="h-look"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-look">Appearance</h2></header>
        <div class="tm-panel__body"><fieldset class="tm-segmented" id="theme" aria-label="Theme"><legend class="tm-sr-only">Theme</legend>
          ${themes.map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="theme" value="${id}" ${id === cur ? "checked" : ""}>${label}</label>`).join("")}
        </fieldset>
        <label class="tm-field bm-mt"><span class="tm-label">Dates</span>
          <select class="tm-select" id="date-format">${DATE_FORMATS.map(([id, label]) => `<option value="${id}" ${id === dateFormat ? "selected" : ""}>${esc(label)}</option>`).join("")}</select></label>
        <p class="tm-meta bm-mt">Saved in this browser only.</p></div></section>
      <section class="tm-panel" aria-labelledby="h-tags"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-tags">Tags</h2></header>
        <div class="tm-panel__body bm-stack">
          <span class="tm-label" id="h-tagpick">Tag filter</span>
          <fieldset class="tm-segmented" id="tag-pick" aria-labelledby="h-tagpick"><legend class="tm-sr-only">Tag filter</legend>
            ${[["one", "One tag"], ["combine", "Combine tags"]].map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="tag-pick" value="${id}" ${id === tagPick() ? "checked" : ""}>${label}</label>`).join("")}
          </fieldset>
          <p class="tm-meta"><strong>One tag:</strong> a click shows the files with it; a click on another tag switches to that one.<br>
            <strong>Combine tags:</strong> a click shows the files with the tag, a second click the files without it, a third lets it go; several tags work together.</p>
          <span class="tm-label bm-mt" id="h-taggroups">Tag groups</span>
          <fieldset class="tm-segmented" id="tag-groups" aria-labelledby="h-taggroups"><legend class="tm-sr-only">Tag groups</legend>
            ${[["show", "Show"], ["hide", "Hide"]].map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="tag-groups" value="${id}" ${(id === "show") === tagGroups() ? "checked" : ""}>${label}</label>`).join("")}
          </fieldset>
          <p class="tm-meta">A “/” puts a tag in a group: people/Anna is Anna in the group people. Hide shows only Anna on the chips (the whole name is in the tip). Saved in this browser only.</p></div></section>
      <section class="tm-panel" aria-labelledby="h-hidden"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-hidden">Hidden files</h2></header>
        <div class="tm-panel__body bm-stack">
          <fieldset class="tm-segmented" id="hidden-show" aria-labelledby="h-hidden"><legend class="tm-sr-only">Hidden files</legend>
            ${[["hide", "Hide"], ["show", "Show"]].map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="hidden-show" value="${id}" ${(id === "show") === hiddenShown() ? "checked" : ""}>${label}</label>`).join("")}
          </fieldset>
          <label class="tm-field"><span class="tm-label">Auto-hide after (minutes)</span>
            <input class="tm-input bm-num-input" type="number" id="hidden-min" min="1" max="1440" value="${hiddenMinutes()}"></label></div></section>
      <section class="tm-panel" aria-labelledby="h-map"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-map">Map</h2></header>
        <div class="tm-panel__body bm-stack">
          <label class="tm-field"><span class="tm-label">One spot within (metres)</span>
            <input class="tm-input bm-num-input" type="number" id="map-group" min="0" max="1000" value="${mapGroupM()}"></label>
          <p class="tm-meta">Files taken this close together stay one group at any zoom; 0 splits them down to single files. Saved in this browser only.</p></div></section>
      <section class="tm-panel" aria-labelledby="h-trash"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-trash">Trash</h2></header>
        <div class="tm-panel__body bm-stack">
          <span class="tm-label" id="trash-ask-l">Ask before moving files to the Trash</span>
          <fieldset class="tm-segmented" id="trash-ask" aria-labelledby="trash-ask-l"><legend class="tm-sr-only">Ask before moving files to the Trash</legend>
            ${[["never", "Never"], ["many", "For many files"], ["always", "Always"]].map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="trash-ask" value="${id}" ${id === trashAsk() ? "checked" : ""}>${label}</label>`).join("")}
          </fieldset>
          <label class="tm-field" id="trash-min-f" ${trashAsk() === "many" ? "" : "hidden"}><span class="tm-label">From how many files</span>
            <input class="tm-input bm-num-input" type="number" id="trash-min" min="2" max="100000" value="${trashMin()}"></label>
          <p class="tm-meta">Without a question the Trash shows Undo for 5 seconds. Saved in this browser only.</p></div></section>
      <section class="tm-panel" aria-labelledby="h-start" id="start-panel" hidden><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-start">Start at login</h2></header>
        <div class="tm-panel__body bm-stack">
          <label class="bm-switchrow"><input type="checkbox" class="tm-switch" role="switch" id="autostart"><span>Start bring-moon when I log in</span></label>
          <p class="tm-meta" id="autostart-meta"></p></div></section>
      <section class="tm-panel" aria-labelledby="h-debug"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-debug">Debug</h2></header>
        <div class="tm-panel__body bm-stack">
          <label class="bm-switchrow"><input type="checkbox" class="tm-switch" role="switch" id="debug" ${debugOn() ? "checked" : ""}><span>Measure playback</span></label>
          <p class="tm-meta">Shows in the viewer's details how long each video took to start and where the time went, and where a file is on this computer. Saved in this browser only.</p></div></section>
      <section class="tm-panel" aria-labelledby="h-about"><header class="tm-panel__head"><h2 class="tm-panel__title" id="h-about">About</h2></header>
        <div class="tm-panel__body"><dl class="bm-kv">
          <dt>Daemon</dt><dd class="tm-mono">bring-moon ${esc(s.version)}</dd>
          <dt>Computer</dt><dd>${esc(s.hostname)}</dd>
          <dt>Rings</dt><dd>${num(s.rings.length)}</dd>
          <dt>Listens on</dt><dd class="tm-mono">${esc(location.host)} (this computer only)</dd>
          <dt>Local files</dt><dd>Never deleted or moved</dd>
        </dl>
        <p class="tm-meta bm-mt">The daemon does the uploads; closing this page does not stop them. After a restart the daemon prints a new link (or run <span class="tm-mono">bring-moon open</span>).</p></div></section>`;
      main.append(root);
      $("#theme", root).addEventListener("change", (e) => window.bmTheme.set(e.target.value));
      $("#map-group", root).addEventListener("change", (e) => {
        const v = parseInt(e.target.value, 10);
        setPref("bm-map-group", String(Number.isFinite(v) ? Math.min(1000, Math.max(0, v)) : 30));
        e.target.value = mapGroupM();
      });
      $("#date-format", root).addEventListener("change", (e) => {
        dateFormat = e.target.value;
        setPref("bm-date", dateFormat);
        state.lastStatusJson = ""; // redraw the dates in the sidebar and top bar too
        renderChrome();
      });
      $("#debug", root).addEventListener("change", (e) => { setPref("bm-debug", e.target.checked ? "1" : "0"); tellDebug(); });
      // Each Ring is asked for itself; one that does not answer holds up nothing.
      const ringCard = (r, o) => {
        const badge = !o ? '<span class="tm-badge tm-badge--pending">Asking…</span>'
          : !o.reachable ? '<span class="tm-badge tm-badge--danger">Not reachable</span>'
          : o.outdated ? '<span class="tm-badge tm-badge--warning">Update bringd</span>'
          : '<span class="tm-badge tm-badge--success">Up to date</span>';
        return `<div class="tm-group"><div class="tm-group__head">${esc(r.name)}</div><div class="bm-ring-ov bm-stack">
          <div>${badge}${o?.version ? ` <span class="tm-mono tm-meta">bringd ${esc(o.version)}</span>` : ""}</div>
          <dl class="bm-kv"><dt>LAN</dt><dd class="tm-mono">${esc(r.lan_url)}</dd>${r.wan_url ? `<dt>WAN</dt><dd class="tm-mono">${esc(r.wan_url)}</dd>` : ""}
            <dt>This computer</dt><dd>${esc(r.device_slug)}${o ? ` · ${num(o.files_on_ring)} files on the Ring` : ""}</dd>
            ${o?.devices?.length ? `<dt>Devices</dt><dd><span>${o.devices.map((d) => `${esc(d.name)}${d.you ? " (this computer)" : ""} <span class="tm-meta">· ${d.last_seen_at ? `seen ${ago(d.last_seen_at)}` : "never seen"}</span>`).join("<br>")}</span></dd>` : ""}</dl>
          ${o?.outdated ? `<p class="tm-meta">Older than this Moon (${esc(o.moon_version)}): new things, like the Trash, may be missing. On the Ring's computer run <span class="tm-mono">./dist/update-ring.sh --pull</span>.</p>` : ""}
          ${o?.error ? `<p class="tm-meta bm-libs__err">${esc(o.error)}</p>` : ""}</div></div>`;
      };
      const checkRings = () => {
        const list = $("#rings-list", root);
        const rings = state.status?.rings || [];
        list.innerHTML = rings.length ? rings.map((r) => `<div data-ov="${esc(r.ring_id)}">${ringCard(r, null)}</div>`).join("") : '<p class="tm-meta">No Rings yet.</p>';
        for (const r of rings) {
          api("GET", `/api/rings/${r.ring_id}/overview`)
            .catch((e) => ({ reachable: false, error: e.message, devices: [] }))
            .then((o) => { const el = list.querySelector(`[data-ov="${CSS.escape(r.ring_id)}"]`); if (el) el.innerHTML = ringCard(r, o); });
        }
      };
      checkRings();
      $("#rings-check", root).addEventListener("click", checkRings);
      const shareForm = $("#sharing-setup", root);
      const shareAddress = $("input", shareForm);
      const shareSave = $("button", shareForm);
      const shareStatus = $("[role=status]", shareForm);
      const showShareStatus = ({ address, applied, total }, clear) => {
        if (clear) shareAddress.value = address;
        shareStatus.textContent = address
          ? `${applied} of ${total} paired Rings configured. Offline Rings update when they reconnect.`
          : "This address applies to all paired Rings.";
      };
      api("GET", "/api/sharing").then((value) => showShareStatus(value, true)).catch((error) => {
        shareStatus.textContent = error.message;
      }).finally(() => {
        shareAddress.disabled = false;
        shareSave.disabled = false;
      });
      shareForm.addEventListener("submit", async (event) => {
        event.preventDefault();
        shareSave.disabled = true;
        shareStatus.textContent = "Connecting to the share service…";
        try {
          const value = await api("PUT", "/api/sharing", { address: shareAddress.value.trim() });
          showShareStatus(value, true);
        } catch (error) {
          shareStatus.textContent = error.message;
        } finally {
          shareSave.disabled = false;
        }
      });
      $("#tag-pick", root).addEventListener("change", (e) => setPref("bm-tag-pick", e.target.value));
      $("#tag-groups", root).addEventListener("change", (e) => setPref("bm-tag-groups", e.target.value));
      $("#hidden-show", root).addEventListener("change", (e) => setHidden(e.target.value === "show"));
      $("#hidden-min", root).addEventListener("change", (e) => {
        const n = Math.max(1, Math.min(1440, parseInt(e.target.value, 10) || 10));
        e.target.value = n;
        setPref("bm-hidden-min", String(n));
      });
      $("#trash-ask", root).addEventListener("change", (e) => {
        setPref("bm-trash-ask", e.target.value);
        $("#trash-min-f", root).hidden = e.target.value !== "many";
      });
      $("#trash-min", root).addEventListener("change", (e) => {
        const n = Math.max(2, Math.min(100000, parseInt(e.target.value, 10) || 10));
        e.target.value = n;
        setPref("bm-trash-min", String(n));
      });
      const sw = $("#autostart", root);
      const showStart = (st) => {
        sw.checked = st.enabled;
        const what = st.manager === "launchd" ? "LaunchAgent" : "systemd user unit";
        $("#autostart-meta", root).innerHTML = st.enabled
          ? `${what}: <span class="tm-mono tm-wrap-anywhere">${esc(tilde(st.file))}</span>. It runs <span class="tm-mono tm-wrap-anywhere">${esc(tilde(st.exe))}</span>.`
          : `Off. Turning it on writes a ${what}; it takes over from the next login.`;
        $("#start-panel", root).hidden = false;
      };
      api("GET", "/api/autostart").then(showStart).catch(() => { /* not available: keep hidden */ });
      sw.addEventListener("change", async () => {
        sw.disabled = true;
        try {
          showStart(await api("POST", "/api/autostart", { enabled: sw.checked }));
          toast({ tone: "success", title: sw.checked ? "Starts at login" : "No longer starts at login" });
        } catch (e) {
          sw.checked = !sw.checked;
          toast({ tone: "danger", title: "That did not work", body: e.message });
        } finally {
          sw.disabled = false;
        }
      });
    },
  };
}

/* ---------- Start ----------------------------------------------------- */

$("#sync-all").addEventListener("click", (e) => syncNow(e.currentTarget));

async function start() {
  init(document);
  for (let i = 0; ; i++) {
    try {
      state.status = await api("GET", "/api/status");
      state.lastStatusJson = JSON.stringify(state.status);
      break;
    } catch (e) {
      if (e.status === 401) return;
      $("#main").innerHTML = `<div class="bm-page bm-narrow"><div class="tm-state tm-state--error" role="alert"><div class="tm-state__icon">${icon("ring")}</div>
        <h1 class="tm-state__title">bring-moon is not answering</h1><p class="tm-state__body">${esc(e.message)} Retrying…</p></div></div>`;
      await new Promise((r) => setTimeout(r, Math.min(10000, 1000 * (i + 1))));
    }
  }
  if (debugOn()) tellDebug();
  try { state.history = await api("GET", "/api/activity"); } catch { /* empty */ }
  state.historyAt = Math.max(0, ...state.status.rings.map((r) => r.last_sync?.at || 0));
  route();
  schedule();
}
start();
