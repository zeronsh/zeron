-- The line under a name's field: the address the name makes, and at its
-- end what's known of it (being checked, free, or taken), a glyph and a
-- word in the ink of the news. The slot keeps one line's height whatever it
-- says, and says nothing for a `status` it wasn't told of. `notes` are what
-- else it can say (a name's own rules). Setup's Name your organization and
-- its username use it, and the gallery's.
--
--   AddressLine { prefix = "zeron.sh/", value = function() return slug end, status = function() return "free" end }

local Icon = require("@self/icon")
local progress = require("@self/progress")
local locale = require("@self/locale")
local Text = require("@self/text")
local FadeText = require("@self/fade_text")
local control = require("@self/control")

-- One more thing it can say, while `status` is `kind`. `bad`: the value is
-- what's wrong, in the danger's ink.
export type Note = { kind: string, label: string | Message, icon: Icon.Name?, ink: string, bad: boolean? }
export type Props = {
	prefix: string,
	value: () -> string,
	-- "checking", "free", "taken", a note's kind, or anything else (nothing
	-- shows).
	status: () -> string,
	notes: { Note }?,
}

return function(props: Props): Node
	local function show(kind: string, glyph: Node, label: string | Message, ink: string): Node
		return ui.show(function()
			return props.status() == kind
		end, ui.row {
			gap = "$space.1",
			items = "center",
			shrink = 0,
			color = ink,
			glyph,
			Text { label, style = "caption", tone = "inherit" },
		})
	end
	local bad: { [string]: boolean } = {}
	local noted: { Node } = {}
	for _, n in props.notes or {} do
		bad[n.kind] = n.bad == true
		table.insert(noted, show(n.kind, if n.icon then ui.div { y = control.NUDGE, Icon { name = n.icon, size = "xs" } } else nil :: any, n.label, n.ink))
	end
	return ui.row {
		w_full = true,
		items = "center",
		justify = "between",
		gap = "$space.3",
		ui.row {
			items = "center",
			min_w = 0,
			Text { props.prefix, style = "caption", tone = "tertiary" },
			FadeText {
				props.value,
				style = "caption",
				color = function()
					local s = props.status()
					return if s == "taken" or bad[s] then "$zeron.tone.danger.ink" else "$text.secondary"
				end,
			},
		},
		ui.row {
			items = "center",
			show("checking", progress.ProgressRing { size = 12, tone = "neutral", label = locale.t("ds.address_line.checking_label") }, locale.t("ds.address_line.checking"), "$text.tertiary"),
			show("free", ui.div { y = control.NUDGE, Icon { name = "check-circle", size = "xs" } }, locale.t("ds.address_line.available"), "$zeron.tone.success.ink"),
			show("taken", ui.div { y = control.NUDGE, Icon { name = "close-circle", size = "xs" } }, locale.t("ds.address_line.taken"), "$zeron.tone.danger.ink"),
			table.unpack(noted),
		},
	}
end
