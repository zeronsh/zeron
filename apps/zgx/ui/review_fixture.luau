-- The Review page's real pull request viewer on the gallery's fake GitHub
-- (demos/git_host), for tests/review_in_place.test.luau. Here, beside
-- app.luau, as a mounted script loads modules from its own directory down.

ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local example = require("@demos/example_git_review")

return example.demo()
