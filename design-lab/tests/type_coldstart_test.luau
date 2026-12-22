--!nonstrict
-- A cold start (lane 09): the engine just started, nothing has read the
-- font tables yet, and lane 03's duplicate copies a Design's located font
-- files to its copy. Also rows another build wrote behind this one's back.
-- Its own process, so the module's memory is really empty.
local Sfnt = require("../engine/type_sfnt")
local TF = require("../engine/type_fonts")
local F = require("./type_fixtures")

local failures = 0
local function check(ok: any, what: string)
	if ok then
		print("ok   " .. what)
	else
		failures += 1
		print("FAIL " .. what)
	end
end

local store = require("./type_fakedb").new()
local ins = "INSERT INTO %s (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?)"
-- what an earlier session left: a stored face, its scoped copy, two links
local open = Sfnt.unb64(F.ttf_open) :: string
store.db.exec("CREATE TABLE IF NOT EXISTS type_font_files (key TEXT PRIMARY KEY)")
store.db.exec(string.format(ins, "type_font_files"), { "doc-cold1", "Open", 400, 0, F.ttf_open, 1.2, 0 })
local copy = Sfnt.renamed(open, TF.scoped_name("doc-cold1"), "Regular", TF.scoped_name("doc-cold1")) :: string
store.db.exec(string.format(ins, "fonts"), { "doc-cold1-s", TF.scoped_name("doc-cold1"), 400, 0, Sfnt.b64(copy), 1.2, 0 })
store.db.exec("INSERT INTO font_links (did, url, key) VALUES (?, ?, ?)", { "src", "fonts/Open.ttf", "doc-cold1" })
store.db.exec("INSERT INTO font_links (did, url, key) VALUES (?, ?, ?)", { "other", "fonts/Open.ttf", "doc-cold1" })

TF.init({ db = store.db, load_font = function(_src)
	return {}
end })

local doc = { children = {}, fonts = { { name = "Open", styles = { { url = "fonts/Open.ttf", weight = 400 } } } } }
-- the duplicate: a copy of the document, then the links (first call into the module)
local copied = { did = "copy", doc = table.clone(doc) }
local n = TF.move_links("src", "copy")
check(n == 1 and TF.links("copy")["fonts/Open.ttf"] == "doc-cold1", "a cold duplicate copies the located file's link: " .. n)
check(TF.links("src")["fonts/Open.ttf"] == "doc-cold1", "the original keeps its own")
check(TF.document(copied)[1].styles[1].status == "ready", "the copy's style is ready")
local files = TF.bundle("copy", copied.doc)
check(#files == 1 and files[1].base64 == F.ttf_open, "and the copy bundles the face's own bytes")
check(next(TF.links("third")) == nil and TF.move_links("third", "x") == 0, "a Design without links copies none")

-- a row written since this engine read the table (another lane's code, or a build before it)
store.db.exec("INSERT INTO font_links (did, url, key) VALUES (?, ?, ?)", { "src", "fonts/Later.ttf", "doc-cold1" })
check(TF.move_links("src", "copy2") == 2 and TF.links("copy2")["fonts/Later.ttf"] == "doc-cold1", "move_links reads the table, not only memory")
local rows = store.db.query("SELECT url, key FROM font_links WHERE did = ?", { "copy2" }):await()
check(#rows == 2, "and writes the copy's rows: " .. #rows)

print(if failures == 0 then "type_coldstart: all passed" else `type_coldstart: {failures} failed`)
if failures > 0 then
	error("failures")
end
