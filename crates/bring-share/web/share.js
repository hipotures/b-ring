// B-Ring public read-only share UI.
// Built on The Mechanics; never exposes Ring paths, Ring status, tags, or share controls.

import { init, toast } from "/s/_assets/vendor/the-mechanics/the-mechanics.js";

const $ = (sel, root = document) => root.querySelector(sel);
const esc = (v) =>
  String(v ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

const boot = JSON.parse($("#share-boot").textContent);
const BASE = boot.base; // "/s/<token>"

const PATHS = {
  folder: "M1.5 3h5l1.5 1.5h6.5v9h-13z",
  calendar: "M2 3.5h12v10H2zM2 6.5h12M5 2v3M11 2v3",
  pin: "M8 14.5s-4.5-4.2-4.5-7.5a4.5 4.5 0 0 1 9 0c0 3.3-4.5 7.5-4.5 7.5zM8 8.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3",
  chevronRight: "M6 3.5l4.5 4.5L6 12.5",
  chevronLeft: "M10 3.5L5.5 8l4.5 4.5",
  up: "M8 13V3M4 7l4-4 4 4",
  down: "M8 3v10M4 9l4 4 4-4",
  home: "M2 7.5L8 2l6 5.5M3.5 6.5v7h9v-7",
  copy: "M5.5 5.5h8v8h-8zM10.5 5.5v-3h-8v8h3",
  file: "M3 1.5h7l3 3v10H3zM10 1.5v3h3",
  image: "M1.5 2.5h13v11h-13zM1.5 11l4-4 3 3 2-2 4 4M10.5 6h.01",
  video: "M1.5 3.5h9v9h-9zM10.5 6.5l4-2.5v8l-4-2.5",
  download: "M8 2v8.5M4.5 7L8 10.5 11.5 7M2.5 13.5h11",
  grid: "M2 2h5v5H2zM9 2h5v5H9zM2 9h5v5H2zM9 9h5v5H9z",
  list: "M2 4h12M2 8h12M2 12h12",
  info: "M8 14.5a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13zM8 7v4.5M8 4.5v.01",
  x: "M3.5 3.5l9 9M12.5 3.5l-9 9",
  search: "M7 12.5a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11zM11 11l3.5 3.5",
  sun: "M8 1.5v1.8M8 12.7v1.8M1.5 8h1.8M12.7 8h1.8M3.4 3.4l1.3 1.3M11.3 11.3l1.3 1.3M12.6 3.4l-1.3 1.3M4.7 11.3l-1.3 1.3M11 8a3 3 0 1 1-6 0 3 3 0 0 1 6 0z",
};
const icon = (name, cls = "") =>
  `<svg class="tm-icon ${cls}" viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="${PATHS[name] || PATHS.file}"/></svg>`;

const FILE_GLYPHS = {
  image: "M21 19V5c0-1.1-.9-2-2-2H5c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h14c1.1 0 2-.9 2-2zM8.5 13.5l2.5 3.01L14.5 12l4.5 6H5l3.5-4.5z",
  video: "M17 10.5V7c0-.55-.45-1-1-1H4c-.55 0-1 .45-1 1v10c0 .55.45 1 1 1h12c.55 0 1-.45 1-1v-3.5l4 4v-11l-4 4z",
  audio: "M12 3v10.55c-.59-.34-1.27-.55-2-.55-2.21 0-4 1.79-4 4s1.79 4 4 4 4-1.79 4-4V7h4V3h-6z",
  pdf: "M14 2H6c-1.1 0-2 .9-2 2v16c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V8l-6-6zm4 18H6V4h7v5h5v11z",
  file: "M14 2H6c-1.1 0-2 .9-2 2v16c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V8l-6-6zm4 18H6V4h7v5h5v11z",
};

const pref = (k, d) => { try { return localStorage.getItem(k) || d; } catch { return d; } };
const setPref = (k, v) => { try { localStorage.setItem(k, v); } catch { /* private mode */ } };

function bytes(n) {
  if (!n) return "0 B";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n >= 100 || i === 0 ? Math.round(n) : n.toFixed(1)} ${u[i]}`;
}
const num = (n) => new Intl.NumberFormat().format(n);
const plural = (n, one, many) => `${num(n)} ${n === 1 ? one : many}`;
const pad2 = (n) => String(n).padStart(2, "0");

function fmtDate(secs, withSeconds = false) {
  if (!secs) return "";
  const t = new Date(secs * 1000);
  const d = `${pad2(t.getDate())}.${pad2(t.getMonth() + 1)}.${t.getFullYear()}`;
  const hm = `${pad2(t.getHours())}:${pad2(t.getMinutes())}${withSeconds ? `:${pad2(t.getSeconds())}` : ""}`;
  return `${d} ${hm}`;
}

function extOf(name) {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

function kind(f) {
  const m = f.mime || "";
  if (m.startsWith("image/")) return "image";
  if (m.startsWith("video/")) return "video";
  if (m.startsWith("audio/")) return "audio";
  if (m === "application/pdf") return "pdf";
  return "other";
}

const fileGlyph = (f, cls = "") =>
  `<svg class="tm-icon bm-glyph ${cls}" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="${FILE_GLYPHS[kind(f)] || FILE_GLYPHS.file}"/></svg>`;

const filePlaceholder = (f, cls = "") => {
  const e = extOf(f.name).slice(0, 4).toUpperCase();
  return `${fileGlyph(f, cls)}${e ? `<span class="bm-ext">${esc(e)}</span>` : ""}`;
};

function fileName(name) {
  const dot = name.lastIndexOf(".");
  if (dot <= 0 || name.length - dot > 8) return `<span class="bm-fname"><span class="bm-fname__stem">${esc(name)}</span></span>`;
  return `<span class="bm-fname"><span class="bm-fname__stem">${esc(name.slice(0, dot))}</span><span class="bm-fname__ext">${esc(name.slice(dot))}</span></span>`;
}

const SHOWABLE = /^image\/(jpeg|png|gif|webp|avif|bmp|svg\+xml)$/;
const thumbUrl = (f) => (f.thumbnail ? `${BASE}/file/${f.id}/thumbnail` : null);
const previewUrl = (f) => (kind(f) === "image" && f.mime !== "image/svg+xml" ? `${BASE}/file/${f.id}/preview` : null);
const viewUrl = (f) => `${BASE}/file/${f.id}/view`;
const downloadUrl = (f) => `${BASE}/file/${f.id}/download`;

async function apiJson(path) {
  const res = await fetch(`${BASE}/api/${path}`, { credentials: "same-origin" });
  if (!res.ok) throw new Error(res.status === 404 ? "This share or item is unavailable." : "The Ring is temporarily unavailable.");
  return res.json();
}

const encodeDir = (dir) => dir.split("/").filter(Boolean).map(encodeURIComponent).join("/");
function decodeDir(s) {
  try { return s.split("/").filter(Boolean).map(decodeURIComponent).join("/"); } catch { return ""; }
}
const dirHref = (dir = "") => (dir ? `#/dir/${encodeDir(dir)}` : "#/");

/* ---------- Theme cycle button ---------------------------------------- */

const THEMES = ["system", "light", "dark", "coffee"];
const THEME_LABEL = { system: "Theme: System", light: "Theme: Light", dark: "Theme: Dark", coffee: "Theme: Coffee" };

function themeButton() {
  const cur = window.bmTheme?.get() || "system";
  return `<button class="tm-btn tm-btn--outline tm-btn--icon" type="button" data-act="theme" aria-label="${THEME_LABEL[cur]}" data-tm-tip="${THEME_LABEL[cur]}">${icon("sun")}</button>`;
}

function cycleTheme(btn) {
  const cur = window.bmTheme?.get() || "system";
  const next = THEMES[(THEMES.indexOf(cur) + 1) % THEMES.length];
  window.bmTheme?.set(next);
  btn.dataset.tmTip = THEME_LABEL[next];
  btn.setAttribute("aria-label", THEME_LABEL[next]);
  toast({ tone: "info", title: THEME_LABEL[next] });
}

/* ---------- Full-window File Viewer ----------------------------------- */

const META_LABEL = {
  taken_at: "Taken",
  make: "Camera make",
  model: "Camera",
  lens: "Lens",
  width: "Width",
  height: "Height",
  iso: "ISO",
  exposure_s: "Shutter",
  f_number: "Aperture",
  focal_mm: "Focal length",
  duration_ms: "Duration",
  title: "Title",
  artist: "Artist",
  album: "Album",
  lat: "Latitude",
  lon: "Longitude",
};

function fmtMetaVal(k, v) {
  if (k === "duration_ms" && /^\d+$/.test(String(v))) {
    const s = Math.round(Number(v) / 1000);
    return s < 60 ? `${s} s` : `${Math.floor(s / 60)}:${pad2(s % 60)}`;
  }
  return String(v);
}

function openViewer(files, start, more) {
  let i = start;
  let infoOpen = pref("bm-share-info", "0") === "1";
  let metaSeq = 0;
  const trigger = document.activeElement;
  const d = document.createElement("dialog");
  d.className = "tm-dialog bm-viewer";
  d.setAttribute("aria-label", "File preview");
  d.innerHTML = `
    <header class="bm-viewer__bar">
      <div class="bm-viewer__title"><span class="tm-truncate" id="vw-name"></span><span class="tm-meta tm-num" id="vw-pos"></span></div>
      <button class="tm-btn tm-btn--ghost tm-btn--icon" type="button" id="vw-info-btn" aria-pressed="false" aria-label="Details" data-tm-tip="Details (I)">${icon("info")}</button>
      <a class="tm-btn tm-btn--ghost tm-btn--icon" id="vw-dl" aria-label="Download" data-tm-tip="Download">${icon("download")}</a>
      <button class="tm-btn tm-btn--ghost tm-btn--icon" type="button" id="vw-close" aria-label="Close" data-tm-tip="Close (Esc)">${icon("x")}</button>
    </header>
    <div class="bm-viewer__main">
      <button class="tm-btn tm-btn--outline tm-btn--icon bm-viewer__nav bm-viewer__prev" type="button" id="vw-prev" aria-label="Previous" data-tm-tip="Previous (←)">${icon("chevronLeft")}</button>
      <div class="bm-viewer__stage" id="vw-stage" tabindex="-1"></div>
      <button class="tm-btn tm-btn--outline tm-btn--icon bm-viewer__nav bm-viewer__next" type="button" id="vw-next" aria-label="Next" data-tm-tip="Next (→)">${icon("chevronRight")}</button>
      <aside class="bm-viewer__info" id="vw-info" hidden></aside>
    </div>`;
  document.body.append(d);

  const stage = $("#vw-stage", d);
  const info = $("#vw-info", d);
  const infoBtn = $("#vw-info-btn", d);
  const prevBtn = $("#vw-prev", d);
  const nextBtn = $("#vw-next", d);
  const dl = $("#vw-dl", d);

  function stopMedia() {
    stage.querySelectorAll("video, audio").forEach((m) => { m.pause(); m.removeAttribute("src"); m.load(); });
  }

  // OpenSeadragon zoom (same mechanism as bring-moon).
  let zoom = null;
  let shown = 0;
  const dpr = () => window.devicePixelRatio || 1;
  const zoomImg = () => stage.querySelector(":scope > img.bm-viewer__img");
  const zoomed = () => !!zoom?.osd && zoom.osd.viewport.getZoom() > zoom.osd.viewport.getHomeZoom() * 1.01;
  function topItem() {
    const w = zoom?.osd?.world;
    return w && w.getItemCount() ? w.getItemAt(w.getItemCount() - 1) : null;
  }
  function zoomPoint(at) {
    if (!at || !zoom?.box) return undefined;
    const r = zoom.box.getBoundingClientRect();
    return zoom.osd.viewport.pointFromPixel(new window.OpenSeadragon.Point(at.x - r.left, at.y - r.top));
  }
  function zoomLevel() {
    if (!zoom?.osd || !zoom.box) return;
    const badge = $(".bm-zoom__level", zoom.box);
    if (!badge) return;
    const it = topItem();
    if (!it || !zoomed()) { badge.hidden = true; return; }
    const pct = Math.round(it.viewportToImageZoom(zoom.osd.viewport.getZoom()) * dpr() * 100);
    badge.textContent = `${pct}%`;
    badge.hidden = false;
  }
  function zoomApply(how) {
    if (!zoom) return;
    if (zoom.pending) { zoom.pending.push(how); return; }
    const vp = zoom.osd.viewport;
    const at = zoomPoint(how.at);
    if (how.home) vp.goHome();
    else if (how.full) {
      const it = topItem();
      if (it) vp.zoomTo(it.imageToViewportZoom(1 / dpr()), at);
    } else vp.zoomBy(how.by, at);
    vp.applyConstraints();
  }
  function zoomPan(key) {
    if (!zoom?.osd) return;
    const vp = zoom.osd.viewport;
    const step = 0.25 / vp.getZoom();
    const dx = key === "ArrowLeft" ? -step : key === "ArrowRight" ? step : 0;
    const dy = key === "ArrowUp" ? -step : key === "ArrowDown" ? step : 0;
    vp.panBy(new window.OpenSeadragon.Point(dx, dy));
    vp.applyConstraints();
  }
  function endZoom() {
    if (!zoom) return;
    const z = zoom;
    zoom = null;
    z.osd?.destroy();
    z.box?.remove();
    const img = zoomImg();
    if (img) img.style.visibility = "";
  }
  async function startZoom(how) {
    if (zoom) return zoomApply(how);
    const f = files[i];
    const img = zoomImg();
    if (!img?.naturalWidth || kind(f) !== "image") return;
    const my = shown;
    const z = zoom = { f, osd: null, box: null, pending: [how] };
    if (!window.OpenSeadragon) {
      try {
        await new Promise((ok, fail) => {
          const s = document.createElement("script");
          s.src = "/s/_assets/vendor/openseadragon/openseadragon.min.js";
          s.onload = ok;
          s.onerror = fail;
          document.head.append(s);
        });
      } catch { if (zoom === z) zoom = null; return; }
    }
    if (zoom !== z || my !== shown) return;
    const box = document.createElement("div");
    box.className = "bm-zoom";
    box.innerHTML = `<span class="bm-zoom__level tm-num" hidden></span>`;
    stage.append(box);
    const osd = window.OpenSeadragon({
      element: box,
      tileSources: { type: "image", url: img.currentSrc || img.src },
      showNavigationControl: false,
      animationTime: 0.3,
      visibilityRatio: 1,
      constrainDuringPan: true,
      minZoomImageRatio: 1,
      maxZoomPixelRatio: 2,
      minPixelRatio: 0.9,
      zoomPerScroll: 1.25,
      gestureSettingsMouse: { clickToZoom: false, dblClickToZoom: false },
      gestureSettingsTouch: { clickToZoom: false, dblClickToZoom: false, pinchToZoom: true, flickEnabled: true },
    });
    z.osd = osd;
    z.box = box;
    osd.addHandler("canvas-key", (e) => { e.preventDefaultAction = true; });
    osd.addHandler("canvas-double-click", (e) => {
      e.preventDefaultAction = true;
      if (zoomed()) osd.viewport.goHome();
      else {
        const it = topItem();
        if (it) osd.viewport.zoomTo(it.imageToViewportZoom(1 / dpr()), osd.viewport.pointFromPixel(e.position));
      }
    });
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
      if (it.getFullyLoaded()) ready();
      else it.addOnceHandler("fully-loaded-change", ready);
      // Upgrade from preview to full-resolution original when browser-showable.
      if (SHOWABLE.test(f.mime || "") && previewUrl(f)) {
        const orig = viewUrl(f);
        osd.addSimpleImage({
          url: orig,
          x: 0,
          y: 0,
          width: 1,
          success: (ev) => {
            if (zoom !== z) return;
            osd.viewport.maxZoomLevel = ev.item.imageToViewportZoom(2 / dpr());
            osd.viewport.applyConstraints();
            zoomLevel();
          },
        });
      }
    });
  }

  function renderDetails(f, meta = null) {
    const rows = [
      ["Name", f.name],
      ...(f.rel_dir ? [["Folder", f.rel_dir]] : []),
      ["Size", bytes(f.size)],
      ...(f.mtime ? [["Modified", fmtDate(f.mtime, true)]] : []),
      ...(f.mime ? [["Type", f.mime]] : []),
    ];
    for (const n of meta?.notes || []) {
      if (n.value) rows.push([META_LABEL[n.name] || n.name, n.value]);
    }
    const indexed = [...(meta?.indexed?.values || []), ...(meta?.indexed?.extras || [])];
    for (const item of indexed) {
      if (item.value != null && item.value !== "") {
        rows.push([META_LABEL[item.name] || item.name, fmtMetaVal(item.name, item.value)]);
      }
    }
    const adv = pref("bm-share-adv", "0") === "1";
    const allFields = meta?.all || [];
    const xmpFields = meta?.xmp || [];
    const dl = (list) => `<dl class="bm-kv">${list.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${esc(v)}</dd>`).join("")}</dl>`;
    const advParts = [
      dl([["Bytes", `${num(f.size)} B`]]),
      ...(allFields.length ? [`<h3 class="tm-label bm-adv-head">EXIF</h3>${dl(allFields.map((x) => [x.name, x.value]))}`] : []),
      ...(xmpFields.length ? [`<h3 class="tm-label bm-adv-head">XMP</h3>${dl(xmpFields.map((x) => [x.name, x.value]))}`] : []),
    ];
    info.innerHTML = `
      <h2 class="tm-label">Details</h2>
      ${dl(rows)}
      <label class="bm-switchrow"><input type="checkbox" id="vw-adv" ${adv ? "checked" : ""}><span>Advanced</span></label>
      <div id="vw-advanced" ${adv ? "" : "hidden"}>${advParts.join("")}</div>
      <button class="tm-btn tm-btn--outline tm-btn--sm" type="button" id="vw-copy-details">${icon("copy", "tm-icon--sm")}Copy details</button>`;
    $("#vw-adv", info).onchange = (e) => {
      setPref("bm-share-adv", e.target.checked ? "1" : "0");
      $("#vw-advanced", info).hidden = !e.target.checked;
    };
    $("#vw-copy-details", info).onclick = async () => {
      const copyRows = [...rows];
      if (pref("bm-share-adv", "0") === "1") {
        for (const x of allFields) copyRows.push([x.name, x.value]);
        for (const x of xmpFields) copyRows.push([x.name, x.value]);
      }
      const text = copyRows.map(([k, v]) => `${k}: ${v}`).join("\n");
      try {
        await navigator.clipboard.writeText(text);
        toast({ tone: "success", title: "Details copied" });
      } catch { /* ignore */ }
    };
  }

  async function loadMeta(f) {
    const seq = ++metaSeq;
    renderDetails(f);
    try {
      const m = await apiJson(`files/${f.id}/meta`);
      if (seq !== metaSeq || !d.open) return;
      renderDetails(f, m);
    } catch { /* metadata optional */ }
  }

  function show() {
    stopMedia();
    endZoom();
    shown++;
    const f = files[i];
    if (!f) return;
    $("#vw-name", d).textContent = f.name;
    $("#vw-pos", d).textContent = files.length > 1 ? `${num(i + 1)} / ${num(files.length)}` : "";
    dl.href = downloadUrl(f);
    dl.download = f.name;
    prevBtn.hidden = i <= 0;
    nextBtn.hidden = i >= files.length - 1 && !more?.hasMore?.();

    const k = kind(f);
    const vUrl = viewUrl(f);
    if (k === "image") {
      const img = document.createElement("img");
      img.className = "bm-viewer__img";
      img.alt = f.name;
      const pUrl = previewUrl(f);
      img.src = pUrl || vUrl;
      if (pUrl) {
        img.addEventListener("error", () => {
          if (SHOWABLE.test(f.mime || "") && img.src !== new URL(vUrl, location.href).href) {
            img.src = vUrl;
          } else if (thumbUrl(f) && img.src !== new URL(thumbUrl(f), location.href).href) {
            img.src = thumbUrl(f);
          }
        }, { once: true });
      }
      stage.replaceChildren(img);
    } else if (k === "video") {
      stage.innerHTML = `<video class="bm-viewer__video" controls autoplay playsinline preload="metadata" src="${esc(vUrl)}"></video>`;
    } else if (k === "audio") {
      stage.innerHTML = `<div class="bm-viewer__card"><div class="bm-viewer__cardicon">${filePlaceholder(f, "tm-icon--lg")}</div>
        <strong>${esc(f.name)}</strong><audio controls autoplay preload="metadata" src="${esc(vUrl)}"></audio>
        <a class="tm-btn tm-btn--outline" href="${esc(downloadUrl(f))}" download="${esc(f.name)}">${icon("download", "tm-icon--sm")}Download</a></div>`;
    } else if (k === "pdf") {
      stage.innerHTML = `<iframe class="bm-viewer__pdf" title="${esc(f.name)}" src="${esc(vUrl)}"></iframe>`;
    } else {
      stage.innerHTML = `<div class="bm-viewer__card"><div class="bm-viewer__cardicon">${filePlaceholder(f, "tm-icon--lg")}</div>
        <strong>${esc(f.name)}</strong><p class="tm-meta">${bytes(f.size)}</p>
        <a class="tm-btn tm-btn--primary" href="${esc(downloadUrl(f))}" download="${esc(f.name)}">${icon("download", "tm-icon--sm")}Download</a></div>`;
    }
    if (infoOpen) loadMeta(f);
  }

  function toggleInfo() {
    infoOpen = !infoOpen;
    setPref("bm-share-info", infoOpen ? "1" : "0");
    info.hidden = !infoOpen;
    infoBtn.setAttribute("aria-pressed", String(infoOpen));
    if (infoOpen && files[i]) loadMeta(files[i]);
  }

  async function go(delta) {
    const next = i + delta;
    if (next < 0) return;
    if (next >= files.length) {
      if (more?.loadMore) {
        const added = await more.loadMore();
        if (added > 0 && next < files.length) { i = next; show(); }
      }
      return;
    }
    i = next;
    show();
  }

  prevBtn.onclick = () => go(-1);
  nextBtn.onclick = () => go(1);
  infoBtn.onclick = toggleInfo;
  $("#vw-close", d).onclick = () => d.close();

  const onKey = (e) => {
    if (!d.open || e.altKey || e.ctrlKey || e.metaKey) return;
    if (zoom || zoomImg()) {
      const k = e.key;
      if (zoomed() && ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(k)) {
        e.preventDefault(); e.stopPropagation(); return zoomPan(k);
      }
      if (zoomed() && k === "Escape") { e.preventDefault(); e.stopPropagation(); return zoomApply({ home: true }); }
      if (k === "+" || k === "=") { e.preventDefault(); e.stopPropagation(); return startZoom({ by: 1.5 }); }
      if (k === "1") { e.preventDefault(); e.stopPropagation(); return startZoom({ full: true }); }
      if (zoom && (k === "-" || k === "_")) { e.preventDefault(); e.stopPropagation(); return zoomApply({ by: 1 / 1.5 }); }
      if (zoom && k === "0") { e.preventDefault(); e.stopPropagation(); return zoomApply({ home: true }); }
    }
    if (e.key === "ArrowLeft") { e.preventDefault(); go(-1); }
    else if (e.key === "ArrowRight") { e.preventDefault(); go(1); }
    else if (e.key === "Home") { e.preventDefault(); i = 0; show(); }
    else if (e.key === "End") { e.preventDefault(); i = files.length - 1; show(); }
    else if (e.key === "i" && !e.shiftKey) { e.preventDefault(); toggleInfo(); }
  };
  document.addEventListener("keydown", onKey, true);

  stage.addEventListener("wheel", (e) => {
    if (zoom || !zoomImg() || e.deltaY >= 0) return;
    e.preventDefault();
    startZoom({ by: 1.25, at: { x: e.clientX, y: e.clientY } });
  }, { passive: false });

  stage.addEventListener("dblclick", (e) => {
    if (zoom || !zoomImg()) return;
    e.preventDefault();
    startZoom({ full: true, at: { x: e.clientX, y: e.clientY } });
  });

  let touchX = null;
  stage.addEventListener("touchstart", (e) => {
    touchX = e.touches.length === 1 && !zoomed() && !e.target.closest("video, audio") ? e.touches[0].clientX : null;
    if (e.touches.length === 2 && !zoom && zoomImg()) startZoom({ by: 1 });
  }, { passive: true });
  stage.addEventListener("touchend", (e) => {
    if (touchX === null) return;
    const dx = e.changedTouches[0].clientX - touchX;
    if (Math.abs(dx) > 50) go(dx < 0 ? 1 : -1);
    touchX = null;
  });

  d.addEventListener("cancel", (e) => {
    if (zoomed()) { e.preventDefault(); zoomApply({ home: true }); }
  });

  d.addEventListener("close", () => {
    endZoom();
    document.removeEventListener("keydown", onKey, true);
    stopMedia();
    d.remove();
    if (trigger?.isConnected) trigger.focus();
  });

  if (infoOpen) {
    info.hidden = false;
    infoBtn.setAttribute("aria-pressed", "true");
  }
  init(d);
  show();
  d.showModal();
  stage.focus({ preventScroll: true });
}

/* ---------- Browse View ----------------------------------------------- */

const KINDS = [["image", "Photos"], ["video", "Videos"], ["audio", "Audio"], ["document", "Docs"], ["archive", "Archives"], ["other", "Other"]];
const SORTS = [["date", "Date", true], ["name", "Name", false], ["size", "Size", true]];

function browseView(dir, initialView = null) {
  let root;
  let data = null;
  let files = [];
  let page = 0;
  let loading = false;
  let seq = 0;
  let observer = null;
  let layout = pref("bm-share-layout", "grid");
  let sort = pref("bm-share-sort", "date");
  let sortDesc = pref("bm-share-desc", "1") === "1";
  let kindSel = "";
  let words = "";
  let typing = 0;

  function renderHeader() {
    const parts = dir ? dir.split("/").filter(Boolean) : [];
    const crumbs = [`<li><a href="${dirHref()}">${icon("home", "tm-icon--sm")}${esc(boot.name)}</a></li>`]
      .concat(parts.map((p, idx) => idx === parts.length - 1
        ? `<li><span aria-current="page">${esc(p)}</span></li>`
        : `<li><a href="${dirHref(parts.slice(0, idx + 1).join("/"))}">${esc(p)}</a></li>`));

    return `<header class="tm-page-head">
      <div class="tm-page-head__text">
        <div class="tm-eyebrow">${boot.folder ? "Shared folder" : "Shared file"}</div>
        <h1 class="tm-page-title tm-truncate">${esc(parts.at(-1) || boot.name)}</h1>
        ${boot.folder && parts.length ? `<nav aria-label="Folder path"><ol class="tm-breadcrumbs bm-crumbs">${crumbs.join("")}</ol></nav>` : ""}
      </div>
      <div class="bm-actions">
        ${boot.folder ? `<a class="tm-btn tm-btn--outline tm-btn--icon" href="#/calendar" aria-label="Calendar" data-tm-tip="Calendar">${icon("calendar")}</a>
        <a class="tm-btn tm-btn--outline tm-btn--icon" href="#/map" aria-label="Map" data-tm-tip="Map">${icon("pin")}</a>` : ""}
        ${themeButton()}
      </div>
    </header>`;
  }

  function tile(f, idx) {
    const img = thumbUrl(f);
    const k = kind(f);
    return `<li><button type="button" class="bm-tile" data-i="${idx}" aria-label="${esc(f.name)}, ${bytes(f.size)}">
      <span class="tm-media tm-media--square bm-tile__media">${img ? `<img src="${esc(img)}" alt="" loading="lazy" decoding="async">` : `<span class="bm-tile__icon">${filePlaceholder(f, "tm-icon--lg")}<span class="bm-tile__iconname">${esc(f.name)}</span></span>`}
        ${k === "video" ? `<span class="bm-tile__play">${icon("video", "tm-icon--sm")}</span>` : ""}</span>
      <span class="bm-tile__name">${fileName(f.name)}</span>${(words || kindSel) && f.rel_dir ? `<span class="bm-tile__dir tm-meta tm-truncate">${esc(f.rel_dir)}/</span>` : ""}</button></li>`;
  }

  function fileRow(f, idx) {
    const img = thumbUrl(f);
    return `<li><button type="button" class="tm-row tm-row--interactive bm-filerow" data-i="${idx}">
      <span class="bm-filerow__thumb">${img ? `<img src="${esc(img)}" alt="" loading="lazy" decoding="async">` : fileGlyph(f)}</span>
      <span class="bm-filerow__name">${fileName(f.name)}${(words || kindSel) && f.rel_dir ? `<span class="tm-meta tm-truncate">${esc(f.rel_dir)}/</span>` : ""}</span>
      <span class="tm-meta tm-num bm-filerow__size">${bytes(f.size)}</span>
      <span class="tm-meta tm-num bm-filerow__date">${esc(fmtDate(f.mtime))}</span>
    </button></li>`;
  }

  function renderSingle(f) {
    const k = kind(f);
    const vUrl = viewUrl(f);
    let media;
    if (k === "image") {
      media = `<img src="${esc(previewUrl(f) || vUrl)}" alt="${esc(f.name)}" data-open-single>`;
    } else if (k === "video") {
      media = `<video controls playsinline preload="metadata" src="${esc(vUrl)}"></video>`;
    } else if (k === "audio") {
      media = `<audio controls preload="metadata" src="${esc(vUrl)}"></audio>`;
    } else if (k === "pdf") {
      media = `<iframe title="${esc(f.name)}" src="${esc(vUrl)}"></iframe>`;
    } else {
      media = `<div class="bm-viewer__cardicon">${filePlaceholder(f, "tm-icon--lg")}</div>`;
    }
    $("#bs-body", root).innerHTML = `<section class="tm-panel">
      <div class="bs-single">${media}</div>
      <div class="bs-single__meta">
        <span class="tm-meta tm-num">${bytes(f.size)}${f.mtime ? ` · ${esc(fmtDate(f.mtime))}` : ""}${f.mime ? ` · ${esc(f.mime)}` : ""}</span>
        <div class="bm-actions">
          <button type="button" class="tm-btn tm-btn--outline tm-btn--sm" data-open-single>${icon("info", "tm-icon--sm")}Viewer &amp; Details</button>
          <a class="tm-btn tm-btn--primary tm-btn--sm" href="${esc(downloadUrl(f))}" download="${esc(f.name)}">${icon("download", "tm-icon--sm")}Download</a>
        </div>
      </div>
    </section>`;
  }

  function renderKinds() {
    const box = $("#bs-kinds", root);
    if (!box) return;
    const counts = new Map(data.kinds || []);
    const present = KINDS.filter(([id]) => (counts.get(id) || 0) > 0);
    if (!present.length && !kindSel) {
      box.innerHTML = "";
      return;
    }
    box.innerHTML = `<button type="button" class="tm-chip tm-chip--toggle" data-kind="" aria-pressed="${!kindSel}">All types</button>`
      + present.map(([id, label]) =>
        `<button type="button" class="tm-chip tm-chip--toggle" data-kind="${id}" aria-pressed="${kindSel === id}">${label} <span class="tm-num tm-meta">${num(counts.get(id))}</span></button>`
      ).join("");
  }

  function render() {
    if (!data) return;
    if (!data.folder && files[0]) {
      renderSingle(files[0]);
      return;
    }
    renderKinds();
    const stats = data.folder_stats?.length
      ? data.folder_stats
      : (data.folders || []).map((name) => ({ name, files: null, bytes: null }));
    const folders = stats.length
      ? `<section class="tm-panel" aria-label="Folders"><div class="tm-panel__body tm-panel__body--flush"><ul class="tm-list bm-tree">${stats.map((f) => {
          const nextDir = dir ? `${dir}/${f.name}` : f.name;
          const meta = f.files != null ? `<span class="tm-meta tm-num">${plural(f.files, "file", "files")} · ${bytes(f.bytes)}</span>` : "";
          return `<li><a class="tm-row tm-row--interactive bm-tree__row" href="${dirHref(nextDir)}">${icon("folder")}<span class="tm-truncate bm-tree__name">${esc(f.name)}</span>${meta}${icon("chevronRight", "tm-icon--sm bm-dir__go")}</a></li>`;
        }).join("")}</ul></div></section>`
      : "";
    const total = data.total_files || files.length;
    const headLine = files.length
      ? `<div class="bm-section-meta tm-meta">${plural(total, "file", "files")}${stats.length ? ` · ${plural(stats.length, "folder", "folders")}` : ""}</div>`
      : "";
    const list = files.length
      ? (layout === "grid"
        ? `<ul class="bm-tiles">${files.map(tile).join("")}</ul>`
        : `<ul class="tm-list bm-filelist">${files.map(fileRow).join("")}</ul>`)
      : "";
    const more = data.has_more
      ? `<div class="bm-more" id="bs-more"><button class="tm-btn tm-btn--outline" type="button" data-act="more">Show more</button></div>`
      : "";
    const empty = !stats.length && !files.length
      ? `<div class="tm-state"><div class="tm-state__icon">${icon(words || kindSel ? "search" : "folder")}</div>
          <h2 class="tm-state__title">${words || kindSel ? "No matching files" : "Nothing here"}</h2>
          ${words || kindSel ? '<button class="tm-btn tm-btn--outline" type="button" data-act="clear">Clear filters</button>' : ""}</div>`
      : "";
    $("#bs-body", root).innerHTML = `${folders}${headLine}${list}${more}${empty}`;
    watchMore();
  }

  function watchMore() {
    observer?.disconnect();
    const m = $("#bs-more", root);
    if (!m || !("IntersectionObserver" in window)) return;
    observer = new IntersectionObserver((es) => { if (es.some((e) => e.isIntersecting)) load(true); }, { rootMargin: "600px" });
    observer.observe(m);
  }

  async function load(append = false) {
    if (loading && append) return 0;
    const my = ++seq;
    loading = true;
    const nextPage = append ? page + 1 : 0;
    const qs = new URLSearchParams();
    if (dir) qs.set("dir", dir);
    if (nextPage > 0) qs.set("page", String(nextPage));
    qs.set("sort", sort);
    qs.set("desc", sortDesc ? "true" : "false");
    if (words) qs.set("q", words);
    if (kindSel) qs.set("kind", kindSel);
    try {
      const res = await apiJson(`view?${qs}`);
      if (my !== seq || !root?.isConnected) return 0;
      const before = files.length;
      if (append) {
        files = files.concat(res.files || []);
        data.has_more = res.has_more;
        data.total_files = res.total_files;
      } else {
        data = res;
        files = res.files || [];
      }
      page = nextPage;
      render();
      return files.length - before;
    } catch (e) {
      if (my === seq && root?.isConnected) {
        $("#bs-body", root).innerHTML = `<div class="tm-state tm-state--error" role="alert"><h2 class="tm-state__title">Unavailable</h2><p class="tm-state__body">${esc(e.message)}</p></div>`;
      }
      return 0;
    } finally {
      if (my === seq) loading = false;
    }
  }

  function updateSortDirBtn() {
    const btn = $("#bs-dir", root);
    if (!btn) return;
    btn.innerHTML = icon(sortDesc ? "down" : "up", "tm-icon--sm");
    const tip = sortDesc ? "Descending (click to reverse)" : "Ascending (click to reverse)";
    btn.dataset.tmTip = tip;
    btn.setAttribute("aria-label", tip);
  }

  return {
    mount(main) {
      root = document.createElement("div");
      root.className = "bm-page";
      root.innerHTML = `${renderHeader()}${boot.folder ? `
        <div class="tm-toolbar bm-filebar">
          <div class="tm-input-group bm-search"><span class="tm-affix">${icon("search", "tm-icon--sm")}</span>
            <input class="tm-input tm-input--sm" type="search" id="bs-q" placeholder="Search names here and below" aria-label="Search file names" autocomplete="off"></div>
          <span class="tm-toolbar__spacer"></span>
          <span class="bm-sortbox">
            <select class="tm-select tm-input--sm bm-sort" id="bs-sort" aria-label="Sort by">${SORTS.map(([id, label]) => `<option value="${id}" ${id === sort ? "selected" : ""}>${label}</option>`).join("")}</select>
            <button class="tm-btn tm-btn--outline tm-btn--icon tm-btn--sm" type="button" id="bs-dir" aria-label="Sort direction"></button>
          </span>
          <fieldset class="tm-segmented tm-segmented--sm" aria-label="Layout"><legend class="tm-sr-only">Layout</legend>
            <label class="tm-segmented__option" data-tm-tip="Thumbnails"><input type="radio" name="bs-layout" value="grid" ${layout === "grid" ? "checked" : ""}>${icon("grid", "tm-icon--sm")}<span class="tm-sr-only">Thumbnails</span></label>
            <label class="tm-segmented__option" data-tm-tip="List"><input type="radio" name="bs-layout" value="list" ${layout === "list" ? "checked" : ""}>${icon("list", "tm-icon--sm")}<span class="tm-sr-only">List</span></label>
          </fieldset>
        </div>
        <div id="bs-kinds" class="bm-kinds"></div>` : ""}
        <div id="bs-body" aria-live="polite"><div class="tm-skeleton bm-skel"></div></div>`;
      main.append(root);
      updateSortDirBtn();
      init(root);

      root.addEventListener("change", (e) => {
        if (e.target.name === "bs-layout") { layout = e.target.value; setPref("bm-share-layout", layout); render(); }
        if (e.target.id === "bs-sort") {
          sort = e.target.value;
          sortDesc = SORTS.find(([id]) => id === sort)?.[2] ?? true;
          setPref("bm-share-sort", sort);
          setPref("bm-share-desc", sortDesc ? "1" : "0");
          updateSortDirBtn();
          load();
        }
      });

      root.addEventListener("input", (e) => {
        if (e.target.id !== "bs-q") return;
        clearTimeout(typing);
        typing = setTimeout(() => {
          const w = e.target.value.trim();
          if (w !== words) { words = w; load(); }
        }, 250);
      });

      root.addEventListener("click", (e) => {
        const themeBtn = e.target.closest('[data-act="theme"]');
        if (themeBtn) return cycleTheme(themeBtn);
        if (e.target.closest("#bs-dir")) {
          sortDesc = !sortDesc;
          setPref("bm-share-desc", sortDesc ? "1" : "0");
          updateSortDirBtn();
          return load();
        }
        const kc = e.target.closest("[data-kind]");
        if (kc) { kindSel = kc.dataset.kind; return load(); }
        if (e.target.closest("[data-open-single]") && files[0]) return openViewer(files, 0);
        const act = e.target.closest("[data-act]");
        if (act?.dataset.act === "more") return load(true);
        if (act?.dataset.act === "clear") {
          words = ""; kindSel = "";
          const q = $("#bs-q", root); if (q) q.value = "";
          return load();
        }
        const item = e.target.closest("[data-i]");
        if (item) {
          openViewer(files, Number(item.dataset.i), {
            hasMore: () => !!data?.has_more,
            loadMore: () => load(true),
          });
        }
      });

      if (initialView && sort === "date" && sortDesc && !words && !kindSel) {
        data = initialView;
        files = initialView.files || [];
        render();
      } else {
        load();
      }
    },
    leave() { observer?.disconnect(); seq++; clearTimeout(typing); },
  };
}

/* ---------- Calendar View --------------------------------------------- */

const CAL_KINDS = [["all", "All", -1], ["image", "Photos", 0], ["video", "Videos", 1], ["audio", "Audio", 2]];
const calDate = (d, opt) => new Date(`${d}T00:00:00Z`).toLocaleDateString(undefined, { timeZone: "UTC", ...opt });
const calMonths = () => [...Array(12)].map((_, m) => new Date(Date.UTC(2000, m, 1)).toLocaleDateString(undefined, { timeZone: "UTC", month: "short" }));

function calendarView() {
  let root;
  let cal = null;
  let kindSel = "all";
  let openYear = null;
  let day = null;
  let seq = 0;

  const countFor = (row) => {
    const slot = CAL_KINDS.find(([id]) => id === kindSel)?.[2] ?? -1;
    return slot < 0 ? row[1] + row[2] + row[3] : row[slot + 1];
  };

  function level(n, max) {
    if (!n) return 0;
    if (max <= 4) return Math.min(4, n);
    return Math.min(4, Math.ceil((Math.log(n + 1) / Math.log(max + 1)) * 4));
  }

  function renderDay() {
    const box = $("#cal-day", root);
    if (!box) return;
    if (!day) { box.innerHTML = ""; return; }
    const title = calDate(day.date, { weekday: "long", day: "numeric", month: "long", year: "numeric" });
    const body = day.loading
      ? '<div class="tm-skeleton bm-skel"></div>'
      : day.error
      ? `<p class="tm-meta tm-text-danger bm-pad">${esc(day.error)}</p>`
      : `<ul class="bm-cal__files">${day.files.map((f, idx) => `<li><button type="button" class="bm-cal__file" data-cal-i="${idx}" aria-label="${esc(f.name)}">${
          thumbUrl(f) ? `<img src="${esc(thumbUrl(f))}" alt="" loading="lazy" decoding="async">` : `<span class="bm-cal__noimg">${fileGlyph(f)}</span>`
        }</button></li>`).join("")}</ul>`;
    box.innerHTML = `<div class="tm-panel bm-cal__day">
      <div class="bm-cal__dayhead"><strong>${esc(title)}</strong><span class="tm-meta tm-num">${plural(day.files?.length || 0, "file", "files")}</span><span class="tm-toolbar__spacer"></span>
      <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-cal-close aria-label="Close">${icon("x", "tm-icon--sm")}</button></div>${body}</div>`;
  }

  async function openDay(date) {
    const my = ++seq;
    day = { date, loading: true, files: [] };
    render();
    try {
      const qs = new URLSearchParams({ date, limit: "240" });
      if (kindSel !== "all") qs.set("kind", kindSel);
      const files = await apiJson(`day?${qs}`);
      if (my !== seq || !root?.isConnected) return;
      day = { date, loading: false, files };
      renderDay();
    } catch (e) {
      if (my !== seq || !root?.isConnected) return;
      day = { date, loading: false, files: [], error: e.message };
      renderDay();
    }
  }

  function renderYearGrid(year, byDate, maxDay, total) {
    const first = new Date(Date.UTC(year, 0, 1));
    const pad = (first.getUTCDay() + 6) % 7; // Monday first
    const cells = [];
    for (let p = 0; p < pad; p++) cells.push('<span class="bm-cal__pad"></span>');
    const months = [];
    const mNames = calMonths();
    for (let d = new Date(first); d.getUTCFullYear() === year; d.setUTCDate(d.getUTCDate() + 1)) {
      const iso = d.toISOString().slice(0, 10);
      if (d.getUTCDate() === 1) {
        const idx = pad + Math.floor((d - first) / 86400000);
        months.push(`<span class="bm-cal__month" style="grid-column:${Math.floor(idx / 7) + 2}">${esc(mNames[d.getUTCMonth()])}</span>`);
      }
      const n = byDate.get(iso) || 0;
      const lv = level(n, maxDay);
      const on = day?.date === iso ? " bm-cal__d--on" : "";
      if (n) cells.push(`<button type="button" class="bm-cal__d bm-cal__d--${lv}${on}" data-cal-date="${iso}" data-tm-tip="${esc(calDate(iso, { day: "numeric", month: "short", year: "numeric" }))} · ${plural(n, "file", "files")}" aria-label="${esc(iso)}: ${n}"></button>`);
      else cells.push(`<span class="bm-cal__d"></span>`);
    }
    return `<section class="bm-cal__year"><h2 class="bm-cal__title"><span class="tm-num">${year}</span><span class="tm-meta tm-num">${num(total)}</span></h2>
      <div class="bm-cal__scroll"><div class="bm-cal__grid">${months.join("")}
        <span class="bm-cal__wd" style="grid-row:2">Mon</span><span class="bm-cal__wd" style="grid-row:4">Wed</span><span class="bm-cal__wd" style="grid-row:6">Fri</span>
        <div class="bm-cal__days">${cells.join("")}</div></div></div></section>`;
  }

  function render() {
    const box = $("#cal-body", root);
    if (!cal) return;
    const slot = CAL_KINDS.find(([id]) => id === kindSel)?.[2] ?? -1;
    const byDate = new Map();
    const byYear = new Map();
    let maxDay = 0;
    let dated = 0;
    for (const row of cal.days || []) {
      const n = countFor(row);
      if (!n) continue;
      dated += n;
      byDate.set(row[0], n);
      if (n > maxDay) maxDay = n;
      const y = Number(row[0].slice(0, 4));
      const m = Number(row[0].slice(5, 7)) - 1;
      if (!byYear.has(y)) byYear.set(y, { total: 0, months: Array(12).fill(0) });
      const yr = byYear.get(y);
      yr.total += n;
      yr.months[m] += n;
    }
    const u = cal.undated || [0, 0, 0];
    const undated = slot < 0 ? u[0] + u[1] + u[2] : (u[slot] || 0);
    const metaEl = $("#cal-counts", root);
    if (metaEl) metaEl.textContent = `${num(dated)} dated${undated ? ` · ${num(undated)} without a date` : ""}`;
    const years = [...byYear.keys()].sort((a, b) => b - a);
    if (!years.length) {
      box.innerHTML = `<div class="tm-state"><div class="tm-state__icon">${icon("calendar")}</div><h2 class="tm-state__title">No dated files</h2><p class="tm-state__body">None of the shared files have capture dates indexed.</p></div>`;
      return;
    }
    if (!openYear || !byYear.has(openYear)) openYear = years[0];
    const maxMonth = Math.max(1, ...[...byYear.values()].flatMap((v) => v.months));
    const mNames = calMonths();
    const over = `<div class="bm-cal__over"><span></span><span></span>${mNames.map((m) => `<span class="bm-cal__month">${esc(m)}</span>`).join("")}
      ${years.map((y) => {
        const yr = byYear.get(y);
        return `<button type="button" class="bm-cal__oy tm-num${y === openYear ? " bm-cal__oy--on" : ""}" data-cal-year="${y}">${y}</button>
          <span class="tm-meta tm-num bm-cal__on">${num(yr.total)}</span>
          ${yr.months.map((n, m) => `<span class="bm-cal__d bm-cal__m${n ? ` bm-cal__d--${level(n, maxMonth)}` : ""}" data-tm-tip="${esc(mNames[m])} ${y} · ${plural(n, "file", "files")}"></span>`).join("")}`;
      }).join("")}</div>`;
    box.innerHTML = `${over}${renderYearGrid(openYear, byDate, maxDay, byYear.get(openYear).total)}<div id="cal-day"></div>`;
    renderDay();
  }

  return {
    mount(main) {
      root = document.createElement("div");
      root.className = "bm-page";
      root.innerHTML = `<header class="tm-page-head">
        <div class="tm-page-head__text">
          <div class="tm-eyebrow">Shared folder · ${esc(boot.name)}</div>
          <h1 class="tm-page-title">Calendar</h1>
        </div>
        <div class="bm-actions">
          <a class="tm-btn tm-btn--outline" href="${dirHref(lastDir)}">${icon("folder", "tm-icon--sm")}Files</a>
          <a class="tm-btn tm-btn--outline tm-btn--icon" href="#/map" aria-label="Map" data-tm-tip="Map">${icon("pin")}</a>
          ${themeButton()}
        </div>
      </header>
      <div class="tm-toolbar">
        <fieldset class="tm-segmented tm-segmented--sm" aria-label="Kind"><legend class="tm-sr-only">Kind</legend>
          ${CAL_KINDS.map(([id, label]) => `<label class="tm-segmented__option"><input type="radio" name="cal-kind" value="${id}" ${id === kindSel ? "checked" : ""}>${label}</label>`).join("")}
        </fieldset>
        <span class="tm-toolbar__spacer"></span>
        <span class="tm-meta tm-num" id="cal-counts"></span>
        <span class="bm-cal__legend tm-meta" aria-hidden="true">Less ${[0, 1, 2, 3, 4].map((l) => `<i class="bm-cal__d bm-cal__d--${l}"></i>`).join("")} More</span>
      </div>
      <div id="cal-body"><div class="tm-skeleton bm-skel"></div></div>`;
      main.append(root);
      init(root);

      root.addEventListener("change", (e) => {
        if (e.target.name === "cal-kind") {
          kindSel = e.target.value;
          day = null;
          render();
        }
      });

      root.addEventListener("click", (e) => {
        const tb = e.target.closest('[data-act="theme"]');
        if (tb) return cycleTheme(tb);
        const y = e.target.closest("[data-cal-year]");
        if (y) { openYear = Number(y.dataset.calYear); return render(); }
        const dt = e.target.closest("[data-cal-date]");
        if (dt) return openDay(dt.dataset.calDate);
        if (e.target.closest("[data-cal-close]")) { day = null; return render(); }
        const fi = e.target.closest("[data-cal-i]");
        if (fi && day?.files) openViewer(day.files, Number(fi.dataset.calI));
      });

      apiJson("calendar").then((res) => {
        if (!root?.isConnected) return;
        cal = res;
        render();
      }).catch((e) => {
        if (root?.isConnected) $("#cal-body", root).innerHTML = `<div class="tm-state tm-state--error"><h2 class="tm-state__title">Unavailable</h2><p class="tm-state__body">${esc(e.message)}</p></div>`;
      });
    },
    leave() { seq++; },
  };
}

/* ---------- Map View -------------------------------------------------- */

let mapLibs = null;
function loadMapLibs() {
  if (mapLibs) return mapLibs;
  const css = document.createElement("link");
  css.rel = "stylesheet";
  css.href = "/s/_assets/vendor/leaflet/leaflet.css";
  document.head.append(css);
  const script = (src) => new Promise((ok, fail) => {
    const s = document.createElement("script");
    s.src = src;
    s.onload = ok;
    s.onerror = () => fail(new Error(`Could not load ${src}`));
    document.head.append(s);
  });
  mapLibs = Promise.all([
    script("/s/_assets/vendor/leaflet/leaflet.js"),
    script("/s/_assets/vendor/supercluster/supercluster.min.js"),
  ]).catch((e) => { mapLibs = null; throw e; });
  return mapLibs;
}

const MAP_LAYERS = {
  map: ["https://tile.openstreetmap.org/{z}/{x}/{y}.png", '&copy; <a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noopener">OpenStreetMap</a>', 19],
  sat: ["https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}", "Imagery &copy; Esri", 19],
};

function mapView() {
  let root;
  let map = null;
  let layer = pref("bm-share-map-layer", "map") === "sat" ? "sat" : "map";
  let tileLayer = null;
  let markers = null;
  let cluster = null;
  let spotFiles = [];
  let seq = 0;

  async function openSpot(ids) {
    const my = ++seq;
    const box = $("#map-spot", root);
    box.innerHTML = '<div class="tm-skeleton bm-skel"></div>';
    try {
      const files = await apiJson(`files/by-id?ids=${ids.slice(0, 200).join(",")}`);
      if (my !== seq || !root?.isConnected) return;
      spotFiles = files;
      box.innerHTML = `<div class="tm-panel bm-cal__day">
        <div class="bm-cal__dayhead"><strong>${plural(files.length, "file", "files")} at this location</strong><span class="tm-toolbar__spacer"></span>
        <button class="tm-btn tm-btn--ghost tm-btn--icon tm-btn--sm" type="button" data-spot-close aria-label="Close">${icon("x", "tm-icon--sm")}</button></div>
        <ul class="bm-cal__files">${files.map((f, idx) => `<li><button type="button" class="bm-cal__file" data-spot-i="${idx}" aria-label="${esc(f.name)}">${
          thumbUrl(f) ? `<img src="${esc(thumbUrl(f))}" alt="" loading="lazy" decoding="async">` : `<span class="bm-cal__noimg">${fileGlyph(f)}</span>`
        }</button></li>`).join("")}</ul></div>`;
    } catch (e) {
      if (my === seq && root?.isConnected) box.innerHTML = `<p class="tm-meta tm-text-danger">${esc(e.message)}</p>`;
    }
  }

  function drawClusters() {
    if (!map || !cluster) return;
    markers.clearLayers();
    const b = map.getBounds();
    const z = Math.round(map.getZoom());
    const feats = cluster.getClusters([b.getWest(), b.getSouth(), b.getEast(), b.getNorth()], z);
    for (const f of feats) {
      const [lon, lat] = f.geometry.coordinates;
      const isCluster = !!f.properties.cluster;
      const count = isCluster ? f.properties.point_count : 1;
      const size = count >= 100 ? 40 : count >= 10 ? 34 : 28;
      const mk = window.L.marker([lat, lon], {
        icon: window.L.divIcon({
          className: "bm-map__pt",
          html: count > 999 ? `${Math.round(count / 1000)}k` : String(count),
          iconSize: [size, size],
        }),
      });
      mk.on("click", () => {
        if (isCluster) {
          const exp = cluster.getClusterExpansionZoom(f.properties.cluster_id);
          if (exp <= 18 && map.getZoom() < exp) {
            map.setView([lat, lon], Math.min(exp, 18));
          } else {
            const leaves = cluster.getLeaves(f.properties.cluster_id, 200);
            openSpot(leaves.map((l) => l.properties.id));
          }
        } else {
          openSpot([f.properties.id]);
        }
      });
      markers.addLayer(mk);
    }
  }

  function setLayer(next) {
    layer = next;
    setPref("bm-share-map-layer", layer);
    const el = $("#map-canvas", root);
    if (el) el.classList.toggle("bm-map--street", layer === "map");
    if (!map) return;
    if (tileLayer) map.removeLayer(tileLayer);
    const [url, attribution, maxZoom] = MAP_LAYERS[layer];
    tileLayer = window.L.tileLayer(url, { attribution, maxZoom }).addTo(map);
  }

  return {
    mount(main) {
      root = document.createElement("div");
      root.className = "bm-page";
      root.innerHTML = `<header class="tm-page-head">
        <div class="tm-page-head__text">
          <div class="tm-eyebrow">Shared folder · ${esc(boot.name)}</div>
          <h1 class="tm-page-title">Map</h1>
        </div>
        <div class="bm-actions">
          <fieldset class="tm-segmented" aria-label="Map layer"><legend class="tm-sr-only">Map layer</legend>
            <label class="tm-segmented__option"><input type="radio" name="map-layer" value="map" ${layer === "map" ? "checked" : ""}>Map</label>
            <label class="tm-segmented__option"><input type="radio" name="map-layer" value="sat" ${layer === "sat" ? "checked" : ""}>Satellite</label>
          </fieldset>
          <a class="tm-btn tm-btn--outline" href="${dirHref(lastDir)}">${icon("folder", "tm-icon--sm")}Files</a>
          <a class="tm-btn tm-btn--outline tm-btn--icon" href="#/calendar" aria-label="Calendar" data-tm-tip="Calendar">${icon("calendar")}</a>
          ${themeButton()}
        </div>
      </header>
      <div id="map-wrap"><div class="tm-skeleton bm-skel"></div></div>
      <div id="map-spot"></div>`;
      main.append(root);
      init(root);

      root.addEventListener("change", (e) => {
        if (e.target.name === "map-layer") setLayer(e.target.value);
      });
      root.addEventListener("click", (e) => {
        const tb = e.target.closest('[data-act="theme"]');
        if (tb) return cycleTheme(tb);
        if (e.target.closest("[data-spot-close]")) { $("#map-spot", root).innerHTML = ""; return; }
        const fi = e.target.closest("[data-spot-i]");
        if (fi && spotFiles.length) openViewer(spotFiles, Number(fi.dataset.spotI));
      });

      Promise.all([apiJson("points"), loadMapLibs()]).then(([pts]) => {
        if (!root?.isConnected) return;
        const n = pts.ids?.length || 0;
        if (!n) {
          $("#map-wrap", root).innerHTML = `<div class="tm-state"><div class="tm-state__icon">${icon("pin")}</div><h2 class="tm-state__title">No locations</h2><p class="tm-state__body">None of the shared files have GPS coordinates.</p></div>`;
          return;
        }
        $("#map-wrap", root).innerHTML = `<div id="map-canvas" class="bm-map${layer === "map" ? " bm-map--street" : ""}"></div>`;
        map = window.L.map($("#map-canvas", root), { zoomControl: true, preferCanvas: true });
        setLayer(layer);
        markers = window.L.layerGroup().addTo(map);
        const features = [];
        const bounds = [];
        for (let i = 0; i < n; i++) {
          features.push({
            type: "Feature",
            geometry: { type: "Point", coordinates: [pts.lon[i], pts.lat[i]] },
            properties: { id: pts.ids[i], kind: pts.kind[i], t: pts.t[i] },
          });
          bounds.push([pts.lat[i], pts.lon[i]]);
        }
        cluster = new window.Supercluster({ radius: 48, maxZoom: 18 });
        cluster.load(features);
        map.fitBounds(bounds, { padding: [36, 36], maxZoom: 15 });
        map.on("moveend zoomend", drawClusters);
        drawClusters();
      }).catch((e) => {
        if (root?.isConnected) $("#map-wrap", root).innerHTML = `<div class="tm-state tm-state--error"><h2 class="tm-state__title">Map unavailable</h2><p class="tm-state__body">${esc(e.message)}</p></div>`;
      });
    },
    leave() {
      seq++;
      if (map) { map.remove(); map = null; }
    },
  };
}

/* ---------- Router ---------------------------------------------------- */

let currentView = null;
let firstBoot = true;
let lastDir = boot.initial_dir || "";

function route() {
  const h = location.hash || "#/";
  let next;
  let m;
  if (boot.folder && h === "#/calendar") {
    next = calendarView();
  } else if (boot.folder && h === "#/map") {
    next = mapView();
  } else if (boot.folder && (m = h.match(/^#\/dir\/(.*)$/))) {
    lastDir = decodeDir(m[1]);
    next = browseView(lastDir);
  } else {
    lastDir = firstBoot ? (boot.initial_dir || "") : "";
    const initial = firstBoot && !boot.initial_dir ? boot.initial : null;
    next = browseView(lastDir, initial);
  }
  firstBoot = false;
  currentView?.leave?.();
  currentView = next;
  const app = $("#app");
  app.innerHTML = "";
  currentView.mount(app);
  window.scrollTo(0, 0);
}

window.addEventListener("hashchange", route);
route();
