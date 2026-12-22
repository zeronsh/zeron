--!nonstrict
-- Lane 26: the writer mode the harness's type_fonts holds at run time
-- (run.sh compares it with the mode it asked for).
local ok, TF = pcall(function() return require("./engine/type_fonts") end)
if not ok or type(TF) ~= "table" then
	print("PEN_FLAT=unloadable")
else
	print("PEN_FLAT=" .. tostring(TF.PEN_FLAT))
end
