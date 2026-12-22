local ui = require("./pointer").ui
local Kit = require("./kit")
local Lab = require("./lab")
local M = {}
function M.send(source) return Lab.save(source, "zreview") end
function M.Section(props)
    local function action(id,label,fn)
        return ui.row {w_full=true, Kit.button(props.L, {id=id,label=label,icon="link",grow=1,on_click=fn})}
    end
    return props.sec("Review", nil, {
        action("lab-save-review","Save review copy…",function() M.send(props.source) end),
        action("lab-merge-review","Merge comments…",function() Lab.merge(props.source) end),
    }, {id="share-head"})
end
return M
