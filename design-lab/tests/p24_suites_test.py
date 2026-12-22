#!/usr/bin/env python3
"""Lane 24's Luau suites on an assembled plugin, offline: the pure run model (agent_runs_test), the service
(agent_runs_service_test), presence, the desk, and the other-Designs context (agent_context_test, its 4a-4f
included). The ui is mocked and the service inert in every suite: nothing is sent, no chat or run starts.

    python3 -B design-lab/tests/p24_suites_test.py [--plugin ASSEMBLED_PLUGIN] [--src BASELINE]

--plugin defaults to $DESIGN_LAB_PLUGIN (combined_check's assembly); with neither, the loader assembles every
lane from this checkout on --src. Scratch goes under $DEVTMP and is removed afterwards. The suites run in a
private staging folder (tests/, overlay/engine/agent_runs.luau and build/design-lab from the plugin), and the
plugin's lane 24 modules must equal this checkout's overlay. Each suite must exit 0 with exactly its expected
count passed and 0 failed, one "ok" line per test it declares; a missing luau, a missing or short result, or
a renamed context check fails the run.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
BASELINE = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
MODULES = ("engine/agent_runs.luau", "engine/ext/p24_agent_runs.luau", "tab/agent_presence.luau",
           "tab/agent_desk.luau", "tab/ext/p24_agents.luau")
# suite: (tests it declares and must pass, the plugin modules passed as its script arguments)
SUITES = {
    "agent_runs_test": (18, ()),
    "agent_runs_service_test": (17, ()),
    "agent_presence_test": (7, ("tab/agent_presence.luau",)),
    "agent_desk_test": (6, ("tab/agent_desk.luau", "tab/agent_presence.luau", "tab/ext/p24_agents.luau")),
    "agent_context_test": (21, ("tab/agent_desk.luau", "tab/agent_presence.luau", "tab/ext/p24_agents.luau")),
}
# checks that must run by name (audit 169's late-reply and removal rows)
NAMED = {"agent_context_test": ("4a", "4b", "4c", "4d", "4e", "4f")}


def link_tree(src, dst):
    def link(s, d):
        try:
            os.link(s, d)
        except OSError:
            shutil.copy2(s, d)
    shutil.copytree(src, dst, copy_function=link)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--plugin", type=Path, default=Path(os.environ["DESIGN_LAB_PLUGIN"]) if os.environ.get("DESIGN_LAB_PLUGIN") else None)
    p.add_argument("--src", type=Path, default=BASELINE)
    p.add_argument("--keep", action="store_true")
    a = p.parse_args()
    failures = []

    def check(ok, what, detail=""):
        print(("ok   " if ok else "FAIL ") + what)
        if not ok:
            failures.append(what)
            if detail:
                print(detail[-3000:])

    if not shutil.which("luau"):
        print("FAIL no luau on PATH: lane 24's suites did not run")
        return 1
    SCRATCH.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p24-suites-", dir=SCRATCH))
    try:
        plugin = a.plugin
        if plugin is None:
            out = tmp / "assembly"
            r = subprocess.run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(a.src), "--out", str(out)],
                               capture_output=True, text=True, timeout=900)
            check(r.returncode == 0, "every lane assembles from this checkout", r.stdout + r.stderr)
            plugin = out / "design-lab"
        plugin = plugin.resolve()
        if not (plugin / "tab/agent_desk.luau").is_file():
            check(False, f"lane 24 is in the plugin at {plugin}")
            return 1
        print(f"plugin: {plugin}")
        for m in MODULES:
            check((plugin / m).read_bytes() == (LAB / "overlay" / m).read_bytes(), f"the plugin's {m} is this checkout's")

        stage = tmp / "stage" / "design-lab"
        (stage / "tests").mkdir(parents=True)
        (stage / "overlay/engine").mkdir(parents=True)
        (stage / "build").mkdir()
        for t in ("review_support", *SUITES):
            shutil.copy2(HERE / f"{t}.luau", stage / "tests" / f"{t}.luau")
        shutil.copy2(plugin / "engine/agent_runs.luau", stage / "overlay/engine/agent_runs.luau")
        link_tree(plugin, stage / "build" / "design-lab")

        for name, (want, mods) in SUITES.items():
            src = (HERE / f"{name}.luau").read_text()
            declared = len(re.findall(r'^test\("', src, re.M))
            check(declared == want, f"{name} declares {want} tests ({declared})")
            args = [(plugin / m).read_text() for m in mods]
            r = subprocess.run(["luau", f"tests/{name}.luau", *(["-a", *args] if args else [])], cwd=stage,
                               capture_output=True, text=True, timeout=600)
            text = r.stdout + r.stderr
            (tmp / f"{name}.log").write_text(text)
            m = re.findall(r"^(\d+) passed, (\d+) failed$", text, re.M)
            oks = [ln[5:] for ln in text.splitlines() if ln.startswith("ok   ")]
            got = f"{m[-1][0]} passed, {m[-1][1]} failed" if m else "no result line"
            check(r.returncode == 0 and len(m) == 1 and m[0] == (str(want), "0") and len(oks) == want,
                  f"{name}: {want} passed, 0 failed ({got}, exit {r.returncode}, {len(oks)} ok lines)", text)
            for tag in NAMED.get(name, ()):
                check(sum(1 for o in oks if o.startswith(tag + " ")) == 1, f"{name}: check {tag} ran and passed")
    finally:
        if a.keep:
            print("kept", tmp)
        else:
            shutil.rmtree(tmp, ignore_errors=True)
    print(f"p24_suites_test: {'FAILED ' + str(len(failures)) if failures else 'passed'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
