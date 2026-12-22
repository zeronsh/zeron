#!/usr/bin/env python3
"""comments_patch.py in the real assembly: Vu's pinned commit is extracted to a
scratch folder, the overlay copied over it and build.integrate run (every
extension, in build.py's order), so each anchor must apply exactly once before
and after the others. Then the inserted wiring is checked, a second
comments_patch is refused, and the patched Luau parses (luau-analyze, when
installed). Needs design-lab/build/vu (setup.sh); writes only under $DEVTMP.
Run from the checkout root: python3 -B design-lab/tests/pins_patch_test.py
(PINS_KEEP=1 keeps the integrated tab folder in $DEVTMP/pins-patch-kept)."""
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
import build  # noqa: E402
import comments_patch  # noqa: E402

FILES = ["tab/canvas", "tab/shell", "tab/comments_ui"]
EXPECT = {
    "tab/canvas": ['if t == "comment" then', 'd.kind = "pin"',
                   "pin_hook.press(e.local_x, e.local_y, cx, cy, e.alt == true)",
                   "pin_hook.hover(e.local_x, e.local_y, pcx, pcy, ui.modifiers.alt:peek())",
                   "pin_hook.drag(e.local_x, e.local_y, pcx, pcy)",
                   "pin_hook.release(d.at_x, d.at_y, pcx, pcy)",
                   "(props :: any).comment.hover(nil, nil, nil, nil, false)",
                   "pin_hook.key(k)"],
    "tab/shell": ['require("./pin_tool").new({', 'id = "tool-comment"', "comment = pin_tool.hook,",
                  "queue = pin_tool.queue_thread,", "pin_tool.layer(L,",
                  'local pin_session = require("./pin_tool").session_id((props :: any).labSession)',
                  "session = pin_session,", "comment = source.comment,\n\t\tsource = source,",
                  "return pin_tool.menu_items(L, Kit)", "menu_style = pin_tool.menu_style(L, Kit),",
                  "context_menu = o.context_menu,", "context_menu_below = if o.context_menu then true else nil,",
                  'not pin_tool.showing()) or not api_ready:get()',
                  'return left_tab:get() ~= "comments" and not pin_tool.showing()'],
    "tab/comments_ui": ['`{p}-queue`, "Queue for revision"', "queue = o.queue,"],
}


def main():
    vu = HERE / "build/vu"
    if not vu.exists():
        print("SKIP: no design-lab/build/vu (run setup.sh)")
        return
    scratch = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch, prefix="pins-patch-") as tmp:
        root = Path(tmp) / "design-lab"
        archive = subprocess.check_output(["git", "-C", str(vu), "archive", build.VU])
        with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
            tar.extractall(root, filter="data")
        shutil.copytree(HERE / "overlay", root, dirs_exist_ok=True)
        build.integrate(root)
        for f in FILES:
            text = (root / (f + ".luau")).read_text()
            for want in EXPECT[f]:
                assert text.count(want) == 1, f"{f}: {want!r} x{text.count(want)}"
        # Twice is an error, not a silent double insertion.
        try:
            comments_patch.integrate(root, build.patch)
        except ValueError:
            pass
        else:
            raise AssertionError("second integrate should fail on its anchors")
        shell = (root / "tab/shell.luau").read_text()
        start = shell.index('require("./pin_tool").new({')
        assert '"session"' not in shell[start - 400:start], "the session is re-read in the Shell"
        if shutil.which("luau-analyze"):
            names = [f.split("/")[1] + ".luau" for f in FILES] + ["pin_tool.luau", "pin_target.luau"]
            out = subprocess.run(["luau-analyze", *names], cwd=root / "tab", capture_output=True, text=True).stdout
            bad = [line for line in out.splitlines() if "SyntaxError" in line]
            assert not bad, "\n".join(bad)
        if os.environ.get("PINS_KEEP"):
            keep = scratch / "pins-patch-kept"
            shutil.rmtree(keep, ignore_errors=True)
            shutil.copytree(root / "tab", keep)
            print("kept", keep)
    print("pins_patch_test ok")


if __name__ == "__main__":
    main()
