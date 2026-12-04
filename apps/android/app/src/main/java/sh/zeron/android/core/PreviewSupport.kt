package sh.zeron.android.core

import uniffi.zeron_core.PreviewException
import uniffi.zeron_core.PreviewTarget

enum class PreviewFailure {
    DEVICE_OFFLINE,

    NO_SERVICE,

    NOT_ANSWERING,

    DIRECT_BLOCKED,

    WEBVIEW_UNSUPPORTED,
}

fun PreviewException.failure(): PreviewFailure = when (this) {
    is PreviewException.NoService -> PreviewFailure.NO_SERVICE
    is PreviewException.DeviceOffline -> PreviewFailure.DEVICE_OFFLINE
    is PreviewException.DirectUnavailable -> PreviewFailure.DIRECT_BLOCKED
}

fun PreviewException.isTransient(): Boolean = this !is PreviewException.NoService

const val PREVIEW_GRACE_MS = 8_000L

const val PREVIEW_DIAGNOSE_GRACE_MS = 4_000L

internal val PREVIEW_RETRY_MS = longArrayOf(500, 1_000, 1_500, 2_000, 3_000)

sealed interface PreviewResolution {
    data class Target(val target: PreviewTarget) : PreviewResolution
    data class Failed(val error: PreviewException) : PreviewResolution
}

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

fun isConnectionError(code: Int): Boolean = code in CONNECTION_ERRORS

private val CONNECTION_ERRORS = setOf(-1, -2, -5, -6, -7, -8)

fun isProxyRefusal(status: Int): Boolean = status == 400 || status == 502 || status == 504


private val URL_PARTS = Regex("^([A-Za-z][A-Za-z0-9+.-]*)://([^/?#]*)([^?#]*)(\\?[^#]*)?(#.*)?$")

internal class UrlParts(
    val scheme: String,
    val host: String,
    val port: Int?,
    val authority: String,
    val rest: String,
)

internal fun urlParts(url: String): UrlParts? {
    val m = URL_PARTS.matchEntire(url) ?: return null
    val (scheme, authority, path, query, fragment) = m.destructured
    if ('@' in authority) return null
    val colon = authority.lastIndexOf(':')
    val hasPort = colon >= 0 && !authority.endsWith("]") && authority.substring(colon + 1).let { it.isNotEmpty() && it.all(Char::isDigit) }
    val host = if (hasPort) authority.substring(0, colon) else authority
    if (host.isEmpty()) return null
    val port = if (hasPort) authority.substring(colon + 1).toIntOrNull() else null
    return UrlParts(scheme.lowercase(), host.lowercase(), port, authority, path + query + fragment)
}

fun rebasePreviewUrl(current: String?, target: PreviewTarget): String {
    val parts = current?.let(::urlParts) ?: return target.url
    if (parts.host != target.hostname.lowercase()) return target.url
    return "http://${target.hostname}:${target.proxyPort}${parts.rest}"
}

fun previewDisplayUrl(shown: String?, authorities: Map<String, String>): String {
    val parts = shown?.let(::urlParts) ?: return shown.orEmpty()
    val authority = authorities[parts.host] ?: return "${parts.host}${parts.rest}".trimEnd('/')
    return "$authority${parts.rest}".trimEnd('/')
}

fun previewAuthority(url: String): String? = urlParts(url)?.authority

fun previewPort(url: String): Int? = urlParts(url)?.port

fun isPreviewHostname(hostname: String): Boolean = Regex("^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$").matches(hostname)
