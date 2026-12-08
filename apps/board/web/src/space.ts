import { type Call, type Client, columns as c, type Device, mirror as m, open } from "zsp"

export const SCOPE = 1
export const LANES = [
  ["todo", "To do"],
  ["doing", "Doing"],
  ["done", "Done"],
] as const
export type Lane = (typeof LANES)[number][0]
export const COLORS = { red: "#e5484d", amber: "#f5a524", green: "#30a46c", blue: "#0090ff", violet: "#8e4ec6" } as const

export const Card = m.map({ title: c.text(16), body: c.text(17), lane: c.string(18), color: c.string(19), by: c.string(20) })
export const BoardDoc = m.map({ title: c.text(16), cards: m.list(17, Card) })
export type BoardState = m.Doc<typeof BoardDoc>
export type CardState = BoardState["cards"][number]
export type Status = "loading" | "stale" | "ready" | "denied"

// Whoever a device is, by its id: a name and a colour, the same on every device.
const ANIMALS = ["Otter", "Heron", "Lynx", "Badger", "Falcon", "Marten", "Puffin", "Ibex", "Gecko", "Wren", "Orca", "Hare", "Moth", "Newt", "Kestrel", "Bison", "Crane", "Fox", "Owl", "Seal", "Yak", "Koi", "Lark", "Mole"]
const PEOPLE = ["#e5484d", "#0090ff", "#30a46c", "#f5a524", "#8e4ec6", "#12a594", "#d6409f", "#e2671c"]
export const nameOf = (id: string) => `${ANIMALS[parseInt(id.slice(0, 4), 16) % ANIMALS.length]} ${id.slice(4, 6)}`
export const colorOf = (name: string) => {
  let h = 2166136261
  for (const ch of name) h = Math.imul(h ^ ch.charCodeAt(0), 16777619)
  h ^= h >>> 15
  h = Math.imul(h, 0x2c1b3c6d)
  h ^= h >>> 12
  return PEOPLE[(h >>> 0) % PEOPLE.length]
}

export type Space = {
  device: Device
  client: Client
  me: { id: string; name: string; color: string }
  board: m.Mirror<typeof BoardDoc>
  /** Told the board's state each time it changes, here or anywhere: one at a time, the last one set. */
  watch: (f: (state: BoardState) => void) => void
  relayUrl: string
}

// This browser's device of the space the server serves: joined the first time, as the server admits it.
export async function connect(onFailure: (error: Error) => void): Promise<Space> {
  const info: { space: string; relay: { key: string; url: string } } = await (await fetch("/space")).json()
  const device = await open({ name: `board/${info.space}`, worker: "/zsp/worker.js", wasm: "/zsp/node.wasm", onFailure })
  if (device.space === undefined) {
    const admitted = await fetch("/admit", { method: "POST", body: device.key })
    if (!admitted.ok) throw new Error(await admitted.text())
    // Two tabs opened together both find the device of no space, and one joins first: the other hears it has, a moment on.
    await device.join(info.space, info.relay).catch(async (error) => {
      for (let i = 0; i < 50 && device.space === undefined; i++) await new Promise((r) => setTimeout(r, 100))
      if (device.space !== info.space) throw error
    })
  }
  const client = device.client()
  const name = nameOf(device.id)
  let watcher: (state: BoardState) => void = () => {}
  return {
    device,
    client,
    me: { id: device.id, name, color: colorOf(name) },
    board: m.open(client, { scope: SCOPE, name: "board", schema: BoardDoc }, (state) => watcher(state)),
    watch: (f) => void (watcher = f),
    relayUrl: info.relay.url,
  }
}

// Whether the relay, a full replica, is reachable: as a window on the document's own list says.
export function watchStatus(client: Client, f: (status: Status) => void): () => void {
  const window = client.window({ scope: SCOPE, list: "mirror/board", table: {}, size: 1 }, (s) => f(s.status))
  return () => window.stop()
}

// ---- presence: what each tab's pointer is doing, said to every other device as it happens and kept nowhere

export type Pointer = {
  x?: number // a fraction of the board's width
  y?: number // pixels from the board's top
  drag?: { key: string; to: string; index: number; gx?: number; gy?: number; w?: number; h?: number }
  focus?: { key: string; field: "title" | "body" }
}
type Said = Pointer & { tab: string; hidden?: boolean }
export type Peer = Pointer & { key: string; id: string; name: string; color: string; at: number }

const encoder = new TextEncoder()
const decoder = new TextDecoder()
const BEAT = 2000 // each tab says where it is at least this often,
const GONE = 6000 // and one not heard of for this long is gone, as is a tab closed or a device away

// Each tab calls every other device it can reach, once, and says where its pointer is down that call as it moves, at the
// urgency keystrokes go at. A call to a device reaches one of its tabs, which are all the one device and share its node:
// that tab tells the others, over the origin's BroadcastChannel. So every tab hears every other device's tabs, each by
// its own key: a device in two tabs is two pointers, and one hidden is none.
export function presence(client: Client, me: string, onPeers: (peers: Peer[]) => void) {
  const tab = crypto.randomUUID().slice(0, 8)
  const peers = new Map<string, Peer>()
  const calls = new Map<string, Call>()
  const retry = new Map<string, ReturnType<typeof setTimeout>>()
  const channel = new BroadcastChannel(`zsp-board-presence/${me}`)
  let online = new Set<string>()
  let pointer: Pointer = {}
  let said = ""
  let frame = 0
  const tell = () => onPeers([...peers.values()])

  const hear = (id: string, text: string) => {
    let s: Said
    try {
      s = JSON.parse(text)
    } catch {
      return
    }
    if (typeof s?.tab !== "string") return
    const key = `${id}/${s.tab}`
    if (s.hidden) {
      if (peers.delete(key)) tell()
      return
    }
    const name = nameOf(id)
    peers.set(key, { x: s.x, y: s.y, drag: s.drag, focus: s.focus, key, id, name, color: colorOf(name), at: Date.now() })
    tell()
  }
  channel.onmessage = (e: MessageEvent<{ id: string; text: string }>) => hear(e.data.id, e.data.text)
  const stopServing = client.serve(SCOPE, "presence", (call, data) => {
    const id = call.device
    const take = (d: Uint8Array) => {
      const text = decoder.decode(d)
      hear(id, text)
      channel.postMessage({ id, text })
    }
    take(data)
    call.ondata = (d) => void take(d)
    call.onend = () => call.finish()
  })

  const dial = (id: string) => {
    if (calls.has(id) || !online.has(id)) return
    const call = client.call(id, SCOPE, "presence", said || "{}", { urgency: 1 })
    calls.set(id, call)
    const again = () => {
      if (calls.get(id) !== call) return
      calls.delete(id)
      // Not yet served there, or lost: again, while the device is about. One that serves nothing, as the server's own
      // device, is asked once a while.
      if (online.has(id) && !retry.has(id)) retry.set(id, setTimeout(() => (retry.delete(id), dial(id)), 3000))
    }
    call.onfault = again
    call.onend = again
    call.onroom = () => send()
  }
  const stopDevices = client.on("devices", (devices) => {
    online = new Set(devices.map((d) => d.id).filter((id) => id !== me))
    for (const id of online) dial(id)
    for (const [id, call] of calls) if (!online.has(id)) (calls.delete(id), call.cancel())
    let changed = false
    for (const [key, p] of peers) if (!online.has(p.id)) changed = peers.delete(key) || changed
    if (changed) tell()
  })

  const send = () => {
    said = JSON.stringify({ ...pointer, tab, hidden: document.visibilityState === "hidden" || undefined } satisfies Said)
    const bytes = encoder.encode(said)
    for (const call of calls.values()) if (call.room >= bytes.length) call.send(bytes)
  }
  const say = (next: Pointer) => {
    if (JSON.stringify(next) === JSON.stringify(pointer)) return
    pointer = next
    if (!frame) frame = requestAnimationFrame(() => ((frame = 0), send()))
  }
  // Hidden, a tab says so at once: its animation frames stop with it.
  const visibility = () => send()
  document.addEventListener("visibilitychange", visibility)
  const beat = setInterval(() => {
    if (document.visibilityState === "visible") send()
    let changed = false
    for (const [key, p] of peers) if (Date.now() - p.at > GONE) changed = peers.delete(key) || changed
    if (changed) tell()
  }, BEAT)
  const leave = () => {
    pointer = {}
    said = JSON.stringify({ tab, hidden: true } satisfies Said)
    const bytes = encoder.encode(said)
    for (const call of calls.values()) if (call.room >= bytes.length) call.send(bytes)
  }
  window.addEventListener("pagehide", leave)

  return {
    say,
    stop() {
      leave()
      stopServing()
      stopDevices()
      clearInterval(beat)
      channel.close()
      document.removeEventListener("visibilitychange", visibility)
      window.removeEventListener("pagehide", leave)
      for (const t of retry.values()) clearTimeout(t)
      for (const call of calls.values()) call.cancel()
    },
  }
}
