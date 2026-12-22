"""Plugin readiness for the engine e2e harnesses (lane 01): read only, never an approval.

Two routes, chosen on the command line and never mixed in one run:

  launcher   --launcher-only. The harness copies the assembled plugin into a fresh run folder,
             where no one approved it. The run proves the guarded launcher starts the engine and
             that the engine lists that copy as pending, granted nothing and asking exactly what
             its manifest declares: it stops there, before any service or tool call. Any other
             status, grant or ask is refused.
  approved   --data DIR --reviewed-hash HASH. DIR is an engine folder inside the claimed profile
             where the person turned Design Lab on in the window. Nothing is copied or installed
             there. Before the first service or tool call the only plugin call is ListPlugins:
             exactly one design-lab row (no second or look-alike entry, none other on its folder),
             status "on", its content hash equal to HASH, declaring and granted exactly the
             permissions of the reviewed manifest (an inherited wider grant is refused), nothing
             left to ask, no error, its folder inside DIR. Anything else is refused; the same
             check runs again at the end.

Two independent guards besides the isolated runner's (isolation_checks.no_self_approval refuses
any harness whose source names the approval calls):
  - require_go(): real launches wait for DESIGN_LAB_GUARDED_LAUNCH=1 from the coordinator;
  - Gate.guard(rpc): every engine call of the harness goes through it. Only three methods ever
    go out: ListPlugins (no arguments) and, after the readiness check passed on the approved
    route, CallPluginService / CallPluginTool aimed exactly at design-lab. Any other method,
    target or argument shape is refused, before and after readiness; on the launcher route
    only ListPlugins ever goes out. The data folder must be inside the claimed profile and
    hold a real (not linked) design-lab directory.
"""
import os
import re

PLUGIN = "design-lab"
HASH = re.compile(r"[0-9a-f]{64}")  # the engine content hash (scan.rs PluginItem.hash): 64 lowercase hex
USE = ("CallPluginService", "CallPluginTool")
READ = "ListPlugins"
GO = "DESIGN_LAB_GUARDED_LAUNCH"


class Refused(Exception):
    """A run that may not go on: nothing more is started or called."""


def require_go(env=None):
    env = os.environ if env is None else env
    if env.get(GO) != "1":
        raise Refused(f"paused: real engine launches wait for the coordinator ({GO}=1)")


def _strings(v):
    """A list of distinct non-empty strings, else None."""
    if not isinstance(v, list) or not all(isinstance(x, str) and x for x in v) or len(set(v)) != len(v):
        return None
    return v


def _row(listing, plugin, data):
    """The one row for `plugin`, refusing extra or ambiguous entries: a second row with that id,
    an id that differs only in case or spaces, or another row on the same plugin folder."""
    plugins = listing.get("plugins") if isinstance(listing, dict) else None
    if not isinstance(plugins, list):
        return None, ["the listing has no plugins array"]
    if not all(isinstance(p, dict) for p in plugins):
        return None, ["the listing holds an entry that is not an object"]
    rows = [p for p in plugins if p.get("id") == plugin]
    look = [p for p in plugins if p.get("id") != plugin and isinstance(p.get("id"), str)
            and p["id"].strip().casefold() == plugin.casefold()]
    if look:
        return None, [f"ambiguous entries: {sorted(p['id'] for p in look)!r} beside {plugin}"]
    if not rows:
        return None, [f"{plugin} is not listed"]
    if len(rows) > 1:
        return None, [f"{len(rows)} {plugin} rows in the listing: not one pinned plugin"]
    mine = os.path.realpath(os.path.join(str(data), "plugins", plugin))
    same = [p.get("id") for p in plugins if p is not rows[0] and p.get("dir")
            and os.path.realpath(str(p["dir"])) == mine]
    if same:
        return None, [f"other entries {same!r} on {plugin}'s folder"]
    return rows[0], []


def installed_dir(data, plugin=PLUGIN):
    """data/plugins/<plugin>: a real directory, not a link, with no link on the way (else None)."""
    want = os.path.join(os.path.abspath(str(data)), "plugins", plugin)
    if os.path.realpath(want) != os.path.normpath(want) or os.path.islink(want) or not os.path.isdir(want):
        return None
    return want


def _installed(item, data, plugin):
    """The row's folder is exactly the installed directory, spelled as the engine joins it
    (<data>/plugins/<id>): no alias, relative or dotted spelling, link or sibling."""
    want = installed_dir(data, plugin)
    got = item.get("dir")
    return want is not None and isinstance(got, str) and got == want and os.path.realpath(got) == want


def _common(item, data, perms, bad, plugin=PLUGIN):
    if not isinstance(item.get("hash"), str) or not HASH.fullmatch(item["hash"]):
        bad.append("its listed hash is missing or not a full 64-hex content hash")
    want = sorted(set(perms or []))
    if not want:
        bad.append("no pinned permissions to compare with")
    got = _strings(item.get("permissions"))
    if got is None or sorted(got) != want:
        bad.append(f"it declares {item.get('permissions')!r}, not exactly {want}")
    if item.get("error") is not None:
        bad.append("it reports an error")
    if not _installed(item, data, plugin):
        bad.append(f"its folder {item.get('dir')!r} is not exactly the installed {plugin} directory (no link, alias or sibling)")
    return want


def approved_problems(listing, reviewed, data, perms, plugin=PLUGIN):
    """Why the plugin is not on, unchanged and granted exactly what it declares (empty: ready).
    Lane 16's rules, plus: `perms` (the reviewed manifest's permissions) pinned, `allowed` exactly
    that set (an inherited wider grant is refused, so is a narrower one), nothing asked."""
    if not isinstance(reviewed, str) or not HASH.fullmatch(reviewed):
        return ["the reviewed hash is not a full 64-hex content hash"]
    item, bad = _row(listing, plugin, data)
    if item is None:
        return bad
    want = _common(item, data, perms, bad, plugin)
    if item.get("status") != "on":
        bad.append(f"status is {item.get('status')!r}, not on (the person turns it on in the window)")
    if item.get("hash") != reviewed:
        bad.append("its hash differs from the reviewed one")
    allowed = _strings(item.get("allowed"))
    if allowed is None or sorted(allowed) != want:
        extra = sorted(set(allowed or []) - set(want)) if allowed is not None else item.get("allowed")
        bad.append(f"it is granted {item.get('allowed')!r}, not exactly {want}" + (f" (unexpected: {extra})" if extra else ""))
    if item.get("ask") != []:
        bad.append(f"it still asks {item.get('ask')!r}")
    return bad


def launcher_problems(listing, data, perms, plugin=PLUGIN):
    """Why an unapproved copy is not listed as plainly pending (empty: as expected): status
    "pending", nothing granted (no inherited permission), asking exactly what its manifest
    declares, sorted."""
    item, bad = _row(listing, plugin, data)
    if item is None:
        return bad
    want = _common(item, data, perms, bad, plugin)
    if item.get("status") != "pending":
        bad.append(f"status is {item.get('status')!r}, not pending: an unapproved copy must not be on, off, tampered or broken")
    if item.get("allowed") != []:
        bad.append(f"it is granted {item.get('allowed')!r}: an unapproved copy inherits nothing")
    if item.get("ask") != want:
        bad.append(f"it asks {item.get('ask')!r}, not exactly {want} in order")
    return bad


def manifest_asks(plugin_dir):
    """The permissions an assembled plugin's manifest declares (the engine asks for these)."""
    import json
    with open(os.path.join(str(plugin_dir), "zeron-plugin.json"), encoding="utf-8") as f:
        m = json.load(f)
    perms = m.get("permissions") if isinstance(m, dict) else None
    if not isinstance(perms, list) or not all(isinstance(p, str) for p in perms):
        raise Refused("the plugin manifest has no permissions list")
    return sorted(set(perms))


class Gate:
    """The harness's only door to the engine. route: "launcher" or "approved". `claimed` is the
    isolated runner's profile: the data folder and its installed plugin must lie inside it."""

    def __init__(self, route, data, perms, reviewed=None, plugin=PLUGIN, claimed=None):
        if route not in ("launcher", "approved"):
            raise Refused(f"unknown route {route!r}")
        if not claimed:
            raise Refused("no claimed profile to keep the engine data in")
        home = os.path.realpath(str(claimed))
        real = os.path.realpath(str(data))
        if not real.startswith(home.rstrip("/") + "/"):
            raise Refused(f"{data} is not inside the claimed profile {claimed}")
        if installed_dir(data, plugin) is None:
            raise Refused(f"{data} holds no real {plugin} directory (a link or a missing folder is refused)")
        self.route, self.data, self.perms, self.reviewed, self.plugin = route, data, perms, reviewed, plugin
        self.ready = False
        self.calls = []

    def why_not(self, method, params):
        """None when this call may go out, else why not. Only the methods the harnesses need:
        ListPlugins with no arguments, and once the plugin is verified on (approved route only)
        CallPluginService / CallPluginTool aimed exactly at this plugin. Everything else, before
        and after readiness, is refused."""
        if method == READ:
            return None if params == {} else "ListPlugins takes no arguments here"
        if method not in USE:
            return f"{method} is not a call this harness makes (only {READ}, {USE[0]}, {USE[1]})"
        if self.route != "approved":
            return "the launcher check makes no service or tool calls"
        if not self.ready:
            return "the plugin is not verified on"
        if not isinstance(params, dict) or params.get("plugin") != self.plugin or type(params.get("plugin")) is not str:
            return f"{method} must target exactly {self.plugin!r}"
        return None

    def allows(self, method, params=None):
        return self.why_not(method, {} if params is None and method == READ else params) is None

    def guard(self, rpc):
        """Route every call of `rpc` (and its tool/service helpers) through this gate."""
        inner = rpc.call

        async def call(method, params, *args, **kw):
            why = self.why_not(method, params)
            if why:
                raise Refused(f"{method} refused: {why}")
            self.calls.append(method)
            return await inner(method, params, *args, **kw)

        rpc.call = call
        return rpc

    async def admit(self, rpc):
        """The readiness check. Approved route: returns once the plugin is verified on; launcher
        route: verifies the pending listing and raises nothing, but never opens the gate."""
        listing = await rpc.call(READ, {})
        if self.route == "approved":
            bad = approved_problems(listing, self.reviewed, self.data, self.perms, self.plugin)
            if bad:
                raise Refused("plugin not ready: " + "; ".join(bad))
            self.ready = True
            return listing
        bad = launcher_problems(listing, self.data, self.perms, self.plugin)
        if bad:
            raise Refused("launcher check: " + "; ".join(bad))
        return listing

    async def recheck(self, rpc):
        """End of an approved run: the plugin must still be on and unchanged, with no other or
        alias row. A failure closes the gate."""
        if self.route != "approved":
            return []
        bad = approved_problems(await rpc.call(READ, {}), self.reviewed, self.data, self.perms, self.plugin)
        if bad:
            self.ready = False
        return bad


def add_route_args(ap):
    g = ap.add_argument_group("plugin route (exactly one)")
    g.add_argument("--launcher-only", action="store_true",
                   help="copy the unapproved plugin, check the engine lists it pending, stop before any service call")
    g.add_argument("--data", help="approved route: engine folder inside the claimed profile, Design Lab already on there")
    g.add_argument("--reviewed-hash", default="", help="approved route: the content hash the person approved in the window")


def route_of(a):
    """'launcher' or 'approved' from parsed args; Refused when mixed or incomplete."""
    if a.launcher_only and (a.data or a.reviewed_hash):
        raise Refused("--launcher-only tests the launcher with the plugin off: no --data or --reviewed-hash with it")
    if a.launcher_only:
        return "launcher"
    if not a.data or not a.reviewed_hash:
        raise Refused("give --launcher-only, or --data and --reviewed-hash for a plugin the person already turned on")
    if not HASH.fullmatch(a.reviewed_hash):
        raise Refused("--reviewed-hash must be the full 64-hex content hash the person approved")
    return "approved"


def approved_data(isolation_checks, data, claimed, plugin=PLUGIN):
    """The approved route's engine folder, verified inside the claimed profile with the plugin in it."""
    try:
        isolation_checks.require_inside(data, claimed)
    except RuntimeError as e:
        raise Refused(str(e))
    real = os.path.realpath(str(data))
    folder = os.path.join(real, "plugins", plugin)
    if not os.path.isdir(folder) or os.path.islink(folder):
        raise Refused(f"{real} holds no {plugin} plugin folder (the harness never installs one there)")
    return real
