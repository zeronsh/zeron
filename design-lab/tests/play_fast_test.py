"""play_fast.integrate on a scratch copy of pinned Vu's tab/play.luau.

    python3 -B design-lab/tests/play_fast_test.py

Checks the 90k cap is gone and oversized surfaces stay bounded, the
throttled redraw and GPU move are in, a second application is refused and,
when luau-analyze is on PATH, that it reports nothing new in tab/play.
"""

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
import play_fast
from build import VU, patch

SRC = HERE / "build/vu"


def analyze(root):
    exe = shutil.which("luau-analyze")
    if not exe:
        return None
    r = subprocess.run(
        [exe, str(root / "tab/play.luau")],
        check=False,
        capture_output=True,
        text=True,
        cwd=root,
    )
    import re

    return sorted(
        re.sub(r"\d+", "N", l.split(":", 1)[1] if ":" in l else l)
        for l in (r.stdout + r.stderr).splitlines()
    )


def main():
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    d = Path(tempfile.mkdtemp(prefix="play-fast-", dir=base))
    try:
        root = d / "design"
        (root / "tab").mkdir(parents=True)
        (root / "tab/play.luau").write_bytes(
            subprocess.check_output(["git", "-C", SRC, "show", VU + ":tab/play.luau"])
        )
        before = analyze(root)
        play_fast.integrate(root, patch)
        t = (root / "tab/play.luau").read_text()
        # Run the actual snippets, including transforms and viewport edges.
        script = root / "motion.luau"
        script.write_text(
            """
local function driver(a,b,area)
    local U, box, mv, z, dev = area,{w=300,h=200},{pad=0,si=1,di=1},1,{scale=2}
    local src_n,dst_n,spec={a},{b},{}
"""
            + play_fast.RES_NEW
            + """
    local draws=0
    spec.prog={set=function() draws+=1 end}
    return function(p,x,w)
        local r,q,op={x=x,y=10,w=w,h=50},p,1
"""
            + play_fast.APPLY_NEW.split("for _, cv")[0]
            + """
        return draws,sx,sy
    end
end
local function area() return {x=0,y=0,w=200,h=100} end
local move=driver({},{},area())
assert(move(0,0,50)==1)
local draws,x,y=move(0.2,1.35,50)
assert(draws==1 and x==1.5 and y==0)
assert(move(0.4,10,50.5)==2)
assert(move(1,20,50.5)==3)
local clipped=driver({},{},{x=-20,y=0,w=160,h=80})
assert(clipped(0,0,50)==1 and clipped(0.2,1,50)==2)
for _,dst in {{rot=90},{shape={r={24}}},{fill="red"}} do
    local tween=driver({},dst,area())
    assert(tween(0,0,50)==1 and tween(0.2,0,50)==2)
end
"""
        )
        subprocess.run(["luau", script], check=True)
        fails = []
        for bad in ("math.sqrt(90000", "math.max(0.35"):
            if bad in t:
                fails.append(f"cap left: {bad}")
        for good in (
            "math.sqrt(4000000",
            "spec.drawn = {",
            "math.round((r.x - d.r.x) * dpx)",
            "(spec.U.x + sx) * z",
            "box.w / z",
        ):
            if good not in t:
                fails.append(f"missing: {good}")
        if t.count("spec.res = res") != 1:
            fails.append("spec.res assignment count")
        try:
            play_fast.integrate(root, patch)
            fails.append("second application accepted")
        except ValueError:
            pass
        after = analyze(root)
        if before is not None:
            new = [l for l in after if l not in before]
            if new:
                fails.append("luau-analyze new: " + "; ".join(new[:5]))
        print("analyze:", "skipped" if before is None else "ok")
        for f in fails:
            print("FAIL", f)
        print("Play checks passed" if not fails else f"{len(fails)} failures")
        return 1 if fails else 0
    finally:
        shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
