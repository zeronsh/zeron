#!/usr/bin/env python3
"""Lane 23: the inspector's "Slide n of m" section on a mock host (no engine, no window).

    python3 -B design-lab/tests/p23_inspector_test.py

The host keeps a ui.presence alive across re-renders, so a section built for one selection
used to keep showing that slide ("Slide 1 of 3") after another slide was picked, and its
buttons moved the old slide. This runs tab/ext/p23_slides.luau with stub ui, Kit, Slides and
WebExport modules plus the real engine/deck.luau, then changes the selection without calling
the inspector again (as the retained presence sees it) and checks the key, the label and what
the buttons edit. Scratch under ~/Documents/dev/tmp (p23-insp-*), removed afterwards.
"""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

LAB = Path(__file__).resolve().parent.parent
DEVTMP = Path.home() / "Documents/dev/tmp"

STUBS = {
    "tab/pointer.luau": """
local function node(kind)
	return function(t) t = t or {}; t.kind = kind; return t end
end
local ui = { row = node("row"), column = node("column"), text = node("text"), div = node("div") }
function ui.presence(key, build, opts)
	return { kind = "presence", key = key, build = build }
end
return { ui = ui }
""",
    "tab/look.luau": "return { UI = 'ui' }\n",
    "tab/web_export.luau": "return { Section = function() return { kind = 'web' } end, run = function() end }\n",
    "tab/slides.luau": """
local M = { edits = {}, deck = {} }
local deck_sig = { v = 0 }
function deck_sig:get() return self.v end
function deck_sig:peek() return self.v end
function M.rows(_source) return M.deck end
function M.states(_source) return { deck = deck_sig } end
function M.refresh_soon() end
function M.present() end
function M.edit(_source, op, label) table.insert(M.edits, { op = op, label = label }) end
function M.current_page() return "page" end
return M
""",
}

TEST = r"""
local Slides = require("./tab/slides")
local Ext = require("./tab/ext/p23_slides")

local pass, fail = 0, 0
local function check(name, ok, detail)
	if ok then pass += 1; print("ok   " .. name)
	else fail += 1; print("FAIL " .. name .. "   " .. tostring(detail)) end
end

Slides.deck = {
	{ id = "c", index = 1, number = 1 },
	{ id = "a", index = 2, number = 2 },
	{ id = "b", index = 3, number = 3 },
}
local sel = { v = { "a" } }
function sel:get() return self.v end
function sel:peek() return self.v end

local Kit = {}
function Kit.section(_L, title, actions, body) return { kind = "section", title = title, actions = actions, body = body } end
function Kit.icon_btn(_L, p) return p end
function Kit.button(_L, p) return p end
local ctx = { source = { selection = sel }, L = {}, Kit = Kit, selection = function() return sel.v end }

local col = Ext.inspector(ctx, { "a" })
local pres = col[1]
check("inspector has the slide presence first", pres and pres.kind == "presence", pres and pres.kind)

local k1 = pres.key()
local s1 = pres.build(k1)
check("slide a: Slide 2 of 3", s1.title == "Slide 2 of 3", s1.title)

-- another slide picked; the retained presence is not rebuilt by a new inspector() call
sel.v = { "b" }
local k2 = pres.key()
check("key follows the live selection", k2 ~= k1 and string.sub(k2, 1, 2) == "b:", k2)
local s2 = pres.build(k2)
check("slide b: Slide 3 of 3", s2.title == "Slide 3 of 3", s2.title)

local earlier
for _, b in s2.actions do
	if b.id == "slide-earlier" then earlier = b end
end
earlier.on_click()
local e = Slides.edits[#Slides.edits]
check("Move slide earlier moves the selected slide", e and e.op.move[1] == "b" and e.op.before == "a",
	e and `{e.op.move[1]} before {tostring(e.op.before)}`)

sel.v = { "a", "b" }
check("two selected: no slide section", pres.key() == "none", pres.key())
sel.v = { "zz" }
check("a non-slide selected: no slide section", pres.key() == "none", pres.key())

print(`p23_inspector: {pass} passed, {fail} failed`)
if fail > 0 then error("failed") end
"""


def main():
    DEVTMP.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p23-insp-", dir=DEVTMP))
    try:
        for rel, text in STUBS.items():
            (tmp / rel).parent.mkdir(parents=True, exist_ok=True)
            (tmp / rel).write_text(text)
        for rel in ("tab/ext/p23_slides.luau", "engine/deck.luau"):
            (tmp / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(LAB / "overlay" / rel, tmp / rel)
        (tmp / "test.luau").write_text(TEST)
        r = subprocess.run(["luau", "test.luau"], capture_output=True, text=True, cwd=tmp, timeout=120)
        print(r.stdout.rstrip())
        if r.returncode != 0:
            print(r.stderr.rstrip())
            print("p23_inspector_test: FAILED")
            return 1
        print("p23_inspector_test: passed")
        return 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
