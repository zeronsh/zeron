"""Install five upstream Claude keys into this staging gateway from an interactive terminal."""
from getpass import getpass
import json
from pathlib import Path
import subprocess
import sys

gateway = Path(__file__).resolve().parent
if not sys.stdin.isatty():
    raise SystemExit("Run this command in an interactive terminal.")
keys = []
for number in range(1, 6):
    key = getpass(f"Claude API key {number} of 5 (hidden): ").strip()
    if not key.startswith("sk-ant-api") or key in keys:
        raise SystemExit("Enter five distinct Anthropic inference keys. No keys uploaded.")
    keys.append(key)
subprocess.run(
    [str(gateway.parent / "node_modules/.bin/wrangler"), "secret", "put", "UPSTREAM_KEYS"],
    cwd=gateway, input=json.dumps(keys), text=True, check=True,
)
