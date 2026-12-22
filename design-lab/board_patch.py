"""Wire the same composer to attached and detached board windows."""


def integrate(root, patch):
    patch(root, "tab/shell", [("function M.Shell(props: { source: any,", "function M.Shell(props: { source: any, labSession: string?,")])
    patch(root, "init", [
        ('return Shell.Shell { source = source, id = did, dark = theme == "dark", prefs = ui_prefs }',
         '''local editor = Shell.Shell { source = source, id = did, labSession = if session then session.id else nil, dark = theme == "dark", prefs = ui_prefs }
                return require("./tab/board").editor(editor, source, session, theme == "dark")''')])
    patch(root, "tab/dev", [
        ('return Shell.Shell { source = source, id = `lab-window-{c.did}`, dark = is_dark }',
         '''local editor = Shell.Shell { source = source, id = `lab-window-{c.did}`, dark = is_dark }
                return require("./board").editor(editor, source, nil, is_dark)''')])
    # Preserve the point under the centre when switching to split chat.
    patch(root, "tab/canvas", [
        ("size:set({ w = s.w, h = s.h })",
         """size:set({ w = s.w, h = s.h })
                local v = view:peek()
                if v and now.w > 0 and now.h > 0 and s.w > 0 and s.h > 0 then
                    set_view(v.x + (s.w - now.w)/2, v.y + (s.h - now.h)/2, v.zoom)
                end""")])
