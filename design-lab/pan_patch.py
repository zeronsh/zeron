"""Middle-button panning on the Design Lab canvas (tab/canvas.luau).

Vu's canvas already pans while the middle button is held, through the node
props `on_aux_press` / `on_aux_release`. It probes for them once and turns the
feature off when the host rejects them. The ZGX this branch pins (72036e0)
has only `on_aux_click`, so the probe fails and a middle drag does nothing.
The Rust side needs those two props (see the final report). This patch keeps
the Luau side ready and makes it safe once they exist:

- the probe asks for both props, so a host with only one of them never
  builds a canvas that errors on the other;
- a middle release only ends a middle pan (a Back or Forward button's does not);
- the pan also ends on a middle `on_aux_click`, on blur, and on Escape. Escape
  during a pan is consumed, so it does not clear the selection;
- Space pressed or released during a middle pan leaves the "grabbing" cursor.

Space panning, the tools, selection and editing are unchanged.
"""

MARK = "-- (design-lab pan) "


def integrate(root, patch):
    patch(root, "tab/canvas", [
        # Probe both props together: one alone would fail the overlay later.
        ("local AUX_PRESS = pcall(ui.overlay, { on_aux_press = function() end } :: any)",
         MARK + "both props, or neither: a host with one alone rejects the other\n"
         "local AUX_PRESS = pcall(ui.overlay, { on_aux_press = function() end, on_aux_release = function() end } :: any)"),
        # End only a middle pan, on its own button's release or a cancel (no button).
        ("\tlocal function on_aux_release(_e: any)\n\t\tif not mid then\n\t\t\treturn\n\t\tend\n\t\tmid = nil\n",
         "\tlocal function on_aux_release(e: any)\n"
         "\t\t" + MARK + "a cancel has no button; another extra button's release is not this pan's\n"
         "\t\tif not mid or (type(e) == \"table\" and e.button ~= nil and e.button ~= \"middle\") then\n"
         "\t\t\treturn\n\t\tend\n\t\tmid = nil\n"),
        # Escape ends a middle pan and stops there, keeping the selection.
        ("-- (F6 P4) Shift+Space: the shell's inline Preview, not a pan",
         MARK + "Escape during a middle pan ends it, selection kept\n"
         "\t\tif mid and key == \"Escape\" then\n"
         "\t\t\ton_aux_release(nil)\n"
         "\t\t\treturn true\n"
         "\t\tend\n"
         "\t\t-- (F6 P4) Shift+Space: the shell's inline Preview, not a pan"),
        # Space during a middle pan: still panning, keep "grabbing".
        ("space = true\n\t\t\t\tcursor:set(\"grab\")",
         "space = true\n\t\t\t\tif not mid then\n\t\t\t\t\tcursor:set(\"grab\")\n\t\t\t\tend"),
        ("\t\t\tif not drag then\n\t\t\t\tcursor:set(\"default\")",
         "\t\t\tif not drag and not mid then\n\t\t\t\tcursor:set(\"default\")"),
        # A middle click's release on the board also ends a pan left behind.
        ("on_aux_click = function(_e: any) end,",
         "on_aux_click = function(e: any)\n"
         "\t\t\tif e.button == \"middle\" then\n"
         "\t\t\t\ton_aux_release(nil)\n"
         "\t\t\tend\n"
         "\t\tend,"),
        # Focus leaving the board (another window, a panel) ends a pan too.
        ("on_blur = function()\n\t\t\tspace = false\n\t\tend,",
         "on_blur = function()\n\t\t\tspace = false\n\t\t\ton_aux_release(nil)\n\t\tend,"),
    ])
