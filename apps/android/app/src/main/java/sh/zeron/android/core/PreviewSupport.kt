package sh.zeron.android.core

import uniffi.zeron_core.PreviewException
import uniffi.zeron_core.PreviewTarget

/**
 * Why a localhost preview cannot be shown, by cause (plan §14 "Localhost trên
 * mobile" 4, §11): each has its own words and its own remedy.
 */
enum class PreviewFailure {
    /** The computer running the chat is not reachable at all. */
    DEVICE_OFFLINE,

    /** No service listens on that port any more (the dev server stopped or moved). */
    NO_SERVICE,

    /** The computer is there, the direct link works, but the page did not answer. */
    NOT_ANSWERING,

    /** The direct (P2P) connection cannot be made on this network; there is no relay. */
    DIRECT_BLOCKED,

    /** This device's WebView cannot be pointed at a proxy. */
    WEBVIEW_UNSUPPORTED,
}

fun PreviewException.failure(): PreviewFailure = when (this) {
    is PreviewException.NoService -> PreviewFailure.NO_SERVICE
    is PreviewException.DeviceOffline -> PreviewFailure.DEVICE_OFFLINE
    is PreviewException.DirectUnavailable -> PreviewFailure.DIRECT_BLOCKED
}

/**
 * Answers that can be wrong for a few seconds: right after signaling
 * reconnects the room's catalogs have not arrived (`DeviceOffline`), and a
 * dead proxy listener is rebound on a new port after a short delay
 * (`DirectUnavailable`). `NoService` is the catalog's own word.
 */
fun PreviewException.isTransient(): Boolean = this !is PreviewException.NoService

/** How long a transient answer is retried before it is shown as the cause. */
const val PREVIEW_GRACE_MS = 8_000L

/** A shorter wait for the diagnosis after a page failed to load. */
const val PREVIEW_DIAGNOSE_GRACE_MS = 4_000L

/** Pauses between retries; the last repeats. An app resume or network change cuts a pause short. */
internal val PREVIEW_RETRY_MS = longArrayOf(500, 1_000, 1_500, 2_000, 3_000)

/** What [resolvePreview] came to. */
sealed interface PreviewResolution {
    data class Target(val target: PreviewTarget) : PreviewResolution
    data class Failed(val error: PreviewException) : PreviewResolution
}

/**
 * `preview_target`, retried while its answer may still be wrong
 * ([isTransient]) for at most `graceMs`: the final error is only returned once
 * the grace is spent. `pause(ms)` waits, and may return early when the app came
 * back to the foreground or the network changed. `attempt` throws what the
 * core throws; anything that is not a [PreviewException] counts as the direct
 * path being unavailable (never a crash).
 */
suspend fun resolvePreview(
    graceMs: Long,
    now: () -> Long,
    pause: suspend (ms: Long) -> Unit,
    attempt: suspend () -> PreviewTarget,
): PreviewResolution {
    val started = now()
    var tries = 0
    while (true) {
        val error: PreviewException = try {
            return PreviewResolution.Target(attempt())
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: PreviewException) {
            e
        } catch (e: Exception) {
            PreviewException.DirectUnavailable()
        }
        val left = graceMs - (now() - started)
        if (!error.isTransient() || left <= 0) return PreviewResolution.Failed(error)
        pause(minOf(PREVIEW_RETRY_MS[minOf(tries, PREVIEW_RETRY_MS.lastIndex)], left))
        tries++
    }
}

/** Whether a WebView error code on the main frame is a failure to connect through the proxy. */
fun isConnectionError(code: Int): Boolean = code in CONNECTION_ERRORS

// WebViewClient.ERROR_UNKNOWN, ERROR_HOST_LOOKUP, ERROR_PROXY_AUTHENTICATION,
// ERROR_CONNECT, ERROR_IO, ERROR_TIMEOUT (the constants are not available to
// plain unit tests).
private val CONNECTION_ERRORS = setOf(-1, -2, -5, -6, -7, -8)

/** A proxy's own answers for a request it refused or could not carry out (`400`, `502`) and its timeout. */
fun isProxyRefusal(status: Int): Boolean = status == 400 || status == 502 || status == 504

// ── URLs ───────────────────────────────────────────────────────────────────

private val URL_PARTS = Regex("^([A-Za-z][A-Za-z0-9+.-]*)://([^/?#]*)([^?#]*)(\\?[^#]*)?(#.*)?$")

/** A URL taken apart as written (path, query and fragment stay percent-encoded). */
internal class UrlParts(
    val scheme: String,
    val host: String,
    val port: Int?,
    val authority: String,
    /** Path, query and fragment, as written. */
    val rest: String,
)

internal fun urlParts(url: String): UrlParts? {
    val m = URL_PARTS.matchEntire(url) ?: return null
    val (scheme, authority, path, query, fragment) = m.destructured
    // Userinfo never belongs to a preview; a URL that carries one is not parsed.
    if ('@' in authority) return null
    val colon = authority.lastIndexOf(':')
    val hasPort = colon >= 0 && !authority.endsWith("]") && authority.substring(colon + 1).let { it.isNotEmpty() && it.all(Char::isDigit) }
    val host = if (hasPort) authority.substring(0, colon) else authority
    if (host.isEmpty()) return null
    val port = if (hasPort) authority.substring(colon + 1).toIntOrNull() else null
    return UrlParts(scheme.lowercase(), host.lowercase(), port, authority, path + query + fragment)
}

/**
 * Where the page currently shown at `current` lives once the proxy moved to
 * `target`: the same path, query and fragment on the target's host and port.
 * `current` on another host (or unreadable) loads the target's own URL.
 */
fun rebasePreviewUrl(current: String?, target: PreviewTarget): String {
    val parts = current?.let(::urlParts) ?: return target.url
    if (parts.host != target.hostname.lowercase()) return target.url
    return "http://${target.hostname}:${target.proxyPort}${parts.rest}"
}

/**
 * What the address bar says: the page as the agent's link named it
 * (`localhost:3000/path`), not the phone's `<device>.<project>.localhost:<proxy
 * port>`. `authorities` maps a preview hostname to the authority of the link
 * that resolved to it.
 */
fun previewDisplayUrl(shown: String?, authorities: Map<String, String>): String {
    val parts = shown?.let(::urlParts) ?: return shown.orEmpty()
    val authority = authorities[parts.host] ?: return "${parts.host}${parts.rest}".trimEnd('/')
    return "$authority${parts.rest}".trimEnd('/')
}

/** The `host:port` of a link as written, for [previewDisplayUrl]'s map and for the failure texts. */
fun previewAuthority(url: String): String? = urlParts(url)?.authority

/** `localhost:3000`'s port, or null (the failure texts name it). */
fun previewPort(url: String): Int? = urlParts(url)?.port

/** A proxy-rule-safe, lower-case hostname: labels of letters, digits and hyphens. */
fun isPreviewHostname(hostname: String): Boolean = Regex("^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$").matches(hostname)
