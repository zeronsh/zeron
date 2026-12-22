"""ui_audit flags only what lanes add. Run: python3 -B design-lab/tests/ui_audit_test.py"""
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "parity"))
import ui_audit  # noqa: E402

SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))

OLD_SHELL = '''local x = Kit.icon_btn(L, { icon = "x" })
local t = ui.text { "Old · text" }
rail_btn({ id = "tool-old", label = "Old" })
'''


class Audit(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="ui-audit-", dir=SCRATCH))
        self.base, self.root = self.tmp / "base", self.tmp / "root"
        for d in (self.base, self.root):
            (d / "tab").mkdir(parents=True)
            (d / "tab/shell.luau").write_text(OLD_SHELL)
            (d / "tab/old.luau").write_text('local a = ui.div { id = "shared-id" }\n')

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def run_audit(self):
        return ui_audit.audit(self.root, self.base)

    def test_existing_code_is_ignored(self):
        self.assertEqual(self.run_audit(), [])

    def test_new_problems(self):
        (self.root / "tab/shell.luau").write_text(OLD_SHELL + 'rail_btn({ id = "tool-new", label = "New" })\n')
        (self.root / "tab/lane.luau").write_text('''
local a = Kit.icon_btn(L, { icon = "plus", on_click = f })
local b = Kit.icon_btn(L, { icon = "plus", label = "Add page", on_click = f })
local c = ui.button { on_click = f, ui.text { "Go" } }
local d = ui.text { "Next → page", text_size = 9 }
local e = ui.div { id = "shared-id", bg = "#ff0000" }
local tab = { page = { plugin = "design-lab", id = "shared-id" } }
local acts = { { label = "Bold", keys = { "Ctrl", "B" } }, { label = "Find", keys = { "Ctrl", "F" } } }
''')
        (self.root / "tab/other.luau").write_text('local k = { label = "Bolder", keys = { "B", "Ctrl" } }\n')
        msgs = [(f["level"], f["file"], f["message"]) for f in self.run_audit()]
        text = "\n".join(m[2] for m in msgs)
        self.assertEqual(sum("button without label" in m[2] for m in msgs), 2, text)
        self.assertIn("symbol typed as UI text: 'Next → page'", text)
        self.assertIn("new rail or top bar button", text)
        self.assertIn("element id 'shared-id' also defined in tab/old.luau", text)
        self.assertEqual(text.count("element id"), 1)
        self.assertIn("keys ctrl+f are bound by the editor", text)
        self.assertIn("keys b+ctrl also claimed", text)
        self.assertIn(("warn", "tab/lane.luau", 'hard-coded colour bg = "#ff0000"; use an L token'), msgs)
        self.assertIn("text_size 9 is below 11", text)
        self.assertEqual(ui_audit.main(["--root", str(self.root), "--base", str(self.base)]), 1)


if __name__ == "__main__":
    unittest.main()
