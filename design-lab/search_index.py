#!/usr/bin/env python3
"""Build-time full text index for the local reference library.

write(root, catalog, source) reads the text sources behind catalog rows of the
text kinds (guides, styles, looks) and writes root/engine/reference_index.luau:
a single data-only table literal (strings and integers, no calls), bounded in
size, that engine/search.luau ranks against at runtime without loading the
asset blobs.

Index shape:
    v       format version
    w       base36 digits per document number
    docs    distinct source paths, relative to the asset root (1-based)
    stop    space-separated stop words, dropped from queries
    terms   term -> postings; each posting is w base36 digits (document
            number, 0-based) followed by one base36 digit (score 1-35,
            relative to the term's best document)

Run `python3 search_index.py --selftest` for the headless fixture test.
"""
import saved_names
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from pathlib import Path

VERSION = 1
TEXT_KINDS = ("guide", "style", "look")
TEXT_SUFFIXES = {"", ".md", ".markdown", ".txt", ".yaml", ".yml", ".json", ".css"}
MAX_SOURCE_BYTES = 512 * 1024
MIN_TERM, MAX_TERM = 2, 24
DOC_TERMS = 320      # most distinctive terms kept per document
TERM_POSTINGS = 48   # best documents kept per term
SHORT_DOC = 64       # weighted words below which a document's scores are damped
BUDGET = 640 * 1024  # hard cap for the generated module, in bytes
DIGITS = "0123456789abcdefghijklmnopqrstuvwxyz"
STOP = sorted(set("""
a about above after again all also am an and any are as at be because been before being below
between both but by can could did do does doing down during each either else etc few for from
further had has have having here how however i if in into is it its itself just let may me might
more most much must my no nor not now of off on once only or other our out over own per same
should so some such than that the their them then there these they this those through thus to
too under until up upon us use used uses using very via was we were what when where whether which
while who whom why will with within without would yet you your http https www com org
""".split()))
WORD = re.compile(r"[a-z0-9]+")


def tokens(text):
    """Lowercase ASCII words; search.luau splits queries the same way."""
    return WORD.findall(text.lower())


def _keep(term):
    return MIN_TERM <= len(term) <= MAX_TERM and term not in STOP and not (term.isdigit() and len(term) > 4)


def _weighted(text):
    counts = Counter()
    for line in text.splitlines():
        s = line.lstrip()
        # Headings, front matter names/descriptions and table headers weigh more.
        boost = 3 if s.startswith("#") or re.match(r"(name|title|description)\s*:", s) else 1
        for t in tokens(line):
            if _keep(t):
                counts[t] += boost
    return counts


def _b36(n, width):
    out = ""
    for _ in range(width):
        n, r = divmod(n, 36)
        out = DIGITS[r] + out
    if n:
        raise ValueError("number too large for width")
    return out


def _luau_str(s):
    out = ['"']
    for ch in s:
        o = ord(ch)
        if ch in '"\\':
            out.append("\\" + ch)
        elif o < 32 or o == 127:
            out.append("\\%03d" % o)
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


def _key(term):
    return term if re.fullmatch(r"[a-z_][a-z0-9_]*", term) and term not in _LUAU_KEYWORDS else "[" + _luau_str(term) + "]"


_LUAU_KEYWORDS = set("and break do else elseif end false for function if in local nil not or repeat return then true until while continue export type typeof".split())


def _sources(catalog, source, adapted=None):
    paths = []
    seen = set()
    root = source.resolve()
    for row in catalog:
        rel = row.get("path")
        if row.get("kind") not in TEXT_KINDS or not isinstance(rel, str) or rel in seen:
            continue
        seen.add(rel)
        path = (source / rel)
        if Path(rel).suffix.lower() not in TEXT_SUFFIXES or not path.is_file():
            continue
        try:
            path.resolve().relative_to(root)
        except ValueError:
            continue
        if path.is_symlink():
            continue
        if adapted and rel in adapted:
            data = adapted[rel].encode("utf-8")[:MAX_SOURCE_BYTES]
        else:
            with path.open("rb") as f:
                data = f.read(MAX_SOURCE_BYTES)
        paths.append((rel, data.decode("utf-8", "replace")))
    return paths


def _score(docs):
    """BM25 per (term, document); stored as 1..35 relative to the term's best document."""
    n = len(docs)
    lengths = [sum(c.values()) for c in docs]
    avg = (sum(lengths) / n) if n else 1
    df = Counter()
    for c in docs:
        df.update(c.keys())
    k1, b = 1.5, 0.75
    raw = []
    for c, length in zip(docs, lengths):
        row = {}
        # Stubs (attribution notes, agent manifests) should not outrank the guide they describe.
        prior = math.sqrt(min(1.0, length / SHORT_DOC))
        for t, tf in c.items():
            idf = math.log(1 + (n - df[t] + 0.5) / (df[t] + 0.5))
            row[t] = prior * idf * tf * (k1 + 1) / (tf + k1 * (1 - b + b * length / avg))
        raw.append(row)
    # Relative to the term's best document, so common words still rank well.
    top = defaultdict(float)
    for row in raw:
        for t, s in row.items():
            top[t] = max(top[t], s)
    return [{t: max(1, min(35, 1 + round(34 * s / (top[t] or 1)))) for t, s in row.items()} for row in raw], raw


def _render(paths, quant, raw, doc_terms, term_postings):
    width = 1
    while 36 ** width < max(1, len(paths)):
        width += 1
    postings = defaultdict(list)
    for i, (q, r) in enumerate(zip(quant, raw)):
        best = sorted(r, key=lambda t: (-r[t], t))[:doc_terms]
        for t in best:
            postings[t].append((r[t], i, q[t]))
    lines = ["-- Generated by design-lab/search_index.py. Data only.", "return {",
             f"v={VERSION},", f"w={width},", "docs={"]
    lines += [_luau_str(p) + "," for p, _ in paths]
    lines += ["},", "stop=" + _luau_str(" ".join(STOP)) + ",", "terms={"]
    for t in sorted(postings):
        ps = sorted(postings[t], key=lambda p: (-p[0], p[1]))[:term_postings]
        ps.sort(key=lambda p: p[1])
        lines.append(_key(t) + "=" + _luau_str("".join(_b36(i, width) + DIGITS[s] for _, i, s in ps)) + ",")
    lines += ["},", "}", ""]
    return "\n".join(lines)


def build(catalog, source, budget=BUDGET, *, adapted=None):
    """Return the module text for a catalog; shrinks per-document terms to fit budget."""
    paths = _sources(catalog, Path(source), adapted)
    docs = [_weighted(text) for _, text in paths]
    quant, raw = _score(docs)
    doc_terms, term_postings = DOC_TERMS, TERM_POSTINGS
    while True:
        text = _render(paths, quant, raw, doc_terms, term_postings)
        if len(text.encode()) <= budget:
            return text
        if doc_terms <= 16:
            raise ValueError("reference index does not fit its budget")
        doc_terms = doc_terms * 3 // 4
        term_postings = max(16, term_postings * 7 // 8)


def write(root, catalog, source, *, adapted=None):
    """Write root/engine/reference_index.luau for the built plugin at root."""
    out = Path(root) / "engine" / "reference_index.luau"
    out.parent.mkdir(parents=True, exist_ok=True)
    text = build(catalog, source, adapted=adapted)
    out.write_text(text, encoding="utf-8")
    return out


# --- headless self-test ---------------------------------------------------

FIXTURE = {
    (saved_names.SKILLS_DIR + "/better-typography/SKILL.md"):
        "---\nname: better-typography\ndescription: Typography rules for readable interfaces.\n---\n"
        "# Better typography\nPick a type scale. Line height and measure matter for typography.\n",
    (saved_names.SKILLS_DIR + "/better-typography/choosing-fonts.md"):
        "# Choosing fonts\nPair a serif with a sans. Typography starts with the font family.\n",
    (saved_names.SKILLS_DIR + "/better-typography/spacing-and-sizing.md"):
        "# Spacing and sizing\nTighten kerning on large display headings. Track small caps loosely.\n",
    (saved_names.SKILLS_DIR + "/better-typography/ATTRIBUTION.md"):
        "# Attribution\nTypography typography typography skill adapted from typography notes.\n",
    (saved_names.SKILLS_DIR + "/better-typography/LICENSE"):
        "MIT License. Typography skill typography files. Permission is granted.\n",
    (saved_names.SKILLS_DIR + "/better-accessibility/SKILL.md"):
        "---\nname: better-accessibility\ndescription: Accessibility checks.\n---\n"
        "# Better accessibility\nKeyboard focus, contrast and screen readers. Accessibility is not optional.\n",
    (saved_names.SKILLS_DIR + "/better-colors/accessibility-contrast.md"):
        "# Accessibility contrast\nWCAG contrast ratios for text colors. Accessibility of palettes.\n",
    (saved_names.GUIDE_DIR + "/guide/charts.md"):
        "# Charts\nAxis labels use small typography. Bars, lines and legends.\n",
    "styles/Brutalist Console.md":
        "# Brutalist Console\nMonospace typography, raw grids, harsh contrast.\n",
    "styles/Soft Bento.md":
        "# Soft Bento\nRounded cards in a bento grid with gentle shadows.\n",
    ("out/data/halo.lib" + saved_names.EXT): '{"children":[{"name":"typography accessibility kit body"}]}',
    "out/editor/goodies/shader-library/assets/halftone.glsl": "// halftone dots\nvoid main(){}\n",
}
FIXTURE_ROWS = [
    ("kit/halo-lib", "kit", "Halo Lib", ("out/data/halo.lib" + saved_names.EXT)),
    ("shader/halftone", "shader", "Halftone", "out/editor/goodies/shader-library/assets/halftone.glsl"),
    ("style/brutalist-console", "style", "Brutalist Console", "styles/Brutalist Console.md"),
    ("style/soft-bento", "style", "Soft Bento", "styles/Soft Bento.md"),
    ("look/brutalist-console-hero", "look", "Brutalist Console Hero", "styles/Brutalist Console.md"),
    ("guide/lab-guide-charts", "guide", "Charts", (saved_names.GUIDE_DIR + "/guide/charts.md")),
    ("guide/better-accessibility", "guide", "better-accessibility", (saved_names.SKILLS_DIR + "/better-accessibility/SKILL.md")),
    ("guide/skills-better-colors-accessibility-contrast", "guide", "Accessibility Contrast",
     (saved_names.SKILLS_DIR + "/better-colors/accessibility-contrast.md")),
    ("guide/skills-better-typography-choosing-fonts", "guide", "Choosing Fonts",
     (saved_names.SKILLS_DIR + "/better-typography/choosing-fonts.md")),
    ("guide/skills-better-typography-attribution", "guide", "Attribution",
     (saved_names.SKILLS_DIR + "/better-typography/ATTRIBUTION.md")),
    ("guide/skills-better-typography-license", "guide", "License", (saved_names.SKILLS_DIR + "/better-typography/LICENSE")),
    ("guide/better-typography", "guide", "better-typography", (saved_names.SKILLS_DIR + "/better-typography/SKILL.md")),
    ("guide/skills-better-typography-spacing-and-sizing", "guide", "Spacing And Sizing",
     (saved_names.SKILLS_DIR + "/better-typography/spacing-and-sizing.md")),
    ("guide/typography", "guide", "Typography", (saved_names.SKILLS_DIR + "/better-typography/SKILL.md")),
]


def _check_data_only(text):
    # Every line is a comment, a structural token, or key=string/integer.
    allowed = re.compile(r'^(--.*|return \{|\}|\},|[a-z]+=\{|[a-z]+=\d+,|"(?:[^"\\]|\\.)*",'
                         r'|(?:[a-z_][a-z0-9_]*|\["(?:[^"\\]|\\.)*"\])="(?:[^"\\]|\\.)*",|)$')
    bad = [line for line in text.split("\n") if not allowed.match(line)]
    assert not bad, f"non-data lines: {bad[:3]}"


def selftest():
    here = Path(__file__).resolve().parent
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="design-lab-search-", dir=base))
    source, root = tmp / "assets", tmp / "plugin"
    for rel, text in FIXTURE.items():
        (source / rel).parent.mkdir(parents=True, exist_ok=True)
        (source / rel).write_text(text)
    catalog = [dict(id=i, kind=k, title=t, path=p, body="b" + str(n)) for n, (i, k, t, p) in enumerate(FIXTURE_ROWS)]
    out = write(root, catalog, source)
    text = out.read_text()
    _check_data_only(text)
    assert text == build(catalog, source), "output is not deterministic"
    assert ("halo.lib" + saved_names.EXT) not in text and "halftone.glsl" not in text, "non-text kinds must not be indexed"
    assert "kit body" not in text, "source text must not be copied"
    assert text.count("styles/Brutalist Console.md") == 1, "shared paths are indexed once"
    small = build(catalog, source, budget=len(text.encode()) - 1)
    assert len(small.encode()) < len(text.encode()), "budget is not enforced"
    engine = root / "engine"
    shutil.copy(here / "overlay/engine/search.luau", engine / "search.luau")
    shutil.copy(here / "tests/search_test.luau", engine / "search_test.luau")
    rows = ",\n".join("{" + ",".join(f"{k}={_luau_str(v)}" for k, v in r.items()) + "}" for r in catalog)
    (engine / "fixture_catalog.luau").write_text("return {\n" + rows + "\n}\n")
    subprocess.run(["luau", "search_test.luau"], cwd=engine, check=True)
    analyze = shutil.which("luau-analyze")
    if analyze:
        subprocess.run([analyze, "search.luau"], cwd=engine, check=True)
    print(f"search_index selftest ok ({len(text.encode())} bytes) in {tmp}")
    return tmp


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        selftest()
    else:
        sys.exit("usage: search_index.py --selftest")
