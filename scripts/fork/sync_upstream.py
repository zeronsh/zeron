#!/usr/bin/env python3
"""Deterministic-first upstream synchronization orchestrator for Zeron Direct."""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import pathlib
import re
import sys
import tempfile
import time
from typing import Any

SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from agent_runner import run_agent_round  # noqa: E402
from apply_exclusions import apply_exclusions  # noqa: E402
from policy import (  # noqa: E402
    get_unmerged_paths,
    git_run,
    load_policy,
    load_policy_from_git_ref,
)
from risk_check import assess_risk, compute_fork_diff_metrics  # noqa: E402
from verify_fork import verify_fork  # noqa: E402


def _utc_now_iso() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _format_verify_failure(verify_res: dict[str, Any]) -> str:
    parts: list[str] = []
    for step in verify_res.get("steps", []):
        if step.get("ok"):
            continue
        parts.append(f"Step failed: {step.get('name')}")
        if step.get("violations"):
            parts.extend(f"  - {v}" for v in step["violations"][:50])
        if step.get("output_tail"):
            parts.append(step["output_tail"])
    return "\n".join(parts).strip()


def _is_merge_in_progress(repo_root: pathlib.Path) -> bool:
    res = git_run(repo_root, ["rev-parse", "-q", "--verify", "MERGE_HEAD"], check=False)
    return res.returncode == 0


def _check_merge_parents(root: pathlib.Path, base: str, target: str) -> None:
    head = git_run(root, ["rev-parse", "HEAD"]).stdout.strip()
    pending = git_run(root, ["rev-parse", "--verify", "MERGE_HEAD"], check=False)
    if head != base or pending.returncode != 0 or pending.stdout.strip() != target:
        raise RuntimeError("Git merge state no longer matches the expected parents")


def _verify_candidate(root, policy, base, target, *, mode, cargo_bin):
    """Verify the same Git object that the sync branch will reference."""
    _check_merge_parents(root, base, target)
    flags = git_run(root, ["ls-files", "-v", "-z"]).stdout.split("\0")
    if any(item and (item[0] == "S" or item[0].islower()) for item in flags):
        raise RuntimeError("Git index contains paths hidden from worktree checks")
    git_run(root, ["add", "-A"])
    apply_exclusions(root, policy)
    tree = git_run(root, ["write-tree"]).stdout.strip()
    candidate = git_run(root, [
        "-c", "commit.gpgSign=false", "commit-tree", tree, "-p", base, "-p", target,
        "-m", f"merge: sync upstream {target[:12]}",
    ]).stdout.strip()
    with tempfile.TemporaryDirectory(prefix="zeron-sync-verify-") as tmp:
        checkout = pathlib.Path(tmp) / "candidate"
        git_run(root, ["-c", "core.hooksPath=/dev/null", "clone", "--shared", "--no-checkout", "--", str(root), str(checkout)])
        git_run(checkout, ["-c", "core.hooksPath=/dev/null", "checkout", "--detach", candidate])
        verification = verify_fork(checkout, policy, mode=mode, cargo_bin=cargo_bin)
    parents = git_run(root, ["rev-list", "--parents", "-n1", candidate]).stdout.split()
    if parents != [candidate, base, target]:
        raise RuntimeError("Verified sync commit does not have the expected two parents")
    return verification, candidate


def validate_upstream_ref(root: pathlib.Path, ref: str) -> None:
    if re.fullmatch(r"[0-9a-fA-F]{40}", ref):
        return
    if ref.startswith("-") or git_run(root, ["check-ref-format", "--allow-onelevel", ref], check=False).returncode:
        raise ValueError("Upstream ref must be a branch, tag, or full commit SHA")


def _ensure_clean_worktree(repo_root: pathlib.Path) -> None:
    status = git_run(repo_root, ["status", "--porcelain"]).stdout.strip()
    if status:
        raise RuntimeError(f"Working tree must be clean before upstream sync:\n{status}")


def _fetch_upstream_target(
    repo_root: pathlib.Path,
    upstream_url: str,
    upstream_ref: str,
    default_branch: str,
) -> str:
    validate_upstream_ref(repo_root, upstream_ref)
    fetch_res = git_run(repo_root, ["fetch", "--no-tags", "--", upstream_url, upstream_ref], check=False)
    if fetch_res.returncode == 0:
        sha = git_run(repo_root, ["rev-parse", "FETCH_HEAD^{commit}"]).stdout.strip()
        return sha

    # Fallback: fetch default branch (and tags if ref might be a tag) then resolve ref.
    fallback = git_run(
        repo_root, ["fetch", "--tags", upstream_url, default_branch], check=False
    )
    if fallback.returncode != 0:
        raise RuntimeError(
            f"Failed to fetch upstream ref '{upstream_ref}' from {upstream_url}:\n"
            f"{fetch_res.stderr.strip()}\n{fallback.stderr.strip()}"
        )
    tag_ref = upstream_ref if upstream_ref.startswith("refs/tags/") else f"refs/tags/{upstream_ref}"
    rev = git_run(repo_root, ["rev-parse", "--verify", "--end-of-options", f"{tag_ref}^{{commit}}"], check=False)
    if rev.returncode != 0:
        raise RuntimeError(
            f"Unable to resolve upstream ref '{upstream_ref}' after fetch: {rev.stderr.strip()}"
        )
    return rev.stdout.strip()


def _resolve_previous_upstream_sha(
    repo_root: pathlib.Path,
    base_sha: str,
    target_sha: str,
    mirror_branch: str,
) -> str | None:
    for candidate in (mirror_branch, f"origin/{mirror_branch}", target_sha):
        if git_run(repo_root, ["rev-parse", "-q", "--verify", f"{candidate}^{{commit}}"], check=False).returncode == 0:
            mb = git_run(repo_root, ["merge-base", base_sha, candidate], check=False)
            if mb.returncode == 0 and mb.stdout.strip():
                return mb.stdout.strip()
    return None


def _collect_upstream_changes(
    repo_root: pathlib.Path,
    previous_sha: str | None,
    target_sha: str,
    limit: int = 30,
) -> list[str]:
    rev_range = f"{previous_sha}..{target_sha}" if previous_sha else target_sha
    res = git_run(
        repo_root,
        ["log", "--no-merges", f"-n{limit}", "--format=%h %s", rev_range],
        check=False,
    )
    if res.returncode != 0:
        return []
    return [line.strip() for line in res.stdout.splitlines() if line.strip()]


def render_markdown_report(report: dict[str, Any]) -> str:
    status = report["status"]
    risk = report.get("risk") or {}
    verify = report.get("verification") or {}
    diff_metrics = report.get("fork_diff_metrics") or {}

    lines = [
        f"## Upstream Sync Report (`{status}`)",
        "",
        f"- **Synced at (UTC)**: {report['synced_at']}",
        f"- **Previous upstream SHA**: `{report.get('previous_upstream_sha') or 'unknown'}`",
        f"- **Target upstream SHA**: `{report.get('target_upstream_sha') or 'unknown'}`",
        f"- **Upstream ref**: `{report.get('upstream_ref')}`",
        f"- **Sync branch**: `{report.get('sync_branch') or '-'}`",
        f"- **Risk level**: `{risk.get('risk_level', 'unknown')}`",
        f"- **Auto-merge allowed**: `{report.get('auto_merge_allowed', False)}` (method: `{risk.get('merge_method', 'merge')}`)",
        f"- **Agent calls**: `{report.get('agent_calls', 0)}`",
        "",
    ]

    if report.get("error"):
        lines.extend(["### Error", "", f"```text\n{report['error']}\n```", ""])

    upstream_commits = report.get("upstream_commits") or []
    if upstream_commits:
        lines.append(f"### Upstream Changes ({len(upstream_commits)} shown)")
        lines.append("")
        for entry in upstream_commits[:20]:
            lines.append("    " + entry.replace("@", "@\u200b"))
        if len(upstream_commits) > 20:
            lines.append(f"- ... and {len(upstream_commits) - 20} more commit(s)")
        lines.append("")

    auto_removed = report.get("auto_removed_paths") or []
    auto_resolved = report.get("auto_resolved_conflicts") or []
    agent_conflicts = report.get("agent_handled_conflicts") or []
    agent_files = report.get("agent_modified_files") or []
    remaining = report.get("remaining_conflicts") or []

    lines.extend(
        [
            "### Exclusion & Conflict Summary",
            "",
            f"- **Auto-discarded excluded paths**: {len(auto_removed)}",
            f"- **Auto-resolved excluded conflicts**: {len(auto_resolved)}",
            f"- **Conflicts handed to agent**: {len(agent_conflicts)}",
            f"- **Files modified by agent**: {len(agent_files)}",
            f"- **Remaining unresolved conflicts**: {len(remaining)}",
            "",
        ]
    )

    if auto_removed:
        lines.append("<details><summary>Auto-discarded paths</summary>")
        lines.append("")
        for p in auto_removed[:100]:
            lines.append(f"- `{p}`")
        if len(auto_removed) > 100:
            lines.append(f"- ... ({len(auto_removed) - 100} more)")
        lines.append("")
        lines.append("</details>")
        lines.append("")

    if agent_files:
        lines.append("### Files Modified by Agent")
        lines.append("")
        for p in agent_files:
            lines.append(f"- `{p}`")
        lines.append("")

    if remaining:
        lines.append("### Remaining Unresolved Conflicts")
        lines.append("")
        for p in remaining:
            lines.append(f"- `{p}`")
        lines.append("")

    steps = verify.get("steps") or []
    if steps:
        lines.append("### Verification Results")
        lines.append("")
        lines.append("| Step | Result | Duration |")
        lines.append("|---|---|---|")
        for step in steps:
            badge = "PASS" if step.get("ok") else "FAIL"
            lines.append(f"| `{step['name']}` | {badge} | {step.get('duration_seconds', 0)}s |")
        lines.append("")

    reasons = risk.get("reasons") or []
    if reasons:
        lines.append("### Risk & Manual Review Reasons")
        lines.append("")
        for reason in reasons:
            lines.append(f"- {reason}")
        lines.append("")

    if diff_metrics:
        lines.extend(
            [
                "### Fork Divergence Telemetry",
                "",
                f"- **Fork added files**: {diff_metrics.get('fork_added_files', 0)}",
                f"- **Fork modified upstream files**: {diff_metrics.get('fork_modified_upstream_files', 0)}",
                f"- **Permanently removed files (excluded)**: {diff_metrics.get('permanently_removed_files', 0)}",
                f"- **Maintained divergence total**: {diff_metrics.get('maintained_divergence_files', 0)}",
                "",
            ]
        )

    return "\n".join(lines).rstrip() + "\n"


def run_sync(
    repo_root: pathlib.Path | str,
    *,
    trusted_policy_path: pathlib.Path | str | None = None,
    upstream_url: str | None = None,
    upstream_ref: str | None = None,
    base_branch: str = "main",
    mirror_branch: str | None = None,
    agent_cmd: str | None = None,
    verify_mode: str = "quick",
    cargo_bin: str = "cargo",
    dry_run: bool = False,
    auto_merge_override: bool | None = None,
    keep_dirty_on_conflict: bool = False,
) -> dict[str, Any]:
    root = pathlib.Path(repo_root).resolve()
    synced_at = _utc_now_iso()

    if trusted_policy_path:
        policy = load_policy(trusted_policy_path)
    else:
        policy = load_policy_from_git_ref(root, base_branch)

    upstream_cfg = policy["upstream"]
    effective_url = upstream_url or upstream_cfg["repository"]
    effective_default_branch = upstream_cfg["branch"]
    effective_ref = upstream_ref or effective_default_branch
    effective_mirror = mirror_branch or upstream_cfg.get("mirror_branch", "upstream-mirror")
    sync_prefix = upstream_cfg.get("sync_branch_prefix", "sync/upstream-")
    effective_agent_cmd = (
        agent_cmd if agent_cmd is not None else os.environ.get("ZERON_SYNC_AGENT_CMD", "")
    ).strip()

    budget = policy.get("budget") or {}
    max_rounds = int(budget.get("max_rounds", 3))
    max_agent_calls = int(budget.get("max_agent_calls", max_rounds))
    round_timeout = int(budget.get("round_timeout_seconds", 900))
    total_timeout = int(budget.get("total_timeout_seconds", 2400))

    report: dict[str, Any] = {
        "synced_at": synced_at,
        "status": "failed",
        "dry_run": dry_run,
        "base_branch": base_branch,
        "base_sha": None,
        "upstream_url": effective_url,
        "upstream_ref": effective_ref,
        "mirror_branch": effective_mirror,
        "previous_upstream_sha": None,
        "target_upstream_sha": None,
        "sync_branch": None,
        "sync_commit_sha": None,
        "branch_ready": False,
        "upstream_commits": [],
        "auto_removed_paths": [],
        "auto_resolved_conflicts": [],
        "agent_handled_conflicts": [],
        "agent_modified_files": [],
        "agent_calls": 0,
        "agent_rounds": [],
        "protected_violations": [],
        "remaining_conflicts": [],
        "verification": None,
        "risk": None,
        "fork_diff_metrics": None,
        "auto_merge_allowed": False,
        "error": None,
    }

    _ensure_clean_worktree(root)
    base_sha = git_run(root, ["rev-parse", f"{base_branch}^{{commit}}"]).stdout.strip()
    report["base_sha"] = base_sha

    # Enable git rerere without auto-staging so outer checks stay explicit.
    git_run(root, ["config", "rerere.enabled", "true"], check=False)
    git_run(root, ["config", "rerere.autoupdate", "false"], check=False)

    target_sha = _fetch_upstream_target(root, effective_url, effective_ref, effective_default_branch)
    report["target_upstream_sha"] = target_sha
    previous_sha = _resolve_previous_upstream_sha(root, base_sha, target_sha, effective_mirror)
    report["previous_upstream_sha"] = previous_sha

    # Check if upstream target is already merged into base_branch.
    ancestor_check = git_run(root, ["merge-base", "--is-ancestor", target_sha, base_sha], check=False)
    if ancestor_check.returncode == 0:
        report["status"] = "no_update"
        report["risk"] = {"risk_level": "low", "auto_merge_allowed": False, "reasons": []}
        return report
    if ancestor_check.returncode != 1:
        raise RuntimeError(f"Cannot determine upstream ancestry: {ancestor_check.stderr.strip()}")

    upstream_commits = _collect_upstream_changes(root, previous_sha, target_sha)
    report["upstream_commits"] = upstream_commits
    upstream_summary = "\n".join(upstream_commits)

    # Update local upstream-mirror branch to exact target commit.
    git_run(root, ["branch", "-f", effective_mirror, target_sha])

    sync_branch = f"{sync_prefix}{target_sha[:12]}"
    report["sync_branch"] = sync_branch
    git_run(root, ["checkout", "-B", sync_branch, base_sha])

    merge_res = git_run(root, ["merge", "--no-ff", "--no-commit", target_sha], check=False)
    if merge_res.returncode != 0:
        in_merge = _is_merge_in_progress(root)
        unmerged_now = get_unmerged_paths(root)
        if not (in_merge and unmerged_now):
            if in_merge:
                git_run(root, ["merge", "--abort"], check=False)
            git_run(root, ["checkout", base_branch], check=False)
            report["status"] = "failed"
            combined_merge_err = (merge_res.stdout + "\n" + merge_res.stderr).strip()
            report["error"] = (
                f"Git merge failed without recoverable conflicts (exit {merge_res.returncode}):\n"
                f"{combined_merge_err}"
            )
            return report

    # Step 1: Deterministic permanent deletion pass.
    excl_res = apply_exclusions(root, policy)
    report["auto_removed_paths"] = excl_res["removed_paths"]
    report["auto_resolved_conflicts"] = excl_res["resolved_conflicts"]
    remaining_conflicts = excl_res["remaining_conflicts"]
    report["remaining_conflicts"] = remaining_conflicts

    verify_res: dict[str, Any] | None = None
    candidate = None
    failure_summary = ""

    # Step 2: If no conflicts remain, run verification directly (zero agent calls!).
    if not remaining_conflicts:
        verify_res, candidate = _verify_candidate(root, policy, base_sha, target_sha, mode=verify_mode, cargo_bin=cargo_bin)
        report["verification"] = verify_res
        if not verify_res["ok"]:
            failure_summary = _format_verify_failure(verify_res)

    needs_agent = bool(remaining_conflicts) or (verify_res is not None and not verify_res["ok"])
    protected_violation = False
    agent_failed = False
    agent_modified_set: set[str] = set()
    agent_out_of_scope: set[str] = set()

    # Step 3: Bounded agent repair loop, only when needed.
    if needs_agent:
        report["agent_handled_conflicts"] = list(remaining_conflicts)
        if not effective_agent_cmd:
            agent_failed = True
            report["error"] = (
                "Sync requires conflict or verification repair, but ZERON_SYNC_AGENT_CMD is not configured."
            )
        else:
            loop_started = time.monotonic()
            for round_index in range(1, max_rounds + 1):
                if report["agent_calls"] >= max_agent_calls:
                    agent_failed = True
                    break
                elapsed = time.monotonic() - loop_started
                remaining_budget = int(total_timeout - elapsed)
                if remaining_budget <= 0:
                    agent_failed = True
                    report["error"] = f"Total agent repair timeout ({total_timeout}s) exhausted."
                    break

                round_res = run_agent_round(
                    root,
                    policy,
                    agent_cmd=effective_agent_cmd,
                    base_ref=base_sha,
                    round_index=round_index,
                    max_rounds=max_rounds,
                    previous_upstream_sha=previous_sha,
                    target_upstream_sha=target_sha,
                    upstream_summary=upstream_summary,
                    conflict_files=remaining_conflicts,
                    failure_summary=failure_summary,
                    previous_agent_files=sorted(agent_modified_set),
                    timeout_seconds=min(round_timeout, remaining_budget),
                )
                report["agent_calls"] += 1
                report["agent_rounds"].append(round_res)
                agent_modified_set.update(round_res["modified_files"])
                agent_out_of_scope.update(set(round_res["modified_files"]) - set(remaining_conflicts))
                report["agent_modified_files"] = sorted(agent_modified_set)

                if round_res["protected_violations"]:
                    protected_violation = True
                    report["protected_violations"] = round_res["protected_violations"]
                    report["error"] = (
                        "Agent attempted to modify protected path(s): "
                        + ", ".join(round_res["protected_violations"])
                    )
                    break

                _check_merge_parents(root, base_sha, target_sha)
                # Re-apply exclusions after agent edits so excluded paths cannot return.
                post_excl = apply_exclusions(root, policy)
                if post_excl["removed_paths"]:
                    merged_removed = sorted(
                        set(report["auto_removed_paths"]) | set(post_excl["removed_paths"])
                    )
                    report["auto_removed_paths"] = merged_removed
                remaining_conflicts = post_excl["remaining_conflicts"]
                report["remaining_conflicts"] = remaining_conflicts

                if not remaining_conflicts:
                    verify_res, candidate = _verify_candidate(root, policy, base_sha, target_sha, mode=verify_mode, cargo_bin=cargo_bin)
                    report["verification"] = verify_res
                    if verify_res["ok"] and round_res["ok"]:
                        agent_failed = False
                        break
                    failure_summary = _format_verify_failure(verify_res)
                else:
                    failure_summary = (
                        f"Agent round {round_index} exited ({round_res['returncode']}) "
                        f"with {len(remaining_conflicts)} unresolved conflict(s).\n"
                        + (round_res.get("output_tail") or "")
                    )
            else:
                agent_failed = True

            if remaining_conflicts or (verify_res is None) or (not verify_res["ok"]):
                agent_failed = True

    verify_ok = bool(verify_res and verify_res.get("ok"))

    # Step 4: Finalize commit or abort cleanly if unresolved conflicts / policy violations remain.
    if remaining_conflicts or protected_violation:
        risk = assess_risk(
            root,
            policy,
            base_ref=base_sha,
            head_ref=None,
            verify_ok=verify_ok,
            remaining_conflicts=remaining_conflicts,
            protected_violation=protected_violation,
            agent_failed=agent_failed,
        )
        report["risk"] = risk
        report["auto_merge_allowed"] = False
        report["branch_ready"] = False
        report["status"] = (
            "manual_review_required"
            if (protected_violation or not effective_agent_cmd)
            else "failed"
        )
        if not keep_dirty_on_conflict:
            if _is_merge_in_progress(root):
                git_run(root, ["merge", "--abort"], check=False)
            git_run(root, ["reset", "--hard", base_sha], check=False)
            git_run(root, ["clean", "-fd"], check=False)
            git_run(root, ["checkout", base_branch], check=False)
        return report

    if not candidate:
        raise RuntimeError("No sync candidate was verified")
    _check_merge_parents(root, base_sha, target_sha)
    git_run(root, ["merge", "--quit"])
    git_run(root, ["update-ref", f"refs/heads/{sync_branch}", candidate, base_sha])
    sync_commit_sha = candidate
    report["sync_commit_sha"] = sync_commit_sha
    report["branch_ready"] = verify_ok and not agent_failed

    risk = assess_risk(
        root,
        policy,
        base_ref=base_sha,
        head_ref=sync_commit_sha,
        verify_ok=verify_ok,
        remaining_conflicts=[],
        protected_violation=False,
        agent_failed=agent_failed,
        agent_out_of_scope=sorted(agent_out_of_scope),
    )
    report["risk"] = risk
    report["fork_diff_metrics"] = compute_fork_diff_metrics(
        root, policy, upstream_ref=target_sha, head_ref=sync_commit_sha
    )

    effective_auto_merge = risk["auto_merge_allowed"]
    if auto_merge_override is not None:
        effective_auto_merge = effective_auto_merge and auto_merge_override
    report["auto_merge_allowed"] = effective_auto_merge

    if not verify_ok or agent_failed:
        report["status"] = "manual_review_required" if not effective_agent_cmd else "failed"
    elif risk["risk_level"] == "high":
        report["status"] = "manual_review_required"
    elif report["agent_calls"] > 0:
        report["status"] = "success_with_agent"
    else:
        report["status"] = "success_without_agent"

    return report


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Synchronize Zeron Direct fork with upstream.")
    parser.add_argument("--repo-root", default=".", help="Repository root path")
    parser.add_argument(
        "--trusted-policy",
        default=None,
        help="Path to trusted pre-merge sync-policy.yml (defaults to base-branch git ref)",
    )
    parser.add_argument("--upstream-url", default=None, help="Override upstream repository URL/path")
    parser.add_argument("--upstream-ref", default=None, help="Upstream branch, tag, or commit SHA")
    parser.add_argument("--base-branch", default="main", help="Fork base branch (default: main)")
    parser.add_argument("--mirror-branch", default=None, help="Upstream mirror branch name")
    parser.add_argument("--agent-cmd", default=None, help="CLI agent command (or ZERON_SYNC_AGENT_CMD)")
    parser.add_argument(
        "--verify-mode",
        choices=("static", "quick", "full"),
        default="quick",
        help="Verification scope (default: quick)",
    )
    parser.add_argument("--cargo-bin", default="cargo", help="Cargo executable path")
    parser.add_argument("--dry-run", action="store_true", help="Mark run as dry-run in report")
    parser.add_argument(
        "--auto-merge",
        choices=("auto", "true", "false"),
        default="auto",
        help="Override auto-merge policy (false forces manual review)",
    )
    parser.add_argument("--report-json", default=None, help="Write JSON report to this path")
    parser.add_argument("--report-md", default=None, help="Write Markdown report to this path")
    parser.add_argument(
        "--github-output",
        default=None,
        help="Append key=value outputs for GitHub Actions to this file",
    )
    args = parser.parse_args(argv)

    auto_merge_override = None
    if args.auto_merge == "false":
        auto_merge_override = False
    elif args.auto_merge == "true":
        auto_merge_override = True

    try:
        report = run_sync(
            args.repo_root,
            trusted_policy_path=args.trusted_policy,
            upstream_url=args.upstream_url,
            upstream_ref=args.upstream_ref,
            base_branch=args.base_branch,
            mirror_branch=args.mirror_branch,
            agent_cmd=args.agent_cmd,
            verify_mode=args.verify_mode,
            cargo_bin=args.cargo_bin,
            dry_run=args.dry_run,
            auto_merge_override=auto_merge_override,
        )
    except Exception as exc:
        report = {
            "status": "failed",
            "synced_at": _utc_now_iso(),
            "upstream_ref": args.upstream_ref,
            "error": f"{type(exc).__name__}: {exc}",
        }

    md = render_markdown_report(report)
    if args.report_json:
        out_json = pathlib.Path(args.report_json)
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if args.report_md:
        out_md = pathlib.Path(args.report_md)
        out_md.parent.mkdir(parents=True, exist_ok=True)
        out_md.write_text(md, encoding="utf-8")
    if args.github_output:
        gh_out = pathlib.Path(args.github_output)
        with gh_out.open("a", encoding="utf-8") as fh:
            for key, value in (
                ("status", report["status"]),
                ("target_sha", report.get("target_upstream_sha") or ""),
                ("base_sha", report.get("base_sha") or ""),
                ("sync_commit_sha", report.get("sync_commit_sha") or ""),
                ("previous_sha", report.get("previous_upstream_sha") or ""),
                ("sync_branch", report.get("sync_branch") or ""),
                ("mirror_branch", report.get("mirror_branch") or ""),
                ("branch_ready", "true" if report.get("branch_ready") else "false"),
                ("auto_merge_allowed", "true" if report.get("auto_merge_allowed") else "false"),
                ("risk_level", (report.get("risk") or {}).get("risk_level", "high")),
                ("agent_calls", str(report.get("agent_calls", 0))),
            ):
                fh.write(f"{key}={value}\n")

    print(f"Sync status: {report['status']}" if args.github_output else md)
    if report["status"] == "failed":
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
