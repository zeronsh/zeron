"""Lane 24 Agent workspace (Pen parity 168-170, 172-176, 183).

Parallel agent runs launched from the board: split a job, competing versions
or iterations, one to six workers with their own models, leased frames,
exploration settings with brief previews, presence on the canvas (cursor,
labels, progress on frames, follow), layer refs that highlight on hover and
reveal on click, context chips and a design context breakdown per chat.

New modules (overlay, unique names):
  engine/agent_runs.luau            pure logic
  engine/ext/p24_agent_runs.luau    service calls, lease guard, accounting
  tab/agent_presence.luau           canvas layer and shared state
  tab/agent_desk.luau               the desk under the board
  tab/ext/p24_agents.luau           palette, context menu, inspector

Shared files touched here, each anchor kept in its replacement:
  tab/board.luau     Agents button, desk and chips in the agent bar; chips in
                     the chat reference
  tab/shell.luau     mounts the presence layer over the canvas
  service.luau       hands render_png to the lane module (frame previews)
  zeron-plugin.json  messages.send, messages.read, models.read and the
                     design_run_progress tool
"""
import json
from pathlib import Path

MODULES = (
    "engine/agent_runs.luau",
    "engine/ext/p24_agent_runs.luau",
    "tab/agent_presence.luau",
    "tab/agent_desk.luau",
    "tab/ext/p24_agents.luau",
)

MARK = "-- p24 agent workspace"

BOARD = [
    # the desk toggle beside the chat action
    ('Kit.button(L,{id="lab-attach",',
     MARK + '\n                require("./agent_desk").toggle(L, did),\n'
     '                Kit.button(L,{id="lab-attach",'),
    # desk and chips above the request row
    ("ui.column {w_full=true,shrink=0,p=8,gap=6,bg=L.canvas,",
     "ui.column {w_full=true,shrink=0,p=8,gap=6,bg=L.canvas,\n"
     "            require(\"./agent_desk\").drawer(L, source, sid, prompt, function(t, b)\n"
     "                z.toast(if b then t .. \". \" .. b else t)\n"
     "            end),\n"
     "            require(\"./agent_desk\").chips(L, source),"),
    # chips travel with Add to chat
    ("    table.insert(lines, text)\n    return table.concat(lines, \"\\n\")",
     "    local chips_ok, chips_mod = pcall(function() return require(\"./agent_presence\") end)\n"
     "    if chips_ok and type(chips_mod) == \"table\" and chips_mod.chip_lines then\n"
     "        for _, l in chips_mod.chip_lines(source.did) do table.insert(lines, l) end\n"
     "    end\n"
     "    table.insert(lines, text)\n    return table.concat(lines, \"\\n\")"),
]

SHELL_ANCHOR = "\t\t-- (N2) the Variations bar for a node an agent made versions of (N8: at"
SHELL = '''\t\t''' + MARK + ''': workers' cursors, frame progress, ref highlight
\t\tif (source :: any).did then require("./agent_presence").Layer {
\t\t\tid = `design-{props.id}`,
\t\t\tdid = (source :: any).did,
\t\t\tsource = source,
\t\t\tapi = function(): any
\t\t\t\treturn api
\t\t\tend,
\t\t\tready = function(): boolean
\t\t\t\treturn api_ready:get() == true
\t\t\tend,
\t\t\tsize = function(): any
\t\t\t\treturn { w = width:get(), h = pre.hgt:get() }
\t\t\tend,
\t\t\tdark = function(): boolean
\t\t\t\treturn if source.dark then source.dark:get() == true else props.dark == true
\t\t\tend,
\t\t\thidden = function(): boolean
\t\t\t\treturn playing:get() ~= nil
\t\t\tend,
\t\t} else ui.div {},
'''

SERVICE_ANCHOR = "-- What an agent's Export asked for, written to files"
SERVICE = ('pcall(function() require("./engine/ext/p24_agent_runs").render_png = render_png end) '
           + MARK + "\n\n")

TOOL = dict(
    name="design_run_progress",
    description="Report progress on a Design Lab agent run you were started for: did, run and worker from your brief, "
                "done and total steps, a short note, focus (the layer id you are working on) and state=\"done\" when finished. "
                "Only your own worker.",
    input=dict(type="object", properties={
        "did": {"type": "string"}, "run": {"type": "string"}, "worker": {"type": "string"},
        "done": {"type": "integer"}, "total": {"type": "integer"}, "note": {"type": "string"},
        "focus": {"type": "string"}, "state": {"type": "string", "enum": ["working", "done"]},
    }, required=["did", "run", "worker"]))

PERMISSIONS = ("messages.send", "messages.read", "models.read")


def _patch_text(root, rel, pairs):
    f = Path(root) / rel
    text = f.read_text()
    for before, after in pairs:
        n = text.count(before)
        if n != 1:
            raise ValueError(f"{rel}: anchor found {n} times: {before[:80]!r}")
        text = text.replace(before, after)
    f.write_text(text)


def apply(root, patch=None):
    root = Path(root)
    for m in MODULES:
        if not (root / m).is_file():
            raise FileNotFoundError(f"{m} missing: the overlay was not copied")
    board = root / "tab/board.luau"
    if MARK not in board.read_text():
        _patch_text(root, "tab/board.luau", BOARD)
    shell = root / "tab/shell.luau"
    if MARK not in shell.read_text():
        _patch_text(root, "tab/shell.luau", [(SHELL_ANCHOR, SHELL + SHELL_ANCHOR)])
    service = root / "service.luau"
    if MARK not in service.read_text():
        _patch_text(root, "service.luau", [(SERVICE_ANCHOR, SERVICE + SERVICE_ANCHOR)])
    f = root / "zeron-plugin.json"
    m = json.loads(f.read_text())
    for p in PERMISSIONS:
        if p not in m["permissions"]:
            m["permissions"].append(p)
    if not any(t["name"] == TOOL["name"] for t in m["tools"]):
        m["tools"].append(TOOL)
    for t in m["tools"]:
        if t["name"] == "design_state" and "design_run_progress" not in t["description"]:
            t["description"] += " Workers started by an agent run report with design_run_progress."
    f.write_text(json.dumps(m, indent=2) + "\n")
