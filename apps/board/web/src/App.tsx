import { Avatar, AvatarFallback } from "@ui-sdk/solid/avatar"
import { Button } from "@ui-sdk/solid/button"
import { Switch, SwitchThumb } from "@ui-sdk/solid/switch"
import { Textarea } from "@ui-sdk/solid/textarea"
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip"
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js"
import { mover } from "./smooth.ts"
import { Board, BoardCard, BoardHandle, BoardList, type TransferDraft, type TransferLists } from "./board-parts.ts"
import {
  type BoardState,
  type CardState,
  COLORS,
  colorOf,
  connect,
  LANES,
  type Lane,
  type Peer,
  type Pointer,
  presence,
  type Space,
  type Status,
  watchStatus,
} from "./space.ts"

const STATUS: Record<Status | "failed", string> = {
  loading: "Connecting",
  stale: "Offline: changes wait here",
  ready: "In sync",
  denied: "Not admitted",
  failed: "Failed",
}

export function App() {
  const [space, setSpace] = createSignal<Space>()
  const [error, setError] = createSignal<string>()
  onSettled(() => {
    connect((e) => setError(e.message)).then(setSpace, (e: Error) => setError(e.message))
  })
  return (
    <Show when={space()} fallback={<Splash error={error()} />}>
      {(s) => <BoardView space={s()} error={error()} />}
    </Show>
  )
}

function Splash(props: { error?: string }) {
  return (
    <main class="splash">
      <Show when={props.error} fallback={<p class="muted">Opening this browser's device…</p>}>
        <p class="error">{props.error}</p>
      </Show>
    </main>
  )
}

const laneOf = (card: CardState): Lane => (LANES.some(([k]) => k === card.lane) ? (card.lane as Lane) : "todo")
const sameLists = (a: TransferLists, b: TransferLists) => LANES.every(([k]) => a[k].length === b[k].length && a[k].every((x, i) => x === b[k][i]))

function BoardView(props: { space: Space; error?: string }) {
  const { board, client, me } = props.space
  const [doc, setDoc] = createSignal<BoardState>(board.state)
  const [status, setStatus] = createSignal<Status>("loading")
  const [peers, setPeers] = createSignal<Peer[]>([])
  const [cut, setCut] = createSignal(false)
  const [moving, setMoving] = createSignal<TransferDraft | null>(null)
  const [focused, setFocused] = createSignal<Pointer["focus"]>()
  const [focusNew, setFocusNew] = createSignal<string>()
  let boardEl!: HTMLDivElement
  const [width, setWidth] = createSignal(1)

  const cards = createMemo(() => new Map(doc().cards.map((card) => [card.id, card])))
  const lists = createMemo<TransferLists>(
    () => {
      const out: TransferLists = Object.fromEntries(LANES.map(([k]) => [k, [] as string[]]))
      for (const card of doc().cards) out[laneOf(card)].push(card.id)
      return out
    },
    { equals: sameLists },
  )

  const live = presence(client, me.id, setPeers)
  Object.assign(window, { zsp: props.space }) // to look at from the console
  onSettled(() => {
    props.space.watch(setDoc)
    setDoc(board.state)
    const stopStatus = watchStatus(client, setStatus)
    const ro = new ResizeObserver(() => setWidth(boardEl.clientWidth || 1))
    ro.observe(boardEl)
    const poll = async () => {
      try {
        setCut((await (await fetch("/relay")).json()).cut)
      } catch {}
    }
    poll()
    const polling = setInterval(poll, 1500)
    const move = (e: PointerEvent) => sayPointer(e)
    const leave = () => live.say({ drag: undefined, focus: focused() })
    window.addEventListener("pointermove", move)
    document.documentElement.addEventListener("pointerleave", leave)
    return () => {
      props.space.watch(() => {})
      clearInterval(polling)
      stopStatus()
      ro.disconnect()
      live.stop()
      window.removeEventListener("pointermove", move)
      document.documentElement.removeEventListener("pointerleave", leave)
    }
  })

  // Where this pointer is, on the board, and what it carries: said to every other device.
  let last: PointerEvent | undefined
  let held: { gx: number; gy: number; w: number; h: number } | undefined
  function sayPointer(e?: PointerEvent) {
    if (e) last = e
    const r = boardEl.getBoundingClientRect()
    const p: Pointer = { focus: focused() }
    if (last) Object.assign(p, { x: (last.clientX - r.left) / r.width, y: last.clientY - r.top })
    const draft = moving()
    if (!draft) held = undefined
    if (draft) {
      const to = Object.keys(draft.lists).find((k) => draft.lists[k].includes(draft.key))
      if (to) {
        p.drag = { key: draft.key, to, index: draft.lists[to].indexOf(draft.key) }
        const preview = document.querySelector<HTMLElement>("[data-drag-preview]")
        if (preview && draft.pointer) {
          const q = preview.getBoundingClientRect()
          held = { gx: (q.left - r.left) / r.width, gy: q.top - r.top, w: q.width / r.width, h: q.height }
        }
        // Where the copy was last seen, should it be gone a moment, as it is while the card changes lanes.
        if (draft.pointer && held) Object.assign(p.drag, held)
      }
    }
    live.say(p)
  }
  createEffect(
    () => [moving(), focused()] as const,
    () => sayPointer(),
  )

  // New cards of this device's making get the focus.
  createEffect(
    () => lists(),
    (now, before) => {
      if (!focusNew() || !before) return
      const had = new Set(Object.values(before).flat())
      const made = Object.values(now).flat().find((id) => !had.has(id) && cards().get(id)?.by === me.name)
      if (made) setFocusNew(made)
    },
  )

  const edit = (id: string, f: (card: { [k: string]: any }) => void) =>
    board
      .update((d) => {
        const card = d.cards.find((x) => x.id === id)
        if (card) {
          f(card)
          card.by = me.name
        }
      })
      .catch((e: Error) => console.error(e))

  // A card dropped: where it now is in its lane, put in the document's one list before the card after it there.
  const commitMove = (next: TransferLists, details: { key: string; to: string; index: number }) => {
    const after = next[details.to][details.index + 1]
    board
      .update((d) => {
        const from = d.cards.findIndex((x) => x.id === details.key)
        if (from < 0) return
        const [card] = d.cards.splice(from, 1)
        card.lane = details.to
        card.by = me.name
        let to = after ? d.cards.findIndex((x) => x.id === after) : -1
        if (to < 0) {
          const lastInLane = d.cards.findLastIndex((x) => laneOf(x as CardState) === details.to)
          to = lastInLane + 1 || d.cards.length
        }
        d.cards.splice(to, 0, card)
      })
      .catch((e: Error) => console.error(e))
  }

  const add = (lane: Lane) => {
    setFocusNew("pending")
    board.update((d) => void d.cards.push({ title: "", lane, by: me.name })).catch((e: Error) => console.error(e))
  }
  const remove = (id: string) =>
    board
      .update((d) => {
        const i = d.cards.findIndex((x) => x.id === id)
        if (i >= 0) d.cards.splice(i, 1)
      })
      .catch((e: Error) => console.error(e))

  const setRelay = async (on: boolean) => {
    const r = await fetch("/relay", { method: "POST", body: on ? "restore" : "cut" })
    setCut((await r.json()).cut)
  }

  const shownStatus = () => (props.error ? "failed" : status())
  const others = createMemo(() => peers().filter((p) => p.id !== me.id))
  // One face a device, however many of its tabs are open.
  const faces = createMemo(() => [...new Map(others().map((p) => [p.id, p])).values()])

  return (
    <main class="page">
      <header class="top">
        <TitleField value={doc().title} onInput={(v) => board.update((d) => void (d.title = v))} />
        <div class="presence" aria-label="Who is here">
          <Face name={`${me.name} (you)`} color={me.color} />
          <For each={faces()} keyed={(p: Peer) => p.id}>
            {(p) => <Face name={p().name} color={p().color} />}
          </For>
        </div>
        <span class="status" data-is={shownStatus()}>
          <span class="dot" />
          {STATUS[shownStatus()]}
        </span>
        <label class="relay">
          Relay
          <Switch checked={!cut()} onCheckedChange={(on: boolean) => void setRelay(on)}>
            <SwitchThumb />
          </Switch>
        </label>
      </header>
      <Show when={props.error}>
        <p class="error">{props.error}</p>
      </Show>

      <div class="board-wrap" ref={(el) => (boardEl = el)}>
        <Board
          class="board"
          lists={lists()}
          order={LANES.map(([k]) => k)}
          label={(key: string) => cards().get(key)?.title || "Untitled card"}
          listLabel={(list: string) => LANES.find(([k]) => k === list)?.[1]}
          onListsChange={commitMove}
          onMovingChange={setMoving}
        >
          {(state: { lists: TransferLists }) => (
            <For each={LANES}>
              {([key, label]) => (
                <section class="lane">
                  <h2>
                    {label}
                    <span class="count">{state.lists[key]?.length || ""}</span>
                  </h2>
                  <BoardList value={key} class="cards" aria-label={label}>
                    <For each={state.lists[key] ?? []}>
                      {(id) => (
                        <CardView
                          id={id}
                          card={cards().get(id)}
                          me={me.name}
                          peers={others()}
                          focus={focusNew() === id}
                          onEdit={(f) => edit(id, f)}
                          onRemove={() => remove(id)}
                          onFocus={(field) => setFocused(field ? { key: id, field } : undefined)}
                        />
                      )}
                    </For>
                  </BoardList>
                  <Button class="add" onClick={() => add(key)}>
                    + Add a card
                  </Button>
                </section>
              )}
            </For>
          )}
        </Board>
        <Overlay peers={others()} width={width()} cards={cards()} board={() => boardEl} />
      </div>

      <section class="about">
        <div>
          <h3>Try it</h3>
          <ol>
            <li>
              Open this page in <b>another browser</b>, or a private window: each is a device of its own. You see each other's
              pointers, and every card as it is dragged.
            </li>
            <li>
              <b>Type in the same card</b> in both at once: both keep what was typed.
            </li>
            <li>
              Turn the <b>relay off</b>, change the same cards in both, and turn it back on: they come to one board.
            </li>
          </ol>
        </div>
        <div>
          <h3>How it merges</h3>
          <ul>
            <li>
              Every card is a <b>row</b>; the board is a ZSP document of them, kept by each device and by the relay, a Rivet
              actor.
            </li>
            <li>
              <b>Texts</b> merge: what both typed is kept.
            </li>
            <li>
              <b>Fields</b> (lane, colour) take the later write, each on its own.
            </li>
            <li>
              <b>Order</b> merges as text does, and a card deleted stays deleted.
            </li>
            <li>
              <b>Pointers and drags</b> are calls between devices, at keystroke urgency, and kept nowhere.
            </li>
          </ul>
        </div>
      </section>
      <footer class="device">
        {me.name} · device {me.id.slice(0, 12)}… · relay through {props.space.relayUrl}
      </footer>
    </main>
  )
}

function Face(props: { name: string; color: string }) {
  return (
    <Tooltip>
      <TooltipTrigger render={(p: object) => <span {...p} class="face-trigger" tabindex="0" />}>
        <Avatar class="face" style={{ "--who": props.color }}>
          <AvatarFallback>{props.name.slice(0, 1)}</AvatarFallback>
        </Avatar>
      </TooltipTrigger>
      <TooltipContent>{props.name}</TooltipContent>
    </Tooltip>
  )
}

// A text field that shows the document's text as others change it, its caret staying where it was among what this one typed.
function keep(field: HTMLTextAreaElement | HTMLInputElement, value: string) {
  if (field.value === value) return
  if (document.activeElement !== field) {
    field.value = value
    field.dispatchEvent(new Event("ui-sdk:resize"))
    return
  }
  const old = field.value
  let p = 0
  while (p < old.length && p < value.length && old[p] === value[p]) p++
  let s = 0
  while (s < old.length - p && s < value.length - p && old[old.length - 1 - s] === value[value.length - 1 - s]) s++
  const at = (i: number) => (i <= p ? i : i >= old.length - s ? i + value.length - old.length : value.length - s)
  const a = field.selectionStart ?? 0
  const b = field.selectionEnd ?? 0
  const dir = field.selectionDirection ?? "none"
  field.value = value
  field.setSelectionRange(at(a), at(b), dir)
}

function TitleField(props: { value: string; onInput: (v: string) => void }) {
  let el!: HTMLInputElement
  let composing = false
  createEffect(
    () => props.value,
    (v) => {
      if (!composing && el) keep(el, v)
    },
  )
  return (
    <input
      ref={(e) => {
        el = e
        e.value = props.value
      }}
      class="title"
      aria-label="Board title"
      placeholder="Untitled board"
      spellcheck={false}
      onInput={() => !composing && props.onInput(el.value)}
      onCompositionStart={() => (composing = true)}
      onCompositionEnd={() => ((composing = false), props.onInput(el.value))}
    />
  )
}

function CardView(props: {
  id: string
  card?: CardState
  me: string
  peers: Peer[]
  focus: boolean
  onEdit: (f: (card: { [k: string]: any }) => void) => void
  onRemove: () => void
  onFocus: (field?: "title" | "body") => void
}) {
  const [flash, setFlash] = createSignal<string>()
  let timer: ReturnType<typeof setTimeout> | undefined
  let first = true
  createEffect(
    () => props.card,
    (card) => {
      if (first || !card) return void (first = false)
      if (card.by && card.by !== props.me) {
        setFlash(colorOf(card.by))
        clearTimeout(timer)
        timer = setTimeout(() => setFlash(undefined), 700)
      }
    },
  )
  const editing = (field: "title" | "body") => props.peers.find((p) => p.focus?.key === props.id && p.focus.field === field)
  const carried = () => props.peers.find((p) => p.drag?.key === props.id)
  const by = () => props.card?.by
  return (
    <BoardCard
      value={props.id}
      class="card"
      style={{
        "--stripe": COLORS[props.card?.color as keyof typeof COLORS] ?? "transparent",
        "--flash": flash() ?? "transparent",
        "--carrier": carried()?.color ?? "transparent",
      }}
      data-flash={flash() ? "" : undefined}
      data-carried={carried() ? "" : undefined}
    >
      <Field
        kind="title"
        value={props.card?.title ?? ""}
        placeholder="Title"
        peer={editing("title")}
        focus={props.focus}
        onInput={(v) => props.onEdit((c) => (c.title = v))}
        onFocus={props.onFocus}
      />
      <Field
        kind="body"
        value={props.card?.body ?? ""}
        placeholder="Details"
        peer={editing("body")}
        onInput={(v) => props.onEdit((c) => (c.body = v))}
        onFocus={props.onFocus}
      />
      <footer>
        <BoardHandle value={props.id} class="grip" aria-label={`Move ${props.card?.title || "card"}`}>
          <svg viewBox="0 0 12 12" aria-hidden="true">
            <circle cx="4" cy="3" r="1" />
            <circle cx="8" cy="3" r="1" />
            <circle cx="4" cy="6" r="1" />
            <circle cx="8" cy="6" r="1" />
            <circle cx="4" cy="9" r="1" />
            <circle cx="8" cy="9" r="1" />
          </svg>
        </BoardHandle>
        <Show when={carried() !== undefined}>
          <span class="by">{carried()?.name} is moving it</span>
        </Show>
        <Show when={!carried() && by()}>
          {(name) => (
            <span class="by">
              <span class="dot" style={{ background: colorOf(name()) }} />
              {name() === props.me ? "you" : name()}
            </span>
          )}
        </Show>
        <span class="tools">
          <For each={Object.entries(COLORS)}>
            {([name, hex]) => (
              <button
                type="button"
                class="swatch"
                style={{ background: hex }}
                aria-label={`Colour ${name}`}
                aria-pressed={String(props.card?.color === name) as "true" | "false"}
                onClick={() => props.onEdit((c) => (c.color = c.color === name ? undefined : name))}
              />
            )}
          </For>
          <Button class="delete" aria-label="Delete card" onClick={props.onRemove}>
            <svg viewBox="0 0 12 12" aria-hidden="true">
              <path d="M3 3l6 6M9 3l-6 6" />
            </svg>
          </Button>
        </span>
      </footer>
    </BoardCard>
  )
}

function Field(props: {
  kind: "title" | "body"
  value: string
  placeholder: string
  peer?: Peer
  focus?: boolean
  onInput: (v: string) => void
  onFocus: (field?: "title" | "body") => void
}) {
  let el: HTMLTextAreaElement | undefined
  let composing = false
  createEffect(
    () => props.value,
    (v) => {
      if (!composing && el) keep(el, v)
    },
  )
  createEffect(
    () => props.focus,
    (f) => {
      if (f && el) requestAnimationFrame(() => el?.focus())
    },
  )
  return (
    <div class="field" data-kind={props.kind} style={{ "--peer": props.peer?.color ?? "transparent" }} data-peer={props.peer ? "" : undefined}>
      <Textarea
        ref={(e: HTMLTextAreaElement) => {
          el = e
          e.value = props.value
        }}
        autoResize
        rows={1}
        aria-label={props.kind === "title" ? "Title" : "Details"}
        placeholder={props.placeholder}
        spellcheck={false}
        onInput={() => el && !composing && props.onInput(el.value)}
        onCompositionStart={() => (composing = true)}
        onCompositionEnd={() => {
          composing = false
          if (el) props.onInput(el.value)
        }}
        onFocus={() => props.onFocus(props.kind)}
        onBlur={() => props.onFocus(undefined)}
        onKeyDown={(e: KeyboardEvent) => {
          if (props.kind === "title" && e.key === "Enter") {
            e.preventDefault()
            ;(el?.closest("article")?.querySelector('[data-kind="body"] textarea') as HTMLElement | null)?.focus()
          }
        }}
      />
      <Show when={props.peer !== undefined}>
        <span class="tag">{props.peer?.name}</span>
      </Show>
    </div>
  )
}

// Everyone else's pointer, and the card each carries, over the board: where each is on its own screen, as a share of the
// board's width and pixels down it.
function Overlay(props: { peers: Peer[]; width: number; cards: Map<string, CardState>; board: () => HTMLElement }) {
  const line = (p: Peer) => {
    const drag = p.drag
    if (!drag) return undefined
    const list = props.board().querySelector<HTMLElement>(`[data-slot="board-list"][data-value="${drag.to}"], [data-slot="board-list"][value="${drag.to}"]`)
      ?? [...props.board().querySelectorAll<HTMLElement>('[data-slot="board-list"]')].find((l) => l.getAttribute("aria-label") === LANES.find(([k]) => k === drag.to)?.[1])
    if (!list) return undefined
    const base = props.board().getBoundingClientRect()
    const items = [...list.querySelectorAll<HTMLElement>('[data-slot="board-card"]')].filter((c) => !c.dataset.carried)
    const r = list.getBoundingClientRect()
    const at = items[drag.index]?.getBoundingClientRect()
    const prev = items[drag.index - 1]?.getBoundingClientRect()
    const y = at ? at.top - 5 : prev ? prev.bottom + 3 : r.top + 2
    return { left: r.left - base.left, top: y - base.top, width: r.width }
  }
  return (
    <div class="overlay" aria-hidden="true">
      <For each={props.peers} keyed={(p: Peer) => p.key}>
        {(p) => {
          // Each peer's pointer and what it carries are made once, as it comes, and moved as it says where it is:
          // what it says comes as a new object each time, which must not make them anew.
          const drag = () => p().drag
          const at = createMemo(() => line(p()))
          const card = () => props.cards.get(drag()?.key ?? "")
          const cursor = mover()
          const ghost = mover()
          createEffect(
            () => [p().x, p().y, props.width] as const,
            ([x, y, w]) => (x === undefined ? cursor.reset() : cursor.to(x * w, y ?? 0)),
          )
          createEffect(
            () => [drag()?.gx, drag()?.gy, props.width] as const,
            ([gx, gy, w]) => (gx === undefined ? ghost.reset() : ghost.to(gx * w, gy ?? 0)),
          )
          onCleanup(() => {
            cursor.stop()
            ghost.stop()
          })
          return (
            <>
              <Show when={at() !== undefined}>
                <div
                  class="drop-line"
                  style={{ left: `${at()?.left ?? 0}px`, top: `${at()?.top ?? 0}px`, width: `${at()?.width ?? 0}px`, background: p().color }}
                />
              </Show>
              <Show when={drag()?.gx !== undefined}>
                <div
                  class="ghost"
                  ref={ghost.bind}
                  style={{
                    width: `${(drag()?.w ?? 0.3) * props.width}px`,
                    height: drag()?.h ? `${drag()?.h}px` : undefined,
                    "--who": p().color,
                    "--stripe": COLORS[card()?.color as keyof typeof COLORS] ?? "transparent",
                  }}
                >
                  <div class="ghost-title">{card()?.title || "Untitled card"}</div>
                  <Show when={!!card()?.body}>
                    <div class="ghost-body">{card()?.body}</div>
                  </Show>
                </div>
              </Show>
              <Show when={p().x !== undefined}>
                <div class="cursor" ref={cursor.bind} style={{ "--who": p().color }}>
                  <svg viewBox="0 0 16 16" aria-hidden="true">
                    <path d="M1 1l5.5 13 1.9-5.6L14 6.5z" />
                  </svg>
                  <span>{p().name}</span>
                </div>
              </Show>
            </>
          )
        }}
      </For>
    </div>
  )
}
