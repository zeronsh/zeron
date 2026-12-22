#!/usr/bin/env python3
"""Lane 14 against a real zeron-engine: service extension dispatch, publish,
link, Instances of primitive Components, a watched update and the Components
tab's document-wide list, over engine IPC (CallPluginService).

Point it at a running private engine whose Design Lab is allowed (the parity
launcher's profile, for example):

    python3 -B design-lab/tests/p14_runtime_smoke.py --profile PROFILE

The port comes from the engine's environment (ZERON_IPC_PORT) and the token
from PROFILE/ipc-token. It only creates Designs named "p14 smoke ...".
"""
import argparse
import asyncio
import json
import os
import sys
from pathlib import Path
import time

from websockets.asyncio.client import connect as ws_connect

PLUGIN = "design-lab"
FAILS = []


def check(name, cond, detail=""):
    print(("ok   " if cond else "FAIL ") + name + ("" if cond else f"  {detail}"))
    if not cond:
        FAILS.append(name)


class Rpc:
    def __init__(self, ws):
        self.ws, self.n = ws, 0

    async def call(self, method, params, timeout=120):
        self.n += 1
        mine = self.n
        await self.ws.send(json.dumps({"id": mine, "method": method, "params": params}))
        deadline = time.monotonic() + timeout
        while True:
            frame = json.loads(await asyncio.wait_for(self.ws.recv(), timeout=max(1, deadline - time.monotonic())))
            if frame.get("id") != mine:
                continue
            if "err" in frame or "error" in frame:
                raise RuntimeError(f"{method}: {frame.get('err') or frame.get('error')}")
            return frame.get("ok")

    async def svc(self, method, args):
        reply = await self.call("CallPluginService", {"plugin": PLUGIN, "method": method, "args": args, "timeout": 60})
        if not reply.get("ok"):
            raise RuntimeError(f"{method}: {reply}")
        return reply["value"]


def kit_doc():
    return {
        "version": "1.0",
        "tokens": {"brand": {"type": "color", "value": "#3366ffff"}},
        "pages": [{"id": "p1", "name": "Buttons"}, {"id": "p2", "name": "Bits"}],
        "children": [
            {"id": "btn", "type": "frame", "name": "Button", "page": "p1", "reusable": True, "x": 0, "y": 0,
             "width": 120, "height": 40, "fill": "$brand", "cornerRadius": 8, "children": [
                 {"id": "lbl", "type": "text", "name": "Label", "content": "Go", "fill": "#ffffffff", "fontSize": 14}]},
            {"id": "bits", "type": "frame", "name": "Bits", "page": "p2", "x": 0, "y": 0, "width": 300, "height": 120, "children": [
                {"id": "swatch", "type": "rectangle", "name": "Swatch", "reusable": True, "width": 40, "height": 20, "fill": "#ff0000ff"},
                {"id": "cap", "type": "text", "name": "Caption", "reusable": True, "content": "Hi", "fill": "#111111ff", "fontSize": 12},
            ]},
        ],
    }


def app_doc():
    return {
        "version": "1.0",
        "pages": [{"id": "home", "name": "Home"}, {"id": "parts", "name": "Parts"}],
        "children": [
            {"id": "screen", "type": "frame", "name": "Screen", "page": "home", "x": 0, "y": 0, "width": 600, "height": 400, "children": []},
            {"id": "own", "type": "frame", "name": "Badge", "page": "parts", "reusable": True, "x": 700, "y": 0,
             "width": 80, "height": 24, "fill": "#00aa00ff", "children": []},
        ],
    }


async def scenario(rpc):
    stamp = time.strftime("%H%M%S")
    kit = await rpc.svc("import", {"text": json.dumps(kit_doc()), "name": f"p14 smoke kit {stamp}"})
    app = await rpc.svc("import", {"text": json.dumps(app_doc()), "name": f"p14 smoke app {stamp}"})
    check("designs imported", kit.get("did") and app.get("did"), (kit, app))
    pub = await rpc.svc("library_publish", {"did": kit["did"], "name": f"Smoke kit {stamp}"})
    check("publish through the service extension", pub.get("rev") == 1, pub)
    lid = pub["lid"]
    st = await rpc.svc("libraries", {"did": app["did"]})
    check("the library is offered to another design", any(l.get("lid") == lid for l in st.get("available", st.get("published", []))) or json.dumps(st).find(lid) >= 0, st)
    r = await rpc.svc("library_link", {"did": app["did"], "lid": lid})
    if r.get("needs"):
        r = await rpc.svc("library_link", {"did": app["did"], "lid": lid, "decisions": {}})
    st = await rpc.svc("libraries", {"did": app["did"]})
    lib = next((l for l in st.get("linked", []) if l.get("lid") == lid), None)
    check("linked", lib is not None and lib.get("rev") == 1, st)
    p = lib["prefix"]
    comps = await rpc.svc("library_components", {"did": app["did"], "lid": lid})
    names = sorted(c["name"] for c in comps["components"])
    check("library components include primitives", names == ["Button", "Caption", "Swatch"], names)
    made = await rpc.svc("edit", {"did": app["did"], "label": "Insert", "ops": [
        {"op": "insert", "parent": "screen", "node": {"type": "instance", "ref": f"{p}:btn", "name": "Button"}},
        {"op": "insert", "parent": "screen", "node": {"type": "instance", "ref": f"{p}:swatch", "name": "Swatch"}},
        {"op": "insert", "parent": "screen", "node": {"type": "instance", "ref": f"{p}:cap", "name": "Caption"}},
    ]})
    ids = made.get("ids") or []
    check("Instances inserted", len(ids) == 3, made)
    await rpc.svc("edit", {"did": app["did"], "label": "Override", "ops": [
        {"op": "update", "id": ids[1], "props": {"fill": "#00ff00ff"}},
        {"op": "update", "id": ids[2], "props": {"content": "Yo"}},
    ]})
    scene = await rpc.svc("scene", {"did": app["did"], "roots": ["screen"]})
    items = {it["id"]: it for root in scene.get("roots", []) for it in root.get("nodes", [])}
    check("a rectangle Instance draws", ids[1] in items, list(items)[:12])
    check("a text Instance draws its override", any(it.get("id", "").startswith(ids[2]) and "Yo" in json.dumps(it) for it in items.values()), "")
    lst = await rpc.svc("component_list", {"did": app["did"]})
    got = {c["id"]: c for c in lst["components"]}
    check("Components list: the design's own, on any page", "own" in got and got["own"].get("page_name") == "Parts", lst)
    check("Components list: no library roots", not any(":" in i for i in got), list(got))
    check("Components list: drawn", bool(got.get("own", {}).get("nodes")), "")
    # a new revision while the app watches
    await rpc.svc("edit", {"did": kit["did"], "label": "Change", "ops": [{"op": "update", "id": "swatch", "props": {"width": 64}}]})
    diff = await rpc.svc("library_diff", {"did": app["did"], "lid": lid})
    pub2 = await rpc.svc("library_publish", {"did": kit["did"]})
    check("second revision", pub2.get("rev") == 2, pub2)
    st = await rpc.svc("libraries", {"did": app["did"]})
    lib = next((l for l in st.get("linked", []) if l.get("lid") == lid), {})
    check("watching design updated", lib.get("rev") == 2, lib)
    scene = await rpc.svc("scene", {"did": app["did"], "roots": ["screen"]})
    items = {it["id"]: it for root in scene.get("roots", []) for it in root.get("nodes", [])}
    sw = items.get(ids[1], {})
    check("the Instance follows the update and keeps its override",
          abs((sw.get("box") or {}).get("w", 0) - 64) < 0.01 and "00ff00" in json.dumps(sw).lower(), sw)
    undo = await rpc.svc("undo", {"did": app["did"]})
    st = await rpc.svc("libraries", {"did": app["did"]})
    lib = next((l for l in st.get("linked", []) if l.get("lid") == lid), {})
    check("the update is one undo step", lib.get("rev") == 1, (undo, lib))
    print("app", app["did"], "kit", kit["did"])


async def main_async(port, token):
    async with ws_connect(f"ws://127.0.0.1:{port}", additional_headers={"Authorization": f"Bearer {token}"},
                          max_size=64 * 1024 * 1024) as ws:
        await scenario(Rpc(ws))


def engine_port(profile):
    for pid in os.listdir("/proc"):
        if not pid.isdigit():
            continue
        try:
            env = Path(f"/proc/{pid}/environ").read_bytes().split(b"\0")
            exe = os.path.basename(os.readlink(f"/proc/{pid}/exe"))
        except OSError:
            continue
        if exe != "zeron-engine":
            continue
        vals = dict(e.decode(errors="replace").split("=", 1) for e in env if b"=" in e)
        if vals.get("ZERON_DATA_DIR") == str(profile) and vals.get("ZERON_IPC_PORT"):
            return int(vals["ZERON_IPC_PORT"])
    raise SystemExit(f"no running engine for {profile}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--profile", type=Path, required=True)
    a = ap.parse_args()
    profile = a.profile.resolve()
    # experiment rule: attach only inside the isolated runner, to an engine whose profile is in the claimed one
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "parity"))
    import isolation_checks  # noqa: E402
    try:
        isolation_checks.require_inside(profile)
    except RuntimeError as e:
        raise SystemExit(f"refused: {e}")
    asyncio.run(main_async(engine_port(profile), (profile / "ipc-token").read_text().strip()))
    if FAILS:
        raise SystemExit(f"{len(FAILS)} failed: {FAILS}")
    print("p14 runtime smoke: ok")


if __name__ == "__main__":
    main()
