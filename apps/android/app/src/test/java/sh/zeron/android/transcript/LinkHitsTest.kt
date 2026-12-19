package sh.zeron.android.transcript

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.zeron_core.LinkHit
import uniffi.zeron_core.Scroller

class LinkHitsTest {
    private val table = Scroller(x = 16f, y = 100f, w = 300f, h = 80f, contentWidth = 900f)
    private val inCell = LinkHit(x = 520f, y = 30f, w = 60f, h = 18f, url = "https://example.com/cell", scroller = 0u)
    private val inText = LinkHit(x = 16f, y = 20f, w = 80f, h = 18f, url = "https://example.com/text", scroller = null)

    @Test fun aLinkInAnUnscrolledTableCellOpens() {
        val near = LinkHit(x = 40f, y = 30f, w = 60f, h = 18f, url = "https://example.com/near", scroller = 0u)
        assertEquals("https://example.com/near", LinkHits.urlAt(listOf(near), listOf(table), listOf(0f), 70f, 138f))
    }

    @Test fun aScrolledTablesLinkIsFoundWhereItIsNow() {
        assertEquals("https://example.com/cell", LinkHits.urlAt(listOf(inCell), listOf(table), listOf(400f), 160f, 140f))
        assertNull(LinkHits.urlAt(listOf(inCell), listOf(table), listOf(400f), 536f, 140f))
    }

    @Test fun aTapOutsideTheViewportNeverReachesALinkInsideIt() {
        assertNull(LinkHits.urlAt(listOf(inCell), listOf(table), listOf(0f), 330f, 140f))
        assertNull(LinkHits.urlAt(listOf(inCell), listOf(table), listOf(400f), 160f, 60f))
    }

    @Test fun ordinaryTextLinksStillOpen() {
        assertEquals("https://example.com/text", LinkHits.urlAt(listOf(inText), listOf(table), listOf(0f), 50f, 28f))
        assertNull(LinkHits.urlAt(listOf(inText), listOf(table), listOf(0f), 50f, 200f))
    }
}
