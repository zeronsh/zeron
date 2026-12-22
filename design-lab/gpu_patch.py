"""Render the kept board in paint order around native animated layers."""


def integrate(root, patch):
    patch(
        root,
        "tab/canvas",
        [
            (
                "ui.on_cleanup(Motion.attach({ roots = roots, view = view, size = size }))",
                """local nativePaints = {}
    ui.on_cleanup(Motion.attach({ roots = roots, view = view, size = size, gpu = nativePaints }))""",
            ),
            (
                "Timeline.attach({ roots = roots, did = (source :: any).did })",
                "Timeline.attach({ roots = roots, did = (source :: any).did, gpu = nativePaints })",
            ),
            (
                "-- The Design.\n\t\tui.canvas {",
                """-- The Design.
        (if ui.shader and ui.layer_shader then require("./gpu").board else ui.canvas)({""",
            ),
            (
                "\t\t},\n\t\t-- What a move drags,",
                """        },roots,nativePaints, (source :: any).did),
        -- What a move drags,""",
            ),
        ],
    )
