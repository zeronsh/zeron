-- A stored poster on the canvas, an editable shader again on .pen export.
return function(row)
    local url = "lab:" .. row.id
    local fill = {type="image", url=url, mode="cover"}
    if row.kind == "shader" then
        local path = string.gsub(row.path, "^out/editor/", "")
        path = string.gsub(path, "^out/", "")
        fill.pen = {as=url, shader={type="shader",url=path}}
    end
    return fill
end
