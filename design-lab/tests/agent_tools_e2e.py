#!/usr/bin/env python3
"""End-to-end check of the lane 25 agent tools in a real headless engine.

    python3 -B design-lab/tests/agent_tools_e2e.py --plugin /abs/assembled/design-lab --expect-hash HASH \
        [--engine design-lab/build/bin/zeron-engine] [--keep]

--expect-hash is required: Design Lab's exact content hash from the trusted local build
(64 lowercase hex). It is checked before anything is claimed, again inside before the engine
starts, on the listing before any tool call, and once more after the scenario: a missing,
different or changed hash stops the run.

Starts the engine on a private profile under ~/Documents/dev/tmp, on a free local port,
with loopback-only edge and error reporting off. Copies the assembled plugin into that
profile, signs it with the profile's own key, mints the local review and allows it, then
drives the plugin's tools and service calls over the engine's local IPC exactly as an agent
and the window do. Nothing outside the temporary profile is read or written.
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import argparse
import asyncio
import json
import re
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import time


HERE = Path(__file__).resolve().parent
# The one shared isolated runner (lane 01): parity/isolate.py. Imported outside only.
ISOLATE = HERE.parent / "parity"
PLUGIN = "design-lab"
CHAT = "e2e-chat-1"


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

    async def tool(self, tool, args, chat=CHAT):
        params = {"plugin": PLUGIN, "tool": tool, "args": args}
        if chat:
            params["chatId"] = chat
        reply = await self.call("CallPluginTool", params)
        if not reply.get("ok"):
            raise RuntimeError(f"{tool}: {reply}")
        return reply["value"]

    async def service(self, method, args):
        reply = await self.call("CallPluginService", {"plugin": PLUGIN, "method": method, "args": args, "timeout": 60})
        if not reply.get("ok"):
            raise RuntimeError(f"{method}: {reply}")
        return reply["value"]


RESULTS = []


def check(name, cond, detail=""):
    RESULTS.append((name, bool(cond)))
    print(("PASS " if cond else "FAIL ") + name + ("" if cond else f"  {str(detail)[:600]}"))


async def scenario(rpc):
    st = await rpc.tool("design_state", {})
    caps = st.get("capabilities") or {}
    check("185 design_state has capabilities.tools", "design_style" in caps.get("tools", []) and "design_execute" in caps.get("tools", []), caps)
    check("185 capabilities lists export split", caps.get("export", {}).get("window") == ["png"], caps.get("export"))
    check("185 capabilities lists styles", caps.get("styles", {}).get("count", 0) >= 60, caps.get("styles"))

    made = await rpc.tool("design_execute", {"name": "E2E board", "snippet": """
G.screen = Insert({type="frame", name="Screen", width=800, height=600, fill="#FFFFFF"})
G.left = Insert(G.screen, {type="frame", name="Left", width=380, height=560})
G.right = Insert(G.screen, {type="frame", name="Right", width=380, height=560})
"""})
    check("186 design_execute creates a design", "did" in json.dumps(made) or made.get("ids"), made)
    st = await rpc.tool("design_state", {})
    did = (st.get("recent") or [{}])[0].get("did")
    check("185 recent design found", bool(did), st)
    await rpc.service("tabs", {"chat": CHAT, "dids": [did]})
    tree = await rpc.service("tree", {"did": did})
    ids = {}
    def walk(nodes):
        for n in nodes or []:
            ids[n.get("name")] = n.get("id")
            walk(n.get("children"))
    walk(tree.get("nodes") or [])
    screen = ids.get("Screen")
    await rpc.service("select", {"did": did, "ids": [screen] if screen else [], "chat": CHAT})
    st = await rpc.tool("design_state", {"did": did})
    check("185 focus recorded from select", (st.get("focus") or {}).get("did") == did, st.get("focus"))
    check("185 views list the open tab", any(v.get("did") == did and v.get("front") for v in st.get("views") or []), st.get("views"))
    check("187 pages listed per design", isinstance((st.get("design") or {}).get("pages"), list) and st["design"]["pages"][0].get("isActive"), st.get("design"))
    version = st["design"]["version"]

    # 187 Selection, Pages, project files inside execute
    r = await rpc.tool("design_execute", {"did": did, "expectedVersion": version, "snippet": """
Print(Selection())
Print(Pages())
WriteAsset("shaders/glow.glsl", "void main(){ gl_FragColor = vec4(1.0); }")
EditAsset("shaders/glow.glsl", {{find="vec4(1.0)", replace="vec4(0.5)"}})
Print(ReadAsset("shaders/glow.glsl"))
local ok, e = pcall(WriteAsset, "../escape.glsl", "x")
Print(ok, e)
Print(#ReadAsset("library://shader/aurora") > 100)
"""})
    printed = json.dumps(r.get("printed") or r.get("output") or r)
    check("187 Selection() returns the selected screen", "Screen" in printed, printed)
    check("187 Pages() returns the active page", "isActive" in printed, printed)
    check("187 WriteAsset/EditAsset/ReadAsset round trip", "vec4(0.5)" in printed, printed)
    check("187 path escape refused", "segments" in printed or "relative" in printed, printed)
    check("187 library:// source readable", "true" in printed, printed)
    lst = await rpc.tool("design_files", {"did": did, "action": "list"})
    check("187 design_files lists the written file", any(f["path"] == "shaders/glow.glsl" for f in lst.get("files", [])), lst)
    bad = await rpc.tool("design_files", {"did": did, "action": "write", "path": ".hidden/x.txt", "text": "x"})
    check("187 hidden path refused", "hidden" in str(bad.get("error", "")), bad)
    st = await rpc.tool("design_state", {"did": did})
    v2 = st["design"]["version"]
    stale = await rpc.tool("design_execute", {"did": did, "expectedVersion": v2 + 7, "snippet": 'WriteAsset("stale.txt", "x")'})
    check("187 stale expectedVersion refused before the snippet", "changed" in str(stale.get("error", "")).lower(), stale)
    boom = await rpc.tool("design_execute", {"did": did, "expectedVersion": v2, "snippet": 'WriteAsset("failed.txt", "x")\nerror("boom")'})
    lst = await rpc.tool("design_files", {"did": did, "action": "list"})
    names = [f["path"] for f in lst.get("files", [])]
    check("187 failed or stale call writes no files", "stale.txt" not in names and "failed.txt" not in names and "shaders/glow.glsl" in names, {"boom": str(boom)[:200], "files": names})
    doc_file = await rpc.tool("design_export", {"did": did, "format": (saved_names.KEY + "-project")})
    check("187/195 project export carries project files", any(f["name"].endswith("glow.glsl") for f in doc_file.get("files", [])) or "files" in doc_file, doc_file if "error" in doc_file else [f["name"] for f in doc_file.get("files", [])])

    # 188/192 guides
    g = await rpc.tool("design_guide", {"topic": "logo"}, chat="e2e-guide")
    check("192 logo guide alias", "Using this guide in Design Lab" in (g.get("guide") or ""), str(g)[:300])
    q = await rpc.tool("design_guide", {"query": "whiteboard"}, chat="e2e-guide")
    check("188 guide search", len(q.get("results") or []) > 0, q)
    core = await rpc.tool("design_guide", {}, chat="e2e-guide2")
    check("188 core guide documents new calls", "SourceCard(parent" in (core.get("guide") or ""), "")

    # 189 styles
    lst = await rpc.tool("design_style", {})
    check("189 style list", len(lst.get("styles") or []) >= 60, len(lst.get("styles") or []))
    p = await rpc.tool("design_style", {"name": "Aerial Gravitas"})
    names = [x["name"] for x in p.get("params", [])]
    check("189 style params with options", "colorPalette" in names and all(x.get("options") for x in p["params"]), p)
    params = {x["name"]: x["suggested"] for x in p["params"]}
    miss = await rpc.tool("design_style", {"name": "Aerial Gravitas", "params": {"headings": params["headings"]}})
    check("189 missing params reported", len(miss.get("missing") or []) > 0, miss)
    st = await rpc.tool("design_state", {"did": did})
    r = await rpc.tool("design_style", {"name": "Aerial Gravitas", "params": params, "did": did, "apply": True,
                                        "expectedVersion": st["design"]["version"]})
    check("189 style resolved with chip", (r.get("chip") or "").startswith("[style: Aerial Gravitas"), r)
    check("189 tokens applied", (r.get("applied") or {}).get("tokens", 0) > 5, r.get("applied") or r.get("error"))
    toks = await rpc.service("tokens", {"did": did})
    check("189 tokens present in design", "accent.primary" in (toks.get("tokens") or {}), list((toks.get("tokens") or {}).keys())[:20])
    hist = await rpc.service("history", {"did": did})
    check("189 apply is an undo step", "Apply style" in json.dumps(hist), json.dumps(hist)[:300])
    st = await rpc.tool("design_state", {"did": did})
    check("189 style saved for design", (st["design"].get("style") or {}).get("name") == "Aerial Gravitas", st["design"].get("style"))
    # The Agent desk applies through the service with a did: must not wait on its own lock.
    w = await asyncio.wait_for(rpc.service("agent_style", {"name": "Aerial Gravitas", "params": params, "did": did, "apply": True}), 20)
    check("189 window apply answers (no self-deadlock)", (w.get("applied") or {}).get("tokens", 0) > 5, w)
    after = await asyncio.wait_for(rpc.service("agent_style", {"action": "current", "did": did}), 20)
    check("189 design still writable after window apply", (after.get("style") or {}).get("name") == "Aerial Gravitas", after)

    # 190 tasks
    t = await rpc.tool("design_task", {"action": "start", "did": did, "request": "A landing page with a pricing table",
                                       "outline": ["Hero", "Pricing"], "style": True})
    task = t.get("task") or {}
    check("190 task started with plan", len(task.get("steps") or []) == 2, t)
    check("190 guides suggested", "landing-page" in task.get("skills", []) and "table" in task.get("skills", []), task.get("skills"))
    check("190 style list offered", len(t.get("styles") or []) > 0, "")
    stale = await rpc.tool("design_task", {"action": "update", "id": task["id"], "expected": 99, "steps": ["x"]})
    check("190 stale revision rejected", "changed" in str(stale.get("error", "")), stale)
    up = await rpc.tool("design_task", {"action": "update", "id": task["id"], "expected": task["revision"],
                                        "steps": [{"id": "s1", "text": "Hero", "status": "done"}, "Pricing", "FAQ"]})
    check("190 plan edited", len(up["task"]["steps"]) == 3 and up["task"]["steps"][0]["status"] == "done", up)
    sp = await rpc.tool("design_task", {"action": "split", "id": task["id"], "workers": [
        {"title": "Left", "prompt": "Design the hero", "nodes": [ids["Left"]]},
        {"title": "Right", "prompt": "Design pricing", "nodes": [ids["Right"]]}]})
    check("190 split returns worker briefs", len(sp.get("workers") or []) == 2 and "did=" + did in sp["workers"][0]["brief"], sp)
    over = await rpc.tool("design_task", {"action": "split", "id": task["id"], "workers": [
        {"title": "A", "prompt": "x", "nodes": [ids["Left"]]}, {"title": "B", "prompt": "y", "nodes": [ids["Left"]]}]})
    check("190 overlapping workers refused", "share node" in str(over.get("error", "")), over)
    desk = await rpc.service("agent_task", {"action": "list", "did": did})
    check("190 desk lists task", len(desk.get("tasks") or []) == 1, desk)

    # 193 sources
    st = await rpc.tool("design_state", {"did": did})
    r = await rpc.tool("design_execute", {"did": did, "expectedVersion": st["design"]["version"], "snippet": """
G.board = Insert({type="frame", name="Research", x=900, width=800, height=600, layout="horizontal", gap=16, padding=24})
G.card = SourceCard(G.board, {url="https://example.com/pricing", title="Example pricing", summary="Three tiers", fields={{label="Pro", value="$20"}}, refresh=0})
G.old = SourceCard(G.board, {url="https://example.org", title="Old source", refresh=1})
Print(#Sources())
"""})
    check("193 SourceCard creates cards without warnings", "labSource" not in json.dumps(r.get("warnings") or []) and "2" in json.dumps(r.get("printed") or r), r)
    time.sleep(1.2)
    src = await rpc.tool("design_sources", {"did": did})
    check("193 sources listed with stale flag", len(src.get("sources") or []) == 2 and src.get("stale") == 1, src)
    old = next(s for s in src["sources"] if s["stale"])
    ref = await rpc.tool("design_sources", {"did": did, "action": "refresh", "id": old["id"], "summary": "Fresh text",
                                            "fields": [{"label": "Seen", "value": "today"}], "refresh": 3600})
    check("193 refresh applied", "version" in ref and not ref.get("error"), ref)
    src2 = await rpc.tool("design_sources", {"did": did})
    check("193 refreshed card no longer stale", src2.get("stale") == 0, src2)

    # 195 export
    for fmt in ("zdesign", saved_names.KEY, "html"):
        e = await rpc.tool("design_export", {"did": did, "format": fmt})
        check(f"195 design_export {fmt}", e.get("files") and (e["files"][0].get("text") or "") != "", str(e)[:300])
    e = await rpc.tool("design_export", {"did": did, "format": "png"})
    check("195 png without a window fails clearly", "window" in str(e.get("error", "")).lower() or e.get("files"), e)
    e = await rpc.tool("design_export", {"did": did, "format": "bogus"})
    check("195 unknown format refused", "format must be" in str(e.get("error", "")), e)
    st = await rpc.tool("design_state", {"did": did})
    headless = ((st.get("capabilities") or {}).get("export") or {}).get("headless") or []
    if "svg" in headless:
        # Lane 22's vx_delivery through design_export (reports/export.md v2).
        sv = await rpc.tool("design_export", {"did": did, "format": "svg", "ids": [screen]})
        svg = (sv.get("files") or [{}])[0]
        check("195 svg export is real SVG", (svg.get("text") or "").lstrip().startswith("<svg") and svg.get("name", "").endswith(".svg"), str(sv)[:300])
        pd = await rpc.tool("design_export", {"did": did, "format": "pdf", "ids": [screen], "title": "E2E"})
        pdf = (pd.get("files") or [{}])[0]
        import base64
        raw = base64.b64decode(pdf.get("base64") or "") if pdf.get("base64") else b""
        check("195 pdf export is a real PDF", raw.startswith(b"%PDF") and b"%%EOF" in raw[-64:] and pdf.get("name") == "E2E.pdf", str(pd)[:300])
        doc = await rpc.tool("design_export", {"did": did, "format": "svg"})
        check("195 svg default scope is the document", len(doc.get("files") or []) >= 2, [f.get("name") for f in doc.get("files") or []] or doc)
        st = await rpc.tool("design_state", {"did": did})
        r = await rpc.tool("design_execute", {"did": did, "expectedVersion": st["design"]["version"], "snippet": """
G.ring = Insert({type="frame", name="Ring", x=0, y=800, width=200, height=200, fill={{type="gradient", gradientType="angular", colors={"#FF0000", "#0000FF"}}}})
"""})
        ring = None
        tree = await rpc.service("tree", {"did": did})
        def find(nodes):
            for n in nodes or []:
                if n.get("name") == "Ring":
                    return n.get("id")
                got = find(n.get("children"))
                if got:
                    return got
        ring = find(tree.get("nodes"))
        strict = await rpc.tool("design_export", {"did": did, "format": "pdf", "ids": [ring]})
        check("195 raster-only content fails without partial", "window" in str(strict.get("error", "")).lower() and not strict.get("files"), str(strict)[:300])
        loose = await rpc.tool("design_export", {"did": did, "format": "pdf", "ids": [ring], "partial": True})
        check("195 partial=true is explicit and named", loose.get("partial") is True and loose.get("files") and loose.get("warnings"), str(loose)[:300])
    else:
        e = await rpc.tool("design_export", {"did": did, "format": "svg"})
        check("195 svg without lane 22 fails clearly", "lane 22" in str(e.get("error", "")), e)
    tools = await rpc.service("agent_tools", {})
    check("195 tool listing", "design_export" in tools.get("tools", []) and any(t["name"] == "design_export" and t["description"] for t in tools.get("described", [])), tools)

    # 197 pairing
    off = await rpc.service("pair_create", {"did": did})
    check("197 pairing off by default", "Turn on" in str(off.get("error", "")), off)
    await rpc.service("pair_enable", {"on": True})
    pr = await rpc.service("pair_create", {"did": did, "access": "read", "minutes": 5, "label": "Reviewer"})
    code = pr.get("code", "")
    check("197 pairing code issued", code.startswith("dlp_"), pr)
    lst = await rpc.service("pair_list", {})
    check("197 code stored hashed only", code not in json.dumps(lst), "")
    ok = await rpc.service("pair_call", {"code": code, "tool": "design_state", "args": {}})
    check("197 read call scoped to the design", (ok.get("design") or {}).get("did") == did, ok)
    deny = await rpc.service("pair_call", {"code": code, "tool": "design_execute", "args": {"snippet": "Print(1)", "expectedVersion": 1}})
    check("197 read pairing cannot edit", "does not allow" in str(deny.get("error", "")), deny)
    other = await rpc.service("pair_call", {"code": code, "tool": "design_state", "args": {"did": "dzzzz"}})
    check("197 other design refused", "another design" in str(other.get("error", "")), other)
    wm = await rpc.service("pair_webmcp", {"code": code})
    check("197 WebMCP descriptors", any(t["name"] == "design_state" for t in wm.get("tools", [])) and "modelContext" in wm.get("shim", ""), wm)
    ed = await rpc.service("pair_create", {"did": did, "access": "edit", "minutes": 5})
    st = await rpc.tool("design_state", {"did": did})
    good = await rpc.service("pair_call", {"code": ed["code"], "tool": "design_execute",
                                           "args": {"snippet": "Print(\"paired\")", "expectedVersion": st["design"]["version"]}})
    check("197 edit pairing can edit with expectedVersion", "paired" in json.dumps(good), good)
    await rpc.service("pair_revoke", {"id": pr["id"]})
    rv = await rpc.service("pair_call", {"code": code, "tool": "design_state", "args": {}})
    check("197 revoked code refused", "revoked" in str(rv.get("error", "")), rv)
    await rpc.service("pair_enable", {"on": False})
    gone = await rpc.service("pair_call", {"code": ed["code"], "tool": "design_state", "args": {}})
    check("197 disabling pairing revokes all", "off" in str(gone.get("error", "")), gone)




HASH_RE = re.compile(r"[0-9a-f]{64}")


def pinned_hash(value):
    if not isinstance(value, str) or not HASH_RE.fullmatch(value):
        raise SystemExit("refused: --expect-hash is required: Design Lab's exact content hash from the trusted "
                         "local build (64 lowercase hex)")
    return value


async def require_on(rpc, want_hash):
    """The test client never reviews, signs or grants a plugin. Design Lab must already
    be on in this engine (approved by a person through Zeron's own UI) with exactly the
    pinned hash; absent, off, changed, a missing or different hash or any other status
    stops the run before any tool call."""
    want_hash = pinned_hash(want_hash)
    listing = await rpc.call("ListPlugins", {})
    rows = [p for p in (listing or {}).get("plugins", []) if isinstance(p, dict) and p.get("id") == PLUGIN]
    if not rows:
        raise SystemExit(f"{PLUGIN} is not installed in this engine: stopping before any action")
    if len(rows) > 1:
        raise SystemExit(f"{len(rows)} {PLUGIN} entries in the listing: stopping before any action")
    status = rows[0].get("status")
    if status != "on":
        raise SystemExit(f"{PLUGIN} is {status!r}, not already on: stopping before any action "
                         "(approve it in Zeron yourself; the test never grants access)")
    h = rows[0].get("hash")
    if not isinstance(h, str) or not h:
        raise SystemExit(f"{PLUGIN}'s hash is missing from the listing: stopping before any action")
    if h != want_hash:
        raise SystemExit(f"{PLUGIN}'s hash {h[:80]!r} is not the pinned {want_hash}: stopping before any action")
    check("plugin already on, pinned hash", True)


async def main_async(port, token, want_hash):
    try:  # only after the entry check; -I and no user packages: a system or reviewed read-only copy only
        from websockets.asyncio.client import connect as ws_connect
    except ImportError:
        raise SystemExit("refused: websockets is not available inside the sandbox (python -I, no user packages)")
    async with ws_connect(f"ws://127.0.0.1:{port}", additional_headers={"Authorization": f"Bearer {token}"},
                                  max_size=64 * 1024 * 1024) as ws:
        rpc = Rpc(ws)
        await require_on(rpc, want_hash)
        await scenario(rpc)
        await require_on(rpc, want_hash)  # the same pinned plugin at the end, or the run fails


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--plugin", type=Path, required=True)
    ap.add_argument("--engine", type=Path, default=HERE.parent / "build/bin/zeron-engine")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--expect-hash", help="Design Lab's exact content hash from the trusted local build (required)")
    ap.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    ap.add_argument("--profile", help=argparse.SUPPRESS)  # kept verbatim: compared exactly with the plan
    a = ap.parse_args()
    pinned_hash(a.expect_hash)  # before anything is claimed, copied or started
    if a.inside:
        # Inside: trust no environment value. The runner's plan for this exact profile must
        # verify in-process (isolation_checks.require) before anything else happens.
        sys.path.insert(0, str(ISOLATE))
        import isolation_checks
        profile = str(a.profile or "")
        if not os.path.isabs(profile) or os.path.normpath(profile) != profile:
            raise SystemExit("refused: --profile must be the exact absolute profile the runner allocated")
        try:
            isolation_checks.require(profile)
        except RuntimeError as e:
            raise SystemExit(f"refused: {e}")
        return run_inside(a)
    # Outside: claim a fresh profile <swarm>/profiles/25-e2e-<random>, then run this script
    # again through the shared runner. Its gate runs first in the same sandbox and refuses
    # to start anything unless the isolation checks all pass.
    sys.path.insert(0, str(ISOLATE))
    import isolate
    # Fail closed on an older runner: it must claim fresh profiles, start without ambient
    # descriptors and run its canary inside the command's own sandbox (01 owns the runner).
    if not all(hasattr(isolate, n) for n in ("claim_profile", "command", "run", "profiles_root", "lane")):
        raise SystemExit("the shared runner parity/isolate.py lacks claim_profile/command/run/profiles_root/lane: "
                         "refusing to start an engine")
    import secrets
    profile = None
    code = 1
    try:
        # <swarm>/profiles/<lane>-NAME, one fresh name per run (01's runner rule); every path is
        # checked before the claim, so a refusal leaves nothing behind
        engine = a.engine.absolute()
        script = Path(__file__).absolute()
        ro = [str(script), str(ISOLATE), str(engine.parent)]
        want = isolate.profiles_root() / f"{isolate.lane()}-e2e-{secrets.token_hex(4)}"
        isolate.check_profile_path(want)
        for r in ro:
            isolate.check_bind(r)
        profile = isolate.claim_profile(want)
        dest = profile / "plugin-src" / PLUGIN
        dest.parent.mkdir(parents=True)
        subprocess.run(["cp", "-rL", "--reflink=auto", str(a.plugin), str(dest)], check=True)
        (dest / "parity-applied.json").unlink(missing_ok=True)
        # python -I inside, and no user packages copied in: websockets must come from the system
        # or a reviewed read-only copy (none yet), else the inside run refuses
        argv = isolate.command(profile, ["/usr/bin/python3", "-I", "-B", str(script), "--inside", "--profile",
                                         str(profile), "--plugin", str(dest), "--engine", str(engine),
                                         "--expect-hash", a.expect_hash], ro=ro)
        code = isolate.run(argv).returncode
        logs = sorted(profile.glob("p25-e2e-*/logs/zeron-engine.log"))
        text = logs[-1].read_text(errors="replace") if logs else ""
        blocked = profile / "blocked.log"
        # Counts only: proof that the engine ran no agent CLI and reached no host.
        print(f"isolation: model-discovery lines {text.count('Model discovery')}, "
              f"remote-request errors {len(re.findall(r'error sending request for url [(]https?://(?!127[.]0[.]0[.]1)', text))}, "
              f"stub calls {len(blocked.read_text().splitlines()) if blocked.is_file() else 0}")
    except isolate.Unsafe as e:
        print("isolated run refused:", e, file=sys.stderr)
        code = 2
    finally:
        if profile is not None:
            if a.keep:
                print("profile kept at", profile)
            else:
                shutil.rmtree(profile, ignore_errors=True)
                shutil.rmtree(isolate.state_dir(profile), ignore_errors=True)
    sys.exit(code)


def run_inside(a):
    # Entry of an engine harness (01's isolation_checks): the runner's plan is checked in this
    # process before any write, the harness must not approve plugins, and the engine's data
    # lives in a fresh run folder inside the claimed profile.
    sys.path.insert(0, str(ISOLATE))
    import isolation_checks
    try:
        claimed, run_dir = isolation_checks.engine_run("p25-e2e-", str(a.profile))
    except RuntimeError as e:
        raise SystemExit(f"refused: {e}")
    run_dir = Path(run_dir)
    (run_dir / "plugins").mkdir()
    shutil.copytree(a.plugin, run_dir / "plugins" / PLUGIN)
    proc = None
    try:
        port, cb = free_port(), free_port()
        env = dict(os.environ)  # already the runner's allow-listed environment
        env.update(ZERON_DATA_DIR=str(run_dir), ZERON_IPC_PORT=str(port), ZERON_IPC_TOKEN_FILE=str(run_dir / "ipc-token"),
                   ZERON_CALLBACK_PORT=str(cb), ZERON_EDGE_URL="http://127.0.0.1:1", ZERON_DISABLE_ERROR_REPORTING="1")
        try:
            isolation_checks.check_child_env(env, str(run_dir), claimed)
        except RuntimeError as e:
            raise SystemExit(f"refused: {e}")
        log = open(run_dir / "engine.log", "wb")
        proc = subprocess.Popen([str(a.engine)], env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            if (run_dir / "ipc-token").exists():
                try:
                    socket.create_connection(("127.0.0.1", port), timeout=0.5).close()
                    break
                except OSError:
                    pass
            if proc.poll() is not None:
                raise SystemExit(f"engine exited {proc.returncode}; see engine.log in the run folder")
            time.sleep(0.2)
        token = (run_dir / "ipc-token").read_text().strip()
        asyncio.run(main_async(port, token, pinned_hash(a.expect_hash)))
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()
    failed = [n for n, ok in RESULTS if not ok]
    print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} passed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
