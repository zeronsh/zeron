#!/usr/bin/env python3
"""Zero-dependency loader and matcher for .fork/sync-policy.yml."""

from __future__ import annotations

import fnmatch
import json
import pathlib
import re
import subprocess
from typing import Any


class PolicyError(RuntimeError):
    """Raised when sync-policy.yml cannot be loaded or fails validation."""


def _parse_scalar(raw: str) -> Any:
    value = raw.strip()
    if not value:
        return ""
    if (value.startswith('"') and value.endswith('"')) or (
        value.startswith("'") and value.endswith("'")
    ):
        quote = value[0]
        inner = value[1:-1]
        if quote == '"':
            try:
                return json.loads(value)
            except ValueError as exc:
                raise PolicyError("Invalid escape in double-quoted policy value") from exc
        return inner.replace("''", "'")
    if value == "true":
        return True
    if value == "false":
        return False
    if value in ("null", "~"):
        return None
    if value == "[]":
        return []
    if value == "{}":
        return {}
    if value.startswith(("[", "{", "|", ">")):
        raise PolicyError("Use block mappings and lists in the sync policy")
    if value.isdigit() or (value.startswith("-") and value[1:].isdigit()):
        return int(value)
    return value


def _strip_comment(line: str) -> str:
    in_single = False
    in_double = False
    escaped = False
    for idx, ch in enumerate(line):
        if escaped:
            escaped = False
            continue
        if in_double and ch == "\\":
            escaped = True
            continue
        if ch == "'" and not in_double:
            in_single = not in_single
        elif ch == '"' and not in_single:
            in_double = not in_double
        elif ch == "#" and not in_single and not in_double:
            if idx == 0 or line[idx - 1].isspace():
                return line[:idx]
    return line


def parse_yaml_subset(text: str) -> dict[str, Any]:
    """Parse the YAML subset used by .fork/sync-policy.yml without PyYAML."""
    lines: list[tuple[int, int, str]] = []
    for lineno, raw_line in enumerate(text.splitlines(), start=1):
        cleaned = _strip_comment(raw_line).rstrip()
        if not cleaned.strip():
            continue
        if "\t" in cleaned[: len(cleaned) - len(cleaned.lstrip())]:
            raise PolicyError(f"Line {lineno}: tabs are not allowed for indentation")
        indent = len(cleaned) - len(cleaned.lstrip(" "))
        lines.append((lineno, indent, cleaned[indent:]))

    if not lines:
        raise PolicyError("Policy file is empty")

    def parse_block(index: int, expected_indent: int) -> tuple[Any, int]:
        lineno, indent, content = lines[index]
        if indent != expected_indent:
            raise PolicyError(
                f"Line {lineno}: unexpected indentation {indent} (expected {expected_indent})"
            )

        if content.startswith("- ") or content == "-":
            items: list[Any] = []
            while index < len(lines):
                cur_lineno, cur_indent, cur_content = lines[index]
                if cur_indent < expected_indent:
                    break
                if cur_indent > expected_indent:
                    raise PolicyError(f"Line {cur_lineno}: unexpected list indentation")
                if not (cur_content.startswith("- ") or cur_content == "-"):
                    break
                rest = cur_content[2:].strip() if cur_content.startswith("- ") else ""
                index += 1
                if rest:
                    items.append(_parse_scalar(rest))
                else:
                    if index >= len(lines) or lines[index][1] <= expected_indent:
                        items.append(None)
                    else:
                        nested, index = parse_block(index, lines[index][1])
                        items.append(nested)
            return items, index

        mapping: dict[str, Any] = {}
        while index < len(lines):
            cur_lineno, cur_indent, cur_content = lines[index]
            if cur_indent < expected_indent:
                break
            if cur_indent > expected_indent:
                raise PolicyError(f"Line {cur_lineno}: unexpected mapping indentation")
            if cur_content.startswith("- ") or cur_content == "-":
                raise PolicyError(f"Line {cur_lineno}: unexpected list item inside mapping")
            if ":" not in cur_content:
                raise PolicyError(f"Line {cur_lineno}: expected 'key: value' entry")
            key, _, rest = cur_content.partition(":")
            key = key.strip()
            if not key:
                raise PolicyError(f"Line {cur_lineno}: empty mapping key")
            if key in mapping:
                raise PolicyError(f"Line {cur_lineno}: duplicate key {key!r}")
            rest = rest.strip()
            index += 1
            if rest:
                mapping[key] = _parse_scalar(rest)
            else:
                if index >= len(lines) or lines[index][1] <= expected_indent:
                    mapping[key] = {}
                else:
                    nested, index = parse_block(index, lines[index][1])
                    mapping[key] = nested
        return mapping, index

    root, next_index = parse_block(0, lines[0][1])
    if next_index != len(lines):
        raise PolicyError(f"Line {lines[next_index][0]}: trailing unparsed content")
    if not isinstance(root, dict):
        raise PolicyError("Top-level policy document must be a mapping")
    return root


def validate_policy(policy: dict[str, Any]) -> dict[str, Any]:
    if policy.get("schema_version") != 1:
        raise PolicyError(f"Unsupported schema_version: {policy.get('schema_version')!r}")

    upstream = policy.get("upstream")
    if not isinstance(upstream, dict) or not upstream.get("repository") or not upstream.get("branch"):
        raise PolicyError("Policy requires upstream.repository and upstream.branch")

    for list_key in ("always_remove", "protected_paths", "fork_owned_paths"):
        val = policy.get(list_key)
        if not isinstance(val, list) or not all(isinstance(x, str) and x.strip() for x in val):
            raise PolicyError(f"Policy field {list_key!r} must be a list of non-empty strings")
    if any(re.search(r"[*?\[]", path) for path in policy["protected_paths"]):
        raise PolicyError("protected_paths accepts exact paths and directory prefixes")
    for key in ("always_remove", "protected_paths"):
        for path in policy[key]:
            parts = pathlib.PurePosixPath(path).parts
            if not parts or path.startswith("/") or "\\" in path or ".." in parts or parts[0] == ".git":
                raise PolicyError(f"{key} entries must identify paths inside the worktree")

    budget = policy.get("budget")
    if budget is not None:
        if not isinstance(budget, dict):
            raise PolicyError("Policy field 'budget' must be a mapping")
        for key in ("max_rounds", "max_agent_calls", "round_timeout_seconds", "total_timeout_seconds"):
            if key in budget and (type(budget[key]) is not int or budget[key] <= 0):
                raise PolicyError(f"Policy budget.{key} must be a positive integer")

    auto_merge = policy.get("auto_merge")
    if auto_merge is not None:
        if not isinstance(auto_merge, dict):
            raise PolicyError("Policy field 'auto_merge' must be a mapping")
        method = auto_merge.get("method", "merge")
        if method != "merge":
            raise PolicyError(
                f"Policy auto_merge.method must be 'merge' to preserve upstream ancestry, got {method!r}"
            )
        if type(auto_merge.get("enabled", True)) is not bool:
            raise PolicyError("auto_merge.enabled must be a boolean")
        maximum = auto_merge.get("max_changed_files", 80)
        if type(maximum) is not int or maximum <= 0:
            raise PolicyError("auto_merge.max_changed_files must be a positive integer")

    high_risk = policy.get("high_risk_rules")
    if high_risk is not None:
        if not isinstance(high_risk, dict):
            raise PolicyError("Policy field 'high_risk_rules' must be a mapping")
        for category, patterns in high_risk.items():
            if not isinstance(patterns, list) or not all(isinstance(x, str) for x in patterns):
                raise PolicyError(f"Policy high_risk_rules.{category} must be a list of strings")

    static = policy.get("static_checks")
    if not isinstance(static, dict) or set(static) != {"scan_roots", "ignore_paths", "forbidden_patterns"}:
        raise PolicyError("static_checks requires scan_roots, ignore_paths, and forbidden_patterns")
    for key, values in static.items():
        if not isinstance(values, list) or (not values and key != "ignore_paths") or not all(
            isinstance(value, str) and value.strip() for value in values
        ):
            raise PolicyError(f"static_checks.{key} must be a list of non-empty strings")
    for pattern in static["forbidden_patterns"]:
        try:
            re.compile(pattern)
        except re.error as exc:
            raise PolicyError("Invalid static_checks.forbidden_patterns regex") from exc
    return policy


def load_policy(policy_path: pathlib.Path | str) -> dict[str, Any]:
    path = pathlib.Path(policy_path)
    if not path.is_file():
        raise PolicyError(f"Policy file not found: {path}")
    return validate_policy(parse_yaml_subset(path.read_text(encoding="utf-8")))


def load_policy_from_git_ref(
    repo_root: pathlib.Path | str,
    git_ref: str = "HEAD",
    rel_path: str = ".fork/sync-policy.yml",
) -> dict[str, Any]:
    """Load policy from a trusted pre-merge git ref (e.g. HEAD or main)."""
    result = subprocess.run(
        ["git", "-C", str(repo_root), "show", f"{git_ref}:{rel_path}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise PolicyError(
            f"Unable to read trusted policy {git_ref}:{rel_path}: {result.stderr.strip()}"
        )
    return validate_policy(parse_yaml_subset(result.stdout))


def normalize_rel_path(path: str) -> str:
    cleaned = path.replace("\\", "/").strip()
    while cleaned.startswith("./"):
        cleaned = cleaned[2:]
    return cleaned.lstrip("/")


def path_matches(path: str, pattern: str) -> bool:
    """Match a repository-relative path against a directory prefix, exact path, or glob."""
    norm_path = normalize_rel_path(path)
    norm_pattern = normalize_rel_path(pattern)
    if not norm_path or not norm_pattern:
        return False

    if norm_pattern.endswith("/"):
        prefix = norm_pattern.rstrip("/")
        return norm_path == prefix or norm_path.startswith(prefix + "/")

    if any(ch in norm_pattern for ch in "*?["):
        return fnmatch.fnmatchcase(norm_path, norm_pattern)

    return norm_path == norm_pattern or norm_path.startswith(norm_pattern + "/")


def matches_any(path: str, patterns: list[str]) -> bool:
    return any(path_matches(path, pat) for pat in patterns)


def is_excluded(path: str, policy: dict[str, Any]) -> bool:
    return matches_any(path, policy.get("always_remove", []))


def is_protected(path: str, policy: dict[str, Any]) -> bool:
    return matches_any(path, policy.get("protected_paths", []))


def git_run(
    repo_root: pathlib.Path | str,
    args: list[str],
    *,
    check: bool = True,
) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        text=True,
        check=False,
    )
    if check and result.returncode != 0:
        cmd = " ".join(["git", *args])
        raise RuntimeError(f"Command failed ({result.returncode}): {cmd}\n{result.stderr.strip()}")
    return result


def get_unmerged_paths(repo_root: pathlib.Path | str) -> list[str]:
    result = git_run(repo_root, ["ls-files", "-u", "-z"])
    return sorted({item.split("\t", 1)[1] for item in result.stdout.split("\0") if item})
