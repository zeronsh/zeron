package sh.zeron.android.core

import android.content.Context
import androidx.core.content.ContextCompat
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine

object PreviewProxyOverride {
    private var holders = 0

    fun supported(): Boolean = WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)

    fun acquire() {
        holders++
    }

    fun release(context: Context): Boolean {
        holders = maxOf(0, holders - 1)
        if (holders > 0) return false
        if (WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) {
            ProxyController.getInstance().clearProxyOverride(ContextCompat.getMainExecutor(context)) {}
        }
        return true
    }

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
        val builder = ProxyConfig.Builder().addProxyRule("http://127.0.0.1:$proxyPort").removeImplicitRules()
        if (WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE_REVERSE_BYPASS)) {
            builder.setReverseBypassEnabled(true)
            if (isPreviewHostname(hostname)) builder.addBypassRule(hostname)
            for (rule in LOOPBACK) builder.addBypassRule(rule)
        }
        return builder.build()
    }

    private val LOOPBACK = listOf(
        "localhost", "*.localhost", "localhost.", "*.localhost.",
        "127.0.0.1/8", "[::1]", "[::]", "0.0.0.0",
    )
}
