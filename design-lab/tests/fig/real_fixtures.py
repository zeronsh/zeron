#!/usr/bin/env python3
"""Real Figma-saved .fig files for real_test.luau, from fig2sketch's test data.

    real_fixtures.py DIR OUT [--fetch]

DIR holds the files (kept out of the repository, see SOURCES.md). Every file
must match the pinned sha256 below; with --fetch, missing files are fetched
from the pinned fig2sketch commit (each capped at 512 KiB). OUT receives one
Luau module per file holding its base64 (the Luau CLI has no file I/O).
"""
import base64
import hashlib
import sys
import urllib.request
from pathlib import Path

COMMIT = "bc7b84716d4f200ade6dcb18768cdecb2d44dc8f"
URL = "https://raw.githubusercontent.com/sketch-hq/fig2sketch/{commit}/tests/data/{name}"
CAP = 512 * 1024
FILES = {
    "broken_images.fig": "0f7534d05369a6739375e6245a9a51a80c30d34999f90d1c817cfcbef2559f79",
    "corners.fig": "2d1aa94b4fffa882bb229dfebd7c5e30ed6fc9ae3390071cb40c953ff2d942b6",
    "noise_and_grain.fig": "ee3b467033f20fde9255f200eca0cb92e23ee6feeb9087a0f5b47f3a90d0a957",
    "prototyping_components.fig": "e9d442674128cfdbd5ac4c5a74d329d9cefcd388fd16165d3e47550739cc01cb",
    "prototyping.fig": "90607b4ccea74b90da359b9888c57cb2e023832b67eefdf3d1c3493f16f6e818",
    "prototyping_swaps_and_instances.fig": "ee6be08d435d833fa3c399b369acab370faa385ad6456fe2599fdfd1e6207315",
    "sections.fig": "7b2693f9bd69ddad2f91404a6bb1041931bd4744f5b52644b8fc74b4868fd768",
    "stacks_wrap.fig": "92f15ff966fb78c2db369d4d2b2430a2f8eaae1642525916c693443f94eafa12",
    "structure.fig": "2625997d999ecec64de7f8f8c2e4c57a714f1006e362ba79a118ae9606113b50",
    "vector.fig": "3802d80f8581af7d4b1aa90ccf946dc1c656fb281daa22cd3eb4b8cad7cfc865",
}


def fetch(name: str) -> bytes:
    with urllib.request.urlopen(URL.format(commit=COMMIT, name=name), timeout=30) as r:
        data = r.read(CAP + 1)
    if len(data) > CAP:
        raise SystemExit(f"{name}: larger than {CAP} bytes")
    return data


def main() -> None:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if len(args) != 2:
        raise SystemExit(__doc__)
    src, out = Path(args[0]), Path(args[1])
    out.mkdir(parents=True, exist_ok=True)
    for name, want in sorted(FILES.items()):
        f = src / name
        if not f.exists():
            if "--fetch" not in sys.argv:
                raise SystemExit(f"{f}: missing (run with --fetch, see SOURCES.md)")
            src.mkdir(parents=True, exist_ok=True)
            f.write_bytes(fetch(name))
        data = f.read_bytes()
        got = hashlib.sha256(data).hexdigest()
        if got != want:
            raise SystemExit(f"{f}: sha256 {got}, expected {want}")
        stem = name.removesuffix(".fig")
        (out / f"{stem}.luau").write_text('return "' + base64.b64encode(data).decode() + '"\n')
    print(f"real fixtures: {len(FILES)} files verified")


if __name__ == "__main__":
    main()
