"""Small helpers shared by parity lanes. Import with ``import parity_lib``.

Every helper fails loudly: an anchor that is missing or occurs more than once,
a file that a lane would overwrite, or a tool name that already exists raises,
so a stale anchor is caught at build time instead of shipping a silent no-op.
"""
from contextlib import contextmanager
import json
from pathlib import Path


def patch_text(root, rel, replacements):
    """Like build.patch for any text file. ``rel`` includes the extension."""
    f = Path(root) / rel
    text = f.read_text()
    for before, after in replacements:
        if isinstance(before, tuple):
            start, end = before
            i = text.index(start)
            j = text.index(end, i + len(start))
            before = text[i:j]
        n = text.count(before)
        if n != 1:
            raise ValueError(f"{rel}: anchor found {n} times: {before[:80]!r}")
        text = text.replace(before, after)
    f.write_text(text)


def has(root, rel, needle):
    f = Path(root) / rel
    return f.is_file() and needle in f.read_text()


def add_file(root, rel, text):
    """Create a new file in the plugin. Refuses to replace an existing one."""
    f = Path(root) / rel
    if f.exists():
        raise FileExistsError(f"{rel} already exists in the assembled plugin")
    f.parent.mkdir(parents=True, exist_ok=True)
    f.write_text(text)


@contextmanager
def manifest(root):
    """Edit zeron-plugin.json as a dict; written back only if the block succeeds."""
    f = Path(root) / "zeron-plugin.json"
    m = json.loads(f.read_text())
    yield m
    f.write_text(json.dumps(m, indent=2) + "\n")


def tool(m, name):
    for t in m.get("tools", []):
        if t["name"] == name:
            return t
    return None


def add_tool(root, name, description, properties, required=()):
    """Register an agent tool. ``properties`` maps field -> JSON type or schema dict."""
    with manifest(root) as m:
        if tool(m, name):
            raise ValueError(f"tool {name} already registered")
        props = {k: (v if isinstance(v, dict) else {"type": v}) for k, v in properties.items()}
        m.setdefault("tools", []).append(dict(
            name=name, description=description,
            input=dict(type="object", properties=props, required=list(required))))


def add_permission(root, perm):
    with manifest(root) as m:
        if perm == "network":
            raise ValueError("Design Lab has no network grant")
        if perm not in m["permissions"]:
            m["permissions"].append(perm)
