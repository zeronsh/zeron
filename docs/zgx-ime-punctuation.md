# zgx: a punctuation the input method transformed

Zeron's interface is zgx (https://github.com/zeronsh/zgx), pinned by revision
in `apps/zgx/Cargo.toml`. This problem lives in the winit it vendors, not in
Zeron: `zgx-ime-punctuation.patch` is what zgx needs. It was made against the
pinned rev `b9e744dddf5f05affba571f0c69aa579c34e1e3a` and compiles there
(`cargo build -p winit --offline`).

## What it looks like

In the main composer, typing a Chinese comma 「，」 or an enumeration comma
「、」 with the input method on puts an ASCII `,` or `/` in the draft.

## Why

The input method did the right thing: the key it saw was `,` or `/`, and it
committed the punctuation that means the same in Chinese. The app threw that
commit away and took the raw key instead.

winit's macOS `insertText:` only commits when the view has marked text:

```rust
// Commit only if we have marked text.
if unsafe { self.hasMarkedText() } && self.is_ime_enabled() && !is_control {
```

A punctuation commit comes with no marked text at all — the input method
composed nothing, it only transformed the key — so the commit was dropped
here and the key event (`event.rs` / `keyboard_input.rs`) reached the
application as the ASCII `,` or `/`.

## The fix

winit keeps the characters of the key being handled (`key_characters`, set
where the key event is turned into its characters). If the input method
commits something *other* than the key's own characters, the commit is the
input method's answer to the key, and it is committed: the commit is accepted
with or without marked text.

## Landing it

1. A copy of zgx at the pinned rev:

   ```sh
   git clone https://github.com/zeronsh/zgx
   git -C zgx checkout b9e744dddf5f05affba571f0c69aa579c34e1e3a
   ```

2. The patch (from this repository's root):

   ```sh
   git -C zgx apply /path/to/zeron/docs/zgx-ime-punctuation.patch
   ```

3. Build and test zgx, then push a branch and open a pull request.

4. When zgx carries the fix, bump the revision: every `zgx*` and `winit`
   dependency in `apps/zgx/Cargo.toml` moves together (they share one rev),
   and `Cargo.lock` is updated with it.

Until then the punctuation still comes out as ASCII on macOS.
