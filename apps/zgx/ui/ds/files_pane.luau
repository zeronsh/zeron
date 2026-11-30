local FileTree = require("@self/file_tree")
local FileViewer = require("@self/file_viewer")
local SidebarIcon = require("@self/sidebar_icon")
local IconButton = require("@self/icon_button").IconButton
local motion = require("@self/motion")
local locale = require("@self/locale")

export type Props = {
	shown: State<boolean>,
	tree: FileTree.Props,
	viewer: FileViewer.Props,
	head: FileViewer.Head?,
	width: number?,
	room: State<number>?,
	commands: { [string]: () -> () }?,
	over: State<boolean>?,
	[any]: any,
}

local OWN = { shown = true, tree = true, viewer = true, head = true, width = true, commands = true, room = true, over = true, children = true }

local SLIDE = { duration = 260, ease = "out(3)" }
local INK = { duration = 160 }
local KEYS = "cmd+shift+e"
local FILE_LEAST = 240

local function num(token: string, fallback: number): number
	return (ui.theme.get(token) :: number?) or fallback
end

local M = {}
M.keys = KEYS

-- Whether a pane `room` points wide has no room for a file beside the tree
-- (`width`: the tree's, the theme's by default): narrow, the two never share
-- the row.
function M.narrow(room: number, width: number?): boolean
	return room > 0 and room < (width or num("zeron.files.tree", 288)) + FILE_LEAST
end

local made = ui.component(function(props: Props): Node
	local shown = props.shown
	local tree_w = props.width or num("zeron.files.tree", 288)
	local head_h = num(if props.head == "stack" then "zeron.files.stack" else "zeron.files.head", 40)
	local square = num("zeron.icon_button.lg", 28)
	local pad = num("space.2", 8)
	local lead_w = pad + square + pad

	local room = props.room or ui.use_state(0)
	local settled = false
	local doc = props.viewer.doc :: any
	local function open_doc(): any
		return if type(doc) == "function" then doc() else doc:get()
	end
	local function narrow(): boolean
		return M.narrow(room:get(), tree_w)
	end
	local over = props.over or ui.use_state(false)
	local function overlaying(): boolean
		return narrow() and open_doc() ~= nil
	end
	local function out(): boolean
		if open_doc() == nil then
			return true
		end
		return if overlaying() then over:get() else shown:get()
	end
	local function whole(): boolean
		return out() and narrow()
	end
	local was_open: string? = nil
	do
		local d = open_doc()
		was_open = if type(d) == "table" then d.path else nil
	end
	ui.effect(function()
		local d = open_doc()
		local path = if type(d) == "table" then d.path else nil
		if path ~= was_open then
			was_open = path
			if over:peek() then
				over:set(false)
			end
		end
	end)
	ui.effect(function()
		if not narrow() and over:peek() then
			over:set(false)
		end
	end)
	local function dock_target(): number
		return if whole() then room:get() elseif out() then tree_w else 0
	end
	local dock_w = ui.use_state(dock_target())
	local dock_easing: any = nil
	local was_whole = whole()
	local was_narrow = narrow()
	ui.effect(function()
		local to = dock_target()
		local now_whole = whole()
		local follows = now_whole and was_whole
		was_whole = now_whole
		local now_narrow = narrow()
		if now_narrow ~= was_narrow then
			follows = true
		end
		was_narrow = now_narrow
		if dock_easing then
			dock_easing:cancel()
			dock_easing = nil
		end
		if not settled or follows then
			dock_w:set(to)
		else
			dock_easing = anime.animate(dock_w, motion.params({ value = to, duration = SLIDE.duration, ease = SLIDE.ease }))
		end
	end)
	local lit = ui.use_state(out())
	local ink = ui.use_state(if out() then 1 else 0)
	local fading: any = nil
	ui.effect(function()
		local on = out()
		lit:set(on)
		if fading then
			fading:cancel()
			fading = nil
		end
		local to = if on then 1 else 0
		if settled then
			fading = anime.animate(ink, motion.params({ value = to, duration = INK.duration }))
		else
			ink:set(to)
		end
	end)
	local function toggle()
		if overlaying() then
			over:set(not over:peek())
		else
			shown:set(not shown:peek())
		end
	end
	if props.commands then
		props.commands.toggle = toggle
	end

	local function tree_now(): number
		return math.max(tree_w, dock_w:get())
	end
	local function tree_props(): FileTree.Props
		local tp: FileTree.Props = table.clone(props.tree)
		local opened = props.tree.on_open
		tp.on_open = function(path: string)
			if over:peek() then
				over:set(false)
			end
			if opened then
				opened(path)
			end
		end
		tp.head = head_h
		tp.lead = lead_w
		tp.head_cut = function(): number
			return pad + square - (dock_w:get() - tree_now())
		end
		tp.w = tree_now :: any
		tp.h_full = true
		return tp
	end
	local function beside(): Node
		return ui.column {
			id = "files-tree-beside",
			absolute = true,
			left = 0,
			top = 0,
			bottom = 0,
			w = tree_now,
			x = function(): number
				return dock_w:get() - tree_now()
			end,
			opacity = function(): number
				return ink:get()
			end,
			pointer_events = function(): PointerEvents
				return if dock_w:get() > 0.5 then "auto" else "none"
			end,
			FileTree(tree_props()),
			ui.div {
				absolute = true,
				right = 0,
				top = head_h,
				bottom = 0,
				w = 1,
				bg = "$border.subtle",
				opacity = function(): number
					return if dock_w:get() >= room:get() - 0.5 then 0 else 1
				end,
			},
		}
	end
	local tree = ui.div { absolute = true, left = 0, top = 0, right = 0, bottom = 0, pointer_events = "none", beside() }

	local viewer_props: FileViewer.Props = table.clone(props.viewer)
	viewer_props.head = props.head
	viewer_props.lead = function(): number
		return math.max(0, lead_w - dock_w:get())
	end
	viewer_props.grow = 1
	viewer_props.min_w = 0
	viewer_props.h_full = true
	viewer_props.opacity = function(): number
		local open = if type(doc) == "function" then doc() else doc:get()
		return if open then 1 else math.clamp((room:get() - dock_w:get() - 100) / 100, 0, 1)
	end

	local toggle_button = ui.div {
		absolute = true,
		z = 3,
		left = pad,
		top = (head_h - square) / 2,
		IconButton {
			label = locale.t("ds.files_pane.toggle_tree"),
			tooltip = locale.s("ds.files_pane.toggle_tree_tip", { keys = ui.shortcut_text(KEYS) }),
			tooltip_side = "bottom",
			size = "lg",
			tone = "quiet",
			on_click = toggle,
			SidebarIcon { open = lit, size = 16 },
		},
	}

	local box: { [any]: any } = {}
	for k, v in props :: any do
		if not OWN[k] then
			box[k] = v
		end
	end
	box.relative = true
	box.overflow = "hidden"
	box.on_resize = function(size: { w: number, h: number })
		if math.abs(room:peek() - size.w) >= 0.5 then
			room:set(size.w)
		end
		if not settled then
			ui.after(0, function()
				settled = true
			end)
		end
	end
	box.on_key = function(e): boolean?
		if e.cmd and e.shift and not e.alt and not e.ctrl and string.lower(e.key) == "e" then
			toggle()
			return true
		end
		return nil
	end
	box[#box + 1] = ui.div {
		shrink = 0,
		h_full = true,
		w = dock_w,
	}
	box[#box + 1] = toggle_button
	box[#box + 1] = tree
	box[#box + 1] = FileViewer(viewer_props)
	return ui.row(box)
end)

type FilesPane = typeof(M) & ((props: Props) -> Node)
local FilesPane: FilesPane = setmetatable(M, {
	__call = function(_, props: Props): Node
		return made(props)
	end,
}) :: any
return FilesPane
