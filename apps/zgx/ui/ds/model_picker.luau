local control = require("@self/control")
local Dropdown = require("@self/dropdown")
local Mark = require("@self/mark")
local AgentMark = require("@self/agent_mark")
local EffortSlider = require("@self/effort_slider")
local Switch = require("@self/switch")
local Icon = require("@self/icon")
local icon_button = require("@self/icon_button")
local IconButton = icon_button.IconButton
local Menu = require("@self/menu")
local FadeText = require("@self/fade_text")
local Tooltip = require("@self/tooltip")
local PrivateText = require("@self/private_text")
local context_usage = require("@self/context_usage")
local locale = require("@self/locale")
local Text = require("@self/text")
local motion = require("@self/motion")
local Tabs = require("@self/tabs")

-- How wide a chosen option's name and an account's run, and the agents' tab bar.
local OPTION_MAX = 120
local ACCOUNT_MAX = 128
local TAB_BAR = 36

export type Harness = { id: string, label: string, mark: Mark.Name, icon: string?, status: string?, error: string?, auto: boolean? }
export type Choice = { id: string, label: string }
export type Option = { id: string, label: string, default: string, choices: { Choice } }
export type Provider = { id: string, name: string }
export type Model = {
	value: string,
	label: string,
	harness: string,
	provider: Provider?,
	efforts: { EffortSlider.Level }?,
	effort: string?,
	fast: boolean?,
	options: { Option }?,
	default: boolean?,
}
export type Account = {
	id: string,
	email: string,
	plan: string?,
	used: number?,
	detail: string,
	active: boolean,
	can_switch: boolean,
}
export type AccountGroup = { name: string, add: string?, on_add: (() -> ())? }
export type Props = {
	accounts: ((harness: string, model: string, provider: string?) -> { Account }?)?,
	account_group: ((harness: string, provider: string?) -> AccountGroup?)?,
	on_account: ((harness: string, id: string) -> ())?,
	on_accounts_open: (() -> ())?,
	model: State<string?>,
	effort: State<string?>,
	fast: State<boolean>?,
	options: State<{ [string]: string }>?,
	loading: (() -> boolean)?,
	model_label: (() -> string?)?,
	default_model: (() -> string?)?,
	harnesses: { Harness } | State<{ Harness }> | () -> { Harness },
	models: { Model } | State<{ Model }> | () -> { Model },
	tone: Dropdown.Tone?,
	label: string?,
	placement: { side: string?, align: string?, offset: number? }?,
	fit: boolean?,
	on_height: ((height: number) -> ())?,
	-- The panel read bottom up (opening above its trigger).
	bottom_up: boolean?,
	favorites: State<{ [string]: boolean }>?,
	open_with: State<number>?,
	showing: State<boolean>?,
	fold: (() -> number)?,
	-- Called as the panel opens (the catalog asked after again: an agent
	-- short of models looked at once more, in the background).
	on_open: (() -> ())?,
	-- An agent whose models couldn't be looked up, asked again (its tab's
	-- "Retry"); one signed out, its sign-in (its tab's "Sign in"). Without
	-- them, its tab says why and offers nothing.
	on_retry: ((harness: string) -> ())?,
	on_sign_in: ((harness: string) -> ())?,
}

local LEAD = "lead"
-- A model's options, in order: the lead first (Zeron's `card_order`),
-- then the rest as the agent lists them.
local function ordered(m: Model): { Option }
	local out: { Option } = {}
	for _, o in m.options or {} do
		if o.id == LEAD then
			table.insert(out, o)
		end
	end
	for _, o in m.options or {} do
		if o.id ~= LEAD then
			table.insert(out, o)
		end
	end
	return out
end
local STARRED = "*starred"

local FAVORITES = ui.persist("model_favorites", {} :: { [string]: boolean })

local function read(given: any): any
	local out: any
	if type(given) == "function" then
		local call: () -> any = given
		out = call()
	elseif type(given) == "userdata" then
		local state: State<any> = given
		out = state:get()
	else
		out = given
	end
	return if type(out) == "table" then out else {}
end

return ui.component(function(props: Props): Node
	local function harness_list(): { Harness }
		local raw = read(props.harnesses) :: { Harness }
		local n = #raw
		if n == 0 then
			return raw
		end
		if n == 1 then
			local first = raw[1]
			if type(first) == "table" and first.id ~= nil then
				return raw
			end
		end
		local dirty = false
		if n <= 8 then
			for i = 1, n do
				local h = raw[i]
				if type(h) ~= "table" or h.id == nil then
					dirty = true
					break
				end
				for j = 1, i - 1 do
					if raw[j].id == h.id then
						dirty = true
						break
					end
				end
				if dirty then
					break
				end
			end
		else
			local check: { [string]: boolean } = {}
			for i = 1, n do
				local h = raw[i]
				if type(h) ~= "table" or h.id == nil or check[h.id] then
					dirty = true
					break
				end
				check[h.id] = true
			end
		end
		if not dirty then
			return raw
		end
		local out: { Harness } = {}
		local seen: { [string]: boolean } = {}
		for i = 1, n do
			local h = raw[i]
			if type(h) == "table" and h.id ~= nil and not seen[h.id] then
				seen[h.id] = true
				table.insert(out, h)
			end
		end
		return out
	end
	local model_list = ui.computed(function(): { Model }
		local raw = read(props.models) :: { Model }
		local n = #raw
		if n == 0 then
			return raw
		end
		if n == 1 then
			local first = raw[1]
			if type(first) == "table" and first.value ~= nil then
				return raw
			end
		end
		local seen: { [string]: boolean } = {}
		local dirty = false
		for i = 1, n do
			local m = raw[i]
			if type(m) ~= "table" or m.value == nil or seen[m.value] then
				dirty = true
				break
			end
			seen[m.value] = true
		end
		if not dirty then
			return raw
		end
		table.clear(seen)
		local out: { Model } = {}
		for i = 1, n do
			local m = raw[i]
			if type(m) == "table" and m.value ~= nil and not seen[m.value] then
				seen[m.value] = true
				table.insert(out, m)
			end
		end
		return out
	end)
	local by_id = ui.computed(function(): { [string]: Model }
		local out: { [string]: Model } = {}
		for _, m in model_list:get() do
			out[m.value] = m
		end
		return out
	end)
	-- The agents with at least one model.
	local stocked = ui.computed(function(): { [string]: boolean }
		local out: { [string]: boolean } = {}
		for _, m in read(props.models) :: { Model } do
			out[m.harness] = true
		end
		return out
	end)
	local agents = ui.computed(function(): { [string]: Harness }
		local out: { [string]: Harness } = {}
		for _, h in harness_list() do
			out[h.id] = h
		end
		return out
	end)
	local function shown_id(): string?
		local v = props.model:get()
		if v == nil and props.default_model then
			return props.default_model()
		end
		return v
	end
	local function current(): Model?
		return by_id:get()[shown_id() or ""]
	end
	local function chosen_agent(): Harness?
		local m = current()
		local id = if m then m.harness else string.match(shown_id() or "", "^([^/]+)/")
		return if id then agents:get()[id] else nil
	end
	local function own_effort(m: Model): string?
		if not m.efforts or #m.efforts == 0 then
			return nil
		end
		return m.effort or m.efforts[math.ceil(#m.efforts / 2)].value
	end
	local function shown_effort(): string?
		local e = props.effort:get()
		if e == nil then
			local m = current()
			return if m then own_effort(m) else nil
		end
		return e
	end
	local shown_model = ui.use_state(shown_id())
	local shown_level = ui.use_state(shown_effort())
	ui.effect(function()
		local v = shown_id()
		if shown_model:peek() ~= v then
			shown_model:set(v)
		end
	end)
	ui.effect(function()
		local e = shown_effort()
		if shown_level:peek() ~= e then
			shown_level:set(e)
		end
	end)
	local function named(): string?
		if current() ~= nil or not props.model_label then
			return nil
		end
		local said = props.model_label()
		return if said and said ~= "" then said else nil
	end
	local bottom_up = props.bottom_up == true
	local function chosen(opt: Option): Choice
		local picks = if props.options then props.options:get() else {}
		local id = picks[opt.id] or opt.default
		for _, c in opt.choices do
			if c.id == id then
				return c
			end
		end
		return opt.choices[1] or { id = opt.default, label = "" }
	end
	local function pick(opt: Option, choice: string)
		if not props.options then
			return
		end
		local now = table.clone(props.options:peek())
		now[opt.id] = if choice == opt.default then nil else choice
		props.options:set(now)
	end
	local favorites: State<{ [string]: boolean }> = props.favorites or FAVORITES
	local function starred(value: string): boolean
		return favorites:get()[value] == true
	end
	-- Whether a model in the catalog is starred.
	local function any_starred(): boolean
		local known = by_id:peek()
		for value, on in favorites:peek() do
			if on and known[value] then
				return true
			end
		end
		return false
	end
	local function toggle_star(value: string)
		local now = table.clone(favorites:peek())
		now[value] = if now[value] then nil else true
		favorites:set(now)
	end
	-- The tab shown: the one picked since the panel opened (opening out, the
	-- starred models, when there are any), else the chosen model's agent.
	local tab = ui.use_state(nil :: string?)
	local expanded = ui.use_state(false)
	local function viewed(): string
		local t = tab:get()
		if t then
			return t
		end
		local agent = chosen_agent()
		if agent then
			return agent.id
		end
		local first = harness_list()[1]
		return if first then first.id else STARRED
	end
	local function levels(): { EffortSlider.Level }
		local m = current()
		return if m and m.efforts then m.efforts else {}
	end

	ui.effect(function()
		local m = current()
		if not m or not m.efforts or #m.efforts == 0 or props.model:get() == nil then
			return
		end
		local e = props.effort:peek()
		for _, l in m.efforts do
			if l.value == e then
				return
			end
		end
		props.effort:set(own_effort(m))
	end)

	local items = ui.computed(function(): { Dropdown.Item }
		local out: { Dropdown.Item } = {}
		local by_agent = agents:get()
		for _, m in model_list:get() do
			local agent = by_agent[m.harness]
			table.insert(out, {
				value = m.value,
				label = m.label,
				mark = if agent then agent.mark else nil,
				svg = if agent then agent.icon else nil,
				svg_seed = m.harness,
				hint = if m.provider then m.provider.name else nil,
				hint_when_found = nil,
			})
		end
		return out
	end)

	local corner = control.nest("$radius.lg", 1, "$space.1")
	local tab_options = function(): { Tabs.Option }
		local out: { Tabs.Option } = {
			{
				value = STARRED,
				label = locale.t("ds.model_picker.starred"),
				icon_only = true,
				lead = function(): Node
					return Icon {
						name = function(): Icon.Name
							return if viewed() == STARRED then "star-bold" else "star"
						end,
						size = "md",
					}
				end,
			},
		}
		-- An agent's tab each, following the agents as they come and go.
		for _, h in harness_list() do
			table.insert(out, {
				value = h.id,
				label = h.label,
				icon_only = true,
				lead = function(): Node
					return AgentMark { label = h.label, seed = h.id, mark = if h.icon then nil else h.mark, icon = h.icon, size = 16, bare = true }
				end,
			})
		end
		return out
	end

	local function star(item: Dropdown.Item, lit: () -> boolean): Node
		local button: icon_button.Props = {
			label = function(): string
				return locale.s(if starred(item.value) then "ds.model_picker.unstar" else "ds.model_picker.star")
			end,
			tooltip = false,
			size = "sm",
			tone = "quiet",
			self = "center",
			color = function()
				return if starred(item.value) then "$text.primary" else "$text.tertiary"
			end,
			on_click = function()
				toggle_star(item.value)
			end,
			icon = function(): Icon.Name
				return if starred(item.value) then "star-bold" else "star"
			end,
		}
		return ui.show(function(): boolean
			return lit() or starred(item.value)
		end, IconButton(button))
	end

	local fast = props.fast
	local function bolt(): Node?
		if not fast then
			return nil
		end
		local on = fast
		local g = icon_button.glyph_size("lg")
		return IconButton {
			label = locale.t("ds.model_picker.fast_mode"),
			tooltip = locale.s("ds.model_picker.fast_mode"),
			role = "switch",
			checked = on,
			size = "lg",
			tone = "quiet",
			color = function()
				return if on:get() then "$accent" else "$text.tertiary"
			end,
			on_click = function()
				on:toggle()
			end,
			ui.overlay {
				w = g,
				h = g,
				Icon { name = "fast-tier", size = g },
				ui.div {
					opacity = ui.tween(on, motion.step("base")),
					Icon { name = "fast-tier-bold", size = g },
				},
			},
		}
	end

	local function option_row(opt: Option, before: (() -> ())?): Node
		local value = ui.use_state(chosen(opt).id :: string?)
		ui.effect(function()
			local c = chosen(opt).id
			if value:peek() ~= c then
				value:set(c)
			end
		end)
		local items: { Dropdown.Item } = {}
		for _, c in opt.choices do
			table.insert(items, { value = c.id, label = c.label, tag = if c.id == opt.default then locale.s("ds.model_picker.default") else nil })
		end
		return Dropdown {
			value = value,
			items = items,
			label = opt.label,
			search = false,
			-- (A menu's width, the token's: a theme number, read as it's built.)
			width = ui.theme.get("zeron.menu.width") :: number?,
			-- Close beside the panel, as a submenu sits: 2 from its edge (the
			-- row it opens from sits 5 inside it, its inset and border).
			placement = { side = "right", align = "start", offset = 7 },
			on_choose = function(c: string)
				if before then
					before()
				end
				pick(opt, c)
			end,
			trigger = function(menu: Dropdown.Menu): Node
				local row: ContainerProps = {
					ref = menu.ref,
					label = opt.label,
					bg = function()
						return if menu.open:get() then "$hover" else "transparent"
					end,
					on_click = menu.toggle,
					Text { opt.label, style = "body", grow = 1 },
					-- The choice, quiet, held to a width (fading past it).
					FadeText {
						function(): string
							return chosen(opt).label
						end,
						style = "body",
						color = "$text.tertiary",
						max_w = OPTION_MAX,
					},
					Menu.chevron(),
				}
				Menu.look(row)
				return ui.row(row)
			end,
		}
	end

	local function provider_of(m: Model?): string?
		return if m and m.provider then m.provider.id else nil
	end
	local function accounts(): { Account }
		local m = current()
		return (if m and props.accounts then props.accounts(m.harness, m.value, provider_of(m)) else nil) or {}
	end
	local function group(): AccountGroup?
		local m = current()
		return if m and props.account_group then props.account_group(m.harness, provider_of(m)) else nil
	end
	local function has_account_row(): boolean
		if #accounts() > 0 then
			return true
		end
		local g = group()
		return g ~= nil and g.add ~= nil
	end
	local function account_label(): string
		local g = group()
		return if g then locale.s("ds.model_picker.account_of", { name = g.name }) else locale.s("ds.model_picker.account")
	end
	local function account_by_id(id: string?): Account?
		for _, a in accounts() do
			if a.id == id then
				return a
			end
		end
		return nil
	end
	local function in_use(): Account?
		for _, a in accounts() do
			if a.active then
				return a
			end
		end
		return nil
	end
	local function used(a: Account?): number
		return if a and a.used then a.used else 0
	end
	local function percent(f: number): string
		return locale.s("ds.composer.context.percent", { n = math.floor(f * 100 + 0.5) })
	end

	local function account_row(): Node
		local value = ui.use_state(nil :: string?)
		local function sync()
			local a = in_use()
			value:set(if a then a.id else nil)
		end
		ui.effect(sync)
		return Dropdown {
			value = value,
			items = function(): { Dropdown.Item }
				local out: { Dropdown.Item } = {}
				local seen: { [string]: boolean } = {}
				for _, a in accounts() do
					if type(a) == "table" and a.id ~= nil and not seen[a.id] then
						seen[a.id] = true
						local words = { a.plan or "", a.detail or "" }
						table.insert(out, {
							value = a.id,
							label = a.email,
							private = true,
							disabled = not a.active and not a.can_switch,
							description = if words[1] ~= "" and words[2] ~= ""
								then `{words[1]} · {words[2]}`
								else words[1] .. words[2],
						})
					end
				end
				return out
			end,
			label = account_label,
			search = false,
			width = ui.theme.get("zeron.menu.panel_width") :: number?,
			placement = { side = "right", align = "start", offset = 7 },
			on_open = sync,
			actions = {
				{
					label = function(): string
						local g = group()
						return if g and g.add then g.add else ""
					end,
					icon = "plus",
					shown = function(): boolean
						local g = group()
						return g ~= nil and g.add ~= nil and g.on_add ~= nil
					end,
					on_click = function()
						local g = group()
						if g and g.on_add then
							g.on_add()
						end
					end,
				},
			},
			trailing_item = function(item: Dropdown.Item): Node?
				return ui.show(function(): boolean
					local a = account_by_id(item.value)
					return a ~= nil and a.used ~= nil
				end, ui.div {
					self = "center",
					shrink = 0,
					context_usage.Ring {
						ink = context_usage.usage_ink,
						fraction = function(): number
							return used(account_by_id(item.value))
						end,
					},
				})
			end,
			on_choose = function(id: string)
				local m = current()
				if m and props.on_account then
					props.on_account(m.harness, id)
				end
			end,
			trigger = function(menu: Dropdown.Menu): Node
				local row: ContainerProps = {
					ref = menu.ref,
					id = "model-picker-account",
					label = account_label,
					bg = function()
						return if menu.open:get() then "$hover" else "transparent"
					end,
					on_click = menu.toggle,
					FadeText { account_label, style = "body", grow = 1, min_w = 0 },
					-- (None in use: none signed in to the model's provider.)
					ui.show(function(): boolean
						return in_use() == nil
					end, Text { locale.t("ds.model_picker.no_account"), style = "body", tone = "tertiary", shrink = 0 }),
					PrivateText {
						function(): string
							local a = in_use()
							return if a then a.email else ""
						end,
						reveal = false,
						truncate = true,
						style = "body",
						tone = "tertiary",
						max_w = ACCOUNT_MAX,
						shrink = 1,
					},
					ui.show(function(): boolean
						local a = in_use()
						return a ~= nil and a.used ~= nil
					end, Text {
						function(): string
							return percent(used(in_use()))
						end,
						style = "body",
						tabular = true,
						shrink = 0,
						-- (Quiet until it's near a limit, as Zeron's ring's figure.)
						color = function(): string
							local f = used(in_use())
							return if f >= 0.8 then context_usage.usage_ink(f) else "$text.tertiary"
						end
					}),
					Menu.chevron(),
				}
				Menu.look(row)
				return ui.row(row)
			end,
		}
	end

	local function usage_ring(): Node
		return ui.show(function(): boolean
			local a = in_use()
			return a ~= nil and a.used ~= nil and (props.fold == nil or props.fold() < 2)
		end, ui.div {
			id = "model-picker-usage",
			self = "center",
			shrink = 0,
			tooltip = Tooltip {
				function(): string
					local a = in_use()
					return if a then a.detail else ""
				end,
			},
			context_usage.Ring {
				ink = context_usage.usage_ink,
				fraction = function(): number
					return used(in_use())
				end,
			},
		})
	end

	local function fast_row(before: (() -> ())?): Node?
		if not fast then
			return nil
		end
		local on = fast
		local row: ContainerProps = {
			on_click = function()
				if before then
					before()
				end
				on:toggle()
			end,
			Text { locale.t("ds.model_picker.fast_mode"), style = "body", grow = 1 },
			Switch {
				value = on,
				label = locale.t("ds.model_picker.fast_mode") :: any,
				on_change = function()
					if before then
						before()
					end
				end,
			},
		}
		Menu.look(row)
		return ui.row(row)
	end

	local function has_fast(): boolean
		local m = current()
		return m ~= nil and m.fast == true
	end
	local accessory = bolt()
	type Owned = { model: Model, option: Option }
	local owned = ui.computed(function(): { Owned }
		local m = current()
		local out: { Owned } = {}
		for _, o in if m then ordered(m) else {} do
			table.insert(out, { model = m :: Model, option = o })
		end
		return out
	end)
	local foot: { Node } = {
		ui.show(has_account_row, account_row()),
		ui.show(
			function(): boolean
				return #owned:get() > 0
			end,
			ui.column {
				w_full = true,
				ui.each(owned, function(it: Owned): Node
					return option_row(it.option)
				end, {
					key = function(it: Owned): string
						return `{it.model.value}/{it.option.id}`
					end,
					w_full = true,
					gap = "$zeron.list.gap",
				}),
			}
		),
		ui.show(
			function(): boolean
				return #levels() > 0
			end,
			ui.div {
				w_full = true,
				py = "$space.1",
				EffortSlider {
					value = shown_level,
					on_change = function(v: string)
						props.effort:set(v)
					end,
					levels = levels,
					title = locale.t("ds.model_picker.reasoning"),
					accessory = if accessory then ui.show(has_fast, accessory) else nil,
				},
			}
		),
	}
	local switch_row = fast_row()
	if switch_row then
		table.insert(
			foot,
			ui.show(function(): boolean
				local m = current()
				return m ~= nil and m.fast == true and (m.efforts == nil or #m.efforts == 0)
			end, switch_row)
		)
	end

	return Dropdown {
		fold = props.fold,
		loading = if props.loading
			then function(): boolean
				return (props.loading :: () -> boolean)() and current() == nil and named() == nil
			end
			else nil,
		say = named,
		say_mark = function(): Mark.Name?
			local agent = chosen_agent()
			return if agent and not agent.icon then agent.mark else nil
		end,
		value = shown_model,
		items = items :: any,
		tone = props.tone or "chip",
		mark = true,
		detail = function(): string
			local e = shown_effort()
			for _, l in levels() do
				if l.value == e then
					return l.label
				end
			end
			return ""
		end,
		trail = usage_ring(),
		roll_in_panel = true,
		label = props.label or locale.t("ds.model_picker.model") :: any,
		search = function(): string
			local agent = agents:get()[viewed()]
			return if agent then locale.s("ds.model_picker.search_agent", { agent = agent.label }) else locale.s("ds.model_picker.search_all")
		end,
		filter = function(item: Dropdown.Item, q: string): boolean
			if viewed() == STARRED then
				-- (A search from here looks through every model.)
				return q ~= "" or starred(item.value)
			end
			local m = by_id:get()[item.value]
			return m ~= nil and m.harness == viewed()
		end,
		trailing_item = star,
		empty = function(q: string): Dropdown.Empty
			local agent = agents:get()[viewed()]
			-- An agent with no models at all: why, whatever was searched for
			-- (still looking, signed out, a look that failed).
			local short = if agent and not stocked:get()[agent.id] then agent else nil
			if short and short.status == "loading" then
				return { title = locale.s("ds.model_picker.loading"), loading = true }
			elseif short and short.status == "empty" then
				local id = short.id
				return {
					title = locale.s("ds.model_picker.signed_out"),
					hint = locale.s("ds.model_picker.signed_out_hint", { agent = short.label }),
					action = if props.on_sign_in
						then {
							label = locale.s("ds.model_picker.sign_in"),
							on_click = function()
								(props.on_sign_in :: (string) -> ())(id)
							end,
						}
						else nil,
				}
			elseif short and short.status == "error" then
				local id = short.id
				local why = if short.error and short.error ~= "" then short.error else nil
				return {
					title = locale.s("ds.model_picker.load_failed"),
					hint = why or locale.s("ds.model_picker.load_failed_hint", { agent = short.label }),
					action = if props.on_retry
						then {
							label = locale.s("ds.model_picker.retry"),
							on_click = function()
								(props.on_retry :: (string) -> ())(id)
							end,
						}
						else nil,
				}
			end
			if q == "" then
				if viewed() == STARRED then
					return { title = locale.s("ds.model_picker.no_starred"), hint = locale.s("ds.model_picker.no_starred_hint") }
				end
				return {
					title = locale.s("ds.model_picker.no_models"),
					hint = if agent then locale.s("ds.model_picker.none_to_offer", { agent = agent.label }) else nil,
				}
			end
			local where = if agent then agent.label else locale.s("ds.model_picker.where_models")
			return { title = locale.s("ds.model_picker.not_found"), hint = locale.s("ds.model_picker.not_found_hint", { where = where, q = q }) }
		end,
		on_open = function()
			-- (Nothing chosen, it's already opened out.)
			tab:set(if current() == nil and any_starred() then STARRED else nil)
			expanded:set(false)
			if props.on_accounts_open then
				props.on_accounts_open()
			end
			if props.on_open then
				props.on_open()
			end
		end,
		expanded = function(): boolean
			return expanded:get() or current() == nil
		end,
		on_expand = function()
			ui.batch(function()
				if tab:peek() == nil and any_starred() then
					tab:set(STARRED)
				end
				expanded:set(true)
			end)
		end,
		keep_open = true,
		on_choose = function(v: string)
			props.model:set(v)
			expanded:set(false)
			tab:set(nil)
		end,
		-- The keys, as Zeron's compact picker has them: folded, ←/→ (and
		-- Home/End) step the reasoning, a tap each level it lands on; ⌘⇧F
		-- stars the highlighted model (or takes its star), picking nothing.
		on_key = function(e: KeyEvent, highlighted: string?): boolean
			if e.cmd and e.shift and not e.alt and string.lower(e.key) == "f" then
				local v = highlighted or props.model:peek()
				if v and by_id:peek()[v] then
					toggle_star(v)
					return true
				end
				return false
			end
			if e.cmd or e.ctrl or e.alt or e.meta or expanded:peek() or current() == nil then
				return false
			end
			local list = levels()
			local n = #list
			if n == 0 then
				return false
			end
			local i = 1
			for at, l in list do
				if l.value == props.effort:peek() then
					i = at
				end
			end
			local to
			if e.key == "ArrowLeft" then
				to = math.max(1, i - 1)
			elseif e.key == "ArrowRight" then
				to = math.min(n, i + 1)
			elseif e.key == "Home" then
				to = 1
			elseif e.key == "End" then
				to = n
			else
				return false
			end
			if list[to].value ~= props.effort:peek() then
				props.effort:set(list[to].value)
				pcall(ui.invoke, "haptic.step")
			end
			return true
		end,
		on_escape = function(): boolean
			if expanded:peek() then
				ui.batch(function()
					expanded:set(false)
					tab:set(nil)
				end)
				return true
			end
			return false
		end,
		width = ui.theme.get("zeron.menu.panel_width") :: number?,
		open_with = props.open_with,
		showing = props.showing,
		head = ui.scroll_x {
			theme = { zeron = { icon_button = { radius = corner } } },
			w_full = true,
			h = TAB_BAR,
			mt = if bottom_up then control.PULL.tabs_on_rule else nil,
			mb = if bottom_up then nil else control.PULL.tabs_on_rule,
			fade_x = { 20, 20 },
			fade_overflow = true,
			wheel_across = true,
			Tabs {
				look = "icon",
				mark = "bar",
				-- On the rule between the tabs and the list: under them, or
				-- over them when the panel reads bottom up.
				bar_side = if bottom_up then "top" else "bottom",
				rest_ink = "$text.tertiary",
				label = locale.t("ds.model_picker.agents"),
				value = ui.computed(viewed),
				on_choose = function(id: any)
					tab:set(id)
				end,
				options = tab_options,
				-- Its tabs to the side away from the list, so the bar (4 past
				-- them, on the rule by the list) stays inside the strip's clip.
				box = { h = TAB_BAR, items = if bottom_up then "end" else "start" },
			},
		},
		extra = ui.column {
			w_full = true,
			gap = "$zeron.list.gap",
			theme = { radius = { md = corner, sm = control.nest(corner, "$zeron.space.hair") } },
			table.unpack(foot),
		},
		extra_when = function(): boolean
			local m = current()
			return m ~= nil
				and ((m.efforts ~= nil and #m.efforts > 0) or (m.fast == true and fast ~= nil) or #ordered(m) > 0 or has_account_row())
		end,
		placement = props.placement,
		fit = props.fit,
		on_height = props.on_height,
		bottom_up = bottom_up,
	}
end)
