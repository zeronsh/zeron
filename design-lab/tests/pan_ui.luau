--!nonstrict
-- A fake zgx `ui` for pan_harness.luau. pan_test.py puts this file at the
-- plugin root of a scratch copy and makes each module that reads the global
-- `ui` require it instead (required modules see no globals under the luau CLI).
-- `mode`: aux (on_aux_press and on_aux_release), half (only on_aux_press) or
-- none (neither, as ZGX 72036e0). Set it before the canvas module loads.

local M = { mode = "aux", overlays = {} }

local function state(v)
	local s = { v = v }
	function s:get()
		return self.v
	end
	function s:peek()
		return self.v
	end
	function s:set(x)
		self.v = x
	end
	return s
end
M.state = state

local function node(kind)
	return function(props, ...)
		return { kind = kind, props = props }
	end
end
local fake = {
	use_state = state,
	state = function(_key, v)
		return state(v)
	end,
	-- (zeron.store and ui.persist read these: lane 04's cam_prefs)
	shared = function(_key, v)
		return state(v)
	end,
	persist = function(_key, v)
		return state(v)
	end,
	invoke = function(_name, _arg) end,
	computed = function(f)
		return { get = f, peek = f }
	end,
	effect = function(_f) end,
	on_cleanup = function(_f) end,
	after = function(_ms, _f) end,
	-- (a host call that never answers: zeron.service():call, offline)
	call = function(_name, _arg)
		local pending = {}
		function pending.after(self, _ok, _failed)
			return self
		end
		return pending
	end,
	now = function()
		return 0
	end,
	ref = function()
		return state(nil)
	end,
	modifiers = { shift = state(false), control = state(false), alt = state(false), meta = state(false) },
	overlay = function(props)
		if type(props) == "table" then
			if M.mode ~= "aux" and props.on_aux_release ~= nil then
				error("unknown property `on_aux_release`")
			end
			if M.mode == "none" and props.on_aux_press ~= nil then
				error("unknown property `on_aux_press`")
			end
			table.insert(M.overlays, props)
		end
		return { kind = "overlay", props = props }
	end,
	component = function(f)
		return function(props)
			return { kind = "component", fn = f, props = props }
		end
	end,
}
M.ui = setmetatable(fake, {
	__index = function(_t, k)
		return node(k)
	end,
})
return M
