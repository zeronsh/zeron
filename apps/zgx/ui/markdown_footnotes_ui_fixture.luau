ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local Markdown = require("@ds/markdown")
local FileViewer = require("@ds/file_viewer")
local SelectionMenu = require("@ds/selection_menu")

local doc = ui.state("fn_ui.doc", table.concat({
	"First point[^1] and second point[^2].",
	"",
	"[^1]: Footnote one body.",
	"",
	"[^2]:",
	"    ```lua",
	"    return 42",
	"    ```",
}, "\n"))

local other_doc = ui.state("fn_ui.other", "Other doc[^1].\n\n[^1]: Other document note.")
local show_other = ui.state("fn_ui.show_other", false)
local show_window = ui.state("fn_ui.show_window", false)
local win_doc = ui.state("fn_ui.win_doc", "")
local win_offset = ui.state("fn_ui.win_offset", 0)
local stream_doc = ui.state("fn_ui.stream_doc", "Streaming body[^1].")
local show_stream = ui.state("fn_ui.show_stream", false)
local show_viewer = ui.state("fn_ui.show_viewer", false)
local viewer_doc = ui.state("fn_ui.viewer_doc", {
	path = "notes.md",
	state = "ready",
	text = "[^1]:\n    - [ ] note task\n\n- [ ] body task[^1]\n",
} :: any)
local viewer_drafts = ui.state("fn_ui.viewer_drafts", {} :: { [string]: { text: string, base: string } })
local find_query = ui.state("fn_ui.find_query", "")
local opened = ui.state("fn_ui.opened", {} :: { string })
local win_view = ui.ref()

return SelectionMenu {
	w_full = true,
	h_full = true,
	ui.row {
		w_full = true,
		h_full = true,
		ui.show(function(): boolean
			return not show_window:get() and not show_stream:get() and not show_viewer:get()
		end, function(): Node
			return ui.scroll {
				id = "fn-scroll",
				grow = 1,
				h_full = true,
				ui.column {
					id = "fn-doc",
					selectable = true,
					w_full = true,
					p = "$space.4",
					Markdown {
						text = function(): string
							return doc:get()
						end,
						open = function(target: string)
							opened:push(target)
						end,
						find = {
							key = "fn-doc",
							query = function(): string
								return find_query:get()
							end,
							current = function()
								return nil
							end,
						},
					},
				},
			}
		end),
		ui.show(show_other, function(): Node
			return ui.scroll {
				id = "fn-other-scroll",
				w = 240,
				h_full = true,
				ui.column {
					id = "fn-other",
					selectable = true,
					w_full = true,
					p = "$space.4",
					Markdown {
						text = function(): string
							return other_doc:get()
						end,
					},
				},
			}
		end),
		ui.show(show_window, function(): Node
			return ui.scroll {
				id = "fn-win-scroll",
				ref = win_view,
				grow = 1,
				h_full = true,
				ui.column {
					id = "fn-win-doc",
					selectable = true,
					w_full = true,
					p = "$space.4",
					Markdown {
						text = function(): string
							return win_doc:get()
						end,
						window = { key = "fixture:fn-win", view = win_view, offset = win_offset },
					},
				},
			}
		end),
		ui.show(show_stream, function(): Node
			return ui.scroll {
				id = "fn-stream-scroll",
				grow = 1,
				h_full = true,
				ui.column {
					id = "fn-stream-doc",
					selectable = true,
					w_full = true,
					p = "$space.4",
					Markdown {
						key = "fixture:fn-stream",
						text = function(): string
							return stream_doc:get()
						end,
					},
				},
			}
		end),
		ui.show(show_viewer, function(): Node
			return ui.column {
				id = "fn-viewer",
				grow = 1,
				h_full = true,
				FileViewer {
					doc = viewer_doc,
					root = "repo",
					drafts = viewer_drafts,
					on_save = function(_path: string, _t: string) end,
					w_full = true,
					h_full = true,
				},
			}
		end),
	},
}
