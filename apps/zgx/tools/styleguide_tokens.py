#!/usr/bin/env python3
"""The styleguide's list of every theme token (ui/styleguide/token_names.luau).

  tools/styleguide_tokens.py           write it
  tools/styleguide_tokens.py --check   exit 1 when it is stale

A script can read a token's value (`ui.theme.get`) but not list the names,
so the Foundations pages walk this list: zgx's standard tokens and the app's
own (`ui.theme.tokens` in ds/tokens.luau), as `zgx types` writes them to
ui/.zgx/types.d.luau. Run `zgx types ui` first (it needs the pinned CLI).
The palette (`palette.<hue>.<step>`) has its own page and is left out.
"""

import pathlib
import re
import sys

UI = pathlib.Path(__file__).resolve().parent.parent / "ui"
TYPES = UI / ".zgx" / "types.d.luau"
OUT = UI / "styleguide" / "token_names.luau"


def names() -> list[str]:
    text = TYPES.read_text()
    standard = re.search(r"export type TokenName =(.*?)\n\S", text, re.S)
    own = re.search(r"\tget: \(name: TokenName \|(.*?)\| string\) -> any", text)
    if not standard or not own:
        sys.exit(f"{TYPES}: no TokenName or ui.theme.get list (zgx types ui first)")
    found = re.findall(r'"([^"]+)"', standard.group(1) + own.group(1))
    return sorted({n for n in found if n != "palette" and not n.startswith("palette.")})


def render(all_names: list[str]) -> str:
    lines = [
        "-- Every theme token's name, zgx's and the app's own (ds/tokens.luau):",
        "-- what the Foundations pages walk, a script having no way to list them.",
        "-- Written by tools/styleguide_tokens.py from `zgx types`: don't edit it.",
        "return {",
    ]
    lines += [f'\t"{n}",' for n in all_names]
    lines.append("}")
    return "\n".join(lines) + "\n"


def main() -> None:
    want = render(names())
    if "--check" in sys.argv[1:]:
        have = OUT.read_text() if OUT.exists() else ""
        if have != want:
            sys.exit(f"{OUT.relative_to(UI.parent)} is stale: run tools/styleguide_tokens.py")
        return
    OUT.write_text(want)
    print(f"wrote {OUT.relative_to(UI.parent)} ({want.count(chr(10)) - 5} tokens)")


if __name__ == "__main__":
    main()
