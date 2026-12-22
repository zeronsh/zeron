"""Lane 19: live browser (audit 122-127, 137, 155).

New overlay modules (copied before integration):
  engine/browser_model.luau     pure model: addresses, scope, devices, page state, presentation, artifacts
  engine/ext/p19_browser.luau   service: browser_layers, browser_lab (opt-in settings, kept previews),
                                browser_open + agent tool design_browser_open
  tab/browser_live.luau         bounded pool of independent pages, the focused one takes input; the gate
                                for page scripts/messages (lane 20)
  tab/browser_preview.luau      explicit frozen previews through lane 20's screenshot, memory cache, opt-in keep
  tab/browser.luau              board live layers, browser workspace, presentation, Play, prompts, persistence
  tab/ext/p19_browser.luau      palette rows, right-click rows, Esc, the Browser inspector section

Surgical edits here:
  manifest: permissions "web" (the plugin's own WebKit pages, own profile) and "links.open"
            (Open in system browser); tool design_browser_open
  tab/shell: mounts the three browser surfaces at their stacking places, tells the browser the board size
  tab/canvas: exposes set_view in the Canvas api (presentation restores the camera); Escape asks the
             browser first (ends a presentation, freezes the live page) before clearing the selection
  tab/play: browser layers in Play beside its GIF elements (static; live on a click when allowed)
"""
import parity_lib

# Stacking matters: a live page is a native view drawn where it sits in the
# overlay, so the board's live layer goes just above the canvas (under every
# island, the palette and menus), the workspace island above the properties
# panel but under Find, Variables, the palette and the shortcuts sheet, and the
# presentation on top, under only the toasts.
BOARD_ANCHOR = "\t\ttitle,\n"
BOARD = (
    "\t\t-- Live browser (lane 19, tab/browser.luau): the board's live layer, over\n"
    "\t\t-- the canvas and under every island. Shown only while a layer is live.\n"
    "\t\trequire(\"./browser\").Overlay(ext_ctx, \"board\"),\n"
)
WORKSPACE_ANCHOR = "\t\tend, props_panel),\n"
WORKSPACE = "\t\t-- (lane 19) the browser workspace island\n\t\trequire(\"./browser\").Overlay(ext_ctx, \"workspace\"),\n"
MOUNT_ANCHOR = "\t\tToast.Stack { L = L },"
MOUNT = "\t\t-- (lane 19) browser presentation, over everything but the toasts\n\t\trequire(\"./browser\").Overlay(ext_ctx, \"present\"),\n"
RESIZE_ANCHOR = "on_resize = function(sz: { w: number, h: number })\n"
RESIZE = RESIZE_ANCHOR + "\t\t\trequire(\"./browser\").set_size(sz)\n"
VIEW_ANCHOR = "\t\t\tzoom_at = zoom_at,\n"
ESC_ANCHOR = "\t\t-- (pen: Escape clears the selection; Shift+Enter is the parent.)\n"
ESC = (
    "\t\t-- (lane 19) Escape first ends a browser presentation or freezes the live page\n"
    "\t\tif key == \"Escape\" then\n"
    "\t\t\tlocal okb, B = pcall(function() return require(\"./browser\") end)\n"
    "\t\t\tif okb and type(B) == \"table\" and B.escape and B.escape(source.did) then\n"
    "\t\t\t\treturn true\n"
    "\t\t\tend\n"
    "\t\tend\n"
) + ESC_ANCHOR
# Play: browser layers beside its GIF elements (static, or live on an allowed
# click). No new locals in play.luau (its main function is at the limit).
PLAY_ANCHOR = "\t\tPlayGifs.add(kids, gl, sd.id, org, z, lroot, hide)\n"
PLAY = PLAY_ANCHOR + (
    "\t\t-- (lane 19) browser layers: what the Design draws, live on an allowed click\n"
    "\t\tpcall(function() require(\"./browser\").play_add(kids, lroot, sd.id, org, z, hide) end)\n"
)
VIEW = VIEW_ANCHOR + "\t\t\t-- (lane 19) the camera set directly: presentation puts it back\n\t\t\tset_view = set_view,\n"

TOOL_DESC = ("Offer a running preview (http, https or localhost URL) to the person in Design Lab's browser. "
             "Nothing loads until they choose Open. Optional did targets a Design window, device is "
             "responsive, phone, tablet-landscape, tablet, laptop or desktop.")


def apply(root, patch):
    if parity_lib.has(root, "tab/shell.luau", 'require("./browser").Overlay('):
        return  # already applied to this copy
    for need in ("tab/browser.luau", "tab/browser_live.luau", "tab/browser_preview.luau", "tab/browser_agents.luau", "engine/browser_model.luau",
                 "tab/ext/p19_browser.luau", "engine/ext/p19_browser.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    if not parity_lib.has(root, "tab/shell.luau", "local ext_ctx = {"):
        raise ValueError("p19 needs lane 01's extension context (p01_integration) in tab/shell")
    parity_lib.add_permission(root, "web")
    parity_lib.add_permission(root, "links.open")
    parity_lib.add_tool(root, "design_browser_open", TOOL_DESC,
                        {"url": "string", "did": "string", "device": "string", "name": "string"}, ["url"])
    patch(root, "tab/shell", [
        (BOARD_ANCHOR, BOARD + BOARD_ANCHOR),
        (WORKSPACE_ANCHOR, WORKSPACE_ANCHOR + WORKSPACE),
        (MOUNT_ANCHOR, MOUNT + MOUNT_ANCHOR),
        (RESIZE_ANCHOR, RESIZE),
    ])
    patch(root, "tab/canvas", [(VIEW_ANCHOR, VIEW), (ESC_ANCHOR, ESC)])
    patch(root, "tab/play", [(PLAY_ANCHOR, PLAY)])
