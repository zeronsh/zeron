#!/usr/bin/env python3
"""Run a Zeron test engine or window in an isolated sandbox that fails closed.

    python3 design-lab/parity/isolate.py --profile <swarm>/profiles/<lane>-NAME [--ro PATH]... -- /abs/CMD...
    python3 design-lab/parity/isolate.py --profile <swarm>/profiles/<lane>-NAME --canary   checks only

Headless only from the command line (no window, no /sys, no GPU). launch.py runs
the engine and the window in one sandbox on an agent display it has verified
(verify_display). The engine e2e harnesses run inside it the same way and call
isolation_checks.require() before they start an engine. There is one runner:
no test builds its own bwrap line, and nothing in the experiment starts an
engine or window outside it (launch.py has no desktop mode; run.py refuses in a
swarm checkout unless require() passes).

Fail-closed entry: parity/isolation_checks.py is the sandbox's first program
(python3 -I, same namespaces, mounts, environment, working folder and
descriptors as the command). It execs the command only when every check passes;
otherwise it prints the failures and exits 125 without running it. `--canary`
runs the same checks and prints them. The plan it checks against is also kept
in <profiles>/.isolate-<name>/cfg.json, so require() re-runs the checks in-process: an
environment flag proves nothing.

Before anything is written (claim, --reset, stubs), every path is checked:
- profile: <swarm>/profiles/<lane>-NAME, where <lane> is this checkout's folder
  name; a direct child, created fresh (or an empty folder), private, marked;
  one the runner already started is refused.
- read-only binds: inside this checkout or <swarm>/scratch-<lane>, or exactly
  one of the baseline folders in ALLOWED_RO. Never the swarm root, reports,
  locks, profiles, another lane's checkout, ~/Documents/dev/tmp or the home.
- read-write: the profile only (no --rw).
- every component absolute, plain characters, no symlink, owned by this user
  and not group- or world-writable (nobody else can swap it), and no socket,
  fifo or device inside.
- display: only a verify_display() result: the agent display's row in
  `agent-display list` has the caller's name and is alive, its socket name is
  wayland-N, the socket is this user's, and no other Zeron window uses it.

Guarantees (each checked by the canary on every start):
- network: a new network namespace with only `lo` and no route beyond it. The
  canary makes no outside connection attempt; engine/window IPC on 127.0.0.1 works.
- mounts: exactly the planned list (canary reads /proc/self/mountinfo): a tmpfs
  root; /usr read-only with /usr/local empty; /bin /lib /lib64 /sbin links; an
  allow-list of /etc entries plus a synthetic passwd, group and hosts; fresh
  /dev and /proc; empty /tmp and /run; the real home an empty tmpfs; then the
  checked binds and the profile. No /var, /opt, /srv, /mnt, /media, /root.
  /sys and /dev/dri only with --gpu (a window), read-only /sys.
- no reachable socket, fifo or device anywhere outside /proc, /sys and /usr
  (the agent display's one Wayland socket excepted); /dev holds only the
  usual null, zero, full, random, urandom, tty, ptmx (and dri with --gpu).
- process: capabilities all zero, no_new_privs, user namespaces disabled
  inside, pid/ipc/uts/cgroup namespaces, only fds 0, 1 and 2 open.
- home: HOME and XDG_* point into <profile>/home; no login folder (LOGIN_PATHS,
  agent-accounts) exists under the real home path, HOME or the profile.
- runner state: <profiles>/.isolate-<name>/ (marker, plan, stubs, synthetic /etc)
  is bound read-only; the profile is the only writable path, and the host never
  writes into a profile after anything ran in it (one start per profile name).
- agents: PATH is exactly <state>/no-agents:/usr/bin:/bin; every agent CLI,
  package manager, opener and egress tool resolves to the stub (exit 127). The
  same names under /usr/bin and /usr/sbin are covered by the stub and agent
  install folders are empty tmpfs: no real agent runs by absolute path.
- environment: exactly the planned keys. The host passes only an allow-list
  (locale, TERM, TZ, GPU knobs, RUST_LOG/BACKTRACE, ZGX_*, DESIGN_LAB_*,
  PARITY_*). Caller settings may add ZERON_*, AGENT_DISPLAY, PARITY_*,
  DESIGN_LAB_*, ZGX_*, RUST_* and PYTHONPATH only; they never override HOME,
  XDG_*, PATH, TMPDIR, WAYLAND_DISPLAY, DISPLAY or PARITY_ISOLATED; a URL must
  be loopback, a path must sit in the profile or a bind; D-Bus only "disabled:".

Limits: /usr is the host's (read only). GPU devices are shared on a display run.
The canary proves the checks it lists, nothing more.
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import argparse
import json
import os
from pathlib import Path
import pwd
import re
import secrets
import shutil
import stat
import subprocess
import sys
import time

UID = os.getuid()


def _real_home():
    """The account's home, from this file's own place under ~/Documents/dev/tmp: inside the sandbox
    the password database is synthetic (its home is the profile's), so it can't be asked there."""
    here = os.path.abspath(__file__)
    cut = here.find("/Documents/dev/tmp/")
    return Path(here[:cut]) if cut > 0 else Path(pwd.getpwuid(UID).pw_dir)


REAL_HOME = _real_home()
BWRAP = "/usr/bin/bwrap"
PYTHON = "/usr/bin/python3"
MARKER = "marker.json"  # inside state_dir(profile), never inside the profile

AGENTS = ("claude", "claude-code", "claude-desktop", "codex", "cursor", "cursor-agent", "devin", "opencode", "gemini",
          "grok", "grok-cli", "pi", "amp", "qwen", "copilot", "droid", "kimi", "crush", "goose", "aider", "muse",
          "hermes", "agy", "antigravity", "kiro", "openai-codex", "zeron", saved_names.KEY, saved_names.SCRIPT_GLOBAL)
PACKAGERS = ("node", "nodejs", "npm", "npx", "pnpm", "pnpx", "yarn", "bun", "bunx", "deno", "uv", "uvx", "pipx")
OPENERS = ("xdg-open", "gio", "gvfs-open", "kde-open", "kde-open5", "gnome-open", "exo-open", "x-www-browser",
           "www-browser", "sensible-browser", "firefox", "chromium", "google-chrome", "zenity", "kdialog",
           "nautilus", "dolphin", "thunar", "notify-send", "ssh", "scp", "sftp", "curl", "wget",
           "git-credential-libsecret", "secret-tool", "gpg", "gpg-agent", "ssh-agent", "systemctl", "busctl",
           "dbus-send", "flatpak", "gh", "docker", "podman", "tailscale", "kubectl", "nc", "ncat", "socat", "rsync",
           "kioclient5", "chromium-browser", "brave", "yad", "nemo", "pcmanfm")
STUBBED = AGENTS + PACKAGERS + OPENERS
BIN_DIRS = ("/usr/bin", "/usr/sbin")
LIB_DIRS = ("/usr/lib", "/usr/share", "/usr/lib64", "/usr/libexec")
# install folders of agent CLIs and their SDKs (also anything whose name holds one of these)
AGENT_DIR_WORDS = ("claude", "codex", "cursor-cli", "devin", "grok-cli", "opencode", "gemini", "copilot", "antigravity",
                   "node_modules", "muse", "qwen", "kimi", "amp-cli", "pi-coding-agent")
ETC = ("ld.so.cache", "ld.so.conf", "ld.so.conf.d", "localtime", "ssl", "ca-certificates", "fonts", "mime.types")
SYNTHETIC_ETC = ("passwd", "group", "hosts")
ETC_GPU = ("vulkan", "OpenCL", "glvnd", "drirc", "egl", "xdg", "gtk-3.0")
PASS_ENV = ("LANG", "LANGUAGE", "TZ", "TERM", "COLORTERM", "RUST_LOG", "RUST_BACKTRACE")
PASS_PREFIX = ("LC_", "ZGX_", "DESIGN_LAB_", "PARITY_", "VK_", "MESA_", "LIBGL_", "__GLX_", "__EGL_", "WGPU_", "DRI_")
EXTRA_KEY = re.compile(r"^(ZERON_[A-Z0-9_]+|AGENT_DISPLAY|PARITY_[A-Z0-9_]+|DESIGN_LAB_[A-Z0-9_]+|ZGX_[A-Z0-9_]+|"
                       r"RUST_LOG|RUST_BACKTRACE|PYTHONPATH|DBUS_SESSION_BUS_ADDRESS|BROWSER|GTK_USE_PORTAL|NO_AT_BRIDGE|"
                       r"GTK_A11Y|GIO_USE_VFS|GVFS_REMOTE_VOLUME_MONITOR_IGNORE)$")
FIXED = ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR",
         "PATH", "PARITY_ISOLATED", "WAYLAND_DISPLAY", "DISPLAY")
# names whose values must never reach a test, whatever the allow-list says
NEVER = ("TOKEN", "SECRET", "PASSWORD", "API_KEY", "APIKEY", "CREDENTIAL", "SSH_AUTH", "GPG", "DBUS", "AWS_", "GITHUB_")
# a token file path is a path, not a token: ZERON_IPC_TOKEN_FILE is checked like any path
NEVER_EXEMPT = ("ZERON_IPC_TOKEN_FILE", "DBUS_SESSION_BUS_ADDRESS")
FORBIDDEN = ("/", "/run", "/var", "/var/run", "/home", "/tmp", "/etc", "/usr", "/opt", "/root", "/proc", "/sys", "/dev",
             "/srv", "/mnt", "/media")
PLAIN = re.compile(r"^[A-Za-z0-9._/@+-]+$")
LOGIN_PATHS = (".claude", ".claude.json", ".codex", ".cursor", ".devin", ".config/opencode", ".local/share/opencode",
               ".grok", ".pi", ".gemini", ".config/gh", ".netrc", ".git-credentials", ".ssh", ".aws", ".docker",
               ".config/gcloud", ".kube", ".local/share/keyrings", ".gnupg", ".config/zeron", ".local/share/zeron",
               ".npmrc", ".config/github-copilot", ".local/bin", "agent-accounts", "auth.json", "credentials.json")
# absolute paths the engine's harness detection probes (crates/harness, crates/engine)
ABSOLUTE_PROBES = ("/opt/agents/bin/pi", "/opt/agy_acp_server.par", "/usr/lib/devin-cli/bin/devin",
                   "/usr/local/bin/claude", "/usr/local/bin/codex", "/usr/local/bin/cursor-agent")
# read-only folders outside the scratch root a launcher may need (the original assembled baseline's binaries)
ALLOWED_RO = {(Path(__file__).resolve().parents[1] / "build/bin"),
              (Path(__file__).resolve().parents[1] / "build/design-lab")}


class Unsafe(Exception):
    pass


def scratch_root():
    """The swarm scratch root: the design-parity-* folder this file sits in. Never ~/Documents/dev/tmp as a whole."""
    for p in Path(os.path.abspath(__file__)).parents:
        if p.name.startswith("design-parity-") and p.parent == REAL_HOME / "Documents/dev/tmp":
            return p
    raise Unsafe("isolate.py must run from a design-parity-* scratch checkout; no scratch root to confine binds to")


def checkout():
    """This checkout (<swarm>/<lane>): the folder design-lab/parity/isolate.py sits in."""
    c = Path(os.path.abspath(__file__)).parent.parent.parent
    if c.parent != scratch_root():
        raise Unsafe(f"{c} is not a lane checkout directly inside {scratch_root()}")
    return c


def lane():
    return checkout().name


def profiles_root():
    return scratch_root() / "profiles"


def lane_scratch():
    return scratch_root() / f"scratch-{lane()}"


def _owned_chain(path):
    """Every existing component from the home's Documents folder down to `path` is this user's
    and not writable by anyone else, so nobody can swap it between the check and the mount."""
    p = Path(path)
    top = REAL_HOME / "Documents"
    chain = [q for q in [p, *p.parents] if q == top or top in q.parents]
    for q in reversed(chain):
        if not os.path.lexists(q):
            continue
        st = os.lstat(q)
        if stat.S_ISLNK(st.st_mode) or st.st_uid != UID or st.st_mode & 0o022:
            raise Unsafe(f"{q} is a link, someone else's, or group/world writable: refusing {path}")


def _real(path, what):
    raw = str(path)
    if not os.path.isabs(raw):
        raise Unsafe(f"{what} {raw} must be absolute")
    norm = os.path.normpath(raw)
    if not PLAIN.match(norm):
        raise Unsafe(f"{what} {raw} has characters outside A-Z a-z 0-9 . _ / @ + -")
    if os.path.realpath(norm) != norm or norm != raw.rstrip("/"):
        raise Unsafe(f"{what} {raw} has a symlinked or relative component (resolves to {os.path.realpath(norm)})")
    if norm in FORBIDDEN or Path(norm) == REAL_HOME or Path(norm) in REAL_HOME.parents:
        raise Unsafe(f"refusing {what} {norm}: a system folder, the real home or its parent")
    if REAL_HOME in Path(norm).parents and any(x.startswith(".") for x in Path(norm).relative_to(REAL_HOME).parts):
        raise Unsafe(f"refusing {what} {norm}: a hidden folder of the real home")
    return Path(norm)


def check_bind(path, rw=False):
    """A read-only bind: a real, symlink-free folder or file inside this checkout or this lane's
    scratch folder, or exactly a baseline folder of ALLOWED_RO; nothing inside it is a socket,
    fifo or device. Read-write binds do not exist: only the profile is writable."""
    real = _real(path, "bind path")
    if rw:
        raise Unsafe(f"refusing to bind {real} read-write: only the run's own profile is writable")
    if not os.path.lexists(real):
        raise Unsafe(f"bind path {path} does not exist")
    inside = [r for r in (checkout(), lane_scratch()) if real == r or r in real.parents]
    if not (inside or real in ALLOWED_RO):
        raise Unsafe(f"refusing to bind {real}: only this checkout ({checkout()}), {lane_scratch()} "
                     "or a baseline folder of ALLOWED_RO may be bound (read only)")
    _owned_chain(real)
    _no_specials(real)
    return str(real)


def _no_specials(top):
    st = os.lstat(top)
    if stat.S_ISREG(st.st_mode):
        return
    if not stat.S_ISDIR(st.st_mode):
        raise Unsafe(f"{top} is not a plain file or folder")
    for dirpath, dirs, files in os.walk(top):
        for n in dirs + files:
            m = os.lstat(os.path.join(dirpath, n)).st_mode
            if not (stat.S_ISREG(m) or stat.S_ISDIR(m) or stat.S_ISLNK(m)):
                raise Unsafe(f"reachable socket, fifo or device {os.path.join(dirpath, n)} inside a bind")


def claim_profile(profile):
    """Make (or take an empty) private profile folder <swarm>/profiles/<lane>-NAME and mark it fresh.
    Checks everything before the first write; creates only that folder (and profiles/)."""
    p = _real(profile, "profile") if os.path.lexists(profile) else None
    if p is None:
        raw = os.path.normpath(str(profile))
        parent = Path(raw).parent
        while not os.path.lexists(parent):
            parent = parent.parent
        _real(parent, "profile parent")
        p = Path(raw)
        if not PLAIN.match(raw) or raw != str(profile).rstrip("/"):
            raise Unsafe(f"profile {profile} must be a plain absolute path")
    check_profile_path(p)
    root = profiles_root()
    state = state_dir(p)
    if os.path.lexists(state):
        raise Unsafe(f"{p}: this profile name was used before ({state} exists); claim a new name")
    if os.path.lexists(p):
        st = os.lstat(p)
        if not stat.S_ISDIR(st.st_mode) or st.st_uid != UID:
            raise Unsafe(f"profile {p} must be this user's own folder")
        if os.listdir(p):
            raise Unsafe(f"profile {p} is not empty: isolated runs start from a fresh profile")
    else:
        missing = []
        q = p
        while not os.path.lexists(q):
            missing.append(q)
            q = q.parent
        if q not in (root, scratch_root()):  # p is root/<lane>-NAME: at most root and p are made
            raise Unsafe(f"profile {p}: would create folders outside {root}")
        for d in reversed(missing):
            os.mkdir(d, 0o700)
    os.chmod(p, 0o700)
    os.mkdir(state, 0o700)
    _write_new(state / MARKER, json.dumps({"uid": UID, "made": time.time(), "nonce": secrets.token_hex(8),
                                            "profile": str(p), "used": False}))
    return p


def state_dir(profile):
    """The runner's own files for a profile (marker, plan, stubs, synthetic /etc):
    <swarm>/profiles/.isolate-<name>. The sandbox sees it read-only and never sees it writable,
    so nothing run inside can plant a link or reset the marker for the host's next write."""
    p = Path(profile)
    return p.parent / f".isolate-{p.name}"


def _state_ok(state):
    st = os.lstat(state)
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != UID or stat.S_IMODE(st.st_mode) & 0o077:
        raise Unsafe(f"{state} must be this user's private folder")


def _write_new(path, text, mode=0o600):
    """Create a file that must not exist yet, never following a link."""
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    with os.fdopen(fd, "w") as f:
        f.write(text)


def check_profile_path(profile):
    """Where a profile may be, checked before anything touches it (claim, reset, stubs):
    <swarm>/profiles/<lane>-NAME, a direct child, plain, symlink-free, this user's chain."""
    raw = os.path.normpath(str(profile))
    if not os.path.isabs(str(profile)) or raw != str(profile).rstrip("/") or not PLAIN.match(raw):
        raise Unsafe(f"profile {profile} must be a plain absolute path")
    p = Path(raw)
    root = profiles_root()
    if p.parent != root or not re.fullmatch(re.escape(lane()) + r"-[a-z0-9][a-z0-9.-]*", p.name):
        raise Unsafe(f"profile {p} must be {root}/{lane()}-NAME (this lane's own, one folder per run)")
    if os.path.realpath(raw) != raw and os.path.lexists(raw):
        raise Unsafe(f"profile {p} has a symlinked component")
    if os.path.lexists(root) and os.path.realpath(root) != str(root):
        raise Unsafe(f"{root} has a symlinked component")
    _owned_chain(p)
    return p


def _profile(profile, mark_used=False):
    p = _real(profile, "profile")
    check_profile_path(p)
    st = os.lstat(p)
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != UID or stat.S_IMODE(st.st_mode) & 0o077:
        raise Unsafe(f"profile {p} must be this user's private folder")
    state = state_dir(p)
    m = state / MARKER
    if not os.path.lexists(state) or m.is_symlink() or not m.is_file():
        raise Unsafe(f"profile {p} was not claimed fresh (isolate.claim_profile); refusing a reused folder")
    _state_ok(state)
    meta = json.loads(m.read_text())
    if meta.get("uid") != UID or meta.get("used") or meta.get("profile") != str(p):
        raise Unsafe(f"profile {p} was already started once; claim a new one")
    _no_specials(p)
    if mark_used:
        meta["used"] = True
        tmp = state / f".{MARKER}.new"
        _write_new(tmp, json.dumps(meta))
        os.replace(tmp, m)
    return p


def agent_dirs():
    found = []
    for base in LIB_DIRS:
        try:
            names = os.listdir(base)
        except OSError:
            continue
        for n in names:
            p = os.path.join(base, n)
            if os.path.isdir(p) and not os.path.islink(p) and any(w in n.lower() for w in AGENT_DIR_WORDS):
                found.append(p)
    return sorted(found)


def stubbed_paths():
    """Absolute paths of real executables the stub must cover (host side): the
    name in /usr/bin and /usr/sbin and its resolved target, unless that sits in
    an agent folder that is emptied anyway."""
    out, masked = [], agent_dirs()
    for d in BIN_DIRS:
        for n in STUBBED:
            p = os.path.join(d, n)
            if not os.path.lexists(p):
                continue
            for f in (p, os.path.realpath(p)):
                if any(f == m or f.startswith(m + "/") for m in masked):
                    continue
                if os.path.isfile(f) and not os.path.islink(f) and f.startswith("/usr/") and f not in out:
                    out.append(f)
    return out


def stub_dir(profile):
    """<state>/no-agents: the stub and one link per stubbed name (read-only inside). The stub logs
    to <profile>/blocked.log, the one place a sandboxed process may write."""
    state = state_dir(profile)
    folder = state / "no-agents"
    stub = folder / ".stub"
    if os.path.lexists(folder):  # made by an earlier plan of this same unused profile: check, keep
        if os.path.islink(folder) or not stub.is_file() or stub.is_symlink():
            raise Unsafe(f"{folder} is not the runner's stub folder")
        return folder, stub
    os.mkdir(folder, 0o700)
    log = Path(profile) / "blocked.log"
    _write_new(stub, "#!/bin/sh\n"
                     f"printf '%s\\n' \"$(basename \"$0\")\" >> '{log}'\n"
                     "echo \"$(basename \"$0\"): disabled in the isolated test\" >&2\nexit 127\n", 0o755)
    for n in STUBBED:
        (folder / n).symlink_to(".stub")
    return folder, stub


def _check_value(k, v, binds):
    for host in re.findall(r"[a-z][a-z0-9+.-]*://([^/:\s]+|\[[^\]]+\])", v, re.I):
        if host.strip("[]") not in ("127.0.0.1", "localhost", "::1"):
            raise Unsafe(f"{k} names a non-loopback host {host}")
    rest = re.sub(r"[a-z][a-z0-9+.-]*://\S*", " ", v, flags=re.I)
    for path in re.findall(r"(?:^|[\s:=,;])(/[^\s:,;]*)", rest):
        n = os.path.normpath(path)
        if n in ("/dev/null", "/tmp") or n.startswith(("/usr/", "/tmp/")):
            continue
        if not any(n == b or n.startswith(b.rstrip("/") + "/") for b in binds):
            raise Unsafe(f"{k} names a path outside the profile and binds: {n}")


def build_env(profile, extra=None, base=None, binds=None):
    base = os.environ if base is None else base
    profile = str(profile)
    binds = [profile, str(state_dir(profile))] + list(binds or [])
    home = Path(profile) / "home"
    env = {}
    for k, v in base.items():
        if (k in PASS_ENV or k.startswith(PASS_PREFIX)) and not any(w in k.upper() for w in NEVER):
            try:
                _check_value(k, v, binds)
            except Unsafe:
                continue  # a host setting pointing outside the sandbox is dropped, not passed
            env[k] = v
    env.update(
        HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"), XDG_DATA_HOME=str(home / ".local/share"),
        XDG_CACHE_HOME=str(home / ".cache"), XDG_STATE_HOME=str(home / ".local/state"),
        XDG_RUNTIME_DIR=str(home / "run"), TMPDIR="/tmp",
        PATH=f"{state_dir(profile) / 'no-agents'}:/usr/bin:/bin", PARITY_ISOLATED="1")
    for k, v in (extra or {}).items():
        if k in FIXED:
            raise Unsafe(f"refusing to override {k}: the runner sets it")
        if not EXTRA_KEY.match(k):
            raise Unsafe(f"refusing to pass {k} into the sandbox (allowed: ZERON_*, AGENT_DISPLAY, PARITY_*, "
                         "DESIGN_LAB_*, ZGX_*, RUST_*, PYTHONPATH)")
        if any(w in k.upper() for w in NEVER) and k not in NEVER_EXEMPT:
            raise Unsafe(f"refusing to pass {k} into the sandbox")
        if k == "DBUS_SESSION_BUS_ADDRESS" and v != "disabled:":
            raise Unsafe("D-Bus may only be 'disabled:' inside the sandbox")
        _check_value(k, str(v), binds)
        env[k] = str(v)
    return env


def _plan(profile, ro=(), rw=(), wayland=None, x11=None, gpu=False):
    """Check every path, then write the profile's runner files; return (bwrap args, mounts, socket, stub)."""
    if x11:
        raise Unsafe("X11 is not offered: its socket reaches the whole X server; use the agent display's Wayland")
    if rw:
        raise Unsafe("no read-write binds: only the run's own profile is writable")
    profile = _profile(profile)
    ro = [check_bind(p) for p in ro]
    rw = []
    for b in ro + rw:
        if b == str(profile) or str(profile).startswith(b + "/") or b.startswith(str(profile) + "/"):
            raise Unsafe(f"bind {b} overlaps the profile")
    sock = None
    if wayland is not None:
        if not isinstance(wayland, VerifiedDisplay):
            raise Unsafe("a window needs a display from verify_display(), not a socket name")
        sock = Path(wayland.socket)
        st = os.lstat(sock)
        if not stat.S_ISSOCK(st.st_mode) or st.st_uid != UID:
            raise Unsafe(f"{sock} changed since it was verified")
    # all checks done: from here on the runner writes into the profile only
    for d in ("home/.config", "home/.local/share", "home/.cache", "home/.local/state", "home/run"):
        (profile / d).mkdir(mode=0o700, parents=True, exist_ok=True)
    state = state_dir(profile)
    _state_ok(state)
    folder, stub = stub_dir(profile)
    pw = pwd.getpwuid(UID)
    synth = {"passwd": f"{pw.pw_name}:x:{UID}:{os.getgid()}::{profile}/home:/bin/sh\nnobody:x:65534:65534::/:/usr/bin/nologin\n",
             "group": f"{pw.pw_name}:x:{os.getgid()}:\nnobody:x:65534:\n",
             "hosts": "127.0.0.1 localhost\n::1 localhost\n"}
    assert tuple(synth) == SYNTHETIC_ETC
    etc = state / "etc"
    if not os.path.lexists(etc):
        os.mkdir(etc, 0o700)
    for n, t in synth.items():
        f = etc / n
        if os.path.lexists(f):
            if f.is_symlink() or f.read_text() != t:
                raise Unsafe(f"{f} changed")
        else:
            _write_new(f, t, 0o644)
    a = [BWRAP, "--unshare-user", "--disable-userns", "--assert-userns-disabled", "--unshare-net", "--unshare-pid",
         "--unshare-ipc", "--unshare-uts", "--unshare-cgroup-try", "--hostname", "isolated", "--cap-drop", "ALL",
         "--die-with-parent", "--new-session", "--clearenv", "--ro-bind", "/usr", "/usr"]
    mounts = ["/", "/usr"]
    for link in ("/bin", "/sbin", "/lib", "/lib64"):
        if os.path.islink(link):
            a += ["--symlink", os.readlink(link), link]
    a += ["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run", "--tmpfs", "/usr/local",
          "--dir", "/etc"]
    mounts += ["/tmp", "/run", "/usr/local"]
    for n in ETC + (ETC_GPU if gpu else ()):
        src = os.path.join("/etc", n)
        if os.path.exists(src) and os.path.realpath(src).startswith(("/etc/", "/usr/")):
            a += ["--ro-bind", src, src]
            mounts.append(src)
    for n in synth:
        a += ["--ro-bind", str(etc / n), f"/etc/{n}"]
        mounts.append(f"/etc/{n}")
    if gpu:
        a += ["--ro-bind", "/sys", "/sys"]
        if os.path.isdir("/dev/dri"):
            a += ["--dev-bind", "/dev/dri", "/dev/dri"]
    for p in stubbed_paths():
        a += ["--ro-bind", str(stub), p]
        mounts.append(p)
    for d in agent_dirs():
        a += ["--tmpfs", d]
        mounts.append(d)
    # the real home: empty, then only what the caller binds back
    a += ["--tmpfs", str(REAL_HOME)]
    mounts.append(str(REAL_HOME))
    for p in ro:
        a += ["--ro-bind", p, p]
    for p in rw + [str(profile)]:
        a += ["--bind", p, p]
    a += ["--ro-bind", str(state), str(state)]  # stubs and plan: readable, never writable inside
    mounts += ro + rw + [str(profile), str(state)]
    if sock:
        a += ["--dir", f"/run/user/{UID}", "--bind", str(sock), str(sock)]
        mounts.append(str(sock))
    # read-only from here: the root (so /etc, /home and every mount point), /usr/local and the emptied agent folders
    for d in ["/usr/local"] + agent_dirs() + ["/"]:
        a += ["--remount-ro", d]
    return a, mounts, (str(sock) if sock else None), str(stub)


def bwrap_args(profile, ro=(), rw=(), display=None, x11=None):
    return _plan(profile, ro, rw, display, x11, display is not None)[0]


# the gate: the sandbox's first program (parity/isolation_checks.py, run from its source text so
# the checks need no mount of their own)
CHECKS = Path(os.path.abspath(__file__)).parent / "isolation_checks.py"


class VerifiedDisplay:
    """An agent display verify_display() checked: the only way to give a run a window."""
    __slots__ = ("ident", "name", "wayland", "socket")

    def __init__(self, ident, name, wayland, sock, _token=None):
        if _token is not _TOKEN:
            raise Unsafe("a display must come from verify_display()")
        self.ident, self.name, self.wayland, self.socket = ident, name, wayland, sock


_TOKEN = object()


def display_rows():
    """[(id, name, wayland, state)] from `agent-display list` (a name may hold spaces)."""
    tool = shutil.which("agent-display")
    if not tool:
        raise Unsafe("agent-display is not installed; cannot confirm a private display")
    out = subprocess.run([tool, "list"], capture_output=True, text=True, timeout=10, stdin=subprocess.DEVNULL,
                         close_fds=True).stdout
    rows = []
    for line in out.splitlines()[1:]:
        cols = line.split()
        if len(cols) >= 7:
            rows.append((cols[0], " ".join(cols[1:-5]), cols[-3], cols[-1]))
    return rows


def _zeron_windows(wayland):
    for d in Path("/proc").iterdir():
        if not d.name.isdigit():
            continue
        try:
            if os.path.basename(os.readlink(d / "exe")) != "zeron-zgx":
                continue
            env = dict(kv.split("=", 1) for kv in (d / "environ").read_bytes().decode(errors="replace").split("\0")
                       if "=" in kv)
        except OSError:
            continue
        if os.path.basename(env.get("WAYLAND_DISPLAY", "")) == wayland:
            yield int(d.name)


def verify_display(ident, name, rows=None, windows=None):
    """The caller's own live agent display, or Unsafe. Display ids are reused, so the name the
    caller gave `agent-display start` must match too; its Wayland socket must be this user's and
    carry no other Zeron window."""
    if not name:
        raise Unsafe("give the name you passed to `agent-display start`: ids are reused")
    rows = display_rows() if rows is None else rows
    row = next((r for r in rows if r[0] == ident), None)
    if row is None:
        raise Unsafe(f"agent display {ident} is not listed")
    _, have, wayland, state = row
    if have != name:
        raise Unsafe(f"agent display {ident} is named {have!r}, not {name!r}: not yours")
    if state != "alive":
        raise Unsafe(f"agent display {ident} is {state}")
    if not re.fullmatch(r"wayland-[0-9]+", wayland):
        raise Unsafe(f"Wayland socket name {wayland} must look like wayland-N")
    sock = Path(f"/run/user/{UID}") / wayland
    try:
        st = os.lstat(sock)
    except OSError:
        raise Unsafe(f"no Wayland socket {sock}")
    if not stat.S_ISSOCK(st.st_mode) or st.st_uid != UID:
        raise Unsafe(f"{sock} is not this user's socket")
    others = list(_zeron_windows(wayland) if windows is None else windows)
    if others:
        raise Unsafe(f"Zeron window(s) {others} already on {ident}")
    return VerifiedDisplay(ident, name, wayland, str(sock), _token=_TOKEN)


def _cfg(profile, ro, wayland, gpu, env, mounts, sock, stub):
    home_allowed = set()
    for p in list(ro) + [str(profile)]:
        rp = Path(os.path.realpath(p))
        if REAL_HOME in rp.parents:
            home_allowed.add(rp.relative_to(REAL_HOME).parts[0])
    return dict(real_home=str(REAL_HOME), home_allowed=sorted(home_allowed), login_paths=LOGIN_PATHS,
                profile=str(profile), never=NEVER, never_exempt=NEVER_EXEMPT,
                run_allowed=[wayland.wayland] if wayland else [],
                stub=stub, stubbed=STUBBED, agent_dirs=agent_dirs(), absolute_probes=ABSOLUTE_PROBES,
                sockets_allowed=[sock] if sock else [], mounts=sorted(set(mounts)), gpu=gpu,
                mount_prefixes=["/dev/", "/proc/"] + (["/sys/"] if gpu else []), path=env["PATH"],
                env_keys=sorted(env), etc_allowed=sorted(set(ETC + (ETC_GPU if gpu else ()) + SYNTHETIC_ETC)))


def _assemble(profile, cmd, ro=(), display=None, env_extra=None, cwd=None, base_env=None):
    """One bwrap invocation: every check, then the profile's runner files, then the argv whose
    first program is the gate. A window (gpu, /sys, the Wayland socket) only with a verified display."""
    if not os.access(BWRAP, os.X_OK):
        raise Unsafe("bubblewrap (bwrap) is not installed: isolated runs are refused")
    if display is not None and not isinstance(display, VerifiedDisplay):
        raise Unsafe("a window needs a display from verify_display(), not a socket name")
    gpu = display is not None
    profile = _profile(profile)
    binds = [check_bind(p) for p in ro]
    env = build_env(profile, env_extra, base=base_env, binds=binds)
    if display:
        env["WAYLAND_DISPLAY"] = display.socket
    if cwd:
        cwd = _real(cwd, "working folder")
        if not any(str(cwd) == b or str(cwd).startswith(b + "/") for b in binds + [str(profile)]):
            raise Unsafe(f"working folder {cwd} is not inside a bind")
    a, mounts, sock, stub = _plan(profile, ro, (), display, None, gpu)
    a += ["--chdir", str(cwd or profile)]
    cfg = _cfg(profile, binds, display, gpu, env, mounts, sock, stub)
    plan = state_dir(profile) / "cfg.json"  # require() re-checks against it from inside (read-only there)
    tmp = plan.with_name(".cfg.json.new")
    if os.path.lexists(tmp):
        os.unlink(tmp)
    _write_new(tmp, json.dumps(cfg))
    os.replace(tmp, plan)
    return a + sum((["--setenv", k, v] for k, v in env.items()), []) + \
        ["--", PYTHON, "-I", "-B", "-c", CHECKS.read_text(), json.dumps(cfg), *cmd]


def canary(profile, ro=(), display=None, env_extra=None, base_env=None, rw=(), wayland=None):
    """Run the checks inside the sandbox the command would get. Returns the failures (empty = safe).
    Does not use the profile up."""
    if rw or wayland:
        raise Unsafe("no read-write binds and no unverified Wayland socket")
    base = dict(os.environ if base_env is None else base_env, PARITY_CANARY_SECRET_TOKEN="planted-not-real")
    cmd = _assemble(profile, [], ro, display, env_extra, None, base)
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=120, stdin=subprocess.DEVNULL, close_fds=True)
    if r.returncode != 0:
        return [f"canary did not run: {r.stderr.strip()[-400:]}"]
    try:
        return json.loads(r.stdout.strip().splitlines()[-1])
    except (ValueError, IndexError):
        return [f"canary output unreadable: {r.stdout[-200:]}"]


def command(profile, cmd, ro=(), display=None, env_extra=None, cwd=None, rw=(), wayland=None, x11=None):
    """The full bwrap command line for ``cmd``: the gate runs first inside the same sandbox
    and execs ``cmd`` only when every check passes (else exit 125). Uses the profile up.
    Start it with ``run`` (or Popen with close_fds and no pass_fds)."""
    if rw or wayland or x11:
        raise Unsafe("no read-write binds, no unverified Wayland socket and no X11: "
                     "the profile is the only writable path and a window needs verify_display()")
    out = _assemble(profile, cmd, ro, display, env_extra, cwd)
    _profile(profile, mark_used=True)
    return out


def run(argv, **kw):
    """Start a sandbox with no inherited descriptors beyond 0, 1 and 2."""
    if kw.get("pass_fds"):
        raise Unsafe("no descriptors may be passed into the sandbox")
    kw.setdefault("stdin", subprocess.DEVNULL)
    kw["close_fds"] = True
    return subprocess.run(argv, **kw)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--profile", required=True, type=Path, help="a fresh <swarm>/profiles/<lane>-NAME")
    p.add_argument("--ro", action="append", default=[], help="path to bind read only (this checkout, scratch-<lane>, "
                   "or a baseline folder)")
    p.add_argument("--canary", action="store_true", help="only check the guarantees")
    p.add_argument("cmd", nargs=argparse.REMAINDER, help="-- /absolute/command args (headless)")
    a = p.parse_args(argv)
    cmd = a.cmd[1:] if a.cmd[:1] == ["--"] else a.cmd
    try:
        if not a.canary and not cmd:
            p.error("give the command after --")
        profile = check_profile_path(a.profile)  # before anything is written
        for r in a.ro:
            check_bind(r)
        claim_profile(profile)  # every invocation: a fresh, empty profile and no earlier runner state
        if a.canary:
            bad = canary(profile, a.ro)
            print("isolation canary:", "PASS" if not bad else "FAIL " + "; ".join(bad))
            return 0 if not bad else 1
        return run(command(profile, cmd, a.ro)).returncode
    except Unsafe as e:
        print("isolate:", e, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
