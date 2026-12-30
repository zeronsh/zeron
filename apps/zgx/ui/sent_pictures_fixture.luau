ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local T = require("@ds/transcript")
local Lightbox = require("@ds/lightbox")
local ReplyImages = require("@app/screens/chat/reply_images")
local gone = ui.state("test_sent_gone", false)

local remote = ui.state("test_sent_remote", true)
local reads = ui.state("test_sent_reads", "")
local generation = ui.state("test_sent_generation", 1)
local pending = ui.state("test_sent_pending", "")

local sent = ReplyImages.for_attachments(function(): any
	return { id = "chat-1", device = if remote:get() then "other" else "me", here = "me" }
end, function(_target: any, path: string): any
	reads:set(reads:peek() .. path .. "\n")
	return {
		after = function(_self: any, ok: (any) -> (), bad: (any) -> ())
			if string.find(path, "missing", 1, true) then
				bad("Not on that device")
			else
				ok({ src = "assets/composer/shell.png" })
			end
		end,
	}
end)

local function conversation(on_other: boolean): { any }
	return {
		{
			id = if on_other then "u-other" elseif gone:get() then "u-gone" else "u-here",
			role = "user",
			text = "Look at these",
			attachments = if on_other
				then {
					{ kind = "image", name = "shot.png", src = "/host/uploads/shot.png" },
					{ kind = "image", name = "gone.png", src = "/host/uploads/missing.png" },
				}
				elseif gone:get() then {
					{ kind = "image", name = "deleted.png", src = "/gone/deleted.png" },
				}
				else {
					{ kind = "image", name = "shot.png", src = "assets/composer/shell.png" },
				},
		},
		{ id = if on_other then "a-other" else "a-here", role = "assistant", text = "Seen." },
	}
end
local function sent_from_here(stage: string): { any }
	local sending = stage == "sending"
	return {
		{
			id = "u-sent",
			role = "user",
			text = "Sent from here",
			here = if sending then true else nil,
			waiting = if sending then "sending" elseif stage == "working" then "working" else nil,
			attachments = {
				if sending
					then { kind = "image", name = "paste.png", src = "assets/composer/shell.png" }
					else { kind = "image", name = "1a2b-paste.png", src = "/host/uploads/paste.png" },
			},
		},
	}
end
local messages = ui.computed(function(): { any }
	local p = pending:get()
	if p ~= "" then
		return sent_from_here(p)
	end
	return conversation(remote:get())
end)

return ui.column {
	w_full = true,
	h_full = true,
	ui.presence(function(): string
		return tostring(generation:get())
	end, function(): Node
		return T.Transcript { messages = messages, sent_pictures = sent }
	end),
	Lightbox.Host(),
}
