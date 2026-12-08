
const EASE_MS = 40

type State = { el?: HTMLElement; x: number; y: number; tx: number; ty: number; placed: boolean }
const moving = new Set<State>()
let frame = 0
let last = 0

const put = (s: State) => {
  if (s.el) s.el.style.transform = `translate3d(${s.x}px, ${s.y}px, 0)`
}

function tick(now: number) {
  const dt = Math.min(64, now - (last || now - 16))
  last = now
  const k = 1 - Math.exp(-dt / EASE_MS)
  for (const s of moving) {
    const dx = s.tx - s.x
    const dy = s.ty - s.y
    if (Math.abs(dx) < 0.25 && Math.abs(dy) < 0.25) {
      s.x = s.tx
      s.y = s.ty
      moving.delete(s)
    } else {
      s.x += dx * k
      s.y += dy * k
    }
    put(s)
  }
  frame = moving.size > 0 ? requestAnimationFrame(tick) : 0
  if (!frame) last = 0
}

export function mover() {
  const s: State = { x: 0, y: 0, tx: 0, ty: 0, placed: false }
  return {
    to(x: number, y: number) {
      s.tx = x
      s.ty = y
      if (!s.placed) {
        s.placed = true
        s.x = x
        s.y = y
        put(s)
        return
      }
      moving.add(s)
      if (!frame) frame = requestAnimationFrame(tick)
    },
    reset() {
      s.placed = false
      moving.delete(s)
    },
    bind: (el: HTMLElement) => {
      s.el = el
      put(s)
    },
    stop() {
      moving.delete(s)
      s.el = undefined
    },
  }
}
