#!/usr/bin/env python3
"""Deterministically remove always_remove paths and clear their merge conflicts."""

from __future__ import annotations

import argparse
import json
import pathlib
import shutil
import sys
from typing import Any

SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from policy import (  # noqa: E402
    get_unmerged_paths,
    git_run,
    is_excluded,
    load_policy,
    normalize_rel_path,
)


def _prune_empty_parents(root: pathlib.Path, target: pathlib.Path) -> None:
    current = target if target.is_dir() else target.parent
    root_resolved = root.resolve()
    while current.exists():
        try:
            current_resolved = current.resolve()
        except OSError:
            break
        if current_resolved == root_resolved or root_resolved not in current_resolved.parents:
            break
        try:
            current.rmdir()
        except OSError:
            break
        current = current.parent


def _collect_candidate_paths(repo_root: pathlib.Path, policy: dict[str, Any]) -> tuple[list[str], list[str]]:
    """Return (excluded_index_or_tree_paths, excluded_unmerged_paths)."""
    unmerged = get_unmerged_paths(repo_root)
    excluded_unmerged = sorted(p for p in unmerged if is_excluded(p, policy))

    tracked = git_run(repo_root, ["ls-files", "-z"]).stdout.split("\0")
    untracked = git_run(
        repo_root, ["ls-files", "--others", "--exclude-standard", "-z"]
    ).stdout.split("\0")

    matched: set[str] = set(excluded_unmerged)
    for raw in tracked + untracked:
        if not raw:
            continue
        if is_excluded(raw, policy):
            matched.add(raw)

    # Also check direct filesystem presence of always_remove paths (e.g. ignored or empty dirs).
    for pattern in policy.get("always_remove", []):
        norm_pat = normalize_rel_path(pattern).rstrip("/")
        if not norm_pat or any(ch in norm_pat for ch in "*?["):
            continue
        candidate = repo_root / norm_pat
        if candidate.exists() or candidate.is_symlink():
            matched.add(norm_pat)

    return sorted(matched), excluded_unmerged


def apply_exclusions(
    repo_root: pathlib.Path | str,
    policy: dict[str, Any],
) -> dict[str, Any]:
    root = pathlib.Path(repo_root).resolve()
    matched_paths, excluded_unmerged = _collect_candidate_paths(root, policy)

    if matched_paths:
        for rel in matched_paths:
            if not (root / rel).parent.resolve().is_relative_to(root):
                raise ValueError(f"Excluded path has a parent outside the repository: {rel}")
        # Remove from git index (including unmerged stages) in batches to avoid ARG_MAX.
        batch_size = 200
        for idx in range(0, len(matched_paths), batch_size):
            batch = matched_paths[idx : idx + batch_size]
            git_run(root, ["rm", "-rf", "--ignore-unmatch", "--", *batch])

        # Clean up any leftover untracked files, symlinks, or empty parent directories.
        for rel in matched_paths:
            full = root / rel
            if full.is_symlink() or full.is_file():
                full.unlink(missing_ok=True)
            elif full.is_dir():
                shutil.rmtree(full)
            _prune_empty_parents(root, full)

    remaining_conflicts = get_unmerged_paths(root)
    return {
        "removed_paths": matched_paths,
        "resolved_conflicts": excluded_unmerged,
        "remaining_conflicts": remaining_conflicts,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Apply .fork/sync-policy.yml always_remove rules to the repository."
    )
    parser.add_argument("--repo-root", default=".", help="Repository root path")
    parser.add_argument(
        "--policy",
        default=None,
        help="Path to sync-policy.yml (defaults to <repo-root>/.fork/sync-policy.yml)",
    )
    parser.add_argument("--json", action="store_true", help="Output result as JSON")
    args = parser.parse_args(argv)

    repo_root = pathlib.Path(args.repo_root).resolve()
    policy_path = pathlib.Path(args.policy) if args.policy else repo_root / ".fork/sync-policy.yml"
    policy = load_policy(policy_path)
    result = apply_exclusions(repo_root, policy)

    if args.json:
        print(json.dumps(result, indent=2, ensure_ascii=False))
    else:
        print(
            f"Removed {len(result['removed_paths'])} excluded path(s); "
            f"cleared {len(result['resolved_conflicts'])} excluded conflict(s); "
            f"{len(result['remaining_conflicts'])} conflict(s) remaining."
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
