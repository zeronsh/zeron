"""Bound initial scene layout work per reply and refresh pictures without touching geometry."""
def integrate(root, patch):
    svc = (root / 'service.luau').read_text()
    start = svc.index('local resolved = r:roots(d.doc, ids)', svc.index('function M.scene('))
    stop = svc.index('local function icon(name, weight)', start)
    # Do not change Play's responsive layouts, screenshots, exports or templates.
    setup = svc[start:stop]
    layout = setup[setup.index('Webfonts.start()'):setup.index('-- (Web pictures')]
    patch(root, 'service', [
        (setup, '''local images = Images.links(d.did)
    local pages = require("./engine/pages")
    local function prepare(batch)
        local resolved = r:roots(d.doc, batch)
        ''' + layout + '''
        Library.bind(d, resolved, images)
        return resolved
    end
    local nextRoot = pages(d.doc.children, ids, max, more, prepare,
        args.node == nil and args.size == nil and args.variants == nil and args.state == nil)
    '''),
        ('''for _, root in resolved do
		if bytes >= max then''','''while true do
        local root, last = nextRoot(bytes)
        if not root then break end
		if bytes >= max then'''),
        ('local size = #zeron.json.encode(entry)', '''-- A single edited screen always fits by itself (the first
        -- entry is returned even if oversized). Avoid encoding it twice.
        local size = if last and bytes == 0 then 0 else #zeron.json.encode(entry)'''),
    ])
    file = (root / 'tab/service_source.luau').read_text()
    start = file.index('local function redraw_all()')
    stop = file.index('table.insert(Draw.redrawers, redraw_all)', start)
    patch(root, 'tab/service_source', [
        (file[start:stop], '''local function redraw_all()
        Draw.speed.refresh(roots, nil, require("./motion").has_live)
    end
    local function redraw_showing(key: string, batch: {string}?)
        if batch and batch[1] ~= key then return end
        Draw.speed.refresh(roots, batch or {key}, require("./motion").has_live)
    end
    '''),
    ])
    patch(root, 'tab/canvas', WHEEL)
    import cold_patch
    cold_patch.integrate(root, patch)


WHEEL = [
    ('local function set_view(x: number, y: number, zoom: number)',
     'local function present_view(x: number, y: number, zoom: number)'),
    ('local function pan(dx: number, dy: number)', '''local wheel, cancel_wheel = require("./wheel")(ui, view, present_view, AgentFx.reduced, ZOOM_MIN, ZOOM_MAX)
    ui.on_cleanup(cancel_wheel)
    local function set_view(x: number, y: number, zoom: number)
        cancel_wheel()
        present_view(x, y, zoom)
    end
    local function pan(dx: number, dy: number)'''),
    ('zoom_at(v.zoom * f, e.local_x, e.local_y)', 'wheel(f, e.local_x, e.local_y)'),
    ('local function on_press(e: any)', 'local function on_press(e: any)\n        cancel_wheel()'),
    ('local function on_aux_press(e: any)', 'local function on_aux_press(e: any)\n        cancel_wheel()'),
]
