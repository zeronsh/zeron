"""Exercise the device-pixel budget in the assembled Play transition."""
from pathlib import Path
import subprocess
import tempfile
import unittest

LAB = Path(__file__).resolve().parents[1]


class PlayResolution(unittest.TestCase):
    def test_physical_budget(self):
        source = (LAB / "build/design-lab/tab/play.luau").read_text()
        start = source.index("local density = z * dev.scale")
        end = source.index("spec.res = res", start)
        check = """
local function resolution(w,h,z,scale)
    local U,dev = {w=w,h=h}, {scale=scale}
""" + source[start:end] + """
    return res
end
assert(resolution(475,545,1,1.5) == 1)
assert(resolution(1000,1000,1,2) == 1)
assert(resolution(2000,2000,1,2) == 0.5)
assert(resolution(4096,10,2,1) == 0.5)
assert(resolution(10,4096,2,1) == 0.5)
assert(resolution(0,0,0,2) == 1)
"""
        with tempfile.TemporaryDirectory() as scratch:
            script = Path(scratch) / "check.luau"
            script.write_text(check)
            subprocess.run(["luau", script], check=True)


if __name__ == "__main__":
    unittest.main()
