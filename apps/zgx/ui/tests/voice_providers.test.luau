local PAGE = "#settings-page"

local function voice(provider: string?, on: boolean?): any
	local app = mount("shell_fixture.luau")
	app:resize(1200, 900)
	app:frames(30)
	app:set_state("settings_dictation", if on == nil then true else on)
	if provider then
		app:set_state("settings_dictation_provider", provider)
	end
	app:command("shell.settings")
	app:frames(20)
	app:click('#settings-nav >> role:tab "Voice"')
	app:frames(30)
	return app
end

local function shows(app: any, text: string): boolean
	return app:tree(PAGE):find(text, 1, true) ~= nil
end

local function choose_provider(app: any, label: string)
	app:click(`{PAGE} >> role:button "Provider"`)
	app:frames(5)
	app:click(`role:menuitem "{label}"`)
	app:frames(10)
end

test("voice: the page starts local and offers external providers", function()
	local app = voice()
	expect(shows(app, "On this device")).to_be(true)
	expect(shows(app, "Runs on this device. Audio never leaves your computer.")).to_be(true)
	expect(shows(app, "Speech models")).to_be(true)
	expect(app:has(`{PAGE} >> role:textbox "API key"`)).to_be(false)
	expect(app:error()).to_be(nil)
end)

test("voice: a cloud provider asks for a key and model instead of local models", function()
	local app = voice()
	choose_provider(app, "Google Gemini")
	expect(app:state("settings_dictation_provider")).to_be("gemini")
	expect(shows(app, "Audio is sent to Google Gemini")).to_be(true)
	expect(app:has(`{PAGE} >> role:textbox "API key"`)).to_be(true)
	expect(shows(app, "Speech models")).to_be(false)
	expect(app:has(`{PAGE} >> role:button "Download"`)).to_be(false)
	expect(app:has(`{PAGE} >> role:button "Get API key"`)).to_be(true)
	app:click(`{PAGE} >> role:button "Get API key"`)
	app:frames(5)
	local calls = app:state("settings_stub_calls") or {}
	expect(calls[#calls]).to_be("open_url:https://aistudio.google.com/app/apikey")
	expect(app:error()).to_be(nil)
end)

test("voice: a provider key turns dictation on and stays with its provider", function()
	local app = voice("openai", false)
	app:fill(`{PAGE} >> role:textbox "API key"`, "  sk-test  ")
	app:frames(5)
	app:click(`{PAGE} >> role:switch "Dictation"`)
	app:frames(10)
	expect(app:state("settings_dictation")).to_be(true)
	expect((app:state("settings_dictation_api_keys") or {}).openai).to_be("sk-test")
	expect((app:state("settings_dictation_cloud_models") or {}).openai).to_be("gpt-4o-mini-transcribe")
	choose_provider(app, "Google Gemini")
	expect(app:state("settings_dictation")).to_be(false)
	choose_provider(app, "OpenAI")
	expect((app:state("settings_dictation_api_keys") or {}).openai).to_be("sk-test")
	expect(app:error()).to_be(nil)
end)

test("voice: a custom provider edits its endpoint and model without needing a key", function()
	local app = voice("custom", false)
	expect(app:has(`{PAGE} >> role:textbox "Endpoint URL"`)).to_be(true)
	expect(app:has(`{PAGE} >> role:textbox "Model"`)).to_be(true)
	expect(app:has(`{PAGE} >> role:textbox "API key"`)).to_be(true)
	expect(app:has(`{PAGE} >> role:button "Get API key"`)).to_be(false)
	app:fill(`{PAGE} >> role:textbox "Model"`, "whisper-1")
	app:fill(`{PAGE} >> role:textbox "Endpoint URL"`, "http://localhost:9000/v1")
	app:frames(5)
	app:click(`{PAGE} >> role:switch "Dictation"`)
	app:frames(10)
	expect(app:state("settings_dictation")).to_be(true)
	expect((app:state("settings_dictation_cloud_models") or {}).custom).to_be("whisper-1")
	expect((app:state("settings_dictation_base_urls") or {}).custom).to_be("http://localhost:9000/v1")
	expect(app:error()).to_be(nil)
end)

test("voice: dictation reads the selected provider's saved configuration", function()
	local app = mount("voice_cloud_fixture.luau")
	app:frames(10)
	local out = app:state("voice_cloud_fixture_out") or {}
	expect(out.gemini.provider).to_be("gemini")
	expect(out.gemini.api_key).to_be("AIza-test")
	expect(out.gemini.model).to_be("gemini-2.5-flash")
	expect(out.gemini.base_url).to_be("https://generativelanguage.googleapis.com/v1beta")
	expect(out.custom.provider).to_be("custom")
	expect(out.custom.api_key).to_be("")
	expect(out.custom.model).to_be("whisper-1")
	expect(out.custom.base_url).to_be("http://localhost:9000/v1")
	expect(app:error()).to_be(nil)
end)
