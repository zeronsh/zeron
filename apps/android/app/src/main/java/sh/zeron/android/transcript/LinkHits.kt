package sh.zeron.android.transcript

import uniffi.zeron_core.LinkHit
import uniffi.zeron_core.Scroller

/**
 * Which link a tap lands on. Links in a scrolling viewport (a wide table, a code block) are positioned in that
 * viewport's content coordinates, so a tap is first moved into them: minus the viewport's origin, plus how far it is
 * scrolled. A tap outside the viewport (it clips its content) never reaches one of its links.
 * [x], [y] and [scrollX] are in dp, in the row's coordinates.
 */
object LinkHits {
    fun urlAt(links: List<LinkHit>, scrollers: List<Scroller>, scrollX: List<Float>, x: Float, y: Float): String? {
        for (l in links) {
            val s = l.scroller
            val (px, py) = if (s == null) {
                x to y
            } else {
                val v = scrollers.getOrNull(s.toInt()) ?: continue
                if (x < v.x || x > v.x + v.w || y < v.y || y > v.y + v.h) continue
                (x - v.x + scrollX.getOrElse(s.toInt()) { 0f }) to (y - v.y)
            }
            if (px >= l.x - 4 && px <= l.x + l.w + 4 && py >= l.y - 2 && py <= l.y + l.h + 2) return l.url
        }
        return null
    }
}
