-- At most one outstanding render. Neither the request nor its reply is
-- persisted unless the user or agent actually makes a design or image.
--
-- Optional image generation rides the same local worker but has its own slot,
-- so shaders and images never block or replace each other. The worker offers
-- images (polls render_next with {images=true}) only when the person set up a
-- local generator on that machine; without that offer nothing is generated.
-- A prompt is handed only to the worker; status replies carry the ticket and
-- a state, never the prompt or anything else from the job.
--
-- Returns `artifact` and a controller for automatic requests (design_execute's
-- Generate): controller.enqueue(args, onDone) queues a bounded number of jobs
-- behind that one image slot; each result is handed to onDone(base64) in a
-- task of its own (never inside the worker's reply, never under a lock held
-- here) and its returned fields become the ticket's terminal status.
return function(z, serve, lookup, accept, live)
    -- (tests drive a virtual clock; the service has no test_clock)
    local now: () -> number = if type(z.test_clock) == "function" then z.test_clock else os.time
    local current, serial = nil, 0
    local image = nil         -- the job queued or generating, if any
    local jobs = {}           -- ticket -> job, until collected or expired
    local worker = {seen=-1000, images=false, providers={}}
    local cancels = {}        -- tickets the worker should stop, sent with its next poll
    -- For live frames: "none" when no worker polls (answered at once, never
    -- queued), "busy" while it renders an export (it polls again after).
    local function worker_state()
        if current and current.taken and now() - current.start < 26 then return "busy" end
        -- (a first compile can keep a working renderer from polling for seconds)
        if now() - worker.seen > 10 then return "none" end
        return "ok"
    end
    local nextFrame, complete, wanted = require("./stream")(z, serve, lookup, worker_state)
    local LIVE_HOLD = 0.03    -- render_next waits this long for a live frame
    local IMAGE_ROW = {title="Generated image"}
    local NO_WORKER = "Start the local renderer with node design-lab/shaders/worker.cjs"
    local pending = {}        -- automatic image jobs waiting for the slot, oldest first
    local deliver, promote    -- (automatic queue, defined below)

    -- Only ids, labels, kinds and hints of configured providers are kept.
    local function providers_of(list: any): { any }
        local out = {}
        if type(list) ~= "table" then return out end
        for _, p in list do
            if #out >= 16 then break end
            if type(p) == "table" and type(p.id) == "string" and string.match(p.id, "^[%w][%w_%.%-]*$") and #p.id <= 48
                and (p.kind == "image" or p.kind == "svg" or p.kind == "stock") then
                local label = if type(p.label) == "string" and p.label ~= "" then string.sub(p.label, 1, 64) else p.id
                table.insert(out, {id=p.id, label=label, kind=p.kind,
                    hint=if p.hint == "fast" or p.hint == "detailed" then p.hint else nil,
                    references=if p.references == true then true else nil})
            end
        end
        return out
    end
    local function offers(kind: string?): boolean
        kind = kind or "image"
        for _, p in worker.providers do
            if p.kind == kind then return true end
        end
        return kind == "image" and worker.images
    end
    local function with_cancels(reply: any): any
        if #cancels == 0 then return reply end
        local out = table.clone(reply)
        out.cancel = cancels
        cancels = {}
        return out
    end

    serve("render_next", function(args)
        worker.seen = now()
        worker.images = type(args) == "table" and args.images == true
        worker.providers = providers_of(type(args) == "table" and args.providers)
        if current and not current.taken then
            current.taken = true
            return with_cancels(current.request)
        end
        promote()
        if image and not image.taken and not image.reply and offers(image.request.kind) then
            image.taken, image.taken_at = true, now()
            return with_cancels(image.request)
        end
        if #cancels > 0 then return with_cancels({idle=true}) end
        if type(args) == "table" and args.live then
            local req = nextFrame()
            if req then return req end
            -- (boards are playing: the next frame is usually a few ms away,
            -- so hold the poll briefly rather than send the worker to sleep)
            if wanted() then
                local waited = 0
                while waited < LIVE_HOLD and not (current and not current.taken) do
                    z.sleep(0.002):await()
                    waited += 0.002
                    req = nextFrame()
                    if req then return req end
                end
                if current and not current.taken then
                    current.taken = true
                    return current.request
                end
            end
        end
        return {idle=true}
    end, true)
    serve("render_result", function(args)
        worker.seen = now()
        if complete(args) then
            -- Reuse the reply for the next ready frame. Regular jobs still
            -- take precedence and idle renderers resume the normal poll.
            if args.more and not (current and not current.taken) and not (image and not image.taken)
                and not (worker.images and #pending > 0) then
                local ready = nextFrame()
                if ready then return ready end
            end
            return {accepted=true}
        end
        if current and args.ticket == current.request.ticket and current.taken then
            current.reply = args
            return {accepted=true}
        end
        if image and image.taken and not image.reply and args.ticket == image.request.ticket then
            if image.auto then
                local job = image
                image = nil
                deliver(job, args)
                return {accepted=true}
            end
            image.reply = {
                base64=if type(args.base64) == "string" and args.base64 ~= "" then args.base64 else nil,
                error=if type(args.error) == "string" then string.sub(args.error, 1, 200) else nil,
            }
            image.done = now()
            image = nil
            return {accepted=true}
        end
        return {expired=true}
    end, true)
    local function request(args)
        local row = lookup(args.id)
        assert(row.kind == "shader", "Pick a shader")
        if require("./image_effects")[row.id:sub(8)] then
            return {error="This filter needs the board underneath it. Use a live fill on a layer above the artwork."}
        end
        if current and now() - current.start < 26 then return {error="A shader is rendering. Try again shortly."} end
        local id = string.sub(row.id, 8)
        if id == "soft-shape" then id = "soft-shape-original" end
        local uniforms = args.uniforms
        if type(uniforms) == "table" then uniforms = z.json.encode(uniforms) end
        serial += 1
        local job = {start=now(), request={ticket=tostring(serial) .. "-" .. tostring(now()), id=id,
            text=args.text, time=args.time, uniforms=uniforms, preset=args.preset, gif=args.gif==true}}
        current = job
        repeat
            z.sleep(0.1):await()
        until job.reply or now()-job.start > (if job.taken then 23 else 3)
        if current == job then current = nil end
        if not job.reply then
            return {error=if job.taken then "Render timed out" else "Start the local renderer with node design-lab/shaders/worker.cjs"}
        end
        if job.reply.error then return {error=job.reply.error} end
        return accept(row, args, job.reply.base64)
    end
    serve("render_shader", request)
    z.tool({name="design_render",run=function(args)
        if args.still or args.gif then return request(args) end
        return live(args)
    end})

    -- Reuse the export slot. Only the bytes selected by the user cross
    -- the bridge. The worker cannot open a path provided by the plugin.
    local function artifact(data, zip)
        assert(#data <= 11200000, "Choose a file up to 8 MiB")
        assert(now()-worker.seen < 10, NO_WORKER)
        assert(not current or now()-current.start >= 26, "An export is running. Try again shortly.")
        serial += 1
        local job = {start=now(),request={ticket="artifact-"..serial.."-"..now(),
            kind="artifact",data=data,zip=zip}}
        current = job
        repeat z.sleep(0.05):await() until job.reply or now()-job.start >= 23
        if current == job then current = nil end
        assert(job.reply, "Artifact import timed out")
        assert(job.reply.artifact, job.reply.error or "Could not import this file")
        return job.reply.artifact,job.reply.warnings
    end

    -- ── image generation ────────────────────────────────────────────────
    local TAKE_WAIT = 25      -- seconds for the worker to pick a job up
    local RUN_WAIT = 100      -- seconds of generation (the provider stops at 90)
    local KEEP = 600          -- seconds a finished, uncollected image is held
    local PARKED = 2          -- finished, uncollected images held at most
    local POLL_WAIT = 20      -- one design_generate({ticket}) waits this long
    local UI_WAIT = 110       -- generate_image's own limit (callers allow 120)

    local function whole(v: any, lo: number, hi: number): boolean
        return v == nil or (type(v) == "number" and v == math.floor(v) and v >= lo and v <= hi)
    end

    local finish             -- (automatic queue, defined below)
    local not_set_up         -- (defined below)

    local function fail(job, message)
        if job.auto then
            finish(job, {status="failed", error=message})
            return
        end
        if not job.reply then job.reply, job.done = {error=message}, now() end
        if image == job then image = nil end
    end

    -- ── automatic requests ──────────────────────────────────────────────
    -- design_execute's Generate queues here without waiting. Jobs take the
    -- one image slot in turn (a direct request, already waiting there, goes
    -- first) and each ticket keeps a terminal snapshot for repeated lookups.
    local QUEUE_MAX = 12      -- automatic jobs queued, generating or applying at once
    local QUEUE_WAIT = 1500   -- seconds one may wait behind the others
    local APPLY_WAIT = 120    -- seconds onDone may take before the ticket fails
    local AUTO_KEEP = 900     -- seconds a terminal snapshot is held
    local FINISHED = 32       -- terminal snapshots held at most
    local autos = {}          -- ticket -> automatic job, until it expires
    local active = 0          -- automatic jobs not yet terminal
    local watching = false

    local function reason(e: any): string
        if type(e) == "table" then e = e.message or e.error end
        if type(e) ~= "string" or e == "" then return "Could not apply the image" end
        -- (drop a "file:line: " prefix from Luau errors)
        e = string.gsub(e, "^[^%s:]+:%d+: ", "")
        return string.sub(e, 1, 200)
    end

    -- Makes a job terminal exactly once and lets go of its prompt and bytes.
    function finish(job, fields): boolean
        if job.final then return false end
        local out = {}
        if type(fields) == "table" then
            for k, v in fields do
                if type(k) == "string" and k ~= "prompt" and k ~= "ticket" and k ~= "status" then out[k] = v end
            end
        end
        local s = if type(fields) == "table" then fields.status else nil
        out.status = if s == "conflict" or s == "failed" or s == "cancelled" then s else "completed"
        out.ticket = job.ticket
        job.final, job.done = out, now()
        -- (onEnd hears of an end whose result never reached onDone: failed,
        -- cancelled, timed out or expired; once, in a task of its own)
        local onEnd = if job.onDone ~= nil then job.onEnd else nil
        job.request, job.onDone, job.onEnd = nil, nil, nil
        if onEnd then
            local snap = table.clone(out)
            local function tell() pcall(onEnd, snap) end
            if type(z.task) == "function" then z.task(tell) else tell() end
        end
        active -= 1
        local i = table.find(pending, job)
        if i then table.remove(pending, i) end
        if image == job then image = nil end
        return true
    end

    local function snapshot(job)
        if job.final then return table.clone(job.final) end
        return {ticket=job.ticket, status=if job.taken then "generating" else "queued"}
    end

    -- Called from render_next: the oldest automatic job takes a free slot.
    function promote()
        if image or #pending == 0 then return end
        for i, job in pending do
            if offers(job.request.kind) then
                image = table.remove(pending, i)
                return
            end
        end
    end

    -- Called from render_result with the slot already freed, so the next job
    -- starts while this one is applied. onDone runs in a task of its own: the
    -- worker's reply never waits for a Design lock, and nothing here is held
    -- while onDone waits for one.
    function deliver(job, args)
        -- (the worker still finishing the previous image refuses this one:
        -- back to the front of the queue, a few times at most)
        if type(args.error) == "string" and string.find(args.error, "An image is generating", 1, true)
            and (job.retries or 0) < 5 then
            job.retries = (job.retries or 0) + 1
            job.taken, job.taken_at = nil, nil
            table.insert(pending, 1, job)
            return
        end
        job.reply = true
        local bytes = if type(args.base64) == "string" and args.base64 ~= "" then args.base64 else nil
        if job.request and job.request.kind == "svg" then
            bytes = if type(args.svg) == "string" and args.svg ~= "" and #args.svg <= 4 * 1024 * 1024 then args.svg else nil
        end
        if not bytes then
            finish(job, {status="failed", error=if type(args.error) == "string" and args.error ~= ""
                then string.sub(args.error, 1, 200) else "Could not generate this image"})
            return
        end
        local onDone = job.onDone
        job.onDone, job.applying = nil, now()
        local function run()
            local ok, fields = pcall(onDone, bytes, {attribution=if type(args.attribution) == "table" then args.attribution else nil})
            if job.final then return end -- (timed out meanwhile: this answer is dropped)
            if ok then
                finish(job, if type(fields) == "table" then fields else {})
            else
                finish(job, {status="failed", error=reason(fields)})
            end
        end
        if type(z.task) == "function" then z.task(run) else run() end
    end

    local function sweep_auto(t: number)
        -- (a worker generating or exporting may poll less often)
        local gone = t - worker.seen > TAKE_WAIT and not (image and image.taken) and not (current and current.taken)
        for _, job in table.clone(pending) do
            if t - job.start > QUEUE_WAIT then
                finish(job, {status="failed", error="Image generation timed out"})
            elseif t - job.start > TAKE_WAIT and (gone or not offers(job.kind)) then
                finish(job, {status="failed", error=if t - worker.seen <= 5 and not offers(job.kind)
                    then not_set_up(job.kind) else NO_WORKER})
            end
        end
        local kept = {}
        for ticket, job in autos do
            if job.applying and not job.final and t - job.applying > APPLY_WAIT then
                finish(job, {status="failed", error="Applying the image timed out"})
            end
            if job.final then
                if t - job.done > AUTO_KEEP then autos[ticket] = nil else table.insert(kept, job) end
            end
        end
        if #kept > FINISHED then
            table.sort(kept, function(a, b) return a.done > b.done end)
            for i = FINISHED + 1, #kept do autos[kept[i].ticket] = nil end
        end
    end

    -- Expires the queued job when no worker takes it or its generator hangs,
    -- and drops results nobody came back for.
    local function sweep()
        local t = now()
        local job = image
        if job then
            if not job.taken and t - job.start > TAKE_WAIT then
                fail(job, if t - worker.seen <= 5 and not worker.images then "Image generation is not set up" else NO_WORKER)
            elseif job.taken and t - job.taken_at > RUN_WAIT then
                fail(job, "Image generation timed out")
            end
        end
        local parked = {}
        for ticket, j in jobs do
            if j.collected or (j.reply and t - j.done > KEEP) then
                jobs[ticket] = nil
            elseif j.reply then
                table.insert(parked, j)
            end
        end
        table.sort(parked, function(a, b) return a.done > b.done end)
        for i = PARKED + 1, #parked do jobs[parked[i].request.ticket] = nil end
        sweep_auto(t)
    end

    -- While automatic jobs are open, timeouts fire without anyone asking.
    local function watch()
        if watching or type(z.task) ~= "function" then return end
        watching = true
        z.task(function()
            while active > 0 do
                z.sleep(1):await()
                pcall(sweep)
            end
            watching = false
        end)
    end

    function not_set_up(kind: string?): string
        return if kind == "svg" then "SVG generation is not set up"
            elseif kind == "stock" then "No stock source is set up" else "Image generation is not set up"
    end

    local function check(args): string?
        local kind = args.kind
        if kind ~= nil and kind ~= "image" and kind ~= "svg" and kind ~= "stock" then return "Expected image, svg or stock" end
        if args.provider ~= nil and (type(args.provider) ~= "string" or #args.provider > 48) then return "Unknown provider" end
        local prompt = args.prompt
        if type(prompt) ~= "string" or not string.find(prompt, "%S") then
            return if kind == "stock" then "Search for something" else "Describe the image to generate"
        end
        local length = utf8.len(prompt)
        if not length then return "Prompt must be text" end
        if kind == "stock" and length > 100 then return "Stock searches are limited to 100 characters" end
        if length > 1000 then return "Prompt is longer than 1000 characters" end
        if args.references ~= nil then
            if type(args.references) ~= "table" or #args.references > 4 then return "Use at most 4 reference images" end
            for _, r in args.references do
                if type(r) ~= "string" or #r > 4 * 1024 * 1024 then return "Reference images must be up to 3 MiB" end
            end
        end
        if not whole(args.width, 256, 2048) or not whole(args.height, 256, 2048) then
            return "Width and height must be whole numbers from 256 to 2048"
        end
        if not whole(args.seed, 0, 4294967295) then return "Seed must be a whole number from 0 to 4294967295" end
        if args.did ~= nil and type(args.did) ~= "string" then return "Expected a design id" end
        return nil
    end

    local function new_ticket(): string
        serial += 1
        return string.format("img-%d-%06x%06x", serial, math.random(0, 0xffffff), math.random(0, 0xffffff))
    end

    local function start(args)
        if type(args) ~= "table" then args = {} end
        local err = check(args)
        if err then return nil, err end
        sweep()
        if image then return nil, "An image is generating. Try again shortly." end
        if now() - worker.seen > 30 then return nil, NO_WORKER end
        if not offers("image") then return nil, "Image generation is not set up" end
        if args.kind ~= nil and args.kind ~= "image" then return nil, "Use Generate for SVG and stock requests" end
        local ticket = new_ticket()
        local job = {start=now(), did=args.did, request={ticket=ticket, kind="image", provider=args.provider, prompt=args.prompt,
            width=args.width, height=args.height, seed=args.seed}}
        image, jobs[ticket] = job, job
        return job
    end

    local controller = {}

    -- {ticket, status="queued"} or {error}. Never waits, so a caller may hold
    -- its Design lock. onDone(base64) -> fields runs once, after the image
    -- arrives; fields.status may be "conflict" or "failed" (else "completed").
    -- onEnd(snapshot), optional, runs once instead when the job ends before
    -- its result reaches onDone (failed, cancelled, timed out, worker gone).
    function controller.enqueue(args, onDone, onEnd)
        if type(args) ~= "table" then args = {} end
        if type(onDone) ~= "function" then return {error="Expected a callback"} end
        if onEnd ~= nil and type(onEnd) ~= "function" then return {error="Expected a callback"} end
        local err = check(args)
        if err then return {error=err} end
        sweep()
        if now() - worker.seen > 30 then return {error=NO_WORKER} end
        local kind = args.kind or "image"
        if not offers(kind) then return {error=not_set_up(kind)} end
        if active >= QUEUE_MAX then return {error="Too many images are queued. Try again shortly."} end
        local ticket = new_ticket()
        local job = {auto=true, ticket=ticket, start=now(), onDone=onDone, onEnd=onEnd, kind=kind, request={ticket=ticket,
            kind=kind, provider=args.provider, prompt=args.prompt, references=args.references,
            width=if kind == "stock" then nil else args.width, height=if kind == "stock" then nil else args.height,
            seed=if kind == "stock" then nil else args.seed}}
        autos[ticket] = job
        table.insert(pending, job)
        active += 1
        watch()
        return {ticket=ticket, status="queued"}
    end

    -- {ticket, status, ...} at once: queued or generating, then the terminal
    -- snapshot, as often as asked until it expires.
    function controller.status(ticket)
        sweep()
        local job = if type(ticket) == "string" then autos[ticket] else nil
        if not job then return {error="Unknown or expired ticket"} end
        return snapshot(job)
    end

    -- Stops an automatic job: a queued one at once, a generating one is told to
    -- the worker with its next poll and its answer is dropped. A job already
    -- being applied finishes.
    function controller.cancel(ticket)
        local job = if type(ticket) == "string" then autos[ticket] else nil
        if not job then return {error="Unknown or expired ticket"} end
        if job.final then return snapshot(job) end
        if job.applying then return {error="The result is being applied", ticket=ticket, status="applying"} end
        if job.taken then table.insert(cancels, ticket) end
        finish(job, {status="cancelled", error="Cancelled"})
        return snapshot(job)
    end

    function controller.providers()
        local seen = now() - worker.seen <= 30
        local out = {}
        if not seen then return out end
        for _, p in worker.providers do table.insert(out, table.clone(p)) end
        if #out == 0 and worker.images then table.insert(out, {id="local", label="Local model", kind="image"}) end
        return out
    end

    function controller.state()
        sweep()
        local seen = now() - worker.seen <= 30
        local applying = false
        for _, job in autos do
            if job.applying and not job.final then
                applying = true
                break
            end
        end
        return {worker=seen, localImage=seen and offers("image"), localSvg=seen and offers("svg"),
            stock=seen and offers("stock"), busy=image ~= nil or applying,
            queued=#pending > 0, count=active, providers=controller.providers()}
    end

    -- Waits up to `limit` seconds. Returns the final reply (made into an
    -- image, once) or nil while the job is still queued or generating.
    local function settle(job, limit: number)
        local until_ = now() + limit
        while not job.reply do
            sweep()
            if job.reply then break end
            if now() >= until_ then return nil end
            z.sleep(0.1):await()
        end
        if job.collected then return {error="Unknown or expired ticket"} end
        job.collected = true
        jobs[job.request.ticket] = nil
        local reply = job.reply
        if reply.error or not reply.base64 then return {error=reply.error or "Could not generate this image"} end
        return accept(IMAGE_ROW, {did=job.did}, reply.base64)
    end

    -- For agents: tool calls end after 30 s and generation can take 90 s, so
    -- the first call queues the job and replies {ticket,status}; later calls
    -- with {ticket} wait up to 20 s each and reply {ticket,status} until the
    -- final {did,name,fill,...} or {error}.
    z.tool({name="design_generate", run=function(args)
        if type(args) ~= "table" then args = {} end
        if args.ticket ~= nil then
            sweep()
            local auto = if type(args.ticket) == "string" then autos[args.ticket] else nil
            if auto then
                local until_ = now() + POLL_WAIT
                while not auto.final and now() < until_ do
                    z.sleep(0.1):await()
                    sweep()
                end
                return snapshot(auto)
            end
            local job = if type(args.ticket) == "string" then jobs[args.ticket] else nil
            if not job or job.ui or job.collected then return {error="Unknown or expired ticket"} end
            local done = settle(job, POLL_WAIT)
            if done then return done end
            return {ticket=job.request.ticket, status=if job.taken then "generating" else "queued"}
        end
        local job, err = start(args)
        if not job then return {error=err} end
        return {ticket=job.request.ticket, status="queued"}
    end})

    -- For the window: one call that waits for the image and replies
    -- {did,name,fill,...} or {error}. Its ticket is never handed out. Served
    -- safe so the Design is not held for the whole generation.
    serve("generate_image", function(args)
        local job, err = start(args)
        if not job then return {error=err} end
        job.ui = true
        local done = settle(job, UI_WAIT)
        if done then return done end
        job.collected = true
        fail(job, "Image generation timed out")
        jobs[job.request.ticket] = nil
        return {error="Image generation timed out"}
    end, true)
    return artifact, controller
end
