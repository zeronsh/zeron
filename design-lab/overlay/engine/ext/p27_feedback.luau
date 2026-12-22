--!nonstrict
-- Lane 27 (feedback, audit 200–205): service calls for the Comments panel
-- and the `design_comments` agent tool. Logic: engine/thread_feedback.luau.
--
--   feedback_state     {did}                          threads' unread, missing, page, files, snapshot, selection, sent; open revisions
--   comment_attach     {did, comment, base64, name?, kind?}   a reference image (8 per comment) or the pin's snapshot
--   comment_detach     {did, id}
--   comment_seen       {did, ids?}                    marks threads read (all without ids)
--   comment_context    {did, id, selection, rect?}    the exact selection and target box at pin time
--   comment_move       {did, id, screen, x, y, node?, nx?, ny?}
--   comment_bulk       {did, action = resolve|reopen|delete, ids?}   ids nil: every open (resolve) or resolved (reopen) one
--   feedback_brief     {did, ids?, mode = direct|copies}           the agent brief; copies made first (one undo step)
--   feedback_revisions {did, all?}
--   feedback_accept    {did, rid, keys? | "all"}      changes from a copy into the original (one undo step)
--   feedback_close     {did, rid, remove?}            closes a revision, optionally deleting its copy
-- Events: `comments` {did, by, action} after comment changes, `feedback`
-- {did} after revision changes.

local Designs = require("../designs")
local Edit = require("../edit")
local Comments = require("../comments")
local Images = require("../images")
local Feedback = require("../thread_feedback")

local function pages(): any?
	local ok, P = pcall(function()
		return require("../doc_pages")
	end)
	return if ok and type(P) == "table" then P else nil
end

return {
	id = "27-feedback",
	install = function(env: any)
		local zeron, serve, emit, held, exclusive, tell_changed = env.zeron, env.serve, env.emit, env.held, env.exclusive, env.tell_changed
		local F = Feedback.bind(zeron, Designs, Edit, Comments, Images, pages())
		-- .zreview bundles carry comment pictures (engine/review.luau, via p27)
		Comments.feedback_files = F.review
		-- review links (lane 28) leave internal threads out: feedback.md "Visibility"
		Comments.internal_ids = F.internal_ids

		local function did_of(args: any): string
			if type(args) ~= "table" or type(args.did) ~= "string" then
				error("bad_params: needs a did", 0)
			end
			return args.did
		end
		local function changed_comments(did: string, action: string)
			emit("comments", { did = did, by = "person", action = action })
		end

		serve("feedback_state", function(args)
			local d = held(did_of(args))
			return F.state(d, "You")
		end, true)

		serve("comment_attach", function(args)
			local d = held(did_of(args))
			local f = F.attach(d.did, args.comment, args.base64, args.name, args.kind)
			changed_comments(d.did, "attach")
			return f
		end)

		serve("comment_detach", function(args)
			local d = held(did_of(args))
			F.detach(d.did, args.id)
			changed_comments(d.did, "detach")
			return { ok = true }
		end)

		serve("comment_seen", function(args)
			local d = held(did_of(args))
			local n = F.mark_seen(d.did, args.ids)
			emit("feedback", { did = d.did, seen = n })
			return { seen = n }
		end)

		serve("comment_context", function(args)
			local d = held(did_of(args))
			F.set_context(d.did, args.id, args.selection, args.rect)
			return { ok = true }
		end)

		serve("comment_move", function(args)
			local d = held(did_of(args))
			local r = F.move(d, args)
			changed_comments(d.did, "move")
			return r
		end)

		-- internal (team only) or shared; from the Lab, so either way
		serve("comment_visibility", function(args)
			local d = held(did_of(args))
			local r = F.set_internal(d.did, args.id, args.internal, "person")
			changed_comments(d.did, "visibility")
			return r
		end)

		serve("comment_bulk", function(args)
			local d = held(did_of(args))
			local r = F.bulk(d.did, args.action, args.ids, { author = "You" })
			if r.count > 0 then
				changed_comments(d.did, args.action)
			end
			return r
		end)

		serve("feedback_brief", function(args)
			local d = held(did_of(args))
			local r = F.brief(d, args.ids, args.mode)
			if r.commit then
				tell_changed(d, r.commit, "person", "Copy Screens for feedback", nil, nil, r.made)
			end
			r.commit, r.made = nil, nil
			r.version = d.version
			changed_comments(d.did, "brief")
			emit("feedback", { did = d.did })
			return r
		end)

		serve("feedback_revisions", function(args)
			local d = held(did_of(args))
			return { did = d.did, version = d.version, revisions = F.revisions(d, args.all == true) }
		end, true)

		serve("feedback_accept", function(args)
			local d = held(did_of(args))
			local r = F.accept(d, args.rid, args.keys)
			if r.commit then
				tell_changed(d, r.commit, "person", "Accept feedback changes", nil, nil, nil)
			end
			r.commit = nil
			r.version = d.version
			emit("feedback", { did = d.did })
			return r
		end)

		serve("feedback_close", function(args)
			local d = held(did_of(args))
			local r = F.close(d, args.rid, args.remove == true)
			if r.commit then
				tell_changed(d, r.commit, "person", "Discard feedback copy", nil, nil, nil)
			end
			r.commit = nil
			r.version = d.version
			emit("feedback", { did = d.did })
			return r
		end)

		-- The agents' comments tool (audit 205): list (filter by layer,
		-- Screen, status, unread; images come back with the call), create,
		-- reply, resolve, reopen, attach.
		zeron.tool({
			name = "design_comments",
			run = function(args: any, call: any): any
				args = if type(args) == "table" then args else {}
				local chat = call and call.chat
				if type(args.did) ~= "string" then
					return { error = "design_comments needs did (from design_state)" }
				end
				local ok, r = pcall(function()
					return exclusive(args.did, function()
						local d = held(args.did)
						local out = F.agent(d, args, chat)
						if args.action and args.action ~= "list" then
							emit("comments", { did = d.did, by = "agent", chat = chat, action = args.action })
						end
						return out
					end)
				end)
				if not ok then
					local msg = string.gsub(tostring(r), "^bad_params: ", "")
					return { error = msg }
				end
				return r
			end,
		})
	end,
}
