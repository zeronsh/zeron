local M = {}

export type Scene = { slug: string, layers: { string }, depths: { number }? }

local SCENES: { Scene } = {
	{ slug = "violet-dusk", layers = { "sky", "far", "near" } },
	{ slug = "aurora", layers = { "sky", "far", "near" } },
	{ slug = "blossom", layers = { "sky", "far", "near", "detail" } },
	{ slug = "lighthouse", layers = { "sky", "far", "near" } },
	{ slug = "dunes", layers = { "sky", "detail", "far", "near" } },
	{ slug = "canyon", layers = { "back", "mid", "near", "detail" } },
	{ slug = "ravine", layers = { "back", "mid", "near", "detail" } },
	{ slug = "forest", layers = { "back", "mid", "near", "detail" } },
	{ slug = "bamboo", layers = { "back", "mid", "near", "detail" } },
	{ slug = "kelp", layers = { "back", "mid", "near", "detail" } },
	{ slug = "lotus", layers = { "back", "far", "near" } },
	{ slug = "icebergs", layers = { "back", "far", "near" } },
	{ slug = "wheat", layers = { "back", "far", "near" } },
	{ slug = "volcano", layers = { "back", "far", "near" } },
	{ slug = "salt-flats", layers = { "back", "far", "near" }, depths = { 0, 0.35, 1 } },
	{ slug = "terraces", layers = { "back", "far", "near" } },
	{ slug = "crystals", layers = { "back", "far", "near" } },
	{ slug = "surf", layers = { "back", "far", "near" } },
	{ slug = "mycelium", layers = { "back", "far", "near" } },
	{ slug = "saturnine", layers = { "back", "far", "near", "detail" } },
	{ slug = "black-hole", layers = { "back", "far", "near" } },
	{ slug = "ruins", layers = { "back", "far", "near" } },
	{ slug = "tram", layers = { "back", "far", "near" } },
	{ slug = "rooftops", layers = { "back", "far", "near" } },
	{ slug = "aqueduct", layers = { "back", "far", "near" } },
	{ slug = "station", layers = { "back", "far", "near" } },
}
M.SCENES = SCENES

M.COUNT = #SCENES

function M.layers(index: number): { { src: string, depth: number } }
	local scene = SCENES[index % #SCENES + 1]
	local out = {}
	for i, name in scene.layers do
		table.insert(out, { src = `assets/cards/{scene.slug}/{name}.webp`, depth = if scene.depths then scene.depths[i] else i - 1 })
	end
	return out
end

function M.slug(index: number): string
	return SCENES[index % #SCENES + 1].slug
end

return M
