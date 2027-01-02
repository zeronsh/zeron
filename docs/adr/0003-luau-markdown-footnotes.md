# Parse desktop Markdown footnotes in Luau until `zgx` supports them

Desktop Markdown (`apps/zgx/ui/ds/markdown.luau`) parses via `ui.markdown(...)` from the pinned external `zgx-script` crate, which does not enable `pulldown_cmark`'s `ENABLE_FOOTNOTES` or return structured footnote blocks and references. Rather than blocking Zeron's desktop footnote rendering on an upstream `zgx` release and pin bump, Zeron parses standard GFM footnotes (`[^label]` / `[^label]: ...`) in its own Luau preprocessing layer around `ui.markdown` (following the same seam as `apps/zgx/ui/ds/math_source.luau` for LaTeX math) and tracks native parser and inline hover-preview support as an upstream `zgx-asks` entry.

Unlike strict GitHub Flavored Markdown, unreferenced footnote definitions (`[^label]: ...` with no matching `[^label]` in the document) remain visible as plain text instead of being silently hidden. Because Zeron's Markdown preview renders live-edited files, drafts, and translated documents where orphan or in-progress notes are common, silently dropping definitions would hide user content; matched reference/definition pairs still follow GFM rules (first definition wins, numbered by order of first reference, nested references supported with cycle protection).

## Consequences

- Footnotes ship immediately across all desktop Markdown surfaces (file preview, chat transcripts, and live-streaming replies) with a fast-path check so text without `[^` pays no parsing cost.
- Inline footnote markers render as `Geist` Unicode superscript digits (`¹`, `²`, …) with two-way jump scrolling rather than CSS baseline shifts or hover popovers until `zgx` adds span baseline/tooltip support.
- Once `zgx` lands native footnote parsing, Zeron can delete the Luau footnote extractor and keep the rendering and jump-navigation layer unchanged.
