"""Comment tool on the board, wired into Vu's canvas, shell and comments UI.

The logic lives in overlay/tab/pin_tool.luau (controller, drawing, menu) and
overlay/tab/pin_target.luau (pure target picking, snapshots, context text).
This module only adds the hooks:

canvas       a press with the comment tool starts a "pin" gesture: hover goes
             to the tool (its own outline and badge, not the Canvas's),
             moves while held draw a zone, the release places the pin.
             C arms the tool, Escape cancels a zone or the draft.
shell        builds the controller (selection, props.labSession from
             board_patch.py, source for board.saved), the marks layer over the Canvas, the
             rail button with its context menu (Auto-send comments).
comments_ui  a Queue action on existing threads (board.add, unchanged path).

integrate(root, patch) runs on the integrated Luau, before id normalization.
"""

CANVAS = [
    # A primary press with the comment tool: the pin tool's gesture, nothing
    # else on the board. Space and the middle button keep panning (handled
    # before this, and apart).
    ('\t\tif t == "eyedrop" then\n\t\t\td.kind = "noop"\n\t\t\ttool:set("move")',
     '\t\tif t == "comment" then\n'
     '\t\t\t-- (design-lab comments) click targets, drag draws a zone\n'
     '\t\t\td.kind = "pin"\n'
     '\t\t\tlocal pin_hook = (props :: any).comment\n'
     '\t\t\tif pin_hook then\n'
     '\t\t\t\tpin_hook.press(e.local_x, e.local_y, cx, cy, e.alt == true)\n'
     '\t\t\tend\n'
     '\t\t\treturn\n'
     '\t\tend\n'
     '\t\tif t == "eyedrop" then\n\t\t\td.kind = "noop"\n\t\t\ttool:set("move")'),
    # Hover with the tool armed: the tool outlines what a click would target
    # (Alt: the deepest layer); the Canvas's own hover and handles stay off.
    ('\t\t\tlocal z = if not space then zone_at(e.local_x, e.local_y) else nil\n\t\t\tlocal t = tool:peek()',
     '\t\t\tdo\n'
     '\t\t\t\tlocal pin_hook = (props :: any).comment\n'
     '\t\t\t\tif pin_hook and pin_hook.hover and not space and tool:peek() == "comment" then\n'
     '\t\t\t\t\tcursor:set("crosshair")\n'
     '\t\t\t\t\tif hover:peek() ~= nil then\n'
     '\t\t\t\t\t\thover:set(nil)\n'
     '\t\t\t\t\tend\n'
     '\t\t\t\t\tif SP.hover:peek() ~= nil then\n'
     '\t\t\t\t\t\tSP.hover:set(nil)\n'
     '\t\t\t\t\tend\n'
     '\t\t\t\t\tlocal pcx, pcy = to_canvas(e.local_x, e.local_y)\n'
     '\t\t\t\t\tpin_hook.hover(e.local_x, e.local_y, pcx, pcy, ui.modifiers.alt:peek())\n'
     '\t\t\t\t\treturn\n'
     '\t\t\t\tend\n'
     '\t\t\tend\n'
     '\t\t\tlocal z = if not space then zone_at(e.local_x, e.local_y) else nil\n\t\t\tlocal t = tool:peek()'),
    # Moves while the button is held: the tool's zone (its own threshold).
    ('\t\tlocal mx, my = e.local_x - d.at_x, e.local_y - d.at_y\n',
     '\t\tif d.kind == "pin" then\n'
     '\t\t\td.at_x, d.at_y = e.local_x, e.local_y\n'
     '\t\t\tlocal pin_hook = (props :: any).comment\n'
     '\t\t\tif pin_hook and pin_hook.drag then\n'
     '\t\t\t\tlocal pcx, pcy = to_canvas(e.local_x, e.local_y)\n'
     '\t\t\t\tpin_hook.drag(e.local_x, e.local_y, pcx, pcy)\n'
     '\t\t\tend\n'
     '\t\t\treturn\n'
     '\t\tend\n'
     '\t\tlocal mx, my = e.local_x - d.at_x, e.local_y - d.at_y\n'),
    # The release: a click places the pin, a drag the zone.
    ('\tlocal function on_release(_e: any)\n\t\tlocal d = drag\n\t\tdrag = nil\n',
     '\tlocal function on_release(_e: any)\n\t\tlocal d = drag\n\t\tdrag = nil\n'
     '\t\tif d and d.kind == "pin" then\n'
     '\t\t\tlocal pin_hook = (props :: any).comment\n'
     '\t\t\tif pin_hook and pin_hook.release then\n'
     '\t\t\t\tlocal pcx, pcy = to_canvas(d.at_x, d.at_y)\n'
     '\t\t\t\tpin_hook.release(d.at_x, d.at_y, pcx, pcy)\n'
     '\t\t\tend\n'
     '\t\t\treturn\n'
     '\t\tend\n'),
    # The pointer left the board: no hover outline.
    ('\t\ton_hover = function(on: boolean)\n\t\t\tif not on and not drag then\n',
     '\t\ton_hover = function(on: boolean)\n'
     '\t\t\tif not on and (props :: any).comment and (props :: any).comment.hover then\n'
     '\t\t\t\t(props :: any).comment.hover(nil, nil, nil, nil, false)\n'
     '\t\t\tend\n'
     '\t\t\tif not on and not drag then\n'),
    # C arms it, Escape cancels it (before Escape's "back to Move").
    ('\t\tif key == "Escape" and tool:peek() ~= "move" then',
     '\t\tdo\n'
     '\t\t\tlocal pin_hook = (props :: any).comment\n'
     '\t\t\tif pin_hook and pin_hook.key(k) then\n'
     '\t\t\t\treturn true\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\t\tif key == "Escape" and tool:peek() ~= "move" then'),
]

SHELL = [
    # The controller, beside the comments' own state. The chat session comes
    # from the Shell's caller (board_patch.py passes `labSession`, the id
    # captured where the board was opened; nil standalone), never re-read here.
    ('\tlocal cmt = { open = ui.use_state(nil :: string?), resolved = ui.use_state(false) }',
     '\tlocal pin_session = require("./pin_tool").session_id((props :: any).labSession)\n'
     '\tlocal pin_tool = require("./pin_tool").new({\n'
     '\t\ttool = tool,\n'
     '\t\tstate = ui.use_state,\n'
     '\t\tindex = function(): any\n'
     '\t\t\treturn if api and api.index then api.index:peek() else nil\n'
     '\t\tend,\n'
     '\t\tview = function(): any\n'
     '\t\t\treturn if api_ready:get() and api and api.view then api.view:get() else nil\n'
     '\t\tend,\n'
     '\t\tinside = require("./model").inside,\n'
     '\t\tselection = function(): any\n'
     '\t\t\treturn if source.selection then source.selection:peek() else nil\n'
     '\t\tend,\n'
     '\t\tcomment = source.comment,\n'
     '\t\tsource = source,\n'
     '\t\tsession = pin_session,\n'
     '\t\tdid = function(): string?\n'
     '\t\t\treturn source.did\n'
     '\t\tend,\n'
     '\t\tfocus = function()\n'
     '\t\t\tif api and api.focus then\n'
     '\t\t\t\tapi.focus()\n'
     '\t\t\tend\n'
     '\t\tend,\n'
     '\t\ttoast = function(text: string)\n'
     '\t\t\tToast.show({ title = text })\n'
     '\t\tend,\n'
     '\t})\n'
     '\tlocal cmt = { open = ui.use_state(nil :: string?), resolved = ui.use_state(false) }'),
    # Pins on the board while the tool is armed, as in the Comments tab.
    ('if left_tab:get() ~= "comments" or not api_ready:get()',
     'if (left_tab:get() ~= "comments" and not pin_tool.showing()) or not api_ready:get()'),
    ('return left_tab:get() ~= "comments"\n',
     'return left_tab:get() ~= "comments" and not pin_tool.showing()\n'),
    ('prefix = "board-comment",',
     'prefix = "board-comment",\n\t\t\tqueue = pin_tool.queue_thread,'),
    # The marks, the new pin and its entry, in the layer over the Canvas.
    ('-- (N2) the Variations bar for a node an agent made versions of',
     'pin_tool.layer(L, function(): any\n'
     '\t\t\treturn { w = width:get(), h = pre.hgt:get() }\n'
     '\t\tend),\n'
     '\t\t-- (N2) the Variations bar for a node an agent made versions of'),
    # The Canvas hands presses, moves, releases and keys to it.
    ('\t\t\ttool = tool,\n\t\t\tchrome = false,',
     '\t\t\ttool = tool,\n\t\t\tcomment = pin_tool.hook,\n\t\t\tchrome = false,'),
    # The rail button takes an optional context menu (and its panel style).
    ('\tlocal function rail_btn(o: { id: string, label: string, icon: string, on: (() -> boolean)?, on_click: () -> () }): Node',
     '\tlocal function rail_btn(o: { id: string, label: string, icon: string, on: (() -> boolean)?, on_click: () -> (), context_menu: any?, menu_style: any? }): Node'),
    ('\t\t\ton_click = o.on_click,\n\t\t\tKit.icon(o.icon, 16),',
     '\t\t\ton_click = o.on_click,\n'
     '\t\t\tcontext_menu = o.context_menu,\n'
     '\t\t\tcontext_menu_style = o.menu_style,\n'
     '\t\t\tcontext_menu_below = if o.context_menu then true else nil,\n'
     '\t\t\tKit.icon(o.icon, 16),'),
    # The comment button, after the tools: a click arms, a secondary click
    # opens its menu (Auto-send comments) under it.
    ('\ttable.insert(rail_btns, ui.div { w = 20, h = 1, bg = L.border, shrink = 0 })',
     '\ttable.insert(\n'
     '\t\trail_btns,\n'
     '\t\trail_btn {\n'
     '\t\t\tid = "tool-comment",\n'
     '\t\t\tlabel = "Comment  C",\n'
     '\t\t\ticon = "message",\n'
     '\t\t\ton = pin_tool.active,\n'
     '\t\t\ton_click = pin_tool.toggle,\n'
     '\t\t\tcontext_menu = function(_e: any): { Node }\n'
     '\t\t\t\treturn pin_tool.menu_items(L, Kit)\n'
     '\t\t\tend,\n'
     '\t\t\tmenu_style = pin_tool.menu_style(L, Kit),\n'
     '\t\t}\n'
     '\t)\n'
     '\ttable.insert(rail_btns, ui.div { w = 20, h = 1, bg = L.border, shrink = 0 })'),
]

COMMENTS_UI = [
    # Queue on a thread's card, where the card is given `queue` (the board's).
    ('\t\t\tsmall_btn(L, `{p}-delete`, "Delete comment", "trash", function()',
     '\t\t\tif o.queue then small_btn(L, `{p}-queue`, "Queue for revision", "sparkles", function()\n'
     '\t\t\t\to.queue(t)\n'
     '\t\t\tend) else ui.div {},\n'
     '\t\t\tsmall_btn(L, `{p}-delete`, "Delete comment", "trash", function()'),
    ('act = o.act,\n\t\t\t\t\tnames = o.names(),',
     'act = o.act,\n\t\t\t\t\tqueue = o.queue,\n\t\t\t\t\tnames = o.names(),'),
]


def integrate(root, patch):
    patch(root, "tab/canvas", CANVAS)
    patch(root, "tab/shell", SHELL)
    patch(root, "tab/comments_ui", COMMENTS_UI)
