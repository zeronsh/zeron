#!/usr/bin/env python3
"""fonts/fetch.py without network: a fake transport answers every request.

    python3 -B design-lab/tests/font_fetch_test.py
"""
import importlib.util
import io
import json
from contextlib import redirect_stdout
from pathlib import Path
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from font_support import make_font  # noqa: E402

spec = importlib.util.spec_from_file_location("lab_fetch", HERE.parent / "fonts/fetch.py")
fetch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fetch)


def css(family, faces):
    return "".join(
        f"@font-face {{ font-family: '{family}'; font-style: {'italic' if i else 'normal'}; font-weight: {w};"
        f" src: url(https://fonts.gstatic.com/s/{fetch.slug(family)}/{w}{'i' if i else ''}.ttf) format('truetype'); }}\n"
        for w, i in faces).encode()


class Fake:
    """Google as far as these tests need: css2 answers 400 when any weight is absent."""

    def __init__(self, family, have, font_body=None, css_override=None):
        self.family, self.have, self.calls = family, set(have), []
        self.font_body, self.css_override = font_body, css_override

    def __call__(self, url, limit):
        fetch.check_url(url)
        self.calls.append(url)
        if url.startswith("https://fonts.googleapis.com/css2"):
            if self.css_override is not None:
                return 200, self.css_override
            spec = url.split(":", 2)[2]
            axis, _, values = spec.partition("@")
            faces = []
            for v in values.split(";"):
                if axis == "ital,wght":
                    i, w = v.split(",")
                    faces.append((int(w), i == "1"))
                else:
                    faces.append((int(v), False))
            if any(f not in self.have for f in faces):
                return 400, b""
            return 200, css(self.family, faces)
        name = url.rsplit("/", 1)[1]
        w, italic = int(name.split(".")[0].rstrip("i")), name.split(".")[0].endswith("i")
        body = self.font_body if self.font_body is not None else make_font(self.family, w, italic)
        return 200, body


class FetchTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.cache = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_fetches_by_family_and_weight(self):
        fake = Fake("DM Sans", {(400, False), (700, False)})
        out = fetch.run([("DM Sans", [400, 700])], self.cache, get=fake)
        self.assertTrue(out["ok"])
        self.assertEqual([r["status"] for r in out["results"]], ["fetched", "fetched"])
        self.assertTrue((self.cache / "google/dm-sans/dm-sans-700.ttf").is_file())
        meta = json.loads((self.cache / "google/dm-sans/meta.json").read_text())
        self.assertEqual([f["weight"] for f in meta["faces"]], [400, 700])
        self.assertIn("css2?family=DM+Sans:wght@400;700", fake.calls[0])

    def test_cache_hit_makes_no_request(self):
        fetch.run([("Inter", [400])], self.cache, get=Fake("Inter", {(400, False)}))
        fake = Fake("Inter", {(400, False)})
        out = fetch.run([("Inter", [400])], self.cache, get=fake)
        self.assertEqual(out["results"][0]["status"], "cached")
        self.assertEqual(fake.calls, [])

    def test_absent_weight_falls_back_per_face(self):
        fake = Fake("Geist", {(400, False)})
        out = fetch.run([("Geist", [400, 900])], self.cache, get=fake)
        self.assertEqual({r["weight"]: r["status"] for r in out["results"]}, {400: "fetched", 900: "missing"})
        self.assertFalse(out["ok"])

    def test_italic(self):
        fake = Fake("Manrope", {(400, False), (400, True)})
        out = fetch.run([("Manrope", [400])], self.cache, italic=True, get=fake)
        self.assertEqual([(r["italic"], r["status"]) for r in out["results"]], [(False, "fetched"), (True, "fetched")])
        self.assertIn(":ital,wght@0,400;1,400", fake.calls[0])
        self.assertTrue((self.cache / "google/manrope/manrope-400i.ttf").is_file())

    def test_rejects_non_font_bytes(self):
        fake = Fake("Sora", {(400, False)}, font_body=b"wOF2" + b"\0" * 40)
        out = fetch.run([("Sora", [400])], self.cache, get=fake)
        self.assertEqual(out["results"][0]["status"], "error")
        self.assertFalse(any(self.cache.rglob("*.ttf")))

    def test_font_url_must_be_gstatic(self):
        bad = b"@font-face { font-family: 'Lato'; font-weight: 400; src: url(https://evil.example/x.ttf); }"
        fake = Fake("Lato", {(400, False)}, css_override=bad)
        out = fetch.run([("Lato", [400])], self.cache, get=fake)
        self.assertEqual(out["results"][0]["status"], "error")
        self.assertEqual(len(fake.calls), 1)

    def test_allowlist(self):
        for url in ("http://fonts.googleapis.com/css2", "https://fonts.googleapis.com.evil.io/x",
                    "https://user:pw@fonts.gstatic.com/x", "https://fonts.gstatic.com:8443/x", "file:///etc/passwd"):
            with self.assertRaises(fetch.FetchError, msg=url):
                fetch.check_url(url)
        fetch.check_url("https://fonts.gstatic.com/s/inter/v1/x.ttf")

    def test_redirect_outside_allowlist_refused(self):
        h = fetch._Redirects()
        with self.assertRaises(fetch.FetchError):
            h.redirect_request(None, None, 302, "Found", {}, "https://tracker.example/pixel")

    def test_parse_spec(self):
        self.assertEqual(fetch.parse_spec("Plus Jakarta Sans:700,400"), ("Plus Jakarta Sans", [400, 700]))
        self.assertEqual(fetch.parse_spec("Inter")[1], [400, 500, 600, 700])
        for bad in ("Inter:450", "../etc", "Inter:1000", "x" * 80):
            with self.assertRaises(ValueError):
                fetch.parse_spec(bad)

    def test_cli_dry_run_contract(self):
        buf = io.StringIO()
        with redirect_stdout(buf):
            code = fetch.main(["Geist Mono:400", "--common", "--dry-run", "--cache", str(self.cache)])
        out = json.loads(buf.getvalue())
        self.assertEqual(code, 0)
        self.assertEqual(out["cache"], str(self.cache))
        fams = [r["family"] for r in out["results"]]
        self.assertEqual(fams[0], "Geist Mono")
        self.assertEqual(fams.count("Geist"), 9)  # every weight
        self.assertEqual(fams.count("Geist Mono"), 1)  # given explicitly first: kept as asked
        self.assertTrue(all(r["status"] == "would-fetch" for r in out["results"]))

    def test_opener_refuses_other_hosts(self):
        get = fetch.make_opener()
        with self.assertRaises(fetch.FetchError):
            get("https://example.com/", 10)


if __name__ == "__main__":
    unittest.main()
