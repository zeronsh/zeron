#!/usr/bin/env python3
"""The Luau JavaScript runtime against Node, script by script.

Runs every the file format goodie script (design-assets/out/editor/goodies/scripts) and the
language cases below in Node with the format's exact wrapper (mulberry32 seeded 0,
the script as the body of `(global) => {…}`, JSON out) and in
overlay/engine/code_js.luau, then compares the JSON. Needs node and luau.

    python3 design-lab/tests/code_js_test.py [--goodies DIR]
"""
import argparse
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ENGINE = HERE.parent / "overlay/engine"
DEFAULT_GOODIES = Path.home() / "Documents/dev/design-assets/out/editor/goodies/scripts"
sys.path.insert(0, str(HERE.parent))
import saved_names  # noqa: E402
FIXTURES = HERE / "js_fixtures"  # the skill doc's example and scripts written the way agents write them

NODE_WRAP = r"""
const vm = require("node:vm");
const cases = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
const out = {};
for (const [name, c] of Object.entries(cases)) {
  const js = "(function(){let state = 0;function mulberry32() {  state = (state + 0x6D2B79F5) | 0;  let t = Math.imul(state ^ (state >>> 15), 1 | state);  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;}Math.random = mulberry32;})();" +
    "(function(__input){const result = ((" + c.g + ")=>{" + c.source + "\n})(JSON.parse(__input)); return JSON.stringify(result === undefined ? null : result);})";
  try {
    const fn = vm.runInNewContext(js, {}, {timeout: 4000});
    out[name] = {ok: true, value: JSON.parse(fn(JSON.stringify(c.env)))};
  } catch (e) {
    out[name] = {ok: false, error: String(e && e.message || e)};
  }
}
process.stdout.write(JSON.stringify(out));
"""

LUAU_HARNESS = r"""
local JS = require("./code_js")
local cases = %s
local function enc(v, out)
	local t = type(v)
	if v == nil or v == JS.NULL or v == JS.UNDEF then table.insert(out, "null")
	elseif t == "boolean" then table.insert(out, tostring(v))
	elseif t == "number" then
		if v ~= v or v == math.huge or v == -math.huge then table.insert(out, "null")
		else table.insert(out, string.format("%%.17g", v)) end
	elseif t == "string" then
		table.insert(out, '"' .. string.gsub(v, '[%%c"\\]', function(c) return string.format("\\u%%04x", string.byte(c)) end) .. '"')
	elseif t == "table" then
		if v[1] ~= nil or next(v) == nil and v.__list then
			table.insert(out, "[")
			for i, x in ipairs(v) do
				if i > 1 then table.insert(out, ",") end
				enc(x, out)
			end
			table.insert(out, "]")
		else
			local keys = {}
			for k in v do table.insert(keys, k) end
			table.sort(keys)
			table.insert(out, "{")
			for i, k in keys do
				if i > 1 then table.insert(out, ",") end
				enc(tostring(k), out)
				table.insert(out, ":")
				enc(v[k], out)
			end
			table.insert(out, "}")
		end
	end
end
local results = {}
for _, c in cases do
	local t0 = os.clock()
	local ok, value, info = JS.run(c.source, { [c.g] = c.env })
	local ms = (os.clock() - t0) * 1000
	local row = { name = c.name, ok = ok, ms = ms, steps = info.steps }
	if ok then
		local plain = JS.to_luau(value)
		row.value = plain
	else
		row.error = value.name .. ": " .. value.message .. " @" .. tostring(value.line)
	end
	local out = {}
	enc(row, out)
	print(table.concat(out))
end
"""

# Language cases: each returns a JSON-able value.
CASES = {
    "numbers": "return [0.1+0.2, 1/3, 1e21, 1e-7, 123456789012, -0.5, (0.000001234).toString(), String(1e300), (255).toString(16), (-7.5).toString(2), 5e-324 > 0, (1.005).toFixed(2), (2.5).toFixed(0), (-1.5).toFixed(0), (0.5).toFixed(0), (1234.5678).toFixed(1), (1e21).toFixed(2), (12.3).toPrecision(2), Number.MAX_SAFE_INTEGER + '', 7 % -3, -7 % 3, 2**10, (-8) ** (1/3) ]",
    "strings": "const s = 'héllo wörld'; return [s.length, s[1], s.slice(-5), s.toUpperCase(), s.split(' '), s.indexOf('w'), 'a,b,,c'.split(','), 'abc'.padStart(6, '*'), 'x'.repeat(3), ' t '.trim(), 'aXbXc'.replace('X', '-'), 'aXbXc'.replaceAll('X', '$&$&'), `t${1+1}z${'q'}`, 'abc'.charCodeAt(1), String.fromCharCode(72, 105), 'abc'.at(-1), 'abc'.includes('bc'), 'a-b'.split(''), '10' * '3', '3' + 4 + 5, 3 + 4 + '5']",
    "arrays": "const a = [5, 1, 10, 2]; const b = a.slice().sort(); const c = a.slice().sort((x, y) => x - y); const d = a.map((x, i) => x * i).filter(x => x > 0); const e = a.reduce((s, x) => s + x, 0); const f = [[1, 2], [3, [4]]].flat(); const g = Array.from({length: 4}, (_, i) => i * i); const h = new Array(3).fill(0); const [p, , q = 9, ...rest] = [1, 2, undefined, 4, 5]; const {x, y: why = 3, ...others} = {x: 1, z: 2, w: 4}; const s = [...'ab', ...[1, 2]]; a.splice(1, 2, 'u', 'v', 'w'); return [b, c, d, e, f, g, h, p, q, rest, x, why, others, s, a, a.indexOf('v'), a.includes(10), a.join('|'), [1, [2, 3]].toString(), [3,1,2].reverse(), Array.isArray(a), a.length, [1,2,3].findLast(v => v < 3), [1,2,3].some(v => v > 2), [1,2,3].every(v => v > 0)]",
    "objects": "const o = {b: 1, a: 2, 10: 'ten', 2: 'two'}; o.c = 3; delete o.a; const keys = Object.keys(o); const ent = Object.entries({p: 1, q: [2]}); const m = Object.assign({}, {u: 1}, {v: 2}); const k = 'dyn'; const lit = {[k + 1]: true, ['n' + 2]() { return 5; }}; return [keys, ent, m, lit.dyn1, lit.n2(), 'b' in o, o.hasOwnProperty('a'), JSON.stringify({a: [1, {b: null}], c: 'x\\n', d: undefined}), JSON.parse('{\"z\":[1,2,{\"y\":false}]}').z[2].y, typeof o, typeof null, typeof undefined, typeof (() => 1), JSON.stringify([NaN, Infinity, undefined, () => 1]), JSON.stringify({a: 1, b: [1, 2]}, null, 2)]",
    "closures": "function counter() { let n = 0; return { inc: () => ++n, get: function() { return n; } }; } const c = counter(); c.inc(); c.inc(); const fns = []; for (let i = 0; i < 3; i++) fns.push(() => i); const vfns = []; for (var j = 0; j < 3; j++) vfns.push(() => j); const fact = n => n <= 1 ? 1 : n * fact(n - 1); function Point(x, y) { this.x = x; this.y = y; } Point.prototype.len = function() { return Math.hypot(this.x, this.y); }; const pt = new Point(3, 4); const bound = function(a, b) { return this.k + a + b; }.bind({k: 1}, 2); return [c.get(), fns.map(f => f()), vfns.map(f => f()), fact(10), pt.len(), pt instanceof Point, bound(3), (function(...xs) { return xs.length; })(1, 2, 3), ((a, b = a * 2) => a + b)(4), Math.max(...[1, 9, 3]), [1,2,3].map(String)]",
    "control": "let out = []; outer: for (let i = 0; i < 4; i++) { for (let j = 0; j < 4; j++) { if (j === 2) continue outer; if (i === 3) break outer; out.push(i * 10 + j); } } let w = 0; while (true) { if (++w > 5) break; } let d = 0; do { d += 2; } while (d < 7); const sw = v => { switch (v) { case 1: return 'one'; case 2: case 3: return 'few'; default: return 'many'; } }; let caught = null; try { null.x; } catch (e) { caught = e instanceof TypeError; } finally { out.push('fin'); } let thrown; try { throw new RangeError('bad ' + 1); } catch (e) { thrown = e.name + ':' + e.message + ':' + String(e); } let fin = (() => { try { return 'try'; } finally { out.push('f2'); } })(); for (const k in {a: 1, b: 2}) out.push(k); for (const [k, v] of new Map([['m', 1]])) out.push(k + v); const st = new Set([1, 2, 2, 3]); return [out, w, d, sw(1), sw(3), sw(9), caught, thrown, fin, st.size, [...st], x => x, null ?? 'dflt', 0 || 'or', 0 ?? 'nn', ({a: {b: 1}}).a?.b, ({}).q?.r.s, (void 0)?.()]",
    "bits": "return [5 & 3, 5 | 3, 5 ^ 3, ~5, 1 << 31, -16 >> 2, -16 >>> 28, Math.imul(0x7fffffff, 7), Math.imul(-5, 12), 2**32 | 0, 255 & 0x0f, Math.random(), Math.random(), Math.clz32(1), Math.sign(-3), Math.trunc(-4.7), Math.round(-2.5), Math.round(2.5), Math.cbrt(-27), parseInt('0x1f'), parseInt('12px'), parseInt('z', 36), parseFloat('3.25e2abc'), Number('  42 '), Number('4x'), Number(''), +true, isNaN('abc')]",
    "regex": r"""const s = 'Total: 1234567.891 USD, 42 EUR; x=7'; const nums = s.match(/\d+(?:\.\d+)?/g); const first = s.match(/(\d+)\s+(?<cur>[A-Z]{3})/); const re = /(\w)(\d)/g; const all = [...'a1 b2 c3'.matchAll(re)].map(m => m[1] + m[2] + m.index); const thou = (n) => n.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ','); const sp = 'a, b,c ,  d'.split(/\s*,\s*/); const sp2 = 'a1b22c'.split(/(\d+)/); const sp3 = 'abc'.split(/(?:)/); const rep = 'John Smith'.replace(/(\w+)\s(\w+)/, '$2, $1'); const fnrep = 'a-b-c'.replace(/-(\w)/g, (m, c, off) => c.toUpperCase() + off); const ci = /HELLO/i.test('say hello'); const ml = 'a\nb\nc'.match(/^\w$/gm); const sticky = /foo/y; sticky.lastIndex = 3; const st = [sticky.test('barfoo'), sticky.lastIndex]; const g = /o/g; const execs = []; let m; while ((m = g.exec('foo boo')) !== null) execs.push(m.index); const lb = 'price $30 and $45'.match(/(?<=\$)\d+/g); const nlb = 'x1 $2 y3'.match(/(?<!\$)\b\d/g); const back = /(['"]).*?\1/.exec('say "hi" now')[0]; const named = '2026-12-13'.replace(/(?<y>\d+)-(?<m>\d+)-(?<d>\d+)/, '$<d>/$<m>/$<y>'); const esc = 'a.b*c'.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'); const cls = 'Hello World 123'.replace(/[^a-z]/gi, ''); const rx = new RegExp('w(o)', 'g'); const dyn = 'world wide wow'.replace(rx, 'W$1'); const lazy = '<a><b>'.match(/<.+?>/)[0]; const uni = 'héllo wörld'.match(/\w+/g); const src = [/a\/b/g.source, /x/gi.flags, String(/q+/m), /a/.global, (/z/).toString()]; const search = 'abcdef'.search(/de/); const empty = 'abc'.replace(/x*/g, '-'); const hexs = '#FF00aa'.match(/^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i).slice(1).map(h => parseInt(h, 16)); return [nums, first[1], first.groups.cur, first.index, all, thou(1234567), thou(999), sp, sp2, sp3, rep, fnrep, ci, ml, st, execs, lb, nlb, back, named, esc, cls, dyn, lazy, uni, src, search, empty, hexs, 'a|b'.split('|'), /\s/.test('\u00a0'), 'x'.match(/y/), 'aaa'.lastIndexOf('a')]""",
    "classes": r"""class Animal { static count = 0; #secret = 'hidden'; name; legs = 4; constructor(name) { this.name = name; Animal.count++; } speak() { return `${this.name} makes a sound`; } get description() { return `${this.name} with ${this.legs} legs`; } set nickname(v) { this._nick = v.toUpperCase(); } get secret() { return this.#secret; } #privMethod() { return 'p:' + this.name; } callPriv() { return this.#privMethod(); } static create(n) { return new this(n); } toString() { return `Animal(${this.name})`; } } class Bird extends Animal { legs = 2; constructor(name, canFly = true) { super(name); this.canFly = canFly; } speak() { return super.speak() + ' (tweet)'; } get description() { return super.description + (this.canFly ? ', flies' : ''); } static create(n) { const b = super.create(n); b.tag = 'static'; return b; } } const a = new Animal('Dog'); const b = new Bird('Tweety'); const c = Bird.create('Polly'); a.nickname = 'rex'; class Counter { #n = 0; inc() { this.#n++; return this; } get value() { return this.#n; } } const k = new Counter().inc().inc().inc(); const Shape = class { area() { return 0; } }; class Sq extends Shape { constructor(s) { super(); this.s = s; } area() { return this.s ** 2; } } class MyErr extends Error { constructor(msg) { super(msg); this.name = 'MyErr'; this.code = 7; } } let caught; try { throw new MyErr('boom'); } catch (e) { caught = [e instanceof MyErr, e instanceof Error, e.message, e.name, e.code, String(e)]; } const o = { _v: 1, get v() { return this._v * 10; }, set v(x) { this._v = x; } }; o.v = 5; const keys = Object.keys(b); const json = JSON.stringify(b); return [a.speak(), b.speak(), a.description, b.description, Animal.count, c instanceof Bird, c instanceof Animal, c.tag, a._nick, a.secret, a.callPriv(), `${a}`, String(b), k.value, new Sq(3).area(), new Sq(2) instanceof Shape, caught, o.v, JSON.stringify(o), keys, json, typeof Animal, Bird.name, b.legs, a.legs, (new (class { constructor() { return { replaced: true }; } })()).replaced]""",
    "hoisting": "const r = f(2); function f(x) { return g(x) + 1; } function g(x) { return x * 10; } var later = 5; let lst = []; for (const x of [1, 2]) { const y = x * 2; lst.push(y); } if (true) { let shadow = 1; lst.push(shadow); } { let shadow = 2; lst.push(shadow); } return [r, later, lst]",
}

ERRORS = {
    "throws": ("const o = undefined; return o.x;", "TypeError"),
    "syntax": ("return [1, 2;", "SyntaxError"),
    "bad_regex": ("return /a(/;", "SyntaxError"),
    "bad_regexp_ctor": ("return new RegExp('[z-a]');", "SyntaxError"),
    "class_call": ("class A {} return A();", "TypeError"),
    "super_twice": ("class A {} class B extends A { constructor() { super(); super(); } } return new B();", "ReferenceError"),
    "no_super": ("class A {} class B extends A { constructor() { } } return new B();", "ReferenceError"),
    "private_foreign": ("class A { #x = 1; static peek(o) { return o.#x; } } return A.peek({});", "TypeError"),
    "replaceall_nonglobal": ("return 'aa'.replaceAll(/a/, 'b');", "TypeError"),
    "catastrophic": ("return /^(a+)+$/.test('a'.repeat(40) + 'b');", "RangeError"),
    "loop": ("while (true) {}", "RangeError"),
    "recursion": ("function f() { return f(); } return f();", "RangeError"),
    "memory": ("const a = []; while (true) a.push([1, 2, 3, 4]);", "RangeError"),
    "undefined_name": ("return fetch('x');", "ReferenceError"),
    "no_host": ("return [typeof require, typeof process, typeof window, typeof game, typeof zeron, typeof globalThis.zeron, typeof Date];", None),
    "const": ("const a = 1; a = 2;", "TypeError"),
}


def defaults(source):
    out = {}
    for name, kind, args, lit in re.findall(r"@input (\w+):\s*(\w+)(\([^)]*\))?(?:\s*=\s*(.+))?", source):
        lit = lit.strip()
        if kind == "number":
            v = float(lit) if lit else 0.0
            lo = re.search(r"min=(-?[\d.]+)", args or "")
            hi = re.search(r"max=(-?[\d.]+)", args or "")
            if lo: v = max(v, float(lo.group(1)))
            if hi: v = min(v, float(hi.group(1)))
            out[name] = int(v) if v == int(v) else v
        elif kind == "boolean":
            out[name] = lit == "true"
        elif kind == "color":
            out[name] = lit or "#000000"
        elif kind == "enum":
            opts = re.findall(r'"([^"]*)"', args or "")
            out[name] = json.loads(lit) if lit else (opts[0] if opts else "")
        else:
            out[name] = json.loads(lit) if lit.startswith('"') else lit
    return out


def close(a, b, path, problems):
    if len(problems) > 20:
        return
    if isinstance(a, bool) or isinstance(b, bool):
        if a != b:
            problems.append(f"{path}: {a!r} != {b!r}")
    elif isinstance(a, (int, float)) and isinstance(b, (int, float)):
        if not (a == b or math.isclose(a, b, rel_tol=1e-12, abs_tol=1e-12)):
            problems.append(f"{path}: {a!r} != {b!r}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            problems.append(f"{path}: length {len(a)} != {len(b)}")
        for i, (x, y) in enumerate(zip(a, b)):
            close(x, y, f"{path}[{i}]", problems)
    elif isinstance(a, dict) and isinstance(b, dict):
        if set(a) != set(b):
            problems.append(f"{path}: keys {sorted(set(a) ^ set(b))}")
        for k in a:
            if k in b:
                close(a[k], b[k], f"{path}.{k}", problems)
    elif a != b:
        problems.append(f"{path}: {a!r} != {b!r}")


def luau_lit(v):
    if isinstance(v, dict):
        return "{" + ",".join(f"[{json.dumps(k)}]={luau_lit(x)}" for k, x in v.items()) + "}"
    if isinstance(v, list):
        return "{" + ",".join(luau_lit(x) for x in v) + "}"
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return repr(v)
    s = str(v)
    eq = "="
    while "]" + eq + "]" in s:
        eq += "="
    return f"[{eq}[\n{s}]{eq}]"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--goodies", type=Path, default=DEFAULT_GOODIES)
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    cases = {}
    if args.goodies.is_dir():
        for path in sorted(args.goodies.glob("*.js")):
            src = path.read_text()
            cases[path.stem] = dict(source=src, g=saved_names.SCRIPT_GLOBAL, env=dict(width=720, height=420, input=defaults(src)))
            # resized and with changed inputs: the same answers
            cases[path.stem + "@small"] = dict(source=src, g=saved_names.SCRIPT_GLOBAL, env=dict(width=300, height=180, input=defaults(src)))
    else:
        print("goodies not found, language cases only:", args.goodies)
    for path in sorted(FIXTURES.glob("*.js")):
        src = path.read_text()
        cases["fx:" + path.stem] = dict(source=src, g=saved_names.SCRIPT_GLOBAL, env=dict(width=640, height=400, input=defaults(src)))
    for name, src in CASES.items():
        cases["lang:" + name] = dict(source=src, g=saved_names.SCRIPT_GLOBAL, env=dict(width=1, height=1, input={}))
    node = subprocess.run(["node", "-e", NODE_WRAP], input=json.dumps(cases), capture_output=True, text=True, check=True)
    ref = json.loads(node.stdout)
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="code-js-", dir=base))
    try:
        for f in ("code_js.luau", "code_js_parse.luau", "code_js_regex.luau"):
            shutil.copy(ENGINE / f, work / f)
        rows = [dict(name=k, **v) for k, v in cases.items()]
        for name, (src, _) in ERRORS.items():
            rows.append(dict(name="err:" + name, source=src, env=dict(width=1, height=1, input={})))
        (work / "run.luau").write_text(LUAU_HARNESS % luau_lit(rows))
        res = subprocess.run(["luau", "-O2", str(work / "run.luau")], capture_output=True, text=True, timeout=600)
        if res.returncode != 0:
            print(res.stdout[-4000:], res.stderr[-4000:])
            sys.exit(1)
        got = {}
        for line in res.stdout.splitlines():
            if line.startswith("{"):
                row = json.loads(line)
                got[row["name"]] = row
        failed = 0
        for name, r in ref.items():
            g = got.get(name)
            if not g:
                print("MISSING", name)
                failed += 1
                continue
            if not r["ok"]:
                print("node failed", name, r["error"])
                failed += 1
                continue
            if not g["ok"]:
                print("FAIL", name, g["error"])
                failed += 1
                continue
            problems = []
            close(r["value"], g.get("value"), name, problems)
            status = "ok  " if not problems else "DIFF"
            print(f"{status} {name:28s} {g['ms']:8.1f} ms {g['steps']:9d} steps")
            for p in problems[:8]:
                print("     ", p)
            failed += bool(problems)
        for name, (_, want) in ERRORS.items():
            g = got.get("err:" + name)
            if want is None:
                okv = g and g["ok"] and all(x == "undefined" for x in g["value"])
                print(("ok  " if okv else "FAIL"), "err:" + name, g and (g.get("value") or g.get("error")))
                failed += not okv
                continue
            okv = g and not g["ok"] and g["error"].startswith(want)
            print(("ok  " if okv else "FAIL"), "err:" + name, g and (g.get("error") or g.get("value")), f"({g and g['ms']:.0f} ms)")
            failed += not okv
        print("failed:", failed)
        sys.exit(1 if failed else 0)
    finally:
        if not args.keep:
            shutil.rmtree(work, ignore_errors=True)
        else:
            print("kept", work)


if __name__ == "__main__":
    main()
