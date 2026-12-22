-- Exercise generated shaders and paint order with a stand-in for ZGX.
local source, backdropSource = ...
local tab = "../build/design-lab/tab/"
local index = require(tab .. "gpu_index")
local motion = { KEY = "playing", SPEED_KEY = "speed", playing = true, speed = 1 }
local function state(x)
	return {
		peek = function()
			return x
		end,
		get = function()
			return x
		end,
		set = function(_, v)
			x = v
		end,
	}
end
function motion.watch() end
function motion.has_live()
	return true
end
function motion.elapsed()
	return 1
end
function motion.mask(text, glyph, done)
	done({ text = text, glyph = glyph, w = if glyph then 950 else 1536, h = if glyph then 156 else 864 }, text ~= "Legacy")
end
function motion.board(f, ...)
	f(...)
end
local compiled = 0
local function shader(code, opts)
	assert(not code:find("LAB_") and opts == nil)
	compiled += 1
	print("===WGSL===" .. code)
	return compiled
end
local function identity(x)
	return x
end
local named = {}
local mock = {
	state = function(k, x)
		named[k] = named[k] or state(x)
		return named[k]
	end,
	use_state = state,
	shader = shader,
	layer_shader = shader,
	on_cleanup = function() end,
	after = function(_, f)
		f()
	end,
	presence = function(get, f)
		return function()
			return f(get())
		end
	end,
	div = identity,
	image = identity,
	canvas = identity,
}
local timeline = require(tab .. "timeline")
timeline.use({ ui = mock })
function timeline.drawer()
	return function(c, root)
		table.insert(c, root.nodes)
	end
end
local req = require
local module = assert(loadstring(source))
local backdrop = assert(loadstring(backdropSource))
local captures, last, waiting = 0, nil, nil
local draw = { listeners = {}, images = {}, draw_root = timeline.drawer(), fetch = true }
function draw.picture_keys(nodes)
	assert(#nodes == 2 and #nodes[2].fill == 1 and nodes[2].fill[1].k == "solid")
	return { "photo" }
end
function draw.ensure(keys, cb)
	assert(keys[1] == "photo")
	waiting = cb
end
function mock.render_canvas(record, opts)
	captures += 1
	last = opts
	local buffer = {}
	record(buffer)
	assert(#buffer[1] == 2 and not buffer[1][2].fill[2])
	return {
		after = function(_, ok)
			ok("png")
		end,
	}
end
function mock.decode_image(png)
	assert(png == "png")
	return {
		after = function(_, ok)
			ok("pixel")
		end,
	}
end
setfenv(
	module,
	setmetatable({
		require = function(id)
			if id == "./pointer" then
				return { ui = mock }
			end
			if id == "./timeline" then
				return timeline
			end
			if id == "./draw" then
				return draw
			end
			if id == "./backdrop" then
				return backdrop()
			end
			if id == "./motion" then
				return motion
			end
			return req(tab .. id:sub(3))
		end,
	}, { __index = getfenv() })
)
setfenv(backdrop, getfenv(module))
local G = module()
local function check(id, shape)
	local paint = { live = id, mode = "cover" }
	local box = { x = 7, y = 17, w = 1440, h = 616 }
	if id == "shader/aurora" then
		box = { x = 0, y = 0, w = 300, h = 100 }
	end
	local root = {
		id = "root",
		nodes = {
			{ id = "p", box = box, clip = true, n = 2, stroke = {}, fill = { { k = "solid" } } },
			{ id = "a", box = box, p = "p", fill = { { k = "solid" }, paint } },
			{ id = "b", box = box, p = "p", t = "text", text = { s = "after" } },
		},
	}
	local roots = state({ root })
	roots.rev = 1
	roots.items = state({})
	function roots:full()
		return root
	end
	local active = {}
	local view = state({ x = 0, y = 0, zoom = 1 })
	local render = G.board({ id = "test", view = view, w = function() return 800 end,
		h = function() return 600 end }, roots, active, "d")
	local start = captures
	local kids = render()
	local name = id:match("shader/([%w%-]+)")
	if name == "frost" or name == "smoke" or name == "color-field" or name == "silk" then
		local source = req(tab .. "gpu_src/" .. name).source
		assert(source:find("vec2<i32>(1i, 1i)", 1, true), name .. " needs integral noise corners")
	end
	if index[name] == "Image" then
		local spec = req(tab .. "gpu_src/" .. name)
		assert(spec.source:find("ip.params[2].xy", 1, true))
		local ref = spec.reference
		if name == "frost" then
			assert(ref == "height")
		elseif name == "smoke" or name == "smoke-original" or name == "noise-strings" or name == "smoosh" then
			assert(ref == "uv")
		end
		if ref then
			assert(spec.source:find("labReference=zgx_sample", 1, true))
			assert(waiting and captures == start and not active[id])
			waiting()
			kids = render()
			assert(last.width == 1 and last.height == 1 and last.scale == 1)
			assert(math.abs(last.x - (6.5 + 0.004 * (if ref == "height" then 616 else 1440))) < 1e-6)
			assert(math.abs(last.y - (16.5 + 616 * 0.996)) < 1e-6)
			assert(kids[2][1].src == "pixel" and kids[2][1].fit == "fill")
			view:set({ x = -4500, y = -1500, zoom = 4 })
			kids = render()
			assert(captures == start + 1 and kids[2][1].w() == 5760)
			root.nodes = table.clone(root.nodes)
			roots.rev += 1
			waiting = nil
			render()
			assert(waiting)
			waiting()
			kids = render()
			assert(captures == start + 2)
		end
		local params = kids[2][1].layer_params
		assert(params[3][1] == 1440 and params[3][2] == 616)
		assert(params[2][3] == 1 and params[2][4] == 1)
		if name == "frost" then
			backdrop()(mock, { root = root, at = 2, layer = 2 }, function(png)
				assert(png == "png")
			end)
			assert(last.width == 1440 and last.height == 616 and last.x == 7 and last.y == 17)
		end
	end
	if shape then
		kids = render()
		local image = kids[2][1]
		local params = image.layer_params[4]
		assert(params[1] == image.src.w and params[2] == image.src.h)
		assert(params[3] == (if image.src.text == "Legacy" then 0 else 1))
		local count = compiled
		view:set({ x = -300, y = -10, zoom = 8 })
		assert(render()[2][1].src == image.src and count == compiled)
		local code = req(tab .. "gpu_src/" .. name).source
		assert(code:find("labDepth(material.r)",1,true) and code:find("*coverage",1,true))
	end
	assert(active[id], id)
	assert(#kids == 3)
	local before, after = {}, {}
	kids[1].draw_item(before, {})
	kids[3].draw_item(after, {})
	assert(before[1][1].fill and not before[1][1].stroke)
	assert(before[1][2].fill[1].k == "solid" and #before[1][2].fill == 1)
	assert(not before[1][3].text)
	assert(not after[1][1].fill and after[1][1].stroke and after[1][1].clip)
	assert(not after[1][2].fill and after[1][3].text)
	assert(root.nodes[2].fill[2] == paint)
	if id == "shader/aurora" then
		local d = timeline.normalize({
			duration = 1000,
			tracks = {
				a = {
					x = { { t = 0, v = 0, ease = "linear" }, { t = 1000, v = 30 } },
					scale = { { t = 0, v = 0.5 } },
					opacity = {
						{ t = 0, v = 0.6 },
					},
				},
			},
		})
		timeline.session.doc = d
		named["design-lab.timeline.active"]:set("d")
		local anim = render()
		assert(active.retained and active[id] and #anim == 3)
		local wrapper = anim[2]
		local track = wrapper[1]
		assert(wrapper.overflow == "hidden" and #track == 3)
		assert(track.x() == 75 and track.y() == 25 and track.opacity() == 0.6 and track.scale() == 0.5)
		named["design-lab.timeline.pos"]:set(500)
		assert(math.abs(track.x() - 90) < 0.001)
		local base, middle, top = {}, {}, {}
		anim[1].draw_item(base, {})
		track[1].draw_item(middle, {})
		anim[3].draw_item(top, {})
		assert(base[1][1].fill and base[1][2].hidden)
		assert(not middle[1][1].clip and middle[1][2].fill and middle[1][3].hidden)
		assert(top[1][2].hidden and top[1][3].text and top[1][1].stroke)
		root.nodes[1].shape = { k = "rect", r = { 18, 18, 18, 18 } }
		local masked = render()
		assert(active.retained and masked[2].rounded() == 18 and masked[2][1].overflow == "hidden")
		root.nodes[1].shape = nil
		local list = roots:get()
		for i = 1, 30 do
			local key = "off" .. i
			d.tracks[key] = d.tracks.a
			table.insert(list, { id = key, nodes = {
				{ id = key.."frame", clip = true, n = 1, box = { x = 1100, y = 5, w = 320, h = 140 } },
				{ id = key, p = key.."frame", box = box },
			} })
		end
		assert(#render() == 3 and active.retained)
		for i = 30, 1, -1 do
			d.tracks["off" .. i] = nil
			table.remove(list)
		end
		d.tracks.p = d.tracks.a
		assert(render().id == "test" and not active.retained)
		named["design-lab.timeline.active"]:set(false)
		root.nodes[3].fill = { { live = "shader/gasfire" } }
		local mixed = render()
		assert(mixed[1].draw and not mixed[1].draw_item)
		assert(mixed[3].draw_item and not mixed[3].draw)
		root.nodes[3].fill = nil
	end
end
for k, v in index do
	check("shader/" .. k, v == "Shape")
end
check('shader/color-field\n\n{"u_colorA":"#ef0188","u_drift":0.12}')
check('glyph/shader/chrome-pro\nSpring\n{"u_speed":0.4}', true)
check("glyph/shader/chrome-pro\nLegacy\n{}", true)
assert(compiled >= 6)

-- Mixed Market-style board. Eighteen uses of a single program should
-- stay native. A drag on the unrelated screen keeps the same passes.
do
    local box = {x=3,y=5,w=144,h=84}
    local plain = {id="plain", nodes=table.create(1601, {id="text", box=box})}
    local repeated = {id="effects", nodes={}}
    for i=1,18 do
        repeated.nodes[i]={id=tostring(i),box=box, fill={{live="shader/aurora"}}}
    end
    local active, roots = {}, state({plain, repeated})
    roots.rev = 1
    roots.items = state({{}, {}})
    function roots:full() return plain end
    local render = G.board({id="test",view=state({x=0,y=0,zoom=1})},roots,active,"d")
    assert(#render()==37 and active["shader/aurora"])
    local live = {hide={plain=true}}
    roots.items:set({{live=live}, {}})
    local layers = render()
    assert(#layers==37 and active["shader/aurora"])
    local seen
    draw.draw_root = function(_, part, edit) assert(part==plain) seen=edit end
    layers[1].draw_item({}, {live=live})
    assert(seen==live)
    roots.items:set({{}, {live=live}})
    assert(render().id=="test", "drag through a GPU split uses transformed canvas")
end

-- When the last page arrives a mask/reference can still be decoding.
-- The first drawing must survive an empty plan and the next upload.
do
    local paint = {live="gif/pending"}
    local root = {id="cold", nodes={{id="photo",box={x=0,y=0,w=100,h=100},fill={paint}}}}
    local roots, active = state({root}), {}
    roots.rev, roots.opening, roots.items = 1,true,state({{}})
    local view=state({x=0,y=0,zoom=1})
    local timers={}
    local after = mock.after
    mock.after=function(_,f) table.insert(timers,f) end
    local layers = G.board({id="cold",view=view},roots,active,"d")
    assert(layers[1]().id=="cold-opening" and not layers[2]().id)
    roots.opening=false
    assert(not layers[2]().id and #timers==0 and layers[1]().id=="cold-opening")
    draw.images.pending={w=100,h=100}
    assert(#layers[2]()==3 and layers[1]().id=="cold-opening")
    while #timers>0 do table.remove(timers,1)() end
    assert(not layers[1]().id)
    mock.after=after
end
