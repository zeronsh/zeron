-- Each page's state grids, by page id: what the styleguide shows first on a
-- Primitives page, every state of the piece side by side, before the
-- page's examples. Each module returns a function building its sections.
return {
	buttons = require("@self/buttons"),
	["icon-button"] = require("@self/icon_button"),
	["toggle-button"] = require("@self/toggle_button"),
	text_field = require("@self/text_field"),
	text_area = require("@self/text_area"),
	search_field = require("@self/search_field"),
	checkbox = require("@self/checkbox"),
	switch = require("@self/switch"),
	segmented = require("@self/segmented"),
	choices = require("@self/choices"),
	date_picker = require("@self/date_picker"),
	dropdown = require("@self/dropdown"),
	menu = require("@self/menu"),
	["context-menu"] = require("@self/context_menu"),
	tabs = require("@self/tabs"),
	badges = require("@self/badges"),
	statuses = require("@self/statuses"),
	steps = require("@self/steps"),
	notices = require("@self/notices"),
	feedback = require("@self/feedback"),
	overlays = require("@self/overlays"),
	marks = require("@self/marks"),
	["small-pieces"] = require("@self/small_pieces"),
}
