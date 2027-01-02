# Ask: GFM footnotes in `ui.markdown` (plus span baseline shift / hover preview)

**Who needs it:** Zeron's desktop Markdown component (`apps/zgx/ui/ds/markdown.luau`), which powers Markdown file preview (`ds/file_viewer.luau`), chat transcripts (`ds/transcript.luau`), and PR/comment bodies.

**The problem:**

1. `ui.markdown(text)` (`crates/zgx-script/src/markdown/mod.rs`) enables `ENABLE_TABLES`, `ENABLE_STRIKETHROUGH`, and `ENABLE_TASKLISTS`, but not `pulldown_cmark::Options::ENABLE_FOOTNOTES`. `Event::FootnoteReference` is currently stubbed to push literal `[{name}]`, and `Tag::FootnoteDefinition` is not emitted as structured blocks. Footnote syntax (`[^1]` and `[^1]: ...`) therefore renders as raw text (or, for single-word orphan definitions like `[^draft]: TODO`, gets swallowed as a CommonMark link reference definition).
2. `ui.span` has no vertical baseline shift (`superscript`) property, so Zeron renders footnote markers as Unicode superscript digits (`¹`, `²`, …) pinned to `Geist` (since bundled serif fonts such as `InstrumentSerif` lack superscript glyphs).
3. `ui.span` supports `on_click` and `hover = { underline, color }`, but has no per-span tooltip or hover-card anchor (related to [inline-node](../inline-node/ASK.md)). Readers can click a marker to jump down to a footnote and back, but cannot preview a footnote on hover without losing their scroll position.

**The ask:**

1. Enable `ENABLE_FOOTNOTES` in `ui.markdown` (or via an option `{ footnotes = true }`), emitting:
   - a typed inline run field for footnote references (e.g. `{ x = "1", fn = { label = "note", n = 1, occ = 1 } }` or raw label + structured definition list),
   - structured footnote definition blocks (`{ t = "footnote", label = …, blocks = { … } }`),
   - incremental/streaming cache invalidation (`Incremental`) when a footnote definition arrives later in a stream and promotes an earlier reference.
2. *(Nice to have)* A `baseline_shift` / `superscript` style option on `ui.span` so footnote numbers work identically in any prose font.
3. *(Nice to have, related to `inline-node`)* Per-span `tooltip` / hover-card support on `ui.span` so hovering a footnote marker can preview the footnote body inline.

**Meanwhile (Zeron):** `ds/footnote_source.luau` + `ds/markdown_find.luau` preprocess standard GFM footnotes around `ui.markdown` (matching `ds/math_source.luau`), keeping unreferenced definitions visible as plain text (ADR `docs/adr/0003-luau-markdown-footnotes.md`), and `ds/markdown.luau` renders `Geist` Unicode superscript markers with two-way jump scrolling and a brief reveal flash. Once `ui.markdown` emits footnotes natively, Zeron can delete `ds/footnote_source.luau` while keeping the renderer and navigation layer.
