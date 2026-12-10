-- Icons: Zeron's own (assets/icons, Solar Linear), drawn in the
-- colour of the text around them (a button's, hover included).
-- `Icon { name = "plus", size = "md" }`: a step of ds/icon_sizes, or points
-- where a size is worked out.

local icon_sizes = require("@ds/icon_sizes")

export type Name =
	"plus"
	| "cpu"
	| "arrow-right"
	| "arrow-up-right"
	| "check"
	| "clipboard"
	| "close"
	| "close-thin"
	| "copy"
	| "more-horizontal"
	| "pen"
	| "refresh"
	| "settings-minimalistic"
	| "settings"
	| "trash-bin-minimalistic"
	| "folder"
	| "alt-arrow-down"
	| "alt-arrow-left"
	| "alt-arrow-right"
	| "alt-arrow-right-bold"
	| "arrow-up"
	| "microphone"
	| "git-branch"
	| "worktree"
	| "shield-check"
	| "pen-new-square"
	| "lock-keyhole-unlocked"
	| "map-arrow-right"
	| "access-supervised"
	| "access-edits"
	| "access-full"
	| "monitor"
	| "cloud"
	| "wifi-off"
	| "fast-tier"
	| "fast-tier-bold"
	| "star"
	| "star-bold"
	| "status-working"
	| "status-input"
	| "status-approval"
	| "status-failed"
	| "status-done"
	| "status-woke"
	| "status-limited"
	| "archive-minimalistic"
	| "archive-up-minimalistic"
	| "pin"
	| "bell"
	| "clock-circle"
	| "pull-request"
	| "pull-request-draft"
	| "search"
	| "arrow-left"
	| "arrow-right"
	| "laptop"
	| "list"
	| "bot"
	| "remote-server"
	| "project-default"
	| "calendar"
	| "keyboard"
	| "palette"
	| "palette-search"
	| "split-columns"
	| "volume-loud"
	| "moon"
	| "sun"
	| "terminal"
	| "document"
	| "file-diff"
	| "document-add"
	| "global"
	| "checklist"
	| "chat-round-line"
	| "side-chat"
	| "folder-with-files"
	| "widget"
	| "emoji-funny-circle"
	| "hand-shake"
	| "leaf"
	| "donut-bitten"
	| "bus"
	| "football"
	| "lightbulb-minimalistic"
	| "heart-angle"
	| "flag"
	| "upload-minimalistic"
	| "arrow-down"
	| "download"
	| "alt-arrow-up"
	| "stop"
	| "action-pause"
	| "action-play"
	| "action-test"
	| "action-lint"
	| "action-configure"
	| "action-build"
	| "action-debug"
	| "eye"
	| "eye-closed"
	| "collapse-arrows"
	| "expand-arrows"
	| "minus"
	| "wrap-text"
	| "danger-triangle"
	| "grip"
	| "grip-horizontal"
	| "file-code"
	| "info-circle"
	| "info-square"
	| "git-merge"
	| "git-commit"
	| "pull-request-closed"
	| "close-circle"
	| "check-circle"
	| "tag"
	| "inbox"
	| "chat-add"
	| "user-rounded"
	| "users-group-rounded"
	| "tuning"
	| "plug-circle"
	| "wallet"
	| "smartphone"
	| "gallery"
	| "cursor"
	| "magic-stick"
	| "command"
	| "drag-handle"
	| "paperclip"
	| "restart"
	| "scissors"

export type Props = {
	name: Name | () -> Name,
	-- (Or a function it follows, drawn at the size it is each frame.)
	size: (icon_sizes.Name | number | () -> number)?,
	glyph_stroke: boolean?,
	absolute: boolean?,
	left: number?,
	top: number?,
	color: any?,
}

local SAME: { [string]: string } = { magnifer = "search" }
local SVGS: { [string]: string } = require("@ds/icon_svgs")
local function file(name: string): string
	local key = SAME[name] or name
	local code = SVGS[key]
	return if code then `code:{code}` else `assets/icons/ui/{key}.svg`
end

local function in_glyph_stroke(src: string, size: number): string
	local points = (ui.theme.get("zeron.glyph.stroke") :: number)
	return (string.gsub(src, 'stroke%-width="[%d%.]+"', `stroke-width="{points * 24 / size}"`))
end

return function(props: Props): Node
	local given: any = props.size or "md"
	local follows = type(given) == "function"
	local function size_now(): number
		local g: any = if follows then (given :: () -> number)() else given
		return if type(g) == "string" then (icon_sizes :: any)[g] else g
	end
	local size: any = if follows then size_now else size_now()
	local name = props.name
	local themed = props.glyph_stroke == true
	return ui.svg {
		src = if type(name) == "function" or themed
			then function()
				local src = file(if type(name) == "function" then name() else name)
				return if themed then in_glyph_stroke(src, size_now()) else src
			end
			else file(name),
		w = size,
		h = size,
		shrink = 0,
		aria_hidden = true,
		tint = "currentColor",
		absolute = props.absolute,
		left = props.left,
		top = props.top,
		color = props.color,
	}
end
