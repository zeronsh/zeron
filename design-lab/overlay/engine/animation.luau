-- Agent edits share the timeline editor's codec. Compare the raw previous
-- value in SQLite too, since a UI save can land while the tool is suspended.
return function(z, designs, images, timeline, emit)
    local db = z.db
    local conflict = "Timeline changed. Read it again and reapply your edits."
    local function read(did)
        local rows = db.query("SELECT data FROM design_timeline WHERE did = ?", {did}):await()
        return rows[1] and rows[1].data
    end
    local function result(did, data)
        return {did=did, data=data or timeline.encode(timeline.blank()),
            revision=if data then images.key(data) else "new"}
    end
    return function(args)
        local did = args.did
        assert(type(did) == "string" and designs.exists(did), "Unknown design")
        db.exec("CREATE TABLE IF NOT EXISTS design_timeline (did TEXT PRIMARY KEY, data TEXT NOT NULL, updated INTEGER NOT NULL)"):await()
        local previous = read(did)
        local current = result(did, previous)
        if args.data == nil then return current end
        assert(args.expected == current.revision, conflict)
        assert(type(args.data) == "string" and #args.data <= 65536, "Expected timeline JSON up to 64 KiB")
        local doc = z.json.decode(args.data)
        assert(type(doc) == "table" and doc.v == 1 and type(doc.tracks) == "table", "Expected v=1 and tracks")
        for id, track in doc.tracks do
            assert(type(id) == "string" and id ~= "" and type(track) == "table", "Invalid track")
            for prop, keys in track do
                assert(timeline.REST[prop] and type(keys) == "table" and #keys > 0, "Expected keys for x, y, rotate, scale or opacity")
                for i, k in keys do
                    assert(type(i) == "number" and type(k) == "table" and type(k.t) == "number"
                        and type(k.v) == "number" and math.abs(k.v) <= 1000000, "Invalid keyframe")
                end
            end
        end
        local data = timeline.encode(timeline.normalize(doc))
        assert(#data <= 65536, "Timeline too large")
        if previous then
            db.exec("UPDATE design_timeline SET data=?, updated=? WHERE did=? AND data=?", {data,os.time(),did,previous}):await()
        else
            db.exec("INSERT OR IGNORE INTO design_timeline (did,data,updated) VALUES (?,?,?)", {did,data,os.time()}):await()
        end
        assert(read(did) == data, conflict)
        emit("timeline", {did=did, data=data})
        return result(did,data)
    end
end
