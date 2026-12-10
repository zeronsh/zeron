#!/usr/bin/env python3
"""Validate a sync bundle against the trusted base without checking it out."""

from __future__ import annotations

import os
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

from policy import git_run, load_policy  # noqa: E402
from risk_check import assess_risk  # noqa: E402
from sync_upstream import _fetch_upstream_target  # noqa: E402


def check_candidate(root, bundle, *, base_sha, target_sha, candidate_sha, branch, upstream_ref=None):
    if not all(re.fullmatch(r"[0-9a-f]{40}", sha) for sha in (base_sha, target_sha, candidate_sha)):
        raise ValueError("Sync publication requires full commit SHAs")
    if git_run(root, ["rev-parse", "HEAD"]).stdout.strip() != base_sha:
        raise ValueError("main advanced during sync. Re-run against the new base commit.")
    policy = load_policy(root / ".fork/sync-policy.yml")
    upstream = policy["upstream"]
    prefix = upstream.get("sync_branch_prefix", "sync/upstream-")
    if branch != f"{prefix}{target_sha[:12]}":
        raise ValueError("Unexpected sync branch for the upstream commit")
    git_run(root, ["check-ref-format", f"refs/heads/{branch}"])
    mirror = upstream.get("mirror_branch", "upstream-mirror")
    git_run(root, ["check-ref-format", f"refs/heads/{mirror}"])
    if mirror == "main" or mirror == branch:
        raise ValueError("Mirror ref must be separate from main and the sync branch")
    expected_target = _fetch_upstream_target(
        root, upstream["repository"], upstream_ref or upstream["branch"], upstream["branch"],
    )
    if expected_target != target_sha:
        raise ValueError("Upstream ref advanced during sync. Re-run against the new target commit.")
    git_run(root, ["fetch", "--no-tags", "--", str(bundle.resolve()), f"refs/heads/{branch}"])
    imported = git_run(root, ["rev-parse", "FETCH_HEAD^{commit}"]).stdout.strip()
    parents = git_run(root, ["rev-list", "--parents", "-n1", imported]).stdout.split()
    if parents != [candidate_sha, base_sha, target_sha]:
        raise ValueError("Sync bundle does not match the verified commit and its expected parents")

    risk = assess_risk(root, policy, base_ref=base_sha, head_ref=imported)
    categories = risk["matched_categories"]
    blocked = {"automation_policy", "new_workflows", "protected_paths"}.intersection(categories)
    return {
        "publish": not blocked,
        "low_risk": risk["auto_merge_allowed"],
        "mirror_branch": mirror,
    }


def main() -> None:
    result = check_candidate(
        pathlib.Path.cwd(), pathlib.Path(sys.argv[1]),
        base_sha=os.environ["BASE_SHA"], target_sha=os.environ["TARGET_SHA"],
        candidate_sha=os.environ["CANDIDATE_SHA"], branch=os.environ["SYNC_BRANCH"],
        upstream_ref=os.environ.get("INPUT_REF", "").strip() or None,
    )
    with pathlib.Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
        for key in ("publish", "low_risk"):
            output.write(f"{key}={'true' if result[key] else 'false'}\n")
        output.write(f"mirror_branch={result['mirror_branch']}\n")


if __name__ == "__main__":
    main()
