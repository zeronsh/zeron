#!/usr/bin/env python3
"""Lane 22 export services in a real headless engine (no window, no dialogs).

Runs only inside lane 01's isolated runner (design-lab/parity/isolate.py,
48698bc3c), never on its own:

    python3 design-lab/parity/isolate.py --profile <swarm>/profiles/22-NAME --ro <engine dir> -- \
        /usr/bin/python3 -I -B <this file> --profile <swarm>/profiles/22-NAME --data <profile>/DATA \
        [--engine .../zeron-engine] [--expect-hash H] [--out DIR inside the profile]

Before it writes anything, and again before each engine start, it calls
isolation_checks.require(profile) for the exact profile the runner claimed.
The verifier must be this checkout's own design-lab/parity/isolation_checks.py,
and neither it nor the profile may be or sit under a symlink. If any of that
fails, it stops with nothing written and no engine started. There is no direct
launch and no fallback. HOME, PATH, XDG_* and the agent CLI stubs are the
runner's.

Nothing is approved here. `--data` is the engine data folder in the profile
where Design Lab was installed and allowed beforehand, in the launcher's
window. The harness only reads the plugin's status (ListPlugins). If the plugin
is missing, not "on", has an unknown status, differs from `--expect-hash`, or
changed across the restart, it stops before any service call. An engine whose
start fails or times out is stopped and waited for before the error goes up.

It imports a synthetic two-page document and drives lane 22's services as the
window does: the frame list, SVG, the headless PDF (refused, then partial), the
window's PDF job with synthetic PNG pieces sent back, a missing piece refused,
an expired ticket, and the export preferences across an engine restart. Output
files are checked with qpdf, pdfinfo, pdftotext, pdfimages, pdftoppm and
Ghostscript. Only the engine this script started is stopped.
"""
import argparse
import asyncio
import base64
import io
import json
import os
import re
from pathlib import Path
import socket
import subprocess
import sys
import time

from websockets.asyncio.client import connect as ws_connect

HERE = Path(__file__).resolve().parent
SWARM = Path.home() / "Documents/dev/tmp/design-parity-4b15-MNYM"
BASE_ENGINE = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/bin/zeron-engine")
PLUGIN = "design-lab"
CHECKS_DIR = HERE.parent / "parity"  # lane 01's isolation_checks.py, in this checkout


class Refused(SystemExit):
    """The runner's checks didn't pass: nothing was written, no engine started."""


def load_checks():
    """Lane 01's isolation_checks module from this checkout, or Refused."""
    path = CHECKS_DIR / "isolation_checks.py"
    if not path.is_file() and not path.is_symlink():
        raise Refused(f"refused: {path} is missing (merge lane 01's runner, 48698bc3c); no engine is started without it")
    path = plain_path(path, "the verifier")
    if not path.is_file():
        raise Refused(f"refused: the verifier {path} isn't a file")
    import importlib.util
    spec = importlib.util.spec_from_file_location("isolation_checks", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    if not callable(getattr(mod, "require", None)):
        raise Refused(f"refused: {path} has no require()")
    return mod


def plain_path(path, what):
    """`path` as given, absolute, with no symlink in it (itself or any folder above), or Refused."""
    p = Path(os.path.abspath(path))
    for q in (p, *p.parents):
        if q.is_symlink():
            raise Refused(f"refused: {what} {p} goes through a symlink ({q})")
    if p.resolve() != p:
        raise Refused(f"refused: {what} {p} isn't its own real path ({p.resolve()})")
    return p


def guard(profile):
    """The exact claimed profile, checked in-process by the runner's own checks."""
    want = str(plain_path(profile, "the profile"))
    try:
        got = load_checks().require(want)
    except Refused:
        raise
    except Exception as e:  # noqa: BLE001 (any failure refuses)
        raise Refused(f"refused: {e}")
    if str(got) != want:
        raise Refused(f"refused: the runner checked {got}, not {want}")
    return Path(want)

DOC = {
    "version": "2.0",
    "pages": [{"id": "pg1", "name": "Cover"}, {"id": "pg2", "name": "Details"}],
    "children": [
        {
            "type": "frame", "id": "card", "name": "Card", "page": "pg1", "x": 0, "y": 0, "width": 320, "height": 220,
            "fill": "#FFFFFF", "layout": "none",
            "children": [
                {"type": "rectangle", "id": "behind", "x": 20, "y": 20, "width": 280, "height": 70,
                 "fill": {"type": "gradient", "gradientType": "linear", "rotation": 90,
                          "colors": [{"color": "#FF0000", "position": 0}, {"color": "#0000FF", "position": 1}]}},
                {"type": "rectangle", "id": "glass", "x": 40, "y": 40, "width": 120, "height": 80, "cornerRadius": 12,
                 "fill": "#FFFFFF66", "effect": {"type": "background_blur", "radius": 10}},
                {"type": "rectangle", "id": "inset", "x": 180, "y": 110, "width": 110, "height": 60, "fill": "#10B981",
                 "effect": {"type": "shadow", "shadowType": "inner", "offset": {"x": 0, "y": 4}, "blur": 6, "color": "#00000088"}},
                {"type": "text", "id": "title", "x": 20, "y": 180, "content": "Runtime cover", "fontFamily": "Geist",
                 "fontSize": 16, "fill": "#111827"},
            ],
        },
        {
            "type": "frame", "id": "card2", "name": "Card", "page": "pg2", "x": 400, "y": 0, "width": 240, "height": 160,
            "fill": "#FEF3C7", "layout": "none",
            "children": [
                {"type": "text", "id": "t2", "x": 16, "y": 16, "content": "Second page text", "fontFamily": "Geist",
                 "fontSize": 14, "fill": "#000000"},
                {"type": "frame", "id": "blurry", "x": 16, "y": 60, "width": 80, "height": 60, "fill": "#6366F1", "layout": "none",
                 "effect": {"type": "blur", "radius": 4}},
                {"type": "rectangle", "id": "soft", "x": 130, "y": 60, "width": 80, "height": 60, "fill": "#F59E0B",
                 "effect": {"type": "shadow", "offset": {"x": 0, "y": 4}, "blur": 8, "color": "#00000055"}},
            ],
        },
    ],
}

RESULTS = []
SEEN_HASH = []
STARTUP_TIMEOUT = 60


def check(name, cond, detail=""):
    RESULTS.append((name, bool(cond)))
    print(("PASS " if cond else "FAIL ") + name + ("" if cond else f"  {str(detail)[:700]}"), flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Rpc:
    def __init__(self, ws):
        self.ws, self.n = ws, 0

    async def call(self, method, params, timeout=120):
        self.n += 1
        mine = self.n
        await self.ws.send(json.dumps({"id": mine, "method": method, "params": params}))
        deadline = time.monotonic() + timeout
        while True:
            raw = await asyncio.wait_for(self.ws.recv(), timeout=max(1, deadline - time.monotonic()))
            frame = json.loads(raw)
            if frame.get("id") != mine:
                continue
            if "err" in frame or "error" in frame:
                raise RuntimeError(f"{method}: {frame.get('err') or frame.get('error')}")
            return frame.get("ok")

    async def service(self, method, args, expect_error=False):
        reply = await self.call("CallPluginService", {"plugin": PLUGIN, "method": method, "args": args, "timeout": 90})
        if not reply.get("ok"):
            if expect_error:
                return {"__error": json.dumps(reply)}
            raise RuntimeError(f"{method}: {reply}")
        return reply["value"]


def solid_png(w, h, rgba):
    from PIL import Image
    buf = io.BytesIO()
    Image.new("RGBA", (max(1, w), max(1, h)), rgba).save(buf, "PNG")
    return base64.b64encode(buf.getvalue()).decode()


def tool(*args):
    return subprocess.run(list(args), capture_output=True, text=True)


def pdf_checks(tag, path, pages, texts, images=None):
    q = tool("qpdf", "--check", str(path))
    check(f"{tag}: qpdf --check", q.returncode == 0, q.stdout + q.stderr)
    info = tool("pdfinfo", str(path)).stdout
    check(f"{tag}: {pages} pages", re.search(rf"^Pages:\s+{pages}$", info, re.M) is not None, info)
    txt = tool("pdftotext", "-layout", str(path), "-").stdout
    at = [txt.find(t) for t in texts]
    check(f"{tag}: real text, in page order", all(i >= 0 for i in at) and at == sorted(at), (at, txt[:300]))
    if images is not None:
        lst = tool("pdfimages", "-list", str(path)).stdout
        n = len([l for l in lst.splitlines()[2:] if " image " in l])
        check(f"{tag}: {images} raster piece image(s)", n == images, lst)
    g = tool("gs", "-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=nullpage", str(path))
    check(f"{tag}: Ghostscript reads it cleanly", g.returncode == 0 and "Error" not in g.stdout + g.stderr, g.stdout + g.stderr)


def render(path, page, out):
    from PIL import Image
    tool("pdftoppm", "-png", "-r", "72", "-f", str(page), "-l", str(page), "-singlefile", str(path), str(out))
    return Image.open(str(out) + ".png").convert("RGB")


def near(a, b, tol=14):
    return max(abs(a[i] - b[i]) for i in range(3)) <= tol


async def plugin_on(rpc, want_hash=None):
    """Design Lab's status, read only: its hash when it is "on" (and is `want_hash` when given), else Refused.
    Nothing here reviews, signs or decides: approval is the launcher window's."""
    listing = await rpc.call("ListPlugins", {})
    for p in (listing or {}).get("plugins") or []:
        if isinstance(p, dict) and p.get("id") == PLUGIN:
            status = p.get("status")
            if status != "on":
                raise Refused(f"refused: Design Lab is {status!r} in this profile; allow it beforehand in the launcher's window")
            h = p.get("hash")
            if not isinstance(h, str) or not h:
                raise Refused("refused: Design Lab's hash is unknown")
            if want_hash is not None and h != want_hash:
                raise Refused(f"refused: Design Lab changed ({h} is not {want_hash})")
            return h
    raise Refused("refused: Design Lab is not installed in this profile")


async def scenario(rpc, out, want_hash=None):
    h = await plugin_on(rpc, want_hash)
    check("plugin on in the private engine", True)
    SEEN_HASH.append(h)
    imp = await rpc.service("import", {"text": json.dumps(DOC), "name": "Lane 22 runtime"})
    did = imp.get("did")
    check("synthetic two-page document imported", bool(did), imp)

    # frames a raster export covers
    lst = await rpc.service("vx_export", {"did": did, "scope": "document", "format": "list"})
    names = [(f["id"], f["name"], f["path"]) for f in lst.get("frames", [])]
    # (pages are lane 02's: without it the baseline import keeps one implicit
    # page, and each top-level frame is still its own PDF page, in paint order)
    check("document scope lists the frames in paint order", [n[0] for n in names] == ["card", "card2"], names)
    check("same-named frames get distinct paths", len({n[2] for n in names}) == 2, names)

    # SVG: one file per frame; the background blur is the only piece (inner shadow and layer blur are filters)
    svg = await rpc.service("vx_export", {"did": did, "scope": "document", "format": "svg"})
    files = svg.get("files") or []
    check("SVG: a file per frame", len(files) == 2, [f.get("name") for f in files])
    slot_whys = [s.get("why") for f in files for s in f.get("slots", [])]
    check("SVG: only the background blur needs pixels", slot_whys == ["a background blur"], slot_whys)
    svg1 = (files[0].get("svg") or "") if files else ""
    check("SVG: inner shadow and layer blur stay vector filters", "feGaussianBlur" in svg1 + (files[1].get("svg") or "" if len(files) > 1 else ""), svg1[:200])

    # headless PDF: refused while pieces are needed, then partial by request
    hr = await rpc.service("vx_headless", {"did": did, "scope": "document", "format": "pdf"})
    err = str(hr.get("error"))
    check("headless PDF refused, naming each effect", all(w in err for w in ("a background blur", "an inner shadow", "a layer blur")), hr)
    hp = await rpc.service("vx_headless", {"did": did, "scope": "document", "format": "pdf", "partial": True, "title": "Headless"})
    check("headless partial says what was left out", any("Left out" in w for w in hp.get("warnings", [])) and
          not any(w.startswith("Embedded as pixels") for w in hp.get("warnings", [])), hp.get("warnings"))
    hfile = (hp.get("files") or [{}])[0]
    if hfile.get("base64"):
        p = out / "headless.pdf"
        p.write_bytes(base64.b64decode(hfile["base64"]))
        pdf_checks("headless partial PDF", p, 2, ["Runtime cover", "Second page text"], images=0)
    else:
        check("headless partial PDF written", False, hp)
    hs = await rpc.service("vx_headless", {"did": did, "scope": "document", "format": "svg"})
    check("headless SVG refused for its piece unless partial", "background blur" in str(hs.get("error")), hs)

    # the window's PDF job: pieces drawn by the window, sent back as PNGs
    job = await rpc.service("vx_export", {"did": did, "scope": "document", "format": "pdf", "title": "Window job"})
    slots = job.get("slots") or []
    modes = sorted(f"{s['page']}:{s['id']}:{s['mode']}" for s in slots)
    check("window PDF: pieces by mode, each bounded",
          modes == ["1:glass:backdrop", "1:inset:inner", "2:blurry:full", "2:soft:shadow"], modes)
    glass = next((s for s in slots if s["id"] == "glass"), {})
    check("background blur piece is the glass's box, no reach", (glass.get("x"), glass.get("y"), glass.get("w"), glass.get("h")) == (40, 40, 120, 80), glass)
    blurry = next((s for s in slots if s["id"] == "blurry"), {})
    check("layer blur piece grows by its reach", blurry.get("pad") == 6 and blurry.get("w") == 92, blurry)
    for s in slots:
        r = await rpc.service("vx_piece", {"ticket": job["ticket"], "key": s["key"],
                                           "png": solid_png(int(s["w"]) * 2, int(s["h"]) * 2, (255, 0, 255, 255))})
        if not r.get("ok"):
            check(f"piece {s['key']} accepted", False, r)
    fin = await rpc.service("vx_finish", {"ticket": job["ticket"], "labels": ["i", "ii"]})
    check("window PDF finished with no missing piece", fin.get("missing") == 0 and fin.get("parts", 0) >= 1, fin)
    parts, i = [], 1
    while True:
        part = await rpc.service("vx_part", {"ticket": job["ticket"], "i": i})
        parts.append(base64.b64decode(part["base64"]))
        if part.get("last"):
            break
        i += 1
    wp = out / "window.pdf"
    wp.write_bytes(b"".join(parts))
    check("parts add up to the bytes finish reported", len(wp.read_bytes()) == fin.get("bytes"), (len(wp.read_bytes()), fin))
    pdf_checks("window PDF", wp, 2, ["Runtime cover", "Second page text"], images=4)
    labels = tool("qpdf", "--json", str(wp)).stdout
    check("page labels written", '"/Nums"' in labels or "/PageLabels" in wp.read_bytes().decode("latin-1"), "")
    im = render(wp, 1, out / "window-p1")
    check("glass fill stays vector over its backdrop piece", near(im.getpixel((100, 60)), (255, 102, 255)), im.getpixel((100, 60)))
    check("backdrop piece clipped to the rounded corner", not near(im.getpixel((41, 41)), (255, 102, 255), 60), im.getpixel((41, 41)))
    check("inner shadow piece inside its shape", near(im.getpixel((235, 140)), (255, 0, 255)) and near(im.getpixel((176, 140)), (255, 255, 255)),
          (im.getpixel((235, 140)), im.getpixel((176, 140))))
    im2 = render(wp, 2, out / "window-p2")
    check("soft shadow piece under the vector fill", near(im2.getpixel((170, 90)), (245, 158, 11)) and near(im2.getpixel((170, 125)), (255, 0, 255)),
          (im2.getpixel((170, 90)), im2.getpixel((170, 125))))
    check("layer blur piece covers the layer", near(im2.getpixel((56, 90)), (255, 0, 255)), im2.getpixel((56, 90)))
    check("ticket gone after the last part", "__error" in await rpc.service("vx_part", {"ticket": job["ticket"], "i": 1}, expect_error=True), "")

    # a piece the window couldn't draw: refused unless partial
    job2 = await rpc.service("vx_export", {"did": did, "ids": ["card2"], "format": "pdf"})
    miss = await rpc.service("vx_finish", {"ticket": job2["ticket"]}, expect_error=True)
    check("missing pieces refuse the PDF", "weren't drawn" in miss.get("__error", ""), miss)
    part = await rpc.service("vx_finish", {"ticket": job2["ticket"], "partial": True})
    check("partial by request: written, missing counted", part.get("missing") == 2, part)
    await rpc.service("vx_cancel", {"ticket": job2["ticket"]})
    gone = await rpc.service("vx_part", {"ticket": job2["ticket"], "i": 1}, expect_error=True)
    check("cancelled ticket refused", "expired" in gone.get("__error", ""), gone)
    bad = await rpc.service("vx_piece", {"ticket": "nope", "key": "1:1", "png": solid_png(2, 2, (0, 0, 0, 255))}, expect_error=True)
    check("unknown ticket refused", "expired" in bad.get("__error", ""), bad)
    junk = await rpc.service("vx_export", {"did": did, "scope": "page", "page": "Nope", "format": "pdf"}, expect_error=True)
    check("unknown page refused", "Nope" in junk.get("__error", "") or "page" in junk.get("__error", ""), junk)

    # preferences, kept with the design
    await rpc.service("vx_prefs", {"did": did, "prefs": {"format": "PDF", "scale": 3, "quality": 70, "partial": True, "junk": 5}})
    got = await rpc.service("vx_prefs", {"did": did})
    check("prefs merged, unknown keys dropped", got.get("format") == "PDF" and got.get("scale") == 3 and "junk" not in got, got)
    return did


async def prefs_after_restart(rpc, did):
    got = await rpc.service("vx_prefs", {"did": did})
    check("prefs survive an engine restart", got.get("format") == "PDF" and got.get("quality") == 70 and got.get("partial") is True, got)


def start_engine(engine, profile, data, port, cb):
    # (checked again right before each start: nothing launches on an earlier check)
    guard(profile)
    env = dict(os.environ)  # the runner's: HOME, PATH, XDG_* and agent stubs are its own
    for k in [k for k in env if k.startswith("ZERON_")]:
        del env[k]
    env.update(ZERON_DATA_DIR=str(data), ZERON_IPC_PORT=str(port), ZERON_IPC_TOKEN_FILE=str(data / "ipc-token"),
               ZERON_CALLBACK_PORT=str(cb), ZERON_EDGE_URL="http://127.0.0.1:1", ZERON_DISABLE_ERROR_REPORTING="1")
    # (the runner's own check of the child's environment, when it has one: 01's check_child_env)
    checks = load_checks()
    if callable(getattr(checks, "check_child_env", None)):
        try:
            checks.check_child_env(env, str(data), str(profile))
        except Exception as e:  # noqa: BLE001 (any failure refuses)
            raise Refused(f"refused: {e}")
    (data / "ipc-token").unlink(missing_ok=True)
    proc = None
    with open(data / "engine.log", "ab") as log:
        try:
            proc = subprocess.Popen([str(engine)], env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
            deadline = time.monotonic() + STARTUP_TIMEOUT
            while time.monotonic() < deadline:
                if (data / "ipc-token").exists():
                    try:
                        socket.create_connection(("127.0.0.1", port), timeout=0.5).close()
                        return proc, (data / "ipc-token").read_text().strip()
                    except OSError:
                        pass
                if proc.poll() is not None:
                    raise SystemExit(f"engine exited {proc.returncode}; see {data}/engine.log")
                time.sleep(0.2)
            raise SystemExit("engine didn't open its port")
        except BaseException:
            # (never left running: stopped and waited for before the error goes up)
            stop(proc)
            raise


def stop(proc):
    if proc and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(15)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(5)


async def session(port, token, fn, *args):
    async with ws_connect(f"ws://127.0.0.1:{port}", additional_headers={"Authorization": f"Bearer {token}"},
                          max_size=64 * 1024 * 1024) as ws:
        return await fn(Rpc(ws), *args)


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--profile", type=Path, required=True, help="the profile isolate.py claimed for this run")
    ap.add_argument("--data", type=Path, required=True, help="engine data in the profile, Design Lab allowed there")
    ap.add_argument("--engine", type=Path, default=BASE_ENGINE)
    ap.add_argument("--expect-hash", help="Design Lab's allowed hash, when pinned")
    ap.add_argument("--out", type=Path, help="keep the PDFs here (inside the profile)")
    a = ap.parse_args(argv)
    # every check before any write
    profile = guard(a.profile)
    data = plain_path(a.data, "the data folder")
    if profile not in data.parents or not data.is_dir():
        raise Refused(f"refused: --data {data} isn't an existing folder in the profile")
    out = plain_path(a.out or (data / "p22-out"), "--out")
    if profile not in out.parents:
        raise Refused(f"refused: --out {out} is outside the profile")
    out.mkdir(parents=True, exist_ok=True)
    proc = None
    try:
        port, cb = free_port(), free_port()
        proc, token = start_engine(a.engine, profile, data, port, cb)
        print(f"engine pid {proc.pid} profile {profile}", flush=True)
        did = asyncio.run(session(port, token, scenario, out, a.expect_hash))
        stop(proc)
        proc = None
        port, cb = free_port(), free_port()
        proc, token = start_engine(a.engine, profile, data, port, cb)
        print(f"engine restarted pid {proc.pid}", flush=True)

        async def after(rpc):
            # (the same plugin, still on, or nothing more is called)
            await plugin_on(rpc, SEEN_HASH[0])
            await prefs_after_restart(rpc, did)
        asyncio.run(session(port, token, after))
    finally:
        stop(proc)
    failed = [n for n, ok in RESULTS if not ok]
    print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} passed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
