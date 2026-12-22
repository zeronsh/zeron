#!/usr/bin/env python3
"""Download Google Fonts families into Design Lab's private font cache.

Run this yourself when you want a family. The plugin never downloads fonts:
``font_patch.py`` copies the cached files into the next build.

    python3 design-lab/fonts/fetch.py "Inter:400,500,600,700" "DM Sans" --italic
    python3 design-lab/fonts/fetch.py --common

Requests go only over HTTPS to fonts.googleapis.com (CSS) and
fonts.gstatic.com (font files), with a generic user agent, no cookies, no
referrer and no proxy from the environment unless ``--proxy-env``. Nothing
is logged. Stdout carries one JSON object: the cache folder and one entry
per requested face (status cached, fetched, missing or error). Exit status
0 when every face is in the cache, 1 when any is missing or failed, 2 for
bad arguments.

Cache layout, by family and weight:
    <cache>/google/<family-slug>/<family-slug>-<weight>[i].ttf
    <cache>/google/<family-slug>/meta.json
The cache defaults to ~/.local/share/zeron-design-lab/fonts, or
DESIGN_LAB_FONT_CACHE. Any TTF or OTF you place under it is picked up too.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

DEFAULT_CACHE = "~/.local/share/zeron-design-lab/fonts"
ALLOWED_HOSTS = frozenset({"fonts.googleapis.com", "fonts.gstatic.com"})
CSS_HOST = "fonts.googleapis.com"
FILE_HOST = "fonts.gstatic.com"
USER_AGENT = "design-lab-fonts/1"  # not a browser: Google then serves TrueType
MAX_CSS = 512 * 1024
MAX_FONT = 16 * 1024 * 1024
TIMEOUT = 20
DEFAULT_WEIGHTS = (400, 500, 600, 700)
ALL_WEIGHTS = (100, 200, 300, 400, 500, 600, 700, 800, 900)
# Geist and Geist Mono first, every weight (the person's documents use them), then common UI faces.
EVERY_WEIGHT = ("Geist", "Geist Mono")
COMMON = (
    "Inter", "DM Sans", "Space Grotesk", "Manrope", "Plus Jakarta Sans", "Poppins", "Roboto", "Open Sans", "Montserrat", "Lato", "Outfit", "Sora", "Work Sans", "Nunito Sans", "IBM Plex Sans",
    "IBM Plex Mono", "JetBrains Mono", "Source Serif 4", "Playfair Display", "Fraunces", "Instrument Sans",
    "Lora", "Bricolage Grotesque", "Figtree", "Onest", "Urbanist", "Rubik", "Archivo",
)
SFNT_MAGIC = (b"\x00\x01\x00\x00", b"OTTO", b"true", b"ttcf")
FAMILY_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 ]{0,63}$")


class FetchError(Exception):
    pass


def slug(family):
    return re.sub(r"[^a-z0-9]+", "-", family.lower()).strip("-")


def face_name(family, weight, italic):
    return f"{slug(family)}-{weight}{'i' if italic else ''}.ttf"


def is_sfnt(data):
    return len(data) >= 12 and data[:4] in SFNT_MAGIC


def check_url(url):
    """Only https URLs on the allowlisted hosts, on the default port, with no credentials."""
    u = urllib.parse.urlsplit(url)
    if u.scheme != "https" or u.hostname not in ALLOWED_HOSTS or u.port not in (None, 443) \
            or u.username or u.password:
        raise FetchError(f"refused URL outside the allowlist: {u.scheme}://{u.hostname}")
    return u


class _Redirects(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        check_url(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def make_opener(proxy_env=False):
    handlers = [_Redirects()]
    if not proxy_env:
        handlers.append(urllib.request.ProxyHandler({}))
    opener = urllib.request.build_opener(*handlers)
    opener.addheaders = []  # no Python-urllib agent, only what get() sends

    def get(url, limit):
        check_url(url)
        req = urllib.request.Request(url, headers={
            "User-Agent": USER_AGENT, "Accept": "*/*", "Accept-Encoding": "identity"})
        try:
            with opener.open(req, timeout=TIMEOUT) as r:
                check_url(r.geturl())
                data = r.read(limit + 1)
                status = r.status
        except urllib.error.HTTPError as e:
            return e.code, b""
        except (urllib.error.URLError, OSError) as e:
            raise FetchError(f"network error: {getattr(e, 'reason', e)}") from None
        if len(data) > limit:
            raise FetchError(f"response from {urllib.parse.urlsplit(url).hostname} exceeds {limit} bytes")
        return status, data
    return get


def parse_spec(spec):
    """'Inter:400,700' or 'DM Sans' → (family, [weights])."""
    family, _, rest = spec.partition(":")
    family = " ".join(family.split())
    if not FAMILY_RE.match(family):
        raise ValueError(f"bad family name {spec!r}")
    weights = []
    for part in filter(None, re.split(r"[,;\s]+", rest)):
        w = int(part)
        if not 100 <= w <= 900 or w % 100:
            raise ValueError(f"bad weight {part!r} for {family} (100 to 900, in hundreds)")
        weights.append(w)
    return family, sorted(set(weights)) or list(DEFAULT_WEIGHTS)


def css_url(family, faces):
    """faces: [(weight, italic)] → a css2 URL for exactly those faces."""
    fam = urllib.parse.quote(family, safe=" ").replace(" ", "+")
    if any(i for _, i in faces):
        axis = ";".join(f"{int(i)},{w}" for w, i in sorted(faces, key=lambda f: (f[1], f[0])))
        return f"https://{CSS_HOST}/css2?family={fam}:ital,wght@{axis}"
    return f"https://{CSS_HOST}/css2?family={fam}:wght@{';'.join(str(w) for w, _ in sorted(faces))}"


def parse_css(css, family):
    """@font-face blocks for `family` → {(weight, italic): url}. Only one url per face: the
    first, so a unicode-range split (which a non-browser agent doesn't get) can't mix."""
    out = {}
    for block in re.findall(r"@font-face\s*\{([^}]*)\}", css):
        fam = re.search(r"font-family:\s*['\"]?([^;'\"]+)", block)
        if fam and fam.group(1).strip().lower() != family.lower():
            continue
        w = re.search(r"font-weight:\s*(\d+)", block)
        italic = re.search(r"font-style:\s*italic", block) is not None
        url = re.search(r"src:\s*url\(\s*['\"]?([^)'\"]+)['\"]?\s*\)", block)
        if not url:
            continue
        key = (int(w.group(1)) if w else 400, italic)
        out.setdefault(key, url.group(1))
    return out


def write_atomic(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".part")
    tmp.write_bytes(data)
    os.replace(tmp, path)


def fetch_family(family, weights, italic, cache, get):
    folder = cache / "google" / slug(family)
    wanted = [(w, False) for w in weights] + ([(w, True) for w in weights] if italic else [])
    results = {}
    todo = []
    for w, i in wanted:
        f = folder / face_name(family, w, i)
        if f.is_file() and is_sfnt(f.read_bytes()[:12]):
            results[(w, i)] = {"status": "cached", "file": str(f)}
        else:
            todo.append((w, i))
    if todo:
        status, body = get(css_url(family, todo), MAX_CSS)
        urls = {}
        if status == 200:
            urls = parse_css(body.decode("utf-8", "replace"), family)
        elif status == 400:
            # A weight the family lacks fails the whole request: ask one face at a time.
            for face in todo:
                s, b = get(css_url(family, [face]), MAX_CSS)
                if s == 200:
                    urls.update(parse_css(b.decode("utf-8", "replace"), family))
                elif s != 400:
                    raise FetchError(f"fonts.googleapis.com answered {s}")
        else:
            raise FetchError(f"fonts.googleapis.com answered {status}")
        for face in todo:
            url = urls.get(face)
            if not url:
                results[face] = {"status": "missing"}
                continue
            try:
                if urllib.parse.urlsplit(url).hostname != FILE_HOST:
                    raise FetchError("font URL not on fonts.gstatic.com")
                s, data = get(url, MAX_FONT)
                if s != 200:
                    raise FetchError(f"fonts.gstatic.com answered {s}")
                if not is_sfnt(data):
                    raise FetchError("not a TrueType or OpenType file")
                f = folder / face_name(family, *face)
                write_atomic(f, data)
                results[face] = {"status": "fetched", "file": str(f)}
            except FetchError as e:
                results[face] = {"status": "error", "error": str(e)}
    meta_faces = []
    for (w, i), r in sorted(results.items(), key=lambda kv: (kv[0][1], kv[0][0])):
        if "file" in r:
            data = Path(r["file"]).read_bytes()
            r["bytes"] = len(data)
            r["sha256"] = hashlib.sha256(data).hexdigest()
            meta_faces.append({"weight": w, "italic": i, "file": Path(r["file"]).name, "sha256": r["sha256"]})
    if meta_faces:
        meta = folder / "meta.json"
        old = {}
        if meta.is_file():
            try:
                old = {(f["weight"], f["italic"]): f for f in json.loads(meta.read_text()).get("faces", [])}
            except (ValueError, KeyError, TypeError):
                old = {}
        old.update({(f["weight"], f["italic"]): f for f in meta_faces})
        write_atomic(meta, (json.dumps({"family": family, "source": "Google Fonts",
                                        "faces": sorted(old.values(), key=lambda f: (f["italic"], f["weight"]))},
                                       indent=1) + "\n").encode())
    return [dict(family=family, weight=w, italic=i, **results[(w, i)]) for w, i in wanted]


def run(specs, cache, italic=False, get=None, dry_run=False):
    cache = Path(cache).expanduser()
    out = {"cache": str(cache), "results": []}
    if dry_run:
        for family, weights in specs:
            for w in weights:
                for i in ([False, True] if italic else [False]):
                    f = cache / "google" / slug(family) / face_name(family, w, i)
                    out["results"].append(dict(family=family, weight=w, italic=i, file=str(f),
                                               status="cached" if f.is_file() else "would-fetch"))
        out["ok"] = True
        return out
    get = get or make_opener()
    for family, weights in specs:
        try:
            out["results"] += fetch_family(family, weights, italic, cache, get)
        except FetchError as e:
            out["results"] += [dict(family=family, weight=w, italic=i, status="error", error=str(e))
                               for w in weights for i in ([False, True] if italic else [False])]
    out["ok"] = all(r["status"] in ("cached", "fetched") for r in out["results"])
    return out


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("families", nargs="*", help='"Family" or "Family:400,700"')
    p.add_argument("--common", action="store_true", help="add Geist and Geist Mono (every weight), then " + ", ".join(COMMON[:6]) + ", …")
    p.add_argument("--weights", default="", help="weights for families given without any (default 400,500,600,700)")
    p.add_argument("--italic", action="store_true", help="also fetch the italic of each weight")
    p.add_argument("--cache", default=os.environ.get("DESIGN_LAB_FONT_CACHE") or DEFAULT_CACHE)
    p.add_argument("--proxy-env", action="store_true", help="use the proxy named by the environment")
    p.add_argument("--dry-run", action="store_true", help="show what would be fetched, without network")
    a = p.parse_args(argv)
    try:
        default = parse_spec("x:" + a.weights)[1] if a.weights else list(DEFAULT_WEIGHTS)
        specs = []
        for s in list(a.families):
            fam, ws = parse_spec(s)
            specs.append((fam, ws if ":" in s else default))
        if a.common:
            specs += [(fam, list(ALL_WEIGHTS)) for fam in EVERY_WEIGHT]
            specs += [(fam, default) for fam in COMMON]
    except ValueError as e:
        p.error(str(e))
    if not specs:
        p.error("name at least one family, or --common")
    seen, unique = set(), []
    for fam, ws in specs:
        if fam.lower() not in seen:
            seen.add(fam.lower())
            unique.append((fam, ws))
    out = run(unique, a.cache, a.italic, None if a.dry_run else make_opener(a.proxy_env), a.dry_run)
    json.dump(out, sys.stdout, indent=1)
    sys.stdout.write("\n")
    return 0 if out["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
