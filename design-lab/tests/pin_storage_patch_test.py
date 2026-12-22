#!/usr/bin/env python3
"""pin_storage_patch.py against the assembled plugin: every anchor applies once,
a second run fails instead of inserting twice, the patched Luau parses, and
tests/pin_storage_test.luau passes on the patched copy (rules, zeron.db,
reload, agents' view, .zreview pack/unpack/merge).
Run from the checkout root after assembly: python3 -B design-lab/tests/pin_storage_patch_test.py
The copy goes under $DEVTMP (default ~/Documents/dev/tmp)."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
from build import patch  # noqa: E402
import pin_storage_patch  # noqa: E402

FILES = ["tab/comments_rules", "engine/comments", "engine/review", "tab/shell", "tab/comments_ui"]
EXPECT = {
    "tab/comments_rules": ["function M.clean_target(", "function M.clean_zone(", "target = target, zone = zone,",
                           "{ id = row.id, n = row.n, number = row.n }", "number = root and root.n", "t.number = t.n"],
    "engine/comments": ["ALTER TABLE comments ADD COLUMN", "M.write_row = write", "r.zone = zone",
                        "number = t.n, target = if t.target then txt(t.target) else nil"],
    "engine/review": ["return Comments.write_row(row)", "target = meta_target(t.target), zone = meta_zone(t.zone),",
                      "target = t.target, zone = t.zone,", "target = c.target, zone = c.zone,", "in zone ("],
    "tab/shell": ["zone = zr })"],
    "tab/comments_ui": ["local function zone_box(e: any): Node", "ui.each(zoned, zone_box, {"],
}
# target = c.target appears in unpack and merge
COUNTS = {("engine/review", "target = c.target, zone = c.zone,"): 2}


def main():
    built = HERE / "build/design-lab"
    if not (built / "tab/comments_rules.luau").is_file():
        print("SKIP: assemble first (design-lab/build/design-lab missing)")
        return
    scratch = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch, prefix="pin-storage-") as tmp:
        root = Path(tmp) / "build/design-lab"
        shutil.copytree(built, root, ignore=shutil.ignore_patterns("fonts", "pack"))
        if (built / "engine/pack").exists():
            (root / "engine/pack").symlink_to(built / "engine/pack")
        already = "clean_zone" in (root / "tab/comments_rules.luau").read_text()
        if not already:
            before = {f: (root / (f + ".luau")).read_text() for f in FILES}
            pin_storage_patch.integrate(root, patch)
            for f in FILES:
                text = (root / (f + ".luau")).read_text()
                assert text != before[f], f"{f} unchanged"
                for want in EXPECT[f]:
                    n = COUNTS.get((f, want), 1)
                    assert text.count(want) == n, f"{f}: {want!r} x{text.count(want)}, want {n}"
            try:
                pin_storage_patch.integrate(root, patch)
            except ValueError:
                pass
            else:
                raise AssertionError("second integrate should fail on its anchors")
        if shutil.which("luau-analyze"):
            for f in FILES:
                out = subprocess.run(["luau-analyze", f.split("/")[1] + ".luau"], cwd=root / f.split("/")[0],
                                     capture_output=True, text=True).stdout
                bad = [line for line in out.splitlines() if "SyntaxError" in line]
                assert not bad, "\n".join(bad)
        tests = Path(tmp) / "tests"
        tests.mkdir()
        for name in ("review_support.luau", "pin_storage_test.luau"):
            shutil.copy(HERE / "tests" / name, tests / name)
        r = subprocess.run(["luau", "tests/pin_storage_test.luau"], cwd=tmp, capture_output=True, text=True)
        print(r.stdout, end="")
        if r.returncode != 0:
            print(r.stderr, end="")
            raise SystemExit("pin_storage_test.luau failed")
    print("pin_storage_patch_test ok" + (" (plugin already patched)" if already else ""))


if __name__ == "__main__":
    main()
