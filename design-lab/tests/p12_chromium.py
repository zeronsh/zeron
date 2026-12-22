"""How lane 12's pixel tests start Chromium (after lane 20's dom_bridge/launch.cjs).

- The browser binary itself, never a distribution's launcher script: /usr/bin/chromium is often a
  shell wrapper that appends the person's own flags from ~/.config/chromium-flags.conf or
  $CHROMIUM_USER_FLAGS. An override ($P12_CHROMIUM) must be an ELF executable too; a script is
  refused, never followed.
- An allowlisted environment: PATH, a private disposable HOME with its own XDG dirs, LANG, TZ.
  No display sockets, session bus, proxies or anything else from the caller's environment.
- Chromium's sandbox on (no --no-sandbox), a throwaway profile inside that HOME, no extensions,
  first-run, sync, component updates or background networking, and every host name resolving
  to nothing, so a page reaches only its local files.
"""
import os
from pathlib import Path

BINARIES = ["/usr/lib/chromium/chromium", "/usr/lib/chromium-browser/chromium-browser", "/usr/lib64/chromium-browser/chromium-browser"]

OFFLINE_ARGS = [
    "--host-resolver-rules=MAP * ~NOTFOUND",
    "--no-proxy-server",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--disable-extensions",
    "--disable-default-apps",
    "--no-first-run",
    "--no-default-browser-check",
    "--metrics-recording-only",
    "--disable-features=MediaRouter,OptimizationHints,Translate",
]


def is_elf_executable(path) -> bool:
    p = Path(path)
    try:
        if p.is_symlink():
            p = p.resolve(strict=True)
        if not p.is_file() or not os.access(p, os.X_OK):
            return False
        with open(p, "rb") as f:
            return f.read(4) == b"\x7fELF"
    except OSError:
        return False


def chromium_binary(override=None):
    """The Chromium ELF binary, or None. An override that isn't one raises: it is never run."""
    explicit = override or os.environ.get("P12_CHROMIUM")
    if explicit:
        if not is_elf_executable(explicit):
            raise RuntimeError(f"{explicit} is not a Chromium executable (a launcher script or missing); refusing it")
        return str(Path(explicit).resolve())
    for b in BINARIES:
        if is_elf_executable(b):
            return str(Path(b).resolve())
    return None


def private_env(home) -> dict:
    """The whole environment Chromium gets: nothing of the caller's but a fixed PATH."""
    home = Path(home)
    dirs = {"XDG_CONFIG_HOME": home / ".config", "XDG_CACHE_HOME": home / ".cache", "XDG_DATA_HOME": home / ".local/share",
            "XDG_STATE_HOME": home / ".local/state"}
    for d in dirs.values():
        d.mkdir(parents=True, exist_ok=True)
    env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "LANG": "C.UTF-8", "TZ": "UTC"}
    env.update({k: str(v) for k, v in dirs.items()})
    return env


def screenshot_command(binary, home, page_uri, shot, width, height):
    """argv for one headless screenshot of a local page, its profile inside the private HOME."""
    if not str(page_uri).startswith("file://"):
        raise ValueError("pixel tests load local files only")
    return [binary, "--headless=new", "--disable-gpu", f"--user-data-dir={Path(home) / 'profile'}", *OFFLINE_ARGS,
            "--hide-scrollbars", "--force-device-scale-factor=1", f"--window-size={width},{height}", f"--screenshot={shot}",
            str(page_uri)]
