-- A canvas with a retained camera bakes text into zoomed bitmap tiles.
-- Emit these few screen-space marks separately so ZGX keeps text as
-- native glyphs. All shapes precede the labels (one CanvasLabels pass).
local function project(c, v, w, h, marks, options)
    local z,x0,y0 = v.zoom,v.x,v.y
    local text = {}
    local file_fields = {}
    function file_fields:line(x,y,u,t,color,width)
        local a,b,d,e = x*z+x0,y*z+y0,u*z+x0,t*z+y0
        if math.max(a,d)<-2 or math.min(a,d)>w+2 or math.max(b,e)<-2 or math.min(b,e)>h+2 then return end
        c:line(a,b,d,e,color,width*z)
    end
    function file_fields:rect(x,y,width,height,color,r)
        local a,b,dx,dy = x*z+x0,y*z+y0,width*z,height*z
        if a+dx<0 or a>w or b+dy<0 or b>h then return end
        c:rect(a,b,dx,dy,color,if r then r*z else 0)
    end
    local function pixels(opts)
        local style=table.clone(opts)
        style.size=math.round(opts.size*z)
        return style
    end
    function file_fields:measure_text(s,opts)
        -- Titles are measured in screen points already. Badge layout
        -- uses world units, so convert the metrics back for its caller.
        if opts.baseline then
            local tw,th=c:measure_text(s,pixels(opts))
            return tw/z,th/z
        end
        return c:measure_text(s,opts)
    end
    function file_fields:text(s,x,y,opts)
        local a,b = x*z+x0,y*z+y0
        if b < -24 or b > h+24 or a>w then return end
        local style = pixels(opts)
        if a < 0 and a + #s * style.size * 2 < 0 then return end
        table.insert(text,{s,math.round(a),math.round(b),style})
    end
    -- Reject off-screen labels before measuring or shaping their text.
    options.titleClip = {-x0/z, -y0/z, (w-x0)/z, (h+26-y0)/z}
    marks.draw(file_fields,options)
    for _,t in text do c:text(t[1],t[2],t[3],t[4]) end
end
return project
