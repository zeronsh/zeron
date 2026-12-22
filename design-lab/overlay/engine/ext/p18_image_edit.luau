--!nonstrict
-- Lane 18 service calls and the design_image_edit agent tool.
local Edit = require("../imgedit")

return {
	id = "18-image-edit",
	install = function(env)
		local z = env.zeron
		local Library = require("../library")
		local E = Edit.install({
			zeron = z, serve = env.serve, emit = env.emit, held = env.held,
			exclusive = env.exclusive, tell_changed = env.tell_changed,
			controller = function()
				local get = Library.image_controller
				return if type(get) == "function" then get() else nil
			end,
		})
		local function ids_of(args: any): { string }
			if type(args.ids) == "table" then
				local out = {}
				for _, id in args.ids do
					if type(id) == "string" then
						table.insert(out, id)
					end
				end
				return out
			end
			if type(args.id) == "string" then
				return { args.id }
			end
			if type(args.target) == "string" then
				return { args.target }
			end
			return {}
		end
		local function held(args: any)
			if type(args.did) ~= "string" then
				error("bad_params: supply did", 0)
			end
			env.held(args.did)
		end

		env.serve("imgedit_info", function(args)
			held(args)
			return E.info(args.did, ids_of(args))
		end, true)
		env.serve("imgedit_preview", function(args)
			if args.key == nil then
				held(args)
			end
			return E.preview(args)
		end, true)
		env.serve("imgedit_drop_preview", function(args)
			E.drop_preview(args.did, args.layer)
			return {}
		end, true)
		-- One job per layer: a batch is several tickets that run in turn.
		env.serve("imgedit_apply", function(args)
			held(args)
			local out = {}
			for _, id in ids_of(args) do
				table.insert(out, E.enqueue({ did = args.did, layer = id, op = args.op, params = args.params,
					expectedVersion = args.expectedVersion, by = "person" }))
			end
			return { jobs = out }
		end, true)
		env.serve("imgedit_status", function(args)
			if type(args.tickets) == "table" then
				local out = {}
				for _, t in args.tickets do
					table.insert(out, E.status(tostring(t)))
				end
				return { jobs = out }
			end
			return { jobs = E.list(if type(args.did) == "string" then args.did else nil) }
		end, true)
		env.serve("imgedit_cancel", function(args)
			return E.cancel(tostring(args.ticket))
		end, true)
		env.serve("imgedit_retry", function(args)
			return E.retry(tostring(args.ticket), "person")
		end, true)
		env.serve("imgedit_background", function(args)
			return E.background(tostring(args.ticket), args.base64)
		end, true)
		env.serve("imgedit_restore", function(args)
			held(args)
			return E.restore(args.did, ids_of(args), "person")
		end, true)

		local ACTIONS = {
			remove_background = "cutout", ["remove-background"] = "cutout",
			replace_background = "replace", ["replace-background"] = "replace",
			vectorize = "vectorize", ["vectorize-image"] = "vectorize",
		}
		z.tool({ name = "design_image_edit", run = function(args, call)
			args = if type(args) == "table" then args else {}
			local chat = call and call.chat
			local action = args.action
			if action == "status" then
				if type(args.ticket) == "string" then
					return E.status(args.ticket)
				end
				return { jobs = E.list(if type(args.did) == "string" then args.did else nil) }
			elseif action == "cancel" then
				return E.cancel(tostring(args.ticket))
			elseif action == "retry" then
				return E.retry(tostring(args.ticket), "agent")
			elseif action == "background" then
				return E.background(tostring(args.ticket), args.base64)
			elseif action == "restore" then
				if type(args.did) ~= "string" then
					return { error = "Supply did" }
				end
				return E.restore(args.did, ids_of(args), "agent", chat)
			elseif action == "info" then
				if type(args.did) ~= "string" then
					return { error = "Supply did" }
				end
				return E.info(args.did, ids_of(args))
			end
			local op = ACTIONS[action]
			if not op then
				return { error = "action is remove_background, replace_background, vectorize, restore, status, cancel, retry, background or info" }
			end
			local params = args.params
			if type(params) == "string" and params ~= "" then
				local ok, decoded = pcall(z.json.decode, params)
				if not ok or type(decoded) ~= "table" then
					return { error = "params must be a JSON object" }
				end
				params = decoded
			end
			params = if type(params) == "table" then params else {}
			for _, k in { "prompt", "provider", "color", "placement", "model" } do
				if args[k] ~= nil then
					params[k] = args[k]
				end
			end
			if op == "replace" and params.provider == nil then
				params.provider = if type(params.color) == "string" then "color" else "local"
			end
			local ids = ids_of(args)
			if #ids == 0 then
				return { error = "Supply target (or ids) with the image layers" }
			end
			if #ids > 16 then
				return { error = "Edit at most 16 layers at once" }
			end
			local out = {}
			for _, id in ids do
				table.insert(out, E.enqueue({ did = args.did, layer = id, op = op, params = params,
					expectedVersion = args.expectedVersion, by = "agent", chat = chat }))
			end
			return { jobs = out, poll = "design_image_edit {action=\"status\", ticket}" }
		end })
	end,
}
