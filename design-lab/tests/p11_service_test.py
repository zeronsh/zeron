"""Lane 11: the HTML export's mesh layers in the service's environment.

Stages the assembled plugin's sources (design-lab/build/design-lab) as text
modules in design-lab/build/p11-svc, runs tests/p11_service_harness.luau
(loadstring into environments with exactly the service VM's libraries: no
buffer), then checks here:
  - the negative control: lane 11's old layer (e6e709d04) gives no PNG in
    the service (it silently fell back to a linear gradient) but does in
    the normal CLI;
  - every PNG in the exported HTML decodes (zlib, CRC) and its pixels equal
    tab/mesh_paint's raster at that size, exactly; cold, warm and restarted
    exports are the same document;
  - slices stay under the service's 2 s (vm.rs: Limits.slice), with margin;
  - a caller that can't yield, a failing layer, the export's time, small and
    out-of-range budgets, 300 meshes and the floors: every reduced layer and
    stand-in is marked and counted, never silent;
  - two interleaved exports give the documents they give alone;
  - a 16x16 random mesh over 1200x900 and five documents in a row: bounded
    slices, heap and cache.
Synthetic fixtures only; no Zeron launches."""
import base64
import os
import re
import shutil
import struct
import subprocess
import sys
import zlib
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
PLUGIN = Path(os.environ.get("P11_PLUGIN", LAB / "build" / "design-lab"))  # (tests/p11_mixed_check.py: a mixed copy)
STAGE = Path(os.environ.get("P11_STAGE", LAB / "build" / "p11-svc"))
OLD_SHA = "e6e709d04"
SLICE = 2.0  # vm.rs Limits.slice
MARGIN = 1.0  # what a slice may take here (the export's own work shares it)


def luau_string(text):
    eq = "=" * 8
    while f"]{eq}]" in text:
        eq += "="
    return f"[{eq}[\n{text}]{eq}]"


def stage():
    if STAGE.exists():
        shutil.rmtree(STAGE)
    (STAGE / "src").mkdir(parents=True)
    for f in PLUGIN.rglob("*.luau"):
        if f.is_symlink():
            continue
        rel = f.relative_to(PLUGIN).with_suffix("")
        out = STAGE / "src" / rel.with_suffix(".luau")
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text("return " + luau_string(f.read_text(encoding="utf-8", errors="replace")))
    old = subprocess.run(["git", "show", f"{OLD_SHA}:design-lab/overlay/engine/mesh_scene.luau"],
                         cwd=LAB, capture_output=True, text=True, check=True).stdout
    (STAGE / "src" / "engine" / "mesh_scene_old.luau").write_text("return " + luau_string(old))
    rel_plugin = os.path.relpath(PLUGIN, STAGE)
    rel_lib = os.path.relpath(HERE / "file_format" / "lib", STAGE)
    (STAGE / "src_normal_old.luau").write_text(old.replace('require("../tab/mesh_paint")',
                                                          f'require("{rel_plugin}/tab/mesh_paint")'))
    h = (HERE / "p11_service_harness.luau").read_text()
    h = h.replace('require("../../tests/file_format/lib")', f'require("{rel_lib}")')
    h = h.replace('require("../design-lab/', f'require("{rel_plugin}/')
    (STAGE / "harness.luau").write_text(h)


def decode_png(png):
    assert png[:8] == b"\x89PNG\r\n\x1a\n", "signature"
    i, idat, w, h = 8, b"", 0, 0
    while i < len(png):
        n = struct.unpack(">I", png[i:i + 4])[0]
        kind = png[i + 4:i + 8]
        body = png[i + 8:i + 8 + n]
        assert zlib.crc32(png[i + 4:i + 8 + n]) == struct.unpack(">I", png[i + 8 + n:i + 12 + n])[0], f"{kind} crc"
        if kind == b"IHDR":
            w, h, depth, ctype = struct.unpack(">IIBB", body[:10])
            assert depth == 8 and ctype == 6
        elif kind == b"IDAT":
            idat += body
        i += 12 + n
    raw = np.frombuffer(zlib.decompress(idat), np.uint8)
    stride = w * 4
    assert raw.size == (stride + 1) * h
    rows = raw.reshape(h, stride + 1)
    out = np.zeros((h, stride), np.int32)
    prev = np.zeros(stride, np.int32)
    for y in range(h):
        f = rows[y, 0]
        line = rows[y, 1:].astype(np.int32)
        cur = np.zeros(stride, np.int32)
        if f == 0:
            cur = line.copy()
        elif f == 2:
            cur = (line + prev) % 256
        elif f == 1:
            for x in range(stride):
                cur[x] = (line[x] + (cur[x - 4] if x >= 4 else 0)) % 256
        else:
            assert f == 4, f"filter {f}"
            for x in range(stride):
                a = cur[x - 4] if x >= 4 else 0
                b = prev[x]
                c = prev[x - 4] if x >= 4 else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                cur[x] = (line[x] + pr) % 256
        out[y] = cur
        prev = cur
    return w, h, out.reshape(h, w, 4)


def parse(out):
    blocks, lines = {}, {}
    cur = None
    for line in out.split("\n"):
        if line.startswith("BEGIN "):
            cur = {"label": line[6:], "layers": [], "refs": [], "stands": [], "info": ""}
        elif line.startswith("END "):
            blocks[cur["label"]] = cur
            cur = None
        elif cur is not None:
            k, _, v = line.partition(" ")
            if k == "INFO":
                cur["info"] = v
            elif k == "LAYER":
                cur["layers"].append([v, None])
            elif k == "PNG":
                cur["layers"][-1][1] = v
            elif k == "REF":
                w, h, b = v.split(" ", 2)
                cur["refs"].append((cur["layers"][-1][0], int(w), int(h), b))
            elif k == "STAND":
                cur["stands"].append(v)
            elif k == "COUNT":
                cur["count"] = int(v)
        elif line[:1].isupper():
            k, _, v = line.partition(" ")
            lines.setdefault(k, []).append(v)
    return blocks, lines


def kv(s):
    head, _, notes = s.partition(" notes=")
    d = dict(re.findall(r"(\w+)=(\S*)", head))
    d["notes"] = notes
    return d


def distinct(block, flag):
    return len({t for t, _ in block["layers"] if flag in t} | {t for t in block["stands"] if flag in t})


failed = 0


def check(ok, what):
    global failed
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        failed += 1


def check_pixels(block):
    """Every PNG decodes; each distinct layer equals the reference raster."""
    worst = 0
    for tag, b64 in block["layers"]:
        decode_png(base64.b64decode(b64))
    for tag, w, h, ref in block["refs"]:
        png = next(b for t, b in block["layers"] if t == tag)
        pw, ph, px = decode_png(base64.b64decode(png))
        r = np.frombuffer(base64.b64decode(ref), np.uint8).reshape(h, w, 4).astype(np.int32)
        assert (pw, ph) == (w, h)
        worst = max(worst, int(np.abs(px - r).max()))
    return worst


def main():
    stage()
    p = subprocess.run(["luau", "harness.luau"], cwd=STAGE, capture_output=True, text=True, timeout=1200)
    if p.returncode != 0 or "DONE" not in p.stdout:
        print(p.stdout[-3000:], p.stderr[-3000:])
        sys.exit(1)
    blocks, lines = parse(p.stdout)
    for k in ("CONTROL",):
        for v in lines.get(k, []):
            print("     control", v)
    ctl = lines["CONTROL"]
    check(ctl[0].startswith("old_service no-png") and "linear-gradient" in ctl[0],
          "negative control: the old layer gives no PNG in the service (a silent linear stand-in)")
    check(ctl[1] == "old_normal png", "negative control: the old layer does give a PNG with buffer")
    check(ctl[2] == "buffer nil nil nil", "the sandbox has no buffer, debug or loadstring")

    cold = blocks["cold"]
    info = kv(cold["info"])
    print("     cold", cold["info"])
    check(cold["count"] == 5 and len(cold["layers"]) == 5 and not cold["stands"], "cold export: five mesh layers, all PNGs")
    worst = check_pixels(cold)
    check(worst == 0 and len(cold["refs"]) == 4, f"decoded pixels equal the raster at their size ({len(cold['refs'])} distinct, worst {worst})")
    tags = [t for t, _ in cold["layers"]]
    check(tags[0] == tags[1] and "@400x300" in tags[0], "the turned element's layer is its own box, as the plain one")
    check(any("o0.500" in t for t in tags), "fill opacity in the marker (and baked in the reference)")
    check(not any("!" in t for t in tags), "nothing reduced at the default budget")
    check(float(info["longest_slice"]) < MARGIN and int(info["yields"]) > 0,
          f"cold: {info['slices']} slices, longest {info['longest_slice']} s (< {MARGIN}; the service allows {SLICE})")
    warm = kv(lines["WARM"][0])
    print("     warm", lines["WARM"][0])
    check(warm["same"] == "true" and warm["drawn"] == "0", "warm export: the same document, nothing drawn")
    check(float(warm["longest_slice"]) < MARGIN, "warm slices bounded")
    check(kv(lines["RESTART"][0])["same"] == "true", "after a restart (cold modules): the same document")

    ny = blocks["nonyield"]
    nyi = kv(ny["info"])
    print("     nonyield", ny["info"])
    check(nyi["yielding"] == "false" and float(nyi["total"]) < SLICE * 0.75,
          f"a caller that can't yield: one slice, {nyi['total']} s in all")
    marked = distinct(ny, "!reduced") + distinct(ny, "!stand-in")
    check(marked == int(nyi["reduced"]) + int(nyi["stand_ins"]) and ny["count"] == 5,
          f"  and what it couldn't fit is marked and counted ({nyi['reduced']} reduced, {nyi['stand_ins']} stand-ins)")
    check(check_pixels(ny) == 0, "  its PNGs are still the mesh, exactly, at their size")

    il = kv(lines["INTERLEAVE"][0])
    print("     interleave", lines["INTERLEAVE"][0])
    check(il["a_same"] == "true" and il["b_same"] == "true", "two interleaved exports: each the document it gives alone")
    check(float(il["last_waited"]) > 0, "two interleaved exports: one waited while the other drew (they did interleave)")
    bz = kv(lines["BUSY"][0])
    print("     busy", lines["BUSY"][0])
    check(bz["a_same"] == "true" and bz["b_same"] == "true" and float(bz["last_waited"]) > 1,
          "two exports beside a task holding its turns 0.5 s: the same documents (others' turns aren't counted as mesh work)")
    check(float(il["longest_slice"]) < MARGIN, "  slices bounded")

    su = kv(lines["SUSPEND"][0])
    print("     suspend", lines["SUSPEND"][0])
    for r in lines.get("SUSPEND_SOLO", []) + lines.get("SUSPEND_REP", []):
        print("     suspend report", r)
    print("     suspend order", lines["SUSPEND_LOG"][0][:300])
    check(su["a_ok"] == "true" and su["b_ok"] == "true", "Export.html awaiting in both runs, two documents at once: both export")
    check(int(su["a_collect"]) >= 1 and int(su["a_final"]) >= 1 and int(su["b_collect"]) >= 1 and int(su["b_final"]) >= 1,
          "  each suspended in its collect run and in its final run")
    check(su["interleaved"] == "true", "  the other document ran while one was suspended")
    check(su["a_same"] == "true" and su["b_same"] == "true", "  each the document it gives alone (scale 1 vs 3, budget 4 Mpx vs 60000 px: no leak)")
    check(su["a_rep_same"] == "true" and su["b_rep_same"] == "true", "  each task's MeshHtml.last() its own export's counts")
    check(su["placeholder"] == "false", "  no collect placeholder in either document")
    check(float(su["longest_slice"]) < MARGIN, f"  slices bounded ({su['longest_slice']} s)")
    sa_, sb_ = blocks["susp_a"], blocks["susp_b"]
    w = max(check_pixels(sa_), check_pixels(sb_))
    check(w == 0 and len(sa_["refs"]) >= 4 and len(sb_["refs"]) >= 2, f"  decoded pixels equal the raster at their size (worst {w})")
    check(distinct(sb_, "!reduced") >= 1 and distinct(sa_, "!reduced") == 0, "  the 60000 px budget reduces (marked) only its own document")
    ff = kv(lines["FIRSTFAIL"][0])
    print("     first-run failure", lines["FIRSTFAIL"][0])
    check(ff["a_ok"] == "false" and "hook_failed_in_pass_1_(collect)_of_A" in ff["a_err"], "a hook failing in the first run only: the export raises that error (not swallowed)")
    check(ff["b_same"] == "true", "  the document exporting meanwhile is untouched")
    check(ff["next_same"] == "true", "  the next export is whole (no context left behind)")
    fl = kv(lines["FINALFAIL"][0])
    print("     final-run failure", lines["FINALFAIL"][0])
    check(fl["a_ok"] == "false" and "hook_failed_in_pass_2_(final)_of_A" in fl["a_err"] and fl["b_same"] == "true",
          "a hook failing in the final run only: that error, the other document untouched")
    er = blocks["error"]
    eri = kv(er["info"])
    print("     error", er["info"])
    check(len(er["stands"]) >= 1 and int(eri["stand_ins"]) >= 1 and "simulated" in eri["notes"],
          "a layer that fails to draw: a marked stand-in, counted, with its reason")
    check(check_pixels(er) == 0, "  the other layers still exact")
    to = blocks["timeout"]
    toi = kv(to["info"])
    print("     timeout", to["info"])
    check(int(toi["stand_ins"]) >= 1 and distinct(to, "!stand-in") == int(toi["stand_ins"]) and "time" in toi["notes"],
          "past the export's time: marked stand-ins, counted")
    bad = lines["BADDOC"][0]
    check(bad.startswith("ok=false") and "export failed here" in bad, "an Export.html that fails: its error reaches the caller")

    bu = blocks["budget"]
    bui = kv(bu["info"])
    print("     budget", bu["info"])
    check(int(bui["reduced"]) >= 1 and int(bui["pixels"]) <= 30000, f"30000 px budget: {bui['reduced']} reduced, {bui['pixels']} px")
    check(distinct(bu, "!reduced") == int(bui["reduced"]), "  each reduced layer marked")
    check(check_pixels(bu) == 0, "  reduced layers are still the mesh, exactly, at their size")
    many = blocks["many"]
    mi = kv(many["info"])
    print("     many", many["info"])
    check(int(mi["layers"]) == 300 and int(mi["stand_ins"]) == 44 and distinct(many, "!stand-in") == 44,
          "300 meshes: 256 drawn, 44 marked stand-ins past the layer limit")
    check(float(mi["longest_slice"]) < MARGIN and float(mi["total"]) < 25, f"  {mi['slices']} slices, longest {mi['longest_slice']} s, {mi['total']} s in all")
    fl = kv(lines["FLOORS"][0])
    print("     floors", lines["FLOORS"][0])
    check(int(fl["pixels"]) <= 4096 and int(fl["stand_ins"]) > 0 and int(fl["stand_ins"]) + int(fl["reduced"]) == 300 - (int(fl["layers"]) - int(fl["stand_ins"]) - int(fl["reduced"])) ,
          "a 4096 px budget under 300 floors: within it, the rest marked")
    ov = blocks["override"]
    ovi = kv(ov["info"])
    print("     override", ov["info"])
    check(int(ovi["stand_ins"]) == 0 and check_pixels(ov) == 0, "scale 100 and 1e12 px: clamped (8, 16 Mpx), exact")
    big8 = max((decode_png(base64.b64decode(b))[0] for t, b in ov["layers"]), default=0)
    check(big8 <= 8192, f"  widest layer {big8} px")
    check(lines["NAN"][0].startswith("same_as_default=true"), "NaN and negative overrides fall back to the defaults")

    big = blocks["big"]
    bi = kv(big["info"])
    print("     big", big["info"])
    check(check_pixels(big) == 0 and not big["stands"], "16x16 random over 1200x900: exact")
    check(float(bi["longest_slice"]) < MARGIN, f"  {bi['slices']} slices, longest {bi['longest_slice']} s, {bi['total']} s in all")
    check(int(bi["heap_peak_kb"]) < 128 * 1024, f"  heap peak {int(bi['heap_peak_kb']) // 1024} MiB (service 256 MiB, collected past half)")
    sq = kv(lines["SEQUENCE"][0])
    print("     sequence", lines["SEQUENCE"][0])
    check(int(sq["cache_bytes_max"]) <= int(sq["cache_limit"]) and float(sq["longest_slice"]) < MARGIN,
          "five documents in a row: cache within its limit, slices bounded")
    print("FAILED" if failed else "OK", f"({failed} failed)")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
