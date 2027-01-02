# Transcript web links

Click an HTTP(S) link in an agent message to open and select a **new Browser tab** in that conversation. The right panel opens if necessary. Links in a subagent transcript belong to its containing conversation. A pending activation is discarded if the selected conversation has changed.

Right-click a link for **Open in Zeron**, **Open in external browser**, or **Copy link address**. The same menu includes **Open links in Zeron**, which controls normal click and Enter/Space activation and is enabled by default. The three explicit actions remain available regardless of that preference. Tab and Shift+Tab move through links and other controls when an input or completion menu does not consume the key. Enter or Space activates a focused link. Shift+F10 opens its action menu; arrows or Tab move through the actions, and Escape dismisses the menu.

A github.com pull request link follows **Open pull requests in** (Settings → General → Links) while Open links in Zeron is on: **Pull request view** opens Zeron's own view as a tab in the conversation's pane, **In-app browser** opens a new Browser tab, and **Default browser** opens the system browser. With Open links in Zeron off, it opens in the system browser like any other link. **Open in Zeron** opens the pull request view when that is the chosen destination, and a Browser tab otherwise.

Hover or keyboard focus shows the full destination, including when the Markdown label says something different. The compact tooltip fits the destination text up to 360 px, wraps long destinations, and scrolls within the window. Copy link address is available in the context menu. Opening that menu hides the tooltip and cancels pending hover disclosure until the menu closes. Inspecting a link makes no network requests. Scrolling the transcript, changing conversations, or removing a link dismisses its disclosure. So does a press anywhere else, which still reaches what was pressed, another link in the same message included.

Long web links are shortened with an ellipsis according to the actual available text width, including inside table cells. Navigation, destination disclosure, and Copy link address retain the complete URL. Text selection uses the original label: selecting an entire shortened URL copies the full URL, and selecting its visible prefix copies that prefix. Selecting across the ellipsis includes the omitted text. Labels, styles, and selection positions update when the window width or streaming content changes.

Only explicit HTTP(S) web addresses without embedded credentials, control characters, whitespace, backslashes, or malformed percent escapes can navigate. Rejected links never fall through to the OS opener. Workspace/file links keep their file-opening behavior. Markdown file previews also open web links in a new Browser tab belonging to the file's conversation, with the same explicit external/copy actions. File previews retain their local-file, anchor, and mail-link handling; their labels are not visually truncated.

macOS uses its integrated WebKit browser. Linux uses WebKitGTK and requires the [Linux browser runtime packages](reference/linux-browser.md). If that runtime is unavailable, the Browser tab displays an error; its external-browser button and the link's external action remain explicit alternatives. Platforms without an integrated implementation use the system browser for valid web links.

## Files and links on the phone (iOS, Android)

The phone's core uses the same `zeron_proto::links`; `LinkHit.kind` says what a
tapped link is and the app only dispatches: web ⇒ in-app browser (`mailto:` ⇒ the
system's mail app, on iOS and Android); a chat ⇒ opens that chat; a localhost link ⇒ the in-app
**preview screen**; a file, `sandbox:` or `zeron-file:` path ⇒ the read-only
**file viewer** (long-press: Copy path); anything else is not a link. `mailto:`
is the only target handed to the OS; nothing else ever is.

- **Localhost.** `localhost:<port>` is rewritten to the chat's machine's preview
  host and loaded in a webview of its own, whose traffic goes through the
  phone's own `127.0.0.1` HTTP CONNECT proxy and a direct P2P stream to that
  machine — no TURN, no relay, so a network that blocks P2P can't show it (the
  screen says so). See `docs/preview-networking.md` ("Phone viewer proxy", iOS)
  and `apps/android/README.md` ("Localhost previews").
- **Files.** The viewer reads through `CoreClient.pathsMetadata` / `readFile`
  (`ReadWorkspaceFile` inside the chat's folder, `ReadHostFile` outside), colours
  text with the core's highlighter and lands on the link's line, highlighting its
  range; a binary, too large or missing file says why. The core can also read a
  file's bytes (`CoreClient.readFileBytes`, `isImage` for a PNG, JPEG, GIF or
  WebP), when `readFile` says binary. **Both phone viewers draw a picture.**
  - **Android:** decoded to at most 3072 px on a side, pinch or double tap to
    zoom, drag to move; one named `.png`, `.jpg`, `.jpeg`, `.gif` or `.webp` is
    drawn up to 10 MiB, though text stops at 8 MiB; a file that is not a picture,
    or that the core can't read as bytes, still reads "No preview for this file".
  - **iOS:** one `readFileBytes` call per open, off the main thread, a spinner
    meanwhile; the picture is fitted to the screen with pinch-zoom, pan and
    double-tap, and a caption gives its size in pixels, type and bytes (a huge
    photo is decoded down to 4096 px). A binary that isn't a picture, an older
    computer (`Unsupported`), an unknown folder (`Other`) or bytes that don't
    decode still read "Binary file". A picture between 8 and 10 MiB, which the
    text read refuses as too large, is tried through the bytes call by its
    extension (png, jpg, jpeg, gif, webp); over 10 MiB it is "Too large".
  - An animated GIF or WebP shows its first frame.
- **Finding files.** The core has the resolver of the desktop
  (`CoreClient.resolveLinks`: as written, repeated head, the agent's `cd`
  folders, a search by name, a name in two places is `ambiguous`; no
  `remote_outside`, as every chat is on another machine). **The apps do not call
  it yet**: inline code and tool rows on the phone are not links, and a path
  is opened as written.

The client's `read_file_bytes` and the phone core's `readFileBytes` read a host file whole through `ReadHostFileChunk`.

### Known limits on the phone

- **The phone apps don't call `resolveLinks` yet** (the FFI is there): inline
  code and tool rows are not links on iOS or Android, and a path is opened as
  written.
- **Android has not been built here** (no SDK on this machine; the picture
  viewer is not built or run by this PR's checks either): its code is
  written to the same contract and untested on a device. The iOS preview
  screen and file viewer still need checking by hand on a device.
- **Not done:** TURN for phone previews.

Validation: `cargo test -p zeron-client -p zeron-mobile -p zeron-preview`.

## Reproducible validation

The fixture uses synthetic chat data, temporary app storage, and a local HTTP server. Its Markdown corpus includes short and long URLs, misleading labels, rejected destinations, Unicode, and tables:

- [Fixture Markdown](../crates/ui/examples/browser-fixture/transcript-links.md)
- [Native scenario](../crates/ui/examples/browser-fixture/transcript_links.rs)

```sh
cargo test -p zeron-ui
cargo build -p zeron
cargo build -p zeron-ui --example browser-fixture --features browser-fixture
ZERON_TRANSCRIPT_LINK_FIXTURE_ONLY=1 \
  BROWSER_FIXTURE_BINARY=target/debug/examples/browser-fixture \
  scripts/test-linux-browser.sh /tmp/zeron-transcript-links
```

If FFmpeg lacks `libx264`, add `BROWSER_FIXTURE_VIDEO_CODEC=mpeg4` to the runner environment.

The Linux runner exercises X11 and nested Wayland with native pointer input. It captures hover disclosure, focus disclosure over a live Browser, the context menu, and successful navigation; it also checks complete clipboard content, independent tabs, and native visibility after closing. Unit and rendered tests cover external routing without launching the system browser, stale sessions, rejected destinations, keyboard navigation, selection drags, Unicode, resizing, tables, and streaming offset maps.

On macOS, build the same example and run it with the release application's Info.plist:

```sh
ZERON_TRANSCRIPT_LINK_FIXTURE_ONLY=1 \
  scripts/run-macos-browser-fixture.sh target/debug/examples/browser-fixture \
  /tmp/zeron-transcript-links-macos
```

Native runtime-failure validation can be run on Linux by placing an empty `libwebkit2gtk-4.1.so.0` in a temporary directory, setting `LD_LIBRARY_PATH` to that directory, and setting `ZERON_LINK_FIXTURE_MISSING_RUNTIME=1` for the fixture. This simulates the dynamic loader's failure without changing installed packages. The main application must remain usable and expose the error and external-browser control.

## Validation recorded for this change

- `cargo test -p zeron-ui`: 916 tests passed, plus doc tests.
- `cargo build -p zeron`: passed.
- `cargo check -p zeron`: passed.
- Rustfmt checks passed for the modified library modules and the new native scenario; shell syntax and whitespace checks passed. The existing browser fixture's formatting was preserved.
- Linux X11: native input, clipboard, navigation, tab ownership/close, and visual disclosure over WebKitGTK verified.
- Linux Wayland: native pointer, clipboard, keyboard actions, navigation, and tab close assertions passed in nested Weston. Captures did not reliably reflect updated frames, including with software Vulkan and an explicit frame request; visual verification of Wayland overlays remains outstanding.
- Missing WebKitGTK: the simulated loader failure passed on X11 and Wayland; X11 captures show the runtime error and the external-open control.
- macOS: unavailable in this environment; the native scenario and runner are provided, but macOS visual verification remains outstanding.
