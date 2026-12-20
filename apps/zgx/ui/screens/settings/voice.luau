-- Settings → Voice: dictation, as the shipping app's page has it (crates/ui dictation/model.rs): turning it on downloads the speech model the first time, then the

local host = require("@app/screens/settings/host")
local ds = require("@ds")
local toast = require("@ds/toast")
local Shortcut = require("@ds/shortcut_recorder")
local prefs = require("@app/screens/settings/prefs")
local people = require("@ds/people")
local search = require("@app/screens/settings/search")
local visits = require("@app/screens/settings/visits")
local keys = require("@app/screens/shell/keys")
local dictation = require("@app/screens/chat/dictation")
local voice_cloud = require("@app/screens/settings/voice_cloud")

local M = {}

M.ID = "voice"
M.TITLE = "Voice"
local SHORTCUT = "shell.dictate"

search.index(M.ID, ui.t("settings.voice.title"), ui.t("settings.voice.terms"), {
	{ key = "dictation", title = ui.t("settings.voice.dictation.label") },
	{ key = "provider", title = ui.t("settings.voice.provider.title") },
	{ key = "api_key", title = ui.t("settings.voice.provider.api_key.label") },
	{ key = "microphone", title = ui.t("settings.voice.microphone") },
	{ key = "shortcut", title = ui.t("settings.voice.shortcut.label") },
	{ key = "model", title = ui.t("settings.voice.model.title") },
})

local models = ui.state("settings_voice_models", {} :: { any })
local supported = ui.state("settings_voice_supported", true)
local function chosen(): any?
	local list, want = models:get(), prefs.dictation_model:get()
	for _, m in list do
		if m.id == want then return m end
	end
	return list[1]
end
local installed = ui.computed(function(): boolean
	local m = chosen()
	return m ~= nil and m.installed
end)
local size = ui.computed(function(): number
	local m = chosen()
	return if m then m.size else 0
end)
local inputs = ui.state("settings_voice_inputs", {} :: { any })
local on = ui.state("settings_voice_on", false)

local cloud_key = ui.state("settings_voice_cloud_key", "")
local cloud_model = ui.state("settings_voice_cloud_model", "")
local cloud_url = ui.state("settings_voice_cloud_url", "")
local cloud_synced = ui.state("settings_voice_cloud_synced", "")

local function trim(text: string): string
	return string.match(text, "^%s*(.-)%s*$") or text
end
local function chosen_provider(): any?
	local id = prefs.dictation_provider:get()
	if id == voice_cloud.LOCAL then
		return nil
	end
	return voice_cloud.find(id)
end
local is_cloud = ui.computed(function(): boolean
	return prefs.dictation_provider:get() ~= voice_cloud.LOCAL
end)
local is_custom = ui.computed(function(): boolean
	local id = prefs.dictation_provider:get()
	if id == voice_cloud.LOCAL then
		return false
	end
	for _, p in voice_cloud.providers:get() do
		if p.id == id then
			return p.allow_base_url_edit == true
		end
	end
	return false
end)
ui.effect(function()
	local id = prefs.dictation_provider:get()
	voice_cloud.providers:get()
	local p = if id ~= voice_cloud.LOCAL then voice_cloud.find(id) else nil
	local stamp = `{id}:{p ~= nil}`
	if cloud_synced:peek() ~= stamp then
		cloud_synced:set(stamp)
		cloud_key:set(voice_cloud.key(id))
		cloud_model:set(if p then voice_cloud.model(p) else "")
		cloud_url:set(if p then voice_cloud.base_url(p) else "")
	end
end)
local function save_cloud_fields()
	local id = prefs.dictation_provider:peek()
	if id == voice_cloud.LOCAL then
		return
	end
	local p = voice_cloud.find(id)
	voice_cloud.set_key(id, trim(cloud_key:peek()))
	if p then
		voice_cloud.set_model(id, trim(cloud_model:peek()))
		if p.allow_base_url_edit then
			voice_cloud.set_base_url(id, trim(cloud_url:peek()))
		end
	end
end

local function refresh()
	host.call("dictation.call", { op = "status" }):after(function(s: any)
		ui.batch(function()
			models:set(s.models or {})
			supported:set(s.supported ~= false)
			voice_cloud.from_status(s)
		end)
		local id = prefs.dictation_provider:peek()
		if id ~= voice_cloud.LOCAL then
			voice_cloud.ensure(voice_cloud.find(id))
		end
	end, function() end)
	host.call("dictation.call", { op = "inputs" }):after(function(list: any)
		inputs:set(list)
	end, function() end)
end
local function refused(err: any)
	toast.show {
		title = ui.t("settings.voice.couldnt"):get(),
		body = if type(err) == "table" and err.message then tostring(err.message) else nil,
		tone = "warning",
	}
end
local function mb(bytes: number): string
	return string.format("%.0f", bytes / 1e6)
end
local function weight(bytes: number): string
	return if bytes >= 1e9
		then ui.t("settings.voice.model.gb", { n = string.format("%.1f", bytes / 1e9) }):get()
		else ui.t("settings.voice.model.mb", { n = mb(bytes) }):get()
end

local fetching = ui.state("settings_voice_fetching", "")
local switching = ui.state("settings_voice_switching", false)
local usable = ui.computed(function(): boolean
	local id = prefs.dictation_provider:get()
	if id ~= voice_cloud.LOCAL then
		for _, p in voice_cloud.providers:get() do
			if p.id == id then
				return voice_cloud.ready(p)
			end
		end
		return false
	end
	if installed:get() then return true end
	if prefs.dictation_upgrade:get() == "" then return false end
	for _, m in models:get() do
		if m.installed then return true end
	end
	return false
end)
local function replacing(): boolean
	if prefs.dictation_provider:get() ~= voice_cloud.LOCAL then
		return false
	end
	local id, d = prefs.dictation_upgrade:get(), dictation.download:get()
	return id ~= "" and not (d.id == id and d.phase == "download_failed")
end
ui.effect(function()
	local now = (prefs.dictation:get() and (usable:get() or replacing())) or (switching:get() and fetching:get() ~= "")
	if on:peek() ~= now then
		on:set(now)
	end
end)
ui.effect(function()
	local s = dictation.download:get()
	if s.phase == "downloading" and s.id and fetching:peek() == "" then
		fetching:set(s.id)
	end
	local id = fetching:peek()
	if s.phase == "downloading" or id == "" then
		return
	end
	ui.batch(function()
		fetching:set("")
		switching:set(false)
		if s.upgrade then
			return
		elseif s.phase == "ready" then
			prefs.dictation_model:set(id)
			prefs.dictation:set(true)
		elseif s.phase == "download_failed" then
			refused({ message = s.error })
		end
	end)
	refresh()
end)
local function download(id: string, from_switch: boolean?)
	ui.batch(function()
		fetching:set(id)
		switching:set(from_switch == true)
	end)
	host.call("dictation.call", { op = "download", model = id }):after(function() end, function(err: any)
		ui.batch(function()
			fetching:set("")
			switching:set(false)
		end)
		refused(err)
	end)
end
local function cancel_download()
	host.call("dictation.call", { op = "cancel_download" }):after(function() end, refused)
end
local function flip(want: boolean)
	save_cloud_fields()
	local id = prefs.dictation_provider:peek()
	if id ~= voice_cloud.LOCAL then
		local p = voice_cloud.find(id)
		local problem = voice_cloud.problem(p)
		if want and problem then
			refused({ message = problem })
			return
		end
		prefs.dictation:set(want)
		return
	end
	local m = chosen()
	local upgrading = prefs.dictation_upgrade:peek() ~= ""
	if fetching:peek() ~= "" and (switching:peek() or upgrading) and not want then
		cancel_download()
		if upgrading then
			prefs.dictation:set(false)
		end
	elseif usable:peek() or not want then
		prefs.dictation:set(want)
	elseif m then
		download(m.id, true)
	end
end
local function remove(id: string)
	host.call("dictation.call", { op = "remove", model = id }):after(function()
		local list = table.clone(models:peek())
		for i, m in list do
			if m.id == id then
				list[i] = table.clone(m)
				list[i].installed, list[i].present = false, false
			end
		end
		ui.batch(function()
			local was = chosen()
			models:set(list)
			if was and was.id == id then
				local other: any = nil
				for _, m in list do
					if m.installed then other = m; break end
				end
				if other then
					prefs.dictation_model:set(other.id)
				else
					prefs.dictation:set(false)
				end
			end
		end)
	end, refused)
end

local function row(key: string, props: any): Node
	return search.anchor(key, ds.Settings.Row(props))
end
local function microphones(): { any }
	local saved = prefs.dictation_input:get()
	local options = { { value = "system", label = ui.t("settings.voice.system_default"):get() } }
	local listed = saved == "system"
	for _, d in inputs:get() do
		table.insert(options, { value = d.id, label = d.name })
		listed = listed or d.id == saved
	end
	if not listed then
		table.insert(options, { value = saved, label = ui.t("settings.voice.disconnected"):get() })
	end
	return options
end

local function about(m: any): string
	if not supported:get() then
		return ui.t("settings.voice.model.unsupported"):get()
	end
	return ui.t(if m.slow then "settings.voice.model.about_slow" else "settings.voice.model.about", { size = weight(m.size), n = #(m.languages or {}) }):get()
end
local function spoken(m: any): string
	local names = {}
	for _, code in m.languages or {} do
		if code ~= "" then
			table.insert(names, ui.t(`settings.voice.language.{code}`):get())
		end
	end
	table.sort(names)
	return table.concat(names, ui.t("settings.voice.model.separator"):get())
end
local function model_action(m: () -> any?): Node
	local function getting(): boolean
		local now = m()
		return now ~= nil and fetching:get() == now.id
	end
	return ui.row {
		gap = "$space.2",
		ui.show(getting, ds.Button { ui.t("common.cancel"), tone = "secondary", size = "sm", on_click = cancel_download }),
		ui.show(function(): boolean
			local now = m()
			return now ~= nil and not getting() and not now.installed and supported:get()
		end, ds.Button {
			ui.t("settings.voice.model.download"), tone = "secondary", size = "sm",
			disabled = function(): boolean return fetching:get() ~= "" end,
			on_click = function() download(m().id) end,
		}),
		ui.show(function(): boolean
			local now = m()
			return now ~= nil and not getting() and (now.installed or now.present == true)
		end, ds.Button {
			ui.t("settings.voice.model.remove"), tone = "secondary", size = "sm",
			on_click = function() remove(m().id) end,
		}),
	}
end
local function progress(m: any): string?
	local s = dictation.download:get()
	if fetching:get() ~= m.id or s.phase ~= "downloading" then
		return nil
	end
	return ui.t("settings.voice.model.downloading", { done = weight(s.bytes or 0), total = weight(s.total or m.size) }):get()
end

local function holds(): string
	local m = chosen()
	return if m and m.memory then weight(m.memory) else ""
end
local function name(): string
	local m = chosen()
	return if m then m.name else ""
end
local keep_choices = {
	{ value = 0, key = "settings.voice.keep.instant" },
	{ value = 15, key = "settings.voice.keep.s15" },
	{ value = 60, key = "settings.voice.keep.m1" },
	{ value = 300, key = "settings.voice.keep.m5" },
	{ value = 900, key = "settings.voice.keep.m15" },
	{ value = 3600, key = "settings.voice.keep.h1" },
	{ value = -1, key = "settings.voice.keep.always" },
}
local cleans = ui.computed(function(): boolean
	local m = chosen()
	return m ~= nil and m.installed and m.clean == true
end)
local function keep_row(): Node
	return ui.show(installed, ds.Settings.Group {
		ui.show(cleans, ds.Settings.Row {
			label = ui.t("settings.voice.clean.label"),
			description = ui.t("settings.voice.clean.description"),
			control = ds.Switch { value = prefs.dictation_clean, label = ui.t("settings.voice.clean.label") },
		}),
		ds.Settings.Row {
			label = ui.t("settings.voice.keep.label"),
			description = function(): string
				return ui.t("settings.voice.keep.description", { name = name(), memory = holds() }):get()
			end,
			control = ds.Select {
				value = prefs.dictation_keep,
				name = ui.t("settings.voice.keep.label"),
				options = function(): { any }
					local list = {}
					for _, c in keep_choices do
						table.insert(list, { value = c.value, label = ui.t(c.key):get() })
					end
					return list
				end,
				w = 200,
			},
		},
	})
end

local ROUND = { moondream = true }
local function marks(list: { string }, size: number): Node
	local overlap = math.floor(size * 0.3)
	local cut = { x = size - overlap + size / 2, r = size / 2 + 1.5 }
	local items: { Node } = {}
	for i, name in list do
		local whole = ROUND[name] == true
		local held: { [any]: any } = {
			w = size,
			h = size,
			shrink = 0,
			rounded = "$radius.full",
			overflow = "hidden",
			items = "center",
			justify = "center",
			bg = if whole then nil else "$zeron.mark.bg",
			border = if whole then nil else 1,
			border_color = if whole then nil else "$zeron.mark.border",
			ds.Mark { name = name, size = if whole then size else size * 0.62, bare = true },
		}
		if i < #list then
			people.cut_into(held, size, cut)
		end
		table.insert(items, ui.div {
			shrink = 0,
			ml = if i == 1 then 0 else ui.raw(-overlap, "marks overlap by a third, as faces do"),
			ui.column(held),
		})
	end
	return ui.row { shrink = 0, items = "center", table.unpack(items) }
end
local function lead(m: () -> any): Node?
	local list = m().marks or {}
	if #list == 0 then return nil end
	local size = 32
	return ui.row {
		w = ui.raw(2 * size - math.floor(size * 0.3), "two overlapping marks, on every row"),
		shrink = 0,
		marks(list, size),
	}
end

local function model_rows(): Node
	return search.anchor("model", ds.Settings.Section {
		title = ui.t("settings.voice.model.title"),
		ds.Settings.Each(models, function(_, _, now: any): Node
			local function m(): any return now:get() end
			local function in_use(): boolean
				local active = chosen()
				return active ~= nil and active.id == m().id and m().installed
			end
			return ds.Settings.Row {
				lead = lead(m),
				label = function(): string return m().name end,
				badge = ui.show(in_use, ds.Badge { ui.t("settings.voice.model.in_use"), size = "sm" }),
				description = function(): string return progress(m()) or about(m()) end,
				detail = function(): string? return spoken(m()) end,
				control = ui.row {
					gap = "$space.2",
					items = "center",
					ui.show(function(): boolean return m().installed and not in_use() end, ds.Button {
						ui.t("settings.voice.model.use"), tone = "secondary", size = "sm",
						on_click = function() prefs.dictation_model:set(m().id) end,
					}),
					model_action(m),
				},
			}
		end, { key = function(m: any): string return m.id end }),
		keep_row(),
	})
end

local function provider_row(): Node
	return search.anchor("provider", ds.Settings.Row {
		label = ui.t("settings.voice.provider.title"),
		description = function(): string
			local id = prefs.dictation_provider:get()
			if id == voice_cloud.LOCAL then
				return ui.t("settings.voice.provider.description_local"):get()
			end
			local p = voice_cloud.find(id)
			if not p then
				return ui.t("settings.voice.provider.unknown"):get()
			end
			return ui.t("settings.voice.provider.description_cloud", { provider = voice_cloud.label(p) }):get()
		end,
		control = ds.Select {
			value = prefs.dictation_provider,
			name = ui.t("settings.voice.provider.title"),
			options = function(): { any }
				local list = { { value = voice_cloud.LOCAL, label = ui.t("settings.voice.provider.local"):get() } }
				for _, p in voice_cloud.providers:get() do
					table.insert(list, { value = p.id, label = voice_cloud.label(p) })
				end
				return list
			end,
			on_change = function(value: string)
				voice_cloud.choose(value)
			end,
			w = 220,
		},
	})
end

local function cloud_rows(): Node
	local function provider_label(): string
		local p = chosen_provider()
		return if p then voice_cloud.label(p) else ui.t("settings.voice.provider.unknown"):get()
	end
	local api_key = search.anchor("api_key", ds.Settings.Row {
		label = ui.t("settings.voice.provider.api_key.label"),
		description = function(): string
			return ui.t("settings.voice.provider.api_key.description", { provider = provider_label() }):get()
		end,
		badge = ui.show(function(): boolean
			local p = chosen_provider()
			return p ~= nil and p.api_key_url ~= nil
		end, ds.Button {
			tone = "ghost",
			size = "sm",
			on_click = function()
				local p = chosen_provider()
				if p and p.api_key_url then
					host.invoke("open_url", p.api_key_url)
				end
			end,
			ds.Icon { name = "arrow-up-right", size = 12 },
			ui.t("settings.voice.provider.get_key"),
		}),
		stacked = true,
		control = ds.TextField {
			value = cloud_key,
			name = ui.t("settings.voice.provider.api_key.label"),
			placeholder = ui.t("settings.voice.provider.api_key.placeholder"),
			password = true,
			w_full = true,
			on_commit = function(text: string)
				local id = prefs.dictation_provider:peek()
				if id ~= voice_cloud.LOCAL then
					local value = trim(text)
					voice_cloud.set_key(id, value)
					cloud_key:set(value)
				end
			end,
		},
	})
	local model = ds.Settings.Row {
		label = ui.t("settings.voice.provider.model.label"),
		stacked = true,
		control = ui.column {
			w_full = true,
			ui.show(is_custom, ds.TextField {
				value = cloud_model,
				name = ui.t("settings.voice.provider.model.label"),
				placeholder = ui.t("settings.voice.provider.model.placeholder"),
				w_full = true,
				on_commit = function(text: string)
					local id = prefs.dictation_provider:peek()
					if id ~= voice_cloud.LOCAL then
						local value = trim(text)
						voice_cloud.set_model(id, value)
						cloud_model:set(value)
					end
				end,
			}),
			ui.show(function(): boolean
				local p = chosen_provider()
				return p ~= nil and p.allow_model_edit ~= true
			end, ds.Select {
				value = cloud_model,
				name = ui.t("settings.voice.provider.model.label"),
				w_full = true,
				options = function(): { any }
					local p = chosen_provider()
					local list = {}
					for _, item in (if p then p.models or {} else {}) do
						table.insert(list, { value = item, label = item })
					end
					return list
				end,
				on_change = function(value: any)
					local id = prefs.dictation_provider:peek()
					if id ~= voice_cloud.LOCAL then
						voice_cloud.set_model(id, tostring(value))
					end
				end,
			}),
		},
	}
	local endpoint = ds.Settings.Row {
		label = ui.t("settings.voice.provider.endpoint.label"),
		description = ui.t("settings.voice.provider.endpoint.description"),
		stacked = true,
		control = ds.TextField {
			value = cloud_url,
			name = ui.t("settings.voice.provider.endpoint.label"),
			placeholder = "http://localhost:8000/v1",
			inputmode = "url",
			w_full = true,
			on_commit = function(text: string)
				local id = prefs.dictation_provider:peek()
				if id ~= voice_cloud.LOCAL then
					local value = trim(text)
					voice_cloud.set_base_url(id, value)
					cloud_url:set(value)
				end
			end,
		},
	}
	return ui.show(is_cloud, ds.Settings.Group {
		ui.column {
			w_full = true,
			api_key,
			ds.Settings.Rule(),
			model,
			ds.Settings.Later(function(): boolean
				return is_custom:get()
			end, endpoint),
		},
	})
end

function M.view(): Node
	visits.once(M.ID, refresh)
	return ds.Settings.Page {
		title = ui.t("settings.voice.title"),
		description = ui.t("settings.voice.description"),
		ds.Settings.Section {
			ds.Settings.Group {
				row("dictation", {
					label = ui.t("settings.voice.dictation.label"),
					description = function(): string
						if is_cloud:get() then
							local problem = voice_cloud.problem(chosen_provider())
							if problem then
								return problem
							end
							return ui.t("settings.voice.dictation.description"):get()
						end
						if not supported:get() then
							return ui.t("settings.voice.model.unsupported"):get()
						elseif not usable:get() then
							return ui.t("settings.voice.dictation.needs_download", { total = weight(size:get()) }):get()
						end
						return ui.t("settings.voice.dictation.description"):get()
					end,
					control = ds.Switch { value = on, label = ui.t("settings.voice.dictation.label"), on_change = flip },
				}),
				search.anchor(
					"microphone",
					ui.div {
						w_full = true,
						opacity = function()
							return if on:get() then 1 else "$zeron.disabled"
						end,
						disabled = function()
							return not on:get()
						end,
						ds.Settings.Row {
							label = ui.t("settings.voice.microphone"),
							control = ds.Select { value = prefs.dictation_input, options = microphones, name = ui.t("settings.voice.microphone"), w = 200 },
						},
					}
				),
				row("shortcut", {
					label = ui.t("settings.voice.shortcut.label"),
					description = ui.t("settings.voice.shortcut.description"),
					control = Shortcut.Recorder {
						value = function(): string
							return keys.combo(SHORTCUT)
						end,
						label = ui.t("settings.voice.shortcut.label") :: any,
						on_change = function(combo: string)
							local owner = keys.owner(combo, SHORTCUT)
							local taken = if owner then keys.get(owner) else nil
							if owner then
								refused({ message = ui.t("settings.shortcuts.taken", { keys = Shortcut.shown(combo), name = if taken then keys.title(taken) else owner }):get() })
								return
							end
							keys.bind(SHORTCUT, combo)
						end,
					},
				}),
			},
		},
		ds.Settings.Section {
			title = ui.t("settings.voice.transcription.title"),
			ds.Settings.Group { provider_row() },
			cloud_rows(),
		},
		ui.show(function(): boolean
			return not is_cloud:get()
		end, model_rows()),
	}
end

return M
