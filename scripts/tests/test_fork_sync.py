import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "fork"))

import agent_runner  # noqa: E402
import apply_exclusions  # noqa: E402
import check_publication  # noqa: E402
import policy as fork_policy  # noqa: E402
import risk_check  # noqa: E402
import sync_upstream  # noqa: E402
import verify_fork  # noqa: E402


def _git(repo: pathlib.Path, *args: str) -> str:
    res = subprocess.run(
        ["git", "-C", str(repo), *args],
        capture_output=True,
        text=True,
        check=True,
    )
    return res.stdout.strip()


def _write(repo: pathlib.Path, rel: str, content: str) -> pathlib.Path:
    full = repo / rel
    full.parent.mkdir(parents=True, exist_ok=True)
    full.write_text(content, encoding="utf-8")
    return full


def _commit_all(repo: pathlib.Path, message: str) -> str:
    _git(repo, "add", "-A")
    _git(repo, "commit", "-m", message)
    return _git(repo, "rev-parse", "HEAD")


MINI_POLICY = """\
schema_version: 1

upstream:
  repository: {upstream_repo}
  branch: main
  mirror_branch: upstream-mirror
  sync_branch_prefix: sync/upstream-

always_remove:
  - edge/
  - crates/engine/src/auth.rs

protected_paths:
  - .fork/
  - scripts/fork/
  - .github/workflows/fork-upstream-sync.yml

fork_owned_paths:
  - crates/rpc/src/direct.rs

budget:
  max_rounds: 2
  max_agent_calls: 2
  round_timeout_seconds: 30
  total_timeout_seconds: 60

auto_merge:
  enabled: true
  method: merge
  max_changed_files: 50

high_risk_rules:
  authentication:
    - crates/rpc/src/direct.rs
  automation_policy:
    - .fork/
    - scripts/fork/
    - .github/workflows/

static_checks:
  scan_roots:
    - crates
    - .github/workflows
  ignore_paths:
    - .fork/
    - scripts/fork/
  forbidden_patterns:
    - https?://(?:edge|auth|cloud)\\.zeron\\.sh
    - \\bmod\\s+auth\\s*;
"""


class PolicyAndStaticGateTests(unittest.TestCase):
    def test_real_repo_policy_and_static_verification_pass(self):
        policy_path = ROOT / ".fork/sync-policy.yml"
        pol = fork_policy.load_policy(policy_path)
        self.assertEqual(pol["schema_version"], 1)
        self.assertEqual(pol["auto_merge"]["method"], "merge")
        self.assertTrue(pol["auto_merge"]["enabled"])
        self.assertGreaterEqual(len(pol["always_remove"]), 50)

        res = verify_fork.verify_fork(ROOT, pol, mode="static")
        self.assertTrue(res["ok"], f"Unexpected static violations: {res}")

    def test_workflow_enforces_3day_schedule_trusted_snapshot_and_merge_commit(self):
        wf_path = ROOT / ".github/workflows/fork-upstream-sync.yml"
        text = wf_path.read_text(encoding="utf-8")
        self.assertIn("cron: '17 4 */3 * *'", text)
        self.assertIn("trusted-fork-sync", text)
        self.assertIn("gh pr merge", text)
        self.assertIn("--merge", text)
        self.assertNotIn("--squash", text)
        self.assertNotIn("--rebase", text)
        self.assertIn("@earendil-works/pi-coding-agent", text)
        self.assertIn("ZERON_SYNC_PI_BASE_URL", text)
        self.assertNotIn("@openai/codex", text)
        self.assertNotIn("@anthropic-ai/claude-code", text)
        prepare, publish = text.split("\n  publish:\n", 1)
        self.assertNotIn("secrets.FORK_SYNC_PAT", prepare)
        self.assertEqual(text.count("persist-credentials: false"), 2)
        self.assertIn("steps.sync.outcome == 'failure'", prepare)
        self.assertIn("--merge --auto --match-head-commit", publish)
        self.assertEqual(publish.count("gh pr merge"), 1)

    def test_policy_fails_closed_on_malformed_static_rules(self):
        raw = MINI_POLICY.format(upstream_repo="https://example.invalid/repo")
        for invalid in (
            raw.replace("scan_roots:\n    - crates\n    - .github/workflows", "scan_roots: [crates]"),
            raw.replace("forbidden_patterns:", "forbidden_pattern:"),
            raw.replace("  max_rounds: 2", "  max_rounds: 2\n  max_rounds: 4"),
            raw.replace("    - \\bmod\\s+auth\\s*;", "    - ('"),
        ):
            with self.subTest(invalid=invalid.splitlines()[-1]), self.assertRaises(fork_policy.PolicyError):
                fork_policy.validate_policy(fork_policy.parse_yaml_subset(invalid))
        self.assertEqual(fork_policy.parse_yaml_subset('label: "héllo" # comment\n'), {"label": "héllo"})

    def test_test_only_rust_module_keeps_following_items_visible(self):
        content = '\n'.join((
            '#[cfg(test)]', 'mod tests {',
            '    fn fixture() { let s = br##"{\" } {"##; /* { /* { */ } */ }',
            '}', 'pub const LABEL: &str = "production";',
        ))
        self.assertEqual(verify_fork._strip_rust_cfg_test_sections(content), [(5, content.splitlines()[-1])])

    def test_static_gate_catches_regressions_and_ignores_cfg_test(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp)
            (repo / ".github/workflows").mkdir(parents=True)
            _write(repo, "Cargo.toml", '[workspace]\nmembers = ["crates/core"]\n')
            _write(
                repo,
                "crates/core/src/lib.rs",
                'pub fn ok() -> &\'static str { "local" }\n\n'
                '#[cfg(test)]\n'
                'mod tests {\n'
                '    #[test]\n'
                '    fn rejects_edge() {\n'
                '        let _ = "https://edge.zeron.sh/releases";\n'
                '    }\n'
                '}\n',
            )
            pol = fork_policy.validate_policy(
                fork_policy.parse_yaml_subset(MINI_POLICY.format(upstream_repo="https://example.invalid/repo"))
            )
            self.assertTrue(verify_fork.verify_fork(repo, pol, mode="static")["ok"])

            # Introduce forbidden runtime URL outside #[cfg(test)].
            _write(repo, "crates/core/src/bad.rs", 'pub const U: &str = "https://edge.zeron.sh";\n')
            res_url = verify_fork.verify_fork(repo, pol, mode="static")
            self.assertFalse(res_url["ok"])
            self.assertTrue(any("crates/core/src/bad.rs" in v for v in res_url["steps"][0]["violations"]))
            (repo / "crates/core/src/bad.rs").unlink()

            # Resurrect excluded directory and workspace reference.
            _write(repo, "edge/server.ts", "export const x = 1;\n")
            _write(repo, "Cargo.toml", '[workspace]\nmembers = ["crates/core", "edge"]\n')
            res_excl = verify_fork.verify_fork(repo, pol, mode="static")
            self.assertFalse(res_excl["ok"])
            violations = "\n".join(res_excl["steps"][0]["violations"])
            self.assertIn("edge", violations)
            self.assertIn("Cargo.toml", violations)

            # Workflow referencing upstream-mirror is rejected.
            _write(repo, ".github/workflows/ci.yml", "on:\n  push:\n    branches: [main, upstream-mirror]\n")
            res_wf = verify_fork.verify_fork(repo, pol, mode="static")
            self.assertFalse(res_wf["ok"])
            self.assertTrue(any("upstream-mirror" in v for v in res_wf["steps"][0]["violations"]))


class UpstreamSyncFixture:
    """Creates an isolated upstream repo and fork repo pair in a temp dir."""

    def __init__(self, root: pathlib.Path):
        self.root = root
        self.upstream = root / "upstream"
        self.fork = root / "fork"
        self.upstream.mkdir()
        self.fork.mkdir()

        for r in (self.upstream, self.fork):
            _git(r, "init", "-b", "main")
            _git(r, "config", "user.name", "Test Bot")
            _git(r, "config", "user.email", "bot@example.invalid")

        # Initial shared upstream commit.
        _write(self.upstream, "Cargo.toml", '[workspace]\nmembers = ["crates/core", "edge"]\n')
        _write(self.upstream, "crates/core/src/lib.rs", "pub fn greet() -> &'static str { \"v1\" }\n")
        _write(self.upstream, "crates/engine/src/auth.rs", "pub fn login() {}\n")
        _write(self.upstream, "edge/index.ts", "export const edgeVersion = 1;\n")
        self.base_upstream_sha = _commit_all(self.upstream, "upstream: initial")

        # Fork starts from base_upstream_sha, deletes edge/auth, adds direct + policy.
        _git(self.fork, "fetch", str(self.upstream), "main")
        _git(self.fork, "reset", "--hard", "FETCH_HEAD")
        _git(self.fork, "branch", "-f", "upstream-mirror", self.base_upstream_sha)

        _git(self.fork, "rm", "-rf", "edge", "crates/engine/src/auth.rs")
        _write(self.fork, "Cargo.toml", '[workspace]\nmembers = ["crates/core"]\n')
        _write(self.fork, "crates/rpc/src/direct.rs", "pub fn direct_ok() -> bool { true }\n")
        _write(self.fork, ".github/workflows/ci.yml", "name: CI\n")
        _write(
            self.fork,
            ".fork/sync-policy.yml",
            MINI_POLICY.format(upstream_repo=str(self.upstream)),
        )
        self.fork_base_sha = _commit_all(self.fork, "fork: remove edge and add direct")


class EndToEndSyncTests(unittest.TestCase):
    def _make_mock_agent(self, directory: pathlib.Path, script_body: str) -> str:
        script = directory / "mock_agent.py"
        script.write_text(f"#!{sys.executable}\n{script_body}\n", encoding="utf-8")
        script.chmod(script.stat().st_mode | stat.S_IXUSR)
        return f"{sys.executable} {script}"

    def test_no_update_skips_cleanly(self):
        with tempfile.TemporaryDirectory() as tmp:
            fx = UpstreamSyncFixture(pathlib.Path(tmp))
            report = sync_upstream.run_sync(fx.fork, verify_mode="static")
            self.assertEqual(report["status"], "no_update")

    def test_failed_command_still_writes_reports_and_ci_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            fx = UpstreamSyncFixture(root)
            output, report = root / "gh-output", root / "report.json"
            result = subprocess.run([
                sys.executable, str(ROOT / "scripts/fork/sync_upstream.py"),
                "--repo-root", str(fx.fork), "--verify-mode", "static",
                "--upstream-ref", "bad ref", "--github-output", str(output),
                "--report-json", str(report),
            ], capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn("status=failed\n", output.read_text())
            self.assertEqual(json.loads(report.read_text())["status"], "failed")

    def test_publisher_classifies_actual_candidate_without_checkout(self):
        for source, expected in (("crates/core/src/new.rs", True), (".github/workflows/new.yml", False)):
            with self.subTest(source=source), tempfile.TemporaryDirectory() as tmp:
                root = pathlib.Path(tmp)
                fx = UpstreamSyncFixture(root)
                _write(fx.upstream, source, "# new source\n")
                _commit_all(fx.upstream, "upstream: add file")
                report = sync_upstream.run_sync(fx.fork, verify_mode="static")
                branch, base = report["sync_branch"], report["base_sha"]
                bundle = root / "candidate.bundle"
                _git(fx.fork, "bundle", "create", str(bundle), f"refs/heads/{branch}", f"^{base}")
                publisher = root / "publisher"
                _git(root, "clone", "--branch", "main", str(fx.fork), str(publisher))
                result = check_publication.check_candidate(
                    publisher, bundle, base_sha=base, target_sha=report["target_upstream_sha"],
                    candidate_sha=report["sync_commit_sha"], branch=branch,
                )
                self.assertEqual(result["publish"], expected)
                self.assertEqual(_git(publisher, "rev-parse", "HEAD"), base)
                self.assertFalse((publisher / source).exists())
                self.assertEqual(report["agent_calls"], 0)
                with self.assertRaisesRegex(ValueError, "does not match the verified commit"):
                    check_publication.check_candidate(
                        publisher, bundle, base_sha=base, target_sha=report["target_upstream_sha"],
                        candidate_sha=base, branch=branch,
                    )

    def test_edge_only_and_new_edge_files_auto_discarded_without_agent(self):
        with tempfile.TemporaryDirectory() as tmp:
            fx = UpstreamSyncFixture(pathlib.Path(tmp))
            _write(fx.upstream, "edge/index.ts", "export const edgeVersion = 2;\n")
            _write(fx.upstream, "edge/new_worker.ts", "export const worker = true;\n")
            _write(fx.upstream, "crates/engine/src/auth.rs", "pub fn login_v2() {}\n")
            target_sha = _commit_all(fx.upstream, "upstream: update edge and auth")

            report = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd="false")
            self.assertEqual(report["status"], "success_without_agent")
            self.assertEqual(report["agent_calls"], 0)
            self.assertTrue(report["auto_merge_allowed"])
            self.assertEqual(report["risk"]["risk_level"], "low")
            self.assertFalse((fx.fork / "edge").exists())
            self.assertFalse((fx.fork / "crates/engine/src/auth.rs").exists())
            self.assertIn("edge/index.ts", report["auto_removed_paths"])
            self.assertIn("edge/new_worker.ts", report["auto_removed_paths"])

            # Verify true two-parent merge commit preserves upstream ancestry.
            parents = _git(fx.fork, "rev-list", "--parents", "-n", "1", "HEAD").split()
            self.assertEqual(len(parents), 3)
            self.assertEqual(parents[2], target_sha)

            # Fast-forward fork main to sync commit and re-run: must report no_update.
            _git(fx.fork, "checkout", "main")
            _git(fx.fork, "merge", "--ff-only", report["sync_branch"])
            second = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd="false")
            self.assertEqual(second["status"], "no_update")

    def test_mixed_commit_preserves_shared_changes_and_drops_edge(self):
        with tempfile.TemporaryDirectory() as tmp:
            fx = UpstreamSyncFixture(pathlib.Path(tmp))
            _write(fx.upstream, "edge/index.ts", "export const edgeVersion = 3;\n")
            _write(fx.upstream, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "v2" }\n')
            _commit_all(fx.upstream, "upstream: mixed edge and core update")

            report = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd="false")
            self.assertEqual(report["status"], "success_without_agent")
            self.assertEqual(report["agent_calls"], 0)
            self.assertTrue(report["auto_merge_allowed"])
            self.assertFalse((fx.fork / "edge").exists())
            self.assertIn('"v2"', (fx.fork / "crates/core/src/lib.rs").read_text(encoding="utf-8"))

    def test_conflict_invokes_agent_with_sanitized_env_and_succeeds(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            fx = UpstreamSyncFixture(root)

            # Fork modifies shared file.
            _write(fx.fork, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "fork-v1" }\n')
            _commit_all(fx.fork, "fork: tweak greet")

            # Upstream modifies same line -> guaranteed text conflict.
            _write(fx.upstream, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "upstream-v2" }\n')
            target_sha = _commit_all(fx.upstream, "upstream: change greet")

            observed_path = root / "observed.json"
            agent_cmd = self._make_mock_agent(
                root,
                f"""
import json, os, pathlib, subprocess
prompt_file = os.environ.get("ZERON_SYNC_PROMPT_FILE", "")
prompt_text = pathlib.Path(prompt_file).read_text(encoding="utf-8") if prompt_file else ""
pathlib.Path({str(observed_path)!r}).write_text(json.dumps({{
    "has_github_token": "GITHUB_TOKEN" in os.environ,
    "has_gh_token": "GH_TOKEN" in os.environ,
    "has_apple_secret": "APPLE_SIGNING_KEY" in os.environ,
    "has_rules": "Mandatory Constraints" in prompt_text,
    "has_conflict_file": "crates/core/src/lib.rs" in prompt_text,
}}), encoding="utf-8")
pathlib.Path("crates/core/src/lib.rs").write_text(
    'pub fn greet() -> &\\'static str {{ "merged-v2" }}\\n', encoding="utf-8"
)
subprocess.run(["git", "add", "crates/core/src/lib.rs"], check=True)
""",
            )

            old_env = {k: os.environ.get(k) for k in ("GITHUB_TOKEN", "GH_TOKEN", "APPLE_SIGNING_KEY")}
            try:
                os.environ["GITHUB_TOKEN"] = "secret-gh-token"
                os.environ["GH_TOKEN"] = "secret-gh-cli-token"
                os.environ["APPLE_SIGNING_KEY"] = "secret-apple-key"
                report = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd=agent_cmd)
            finally:
                for k, v in old_env.items():
                    if v is None:
                        os.environ.pop(k, None)
                    else:
                        os.environ[k] = v

            self.assertEqual(report["status"], "success_with_agent")
            self.assertEqual(report["agent_calls"], 1)
            self.assertTrue(report["auto_merge_allowed"])
            self.assertIn("crates/core/src/lib.rs", report["agent_modified_files"])
            self.assertIn("merged-v2", (fx.fork / "crates/core/src/lib.rs").read_text(encoding="utf-8"))

            observed = json.loads(observed_path.read_text(encoding="utf-8"))
            self.assertFalse(observed["has_github_token"])
            self.assertFalse(observed["has_gh_token"])
            self.assertFalse(observed["has_apple_secret"])
            self.assertTrue(observed["has_rules"])
            self.assertTrue(observed["has_conflict_file"])

            parents = _git(fx.fork, "rev-list", "--parents", "-n", "1", "HEAD").split()
            self.assertEqual(len(parents), 3)
            self.assertEqual(parents[2], target_sha)

    def test_agent_modifying_protected_path_is_blocked_and_reverted(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            fx = UpstreamSyncFixture(root)

            _write(fx.fork, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "fork" }\n')
            _commit_all(fx.fork, "fork: diverge")
            _write(fx.upstream, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "upstream" }\n')
            _commit_all(fx.upstream, "upstream: diverge")

            original_policy_text = (fx.fork / ".fork/sync-policy.yml").read_text(encoding="utf-8")

            rogue_agent = self._make_mock_agent(
                root,
                """
import pathlib, subprocess
pathlib.Path(".fork/sync-policy.yml").write_text("schema_version: 999\\n", encoding="utf-8")
pathlib.Path("crates/core/src/lib.rs").write_text('pub fn greet() -> &\\'static str { "ok" }\\n', encoding="utf-8")
subprocess.run(["git", "add", "crates/core/src/lib.rs"], check=True)
""",
            )

            report = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd=rogue_agent)
            self.assertEqual(report["status"], "manual_review_required")
            self.assertFalse(report["auto_merge_allowed"])
            self.assertEqual(report["agent_calls"], 1)
            self.assertIn(".fork/sync-policy.yml", report["protected_violations"])
            self.assertEqual(
                (fx.fork / ".fork/sync-policy.yml").read_text(encoding="utf-8"),
                original_policy_text,
            )

    def test_agent_edits_outside_conflicts_require_manual_review(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            fx = UpstreamSyncFixture(root)
            conflict = "crates/core/src/lib.rs"
            _write(fx.fork, conflict, "pub fn fork() {}\n")
            _commit_all(fx.fork, "fork: update core")
            _write(fx.upstream, conflict, "pub fn upstream() {}\n")
            _commit_all(fx.upstream, "upstream: update core")

            agent = self._make_mock_agent(root, """
import pathlib, subprocess
pathlib.Path("crates/core/src/lib.rs").write_text("pub fn merged() {}\\n")
pathlib.Path("crates/core/src/extra.rs").write_text("pub fn extra() {}\\n")
subprocess.run(["git", "add", "crates/core/src/lib.rs"], check=True)
""")
            report = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd=agent)
            self.assertEqual(report["status"], "manual_review_required")
            self.assertTrue(report["branch_ready"])
            self.assertFalse(report["auto_merge_allowed"])
            self.assertIn("agent_out_of_scope", report["risk"]["matched_categories"])

    def test_agent_budget_stops_infinite_loop(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            fx = UpstreamSyncFixture(root)

            _write(fx.fork, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "fork" }\n')
            _commit_all(fx.fork, "fork: diverge")
            _write(fx.upstream, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "upstream" }\n')
            _commit_all(fx.upstream, "upstream: diverge")

            failing_agent = self._make_mock_agent(root, "import sys\nprint('cannot fix')\nsys.exit(1)\n")
            report = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd=failing_agent)
            self.assertEqual(report["status"], "failed")
            self.assertEqual(report["agent_calls"], 2)  # max_rounds=2 in MINI_POLICY
            self.assertFalse(report["auto_merge_allowed"])
            self.assertFalse(report["branch_ready"])

    def test_high_risk_path_or_new_workflow_forces_manual_review(self):
        with tempfile.TemporaryDirectory() as tmp:
            fx = UpstreamSyncFixture(pathlib.Path(tmp))
            _write(fx.upstream, ".github/workflows/upstream-release.yml", "name: Upstream Release\n")
            _commit_all(fx.upstream, "upstream: add workflow")

            report = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd="false")
            self.assertEqual(report["status"], "manual_review_required")
            self.assertEqual(report["agent_calls"], 0)
            self.assertEqual(report["risk"]["risk_level"], "high")
            self.assertFalse(report["auto_merge_allowed"])
            self.assertTrue(report["branch_ready"])
            self.assertIn("new_workflows", report["risk"]["matched_categories"])

    def test_conflict_without_agent_configured_degrades_to_manual_review(self):
        with tempfile.TemporaryDirectory() as tmp:
            fx = UpstreamSyncFixture(pathlib.Path(tmp))
            _write(fx.fork, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "fork" }\n')
            _commit_all(fx.fork, "fork: diverge")
            _write(fx.upstream, "crates/core/src/lib.rs", 'pub fn greet() -> &\'static str { "upstream" }\n')
            _commit_all(fx.upstream, "upstream: diverge")

            report = sync_upstream.run_sync(fx.fork, verify_mode="static", agent_cmd="")
            self.assertEqual(report["status"], "manual_review_required")
            self.assertEqual(report["agent_calls"], 0)
            self.assertFalse(report["auto_merge_allowed"])
            self.assertIn("crates/core/src/lib.rs", report["remaining_conflicts"])

            md = sync_upstream.render_markdown_report(report)
            self.assertIn("manual_review_required", md)
            self.assertIn("crates/core/src/lib.rs", md)


if __name__ == "__main__":
    unittest.main()
