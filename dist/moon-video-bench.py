#!/usr/bin/env python3
"""Pages through the videos of one bring-moon folder in a headless browser
and measures how fast each one starts.

    uv run --with playwright python dist/moon-video-bench.py '<folder link>' ['<login link>']

<folder link> is the address of a folder from the bring-moon web UI, e.g.
http://127.0.0.1:7690/#/ring/<id>/files/s23u/DCIM/Camera . `bring-moon serve`
must be running; the session key is read from session.key (or web.json). The first run
downloads the browser (~90 MB, once).

For each click interval (default 500, 300, 200, 150 ms) it presses → that
many times, then watches a few videos for 3 s each. Per video it records
the time from the click to the first frame of metadata and to playback,
whether it started before the next click, and stalls. A summary is printed
and every row is written to a CSV next to the current directory.
"""

import argparse
import csv
import json
import os
import pathlib
import statistics
import subprocess
import sys
import time

# Hooks every <video> the viewer creates and keeps its timings in
# window.__bench (by creation order).
HOOK = """
(() => {
  window.__bench = [];
  if (window.__benchObs) return;
  window.__benchObs = true;
  const track = (v) => {
    if (v.__b) return;
    const name = document.querySelector('#vw-name')?.textContent || '';
    const r = { name, t0: performance.now(), meta: null, play: null, stalls: 0, stalled: 0, since: null, gone: null, src: '' };
    const keep = () => { if (v.currentSrc) r.src = v.currentSrc; };
    v.addEventListener('loadstart', keep);
    v.__b = r; window.__bench.push(r);
    v.addEventListener('loadedmetadata', () => { if (r.meta === null) r.meta = performance.now() - r.t0; });
    v.addEventListener('error', () => { r.error = (v.error && v.error.message) || 'error'; });
    v.addEventListener('playing', () => {
      const now = performance.now();
      if (r.play === null) r.play = now - r.t0;
      if (r.since !== null) { r.stalled += now - r.since; r.since = null; }
    });
    v.addEventListener('waiting', () => { if (r.play !== null && r.since === null) { r.stalls++; r.since = performance.now(); } });
  };
  new MutationObserver(() => {
    const now = performance.now();
    for (const r of window.__bench) if (r.gone === null && !document.contains(r.el)) r.gone = now - r.t0;
    for (const v of document.querySelectorAll('.bm-viewer video')) { track(v); v.__b.el = v; }
  }).observe(document.body, { childList: true, subtree: true });
  for (const v of document.querySelectorAll('.bm-viewer video')) { track(v); v.__b.el = v; }
})()
"""
# Adds the daemon's view of each video's first request (same clock as the
# page): when it reached the daemon and when its first bytes went out.
COLLECT = r"""
(async () => {
  const out = [];
  for (const {el, ...r} of window.__bench) {
    r.to_daemon = null; r.daemon_sent = null;
    if (r.src) {
      try {
        const list = await (await fetch(r.src.split('?')[0].replace(/\/content$/, '/timing'), {credentials: 'same-origin'})).json();
        const click = performance.timeOrigin + r.t0;
        const hit = list.filter((x) => x.client === 'browser' && x.arrived >= click - 50 && (x.range || '').startsWith('bytes=0-'))[0];
        if (hit) { r.to_daemon = hit.arrived - click; r.daemon_sent = hit.arrived - click + (hit.first_byte ?? 0); }
      } catch (e) {}
    }
    out.push(r);
  }
  return out;
})()
"""
VIDEO_EXT = (".mp4", ".m4v", ".mov", ".mkv", ".webm", ".3gp", ".avi")


def session_token(home):
    """The web session key: session.key (kept across restarts), else the
    running daemon's web.json."""
    home = home or os.environ.get("BRING_MOON_HOME")
    if home:
        dirs = [pathlib.Path(home)]
    else:
        h = pathlib.Path.home()
        xdg = os.environ.get("XDG_CONFIG_HOME") or str(h / ".config")
        dirs = [pathlib.Path(xdg) / "bring-moon", h / "Library/Application Support/bring-moon"]
    for d in dirs:
        if (d / "session.key").exists():
            return (d / "session.key").read_text().strip()
        if (d / "web.json").exists():
            return json.loads((d / "web.json").read_text())["token"]
    # serve may run with --home somewhere: take the newest session.key
    # under the home directory.
    found = []
    for root, sub, fs in os.walk(pathlib.Path.home()):
        depth = len(pathlib.Path(root).relative_to(pathlib.Path.home()).parts)
        sub[:] = [s for s in sub if depth < 6 and s not in (".cache", "node_modules", ".git", ".cargo", ".rustup")]
        if "session.key" in fs and ((pathlib.Path(root) / "moon.db").exists() or "bring-moon" in root):
            found.append(pathlib.Path(root) / "session.key")
    if found:
        k = max(found, key=lambda f: f.stat().st_mtime)
        print(f"using {k}")
        return k.read_text().strip()
    sys.exit("no session key in " + ", ".join(str(d) for d in dirs)
             + "; paste the login link `serve` printed as the second argument")


def pct(xs, p):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(round(p / 100 * (len(xs) - 1))))] if xs else None


def fmt(x):
    return "-" if x is None else f"{x:.0f}"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("link", help="folder address from the web UI")
    ap.add_argument("login", nargs="?", help="the login link `serve` printed (…/login?t=…); else session.key is used")
    ap.add_argument("--intervals", default="500,300,200,150", help="click intervals in ms")
    ap.add_argument("--clicks", type=int, default=25, help="clicks per interval")
    ap.add_argument("--open-wait", type=int, default=20,
                    help="first open this many videos one by one, waiting up to 15 s for each to play (0 = skip)")
    ap.add_argument("--watch", type=int, default=5, help="videos watched for 3 s at the end")
    ap.add_argument("--browser", default="firefox", choices=["firefox", "chromium", "chrome"],
                    help="chrome = the installed Google Chrome")
    ap.add_argument("--browser-path", help="with --browser chrome: the browser executable")
    ap.add_argument("--home", help="bring-moon --home, if serve runs with one")
    ap.add_argument("--show", action="store_true", help="show the browser window")
    a = ap.parse_args()

    if "#/ring/" not in a.link:
        sys.exit("expected a folder link like http://127.0.0.1:7690/#/ring/<id>/files/<folder>")
    base = a.link[: a.link.index("#")].rstrip("/")
    hash_ = a.link[a.link.index("#"):].split("?")[0]
    if a.login:
        from urllib.parse import parse_qs, urlparse
        token = (parse_qs(urlparse(a.login).query).get("t") or [""])[0]
        if not token:
            sys.exit("the login link has no ?t=…")
    else:
        token = session_token(a.home)

    if a.browser != "chrome":
        subprocess.run([sys.executable, "-m", "playwright", "install", a.browser], check=True,
                       stdout=subprocess.DEVNULL)
    from playwright.sync_api import sync_playwright

    rows = []
    with sync_playwright() as p:
        if a.browser == "chrome":
            # The system's own Chrome/Chromium (with H.264), wherever it is.
            import shutil
            exe = a.browser_path or next((x for x in (
                "/opt/google/chrome/chrome", shutil.which("google-chrome-stable"), shutil.which("google-chrome"),
                shutil.which("chromium"), shutil.which("chromium-browser"), shutil.which("brave"),
                shutil.which("brave-browser"), shutil.which("vivaldi-stable")) if x and os.path.exists(x)), None)
            if not exe:
                sys.exit("no Chrome/Chromium found on PATH; pass --browser-path /path/to/chrome")
            print(f"browser: {exe}")
            b = p.chromium.launch(executable_path=exe, headless=not a.show)
        else:
            b = getattr(p, a.browser).launch(headless=not a.show)
        # A shown window uses its own size (a fixed viewport leaves grey bars).
        ctx = b.new_context(no_viewport=True, bypass_csp=True) if a.show else \
            b.new_context(viewport={"width": 1440, "height": 900}, bypass_csp=True)
        pg = ctx.new_page()
        try:
            pg.goto(f"{base}/login?t={token}")
        except Exception as e:
            if "CONNECTION_REFUSED" in str(e) or "NS_ERROR_CONNECTION_REFUSED" in str(e):
                sys.exit(f"nothing listens on {base}: start `bring-moon serve` first (in another terminal)")
            raise
        if "/login" in pg.url:
            sys.exit("the daemon refused the session key; was serve started with another --home?")
        # Debug mode makes the daemon time file requests (until it restarts
        # or debug is turned off in Settings); this browser profile is
        # throwaway, the setting does not reach yours.
        pg.evaluate("localStorage.setItem('bm-debug', '1')")
        pg.goto(base + "/" + hash_)
        pg.wait_for_selector(".bm-tile, .bm-filerow", timeout=30000)
        names = pg.eval_on_selector_all(".bm-tile, .bm-filerow", "els => els.map(e => e.title)")
        vids = [n for n in names if n.lower().endswith(VIDEO_EXT)]
        if not vids:
            sys.exit("no videos on the first page of this folder")
        print(f"{len(vids)} videos on the first page of {hash_}; browser {a.browser}")

        def run(label, interval, clicks, start_name, wait=False):
            pg.goto(base + "/" + hash_ + "?open=" + start_name)
            pg.wait_for_selector(".bm-viewer", timeout=30000)
            pg.evaluate(HOOK)
            pg.wait_for_timeout(interval)
            for k in range(clicks * 5 if wait else clicks):
                if pg.locator("[data-v=next]").is_disabled():
                    break
                # Waiting runs count videos; pictures in between are skipped.
                if wait and pg.evaluate("window.__bench.length - 1") >= clicks:
                    break
                pg.keyboard.press("ArrowRight")
                if wait:
                    # Like a person: wait until this video really plays.
                    try:
                        pg.wait_for_function(f"!document.querySelector('.bm-viewer video') || (window.__bench.length > 1 && window.__bench[window.__bench.length - 1].play !== null) || !!document.querySelector('.bm-viewer__card')", timeout=15000)
                    except Exception:
                        pass
                    pg.wait_for_timeout(interval)
                    print(f"    {pg.evaluate('window.__bench.length - 1')}/{clicks}", end="\r", flush=True)
                else:
                    pg.wait_for_timeout(interval)
            pg.wait_for_timeout(300)
            # The first video existed before the hook: its times would be short.
            data = pg.evaluate(COLLECT)[1:]
            pg.keyboard.press("Escape")
            for r in data:
                window = r["gone"] if r["gone"] is not None else None
                rows.append({
                    "run": label, "interval_ms": interval, "name": r["name"],
                    "meta_ms": r["meta"], "play_ms": r["play"],
                    "started_in_time": r["play"] is not None and (window is None or r["play"] <= window),
                    "on_screen_ms": window, "stalls": r["stalls"], "stalled_ms": round(r["stalled"]),
                    "to_daemon_ms": r.get("to_daemon"), "daemon_sent_ms": r.get("daemon_sent"),
                    "error": r.get("error") or "",
                })

        # Each interval starts at a different video so later runs are not
        # served from what earlier runs already read.
        if a.open_wait:
            print(f"  opening {a.open_wait} videos one by one, waiting for each to play …", flush=True)
            run("open+wait", 500, a.open_wait, vids[0], wait=True)
        step = max(1, len(vids) // (len(a.intervals.split(",")) + 1))
        for k, iv in enumerate(int(x) for x in a.intervals.split(",")):
            start = vids[min(k * step, len(vids) - 1)]
            print(f"  clicking every {iv} ms from {start} …", flush=True)
            run(f"click {iv} ms", iv, a.clicks, start)
        print(f"  watching {a.watch} videos for 3 s …", flush=True)
        run("watch 3 s", 3000, a.watch, vids[min(len(vids) - 1, len(vids) // 2)])
        b.close()

    out = pathlib.Path(f"moon-video-bench-{time.strftime('%Y%m%d-%H%M%S')}.csv")
    with out.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)

    print()
    print(f"{'run':<14}{'videos':>7}{'started':>9}{'to daemon p50/max':>19}{'meta p50':>10}{'play p50':>10}{'play p90':>10}{'play max':>10}{'stalls':>8}")
    for label in dict.fromkeys(r["run"] for r in rows):
        rs = [r for r in rows if r["run"] == label]
        plays = [r["play_ms"] for r in rs if r["play_ms"] is not None]
        metas = [r["meta_ms"] for r in rs if r["meta_ms"] is not None]
        started = sum(r["started_in_time"] for r in rs)
        tod = [r["to_daemon_ms"] for r in rs if r["to_daemon_ms"] is not None]
        tods = f"{fmt(pct(tod, 50))}/{fmt(max(tod) if tod else None)}"
        print(f"{label:<14}{len(rs):>7}{started:>5}/{len(rs):<3}{tods:>19}{fmt(pct(metas, 50)):>10}{fmt(pct(plays, 50)):>10}"
              f"{fmt(pct(plays, 90)):>10}{fmt(max(plays) if plays else None):>10}{sum(r['stalls'] for r in rs):>8}")
    errs = [r for r in rows if r["error"]]
    if errs:
        print(f"\n{len(errs)} videos the browser could not play: " + "; ".join(
            sorted({r["error"] for r in errs}))[:300])
        if a.browser == "chromium":
            print("(Playwright's Chromium has no H.264/AAC; use --browser chrome for the real Chrome)")
    slow = sorted((r for r in rows if r["play_ms"] is not None), key=lambda r: -r["play_ms"])[:5]
    if slow:
        print("\nslowest starts: " + ", ".join(
            f"{r['name'][:8]}… play {r['play_ms']:.0f} ms (reached daemon {fmt(r['to_daemon_ms'])}, daemon sent {fmt(r['daemon_sent_ms'])})"
            for r in slow))
    print(f"\nall rows: {out.resolve()}")
    print("(times in ms from the viewer showing the video; 'started' = playing before the next click;")
    print(" 'to daemon' = when the video's request reached bring-moon: high means the browser held it)")


if __name__ == "__main__":
    main()
