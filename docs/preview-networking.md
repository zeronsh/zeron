# Project previews

Run an HTTP development server in a project and open a Browser tab in that
session. The empty tab lists its running services. **Open** navigates to
`http://<device>.<project>.localhost:7331`; additional services receive persistent
names such as `<device>.<project>-api.localhost:7331`.

The daemon owns this listener, discovery and peer connections. Closing a browser
tab does not stop discovery or change an address. Account teardown cancels the
proxy, discovery, signaling, and existing peer streams before the next profile
starts. A busy proxy port produces an inline error instead of changing the URL.

## Discovery and identities

On Linux, the scanner joins the current user's `/proc` process cwd, ancestry,
creation time and socket descriptors to listening TCP sockets. On macOS it uses
`lsof` and `ps` for equivalent metadata. Only loopback-reachable listeners whose
cwd belongs to a known local project are probed. The deepest matching project
wins. Commands with explicit authentication arguments (`login`, `auth`,
`authenticate`, `signin`, `sign-in`, `sso`, `oauth`, or `oauth2`, before `--`)
are excluded before any connection, even when started by a Zeron terminal or
agent. Their listeners may be one-shot browser callbacks: for example,
`infisical login` fails with EOF if it receives a discovery HEAD without the
browser's JSON body. This command check does not identify custom callback
servers without an authentication argument.

Unrelated listeners and non-HTTP services are excluded. Discovery runs every
two seconds; bounded HEAD probes accept valid HTTP status responses (including
authentication and application errors). Confirmed HTTP listeners are not
probed again during that socket's lifetime; non-HTTP results use a capped
exponential backoff.

Zeron terminal/task/agent descendants are marked as Zeron-owned. Framework
commands identify Vite, Next.js, Astro, Miniflare and Node servers; otherwise the
list uses a generic HTTP label. Before a local backend connection, the daemon
rechecks the listener's process identity and cwd to reject stale port reuse.

The profile's `previews.json` stores project and service IDs and hostname labels
separately from observed PIDs and ports. Command identities omit common port
options. Device-name collisions get persisted suffixes. The first service keeps
the project hostname; additional services get descriptive suffixes. Two
indistinguishable instances of the same command in the same cwd get separate
slots; their individual identities cannot be inferred across simultaneous
restarts without additional application-provided identity.

`WatchPreviews` resolves the session's current cwd on each catalog or workspace
change. On the viewing device it selects either the local services or the
advertised services for the session's owning device. Changing the active
checkout therefore changes the list without copying paths or entering ports.

## HTTP and stream transport

On macOS 14 and later, WebKit receives a per-domain HTTP CONNECT configuration
for preview hostnames, avoiding older macOS DNS behavior without system changes.
The CONNECT endpoint admits only known preview names at the proxy port, and its
tunnels share bounded limits and account cancellation. Other website traffic
retains normal routing.

### Phone viewer proxy

The mobile app runs its own HTTP CONNECT proxy (`ViewerProxy`, started with the
client's direct connections) for its in-app preview webview. It binds
`127.0.0.1` only, on a random port, and speaks plain HTTP CONNECT, not SOCKS5.
The webview is configured to use it for preview hostnames alone.

The listener takes CONNECT, or absolute-form HTTP, and nothing else: an
origin-form request (`GET /` with `Host: <preview host>:<port>`) is refused with
`400`, so a web page in the phone's browser cannot fetch or open a WebSocket to
`<preview host>:<port>` and ride the proxy. Each CONNECT target must be a catalog
preview hostname at this proxy's own port, otherwise it is answered `502` and
nothing is opened. Requests inside a tunnel must be origin-form with exactly the
CONNECT's authority as Host (another host, even another catalog host, is `400`).
An absolute-form request has its Host rebuilt from host and port alone, so
userinfo never reaches the service. Tunneled HTTP requests (WebSocket/HMR
included) each ride a direct P2P stream to the hosting device; no code path in
the proxy connects to a socket of the phone. There is no TURN or relay
fallback.

Remaining exposure: a native app on the same phone can still open a socket to the
port and send CONNECT for a known preview host, reaching that service over P2P.
The port is random, only catalog hosts are reachable, and the tunnel carries the
same traffic the owner's webview would. iOS takes the listening socket away
while the app is suspended; Android does not, so there the listener (and any
other app's access) lasts as long as the process.

The listener is supervised: when it ends (the OS took the socket, or accept
failed persistently after backoff over transient errors such as EMFILE) the
published port returns to 0 and `preview_target` answers `DirectUnavailable`
until it rebinds, on a new port, after a growing delay. `on_foreground` checks
that the listener still answers (it sends the port an origin-form request and
expects this proxy's own `400` text, so another app that took a freed port
doesn't pass) and rebinds at once if not. The webview must
re-run `preview_target` and reconfigure its proxy when the port changes.

The proxy counts failures of the direct path in a local counter,
`Client::preview_network_failures`, as input to a later relay decision; the
counter is never sent anywhere. It counts only network failures: the P2P
connection could not be established, or the link died under open streams or
tunnels (once per dead link, not once per stream). A service that is gone on the host, a dev server that hangs up, or the
browser leaving is not counted. This proxy port is the phone's own and is not
`PreviewSnapshot.proxy_port`, which is the desktop daemon's proxy.

The iOS preview screen (`apps/ios/Zeron/Preview`) is that webview. It has a
non-persistent data store and one `ProxyConfiguration`
(`httpCONNECTProxy` to `127.0.0.1:<PreviewTarget.proxy_port>`, `matchDomains` =
the preview hostnames plus the loopback names `localhost`, `127.0.0.1`,
`[::1]`, … so the proxy refuses what a page aims at them, `allowFailover =
false`). `matchDomains` is by name and does not match IP literals (checked on the
simulator: an `<img src="http://127.0.0.1:…">` bypassed it and reached the
phone's loopback), so a content rule list in the webview also blocks every
`http(s)` and `ws(s)` load of `127.x.x.x`, `0.0.0.0`, `[::1]`, `[::]` and `[::ffff:…]`.
Other hosts (a CDN the page uses) load directly, as in any browser; the store
keeps nothing. Info.plist exempts `localhost`
(subdomains included) from ATS so the plain-HTTP preview URL loads. Navigations
the page starts to anything but a preview host at the proxy's port never load
in the webview: another loopback address goes back through `preview_target`, a
web page opens in the in-app browser, anything else is dropped. The screen asks
`preview_target` again when the app returns to the foreground, when the network
path changes, every two seconds while open (a moved port reloads the page on
the new one; a failed ask is retried silently), and when a load fails to
connect. `DeviceOffline` and `DirectUnavailable` are retried for about ten
seconds before they are shown. Causes shown: device offline (`DeviceOffline`),
port gone (`NoService`), network blocks P2P (`DirectUnavailable`, or a failed
load while `previewNetworkFailures` grew), dev server did not answer (a failed
load with the counter unchanged).

The loopback proxy validates the Host against its catalog, then opens an opaque
service ID through a transport-independent multiplexer. Locally, framed streams
travel over a socket pair. Remotely, the identical frames travel over one ordered,
reliable WebRTC DataChannel. Remote metadata never authorizes an arbitrary TCP
address: the hosting device resolves only its own live service IDs.

Frames have a one-byte kind, a big-endian 32-bit stream ID, and a bounded payload.
Kinds are OPEN, DATA, END, CANCEL, WS_OPEN, WS_DATA, WS_CLOSE, READY and CREDIT.
Socket transport prefixes frames with a big-endian 32-bit length; DataChannel
messages already provide framing. Peers allocate opposite stream-ID parity.
DATA payloads are at most 8 KiB. Each stream has a 64 KiB receive window; connection
queues and the SCTP send buffer are bounded. Up to 64 streams share a connection.
END half-closes; CANCEL tears down both directions. Graceful shutdown drains the
last buffered bytes, whereas dropping an unfinished request cancels promptly.

Hyper streams request and response bodies. The proxy removes hop-by-hop headers,
preserves Host and Origin together (including Next.js Server Actions), sets
X-Forwarded-Host, and rewrites absolute localhost redirects. Set-Cookie and other
end-to-end headers remain intact. WebSocket upgrades retain their byte stream,
subprotocol and close handshake, allowing Vite HMR through the same URL.

## Presence and P2P

The Worker authenticates the existing access token, verifies the organization
claim, and derives a PreviewRoom name from the verified organization and user.
Clients cannot select another user's room. The coordinator stamps device sender
identity and accepts only bounded service catalogs and pairing SDP. Gathered ICE
candidates are included in SDP, along with the DTLS fingerprint. Binary frames
and arbitrary proxy protocol messages are rejected.

Presence has a heartbeat lease, hibernation-safe catalog storage and periodic
credential refresh. Disconnects clear advertised routes and peer connections.
Only the lexicographically lower device creates offers, avoiding simultaneous
offer collisions. DataChannels are opened lazily when a preview is requested.
DTLS authenticates the fingerprint exchanged through the authenticated signaling
connection. Application requests, response bodies and WebSocket messages never
pass through the Durable Object.

The initial transport uses host candidates and public STUN, without a TURN
service or a cloud byte-relay fallback. Networks that prohibit direct ICE
connectivity return a bounded connection error. Deploy the Worker with its v4
PreviewRoom migration to enable cross-device coordination; local previews work
independently of edge availability. macOS and Linux currently provide discovery.

## Validation

`cargo test --locked -p zeron-preview` covers real process/cwd isolation, non-HTTP
exclusion, live disappearance, persistent aliases, port changes, concurrent
streams, slow readers, cancellation, large bodies, streaming HTTP headers and
redirects, WebSocket traffic, and a real WebRTC pair in both directions.

`npm --prefix edge test` includes real workerd tests for room isolation,
organization authorization, stamped signaling, disconnect cleanup and binary
traffic rejection. CI runs networking tests on Linux and macOS.

Build `cargo build -p zeron-ui --example preview-fixture --features browser-fixture`.
Run the fixture with an output directory, an available display and `VITE_BINARY`
pointing to an installed `vite/bin/vite.js`. It starts real Vite/API processes in
an isolated project, discovers them through daemon RPC and waits for a native
click on Vite's Open button. It then verifies HMR, disappearance and a port-change
restart while capturing the native UI. Screenshots/videos belong in PR user
attachments, not the repository.

The opt-in `coordinator` integration test connects two authenticated clients to a
local Worker, advertises a service, pairs over SDP/ICE, then transfers a 4 MiB
HTTP response through the remote hostname. Run it with
`ZERON_PREVIEW_TEST_EDGE=http://127.0.0.1:27641 cargo test -p zeron-preview --test coordinator -- --ignored`.
