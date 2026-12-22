#!/usr/bin/env python3
"""Launch this checkout in a separate local Zeron profile, with the optional shader worker.

    python3 design-lab/run.py              start (or reuse) the lab profile
    python3 design-lab/run.py --refresh    replace the profile's plugin copy with the current build
    python3 design-lab/run.py --check      show what would run, change nothing
    python3 design-lab/run.py --no-worker  never start the shader worker

The profile defaults to ~/.local/share/zeron-design-lab (--profile or DESIGN_LAB_PROFILE to
change it), binaries to design-lab/build/bin (DESIGN_LAB_BIN). The edge is loopback-only.
This launcher grants no permission: the shader worker starts only once the person has
allowed Design Lab in Settings, and stops if that permission goes away.
"""
import argparse
import errno
import fcntl
import hashlib
import json
import tempfile
import os
import shutil
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
BUILD = HERE / "build"
# parity/launch.py --preview sets these to its verified copies (no fallback to BUILD there)
UI_DIR = None
GUI_CWD = None
PLUGIN_ID = "design-lab"
DEFAULT_PROFILE = "~/.local/share/zeron-design-lab"
LOOPBACK_EDGE = "http://127.0.0.1:1"
BINARIES = ("zeron", "zeron-engine", "zeron-zgx")
# Ports the production (27654, 27655) and staging (27871) engines use.
RESERVED_PORTS = {27654, 27655, 27871}
# Data folders of the normal, staging and dev engines. The lab never runs in them.
PROTECTED_PROFILES = (".zeron", ".comet-native", ".zeron-staging", ".local/share/zeron-dev-engine")
POLL_SECONDS = 3
ENGINE_START_SECONDS = 20
PORT_ATTEMPTS = 3


class LabError(Exception):
    pass


def say(*parts):
    print("design-lab:", *parts, flush=True)


# Paths and binaries


def expand_home(raw, home):
    if raw == "~" or raw.startswith("~/"):
        return home / raw[2:]
    return Path(raw)


def account_home():
    """The person's home. In a scratch checkout under ~/Documents/dev/tmp it comes from this file's
    place: inside the experiment's sandbox HOME is the profile's own, not the account's."""
    cut = str(HERE).find("/Documents/dev/tmp/")
    return Path(str(HERE)[:cut]) if cut > 0 else Path.home()


def resolve_profile(value=None, home=None):
    home = Path(home or account_home())
    raw = value or os.environ.get("DESIGN_LAB_PROFILE") or DEFAULT_PROFILE
    profile = Path(os.path.realpath(expand_home(raw, home).absolute()))
    for name in PROTECTED_PROFILES:
        protected = Path(os.path.realpath(home / name))
        if profile == protected or protected in profile.parents or profile in protected.parents:
            raise LabError(f"{profile} overlaps the normal Zeron profile {protected}. Choose another --profile.")
    if profile == Path(os.path.realpath(home)):
        raise LabError("The profile cannot be the home folder.")
    return profile


def resolve_bin_dir(value=None):
    raw = value or os.environ.get("DESIGN_LAB_BIN") or str(BUILD / "bin")
    return Path(os.path.realpath(Path(os.path.expanduser(raw)).absolute()))


def check_binaries(bin_dir):
    bins = {name: bin_dir / name for name in BINARIES}
    missing = [str(p) for p in bins.values() if not (p.is_file() and os.access(p, os.X_OK))]
    if missing:
        raise LabError("Missing or not executable: " + ", ".join(missing) + ". Run design-lab/setup.sh first.")
    return bins


def check_plugin_source(src):
    if not (src / "zeron-plugin.json").is_file():
        raise LabError(f"No built plugin at {src}. Run design-lab/setup.sh first.")
    return src


def tree_digest(root):
    """Digest of relative paths, modes and contents. None if root is missing."""
    root = Path(root)
    if not root.is_dir():
        return None
    digest = hashlib.sha256()
    for path in sorted(p for p in root.rglob("*") if p.is_file() or p.is_symlink()):
        rel = path.relative_to(root).as_posix()
        digest.update(rel.encode() + b"\0")
        if path.is_symlink():
            digest.update(b"L" + os.readlink(path).encode())
        else:
            digest.update(b"X" if os.access(path, os.X_OK) else b"F")
            with open(path, "rb") as f:
                for chunk in iter(lambda: f.read(1 << 20), b""):
                    digest.update(chunk)
        digest.update(b"\0")
    return digest.hexdigest()


# Profile: singleton, reuse and refresh


def ensure_profile(profile):
    profile.mkdir(mode=0o700, parents=True, exist_ok=True)
    if profile.is_symlink() or not profile.is_dir():
        raise LabError(f"{profile} is not a folder.")
    if profile.stat().st_uid != os.getuid():
        raise LabError(f"{profile} belongs to another user.")
    os.chmod(profile, 0o700)
    (profile / "plugins").mkdir(mode=0o700, exist_ok=True)


def acquire_runner_lock(profile):
    """Hold an exclusive lock for this launcher's lifetime. The descriptor is not inherited."""
    fd = os.open(profile / "design-lab-run.lock", os.O_RDWR | os.O_CREAT | os.O_CLOEXEC, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError as err:
        holder = os.pread(fd, 32, 0).decode(errors="replace").strip() or "unknown"
        os.close(fd)
        if err.errno in (errno.EWOULDBLOCK, errno.EAGAIN):
            raise LabError(f"Design Lab is already open on {profile} (launcher pid {holder}).") from None
        raise
    os.ftruncate(fd, 0)
    os.pwrite(fd, str(os.getpid()).encode(), 0)
    return fd


def engine_holder(profile):
    """The pid holding the engine's own lock on this profile, or None when it is free."""
    path = profile / "engine.lock"
    if not path.exists():
        return None
    fd = os.open(path, os.O_RDONLY | os.O_CLOEXEC)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as err:
            if err.errno in (errno.EWOULDBLOCK, errno.EAGAIN):
                return os.pread(fd, 32, 0).decode(errors="replace").strip() or "unknown"
            raise
        fcntl.flock(fd, fcntl.LOCK_UN)
        return None
    finally:
        os.close(fd)


def request_fresh_review(profile):
    """Revoke only a prior allow for this unsigned lab on explicit refresh.

    Replacing an unsigned build with the old allow in place puts it in the
    engine's Changed state. Its only action is uninstall, which erases boards.
    No grant is made here. The user reviews the new build in Zeron.
    """
    path = profile / "plugins" / ".state.json"
    if not path.exists():
        return
    if path.is_symlink() or path.parent.is_symlink() or not path.is_file():
        raise LabError("Expected local lab plugin state.")

    def unique(pairs):
        if len(dict(pairs)) != len(pairs):
            raise LabError("Ambiguous lab plugin state.")
        return dict(pairs)

    data = json.loads(path.read_bytes(), object_pairs_hook=unique)
    decisions = data.get("decisions", {})
    old = decisions.get(PLUGIN_ID, {})
    if old.get("allowed") is not True or old.get("off") or old.get("author_key") is not None:
        return
    del decisions[PLUGIN_ID]
    with tempfile.NamedTemporaryFile(dir=profile, delete=False) as f:
        f.write(json.dumps(data, ensure_ascii=False, allow_nan=False).encode())
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, path)
    say("Review the refreshed Design Lab in Zeron to allow this build.")


def install_plugin(src, profile, refresh=False):
    """On --refresh, keep the old plugin outside the watched folder and
    require fresh review. Never uninstall the plugin or delete its storage."""
    dest = profile / "plugins" / PLUGIN_ID
    exists = dest.exists() or dest.is_symlink()
    if exists and not refresh:
        return "current" if tree_digest(dest) == tree_digest(src) else "stale"
    stamp = time.strftime("%Y%m%d-%H%M%S") + f"-{time.time_ns() % 1_000_000_000:09d}"
    staging = profile / f".design-lab-staging-{os.getpid()}"
    shutil.rmtree(staging, ignore_errors=True)
    shutil.copytree(src, staging, symlinks=True)
    if exists:
        backups = profile / "plugin-backups"
        backups.mkdir(mode=0o700, exist_ok=True)
        os.rename(dest, backups / f"{PLUGIN_ID}-{stamp}")
    os.rename(staging, dest)
    if refresh:
        request_fresh_review(profile)
    return "refreshed" if exists else "installed"


# Environment and ports


def free_port(taken=()):
    for _ in range(64):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        if port not in RESERVED_PORTS and port not in taken and not port_open(port):
            return port
    raise LabError("Could not find a free loopback port.")


def port_open(port, timeout=0.2):
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=timeout):
            return True
    except OSError:
        return False


def lab_env(base, profile, bins, ipc_port, callback_port):
    """The environment every child gets: engine, window, worker and, through the engine,
    agents and their `zeron` CLI. Inherited ZERON_* settings (a production token, a parent
    chat's IPC port, an engine override) are dropped so nothing reaches another profile."""
    env = {k: v for k, v in base.items() if not k.startswith("ZERON_")}
    bin_dir = str(bins["zeron"].parent)
    env["PATH"] = bin_dir + os.pathsep + base["PATH"] if base.get("PATH") else bin_dir
    env.update(
        ZERON_DATA_DIR=str(profile),
        ZERON_IPC_PORT=str(ipc_port),
        ZERON_IPC_TOKEN_FILE=str(profile / "ipc-token"),
        ZERON_CALLBACK_PORT=str(callback_port),
        ZERON_EDGE_URL=LOOPBACK_EDGE,
        ZERON_BIN=str(bins["zeron"]),
        ZERON_ZGX_UI=str(UI_DIR or BUILD / "ui"),
        ZERON_DESIGN_LAB_WINDOWS="1",
        ZERON_ZGX_ENGINE_PORT=str(ipc_port),
        ZERON_ZGX_ENGINE_DATA=str(profile),
        ZERON_ZGX_ENGINE_SPAWN="0",
        ZERON_ZGX_NO_BROWSER="1",
        ZERON_DISABLE_ERROR_REPORTING="1",
    )
    return env


# Children


def spawn(argv, env, cwd, **kw):
    # Each child leads its own process group: Ctrl-C reaches only this launcher, which then
    # stops the children in order, and a group kill also ends whatever a child started.
    return subprocess.Popen([str(a) for a in argv], env=env, cwd=str(cwd), start_new_session=True, **kw)


def alive(proc):
    return proc is not None and proc.poll() is None


def killpg(pgid, sig):
    try:
        os.killpg(pgid, sig)
    except (ProcessLookupError, PermissionError):
        pass


def stop(proc, timeout=8.0, group=False):
    """Stop a child started by spawn(). With group, also its descendants."""
    if proc is None:
        return
    if proc.poll() is None:
        if group:
            killpg(proc.pid, signal.SIGTERM)
        else:
            proc.terminate()
        try:
            proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            killpg(proc.pid, signal.SIGKILL)
            proc.wait()
    if group:
        # Descendants can outlive the leader (render jobs, the renderer CLI).
        killpg(proc.pid, signal.SIGTERM)
        time.sleep(0.2)
        killpg(proc.pid, signal.SIGKILL)


def start_engine(engine, make_env, profile):
    """Start the engine and wait until its IPC port answers. Retries with fresh ports when
    the engine exits early while no other engine holds the profile (a port lost in a race).
    make_env(ipc_port, callback_port) builds the environment. Returns (process, env)."""
    for _ in range(PORT_ATTEMPTS):
        port = free_port()
        env = make_env(port, free_port({port}))
        proc = spawn([engine], env, ROOT)
        deadline = time.monotonic() + ENGINE_START_SECONDS
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                break
            if port_open(port):
                time.sleep(0.5)  # still ours, not a foreign listener it lost the port to
                if alive(proc):
                    return proc, env
                break
            time.sleep(0.15)
        else:
            stop(proc)
            raise LabError("The lab engine did not open its port in time.")
        code = proc.poll()
        stop(proc)
        holder = engine_holder(profile)
        if holder:
            raise LabError(f"Another engine (pid {holder}) is already using {profile}.")
        say(f"engine exited ({code}) on port {port}; retrying with new ports")
    raise LabError("The lab engine exited at startup. Check its output above.")


def plugin_status(listing, plugin=PLUGIN_ID):
    """Status from `zeron plugin list`: '<id> <version>  by <author>  <status>[  (...)]'."""
    for line in listing.splitlines():
        if line.startswith(plugin + " "):
            parts = line.split("  ")
            return parts[2].strip() if len(parts) >= 3 else None
    return None


def query_status(zeron, env):
    try:
        out = subprocess.run([str(zeron), "plugin", "list"], env=env, capture_output=True,
                             text=True, timeout=15, stdin=subprocess.DEVNULL, check=False)
    except (subprocess.TimeoutExpired, OSError):
        return None
    return plugin_status(out.stdout) if out.returncode == 0 else None


class Worker:
    """The optional shader worker: runs only while Design Lab is allowed and on."""

    def __init__(self, node, script, env):
        self.node, self.script, self.env = node, script, env
        self.proc = None
        self.started = 0.0
        self.backoff = POLL_SECONDS
        self.next_start = 0.0

    def update(self, status, now=None):
        """status None means the list could not be read: keep the worker as it is."""
        now = time.monotonic() if now is None else now
        if self.proc is not None and self.proc.poll() is not None:
            code = self.proc.returncode
            stop(self.proc, group=True)
            self.proc = None
            lived = now - self.started
            self.backoff = POLL_SECONDS if lived > 60 else min(self.backoff * 2, 60)
            self.next_start = now + self.backoff
            say(f"shader worker exited ({code}); next try in {self.backoff}s")
        if status is None:
            return
        if status != "on":
            if self.proc is not None:
                say("Design Lab is not on; stopping the shader worker")
                stop(self.proc, group=True)
                self.proc = None
            return
        if self.proc is None and now >= self.next_start:
            self.proc = spawn([self.node, self.script], self.env, HERE, stdin=subprocess.DEVNULL)
            self.started = now
            say("shader worker started")

    def close(self):
        stop(self.proc, group=True)
        self.proc = None


STATUS_HINTS = {
    "pending": "Allow Design Lab in Settings → Plugins to use it and start the shader worker.",
    "changed since you allowed it":
        "Design Lab changed since it was allowed. Review and allow it again in Settings → Plugins.",
    "on": "Design Lab is on.",
}


def require_isolation_in_experiment(profile=None):
    """This copy of run.py belongs to the Pen parity experiment branch: an engine or window starts
    only inside the isolated runner's sandbox (design-lab/parity/isolate.py), wherever the tree
    sits (moved, archived, unpacked elsewhere) and whatever the environment says. Without the
    checks module it refuses. The person's own Design Lab checkout has its own run.py."""
    checks = HERE / "parity" / "isolation_checks.py"
    if not checks.is_file() or checks.is_symlink():
        raise LabError(f"this is a parity experiment tree and {checks} is missing: refusing to start an engine")
    try:
        import importlib.util
        spec = importlib.util.spec_from_file_location("isolation_checks", checks)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        mod.require(profile)
    except RuntimeError as e:
        raise LabError(f"this is a parity experiment checkout: {e}")
    except Exception as e:  # an unreadable or broken checks module: refuse, never skip
        raise LabError(f"this is a parity experiment checkout and its isolation checks failed to load: {e}")


def run(args):
    profile = resolve_profile(args.profile)
    if not args.check:  # first, before any other check or write
        require_isolation_in_experiment(profile)
    bins = check_binaries(resolve_bin_dir(args.bin))
    src = check_plugin_source(BUILD / PLUGIN_ID)
    node = os.environ.get("DESIGN_LAB_NODE") or shutil.which("node")
    script = HERE / "shaders" / "worker.cjs"
    worker_ok = not args.no_worker and node and script.is_file()

    if args.check:
        dest = profile / "plugins" / PLUGIN_ID
        state = "missing" if not dest.exists() else (
            "current" if tree_digest(dest) == tree_digest(src) else "differs from the build")
        holder = engine_holder(profile) if profile.exists() else None
        print(f"profile  {profile}\nbinaries {bins['zeron'].parent}\nplugin   {state}\n"
              f"engine   {'running, pid ' + holder if holder else 'not running'}\n"
              f"edge     {LOOPBACK_EDGE}\nworker   "
              f"{'after permission: ' + str(node) if worker_ok else 'off'}")
        return 0

    ensure_profile(profile)
    lock = acquire_runner_lock(profile)
    try:
        holder = engine_holder(profile)
        if holder:
            raise LabError(f"An engine (pid {holder}) is already using {profile}. Stop it first.")
        state = install_plugin(src, profile, refresh=args.refresh)
        if state == "stale":
            say("the profile's plugin differs from the build; run with --refresh to replace it")
        elif state == "refreshed":
            say("plugin replaced; the previous copy is in", profile / "plugin-backups")
        if not worker_ok and not args.no_worker:
            say("node or shaders/worker.cjs not found; the shader worker stays off")
        base = dict(os.environ)

        def make_env(ipc, callback):
            return lab_env(base, profile, bins, ipc, callback)

        return supervise(bins, make_env, profile, Worker(node, script, None) if worker_ok else None)
    finally:
        os.close(lock)


def supervise(bins, make_env, profile, worker):
    service = window = None
    try:
        service, env = start_engine(bins["zeron-engine"], make_env, profile)
        if worker:
            worker.env = env
        gui_cwd = GUI_CWD or ROOT / "apps/zgx"
        # ZGX persists drafts, panels and plugin UI trust separately from the
        # engine. Scope those files too, without moving model caches or tooling.
        gui_env = dict(env, XDG_DATA_HOME=str(profile / "desktop"))
        # Leave the optional UI design linter available for development.
        gui_env.setdefault("ZGX_DESIGN_LINT", "off")
        window = spawn([bins["zeron-zgx"], "main"], gui_env, gui_cwd if gui_cwd.is_dir() else ROOT)
        say("profile", profile, "port", env["ZERON_IPC_PORT"])
        last = object()
        while alive(window) and alive(service):
            status = query_status(bins["zeron"], env)
            if status != last and status is not None:
                say(STATUS_HINTS.get(status, f"Design Lab is {status}."))
                last = status
            if worker:
                worker.update(status)
            time.sleep(POLL_SECONDS)
        if not alive(service):
            say(f"the lab engine exited ({service.returncode})")
        return 0
    finally:
        # Finish cleanup even if another signal arrives meanwhile.
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, signal.SIG_IGN)
        if worker:
            worker.close()
        stop(window)
        stop(service, timeout=15)


def on_signal(signum, _frame):
    raise SystemExit(128 + signum)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Run this checkout in a separate Zeron profile.")
    parser.add_argument("--refresh", action="store_true",
                        help="replace the profile's plugin copy with the current build")
    parser.add_argument("--profile", help=f"profile folder (default {DEFAULT_PROFILE})")
    parser.add_argument("--bin", help="folder with zeron, zeron-engine, zeron-zgx (default design-lab/build/bin)")
    parser.add_argument("--no-worker", action="store_true", help="never start the shader worker")
    parser.add_argument("--check", action="store_true", help="show the configuration and exit")
    args = parser.parse_args(argv)
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, on_signal)
    try:
        return run(args)
    except LabError as err:
        print("design-lab:", err, file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130


if __name__ == "__main__":
    sys.exit(main())
