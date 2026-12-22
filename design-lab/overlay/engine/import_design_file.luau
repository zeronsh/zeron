local SavedNames = require("./saved_names")
-- A picker may outlive the 30-second agent call. A ticket belongs to the
-- initiating chat, and exactly one desktop window can claim the dialog.
local Designs = require("./designs")
return function(z, serve, emit, import)
    local jobs = {}
    local function finish(job, result)
        job.result = result
        job.untilTime = os.time() + 300
        return result
    end

    -- Where the design lives, read now (lane 03 links a file only after the
    -- desktop window opened it): "linked" saves back to a file on the
    -- person's disk, "local" is a copy held in the Lab. Neither grants the
    -- caller any access to a file, so no path is given.
    local function storage(result)
        if type(result) ~= "table" or type(result.did) ~= "string" then return result end
        local ok, link = pcall(function() return require("./file_link").link(result.did) end)
        result.linked = ok and link ~= nil
        result.storage = if result.linked then "linked" else "local"
        return result
    end

    local function publish(made, chat, source)
        local result = {
            status="imported", did=made.did, name=made.name, version=made.version,
            warnings=made.warnings, missingImages=made.images, source=source,
        }
        if chat then
            -- Keep the board addressable even before the panel mounts.
            local key = "tabs:" .. chat
            local previous = Designs.kv_get(key)
            local tabs = {made.did}
            for _, id in if type(previous) == "table" then previous else {} do
                if id ~= made.did then table.insert(tabs, id) end
            end
            Designs.kv_set(key, tabs)
        end
        emit("design_file_opened", {chat=chat, did=made.did, name=made.name})
        return storage(result)
    end

    local function load(args, chat, name, source)
        if type(args.text) ~= "string" or #args.text > 24*1024*1024 then
            return {error="Expected design file JSON up to 24 MiB"}
        end
        local ok, made = pcall(import, {format=SavedNames.KEY, text=args.text, name=name, assets=args.assets, designFileOnly=true})
        if not ok or type(made) ~= "table" or not made.did then
            return {error="Could not import the document. Choose a valid design file file."}
        end
        return publish(made, chat, source or "text")
    end

    serve("design_file_picker", function(args)
        local job = jobs[args.ticket]
        if not job or job.result or job.untilTime <= os.time() then return {accepted=false} end
        if args.action == "claim" and not job.claimed then
            job.claimed = true
            return {accepted=true}
        end
        if not job.claimed or job.loading then return {accepted=false} end
        if args.action == "cancel" then
            finish(job, {status="cancelled"})
        elseif args.action == "fail" then
            finish(job, {error="Could not read the selected design file file"})
        elseif args.action == "import" then
            job.loading = true
            job.untilTime = os.time() + 150
            local result = load(args, job.chat, job.name or args.name, "picker")
            finish(job, result)
            return result
        else
            return {accepted=false}
        end
        return {accepted=true}
    end)

    z.tool({name="design_import_file", run=function(args, call)
        local chat = call and call.chat
        if args.path ~= nil then
            return {error="For a local path use the Lab CLI: zeron plugin design-import FILE. Omit path for the desktop picker."}
        end
        if args.name ~= nil and (type(args.name) ~= "string" or not args.name:find("%S") or #args.name > 256) then
            return {error="Use a nonempty design name up to 256 bytes"}
        end
        if args.text ~= nil then
            if args.ticket ~= nil then return {error="Pass text or a ticket, not both"} end
            return load(args, chat, args.name, "text")
        end
        local ticket = args.ticket
        for id, job in jobs do
            if job.untilTime <= os.time() then
                jobs[id] = nil
            elseif not ticket and not job.result then
                if chat ~= job.chat then return {error="A file picker is already open"} end
                ticket = id
            end
        end
        if not ticket then
            ticket = string.format("file-%06x%06x%06x", math.random(0,0xffffff), math.random(0,0xffffff), math.random(0,0xffffff))
            jobs[ticket] = {chat=chat, name=args.name, untilTime=os.time()+300}
            emit("design_file_picker", {ticket=ticket})
        end
        local job = jobs[ticket]
        if not job or job.chat ~= chat then return {error="Unknown or expired picker ticket"} end
        -- Return fast for typical imports. Slow choices can be polled without
        -- displaying another picker or importing another copy.
        for i=1,80 do
            if job.result then return storage(job.result) end
            if i == 51 and not job.claimed then
                return finish(job, {error="Open the Design Lab desktop window and try again, or supply design file JSON as text."})
            end
            z.sleep(0.1):await()
        end
        return if job.result then storage(job.result) else {status="pending",ticket=ticket}
    end})
end
