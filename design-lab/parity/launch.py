#!/usr/bin/env python3
"""Start the Pen parity build in its own throwaway Zeron profile.

    PARITY_DISPLAY_NAME=NAME agent-display run $id --bg -- python3 design-lab/parity/launch.py --profile <swarm>/profiles/<lane>-NAME
    python3 design-lab/parity/launch.py --check           show what would run

Only on your own agent display, and only inside the isolated sandbox
(parity/isolate.py): there is no desktop mode and no unsandboxed path. Headless
engine tests run through isolate.py directly.

It is run.py with safer defaults for the experiment:
- profile  <swarm root>/profiles/<lane>-gui (PARITY_PROFILE or --profile <swarm>/profiles/<lane>-NAME).
  It refuses the normal Lab profile ~/.local/share/zeron-design-lab and every
  Zeron profile run.py already protects, so their plugin approvals stay as they are.
- plugin   design-lab/build/design-lab of this checkout (build.py output).
- binaries design-lab/build/bin of this checkout if built, else the read-only
  baseline binaries (--bin or DESIGN_LAB_BIN to change). They are run, never written.
- ports    any free loopback port: the sandbox has its own network namespace.
- edge     loopback only, error reporting off, no ZERON_* settings inherited.
- private  the display (AGENT_DISPLAY and PARITY_DISPLAY_NAME) must be the caller's own;
  inside the sandbox there is no session bus (no portal file pickers) and xdg-open,
  gio, browsers, zenity/kdialog and file managers are stubs that log and fail.
- window   only on a private agent display verified by isolate.verify_display.
Approve Design Lab once in the new window (Review, then Allow). --reset deletes
only this launcher's own profile, after every check has passed.

Preview mode (--preview PACKAGE --preview-pins PINS) runs Design Lab Preview from its own
verified copies only (parity/preview_assets.py). PINS sits outside every profile and outside
the package, and names the plugin, UI and binary hashes of one revision. After every check the
launcher copies design-lab/, ui/ and bin/ into the run's runner folder (read-only inside the
sandbox), hashes the copies, installs the plugin from that copy and hashes the installed copy.
Inside the sandbox it hashes everything again before run.py starts anything. It refuses --bin,
--plugin, DESIGN_LAB_BIN, --after-start and --reset, and it never falls back to
design-lab/build. While the window runs, the only status read is `zeron plugin list`
(ListPlugins). Each read goes to <profile>/preview-status.jsonl.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
sys.path.insert(0, str(LAB))
sys.path.insert(0, str(HERE))  # isolate, preview_assets: also under python3 -I
import run  # noqa: E402
import preview_assets  # noqa: E402

SWARM = LAB.parent.parent  # <swarm root>/<NN>/design-lab
BASELINE_BIN = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/bin")
NORMAL_LAB = "~/.local/share/zeron-design-lab"
MARK = ".parity-profile"


def default_profile():
    return os.environ.get("PARITY_PROFILE") or str(SWARM / "profiles" / f"{LAB.parent.name}-gui")


def resolve_profile(value, home=None):
    import isolate  # the real home from this checkout's place, also inside the sandbox (HOME is the profile's)
    home = Path(home or isolate.REAL_HOME)
    profile = run.resolve_profile(value or default_profile(), home)
    normal = Path(os.path.realpath(run.expand_home(NORMAL_LAB, home)))
    if profile == normal or normal in profile.parents or profile in normal.parents:
        raise run.LabError(f"{profile} overlaps the normal Design Lab profile {normal}. Choose another --profile.")
    return profile


def resolve_bin(value):
    if value or os.environ.get("DESIGN_LAB_BIN"):
        return run.resolve_bin_dir(value)
    own = run.BUILD / "bin"
    return own if (own / "zeron-zgx").is_file() else BASELINE_BIN


def agent_port(taken=()):
    tool = shutil.which("agent-display")
    if tool:
        for _ in range(8):
            try:
                out = subprocess.run([tool, "port"], capture_output=True, text=True, timeout=5).stdout.strip()
                port = int(out)
            except (ValueError, OSError, subprocess.TimeoutExpired):
                break
            if port not in run.RESERVED_PORTS and port not in taken and not run.port_open(port):
                return port
    return ORIGINAL_FREE_PORT(taken)


ORIGINAL_FREE_PORT = run.free_port


def reset_profile(profile):
    """Delete only a profile this launcher created (it carries MARK), and the runner's state
    folder for it. Called only after isolate.check_profile_path and every other check passed;
    shutil.rmtree never follows links."""
    import isolate
    state = isolate.state_dir(profile)
    if profile.exists() or profile.is_symlink():
        if profile.is_symlink() or not (profile / MARK).is_file() or (profile / MARK).is_symlink():
            raise run.LabError(f"{profile} was not made by the parity launcher; not deleting it.")
        if run.engine_holder(profile):
            raise run.LabError(f"An engine is still using {profile}.")
        shutil.rmtree(profile)
    if os.path.lexists(state):
        if os.path.islink(state):
            raise run.LabError(f"{state} is a link; not deleting it.")
        shutil.rmtree(state)


# ── inside the sandbox: nothing reaches the person's session ───────────────
# A file picker through xdg-desktop-portal, a URL or folder handed to
# xdg-open, or an accessibility bus could surface on their screen. Inside the
# sandbox there is no session bus at all (DBUS_SESSION_BUS_ADDRESS=disabled:)
# and the external handlers below only log and fail. display_row and
# zeron_processes serve display_guard.py (input to an agent display).

HANDLERS = ("xdg-open", "gio", "gvfs-open", "kde-open", "kde-open5", "kioclient5", "gnome-open",
            "exo-open", "x-www-browser", "www-browser", "sensible-browser", "firefox", "chromium",
            "chromium-browser", "google-chrome", "brave", "zenity", "kdialog", "yad", "nautilus",
            "dolphin", "thunar", "nemo", "pcmanfm", "notify-send", "systemctl", "busctl", "dbus-send")


def display_row(ident):
    """(name, wayland, state) of an agent display from `agent-display list`."""
    tool = shutil.which("agent-display")
    if not tool:
        raise run.LabError("agent-display is not installed; cannot confirm the private display.")
    out = subprocess.run([tool, "list"], capture_output=True, text=True, timeout=10).stdout
    for line in out.splitlines()[1:]:
        cols = line.split()
        if cols and cols[0] == ident:
            # ID NAME... SIZE AGE WAYLAND X11 STATE (a name may hold spaces)
            return " ".join(cols[1:-5]), cols[-3], cols[-1]
    raise run.LabError(f"agent display {ident} is not listed; start your own with agent-display start NAME.")


def proc_env(pid):
    try:
        raw = Path(f"/proc/{pid}/environ").read_bytes()
    except OSError:
        return {}
    return dict(kv.split("=", 1) for kv in raw.decode(errors="replace").split("\0") if "=" in kv)


def zeron_processes():
    for d in Path("/proc").iterdir():
        if not d.name.isdigit():
            continue
        try:
            exe = os.path.basename(os.readlink(d / "exe"))
        except OSError:
            continue
        if exe in ("zeron-zgx", "zeron-engine"):
            yield int(d.name), exe, proc_env(d.name)


def private_env(profile):
    """Settings the engine, window and their children get inside the sandbox, planned before
    the gate (isolate.command env_extra) so the gate and every require() see the final
    environment. No session bus at all (nothing autolaunches one); external openers are the
    runner's stubs (isolate STUBBED covers HANDLERS), BROWSER included."""
    import isolate
    return {
        "DBUS_SESSION_BUS_ADDRESS": "disabled:",
        "BROWSER": str(isolate.state_dir(profile) / "no-agents" / "xdg-open"),
        "GTK_USE_PORTAL": "0",
        "NO_AT_BRIDGE": "1",
        "GTK_A11Y": "none",
        "GIO_USE_VFS": "local",
        "GVFS_REMOTE_VOLUME_MONITOR_IGNORE": "1",
        "PARITY_PRIVATE": "1",
    }


# Fixed post-start checks: a name maps to a script in this checkout (read-only inside the sandbox).
# No caller-supplied path or command. The script runs once, inside the same sandbox, with the
# planned environment and the exact profile; it never approves anything and refuses itself
# unless Design Lab is already allowed in that profile (a fresh profile stays blocked).
AFTER_START = {"compositor-host": "tests/compositor_host.py"}
# Every check also pins Design Lab's exact content hash (64 lowercase hex, the trusted local
# build's): the check refuses a missing, different or changed plugin. Required with --after-start.
HASH_RE = re.compile(r"[0-9a-f]{64}")


def pinned_hash(value):
    if not isinstance(value, str) or not HASH_RE.fullmatch(value):
        raise run.LabError("--after-start needs --expect-hash: Design Lab's exact content hash from the trusted "
                           "local build (64 lowercase hex)")
    return value


def after_start_argv(name, profile, want_hash):
    if name not in AFTER_START:
        raise run.LabError(f"unknown --after-start {name!r} (known: {', '.join(sorted(AFTER_START))})")
    return ["/usr/bin/python3", "-I", "-B", str(LAB / AFTER_START[name]), "--profile", str(profile),
            "--expect-hash", pinned_hash(want_hash)]


def engine_ready(profile):
    return bool(run.engine_holder(profile)) and (profile / "ipc-token").is_file()


def run_after_start(name, profile, want_hash, ready=None, timeout=600, popen=None, sleep=None):
    """Wait until the engine holds the profile and its token exists, then run the named check once.
    The exit status goes to <profile>/after-start-<name>.status and its output to .log."""
    import time
    ready = ready or engine_ready
    popen = popen or subprocess.Popen
    sleep = sleep or time.sleep
    argv = after_start_argv(name, profile, want_hash)
    status = profile / f"after-start-{name}.status"
    waited = 0.0
    while not ready(profile):
        if waited >= timeout:
            status.write_text("not-ready\n")
            return None
        sleep(1.0)
        waited += 1.0
    with open(profile / f"after-start-{name}.log", "wb") as log:
        proc = popen(argv, env=dict(os.environ), stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                     close_fds=True, cwd=str(profile))
        code = proc.wait()
    status.write_text(f"{code}\n")
    return code


PLUGIN_SRC = None  # --plugin overrides design-lab/build/design-lab
PREVIEW = None  # --preview: (package folder, pins)
PREVIEW_DIR = "preview"  # in isolate.state_dir(profile): the verified copies, read-only in the sandbox
PREVIEW_PINS = "preview-pins.json"  # beside it: the pins the copies were checked against
PREVIEW_STATUS = "preview-status.jsonl"  # in the profile: every status read while the window runs


def preview_args(a):
    """--preview with --preview-pins, and nothing that names another source or reuses a profile."""
    if not (a.preview or a.preview_pins):
        return None
    if not (a.preview and a.preview_pins):
        raise run.LabError("--preview and --preview-pins go together")
    clash = [flag for flag, on in (("--bin", a.bin), ("--plugin", a.plugin), ("--after-start", a.after_start),
                                   ("--reset", a.reset), ("--inside", a.inside)) if on]
    if os.environ.get("DESIGN_LAB_BIN"):
        clash.append("DESIGN_LAB_BIN")
    if clash:
        raise run.LabError(f"--preview runs only its verified copies: drop {', '.join(clash)}")
    import isolate
    package = Path(os.path.normpath(os.path.abspath(a.preview)))
    pins = preview_assets.load_pins(a.preview_pins, avoid=(str(package), str(isolate.profiles_root())))
    return package, pins


# The one healthy pending row, whole, for a fresh profile: the copied build is unsigned and the
# profile owns nothing, so the engine lists it as Author::Unknown (scan.rs signature_author:
# Unsigned; mod.rs build_user_entry gives You only for an id in state.own), which the CLI's
# author() prints as "someone unknown". The launcher never creates ownership, so "by you" means
# the profile is not fresh. Status pending, one asks-for clause in the engine's sorted order
# (status.rs: a BTreeSet), and nothing after it (line() appends "  ({error})" on an error).
PENDING_ROW = re.compile(r"design-lab [0-9A-Za-z.+-]+  by someone unknown  pending  \(asks for "
                         r"([a-z][a-z0-9_.-]*(?:, [a-z][a-z0-9_.-]*)*)\)")


def preview_row(listing, plugin=None):
    """Design Lab's row in `zeron plugin list`: '<id> <version>  by <author>  <status>[  (asks for a, b)]
    [  (<error>)]' (apps/zeron/src/plugin_cli.rs line()). The listing has no hash field. exact: the
    row is the healthy pending shape as a whole (PENDING_ROW), with no duplicate in its one ask."""
    plugin = plugin or run.PLUGIN_ID
    rows = [line for line in (listing or "").splitlines() if line.startswith(plugin + " ")]
    if len(rows) != 1:
        return {"rows": len(rows)}
    line = rows[0]
    parts = line.split("  ")
    m = PENDING_ROW.fullmatch(line)
    ask = m.group(1).split(", ") if m else []
    exact = bool(m) and len(set(ask)) == len(ask) and ask == sorted(ask)
    return {"rows": 1, "status": parts[2].strip() if len(parts) >= 3 else None, "ask": sorted(ask),
            "exact": exact}


def preview_status(profile, pins):
    """run.query_status for preview mode: the same list-only read (ListPlugins through the
    profile's own `zeron plugin list`), also written to the profile as evidence. pending_ok
    means: one row, status pending, and the ask is exactly the pinned set."""
    log = Path(profile) / PREVIEW_STATUS
    want = sorted(pins["ask"])

    def query(zeron, env):
        try:
            out = subprocess.run([str(zeron), "plugin", "list"], env=env, capture_output=True, text=True,
                                 timeout=15, stdin=subprocess.DEVNULL, check=False)
            row = preview_row(out.stdout) if out.returncode == 0 else {"rows": None, "rc": out.returncode}
        except (subprocess.TimeoutExpired, OSError) as e:
            row = {"rows": None, "error": type(e).__name__}
        row.update(t=round(time.time(), 3), revision=pins["revision"],
                   pending_ok=(row.get("rows") == 1 and row.get("exact") is True and row.get("status") == "pending"
                               and row.get("ask") == want))
        fd = os.open(log, os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, "a") as f:
            f.write(json.dumps(row, sort_keys=True) + "\n")
        return row.get("status") if row.get("rows") == 1 else None
    return query


def preview_stage(profile, preview):
    """After every check: the verified copies in the runner folder, the plugin installed from
    that copy and hashed again. Returns the copies' bin folder."""
    import isolate
    package, pins = preview
    state = isolate.state_dir(profile)
    staged = state / PREVIEW_DIR
    preview_assets.stage(str(package), str(staged), pins)
    isolate._write_new(state / PREVIEW_PINS, json.dumps(pins, sort_keys=True), 0o400)
    if run.engine_holder(profile):
        raise preview_assets.Refused(f"an engine is already using {profile}")
    preview_assets.install(staged / "design-lab", profile / "plugins" / run.PLUGIN_ID)
    preview_assets.verify_installed(profile / "plugins" / run.PLUGIN_ID, pins)
    run.say("preview", pins["revision"], "verified copies in", staged)
    return staged / "bin"


def preview_inside(profile, bins):
    """Inside the sandbox, before run.py: the copies and the installed plugin hashed again
    against the runner's pins. Then run.py uses only them."""
    import isolate
    state = isolate.state_dir(profile)
    staged = state / PREVIEW_DIR
    if Path(bins) != staged / "bin":
        raise run.LabError(f"--inside refused: preview binaries must be {staged / 'bin'}, not {bins}")
    pins = preview_assets.load_pins(str(state / PREVIEW_PINS))
    preview_assets.verify_copy(str(staged), pins)
    preview_assets.verify_installed(profile / "plugins" / run.PLUGIN_ID, pins)
    run.UI_DIR = staged / "ui"
    run.GUI_CWD = staged
    run.check_plugin_source = lambda _src: staged / "design-lab"
    run.query_status = preview_status(profile, pins)
    run.say("preview", pins["revision"], "copies verified again inside the sandbox")
    return staged / "bin"


def sync_plugin(profile):
    """Load the current build when it differs from the profile's copy. A changed
    build needs a fresh approval (run.py revokes only this profile's old allow).
    Keeps one backup so the disposable profile does not grow with every build."""
    src = run.check_plugin_source(run.BUILD / run.PLUGIN_ID)
    if run.engine_holder(profile):
        raise run.LabError(f"An engine is already using {profile}. Close that window first.")
    dest = profile / "plugins" / run.PLUGIN_ID
    if dest.exists() and run.tree_digest(dest) == run.tree_digest(src):
        return "current"
    state = run.install_plugin(src, profile, refresh=True)
    backups = sorted((profile / "plugin-backups").glob(run.PLUGIN_ID + "-*")) if (profile / "plugin-backups").is_dir() else []
    for old in backups[:-1]:
        shutil.rmtree(old)
    run.say("plugin", state, "from", src)
    return state


def main(argv=None):
    p = argparse.ArgumentParser(description="Start the parity build in an isolated Zeron profile.")
    p.add_argument("--profile", help="profile folder (default: <swarm root>/profiles/<branch folder>)")
    p.add_argument("--bin", help="folder with zeron, zeron-engine and zeron-zgx")
    p.add_argument("--plugin", type=Path,
                   help="assembled plugin folder, e.g. a loader --out/design-lab (default: design-lab/build/design-lab)")
    p.add_argument("--reset", action="store_true", help="start from an empty profile (only one this launcher made)")
    p.add_argument("--no-worker", action="store_true", help="never start the shader worker")
    p.add_argument("--check", action="store_true", help="show the configuration and exit")
    p.add_argument("--after-start", choices=sorted(AFTER_START),
                   help="after startup, run this fixed check once inside the same sandbox (no approval)")
    p.add_argument("--expect-hash", help="with --after-start: Design Lab's exact content hash (trusted local build)")
    p.add_argument("--preview", help="Design Lab Preview package folder (design-lab/, ui/, bin/)")
    p.add_argument("--preview-pins", help="with --preview: the pins file (outside every profile and the package)")
    p.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)  # set by the sandboxed re-run
    p.add_argument("--preview-staged", action="store_true", help=argparse.SUPPRESS)  # preview, inside
    a = p.parse_args(argv)
    # SIGTERM/SIGHUP unwind through run.run's cleanup, which stops the window and
    # engine it started (else they outlive a killed launcher and hold the profile).
    for sig in (run.signal.SIGTERM, run.signal.SIGHUP):
        run.signal.signal(sig, run.on_signal)
    global PLUGIN_SRC, PREVIEW
    try:
        if a.after_start:
            pinned_hash(a.expect_hash)  # before anything is checked, claimed or written
        if a.preview_staged and not a.inside:
            raise run.LabError("--preview-staged is set only by the sandboxed re-run")
        PREVIEW = preview_args(a)  # before anything is checked, claimed or written
        if PREVIEW and a.check:
            got = preview_assets.verify_source(str(PREVIEW[0]), PREVIEW[1])
            print(f"preview  {PREVIEW[1]['revision']} at {PREVIEW[0]}: plugin, ui and bin match the pins "
                  f"(read in place, nothing copied)\nplugin   {got['plugin']}\nui       {got['ui']}")
            return 0
        if a.plugin:
            PLUGIN_SRC = a.plugin.resolve()
            check = run.check_plugin_source
            check(PLUGIN_SRC)
            run.check_plugin_source = lambda src: check(PLUGIN_SRC)
        profile = resolve_profile(a.profile)
        bins = None if PREVIEW else resolve_bin(a.bin)  # preview: only the verified copies, made later
        on_agent = bool(os.environ.get("AGENT_DISPLAY"))
        if a.check:
            print(f"display  {'agent ' + os.environ['AGENT_DISPLAY'] if on_agent else 'refused: no AGENT_DISPLAY'}")
            return run.run(argparse.Namespace(profile=str(profile), bin=str(bins), no_worker=a.no_worker,
                                              check=True, refresh=False))
        if a.inside:
            return inside(a, profile, bins)
        if not on_agent:
            raise run.LabError("No AGENT_DISPLAY: the window runs only on your own agent display, inside the "
                               "isolated sandbox (`agent-display run ID -- ...`). Headless tests: parity/isolate.py.")
        return sandboxed(a, profile, bins)
    except (run.LabError, preview_assets.Refused) as err:
        print("parity-launch:", err, file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130


def sandboxed(a, profile, bins):
    """On the caller's own agent display: every check first (profile place, binds, display
    ownership, bubblewrap), only then --reset, a fresh claimed profile, the plugin, and the
    engine and window in ONE isolated sandbox (parity/isolate.py)."""
    import isolate
    if PREVIEW:  # the copies live in the runner folder, bound read-only by isolate.command
        ro = {str(LAB.parent)}
    else:
        src = PLUGIN_SRC or (run.BUILD / run.PLUGIN_ID)
        ro = {str(LAB.parent), os.path.realpath(src), os.path.realpath(bins)}
        for tool in ("zeron", "zeron-engine", "zeron-zgx"):
            ro.add(os.path.dirname(os.path.realpath(bins / tool)))
    ro = sorted(r for r in ro if not any(r != o and r.startswith(o + "/") for o in ro))
    try:
        isolate.check_profile_path(profile)
        for r in ro:
            isolate.check_bind(r)
        display = isolate.verify_display(os.environ.get("AGENT_DISPLAY", ""), os.environ.get("PARITY_DISPLAY_NAME", ""))
        if os.environ.get("WAYLAND_DISPLAY") not in (display.wayland, display.socket):
            raise isolate.Unsafe(f"WAYLAND_DISPLAY={os.environ.get('WAYLAND_DISPLAY')} but {display.ident} is "
                                 f"{display.wayland}; run inside `agent-display run {display.ident}`")
        if not os.access(isolate.BWRAP, os.X_OK):
            raise isolate.Unsafe("bubblewrap (bwrap) is not installed")
        if profile.exists() and not a.reset:
            raise isolate.Unsafe(f"{profile} exists: isolated runs start from a fresh profile (pass --reset for "
                                 "one this launcher made, or a new --profile)")
        # all checks passed: from here on only the profile is written
        if getattr(a, "reset", False):
            if PREVIEW:
                raise isolate.Unsafe("--preview runs only on a fresh profile name, never --reset")
            reset_profile(profile)
        isolate.claim_profile(profile)
        run.ensure_profile(profile)
        (profile / MARK).write_text("made by design-lab/parity/launch.py\n")
        if PREVIEW:
            bins = preview_stage(profile, PREVIEW)
        else:
            sync_plugin(profile)
        argv = ["/usr/bin/python3", "-B", str(HERE / "launch.py"), "--inside", "--profile", str(profile),
                "--bin", str(bins), "--no-worker"]
        if PREVIEW:
            argv.append("--preview-staged")
        if getattr(a, "after_start", None):
            argv += ["--after-start", a.after_start, "--expect-hash", pinned_hash(a.expect_hash)]
        if PLUGIN_SRC:
            argv += ["--plugin", str(PLUGIN_SRC)]
        # Wayland only: the verified display's own socket; no X11 socket is bound.
        cmd = isolate.command(profile, argv, ro=ro, display=display,
                              env_extra={"AGENT_DISPLAY": display.ident, "PARITY_DISPLAY_NAME": display.name,
                                         **private_env(profile)},
                              cwd=LAB.parent)
    except (isolate.Unsafe, preview_assets.Refused) as e:
        raise run.LabError(f"isolated run refused: {e}")
    run.say(f"isolated: {display.ident} ({display.name}, {display.wayland}), engine and window in one sandbox")
    proc = subprocess.Popen(cmd, close_fds=True, stdin=subprocess.DEVNULL)  # the gate refuses fds beyond 0-2
    try:
        return proc.wait()
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()


def inside(a, profile, bins):
    """The sandboxed half: the runner's invariants first (not an environment flag), then the
    planned private settings must be in place; nothing here changes the environment, so
    run.py's own require() sees the same planned environment. Then run.py."""
    import isolation_checks
    try:
        isolation_checks.require(profile)
    except RuntimeError as e:
        raise run.LabError(f"--inside refused: {e}")
    missing = {k: v for k, v in private_env(profile).items() if os.environ.get(k) != v}
    if missing:
        raise run.LabError(f"--inside refused: planned private settings missing {sorted(missing)}")
    run.free_port = ORIGINAL_FREE_PORT  # a private network namespace: any free loopback port
    run.say(f"inside the sandbox: HOME {os.environ['HOME']}, no session bus, openers are stubs")
    if getattr(a, "preview_staged", False):
        if getattr(a, "after_start", None):
            raise run.LabError("--inside refused: no --after-start in preview mode")
        try:
            bins = preview_inside(profile, bins)
        except preview_assets.Refused as e:
            raise run.LabError(f"--inside refused: {e}")
    if getattr(a, "after_start", None):
        import threading
        after_start_argv(a.after_start, profile, getattr(a, "expect_hash", None))  # refused before anything starts
        threading.Thread(target=run_after_start, args=(a.after_start, profile, a.expect_hash), daemon=True).start()
    return run.run(argparse.Namespace(profile=str(profile), bin=str(bins), no_worker=True,
                                      check=False, refresh=False))


if __name__ == "__main__":
    sys.exit(main())
