#!/usr/bin/env python3
"""Exact instruction counts of the CPU-only headless scenes, base against head.

    python3 scripts/perf/gate.py BASE [--threshold 1.0] [--markdown out.md]

Builds this checkout and BASE (a revision, checked out in a worktree under
/tmp/zgx-perf, its zgx at a path as long as this checkout's, `base_checkout`) into
one target directory, runs each scene under
valgrind's cachegrind without cache simulation, and compares the counted
instructions (`I refs`): exact, and the same on any machine of the
architecture, where hardware counters and time are not. Prints a table (and
writes it as Markdown); exits 1 when a scene costs more than THRESHOLD
percent over BASE (a scene the base does not have yet shows as new). A run
that fails (a script's time budget, a missing GPU) is reported as the
gate's failure, never as a result; benches run with ZGX_GATE=1, which
the script benches take for budgets long enough for cachegrind. Linux
(CI's `perf` job). Nothing renders: under valgrind a software rasterizer's
instructions would swamp zgx's, so heavy, lab and animate run with
RENDER=0 (update, layout and damage, text measured as a renderer would). They
run as a desktop with no screen reader does (`ZGX_ASSISTIVE=0`: labels and
names made for assistive technology wait for one), which is what most
users get; `heavy-stream-at` and `terminal-reader` keep one listening, to
guard that work.
The app scenes count their canvases' CPU work too (`HeadlessCanvases`):
found as shapes the GPU draws, or rasterized where they cannot be. Each
run has one environment, addresses not randomized, and a clock and hash
seeds fixed (`same_run.c`, preloaded): run again, a binary counts the
same instructions, where the clock alone moved mount and app-mail by
tenths of a percent. Each binary is counted warm: run once uncounted
first, with a cache directory of its own (`warm`, `cache_of`), so a cache
written at a first launch is not charged to whichever scene runs first.
A cold launch is the startup scene's to measure.

With `ZGX_GATE_FUNCTIONS=DIR` (CI's perf job sets it), each cell that grew
at least 0.02% and past its scene's spread (`ZGX_GATE_FUNCTIONS_FLOOR`; the
largest ten, `ZGX_GATE_FUNCTIONS_MAX`; within `ZGX_GATE_FUNCTIONS_BUDGET`
seconds, after the table and the verdict are out) runs once more
on each side writing what it counted by function, and its difference
(`cgdiff.py`) goes to the log and DIR, with totals by whose code it is
(zgx's, Luau's, the C library's, other Rust) under the table: what the
change did, apart from where the heap or the linker put things. The
counts are the first runs' still.

Beside the instruction table, an allocations table, report only: each
side's binary runs once more per scene, natively, with `count_allocs.c`
preloaded after `same_run.c` (`allocations`), and the table gives
allocations, reallocations, bytes and peak bytes held, base and head, per
tick, frame or op where the scene names its length. The counted runs never
load the counter, so their instructions are as they were. A scene whose
allocator bypasses glibc says so. `ZGX_GATE_ALLOCS=0` leaves the table out.

With ZGX_GATE_BIN_CACHE set, a side's binaries found there, stamped with
its commit and compiler, are taken rather than built, and the head's are
left there after: CI keeps main's by commit, so a pull request builds its
own side alone. `--stage head` builds the head's alone, and `--stage run`
the rest: CI keeps main's head binaries as soon as they are built, and a
pull request looks for its base's once its own are, minutes after a merge
to main rather than at once.
"""
import argparse
import hashlib
import os
import pathlib
import re
import shutil
import statistics
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[2]
# Where zgx is in a checkout of its repository (`zgx/`, in zeron's): a
# worktree of a revision checks the whole repository out.
PREFIX = subprocess.run(['git', 'rev-parse', '--show-prefix'], cwd=ROOT, capture_output=True,
                        text=True).stdout.strip()


def work_dir(root, environ=os.environ):
    """Where a gate keeps its binaries, build target and caches:
    `ZGX_PERF_DIR`, else a directory of the checkout's own under
    /tmp/zgx-perf, named for its path as `base_checkout` names the base. Two
    checkouts' gates at once (lanes sharing a machine) shared one, and one's
    build replaced the binaries the other was counting: a scene crashed in
    the loader. One checkout keeps its directory from run to run, so its
    target and cached base binaries are kept, and `--stage run` finds what
    `--stage head` built."""
    if environ.get('ZGX_PERF_DIR'):
        return pathlib.Path(environ['ZGX_PERF_DIR'])
    tag = hashlib.sha1(str(pathlib.Path(root).resolve()).encode()).hexdigest()[:12]
    return pathlib.Path('/tmp/zgx-perf') / tag


WORK = work_dir(ROOT)
# Where the cells that grew are explained function by function (`by_function`),
# if anywhere: CI's perf job sets it and keeps it as an artifact. The most
# cells explained, the largest first, each two more runs.
FUNCTIONS = os.environ.get('ZGX_GATE_FUNCTIONS')
FUNCTIONS_MAX = int(os.environ.get('ZGX_GATE_FUNCTIONS_MAX', '10'))
# A cell is explained by function only past what the gate can see at all:
# +0.02%, or a scene's own spread with no change. Each takes minutes (both
# sides run again under cachegrind writing every function), and all of them
# stop at a budget: a job printing them for every scene that moved ran into
# its time limit after the table and ended with no verdict (#1534, #1586).
FUNCTIONS_FLOOR = float(os.environ.get('ZGX_GATE_FUNCTIONS_FLOOR', '0.02'))
FUNCTIONS_BUDGET = float(os.environ.get('ZGX_GATE_FUNCTIONS_BUDGET', '600'))
# A cell that grew with none of it zgx's own can be the heap's: where things
# lie changes what `memcmp` and `memcpy` cost, and how often the allocator
# splits, at the same calls and bytes (`README.md`, "Heap layout"). Such a
# cell is asked how far its base moves by that alone: counted again with one
# block kept from before it starts, at `SHIFTS` (spread over a page, an
# allocation's own chunk a step), and the base's range over them is what a
# rise may be. `ZGX_GATE_LAYOUT=0` leaves it out.
LAYOUT = os.environ.get('ZGX_GATE_LAYOUT', '1') != '0'
SHIFTS = (16, 528, 1040, 1552, 2064, 2576, 3088, 3600)
# No more than this of the cell may be zgx's own work, Luau's or Rust's.
LAYOUT_OURS = 0.02
# Calls and bytes the same to this, and to a handful (what a binary does as
# it starts differs by one or two calls).
LAYOUT_SAME, LAYOUT_FEW = 0.02, 8
# However wide the base's range, a rise past this is for a person to read.
LAYOUT_CEILING = 0.3
# At most so many cells, the widest rise first, within so many seconds.
LAYOUT_MAX = int(os.environ.get('ZGX_GATE_LAYOUT_MAX', '8'))
LAYOUT_BUDGET = float(os.environ.get('ZGX_GATE_LAYOUT_BUDGET', '300'))

# name, package, example, environment: sized to a few billion instructions.
# The windowed scenes' headless twins run with RENDER=0: update, layout and
# damage, with text measured as a renderer would, and nothing drawn.
SCENES = [
    ('heavy-both', 'zgx-desktop', 'heavy_headless', {'ZGX_MODE': 'both', 'TICKS': '300', 'RENDER': '0'}),
    ('heavy-stream', 'zgx-desktop', 'heavy_headless', {'ZGX_MODE': 'stream', 'TICKS': '300', 'RENDER': '0'}),
    ('heavy-scroll', 'zgx-desktop', 'heavy_headless', {'ZGX_MODE': 'scroll', 'TICKS': '300', 'RENDER': '0'}),
    # Every scene runs as a desktop with no screen reader does
    # (`ZGX_ASSISTIVE=0`, see `run`): what most users get. This one keeps
    # assistive technology listening, so its work (labels, names and values
    # from state) stays guarded.
    ('heavy-stream-at', 'zgx-desktop', 'heavy_headless', {'ZGX_MODE': 'stream', 'TICKS': '300', 'RENDER': '0',
                                                          'ZGX_ASSISTIVE': '1'}),
    ('lab-stream', 'zgx-desktop', 'workload_headless', {'ZGX_MODE': 'stream', 'RENDER': '0'}),
    ('lab-scroll', 'zgx-desktop', 'workload_headless', {'ZGX_MODE': 'scroll', 'RENDER': '0'}),
    ('animate', 'zgx-desktop', 'animation_headless', {'FRAMES': '1200', 'RENDER': '0'}),
    # The microbenchmarks (micro_bench, zgx_workload::micro): one state
    # change, one scroll step of 10,000 rows, each written and drawn through
    # to a frame (here undrawn: layout, damage and text measured).
    ('micro-state', 'zgx-desktop', 'micro_bench', {'SCENE': 'state', 'OPS': '300', 'WARMUP': '50', 'RENDER': '0'}),
    ('micro-vscroll-fixed', 'zgx-desktop', 'micro_bench', {'SCENE': 'vscroll-fixed', 'OPS': '300', 'WARMUP': '50', 'RENDER': '0'}),
    ('micro-vscroll-variable', 'zgx-desktop', 'micro_bench', {'SCENE': 'vscroll-variable', 'OPS': '300', 'WARMUP': '50',
                                                              'RENDER': '0'}),
    # A long text area scrolled a little a frame, as a wheel or a trackpad
    # does (editor_scroll_bench): 2,000 lines of code, 12 points a step, laid
    # out with the lines coming into view shaped and nothing drawn.
    ('editor-scroll', 'zgx-desktop', 'editor_scroll_bench', {'FRAMES': '300'}),
    # The same three written in Luau, through ScriptHost (a binary of its
    # own: micro_bench links no script engine).
    ('micro-state-luau', 'zgx-desktop', 'micro_luau_bench', {'SCENE': 'state', 'OPS': '300', 'WARMUP': '50',
                                                             'RENDER': '0'}),
    ('micro-vscroll-fixed-luau', 'zgx-desktop', 'micro_luau_bench', {'SCENE': 'vscroll-fixed', 'OPS': '300',
                                                                     'WARMUP': '50', 'RENDER': '0'}),
    ('micro-vscroll-variable-luau', 'zgx-desktop', 'micro_luau_bench', {'SCENE': 'vscroll-variable', 'OPS': '300',
                                                                        'WARMUP': '50', 'RENDER': '0'}),
    ('mount', 'zgx-script', 'mount_bench', {}),
    # The rows it publishes, made beforehand for every update, are the
    # bench's own and uncounted (`gate_marks`: cachegrind's client requests),
    # since 0.1.8; before, they were a quarter of the cell. Its allocator
    # keeps no fastbins (`mxfast=0`): with them, whether `malloc_consolidate`
    # ran followed where the heap lay, and one binary counted 2.6 M (0.26%)
    # apart across heap placements; without, 0.11 M, and a real allocation
    # cost shows as before (one more allocation a node: +0.28 to +0.32%,
    # where fastbins read +0.28 to +0.54%). Only here: mount spreads more
    # without them (0.23% to 0.33%), the other cells about the same.
    ('script-update', 'zgx-script', 'update_bench', {'TICKS': '200', 'GLIBC_TUNABLES': 'glibc.malloc.mxfast=0'}),
    ('anime', 'zgx-script', 'anime_bench', {}),
    ('script-layout', 'zgx-script', 'script_layout_bench', {}),
    # Spans in Luau: read, lowered and mounted again each pass (plain, then
    # shaped as a markdown paragraph is), and restyled through a state.
    ('spans-plain', 'zgx-script', 'span_bench', {'SCENE': 'spans-plain', 'N': '10', 'REPS': '25'}),
    ('spans-follow', 'zgx-script', 'span_bench', {'SCENE': 'spans-follow', 'N': '10', 'REPS': '80'}),
    ('spans-md', 'zgx-script', 'span_bench', {'SCENE': 'spans-md', 'N': '10', 'REPS': '14'}),
    ('list-state', 'zgx-script', 'list_state_bench', {}),
    # A 400-section Markdown reply streaming in a chunk at a time, parsed
    # by a keyed `ui.markdown` in a computed and drawn by `ui.each`.
    ('md-stream', 'zgx-script', 'md_stream_bench', {}),
    # The same reply measured as a window measures it: its paragraphs
    # shaped by zgx-gpu's text cache (`TextServices`, on the CPU, in the
    # bundled font), each section's paragraph growing over 40 chunks. What a
    # growing paragraph's chunks cost the text cache; the bench asserts the
    # cache shaped them.
    ('md-stream-text', 'zgx-script', 'md_stream_text_bench', {}),
    # A 300-line note with a code block, its lines' room and marks from
    # Luau by their highlighter's state (note_bench): letters typed in its
    # prose and its block, the block scrolled sideways and the note down, no
    # fence changed; and a fence typed at its top and undone, over and over,
    # which puts every line below in a block and back.
    ('note-letters', 'zgx-script', 'note_bench', {}),
    ('note-fence', 'zgx-script', 'note_bench', {'SCENE': 'fence'}),
    # A text area's marks a Rust closure gives (marks_bench): a wash, a rule
    # and a number beside each of 400 lines, made at each call, scrolled a
    # line a frame.
    ('marks-rust', 'zgx-script', 'marks_bench', {}),
    ('style', 'zgx', 'style_bench', {}),
    # A terminal streaming a build log (16, 256 and true colours, styles,
    # wrapping, a progress line rewritten), its output replayed on the
    # main thread a 4 KB read at a time: parsed, rows worked out, laid out
    # and measured, undrawn. Built apart (`ALONE`): its dev-dependencies
    # would otherwise join the other benches' build. Without fastbins, as
    # script-update: with them, a change moving where the heap lay made
    # `malloc_consolidate` run or not, and one binary counted 2.2 M (0.3%)
    # apart (arm64), where the change itself was 0.05%.
    ('terminal', 'zgx-terminal', 'terminal_bench', {'GLIBC_TUNABLES': 'glibc.malloc.mxfast=0'}),
    # The same with a screen reader listening (as `heavy-stream-at`): each
    # read's output is worked out as news for it, which every other cell
    # leaves out (`ZGX_ASSISTIVE=0`).
    ('terminal-reader', 'zgx-terminal', 'terminal_bench', {'GLIBC_TUNABLES': 'glibc.malloc.mxfast=0',
                                                           'ZGX_ASSISTIVE': '1'}),
    # The same log trickling in a line a frame, as `tail -f`, a build or a
    # reply streaming arrive: each frame scrolls the screen one line, so its
    # cost is what one new line costs, which the screen's height shouldn't
    # multiply.
    # `READS`: a base whose bench doesn't read `PER_FRAME` would count its
    # 4 KB reads under this name (`runs_scene`), so it shows as new.
    ('terminal-slow', 'zgx-terminal', 'terminal_bench', {'LINES': '1000', 'PER_FRAME': '1',
                                                          'READS': 'PER_FRAME',
                                                          'GLIBC_TUNABLES': 'glibc.malloc.mxfast=0'}),
    # A search through that log at 100,000 lines of scrollback (Ghostty's
    # `search:` binding): every match counted, those in view highlighted,
    # the oldest selected and scrolled to; the log made, fed and freed
    # uncounted (`gate_marks`). And a search held open while the 10,000
    # lines arrive, as `terminal` without one: what an open search costs a
    # flood (each new line searched once, the screen again each read).
    ('terminal-search', 'zgx-terminal', 'terminal_bench', {'LINES': '100000', 'SCROLLBACK': '100000',
                                                            'SEARCH': 'error', 'READS': 'SEARCH',
                                                            'GLIBC_TUNABLES': 'glibc.malloc.mxfast=0'}),
    ('terminal-search-open', 'zgx-terminal', 'terminal_bench', {'SEARCH': 'error', 'SEARCH_OPEN': '1',
                                                                 'READS': 'SEARCH',
                                                                 'GLIBC_TUNABLES': 'glibc.malloc.mxfast=0'}),
    # Pictures in that terminal, drawn by wgpu's no-op backend: placed (RGBA
    # in chunks, a PNG), scrolled, replaced under their ids and deleted;
    # sixel images placed over one another. What `terminal` guards having no
    # cost, this measures. The output it makes beforehand (pixels, PNGs,
    # base64) and its count of pictures drawn each frame are the bench's own
    # and uncounted (`gate_marks`), since 0.1.11: before, they were a tenth
    # of the cell (a re-baseline, not a saving).
    ('terminal-pictures', 'zgx-terminal', 'terminal_pictures_bench', {'GLIBC_TUNABLES': 'glibc.malloc.mxfast=0',
                                                                      'ZGX_GPU_NOOP': '1'}),
    # 3D frames' CPU work, drawn by wgpu's no-op backend (no driver, no JIT):
    # textured meshes alone, what a feature costs those not using it, then
    # those among skinned, morphing, cut-out and placed ones.
    ('3d-textured', 'zgx-3d', 'world_bench', {'SCENE': 'textured', 'MESHES': '2000', 'FRAMES': '30'}),
    ('3d-mixed', 'zgx-3d', 'world_bench', {'SCENE': 'mixed', 'MESHES': '2000', 'FRAMES': '30'}),
    ('widgets', 'zgx', 'widget_bench', {}),
    # A split between six panes dragged, a width a frame: nested panes of
    # wrapping text, text areas and measured lists laid out again, undrawn.
    ('layout-drag', 'zgx', 'layout_drag_bench', {}),
    # A pointer moving over a deep page with hover styles, undrawn.
    ('pointer-move', 'zgx', 'pointer_bench', {}),
    # A sidebar of 500 rows beside it, one with a raised badge, the pointer
    # moving down the rows: a raised node anywhere takes every hit test by the
    # walk keeping paint order, which must search a long column of rows as
    # the plain walk does, not look at each.
    ('pointer-move-raised', 'zgx', 'pointer_bench', {'SIDEBAR': '500'}),
    # The pointer over the page beside a sidebar of 500 rows with icons (an
    # app's folder tree): an image or SVG in a subtree must not keep the hit
    # test from skipping it where the pointer isn't.
    ('pointer-move-icons', 'zgx', 'pointer_bench', {'SIDEBAR': '500', 'ICONS': '1'}),
    # Effects' CPU work through the whole renderer, drawn by wgpu's no-op
    # backend: a scene of boxes as they are, then the same with an animated
    # layer shader painting past its box, and with one reading what's behind
    # it (damage, the backdrop's copy and a pass of its own): what zero can
    # be told from, what an effect costs the frame that has one.
    ('fx-none', 'zgx-3d', 'fx_bench', {'SCENE': 'none', 'ZGX_GPU_NOOP': '1'}),
    ('fx-layer', 'zgx-3d', 'fx_bench', {'SCENE': 'layer', 'ZGX_GPU_NOOP': '1'}),
    ('fx-reader', 'zgx-3d', 'fx_bench', {'SCENE': 'reader', 'ZGX_GPU_NOOP': '1'}),
    ('fx-passes', 'zgx-3d', 'passes_bench', {'ZGX_GPU_NOOP': '1'}),
    # A fast scroll through a long transcript of deep rows built as it shows
    # them, under a frosted composer and an edge fade, rows watching their
    # size, bounds and visibility: the world geometry those observers and the
    # lists read, and the paint walk of the strip and band each frame draws.
    ('scroll-glass', 'zgx-3d', 'scroll_glass_bench', {'ZGX_GPU_NOOP': '1', 'FRAMES': '120'}),
    # The same with the pointer resting over the list, as a person's does
    # while they scroll: what it is over found again as rows move under it.
    ('scroll-glass-pointer', 'zgx-3d', 'scroll_glass_bench',
     {'ZGX_GPU_NOOP': '1', 'FRAMES': '120', 'POINTER': '1'}),
    # A video's frames (zgx-video's `examples/bench`): its script, animations,
    # timers and shader clock stepped on a virtual clock (`zgx::clock`), each
    # frame drawn whole by wgpu's no-op backend. What making video costs;
    # every other cell runs without a virtual clock, which must cost them
    # nothing.
    ('video', 'zgx-video', 'video_bench', {'ZGX_GPU_NOOP': '1'}),
    # The example apps' common interactions (`support/apps.rs`), small and
    # undrawn but for their canvases' CPU work, run by list_state_bench (no
    # binary of their own to link): the
    # same paths at a sixth of the work (`suite.py` runs `apps_bench` full
    # size).
    ('app-mail', 'zgx-script', 'list_state_bench', {'APP': 'mail', 'REPS': '2'}),
    # A list with an estimate (`ui.list { estimate = … }`): it runs per row.
    ('list-estimate', 'zgx-script', 'estimate_bench', {}),
    # A library table scrolled 600 points at a time: the rows that come into
    # view mount (Luau builders, each `ui.switch`/`ui.show`'s shown branch,
    # styles, layout, text), as an app's library of papers does.
    ('library-scroll', 'zgx-script', 'library_scroll_bench', {}),
    # The same table with its branches as functions (`ui.switch`'s cases,
    # `ui.show`'s rarely shown content): built only when they show.
    ('library-scroll-lazy', 'zgx-script', 'library_scroll_lazy_bench', {}),
    # A chat transcript of 2,000 steps (messages, Markdown replies drawn by the
    # script from `ui.markdown`'s blocks, tool calls as cards) in a measured,
    # following `ui.list`, opened at its end and scrolled back by 120 wheel
    # events, its text shaped by `TextServices`: the rows coming into view
    # built from Luau, mounted, laid out and shaped, and their links' boxes
    # placed. And the same with no links, the rows' own cost apart.
    ('transcript-scroll', 'zgx-script', 'transcript_scroll_bench', {}),
    ('transcript-scroll-plain', 'zgx-script', 'transcript_scroll_bench', {'LINKS': '0'}),
    # New text mounting, cold: a word's first shape.
    ('mount-text', 'zgx-script', 'mount_text_bench', {}),
    # An app's cold start: a chat feed decoded from the script's source into
    # a state, a keyed list of measured rows built and the first frame laid
    # out and shaped (Expo Exact's heavy-list shape, made by the bench, not
    # kept). A change that slows startup shows here. 1,000 messages, a few
    # percent of the gate's run: the bench's own 10,000 counted 2.8 G, 12%,
    # and decoding and state cost the same by the message at either size.
    ('startup', 'zgx-script', 'startup_bench', {'N': '1000'}),
    # A reply's token streamed in, a composer keystroke, a switch.
    ('app-chat', 'zgx-script', 'list_state_bench', {'APP': 'chat', 'REPS': '4'}),
    # A reply streaming into a chat's transcript (md-stream-fade): a measured
    # list following its end, the reply parsed by `ui.markdown` and drawn by a
    # `ui.each`, four tokens every third frame, its newest words fading in
    # with `fade_in` (drawn in Rust). The frames a chunk comes in, and the two
    # between chunks, where the fade alone runs, counted apart. On a clock
    # moved 1/60 s a frame (`CLOCK=frames`), so a fade's steps fall on the
    # same frames in every run; `READS`: a base whose bench doesn't read it
    # counted on the wall clock, so shows these as new.
    ('md-stream-fade', 'zgx-script', 'list_state_bench', {'APP': 'stream', 'FADE': 'native', 'COUNT': 'chunk', 'REPS': '40',
                                                          'CLOCK': 'frames', 'READS': 'CLOCK'}),
    ('md-stream-fade-between', 'zgx-script', 'list_state_bench', {'APP': 'stream', 'FADE': 'native', 'COUNT': 'between',
                                                                   'REPS': '40', 'CLOCK': 'frames', 'READS': 'CLOCK'}),
    # A sort with no order kept (the honest whole sort) on its own, as the
    # code editor's new-letter search is.
    ('app-dashboard', 'zgx-script', 'list_state_bench', {'APP': 'dashboard', 'ROWS': '2000', 'REPS': '2',
                                                          'SKIP': 'not sorted by last'}),
    ('app-dashboard-sort', 'zgx-script', 'list_state_bench', {'APP': 'dashboard', 'ROWS': '2000', 'REPS': '3',
                                                               'ONLY': 'not sorted by last'}),
    ('app-sketch', 'zgx-script', 'list_state_bench', {'APP': 'sketch', 'SHAPES': '50', 'REPS': '3'}),
    # The code editor's search of a letter never searched (the whole text
    # read) on its own: added to app-code, it would count as app-code's
    # growth against a base without it. The file they open is the bench's
    # own, made and written uncounted (`gate_marks`) since 0.2.0: before,
    # it was 4.9% of app-code and 5.4% of app-code-search, and searching its
    # lines moved app-code 0.07% with their alignment in the binary (a
    # re-baseline, not a saving). With the bench of then and of now, x86,
    # millions: v0.1.9 app-code 94.0 and 89.5, search 84.5 and 80.1;
    # v0.1.10 93.9 and 89.5, 84.5 and 80.0; main before this (ed1f62713)
    # 90.0 and 85.6, 81.7 and 77.2. The 0.1.10 to 0.2.0 record is to note both
    # as `redefined`.
    ('app-code', 'zgx-script', 'list_state_bench', {'APP': 'code', 'LINES': '5000', 'REPS': '2',
                                                     'SKIP': 'a new letter'}),
    ('app-code-search', 'zgx-script', 'list_state_bench', {'APP': 'code', 'LINES': '5000', 'REPS': '2',
                                                            'ONLY': 'a new letter'}),
]

# What a scene still moves by with no code changed (`same_run.c` fixes the
# rest, and building both sides at paths of one length, `base_checkout`,
# app-code's drift: main against itself now counts it the same): app-chat's
# test waits for its fake server's timer thread, a handoff between threads
# that real time decides.
#
# spans-follow: zgx-script's watchdog thread is woken (`Watchdog::wake_by`,
# an unpark) by an outermost script call that finds it parked, and whether
# it is parked when a call starts is a race between the two threads: under
# `--fair-sched=yes` (`FAIR`) most runs count the same, the rest one of a
# few others up to 0.06% away. The fix is the product's: no unpark per
# call after idle (a Luau lane's), after which this entry goes.
SPREAD = {'app-chat': 0.2, '3d-textured': 0.06, '3d-mixed': 0.08, 'spans-md': 0.08, 'spans-follow': 0.06}
# Counted under valgrind's `--fair-sched=yes` (`count`), which hands its lock
# to threads in the order they asked: the Luau scenes where the main thread
# and the script watchdog took turns by where the watchdog had got to, and
# which then count the same each run (spans-follow, micro-state-luau,
# startup and app-dashboard all but one run in ten). Not every Luau scene:
# under it list-estimate's runs spread 15,227 instructions (1,319 without)
# and app-mail's 6,421 (828).
# md-stream-fade's cells too: on a fixed clock (`Bench::clock`), three runs
# under it counted alike, and without it a few hundred instructions apart.
FAIR = ('spans-plain', 'spans-md', 'spans-follow', 'micro-state-luau', 'script-update', 'md-stream', 'md-stream-text',
        'startup', 'app-dashboard', 'app-dashboard-sort', 'md-stream-fade', 'md-stream-fade-between')
# Built apart from the rest, each: see `build`.
ALONE = ('zgx-3d', 'zgx-video', 'zgx-terminal')

# A Luau scene's count follows where the heap places things (the value
# cache and Luau's tables hash by address, its collector marks in their
# order): a change that resizes any allocated type moves it, by a few
# hundredths of a percent either way. Such a scene that moves more than
# `RECOUNT`% is counted again under these other placements of glibc's
# allocator, each side, and gated on the median; where the deltas disagree
# in sign it is flagged as layout. (Scenes that do not move run once, so
# CI's time stays the same.)
RECOUNT = 0.01
PLACEMENTS = ('glibc.malloc.top_pad=1048576', 'glibc.malloc.mmap_threshold=65536')


def scripted(name, package):
    """Whether a scene runs Luau (its heap placed as `RECOUNT` says)."""
    return package == 'zgx-script' or name.endswith('-luau')


def package_in(checkout, package):
    """`package` as `checkout` names it: a base from before the rename to zgx
    has the crates under their old names."""
    old = package.replace('zgx', 'zgui')  # rename-to-zgx: keep
    renamed = not (checkout / 'crates' / package).exists() and (checkout / 'crates' / old).exists()
    return old if renamed else package


def renamed_env(env):
    """`env`, and each `ZGX_` variable under its old name too: a base from
    before the rename reads those."""
    return {**env, **{'ZGUI_' + k[4:]: v for k, v in env.items() if k.startswith('ZGX_')}}  # rename-to-zgx: keep


def has_example(checkout, package, example):
    """Whether `checkout` has the example (a scene new since the base has not)."""
    crate = checkout / 'crates' / package_in(checkout, package)
    manifest = (crate / 'Cargo.toml').read_text() if (crate / 'Cargo.toml').exists() else ''
    return (crate / 'examples' / f'{example}.rs').exists() or f'name = "{example}"' in manifest


def runs_scene(checkout, env, package=None, example=None):
    """Whether `checkout`'s binary runs the scene `env` asks for: the app
    scenes (`APP`) are `support/apps.rs`'s, which an older base lacks (its
    binary would count its own bench under their name), and an interaction
    measured alone that its `apps.rs` lacks. A scene naming a setting new to
    its bench (`READS`) runs only where the bench's source reads it: an
    older bench would ignore it and count another workload under the name."""
    apps = checkout / 'crates' / package_in(checkout, 'zgx-script') / 'examples/support/apps.rs'
    if 'READS' in env and package and example:
        # An app scene's settings are read by `apps.rs`, its bench's.
        sources = [checkout / 'crates' / package_in(checkout, package) / 'examples' / f'{example}.rs']
        if 'APP' in env:
            sources.append(apps)
        if not any(s.exists() and f'"{env["READS"]}"' in s.read_text() for s in sources):
            return False
    if 'APP' not in env:
        return True
    if not apps.exists():
        return False
    # An app, or a scene of one interaction (`ONLY`), new to a base that
    # lacks it: its binary would count nothing, or the app's setup alone.
    text = apps.read_text()
    return f'("{env["APP"]}",' in text and ('ONLY' not in env or env['ONLY'] in text)


def stamp(checkout):
    """What `checkout`'s binaries are built from: its commit and the
    compiler. A checkout with changes of its own (zgx's: not the rest of
    zeron's) has none to match."""
    git = lambda *a: subprocess.run(['git', *a], cwd=checkout, capture_output=True, text=True, check=True).stdout
    if git('status', '--porcelain', '--untracked-files=no', '--', '.').strip():
        return None
    rustc = subprocess.run(['rustc', '-vV'], cwd=checkout, capture_output=True, text=True, check=True).stdout
    return git('rev-parse', 'HEAD') + rustc


def examples(checkout):
    return {s[2] for s in SCENES if has_example(checkout, s[1], s[2])}


def built(checkout, into):
    """Whether `into` holds every binary `checkout` builds, built from it."""
    made = into / 'built-from'
    return (made.exists() and made.read_text() == stamp(checkout)
            and all((into / example).exists() for example in examples(checkout)))


def touch(checkout):
    """Cargo names a path crate's artifacts the same from either checkout,
    and judges them fresh by modification time: files older than what the
    other side last built would be taken for built. Newer, they are compiled
    again (the registry's crates stay shared)."""
    tracked = subprocess.run(['git', 'ls-files', '-z'], cwd=checkout, capture_output=True, check=True).stdout
    for path in filter(None, tracked.split(b'\0')):
        file = checkout / path.decode()
        if file.is_file():
            os.utime(file)


def build(checkout, target, into):
    touch(checkout)
    scenes = [s for s in SCENES if has_example(checkout, s[1], s[2])]
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL='0',
               CARGO_PROFILE_RELEASE_DEBUG='0')
    # Cargo turns a feature on for everything one build selects, and
    # zgx-3d's and zgx-video's benches take wgpu's no-op backend: each built
    # apart, the other benches link the wgpu they always did. zgx-terminal's
    # benches bring dev-dependencies of their own, that backend among them,
    # apart for the same reason.
    parts = [[s for s in scenes if s[1] not in ALONE]]
    parts += [[s for s in scenes if s[1] == alone] for alone in ALONE]
    for part in parts:
        if not part:
            continue
        command = ['cargo', 'build', '--release', '--locked', '--quiet']
        for package in dict.fromkeys(s[1] for s in part):
            command += ['-p', package_in(checkout, package)]
            for example in dict.fromkeys(s[2] for s in part if s[1] == package):
                command += ['--example', example]
        subprocess.run(command, cwd=checkout, env=env, check=True)
    # One target directory serves both sides (their dependencies are
    # shared): keep this side's binaries before the other overwrites them.
    into.mkdir(parents=True, exist_ok=True)
    for _, _, example, _ in scenes:
        shutil.copy2(target / 'release' / 'examples' / example, into / example)
    made = stamp(checkout)
    if made:
        (into / 'built-from').write_text(made)


class Infra(Exception):
    """The gate could not measure: not a result about the change."""


# The sides' app scripts, copied once a run (see `scripts_of`), and the
# preloaded library, built once (`same_run`).
COPIED = set()


def scripts_of(checkout):
    """`checkout`'s app scripts, copied to a path as long as the other
    side's (WORK/scripts-base and WORK/scripts-head): a script's path is
    read as it loads (resolved, compared, its modules found), and from the
    base's worktree and the head's workspace, paths of different lengths,
    the same work counted differently, with the allocator and Luau's
    collector moving with it (#588: app-mail +0.2% with no code changed)."""
    side = 'head' if pathlib.Path(checkout).resolve() == ROOT.resolve() else 'base'
    to = WORK / f'scripts-{side}'
    if to not in COPIED:
        shutil.rmtree(to, ignore_errors=True)
        shutil.copytree(checkout / 'crates' / package_in(checkout, 'zgx-script') / 'examples', to)
        COPIED.add(to)
    return to


def cache_of(binary):
    """`binary`'s own cache directory (its `XDG_CACHE_HOME`): a cache written
    at a first run (the system fonts', #1307) is each binary's, so the base
    and the head never read or overwrite each other's files, and one scene's
    binary never warms another's. The sides' directories are as long as each
    other (gate-bin-base, gate-bin-head), as a path's length moves a count."""
    return WORK / 'caches' / binary.parent.name / binary.name


# The binaries run once already this gate run (`warm`).
WARM = set()


def environment(binary, env, checkout, placement=None):
    # A side's app scripts are its own: a binary cached from main was built
    # in the checkout a pull request runs in, where it would find the
    # head's (a script using what the base lacks would fail there).
    scripts = {}
    if checkout is not None:
        scripts['ZGX_EXAMPLES'] = str(scripts_of(checkout))
    # One environment, addresses not randomized, the clock and seeds fixed
    # (`same_run`): run again, the same binary counts the same.
    fixed = {k: os.environ[k] for k in ('PATH', 'HOME', 'ZGX_REAL_CLOCK') if k in os.environ}
    fixed.update(LD_PRELOAD=str(same_run()), ZGX_SAME_RUN_REPORT='1', XDG_CACHE_HOME=str(cache_of(binary)))
    # A scene's own glibc tunables (script-update's) hold under every placement.
    tunables = ':'.join(t for t in (env.get('GLIBC_TUNABLES'), placement) if t)
    if tunables:
        fixed['GLIBC_TUNABLES'] = tunables
    env = {k: v for k, v in env.items() if k != 'GLIBC_TUNABLES'}
    return {**fixed, **renamed_env({'ZGX_GATE': '1', 'ZGX_ASSISTIVE': '0', **scripts, **env})}


def warm(binary, env, checkout):
    """Runs `binary` once, natively and uncounted, before its first count: a
    cache it writes at a first run then holds for every count of it, where
    the first counted run paid the one-time miss (the font cache's, +0.85%
    on heavy-both, the first scene) and every later scene read it warm.
    Each side starts from an empty cache of its own (`cache_of`). How long a
    cold launch takes is the startup scene's to measure, not a cell's."""
    if binary in WARM:
        return
    cache = cache_of(binary)
    shutil.rmtree(cache, ignore_errors=True)
    cache.mkdir(parents=True)
    result = subprocess.run([str(binary)], env=environment(binary, env, checkout), capture_output=True, text=True)
    if result.returncode:
        raise Infra(f'{binary.name}: its warm-up run failed\n{result.stdout[-1500:]}{result.stderr[-3000:]}')
    WARM.add(binary)


def count(binary, env, checkout=None, placement=None, out='/dev/null', fair=False, shift=None):
    """The run's instructions (and cachegrind's file of them by function in
    `out`), the binary warmed first (`warm`). A run that fails is the gate's
    failure, not the change's: under cachegrind a script's time budget
    (`ZGX_GATE` lifts it in the benches) or a missing GPU would otherwise
    look like a result. `fair`: valgrind hands its lock to threads in the
    order they asked (`--fair-sched=yes`, the scenes in `FAIR`). `shift`:
    with a block of so many bytes kept from before it starts (`heap_shift`)."""
    warm(binary, env, checkout)
    command = ['valgrind', '--tool=cachegrind', '--cache-sim=no', *(['--fair-sched=yes'] if fair else []),
               f'--cachegrind-out-file={out}', str(binary)]
    environ = environment(binary, env, checkout, placement)
    if shift is not None:
        environ['LD_PRELOAD'] = f'{heap_shift()} {environ["LD_PRELOAD"]}'
        environ['ZGX_GATE_SHIFT'] = f'{shift:04d}'
    result = subprocess.run(
        ['setarch', '-R', *command] if shutil.which('setarch') else command,
        env=environ, capture_output=True, text=True)
    found = re.search(r'I\s+refs:\s+([\d,]+)', result.stderr)
    if result.returncode or not found:
        why = 'a script hit its time budget' if 'time budget' in result.stdout + result.stderr else 'it failed'
        raise Infra(f'{binary.name}: {why} under cachegrind\n{result.stdout[-1500:]}{result.stderr[-3000:]}')
    if 'same_run: ' not in result.stderr:
        raise Infra(f'{binary.name}: ran without same_run.so preloaded\n{result.stderr[-3000:]}')
    return int(found.group(1).replace(',', ''))


# Each scene's change in instructions, exactly: the counts' difference under
# the placement whose percent the row shows (the median's own, for a scene
# counted under several), for what compares it in instructions
# (`layout_rows`).
CHANGES = {}


def compared(name, package, env, base, head):
    """A scene's counts on the base (a binary and its checkout, or `None`
    for a scene new in the head) and the head, the change in percent, and
    every change counted: one, or for a Luau scene that moved more than
    `RECOUNT`%, one under each heap placement, the change their median."""
    fair = name in FAIR
    after = count(head[0], env, head[1], fair=fair)
    if base is None:
        return None, after, None, []
    before = count(base[0], env, base[1], fair=fair)
    deltas = [(after - before) / before * 100]
    differences = [after - before]
    if scripted(name, package) and abs(deltas[0]) > RECOUNT:
        for placement in PLACEMENTS:
            placed = count(base[0], env, base[1], placement, fair=fair)
            moved = count(head[0], env, head[1], placement, fair=fair) - placed
            deltas.append(moved / placed * 100)
            differences.append(moved)
    median = statistics.median(deltas)
    # (An odd number of counts: the median is one of them.)
    CHANGES[name] = differences[deltas.index(median)]
    return before, after, median, deltas


def worth_explaining(rows, floor=None, spread=None, most=None):
    """The cells to explain by function: those that grew past the floor and
    their scene's spread with no change, largest first, at most `most`."""
    floor = FUNCTIONS_FLOOR if floor is None else floor
    spread = SPREAD if spread is None else spread
    most = FUNCTIONS_MAX if most is None else most
    grew = [row for row in rows
            if row[3] is not None and row[3] >= max(floor, spread.get(row[0], 0.0))]
    return sorted(grew, key=lambda row: -row[3])[:most]


def by_function(rows, scenes, base, budget=None, clock=time.monotonic, found=None):
    """For the cells that grew most, each side run again writing what it
    counted by function, and the difference (`cgdiff.py`) in the log and in
    `ZGX_GATE_FUNCTIONS`, with its totals by whose code it is for the
    table. The counts above are the first runs': these only explain them.
    Never the gate's failure. `found` is given each cell's totals by whose
    code, and its total."""
    sys.path.insert(0, str(pathlib.Path(__file__).parent))
    import cgdiff
    into = pathlib.Path(FUNCTIONS)
    into.mkdir(parents=True, exist_ok=True)
    budget = FUNCTIONS_BUDGET if budget is None else budget
    start = clock()
    summary = []
    chosen = worth_explaining(rows)
    for at, (name, *_) in enumerate(chosen):
        if clock() - start > budget:
            left = ', '.join(row[0] for row in chosen[at:])
            print(f'=== out of time ({budget:g} s) for: {left}', flush=True)
            summary.append(f'| {left} | (out of time) |' + ' |' * len(cgdiff.GROUPS))
            break
        _, package, example, env = scenes[name]
        try:
            for side, binary, checkout in (('base', WORK / 'gate-bin-base' / example, base),
                                           ('head', WORK / 'gate-bin-head' / example, ROOT)):
                count(binary, env, checkout, out=str(into / f'{name}.{side}.cg'), fair=name in FAIR)
            report, groups, total = cgdiff.diff(into / f'{name}.base.cg', into / f'{name}.head.cg')
        except (Infra, OSError, ValueError) as error:
            print(f'=== {name}: no functions ({error})', flush=True)
            continue
        (into / f'{name}.txt').write_text(report + '\n')
        print(f'=== {name} by function\n{report}', flush=True)
        if found is not None:
            found[name] = (groups, total, cgdiff.luau_parts(into / f'{name}.base.cg', into / f'{name}.head.cg'))
        summary.append(f'| {name} | {total:+,} | ' + ' | '.join(f'{groups[g]:+,}' for g in cgdiff.GROUPS) + ' |')
    if not summary:
        return []
    return ['', '<details><summary>Cells that grew, by whose code (instructions, head − base; '
            'functions in the job log and its artifact)</summary>', '',
            '| scene | total | ' + ' | '.join(cgdiff.GROUPS) + ' |',
            '| --- | ---: |' + ' ---: |' * len(cgdiff.GROUPS), *summary, '', '</details>']


def layout_of(deltas):
    """Deltas that disagree in sign, where the heap lies: layout, not the
    change's work."""
    return '; layout' if min(deltas) < 0 < max(deltas) else ''


def preload(name):
    """`name`.c built for preloading, once a run."""
    built = WORK / f'{name}.so'
    if built not in COPIED:
        WORK.mkdir(parents=True, exist_ok=True)
        source = pathlib.Path(__file__).with_name(f'{name}.c')
        subprocess.run(['cc', '-O2', '-fno-builtin', '-fno-tree-loop-distribute-patterns', '-shared', '-fPIC', '-o',
                        str(built), str(source)], check=True)
        COPIED.add(built)
    return built


def heap_shift():
    """`heap_shift.c` built for preloading (`count`'s `shift`)."""
    return preload('heap_shift')


def library_calls(binary, env, checkout):
    """What `binary` asks of the C library in the scene `env` describes
    (`count_calls.c`): each function's calls and bytes, `{'memcpy': (calls,
    bytes), ...}`, from a native run as `allocations` is, or None when it
    failed."""
    warm(binary, env, checkout)
    out = WORK / 'calls.txt'
    out.unlink(missing_ok=True)
    environ = environment(binary, env, checkout)
    environ['LD_PRELOAD'] = f'{environ["LD_PRELOAD"]} {preload("count_calls")}'
    environ['ZGX_CALLS_OUT'] = str(out)
    result = subprocess.run([str(binary)], env=environ, capture_output=True, text=True)
    if result.returncode or not out.exists():
        return None
    found = {}
    for line in out.read_text().splitlines():
        name, calls, size = line.split()
        found[name] = (int(calls), int(size))
    return found


def differing(before, after):
    """What `after` asks of the C library that `before` doesn't: the copying
    and comparing functions that do more calls or bytes than `LAYOUT_SAME`
    allows, as (name, calls, bytes) differences, and, apart, the same of the
    allocating ones (a change's own allocations, which it must explain)."""
    copied, allocated = [], []
    for name in before:
        calls = after[name][0] - before[name][0]
        size = after[name][1] - before[name][1]
        few = lambda change, was: abs(change) <= max(LAYOUT_FEW, was * LAYOUT_SAME / 100)
        bytes_few = lambda change, was: abs(change) <= max(LAYOUT_FEW * 64, was * LAYOUT_SAME / 100)
        if few(calls, before[name][0]) and bytes_few(size, before[name][1]):
            continue
        (allocated if name in ('malloc', 'realloc') else copied).append((name, calls, size))
    return copied, allocated


def layout_rows(rows, found, scenes, base, clock=time.monotonic, counted=None, asked=None, changes=None):
    """For each cell that grew with `LAYOUT_OURS`% or less of it zgx's,
    Luau's or Rust's own (`other`, mostly Luau's collector's frames, is
    compared by the range as libc is), whether the heap's layout accounts for it: its
    base counted under each of `SHIFTS`, and what it asks of the C library
    on both sides. The widest `LAYOUT_MAX`, within `LAYOUT_BUDGET`; lines
    of a table, `(name, rise %, why)`. Report only: it fails nothing.
    `counted` and `asked` are for tests (`count`, `library_calls`)."""
    counted = count if counted is None else counted
    changes = CHANGES if changes is None else changes
    asked = library_calls if asked is None else asked
    start = clock()
    lines, taken = [], 0
    for name, before, after, delta, _ in sorted(rows, key=lambda row: -(row[3] or 0.0)):
        if name not in found or delta is None or not before:
            continue
        groups, total, *parts = found[name]
        # `other` is mostly Luau's collector's unattributed frames, which move
        # with the heap as libc does: compared by the range, printed below.
        ours = {g: groups[g] for g in ('zgx', 'luau', 'rust') if groups.get(g, 0) > 0}
        parts = parts[0] if parts else None
        heap_luau = ''
        if parts and 'luau' in ours:
            # Luau's compiler hashes by address, and its tables place keys
            # hashed so: those move with the heap as libc does, compared by
            # the range. Its tables only while what calls them (its
            # interpreter, the C API) did no more: more lookups cost their
            # callers too.
            share = lambda part: parts.get(part, 0) / before * 100
            callers = [p for p in ('interpreter', 'api') if share(p) > LAYOUT_OURS]
            if callers:
                ours['luau ' + callers[0]] = parts[callers[0]]
            moved = ['parse'] + ([] if callers else ['tables'])
            ours['luau'] = groups['luau'] - sum(parts.get(p, 0) for p in moved)
            if ours['luau'] <= 0:
                del ours['luau']
            heap_luau = ''.join(f', luau {p} {parts[p]:+,}' for p in moved if parts.get(p))
        most = max(ours.values(), default=0) / before * 100
        if total <= 0 or delta <= 0:
            continue
        if most > LAYOUT_OURS:
            worst = max(ours, key=ours.get)
            lines.append((name, delta, f"the change's: {worst} {ours[worst]:+,} ({most:+.3f}%)"))
            continue
        if delta > LAYOUT_CEILING:
            lines.append((name, delta, f'past {LAYOUT_CEILING:g}%: read it'))
            continue
        if taken >= LAYOUT_MAX or clock() - start > LAYOUT_BUDGET:
            lines.append((name, delta, 'not shifted'))
            continue
        taken += 1
        _, package, example, env = scenes[name]
        binary = WORK / 'gate-bin-base' / example
        try:
            fair = name in FAIR
            base_counts = [counted(binary, env, base, fair=fair, shift=shift) for shift in SHIFTS]
        except Infra as error:
            lines.append((name, delta, f'no range: {str(error).splitlines()[0]}'))
            continue
        low, high = min(base_counts), max(base_counts)
        # In instructions, the gate's change (the median's own difference,
        # kept exactly) against the base's range: no percent turned back
        # into a count decides a rise at its edge.
        rise = changes.get(name, after - before)
        reach = min(high - low, LAYOUT_CEILING / 100 * before)
        spread = reach / before * 100
        sides = [asked(WORK / side / example, env, checkout) for side, checkout in
                 (('gate-bin-base', base), ('gate-bin-head', ROOT))]
        if None in sides:
            lines.append((name, delta, 'no counts of what it asks of the C library'))
            continue
        copied, allocated = differing(*sides)
        over = (f'base {low / 1e6:,.2f}-{high / 1e6:,.2f} M over {len(SHIFTS)} shifts '
                f'({reach:,.0f}, {spread:.4f}%; the rise {rise:,.0f})')
        if copied:
            what = ', '.join(f'{n} {c:+,} calls {b:+,} bytes' for n, c, b in copied)
            lines.append((name, delta, f'not layout: it does more ({what}); {over}'))
        elif rise > reach:
            lines.append((name, delta, f"past the base's own range: {over}"))
        else:
            own = ''
            if allocated:
                own = ', given the change\'s own ' + ', '.join(
                    f'{n} {c:+,} ({b:+,} bytes)' for n, c, b in allocated)
            other = f", other {groups['other']:+,}" if groups.get('other') else ''
            lines.append((name, delta, f"layout{own}: zgx {groups['zgx']:+,}{other}{heap_luau}, "
                                       f"the same calls and bytes; {over}"))
    return lines


def layout_lines(found):
    """The layout table."""
    return ['**Heap layout** (cells that grew with none of it zgx\'s own work, asked how far their base moves by '
            'where the heap puts things; report only, gating nothing)', '', '| scene | change | |',
            '| --- | ---: | --- |', *(f'| {name} | {delta:+.4f}% | {why} |' for name, delta, why in found)]


def base_checkout():
    """Where the base's worktree goes: zgx in it (`PREFIX`) at a path
    exactly as long as the head's. A binary keeps the path its sources were
    built at (panics' locations, `file!`), and app-code's count follows that
    path's length, by about 8,000 instructions a character (two builds of
    one commit, 10 characters apart: 81,632; of equal length: 94), so a
    base built elsewhere read as +0.09% on every change."""
    want = len(str(ROOT.resolve())) - len(PREFIX)
    # Named for this checkout: another checkout's gate (of the same
    # length) shares /tmp, and the work directory may be shared too.
    tag = hashlib.sha1(str(ROOT.resolve()).encode()).hexdigest()
    for parent in (WORK, pathlib.Path('/tmp')):
        room = want - len(str(parent.resolve())) - 1
        if room >= 10:
            return parent / (f'gate-base-{tag}' + '_' * room)[:room]
        if room >= 4:
            return parent / (tag + '_' * room)[:room]
    sys.exit(f'no directory for the base as short as the checkout ({ROOT})')


def same_run():
    """`same_run.c` built for preloading, once a run: it fixes what made
    one binary count differently from run to run (Luau's collector and
    script calls pacing themselves by the clock, std's hash seeds)."""
    built = WORK / 'same_run.so'
    if built not in COPIED:
        WORK.mkdir(parents=True, exist_ok=True)
        source = pathlib.Path(__file__).with_name('same_run.c')
        subprocess.run(['cc', '-O2', '-shared', '-fPIC', '-o', str(built), str(source)], check=True)
        COPIED.add(built)
    return built


def count_allocs():
    """`count_allocs.c` built for preloading, once a run (`allocations`)."""
    built = WORK / 'count_allocs.so'
    if built not in COPIED:
        WORK.mkdir(parents=True, exist_ok=True)
        source = pathlib.Path(__file__).with_name('count_allocs.c')
        subprocess.run(['cc', '-O2', '-shared', '-fPIC', '-o', str(built), str(source)], check=True)
        COPIED.add(built)
    return built


# Allocations a scene makes, counted in a run of their own (`allocations`):
# reported beside the instruction rows, gating nothing yet. `ZGX_GATE_ALLOCS=0`
# leaves them out.
ALLOCS = os.environ.get('ZGX_GATE_ALLOCS', '1') != '0'
# Fewer allocations than this in a whole run: the scene's allocator is not
# glibc's (mimalloc), and what passed through glibc is no measure of it.
ALLOCS_FLOOR = 1000
# A scene's length, where its environment says it: allocations per one.
UNITS = ('TICKS', 'FRAMES', 'OPS')


def allocations(binary, env, checkout):
    """What `binary` allocates in the scene `env` describes, counted by
    `count_allocs.so`: a native run (no valgrind) in the environment the
    counted runs have (`environment`), the counter preloaded after
    `same_run.so`. The instruction counts are other runs, which never load
    it. A dict of allocations, reallocations, frees, bytes (asked for) and
    peak (bytes held at once), or None when the run failed: these numbers
    gate nothing, so a failure here is reported, not raised."""
    # Warm, as a count is (`warm`): a cache written at a first launch (the
    # font cache's, 8,973 allocations) is not the scene's.
    warm(binary, env, checkout)
    out = WORK / 'allocs.txt'
    out.unlink(missing_ok=True)
    environ = environment(binary, env, checkout)
    environ['LD_PRELOAD'] = f'{environ["LD_PRELOAD"]} {count_allocs()}'
    environ['ZGX_ALLOC_COUNT_OUT'] = str(out)
    result = subprocess.run([str(binary)], env=environ, capture_output=True, text=True)
    if result.returncode or not out.exists():
        return None
    fields = ('allocations', 'reallocations', 'frees', 'bytes', 'peak')
    return dict(zip(fields, map(int, out.read_text().split())))


def unit_of(env):
    """The scene's length, per which allocations are reported: its first of
    `UNITS` (`TICKS`, say, and 300), else None (per run)."""
    for unit in UNITS:
        if unit in env and env[unit].isdigit():
            return unit, int(env[unit])
    return None


# What a scene draws, flush by flush (`fingerprint`): compared base against
# head beside the instruction rows, gating nothing yet.
# `ZGX_GATE_FINGERPRINT=0` leaves it out.
FINGERPRINT = os.environ.get('ZGX_GATE_FINGERPRINT', '1') != '0'
# Scenes whose bench gives no fingerprint yet, and why: said so in the table.
UNPRINTED = {
}
# Scenes whose frames are drawn and read back for their fingerprint (no
# scene to hash): with no adapter that draws, they write none.
READ_BACK = {'3d-textured', '3d-mixed'}


def fingerprint(binary, env, checkout):
    """What `binary` draws in the scene `env` describes, as the bench's
    flushes hash it (`scripts/perf/fingerprint`, `ZGX_FINGERPRINT`): a native
    run of its own, as `allocations` is but without the counter (the hashing
    allocates). A list of (paint, damage) hashes, a flush each (damage `-`
    where the bench's flush is a harness's), [] for a bench that gives none,
    or None when the run failed."""
    warm(binary, env, checkout)
    out = WORK / 'fingerprint.txt'
    out.unlink(missing_ok=True)
    environ = environment(binary, env, checkout)
    environ['ZGX_FINGERPRINT'] = str(out)
    result = subprocess.run([str(binary)], env=environ, capture_output=True, text=True)
    if result.returncode:
        return None
    if not out.exists():
        return []
    return [tuple(line.split()) for line in out.read_text().splitlines() if line.strip()]


def output_of(name, before, after):
    """`fingerprint`'s two sides, read: the same paint and damage, or where
    they first part (paint before damage: same paint with other damage is a
    repaint change of its own)."""
    if after is None or before == 'failed':
        return 'the run failed'
    if not after:
        if name in READ_BACK:
            return 'no fingerprint: no adapter draws here to read its frames back'
        return UNPRINTED.get(name, 'no fingerprint: the bench is not hooked')
    if before is None:
        return f'(new) {len(after)} flushes'
    if not before:
        return 'no fingerprint on the base'
    for index, ((paint, damage), (paint_, damage_)) in enumerate(zip(before, after)):
        if paint != paint_:
            return f'output differs from flush {index} (of {len(after)})'
    for index, ((paint, damage), (paint_, damage_)) in enumerate(zip(before, after)):
        if '-' not in (damage, damage_) and damage != damage_:
            return f'same paint; damage differs from flush {index} (of {len(after)})'
    if len(before) != len(after):
        return f'flush count differs ({len(before)} vs {len(after)})'
    damage = '' if any(d == '-' for _, d in after) else ' and damage'
    return f'same output: paint{damage} ({len(after)} flushes)'


def output_lines(rows):
    """The output table: a line a scene (`output_of`)."""
    lines = ["**Output** (each flush's paint and damage hashed in a native run of each side; report only, "
             "gating nothing)", '', '| scene | base vs head |', '| --- | --- |']
    lines += [f'| {name} | {output_of(name, before, after)} |' for name, before, after in rows]
    return lines


def allocation_lines(rows):
    """The allocations table, one row a scene: base and head, the change in
    allocations, reallocations, bytes and peak bytes, per unit where the
    scene has one (`unit_of`). A scene whose allocator bypasses glibc says
    so rather than reading 0."""
    lines = ['**Allocations** (a native run of each side, glibc\'s allocator counted; report only, '
             'gating nothing)', '',
             '| scene | per | base allocs | head allocs | change | reallocs | bytes | peak bytes |',
             '| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |']
    for name, env, before, after in rows:
        if after is None or (before is not None and before.get('failed')):
            lines.append(f'| {name} | | | | the run failed | | | |')
            continue
        if after['allocations'] < ALLOCS_FLOOR:
            lines.append(f'| {name} | | | | not counted: its allocator bypasses glibc | | | |')
            continue
        unit = unit_of(env)
        per, n = (unit[0].lower().rstrip('s'), unit[1]) if unit else ('run', 1)
        if before is None:
            lines.append(f'| {name} | {per} | (new) | {after["allocations"] / n:,.1f} | | | | |')
            continue
        change = (after['allocations'] - before['allocations']) / n
        percent = 100 * (after['allocations'] - before['allocations']) / max(before['allocations'], 1)
        reallocs = (after['reallocations'] - before['reallocations']) / n
        added = (after['bytes'] - before['bytes']) / n
        peak = after['peak'] - before['peak']
        lines.append(f'| {name} | {per} | {before["allocations"] / n:,.1f} | {after["allocations"] / n:,.1f} | '
                     f'{change:+,.1f} ({percent:+.2f}%) | {reallocs:+,.1f} | {added:+,.0f} | {peak:+,} |')
    return lines


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('base')
    parser.add_argument('--threshold', type=float, default=1.0, help='percent a scene may grow')
    parser.add_argument('--markdown', type=pathlib.Path)
    parser.add_argument('--stage', choices=['head', 'run'],
                        help="build the head's binaries alone, or the rest with them built")
    args = parser.parse_args()
    # Both sides build into one target directory: CI's (ZGX_GATE_TARGET)
    # sits in the workspace's, where its cache keeps the dependencies.
    target = pathlib.Path(os.environ.get('ZGX_GATE_TARGET', WORK / 'gate-target')).resolve()
    worktree = base_checkout()
    base = worktree / PREFIX
    # A worktree left from a run before (or registered, its directory gone
    # with a reboot's /tmp): this checkout's, as `base_checkout` names it.
    subprocess.run(['git', 'worktree', 'prune'], cwd=ROOT)
    if worktree.exists():
        subprocess.run(['git', 'worktree', 'remove', '--force', str(worktree)], cwd=ROOT)
        shutil.rmtree(worktree, ignore_errors=True)
    subprocess.run(['git', 'worktree', 'add', '--detach', str(worktree), args.base], cwd=ROOT, check=True,
                   capture_output=True)
    # A base from before zgx moved into zeron's repository (under zgx/) has
    # no zgx to count: the pull request that moved it is measured against one.
    if args.stage != 'head' and not (base / 'Cargo.toml').is_file():
        note = f'No zgx at the base ({args.base[:12]}): nothing to measure against.'
        print(note, flush=True)
        if args.markdown:
            args.markdown.write_text(f'### Instruction counts\n\n{note}\n')
        return
    cache = os.environ.get('ZGX_GATE_BIN_CACHE')
    cache = pathlib.Path(cache) if cache else None
    # The base's from the cache, before the head's take its place there.
    cached = args.stage != 'head' and cache is not None and built(base, cache)
    if cached:
        print('base binaries from the cache', flush=True)
        shutil.rmtree(WORK / 'gate-bin-base', ignore_errors=True)
        shutil.copytree(cache, WORK / 'gate-bin-base')
    if args.stage != 'run':
        build(ROOT, target, WORK / 'gate-bin-head')
        if cache:
            shutil.rmtree(cache, ignore_errors=True)
            shutil.copytree(WORK / 'gate-bin-head', cache)
        if args.stage == 'head':
            return
    elif not (WORK / 'gate-bin-head').is_dir():
        sys.exit("--stage run: the head's binaries are not built (--stage head)")
    if not cached:
        build(base, target, WORK / 'gate-bin-base')
    rows, failed = [], []
    allocated, allocs_time = [], 0.0
    printed, print_time = [], 0.0
    for name, package, example, env in SCENES:
        base_binary = WORK / 'gate-bin-base' / example
        head_binary = WORK / 'gate-bin-head' / example
        try:
            runs = base_binary.exists() and runs_scene(base, env, package, example)
            before, after, delta, deltas = compared(name, package, env, (base_binary, base) if runs else None,
                                                    (head_binary, ROOT))
        except Infra as error:
            # Loudly, and as what it is: no table that reads as a result.
            if args.markdown:
                args.markdown.write_text(f'**Instruction gate: infrastructure failure, no result.**\n\n```\n{error}\n```\n')
            sys.exit(f'GATE INFRA FAILURE (not a performance result): {error}')
        if delta is not None and delta > args.threshold:
            failed.append(name)
        rows.append((name, before, after, delta, deltas))
        if ALLOCS:
            started = time.monotonic()
            allocated_before = (allocations(base_binary, env, base) or {'failed': True}) if runs else None
            allocated.append((name, env, allocated_before, allocations(head_binary, env, ROOT)))
            allocs_time += time.monotonic() - started
        if FINGERPRINT:
            started = time.monotonic()
            printed_before = None
            if runs:
                printed_before = fingerprint(base_binary, env, base)
                printed_before = 'failed' if printed_before is None else printed_before
            printed.append((name, printed_before, fingerprint(head_binary, env, ROOT)))
            print_time += time.monotonic() - started
        shown = f'{before / 1e6:10.1f} M {after / 1e6:10.1f} M {delta:+7.2f}%' if before else f'{"new":>12} {after / 1e6:10.1f} M'
        if len(deltas) > 1:
            shown += f'  median of {", ".join(f"{d:+.3f}%" for d in deltas)}{layout_of(deltas)}'
        print(f'{name:14} {shown}', flush=True)
    sha = subprocess.run(['git', 'rev-parse', '--short', args.base], cwd=ROOT, capture_output=True,
                         text=True).stdout.strip()
    table = [f'**Instruction counts** (cachegrind, exact) against `{sha}`; the gate fails above '
             f'+{args.threshold:g}%.', '', '| scene | base | head | change |', '| --- | ---: | ---: | ---: |']
    for name, before, after, delta, deltas in rows:
        flag = ' ⚠️' if name in failed else ''
        if before is None:
            table.append(f'| {name} | (new) | {after / 1e6:,.1f} M | |')
        else:
            spread = f' (±{SPREAD[name]:g}% with no change)' if name in SPREAD else ''
            if len(deltas) > 1:
                spread += (f' (median of {", ".join(f"{d:+.3f}%" for d in deltas)} under '
                           f'{len(deltas)} heap placements{layout_of(deltas)})')
            table.append(f'| {name} | {before / 1e6:,.1f} M | {after / 1e6:,.1f} M | {delta:+.2f}%{flag}{spread} |')
    # The table and the verdict first, whatever explaining the cells takes.
    verdict = (f'GATE FAIL: more than +{args.threshold:g}% instructions: {", ".join(failed)}'
               if failed else f'GATE PASS: no scene more than +{args.threshold:g}%')
    print(verdict, flush=True)
    if args.markdown:
        args.markdown.write_text('\n'.join(table) + '\n')
    if printed:
        lines = output_lines(printed)
        lines.append(f'\n(the native runs took {print_time:.0f} s)')
        print('\n'.join(lines), flush=True)
        if args.markdown:
            with args.markdown.open('a') as out:
                out.write('\n' + '\n'.join(lines) + '\n')
    if allocated:
        lines = allocation_lines(allocated)
        lines.append(f'\n(the native runs took {allocs_time:.0f} s)')
        print('\n'.join(lines), flush=True)
        if args.markdown:
            with args.markdown.open('a') as out:
                out.write('\n' + '\n'.join(lines) + '\n')
    found = {}
    if FUNCTIONS:
        explained = by_function(rows, {scene[0]: scene for scene in SCENES}, base, found=found)
        if args.markdown and explained:
            with args.markdown.open('a') as out:
                out.write('\n'.join(explained) + '\n')
    if LAYOUT and found:
        started = time.monotonic()
        told = layout_rows(rows, found, {scene[0]: scene for scene in SCENES}, base)
        if told:
            lines = layout_lines(told)
            lines.append(f'\n(it took {time.monotonic() - started:.0f} s)')
            print('\n'.join(lines), flush=True)
            if args.markdown:
                with args.markdown.open('a') as out:
                    out.write('\n' + '\n'.join(lines) + '\n')
    if failed:
        sys.exit(verdict)


if __name__ == '__main__':
    main()
