-- Live frames for the board (tab/motion.luau). Live textures have no media
-- keys and are never stored. Bound the number and lifetime of frames in
-- flight, including when a window closes during a draw.
--
-- A waiter waits at most `args.wait` seconds (motion sends less than its
-- own call timeout). A frame whose waiter left is taken off the queue, so
-- the renderer never draws for nobody; one already rendering is kept for the
-- next request of the same stream (`late`). Each stream (shader, preset,
-- mask, uniforms) has at most PER_KEY frames queued: a newer request
-- replaces the oldest, so one stream can't fill the queue and starve another.
--
-- Replies: {base64} or {error, kind}; kind is "invalid" (that shader can't
-- play: don't ask again until the person retries), "unavailable" (no
-- renderer polling), "busy"/"superseded"/"timeout" (ask again soon) or
-- "failed" (the renderer couldn't draw it).
return function(z, serve, lookup, worker_state)
    local MAX_QUEUE = 12
    local PER_KEY = 2
    local NO_WORKER = "Start the local renderer with node design-lab/shaders/worker.cjs"
    local queue, sent, serial = {}, {}, 0
    local late = {}      -- stream key -> {reply, at}: rendered after its waiter left
    local active = -1000 -- os.time() of the last live request

    local function unqueue(frame)
        local i = table.find(queue, frame)
        if i then table.remove(queue, i) end
    end

    local function forget()
        local now = os.time()
        for ticket, frame in sent do
            if frame.expires <= now then sent[ticket] = nil end
        end
        local i = 1
        while i <= #queue do
            local f = queue[i]
            if f.gone or f.reply or f.expires <= now then table.remove(queue, i) else i += 1 end
        end
        for key, l in late do
            if now - l.at > 2 then late[key] = nil end
        end
    end

    local function invalid(message)
        return {error=message, kind="invalid"}
    end

    -- The worker's request for `args`, and the stream key, or nil and a reply.
    local function resolve(args)
        if type(args.id) ~= "string" or #args.id > 160 then return nil, nil, invalid("Unknown live shader") end
        local id, glyph = string.gsub(args.id, "^glyph/", "")
        local ok, row = pcall(lookup, id)
        if not ok or type(row) ~= "table" or type(row.id) ~= "string" then
            return nil, nil, invalid("Unknown live shader " .. string.sub(args.id, 1, 80))
        end
        local shader, preset
        if row.kind == "preset" then
            shader, preset = string.match(row.id, "^preset/(.+)%-(%d+)$")
        elseif row.kind == "shader" then
            shader = string.sub(row.id, 8)
            if shader == "soft-shape" then shader = "soft-shape-original" end
        end
        -- (the worker takes ^[a-z0-9_-]{1,96}$ only)
        if not shader or #shader > 96 or not string.match(shader, "^[a-z0-9_%-]+$") then
            return nil, nil, invalid("No live shader for " .. string.sub(row.id, 1, 80))
        end
        local uniforms = args.uniforms
        if type(uniforms) == "table" then uniforms = z.json.encode(uniforms) end
        if type(uniforms) ~= "string" or #uniforms > 4096 or uniforms == "" then uniforms = nil end
        local text = if type(args.text) == "string" and args.text ~= "" then string.sub(args.text, 1, 256) else nil
        local req = {kind="live", glyph=if glyph == 1 then true else nil, id=shader, preset=tonumber(preset),
            time=(tonumber(args.time) or 0) % 86400, uniforms=uniforms, text=text}
        local key = (if glyph == 1 then "glyph/" else "") .. shader .. "\0" .. (preset or "") .. "\0" .. (text or "") .. "\0" .. (uniforms or "")
        if args.field == true and shader == "chrome-pro" then
            req.field = true
            key ..= "\0field"
            if args.contour == true then
                req.contour = true
                key ..= "\0contour"
            end
        end
        if shader == "chrome-pro" or glyph == 1 then req.width,req.height=768,432 end
        if args.inputId then
            if type(args.inputId) ~= "string" or #args.inputId > 80 or not args.inputId:match("^[%d%-]+$") then
                return nil,nil,invalid("Invalid paint revision")
            end
            if args.input and (type(args.input) ~= "string" or #args.input>3500000 or args.input:sub(1,8)~="iVBORw0K") then
                return nil,nil,invalid("Expected a local canvas PNG")
            end
            req.input, req.inputId = args.input, args.inputId
            key ..= "\0"..args.inputId
        end
        return req, key, nil
    end

    serve("live_frame", function(args)
        active = os.time()
        local req, key, refusal = resolve(args)
        if not req then return refusal end
        forget()
        if worker_state and worker_state() == "none" then
            return {error=NO_WORKER, kind="unavailable"}
        end
        local l = late[key]
        if l then
            late[key] = nil
            if os.time() - l.at <= 1 then return l.reply end
        end
        local mine = {}
        for _, f in queue do
            if f.key == key then table.insert(mine, f) end
        end
        while #mine >= PER_KEY do
            local f = table.remove(mine, 1)
            f.reply = {error="Superseded", kind="superseded"}
            unqueue(f)
        end
        if #queue >= MAX_QUEUE then return {error="Renderer busy", kind="busy"} end
        serial += 1
        req.ticket = "live-" .. serial .. "-" .. os.time()
        local wait = math.clamp(tonumber(args.wait) or 8, 0.25, 8)
        local frame = {request=req, key=key, expires=os.time() + math.ceil(wait) + 1}
        table.insert(queue, frame)
        -- (polls fast at first: most frames are back within a few ms)
        local waited, delay = 0, 0.003
        while not frame.reply and waited < wait do
            z.sleep(delay):await()
            waited += delay
            if waited > 0.2 then delay = math.min(0.03, delay * 1.3) end
        end
        if not frame.reply then
            frame.gone = true
            unqueue(frame)
            if frame.taken then
                return {error="The renderer is catching up", kind="timeout"}
            end
            return {error="No live frame from the renderer", kind="timeout"}
        end
        return frame.reply
    end, true)

    local function nextFrame()
        forget()
        local frame = table.remove(queue, 1)
        if frame then
            frame.taken = true
            -- (time to render: an export or a first compile can take a while)
            frame.expires = os.time() + 8
            sent[frame.request.ticket] = frame
            return frame.request
        end
        return nil
    end

    local function complete(args)
        local frame = sent[args.ticket]
        if not frame then return false end
        sent[args.ticket] = nil
        local reply
        if type(args.base64) == "string" and args.base64 ~= "" and #args.base64 < 3000000 then
            reply = {base64=args.base64}
            if frame.request.contour and args.contour == true then reply.contour = true end
        else
            reply = {error="Unable to play this shader", kind="failed",
                detail=if type(args.error) == "string" then string.sub(args.error, 1, 200) else nil}
        end
        if frame.gone then
            if reply.base64 then late[frame.key] = {reply=reply, at=os.time()} end
        else
            frame.reply = reply
        end
        return true
    end

    -- Whether a board asked for live frames lately (render_next may then wait
    -- a moment for the next one instead of sending the worker to sleep).
    local function wanted()
        return os.time() - active <= 2
    end

    return nextFrame, complete, wanted
end
