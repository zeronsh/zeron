"""prune_caches.py: which Actions cache entries ci-caches.yml deletes."""

import pathlib
import re
import sys
import unittest

HERE = pathlib.Path(__file__).resolve().parent
# The repository's root (zeron's): zgx is its `zgx/`.
TOP = HERE.parents[2]
sys.path.insert(0, str(HERE))

import prune_caches  # noqa: E402

RUST = prune_caches.RUST_PREFIX


def steps(text):
    """Each step of a workflow or action: its `- ` line to the next."""
    return re.split(r"\n(?=\s*- )", text)


def saved_keys(text):
    """(action, key) of each cache step: actions/cache's `key`, rust-cache's `prefix-key`."""
    for step in steps(text):
        action = re.search(r"uses: (actions/cache|Swatinem/rust-cache)\b", step)
        if action:
            field = "key" if action.group(1) == "actions/cache" else "prefix-key"
            key = re.search(rf"^\s*{field}:\s*(.+?)\s*$", step, re.M)
            yield action.group(1), key.group(1).strip("'\"") if key else None


class PruneTests(unittest.TestCase):
    def entry(self, id_, key, created, ref="refs/heads/main"):
        return {"id": id_, "key": key, "ref": ref, "createdAt": created}

    def test_prune(self):
        entries = [
            self.entry(1, f"{RUST}-linux-Linux-x64-43996dc4-2db137b3", "2026-11-11T18:41:50Z"),
            self.entry(2, f"{RUST}-linux-Linux-x64-43996dc4-fc4dc2da", "2026-11-11T20:57:10Z"),
            # A compiler update (new environment hash) supersedes too.
            self.entry(3, f"{RUST}-linux-Linux-x64-11111111-fc4dc2da", "2026-11-01T10:00:00Z"),
            self.entry(4, f"{RUST}-perf-gate-perf-Linux-x64-43996dc4-fc4dc2da", "2026-11-11T21:05:42Z"),
            self.entry(5, f"{RUST}-windows-Windows_NT-x64-19d81eeb-ce0b94eb", "2026-11-11T21:15:23Z"),
            self.entry(6, f"{RUST}-windows-Windows_NT-x64-19d81eeb-fc4dc2da", "2026-11-11T19:43:18Z"),
            self.entry(7, "apt-perf-X64-2026-11", "2026-11-11T20:37:09Z", "refs/pull/1882/merge"),
            self.entry(8, f"{RUST}-dry-run-Linux-x64-43996dc4-fc4dc2da", "2026-11-10T00:00:00Z", "refs/tags/v0.1.10"),
            self.entry(9, "apt-perf-X64-2026-11", "2026-11-04T16:18:36Z"),
            self.entry(10, "gate-bin-0123abcd", "2026-11-11T21:00:00Z"),
            self.entry(11, "gate-bin-4567ef01", "2026-11-11T20:00:00Z"),
        ]
        deleted = dict(prune_caches.to_delete(entries))
        self.assertEqual(sorted(deleted), [1, 3, 6, 7, 8])
        self.assertIn("43996dc4-fc4dc2da", deleted[1])
        self.assertIn("refs/pull/1882/merge", deleted[7])

    def test_newest_perf_binaries_kept(self):
        entries = [self.entry(i, f"gate-bin-{i:040x}", f"2026-11-11T{i:02d}:00:00Z") for i in range(12)]
        entries.append(self.entry(99, "gate-bin-abc", "2026-11-11T23:00:00Z", "refs/pull/5/merge"))
        deleted = dict(prune_caches.to_delete(entries))
        self.assertEqual(sorted(deleted), [0, 1, 2, 3, 99])  # the newest 8 of main's stay

    def test_zerons_entries_are_never_touched(self):
        """The cache is zeron's too: its entries stay whatever their ref, age or number."""
        zerons = [
            # rust-cache's default prefix: zeron's (its windows-ci-setup's key is
            # what zgx's windows job's was), older and newer, main and not.
            ("v0-rust-windows-Windows_NT-x64-19d81eeb-ce0b94eb", "refs/heads/main"),
            ("v0-rust-windows-Windows_NT-x64-19d81eeb-fc4dc2da", "refs/heads/main"),
            ("v0-rust-macos-native-Darwin-arm64-1d331f2e-fc4dc2da", "refs/pull/7/merge"),
            ("ci-linux-v1-core-Linux-x64-43996dc4-fc4dc2da", "refs/heads/main"),
            ("ci-linux-v1-core-Linux-x64-43996dc4-2db137b3", "refs/heads/main"),
            ("apt-debs-v1-core-dc6eae39", "refs/pull/7/merge"), ("ci-pass-3-android-abc123-apk", "refs/pull/7/merge"),
            ("zgx-cli-Linux-X64-0123abcd", "refs/pull/7/merge"), ("zgx-ghostty-dc6eae39", "refs/heads/main"),
            ("node-cache-Linux-x64-npm-0123", "refs/pull/7/merge"), ("setup-python-Linux-x64-3.12", "refs/tags/v1"),
        ]
        entries = [self.entry(i, key, f"2026-11-11T{i:02d}:00:00Z", ref) for i, (key, ref) in enumerate(zerons)]
        entries += [self.entry(100 + i, f"gate-bin-u24-{i:040x}", f"2026-11-10T{i:02d}:00:00Z") for i in range(12)]
        deleted = dict(prune_caches.to_delete(entries))
        self.assertEqual(sorted(deleted), [100, 101, 102, 103])  # zgx's oldest perf binaries alone
        for key, _ in zerons:
            self.assertFalse(prune_caches.ours(key), key)

    def test_workflows_save_only_what_is_ours(self):
        """Every cache zgx's workflows save is `ours`; none zeron's workflows save is."""
        workflows = TOP / ".github/workflows"
        if not (workflows / "zgx-framework-ci.yml").is_file():
            self.skipTest("no full checkout (the plan job's sparse one needs .github/workflows)")
        checked = 0
        files = [*workflows.glob("*.yml"), *(TOP / ".github/actions").glob("*/action.yml")]
        for path in files:
            zgx = path.name.startswith("zgx-framework-")
            for action, key in saved_keys(path.read_text(encoding="utf-8")):
                where = f"{path.name}: {action} {key}"
                if action == "Swatinem/rust-cache":
                    # rust-cache keys start with its prefix-key (v0-rust when none).
                    self.assertEqual(key == RUST, zgx, where)
                elif key and not key.startswith("${{"):
                    self.assertEqual(prune_caches.ours(key), zgx, where)
                checked += zgx
        self.assertGreater(checked, 5)

    def test_family(self):
        self.assertEqual(prune_caches.family(f"{RUST}-macos-Darwin-arm64-1d331f2e-fc4dc2da"),
                         f"{RUST}-macos-Darwin-arm64")
        self.assertIsNone(prune_caches.family("v0-rust-macos-Darwin-arm64-1d331f2e-fc4dc2da"))  # zeron's
        self.assertIsNone(prune_caches.family("apt-X64-2026-11-dc6eae39"))
        self.assertIsNone(prune_caches.family("luau-tools-stylua-2.6.0-luau-lsp-1.70.1-linux-x86_64"))


if __name__ == "__main__":
    unittest.main()
