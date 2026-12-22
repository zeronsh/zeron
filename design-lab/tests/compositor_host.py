#!/usr/bin/env python3
"""Lane 10 real-host compositor check. ATTACH ONLY, and only from inside the
sandbox of lane 01's isolated launcher (design-lab/parity/launch.py, whose
engine and window run in one parity/isolate.py sandbox). It never starts,
approves or stops anything.

    (inside that sandbox)  python3 -B design-lab/tests/compositor_host.py --profile PROFILE --expect-hash HASH

It refuses unless every check passes (check_sandbox, check_engine,
require_approved):
- it runs inside 01's sandbox: PARITY_ISOLATED=1, HOME and the passwd home
  (01's synthetic /etc/passwd) both <profile>/home, a private PID namespace
  (PID 1's comm is bwrap, 01's own test), and 01's authoritative in-sandbox
  verifier, parity/isolation_checks.py require(profile) in the bound
  checkout, returns exactly the profile string. It is REQUIRED: missing,
  unloadable, without require, raising, or answering anything but that exact
  string (another string, a Path, None...) refuses the attach, before any
  process or token is read;
- the same verifier runs again on the final environment, after the engine
  is up and every other check passed, immediately before the one token read
  (and before any output folder or socket): the same policy, no exception,
  no fallback, nothing in the environment changed by this file;
- the trusted root is the design-parity-* folder holding the bound checkout
  this file runs from (<root>/<lane>/design-lab/tests/; no literal scratch
  path, nothing from HOME or passwd). The profile is where 01's runner puts
  one (isolate.check_profile_path): <root>/profiles/<lane>-NAME, a direct
  child, no symlink on its path, private to this user;
- the claim is read only from the runner's own state, never from the
  profile: state_dir(profile) = <root>/profiles/.isolate-<name> (bound
  read-only in the sandbox, so nothing run inside can rewrite it) must be this
  user's private folder holding marker.json with this uid, this exact profile
  and used = true (the runner started it once). The old .isolated-profile
  marker inside the writable profile is ignored: it never counts. launch.py's
  .parity-profile must also be there (made by the launcher; not proof alone);
- exactly one zeron-engine is visible and it is that profile's dedicated
  isolated engine: its ZERON_DATA_DIR is the profile, it runs isolated with the
  same HOME, its token file is <profile>/ipc-token, it holds engine.lock;
- the port is the one that engine was started with (its own environment; no
  port option), and the only token read is <profile>/ipc-token (a regular file
  of this user, not a link);
- Design Lab is already allowed in that profile (status "on") with exactly
  the content hash --expect-hash names (required, 64 lowercase hex, taken from
  the trusted local build): a missing, malformed or different hash refuses,
  checked before any process is read (the option), before the first call (the
  listing) and again after the scenario, before the report is kept. No review,
  signing or decision is made here;
- output goes only to a fresh <profile>/p10-host folder.

What it does once attached (design_execute, as an agent): builds the fixture
designs, then for each one TakeScreenshot (the service's render_one, the same
path as PNG export) and Simulate(screen, {}, {shots = "end"}) (Play's frame),
and the headless html export text. It tells the compositing backend from pixel
signatures (fixture "glass": native shows the text behind the glass blurred,
the emulation paints the backdrop colour over it). These are REAL host
pixels; compositor_outputs_test.py's are simulated and kept apart
(reports/10-evidence/simulated/ vs host/).

No Export() (it writes to the chat's cwd), no dialogs, no external apps.
"""
import argparse
import asyncio
import base64
import errno
import fcntl
import io
import json
import os
from pathlib import Path
import re
import stat
import sys
import time

PLUGIN = "design-lab"
CHAT = "p10-host-chat"
HERE = Path(os.path.abspath(__file__))
MARK = ".parity-profile"  # launch.py's marker in profiles it made
# 01's runner state (isolate.state_dir): <profiles>/.isolate-<name>/marker.json
# {"uid", "made", "nonce", "profile", "used"}, outside the profile and read-only
# in the sandbox. The marker inside the writable profile is never consulted.
STATE_PREFIX = ".isolate-"
STATE_MARKER = "marker.json"
NAME = r"[a-z0-9][a-z0-9.-]*"  # isolate.check_profile_path: <lane>-NAME
# 01's authoritative in-sandbox verifier, by its fixed name in the bound
# checkout: parity/isolation_checks.py require(profile) -> the exact profile
# string, or raises. Without it nothing attaches, whatever the local markers say.
VERIFIER_FILE = "isolation_checks.py"
VERIFIER = "require"
OUT_NAME = "p10-host"
W, H = 240, 160


class Refused(Exception):
    pass


# ── attach checks (pure: every input injectable, tested with mocks) ─────────────

def no_links(path):
    """True when no component of the absolute path is a symlink."""
    p = Path("/")
    for part in Path(path).parts[1:]:
        p = p / part
        if p.is_symlink():
            return False
    return True


def trusted_root(checkout=HERE):
    """The design-parity-* folder holding the checkout this file runs from (in the
    sandbox: 01's read-only bound checkout). Nothing is taken from HOME or passwd,
    which the sandbox points into the profile."""
    checkout = Path(checkout)
    if not checkout.is_absolute() or not no_links(checkout):
        raise Refused(f"{checkout}: the checkout path must be absolute with no symlink")
    parts = checkout.parents
    if len(parts) < 4 or parts[3].name[:len("design-parity-")] != "design-parity-" or parts[0].name != "tests" \
            or parts[1].name != "design-lab":
        raise Refused(f"{checkout} is not <design-parity-*>/<lane>/design-lab/tests/: no trusted root")
    return parts[3]


def lane_of(checkout=HERE):
    """The bound checkout's lane (its folder name), as isolate.lane() gives it."""
    return Path(checkout).parents[2].name


def state_dir(profile):
    """isolate.state_dir: the runner's own files for a profile, beside it."""
    profile = Path(profile)
    return profile.parent / f"{STATE_PREFIX}{profile.name}"


def check_claim(profile, uid):
    """The runner's marker in state_dir(profile): this uid, this profile, started once."""
    state = state_dir(profile)
    try:
        st = os.lstat(state)
    except OSError:
        raise Refused(f"{profile}: not claimed by 01's runner (no {state})") from None
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != uid or stat.S_IMODE(st.st_mode) & 0o077:
        raise Refused(f"{state}: not this user's private runner state folder")
    marker = state / STATE_MARKER
    try:
        mst = os.lstat(marker)
    except OSError:
        raise Refused(f"{profile}: not claimed by 01's runner (no {marker})") from None
    if not stat.S_ISREG(mst.st_mode) or mst.st_uid != uid:
        raise Refused(f"{marker}: not a regular file of this user")
    fd = os.open(marker, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        raw = os.read(fd, 65536)
    finally:
        os.close(fd)
    try:
        meta = json.loads(raw)
    except ValueError:
        raise Refused(f"{marker}: unreadable") from None
    if not isinstance(meta, dict):
        raise Refused(f"{marker}: not a marker")
    if meta.get("uid") != uid or meta.get("profile") != str(profile) or meta.get("used") is not True:
        raise Refused(f"{profile}: not a run 01's runner started for it (marker uid {meta.get('uid')!r}, "
                      f"profile {meta.get('profile')!r}, used {meta.get('used')!r})")
    return meta


def passwd_home(uid, path="/etc/passwd"):
    """The home the passwd file gives `uid` (in the sandbox: 01's synthetic passwd)."""
    try:
        for line in Path(path).read_text().splitlines():
            f = line.split(":")
            if len(f) >= 7 and f[2] == str(uid):
                return f[5]
    except OSError:
        return None
    return None


def engine_processes():
    """(pid, env) of every zeron-engine this process can see."""
    out = []
    for d in Path("/proc").iterdir():
        if not d.name.isdigit():
            continue
        try:
            if os.path.basename(os.readlink(d / "exe")) != "zeron-engine":
                continue
            raw = (d / "environ").read_bytes()
        except OSError:
            continue
        env = dict(kv.split("=", 1) for kv in raw.decode(errors="replace").split("\0") if "=" in kv)
        out.append((int(d.name), env))
    return out


def lock_holder(profile):
    """The pid in the profile's engine.lock while it is held (run.py's lock), else None."""
    path = Path(profile) / "engine.lock"
    if not path.is_file() or path.is_symlink():
        return None
    fd = os.open(path, os.O_RDONLY | os.O_CLOEXEC)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as err:
            if err.errno in (errno.EWOULDBLOCK, errno.EAGAIN):
                return os.pread(fd, 32, 0).decode(errors="replace").strip() or None
            raise
        fcntl.flock(fd, fcntl.LOCK_UN)
        return None
    finally:
        os.close(fd)


def private_pid_namespace(proc=Path("/proc")):
    """True inside bubblewrap's own PID namespace: PID 1's comm is bwrap there
    (01's isolation_checks policy, the same test)."""
    try:
        return (proc / "1" / "comm").read_text().strip() == "bwrap"
    except OSError:
        return False


def check_sandbox(profile, env, checkout=HERE, uid=None, private_pid=True, passwd="/etc/passwd", shared="auto"):
    """Checks that read nothing but this process's environment, the passwd file,
    the checkout path and the profile's own folder; they pass before any other
    process is looked at. `shared`: 01's verifier, require(profile) -> profile."""
    uid = os.getuid() if uid is None else uid
    if env.get("PARITY_ISOLATED") != "1":
        raise Refused("not inside lane 01's isolated sandbox (PARITY_ISOLATED is not 1): run this through the parity launcher's sandbox")
    root = trusted_root(checkout)
    profile = Path(profile)
    if not profile.is_absolute() or os.path.normpath(str(profile)) != str(profile):
        raise Refused(f"{profile}: the profile must be a plain absolute path")
    if not no_links(profile):
        raise Refused(f"{profile}: a symlink on the profile's path")
    lane = lane_of(checkout)
    if profile.parent != root / "profiles" or not re.fullmatch(re.escape(lane) + "-" + NAME, profile.name):
        raise Refused(f"{profile}: not {root}/profiles/{lane}-NAME, where 01's runner puts this lane's profiles")
    try:
        st = os.lstat(profile)
    except OSError:
        raise Refused(f"{profile}: no such profile") from None
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != uid or stat.S_IMODE(st.st_mode) & 0o077:
        raise Refused(f"{profile}: not this user's private folder")
    # the claim: only the runner's read-only state beside the profile, never a
    # marker inside the writable profile
    check_claim(profile, uid)
    if (profile / MARK).is_symlink() or not (profile / MARK).is_file():
        raise Refused(f"{profile}: no {MARK} (only profiles lane 01's launcher made)")
    home = str(profile / "home")
    if env.get("HOME") != home:
        raise Refused(f"HOME is {env.get('HOME')!r}, not the sandbox's {home}: not this profile's sandbox")
    pw = passwd_home(uid, passwd)
    if pw != home:
        raise Refused(f"the passwd home is {pw!r}, not {home}: not 01's synthetic passwd for this profile")
    if not private_pid:
        raise Refused("not in a private PID namespace (PID 1 is not bwrap): other processes would be visible")
    # 01's verifier is required: missing, unavailable, raising or answering
    # anything but the exact profile, the attach is refused here, before any
    # process or token is read
    if shared == "auto":
        shared = shared_check(checkout)
    verify(profile, shared)
    return profile, shared


def verify(profile, verifier):
    """01's require(profile) must return exactly str(profile); anything else refuses."""
    want = str(profile)
    if not callable(verifier):
        raise Refused(f"01's in-sandbox verifier {VERIFIER_FILE[:-3]}.{VERIFIER} is not available: no attach without it")
    try:
        got = verifier(want)
    except Exception as e:
        raise Refused(f"01's in-sandbox verifier refused: {type(e).__name__}: {str(e)[:600]}") from None
    if type(got) is not str or got != want:
        raise Refused(f"01's in-sandbox verifier returned {type(got).__name__} {str(got)[:200]!r}, not exactly {want!r}")
    return got


def shared_check(checkout=HERE):
    """01's in-sandbox verifier, parity/isolation_checks.py require, from the same
    checkout. Missing, a link, unloadable or without require: Refused."""
    path = Path(checkout).parents[1] / "parity" / VERIFIER_FILE
    if path.is_symlink() or not path.is_file():
        raise Refused(f"{path}: 01's in-sandbox verifier is not in the bound checkout: no attach without it")
    import importlib.util
    spec = importlib.util.spec_from_file_location("parity_isolation_checks_for_p10", path)
    mod = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(mod)
    except Exception as e:  # (a verifier that can't load inside: refuse rather than skip)
        raise Refused(f"{path}: could not load 01's verifier: {type(e).__name__}: {e}") from None
    fn = getattr(mod, VERIFIER, None)
    if not callable(fn):
        raise Refused(f"{path}: has no callable {VERIFIER}(profile)")
    return fn


def check_engine(profile, procs, holder, uid=None):
    """The one engine visible is the profile's dedicated isolated engine: where to attach."""
    uid = os.getuid() if uid is None else uid
    profile = Path(profile)
    if len(procs) != 1:
        raise Refused(f"{len(procs)} zeron-engine processes visible: attach only inside a sandbox with its one dedicated engine")
    pid, eenv = procs[0]
    data = eenv.get("ZERON_DATA_DIR", "")
    if not data or os.path.realpath(data) != str(profile):
        raise Refused(f"engine {pid} uses the profile {data!r}, not {profile}")
    if eenv.get("PARITY_ISOLATED") != "1" or eenv.get("HOME") != str(profile / "home"):
        raise Refused(f"engine {pid} is not this profile's isolated test engine")
    token = profile / "ipc-token"
    if eenv.get("ZERON_IPC_TOKEN_FILE") != str(token):
        raise Refused(f"engine {pid}'s token file is {eenv.get('ZERON_IPC_TOKEN_FILE')!r}, not {token}")
    try:
        port = int(eenv.get("ZERON_IPC_PORT", ""))
    except ValueError:
        raise Refused(f"engine {pid} has no IPC port in its environment") from None
    if not 1024 <= port <= 65535:
        raise Refused(f"engine {pid}'s IPC port {port} is out of range")
    held = holder(profile)
    if str(held) != str(pid):
        raise Refused(f"{profile}/engine.lock is held by {held!r}, not engine {pid}")
    try:
        st = os.lstat(token)
    except OSError:
        raise Refused(f"{token}: missing") from None
    if not stat.S_ISREG(st.st_mode) or st.st_uid != uid:
        raise Refused(f"{token}: not a regular file of this user")
    out = profile / OUT_NAME
    if out.exists() or out.is_symlink():
        raise Refused(f"{out} exists: each run writes a fresh output folder")
    return {"port": port, "token_file": token, "engine_pid": pid, "out": out}


def attach_target(profile, env, procs, holder, checkout=HERE, uid=None, private_pid=True, passwd="/etc/passwd", shared="auto"):
    """Both checks with given inputs (tests): {port, token_file, engine_pid, out, profile, verifier} or Refused."""
    profile, verifier = check_sandbox(profile, env, checkout, uid, private_pid, passwd, shared)
    target = check_engine(profile, procs() if callable(procs) else procs, holder, uid)
    target.update(profile=profile, verifier=verifier)
    return target


def read_token(target, uid=None):
    """The final gate, then the one token read. 01's verifier runs again on the
    environment as it is now (engine up, every other check done, no descriptor
    of this file open), then the token file is checked again and read."""
    uid = os.getuid() if uid is None else uid
    verify(target["profile"], target["verifier"])
    token = target["token_file"]
    try:
        st = os.lstat(token)
    except OSError:
        raise Refused(f"{token}: missing") from None
    if not stat.S_ISREG(st.st_mode) or st.st_uid != uid:
        raise Refused(f"{token}: not a regular file of this user")
    fd = os.open(token, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        return os.read(fd, 4096).decode().strip()
    finally:
        os.close(fd)


HASH_RE = re.compile(r"[0-9a-f]{64}")


def pinned_hash(value):
    """--expect-hash: Design Lab's exact content hash from the trusted local build, required."""
    if not isinstance(value, str) or not HASH_RE.fullmatch(value):
        raise Refused("--expect-hash is required: Design Lab's exact content hash from the trusted local build "
                      "(64 lowercase hex)")
    return value


def require_approved(listing, want_hash):
    """Design Lab must already be allowed in the profile, with exactly the pinned hash; nothing is approved here."""
    want_hash = pinned_hash(want_hash)
    rows = [p for p in (listing or {}).get("plugins") or [] if isinstance(p, dict) and p.get("id") == PLUGIN]
    if not rows:
        raise Refused("Design Lab is not installed in this profile")
    if len(rows) > 1:
        raise Refused(f"{len(rows)} Design Lab entries in the listing: not one pinned plugin")
    p = rows[0]
    if p.get("status") != "on":
        raise Refused(f"Design Lab is {p.get('status')!r} in this profile: approve it beforehand, in the launcher's window")
    h = p.get("hash")
    if not isinstance(h, str) or not h:
        raise Refused("Design Lab's hash is missing from the listing: not the pinned build")
    if h != want_hash:
        raise Refused(f"Design Lab's hash {h[:80]!r} is not the pinned {want_hash}: a different or changed build")
    return p


# ── the run (real host; needs websockets and PIL inside the sandbox) ────────────

SNIPPET = """
G.group = Insert({type="frame", name="p10 group", x=0, y=0, width=240, height=160, fill="#FFFFFF", layout="none"})
G.g = Insert(G.group, {type="frame", name="g", x=20, y=20, width=200, height=120, opacity=0.5, layout="none"})
Insert(G.g, {type="rectangle", name="red", x=0, y=0, width=120, height=120, fill="#FF0000"})
Insert(G.g, {type="rectangle", name="green", x=60, y=0, width=120, height=120, fill="#00FF00"})
Insert(G.g, {type="text", name="t", x=90, y=40, content="HH", fontSize=40, fill="#0000FF"})
G.mesh = Insert({type="frame", name="p10 mesh", x=300, y=0, width=240, height=160, fill="#808080", layout="none"})
Insert(G.mesh, {type="rectangle", name="m", x=60, y=20, width=120, height=120, rotation=30,
  fill={type="mesh_gradient", columns=2, rows=2, blendMode="multiply",
        colors={"#FF0000", "#FFFF00", "#00FFFF", "#0000FF"}, points={{0,0},{1,0},{0,1},{1,1}}}})
G.mask = Insert({type="frame", name="p10 mask", x=600, y=0, width=240, height=160, fill="#FFFFFF", layout="none"})
Insert(G.mask, {type="ellipse", name="mk", x=40, y=20, width=120, height=120, fill="#000000", mask=true})
Insert(G.mask, {type="rectangle", name="red", x=0, y=0, width=240, height=160, fill="#FF0000"})
Insert(G.mask, {type="text", name="out", x=190, y=130, content="OUT", fontSize=20, fill="#0000FF"})
G.glass = Insert({type="frame", name="p10 glass", x=900, y=0, width=240, height=160, fill="#FFFFFF", layout="none"})
Insert(G.glass, {type="text", name="back", x=70, y=55, content="HH", fontSize=40, fill="#000000"})
Insert(G.glass, {type="rectangle", name="gl", x=40, y=30, width=160, height=100,
  fill={type="color", color="#FFFF0080", blendMode="multiply"}, effect={type="background_blur", radius=12}})
"""
FIXTURES = ("group", "mesh", "mask", "glass")


class Rpc:
    def __init__(self, ws):
        self.ws, self.n = ws, 0

    async def call(self, method, params, timeout=180):
        self.n += 1
        mine = self.n
        await self.ws.send(json.dumps({"id": mine, "method": method, "params": params}))
        deadline = time.monotonic() + timeout
        while True:
            frame = json.loads(await asyncio.wait_for(self.ws.recv(), timeout=max(1, deadline - time.monotonic())))
            if frame.get("id") != mine:
                continue
            if "err" in frame or "error" in frame:
                raise RuntimeError(f"{method}: {frame.get('err') or frame.get('error')}")
            return frame.get("ok")

    async def tool(self, tool, args):
        reply = await self.call("CallPluginTool", {"plugin": PLUGIN, "tool": tool, "args": args, "chatId": CHAT})
        if not reply.get("ok"):
            raise RuntimeError(f"{tool}: {reply}")
        return reply["value"]

    async def service(self, method, args):
        reply = await self.call("CallPluginService", {"plugin": PLUGIN, "method": method, "args": args, "timeout": 60})
        if not reply.get("ok"):
            raise RuntimeError(f"{method}: {reply}")
        return reply["value"]


def png_of(result):
    from PIL import Image
    imgs = (result or {}).get("imageContent") or []
    if not imgs:
        raise RuntimeError(f"no image: {json.dumps(result)[:400]}")
    return Image.open(io.BytesIO(base64.b64decode(imgs[-1]["data"]))).convert("RGB")


def region(img, box):
    """Mean, spread and minimum of luminance over a box in fixture points."""
    sx, sy = img.width / W, img.height / H
    crop = img.crop((int(box[0] * sx), int(box[1] * sy), int(box[2] * sx), int(box[3] * sy)))
    lum = [0.299 * r + 0.587 * g + 0.114 * b for r, g, b in crop.getdata()]
    mean = sum(lum) / len(lum)
    return mean, (sum((v - mean) ** 2 for v in lum) / len(lum)) ** 0.5, min(lum)


def classify_glass(spread, low):
    return "native" if spread > 6 and low < 200 else "emulated" if spread < 3 else "unclear"


def diff(a, b):
    if a.size != b.size:
        b = b.resize(a.size)
    d = [abs(p - q) for pa, pb in zip(a.getdata(), b.getdata()) for p, q in zip(pa, pb)]
    return max(d), sum(d) / len(d)


async def scenario(rpc, out):
    report = {"when": time.strftime("%Y-%m-%dT%H:%M:%S"), "pixels": "REAL host renders (not simulated)", "fixtures": {}}
    await rpc.tool("design_execute", {"name": "p10 compositor host check", "snippet": SNIPPET})
    did = ((await rpc.tool("design_state", {})).get("recent") or [{}])[0].get("did")
    names = {}

    def walk(nodes):
        for n in nodes or []:
            names[n.get("name")] = n.get("id")
            walk(n.get("children"))
    walk((await rpc.service("tree", {"did": did})).get("nodes"))
    report["did"] = did
    for f in FIXTURES:
        sid = names.get(f"p10 {f}")
        if not sid:
            raise RuntimeError(f"fixture p10 {f} not in the design tree")
        entry = report["fixtures"].setdefault(f, {"id": sid})
        v = (await rpc.tool("design_state", {"did": did}))["design"]["version"]
        render = png_of(await rpc.tool("design_execute", {"did": did, "expectedVersion": v, "snippet": f'TakeScreenshot("{sid}")'}))
        render.save(out / f"{f}-render.png")
        v = (await rpc.tool("design_state", {"did": did}))["design"]["version"]
        try:
            play = png_of(await rpc.tool("design_execute", {"did": did, "expectedVersion": v,
                                                            "snippet": f'Print(Simulate("{sid}", {{}}, {{ shots = "end" }}))'}))
            play.save(out / f"{f}-play.png")
            mx, mean = diff(render, play)
            entry["play_vs_render"] = {"max": mx, "mean": round(mean, 3)}
        except RuntimeError as e:
            entry["play"] = f"no frame: {e}"
        if f == "glass":
            mean, spread, low = region(render, (70, 55, 170, 105))
            entry["under_glass"] = {"mean": round(mean, 1), "spread": round(spread, 1), "min": round(low, 1)}
            entry["backend"] = classify_glass(spread, low)
        if f == "group":
            entry["text_region"] = [round(x, 1) for x in region(render, (95, 65, 150, 95))]
    html = await rpc.tool("design_export", {"did": did, "format": "html"})
    text = "".join(f.get("text") or "" for f in html.get("files") or [])
    report["html"] = {k: (k in text) for k in ("mix-blend-mode", "backdrop-filter", "filter:", "mask")}
    report["backend"] = report["fixtures"]["glass"].get("backend")
    return report


async def main_async(target, token, want_hash):
    from websockets.asyncio.client import connect as ws_connect
    async with ws_connect(f"ws://127.0.0.1:{target['port']}", additional_headers={"Authorization": f"Bearer {token}"},
                          max_size=64 * 1024 * 1024) as ws:
        rpc = Rpc(ws)
        require_approved(await rpc.call("ListPlugins", {}), want_hash)
        report = await scenario(rpc, target["out"])
        # (the same pinned plugin at the end, or the results are not kept)
        require_approved(await rpc.call("ListPlugins", {}), want_hash)
        return report


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--profile", type=Path, required=True, help="the parity launcher's disposable profile")
    ap.add_argument("--expect-hash", help="Design Lab's exact content hash from the trusted local build (required)")
    a = ap.parse_args(argv)
    try:
        want_hash = pinned_hash(a.expect_hash)
        # (no other process is read until the sandbox checks passed)
        profile, verifier = check_sandbox(a.profile, os.environ, private_pid=private_pid_namespace(), shared="auto")
        target = check_engine(profile, engine_processes(), lock_holder)
        target.update(profile=profile, verifier=verifier)
        # (the final gate: the same verifier on the final environment, before
        # the token, the output folder or any socket)
        token = read_token(target)
    except Refused as e:
        print("compositor_host: refused:", e, file=sys.stderr)
        return 2
    target["out"].mkdir(mode=0o700)
    try:
        report = asyncio.run(main_async(target, token, want_hash))
    except Refused as e:
        print("compositor_host: refused:", e, file=sys.stderr)
        return 2
    (target["out"] / "report.json").write_text(json.dumps(report, indent=1))
    print(json.dumps(report, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
