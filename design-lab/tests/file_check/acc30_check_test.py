#!/usr/bin/env python3
"""Offline checks of acc30_check.py: lane 26's recorded results (3/9 on the fake db without
primary keys, 9/9 on lane 30 23c44952a) and synthetic empty, missing and malformed files.

    python3 -B design-lab/tests/file_check/acc30_check_test.py
"""
import copy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
LOGS = Path(os.environ.get("ACC30_LOGS", HERE.parents[3] / "reports" / "26-logs"))
spec = importlib.util.spec_from_file_location("acc30_check", HERE / "acc30_check.py")
C = importlib.util.module_from_spec(spec)
spec.loader.exec_module(C)


def good():
    return {"label": "x", "runs": [{"case": "p26_reload_motion", "exit": 0, "stderr": "", "results": [
        {"name": f"check {i}", "status": "pass", "suite": "p26_reload_motion"} for i in range(9)]}]}


class Recorded(unittest.TestCase):
    def verdict(self, name):
        p = LOGS / name
        if not p.is_file():
            self.skipTest(f"no {p}")
        r = subprocess.run([sys.executable, "-I", "-B", str(HERE / "acc30_check.py"), str(p)], capture_output=True, text=True)
        return r.returncode, r.stdout

    def test_rejects_3_of_9(self):
        code, out = self.verdict("ic5-acc30-0a0ff2c9a.json")
        self.assertEqual(code, 1, out)
        self.assertIn("6 not passing", out)

    def test_accepts_9_of_9(self):
        code, out = self.verdict("ic5-acc30-23c44952a.json")
        self.assertEqual(code, 0, out)
        self.assertIn("9/9", out)


class Synthetic(unittest.TestCase):
    def file_verdict(self, text):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "results.json"
            if text is not None:
                p.write_text(text)
            r = subprocess.run([sys.executable, "-I", "-B", str(HERE / "acc30_check.py"), str(p)], capture_output=True, text=True)
            return r.returncode, r.stdout

    def test_missing_and_empty_files(self):
        for text in (None, "", "   ", "{", "null", "[]", "{}", '{"runs": []}', '{"runs": null}'):
            code, out = self.file_verdict(text)
            self.assertEqual(code, 1, f"{text!r}: {out}")
            self.assertTrue(out.startswith("acc30 FAIL"), out)

    def test_good_passes(self):
        self.assertEqual(C.problems(good()), [])
        code, out = self.file_verdict(json.dumps(good()))
        self.assertEqual(code, 0, out)

    def test_each_defect_refused(self):
        def bad(change):
            d = copy.deepcopy(good())
            change(d)
            return C.problems(d)
        r0 = lambda d: d["runs"][0]
        cases = {
            "ran twice": lambda d: d["runs"].append(copy.deepcopy(r0(d))),
            "other case": lambda d: d["runs"].append({"case": "smoke", "exit": 0, "results": []}),
            "wrong case only": lambda d: r0(d).update(case="p26_other"),
            "nonzero exit": lambda d: r0(d).update(exit=1),
            "timeout exit": lambda d: r0(d).update(exit=-9),
            "missing exit": lambda d: r0(d).pop("exit"),
            "8 results": lambda d: r0(d)["results"].pop(),
            "10 results": lambda d: r0(d)["results"].append({"name": "extra", "status": "pass"}),
            "no results": lambda d: r0(d).pop("results"),
            "duplicate names": lambda d: r0(d)["results"][1].update(name="check 0"),
            "unnamed": lambda d: r0(d)["results"][2].pop("name"),
            "one fail": lambda d: r0(d)["results"][3].update(status="fail"),
            "one skip": lambda d: r0(d)["results"][4].update(status="skip"),
            "status missing": lambda d: r0(d)["results"][5].pop("status"),
            "status PASS": lambda d: r0(d)["results"][6].update(status="PASS"),
            "result not a dict": lambda d: r0(d)["results"].__setitem__(7, "pass"),
        }
        for name, change in cases.items():
            self.assertTrue(bad(change), f"{name} accepted")


if __name__ == "__main__":
    unittest.main(verbosity=1)
