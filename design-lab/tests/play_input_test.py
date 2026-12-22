"""play_input_patch.integrate on a scratch copy of the assembled plugin.

    python3 -B design-lab/tests/play_input_test.py

Copies design-lab/build/design-lab (the assembled plugin, play_fast and the
other patches in) to a scratch dir under $DEVTMP, applies play_input, then:

  * static: the anchors are replaced, a second application is refused, and
    on_move / on_press no longer call Proto.hit or Proto.reactions_at;
  * behaviour: the old and the new on_move, on_press and triggers_move are
    cut out of the two files and run side by side in luau, each with the
    same stubs, on random trees (scrolling, sticky and fixed layers,
    hidden, clipping, transformed items, drivers, every trigger kind, live
    and broken reactions): every cursor change, set_hover, fire and hold
    must match, and the new on_move must walk the tree (Proto.deepest)
    once when no trigger runs; a trigger that changes what is shown makes
    the new code look again, as the old one did;
  * when luau-analyze is on PATH, it reports nothing new in tab/play.

Also checks the patch on pinned Vu's tab/play.luau after play_fast alone.
"""

import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
import play_fast
import play_input_patch as P
from build import VU, patch

ASSEMBLED = HERE / "build/design-lab"
VU_SRC = HERE / "build/vu"


def cut(text, start, end):
    i = text.index(start)
    j = text.index(end, i + len(start))
    return text[i:j]


def long_string(s):
    level = 1
    while ("]" + "=" * level + "]") in s:
        level += 1
    eq = "=" * level
    return f"[{eq}[\n{s}]{eq}]"


def analyze(root):
    exe = shutil.which("luau-analyze")
    if not exe:
        return None
    r = subprocess.run([exe, "tab/play.luau"], check=False, capture_output=True, text=True, cwd=root)
    # Only tab/play's headline reports: the type dumps under them (and other
    # modules' reports) come out in a different order from run to run.
    return sorted(
        re.sub(r"\d+", "N", m.group(1))[:160]
        for m in re.finditer(r"tab/play\.luau\([\d,]+\): (\w+: [^\n]*)", r.stdout + r.stderr)
    )


def pieces(text, new):
    out = {
        "plan_of": cut(text, "\tlocal function plan_of(", "\tlocal function pos_of("),
        "pos_of": cut(text, "\tlocal function pos_of(", "\tlocal function room_of("),
        "shift_of": cut(text, "\tlocal function shift_of(", "\t-- A glide in progress"),
        "on_move": cut(text, "\tlocal function on_move(e: any)", "\t-- (F4-int)"),
        "on_press": cut(text, "\tlocal function on_press(e: any)", "\tlocal function on_release(e: any)"),
    }
    start = "\t-- (design-lab play_input: one hit" if new else "\tlocal function triggers_move("
    out["triggers"] = cut(text, start, "\t-- A Screen shows")
    return out


HARNESS = r"""
--!nonstrict
local PROTO_SRC, SCROLL_SRC = __PROTO__, __SCROLL__

-- Draw: only what Proto.deepest needs; an item's xf is its affine map.
local Draw = {}
function Draw.local_map(it) return it.xf end
function Draw.invert(m)
	local det = m[1] * m[4] - m[2] * m[3]
	local a, b, c, d = m[4] / det, -m[2] / det, -m[3] / det, m[1] / det
	return { a, b, c, d, -(a * m[5] + c * m[6]), -(b * m[5] + d * m[6]) }
end
function Draw.apply(m, x, y) return m[1] * x + m[3] * y + m[5], m[2] * x + m[4] * y + m[6] end

local Proto = (loadstring(PROTO_SRC, "proto") :: any)(Draw)
local Scroll = (loadstring(SCROLL_SRC, "scroll") :: any)()
local deepest = Proto.deepest
local walks = 0
Proto.deepest = function(...)
	walks += 1
	return deepest(...)
end

local function factory(world, log)
    local dev = {}
	local slot_data = world.slot_data
	local under = {}
	local last_pt = { -1e9, -1e9 }
	local held = nil
	local busy = false
	local pressed = nil
	local DRAG_PT = 4
	local cursor_v = "default"
	local cursor = {
		peek = function() return cursor_v end,
		set = function(_, v) cursor_v = v; table.insert(log, "cursor:" .. v) end,
	}
	local current = { peek = function() return world.key end }
	local function hover_left() end
	local function fire(l, ms, still)
		table.insert(log, "fire:" .. l.id .. ":" .. l.a.on)
		if world.on_fire then world.on_fire(l) end
	end
	local function hold(kind, l, key)
		table.insert(log, "hold:" .. kind .. ":" .. l.id)
	end
	local function set_hover(key, d)
		table.insert(log, "hover:" .. tostring(key) .. ":" .. (if d then d.id else "-"))
	end
	local function drag_scroll() return false end
	local function drag_smart() return nil end
	local function run(l) table.insert(log, "run:" .. l.id) end
	local function to_screen(lx, ly) return world.key, lx, ly end
	local function change_waits() return false end
	local function hold_input() end
	local function stop_glides() end
__PIECES__
	return {
		on_move = on_move,
		on_press = on_press,
		release = function() pressed = nil end,
		pressed = function() return pressed end,
	}
end

-- A random Screen in pre-order: box, parent, subtree size, layers.
-- (plain Luau has no Random: a small LCG keeps runs repeatable)
local function rand_new(seed)
	local s = seed % 2147483647
	local o = {}
	function o:NextNumber()
		s = (s * 48271) % 2147483647
		return s / 2147483647
	end
	function o:NextInteger(a, b)
		return a + math.floor(self:NextNumber() * (b - a + 1))
	end
	return o
end
local rng = rand_new(__SEED__)
local ONS = { "click", "click", "hover", "mouseEnter", "mouseLeave", "press", "mouseDown", "mouseUp", "drag", "afterDelay", "key" }
local serial = 0
local function tree(count, maxdepth)
	serial += 1
	local nodes = {}
	local function add(parent, depth, x, y, w, h)
		local i = #nodes + 1
		local it: any = { id = `s{serial}n{i}`, name = `n{i}`, box = { x = x, y = y, w = w, h = h }, p = parent and parent.id }
		nodes[i] = it
		if i > 1 then
			local r = rng:NextNumber()
			if r < 0.04 then it.hidden = true end
			if rng:NextNumber() < 0.15 then it.clip = true end
			if rng:NextNumber() < 0.12 then it.ovf = "vertical" end
			local s = rng:NextNumber()
			if s < 0.06 then it.scr = "sticky" elseif s < 0.12 then it.scr = "fixed" end
			if rng:NextNumber() < 0.1 then
				local a = math.rad(rng:NextInteger(-40, 40))
				local c, sn = math.cos(a), math.sin(a)
				it.xf = { c, sn, -sn, c, x, y }
			end
			if rng:NextNumber() < 0.45 then
				it.ia = {}
				for _ = 1, rng:NextInteger(1, 3) do
					local a: any = { on = ONS[rng:NextInteger(1, #ONS)] }
					local k = rng:NextNumber()
					if k < 0.7 then a.go = "x" elseif k < 0.8 then a.go = "x"; a.broken = true elseif k < 0.9 then a.acts = {} else a.acts = { { k = "back" } } end
					if rng:NextNumber() < 0.3 then a.ms = 0 end
					table.insert(it.ia, a)
				end
			end
			if rng:NextNumber() < 0.15 then
				it.st = { { of = it.id, s = if rng:NextNumber() < 0.5 then "hover" else "press", sc = 1.05 } }
			end
		end
		if depth < (maxdepth or 5) and #nodes < count then
			for _ = 1, rng:NextInteger(0, if maxdepth then 6 else 4) do
				if #nodes >= count then break end
				local cw, ch = rng:NextNumber() * w, rng:NextNumber() * h
				local cx = x + rng:NextNumber() * (w - cw * 0.5)
				local cy = y + rng:NextNumber() * (h - ch * 0.5) + (if it.ovf then rng:NextNumber() * h else 0)
				add(it, depth + 1, cx, cy, math.max(cw, 1), math.max(ch, 1))
			end
		end
		it.n = #nodes - i
	end
	add(nil, 0, 0, 0, 400, 300)
	return { id = `root{serial}`, nodes = nodes }
end

local function sig(v) return { peek = function() return v end } end
local function world_of(count, maxdepth)
	local root = tree(count, maxdepth)
	local sd = { root = root, drivers = {}, pos = {} }
	local plan = Scroll.plan(root, Proto.of_root(root).drivers)
	for _, s in plan.scrollers do
		if rng:NextNumber() < 0.7 then
			sd.pos[s] = { x = sig(0), y = sig(rng:NextNumber() * 200) }
		end
	end
	for _, d in Proto.of_root(root).drivers do
		sd.drivers[d.id] = {
			hover = { set = function() end }, press = { set = function() end }, scale = { set = function() end },
		}
	end
	return { key = "k1", slot_data = { k1 = sd } }
end

local function same(a, b, what)
	if #a ~= #b then
		error(`{what}: {#a} vs {#b} events\nold: {table.concat(a, " ")}\nnew: {table.concat(b, " ")}`)
	end
	for i = 1, #a do
		if a[i] ~= b[i] then
			error(`{what}: event {i}: {a[i]} vs {b[i]}\nold: {table.concat(a, " ")}\nnew: {table.concat(b, " ")}`)
		end
	end
end

local checked, events, nontrivial = 0, 0, 0
local walks_old, walks_new, moves_quiet = 0, 0, 0
for t = 1, 300 do
	local world = world_of(rng:NextInteger(5, 80))
	local lo, ln = {}, {}
	local old, new = OLD(world, lo), NEW(world, ln)
	for step = 1, 40 do
		local e = { local_x = rng:NextNumber() * 460 - 30, local_y = rng:NextNumber() * 620 - 30 }
		local kind = rng:NextNumber()
		local before_o, before_n = #lo, #ln
		if kind < 0.85 then
			local w0 = walks
			old.on_move(e)
			local w1 = walks
			new.on_move(e)
			local w2 = walks
			walks_old += w1 - w0
			walks_new += w2 - w1
			local fired = false
			for i = before_n + 1, #ln do
				if string.find(ln[i], "^fire") or string.find(ln[i], "^hold") then fired = true end
			end
			if not fired then
				moves_quiet += 1
				assert(w2 - w1 == 1, `new on_move walked {w2 - w1} times`)
			end
		elseif kind < 0.95 then
			old.on_press(e)
			local w1 = walks
			new.on_press(e)
			assert(walks - w1 == 1, "new on_press walked more than once")
			local po, pn = old.pressed(), new.pressed()
			assert((po == nil) == (pn == nil), "pressed differs")
			if po then
				assert((po.link and po.link.id) == (pn.link and pn.link.id), "pressed.link differs")
				assert((po.link and po.link.a) == (pn.link and pn.link.a), "pressed.link.a differs")
				assert(po.d == pn.d, "pressed.d differs")
				assert(po.drag == pn.drag or (po.drag and pn.drag and po.drag.a == pn.drag.a and po.drag.i == pn.drag.i), "pressed.drag differs")
				assert(po.acted == pn.acted, "pressed.acted differs")
			end
		else
			old.release()
			new.release()
		end
		same(lo, ln, `tree {t} step {step}`)
		checked += 1
		if #lo > before_o then nontrivial += 1 end
	end
	events += #lo
end

-- A mouseEnter that changes the Screen (its root) while the pointer moves:
-- the hit after it is taken on the new root, as before.
for t = 1, 60 do
	local world = world_of(40)
	local other = world_of(40).slot_data.k1
	local lo, ln = {}, {}
	local swapped = { o = false, n = false }
	local which = "o"
	world.on_fire = function(l)
		if l.a.on == "mouseEnter" and not swapped[which] then
			swapped[which] = true
			world.slot_data.k1 = other
		end
	end
	local base = world.slot_data.k1
	local old = OLD(world, lo)
	local new = NEW(world, ln)
	for step = 1, 40 do
		local e = { local_x = rng:NextNumber() * 400, local_y = rng:NextNumber() * 300 }
		local was = world.slot_data.k1
		which = "o"
		old.on_move(e)
		local after_o = world.slot_data.k1
		world.slot_data.k1 = was
		which = "n"
		new.on_move(e)
		assert(world.slot_data.k1 == after_o, "screen swap differs")
		same(lo, ln, `swap {t} step {step}`)
	end
	local _ = base
end

-- Speed: one big Screen, the same moves through both.
local big = world_of(3000, 9)
local n_big = #big.slot_data.k1.root.nodes
local function bench(make)
	local log = {}
	local h = make(big, log)
	local r = rand_new(7)
	local w0 = walks
	local t0 = os.clock()
	for _ = 1, 3000 do
		h.on_move({ local_x = r:NextNumber() * 400, local_y = r:NextNumber() * 300 })
		if #log > 64 then table.clear(log) end
	end
	return (os.clock() - t0) / 3000 * 1e6, (walks - w0) / 3000
end
local us_o, w_o = bench(OLD)
local us_n, w_n = bench(NEW)
print(string.format("ok %d steps (%d with events, %d events); quiet moves %d: walks old %.2f new %.2f per move", checked, nontrivial, events, moves_quiet, walks_old / math.max(1, checked), walks_new / math.max(1, checked)))
print(string.format("bench %d nodes: on_move old %.1f us (%.2f walks) new %.1f us (%.2f walks), %.2fx", n_big, us_o, w_o, us_n, w_n, us_o / us_n))
"""


def harness(old, new, proto, scroll, seed=20261213):
    def body(p):
        return "\n".join(p[k] for k in ("plan_of", "pos_of", "shift_of", "triggers", "on_move", "on_press"))

    src = HARNESS.replace("__PROTO__", long_string(proto)).replace("__SCROLL__", long_string(scroll))
    src = src.replace("__SEED__", str(seed))
    # Two factories: the same stubs, each with its own play.luau pieces.
    fac = cut(src, "local function factory(world, log)", "-- A random Screen")
    src = src.replace(fac, "")
    one = lambda name, p: fac.replace("local function factory(world, log)", f"local function {name}(world, log)").replace("__PIECES__", body(p))
    src = src.replace("-- A random Screen", one("OLD", old) + "\n" + one("NEW", new) + "\n-- A random Screen", 1)
    return src


def run_behaviour(d, before_text, after_text, root):
    exe = shutil.which("luau")
    if not exe:
        print("skip behaviour: luau not on PATH")
        return
    proto = (root / "tab/proto.luau").read_text()
    assert proto.count('require("./draw")') == 1
    proto = proto.replace('require("./draw")', "(...)")
    scroll = (root / "tab/scroll.luau").read_text()
    assert "require(" not in scroll
    script = d / "play_input_harness.luau"
    script.write_text(harness(pieces(before_text, False), pieces(after_text, True), proto, scroll))
    r = subprocess.run([exe, str(script)], capture_output=True, text=True, timeout=300)
    sys.stdout.write(r.stdout)
    if r.returncode != 0:
        sys.stderr.write(r.stderr)
        raise SystemExit("behaviour check failed")


def static_checks(text):
    assert P.MARK in text
    assert "0.002" not in text and "local OV_SPARE = 0\n" in text
    mv = cut(text, "\tlocal function on_move(e: any)", "\t-- (F4-int)")
    pr = cut(text, "\tlocal function on_press(e: any)", "\tlocal function on_release(e: any)")
    tm = cut(text, "\tlocal function triggers_move(", "\t-- A Screen shows")
    for name, body in (("on_move", mv), ("on_press", pr), ("triggers_move", tm)):
        assert "Proto.hit(" not in body, f"{name} still calls Proto.hit"
        assert "Proto.reactions_at(" not in body, f"{name} still calls Proto.reactions_at"
    assert text.count("function dev.scan_at(") == 1


def main():
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    d = Path(tempfile.mkdtemp(prefix="play-input-", dir=base))
    try:
        # 1. Pinned Vu + play_fast alone: the anchors are there.
        if (VU_SRC / ".git").exists() or VU_SRC.exists():
            vroot = d / "vu"
            (vroot / "tab").mkdir(parents=True)
            (vroot / "tab/play.luau").write_bytes(
                subprocess.check_output(["git", "-C", VU_SRC, "show", VU + ":tab/play.luau"])
            )
            try:
                P.integrate(vroot, patch)
                raise SystemExit("play_input applied before play_fast")
            except ValueError:
                pass
            play_fast.integrate(vroot, patch)
            pinned = (vroot / "tab/play.luau").read_text()
            P.integrate(vroot, patch)
            static_checks((vroot / "tab/play.luau").read_text())
            print("ok pinned Vu + play_fast")

        # 2. The assembled plugin (every other patch in).
        if not (ASSEMBLED / "tab/play.luau").exists():
            print("skip assembled: build/design-lab missing (run build.py)")
            return
        root = d / "design"
        shutil.copytree(ASSEMBLED, root)
        play = root / "tab/play.luau"
        before_text = play.read_text()
        if P.MARK in before_text:
            expected = before_text
            before_text = pinned
            play.write_text(before_text)
        else:
            expected = None
        before = analyze(root)
        P.integrate(root, patch)
        after_text = play.read_text()
        if expected is not None:
            assert expected == after_text
        if shutil.which("luau-compile"):
            subprocess.run(["luau-compile", "--null", play], check=True)
        static_checks(after_text)
        try:
            P.integrate(root, patch)
            raise SystemExit("second application not refused")
        except ValueError:
            pass
        print("ok static")
        run_behaviour(d, before_text, after_text, root)
        if before is not None:
            after = analyze(root)
            from collections import Counter
            new = sorted((Counter(after) - Counter(before)).elements())
            if new:
                print("\n".join(new))
                raise SystemExit("luau-analyze: new reports in tab/play")
            print("ok luau-analyze: nothing new")
        else:
            print("skip luau-analyze: not on PATH")
        print("PASS")
    finally:
        shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    main()
