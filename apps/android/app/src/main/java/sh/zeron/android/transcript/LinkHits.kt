package sh.zeron.android.transcript

import uniffi.zeron_core.LinkHit
import uniffi.zeron_core.Scroller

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
