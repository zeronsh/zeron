"""Lane 13 Components (audit 085-091).

Any drawable layer can be a Component (the format's reusable shapes, text and
icons, no frame wrapper), variant sets follow the format's wildcard axes with
duplicate, unreachable and coverage checks, instances swap their Component,
named slots keep their content as live overrides (the format's
``descendants[slot] = {children}``), and Go to main component keeps a back
stack. New modules: engine/comp_variants, engine/comp_ops,
engine/ext/p13_components (service), tab/comp_nav and tab/ext/p13_components
(inspector, palette, context menu). This module patches the shared engine
files those need, with anchors that keep the original text in place.
"""
import parity_lib

MARK = "-- (lane 13)"

RESOLVE = [
    ('local Expr = require("./expr")',
     'local Expr = require("./expr")\nlocal CompV = require("./comp_variants") ' + MARK),
    ('\t\tif n.type == "frame" and n.reusable == true then\n\t\t\tif self.components[n.id] == nil then',
     '\t\tif CompV.is_component(n) then\n\t\t\tif self.components[n.id] == nil then'),
    ('\telseif node.type == "frame" and node.reusable == true then\n\t\texpanded = node.id',
     '\telseif CompV.is_component(node) then\n\t\texpanded = node.id'),
    # a slot's content: a children override, ids under the Instance
    ('local function set_props(node: any, props: any)\n\tfor k, v in props do',
     'local function set_props(node: any, props: any, inst: string?)\n\tfor k, v in props do\n'
     '\t\tif k == "children" and inst ~= nil and type(v) == "table" and not U.is_null(v) then ' + MARK + '\n'
     '\t\t\tlocal kids = {}\n'
     '\t\t\tfor _, c in U.list(v) do\n'
     '\t\t\t\tif type(c) == "table" then\n'
     '\t\t\t\t\tlocal cc = U.deep_copy(c)\n'
     '\t\t\t\t\tprefix(cc, node.id)\n'
     '\t\t\t\t\ttable.insert(kids, cc)\n'
     '\t\t\t\tend\n'
     '\t\t\tend\n'
     '\t\t\tnode.children = kids\n'
     '\t\tend'),
    ('local function apply(target: any, value: any): string?',
     'local function apply(target: any, value: any, inst: string?): string?'),
    ('\tset_props(target, value)\n\treturn nil\nend',
     '\tset_props(target, value, inst)\n\treturn nil\nend'),
    ('\t\tlocal e = apply(target, value)\n', '\t\tlocal e = apply(target, value, inst)\n'),
    ('\t\tlocal e = apply(find(copy, ids[1]), value)\n', '\t\tlocal e = apply(find(copy, ids[1]), value, inst)\n'),
    # slot content first, so overrides of what it holds find it
    ('\t\tlocal by_name, by_id = {}, {}\n\t\tfor key, value in desc do\n'
     '\t\t\tif string.find(key, "/", 1, true) or find(copy, node.id .. "/" .. key) then',
     '\t\tlocal by_name, by_id, by_slot = {}, {}, {}\n\t\tfor key, value in desc do\n'
     '\t\t\tif type(value) == "table" and value.type == nil and type(value.children) == "table" then ' + MARK + '\n'
     '\t\t\t\ttable.insert(by_slot, key)\n'
     '\t\t\telseif string.find(key, "/", 1, true) or find(copy, node.id .. "/" .. key) then'),
    ('\t\ttable.sort(by_name)\n\t\ttable.sort(by_id)\n',
     '\t\ttable.sort(by_name)\n\t\ttable.sort(by_id)\n\t\ttable.sort(by_slot)\n'
     '\t\tfor _, key in by_slot do\n\t\t\tself:override_descendant(copy, key, desc[key], comp)\n\t\tend\n'),
]

PROTO = [
    ('local Resolve = require("./resolve")\n',
     'local Resolve = require("./resolve")\nlocal CompV = require("./comp_variants") ' + MARK + '\n'),
    ('if n.type == "frame" and n.reusable == true and type(n.variant) == "table" and type(n.variant.set) == "string" and type(n.id) == "string" then',
     'if n.reusable == true and CompV.TYPES[n.type] and type(n.variant) == "table" and type(n.variant.set) == "string" and type(n.id) == "string" then'),
    # the format's lookup with wildcard axes (comp_variants.find)
    (("function M.variant_find(", "-- Lint (step 4): sets whose members"),
     "function M.variant_find(vs: any, set: string, want: any, base: any?): string? " + MARK + "\n"
     "\tlocal s = vs.sets[set]\n"
     "\tif not s then\n\t\treturn nil\n\tend\n"
     "\treturn CompV.find(CompV.as_set(s), want or {}, base)\n"
     "end\n\n"),
    ('\treport(warnings, "variant-props", keys_off, ',
     '\tdo ' + MARK + ' unreachable variants\n'
     '\t\tlocal reps, cvs = CompV.diagnose(doc)\n'
     '\t\tlocal lost = {}\n'
     '\t\tfor name, rep in reps do\n'
     '\t\t\tlocal s = cvs.by[name]\n'
     '\t\t\tlocal hot = false\n'
     '\t\t\tfor _, id in s.members do\n'
     '\t\t\t\thot = hot or changed[id] == true\n'
     '\t\t\tend\n'
     '\t\t\tlocal dups = {}\n'
     '\t\t\tfor _, x in rep.duplicates do\n'
     '\t\t\t\tdups[x.id] = true\n'
     '\t\t\tend\n'
     '\t\t\tfor _, u in (if hot then rep.unreachable else {}) do\n'
     '\t\t\t\tif not dups[u.id] then\n'
     '\t\t\t\t\ttable.insert(lost, `{name}: {tostring(s.names[u.id] or u.id)}` .. (if u.by then ` (after {tostring(s.names[u.by] or u.by)})` else ""))\n'
     '\t\t\t\tend\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\t\treport(warnings, "variant-unreachable", lost, "variants no combination of values reaches (an earlier variant matches first)")\n'
     '\tend\n'
     '\treport(warnings, "variant-props", keys_off, '),
]

EDIT = [
    ('local Variations = require("./variations")\n',
     'local Variations = require("./variations")\nlocal CompV = require("./comp_variants") ' + MARK + '\n'),
    ('local function known(t: string, key: string): boolean',
     MARK + ' any layer can be a Component; frames hold slots and variant sets\n'
     'ALWAYS.reusable = true\nALWAYS.variant = true\n'
     'KNOWN.frame.slot = true\nKNOWN.frame.variantSet = true\nKNOWN.frame.variantAxes = true\n\n'
     'local function known(t: string, key: string): boolean'),
    ('if src.type == "frame" and src.reusable == true and not is_inside(id) then',
     'if CompV.is_component(src) and not is_inside(id) then'),
    ('if prefix ~= nil or (n.type ~= nil and n.type ~= "frame") then\n'
     '\t\t\tself:fail(`{pre}variant goes on a Component (a top-level frame with reusable = true)`)',
     'if prefix ~= nil or (n.type ~= nil and not CompV.TYPES[n.type]) then\n'
     '\t\t\tself:fail(`{pre}variant goes on a Component (a layer with reusable = true)`)'),
    ('if n.type ~= "frame" or n.reusable ~= true or f.parent ~= nil then',
     'if not CompV.is_component(n) or (f.parent ~= nil and type(f.parent.variantSet) ~= "string" and not (type(f.parent[SavedNames.KEY]) == "table" and f.parent[SavedNames.KEY].type == "variants")) then'),
    # editing what a slot holds edits its stored node
    ('\tlocal inst = f.node\n\tif type(inst.descendants) ~= "table" then\n\t\tinst.descendants = {}\n\tend',
     '\tdo ' + MARK + ' a slot\'s content\n'
     '\t\tlocal own = require("./comp_ops").slot_node(self, id)\n'
     '\t\tif own then\n'
     '\t\t\tself:set(own, props, "Update")\n'
     '\t\t\tself:changed_id(top)\n'
     '\t\t\treturn\n'
     '\t\tend\n'
     '\tend\n'
     '\tlocal inst = f.node\n\tif type(inst.descendants) ~= "table" then\n\t\tinst.descendants = {}\n\tend'),
]

OPS = [
    ('M.NAMES = {}\nfor k in RUN do',
     'require("./comp_ops").register(RUN) ' + MARK + '\n\nM.NAMES = {}\nfor k in RUN do'),
]

AGENT = [
    ('if f.parent ~= nil or f.node.type ~= "frame" then',
     'if f.parent ~= nil or not require("./comp_variants").TYPES[f.node.type] then'),
    ('    env.Material = api("Material", require("./library").material)',
     '    require("./comp_ops").agent(env, api, draft, id_of, made) ' + MARK + '\n'
     '    env.Material = api("Material", require("./library").material)'),
]

DESIGN_FILE = [
    # no frame around reusable shapes, text and icons
    ('\tif t == "frame" or t == "group" or t == "variants" then\n\t\treturn false\n\tend\n'
     '\tif t == "ref" and n.children ~= nil then',
     '\tif t == "frame" or t == "group" or t == "variants" or SAME[t] or t == "icon_font" or t == "line" then ' + MARK + '\n'
     '\t\treturn false\n\tend\n'
     '\tif t == "ref" and n.children ~= nil then'),
    # a variants node keeps its axes (ordered) and set name on the frame
    ('\t\tself.sets[name] = true\n\t\tvset = { set = name }',
     '\t\tself.sets[name] = true\n\t\tvset = { set = name }\n'
     '\t\tout.variantSet = name ' + MARK + '\n'
     '\t\tlocal axes = {}\n'
     '\t\tfor _, ax in sorted_keys(if type(n.reusable) == "table" then n.reusable else {}) do\n'
     '\t\t\tlocal vals = {}\n'
     '\t\t\tfor _, v in list(n.reusable[ax]) do\n'
     '\t\t\t\tif type(v) == "string" or type(v) == "number" or type(v) == "boolean" then\n'
     '\t\t\t\t\ttable.insert(vals, tostring(v))\n'
     '\t\t\t\tend\n'
     '\t\t\tend\n'
     '\t\t\ttable.insert(axes, { name = ax, values = vals })\n'
     '\t\tend\n'
     '\t\tout.variantAxes = axes'),
    # a slot's content stays an override of the slot, not a new frame
    ('\t\t\telseif val.children ~= nil and found then\n\t\t\t\t-- a children override: the node, replaced',
     '\t\t\telseif type(val.children) == "table" and found and type(found.slot) == "table" then ' + MARK + '\n'
     '\t\t\t\tlocal o = {}\n'
     '\t\t\t\tfor pk, pv in val do\n'
     '\t\t\t\t\tif pk ~= "children" then\n'
     '\t\t\t\t\t\to[pk] = copy(pv)\n'
     '\t\t\t\t\tend\n'
     '\t\t\t\tend\n'
     '\t\t\t\tself:props(o, self:eff(found), false, vid)\n'
     '\t\t\t\to[M.STASH] = nil\n'
     '\t\t\t\tlocal kids = {}\n'
     '\t\t\t\tfor ci, c in list(val.children) do\n'
     '\t\t\t\t\tlocal k = self:node(c, path .. ":" .. key .. "." .. (ci - 1), nil, true)\n'
     '\t\t\t\t\tif k then\n'
     '\t\t\t\t\t\ttable.insert(kids, k)\n'
     '\t\t\t\t\tend\n'
     '\t\t\t\tend\n'
     '\t\t\t\to.children = kids\n'
     '\t\t\t\tv2 = o\n'
     '\t\t\telseif val.children ~= nil and found then\n\t\t\t\t-- a children override: the node, replaced'),
    # export: a set's container is the format's variants node
    ('\t\telseif st.type == "variants" then\n\t\t\tptype_out = "variants"\n\t\t\tout.reusable = copy(st.axes)\n\t\tend',
     '\t\telseif st.type == "variants" or type(vn.variantSet) == "string" then ' + MARK + '\n'
     '\t\t\tptype_out = "variants"\n'
     '\t\t\tif type(vn.variantAxes) == "table" then\n'
     '\t\t\t\tlocal axes = {}\n'
     '\t\t\t\tfor _, ax in list(vn.variantAxes) do\n'
     '\t\t\t\t\tif type(ax) == "table" and type(ax.name) == "string" then\n'
     '\t\t\t\t\t\taxes[ax.name] = copy(list(ax.values))\n'
     '\t\t\t\t\tend\n'
     '\t\t\t\tend\n'
     '\t\t\t\tout.reusable = axes\n'
     '\t\t\telse\n'
     '\t\t\t\tout.reusable = copy(st.axes)\n'
     '\t\t\tend\n'
     '\t\tend'),
    ('\tout.type = ptype_out\n\t-- variant sets',
     '\tout.variantSet, out.variantAxes = nil, nil ' + MARK + '\n\tout.type = ptype_out\n\t-- variant sets'),
    # every value a member uses is on its set's axes
    ('\t\tout.children = kids\n\tend\n\tif type(st.inline) == "table" then',
     '\t\tout.children = kids\n'
     '\t\tif ptype_out == "variants" and type(out.reusable) == "table" then ' + MARK + '\n'
     '\t\t\tfor _, kid in kids do\n'
     '\t\t\t\tif type(kid.reusable) == "table" then\n'
     '\t\t\t\t\tfor ax, v in kid.reusable do\n'
     '\t\t\t\t\t\tlocal vals = out.reusable[ax]\n'
     '\t\t\t\t\t\tif type(vals) ~= "table" then\n'
     '\t\t\t\t\t\t\tvals = {}\n'
     '\t\t\t\t\t\t\tout.reusable[ax] = vals\n'
     '\t\t\t\t\t\tend\n'
     '\t\t\t\t\t\tif not table.find(vals, v) then\n'
     '\t\t\t\t\t\t\ttable.insert(vals, v)\n'
     '\t\t\t\t\t\tend\n'
     '\t\t\t\t\tend\n'
     '\t\t\t\tend\n'
     '\t\t\tend\n'
     '\t\tend\n'
     '\tend\n\tif type(st.inline) == "table" then'),
    # members of sets, for refs made in the Lab
    ('\t\t\tif type(n.id) == "string" and self.to_design_file[n.id] == nil then\n\t\t\t\tself.design_file_used[n.id] = true\n\t\t\tend\n\t\t\tself:scan(n.children)',
     '\t\t\tif type(n.id) == "string" and self.to_design_file[n.id] == nil then\n\t\t\t\tself.design_file_used[n.id] = true\n\t\t\tend\n'
     '\t\t\tif type(n.variantSet) == "string" or (type(st) == "table" and st.type == "variants") then ' + MARK + '\n'
     '\t\t\t\tself.members = self.members or {}\n'
     '\t\t\t\tfor _, c in list(n.children) do\n'
     '\t\t\t\t\tif type(c) == "table" and c.reusable == true and type(c.id) == "string" then\n'
     '\t\t\t\t\t\tself.members[c.id] = n\n'
     '\t\t\t\t\tend\n'
     '\t\t\t\tend\n'
     '\t\t\tend\n'
     '\t\t\tself:scan(n.children)'),
    ('\telseif st.variant ~= nil then\n\t\tout.variant = copy(st.variant)\n\tend\n\tif st.reusable == false then\n\t\tout.reusable = false\n\tend\n\tlocal vd',
     '\telseif self.members and self.members[vref] then ' + MARK + ' a member of a set: the set and a combination it wins\n'
     '\t\tlocal box = self.members[vref]\n'
     '\t\tlocal CompV = require("./comp_variants")\n'
     '\t\tlocal s = CompV.sets({ children = { box } }).list[1]\n'
     '\t\tif s and s.props[vref] then\n'
     '\t\t\tlocal pick = nil\n'
     '\t\t\tfor _, c in (CompV.combos(s) or {}) do\n'
     '\t\t\t\tif CompV.first(s, c) == vref then\n'
     '\t\t\t\t\tpick = c\n'
     '\t\t\t\t\tbreak\n'
     '\t\t\t\tend\n'
     '\t\t\tend\n'
     '\t\t\tout.ref = self:design_file_id(box.id)\n'
     '\t\t\tout.variant = pick or copy(s.props[vref])\n'
     '\t\tend\n'
     '\telseif st.variant ~= nil then\n\t\tout.variant = copy(st.variant)\n\tend\n\tif st.reusable == false then\n\t\tout.reusable = false\n\tend\n\tlocal vd'),
    # a slot's content back to the file format nodes
    ('\t\telseif type(val) == "table" then\n\t\t\tpv = copy(val)\n\t\t\tself:props(pv, nil, false)\n',
     '\t\telseif type(val) == "table" then\n\t\t\tpv = copy(val)\n\t\t\tself:props(pv, nil, false)\n'
     '\t\t\tif type(val.children) == "table" then ' + MARK + '\n'
     '\t\t\t\tlocal kids = {}\n'
     '\t\t\t\tfor _, c in list(val.children) do\n'
     '\t\t\t\t\tlocal k = self:node(c, nil)\n'
     '\t\t\t\t\tif k then\n'
     '\t\t\t\t\t\ttable.insert(kids, k)\n'
     '\t\t\t\t\tend\n'
     '\t\t\t\tend\n'
     '\t\t\t\tpv.children = kids\n'
     '\t\t\tend\n'),
]

PROPS = [
    # Go to component remembers where it came from (Back to instance), in
    # the editor it was asked in (props.comp_editor, from the shell)
    ('\t\t\t\tif props.select and one.node.ref then\n\t\t\t\t\tprops.select({ one.node.ref })\n\t\t\t\tend',
     '\t\t\t\tif props.select and one.node.ref then\n'
     '\t\t\t\t\trequire("./comp_nav").go(source, one.id, one.node.ref, props.select, props.comp_editor) ' + MARK + '\n'
     '\t\t\t\tend'),
    ('export type PropsProps = {\n\tL: any,\n\tsource: any,\n',
     'export type PropsProps = {\n\tL: any,\n\tsource: any,\n'
     '\tcomp_editor: any?, ' + MARK + ' the mounted editor (the shell\'s ext_ctx), for Go to component\n'),
]

# Every Design tab shares the plugin VM and two tabs on one Design share its
# source, so navigation is keyed by the mounted editor: the shell's ext_ctx
# (lane 01), the table the extensions already get as ctx. The props header
# gets it too, and the editor is forgotten when the shell goes, so a late
# callback for a closed tab does nothing. Works on any host (no tab ids needed).
SHELL = [
    ('\tlocal copy_as_open = ui.use_state(false)\n',
     '\tui.on_cleanup(function() ' + MARK + ' this editor is gone: its navigation too\n'
     '\t\tpcall(function()\n'
     '\t\t\trequire("./comp_nav").forget(ext_ctx)\n'
     '\t\tend)\n'
     '\tend)\n'
     '\tlocal copy_as_open = ui.use_state(false)\n'),
    ('\t\t\t\t\treturn Props.Props {\n\t\t\t\t\t\tL = L,\n\t\t\t\t\t\tsource = source,\n',
     '\t\t\t\t\treturn Props.Props {\n\t\t\t\t\t\tL = L,\n\t\t\t\t\t\tsource = source,\n'
     '\t\t\t\t\t\tcomp_editor = ext_ctx, ' + MARK + '\n'),
]

TOOL_NOTE = (" Components: any layer can be reusable. SwapComponent(instance, component), "
             "FillSlot(instance..\"/\"..slot, node, {replace?}), ClearSlot(path), CombineVariants({ids}, name?), "
             "EditVariants(set, {action=\"addProperty\"|\"removeProperty\"|\"renameProperty\"|\"renameValue\"|\"setValue\"|\"makeDefault\"|\"renameSet\"|\"addVariant\", ...}) "
             "and VariantReport(set?) for duplicate, unreachable and uncovered variants. A variant leaving out a property matches any value.")


def apply(root, patch):
    if parity_lib.has(root, "engine/resolve.luau", "local CompV = require(\"./comp_variants\")"):
        return  # already applied to this copy
    for need in ("engine/comp_variants.luau", "engine/comp_ops.luau", "engine/ext/p13_components.luau",
                 "tab/comp_nav.luau", "tab/ext/p13_components.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "engine/resolve", RESOLVE)
    patch(root, "engine/proto", PROTO)
    patch(root, "engine/edit", EDIT)
    patch(root, "engine/ops", OPS)
    patch(root, "engine/agent", AGENT)
    patch(root, "engine/design_file", DESIGN_FILE)
    patch(root, "tab/props", PROPS)
    patch(root, "tab/shell", SHELL)
    with parity_lib.manifest(root) as m:
        t = parity_lib.tool(m, "design_execute")
        if t is None:
            raise ValueError("design_execute missing from the manifest")
        if "SwapComponent" not in t["description"]:
            t["description"] += TOOL_NOTE
