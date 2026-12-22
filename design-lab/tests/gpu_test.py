"""Validate every assembled GPU material, with real uniform literals and ZGX bindings."""

import subprocess
import sys
import unittest
from pathlib import Path

LAB = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(LAB))
from gpu_build import CHECK, run


class NativeShaders(unittest.TestCase):
    def test_corpus(self):
        result = subprocess.run(
            [
                "luau",
                LAB / "tests/gpu_test.luau",
                "-a",
                (LAB / "overlay/tab/gpu.luau").read_text(),
                (LAB / "overlay/tab/backdrop.luau").read_text(),
            ],
            capture_output=True,
            check=False,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout[-300:])
        shaders = result.stdout.split("===WGSL===")[1:]
        self.assertGreaterEqual(len(shaders), 6)
        host = LAB / "build/native-5894521/crates/zgx-gpu/src"
        prefix = (host / "draw.wgsl").read_text() if host.exists() else ""
        if host.exists():
            self.assertIn(
                "var<private> zgx_readable:vec4<f32>;", (host / "lib.rs").read_text()
            )
        for i, shader in enumerate(shaders):
            with self.subTest(i=i):
                run(prefix + CHECK + shader, "check")
        print(f"Validated {len(shaders)} GPU configurations")


if __name__ == "__main__":
    unittest.main()
