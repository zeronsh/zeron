"""New ids never run out early, and looking for a free one always ends.

engine/util.luau       the generator behind `new_id`. The old one's product (seed * 1103515245) passed
                       2^53, so a double lost its last bits and the numbers soon repeated: after
                       10,466 from most starts, after 220 to 378 from one or two in a hundred (the
                       start is the clock). Now Lehmer's, modulo the prime 2^31 - 1: the largest
                       product, (2^31 - 2) * 48271, is under 2^47, so exact, and every start runs
                       through all 2,147,483,646 numbers. Its state is its own: nothing that seeds
                       math.random can make two services give the same ids. The start is the clock,
                       the time and math.random together (under 2^53), so two services started in
                       the same second differ.
engine/designs.luau    `new_did` looked until an id was free: with a start that repeats, for ever (the
                       service has one thread, so every Design hung). Now TRIES times, then an error.
engine/file_link.luau  the same loop for a recovery copy's id, the same end.

Ids look as before (a-z, 0-9; a layer's 5 to 8 characters, a Design's "d" and 10), those there are
stay, and a new one is still compared with the ones taken.
"""

MARK = "-- (lab-perf/edit ids)"

UTIL = [
    ("local seed = os.clock() * 1e6 + os.time()\n",
     MARK + " Lehmer's generator: every product is exact in a double, and from any start it\n"
     "-- gives each of 1 .. 2147483646 once before it repeats (design-lab/repairs/ids.py)\n"
     "local seed = (math.floor(os.clock() * 1e6) + math.floor(os.time()) + math.random(0, 2147483645)) % 2147483646 + 1\n"),
    ("\t-- xorshift-ish over a float: good enough for ids\n"
     "\tseed = (seed * 1103515245 + 12345) % 2147483648\n",
     "\tseed = (seed * 48271) % 2147483647\n"),
]

DESIGNS = [
    ("\tlocal id\n\trepeat\n"
     "\t\tid = \"d\" .. U.new_id({}) .. U.new_id({})\n"
     "\t\tid = string.sub(id, 1, 11)\n"
     "\tuntil not taken[id]\n\treturn id\nend\n",
     "\tfor _ = 1, 100 do " + MARK + " (it looked for ever when ids repeat)\n"
     "\t\tlocal id = string.sub(\"d\" .. U.new_id({}) .. U.new_id({}), 1, 11)\n"
     "\t\tif not taken[id] then\n\t\t\treturn id\n\t\tend\n"
     "\tend\n"
     "\terror(\"couldn't make a fresh id for a new Design\")\nend\n"),
]

FILE_LINK = [
    ("\tlocal id\n\trepeat\n"
     "\t\tid = string.format(\"r%d-%d-%06x\", now(), d.version, math.random(0, 0xffffff))\n"
     "\tuntil not taken[id]\n",
     "\tlocal id\n\tfor _ = 1, 100 do " + MARK + "\n"
     "\t\tlocal try = string.format(\"r%d-%d-%06x\", now(), d.version, math.random(0, 0xffffff))\n"
     "\t\tif not taken[try] then\n\t\t\tid = try\n\t\t\tbreak\n\t\tend\n"
     "\tend\n"
     "\tif not id then\n\t\terror(\"couldn't make a fresh id for a recovery copy\")\n\tend\n"),
]


def apply(root, patch):
    f = root / "engine/util.luau"
    if not f.is_file() or MARK in f.read_text():
        return  # not an assembled plugin (the loader test's stand-in tree), or applied already
    patch(root, "engine/util", UTIL)
    patch(root, "engine/designs", DESIGNS)
    patch(root, "engine/file_link", FILE_LINK)
