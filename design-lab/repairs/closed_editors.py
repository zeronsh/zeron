"""A closed editor is let go, and with it its Design, as the installed plugin has it (the second addition, c80e480d9f09).

Every Design tab of a window runs in one plugin VM, and each editor left itself in places the whole window reads, so every closed
Design stayed in memory until Zeron was restarted. The places are filled through `still_open` (tab/pointer.luau) now: an editor
takes its own out as it closes, and the place goes to the newest one still open. Here the three files that are no overlay file:
tab/pointer.luau (still_open, set_home and leave_home), tab/shell.luau (that place, the feedback panel and the variables' reload),
tab/canvas.luau (pictures dropped beside a board). The other files of the repair are in overlay/tab. Each replacement takes
the text staging builds to the installed text exactly; they run after copy_stays and designs_list.
"""

EDITS = {
    'tab/canvas': [
        ('    ui.on_cleanup(Stream.watch(roots,view,size))\n\tui.on_cleanup(require("./mesh_draw").watch(view)) -- (lane 11) mesh bitmaps at this zoom\n',
         '    ui.on_cleanup(Stream.watch(roots,view,size))\n\tui.on_cleanup(function() -- (lab-perf/edit closed editors)\n\t\trequire("./media_clipboard").detach(view)\n\tend)\n\tui.on_cleanup(require("./mesh_draw").watch(view)) -- (lane 11) mesh bitmaps at this zoom\n'),
    ],
    'tab/pointer': [
        ("\n-- (S7) Focus back to the editor when a panel's popover closes. A swatch or\n",
         '\n-- (lab-perf/edit closed editors)\n-- A place the whole window reads ("the open board", "where focus goes back to"), filled by the editors\n-- that are open. The one that filled it last has it. An editor that closes takes its own out, and the\n-- place goes to the newest editor still open, or is empty: nothing here keeps a closed Design.\n--   local places = StillOpen.of(t)      t: the table the readers use, as before\n--   places.put(key, editor, value)      t[key] = value\n--   places.drop(key, editor)            as that editor closes\n-- `editor` is something of that one editor alone (its ctx, its board\'s view), never the Design or its\n-- source: two tabs on one Design, or a tab and the second window, share those.\n\nlocal StillOpen = {}\n\ntype Entry = { editor: any, value: any }\n\nfunction StillOpen.of(t: any): any\n\tlocal lists: { [any]: { Entry } } = {}\n\tlocal closed: { [any]: boolean } = setmetatable({}, { __mode = "k" }) :: any\n\tlocal places = {}\n\tlocal function take(list: { Entry }, editor: any)\n\t\tfor i, e in list do\n\t\t\tif e.editor == editor then\n\t\t\t\ttable.remove(list, i)\n\t\t\t\treturn\n\t\t\tend\n\t\tend\n\tend\n\tfunction places.put(key: any, editor: any, value: any)\n\t\tif closed[editor] then\n\t\t\treturn -- (something of a closed editor that came late)\n\t\tend\n\t\tlocal list = lists[key] or {}\n\t\tlists[key] = list\n\t\ttake(list, editor)\n\t\ttable.insert(list, { editor = editor, value = value })\n\t\tt[key] = value\n\tend\n\tfunction places.drop(key: any, editor: any)\n\t\tclosed[editor] = true\n\t\tlocal list = lists[key]\n\t\tif not list then\n\t\t\treturn\n\t\tend\n\t\ttake(list, editor)\n\t\tlocal last = list[#list]\n\t\tt[key] = if last then last.value else nil\n\t\tif not last then\n\t\t\tlists[key] = nil\n\t\tend\n\tend\n\treturn places\nend\n\n-- (S7) Focus back to the editor when a panel\'s popover closes. A swatch or\n'),
        ("-- focused bumps `focus_seq`. Play's popovers don't ask (its keys are its own).\nlocal home: (() -> ())? = nil\n\n",
         "-- focused bumps `focus_seq`. Play's popovers don't ask (its keys are its own).\nlocal focus: { home: (() -> ())? } = {}\nlocal homes = StillOpen.of(focus)\n\n"),
        ('\nlocal function set_home(fn: (() -> ())?)\n\thome = fn\nend\n',
         '\n-- `editor` is the one whose board it is; `leave_home(editor)` as it closes.\nlocal function set_home(editor: any, fn: () -> ())\n\thomes.put("home", editor, fn)\nend\n\nlocal function leave_home(editor: any)\n\thomes.drop("home", editor)\nend\n'),
        ('\treal.after(0, function()\n\t\tif focus_seq == seq and home then\n\t\t\tpcall(home)\n\t\tend\n',
         '\treal.after(0, function()\n\t\tif focus_seq == seq and focus.home then\n\t\t\tpcall(focus.home)\n\t\tend\n'),
        ('\nreturn { ui = proxy, button_focused = button_focused, set_home = set_home, go_home = go_home }\n',
         '\nreturn { ui = proxy, still_open = StillOpen, button_focused = button_focused, set_home = set_home, leave_home = leave_home, go_home = go_home }\n'),
    ],
    'tab/shell': [
        ('\t-- as it closes, so Ctrl+Z and the shortcuts work at once (pointer.luau)\n\tPointer.set_home(function()\n\t\tif api and api.focus then\n',
         '\t-- as it closes, so Ctrl+Z and the shortcuts work at once (pointer.luau)\n\tlocal me = {} -- (lab-perf/edit closed editors) this editor, in the places the window shares\n\tPointer.set_home(me, function()\n\t\tif api and api.focus then\n'),
        ('\t\t\tapi.focus()\n\t\tend\n\tend)\n\n',
         '\t\t\tapi.focus()\n\t\tend\n\tend)\n\tui.on_cleanup(function()\n\t\tPointer.leave_home(me)\n\tend)\n\n'),
        ('\tend\n\tsource.on_history = load_tokens\n\n',
         '\tend\n\tsource.hooks = source.hooks or require("./pointer").still_open.of(source)\n\tsource.hooks.put("on_history", me, load_tokens)\n\tui.on_cleanup(function() -- (another tab on this Design gets it back)\n\t\tsource.hooks.drop("on_history", me)\n\tend)\n\n'),
        ('\tpin_tool.feedback = feedback\n\tfunction cmt.names(): { [string]: string }\n',
         '\tpin_tool.feedback = feedback\n\tif feedback then\n\t\tui.on_cleanup(feedback.dispose)\n\tend\n\tfunction cmt.names(): { [string]: string }\n'),
    ],
}


def apply(root, patch):
    for path, edits in EDITS.items():
        patch(root, path, edits)
