# Transcript web links

Click an HTTP(S) link in an agent message to open and select a **new Browser tab** in that conversation. The right panel opens if necessary. Links in a subagent transcript belong to its containing conversation. A pending activation is discarded if the selected conversation has changed.

Right-click a link for **Open in Zeron**, **Open in external browser**, or **Copy link address**. The same menu includes **Open links in Zeron**, which controls normal click and Enter/Space activation and is enabled by default. The three explicit actions remain available regardless of that preference. Tab and Shift+Tab move through links and other controls when an input or completion menu does not consume the key. Enter or Space activates a focused link. Shift+F10 opens its action menu; arrows or Tab move through the actions, and Escape dismisses the menu.

A github.com pull request link follows **Open pull requests in** (Settings → General → Links) while Open links in Zeron is on: **Pull request view** opens Zeron's own view as a tab in the conversation's pane, **In-app browser** opens a new Browser tab, and **Default browser** opens the system browser. With Open links in Zeron off, it opens in the system browser like any other link. **Open in Zeron** opens the pull request view when that is the chosen destination, and a Browser tab otherwise.

Hover or keyboard focus shows the full destination, including when the Markdown label says something different. The compact tooltip fits the destination text up to 360 px, wraps long destinations, and scrolls within the window. Copy link address is available in the context menu. Opening that menu hides the tooltip and cancels pending hover disclosure until the menu closes. Inspecting a link makes no network requests. Scrolling the transcript, changing conversations, or removing a link dismisses its disclosure. So does a press anywhere else, which still reaches what was pressed, another link in the same message included.

Long web links are shortened with an ellipsis according to the actual available text width, including inside table cells. Navigation, destination disclosure, and Copy link address retain the complete URL. Text selection uses the original label: selecting an entire shortened URL copies the full URL, and selecting its visible prefix copies that prefix. Selecting across the ellipsis includes the omitted text. Labels, styles, and selection positions update when the window width or streaming content changes.

Only explicit HTTP(S) web addresses without embedded credentials, control characters, whitespace, backslashes, or malformed percent escapes can navigate. Rejected links never fall through to the OS opener. Workspace/file links keep their file-opening behavior. Markdown file previews also open web links in a new Browser tab belonging to the file's conversation, with the same explicit external/copy actions. File previews retain their local-file, anchor, and mail-link handling; their labels are not visually truncated.

macOS uses its integrated WebKit browser. Linux uses WebKitGTK and requires the [Linux browser runtime packages](reference/linux-browser.md). If that runtime is unavailable, the Browser tab displays an error; its external-browser button and the link's external action remain explicit alternatives. Platforms without an integrated implementation use the system browser for valid web links.

## Files, folders, chats and web links in replies (desktop, `apps/zgx`)

Everything above describes the shipping app (`crates/ui`). In the zgx desktop
app (`apps/zgx`) every link in a conversation goes through one pipeline —
**parse → resolve → open** — whether it is a Markdown link, inline code, a tool
row's path, a chat's link, a link in a subagent or side chat, or a link in a
Markdown file previewed in the Files pane.

- **Parse and resolve are Rust**, shared with the phone: `zeron_proto::links`
  (`crates/proto/src/links/`: `position`, `parse`, `detect`, `web`, `chat`, `cd`,
  `resolve`) decides what a target is and the steps that find it; `apps/zgx/src/links.rs`
  is the `links.resolve` host action that asks the engine for metadata and a
  name search. Luau (`apps/zgx/ui/screens/chat/links/`) only draws, asks and
  opens.
- **A link is only drawn as one when it opens something.** A Markdown link is
  always a link (it is resolved when clicked, or when its menu opens); inline
  code is a link only once the host has found what it names; a scheme Zeron
  doesn't open is plain text.
- **The owner's panel opens it**, never the panel of whichever chat is on show:
  a reply in a split pane, a side chat or a subagent opens in the panel of the
  chat that owns it (below).

### What counts as a path

Inline code is a path candidate when it has no spaces (one exception: an
absolute path under a user's folder whose every word is a plain name, as
`/Users/me/My Docs/a.md`; a flag or a `bin` folder makes it a command) and either an explicit
prefix (`/`, `./`, `../`, `~/`, `file://`), or a folder and a file name with an
extension (`src/app.rs:42`, `./a/b.ts#L12`), or a bare name that is a known code
extension, a known dotfile (`.env`, `.gitignore`), an extensionless name
(`Makefile`, `Dockerfile`, `LICENSE`) or carries a position (`Cargo.toml:12`).
Stays code: `self.state`, `Node.js`, `example.com/a`, `localhost:3000`, `v1.2.3`,
`1.2/3.4`, `a/…/b.rs`, `Vec<a.rs>`, a bare `src/`, anything with a backtick or
`://` (other than `file://`). Only ASCII whitespace is trimmed (a trailing NBSP
in a macOS file name stays).

A position follows the path as `:12`, `:12:5`, `:12-20`, `#L12`, `#L12C5` or
`#L12-L20`; line 0 or a backwards range makes the whole target not a link.
`[src/a.rs:12](src/a.rs#L12)` — a label that is the path — is drawn as a file
chip; a label of words (`[the config](src/a.rs)`) stays words in link style.

Schemes: `zeron-file:` (the composer's mention), `file://`, and
`sandbox:/abs/path` are paths (`sandbox:` is an absolute path on the chat's
machine, opened even outside its folder); `vscode://file/…`, `cursor://file/…`
and `windsurf://file/…` go through the same path pipeline, never to the OS.

### Where a path is looked for

A relative path is first taken from the chat's folder (its *root*); a path
written `./x` or `../x` is taken from the folder of the document it is written
in (the root in a chat, the `.md` file's folder in a preview) and is never
searched for. A bare path (`src/chat.rs`, `lane_tab.luau`) goes through these
steps; the first that finds anything decides, and a link is only taken for the
person when it is found in one place:

| Step | What | Shown as |
|---|---|---|
| L0 | a chat link | a chat |
| L1 | as written, from the root | — |
| L2 | a whole path outside the root (`/tmp/x.log`, `~/notes.md`, `sandbox:`) | an outside file |
| L3 | without a head that repeats the root's tail (`apps/zgx/src/x.rs` in `…/apps/zgx`) | "Without the folder it repeated" |
| L4 | in the folders the agent `cd`'d into (`agent_cmds`: the `exec` rows above the reply, newest first, at most 4 tried) | "In apps/zgx, the folder the agent moved to" |
| L5 | a search of the root by name (at most 25 places offered; at most 8 searches per reply) | "Found by its name" |
| L6 | one place: use it; several: **ambiguous**; none: **missing** | — |

A home folder as the root is never searched by name. An index that is still
being built answers *pending*, not *missing*: the click says the index is
building (and offers Find in files), and is asked again once. Results are cached
per owner, root, base folder, text, document kind, source and the agent's
commands, and go stale when the folder has new file events or after some
seconds (found: a minute; missing: a few seconds).

### What a click does

| Resolves to | Click | Menu |
|---|---|---|
| file in the chat's folder | opens in the owner's panel, at its line, the line (or range) washed | Open · Reveal in Finder · Copy path · Copy relative path |
| folder in the chat's folder | shows it in the owner's Files tree | Reveal in files · Reveal in Finder · Copy path |
| file outside the folder, this Mac or another device | read-only `file` tab in the owner's panel, labelled "Outside the chat's folder" (and "On another device"), with Open in Default App and Reveal on this Mac | Open · Open in default app · Reveal in Finder · Copy path |
| file on another device (inside or outside its folder) | opens in the panel as above | Open · **Download** · Copy path |
| chat | the conversation opens (`links.open_chat`; the host compares workspaces); a chat of another workspace says so in a toast instead | Open · Copy link |
| ambiguous | a menu at the link of every place (file: opens; folder: shown in the tree) | the places · Copy as written |
| missing | a toast "Couldn't find `x`" with **Find in files** (the Files filter set to its name) | Find in files · Copy as written |
| anything that isn't a link | nothing opens | Copy as written |

⌘-click (or middle click) opens a file of this Mac in its default app; ⌥-click
reveals it in Finder. A click that takes more than 300 ms shows a busy cursor;
more than 2 s gives up ("Looking took too long"); opening something else in
the panel meanwhile, or a newer click, drops it. Copying text that holds a link
copies the words as the agent wrote them, not the resolved path.

The tab for a file outside the folder is saved with the panel's tabs and read
again when it shows; a file that has gone is the viewer's error with Try Again.
Nothing can be typed into it. A picture on another device shows as a picture:
the tab reads its bytes once as it opens (`files.read_bytes`, the engine's
`ReadHostFileChunk`, at most 10 MiB, kept as a file in the app's picture cache),
a picture over the host's 8 MiB included; a binary file that isn't a picture, or
one on a device from before that call, keeps its "isn't text" notice, and one
beyond 10 MiB stays "too big to show". Download saves a file of another device
(`files.read` inside the folder, `files.read_host` outside) where the person
chooses: a text with its original line endings and BOM, anything else
(a binary file, a picture, a text over the host's 8 MiB) byte for byte through
`files.read_bytes` (a picture the tab shows is saved from its cached copy,
without asking the device again); beyond 10 MiB a toast says it is too big. A device from
before the bytes call can still download text, and says why for the rest. It is
not offered for a folder.

### Where a link shows up

- **Inline code** that is a path found on disk: kept as code (background,
  monospace), with only its ink turning accented on hover (the pinned zgx's
  span hover has no underline of its own to switch; the underline stays dotted).
  Until the reply has finished streaming, and until the host has
  answered, it is plain code; a reply's codes are one `links.resolve` call
  (more than 64 codes take more calls), made when its paragraphs are built,
  after the text is written. A name found in two places is a link too: it asks which.
  Code that isn't found stays code.
- **A tool row's file** (Read, Edited, Wrote): its exact path (no lookup) opens
  the file it touched; the row's own click still opens its detail. Outside the
  folder it opens in a `file` tab.
- **A conversation's own link** (`zeron://open/chat/<id>?workspace=…`,
  `zeron-chat:<id>`, an id percent-encoded), written as a Markdown link, bare,
  or as inline code, draws as a chat chip labelled with the chat's *current*
  title (it follows renames; else the words the agent wrote; else "Chat"). A chat
  that is no longer listed is a dimmed chip with a struck icon that opens
  nothing.
- **A Markdown file in the Files pane** resolves its links from its own folder
  (`doc = preview`): `[x](../src/a.rs:12)` opens `src/a.rs` at line 12, a link
  to a folder shows it in the tree, `[y](#heading)` stays the document's own,
  inline code with a folder is taken from the root. A preview's links belong to
  the chat of its pane.
- **Lanes.** A reply in a split pane belongs to that pane's chat (the pane is
  focused first when it has a panel of its own to show). A side chat is its own
  owner — its paths are relative to where *it* works — and opens in the panel
  of the chat it is a tab of: as that panel's own files when both read the same
  folder on the same device, otherwise as a read-only `file` tab by whole path.
  A subagent belongs to its containing chat (or to the side chat it was
  spawned in). Both `lane_tab.luau` copies (the app's and
  `templates/zeron-v2/`) are wired the same way.

### Web links (desktop)

`https://…` and `mailto:` open as described at the top of this document, with
these in zgx:

- **The owner's panel.** A web link opens its Browser tab in the panel of the
  chat that owns it (a lane's link no longer lands in the chat on show).
  `Links.opener(url, owner)` is how the shell takes it.
- **Only sound addresses.** `web::validate` (Rust) rejects credentials,
  whitespace, control and bidi characters, `\`, a broken `%XX`, an empty host and
  a bad port; the interface asks the same of the host's rules, and `open_url`
  refuses what fails them. An unsound address is plain words with a dotted
  underline and only Copy link in its menu; it never reaches the system opener.
- **Other schemes** (`slack://…`, `tel:`, `javascript:`) aren't links: dotted words, Copy
  link only. `zeron://settings/…` and `zeron://notification/…` are the app's own
  routes and go to `open_url`; `zeron://open/chat/…` is a chat.
- **Keys.** ⌘-click or a middle click opens the system browser; ⌥-click (or the
  menu) opens the Browser tab, whatever *Open links in* says.
- **Localhost is the chat's, not this Mac's.** `localhost`, `127.0.0.1`,
  `[::1]`, `0.0.0.0` and `*.localhost` never go straight to a browser, by any
  road (click, ⌘, ⌥, middle click, menu). If the owner's machine serves that
  port (`previews.services(owner)`), the link opens the preview address
  (`http://<device>.<project>.localhost:<proxy>` with its path, query and
  fragment) — right on any machine. If it doesn't and the chat runs on this Mac,
  the link opens as written. If it doesn't and the chat runs on another machine,
  a toast says `localhost:<port>` is on that machine, with Copy link, and
  nothing opens. The previews are watched for the owner from the click, for up to
  500 ms; no answer in time counts as "serves nothing". A link already to a preview
  address is left alone.
- **Destination.** A web link's menu starts with a heading when its words aren't
  its address (`[docs](https://evil.example)` → `evil.example`) or when it is
  localhost (`localhost:3000 → preview web`, or the device it is on). Where the
  owner serves the port, the menu adds *Open preview*.

### Host and engine

- Engine RPCs, forwardable to the chat's device: `GetPathsMetadata` (1–64
  whole paths, `~/` allowed, order kept, `null` for missing or blocked),
  `ReadHostFile` (one whole path, read-only, ≤ 8 MiB; `not_found`, `too_large`,
  `blocked`, `network_path`) and `ReadHostFileChunk` (the bytes of one whole
  path, for a picture or any file that is not text: `{path, offset}` →
  `{name, mimeType, data, size, revision, nextOffset, done}`, 384 KiB of bytes
  (about 512 KiB of base64) a call, ≤ 10 MiB in all; the same refusals as
  `ReadHostFile`, plus `not_a_file` for a folder, FIFO, device or link that
  leads nowhere). Its path goes through the same gate and the same open-handle checks as `ReadHostFile`.
  A PNG, JPEG, GIF or WebP is known by its first bytes (`mimeType`), not its
  name: a `logo.png` of zeros is `application/octet-stream`. A host older than
  the call answers `UnknownMethod`; the client says *unsupported*. The client's
  `read_file_bytes` and the phone core's `readFileBytes` read it whole. There is no list of paths a person may not read:
  only Zeron's own state (the engine's data directory with its credentials,
  databases and plugins, this process's `/proc`, `/dev/fd`) and network paths
  (`//host`, `\\host`) are refused (`crates/engine/src/host_paths.rs`). Inside
  the data directory only the places a person works in are open: `repos/`,
  `scratch/`, the worktree root and `templates/` (their template files, read-only);
  a link out of `templates/` into the rest of the state is still refused. A file outside the
  folder is read only after a click, never when a reply renders.
- zgx host actions: `links.resolve`, `links.open_chat` (`"opened"`,
  `"other_workspace"`, `"unknown"`, `"not_ready"`), `files.metadata`,
  `files.read_host`, and `files.open_external` / `files.reveal` with a whole path
  on this Mac. A host whose engine has no `GetPathsMetadata` falls back to the
  name search for paths inside the root.

### On the phone (iOS, Android)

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

### Known limits

- **The phone apps don't call `resolveLinks` yet** (the FFI is there): inline
  code and tool rows are not links on iOS or Android, and a path is opened as
  written.
- **No hover tooltip in prose on zgx desktop.** The pinned zgx
  (`b9e744d`) has no tooltip or hover event on a text span. The tooltip logic
  exists (`link_tip`, `code_tip`, `path_tip`, `screens/chat/links/tip.luau`) and
  is what a web link's menu heading shows, but nothing draws it on hover; the
  top of this document describes the shipping app's tooltip.
- **Copying a chat chip** copies the chat's current title, not the words the agent
  wrote.
- **⌘-click on `vscode://file/…`** opens the file in the default app, not in the
  editor the link names; the menu has no *Open in ▸ editor* either.
- **`#heading` in a Files preview** does not scroll to the heading (the document's own
  anchors are left to the document).
- **A home folder is not searched by name**, and a file in an ignored folder
  (`target/`, `dist/`) is a link only by steps L1–L4, not by search.
- **A split pane's menu *Open*** opens the file in that pane's panel without
  focusing the pane first (a click does).
- **Android has not been built here** (no SDK on this machine; the picture
  viewer is not built or run by this PR's checks either): its code is
  written to the same contract and untested on a device. The iOS preview
  screen and file viewer still need checking by hand on a device.
- **Not done:** a path written bare in prose (`see /Users/me/x/a.rs:10`), terminal-style
  positions (`a.cs(12,5)`, `A.java:[12,5]`), favicons on web links, `www.`
  autolinks, finding files in another project, the harness's real `cwd`
  instead of parsing `cd`, TURN for phone previews.

### Validation

Rust (no zgx CLI needed):

```sh
cargo test -p zeron-proto links::
cargo test -p zeron-engine host_paths
cargo test -p zeron-client -p zeron-mobile -p zeron-preview
scripts/ci/test-zgx.sh rust         # src/links.rs, src/files.rs
```

UI tests (the zgx CLI pinned in `apps/zgx/Cargo.toml`, installed to `~/zgx-cli`):

```sh
scripts/ci/test-zgx.sh ui ~/zgx-cli/bin/zgx
```

`apps/zgx/ui/tests/`: `navigation_links`, `navigation_link_labels`, `chat_links`,
`inline_code_links`, `links_search`, `link_menus`, `link_download`, `lane_links`,
`files_preview_links`, `panel_host_file`, `web_links`, `open_links`,
`localhost_links`, on `ui/chat_fixture.luau` (`nav_turn`) and `ui/panel_fixture.luau`.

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
