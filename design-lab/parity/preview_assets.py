"""Design Lab Preview: the parity launcher's dedicated, verified copies (launch.py --preview).

A preview package folder holds design-lab/ (the plugin), ui/ (the window's UI) and bin/
(exactly zeron, zeron-engine and zeron-zgx). Other entries in it (provenance, checksums) are
never copied or used. A pins file names every expected hash together, as one revision. It
sits outside the profile, outside its runner folder, outside every profile and outside the
package:

    {"revision": "preview-min-1f89bb7b0",
     "plugin": "<engine content hash of design-lab/>",
     "ui": "<tree hash of ui/>",
     "bin": {"zeron": "<sha256>", "zeron-engine": "<sha256>", "zeron-zgx": "<sha256>"},
     "ask": ["pages.add", "panel.tabs", "service"]}

The launcher copies the three folders into the run's private runner folder (which the sandbox
sees read-only), makes the copies read-only and hashes the copies, never the source. The
engine's hash leaves the signature out, so the manifest is also checked on its own: no
signature, id design-lab, no tools or other keys beyond MANIFEST_KEYS, and permissions
exactly PREVIEW_ASK, which the pins must name too. A signed or wider variant is refused even
when a self-consistent pins file names it. It refuses
any mismatch, missing part, extra entry, link, special file, hard link, dot name in the plugin
or odd file name before anything starts. Nothing falls back to design-lab/build or another
source.

Hashes:
- plugin: the engine's content hash (crates/engine/src/plugins/signing.rs content_hash and
  files.rs hash_files). sha256 of canonical(manifest without "signature") + "\\n" +
  canonical({path: sha256}). Same result as lane 30's plugin_hash.py.
- ui: `cd ui && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum`.
- bin: the sha256 of each binary.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess

HEX = re.compile(r"[0-9a-f]{64}")
NAME = re.compile(r"^[A-Za-z0-9._@+ ,()\[\]{}#&'=~-]+$")  # a file name sha256sum prints unescaped
LABEL = re.compile(r"^[A-Za-z0-9._@+-]{1,80}$")
PERMISSION = re.compile(r"^[a-z][a-z0-9_.-]{0,40}$")
PARTS = ("design-lab", "ui", "bin")
BINARIES = ("zeron", "zeron-engine", "zeron-zgx")
PIN_KEYS = ("revision", "plugin", "ui", "bin", "ask")
MANIFEST = "zeron-plugin.json"
PLUGIN_ID = "design-lab"
PREVIEW_ASK = ("pages.add", "panel.tabs", "service")  # never wider, whatever a pins file says
MANIFEST_KEYS = ("description", "entry", "id", "limits", "name", "permissions", "service", "version")
MAX_PINS = 64 * 1024


class Refused(Exception):
    pass


def _unique(pairs):
    keys = [k for k, _ in pairs]
    if len(set(keys)) != len(keys):
        raise Refused("pins: a key appears twice")
    return dict(pairs)


def _inside(path, folder):
    path, folder = Path(path), Path(folder)
    return path == folder or folder in path.parents


def check_pins(data):
    """The pins as one revision: exactly the five keys, every hash 64 lowercase hex."""
    if not isinstance(data, dict) or tuple(sorted(data)) != tuple(sorted(PIN_KEYS)):
        raise Refused(f"pins: exactly the keys {', '.join(PIN_KEYS)}")
    if not isinstance(data["revision"], str) or not LABEL.match(data["revision"]):
        raise Refused("pins: revision is a short plain label")
    for k in ("plugin", "ui"):
        if not isinstance(data[k], str) or not HEX.fullmatch(data[k]):
            raise Refused(f"pins: {k} must be 64 lowercase hex")
    b = data["bin"]
    if not isinstance(b, dict) or tuple(sorted(b)) != BINARIES:
        raise Refused(f"pins: bin names exactly {', '.join(BINARIES)}")
    for n, h in b.items():
        if not isinstance(h, str) or not HEX.fullmatch(h):
            raise Refused(f"pins: bin {n} must be 64 lowercase hex")
    ask = data["ask"]
    if (not isinstance(ask, list) or not ask or len(set(ask)) != len(ask)
            or not all(isinstance(p, str) and PERMISSION.match(p) for p in ask)):
        raise Refused("pins: ask is a non-empty list of distinct permission names")
    if tuple(sorted(ask)) != PREVIEW_ASK:
        raise Refused(f"pins: ask must be exactly {', '.join(PREVIEW_ASK)} (the preview never asks for more)")
    return data


def check_manifest(root, pins):
    """The preview's manifest on its own (the engine hash omits the signature): unsigned, id
    design-lab, only MANIFEST_KEYS (so no tools), permissions exactly the pinned PREVIEW_ASK."""
    path = os.path.join(root, MANIFEST)
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as f:
        try:
            m = json.loads(f.read().decode("utf-8"), object_pairs_hook=_unique)
        except (UnicodeDecodeError, ValueError) as e:
            raise Refused(f"{path}: not JSON ({e})")
    if not isinstance(m, dict):
        raise Refused(f"{path}: not an object")
    if "signature" in m:
        raise Refused(f"{path} is signed: the preview is the unsigned build only")
    if m.get("id") != PLUGIN_ID:
        raise Refused(f"{path}: id {m.get('id')!r} is not {PLUGIN_ID}")
    extra = sorted(set(m) - set(MANIFEST_KEYS))
    if extra:
        raise Refused(f"{path}: {', '.join(extra)} not allowed in the preview (no tools)")
    perms = m.get("permissions")
    if (not isinstance(perms, list) or len(set(map(str, perms))) != len(perms)
            or tuple(sorted(perms)) != PREVIEW_ASK or sorted(perms) != sorted(pins["ask"])):
        raise Refused(f"{path}: permissions {perms!r} are not exactly {', '.join(PREVIEW_ASK)}")
    return m


def load_pins(path, avoid=()):
    """Read the pins file: an absolute path to this user's own plain file, not writable by
    others, with no link on the way, outside every folder in `avoid`."""
    raw = str(path)
    if not os.path.isabs(raw) or os.path.realpath(raw) != os.path.normpath(raw):
        raise Refused(f"pins {raw}: give an absolute path with no link or relative part")
    for folder in avoid:
        if _inside(raw, os.path.realpath(folder)):
            raise Refused(f"pins {raw} lie inside {folder}: keep them outside the profile, the runner folders "
                          "and the package")
    fd = os.open(raw, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_uid != os.getuid() or st.st_mode & 0o022:
            raise Refused(f"pins {raw} must be this user's own plain file, not writable by others")
        if st.st_size > MAX_PINS:
            raise Refused(f"pins {raw} are too large")
        text = os.read(fd, MAX_PINS + 1)
    finally:
        os.close(fd)
    try:
        data = json.loads(text.decode("utf-8"), object_pairs_hook=_unique)
    except (UnicodeDecodeError, ValueError) as e:
        raise Refused(f"pins {raw}: not JSON ({e})")
    return check_pins(data)


def _files(root, dots=True):
    """Every regular file under root as (relative path, absolute path), sorted by bytes.
    Links, special files, odd names and (with dots=False) dot names are refused."""
    top = os.lstat(root)
    if not stat.S_ISDIR(top.st_mode):
        raise Refused(f"{root} is not a plain folder")
    out = []
    for dirpath, dirs, files in os.walk(root):
        for n in sorted(dirs + files):
            p = os.path.join(dirpath, n)
            rel = os.path.relpath(p, root)
            m = os.lstat(p).st_mode
            if stat.S_ISLNK(m):
                raise Refused(f"link {rel} in {root}")
            if not (stat.S_ISREG(m) or stat.S_ISDIR(m)):
                raise Refused(f"special file {rel} in {root}")
            if not NAME.match(n):
                raise Refused(f"odd file name {rel!r} in {root}")
            if not dots and n.startswith("."):
                raise Refused(f"dot name {rel} in {root}: the engine would skip it")
            if stat.S_ISREG(m):
                out.append((rel, p))
    return sorted(out, key=lambda x: x[0].encode())


def _sha(path, nlink=False):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            raise Refused(f"{path} is not a plain file")
        if nlink and st.st_nlink != 1:
            raise Refused(f"{path} has {st.st_nlink} names: a copy must have one")
        h = hashlib.sha256()
        with os.fdopen(os.dup(fd), "rb") as f:
            for chunk in iter(lambda: f.read(1 << 20), b""):
                h.update(chunk)
        return h.hexdigest()
    finally:
        os.close(fd)


def _canonical(v):
    if isinstance(v, dict):
        return "{" + ",".join(json.dumps(k, ensure_ascii=False) + ":" + _canonical(v[k])
                              for k in sorted(v, key=lambda k: k.encode())) + "}"
    if isinstance(v, list):
        return "[" + ",".join(_canonical(x) for x in v) + "]"
    if isinstance(v, float):
        raise Refused("a number with a fraction in the manifest: the engine's formatting is not reproduced")
    return json.dumps(v, ensure_ascii=False)


def plugin_hash(root, nlink=False):
    files = _files(root, dots=False)
    names = {rel for rel, _ in files}
    if MANIFEST not in names:
        raise Refused(f"{root} has no {MANIFEST}")
    hashes = {rel: _sha(p, nlink) for rel, p in files if rel != MANIFEST}
    with open(os.path.join(root, MANIFEST), "rb") as f:
        manifest = json.loads(f.read().decode("utf-8"), object_pairs_hook=_unique)
    manifest.pop("signature", None)
    return hashlib.sha256((_canonical(manifest) + "\n" + _canonical(hashes)).encode()).hexdigest()


def tree_hash(root, nlink=False):
    lines = "".join(f"{_sha(p, nlink)}  ./{rel}\n" for rel, p in _files(root))
    return hashlib.sha256(lines.encode()).hexdigest()


def bin_hashes(root, nlink=False):
    files = _files(root)
    if tuple(rel for rel, _ in files) != BINARIES or len(os.listdir(root)) != len(BINARIES):
        raise Refused(f"{root} must hold exactly {', '.join(BINARIES)}")
    out = {}
    for rel, p in files:
        if not os.access(p, os.X_OK):
            raise Refused(f"{rel} in {root} is not executable")
        out[rel] = _sha(p, nlink)
    return out


def measure(root, copy=False):
    """The hashes of a preview folder (a package or a staged copy). A staged copy must hold
    exactly the three parts, with one name per file."""
    root = str(root)
    if copy and sorted(os.listdir(root)) != sorted(PARTS):
        raise Refused(f"{root} must hold exactly {', '.join(PARTS)}")
    for part in PARTS:
        if os.path.islink(os.path.join(root, part)) or not os.path.isdir(os.path.join(root, part)):
            raise Refused(f"{root}/{part} is missing or not a plain folder: no fallback to another source")
    return {"plugin": plugin_hash(os.path.join(root, "design-lab"), copy),
            "ui": tree_hash(os.path.join(root, "ui"), copy),
            "bin": bin_hashes(os.path.join(root, "bin"), copy)}


def compare(got, pins, where):
    bad = [k for k in ("plugin", "ui") if got[k] != pins[k]]
    bad += [f"bin/{n}" for n in BINARIES if got["bin"][n] != pins["bin"][n]]
    if bad:
        raise Refused(f"{where}: {', '.join(bad)} differ from the pins of {pins['revision']} "
                      "(a changed, mixed or different revision)")
    return got


def verify_source(package, pins):
    """Read-only check of a package in place (launch.py --check --preview). Nothing is copied."""
    got = compare(measure(package), pins, str(package))
    check_manifest(os.path.join(str(package), "design-lab"), pins)
    return got


def verify_copy(dest, pins):
    got = compare(measure(dest, copy=True), pins, str(dest))
    check_manifest(os.path.join(str(dest), "design-lab"), pins)
    return got


def verify_installed(plugin_dir, pins):
    """The plugin as installed in the profile: the pinned hash and the same manifest checks."""
    got = plugin_hash(str(plugin_dir))
    if got != pins["plugin"]:
        raise Refused(f"the installed plugin {got} is not the pinned {pins['plugin']}")
    check_manifest(str(plugin_dir), pins)
    return got


def _read_only(root):
    for dirpath, dirs, files in os.walk(root, topdown=False):
        for n in files:
            p = os.path.join(dirpath, n)
            os.chmod(p, os.lstat(p).st_mode & ~0o222, follow_symlinks=False)
        os.chmod(dirpath, os.lstat(dirpath).st_mode & ~0o222)


def stage(package, dest, pins):
    """Copy the three parts of `package` into `dest` (which must not exist yet), make them
    read-only, then hash the copies against the pins. Returns the measured hashes."""
    package = os.path.normpath(str(package))
    if not os.path.isabs(package) or os.path.realpath(package) != package:
        raise Refused(f"package {package}: give an absolute path with no link or relative part")
    measure_parts = []
    for part in PARTS:
        src = os.path.join(package, part)
        if os.path.islink(src) or not os.path.isdir(src):
            raise Refused(f"{src} is missing or not a plain folder: no fallback to another source")
        _files(src, dots=part != "design-lab")  # refuse links and specials before copying anything
        measure_parts.append(src)
    os.mkdir(dest, 0o700)
    for src in measure_parts:
        r = subprocess.run(["cp", "-R", "--reflink=auto", "--no-dereference", "--preserve=mode", "--", src,
                            os.path.join(dest, os.path.basename(src))],
                           capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=600)
        if r.returncode != 0:
            raise Refused(f"copying {src} failed: {r.stderr.strip()[:400]}")
    _read_only(dest)
    os.chmod(dest, 0o500)
    return verify_copy(dest, pins)


def install(staged_plugin, dest):
    """The plugin into a fresh profile, from the verified copy: dest must not exist yet. The
    installed copy is owner-writable as in every other run; the caller hashes it next."""
    if os.path.lexists(dest):
        raise Refused(f"{dest} exists: the preview installs only into a fresh profile")
    os.makedirs(os.path.dirname(dest), mode=0o700, exist_ok=True)
    r = subprocess.run(["cp", "-R", "--reflink=auto", "--no-dereference", "--", str(staged_plugin), str(dest)],
                       capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=600)
    if r.returncode != 0:
        raise Refused(f"installing {staged_plugin} failed: {r.stderr.strip()[:400]}")
    for dirpath, _dirs, files in os.walk(dest):
        os.chmod(dirpath, 0o700)
        for n in files:
            p = os.path.join(dirpath, n)
            os.chmod(p, 0o700 if os.lstat(p).st_mode & 0o100 else 0o600, follow_symlinks=False)
