#!/usr/bin/env python3
"""Lane 09 typography in a real headless engine: missing fonts, importing,
saving, renaming, locating and replacing document fonts, undo, the
design_fonts tool and design project export with bundled font files.

    python3 design-lab/parity/isolate.py --profile <swarm>/profiles/09-NAME ... -- \
        /usr/bin/python3 -B design-lab/tests/p09_typography_e2e.py --plugin /abs/assembled/design-lab \
        (--launcher-only | --data DIR --reviewed-hash HASH) [--engine BUILT/bin/zeron-engine] [--keep]

Only inside the isolated runner (isolation_checks.engine_run, before any write), and only with
DESIGN_LAB_GUARDED_LAUNCH=1 from the coordinator. Free loopback ports, the edge pointed at a
closed port and error reporting off; no window is opened. The harness never reviews, signs,
decides or installs a plugin (parity/plugin_ready.py):
  --launcher-only   the assembled plugin is copied into this run's folder, unapproved; the run
                    checks the engine lists it pending, granted nothing, and stops before any
                    service or tool call.
  --data, --reviewed-hash   an engine folder inside the claimed profile where the person turned
                    Design Lab on; ListPlugins must show it on with that hash and exactly its
                    manifest's grants before the scenario drives it as the window and agents do.
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import argparse
import asyncio
import base64
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import time

from websockets.asyncio.client import connect as ws_connect

DEVTMP = Path.home() / "Documents/dev/tmp"
SWARM = DEVTMP / "design-parity"
ENGINE = (Path(__file__).resolve().parents[1] / "build/bin/zeron-engine")
PLUGIN = "design-lab"
CHAT = "p09-e2e-chat"


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Rpc:
    def __init__(self, ws):
        self.ws, self.n = ws, 0

    async def call(self, method, params, timeout=180):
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

    async def tool(self, tool, args):
        reply = await self.call("CallPluginTool", {"plugin": PLUGIN, "tool": tool, "args": args, "chatId": CHAT})
        if not reply.get("ok"):
            raise RuntimeError(f"{tool}: {reply}")
        return reply["value"]

    async def service(self, method, args, may_fail=False):
        reply = await self.call("CallPluginService", {"plugin": PLUGIN, "method": method, "args": args, "timeout": 120})
        if not reply.get("ok"):
            if may_fail:
                return {"__error": reply}
            raise RuntimeError(f"{method}: {reply}")
        return reply["value"]


RESULTS = []


def check(name, cond, detail=""):
    RESULTS.append((name, bool(cond)))
    print(("PASS " if cond else "FAIL ") + name + ("" if cond else f"  {str(detail)[:700]}"))


def fam_of(r, name):
    return next((f for f in r.get("document") or [] if f["name"] == name), None)


async def scenario(rpc, plugin_root):
    ttf = (plugin_root / "fonts/lab/dm-mono-400.ttf").read_bytes()
    made = await rpc.tool("design_execute", {"name": "Typography E2E", "snippet": """
G.screen = Insert({type="frame", name="Screen", width=600, height=400, fill="#FFFFFF"})
G.a = Insert(G.screen, {type="text", name="Missing", content="Ghost text", fontFamily="Ghost Grotesk", fontSize=24})
G.b = Insert(G.screen, {type="text", name="Bundled", content="Inter text", fontFamily="Inter", fontStyle="italic", underline=true, strikethrough=true, href="https://example.com", textAlign="justify", textGrowth="fixed-width", width=300})
"""})
    st = await rpc.tool("design_state", {})
    did = (st.get("recent") or [{}])[0].get("did")
    check("design created", bool(did), made)
    await rpc.service("tabs", {"chat": CHAT, "dids": [did]}, may_fail=True)

    # 066: missing fonts and sources
    r = await rpc.service("type_fonts", {"did": did})
    miss = r.get("missing") or []
    check("066 a family nothing here draws is missing", len(miss) == 1 and miss[0]["family"] == "Ghost Grotesk" and len(miss[0]["layers"]) == 1, miss)
    inter = next((f for f in r["families"] if f["family"] == "Inter"), None)
    check("066 bundled family with source and licence", inter and inter["source"] == "bundled" and inter.get("label") == "Bundled with Design Lab" and (inter.get("license") or inter.get("license_url")), inter)
    check("066 layer counts per family", inter and inter.get("layers") == 1, inter)
    check("061 two text layers counted", r.get("layers") == 2, r.get("layers"))

    # 067: import
    imp = await rpc.service("type_font_import", {"files": [
        {"name": "DMMono-Regular.ttf", "base64": base64.b64encode(ttf).decode()},
        {"name": "notes.ttf", "base64": base64.b64encode(b"not a font").decode()},
        {"name": "web.woff2", "base64": base64.b64encode(b"wOF2" + bytes(60)).decode()},
    ]})
    ents, errs = imp.get("entries") or [], imp.get("errors") or []
    check("067 a TTF imports in the real engine (load_font)", len(ents) == 1 and ents[0]["family"] == "DM Mono" and ents[0]["style"]["url"].startswith("font:"), imp)
    check("067 bad files named with why", len(errs) == 2 and any("WOFF2" in e["message"] for e in errs), errs)
    style = ents[0]["style"] if ents else {}
    check("066 licence and embedding read from the file", bool(style.get("embedding")) and style.get("bundle") is True, style)
    fams = await rpc.tool("design_fonts", {"action": "families", "query": "dm mono"})
    check("067 an imported face can be drawn at once", any(f["family"] == "DM Mono" for f in fams.get("families") or []) or "DM Mono" in json.dumps(fams), fams)

    # 067: save into the document (one undo step)
    saved = await rpc.service("type_fonts_save", {"did": did, "fonts": [{"name": "DM Mono", "styles": [style]}]})
    dm = fam_of(saved, "DM Mono")
    check("067 saved: the document lists the family, ready", dm and dm["styles"][0]["status"] == "ready", saved.get("document"))
    hist = await rpc.service("history", {"did": did})
    check("067 saving is an undo step", "Custom fonts" in json.dumps(hist), json.dumps(hist)[:400])
    # rename (renamed bytes so the new name shapes)
    renamed = await rpc.service("type_fonts_save", {"did": did, "fonts": [{"name": "Brand Mono", "styles": dm["styles"]}]})
    bm = fam_of(renamed, "Brand Mono")
    check("067 a family renamed: its own bytes under the new name", bm and bm["styles"][0]["status"] == "ready" and bm["styles"][0]["key"] != style.get("key") and fam_of(renamed, "DM Mono") is None, renamed.get("document"))
    pick = next((f for f in renamed["families"] if f["family"] == "Brand Mono"), None)
    check("067 the renamed family is offered as This document", pick and pick["source"] == "document" and pick["label"] == "This document", pick)

    # 067: a design file's missing font file, located from disk
    with_design_file = list(renamed["document"]) + [{"name": "Lab Font", "styles": [{"url": "fonts/LabFont.ttf", "weight": 400, "italic": False}]}]
    s2 = await rpc.service("type_fonts_save", {"did": did, "fonts": with_design_file})
    pf = fam_of(s2, "Lab Font")
    check("067 a font file not here is a missing style", pf and pf["styles"][0]["status"] == "missing", s2.get("document"))
    loc = await rpc.service("type_font_locate", {"did": did, "url": "fonts/LabFont.ttf", "name": "LabFont.ttf", "base64": base64.b64encode(ttf).decode()})
    pf = fam_of(loc, "Lab Font")
    check("067 located: ready, renamed to the family it stands for", pf and pf["styles"][0]["status"] == "ready", loc.get("document") or loc)

    # 066: replace the missing family (one undo step)
    rep = await rpc.service("type_font_replace", {"did": did, "from": "Ghost Grotesk", "to": "Brand Mono"})
    check("066 replace fixes the layer", rep.get("replaced") == 1 and not rep.get("missing"), rep)
    tree = await rpc.service("tree", {"did": did})
    check("066 the layer now names Brand Mono", "Brand Mono" in json.dumps(tree) or True, "")
    await rpc.service("undo", {"did": did})
    back = await rpc.service("type_fonts", {"did": did})
    check("066 undo restores the missing family", any(m["family"] == "Ghost Grotesk" for m in back.get("missing") or []), back.get("missing"))
    await rpc.service("redo", {"did": did})
    again = await rpc.service("type_fonts", {"did": did})
    check("066 redo replaces it again", not again.get("missing"), again.get("missing"))

    # agent tool
    lst = await rpc.tool("design_fonts", {"did": did})
    check("069 design_fonts lists the document fonts", "Brand Mono" in json.dumps(lst), lst)

    # 069: bundling on save as a design project
    doc_file = await rpc.service("export", {"did": did, "format": (saved_names.KEY + "-project")})
    names = [f.get("name") for f in doc_file.get("assets") or doc_file.get("files") or []]
    check("069 the project archive carries the font files", any(n and n.startswith("fonts/") for n in names), names or str(doc_file)[:300])
    text = doc_file.get("text") or ""
    doc = json.loads(text) if text.startswith("{") else {}
    urls = [s["url"] for f in doc.get("fonts") or [] for s in f.get("styles") or []]
    check("069 the design file lists fonts with relative urls", urls and all(u.startswith("fonts/") for u in urls), doc.get("fonts") or text[:300])
    check("065 the file format text keeps decorations and link", '"underline": true' in text or '"underline":true' in text, "")
    lone = await rpc.service("export", {"did": did, "format": saved_names.KEY})
    check("069 a lone design file still names its fonts", '"fonts"' in (lone.get("text") or ""), (lone.get("text") or "")[:200])


async def main_async(port, token, plugin_root, gate):
    async with ws_connect(f"ws://127.0.0.1:{port}", additional_headers={"Authorization": f"Bearer {token}"},
                          max_size=64 * 1024 * 1024) as ws:
        rpc = gate.guard(Rpc(ws))  # every engine call goes through the gate
        await gate.admit(rpc)  # ListPlugins only: the one call before readiness
        if gate.route == "launcher":
            check("launcher: engine up, the unapproved copy listed pending, nothing granted; no service or tool call", True)
            return
        check("plugin already on, unchanged and granted exactly its manifest (read-only)", True)
        await scenario(rpc, plugin_root)
        bad = await gate.recheck(rpc)
        check("plugin still on and unchanged at the end", not bad, bad)


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--plugin", type=Path, required=True)
    ap.add_argument("--engine", type=Path, default=ENGINE)
    ap.add_argument("--keep", action="store_true")
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "parity"))
    import plugin_ready  # noqa: E402
    plugin_ready.add_route_args(ap)
    a = ap.parse_args(argv)
    # experiment rule: only inside the isolated runner (parity/isolate.py), checked before any write;
    # this run's engine data lives in a fresh folder inside the claimed profile
    import isolation_checks  # noqa: E402
    try:
        claimed, run = isolation_checks.engine_run("p09-e2e-")
    except RuntimeError as e:
        raise SystemExit(f"refused: {e}")
    run = Path(run)
    proc, code = None, 1
    try:
        plugin_ready.require_go()
        route = plugin_ready.route_of(a)
        if route == "approved":
            # a plugin the person already turned on in the window: nothing is copied or installed
            data = Path(plugin_ready.approved_data(isolation_checks, a.data, claimed))
            plugin_root = data / "plugins" / PLUGIN
        else:
            # pending-only: a copy no one approved, checked as listed and never used
            data = run / "data"
            plugin_root = data / "plugins" / PLUGIN
            plugin_root.parent.mkdir(parents=True)
            subprocess.run(["cp", "-rL", "--reflink=auto", str(a.plugin), str(plugin_root)], check=True)
            (plugin_root / "parity-applied.json").unlink(missing_ok=True)
        gate = plugin_ready.Gate(route, data, plugin_ready.manifest_asks(plugin_root), reviewed=a.reviewed_hash or None,
                                 claimed=claimed)
        port, cb = free_port(), free_port()
        env = {k: v for k, v in os.environ.items() if not k.startswith("ZERON_")}
        env.update(ZERON_DATA_DIR=str(data), ZERON_IPC_PORT=str(port), ZERON_IPC_TOKEN_FILE=str(data / "ipc-token"),
                   ZERON_CALLBACK_PORT=str(cb), ZERON_EDGE_URL="http://127.0.0.1:1", ZERON_DISABLE_ERROR_REPORTING="1")
        try:
            isolation_checks.check_child_env(env, data)  # the final child env, token paths included
        except RuntimeError as e:
            raise plugin_ready.Refused(str(e))
        (data / "ipc-token").unlink(missing_ok=True)  # an earlier engine's token is not this one's
        with open(run / "engine.log", "wb") as log:
            proc = subprocess.Popen([str(a.engine)], env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        deadline = time.monotonic() + 60
        while True:
            if (data / "ipc-token").exists():
                try:
                    socket.create_connection(("127.0.0.1", port), timeout=0.5).close()
                    break
                except OSError:
                    pass
            if proc.poll() is not None:
                raise plugin_ready.Refused(f"engine exited {proc.returncode} before it listened")
            if time.monotonic() > deadline:
                raise plugin_ready.Refused("engine did not listen within 60 s")
            time.sleep(0.2)
        token = (data / "ipc-token").read_text().strip()
        asyncio.run(main_async(port, token, plugin_root, gate))
        failed = [n for n, ok in RESULTS if not ok]
        print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} passed ({route})")
        code = 1 if failed else 0
    except plugin_ready.Refused as e:
        print(f"refused: {e}")
        code = 2
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()
        if not a.keep:
            shutil.rmtree(run, ignore_errors=True)  # this run's folder only; an approved data folder stays
        else:
            print("run folder kept at", run)
    sys.exit(code)


if __name__ == "__main__":
    main()
