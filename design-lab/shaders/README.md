# design-lab/shaders: offline shader renderer

`render.cjs` is a command-line tool that renders still previews (PNG) and short looping GIFs of the shaders in
the local **shader gallery** HTML file. It runs headless Chromium through Playwright and calls the gallery's
own WebGL code (`select`, `controls`, `draw`, `shape`, `sample`, `resize`). That way every gallery fix (Gasfire
edge envelope, heated-shapes seam smoothing, stroke centerline falloff, SDF regularization, shape mask
antialiasing) applies to the output exactly as it does in the gallery.

The gallery is a runtime input. Nothing from it is copied into this repository. By default the tool reads
`~/Documents/dev/design-assets/shader-gallery.html`; you can point it elsewhere with `--gallery PATH` or `$DESIGN_LAB_GALLERY`.
The tool never modifies that file.

## Usage

```bash
# Every shader -> DIR/<id>.png (480x270) + DIR/index.json
node design-lab/shaders/render.cjs --all --out DIR

# One shader
node design-lab/shaders/render.cjs --id chrome --out DIR --width 960 --height 540 --time 2 \
  --uniforms '{"u_depth": 20, "u_tint": "#ffcc88"}' --text 'Zeron'
node design-lab/shaders/render.cjs --id duotone --out DIR --image photo.jpg
node design-lab/shaders/render.cjs --id aurora --out DIR --gif --duration 2 --fps 15
```

| option | meaning |
|---|---|
| `--all` / `--id ID` | every shader, or one gallery id (see `index.json`) |
| `--out DIR` | output directory, created if missing |
| `--width W --height H` | output size, 16..4096 (default 480x270) |
| `--time N` | shader time in seconds (default 0) |
| `--uniforms JSON` | object of `u_name` to value: a number, `"#rrggbb"`/`"#rrggbbaa"`, or an array of up to 4 numbers. Unknown names, renderer-owned uniforms (`u_resolution`, `u_time`, `u_mouse`, samplers) and wrong types are rejected |
| `--preset NAME\|INDEX` | a gallery preset; `0` is "Default settings" |
| `--text TEXT` | text for shape (`@sdf`) and `u_text` shaders (default `Aa`, max 64 chars) |
| `--shape type\|circle\|rounded-tile` | the gallery's shape source (default `type`) |
| `--image PATH` | local PNG/JPEG/GIF/WebP/BMP as the image input (replaces the "Dusk" sample) |
| `--gif`, `--duration S`, `--fps N` | looping GIF instead of PNG (default 2 s at 15 fps). Still shaders produce one frame |
| `--fit cover\|contain` | how the gallery's 16:9 frame maps to other aspects: crop the center (default), or letterbox with transparent bars |
| `--supersample N` | source pixels per output pixel, 1..4 (default 2; never below the gallery's 2x quality) |
| `--max-bytes N` | PNGs above N bytes are re-encoded as 256-color indexed PNGs (default 350000 with `--all`) |
| `--gpu auto\|gl\|swiftshader` | WebGL backend. `auto` tries the GPU (ANGLE on EGL) and falls back to SwiftShader |
| `--chromium PATH` | browser binary (default `/usr/bin/chromium`, `$SHADER_CHROMIUM`, else Playwright's own) |

Playwright is loaded from `$SHADER_PLAYWRIGHT`, then `~/.npm/_npx/9833c18b2d85bc59/node_modules/playwright`, then
a regular `require('playwright')` / `require('playwright-core')`.

Exit codes: `0` success, `1` render failures (listed in the output), `2` bad arguments.

With `--id`, stdout gets one JSON object: `path`, the shader's metadata (below), renderer, and network log.

## Output

- `DIR/<id>.png`: RGBA when any pixel is transparent (shape shaders mask to the glyph), RGB otherwise.
  The pixels are identical to the gallery's own "Save PNG" (`canvas.toDataURL()`) at the same quality,
  area-downsampled in premultiplied space and un-premultiplied the way `toDataURL` does.
- `DIR/<id>.gif` with `--gif`: global 256-color palette, ordered dither, `NETSCAPE2.0` infinite loop. GIF has only
  1-bit transparency: pixels with alpha below 128 become transparent and all others are drawn opaque (soft edges
  turn hard). Frame times are `--time + k / fps`. Most shaders are not periodic, so the loop has a seam.
- `DIR/index.json` (`--all`):

```jsonc
{
  "version": 1, "gallery": { "file": "...", "bytes": 0, "sha256": "..." },
  "renderer": "ANGLE (...)", "gpu": "gl", "size": { "width": 480, "height": 270 },
  "galleryCount": 132, "count": 132, "rendered": 132,
  "failures": [ { "id": "...", "error": "..." } ],        // errors, blank output, over --max-bytes
  "warnings": [ { "id": "...", "warnings": ["..."] } ],   // faint or no-op previews (see below)
  "network": { "allowed": ["shader-gallery.html"], "blocked": [] },
  "shaders": {
    "<id>": {
      "file": "<id>.png", "title": "...", "kind": "Procedural|Image|Shape", "motion": true,
      "inputs": { "image": false, "text": true, "scene": false },
      "paths": ["out/editor/goodies/shader-library/assets/<id>.glsl", "..."],
      "presets": [ { "name": "Default settings", "values": {} }, { "name": "...", "values": { "u_x": 1 } } ],
      "uniforms": [
        { "name": "u_depth", "type": "float", "role": "value", "label": "Depth",
          "default": "32.0", "min": 0.1, "max": 80, "step": "any", "value": 32 },
        { "name": "u_tint", "type": "vec3", "role": "color", "label": "Tint", "value": [1, 0.8, 0.5] }
        // role: value | color | vector | resolution | time | mouse | texture:image|shape|sdf
      ],
      "render": { "time": 0, "preset": 0, "presetName": "Default settings", "supersample": 2,
                  "canvas": [1536, 864], "bytes": 0, "encoding": "png-rgb|png-rgba|png-indexed|gif",
                  "transparent": false, "coverage": 1, "contrast": 30.1, "maxAlpha": 255 }
    }
  }
}
```

`uniforms[].value` is the value used for this render (after the preset and `--uniforms`), so
`--id ID --preset P --time T` with the logged values reproduces a preview.

## How previews avoid blank frames (`--all`)

Each frame is measured for alpha coverage, luminance contrast and peak alpha. Image shaders are also compared
with their input picture. When the gallery's default settings give a blank, near-transparent or unchanged
frame, the tool tries later times (1, 2.5, 5, 10 s) and then the shader's other presets, and keeps the first
frame that shows something. If none does, it keeps the gallery default. The chosen `time` and `preset` are in
`render`.

What remains in `warnings` is gallery behavior, not a render error:
- `export-deband-overlay` is a noise layer with alpha of at most 14/255. It is meant to be composited.
- The `code-*` shaders need the format's code text map and glyph atlas, and `rounded-glass*` and
  `liquid-chrome-core-glow` need a separate content layer. The gallery binds its sample picture to those inputs,
  so in the gallery too they show the input (nearly) unchanged. Use `--image` with a transparent PNG to give
  them real content.

## Networking and safety

- Chromium runs headless with `WAYLAND_DISPLAY`/`DISPLAY` removed. No window is ever created.
- Every request except the gallery file's own `file://` URL is aborted and logged in `network.blocked`. That
  covers http(s), other `file://` paths, WebSockets and downloads. The browser context is also offline, DNS
  is mapped to nowhere (`--host-resolver-rules`), and service workers, background networking, component
  updates and extensions are disabled.
- Command-line values are validated in `lib/args.cjs` and reach the page only as JSON data. The page code that
  runs lives in `lib/page-driver.cjs` and is fixed. Ids must match a gallery id, uniforms must name real
  uniforms with typed values, and images must have a known image signature (max 64 MB).

## Backends

The default `gl` backend uses the machine's GPU through ANGLE/EGL (about 0.2 to 3 s per shader, about 75 s for
all 132). `swiftshader` is a CPU fallback and much slower (about 30 s for heavy shaders). Shaders that seed
patterns with `fract(sin(x) * 43758.5)` hashes (for example `glass-marbles`) depend on float precision, so
their layout differs between backends. The GPU output is the reference.

## Tests

```bash
node --test design-lab/shaders/tests/
```

`args` and `encoders` tests run anywhere. The `render` tests need the gallery file and Chromium and are skipped
when the gallery is missing or `SHADER_SKIP_BROWSER=1`. `SHADER_TEST_TMP` sets where they write scratch files
(default: the OS temp dir; they clean up).

## Files

- `render.cjs`: CLI, retry and measure logic, `index.json`
- `lib/args.cjs`: argument parsing and validation
- `lib/browser.cjs`: Playwright and Chromium discovery, headless launch, network lock-down
- `lib/page-driver.cjs`: the fixed functions evaluated inside the gallery page
- `lib/png.cjs`, `lib/gif.cjs`, `lib/quantize.cjs`: PNG, GIF and median-cut palette encoders (Node `zlib` only)
