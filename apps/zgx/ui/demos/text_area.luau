local TextArea = require("@ds/text_area")
local Dictation = require("@ds/dictation")
local kit = require("@demos/kit")

if not Dictation.provided() then
	Dictation.provide(function(_value: State<string>, _blocked: () -> boolean): Dictation.Binding
		local dictating = ui.use_state(false)
		local function toggle()
			dictating:set(not dictating:peek())
		end
		local function nothing() end
		local function no(_e: any): boolean
			return false
		end
		return {
			enabled = function(): boolean
				return true
			end,
			editor = ui.ref(),
			dictating = dictating,
			press = {
				on_press = nothing,
				on_release = nothing,
				on_click = toggle,
				on_key = function(e: any): boolean
					if e.key == "Enter" or e.key == "Space" then
						toggle()
						return true
					end
					return false
				end,
				on_key_up = no,
			},
			cancel = function()
				dictating:set(false)
			end,
			on_focus = nothing,
			on_blur = nothing,
			on_change = nothing,
			on_caret = nothing,
			on_key = no,
			on_key_up = no,
			on_send_press = nothing,
			before_send = function(): boolean
				return false
			end,
		}
	end)
end

local notes = ui.state("ta_notes", "")
local message = ui.state("ta_message", "Generalise the PR badge into Badge\n\nThe sidebar drew its own; the git pages need the same look for checks and reviews, so it moves into the design system.")
local review = ui.state("ta_review", "Looks good. One question about the wash in light:")
local bad = ui.state("ta_bad", "")

return {
	id = "text_area",
	title = "Multi-line field",
	about = "Grows with what is written, from its least rows to a cap, then scrolls. A commit message holds to git's rules: its first line wants 50 characters and stops by 72, every other line wraps by 72, and whatever runs past takes the warning's ink, on whichever line it is. With dictation on, a field of prose offers the microphone in its corner as the pointer or the focus comes to it, and stays a stop button while it listens; a mono field never does.",
	demo = function()
		return kit.page(
			kit.block(
				"GROWS TO A CAP",
				ui.row {
					gap = "$space.6",
					items = "start",
					flex_wrap = true,
					TextArea { value = notes, label = "Notes", placeholder = "Anything the agent should know…", hint = "Grows from 3 to 8 lines.", rows = 3, max_rows = 8 },
					TextArea {
						value = bad,
						label = "Description",
						rows = 2,
						error = function()
							return if bad:get() == "" then "A description is required." else nil
						end,
					},
				}
			),
			kit.block(
				"A COMMIT MESSAGE",
				TextArea {
					value = message,
					label = "Message",
					placeholder = "Summary of the change",
					subject = { soft = 50, max = 72 },
					rows = 3,
					max_rows = 10,
					w = 440,
					hint = "⌘↵ commits.",
				}
			),
			kit.block("SMALL, IN A REVIEW", TextArea { value = review, size = "sm", rows = 2, max_rows = 6, name = "Reply", w = 360 })
		)
	end,
}
