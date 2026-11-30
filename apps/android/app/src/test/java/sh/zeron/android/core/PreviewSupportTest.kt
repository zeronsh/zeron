package sh.zeron.android.core

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.zeron_core.PreviewException
import uniffi.zeron_core.PreviewTarget

class PreviewSupportTest {
    private fun target(port: Int = 49152, host: String = "mac.proj.localhost") =
        PreviewTarget(port.toUShort(), "http://$host:$port", host)

    /** A clock that only moves when [resolvePreview] pauses. */
    private class Clock {
        var now = 0L
        val pauses = mutableListOf<Long>()
        suspend fun pause(ms: Long) {
            pauses += ms
            now += ms
        }
    }

    private fun resolve(clock: Clock, graceMs: Long = PREVIEW_GRACE_MS, attempt: suspend () -> PreviewTarget) =
        runBlocking { resolvePreview(graceMs, { clock.now }, clock::pause, attempt) }

    @Test
    fun a_device_that_looks_offline_for_a_moment_is_waited_for() {
        val clock = Clock()
        var calls = 0
        val result = resolve(clock) {
            if (++calls < 3) throw PreviewException.DeviceOffline() else target()
        }
        assertEquals(PreviewResolution.Target(target()), result)
        assertEquals(3, calls)
        assertEquals(listOf(500L, 1_000L), clock.pauses)
    }

    @Test
    fun a_proxy_that_is_rebinding_is_waited_for() {
        val clock = Clock()
        var calls = 0
        val result = resolve(clock) {
            if (++calls < 2) throw PreviewException.DirectUnavailable() else target(50000)
        }
        assertEquals(PreviewResolution.Target(target(50000)), result)
    }

    @Test
    fun a_port_with_no_service_is_final_at_once() {
        val clock = Clock()
        var calls = 0
        val result = resolve(clock) {
            calls++
            throw PreviewException.NoService()
        }
        assertTrue((result as PreviewResolution.Failed).error is PreviewException.NoService)
        assertEquals(1, calls)
        assertTrue(clock.pauses.isEmpty())
    }

    @Test
    fun an_offline_device_is_shown_only_after_the_grace() {
        val clock = Clock()
        var calls = 0
        val result = resolve(clock) {
            calls++
            throw PreviewException.DeviceOffline()
        }
        assertTrue((result as PreviewResolution.Failed).error is PreviewException.DeviceOffline)
        // 0.5 + 1 + 1.5 + 2 + 3 s, the last pause cut to what is left.
        assertEquals(PREVIEW_GRACE_MS, clock.pauses.sum())
        assertEquals(clock.pauses.size + 1, calls)
    }

    @Test
    fun the_last_pause_never_runs_past_the_grace() {
        val clock = Clock()
        resolve(clock, graceMs = 700) { throw PreviewException.DeviceOffline() }
        assertEquals(listOf(500L, 200L), clock.pauses)
    }

    @Test
    fun something_unexpected_counts_as_the_direct_path_being_unavailable() {
        val clock = Clock()
        val result = resolve(clock, graceMs = 0) { throw IllegalStateException("boom") }
        assertTrue((result as PreviewResolution.Failed).error is PreviewException.DirectUnavailable)
    }

    @Test
    fun each_error_has_its_own_cause() {
        assertEquals(PreviewFailure.NO_SERVICE, PreviewException.NoService().failure())
        assertEquals(PreviewFailure.DEVICE_OFFLINE, PreviewException.DeviceOffline().failure())
        assertEquals(PreviewFailure.DIRECT_BLOCKED, PreviewException.DirectUnavailable().failure())
        assertFalse(PreviewException.NoService().isTransient())
        assertTrue(PreviewException.DeviceOffline().isTransient())
        assertTrue(PreviewException.DirectUnavailable().isTransient())
    }

    @Test
    fun connection_errors_are_the_webviews_connect_family() {
        // ERROR_CONNECT, ERROR_TIMEOUT, ERROR_IO, ERROR_HOST_LOOKUP, ERROR_UNKNOWN.
        for (code in listOf(-6, -8, -7, -2, -1)) assertTrue("$code", isConnectionError(code))
        // ERROR_REDIRECT_LOOP, ERROR_BAD_URL, ERROR_UNSUPPORTED_SCHEME.
        for (code in listOf(-9, -12, -10)) assertFalse("$code", isConnectionError(code))
        assertTrue(isProxyRefusal(502))
        assertTrue(isProxyRefusal(504))
        assertFalse(isProxyRefusal(500))
        assertFalse(isProxyRefusal(404))
    }

    @Test
    fun a_moved_proxy_reloads_the_page_where_it_was() {
        val next = target(50001)
        assertEquals(
            "http://mac.proj.localhost:50001/a/b%20c?x=1&y=%2F#frag",
            rebasePreviewUrl("http://mac.proj.localhost:49152/a/b%20c?x=1&y=%2F#frag", next),
        )
        assertEquals("http://mac.proj.localhost:50001", rebasePreviewUrl("http://MAC.proj.localhost:49152", next))
    }

    @Test
    fun a_page_that_is_not_on_the_service_loads_the_targets_own_url() {
        val next = target(50001)
        assertEquals(next.url, rebasePreviewUrl(null, next))
        assertEquals(next.url, rebasePreviewUrl("about:blank", next))
        assertEquals(next.url, rebasePreviewUrl("http://other.proj.localhost:49152/x", next))
    }

    @Test
    fun the_address_bar_shows_the_link_not_the_proxy() {
        val authorities = mapOf("mac.proj.localhost" to "localhost:3000")
        assertEquals("localhost:3000", previewDisplayUrl("http://mac.proj.localhost:49152/", authorities))
        assertEquals("localhost:3000/a/b?x=1", previewDisplayUrl("http://mac.proj.localhost:49152/a/b?x=1", authorities))
        // A host the link never named shows as it is, without the phone's port.
        assertEquals("api.proj.localhost/x", previewDisplayUrl("http://api.proj.localhost:49152/x", authorities))
        assertEquals("", previewDisplayUrl(null, authorities))
    }

    @Test
    fun urls_are_taken_apart_as_written() {
        val p = urlParts("http://Mac.Proj.localhost:49152/a?b#c")!!
        assertEquals("http", p.scheme)
        assertEquals("mac.proj.localhost", p.host)
        assertEquals(49152, p.port)
        assertEquals("/a?b#c", p.rest)
        assertEquals(3000, previewPort("http://localhost:3000"))
        assertNull(previewPort("http://localhost"))
        assertEquals("[::1]:3000", previewAuthority("http://[::1]:3000/x"))
        assertNull(urlParts("http://user:pw@localhost:3000/"))
        assertNull(urlParts("about:blank"))
        assertNull(urlParts("not a url"))
    }

    @Test
    fun only_plain_hostnames_become_proxy_rules() {
        assertTrue(isPreviewHostname("mac.proj.localhost"))
        assertTrue(isPreviewHostname("my-mac.proj-2.localhost"))
        assertFalse(isPreviewHostname("*.localhost"))
        assertFalse(isPreviewHostname("a b.localhost"))
        assertFalse(isPreviewHostname("-a.localhost"))
        assertFalse(isPreviewHostname(""))
    }
}
