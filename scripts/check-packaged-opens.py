#!/usr/bin/env python3
"""Fails if a packaged Zeron doesn't open its first window, or opens one from
a bundle of bytecode whose zgx.json was changed after the build; or, of one
whose interface is source (what Zeron packages), fails to open with a zgx.json
that can't be used.

  check-packaged-opens.py <folder with the package's `zeron`> [--macos-app]

Nothing of the person's is used or shown: a copy of the package without its
engine (so none is started), a home and data folder thrown away after, an IPC
port nothing serves (never Zeron's own), proxies that go nowhere, and no
screen: an Xvfb of its own on Linux, zgx's offscreen windows on macOS. On
Linux its session bus is its own too, one that starts no services (the
desktop's portals, which would outlive the run). Each run is its own process
group, ended with it.
"""

import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

OPENED = "first frame presented"
MARK = re.compile(r"profile mark .* ms: (.+)$")
ENGINES = ("zeron-engine", "Zeron Engine")
OUR_PORTS = {27654, 27655, 27871}
WAIT = 90
BUS = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={path}</listen>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
"""


def free_port():
    while True:
        with socket.socket() as found:
            found.bind(("127.0.0.1", 0))
            port = found.getsockname()[1]
        if port not in OUR_PORTS:
            return port


def bus(run):
    """A session bus of its own in `run`, and its address."""
    path, config = os.path.join(run, "bus"), os.path.join(run, "bus.conf")
    with open(config, "w") as file:
        file.write(BUS.format(path=path))
    daemon = subprocess.Popen(
        ["dbus-daemon", f"--config-file={config}", "--nofork", "--nopidfile"],
        env={"PATH": "/usr/bin:/bin"}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True,
    )
    ended = time.monotonic() + 10
    while not os.path.exists(path):
        if daemon.poll() is not None or time.monotonic() > ended:
            end(daemon)
            sys.exit("its own session bus (dbus-daemon) didn't start")
        time.sleep(0.05)
    return daemon, f"unix:path={path}"


def end(process):
    """Ends `process` and all it started."""
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    process.wait()


class Running:
    """`binary` running in `home` (one made for it, by default)."""

    def __init__(self, binary, work, display, home=None):
        home = home or tempfile.mkdtemp(prefix="home-", dir=work)
        run = tempfile.mkdtemp(prefix="run-", dir=work)
        os.chmod(run, 0o700)
        nowhere = "http://127.0.0.1:9"
        env = {
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
            "HOME": home,
            "ZERON_DATA_DIR": os.path.join(home, "data"),
            "ZERON_IPC_PORT": str(free_port()),
            "XDG_RUNTIME_DIR": run,
            "TMPDIR": run,
            "ZGX_PROFILE": "1",
            "HTTP_PROXY": nowhere,
            "HTTPS_PROXY": nowhere,
            "ALL_PROXY": nowhere,
        }
        self.daemon = None
        if display:
            env["DISPLAY"] = display
            self.daemon, env["DBUS_SESSION_BUS_ADDRESS"] = bus(run)
        else:
            env["ZGX_OFFSCREEN"] = "1"
        os.makedirs(env["ZERON_DATA_DIR"], exist_ok=True)
        self.log = os.path.join(run, "said.log")
        with open(self.log, "wb") as said:
            self.process = subprocess.Popen([binary], env=env, stdin=subprocess.DEVNULL, stdout=said, stderr=said, start_new_session=True)

    def said(self):
        with open(self.log, errors="replace") as said:
            return said.read()

    def alive(self):
        return self.process.poll() is None

    def waits_for_a_frame(self):
        """Whether it presents a first frame, within WAIT."""
        ended = time.monotonic() + WAIT
        while True:
            alive = self.alive()
            if any((found := MARK.search(line)) and found.group(1).strip() == OPENED for line in self.said().splitlines()):
                return True
            if not alive or time.monotonic() > ended:
                return False
            time.sleep(0.2)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        end(self.process)
        if self.daemon:
            end(self.daemon)


def opened(binary, work, display):
    """Whether `binary` presents a first frame, and what it said."""
    with Running(binary, work, display) as app:
        ok = app.waits_for_a_frame()
        return ok, app.said()


def screen():
    """An Xvfb of its own, and its display."""
    read, write = os.pipe()
    process = subprocess.Popen(
        ["Xvfb", "-displayfd", str(write), "-screen", "0", "1600x1000x24", "-nolisten", "tcp"],
        pass_fds=[write], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True,
    )
    os.close(write)
    with os.fdopen(read) as told:
        return process, ":" + told.readline().strip()


def copied(package, work, macos):
    """A copy of `package` without its engine, its binary, and the folder a
    bundle's manifest is in."""
    copy = os.path.join(work, "package")
    shutil.copytree(package, copy, symlinks=True, ignore=shutil.ignore_patterns(*ENGINES))
    binary = os.path.join(copy, "MacOS/zeron" if macos else "zeron")
    if macos:
        subprocess.run(["codesign", "--force", "--sign", "-", binary], check=True, capture_output=True)
    return copy, binary, os.path.join(copy, "Resources") if macos else copy


def main() -> int:
    macos = "--macos-app" in sys.argv
    package = [arg for arg in sys.argv[1:] if not arg.startswith("--")][0]
    work = tempfile.mkdtemp(prefix="zeron-opens-")
    its_screen = display = None
    try:
        _, binary, root = copied(package, work, macos)
        if not macos:
            its_screen, display = screen()
        ok, said = opened(binary, work, display)
        if not ok:
            print(f"{package} didn't open its first window:\n{said[-3000:]}", file=sys.stderr)
            return 1
        print(f"{package}: opened its first window")
        if not os.path.exists(os.path.join(root, "manifest.json")):
            return 0
        with open(os.path.join(root, "manifest.json")) as file:
            source = json.load(file)["ui"].get("source") is True
        if source:
            # Its folder's zgx.json is as any folder's: unusable, Zeron's own
            # windows open, and it says why.
            path = os.path.join(root, "ui", "zgx.json")
            with open(path) as file:
                whole = file.read()
            for what, text in (("cut short", whole[: len(whole) // 2]), ("missing", None)):
                if text is None:
                    os.remove(path)
                else:
                    with open(path, "w") as file:
                        file.write(text)
                ok, said = opened(binary, work, display)
                if not ok or "they open as Zeron builds them" not in said:
                    print(f"{package}: didn't open, or said nothing, with its zgx.json {what}:\n{said[-3000:]}", file=sys.stderr)
                    return 1
                print(f"{package}: opens Zeron's own windows with its zgx.json {what}")
            return 0
        # A bundle: its windows are its checked files', or it doesn't open.
        with open(os.path.join(root, "ui", "zgx.json"), "a") as config:
            config.write("\n")
        ok, said = opened(binary, work, display)
        if ok or "isn't the file its bundle's manifest names" not in said:
            print(f"{package}: opened, or said nothing, with its zgx.json changed since the build:\n{said[-3000:]}", file=sys.stderr)
            return 1
        print(f"{package}: refuses a zgx.json changed since the build")
        return 0
    finally:
        if its_screen:
            end(its_screen)
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
