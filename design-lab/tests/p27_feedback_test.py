#!/usr/bin/env python3
"""Lane 27 (feedback, audit 200-205) against an assembled plugin: the parity
loader applies lanes 01 and 27 to a private copy, every hook lands exactly once,
a re-run is a no-op, the manifest gains design_comments, every Luau file
compiles, and tests/thread_feedback_test.luau passes on the patched engine.

Run from the checkout root:
  python3 -B design-lab/tests/p27_feedback_test.py [--src ASSEMBLED_PLUGIN]
The copy goes under $DEVTMP (default ~/Documents/dev/tmp) and is removed after."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent.parent
DEFAULT_SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"

EXPECT = {
    "tab/shell.luau": ['require("./thread_panel").new(', "pin_tool.feedback = feedback",
                       "(if feedback then feedback.List else CommentsUI.List)", "feedback = feedback,",
                       'id = "left-tab-comments-unread"', 'require("./thread_panel").Mirrors',
                       "feedback.markers_hidden() and not pin_tool.active()"],
    "tab/comments_ui.luau": ["o.feedback.thread_extra(o, t)", "o.feedback.after_reply(t)", "feedback = o.feedback,"],
    "tab/pin_tool.luau": ["c.feedback.move_press(loc)", "c.feedback.cancel_move()", "pcall(c.feedback.capture, p, r)"],
    "engine/agent.luau": ['env.CreateComment = api("CreateComment"', 'env.ReopenComment = api("ReopenComment"',
                          'opts.status == "resolved" or opts.status == "all"'],
    "engine/guide_text.luau": ["`CreateComment(layerOrScreen, text, { x, y }?)`"],
    "engine/review.luau": ["Comments.feedback_files.pack", "local function guest_author(a: any): boolean", "local author = author_label(t.author)", "local ra = author_label(r.author)", "continue -- (lane 27) a guest's reply stays with its link", "if guest_author(t.author) then", "local function team_ids(did: string)", "local function mark_internal(did: string, id: string)", "private[t.id] and opts.internal ~= true", "merge_private[pin.thread or pin.id]", "c.internal = if t.internal == true then true else nil", "commentAssets = if #pics > 0 then pics else nil,", "Comments.feedback_files.clean_assets(bundle.commentAssets", "Comments.feedback_files.clean(t.files)",
                           "Comments.feedback_files.clean(r.files)", "result.pictures = pics", "_id = t.id", "_id = x.id"],
    "tab/parity_ext_index.luau": ['require("./ext/p27_feedback")'],
    "engine/parity_ext_index.luau": ['require("./ext/p27_feedback")'],
}
# (the Mirrors check appears twice: the hidden test inside it repeats a phrase)
COUNTS = {("tab/shell.luau", "feedback.markers_hidden() and not pin_tool.active()"): 2,
          ("engine/review.luau", "mark_internal(d.did, "): 2,
          ("engine/review.luau", " = team_ids(d.did)"): 3}


def run(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, **kw)
    return r.returncode, r.stdout + r.stderr


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--src", type=Path, default=DEFAULT_SRC)
    a = p.parse_args()
    if not (a.src / "zeron-plugin.json").is_file():
        print(f"SKIP: no assembled plugin at {a.src}")
        return
    scratch = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch, prefix="p27-test-") as tmp:
        tmp = Path(tmp)
        code, out = run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(a.src),
                         "--out", str(tmp), "--only", "01,27", "--analyze"])
        print(out, end="")
        assert code == 0, "loader failed"
        root = tmp / "design-lab"
        for rel, wants in EXPECT.items():
            text = (root / rel).read_text()
            for w in wants:
                n = COUNTS.get((rel, w), 1)
                assert text.count(w) == n, f"{rel}: {w!r} x{text.count(w)}, want {n}"
        m = json.loads((root / "zeron-plugin.json").read_text())
        tools = {t["name"]: t for t in m["tools"]}
        assert "design_comments" in tools, "design_comments not registered"
        props = tools["design_comments"]["input"]["properties"]
        for k in ("did", "action", "threadId", "nodeId", "body", "status", "base64"):
            assert k in props, f"design_comments lacks {k}"
        assert tools["design_comments"]["input"]["required"] == ["did"]
        assert "CreateComment" in tools["design_execute"]["description"]
        assert "network" not in m["permissions"]
        # a second run on the same copy changes nothing
        sys.path.insert(0, str(HERE / "parity"))
        sys.path.insert(0, str(HERE))
        from build import patch  # noqa: E402
        import p27_feedback  # noqa: E402
        before = {rel: (root / rel).read_text() for rel in EXPECT}
        p27_feedback.apply(root, patch)
        for rel, text in before.items():
            assert (root / rel).read_text() == text, f"{rel} changed on a second apply"
        # runtime tests on the patched engine (luau requires real folders)
        (tmp / "build").mkdir()
        shutil.move(str(root), str(tmp / "build/design-lab"))
        (tmp / "tests").mkdir()
        for name in ("review_support.luau", "thread_feedback_test.luau", "review_test.luau"):
            shutil.copy(HERE / "tests" / name, tmp / "tests" / name)
        code, out = run(["luau", "tests/thread_feedback_test.luau"], cwd=tmp)
        print(out, end="")
        assert code == 0 and "0 failed" in out and "SKIP" not in out, "thread_feedback_test.luau failed"
        # the base .zreview suite still passes on the patched engine/review.luau
        code, out = run(["luau", "tests/review_test.luau"], cwd=tmp)
        print(out.splitlines()[-1] if out.strip() else out)
        assert code == 0 and " 0 failed" in out, "review_test.luau failed on the patched review.luau:\n" + out[-3000:]
        # the Comments tab, card, palette and inspector under a fake ui (assembled sources)
        tab = tmp / "build/design-lab/tab"
        code, out = run(["luau", str(HERE / "tests/thread_panel_test.luau"), "-a",
                         (tab / "thread_panel.luau").read_text(), (tab / "ext/p27_feedback.luau").read_text()])
        print(out, end="")
        assert code == 0 and "0 failed" in out, "thread_panel_test.luau failed"
    print("p27_feedback_test ok")


if __name__ == "__main__":
    main()
