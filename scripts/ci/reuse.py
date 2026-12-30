from __future__ import annotations

import fnmatch
import hashlib
import os
import posixpath
import re
import subprocess
import tomllib

VERSION = "v1"

COMMON = [
    "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/**", ".github/workflows/ci.yml",
    ".github/actions/setup-sccache/**",
]
LINUX_SETUP = [".github/actions/linux-ci/**", "scripts/ci/apt-install.sh", "scripts/ci/install-nextest.sh"]
NEXTEST = ["scripts/ci/nextest.toml"]

SUITE_INPUTS: dict[str, list[str]] = {
    "core": [".github/workflows/ui-tests.yml", "scripts/ci/test-core.sh"] + LINUX_SETUP + NEXTEST,
    "cursor": [".github/workflows/cursor-compatibility.yml", "scripts/*cursor-sdk*", "crates/harness/src/cursor/**"],
    "edge": [".github/workflows/preview-tests.yml", "edge/**"],
    "installer": [".github/workflows/linux-installer.yml", "edge/src/install.sh", "scripts/package-linux.sh",
                  "scripts/test-linux-desktop-entry.sh", "dist/zeron.desktop", "dist/zeron.png",
                  "scripts/ci/apt-install.sh"],
    "voice": [".github/workflows/voice-tests.yml", "dist/voice/**", "scripts/package-voice-runtime.py",
              "scripts/codex-voice-remote-smoke.py", "scripts/tests/*voice*"] + LINUX_SETUP + NEXTEST,
    "windows": [".github/workflows/windows.yml", "dist/windows/**", "scripts/test-windows-*.ps1",
                "scripts/package-windows.ps1", ".github/actions/windows-ci-setup/**"] + NEXTEST,
    "macos": [".github/workflows/macos.yml", "dist/macos/**"] + NEXTEST,
    "ios": [".github/workflows/macos.yml", "apps/ios/**", "scripts/ios/**"],
    "android": [".github/workflows/android.yml", "apps/android/**", "scripts/android/**",
                "apps/ios/Zeron/Fonts/**", "apps/ios/Zeron/Assets.xcassets/**"],
    "zgx": [".github/workflows/zgx-tests.yml", "scripts/ci/test-zgx.sh", "scripts/ci/zgx-known-failures.txt",
            "scripts/ci/fetch-zgx-cli.sh", "scripts/ci/ghostty-cache.sh", "apps/zgx/**"] + NEXTEST,
}

SUITE_PACKAGES: dict[str, list[str]] = {
    "core": ["zeron-harness", "zeron-engine", "zeron-sync", "zeron-update", "zeron-doc", "zeron-preview",
             "zeron-mcp", "zeron-proto", "zeron-rpc", "zeron-orb", "zeron-voice-session", "zeron-voice-media",
             "zeron-cli", "zeron-launch", "zeron-notify"],
    "voice": ["zeron-audio", "zeron-voice-media"],
    "windows": ["zeron-harness", "zeron", "zeron-update", "zeron-proto", "zeron-engine", "zeron-voice-media"],
    "macos": ["zeron-update", "zeron-preview", "zeron-text", "zeron"],
    "ios": ["zeron-mobile", "zeron-text", "zeron-markdown", "zeron-client"],
    "android": ["zeron-mobile"],
    "zgx": ["zeron-engine", "zatex", "zeron-theme", "zeron-preview-label", "zeron-cli", "zeron-launch",
            "zeron-notify", "zeron-proto", "zeron-update", "zeron-visual", "zeron-plugin-guard",
            "zeron-visual-gpu"],
}

RELATIVE_PATH = re.compile(r'"/?((?:\.\./)+[^"\\\n{}./][^"\\\n{}]*)"')
UNFOLLOWABLE = re.compile(r'CARGO_MANIFEST_DIR[^;]{0,200}?(?:\.parent\(\)|\.ancestors\(\)|join\(\s*"\.\.")')
EVERYTHING = ["crates/**", "apps/**", "scripts/**", "dist/**", "edge/**"]
DEPENDENCY_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def matches(path: str, patterns: list[str]) -> bool:
    for pattern in patterns:
        if pattern.endswith("/**"):
            if path.startswith(pattern[:-2]):
                return True
        elif fnmatch.fnmatchcase(path, pattern):
            return True
    return False


def tree_index(root: str = ".") -> dict[str, str]:
    out = subprocess.run(["git", "-C", root, "ls-tree", "-r", "-z", "--full-tree", "HEAD"],
                         check=True, capture_output=True).stdout.decode()
    index = {}
    for entry in out.split("\0"):
        if entry:
            meta, path = entry.split("\t", 1)
            index[path] = meta.split()[2]
    return index


class Workspace:

    def __init__(self, root: str = "."):
        self.root = root
        with open(os.path.join(root, "Cargo.toml"), "rb") as f:
            manifest = tomllib.load(f)
        workspace = manifest["workspace"]
        shared = workspace.get("dependencies", {})
        self.dirs: dict[str, str] = {}
        manifests: dict[str, dict] = {}
        for member in workspace["members"]:
            with open(os.path.join(root, member, "Cargo.toml"), "rb") as f:
                data = tomllib.load(f)
            self.dirs[data["package"]["name"]] = member
            manifests[member] = data
        by_dir = {d: name for name, d in self.dirs.items()}
        self.deps: dict[str, set[str]] = {}
        for member, data in manifests.items():
            tables = [data.get(t, {}) for t in DEPENDENCY_TABLES]
            for target in data.get("target", {}).values():
                tables += [target.get(t, {}) for t in DEPENDENCY_TABLES]
            found = set()
            for table in tables:
                for key, spec in table.items():
                    spec = spec if isinstance(spec, dict) else {}
                    name = spec.get("package", key)
                    path = spec.get("path")
                    if spec.get("workspace"):
                        shared_spec = shared.get(key, {})
                        if isinstance(shared_spec, dict):
                            name = shared_spec.get("package", key)
                            path = shared_spec.get("path")
                    if path is not None:
                        target_dir = posixpath.normpath(posixpath.join(member, path)) if not spec.get(
                            "workspace") else posixpath.normpath(path)
                        if target_dir in by_dir:
                            found.add(by_dir[target_dir])
                    elif name in self.dirs:
                        found.add(name)
            self.deps[by_dir[member]] = found

    def closure(self, packages: list[str]) -> set[str]:
        seen: set[str] = set()
        stack = [p for p in packages if p in self.dirs]
        while stack:
            package = stack.pop()
            if package in seen:
                continue
            seen.add(package)
            stack.extend(self.deps.get(package, ()))
        return {self.dirs[p] for p in seen}

    def references(self, dirs: set[str], index: dict[str, str]) -> set[str]:
        found: set[str] = set()
        for top in dirs:
            for target in self._named_paths(top, index):
                if target == "*" or not any(target == d or target.startswith(d + "/") for d in dirs):
                    found.add(target)
        return found

    def _named_paths(self, top: str, index: dict[str, str]) -> set[str]:
        cache = self.__dict__.setdefault("_named", {})
        if top in cache:
            return cache[top]
        named: set[str] = set()
        for walk_dir, _, names in os.walk(os.path.join(self.root, top)):
            rel_dir = posixpath.relpath(walk_dir.replace(os.sep, "/"), self.root.replace(os.sep, "/"))
            for name in names:
                if not name.endswith(".rs"):
                    continue
                with open(os.path.join(walk_dir, name), encoding="utf-8", errors="replace") as f:
                    text = f.read()
                if UNFOLLOWABLE.search(text):
                    named.add("*")
                for literal in RELATIVE_PATH.findall(text):
                    for base in (rel_dir, top):
                        target = posixpath.normpath(posixpath.join(base, literal))
                        if not target.startswith("..") and exists(target, index):
                            named.add(target)
                            break
        cache[top] = named
        return named


def exists(path: str, index: dict[str, str]) -> bool:
    if path in index:
        return True
    prefix = path.rstrip("/") + "/"
    return any(p.startswith(prefix) for p in index)


VERSION_KEY = re.compile(r'^version\s*=\s*"[^"]*"\s*$', re.MULTILINE)


def without_versions(path: str, root: str) -> str | None:
    if path not in ("Cargo.toml", "Cargo.lock"):
        return None
    with open(os.path.join(root, path), encoding="utf-8") as f:
        text = f.read()
    if path == "Cargo.toml":
        return hashlib.sha256(VERSION_KEY.sub("", text).encode()).hexdigest()
    blocks = text.split("\n\n")
    kept = [VERSION_KEY.sub("", b) if "[[package]]" in b and "\nsource = " not in b else b for b in blocks]
    return hashlib.sha256("\n\n".join(kept).encode()).hexdigest()


def fingerprint(suite: str, index: dict[str, str], patterns: list[str], dirs: set[str],
                variant: str = "", root: str | None = None) -> str:
    prefixes = tuple(d.rstrip("/") + "/" for d in dirs)
    lines = []
    for path, oid in index.items():
        if path in dirs or path.startswith(prefixes) or matches(path, patterns):
            if root is not None:
                oid = without_versions(path, root) or oid
            lines.append(f"{path} {oid}")
    lines.sort()
    digest = hashlib.sha256(f"{VERSION}\n{suite}\n{variant.strip()}\n".encode())
    digest.update("\n".join(lines).encode())
    return digest.hexdigest()[:40]


def suite_keys(suites: list[str], root: str = ".", variants: dict[str, str] | None = None) -> tuple[dict[str, str], dict[str, list[str]],
                                                             dict[str, tuple[list[str], set[str]]]]:
    index = tree_index(root)
    workspace = Workspace(root)
    keys: dict[str, str] = {}
    extra: dict[str, list[str]] = {}
    inputs: dict[str, tuple[list[str], set[str]]] = {}
    for suite in suites:
        patterns = COMMON + SUITE_INPUTS[suite]
        dirs: set[str] = set()
        if suite in SUITE_PACKAGES:
            dirs = workspace.closure(SUITE_PACKAGES[suite])
            refs = workspace.references(dirs, index)
            extra[suite] = sorted(r if r != "*" else "the whole workspace (a path built from "
                                  "CARGO_MANIFEST_DIR's parent)" for r in refs)
            if "*" in refs:
                patterns = patterns + EVERYTHING
                refs.discard("*")
            dirs |= refs
        variant = (variants or {}).get(suite, "")
        keys[suite] = f"ci-pass-{VERSION}-{suite}-{fingerprint(suite, index, patterns, dirs, variant, root)}"
        inputs[suite] = (patterns, dirs)
    return keys, extra, inputs


def covered(path: str, inputs: dict[str, tuple[list[str], set[str]]]) -> bool:
    for patterns, dirs in inputs.values():
        if path in dirs or any(path.startswith(d.rstrip("/") + "/") for d in dirs) or matches(path, patterns):
            return True
    return False


BUILD_PATHS = ["crates/**", "apps/zeron/**", "apps/zgx/**", "Cargo.toml", "Cargo.lock", ".cargo/**", "rust-toolchain.toml"]


def passed_jobs(api, repo: str, key: str, trusted_refs: set[str]) -> set[str]:
    data = api(f"/repos/{repo}/actions/caches?key={key}-&per_page=100")
    jobs = set()
    for cache in data.get("actions_caches", []):
        if cache.get("ref") in trusted_refs and cache["key"].startswith(key + "-"):
            jobs.add(cache["key"][len(key) + 1:])
    return jobs
