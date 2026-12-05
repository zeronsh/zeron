#!/usr/bin/env python3
"""The key of Zeron's binary as zgx's runtime (scripts/package-*.sh with
ZGX_BUNDLE=1): a SHA-256 over everything it's built from: the repository's
files that git doesn't ignore (but the scripts, builtin plugins and native
modules it ships as files), the compilers, cargo's settings outside the
repository, the environment a build reads, and how it's built. A binary built
for a key is kept in zgx's cache and taken from there while the key stays the
same, so anything that makes another binary must be in it.

usage: zgx-runtime-key.py <repository root> <how it's built: "release beta">"""
import hashlib
import os
import re
import subprocess
import sys

root, how = os.path.abspath(sys.argv[1]), sys.argv[2]
app = os.path.join(root, "apps/zgx")
hasher = hashlib.sha256()


def add(name, data):
    for part in (name, data):
        part = part if isinstance(part, bytes) else os.fsencode(part)
        hasher.update(len(part).to_bytes(8, "little") + part)


def says(*command):
    """What `command` prints, or that it isn't there."""
    try:
        run = subprocess.run(command, cwd=app, capture_output=True)
    except OSError:
        return b"<none>"
    return run.stdout if run.returncode == 0 else b"<none>"


def held(path):
    try:
        with open(path, "rb") as file:
            return file.read()
    except (FileNotFoundError, IsADirectoryError, NotADirectoryError):
        return b"<none>"


# How it's built, and by what.
add("how", how)
add("rustc", subprocess.run(["rustc", "-vV"], cwd=app, capture_output=True, check=True).stdout)
for name, default in (("CC", "cc"), ("CXX", "c++")):
    add(name, says(os.environ.get(name) or default, "--version"))
if sys.platform == "darwin":
    add("sdk", says("xcrun", "--show-sdk-version") + says("xcrun", "--show-sdk-build-version"))

# The environment rustc, cargo, the C and C++ builds and zeron's own build
# scripts read, set and empty told from unset. What only says where or how
# fast (cargo's target folder, its jobs) makes no other binary.
READ = re.compile(
    r"(RUSTC?|RUSTFLAGS|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|CARGO_ENCODED_RUSTFLAGS"
    r"|CARGO_(BUILD|PROFILE|TARGET|UNSTABLE)_.+"
    r"|((HOST|TARGET)_)?(CC|CXX|AR|LD|RANLIB|CFLAGS|CXXFLAGS|CPPFLAGS|ARFLAGS|LDFLAGS|CXXSTDLIB)(_.+)?"
    r"|CPATH|C_INCLUDE_PATH|CPLUS_INCLUDE_PATH|OBJC_INCLUDE_PATH|LIBRARY_PATH|CMAKE.*|CRATE_CC_.+"
    r"|SDKROOT|DEVELOPER_DIR|[A-Z]+_DEPLOYMENT_TARGET|PKG_CONFIG.*|LUAU_.+|MIMALLOC_.+"
    r"|ZERON_(ENGINE|BETA)_VERSION)"
)
UNREAD = {"CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO_BUILD_JOBS", "CARGO_BUILD_INCREMENTAL"}
for name in sorted(os.environ):
    if READ.fullmatch(name) and name not in UNREAD:
        add("env " + name, os.environ[name])

# Cargo's settings: its home's, and each folder's above the app's. (Those in
# the repository are among its files too.)
home = os.environ.get("CARGO_HOME") or os.path.join(os.path.expanduser("~"), ".cargo")
folders, at = [home], app
while True:
    folders.append(os.path.join(at, ".cargo"))
    if os.path.dirname(at) == at:
        break
    at = os.path.dirname(at)
# (In their order, which says whose wins; not by path, so a checkout elsewhere
# has the same key.)
for folder in folders:
    for name in ("config", "config.toml"):
        if os.path.isfile(os.path.join(folder, name)):
            add("cargo " + name, held(os.path.join(folder, name)))

# The repository's files, one not added yet too: it is compiled all the same.
listed = subprocess.run(
    ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=root, capture_output=True, check=True
).stdout.split(b"\0")
shipped = (b"apps/zgx/ui/", b"apps/zgx/plugins-builtin/", b"apps/zgx/modules/")
for name in sorted(set(listed)):
    if name and not name.startswith(shipped):
        add(name, held(os.path.join(os.fsencode(root), name)))
print(hasher.hexdigest()[:32])
