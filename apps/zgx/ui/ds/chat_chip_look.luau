-- How a chat's chip is drawn beyond its name (ds/markdown `mention_chip`):
-- one that is listed has the chip's own ink and the chat glyph; one the
-- page says isn't there any more (`link_chip`'s `chat.unresolved`) is dim,
-- its glyph struck through.
--
--   look(chat) -> { color: string?, icon: string, tint: string }
--     chat: `link_chip`'s `chat` (`{ title?, unresolved? }`), or nil

return function(chat: { title: string?, unresolved: boolean? }?): { color: string?, icon: string, tint: string }
	if chat and chat.unresolved then
		return { color = "$text.tertiary", icon = "assets/icons/ui/side-chat-off.svg", tint = "$text.tertiary" }
	end
	return { color = nil, icon = "assets/icons/ui/side-chat.svg", tint = "$zeron.chip.glyph" }
end
