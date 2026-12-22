#!/usr/bin/env python3
"""Regenerate overlay/engine/icon_sets_p08.luau: a curated, offline Lucide set,
compactly encoded (the lane's size budget).

the reference editor draws `lucide` icons from a web font. Design Lab has no network grant, so
lane 08 ships the most used Lucide icons as path data instead (ISC licence,
kept in the module header). Names match the format's `iconFontName`, so a file format
document's `lucide:<name>` icons draw offline.

    python3 -B design-lab/parity/gen_p08_icons.py [--lucide DIR]

DIR is an unpacked lucide-static package (icon-nodes.json, tags.json,
package.json). Not imported by the parity loader (the name has no pNN_ prefix).
"""
import argparse
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
OUT = HERE / "overlay/engine/icon_sets_p08.luau"
DEFAULT = Path.home() / "Documents/dev/reins-designs/vendor/lucide/package"

# The icons kept, by use in product UI. Missing names are skipped (renames
# between Lucide versions), and reported.
NAMES = """
activity airplay alarm-clock album align-center align-justify align-left align-right anchor aperture archive
arrow-down arrow-down-left arrow-down-right arrow-left arrow-right arrow-up arrow-up-left arrow-up-right
arrow-big-up arrow-down-up arrow-left-right at-sign award badge badge-check ban banknote bar-chart bar-chart-2
battery bell bell-off bike bluetooth bold book book-open bookmark bot box briefcase brush bug building
calculator calendar calendar-days camera car cart chart-bar chart-line chart-pie check check-check
chevron-down chevron-left chevron-right chevron-up chevrons-down chevrons-left chevrons-right chevrons-up
circle circle-alert circle-check circle-dot circle-help circle-plus circle-x clipboard clipboard-check clock
cloud cloud-download cloud-upload code code-xml coffee cog columns-2 command compass contact copy credit-card
crop crown cpu database delete diamond dice-5 disc dollar-sign download droplet ear edit ellipsis
ellipsis-vertical equal external-link eye eye-off facebook feather figma file file-check file-code file-image
file-plus file-text files film filter flag flame flask-conical folder folder-open folder-plus footprints
frame gamepad-2 gauge gift git-branch git-commit-horizontal git-fork git-merge git-pull-request github
glasses globe graduation-cap grid-2x2 grid-3x3 grip grip-vertical hammer hand hard-drive hash headphones
heart heart-handshake help-circle history home hourglass house image images inbox info instagram italic key
keyboard lamp landmark languages laptop layers layout layout-dashboard layout-grid layout-list leaf library
life-buoy lightbulb link link-2 linkedin list list-checks list-filter list-ordered list-todo loader
loader-circle lock lock-open log-in log-out mail mail-open map map-pin maximize maximize-2 megaphone menu
message-circle message-square mic mic-off minimize minimize-2 minus monitor moon more-horizontal
more-vertical mountain mouse-pointer mouse-pointer-2 move music navigation network newspaper package
package-check paintbrush palette panel-left panel-right paperclip pause pen pen-tool pencil percent phone
phone-call pie-chart pin pizza plane play plug plus pointer power printer puzzle qr-code quote radio
receipt redo refresh-ccw refresh-cw repeat reply rocket rotate-ccw rotate-cw rss ruler save scale scan
scissors screen-share search send server settings settings-2 share share-2 shield shield-check shirt
shopping-bag shopping-cart shuffle sidebar signal skip-back skip-forward slack sliders sliders-horizontal
smartphone smile sparkle sparkles speaker square square-check square-file_fields star star-half sticky-note store
sun sunrise sunset table tablet tag tags target terminal text thermometer thumbs-down thumbs-up ticket timer
toggle-left toggle-right trash trash-2 tree-pine trending-down trending-up triangle triangle-alert trophy
truck tv twitter type umbrella underline undo unlink upload user user-check user-minus user-plus user-round
users video volume volume-1 volume-2 volume-x wallet wand wand-sparkles watch waves wifi wifi-off wind
wrench x x-circle youtube zap zoom-in zoom-out
house trash circle-question-mark funnel chart-column face-slightly-smiling waves-horizontal disc-album
panels-top-left
""".split()

# More, in order, while the file stays under MAX_BYTES (the lane's budget).
EXTRA = """
arrow-big-down arrow-big-left arrow-big-right arrow-down-to-line arrow-up-from-line arrow-right-left arrow-up-down
arrow-down-wide-narrow arrow-up-narrow-wide arrow-left-to-line arrow-right-to-line corner-down-left corner-down-right
corner-up-left corner-up-right move-diagonal move-horizontal move-vertical expand shrink circle-arrow-down
circle-arrow-left circle-arrow-right circle-arrow-up circle-check-big circle-dashed circle-minus circle-pause
circle-play circle-stop circle-user circle-dollar-sign square-plus square-x square-dashed bell-ring bookmark-plus
bookmark-check calendar-check calendar-clock calendar-plus calendar-range calendar-x camera-off clipboard-copy
clipboard-list clipboard-paste copy-check eye-closed file-archive file-audio file-down file-json file-lock
file-minus file-search file-spreadsheet file-up file-video file-x folder-closed folder-tree folders image-plus
image-off import key-round lock-keyhole mail-check mail-plus mails message-circle-more message-square-text
messages-square phone-incoming phone-missed phone-off search-check search-x send-horizontal server-cog
shield-alert shield-off shield-x user-cog user-file_fields user-round-check user-search user-x users-round
heading heading-1 heading-2 heading-3 strikethrough subscript superscript pilcrow text-cursor text-quote
text-search whole-word wrap-text remove-formatting spell-check case-sensitive ligature indent-decrease
indent-increase list-collapse list-end list-minus list-plus list-restart list-start list-tree list-x
layers-2 layout-panel-left layout-template panel-bottom panel-top panels-left-bottom rows-2 rows-3 table-2
table-properties gallery-horizontal gallery-vertical kanban sheet separator-horizontal flip-horizontal
flip-vertical fold-horizontal lasso pipette eraser highlighter paint-bucket paintbrush-vertical spray-can
swatch-book shapes pentagon octagon squircle rectangle-horizontal rectangle-vertical spline vector
drafting-compass ruler-dimension-line scale-3d rotate-3d blend group ungroup merge split replace slash
chart-area chart-candlestick chart-gantt chart-network chart-no-axes-column chart-scatter chart-spline
trending-up-down sigma variable regex binary omega infinity asterisk tally-5 workflow route milestone
git-compare gitlab dribbble presentation projector monitor-smartphone tablet-smartphone laptop-minimal
pc-case memory-stick usb cable router satellite radar podcast audio-lines captions cast picture-in-picture
fast-forward rewind repeat-2 redo-2 undo-2 reply-all music-2 list-music list-video clapperboard
video-off mic-vocal vibrate voicemail touchpad mouse keyboard-music joystick
battery-charging battery-full battery-low plug-zap unplug fingerprint scan-face scan-line scan-text
id-card badge-alert badge-info badge-percent ticket-check receipt-text piggy-bank hand-coins wallet-cards
euro vault landmark store shopping-basket package-open package-plus forklift warehouse factory truck
map-pinned locate locate-fixed earth navigation-2 plane-landing plane-takeoff train-front tram-front bus
car-front ship sailboat bike rocket fuel traffic-cone
cloud-rain cloud-snow cloud-sun cloud-lightning cloudy snowflake rainbow tornado sun-moon moon-star
mountain-snow sprout flower clover trees tree-deciduous wheat leaf
heart-pulse heart-crack stethoscope pill syringe hospital microscope dna brain bone accessibility
person-standing baby smile-plus angry annoyed meh party-popper gift cake cookie croissant pizza coffee
cup-soda wine beer martini utensils utensils-crossed chef-hat soup salad sandwich ice-cream-cone apple
cherry grape banana carrot egg milk fish
cat dog bird rat turtle snail paw-print bug-off worm
home-plus school university church castle tent hotel door-open door-closed bed sofa lamp-desk bath
shower-head toilet washing-machine fan heater air-vent
hammer wrench drill axe shovel hard-hat tool-case magnet atom beaker flask-round telescope orbit
gem crown medal ribbon trophy goal target dice-1 dice-6 puzzle toy-brick gamepad volleyball dumbbell
swords sword shield bomb skull ghost venetian-mask drama theater
stamp sticker scroll notebook notebook-file_fields book-marked book-text library-big newspaper signature
""".split()
MAX_BYTES = 84_000

TAGS_PER_ICON = 3

# Names design files (lucide 0.5xx) still use, drawn by their current icon.
ALIASES = {
    "home": "house", "trash-2": "trash", "more-horizontal": "ellipsis", "more-vertical": "ellipsis-vertical",
    "help-circle": "circle-question-mark", "circle-help": "circle-question-mark", "x-circle": "circle-x",
    "edit": "square-pen", "filter": "funnel", "sidebar": "panel-left", "bar-chart": "chart-column",
    "bar-chart-2": "chart-column", "pie-chart": "chart-pie", "smile": "face-slightly-smiling",
    "waves": "waves-horizontal", "album": "disc-album", "layout": "panels-top-left",
}


def attrs(a):
    return "".join(f' {k}="{v}"' for k, v in a.items() if k != "key")


# Compact elements, decoded by engine/icon_catalog_p08.luau back to the same
# markup: a path is "p" + d, common shapes a letter and their numbers in a
# fixed attribute order, anything else its markup as is. ";" between them.
SHAPES = {
    ("circle", ("cx", "cy", "r")): "c",
    ("rect", ("width", "height", "x", "y", "rx")): "r",
    ("rect", ("x", "y", "width", "height", "rx")): "R",
    ("line", ("x1", "x2", "y1", "y2")): "l",
    ("ellipse", ("cx", "cy", "rx", "ry")): "e",
}


def element(tag, a):
    keys = tuple(k for k in a if k != "key")
    if tag == "path" and keys == ("d",):
        return "p" + a["d"]
    code = SHAPES.get((tag, keys))
    if code:
        return code + " ".join(str(a[k]) for k in keys)
    return f"<{tag}{attrs(a)}/>"


def markup(tag, a):
    return f"<{tag}{attrs(a)}/>"


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--lucide", type=Path, default=DEFAULT)
    args = p.parse_args()
    nodes = json.loads((args.lucide / "icon-nodes.json").read_text())
    tags = json.loads((args.lucide / "tags.json").read_text())
    version = json.loads((args.lucide / "package.json").read_text())["version"]
    kept, missing = [], []
    for name in dict.fromkeys(NAMES + EXTRA):
        if name in nodes:
            kept.append(name)
        else:
            missing.append(name)
    rows, size, dropped = [], 0, []
    for name in kept:
        for tag, a in nodes[name]:
            enc = element(tag, a)
            assert ";" not in enc and "|" not in enc and "\n" not in enc and "]=]" not in enc, (name, enc)
        body = ";".join(element(tag, a) for tag, a in nodes[name])
        words = " ".join(t for t in tags.get(name, [])[:TAGS_PER_ICON] if " " not in t and "|" not in t)
        row = f"{name}|{words}|{body}"
        if name not in NAMES and size + len(row) + 1 > MAX_BYTES - 3000:
            dropped.append(name)
            continue
        rows.append(row)
        size += len(row) + 1
    kept = [r.split("|", 1)[0] for r in rows]
    aliases = {k: v for k, v in ALIASES.items() if v in kept and k not in kept}
    text = f"""--!strict
-- (design-lab p08) Offline Lucide icons for the icon tool and for the file format
-- documents that use `lucide:<name>`. Generated by parity/gen_p08_icons.py
-- from lucide-static {version} ({len(kept)} icons). Do not edit by hand.
-- Lucide is ISC licensed: Copyright (c) for portions of Lucide are held by
-- Cole Bemis 2013-2022 as part of Feather (MIT), all other copyright for
-- Lucide are held by Lucide Contributors 2022.
-- DATA: a line per icon, `name|search tags|elements` in a 24 x 24 view box;
-- engine/icon_catalog_p08.luau decodes the elements (see the generator).
return {{
VERSION = "{version}",
HEAD = [=[<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">]=],
DATA = [=[
{chr(10).join(rows)}
]=],
ALIASES = {{{",".join(f'["{k}"]="{v}"' for k, v in sorted(aliases.items()))}}},
}}
"""
    OUT.write_text(text)
    print(f"{OUT.relative_to(HERE)}: {len(kept)} icons, {len(text.encode())} bytes")
    assert len(text.encode()) <= MAX_BYTES, len(text.encode())
    if missing:
        print("skipped (not in this Lucide):", " ".join(missing))
    if dropped:
        print(f"left out for size: {len(dropped)}")


if __name__ == "__main__":
    main()
