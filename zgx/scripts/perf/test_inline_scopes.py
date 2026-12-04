"""inline_scopes.py's reading of MIR and its lines: which functions' scopes
and sizes it finds, and which changes fail (the counts of #1740 and #1824).

    python3 scripts/perf/test_inline_scopes.py -v
"""
import contextlib
import io
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import inline_scopes  # noqa: E402

MIR = """\
fn scene::<impl at crates/zgx/src/scene.rs:3150:1: 3150:11>::walk(_1: &Scene) -> () {
    debug self => _1;
    scope 1 (inlined Scene::node) {
        scope 2 (inlined <Node as Deref>::deref) {
        }
    }
    scope 3 (inlined Scene::node) {
    }
    bb0: {
        return;
    }
}

fn scene::<impl at crates/zgx/src/scene.rs:9000:1: 9000:11>::walk(_1: &Scene) -> () {
    bb0: {
        return;
    }
}

fn batches(_1: &[u32]) -> usize {
    bb0: {
        return;
    }
}
"""


class ReadTests(unittest.TestCase):
    def test_scopes_by_function_and_impl_lines_dropped(self):
        found, lines = inline_scopes.scopes(MIR)
        walk = "scene::<impl in crates/zgx/src/scene.rs>::walk"
        self.assertEqual(found[walk], ["Scene::node", "<Node as Deref>::deref", "Scene::node"])
        # A second function of the same name is told apart, not merged.
        self.assertEqual(found[walk + "#2"], [])
        self.assertEqual(found["batches"], [])
        self.assertEqual(lines["batches"], 4)

    def test_callees_gained_and_lost_by_count(self):
        gained, lost = inline_scopes.changed(["a", "a", "b"], ["a", "c"])
        self.assertEqual(gained, "c")
        self.assertEqual(lost, "a, b")


class DumpTests(unittest.TestCase):
    def dump_found(self, rel):
        # The build is stubbed: the dump is placed where that cargo writes it.
        with tempfile.TemporaryDirectory() as tmp:
            target = pathlib.Path(tmp)
            path = target / rel
            path.parent.mkdir(parents=True)
            path.write_text("fn found() -> () {}\n")
            with mock.patch.object(inline_scopes.subprocess, "run"):
                return inline_scopes.mir(target, "zgx-gpu", target)

    def test_cargo_1_99_deps_dump(self):
        self.assertIn("found", self.dump_found("release/deps/zgx_gpu-0123abcd.mir"))

    def test_cargo_1_100_build_dir_dump(self):
        # 1.100 names the folder by package (hyphens) and the dump by crate (underscores).
        self.assertIn("found", self.dump_found("release/build/zgx-gpu/0123abcd/out/zgx_gpu-0123abcd.mir"))


class VerdictTests(unittest.TestCase):
    def test_1740_lost_scopes_fail(self):
        self.assertIn("inlines 411 scopes, 520 recorded", inline_scopes.verdict(520, 5495, 411, 5583))

    def test_1824_grown_body_fails(self):
        self.assertIn("grew to 136 lines from 69", inline_scopes.verdict(1, 69, 5, 136))

    def test_small_changes_pass(self):
        # Within the slack of scopes, and growth under either line.
        self.assertEqual(inline_scopes.verdict(520, 5495, 518, 5495), "")
        self.assertEqual(inline_scopes.verdict(0, 39, 0, 69), "")
        self.assertEqual(inline_scopes.verdict(300, 3000, 300, 3600), "")
        # Gaining scopes is no failure.
        self.assertEqual(inline_scopes.verdict(506, 5366, 520, 5400), "")


class BuildTests(unittest.TestCase):
    def test_the_tree_measured_is_newer_than_what_the_gate_built(self):
        # The gate's target built the base last: each file of the tree
        # measured is touched first, or cargo builds on the base's crates.
        with tempfile.TemporaryDirectory() as root:
            subprocess.run(["git", "init", "-q", root], check=True)
            tracked = pathlib.Path(root, "crates", "zgx", "src", "lib.rs")
            tracked.parent.mkdir(parents=True)
            tracked.write_text("pub fn f() {}\n")
            untracked = pathlib.Path(root, "scratch.rs")
            untracked.write_text("")
            subprocess.run(["git", "-C", root, "add", str(tracked)], check=True)
            for file in (tracked, untracked):
                os.utime(file, (1_000_000, 1_000_000))
            seen = []
            with mock.patch.object(inline_scopes, "mir",
                                   lambda *_: seen.append(tracked.stat().st_mtime) or ""):
                inline_scopes.measure(root, pathlib.Path(root, "target"), {("zgx", "f")}, ("zgx",))
            self.assertEqual(len(seen), 1)
            self.assertGreater(seen[0], 1_000_000)
            self.assertEqual(untracked.stat().st_mtime, 1_000_000)


class BaseTests(unittest.TestCase):
    HOT = "scene::<impl in crates/zgx/src/scene.rs>::walk"

    def commit(self, repo, root, callees):
        """A commit of `repo` whose `walk` (in its tree `root`) inlines
        `callees` (cargo's stand-in reads them back); its sha."""
        lib = root / "crates/zgx/src/lib.rs"
        lib.parent.mkdir(parents=True, exist_ok=True)
        lib.write_text("".join(f"{name}\n" for name in callees))
        git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t"]
        if not (repo / ".git").exists():
            subprocess.run(["git", "init", "-q", str(repo)], check=True)
        subprocess.run([*git, "add", "-A"], check=True)
        subprocess.run([*git, "commit", "-qm", "x"], check=True)
        return subprocess.run([*git, "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()

    def said(self, target, prefix=""):
        """What the check prints, run as CI runs it: from the tree (at
        `prefix` in its repository), with `--target` and `--base`, on two
        commits that inline differently. Cargo's stand-in writes the MIR of
        the tree it runs in under CARGO_TARGET_DIR, from that tree if it is
        relative."""
        real = subprocess.run

        def run(command, *args, **options):
            if command[0] != "cargo":
                return real(command, *args, **options)
            tree = pathlib.Path(options["cwd"]).resolve()
            out = tree / options["env"]["CARGO_TARGET_DIR"] / "release/build/zgx/0123/out"
            out.mkdir(parents=True, exist_ok=True)
            names = (tree / "crates/zgx/src/lib.rs").read_text().split("\n")[:-1]
            scopes = "".join(f"    scope {i} (inlined {name}) {{\n" for i, name in enumerate(names, 1))
            (out / "zgx-0123.mir").write_text(
                "fn scene::<impl at crates/zgx/src/scene.rs:1:1: 1:2>::walk(_1: &S) -> () {\n" + scopes + "}\n")

        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp).resolve() / "head"
            root = repo / prefix
            closure = "Option::<u8>::map::<u8, {closure@crates/zgx/src/scene.rs:%d:3: %d:9}>"
            base = self.commit(repo, root, ["kept", closure % (10, 10), "lost", "lost", "lost", "lost"])
            self.commit(repo, root, ["kept", closure % (12, 12), "gained"])
            record = repo.parent / "list.txt"
            record.write_text(f"# rustc 1.0\nzgx\t6\t7\t{self.HOT}\n")
            printed, here = io.StringIO(), os.getcwd()
            argv = ["inline_scopes.py", "--root", str(root), "--list", str(record),
                    "--target", str(target), "--base", base]
            with mock.patch.object(inline_scopes.subprocess, "run", run), \
                    mock.patch.object(inline_scopes, "rustc", lambda _: "rustc 1.0"), \
                    mock.patch.object(sys, "argv", argv), \
                    contextlib.redirect_stdout(printed), contextlib.redirect_stderr(printed):
                os.chdir(root)
                try:
                    with self.assertRaises(SystemExit):
                        inline_scopes.main()
                finally:
                    os.chdir(here)
            return printed.getvalue()

    def named(self, target, prefix=""):
        said = self.said(target, prefix)
        self.assertIn("inlines 3 scopes, 6 recorded", said)
        # The closure, moved two lines, is no change.
        self.assertIn("inlines now gained; no longer lost x4\n", said)

    def test_a_relative_target_reads_the_base_from_its_own_build(self):
        # CI's `--target target/perf-gate`: cargo, run in the base's tree,
        # built under it, and the head's MIR was read in its place.
        self.named(pathlib.Path("target/perf-gate"))

    def test_an_absolute_target_reads_the_base_from_its_own_build(self):
        with tempfile.TemporaryDirectory() as target:
            self.named(pathlib.Path(target).resolve() / "perf-gate")

    def test_the_base_is_zgx_in_its_worktree(self):
        # zgx is zeron's `zgx/`: the base's worktree is the whole repository.
        self.named(pathlib.Path("target/perf-gate"), "zgx")


if __name__ == "__main__":
    unittest.main()
