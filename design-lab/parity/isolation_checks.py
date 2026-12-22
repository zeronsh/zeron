"""The isolation invariants, checked from inside the sandbox. Standard library only.

Two uses, one set of checks:
- the gate: isolate.py's single bwrap invocation starts
      /usr/bin/python3 -I -B -c <this file> CFG_JSON CMD...
  as the sandbox's first program, so the checks see the very mounts, environment,
  working folder and descriptors CMD then gets (os.execv: same process). Any
  failure exits 125 and CMD never starts. Without CMD it prints the failures as
  JSON (the canary).
- require(): whatever is about to start an engine or a window in the experiment
  (launch.py --inside, the engine e2e harnesses, run.py in a swarm checkout)
  calls it first. It re-runs the same checks in-process against the plan the
  runner wrote to <profiles>/.isolate-<name>/cfg.json (read-only inside), and
  raises unless all pass.
  PARITY_ISOLATED or any other environment value proves nothing: outside a
  sandbox the uid map, PID 1, interfaces, mounts and home view all fail.

Every check is inert: it reads /proc, lists folders and opens one loopback
socket pair inside the sandbox's own network namespace. Nothing dials out,
even when run unsandboxed.
"""
import json
import os
import re
import shutil
import socket
import stat
import sys

GATE_FAIL = 125
DEV_OK = {"null", "zero", "full", "random", "urandom", "tty", "ptmx", "console"}


def invariants(cfg, env=None):
    """The failures (empty = isolated as planned)."""
    env = os.environ if env is None else env
    bad = []

    def check(ok, what):
        if not ok:
            bad.append(what)

    # process and namespaces
    status = dict(line.split(":", 1) for line in open("/proc/self/status") if ":" in line)
    caps = {k: int(status[k], 16) for k in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb")}
    check(not any(caps.values()), f"capabilities {caps}")
    check(status.get("NoNewPrivs", "").strip() == "1", "no_new_privs is not set")
    uid_map = open("/proc/self/uid_map").read().split()
    check(uid_map[2:3] == ["1"], f"uid map {uid_map} (no user namespace of one uid)")
    try:
        pid1 = open("/proc/1/comm").read().strip()
    except OSError:
        pid1 = "?"
    check(pid1 == "bwrap", f"PID 1 is {pid1}: no PID namespace of the runner")
    names = sorted(n for _, n in socket.if_nameindex())
    check(names == ["lo"], f"interfaces {names}")
    routes = [ln.split()[0] for ln in open("/proc/net/route").read().splitlines()[1:] if ln.strip()]
    check(all(r == "lo" for r in routes), f"routes {routes}")
    root_fs = [ln.split()[ln.split().index("-") + 1] for ln in open("/proc/self/mountinfo") if ln.split()[4] == "/"]
    check(root_fs[-1:] == ["tmpfs"], "root is not a fresh tmpfs")
    if bad:  # not in the runner's namespaces: stop here, before listing or walking any host folder
        return bad
    try:  # loopback echo: engine and window IPC need it
        srv = socket.socket()
        srv.bind(("127.0.0.1", 0))
        srv.listen(1)
        c = socket.create_connection(srv.getsockname(), timeout=2)
        a, _ = srv.accept()
        c.sendall(b"ping")
        check(a.recv(4) == b"ping", "loopback echo")
        for x in (a, c, srv):
            x.close()
    except OSError as e:
        bad.append(f"loopback: {e}")

    # mounts: exactly the plan
    mounts = []
    for line in open("/proc/self/mountinfo"):
        f = line.split()
        mounts.append((f[4].replace("\\040", " "), f[f.index("-") + 1]))
    allowed = set(cfg["mounts"])
    extra = sorted({m for m, _ in mounts if m not in allowed and not m.startswith(tuple(cfg["mount_prefixes"]))
                    and m not in ("/dev", "/proc", "/sys")})
    check(not extra, f"mounts outside the plan {extra[:10]}")

    # descriptors: stdio only
    fds = []
    for n in os.listdir("/proc/self/fd"):
        try:
            os.fstat(int(n))
            fds.append(int(n))
        except OSError:
            pass
    check(all(fd <= 2 for fd in fds), f"inherited descriptors {sorted(fds)}")

    # home and environment
    home = cfg["real_home"]
    seen = sorted(os.listdir(home)) if os.path.isdir(home) else []
    check(set(seen) <= set(cfg["home_allowed"]), f"real home shows {seen}")
    for rel in cfg["login_paths"]:
        for root in (home, env.get("HOME", home), cfg["profile"]):
            check(not os.path.lexists(os.path.join(root, rel)), f"{rel} exists under {root}")
    check(env.get("HOME", "").startswith(cfg["profile"] + "/"), "HOME outside the profile")
    check(env.get("PATH") == cfg["path"], f"PATH is {env.get('PATH')}")
    keys = set(env) - {"PWD"}  # bwrap sets PWD to the working folder
    check(env.get("PWD", os.getcwd()) == os.getcwd(), "PWD is not the working folder")
    check(sorted(keys) == sorted(cfg["env_keys"]), f"environment keys differ: {sorted(keys ^ set(cfg['env_keys']))}")
    for k in env:
        check(not any(w in k.upper() for w in cfg["never"]) or k in cfg["never_exempt"], f"env {k}")
    check(env.get("WAYLAND_DISPLAY") == (cfg["sockets_allowed"][0] if cfg["sockets_allowed"] else None),
          f"WAYLAND_DISPLAY {env.get('WAYLAND_DISPLAY')}")

    # filesystem view
    for d in ("/var", "/opt", "/usr/local", "/root", "/srv", "/mnt", "/media"):
        if os.path.isdir(d):
            try:
                shown = os.listdir(d)
            except OSError:
                shown = ["(unreadable)"]
            check(not shown, f"{d} shows {shown}")
    run = sorted(os.listdir("/run")) if os.path.isdir("/run") else []
    check(run in ([], ["user"]) and (run == [] or cfg["sockets_allowed"]), f"/run shows {run}")
    user_run = f"/run/user/{os.getuid()}"
    if os.path.isdir(user_run):
        check(set(os.listdir(user_run)) <= set(cfg["run_allowed"]), f"{user_run} shows {os.listdir(user_run)}")
    check(cfg["gpu"] or not os.path.exists("/sys") or not os.listdir("/sys"), "/sys is visible on a headless run")
    check(cfg["gpu"] or not os.path.exists("/dev/dri"), "/dev/dri is there on a headless run")
    etc = sorted(os.listdir("/etc")) if os.path.isdir("/etc") else []
    check(set(etc) <= set(cfg["etc_allowed"]), f"/etc shows {sorted(set(etc) - set(cfg['etc_allowed']))}")
    check(not os.path.isdir("/home") or set(os.listdir("/home")) <= {os.path.basename(home)},
          f"/home shows {os.listdir('/home') if os.path.isdir('/home') else ''}")

    # agents: the stub by name and by absolute path
    stub = os.path.realpath(cfg["stub"])
    stub_bytes = open(stub, "rb").read()

    def is_stub(p):
        try:
            with open(p, "rb") as f:
                return f.read() == stub_bytes
        except OSError:
            return True  # unreadable: not runnable either
    for n in cfg["stubbed"]:
        w = shutil.which(n, path=env.get("PATH"))
        check(w is None or os.path.realpath(w) == stub, f"{n} resolves to {w}")
        for d in ("/usr/bin", "/usr/sbin", "/usr/local/bin", "/opt", "/bin"):
            p = os.path.join(d, n)
            if os.path.isfile(p):
                check(is_stub(p), f"{p} is a real executable")
    for d in cfg["agent_dirs"]:
        check(not os.listdir(d), f"{d} not empty")
    for p in cfg["absolute_probes"]:
        if os.path.isfile(p):
            check(is_stub(p), f"{p} reachable")

    # no socket, fifo or device outside /proc, /sys, /usr and the usual /dev nodes
    allowed_socks = set(cfg["sockets_allowed"])

    def special(m):
        return stat.S_ISSOCK(m) or stat.S_ISFIFO(m) or stat.S_ISCHR(m) or stat.S_ISBLK(m)
    for top in sorted(os.listdir("/")):
        start = "/" + top
        if start in ("/proc", "/sys", "/dev", "/usr") or os.path.islink(start):
            continue
        for dirpath, dirnames, files in os.walk(start, followlinks=False):
            for n in files + dirnames:
                p = os.path.join(dirpath, n)
                try:
                    m = os.lstat(p).st_mode
                except OSError:
                    continue
                if special(m) and p not in allowed_socks:
                    bad.append(f"reachable socket, fifo or device {p}")
    for dirpath, dirnames, files in os.walk("/usr/local"):
        for n in files + dirnames:
            if special(os.lstat(os.path.join(dirpath, n)).st_mode):
                bad.append(f"reachable socket, fifo or device {os.path.join(dirpath, n)}")
    for dirpath, dirnames, files in os.walk("/dev"):
        rel = os.path.relpath(dirpath, "/dev")
        if rel in ("pts", "shm", "mqueue") or (cfg["gpu"] and (rel == "dri" or rel.startswith("dri/"))):
            continue
        for n in files + dirnames:
            p = os.path.join(dirpath, n)
            if special(os.lstat(p).st_mode) and not (rel == "." and n in DEV_OK):
                bad.append(f"device {p}")
    return bad


def _safe(cfg):
    try:
        return invariants(cfg)
    except Exception as e:  # an unreadable /proc file, a missing stub: not isolated
        return [f"checks crashed: {type(e).__name__}: {e}"]


def require(profile=None):
    """Raise RuntimeError unless this process runs inside the runner's sandbox for `profile`
    (default: the folder above HOME). Call it before starting any engine or window."""
    try:
        profile = str(profile) if profile else os.path.dirname(os.environ["HOME"].rstrip("/"))
        with open(os.path.join(os.path.dirname(profile), ".isolate-" + os.path.basename(profile), "cfg.json")) as f:
            cfg = json.load(f)
        bad = ["the plan names another profile"] if cfg.get("profile") != profile else _safe(cfg)
    except (KeyError, OSError, ValueError) as e:
        bad = [f"no runner plan: {type(e).__name__}: {e}"]
    if bad:
        raise RuntimeError("not inside the isolated sandbox: " + "; ".join(bad[:8]) +
                           " (start it through design-lab/parity/isolate.py)")
    no_self_approval()  # whatever calls require(): the running script must not approve the plugin itself
    return profile


def _inside(path, folder):
    path, folder = os.path.realpath(str(path)), os.path.realpath(str(folder))
    return path == folder or path.startswith(folder.rstrip("/") + "/")


APPROVAL_CALLS = ('"ReviewPlugin"', '"SignPlugin"', '"DecidePlugin"', "'ReviewPlugin'", "'SignPlugin'",
                  "'DecidePlugin'")


def no_self_approval(script=None):
    """A test client never approves a plugin itself (approval is the person's, in the window, or a
    reviewed fixture flow): refuse a harness whose source calls ReviewPlugin, SignPlugin or DecidePlugin."""
    script = script or sys.argv[0]
    if script in ("-c", "-m", "", "-"):
        raise RuntimeError("a harness that starts or attaches to an engine must be a script file, not inline code")
    try:
        with open(script, encoding="utf-8", errors="replace") as f:
            src = f.read()
    except OSError as e:
        raise RuntimeError(f"cannot read the harness {script}: {e}")
    found = [c.strip("'\"") for c in APPROVAL_CALLS if c in src]
    if found:
        raise RuntimeError(f"{script} calls {sorted(set(found))}: a test client must not approve the plugin itself")


def engine_run(prefix, profile=None):
    """Entry of an engine e2e harness, before any side effect: require() (which also refuses a
    self-approving harness), then a fresh folder for this run's engine data inside the claimed profile.
    Returns (claimed profile, run folder)."""
    import tempfile
    claimed = require(profile)
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]*-", prefix):
        raise RuntimeError(f"run folder prefix {prefix!r} must be plain")
    return claimed, tempfile.mkdtemp(prefix=prefix, dir=claimed)


def require_inside(path, profile=None):
    """require(), and `path` (a profile to attach to, an --out folder) sits inside the claimed profile."""
    claimed = require(profile)
    if not _inside(path, claimed):
        raise RuntimeError(f"{path} is outside the claimed profile {claimed}")
    return claimed


def check_child_env(env, run_dir, profile=None):
    """Raise unless an engine child's environment stays inside the sandbox plan: require() again,
    HOME and XDG_* inside the claimed profile, the planned stub folder still ahead on PATH and every
    other PATH entry planned or inside the profile, ZERON_DATA_DIR and ZERON_IPC_TOKEN_FILE inside
    run_dir, every other absolute path value inside the profile or /usr, URLs loopback only, and no
    secret-named key beyond the token file path."""
    claimed = require(profile)
    if not _inside(run_dir, claimed):
        raise RuntimeError(f"run folder {run_dir} is outside the claimed profile {claimed}")
    bad = []
    planned = os.environ.get("PATH", "").split(":")
    path = env.get("PATH", "").split(":")
    if not planned or planned[0] not in path or any(
            p not in planned and not _inside(p, claimed) for p in path if p):
        bad.append(f"PATH {env.get('PATH')}")
    elif any(p in ("/usr/bin", "/bin") for p in path[:path.index(planned[0])]):
        bad.append("PATH puts /usr/bin before the runner's stubs")
    for k in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        if k in env and not _inside(env[k], claimed):
            bad.append(f"{k} {env[k]}")
    for k in ("ZERON_DATA_DIR", "ZERON_IPC_TOKEN_FILE"):
        if not env.get(k) or not _inside(env[k], run_dir):
            bad.append(f"{k} {env.get(k)} not inside {run_dir}")
    for k, v in env.items():
        u = k.upper()
        if any(w in u for w in ("TOKEN", "SECRET", "PASSWORD", "API_KEY", "APIKEY", "CREDENTIAL", "SSH_AUTH", "AWS_",
                                "GITHUB_")) and k != "ZERON_IPC_TOKEN_FILE":
            bad.append(f"secret-named {k}")
        if u.startswith(("LD_", "PYTHONSTARTUP", "BASH_ENV")) or k in ("DISPLAY",):
            bad.append(f"loader or display variable {k}")
        for host in re.findall(r"[a-z][a-z0-9+.-]*://([^/:\s]+|\[[^\]]+\])", v, re.I):
            if host.strip("[]") not in ("127.0.0.1", "localhost", "::1"):
                bad.append(f"{k} names host {host}")
        if k not in ("PATH",) and v.startswith("/") and not (_inside(v, claimed) or v.startswith("/usr/")
                                                             or v in ("/dev/null", "/tmp") or v.startswith("/tmp/")):
            bad.append(f"{k} path {v} outside the profile")
    if env.get("DBUS_SESSION_BUS_ADDRESS", "disabled:") != "disabled:":
        bad.append("a session bus address")
    if bad:
        raise RuntimeError("engine environment refused: " + "; ".join(bad))
    return claimed


def gate(argv):
    cfg = json.loads(argv[0])
    cmd = argv[1:]
    bad = _safe(cfg)
    if not cmd:
        print(json.dumps(bad))
        return 0
    if bad:
        sys.stderr.write("isolation canary failed, not starting the command:\n  " + "\n  ".join(bad) + "\n")
        return GATE_FAIL
    exe = cmd[0] if os.path.isabs(cmd[0]) else shutil.which(cmd[0], path=os.environ.get("PATH"))
    if not exe:
        sys.stderr.write(f"isolation: {cmd[0]} not found inside the sandbox\n")
        return GATE_FAIL
    sys.stdout.flush()
    os.execv(exe, cmd)


if __name__ == "__main__":
    sys.exit(gate(sys.argv[1:]))
