"""Simulate as an agent's first call after a restart: a stored custom shader's source is read before the snippet runs.

A snippet runs where nothing may wait for the database (zeron.eval). Drawing a Screen there needs each custom
shader's source, and after a restart none is held until a Screen using it was shown, so Simulate failed with
"attempt to yield across metamethod/C-call boundary". overlay/engine/lab_shader.luau `warm` reads them all once.
"""


def apply(root, patch):
    patch(root, "engine/agent", [
        ("\tlocal env = M.env(draft, zeron, G, chat)\n",
         "\tlocal env = M.env(draft, zeron, G, chat)\n"
         "\tpcall(require(\"./lab_shader\").warm) -- (nothing in the snippet can wait for the database)\n"),
    ])
