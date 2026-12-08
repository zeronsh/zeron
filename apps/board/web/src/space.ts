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
    await device.join(info.space, info.relay)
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

// ---- presence: what each device's pointer is doing, said to every other as it happens and kept nowhere

export type Pointer = {
  x?: number // a fraction of the board's width
  y?: number // pixels from the board's top
  drag?: { key: string; to: string; index: number; gx?: number; gy?: number; w?: number; h?: number }
  focus?: { key: string; field: "title" | "body" }
}
export type Peer = Pointer & { id: string; name: string; color: string; at: number }

const encoder = new TextEncoder()
const decoder = new TextDecoder()

// Each device calls every other it can reach, once, and says where its pointer is down that call as it moves, at the
// urgency keystrokes go at; what others say comes in on the calls they make here. A device gone ends both.
export function presence(client: Client, me: string, onPeers: (peers: Peer[]) => void) {
  const peers = new Map<string, Peer>()
  const calls = new Map<string, Call>()
  const retry = new Map<string, ReturnType<typeof setTimeout>>()
  let online = new Set<string>()
  let said = "{}"
  let frame = 0
  const tell = () => onPeers([...peers.values()])

  const hear = (id: string, data: Uint8Array) => {
    try {
      const pointer = JSON.parse(decoder.decode(data)) as Pointer
      const name = nameOf(id)
      peers.set(id, { ...pointer, id, name, color: colorOf(name), at: Date.now() })
      tell()
    } catch {}
  }
  const forget = (id: string) => {
    if (peers.delete(id)) tell()
  }
  const stopServing = client.serve(SCOPE, "presence", (call, data) => {
    const id = call.device
    hear(id, data)
    call.ondata = (d) => void hear(id, d)
    call.onend = () => (forget(id), call.finish())
    call.onfault = () => forget(id)
  })

  const dial = (id: string) => {
    if (calls.has(id) || !online.has(id)) return
    const call = client.call(id, SCOPE, "presence", said, { urgency: 1 })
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
    call.onroom = () => flush()
  }
  const stopDevices = client.on("devices", (devices) => {
    online = new Set(devices.map((d) => d.id).filter((id) => id !== me))
    for (const id of online) dial(id)
    for (const [id, call] of calls) if (!online.has(id)) (calls.delete(id), call.cancel())
    for (const id of peers.keys()) if (!online.has(id)) forget(id)
  })

  const flush = () => {
    const bytes = encoder.encode(said)
    for (const call of calls.values()) if (call.room >= bytes.length) call.send(bytes)
  }
  const say = (pointer: Pointer) => {
    const next = JSON.stringify(pointer)
    if (next === said) return
    said = next
    if (!frame) frame = requestAnimationFrame(() => ((frame = 0), flush()))
  }
  // Peers that went quiet, their pointer off the board a while: still there, but not pointing.
  const sweep = setInterval(() => {
    let changed = false
    for (const p of peers.values()) if (p.x !== undefined && Date.now() - p.at > 30_000) (p.x = p.y = undefined), (changed = true)
    if (changed) tell()
  }, 5000)

  return {
    say,
    stop() {
      stopServing()
      stopDevices()
      clearInterval(sweep)
      for (const t of retry.values()) clearTimeout(t)
      for (const call of calls.values()) call.cancel()
    },
  }
}
