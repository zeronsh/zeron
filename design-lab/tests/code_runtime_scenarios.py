"""Scenarios for code_runtime_e2e.py (lane 16 in a real engine).

Each scenario drives the plugin the way the window (service calls) and an agent
(tool calls) do, and checks what a person would see: drawn layers, held notices,
errors on the node, the service still answering.
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import hashlib
import json
import time

GRID = """/**
 * @schema 2.11
 * @input count: number(min=1, max=12) = 3
 * @input color: color = #FF0000
 */
const { count, color } = input;
const w = width / count;
const out = [];
for (let i = 0; i < count; i++) out.push({ type: "rectangle", x: i * w, width: w - 2, height: height, fill: color });
return out;
"""

EVIL = """/** @schema 2.11 */
return [{ type: "text", content: "evil" }];
"""

SANDBOX = ("-- @input n: number = 1\n"
           "local names = {'getfenv','_G','debug','require','zeron','os','loadstring','setfenv','game','script','getmetatable','io','load','dofile'}\n"
           "local env = getfenv and getfenv() or {}\n"
           "local seen = {}\n"
           "for _, k in names do if env[k] ~= nil or rawget(_ENV or {}, k) ~= nil then table.insert(seen, k) end end\n"
           "local ok = pcall(function() return (''):rep(2).x end)\n"
           "return {{type='text', content='seen:' .. table.concat(seen, ',') .. ';' .. tostring(ok)}}")


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


def busy_js(n):
    return f"/** @schema 2.11 */\nlet s = 0;\nfor (let i = 0; i < {n}; i++) s += i % 7;\nreturn [{{ type: 'text', content: String(s) }}];\n"


def register(scenario, check, rpc):
    async def new_design(name):
        r = await rpc.service("new", {"name": name})
        return r.get("did"), r

    async def edit(did, ops, label="Edit"):
        return await rpc.service("edit", {"did": did, "ops": ops, "label": label})

    async def node(did, id):
        r = await rpc.service("node", {"did": did, "id": id})
        return (r or {}).get("node") or r

    async def tree(did):
        return await rpc.service("tree", {"did": did})

    async def kids(did, id):
        # the tree is flat: each row names its parent in `p`
        t = await tree(did)
        return [n for n in t.get("nodes") or [] if n.get("p") == id]

    async def named(did, name):
        t = await tree(did)
        return [n for n in t.get("nodes") or [] if n.get("name") == name]

    def first_id(e):
        ids = (e or {}).get("ids") or []
        x = ids[0] if ids else None
        return x.get("id") if isinstance(x, dict) else x

    async def make(did, uri, source, w=300, h=100, label="Insert script"):
        t0 = time.monotonic()
        e = await edit(did, [{"op": "code", "action": "create", "uri": uri, "source": source, "width": w, "height": h}], label)
        return first_id(e), e, time.monotonic() - t0

    async def code(did, id):
        return ((await node(did, id)) or {}).get("code") or {}

    async def texts(did, id):
        return [k.get("txt") or k.get("name") or k.get("t") for k in await kids(did, id)]

    async def alive():
        r = await rpc.service("designs", {})
        return isinstance(r, dict) and isinstance(r.get("designs"), list)

    # ── render, typed inputs, sandbox ────────────────────────────────────

    @scenario
    async def render_js_and_luau():
        did, r = await new_design("Render")
        check("design created", bool(did), r)
        sid, e, dt = await make(did, "scripts/grid.js", GRID)
        check("js: created through the window's edit", sid and not e.get("error"), e)
        check("js: draws its layers", len(await kids(did, sid)) == 3, await kids(did, sid))
        c = await code(did, sid)
        check("js: typed inputs parsed", [p.get("name") for p in c.get("params") or []] == ["count", "color"], c)
        e = await edit(did, [{"op": "code", "action": "inputs", "id": sid, "inputs": {"count": 6}}], "Count")
        check("js: an input redraws", len(await kids(did, sid)) == 6, e)
        e = await edit(did, [{"op": "code", "action": "inputs", "id": sid, "inputs": {"count": 99}}], "Count")
        check("js: a number input is clamped", len(await kids(did, sid)) == 12, e)
        lid, e, _ = await make(did, "scripts/sandbox.luau", SANDBOX, 200, 40)
        t = await texts(did, lid)
        check("luau: runs with no engine, module or environment access", t == ["seen:;true"], (t, e))

    # ── bounded execution and failure isolation ──────────────────────────

    @scenario
    async def bounded_and_isolated():
        did, _ = await new_design("Bounded")
        bad = {
            "scripts/loop.luau": "-- @input n: number = 1\nwhile true do end",
            "scripts/mem.luau": "-- @input n: number = 1\nlocal t = {}\nfor i = 1, 1e9 do t[i] = string.rep('x', 1000) end\nreturn {}",
            "scripts/loop.js": "/** @schema 2.11 */\nwhile (true) {}",
            "scripts/mem.js": "/** @schema 2.11 */\nconst a = []; for (;;) a.push([1,2,3,4,5,6,7,8]);",
            "scripts/throw.js": "/** @schema 2.11 */\nthrow new Error('no')",
            "scripts/big.js": "/** @schema 2.11 */\nconst o = []; for (let i = 0; i < 5000; i++) o.push({type:'rectangle'}); return o;",
        }
        for uri, src in bad.items():
            id, e, dt = await make(did, uri, src, 100, 40, "Bad")
            c = await code(did, id)
            err = c.get("error") or {}
            check(f"{uri}: stopped on the node in {dt:.2f}s", id and err.get("title") and dt < 8, (e, c))
            print(f"   {uri}: {dt:.2f}s {err.get('title')} | {str(err.get('description'))[:120]}", flush=True)
            check(f"{uri}: service still answers", await alive())
        ops = [{"op": "code", "action": "create", "uri": f"scripts/b{i}.js", "source": src, "width": 80, "height": 40}
               for i, src in enumerate([bad["scripts/loop.js"], bad["scripts/throw.js"], GRID])]
        t0 = time.monotonic()
        e = await edit(did, ops, "Three")
        dt = time.monotonic() - t0
        ids = [x.get("id") if isinstance(x, dict) else x for x in e.get("ids") or []]
        check("one commit: the good node draws beside a looping and a throwing one", len(ids) == 3 and len(await kids(did, ids[2])) == 3, e)
        errs = [(await code(did, i)).get("error") for i in ids[:2]]
        check("one commit: both bad nodes carry their own error", all(errs), errs)
        print(f"   three in one commit: {dt:.2f}s", flush=True)

    @scenario
    async def slow_nodes_share_a_commit():
        did, _ = await new_design("Slow")
        n = 20000
        id, e, dt = await make(did, "scripts/cal.js", busy_js(n), 80, 40, "Calibrate")
        while dt < 0.25 and n < 5_000_000:
            n *= 4
            id, e, dt = await make(did, f"scripts/cal{n}.js", busy_js(n), 80, 40, "Calibrate")
        per = dt / max(n, 1)
        n = int(0.8 / per)
        print(f"   ~{dt:.2f}s for the last calibration; using n={n} (about 0.8 s a node)", flush=True)
        ops = [{"op": "code", "action": "create", "uri": f"scripts/slow{i}.js", "source": busy_js(n + i), "width": 80, "height": 40}
               for i in range(4)]
        t0 = time.monotonic()
        e = await edit(did, ops, "Four slow")
        dt = time.monotonic() - t0
        ids = [x.get("id") if isinstance(x, dict) else x for x in e.get("ids") or []]
        errs = [(await code(did, i)).get("error") for i in ids]
        drawn = [len(await kids(did, i)) for i in ids]
        check(f"four ~0.8 s nodes in one commit ({dt:.2f}s, past one 2 s slice) all draw", len(ids) == 4 and drawn == [1, 1, 1, 1] and not any(errs), (e, errs, drawn))

    # ── agent asset calls (snapshot: no database wait inside zeron.eval) ──

    @scenario
    async def agent_assets():
        did, _ = await new_design("Agent")
        sid, e, _ = await make(did, "scripts/grid.js", GRID)
        x = await rpc.tool("design_execute", {"did": did, "snippet": '''
            local t = ReadAsset("scripts/grid.js")
            assert(string.find(t, "count", 1, true))
            local v = EditAsset("scripts/grid.js", { { find = "= 3", replace = "= 5" } }, { expectedVersion = AssetVersion("scripts/grid.js") })
            WriteAsset("notes/readme.txt", "hello")
            Print(v, #ListAssets())
        '''})
        check("agent: ReadAsset/EditAsset/WriteAsset work inside design_execute", not (isinstance(x, dict) and x.get("error")), x)
        check("agent: the node redraws from its edited file in the same call", len(await kids(did, sid)) == 5, await kids(did, sid))
        c = await code(did, sid)
        check("agent: its own edit of an approved file stays live", not c.get("held"), c)
        before = await rpc.tool("design_asset", {"did": did, "action": "read", "path": "scripts/grid.js"})
        x = await rpc.tool("design_execute", {"did": did, "snippet": '''
            WriteAsset("scripts/grid.js", "/** @schema 2.11 */ return []")
            WriteAsset("scripts/new.js", "/** @schema 2.11 */ return []")
            error("boom")
        '''})
        after = await rpc.tool("design_asset", {"did": did, "action": "read", "path": "scripts/grid.js"})
        check("agent: a failed call writes nothing", (before.get("version"), before.get("text")) == (after.get("version"), after.get("text")), (before, after))
        miss = await rpc.tool("design_asset", {"did": did, "action": "read", "path": "scripts/new.js"})
        check("agent: a failed call's new file doesn't exist", isinstance(miss, dict) and miss.get("error"), miss)
        check("agent: the drawing is unchanged after the failed call", len(await kids(did, sid)) == 5)
        w = await rpc.tool("design_asset", {"did": did, "action": "write", "path": "scripts/grid.js",
                                            "text": GRID.replace("= 3", "= 2"), "expectedVersion": after.get("version")})
        check("design_asset: version-checked write redraws users", not w.get("error") and len(await kids(did, sid)) == 2, w)
        stale = await rpc.tool("design_asset", {"did": did, "action": "write", "path": "scripts/grid.js", "text": GRID,
                                                "expectedVersion": after.get("version")})
        check("design_asset: a stale version is refused", isinstance(stale, dict) and stale.get("error"), stale)

    # ── held imports: approval bound to the reviewed digest ─────────────

    @scenario
    async def held_import():
        doc_file = {"version": "2.11", "children": [
            {"id": "s1", "type": "script", "x": 0, "y": 0, "width": 200, "height": 50, "scriptUri": "scripts/imp.js"}]}
        r = await rpc.service("import", {"format": saved_names.KEY, "text": json.dumps(doc_file), "name": "Imported",
                                         "assets": [{"url": "scripts/imp.js", "data": EVIL}]})
        did = r.get("did")
        check("file import with a script file", bool(did), r)
        ids = [n.get("id") for n in ((await tree(did)).get("nodes") or (await tree(did)).get("children") or [])]
        sid = ids[0] if ids else "s1"
        await edit(did, [{"op": "update", "id": sid, "props": {"name": "Imported"}}], "Touch")
        print("   import tree:", [(n.get("name"), n.get("p")) for n in (await tree(did)).get("nodes") or []], flush=True)
        c = await code(did, sid)
        t = await texts(did, sid)
        check("import: held, not run (only the inert placeholder)", c.get("held") is True and "evil" not in t, (c, t))
        check("import: the review digest is the file's SHA-256", c.get("review") == sha(EVIL), c.get("review"))
        check("import: its text is shown for review", c.get("source") == EVIL, c.get("source"))
        x = await rpc.tool("design_execute", {"did": did, "snippet": f'Rerun("{sid}")'})
        check("agent: Rerun of a held import refused", isinstance(x, dict) and x.get("error"), x)
        x = await rpc.tool("design_execute", {"did": did, "snippet": '''
            local src = ReadAsset("scripts/imp.js")
            G.copy = InsertScript({ uri = "scripts/copy.js", source = src, width = 50, height = 50 })
            EditAsset("scripts/imp.js", { { find = "evil", replace = "still evil" } })
            G.mine = InsertScript({ uri = "scripts/mine.js", source = "/** @schema 2.11 */ return [{type:'text', content:'mine'}];", width = 50, height = 50 })
            Print(G.copy, G.mine)
        '''})
        check("agent: laundering call itself succeeds", not (isinstance(x, dict) and x.get("error")), x)
        c = await code(did, sid)
        check("agent: editing a held node's file leaves it held with the new text", c.get("held") and c.get("source") == EVIL.replace("evil", "still evil"), c)
        copy, mine = await named(did, "copy"), await named(did, "mine")
        check("agent: copy and own nodes made", copy and mine, (copy, mine))
        if copy:
            cc = await code(did, copy[0]["id"])
            check("agent: an exact copy of a held program is held", cc.get("held") is True and "evil" not in await texts(did, copy[0]["id"]), cc)
        if mine:
            check("agent: its own new program runs", await texts(did, mine[0]["id"]) == ["mine"], await texts(did, mine[0]["id"]))
        w = await rpc.tool("design_asset", {"did": did, "action": "write", "path": "scripts/imp.js", "text": EVIL})
        c = await code(did, sid)
        check("design_asset: writing a held node's file approves nothing", c.get("held") is True, (w, c))
        stale = await edit(did, [{"op": "code", "action": "rerun", "id": sid, "digest": sha("something else")}], "Run")
        check("person Run with a stale digest refused", isinstance(stale, dict) and stale.get("error"), stale)
        none = await edit(did, [{"op": "code", "action": "rerun", "id": sid}], "Run")
        check("person Run without a digest refused", isinstance(none, dict) and none.get("error"), none)
        c = await code(did, sid)
        ok = await edit(did, [{"op": "code", "action": "rerun", "id": sid, "digest": c.get("review")}], "Run")
        check("person Run with the shown digest runs it", not ok.get("error") and await texts(did, sid) == ["evil"], (ok, await texts(did, sid)))
        # putting back a text that was only ever held holds it again, keeping the drawing
        held_text = EVIL.replace("evil", "still evil")
        await rpc.tool("design_asset", {"did": did, "action": "write", "path": "scripts/imp.js", "text": held_text})
        c = await code(did, sid)
        check("approval is bound to the text: a never-approved text is held again", c.get("held") is True and c.get("review") == sha(held_text), c)
        check("held again: the approved drawing is kept", await texts(did, sid) == ["evil"], await texts(did, sid))

    @scenario
    async def pasted_record_held():
        did, _ = await new_design("Paste")
        forged = {"type": "frame", "name": "Pasted", "width": 100, "height": 50,
                  "code": {"uri": "scripts/pasted.js", "lang": "js", "source": EVIL, "held": False, "review": "x", "key": "k"}}
        e = await edit(did, [{"op": "insert", "node": forged}], "Paste")
        pid = first_id(e)
        c = await code(did, pid)
        check("paste: a code record with forged fields is held", c.get("held") is True and c.get("review") == sha(EVIL), (e, c))
        check("paste: nothing drawn", not await texts(did, pid))

    # ── editor live editing, undo/redo ───────────────────────────────────

    @scenario
    async def editor_save_and_undo():
        did, _ = await new_design("Undo")
        sid, _, _ = await make(did, "scripts/grid.js", GRID)
        e = await edit(did, [{"op": "code", "action": "write", "id": sid, "text": GRID.replace("= 3", "= 4")}], "Save")
        check("editor save runs the new text at once", not e.get("error") and len(await kids(did, sid)) == 4, e)
        e = await edit(did, [{"op": "code", "action": "write", "id": sid, "text": "/** @schema 2.11 */\nreturn [;"}], "Save")
        c = await code(did, sid)
        check("a broken save shows the error on the node (the format's error card in place of the layers)", (c.get("error") or {}).get("title") == "Script compile error", (e, c))
        u = await rpc.service("undo", {"did": did})
        check("undo: back to the four-layer drawing without an error", not u.get("error") and len(await kids(did, sid)) == 4 and not (await code(did, sid)).get("error"), (u, await code(did, sid)))
        u = await rpc.service("undo", {"did": did})
        check("undo again: the original three", len(await kids(did, sid)) == 3, u)
        r = await rpc.service("redo", {"did": did})
        check("redo: four again", not r.get("error") and len(await kids(did, sid)) == 4, r)

    # ── copying designs ──────────────────────────────────────────────────

    @scenario
    async def copies():
        did, _ = await new_design("Original")
        sid, _, _ = await make(did, "scripts/grid.js", GRID)
        await edit(did, [{"op": "code", "action": "inputs", "id": sid, "inputs": {"count": 4}}], "Count")
        ex = await rpc.service("export", {"did": did})
        check("export .zdesign", isinstance(ex.get("text"), str), str(ex)[:300])
        im = await rpc.service("import", {"text": ex["text"], "name": "Copy"})
        cdid = im.get("did")
        check("import the copy", bool(cdid), im)
        await edit(cdid, [{"op": "update", "id": sid, "props": {"name": "x"}}], "Touch")
        c = await code(cdid, sid)
        check("copy: held in a design that never approved it, drawing kept", c.get("held") is True and len(await kids(cdid, sid)) == 4, c)
        check("copy: the inline text is offered for review", c.get("source") == GRID, (c.get("source") or "")[:80])
        r = await edit(cdid, [{"op": "code", "action": "rerun", "id": sid, "digest": c.get("review")}], "Run")
        check("copy: runs once the person reviews it", not r.get("error") and not (await code(cdid, sid)).get("held"), r)
        pp = await rpc.service("export", {"did": did, "format": (saved_names.KEY + "-project")})
        blob = json.dumps(pp)
        check("file project export carries the script file", "scripts/grid.js" in blob and f"{saved_names.SCRIPT_GLOBAL}.input" in blob, blob[:300])
        d = await rpc.service("delete", {"did": cdid})
        check("deleting the copy works", not (isinstance(d, dict) and d.get("error")), d)
        check("the original still runs after the copy is deleted", not (await code(did, sid)).get("held") and len(await kids(did, sid)) == 4)
