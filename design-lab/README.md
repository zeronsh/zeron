# Design Lab for Zeron

An experimental canvas in the Zeron panel. The branch merges [zeronsh/zeron#1392](https://github.com/zeronsh/zeron/pull/1392) at `7da752b95` with upstream main `6bf020697`. The builder starts with [Vu's Zeron Design](https://github.com/hoangvu12/zeron-design/tree/dfd8ab06325f1c3d3d519c20000ceb9eaf103eb4) and adds the library, file converters, local renderer, generation and review tools. Thanks to Vu for the canvas, layout engine, agent API and prototype player.

## Start the prepared Linux checkout

From the repository root, run

```sh
python3 design-lab/run.py
```

Use **Review → Allow** for Design Lab in the new window. You can also find it in **Settings → Plugins**. The local combination has its own ID and no upstream signature. Check the requested permissions before allowing it. It has no plugin network grant.

The launcher uses `~/.local/share/zeron-design-lab` for its own workspace, a local IPC port, a loopback-only edge URL and disabled Zeron error reporting. It leaves the usual Zeron profile alone. Close the lab before refreshing it with `python3 design-lab/run.py --refresh`. Use `--check` to inspect its configuration without launching anything. Keep the terminal open while using the app. An explicit refresh backs up the previous plugin, revokes its old unsigned approval and asks you to review it again. It preserves Design Lab storage and other plugin decisions. Avoid the uninstall action, which erases plugin storage.

## Try the editor

1. Choose **Designs → Library → Shaders → Aurora**. Open the example scenes as editable frames, choose **Use live fill**, or render a PNG or looping GIF. Live fills take an optional text mask and JSON uniforms. The time field applies to exports. Live fills and GIFs loop when the board opens. The triangle starts a separate prototype player. Pause freezes live fills. The multiplier cycles through 1×, 2×, 4×, 8× and 0.5×.
2. Open **Kits** and try a design system. Edit its layers, variables, components and variants in the canvas. **Objects** creates editable copies of 13 procedural examples. **Styles** contains style briefs and reference images. **Guides** searches local skills and supporting documents.
3. Select a layer and press **Ctrl+P**. Search for a shader by name or choose **Fill from local image**. Try **Open in second window** to work on the same document alongside the panel.
4. **Open design file…** accepts design files, scene arrays in `design file JSON`, SVG, `.zdesign`, `.zreview` and HTML artifacts.
5. For asynchronous review choose **Save review copy**. The reviewer opens the file, pins comments and saves a new review copy. In your original document use **Merge review comments**. This imports feedback without replacing your edits. Share the file yourself. It can contain design content, linked images and discussions.

## Open and export a design project

Type `/zdesign` in the Lab composer and select **Open a design file in Design Lab**. This opens the local picker without sending a prompt. If an agent already has a command called `zdesign`, choose `/zeron:zdesign`.

Agents can call `design_import_file` without arguments for the picker or supply the JSON string as `text` with an optional `name`. On `pending`, repeat the call with just the returned `ticket` until `imported` or `cancelled`. Use the returned `did` for edits. For files already accessible to a Lab agent, the bundled CLI accepts `zeron plugin design-import FILE [--name NAME]`. It reads companions locally on Linux and uses the agent’s `ZERON_CHAT_ID` to open the result in its chat. The plugin itself has no arbitrary path access.

Alternatively, select **Designs → Open design file…** and choose the document. This creates an editable local copy. Keep the original next to its asset folders. The Linux Lab picker reads only referenced files directly in `images/` (PNG, JPEG, WebP, GIF), `shaders/` (GLSL) and `scripts/` (JS). It skips symlinks and remote resources. The automatic lookup handles up to 512 references and 32 MiB of companions per document, with 15 MiB per image and 1 MiB per text file. A missing image can be linked separately. Rebuild the Lab host with `design-lab/setup.sh` when upgrading from a checkout without this picker.

The two buttons beside the design name save copies. **design file** saves the document alone and keeps relative links. Choose **.zip** to include the available assets, particularly after adding local images or library shaders. Extract the ZIP first and open the enclosed `design file` in the file format or Design Lab. The ordinary ZIP importer expects HTML. Both export actions also appear in **Ctrl+P**.

An unedited version 2.x document opened as a `design file` keeps its original bytes. After edits the converter rebuilds the document from the layer tree and retained the file format metadata. Pages share one canvas. Check warnings before replacing an original. Linked component libraries, embedded browsers and arbitrary scripts remain inactive. The Lab previews recognized circle text, contours, dot fields and price perforations using local drawing routines. It uses known library effects for shader previews and keeps imported source files for project export. Fonts and effects can look different in the two editors.

## Canvas GPU playback

The native compiler and WebGL worker share a [noise pass](shaders/lib/noise.cjs). It computes shared corners of interpolated noise cells with integer coordinates so neighboring cells sample the same value, including at negative positions. This can change the appearance of a seeded pattern slightly. Pixel grids, independent grain and palette lookups keep their original sampling.

After assembly, `python3 design-lab/tests/noise_gpu_test.py` checks continuity across cell boundaries on available Vulkan devices. This optional test needs the Python `wgpu` package and local assets. Set `DESIGN_LAB_ASSETS` if they live outside `~/Documents/dev/design-assets`.

Assembly uses the small Rust helper under `gpu/` to translate supported local GLSL to WGSL with Naga. Only the local library supplies shader source. The renderer validates each program before use. The board separates static canvas segments at supported paints, then lets ZGX animate each native paint on the window's frame clock. The local WebGL worker prepares text distance fields once per mask. Native shape shaders reconstruct the outline at the current zoom independently of the bevel. The worker packs extra precision near the rim and labels that encoding so older workers can still supply linear masks. Restart the worker with the plugin to get the sharper outlines. The gallery font, clipping, gradients and screen-space sampling can differ from the WebGL previews. Native image filters use the layer's aspect ratio and size in document points. Frost, Smoke, Smoosh and Noise Strings take their reference colour once from the underlying scene, even if the camera crops that corner. Refraction still samples the visible compositor image, with samples clamped just inside its edges. Place a single live filter over editable content. Stacking a baked screenshot under the filter can give text a second, misaligned outline. A local GIF can run as a native image at normal speed.

On Linux Wayland the Lab host follows compositor callbacks with a 120 fps ceiling per window. It reads the output rate after the surface enters a monitor and follows monitor changes without requiring a resize. Early callbacks wait for the next 8.33 ms slot while input continues. During active animation on 120 Hz or faster outputs, each real callback can cover one late callback. An overrun consumes its slot. Window layout warnings coalesce for up to 125 ms while the interactive inspector stays immediate. Tiled canvases share one 1 ms wait for edited tiles per frame. Workers pass premultiplied pixels directly to the upload path. Missed slots, lower display rates and unsupported effects can reduce the visible rate. This ceiling applies to the standalone Lab build, including other tabs in its window. Zoom previews shrink under cache pressure, and template checks reuse parsed declarations while the UI source stays identical.

Boards with more than six screens open with up to two full screens and a lightweight overview. The overview uses explicit dimensions and solid fills for up to 512 screens. It never enters the document, selection, or export. Auto-sized screens appear when laid out. The window requests visible screens first and revisits priorities after each page. Live effects start after the layout pages arrive.

Pictures load on demand in the viewport and a 192-point margin. Three dots mark a pending picture. An amber exclamation mark indicates a missing or failed image. The window shares requests across panes, retries failed reads twice and runs up to three reads and decodes at a time, including at most one large picture (512 KiB or more with a size-bearing key). Exports can request offscreen images. The loader prioritizes visible images when several decodes finish together. It reduces the pixel budget after missed frames, increases it after full frames arrive on time, and holds speculative uploads while the camera moves.

The interactive window lays out up to four screens at a time for paginated scene requests. Large drawings start on tile workers. The shared cache for converted pixels is limited to 64 MiB and 256 images. On boards over 1,600 nodes, loading an image only invalidates the affected drawing items. Moving an ordinary screen leaves the other screens' labels and shader layers in place.

Coarse wheel steps share one cursor-anchored animation. Wheel zoom and timeline playback use the window’s one-shot `ui.next_frame` callback. Older hosts and virtual test clocks use timers. Rapid reversals change the destination immediately. Pinch gestures, small deltas from rest and reduced motion remain direct. Frame titles use screen-space glyphs at 12 points with cached widths and stepped truncation. The editor hides names where adjacent frames would collide.

On Linux, the interactive board draws supported content into a retained GPU surface per canvas pass. The renderer walks an ordered spatial index, batches visible shapes, and draws rectangles, rounded corners, ellipses, common strokes, two-stop linear gradients and images at the current camera scale. A 2048 × 2048 atlas holds reusable glyph and path masks. Glyphs keep their document layout across zoom levels. The GPU filters small glyphs over a wider area at overview scales. Image-only updates can reuse text measurements and unchanged path masks. Streamed shader frames up to 960 × 540 decode in the background before reaching the canvas.

Unsupported clips, oversize masks, very dense views, pending images and memory pressure can send a whole canvas pass through the tiled renderer. The direct path caps retained surfaces at 96 MiB. It handles boards with retained parts and medium-sized viewed canvases such as Play cards. Small controls, full-screen Play backdrops and freeform clips keep their existing renderers. The CPU renderer can share one rounded text mask across consecutive labels in a single paint. Synchronous export and offscreen capture keep the reference drawing path. Set `DESIGN_LAB_DIRECT=0` before starting the Lab to compare the tiled path. `DESIGN_LAB_BOARD_TRACE=1` logs camera scale, draw counts, fallback decisions and slow canvas paints locally. Leave tracing off for timing runs.

Both paths index drawing commands and text in paint order. The tile cache uses a common world grid at powers of two while zooming. A small reversal keeps the previous level and its queued work. Type, edges and the zoom pivot get priority. During rapid zoom-in one job can target the predicted pivot. During rapid zoom-out two jobs can target the coarser view. The GPU can average four cached children to make a temporary parent tile while the exact raster is pending. Set `ZGX_GPU_PARENTS=0` to disable this step. Exact rendering starts after 32–90 ms at a stable zoom, depending on gesture speed.

Panning favors the leading edge. Asset loading estimates 350 ms of travel from the viewport edges, capped at one viewport, and leaves one of three slots free for visible work. When a complete preview is available, the renderer stages uploads and swaps in the new tiles together.

Play shares one hit test across pointer reactions, links and the cursor. It checks again after a reaction that can change the scene. Spare screens stay mounted at zero opacity until promoted. A separate cache can retain up to 96 MiB of completed GPU textures for viewed canvases such as Play screens. It requires equal drawing commands, text, camera, viewport, device scale and font version. Scaled previews and reduced-resolution images are excluded. Fullscreen Play hides the editor paint stack and pauses its streamed fill requests. Uploaded canvases keep a small CPU descriptor while the GPU owns the texture. Large axis-aligned images reuse sample positions across rows and columns. In Play the texture budget follows the window size across nested render targets. The GPU image store can use 96–192 MiB of extra space on demand. Temporary low-resolution canvas textures recover when memory frees up. Smart transitions draw at device resolution up to four million pixels or 4096 pixels on either axis.

To measure visible updates, open the Lab on your own private scale-1 agent display. Set its mode with `agent-display sway "$id" 'output HEADLESS-1 mode --custom 1920x1080@120Hz'`. Frame a continuously animated shader and keep the camera still. Run `design-lab/tests/frame_probe.sh "$id" X Y WIDTH EVEN_HEIGHT` over a region where both halves animate. The probe needs a C compiler, Wayland client headers, wayland-scanner and Cargo's cached wayland-protocols-wlr crate. It compares adjacent pixel buffers for 20 seconds without saving them. Check the measured sample rate since virtual display periods can round to whole milliseconds. A split update means only one half changed. The probe reports median, 95th and 99th percentile gaps between visible changes. Pauses affect those numbers. Pause playback and repeat to check for unrelated motion.

For local profiling, set `DESIGN_LAB_FRAME_TRACE=1` when starting the Lab. Each `lab-frame` line on stderr contains three durations in microseconds, in order of time since the previous present, time from the redraw grant to present, and lateness relative to the scheduled slot. The last value resets when a whole slot is missed. Use the pixel probe to check visible cadence separately.

The first eight native paint slots accept all supported effects. Up to sixteen more slots are available for procedural shaders. The timeline schedules poses against a 120 Hz clock and skips missed ticks. It leaves out tracks inside clipped screens far from the viewport. Up to 24 independent groups can move, scale, rotate and fade their contents, including native shader fills, without regenerating the drawing commands on each tick. Uniform rounded clips stay on the GPU. Nested tracks, transformed ancestors, complex masks and too many visible groups fall back to the editor's original pose renderer. The compositor fades a group as a whole, so overlapping shapes can blend differently during a fade.

Drag previews that cross native passes, unsupported samplers and overflow effects use the streamed playback path. For static layouts the worker checks the bounds of each use of a fill, so a tall page can keep offscreen effects idle. Streamed animations under eight display points on both axes keep their poster or last frame until zoomed in. GPU animations keep playing. On mixed boards of up to 1,600 nodes, static passes also ignore streamed frame updates. The worker targets 60 fps for a single effect or 30 per effect for several. Actual rates depend on scene, display and GPU. Shader screenshots, exports and prototype playback still use the existing poster or export path. Legacy Chrome Pro silver crops reconstruct a mask from the parent frame name without modifying saved media.

## Import an HTML artifact

Use **Designs → Open** with standalone HTML or a ZIP containing an index.html and local assets. A single HTML file needs embedded assets. For a ZIP, relative paths work inside the archive. The local worker needs sandboxed Chromium, Playwright and Python 3. It renders a 1440 px viewport offline, with scripts and remote requests disabled. It accepts up to 8 MiB of input, 512 ZIP entries, 24 MiB of unpacked static files and a page up to 8192 px tall.

The **Editable layout** screen contains positioned text, rectangles and pictures. The **HTML reference** screen keeps a static rendering for comparison. CSS layout, transforms, effects and fonts can differ. Up to 40 inline images or SVG regions are captured as pixels. Open a standalone SVG separately for native vector layers. Keep the source export for code, interactions and data. Script-only apps require an HTML snapshot rendered by their trusted host. External services, React state and Claude integrations are outside the static import.

## Working beside an agent

- Open the right panel and choose **Designs** or the palette icon to work beside an existing chat. The expand button hides the gallery or chat. Restore it with the same button. Hold the mouse wheel and drag to pan.
- Select layers and type in the field below the board. **Add to chat** inserts the board ID, selection and request in that chat. From the standalone gallery, **Open in chat** opens New Chat with the draft and board. Check the draft, pick your model and send in Zeron. A chat elsewhere does not automatically receive your board.
- Press **C** or choose the comment bubble. Hover to check the highlighted target. Click a control, Alt-click to target its inner layer, or drag a rectangle with the left button. Enter saves the pin with a snapshot of the target and selected layers. The numbers beside the chat action open the draft list. Remove a pin here to keep its thread without including it in the request.
- Right-click the comment bubble and toggle **Auto-send comments**. Only new pins go directly to the attached chat or, outside a chat, a dedicated design agent for this board. It uses New Chat’s local project and model settings. This can start paid model work. The toggle is off by default and scoped to the current board and destination for the app session. Click the Auto badge to turn it off. To retry a failed send, queue the saved comment manually.
- Select a layer and click **Motion timeline** at the top right. Choose Fade up, Pop, Slide in or Spin, or scrub and set individual keys for position, opacity, rotation and scale. Set duration, easing and loop, then press Play. Close the timeline to see the design at rest. Keys are saved separately in the local workspace and stay out of design exports and undo history. Agents can read and update them with `design_timeline` and a revision check.
- the reference editor imports retain path bounds, sizing fallbacks, text growth and themed aliases. Prompts and notes become editable cards. Embedded scripts and browser nodes have visual stand-ins. The importer never executes them.

## Fonts

The plugin reads installed families and fonts packaged at build time. To add Google Fonts, explicitly populate the local cache before assembly. This contacts Google for font files. No board, prompt or document is sent.

```sh
python3 -B design-lab/fonts/fetch.py --common
# Or request specific families and weights
python3 -B design-lab/fonts/fetch.py "Geist:400,600,800" "Geist Mono"
python3 -B design-lab/build.py
python3 design-lab/run.py --refresh
```

The default font budget is 10 MiB. Review the build summary for missing faces. Use `DESIGN_LAB_FONT_CACHE` to choose another cache. Font files remain local.

## Agents and images

First add a local project folder in **New chat** so the agent has a working directory. If you draft a request first, it will appear after you choose the folder. Ask an agent in the lab workspace to use `design_state`, then `design_guide` and `design_library`. A sample prompt is

> Make a web dashboard in a new Design Lab document. Read a typography guide and a style brief from the library. Start with two variants, use an Aurora shader for one chart, then inspect a screenshot and fix any overflow. Leave the variants on the canvas for review.

The tools include `design_execute` for transactional Luau edits, `design_svg` for original vector markup, `design_render` for looping shader fills (keep the entire fill, including the saved key, or explicitly request `still=true` or `gif=true` for export), and `design_media` for image bytes. Pass `expectedVersion` on edits to catch changes from other people or agents. Re-read the document if it changes. The service serializes writes. Separate chats can edit a shared document. This experiment does not provide a new multi-user sync server, remote cursors or simultaneous offline editing of the same file.

**Choosing and placing assets**

Call `design_state` with the board's `did`. Read `design.version` for the next edit, `generation.localImage` for local model availability and `generation.recent` for this chat's queued and completed work. The latter is an in-memory list without prompts. The agent checks its own chat for provider tools, including GPT Image.

Use images for subjects and artwork, editable SVG for custom marks, native layers for controls and diagrams, and shaders for materials. Queue related images as soon as their dimensions are known. For example, a `design_execute` snippet can create two target frames.

```luau
local hero = Insert({type="frame", width=1344, height=768})
local badge = Insert({type="frame", x=1408, width=128, height=128})
Generate(hero, "Editorial photograph of a pale mug on dark walnut in morning sunlight", "image")
Generate(badge, "Two curved steam lines over a mug, single-weight strokes", "svg")
```

Read each entry in `generationRequests`. A queued image runs locally and applies as an undoable fill when ready. Poll `design_generate` with its ticket to check completion. If the layer was removed, replaced, locked or repainted, inspect the conflict before using any returned fill. Unrelated layer edits can continue. A failed snippet schedules nothing. Jobs are held in memory for the current service session.

For `needs_agent`, the agent supplies the artwork. Call `design_svg` with `svg`, `did`, `target` (the frame ID) and `expectedVersion` to fit editable paths into a frame. With only SVG markup and an optional name it creates a new design. For a raster image use `design_media` with `base64`, `did`, `target` and `expectedVersion`. Omitting the target and version returns an attached fill for manual use. Read the latest version before each write, including after automatic fills.

**Designs → Library → Generate** shows local availability and offers chat drafts.

- **Run local model** uses an opt-in executable. Set `DESIGN_LAB_IMAGE_BIN` to an absolute, trusted wrapper path before starting the lab. It takes a JSON request with prompt, width, height and optional seed on standard input, and writes raw PNG to standard output. The optional [Diffusers wrapper](shaders/diffusers-local.py) needs local weights at `DESIGN_LAB_DIFFUSERS_MODEL` and its Python dependencies. There is no automatic model download. Agents can start `design_generate` and poll it with the returned ticket. The local worker also handles shaders with no image model installed.
- **Draft GPT Image request** and **Draft SVG request** open New Chat and append a message to its draft for review. GPT Image runs at the provider and requires the chosen agent to have that tool. The plugin does not access subscription credentials. Sending a chat to an external model uses that model's normal connection. For local files the bundled Lab CLI supports `zeron plugin design-image DID FILE` and returns a fill. Other Zeron installations may lack this command. Check `--help` and use the Lab profile. The command only reads the named file and sends its bytes over the current Zeron IPC connection.

## Rebuild

The repository contains integration code and tests. The assembled plugin, design files, local gallery, models, binaries and Vu checkout stay outside version control. You need the local assets folder and gallery listed below to rebuild this installation. No the file format runtime, account, telemetry client or license service is loaded.

- Linux, a working Zeron Rust/ZGX development toolchain, Git, Python 3.12+ with Pillow, Node.js, Chromium and Playwright. Set `SHADER_PLAYWRIGHT` to the installed Playwright module directory if needed. See [renderer options](shaders/README.md).
- `~/Documents/dev/design-assets` containing `out/data`, `out/editor/goodies`, `out/editor/images/styles`, `out/skills`, the skills folder and `styles`. Override with `--assets DIR`. Keep this input trusted. Only the 13 shipped scripts matching `scripts.sha256` run during assembly.
- `~/Documents/dev/design-assets/shader-gallery.html`, or set `DESIGN_LAB_GALLERY` to the existing trusted gallery. Its JS and GLSL run in the local renderer. The build renders the gallery once, then packs the previews with the source data. Shader effects needing extra inputs can look different from the file format. Check the warnings in the library and the renderer's `index.json`.

```sh
# Initial setup, including fetching Vu's public repository if missing
design-lab/setup.sh
# Or give setup.sh --vu /path/to/zeron-design for an existing local checkout
# Reassemble only, using build/vu and build/renders
python3 -B design-lab/build.py
python3 design-lab/run.py --refresh
```

Setup builds optimized binaries. A local Cargo path override under `build/` adds middle-button press and release to the pinned ZGX script host. The desktop overlay also lives under `build/`. Both are scoped to the lab.

The builder verifies the pinned Git object by extracting that commit, checks every integration anchor, removes the original signature and network permission, and rejects packages above the engine limits. It writes `design-lab/build/design-lab/`. The RPC layer keeps plugin approval and verified snapshots. You need the branch's engine, CLI and desktop host together.

## Tests

Run from the checkout root after assembly.

```sh
design-lab/tests/file_format/run.sh
luau design-lab/tests/review_test.luau
luau design-lab/tests/svg_test.luau
luau design-lab/tests/window_test.luau -a "$(cat design-lab/overlay/tab/dev.luau)"
python3 -B design-lab/search_index.py --selftest
python3 -B -m unittest discover -s design-lab/tests -p '*_test.py'
python3 -B design-lab/tests/motion_patch_test.py
luau design-lab/tests/pins_test.luau
luau design-lab/tests/feedback_test.luau -a "$(cat design-lab/overlay/tab/board.luau)"
luau design-lab/tests/animation_test.luau
luau design-lab/tests/pages_test.luau
luau design-lab/tests/streaming_test.luau
luau design-lab/tests/prefetch_test.luau
luau design-lab/tests/wheel_test.luau
luau design-lab/tests/project_marks_test.luau
luau design-lab/tests/stream_test.luau
python3 -B design-lab/tests/timeline_patch_test.py
python3 -B design-lab/tests/pin_storage_patch_test.py
python3 -B design-lab/tests/pins_patch_test.py
python3 -B -m unittest discover -s design-lab/tests -p '*_test.py'
luau design-lab/tests/speed_test.luau -a "$(cat design-lab/overlay/tab/speed.luau)"
python3 -B design-lab/tests/speed_bench.py --rounds 3
node --test design-lab/shaders/tests/*.test.cjs
cargo test -p zeron-engine --lib plugins::
DESIGN_LAB_PLUGIN="$PWD/design-lab/build/design-lab" cargo test -p zeron-engine --lib design_lab_tests -- --ignored --test-threads=1
```

On Linux, set `DESIGN_LAB_SAMPLE_PROJECT` to a local paged version 2.x project with a frame on the first page to include the untouched export, one-field edit and linked asset checks. Use `--include-ignored` in place of `--ignored` to run the picker isolation check too.

Engine fixtures create temporary profiles and keys. The image transport test uses a fixture in place of real model inference. Corpus tests check conversion and scene construction. They cannot establish visual parity for every imported document.
