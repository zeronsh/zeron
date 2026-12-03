# zgx: the atoms of a text with a composition in it

Zeron's interface is zgx (https://github.com/zeronsh/zgx), pinned by revision
in `apps/zgx/Cargo.toml`. This problem lives in zgx, not in Zeron:
`zgx-atom-preedit-spans.patch` is what zgx needs. It was made against the
pinned rev `b9e744dddf5f05affba571f0c69aa579c34e1e3a` and compiles there
(`cargo build -p zgx --offline --lib`).

## What it looks like

The execution log shows

```
something went wrong: end byte index 146 is not char boundary...
```

while a Chinese text is typed in the main window and a slash command is
started (`/`): the slash command's atoms (its name, its arguments) are laid
out over the draft, and the layout reads the draft at a byte offset that is
not on a character boundary.

## Why

zgx keeps the atoms' ranges over the *committed* text, but the text that
shows is the committed text with the input method's composition (`preedit`)
in it. The composition sits at the cursor, so every atom after it is at a
byte offset that belongs to the committed text but not to the shown one: the
layout slices the shown text at that offset, and a Chinese character (three
bytes) cut in two is the panic.

## The fix

The atom spans are made over the text that shows (`composed_text`: the
committed text with the composition in it, and where the composition sits),
and every atom's range is moved by the composition's length when it sits
after it (`shown_range`). The line cache's atom spans are then keyed by the
shown text's revision as well, so they are made again when the composition
moves.

## Landing it

1. A copy of zgx at the pinned rev:

   ```sh
   git clone https://github.com/zeronsh/zgx
   git -C zgx checkout b9e744dddf5f05affba571f0c69aa579c34e1e3a
   ```

2. The patch (from this repository's root):

   ```sh
   git -C zgx apply /path/to/zeron/docs/zgx-atom-preedit-spans.patch
   ```

3. Build and test zgx, then push a branch and open a pull request.

4. When zgx carries the fix, bump the revision: every `zgx*` and `winit`
   dependency in `apps/zgx/Cargo.toml` moves together (they share one rev),
   and `Cargo.lock` is updated with it.

Until then a Chinese text with a composition in it can still panic the
layout on macOS.
