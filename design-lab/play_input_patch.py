"""One hit traversal per Play pointer event (tab/play, after play_fast).

integrate(root, patch) with build.py's patch(root, path, replacements).

Vu's on_move walked the Screen's tree up to three times per pointer move:
Proto.reactions_at for the enter/leave/hover triggers, Proto.hit for the
click link and hover driver, and reactions_at again for the cursor's press
check. on_press walked it twice. Each walk is Proto.deepest over every node
(with a Scroll.shift per node) plus a parent walk.

Now one `scan_at` does Proto.deepest once and walks the parents once,
giving all three answers. Scroll offsets are looked up once per scroll
layer per event (Scroll.shift depends on the item only through its layer).
If a trigger fired while handling the move (a mouseEnter, mouseLeave or
hover reaction ran), the hit is taken again afterwards, exactly as before,
since the reaction may have changed what is shown.
"""

PATH = "tab/play"
MARK = "design-lab play_input"

# Inserted before triggers_move: after shift_of / plan_of / pos_of exist.
SCAN = """	-- (design-lab play_input: one hit traversal per pointer event. The
	-- deepest item under the point, then one walk up its parents, gives what
	-- Proto.reactions_at, Proto.hit and the cursor's press check each gave.)
	function dev.hit_shift(sd: any): (number) -> (number, number, number)
		local plan = plan_of(sd)
		local owner = plan.owner
		local memo: { [number]: { number } } = {}
		local function pos(s: number): (number, number)
			return pos_of(sd, s)
		end
		return function(i: number): (number, number, number)
			local li = owner[i]
			if li == nil then
				return 0, 0, 0
			end
			local m = memo[li]
			if not m then
				local dx, dy, r = Scroll.shift(plan, i, pos)
				m = { dx, dy, r }
				memo[li] = m
			end
			return m[1], m[2], m[3]
		end
	end
	-- { list = reactions_at's list, link, driver = Proto.hit's, press = a
	-- live press / mouseDown / mouseUp / drag reaction is under the point }
	function dev.scan_at(sd: any, x: number, y: number): any
		local root = sd.root
		local p = Proto.of_root(root)
		local nodes = root.nodes
		local list = {}
		local out: any = { list = list, link = nil, driver = nil, press = false }
		local i: number? = Proto.deepest(root, x, y, dev.hit_shift(sd))
		if i == 0 then
			return out
		end
		local by_driver, at = p.by_driver, p.at
		while i do
			local it = nodes[i]
			local ia = it.ia
			if ia then
				for _, a in ia do
					if Proto.live(a) then
						table.insert(list, { id = it.id, i = i, a = a })
						local on = a.on
						if on == "click" then
							if not out.link then
								out.link = { id = it.id, a = a, i = i }
							end
						elseif on == "press" or on == "mouseDown" or on == "mouseUp" or on == "drag" then
							out.press = true
						end
					end
				end
			end
			local d = by_driver[it.id]
			if d then
				out.driver = d
			end
			i = if it.p then at[it.p] else nil
		end
		return out
	end

"""

TRIG_START = "\tlocal function triggers_move(key: string?, x: number, y: number, lx: number, ly: number)\n"
TRIG_END = "\t-- A Screen shows: its afterDelay reactions start counting."

TRIG_NEW = (
    SCAN
    + """	-- Returns the scan of `key` at (x, y) taken for the triggers, and
	-- whether a reaction was started (then what's shown may have changed).
	local function triggers_move(key: string?, x: number, y: number, lx: number, ly: number): (any?, boolean)
		last_pt[1], last_pt[2] = lx, ly
		hover_left(lx, ly)
		local now: { [string]: { any } } = {}
		local scan: any = nil
		local acted = false
		if key then
			scan = dev.scan_at(slot_data[key], x, y)
			for _, l in scan.list do
				local on = l.a.on
				if on == "mouseEnter" or on == "mouseLeave" or on == "hover" then
					local ls = now[l.id]
					if not ls then
						ls = {}
						now[l.id] = ls
					end
					table.insert(ls, l)
				end
			end
		end
		for id, u in under do
			if not now[id] then
				under[id] = nil
				for _, l in u.ls do
					if l.a.on == "mouseLeave" then
						acted = true
						fire(l, l.a.ms, function()
							return under[id] == nil
						end)
					end
				end
			end
		end
		for id, ls in now do
			if not under[id] then
				local u = { key = key, ls = ls }
				under[id] = u
				for _, l in ls do
					if l.a.on == "mouseEnter" then
						acted = true
						fire(l, l.a.ms, function()
							return under[id] == u
						end)
					elseif l.a.on == "hover" then
						acted = true
						hold("hover", l, key :: string, lx, ly)
					end
				end
			end
		end
		return scan, acted
	end

"""
)

MOVE_OLD = """		local key, x, y = to_screen(e.local_x, e.local_y)
		triggers_move(key, x, y, e.local_x, e.local_y)
		if not key then"""
MOVE_NEW = """		local key, x, y = to_screen(e.local_x, e.local_y)
		local scan, acted = triggers_move(key, x, y, e.local_x, e.local_y)
		if not key then"""

HIT_OLD = """		local link, d = Proto.hit(slot_data[key].root, x, y, shift_of(slot_data[key]))
		local c = if link then "pointer" else "default"
		if not link then
			for _, l in Proto.reactions_at(slot_data[key].root, x, y, shift_of(slot_data[key])) do
				local on = l.a.on
				if on == "press" or on == "mouseDown" or on == "mouseUp" or on == "drag" then
					c = "pointer"
					break
				end
			end
		end"""
HIT_NEW = """		-- (design-lab play_input: the triggers' scan, unless one ran)
		if acted or not scan then
			scan = dev.scan_at(slot_data[key], x, y)
		end
		local link, d = scan.link, scan.driver
		local c = if link or scan.press then "pointer" else "default\""""

PRESS_OLD = """		local link, d = Proto.hit(slot_data[key].root, x, y, shift_of(slot_data[key]))
		pressed = { key = key, link = link, d = d, lx = e.local_x, ly = e.local_y }
		do
			local list = Proto.reactions_at(slot_data[key].root, x, y, shift_of(slot_data[key]))"""
PRESS_NEW = """		local scan = dev.scan_at(slot_data[key], x, y) -- (design-lab play_input)
		local link, d = scan.link, scan.driver
		pressed = { key = key, link = link, d = d, lx = e.local_x, ly = e.local_y }
		do
			local list = scan.list"""


def integrate(root, patch):
    text = (root / (PATH + ".luau")).read_text()
    if MARK in text:
        raise ValueError("tab/play: play_input already applied")
    if "design-lab play_fast" not in text:
        raise ValueError("tab/play: apply play_fast before play_input")
    patch(
        root,
        PATH,
        [
            ((TRIG_START, TRIG_END), TRIG_NEW),
            (MOVE_OLD, MOVE_NEW),
            (HIT_OLD, HIT_NEW),
            (PRESS_OLD, PRESS_NEW),
            # Nonzero alpha forced every spare screen, driver and smart
            # transition base through the compositor even when invisible.
            # Keep the mounted input state. show() and transitions set
            # the visible opacity explicitly when promoting a slot.
            ("local OV_SPARE = 0.0004", "local OV_SPARE = 0"),
            ("anime.utils.set(sd.el, { x = 0, y = 0, opacity = 0.002 })",
             "anime.utils.set(sd.el, { x = 0, y = 0, opacity = 0 })"),
            ("opacity = if sd.spare then 0.002 else 1,",
             "opacity = if sd.spare then 0 else 1,"),
            ("opacity = if sd.spare then (if sd.ov then OV_SPARE else 0.002) else 1,",
             "opacity = if sd.spare then (if sd.ov then OV_SPARE else 0) else 1,"),
        ],
    )
