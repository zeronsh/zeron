"""The gallery's list of Designs is asked for again when the service gives none.

No answer isn't an empty list: the gallery says it is loading, after 10 s that Design Lab isn't answering, and
offers "Try again". The asking itself is `designs_list` in overlay/tab/dev.luau, shared with the second window.
"""


def apply(root, patch):
    patch(root, "init", [
        (
         'local asking, ask_again = false, false\n',
         '',
        ),
        (
         'local stale = true\n'
         'local function refresh()\n'
         '\tif showing <= 0 then\n'
         '\t\tstale = true\n'
         '\t\treturn\n'
         '\tend\n'
         '\tif asking then\n'
         '\t\task_again = true\n'
         '\t\treturn\n'
         '\tend\n'
         '\tasking, stale = true, false\n'
         '\tlocal function settle()\n'
         '\t\tasking = false\n'
         '\t\tif ask_again then\n'
         '\t\t\task_again = false\n'
         '\t\t\trefresh()\n'
         '\t\tend\n'
         '\tend\n'
         '\tservice:call("designs", {}):after(function(r: any)\n',
         'local designs_list = require("./tab/dev").designs_list.new(ui, { -- (lab-perf/edit designs list)\n'
         '\tname = "gallery",\n'
         '\task = function()\n'
         '\t\treturn service:call("designs", {})\n'
         '\tend,\n'
         '\tgot = function(r: any)\n',
        ),
        (
         '\t\tsettle()\n'
         '\tend, function()\n'
         '\t\tif designs:peek() == nil then\n'
         '\t\t\tdesigns:set({})\n'
         '\t\tend\n'
         '\t\tsettle()\n'
         '\tend)\n'
         'end\n',
         '\tend,\n'
         '\tshows = function()\n'
         '\t\treturn showing > 0\n'
         '\tend,\n'
         '})\n'
         'local refresh = designs_list.refresh\n',
        ),
        (
         '\tdesigns = designs,\n',
         '\tdesigns = designs,\n'
         '\tdesigns_list = designs_list,\n',
        ),
        (
         '\t\tif stale or designs:peek() == nil then\n',
         '\t\tif designs_list.stale() or designs:peek() == nil then\n',
        ),
        (
         '\tend)\n'
         '\tif stale or designs:peek() == nil then\n',
         '\tend)\n'
         '\tif designs_list.stale() or designs:peek() == nil then\n',
        ),
    ])
    patch(root, "gallery", [
        (
         '\t\t\t\tif which == "loading" then\n'
         '\t\t\t\t\treturn ui.div { w_full = true, h = 120 }\n',
         '\t\t\t\tif which == "loading" then -- (lab-perf/edit designs list)\n'
         '\t\t\t\t\treturn ui.div {\n'
         '\t\t\t\t\t\tid = "dp-gallery-loading",\n'
         '\t\t\t\t\t\tw_full = true,\n'
         '\t\t\t\t\t\tpt = "$space.6",\n'
         '\t\t\t\t\t\tui.presence(function(): string\n'
         '\t\t\t\t\t\t\treturn if ctx.designs_list.slow:get() then "slow" else "loading"\n'
         '\t\t\t\t\t\tend, function(how: string): Node\n'
         '\t\t\t\t\t\t\treturn EmptyState {\n'
         '\t\t\t\t\t\t\t\ticon = "palette",\n'
         '\t\t\t\t\t\t\t\ttitle = if how == "slow" then "Design Lab isn\'t answering" else "Loading designs…",\n'
         '\t\t\t\t\t\t\t\taction = if how == "slow" then { label = "Try again", on_click = ctx.designs_list.again } :: any else nil,\n'
         '\t\t\t\t\t\t\t}\n'
         '\t\t\t\t\t\tend),\n'
         '\t\t\t\t\t}\n',
        ),
    ])
