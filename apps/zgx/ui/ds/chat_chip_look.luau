
return function(chat: { title: string?, unresolved: boolean? }?): { color: string?, icon: string, tint: string }
	if chat and chat.unresolved then
		return { color = "$text.tertiary", icon = "assets/icons/ui/side-chat-off.svg", tint = "$text.tertiary" }
	end
	return { color = nil, icon = "assets/icons/ui/side-chat.svg", tint = "$zeron.chip.glyph" }
end
