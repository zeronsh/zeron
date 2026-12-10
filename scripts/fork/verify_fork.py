#!/usr/bin/env python3
"""Independent static and runtime verification gate for the Zeron Direct fork."""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import subprocess
import sys
import time
from typing import Any

SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from policy import (  # noqa: E402
    git_run,
    is_excluded,
    load_policy,
    matches_any,
    normalize_rel_path,
)

TEXT_EXTENSIONS = {
    ".rs",
    ".toml",
    ".luau",
    ".swift",
    ".kt",
    ".kts",
    ".java",
    ".xml",
    ".yml",
    ".yaml",
    ".sh",
    ".ps1",
    ".py",
    ".json",
    ".ts",
    ".tsx",
    ".js",
    ".mjs",
    ".cjs",
}

MAX_LOG_TAIL_CHARS = 8000


_RUST_NON_CODE = re.compile(
    r'//[^\n]*|/\*|\b(?:b|c)?r(?P<hashes>#{0,255})".*?"(?P=hashes)'
    r'|"(?:\\.|[^"\\])*"|\'(?:\\(?:u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|.)|[^\n\'\\])\'',
    re.DOTALL,
)
_RUST_COMMENT_MARKER = re.compile(r"/\*|\*/")
_CFG_TEST = re.compile(r"^\s*#\[cfg\(\s*test\s*\)\]\s*")


def _rust_structure(content: str) -> str:
    """Mask string and comment contents while keeping source positions."""
    masked = []
    position = 0
    while match := _RUST_NON_CODE.search(content, position):
        masked.append(content[position:match.start()])
        end = match.end()
        if match.group() == "/*":
            depth = 1
            for marker in _RUST_COMMENT_MARKER.finditer(content, end):
                depth += 1 if marker.group() == "/*" else -1
                if depth == 0:
                    end = marker.end()
                    break
            else:
                end = len(content)
        masked.append(re.sub(r"[^\n]", " ", content[match.start():end]))
        position = end
    masked.append(content[position:])
    return "".join(masked)


def _strip_rust_cfg_test_sections(content: str) -> list[tuple[int, str]]:
    """Return source lines outside complete, recognizable #[cfg(test)] items."""
    lines = list(enumerate(content.split("\n"), start=1))
    kept: list[tuple[int, str]] = []
    pending: list[tuple[int, str]] = []
    depths = [0, 0, 0]
    body = False

    for (lineno, line), code in zip(lines, _rust_structure(content).split("\n"), strict=True):
        if not pending:
            attribute = _CFG_TEST.match(code)
            if not attribute:
                kept.append((lineno, line))
                continue
            start = attribute.end()
        else:
            start = 0
        pending.append((lineno, line))
        for index in range(start, len(code)):
            char = code[index]
            if char in "([{":
                if char == "{" and depths == [0, 0, 0]:
                    body = True
                depths["([{".index(char)] += 1
            elif char in ")]}":
                depths[")]}".index(char)] -= 1
            if depths == [0, 0, 0] and (char == ";" or (char == "}" and body)):
                pending.clear()
                body = False
                if code[index + 1:].strip():
                    kept.append((lineno, line[index + 1:]))
                break

    return kept + pending


def _is_test_only_file(rel_path: str) -> bool:
    norm = normalize_rel_path(rel_path)
    parts = norm.split("/")
    if "tests" in parts:
        return True
    name = parts[-1]
    if name.endswith("_tests.rs") or name.endswith("_test.rs") or name.endswith("Test.kt") or name.endswith("Tests.swift"):
        return True
    return False


def check_excluded_paths(repo_root: pathlib.Path, policy: dict[str, Any]) -> list[str]:
    violations: list[str] = []
    seen: set[str] = set()

    # Check git index if this is a git repo.
    if (repo_root / ".git").exists():
        res = git_run(repo_root, ["ls-files", "-z"], check=False)
        if res.returncode == 0:
            for raw in res.stdout.split("\0"):
                if not raw:
                    continue
                norm = normalize_rel_path(raw)
                if is_excluded(norm, policy) and norm not in seen:
                    seen.add(norm)
                    violations.append(f"Excluded path present in git index: {norm}")

    # Check filesystem directly for literal excluded entries.
    for pat in policy.get("always_remove", []):
        norm_pat = normalize_rel_path(pat).rstrip("/")
        if not norm_pat or any(ch in norm_pat for ch in "*?["):
            continue
        candidate = repo_root / norm_pat
        if candidate.exists() or candidate.is_symlink():
            if norm_pat not in seen:
                seen.add(norm_pat)
                violations.append(f"Excluded path exists on disk: {norm_pat}")

    return sorted(violations)


def check_workspace_manifests(repo_root: pathlib.Path, policy: dict[str, Any]) -> list[str]:
    violations: list[str] = []
    manifests = [repo_root / "Cargo.toml", repo_root / "apps/zgx/Cargo.toml"]
    path_re = re.compile(r'path\s*=\s*"([^"]+)"')

    for manifest in manifests:
        if not manifest.is_file():
            continue
        rel_manifest = normalize_rel_path(str(manifest.relative_to(repo_root)))
        manifest_dir = manifest.parent
        text = manifest.read_text(encoding="utf-8", errors="replace")
        in_members = False
        for lineno, line in enumerate(text.splitlines(), start=1):
            stripped = line.strip()
            if stripped.startswith("members") and "[" in stripped:
                in_members = True
            if in_members:
                for m in re.finditer(r'"([^"]+)"', line):
                    target = (manifest_dir / m.group(1)).resolve()
                    try:
                        rel_target = normalize_rel_path(str(target.relative_to(repo_root.resolve())))
                    except ValueError:
                        violations.append(f"{rel_manifest}:{lineno}: workspace member is outside the repository")
                        continue
                    if is_excluded(rel_target, policy):
                        violations.append(
                            f"{rel_manifest}:{lineno}: workspace member references excluded path '{rel_target}'"
                        )
                if "]" in stripped:
                    in_members = False

            for m in path_re.finditer(line):
                target = (manifest_dir / m.group(1)).resolve()
                try:
                    rel_target = normalize_rel_path(str(target.relative_to(repo_root.resolve())))
                except ValueError:
                    violations.append(f"{rel_manifest}:{lineno}: dependency path is outside the repository")
                    continue
                if is_excluded(rel_target, policy):
                    violations.append(
                        f"{rel_manifest}:{lineno}: dependency path references excluded path '{rel_target}'"
                    )
    return violations


def check_workflows(repo_root: pathlib.Path, policy: dict[str, Any]) -> list[str]:
    violations: list[str] = []
    wf_dir = repo_root / ".github/workflows"
    if not wf_dir.is_dir():
        return violations

    mirror_branch = policy.get("upstream", {}).get("mirror_branch", "upstream-mirror")
    for wf in sorted(wf_dir.iterdir()):
        if not wf.is_file() or wf.suffix not in (".yml", ".yaml"):
            continue
        rel = normalize_rel_path(str(wf.relative_to(repo_root)))
        if is_excluded(rel, policy):
            violations.append(f"Excluded workflow present: {rel}")
            continue
        if rel == ".github/workflows/fork-upstream-sync.yml":
            continue
        text = wf.read_text(encoding="utf-8", errors="replace")
        if re.search(rf"\b{re.escape(mirror_branch)}\b", text):
            violations.append(
                f"{rel}: upstream workflow must not reference or trigger on '{mirror_branch}'"
            )
    return violations


def check_forbidden_runtime_references(repo_root: pathlib.Path, policy: dict[str, Any]) -> list[str]:
    static_cfg = policy.get("static_checks") or {}
    scan_roots = static_cfg.get("scan_roots") or []
    ignore_paths = static_cfg.get("ignore_paths") or []
    raw_patterns = static_cfg.get("forbidden_patterns") or []

    compiled = [(pat, re.compile(pat)) for pat in raw_patterns]
    violations: list[str] = []
    files_to_scan: list[pathlib.Path] = []
    for root_entry in scan_roots:
        target = repo_root / normalize_rel_path(root_entry)
        if not target.resolve().is_relative_to(repo_root):
            violations.append(f"Static scan root is outside the repository: {root_entry}")
        elif target.is_file():
            files_to_scan.append(target)
        elif target.is_dir():
            for path in sorted(target.rglob("*")):
                if path.is_file():
                    files_to_scan.append(path)
        else:
            violations.append(f"Static scan root does not exist: {root_entry}")

    for path in files_to_scan:
        if path.suffix not in TEXT_EXTENSIONS:
            continue
        rel = normalize_rel_path(str(path.relative_to(repo_root)))
        if matches_any(rel, ignore_paths) or _is_test_only_file(rel):
            continue
        if not path.resolve().is_relative_to(repo_root):
            violations.append(f"{rel}: source is outside the repository")
            continue
        try:
            content = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as exc:
            violations.append(f"{rel}: cannot scan source ({exc})")
            continue

        if path.suffix == ".rs":
            line_pairs = _strip_rust_cfg_test_sections(content)
        else:
            line_pairs = list(enumerate(content.splitlines(), start=1))

        for lineno, line in line_pairs:
            for pat_str, regex in compiled:
                if regex.search(line):
                    violations.append(
                        f"{rel}:{lineno}: matches forbidden runtime pattern /{pat_str}/"
                    )
    return violations


def run_static_checks(repo_root: pathlib.Path, policy: dict[str, Any]) -> dict[str, Any]:
    started = time.monotonic()
    checks = {
        "excluded_paths": check_excluded_paths(repo_root, policy),
        "workspace_manifests": check_workspace_manifests(repo_root, policy),
        "workflows": check_workflows(repo_root, policy),
        "forbidden_runtime_references": check_forbidden_runtime_references(repo_root, policy),
    }
    violations = [item for items in checks.values() for item in items]
    return {
        "name": "static_checks",
        "ok": len(violations) == 0,
        "duration_seconds": round(time.monotonic() - started, 2),
        "details": checks,
        "violations": violations,
    }


def _tail(text: str, limit: int = MAX_LOG_TAIL_CHARS) -> str:
    if len(text) <= limit:
        return text
    return "... [truncated] ...\n" + text[-limit:]


def _run_command_step(
    name: str,
    cmd: list[str],
    cwd: pathlib.Path,
    timeout: int = 1200,
) -> dict[str, Any]:
    started = time.monotonic()
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
            env={
                key: value for key, value in os.environ.items()
                if key not in {"ZERON_SYNC_AGENT_API_KEY", "GITHUB_TOKEN", "GH_TOKEN", "FORK_SYNC_PAT"}
                and not key.startswith(("ACTIONS_", "GITHUB_ENV", "GITHUB_OUTPUT", "GITHUB_PATH", "GITHUB_STATE", "GITHUB_STEP_SUMMARY"))
            },
        )
        combined = (proc.stdout or "") + ("\n" + proc.stderr if proc.stderr else "")
        return {
            "name": name,
            "command": cmd,
            "ok": proc.returncode == 0,
            "returncode": proc.returncode,
            "duration_seconds": round(time.monotonic() - started, 2),
            "output_tail": _tail(combined.strip()) if proc.returncode != 0 else "",
        }
    except subprocess.TimeoutExpired as exc:
        out = (exc.stdout or b"") if isinstance(exc.stdout, bytes) else (exc.stdout or "").encode()
        err = (exc.stderr or b"") if isinstance(exc.stderr, bytes) else (exc.stderr or "").encode()
        combined = (out + b"\n" + err).decode("utf-8", errors="replace").strip()
        return {
            "name": name,
            "command": cmd,
            "ok": False,
            "returncode": 124,
            "duration_seconds": round(time.monotonic() - started, 2),
            "output_tail": _tail(f"Timed out after {timeout}s\n{combined}"),
        }


def build_command_plan(mode: str, cargo_bin: str = "cargo") -> list[tuple[str, list[str]]]:
    if mode == "static":
        return []

    steps: list[tuple[str, list[str]]] = [
        (
            "cargo_check_workspace",
            [cargo_bin, "check", "--workspace", "--locked"],
        ),
        (
            "zeron_direct_and_background_tests",
            [
                cargo_bin,
                "test",
                "--locked",
                "-p",
                "zeron",
                "--test",
                "direct_engine",
                "--test",
                "background_engine",
            ],
        ),
        (
            "engine_direct_unit_tests",
            [cargo_bin, "test", "--locked", "-p", "zeron-engine", "--lib", "direct::"],
        ),
        (
            "shared_rpc_client_mobile_tests",
            [cargo_bin, "test", "--locked", "-p", "zeron-rpc", "-p", "zeron-client", "-p", "zeron-mobile"],
        ),
        (
            "zgx_check_tests",
            [cargo_bin, "check", "--manifest-path", "apps/zgx/Cargo.toml", "--locked", "--tests"],
        ),
        (
            "zgx_direct_unit_tests",
            [
                cargo_bin,
                "test",
                "--manifest-path",
                "apps/zgx/Cargo.toml",
                "--locked",
                "--bin",
                "zeron-zgx",
                "--",
                "engine::direct::",
                "hosts::",
            ],
        ),
        (
            "fork_sync_script_tests",
            [sys.executable, "-m", "unittest", "discover", "-s", "scripts/tests", "-p", "test_fork_sync.py"],
        ),
    ]

    if mode == "full":
        steps.extend(
            [
                (
                    "zgx_extended_tests",
                    [
                        cargo_bin,
                        "test",
                        "--manifest-path",
                        "apps/zgx/Cargo.toml",
                        "--locked",
                        "--bin",
                        "zeron-zgx",
                        "--",
                        "engine::",
                        "terminal::",
                        "i18n_tests",
                        "shell_tests::",
                    ],
                ),
                (
                    "ci_script_tests",
                    [
                        sys.executable,
                        "-m",
                        "unittest",
                        "discover",
                        "-s",
                        "scripts/tests",
                        "-p",
                        "test_ci_*.py",
                    ],
                ),
                (
                    "linux_installer_regression",
                    ["bash", "scripts/test-linux-desktop-entry.sh"],
                ),
            ]
        )

    return steps


def verify_fork(
    repo_root: pathlib.Path | str,
    policy: dict[str, Any],
    *,
    mode: str = "quick",
    cargo_bin: str = "cargo",
    step_timeout: int = 1200,
) -> dict[str, Any]:
    root = pathlib.Path(repo_root).resolve()
    static_res = run_static_checks(root, policy)
    steps: list[dict[str, Any]] = [static_res]
    overall_ok = static_res["ok"]

    if overall_ok and mode != "static":
        for name, cmd in build_command_plan(mode, cargo_bin=cargo_bin):
            step_res = _run_command_step(name, cmd, root, timeout=step_timeout)
            steps.append(step_res)
            if not step_res["ok"]:
                overall_ok = False
                break

    return {
        "ok": overall_ok,
        "mode": mode,
        "steps": steps,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Verify Zeron Direct fork invariants and core tests.")
    parser.add_argument("--repo-root", default=".", help="Repository root path")
    parser.add_argument(
        "--policy",
        default=None,
        help="Trusted sync-policy.yml path (defaults to <repo-root>/.fork/sync-policy.yml)",
    )
    parser.add_argument(
        "--mode",
        choices=("static", "quick", "full"),
        default="quick",
        help="Verification scope (default: quick)",
    )
    parser.add_argument("--cargo-bin", default="cargo", help="Cargo executable path")
    parser.add_argument("--step-timeout", type=int, default=1200, help="Per-step timeout in seconds")
    parser.add_argument("--json", action="store_true", help="Print JSON output")
    args = parser.parse_args(argv)

    repo_root = pathlib.Path(args.repo_root).resolve()
    policy_path = pathlib.Path(args.policy) if args.policy else repo_root / ".fork/sync-policy.yml"
    policy = load_policy(policy_path)
    result = verify_fork(
        repo_root,
        policy,
        mode=args.mode,
        cargo_bin=args.cargo_bin,
        step_timeout=args.step_timeout,
    )

    if args.json:
        print(json.dumps(result, indent=2, ensure_ascii=False))
    else:
        for step in result["steps"]:
            status = "PASS" if step["ok"] else "FAIL"
            print(f"[{status}] {step['name']} ({step['duration_seconds']}s)")
            if not step["ok"]:
                if "violations" in step:
                    for v in step["violations"]:
                        print(f"  - {v}")
                elif step.get("output_tail"):
                    print(step["output_tail"])
        print(f"Verification result: {'PASS' if result['ok'] else 'FAIL'}")

    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
