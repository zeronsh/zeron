package sh.zeron.android.core

import android.content.Context
import androidx.core.content.ContextCompat
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine

/**
 * Points the app's WebViews at this phone's preview proxy (`ViewerProxy`, the
 * HTTP CONNECT listener on 127.0.0.1 — plan §14 "Localhost trên mobile").
 *
 * **`ProxyController` is process-wide.** One override serves every WebView in
 * the app, there is no per-WebView proxy on Android (iOS scopes it to one
 * data store). It is set while a preview screen is open and cleared when the
 * last one closes ([acquire]/[release]); the app has no other WebView today
 * (web links open in Custom Tabs, which run in the browser's process and are
 * not touched), but one added later would be proxied for as long as a preview
 * is open. What goes through the proxy is limited to loopback names, so that
 * WebView's other hosts still connect directly — where the WebView supports
 * `PROXY_OVERRIDE_REVERSE_BYPASS`. Without it every request of the process
 * goes through the proxy, which refuses (400/502) whatever is not a catalog
 * preview host, so other hosts fail (the preview itself still works).
 *
 * Main thread only.
 */
object PreviewProxyOverride {
    private var holders = 0

    /** Whether this WebView can be given a proxy at all. */
    fun supported(): Boolean = WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)

    /** A preview screen opened: the override stays until every holder [release]d. */
    fun acquire() {
        holders++
    }

    /**
     * A preview screen closed; the last one clears the override. True when it
     * was the last (nothing of the process's WebView state is in use then).
     */
    fun release(context: Context): Boolean {
        holders = maxOf(0, holders - 1)
        if (holders > 0) return false
        if (WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) {
            ProxyController.getInstance().clearProxyOverride(ContextCompat.getMainExecutor(context)) {}
        }
        return true
    }

    /**
     * Route preview traffic through 127.0.0.1:`proxyPort`; returns once the
     * WebView applies it (loading earlier may still use the old setting), false
     * if this WebView cannot (or rejects the rules).
     */
    suspend fun apply(context: Context, proxyPort: Int, hostname: String): Boolean {
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) return false
        return suspendCancellableCoroutine { cont ->
            try {
                ProxyController.getInstance().setProxyOverride(config(proxyPort, hostname), ContextCompat.getMainExecutor(context)) {
                    if (cont.isActive) cont.resume(true)
                }
            } catch (e: IllegalArgumentException) {
                if (cont.isActive) cont.resume(false)
            }
        }
    }

    private fun config(proxyPort: Int, hostname: String): ProxyConfig {
        // HTTP CONNECT (not SOCKS): `http://` is also the default scheme of a rule.
        val builder = ProxyConfig.Builder().addProxyRule("http://127.0.0.1:$proxyPort").removeImplicitRules()
        if (WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE_REVERSE_BYPASS)) {
            // Reversed: only what the bypass list names goes to the proxy. The
            // service's own host, and every other loopback name — which the
            // proxy then refuses. (A DNS name that only resolves to loopback,
            // `ip6-localhost` or `127.0.0.1.nip.io`, is no loopback name here and
            // connects directly, as in any browser.)
            builder.setReverseBypassEnabled(true)
            if (isPreviewHostname(hostname)) builder.addBypassRule(hostname)
            for (rule in LOOPBACK) builder.addBypassRule(rule)
        }
        return builder.build()
    }

    private val LOOPBACK = listOf(
        "localhost", "*.localhost", "localhost.", "*.localhost.", // a trailing dot names the same host
        "127.0.0.1/8", "[::1]", "[::]", "0.0.0.0",
    )
}
