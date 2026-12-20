-- Cloud speech providers for dictation: the catalog comes from the host, and
-- this device remembers the chosen provider's key, model and custom endpoint.

local host = require("@app/screens/settings/host")
local prefs = require("@app/screens/settings/prefs")

local M = {}

M.LOCAL = "local"

M.providers = ui.state("settings_voice_providers", {} :: { any })
local loaded = ui.state("settings_voice_providers_loaded", false)
local loading = false

local LABELS = {
	openai = "settings.voice.provider.openai",
	gemini = "settings.voice.provider.gemini",
	groq = "settings.voice.provider.groq",
	mistral = "settings.voice.provider.mistral",
	xai = "settings.voice.provider.xai",
	deepgram = "settings.voice.provider.deepgram",
	assemblyai = "settings.voice.provider.assemblyai",
	elevenlabs = "settings.voice.provider.elevenlabs",
	custom = "settings.voice.provider.custom",
}

function M.from_status(status: any)
	loaded:set(true)
	M.providers:set(if type(status) == "table" and type(status.providers) == "table" then status.providers else {})
end

function M.load()
	if loaded:peek() or loading then
		return
	end
	loading = true
	host.call("dictation.call", { op = "status" }):after(function(status: any)
		loading = false
		M.from_status(status)
	end, function()
		loading = false
	end)
end

function M.find(id: string?): any?
	if id == nil then
		return nil
	end
	for _, p in M.providers:get() do
		if p.id == id then
			return p
		end
	end
	return nil
end

function M.label(p: any): string
	local key = p and LABELS[p.id]
	if key then
		return ui.t(key):get()
	end
	return if p and p.label then tostring(p.label) else ui.t("settings.voice.provider.unknown"):get()
end

function M.selected(): string
	return prefs.dictation_provider:get()
end

function M.is_cloud(): boolean
	return M.selected() ~= M.LOCAL
end

local function put(map: State<any>, id: string, value: string)
	local all = table.clone(map:peek() or {})
	all[id] = value
	map:set(all)
end

function M.key(id: string): string
	return (prefs.dictation_keys:get() or {})[id] or ""
end

function M.set_key(id: string, value: string)
	put(prefs.dictation_keys, id, value)
end

function M.model(p: any): string
	local saved = (prefs.dictation_cloud_models:get() or {})[p.id]
	if saved ~= nil then
		if saved == "" then
			return if p.allow_model_edit then "" else (p.default_model or "")
		end
		if p.allow_model_edit or #(p.models or {}) == 0 then
			return saved
		end
		for _, name in p.models do
			if name == saved then
				return saved
			end
		end
	end
	return p.default_model or ""
end

function M.set_model(id: string, value: string)
	put(prefs.dictation_cloud_models, id, value)
end

function M.base_url(p: any): string
	local saved = (prefs.dictation_base_urls:get() or {})[p.id]
	if saved ~= nil then
		return saved
	end
	return p.base_url or ""
end

function M.set_base_url(id: string, value: string)
	put(prefs.dictation_base_urls, id, value)
end

function M.ensure(p: any?)
	if not p or p.id == M.LOCAL then
		return
	end
	local models = prefs.dictation_cloud_models:peek() or {}
	if models[p.id] == nil and (p.default_model or "") ~= "" then
		M.set_model(p.id, p.default_model)
	end
	if p.allow_base_url_edit then
		local urls = prefs.dictation_base_urls:peek() or {}
		if urls[p.id] == nil and (p.base_url or "") ~= "" then
			M.set_base_url(p.id, p.base_url)
		end
	end
end

function M.problem(p: any?): string?
	if not p then
		return ui.t("settings.voice.provider.unknown"):get()
	end
	local label = M.label(p)
	if M.model(p) == "" then
		return ui.t("settings.voice.provider.needs_model", { provider = label }):get()
	end
	if p.allow_base_url_edit and M.base_url(p) == "" then
		return ui.t("settings.voice.provider.needs_endpoint", { provider = label }):get()
	end
	if p.api_key_required ~= false and M.key(p.id) == "" then
		return ui.t("settings.voice.provider.needs_key", { provider = label }):get()
	end
	return nil
end

function M.ready(p: any?): boolean
	return p ~= nil and M.problem(p) == nil
end

function M.choose(id: string)
	local p = if id ~= M.LOCAL then M.find(id) else nil
	M.ensure(p)
	if id ~= M.LOCAL and not M.ready(p) then
		prefs.dictation:set(false)
	end
end

function M.payload(id: string): any
	local p = M.find(id)
	local keys = prefs.dictation_keys:peek() or {}
	local models = prefs.dictation_cloud_models:peek() or {}
	local urls = prefs.dictation_base_urls:peek() or {}
	local model = models[id]
	if model == nil or (model == "" and not (p and p.allow_model_edit)) then
		model = if p then p.default_model or "" else ""
	end
	local base_url = urls[id]
	if base_url == nil then
		base_url = if p and p.base_url then p.base_url else ""
	end
	return {
		provider = id,
		api_key = keys[id] or "",
		model = model,
		base_url = base_url,
	}
end

return M
