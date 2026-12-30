-- What the composer says of the chat's connection, as Zeron's does (crates/ui composer.rs `link_notice`): this device's own link first (offline, reconnecting), th

local M = {}

local function say(key: string, english: string, args: { [string]: any }?): string
	if (ui :: any) == nil then
		return english
	end
	return ui.t(`chat.link_notice.{key}`, args):get()
end

export type Link = {
	connection: string?,
	host_unreachable: boolean?,
	host: string?,
	intent: boolean?,
	cloud: { line: Notice? }?,
}

export type Notice = { text: string, tone: string?, spinner: boolean?, action: string? }

function M.of(link: Link): Notice?
	local intent = link.intent == true
	local c = link.connection
	if c == "offline" then
		return {
			text = if intent
				then say("offline_intent", "Offline — messages will send when you're back online.")
				else say("offline", "Offline"),
			tone = "warning",
		}
	end
	if c == "reconnecting" then
		return {
			text = if intent
				then say("reconnecting_intent", "Reconnecting — messages will send once the connection recovers.")
				else say("reconnecting", "Reconnecting…"),
			spinner = true,
		}
	end
	if link.cloud then
		return link.cloud.line
	end
	if link.host_unreachable and intent then
		local host = link.host or say("the_host", "the host")
		return { text = say("unreachable", `Can't reach {host} — messages will send when it's reachable.`, { host = host }) }
	end
	return nil
end

return M
