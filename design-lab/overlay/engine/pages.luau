-- Limit layout to a small lookahead instead of resolving, shaping and laying
-- out the entire remainder of the document again for each 300 KB chunk.
-- Preserve document paint order, even when the request lists ids out of order.
return function(children, ids, limit, more, prepare, interactive, prioritized, opening)
    local page = interactive and limit <= 300000 and #ids > 4
    local ordered = ids
    if page and not prioritized then
        local wanted = {}
        for _, id in ids do wanted[id] = true end
        ordered = {}
        for _, child in children do
            if wanted[child.id] then table.insert(ordered, child.id) end
        end
    end
    local cursor, resolved, index = 1, {}, 1
    return function(bytes)
        while index > #resolved do
            if cursor > #ordered then return nil end
            if page and bytes > 0 and (opening or bytes >= limit * 0.9) then
                table.move(ordered, cursor, #ordered, #more+1, more)
                cursor = #ordered+1
                return nil
            end
            local last = if page then math.min(cursor+(if opening or prioritized then 1 else 3), #ordered) else #ordered
            local batch = if page then table.move(ordered, cursor, last, 1, {}) else ordered
            cursor = last+1
            resolved = prepare(batch)
            index = 1
        end
        local root = resolved[index]
        index += 1
        return root, index > #resolved and cursor > #ordered
    end
end
