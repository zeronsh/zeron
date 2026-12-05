"""The key a cached Zeron program is kept by (scripts/zgx-runtime-key.py): it
changes with whatever the build reads, and with nothing else.

  python3 -m unittest scripts/tests/test_runtime_key.py
"""

import os
import subprocess
import sys
import tempfile
import unittest

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "zgx-runtime-key.py")
# What a build reads, so two builds that differ in it are two programs.
READ = {
    "RUSTFLAGS": "-Ctarget-cpu=native",
    "CARGO_ENCODED_RUSTFLAGS": "-Copt-level=1",
    "CARGO_BUILD_RUSTFLAGS": "-Copt-level=1",
    "CARGO_BUILD_TARGET": "x86_64-unknown-linux-musl",
    "CARGO_PROFILE_RELEASE_LTO": "off",
    "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER": "clang",
    "RUSTC_WRAPPER": "/bin/true",
    "CFLAGS": "-O0",
    "CFLAGS_aarch64_apple_darwin": "-O0",
    "CXXFLAGS": "-O0",
    "TARGET_CXXFLAGS": "-O0",
    "CC": "cc",
    "CXX_aarch64_apple_darwin": "clang++",
    "LDFLAGS": "-L/nowhere",
    "LUAU_CXXFLAGS": "-DNDEBUG",
    "SDKROOT": "/nowhere.sdk",
    "MACOSX_DEPLOYMENT_TARGET": "13.0",
    "PKG_CONFIG_PATH": "/nowhere",
    "ZERON_ENGINE_VERSION": "9.9.9",
    "ZERON_BETA_VERSION": "9.9.9-beta.1",
}
# What says nothing of the program.
UNREAD = {
    "CARGO_TARGET_DIR": "/nowhere",
    "CARGO_BUILD_TARGET_DIR": "/nowhere",
    "CARGO_BUILD_JOBS": "2",
    "CARGO_INCREMENTAL": "0",
    "CARGO_TERM_COLOR": "never",
    "ZGX_CACHE": "/nowhere",
    "TERM": "dumb",
}


class RuntimeKey(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = os.path.join(self.dir.name, "outer", "zeron")
        self.home = os.path.join(self.dir.name, "cargo-home")
        os.makedirs(self.home)
        self.write("apps/zgx/src/main.rs", "fn main() {}")
        self.write("apps/zgx/ui/app.luau", "return 1")
        self.write(".gitignore", "target/\n")
        self.git("init", "-q")
        self.git("add", ".")

    def tearDown(self):
        self.dir.cleanup()

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

    def write(self, rel, text):
        path = os.path.join(self.root, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as file:
            file.write(text)

    def key(self, how="release beta", **given):
        env = {name: os.environ[name] for name in ("PATH", "HOME", "RUSTUP_HOME") if name in os.environ}
        env.setdefault("RUSTUP_HOME", os.path.expanduser("~/.rustup"))
        env.update(CARGO_HOME=self.home, **given)
        run = subprocess.run([sys.executable, SCRIPT, self.root, how], env=env, capture_output=True, text=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        return run.stdout.strip()

    def test_the_environment_a_build_reads_is_in_it(self):
        plain = self.key()
        same = [name for name, value in READ.items() if self.key(**{name: value}) == plain]
        self.assertEqual(same, [], "one program for two builds")

    def test_what_a_build_does_not_read_is_not(self):
        plain = self.key()
        moved = [name for name, value in UNREAD.items() if self.key(**{name: value}) != plain]
        self.assertEqual(moved, [], "built again for nothing")

    def test_an_empty_variable_is_not_an_unset_one(self):
        # (RUSTFLAGS="" overrides a config's flags, where none doesn't.)
        self.assertNotEqual(self.key(RUSTFLAGS=""), self.key())

    def test_cargo_settings_outside_the_repository_are_in_it(self):
        plain = self.key()
        for at in (self.home, os.path.join(self.dir.name, "outer", ".cargo")):
            os.makedirs(at, exist_ok=True)
            config = os.path.join(at, "config.toml")
            with open(config, "w") as file:
                file.write('[build]\nrustflags = ["-Copt-level=1"]\n')
            self.assertNotEqual(self.key(), plain, at)
            os.remove(config)
            self.assertEqual(self.key(), plain)

    def test_sources_are_in_it_and_what_ships_as_files_is_not(self):
        plain = self.key()
        self.write("apps/zgx/ui/app.luau", "return 2")
        self.write("target/debug/x", "built")
        self.assertEqual(self.key(), plain)
        # One git doesn't track yet is compiled all the same.
        self.write("apps/zgx/src/new.rs", "")
        untracked = self.key()
        self.assertNotEqual(untracked, plain)
        self.write("apps/zgx/src/main.rs", "fn main() { }")
        self.assertNotEqual(self.key(), untracked)

    def test_where_the_checkout_is_is_not(self):
        plain = self.key()
        moved = os.path.join(self.dir.name, "deeper", "and", "deeper", "zeron")
        os.makedirs(os.path.dirname(moved))
        os.rename(self.root, moved)
        self.root = moved
        self.assertEqual(self.key(), plain)

    def test_how_it_is_built_is_in_it(self):
        self.assertNotEqual(self.key("release beta --target a"), self.key("release beta"))


if __name__ == "__main__":
    unittest.main()
