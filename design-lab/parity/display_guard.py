#!/usr/bin/env python3
"""Run one agent-display command only after confirming the display is yours.

    python3 design-lab/parity/display_guard.py --id ID --name NAME [--profile DIR] -- click 640 400
    python3 design-lab/parity/display_guard.py --id ID --name NAME --profile DIR -- shot out.png
    python3 design-lab/parity/display_guard.py --id ID --name NAME -- stop

Display ids are reused across agents, so before every input, capture or stop it
checks that ID is alive and carries the NAME you gave `agent-display start`,
and with --profile that the only Zeron window on that display is the one
running your profile (no other session's window or approval dialog). Any
doubt exits 3 without running the command. ID/NAME may come from
PARITY_DISPLAY_ID / PARITY_DISPLAY_NAME.
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import launch  # noqa: E402


class NotYours(Exception):
    pass


def confirm(ident, name, profile=None, row=None, procs=None):
    """Raise NotYours unless display ``ident`` is named ``name`` (and, with a profile,
    its Zeron windows all run that profile, at least one of them)."""
    try:
        got, wayland, state = (row or launch.display_row)(ident)
    except launch.run.LabError as e:
        raise NotYours(str(e))
    if got != name:
        raise NotYours(f"{ident} is named {got!r}, not {name!r}")
    if state != "alive":
        raise NotYours(f"{ident} is {state}")
    if profile is None:
        return wayland
    want = os.path.realpath(profile)
    windows = [(pid, env) for pid, exe, env in (launch.zeron_processes() if procs is None else procs)
               if exe == "zeron-zgx" and env.get("WAYLAND_DISPLAY") == wayland]
    if not windows:
        raise NotYours(f"no Zeron window of yours on {ident}")
    for pid, env in windows:
        if os.path.realpath(env.get("ZERON_DATA_DIR", "")) != want:
            raise NotYours(f"window {pid} on {ident} runs profile {env.get('ZERON_DATA_DIR')!r}, not {want}")
    return wayland


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--id", default=os.environ.get("PARITY_DISPLAY_ID"))
    p.add_argument("--name", default=os.environ.get("PARITY_DISPLAY_NAME"))
    p.add_argument("--profile", help="your launcher profile: the window on the display must run it")
    p.add_argument("command", nargs=argparse.REMAINDER)
    a = p.parse_args(argv)
    cmd = a.command[1:] if a.command[:1] == ["--"] else a.command
    if not a.id or not a.name or not cmd:
        p.error("give --id, --name and the agent-display command after --")
    try:
        confirm(a.id, a.name, a.profile if cmd[0] != "stop" else None)
    except NotYours as e:
        print(f"display_guard: {e}; not running `{' '.join(cmd)}`", file=sys.stderr)
        return 3
    return subprocess.run(["agent-display", cmd[0], a.id, *cmd[1:]]).returncode


if __name__ == "__main__":
    sys.exit(main())
