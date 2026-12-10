#!/usr/bin/env python3
"""Deterministic risk classification and fork diff telemetry."""

from __future__ import annotations

import argparse
import json
import pathlib
import sys
from typing import Any

SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from policy import (  # noqa: E402
    git_run,
    is_excluded,
    is_protected,
    load_policy,
    matches_any,
)


def _collect_diff_entries(
    repo_root: pathlib.Path,
    base_ref: str,
    head_ref: str | None = None,
) -> list[tuple[str, str]]:
    """Return list of (status_code, path) between base_ref and head_ref (or worktree)."""
    args = ["diff", "--name-status", "--no-renames", "-z", base_ref]
    if head_ref:
        args.append(head_ref)
    res = git_run(repo_root, args)
    fields = iter(res.stdout.removesuffix("\0").split("\0")) if res.stdout else iter(())
    return [(status[0], path) for status, path in zip(fields, fields, strict=True)]


def assess_risk(
    repo_root: pathlib.Path | str,
    policy: dict[str, Any],
    *,
    base_ref: str,
    head_ref: str | None = None,
    verify_ok: bool = True,
    remaining_conflicts: list[str] | None = None,
    protected_violation: bool = False,
    agent_failed: bool = False,
    agent_out_of_scope: list[str] | None = None,
) -> dict[str, Any]:
    root = pathlib.Path(repo_root).resolve()
    entries = _collect_diff_entries(root, base_ref, head_ref)
    changed_paths = [path for _, path in entries]
    active_changed_paths = [p for p in changed_paths if not is_excluded(p, policy)]

    reasons: list[str] = []
    matched_categories: dict[str, list[str]] = {}

    if remaining_conflicts:
        reasons.append(f"Unresolved merge conflicts remain ({len(remaining_conflicts)} file(s)).")

    if not verify_ok:
        reasons.append("Fork verification checks did not pass.")

    if protected_violation:
        reasons.append("Agent attempted to modify protected policy or automation paths.")

    if agent_failed:
        reasons.append("Automated agent repair did not complete cleanly within budget.")

    if agent_out_of_scope:
        matched_categories["agent_out_of_scope"] = agent_out_of_scope
        reasons.append("Agent edited files outside the unresolved conflict set.")

    touched_protected = sorted(p for p in changed_paths if is_protected(p, policy))
    if touched_protected:
        matched_categories["protected_paths"] = touched_protected
        reasons.append(f"Touched protected paths: {', '.join(touched_protected[:5])}")

    high_risk_rules: dict[str, list[str]] = policy.get("high_risk_rules") or {}
    for category, patterns in high_risk_rules.items():
        hits = sorted(p for p in active_changed_paths if matches_any(p, patterns))
        if hits:
            matched_categories[category] = hits
            reasons.append(f"Touched high-risk category '{category}' ({len(hits)} file(s)).")

    added_workflows = sorted(
        p
        for status, p in entries
        if status == "A"
        and p.startswith(".github/workflows/")
        and p.endswith((".yml", ".yaml"))
    )
    if added_workflows:
        matched_categories.setdefault("new_workflows", []).extend(added_workflows)
        reasons.append(f"Upstream added new workflow file(s): {', '.join(added_workflows)}")

    auto_merge_cfg = policy.get("auto_merge") or {}
    max_changed_files = int(auto_merge_cfg.get("max_changed_files", 80))
    if len(active_changed_paths) > max_changed_files:
        reasons.append(
            f"Large upstream change ({len(active_changed_paths)} changed files exceeds threshold {max_changed_files})."
        )

    risk_level = "high" if reasons else "low"
    policy_auto_merge_enabled = bool(auto_merge_cfg.get("enabled", True))
    auto_merge_allowed = (
        risk_level == "low"
        and policy_auto_merge_enabled
        and verify_ok
        and not remaining_conflicts
        and not protected_violation
        and not agent_failed
    )

    return {
        "risk_level": risk_level,
        "auto_merge_allowed": auto_merge_allowed,
        "merge_method": auto_merge_cfg.get("method", "merge"),
        "changed_file_count": len(active_changed_paths),
        "total_diff_file_count": len(changed_paths),
        "matched_categories": matched_categories,
        "reasons": reasons,
    }


def compute_fork_diff_metrics(
    repo_root: pathlib.Path | str,
    policy: dict[str, Any],
    *,
    upstream_ref: str,
    head_ref: str = "HEAD",
) -> dict[str, Any]:
    """Separate permanent exclusions from actively maintained fork divergence (TDD §16)."""
    root = pathlib.Path(repo_root).resolve()
    entries = _collect_diff_entries(root, upstream_ref, head_ref)
    fork_owned = policy.get("fork_owned_paths") or []
    protected = policy.get("protected_paths") or []

    added: list[str] = []
    modified_upstream: list[str] = []
    permanently_removed: list[str] = []
    other_deleted: list[str] = []
    fork_owned_count = 0

    for status, path in entries:
        if status == "D":
            if is_excluded(path, policy):
                permanently_removed.append(path)
            else:
                other_deleted.append(path)
        elif status == "A":
            added.append(path)
            if matches_any(path, fork_owned) or matches_any(path, protected):
                fork_owned_count += 1
        else:
            modified_upstream.append(path)

    return {
        "fork_added_files": len(added),
        "fork_owned_or_policy_added_files": fork_owned_count,
        "fork_modified_upstream_files": len(modified_upstream),
        "permanently_removed_files": len(permanently_removed),
        "other_deleted_files": len(other_deleted),
        "maintained_divergence_files": len(added) + len(modified_upstream) + len(other_deleted),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Assess upstream sync risk and fork diff metrics.")
    parser.add_argument("--repo-root", default=".", help="Repository root path")
    parser.add_argument("--policy", default=None, help="Path to trusted sync-policy.yml")
    parser.add_argument("--base-ref", required=True, help="Pre-sync base ref (e.g. main SHA)")
    parser.add_argument("--head-ref", default="HEAD", help="Post-sync head ref")
    parser.add_argument("--upstream-ref", default=None, help="Optional upstream ref for fork divergence metrics")
    parser.add_argument("--json", action="store_true", help="Output JSON")
    args = parser.parse_args(argv)

    repo_root = pathlib.Path(args.repo_root).resolve()
    policy_path = pathlib.Path(args.policy) if args.policy else repo_root / ".fork/sync-policy.yml"
    policy = load_policy(policy_path)

    result = assess_risk(
        repo_root,
        policy,
        base_ref=args.base_ref,
        head_ref=args.head_ref,
    )
    if args.upstream_ref:
        result["fork_diff_metrics"] = compute_fork_diff_metrics(
            repo_root,
            policy,
            upstream_ref=args.upstream_ref,
            head_ref=args.head_ref,
        )

    if args.json:
        print(json.dumps(result, indent=2, ensure_ascii=False))
    else:
        print(
            f"Risk: {result['risk_level']} | auto_merge_allowed={result['auto_merge_allowed']} "
            f"| changed_files={result['changed_file_count']}"
        )
        for reason in result["reasons"]:
            print(f"  - {reason}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
