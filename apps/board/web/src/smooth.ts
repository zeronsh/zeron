// Others' pointers come as they are said, sixty times a second at best and unevenly on the way: each thing that shows one
// eases toward where it was last said to be, a frame at a time, rather than jumping there. One loop moves all of them,
// and only while any is still on its way.

const TAU = 40 // ms: how quickly it closes the gap, about two thirds of it in this long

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
  const k = 1 - Math.exp(-dt / TAU)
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
    /** Where it is to be. The first time, or after reset, it is put there at once. */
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
    /** It is not shown: whenever it is again, it starts where it is then said to be. */
    reset() {
      s.placed = false
      moving.delete(s)
    },
    /** The element it moves, as it is made. */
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
