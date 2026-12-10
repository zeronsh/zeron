-- The styleguide's contents: two parts, the design system and the product,
-- each in chapters, each chapter its pages in order (by page id, as the
-- gallery's pages and routes name them). tests/styleguide.test.luau checks
-- that every page is in exactly one chapter.
--
-- Design system: what any screen is built from (ds/). Product: Zeron's own
-- features, and its screens as they ship.

export type Chapter = { id: string, number: string, title: string, pages: { string } }
export type Part = { title: string, chapters: { Chapter } }

local PARTS: { Part } = {
	{
		title = "Design system",
		chapters = {
			{
				id = "foundations",
				number = "01",
				title = "Foundations",
				pages = {
					"colour",
					"type",
					"space",
					"icons",
					"controls",
					"motion",
					"palette",
					"theme-library",
					"surfaces",
					"glass",
					"selection",
				},
			},
			{
				id = "primitives",
				number = "02",
				title = "Primitives",
				pages = {
					"buttons",
					"icon-button",
					"toggle-button",
					"text_field",
					"text_area",
					"search_field",
					"checkbox",
					"switch",
					"segmented",
					"choices",
					"date_picker",
					"dropdown",
					"menu",
					"context-menu",
					"tabs",
					"badges",
					"statuses",
					"steps",
					"notices",
					"feedback",
					"overlays",
					"marks",
					"small-pieces",
				},
			},
			{
				id = "patterns",
				number = "03",
				title = "Patterns",
				pages = {
					"settings",
					"structure",
					"onboarding_blocks",
					"git",
					"command-palette",
					"model-picker",
				},
			},
		},
	},
	{
		title = "Product",
		chapters = {
			{
				id = "features",
				number = "04",
				title = "Features",
				pages = {
					"sidebar",
					"session-lanes",
					"browser",
					"composer",
					"transcript",
					"math",
					"reply_pictures",
					"lightbox",
					"private_text",
					"syntax",
					"files",
					"code-editor",
					"card",
				},
			},
			{
				id = "screens",
				number = "05",
				title = "Screens",
				pages = {
					"ex_way_in",
					"ex_signin",
					"ex_username",
					"ex_card",
					"ex_org_name",
					"ex_invite",
					"ex_done",
					"ex_appearance",
					"ex_github",
					"ex_setup_agents",
					"ex_setup_done",
					"ex_plugins",
					"ex_members",
					"ex_profile",
					"ex_providers",
					"ex_add_agent",
					"ex_resets",
					"ex_git_commit",
					"ex_git_review",
					"ex_git_merge",
				},
			},
			{
				-- Orchestrators' faces; the plugin's own pages join it while
				-- it's on, as gallery.luau adds them.
				id = "orchestration",
				number = "06",
				title = "Orchestration",
				pages = { "orch-faces" },
			},
		},
	},
}

return PARTS
