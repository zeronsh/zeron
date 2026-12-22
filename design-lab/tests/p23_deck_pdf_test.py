#!/usr/bin/env python3
"""Lane 23 + lane 22: the Slides deck exported as a real PDF through lane 22's writer.

    python3 -B design-lab/tests/p23_deck_pdf_test.py [--lane22 DIR] [--loader FILE] [--keep]

Assembles a private copy with lane 01's current loader and its own lane set (01 carries merged copies of 22 and
23), then lays lane 22's and this branch's current files over it. Then it runs
tests/p23_deck_pdf_probe.luau in the copy and checks the PDFs with pdfinfo, pdftotext and qpdf:
- the deck of page "Talk" exported while the editor is on "Cover"
- deck order (not layer order), the skipped slide left out, repeated names "Title" kept apart
- each page at its own slide size, nested frames inside their slide
- bookmarks in deck order with the frame names, page labels with deck numbers
- a selected subset in non-tree order comes out in deck order
Scratch lives under ~/Documents/dev/tmp (p23-deck-*), removed unless --keep.
"""
import argparse
import base64
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
SWARM = LAB.parent.parent
DEVTMP = Path.home() / "Documents/dev/tmp"

OWN23 = ["engine/deck.luau", "engine/web_deliver.luau", "engine/web_motion.luau", "engine/ext/p23_slides.luau",
         "tab/slides.luau", "tab/slides_pdf.luau", "tab/web_export.luau", "tab/ext/p23_slides.luau"]

FAILS = []


def check(name, cond, detail=""):
    print(("ok   " if cond else "FAIL ") + name + ("" if cond else f"   {detail}"))
    if not cond:
        FAILS.append(name)


def own22(lab22):
    # lane 22's files: vx_* modules and its p22 extensions
    files = [str(p.relative_to(lab22 / "overlay")) for p in (lab22 / "overlay").rglob("*.luau")
             if p.name.startswith("vx_") or p.name.startswith("p22_")]
    parity = [p.name for p in (lab22 / "parity").glob("p22_*.py")]
    return parity, files


def sections(text):
    out, key, buf = {}, None, []
    for line in text.splitlines():
        if line.startswith("@@") and line != "@@end":
            key, buf = line[2:], []
        elif line == "@@end" and key:
            out[key] = "\n".join(buf)
            key = None
        elif key:
            buf.append(line)
    return out


def pdf_facts(path):
    info = subprocess.run(["pdfinfo", "-f", "1", "-l", "99", str(path)], capture_output=True, text=True, check=True).stdout
    pages = int(re.search(r"^Pages:\s+(\d+)", info, re.M).group(1))
    sizes = [f"{float(w):g}x{float(h):g}" for w, h in re.findall(r"^Page\s+\d+ size:\s+([\d.]+) x ([\d.]+)", info, re.M)]
    texts = []
    for i in range(1, pages + 1):
        t = subprocess.run(["pdftotext", "-f", str(i), "-l", str(i), "-layout", str(path), "-"],
                           capture_output=True, text=True, check=True).stdout
        texts.append(" ".join(t.split()))
    js = json.loads(subprocess.run(["qpdf", "--json", "--json-key=outlines", "--json-key=pagelabels", str(path)],
                                   capture_output=True, text=True, check=True).stdout)
    outlines = [(o.get("title"), o.get("destpageposfrom1")) for o in js.get("outlines", [])]
    labels = js.get("pagelabels", [])
    return {"pages": pages, "sizes": sizes, "texts": texts, "outlines": outlines, "labels": labels}


def label_list(labels, pages):
    # expand /PageLabels ranges into one label per page (decimal style with optional prefix)
    out = [None] * pages
    ranges = sorted(((l.get("index", 0), l.get("label", {})) for l in labels), key=lambda x: x[0])
    for n, (start, lab) in enumerate(ranges):
        end = ranges[n + 1][0] if n + 1 < len(ranges) else pages
        prefix = str(lab.get("/P", "")).removeprefix("u:")
        style = lab.get("/S")
        first = int(lab.get("/St", 1))
        for k, i in enumerate(range(start, end)):
            out[i] = prefix + (str(first + k) if style == "/D" else "")
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--lane22", type=Path, default=SWARM / "22/design-lab")
    ap.add_argument("--loader", type=Path, default=SWARM / "01/design-lab/parity/loader.py")
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    DEVTMP.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p23-deck-", dir=DEVTMP))
    try:
        p22, o22 = own22(a.lane22)
        check("lane 22 files found", any(f.endswith("vx_delivery.luau") for f in o22) and p22, (p22, o22))
        # Lane 01 now carries its own merged copies of lanes 22 and 23, so staged lane folders would conflict
        # with them in the loader. Assemble 01's own lane set, then lay lane 22's and this branch's current
        # files over the copy: their writer and this branch's deck code are what get tested.
        out = tmp / "out"
        out.mkdir()
        r = subprocess.run([sys.executable, "-B", str(a.loader), "--out", str(out), "--only", "01,22,23", "--analyze"],
                           capture_output=True, text=True, cwd=a.loader.parent.parent.parent)
        check("loader 01+22+23 --analyze", r.returncode == 0 and "all Luau files compile" in r.stdout, r.stdout[-800:] + r.stderr[-800:])
        root = out / "design-lab"
        for lab, files in ((a.lane22, o22), (LAB, OWN23)):
            for f in files:
                (root / f).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(lab / "overlay" / f, root / f)
        bad = subprocess.run(["luau-compile", "--null", *[str(root / f) for f in o22 + OWN23]], capture_output=True, text=True) \
            if shutil.which("luau-compile") else None
        check("current lane 22 and 23 files compile in the copy", bad is None or bad.returncode == 0,
              bad and (bad.stdout + bad.stderr)[-800:])
        shutil.copy(HERE / "p23_deck_pdf_probe.luau", root / "p23_deck_pdf_probe.luau")
        r = subprocess.run(["luau", "p23_deck_pdf_probe.luau"], capture_output=True, text=True, cwd=root, timeout=300)
        check("probe runs", r.returncode == 0, r.stdout[-1500:] + r.stderr[-1500:])
        s = sections(r.stdout)
        deck = s.get("deck", "")
        check("deck: Talk's slides in deck order, skipped left out",
              deck.startswith("t2:Title:960x540,ag:Agenda:800x450,t1:Title:640x360"), deck)
        exp_labels = deck.split("labels=")[-1].split(",")
        check("labels number shown slides (the presenter's i / n)", exp_labels == ["1", "2", "3"], exp_labels)
        check("selected {t1, t2} goes out in deck order, labelled 1 and 3", s.get("selected", "") == "t2,t1\nlabels=1,3", s.get("selected"))

        expect_sizes = ["960x540", "800x450", "640x360"]
        expect_text = ["Closing line", "Agenda items", "Opening line"]
        for key in ("headless", "window"):
            pdf = tmp / f"{key}.pdf"
            pdf.write_bytes(base64.b64decode(s.get(key, "")))
            f = pdf_facts(pdf)
            check(f"{key}: 3 pages", f["pages"] == 3, f)
            check(f"{key}: each page at its own slide size, in deck order", f["sizes"] == expect_sizes, f["sizes"])
            check(f"{key}: page text in deck order",
                  all(t in f["texts"][i] for i, t in enumerate(expect_text)) if len(f["texts"]) == 3 else False, f["texts"])
            check(f"{key}: nested frame inside its slide", "Nested words" in (f["texts"][2] if len(f["texts"]) == 3 else ""), f["texts"])
            check(f"{key}: cover page and skipped notes absent",
                  not any("Cover page" in t or "Skipped notes" in t for t in f["texts"]), f["texts"])
            check(f"{key}: bookmarks in deck order, repeated names kept",
                  f["outlines"] == [("Title", 1), ("Agenda", 2), ("Title", 3)], f["outlines"])
            got = label_list(f["labels"], f["pages"])
            check(f"{key}: page labels are the deck numbers", got == exp_labels, (got, f["labels"]))
            print(f"     {key}: sizes={f['sizes']} outlines={f['outlines']} labels={got}")
        print("     " + s.get("headless_meta", "") + "  " + s.get("window_meta", ""))
        pdf = tmp / "selected.pdf"
        pdf.write_bytes(base64.b64decode(s.get("window_selected", "")))
        f = pdf_facts(pdf)
        sel_labels = s.get("selected", "").split("labels=")[-1].split(",")
        check("selected: 2 pages, deck order t2 then t1", f["sizes"] == ["960x540", "640x360"]
              and "Closing line" in f["texts"][0] and "Opening line" in f["texts"][1], f)
        check("selected: bookmarks Title, Title; labels keep deck numbers",
              f["outlines"] == [("Title", 1), ("Title", 2)] and label_list(f["labels"], f["pages"]) == sel_labels,
              (f["outlines"], f["labels"], sel_labels))
    finally:
        if a.keep:
            print(f"kept {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)
    print("p23_deck_pdf_test: " + ("passed" if not FAILS else f"FAILED ({len(FAILS)})"))
    return 1 if FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
