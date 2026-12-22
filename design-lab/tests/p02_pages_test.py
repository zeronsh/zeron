#!/usr/bin/env python3
"""Lane 02 (pages, search, links): apply lanes 01 and 02 to a private copy of an
assembled plugin, check the patches landed once, compile every Luau file, then
run the Luau tests against that copy. The the file format converter suite runs there with
the files whose lanes are applied (tests/format_scope.py), and in full on a pinned
composition of this checkout's lanes 01, 02 and every lane the suite needs.

    python3 -B design-lab/tests/p02_pages_test.py [--src ASSEMBLED] [--keep]

--src defaults to the read-only baseline assembly. Scratch goes under
~/Documents/dev/tmp (never /tmp) and is removed unless --keep.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
BASE = (Path(__file__).resolve().parents[1] / "build/design-lab")
DEVTMP = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))

# Overlay files lane 02 changes or adds: a real build copies the whole overlay,
# the loader only adds missing files, so these are put over the copy.
OWN = ["engine/doc_pages.luau", "engine/page_state.luau", "engine/ext/p02_pages.luau", "engine/design_file.luau",
       "tab/page_source.luau", "tab/page_nav.luau", "tab/page_find.luau", "tab/ext/p02_pages.luau"]

EXPECT = {
    "service.luau": ['require("./engine/ext/p02_pages").scene(scene0, args)', "p02_children or d.doc.children",
                     'require("./engine/ext/p02_pages").tree(d,', "ids, p02_children = P02.page_ids(d, ids, pid)"],
    "engine/designs.luau": ['require("./doc_pages").adopt(d.doc'],
    "engine/edit.luau": ["local ALWAYS = { page = true, type = true,", 'require("./ext/p02_pages").same_page(self.d, r.id, w.from)'],
    "engine/agent.luau": ['require("./ext/p02_pages").agent_env(env, api, draft)', "n.enabled ~= false and n.linked == nil then",
                          "p02_pg[other] == p02_pg[id]"],
    "tab/service_source.luau": ['local PS = require("./page_source").new(did)', "reply = PS.filter(reply, initial)",
                                "PS.args({did=did, opening=true", "PS.attach(source, service, offs)",
                                "PS.attach_tree(tree)", "tree:set(PS.tree(r))"],
    "tab/shell.luau": ['require("./page_nav").Panel', 'require("./page_find").hits', "find-scope",
                       'require("./page_nav").reveal(source', "if not n or n.other then",
                       'require("./page_nav").keep_view(source'],
    "tab/parity_ext_index.luau": ['require("./ext/p02_pages")'],
    "engine/parity_ext_index.luau": ['require("./ext/p02_pages")'],
}


def run(cmd, cwd=None):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    out = (r.stdout + r.stderr).strip()
    return r.returncode, out


def replay(lines):
    """Run Designs' logged SQL in a real SQLite; every query's rows must equal
    what the test's fake db answered. Returns (statements, queries, problems)."""
    con = sqlite3.connect(":memory:")
    n_q, problems = 0, []
    for i, line in enumerate(lines):
        e = json.loads(line)
        sql, params = e["sql"], e.get("params") or []
        if isinstance(params, dict):  # (an empty Luau table encodes as {})
            params = []
        try:
            if not params and sql.strip().rstrip(";").count(";"):
                con.executescript(sql)
                continue
            cur = con.execute(sql, params)
        except sqlite3.Error as err:
            problems.append(f"#{i} {err}: {sql[:120]}")
            continue
        if "result" not in e:
            continue
        n_q += 1
        cols = [c[0] for c in cur.description or []]
        got = [dict(zip(cols, r)) for r in cur.fetchall()]
        fake = e["result"] if isinstance(e["result"], list) else []
        want = [{c: r.get(c) for c in cols} for r in fake]
        key = lambda r: json.dumps(r, sort_keys=True)
        if not ("LIMIT" in sql and "ORDER BY" in sql):  # (row order is only fixed there)
            got, want = sorted(got, key=key), sorted(want, key=key)
        if [key(r) for r in got] != [key(r) for r in want]:
            problems.append(f"#{i} rows differ: {sql[:100]}\n    sqlite {str(got)[:300]}\n    fake   {str(want)[:300]}")
    return len(lines), n_q, problems, con


def design_file_suite(src, scratch, root, out):
    """tests/file_format on the sparse 01+02 copy (``root``, loader output ``out``)
    and on a pinned 01+02+06+11+13 composition. Returns failures."""
    sys.path.insert(0, str(HERE))
    import format_scope as P
    failures = []
    doc_file = HERE / "file_format"
    files, lacking, problems = P.plan(doc_file, root, out)
    failures += ["file scope (01+02): " + p for p in problems]
    print(f"file on 01+02: {', '.join(files)}")
    for f, miss in lacking.items():
        print(f"file on 01+02: {f} needs lane(s) {', '.join(miss)}: run on the pinned composition")
    code, log = P.run_design_file(doc_file, root.parent.parent / "tests", files, scratch / "format-tmp")
    print("\n".join(P.summary(log)))
    if code or P.passed_files(log, files) != files:
        failures.append("file suite failed on 01+02: " + log[-1500:])
    # The pinned composition: the same --src, this checkout's lanes and overlay.
    lanes = sorted({"02", *P.SUITE_LANES})
    pin = scratch / "pin"
    head = run(["git", "-C", str(LAB), "rev-parse", "HEAD"])[1]
    code, log = run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(src),
                     "--out", str(pin / "out"), "--only", ",".join(lanes)])
    if code:
        return failures + ["pinned loader failed: " + log[-1500:]]
    _, recs = P.applied(pin / "out")
    print(f"file pinned composition at {head}: " + ", ".join(f"{r['lane']} {r['sha256']}" for r in recs))
    (pin / "lay/build").mkdir(parents=True)
    proot = pin / "lay/build/design-lab"
    shutil.move(str(pin / "out/design-lab"), str(proot))
    pfiles, placking, problems = P.plan(doc_file, proot, pin / "out")
    failures += ["file scope (pinned): " + p for p in problems]
    if placking:
        failures.append(f"pinned composition lacks lanes: {placking}")
    code, log = P.run_design_file(doc_file, pin / "lay/tests", pfiles, pin / "format-tmp")
    print("\n".join(P.summary(log)))
    if code or P.passed_files(log, pfiles) != pfiles:
        failures.append("file suite failed on the pinned composition: " + log[-1500:])
    never = sorted(set(P.NEEDS) - set(files) - set(pfiles))
    if never:
        failures.append(f"file files run on neither copy: {never}")
    return failures


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--src", type=Path, default=BASE)
    p.add_argument("--keep", action="store_true")
    a = p.parse_args()
    DEVTMP.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix="p02-pages-test-", dir=DEVTMP))
    failures = []
    try:
        out = scratch / "copy"
        code, log = run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(a.src),
                         "--out", str(out), "--only", "01,02"])
        print(log)
        if code:
            raise SystemExit("loader failed")
        root = out / "design-lab"
        for rel in OWN:
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(LAB / "overlay" / rel, root / rel)
        for rel, needles in EXPECT.items():
            text = (root / rel).read_text()
            for n in needles:
                c = text.count(n)
                if c != 1:
                    failures.append(f"{rel}: {n!r} found {c} times")
        m = json.loads((root / "zeron-plugin.json").read_text())
        names = [t["name"] for t in m["tools"]]
        for t in ("design_pages", "design_search"):
            if names.count(t) != 1:
                failures.append(f"manifest: tool {t} x{names.count(t)}")
        # Applying twice is a no-op (the loader may re-run on one copy).
        sys.path[:0] = [str(LAB / "parity"), str(LAB)]
        import importlib.util
        spec = importlib.util.spec_from_file_location("p02", LAB / "parity/p02_pages.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        from build import patch
        before = (root / "tab/shell.luau").read_text()
        mod.apply(root, patch)
        if (root / "tab/shell.luau").read_text() != before:
            failures.append("second apply changed tab/shell.luau")
        luauc = shutil.which("luau-compile")
        files = sorted(str(f) for f in root.rglob("*.luau"))
        code, log = run([luauc, "--null", *files]) if luauc else (1, "luau-compile missing")
        if code:
            failures.append("compile: " + log[-2000:])
        else:
            print(f"compiled {len(files)} Luau files")
        # Luau tests: standalone, then against the copy (../build/design-lab).
        code, log = run(["luau", str(HERE / "doc_pages_test.luau")])
        print(log.splitlines()[-1] if log else "")
        if code:
            failures.append("doc_pages_test: " + log[-1500:])
        lay = scratch / "lay"
        (lay / "tests").mkdir(parents=True)
        (lay / "build").mkdir()
        # (Luau's require does not follow symlinks: move the copy in place)
        shutil.move(str(root), str(lay / "build/design-lab"))
        root = lay / "build/design-lab"
        for f in ("review_support.luau", "p02_service_test.luau", "p02_history_test.luau"):
            shutil.copyfile(HERE / f, lay / "tests" / f)
        # Window modules as source strings (they need a stub `ui` and require).
        def long(text):
            eq = "=" * 8
            assert "]" + eq + "]" not in text
            return "[" + eq + "[" + text + "]" + eq + "]"
        (lay / "tests/p02_tab_src.luau").write_text(
            "return {\n" + "".join(f"\t{n} = {long((LAB / 'overlay/tab' / (n + '.luau')).read_text())},\n"
                                   for n in ("page_source", "page_find", "page_nav")) + "}\n")
        shutil.copyfile(HERE / "p02_tab_test.luau", lay / "tests/p02_tab_test.luau")
        code, log = run(["luau", "tests/p02_tab_test.luau"], cwd=lay)
        print(log)
        if code:
            failures.append("p02_tab_test failed")
        code, log = run(["luau", "tests/p02_service_test.luau"], cwd=lay)
        print(log)
        if code:
            failures.append("p02_service_test failed")
        # Undo history trims: the test's log replayed in a real SQLite.
        code, log = run(["luau", "tests/p02_history_test.luau"], cwd=lay)
        sql = [line[4:] for line in log.splitlines() if line.startswith("SQL\t")]
        print("\n".join(line for line in log.splitlines() if not line.startswith("SQL\t")))
        if code:
            failures.append("p02_history_test failed")
        n, nq, problems, con = replay(sql)
        trims = sum(1 for line in sql if "seq <=" in line or "seq >" in line or "OVER (ORDER BY" in line)
        print(f"sqlite replay: {n} statements, {nq} queries checked, {trims} trims run, {len(problems)} problems")
        steps = con.execute("SELECT d.name, COUNT(*), MIN(s.seq), MAX(s.seq) FROM steps s JOIN designs d USING (did) GROUP BY d.name ORDER BY d.name").fetchall()
        print("sqlite steps per design:", steps)
        failures += ["sqlite: " + p for p in problems[:10]]
        if not any(r[0] == "History" and r[1] == 100 for r in steps):
            failures.append("sqlite: History design should keep 100 steps")
        # The the file format converter suite: on this copy, the files whose lanes are
        # applied here (format_scope reads the loader's index and the hooks);
        # then all of it on a pinned composition of this checkout's lanes
        # 01, 02 and every lane the suite needs (06, 11, 13).
        failures += design_file_suite(a.src, scratch, root, out)
    finally:
        if a.keep:
            print("kept", scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    if failures:
        print("\nFAILURES:\n  " + "\n  ".join(failures))
        return 1
    print("\np02 pages: all checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
