"""Check lane 10's native edits against the pinned ZGX sources.

    python3 -B design-lab/native_api10/check.py [--tree DIR] [--out DIR] [--cargo]

Applies hooks.patches() to the files of an assembled native tree (default:
the read-only Design Lab baseline's build/native-72036e0, whose zgx-gpu and
zgx-script files already carry design-lab's own edits, as native.py's single
rewrite applies them first), each anchor found exactly once, and writes the
results under --out. With --cargo, assembles a private one-crate workspace of
the patched `zgx` crate there and runs its layer tests (run it through
heavy-run: ~/Documents/dev/tmp/locks/heavy-run python3 -B ... --cargo).
"""
import argparse
import importlib.util
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
BASE = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/native-72036e0")


def load_hooks():
    spec = importlib.util.spec_from_file_location("lane10_hooks", HERE / "hooks.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def apply(tree, out):
    hooks = load_hooks()
    results = {}
    for (crate, name, ext), edits in hooks.patches().items():
        rel = f"crates/{crate}/src/{name}.{ext}"
        s = (tree / rel).read_text()
        for edit in edits:
            for old, new in (edit(s) if callable(edit) else [edit]):
                n = s.count(old)
                if n != 1:
                    raise SystemExit(f"{rel}: anchor found {n} times: {old[:80]!r}")
                s = s.replace(old, new)
        dest = out / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(s)
        results[rel] = s
        print(f"applied {len(edits)} edits to {rel}")
    gpu = results["crates/zgx-gpu/src/canvas.rs"]
    for marker in ("// lane10:layer-cpu\n", "// lane10:layer-cpu (", "// lane10:layer-cpu-skip", "// lane10:layer-cpu-state", "// lane10:layer-gpu\n"):
        if marker.strip("\n (") not in gpu:
            raise SystemExit(f"marker missing: {marker!r}")
    if "register_cpu(" in gpu or "register_gpu(" in gpu:
        raise SystemExit("lane 10 must not register support")
    return results


def cargo(tree, out):
    ws = out / "ws"
    if ws.exists():
        shutil.rmtree(ws)
    (ws / "crates").mkdir(parents=True)
    (ws / "vendor").mkdir()
    (ws / "scripts/perf").mkdir(parents=True)
    shutil.copytree(tree / "crates/zgx", ws / "crates/zgx")
    shutil.copytree(tree / "vendor/taffy", ws / "vendor/taffy")
    shutil.copytree(tree / "scripts/perf/fingerprint", ws / "scripts/perf/fingerprint")
    for patched in (out / "crates/zgx/src").glob("*.rs"):
        shutil.copy(patched, ws / "crates/zgx/src" / patched.name)
    root = (tree / "Cargo.toml").read_text()
    head, _, rest = root.partition("[workspace.package]")
    package = "[workspace.package]" + rest.split("\n[", 1)[0]
    deps = ""
    if "[workspace.dependencies]" in root:
        deps = "[workspace.dependencies]" + root.split("[workspace.dependencies]", 1)[1].split("\n[", 1)[0]
    (ws / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crates/zgx", "scripts/perf/fingerprint"]\nexclude = ["vendor/taffy"]\nresolver = "2"\n\n'
        + package + "\n\n" + deps + "\n")
    shutil.copy(tree / "Cargo.lock", ws / "Cargo.lock")
    env = dict(os.environ, CARGO_TARGET_DIR=str(out / "target"))
    cmd = ["cargo", "test", "--offline", "-j", "4", "-p", "zgx", "--lib", "--", "canvas::tests"]
    print("+", " ".join(cmd), flush=True)
    return subprocess.run(cmd, cwd=ws, env=env).returncode


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--tree", type=Path, default=BASE)
    ap.add_argument("--out", type=Path, default=Path.home() / "Documents/dev/tmp/design-parity-4b15-MNYM/native10-check")
    ap.add_argument("--cargo", action="store_true")
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    apply(a.tree, a.out)
    if a.cargo:
        sys.exit(cargo(a.tree, a.out))


if __name__ == "__main__":
    main()
