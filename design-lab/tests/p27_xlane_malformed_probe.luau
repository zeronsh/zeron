--!nonstrict
-- Run inside a private combined copy laid out as RUN/build/design-lab with lane 28's
-- review_support.luau, review_host_bridge.luau and lane 29's workspace_db.luau in RUN/tests and
-- build/design-lab/zeron.luau replaced as review_host_bridge says: luau tests/p27_xlane_malformed_probe.luau
-- Every line must say "closed".
-- Lane 27 probe on the combined tree: a malformed comment_visibility row makes
-- lane 28's review-link reader fail closed, with and without lane 27's hook.
local B = require("./review_host_bridge")
local S = require("./review_support")
local RS = require("../build/design-lab/engine/review_share")
local Comments = require("../build/design-lab/engine/comments")
local z = S.zeron
assert(type(RS.internal_of) == "function", "review_share.internal_of")
local good = RS.internal_of(B.did)
print("readable", type(good) == "table")
local function check(label: string)
	local hook = Comments.internal_ids
	local with = RS.internal_of(B.did)
	Comments.internal_ids = nil
	local ok, without = pcall(RS.internal_of, B.did)
	Comments.internal_ids = hook
	print(label, "with hook:", if with == nil then "closed" else "OPEN", "without hook:", if ok and without == nil then "closed" elseif not ok then "raised" else "OPEN")
end
for _, bad in { { "mx1", 2 }, { "", 1 }, { "mx3", "1" }, { "mx4", "" } } do
	z.db.exec("INSERT INTO comment_visibility (id, did, internal, at) VALUES (?, ?, ?, ?)", { bad[1], B.did, bad[2], 1 }):await()
	check(`malformed {bad[1]}={tostring(bad[2])}`)
	z.db.exec("DELETE FROM comment_visibility WHERE id = ?", { bad[1] }):await()
end
print("readable again", type(RS.internal_of(B.did)) == "table")
