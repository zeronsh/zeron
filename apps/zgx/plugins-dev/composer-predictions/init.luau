local zeron = require("./zeron")("composer-predictions")
local policy = require("./policy")

local enabled = zeron.setting("enabled")
local max_chars = zeron.setting("max_chars")
local show_hint = zeron.setting("show_hint")

if zeron.predictions and zeron.predictions.supported and zeron.predictions.supported() then
	zeron.predictions.observe(function(ticket)
		local length = policy.length(enabled:peek(), max_chars:peek())
		if length then
			zeron.predictions.request(ticket, length, show_hint:peek() == true)
		end
	end)
else
	local compatibility = require("./compatibility")
	compatibility.install(zeron, enabled, max_chars)
end
