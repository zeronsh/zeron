-- Names stored in boards and read from imported design files. They are part of the saved
-- format: older plugins read them, so their spelling never changes.
local M = {}
M.KEY = "pen"                       -- fills, layers and documents keep the file's own fields here
M.PROJECTS_TABLE = "pen_projects"   -- store table: a document's original file and companions
M.MOTION_TABLE = "pen_motion"       -- store table: motion keys of imported documents
M.MOTION_STEPS_TABLE = "pen_motion_steps" -- store table: motion before and after each reload step
M.CHECKS_TABLE = "pen_checks"       -- store table: the export check's accepted losses and undo
M.DEPS_FORMAT = "zeron-pen-dependencies/1"
M.EXT = ".pen"                      -- file ending, ".pen.json" for scene lists
M.EXT_WORD = "pen"                  -- the ending without its dot (filters, format tags)
M.SCRIPT_GLOBAL = "pencil"          -- the value a file's script nodes read their size and inputs from
M.ASSET_SCHEME = "pencil://"        -- bundled script and shader links inside files
M.SAMPLER_PREFIX = "pencil:"        -- shader @default values: pencil:object, pencil:background
M.KIT_PREFIX = "pencil-"            -- file names of kits in the assets folder
M.FORMATS = { file = M.KEY, project = M.KEY .. "-project" } -- export names agents use -> saved format tags
M.GUIDE_DIR = "out/skills/pen-dev"  -- the assets folder's guide folder
M.HOST_COMPANIONS = "pen_assets"     -- the window host's companions function, its open_files option
M.HOST_COMPANIONS_FIELD = "penAssets" -- and the field of a picked file that carries them
return table.freeze(M)
