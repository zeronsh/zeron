-- What went wrong, where it went wrong: a warning glyph and a caption in the
-- danger tone's ink, said politely to assistive technology. A field's error
-- and any line standing in for what couldn't be done (a list that failed, a
-- send refused).
--
--   InlineError { "That branch already exists." }
--   ui.show(failed, InlineError { function() return why() or "" end })

local Icon = require("@self/icon")
local Text = require("@self/text")
local control = require("@self/control")

export type Props = {
	[number]: string | Message | () -> string,
	id: string?,
	-- Words that aren't a message's (a path, a server's reply).
	literal: boolean?,
	grow: number?,
}

return function(props: Props): Node
	return ui.row {
		id = props.id,
		grow = props.grow,
		min_w = 0,
		gap = "$space.1",
		items = "center",
		color = "$zeron.tone.danger.ink",
		live = "polite",
		-- Half a point up: an icon beside text sits on its x-height, not
		-- its box.
		ui.div { y = control.NUDGE, shrink = 0, Icon { name = "danger-triangle", size = "xs" } },
		Text { props[1], style = "caption", tone = "inherit", wrap = true, literal = props.literal, min_w = 0 },
	}
end
