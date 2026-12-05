local shared = require("@app/screens/chat/shared")

local said: { string } = {}
local calls = ui.state("calls", "")
local function note(what: string)
	table.insert(said, what)
	calls:set(table.concat(said, ","))
end

ui.command {
	id = "overlap",
	title = "A composer swapped in before the old one's cleanup",
	run = function()
		shared.composer_shown:set(0)
		note(`none:{tostring(shared.open_model_picker())}`)
		shared.composer_mounted()
		shared.composer_mounted()
		shared.composer_gone()
		note(`swapped:{tostring(shared.open_model_picker())}`)
		shared.composer_gone()
		note(`gone:{tostring(shared.open_model_picker())}`)
		shared.composer_gone()
		note(`floor:{tostring(shared.composer_shown:peek())}`)
	end,
}

ui.command {
	id = "legacy",
	title = "A template's composer that sets true or false",
	run = function()
		shared.composer_shown:set(true)
		note(`true:{tostring(shared.open_model_picker())}`)
		shared.composer_mounted()
		shared.composer_gone()
		note(`counted:{tostring(shared.open_model_picker())}`)
		shared.composer_shown:set(false)
		note(`false:{tostring(shared.open_model_picker())}`)
	end,
}

return ui.text { "composers", literal = true }
