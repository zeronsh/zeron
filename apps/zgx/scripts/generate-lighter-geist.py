#!/usr/bin/env python3
"""Build the lighter default faces from Vercel's Geist v1.7.2 variable TTFs.

Pass a directory with Geist[wght].ttf, Geist-Italic[wght].ttf and
GeistMono[wght].ttf from the release. Requires fontTools. The fonts keep
their original OFL notices (see ../fonts/Geist-OFL.txt).
"""

import argparse
import re
from pathlib import Path

from fontTools.ttLib import TTFont


WEIGHT_OFFSET = 50
FAMILY_NAMES = {
    "Geist": "Zeron Geist",
    "Geist Mono": "Zeron Geist Mono",
    "GeistMono": "ZeronGeistMono",
}


def build(source: Path, destination: Path) -> None:
    with TTFont(source, recalcTimestamp=False) as font:
        variation = font["fvar"]
        axis = next(axis for axis in variation.axes if axis.axisTag == "wght")
        # Normalized coordinates and the glyphs stay as shipped. A request
        # for 400 now reaches the outline that previously drew at 350.
        axis.minValue += WEIGHT_OFFSET
        axis.defaultValue += WEIGHT_OFFSET
        axis.maxValue += WEIGHT_OFFSET
        font["OS/2"].usWeightClass = int(axis.defaultValue)
        name_ids = {1, 3, 4, 6, 16, 18, 20, 21, 25}
        for instance in variation.instances:
            instance.coordinates["wght"] += WEIGHT_OFFSET
            name_ids.add(instance.postscriptNameID)

        if "STAT" in font:
            stat = font["STAT"].table
            weight_index = next(i for i, axis in enumerate(stat.DesignAxisRecord.Axis) if axis.AxisTag == "wght")
            for value in stat.AxisValueArray.AxisValue:
                if value.Format == 4:
                    for coordinate in value.AxisValueRecord:
                        if coordinate.AxisIndex == weight_index:
                            coordinate.Value += WEIGHT_OFFSET
                elif value.AxisIndex == weight_index:
                    for field in ("Value", "LinkedValue", "NominalValue", "RangeMinValue", "RangeMaxValue"):
                        if hasattr(value, field):
                            setattr(value, field, getattr(value, field) + WEIGHT_OFFSET)

        for name in font["name"].names:
            if name.nameID in name_ids:
                def rename(match: re.Match[str]) -> str:
                    if name.nameID in {3, 6, 25} or name.nameID >= 256:
                        return "Zeron" + match[0].replace(" ", "")
                    return FAMILY_NAMES[match[0]]

                renamed = re.sub(r"Geist(?: Mono|Mono)?", rename, name.toUnicode())
                name.string = renamed.encode(name.getEncoding())

        if "DSIG" in font:
            del font["DSIG"]
        font.save(destination)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    args = parser.parse_args()
    destination = Path(__file__).resolve().parents[1] / "ui" / "assets" / "fonts"
    destination.mkdir(parents=True, exist_ok=True)
    for basename in ("Geist", "Geist-Italic", "GeistMono"):
        build(args.source / f"{basename}[wght].ttf", destination / f"Zeron{basename}.ttf")


if __name__ == "__main__":
    main()
