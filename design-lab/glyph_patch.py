"""Animate known the file format shader paints on native single-line text layers.

Drawing uses a transparent crop of the gallery mask. The real editable text
stays intact for editing, measurement and fallback.
"""


def integrate(root, patch):
    patch(root, "engine/scene", [
        ("visit(root, nil, 0, nil, nil)\n", 'visit(root, nil, 0, nil, nil)\n\trequire("./paint_runtime")(out)\n'),
        ("if live and v[SavedNames.KEY] then live =", """if not live and v[SavedNames.KEY] and type(v[SavedNames.KEY].as) == "string" and v[SavedNames.KEY].shader then
            live = v[SavedNames.KEY].as:match("^lab:(shader/[%w_%-]+)$")
        end
        if live and v[SavedNames.KEY] then live ="""),
        ('\tif v.type == "color" then', '''\t-- Some early lab documents contain raw the file format fills. Resolve only a
    -- gallery identifier, never load a file or execute document source.
    if v.type == "shader" and type(v.url) == "string" then
        local name = string.match(v.url, "^goodies/shader%-library/assets/([%w_%-]+)%.glsl$")
        if name then
            v = {type="image", url="lab:shader/" .. name, [SavedNames.KEY]={shader=v}}
        end
    end
\tif v.type == "color" then'''),
        ('item.fill = M.paints(node.fill, opts.images)\n\t\telseif t == "icon" then',
         '''item.fill = M.paints(node.fill, opts.images)
            for _, p in item.fill or {} do
                if p.live then
                    local s = st.s
                    if type(s) == "string" and s:find("%S") and not s:find("%c") and (utf8.len(s) or 65) <= 64
                        and (not wrap or th < st.size * 1.9) then
                        local id, uniforms = p.live:match("^([^\\n]+)\\n[^\\n]*\\n(.+)$")
                        p.live = "glyph/" .. (id or p.live) .. "\\n" .. s .. "\\n" .. (uniforms or "{}")
                    else
                        p.live = nil
                    end
                end
            end
\t\telseif t == "icon" then''')
    ])
    patch(root, "tab/draw", [
        ('if bitmap == nil and string.sub(src, 1, 4) == "img:" then',
         'if p.inputId and not bitmap then continue end\n\t\t\tif bitmap == nil and string.sub(src, 1, 4) == "img:" then'),
        ('\tlocal align = t.align or "left"', '''\t-- Keep native rendering for rotations and while the first frame loads.
    if m.a > 0 and m.d > 0 and math.abs(m.b) + math.abs(m.c) < 1e-8 then
        for _, p in it.fill or {} do
            local texture = if p.live then Motion.frame(p.live) else nil
            if texture then
                local h = math.min(box.h, t.th or box.h)
                local offset = if t.valign == "bottom" then box.h-h elseif t.valign == "middle" then (box.h-h)/2 else 0
                local x,y = apply(m,0,offset)
                if pcall(c.image,c,texture,x,y,box.w*m.a,h*m.d,{fit="fill",opacity=op*(p.op or 1)}) then return end
            end
        end
    end
\tlocal align = t.align or "left"''')
    ])
