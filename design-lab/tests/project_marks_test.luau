local project = require("../overlay/tab/project_marks")
for _,z in {0.02, 0.37, 1, 1.3, 16, 25} do
    local c, marks = {}, {}
    local order = ""
    function c:text(s,x,y,o)
        assert(s=="Board" and x==45 and y==60 and o.size==12)
        order ..= "T"
    end
    function c:measure_text(s,o)
        assert(o.size==12)
        return 52,14
    end
    function c:line(x,y,u,v,color,width)
        assert(math.abs(width-1)<1e-5 and math.abs(x-45.2)<1e-5)
        order ..= "L"
    end
    function c:rect(x,y,w,h,color,r)
        assert(math.abs(w-10)<1e-5 and math.abs(r-2)<1e-5)
        order ..= "R"
    end
    function marks.draw(file_fields,o)
        local style = {size=12/z,baseline="bottom"}
        local w,h = file_fields:measure_text("Badge",style)
        assert(math.abs(w*z-52)<1e-5 and math.abs(h*z-14)<1e-5)
        assert(file_fields:measure_text("Board",{size=12})==52)
        file_fields:text("Board",22000,-17,style)
        file_fields:text("Invisible",22000,-17+5000/z,style)
        file_fields:line(22000,-17,22000+3/z,-17,"white",1/z)
        file_fields:rect(22000,-17,10/z,4/z,"white",2/z)
        file_fields:rect(22000+900/z,-17,8/z,1/z,"white")
    end
    project(c,{zoom=z,x=45.2-22000*z,y=59.9+17*z},800,400,marks,{})
    assert(order=="LRT")
end
print("project_marks: ok")
