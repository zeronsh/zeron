# Computer use (macOS)

Opt-in desktop automation for agents on macOS, backed by `cua-driver` and proxied as `computer_*` tools on Zeron's built-in MCP server.

## Enabling

Open **Settings → MCP → Computer use** on macOS and turn on **Enable Computer use** (off by default). Changes apply to new agent sessions.

- `ZERON_COMPUTER_USE=0` force-disables Computer use for a run; `ZERON_COMPUTER_USE=1` force-enables it.
- Install `CuaDriver.app` in `/Applications` (or set `ZERON_CUA_DRIVER`) for development, or run `scripts/provision-cua-driver.sh` before packaging to bundle the signed driver and the Aurora cursor theme (`sh.zeron.cursor.aurora`).

## Permissions and safety

- The driver requires macOS **Accessibility** and **Screen Recording** permissions granted to Zeron.
- `zeron-window-indicator` holds a minimal ScreenCaptureKit stream on the window being driven so macOS displays its capture indicator.
- `zeron-escape-monitor` uses **Input Monitoring** to watch for a physical `Escape` key press and immediately interrupt agent input without capturing other keys. Stopping a turn also interrupts input and hides the agent cursor.
- Foreground desktop pointer routes are refused so the agent never moves your real mouse pointer.
