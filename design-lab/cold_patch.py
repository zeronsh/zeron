"""Window-only progressive loading. No preview layers enter the document."""
def integrate(root, patch):
    patch(root, "engine/designs", [
        ("return hold(rows[1])", """-- Another read (comments, layers or scene) may have finished
    -- while the database yielded. Do not decode and replace a live design.
    return live[did] or hold(rows[1])"""),
    ])
    patch(root, "service", [
        ("if bytes > 0 and bytes + size > max then\n\t\t\ttable.insert(more, root.id)", """if bytes > 0 and bytes + size > max then
            table.insert(more, root.id)
            -- Finish this page instead of repeatedly laying out the entire
            -- tail looking for another screen that happens to fit.
            if args.prioritized or opening then bytes = max end"""),
        ("local pages = require(\"./engine/pages\")", """local pages = require("./engine/pages")
    local opening = args.opening == true and not want and #ids>6
    local overview = if opening then require("./engine/overview")(d.doc.children) else nil"""),
        ("args.variants == nil and args.state == nil)", "args.variants == nil and args.state == nil, args.prioritized == true, opening)"),
        ("theme = theme, roots = out, removed =", "theme = theme, overview = overview, roots = out, removed ="),
        ("local links = Library.bind(d)\n\tlocal function gif_of", """-- Badge lookup needs no decoding or database writes for unseen posters.
    local links = Images.links(d.did)
    local function gif_of"""),
    ])
    patch(root, "tab/service_source", [
        ("Draw.fetch = function(key: string, got: (b64: string?) -> ())",
         "Draw.fetch = Stream.reader(zeron.db, function(key: string, got: (b64: string?) -> ())"),
        ("end\n\n\t-- A picture decoded:", "end)\n\n\t-- A picture decoded:"),
        ("local function take(reply: any)", """local Stream = require("./streaming")
    local function take(reply: any, initial: boolean?)"""),
        ("version = math.max(version, reply.version or 0)", """local pending = {}
        if initial then
            for _, p in reply.overview or {} do pending[p[1]]=p end
            roots.opening = reply.more ~= nil and #reply.more>0
        end
        version = math.max(version, reply.version or 0)"""),
        ("last_changed:set({ by = e.by,", """version = math.max(version, e.version or 0)
        last_changed:set({ by = e.by,"""),
        ("for id, r in got do", """-- An edit may have removed every remaining root while a page
                -- was in flight. Signal the final handoff even on an empty answer.
                if initial and not roots.opening and not next(got) then roots:touch() end
                for id, r in got do"""),
        ("table.insert(out, r or { id = id, nodes = {} })",
         "table.insert(out, r or { id = id, nodes = {}, pending = pending[id] })"),
        ('''service:call("scene", { did = did, roots = reply.more, max_bytes = MAX_BYTES }):after(take, function(err: any)
				say(`scene: {err}`)
			end)''','''local more = reply.more
            local function fetch_page(attempt)
                if disposed then return end
                local ids = if initial then Stream.order(roots, more) else more
                service:call("scene", {did=did, roots=ids, max_bytes=MAX_BYTES, prioritized=initial}):after(function(page)
                    -- Never install a page from before a user's edit or an
                    -- agent reorder over the current view. Re-rank on retry.
                    if initial and (page.version or 0) < version then
                        fetch_page(0)
                        return
                    end
                    take(page, initial)
                end, function(err)
                    if disposed then return end
                    if attempt < 2 then
                        ui.after(120*(attempt+1), function() fetch_page(attempt+1) end)
                    else
                        if initial then
                            roots.opening=false
                            status:set(`error: {err}`)
                        end
                        say(`scene: {err}`)
                    end
                end)
            end
            -- Let the first view mount and fit before picking the next screens.
            if initial and reply.overview then
                ui.after(12, function() fetch_page(0) end)
            else
                fetch_page(0)
            end'''),
        ('''service:call("scene", { did = did, max_bytes = MAX_BYTES }):after(function(reply: any)
			status:set("ready")
			take(reply)''','''service:call("scene", {did=did, opening=true, max_bytes=MAX_BYTES}):after(function(reply: any)
            if disposed then return end
            if (reply.version or 0) < version then load() return end
            take(reply, true)
            status:set("ready")'''),
    ])
    patch(root,"tab/roots",[("function self.set(_s:", """function self.touch()
        revs:set(revs:peek()+1)
    end
    function self.set(_s:"""),
        ("rev: number, -- bumped", "touch: (self: Roots) -> (),\n    opening: boolean?,\n    rev: number, -- bumped")])
    patch(root,"tab/canvas",[
        ("local resize_n = 0",'''local Stream = require("./streaming")
    ui.on_cleanup(Stream.watch(roots,view,size))
    local resize_n = 0'''),
        ("view:set({ x = x, y = y, zoom = zoom })","view:set({ x = x, y = y, zoom = zoom })\n        Stream.moved()"),
        ("return Model.union(boxes)\n\tend\n\n\tlocal function fit()",'''for _, r in roots:peek() do
            local p = r.pending
            if p then table.insert(boxes, {p[2],p[3],p[4],p[5]}) end
        end
        return Model.union(boxes)
    end

    local function fit()'''),
        ("local function step(v: number): number", "Stream.moved()\n            local function step(v: number): number"),
    ])
    patch(root,"tab/shell",[
        ('if type(s) ~= "string" or s == "saved" then\n\t\t\treturn "saved"', '''if type(s) ~= "string" or s == "saved" then
            local _ = source.roots:get()
            if source.roots.opening then return "loading" end
            return "saved"'''),
        ('saved = { icon = "cloudCheck", text = "Saved" },','''saved = { icon = "cloudCheck", text = "Saved" },
        loading = { icon = "loader", text = "Loading…" },''')
    ])
    draw=(root/"tab/draw.luau").read_text()
    start=draw.index("function M.want(key: string)")
    stop=draw.index("-- The `img:` keys",start)
    patch(root,"tab/draw",[
        ('local asked: { [string]: boolean } = {}','local Stream = require("./streaming")'),
        (draw[start:stop],'''M.want = Stream.queue(ui, M, function(key)
    Speed.picture(key, M.listeners)
    settled(key)
end)

'''),
        ("if bitmap == nil then\n\t\t\t\t\tM.want(key)",'''if bitmap == nil then
                    if Motion.on_board() then Stream.moved(true) else M.want(key) end'''),
        ('''c:rect(x, y, w, h, fade("#8080801f", op), radius)
				c:line(x, y, x + w, y + h, fade("#80808066", op), 1)
				c:line(x + w, y, x, y + h, fade("#80808066", op), 1)''','''if Motion.on_board() then
                    Stream.placeholder(c,x,y,w,h,radius,fade,op*(p.op or 1),
                        bitmap==nil and string.sub(src,1,4)=="img:")
                else
                    c:rect(x, y, w, h, fade("#8080801f", op), radius)
                    c:line(x, y, x + w, y + h, fade("#80808066", op), 1)
                    c:line(x + w, y, x, y + h, fade("#80808066", op), 1)
                end'''),
        ("function M.draw_root(c: Canvas, root: any, live_of: any?)",'''function M.draw_root(c: Canvas, root: any, live_of: any?)
    if root.pending and Motion.on_board() then
        Stream.preview(c,root.pending)
        return
    end'''),
    ])
