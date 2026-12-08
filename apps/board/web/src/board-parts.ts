import {
  createChange,
  createTransfer,
  definePrimitive,
  type TransferDraft,
  type TransferLists,
} from "@ui-sdk/core"
import { createParts } from "@ui-sdk/solid/primitive"

// A board of lists of cards, moved between them by pointer or keyboard: createTransfer, controlled by the document.
type BoardOptions = {
  lists?: TransferLists
  onListsChange?: (lists: TransferLists, details: { key: string; from: string; to: string; index: number }) => void
  onMovingChange?: (moving: TransferDraft | null) => void
  order?: string[]
  label?: (key: string) => string | undefined
  listLabel?: (list: string) => string | undefined
}

const editable = (event: Event) => (event.target as Element | null)?.closest("textarea, input, button, [contenteditable]") != null

const board = definePrimitive({
  name: "board",
  options: {
    lists: "value",
    onListsChange: "callback",
    onMovingChange: "callback",
    order: "value",
    label: "value",
    listLabel: "value",
  },
  controlled: ["lists"],
  state: (options: BoardOptions) => ({ lists: options.lists ?? {}, moving: null as TransferDraft | null }),
  sync: (options) => (options.lists === undefined ? {} : { lists: options.lists }),
  api: (context) => {
    const change = createChange(context)
    let moving: TransferDraft | null = null
    const unsubscribe = context.store.subscribe(() => {
      const next = context.store.get().moving
      if (next === moving) return
      moving = next
      context.options().onMovingChange?.(next)
    })
    context.onDestroy(unsubscribe)
    return {
      transfer: createTransfer(context, {
        key: "lists",
        draft: "moving",
        set: (value, details) => change("lists", value, details),
        order: () => context.options().order ?? Object.keys(context.store.get().lists),
        label: (key) => context.options().label?.(key),
        listLabel: (list) => context.options().listLabel?.(list),
        createAutoScroll: false,
      }),
    }
  },
  slots: (slot) => ({
    root: slot<{}, { lists: TransferLists }>({
      state: (state, { api }) => ({ lists: api.transfer.lists(state) }),
    }),
    list: slot<{ value: string }>({
      props: { value: "string" },
      role: "list",
      bind: (el, { api, key }) => api.transfer.bindList(el, key),
    }),
    card: slot<{ value: string }, { moving: boolean; dragging: boolean }>({
      props: { value: "string" },
      role: "listitem",
      state: (state, { api, key }) => ({ moving: api.transfer.moving(state, key), dragging: api.transfer.dragging(state, key) }),
      attrs: (state, { api, key }) => ({
        "data-moving": api.transfer.moving(state, key) ? "" : undefined,
        "data-dragging": api.transfer.dragging(state, key) ? "" : undefined,
      }),
      on: {
        // A press on the card's own text is for editing it: anywhere else, it picks the card up.
        pointerdown: (event, { api, key }) => {
          if (!editable(event)) api.transfer.pointerdown(event as PointerEvent, key)
        },
      },
      bind: (el, { api, key }) => api.transfer.bindItem(el, key),
    }),
    handle: slot<{ value: string }>({
      props: { value: { kind: "string", from: "card", required: true } },
      role: "button",
      focus: "native",
      press: { none: "Space and Enter pick the card up, in keydown." },
      attrs: (_state, { key, api }) => ({ type: "button", style: "touch-action:none" }),
      on: {
        keydown: (event, { api, key }) => void api.transfer.keydown(event as KeyboardEvent, key),
        pointerdown: (event, { api, key }) => api.transfer.pointerdown(event as PointerEvent, key),
      },
    }),
  }),
})

const { Root: Board, List: BoardList, Card: BoardCard, Handle: BoardHandle } = createParts(board, {
  root: "div",
  list: "div",
  card: "article",
  handle: "button",
})

export { Board, BoardCard, BoardHandle, BoardList }
export type { TransferDraft, TransferLists }
