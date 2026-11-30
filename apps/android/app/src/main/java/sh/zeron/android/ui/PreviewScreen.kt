package sh.zeron.android.ui

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.graphics.Bitmap
import android.net.Uri
import android.os.SystemClock
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import sh.zeron.android.core.AppModel
import sh.zeron.android.core.PREVIEW_DIAGNOSE_GRACE_MS
import sh.zeron.android.core.PREVIEW_GRACE_MS
import sh.zeron.android.core.PreviewFailure
import sh.zeron.android.core.PreviewProxyOverride
import sh.zeron.android.core.PreviewResolution
import sh.zeron.android.core.failure
import sh.zeron.android.core.isConnectionError
import sh.zeron.android.core.isProxyRefusal
import sh.zeron.android.core.previewAuthority
import sh.zeron.android.core.previewDisplayUrl
import sh.zeron.android.core.rebasePreviewUrl
import sh.zeron.android.core.resolvePreview
import sh.zeron.android.core.urlParts
import sh.zeron.android.design.ZIcon
import sh.zeron.android.design.ZIcons
import uniffi.zeron_core.CoreClient
import uniffi.zeron_core.LinkKind
import uniffi.zeron_core.PreviewTarget
import uniffi.zeron_core.classifyLink

/** What the preview screen is doing. */
sealed interface PreviewStatus {
    /** Finding the service (retrying while the answer may still be wrong), or checking after a failed load. */
    data object Connecting : PreviewStatus

    /** The page is up. */
    data object Live : PreviewStatus

    /** Why it can't be shown. */
    data class Failed(val failure: PreviewFailure) : PreviewStatus
}

/** The WebView is to load `url`; a new token is a new request even for the same URL. */
class PreviewLoad(val url: String, val token: Int)

/**
 * The state behind the preview screen (plan §14 "Localhost trên mobile" 3–4):
 * which target the WebView's proxy points at, what it should load, and why it
 * cannot when it cannot.
 *
 * The phone's proxy port is only ever what `preview_target` says, and it can
 * change (the listener was rebound after the app was suspended or its socket
 * died): so the target is asked for again when the app returns to the
 * foreground, when the network changes, and when the page fails to load through
 * the proxy; a new port reconfigures the proxy and reloads the page where it was.
 * `DeviceOffline` and `DirectUnavailable` can be wrong for a few seconds after
 * signaling reconnects or the proxy rebinds, so they are retried for a grace
 * period before they are shown ([resolvePreview]). Main thread only.
 */
@Stable
class PreviewController(
    private val core: CoreClient,
    private val chatId: String,
    private val original: String,
    private val scope: CoroutineScope,
) {
    var status by mutableStateOf<PreviewStatus>(PreviewStatus.Connecting)
        private set

    /** What the proxy is pointed at now. */
    var target by mutableStateOf<PreviewTarget?>(null)
        private set

    /** The page the WebView is to load; null until there is a target. */
    var load by mutableStateOf<PreviewLoad?>(null)
        private set

    /** Bumped to build the WebView anew (its renderer died). */
    var generation by mutableIntStateOf(0)
        private set

    /** The page shown, as the WebView reports it (the phone's proxy URL). */
    var pageUrl by mutableStateOf<String?>(null)
        private set
    var progress by mutableIntStateOf(0)
    var canGoBack by mutableStateOf(false)
    var canGoForward by mutableStateOf(false)

    /** Preview hostname → `host:port` of the link that resolved to it, for the address bar. */
    private val authorities = HashMap<String, String>()
    private val kicks = Channel<Unit>(Channel.CONFLATED)
    private var job: Job? = null
    private var recheckJob: Job? = null
    private var tokens = 0
    private var baseline = 0uL
    private var portSwitches = 0
    private var errored = false
    private var diagnosing = false

    /** The link as the agent wrote it, without its scheme. */
    val label: String get() = previewAuthority(original) ?: original

    /** What the address bar says. */
    val address: String
        get() {
            val shown = pageUrl ?: return original.substringAfter("://").trimEnd('/')
            return previewDisplayUrl(shown, authorities)
        }

    fun start() = connect(original, quiet = false)

    /** Retry / reload: look the target up again (the port may have moved) and load the page again. */
    fun retry() {
        if (status == PreviewStatus.Failed(PreviewFailure.WEBVIEW_UNSUPPORTED)) return
        connect(currentOrOriginal(), quiet = status == PreviewStatus.Live)
    }

    fun unsupported() = fail(PreviewFailure.WEBVIEW_UNSUPPORTED)

    // Calls rather than assignments: they stand as the branch of a `when` in any position.
    private fun fail(failure: PreviewFailure) {
        status = PreviewStatus.Failed(failure)
    }

    private fun live() {
        status = PreviewStatus.Live
    }

    /** The WebView refused the proxy rules. */
    fun proxyRejected() = unsupported()

    /** The app came back to the foreground (the core rebinds a dead listener, on a new port, at once). */
    fun onForeground() = environmentChanged()

    /** The network changed: the direct link is re-made, the proxy may have moved. */
    fun onNetworkChanged() = environmentChanged()

    private fun environmentChanged() {
        kicks.trySend(Unit)
        when (status) {
            is PreviewStatus.Failed -> retry()
            PreviewStatus.Live -> recheck()
            PreviewStatus.Connecting -> {}
        }
    }

    /** A link inside the page to another loopback address (or another port of the proxy): resolve it, then load it. */
    fun navigate(url: String) {
        job?.cancel()
        job = scope.launch {
            when (val r = resolve(url, PREVIEW_DIAGNOSE_GRACE_MS)) {
                is PreviewResolution.Target -> {
                    portSwitches = 0
                    show(r.target, url, r.target.url, reload = true)
                }
                is PreviewResolution.Failed -> fail(r.error.failure())
            }
        }
    }

    /** Whether `url` is already served by what the proxy is pointed at. */
    fun isCurrentOrigin(url: String): Boolean {
        val t = target ?: return false
        val p = urlParts(url) ?: return false
        return p.scheme == "http" && p.host == t.hostname.lowercase() && p.port == t.proxyPort.toInt()
    }

    // ── what the WebView reports ──────────────────────────────────────────

    fun pageStarted(url: String?) {
        errored = false
        baseline = core.previewNetworkFailures()
        if (url != null && url.startsWith("http")) pageUrl = url
        if (status == PreviewStatus.Connecting && !diagnosing) status = PreviewStatus.Live
    }

    fun pageFinished(url: String?) {
        if (url != null && url.startsWith("http")) pageUrl = url
        if (!errored) portSwitches = 0
    }

    fun historyChanged(url: String?) {
        if (url != null && url.startsWith("http")) pageUrl = url
    }

    /** The main frame failed to load, with the WebView's error code. */
    fun pageFailed(code: Int) {
        errored = true
        // A connection that couldn't be made: find out why. Anything else
        // (a redirect loop, a bad URL) is the page's own.
        if (isConnectionError(code)) diagnose(hard = true) else if (status !is PreviewStatus.Failed) fail(PreviewFailure.NOT_ANSWERING)
    }

    /**
     * The main frame answered with the proxy's own refusal (`400`, `502`, `504`)
     * — or a dev server's: only a diagnosis that finds the link at fault hides it.
     */
    fun pageRefused() = diagnose(hard = false)

    /** The WebView's renderer died: build it anew where the page was. */
    fun rendererGone() {
        load = null
        generation++
        retry()
    }

    // ── resolving ─────────────────────────────────────────────────────────

    private fun currentOrOriginal(): String {
        val host = target?.hostname?.lowercase()
        return pageUrl?.takeIf { host != null && urlParts(it)?.host == host } ?: original
    }

    private suspend fun resolve(url: String, graceMs: Long): PreviewResolution = resolvePreview(
        graceMs = graceMs,
        now = SystemClock::elapsedRealtime,
        // A resume or a network change ends the wait and asks again at once.
        pause = { ms -> withTimeoutOrNull(ms) { kicks.receive() } },
        attempt = { withContext(kotlinx.coroutines.Dispatchers.Default) { core.previewTarget(chatId, url) } },
    )

    private fun connect(url: String, quiet: Boolean) {
        job?.cancel()
        recheckJob?.cancel()
        if (!quiet) status = PreviewStatus.Connecting
        job = scope.launch {
            when (val r = resolve(url, PREVIEW_GRACE_MS)) {
                is PreviewResolution.Target -> show(r.target, url, null, reload = true)
                is PreviewResolution.Failed -> fail(r.error.failure())
            }
        }
    }

    /** Quietly ask again after a resume: only a moved proxy changes anything. */
    private fun recheck() {
        recheckJob?.cancel()
        recheckJob = scope.launch {
            // The core rebinds its listener when the app returns; let it.
            delay(400)
            val asked = currentOrOriginal()
            val r = resolve(asked, PREVIEW_DIAGNOSE_GRACE_MS)
            if (r is PreviewResolution.Target) show(r.target, asked, null, reload = false)
        }
    }

    /**
     * A page failed to load through the proxy. Ask the core again: another
     * port means the proxy moved (reconfigure and reload); the same port means
     * the link or the server is at fault, which the core's failure counter
     * tells apart (it only counts the direct path failing, not a server that
     * hangs up). `hard`: the page didn't load at all, so it is an error whatever
     * the cause; otherwise (an HTTP status) the page stays unless the link is at fault.
     */
    private fun diagnose(hard: Boolean) {
        val shown = target ?: return
        if (diagnosing || status is PreviewStatus.Failed) return
        diagnosing = true
        job?.cancel()
        if (hard) status = PreviewStatus.Connecting
        val before = baseline
        val asked = currentOrOriginal()
        job = scope.launch {
            try {
                when (val r = resolve(asked, PREVIEW_DIAGNOSE_GRACE_MS)) {
                    is PreviewResolution.Failed -> fail(r.error.failure())
                    is PreviewResolution.Target -> {
                        val next = r.target
                        val moved = next.proxyPort != shown.proxyPort || next.hostname != shown.hostname
                        val network = core.previewNetworkFailures() > before
                        when {
                            moved && portSwitches++ < MAX_PORT_SWITCHES -> show(next, asked, null, reload = true)
                            network -> fail(PreviewFailure.DIRECT_BLOCKED)
                            hard -> fail(PreviewFailure.NOT_ANSWERING)
                            else -> live()
                        }
                    }
                }
            } finally {
                diagnosing = false
            }
        }
    }

    /**
     * Point the WebView at `next`. A moved proxy (or host) reloads the page
     * where it was, on the new port; `loadUrl` loads exactly that URL;
     * `reload` loads again even when nothing moved.
     */
    private fun show(next: PreviewTarget, asked: String, loadUrl: String?, reload: Boolean) {
        previewAuthority(asked)?.let { authorities.putIfAbsent(next.hostname.lowercase(), it) }
        val old = target
        val moved = old == null || old.proxyPort != next.proxyPort || old.hostname != next.hostname
        target = next
        if (loadUrl != null || moved || reload) {
            val url = loadUrl ?: if (old == null) next.url else rebasePreviewUrl(pageUrl, next)
            baseline = core.previewNetworkFailures()
            load = PreviewLoad(url, ++tokens)
        }
    }

    private companion object {
        /** Proxy moves followed for one page before it's an error (a listener that keeps dying). */
        const val MAX_PORT_SWITCHES = 3
    }
}

/**
 * A `localhost:<port>` link of a chat, seen on this phone: the page the chat's
 * computer serves, in a WebView of its own. Its loopback names (the service's
 * preview host, `localhost`, …) go through the phone's preview proxy, which
 * carries only catalog preview hosts, over a direct connection between this
 * phone and that computer; a loopback name it doesn't know is refused, never
 * connected on this phone. Hosts that aren't loopback (a CDN a page loads from)
 * load directly, as they would anywhere (or fail, where the WebView can't
 * limit the proxy: see [PreviewProxyOverride]). Back, forward,
 * reload; failures say which of the computer, the port, or the network is the
 * cause. Links to other sites open in a Custom Tab, never in this view.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun PreviewScreen(
    model: AppModel,
    chatId: String,
    url: String,
    onBack: () -> Unit,
) {
    val client by model.client.collectAsState()
    val core = client ?: return
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val ctrl = remember(chatId, url) { PreviewController(core, chatId, url, scope) }
    var web by remember { mutableStateOf<WebView?>(null) }
    // The newest WebView, destroyed by the effect below when the screen goes — not
    // when Compose releases its node, which may come first and leave nothing to clear.
    val holder = remember { PreviewWebHolder() }
    val device = model.row(chatId)?.deviceId?.let { model.deviceName(it) } ?: "its computer"

    // The proxy override is the process's, not this view's: set while a preview is open.
    DisposableEffect(Unit) {
        PreviewProxyOverride.acquire()
        onDispose {
            // The last preview to close keeps nothing: cookies, storage and the
            // HTTP cache are the process's, shared by every preview open at once,
            // and the app has no other WebView to share them with. The WebView is
            // still alive here: it is destroyed here, or by the factory that replaces it.
            val last = PreviewProxyOverride.release(context)
            holder.view?.let {
                if (last) it.clearCache(true)
                it.destroy()
            }
            holder.view = null
            if (last) {
                CookieManager.getInstance().removeAllCookies(null)
                WebStorage.getInstance().deleteAllData()
            }
        }
    }
    LaunchedEffect(ctrl) {
        if (PreviewProxyOverride.supported()) ctrl.start() else ctrl.unsupported()
    }
    // Back to the foreground, or another network: the proxy may have moved, the link been re-made.
    LaunchedEffect(ctrl) { model.browser.resumes.collect { ctrl.onForeground() } }
    LaunchedEffect(ctrl) { model.networkChanges.collect { ctrl.onNetworkChanged() } }
    // Load once the WebView applied the proxy for the target (loading before may still use the old one).
    val load = ctrl.load
    LaunchedEffect(web, load?.token) {
        val view = web ?: return@LaunchedEffect
        val wanted = load ?: return@LaunchedEffect
        val t = ctrl.target ?: return@LaunchedEffect
        if (PreviewProxyOverride.apply(context, t.proxyPort.toInt(), t.hostname)) view.loadUrl(wanted.url) else ctrl.proxyRejected()
    }
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) { web?.onPause() }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { web?.onResume() }
    val live = ctrl.status == PreviewStatus.Live
    // Back goes through the page's history first, then leaves.
    BackHandler(enabled = live && ctrl.canGoBack) { web?.goBack() }

    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        Surface(color = MaterialTheme.colorScheme.background) {
            Row(
                Modifier.fillMaxWidth().statusBarsPadding().padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TonalCircleButton(ZIcons.Close, "Close preview", onClick = onBack, container = MaterialTheme.colorScheme.surfaceContainerHighest)
                Column(Modifier.weight(1f).padding(horizontal = 12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(ctrl.address, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMediumEmphasized)
                    Text(device, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                TonalCircleButton(ZIcons.Refresh, "Reload", onClick = ctrl::retry, container = MaterialTheme.colorScheme.surfaceContainerHighest)
            }
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            if (ctrl.target != null) {
                // Rebuilt when its renderer died.
                key(ctrl.generation) {
                    val externalLink: (Uri) -> Unit = { uri ->
                        try {
                            CustomTabsIntent.Builder().build().launchUrl(context, uri)
                        } catch (e: ActivityNotFoundException) {
                            model.toast("No browser")
                        }
                    }
                    AndroidView(
                        factory = { ctx ->
                            newPreviewWebView(ctx, ctrl, externalLink).also {
                                // One whose renderer died is replaced, and destroyed now.
                                holder.view?.destroy()
                                holder.view = it
                                web = it
                            }
                        },
                        // A WebView that isn't showing the page takes no touches.
                        update = { it.visibility = if (live) android.view.View.VISIBLE else android.view.View.INVISIBLE },
                        onRelease = { if (web === it) web = null },
                        modifier = Modifier.fillMaxSize(),
                    )
                }
            }
            if (live && ctrl.progress in 1..99) {
                LinearProgressIndicator(progress = { ctrl.progress / 100f }, modifier = Modifier.fillMaxWidth().height(2.dp))
            }
            // Fully qualified: the Box and the Column both are layout scopes.
            androidx.compose.animation.AnimatedVisibility(!live, enter = fadeIn(), exit = fadeOut()) {
                PreviewNotice(ctrl.status, device, ctrl.label, onRetry = ctrl::retry)
            }
        }
        Row(
            Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 12.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            val back = live && ctrl.canGoBack
            val forward = live && ctrl.canGoForward
            TonalCircleButton(
                ZIcons.ArrowLeft, "Back in page history",
                onClick = { if (back) web?.goBack() },
                modifier = Modifier.alpha(if (back) 1f else 0.38f),
            )
            TonalCircleButton(
                ZIcons.ArrowRight, "Forward in page history",
                onClick = { if (forward) web?.goForward() },
                modifier = Modifier.alpha(if (forward) 1f else 0.38f),
            )
        }
    }
}

/** The preview's current WebView, outside Compose's state. */
private class PreviewWebHolder {
    var view: WebView? = null
}

/** The WebView of a preview: scripts and storage on, nothing else of the device reachable from the page. */
@SuppressLint("SetJavaScriptEnabled")
private fun newPreviewWebView(context: android.content.Context, ctrl: PreviewController, openExternal: (Uri) -> Unit): WebView =
    WebView(context).apply {
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        settings.allowFileAccess = false
        settings.allowContentAccess = false
        settings.setSupportMultipleWindows(false)
        // Private hostnames aren't for Safe Browsing's lookups.
        settings.safeBrowsingEnabled = false
        CookieManager.getInstance().setAcceptThirdPartyCookies(this, false)
        webViewClient = PreviewWebClient(ctrl, openExternal)
        webChromeClient = object : WebChromeClient() {
            override fun onProgressChanged(view: WebView, newProgress: Int) {
                ctrl.progress = newProgress
            }
        }
    }

private class PreviewWebClient(
    private val ctrl: PreviewController,
    private val openExternal: (Uri) -> Unit,
) : WebViewClient() {
    /**
     * Navigations of the page itself stay in the view only on the proxy's own
     * origin. A loopback address (the agent's `localhost:4000`, or a preview host
     * on another port) is asked for again through the core, so it lands on the
     * proxy; another site opens in a Custom Tab; nothing else loads.
     */
    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
        if (!request.isForMainFrame) return false
        val url = request.url.toString()
        return when (val kind = classifyLink(url)) {
            is LinkKind.Localhost -> if (ctrl.isCurrentOrigin(kind.url)) false else true.also { ctrl.navigate(kind.url) }
            // Only a tap leaves for the browser: a script's redirect doesn't open one.
            is LinkKind.Web -> true.also {
                if (request.hasGesture() && (kind.url.startsWith("http://") || kind.url.startsWith("https://"))) openExternal(request.url)
            }
            else -> true
        }
    }

    override fun onPageStarted(view: WebView, url: String?, favicon: Bitmap?) {
        ctrl.pageStarted(url)
        ctrl.canGoBack = view.canGoBack()
        ctrl.canGoForward = view.canGoForward()
    }

    override fun onPageFinished(view: WebView, url: String?) {
        ctrl.pageFinished(url)
        ctrl.canGoBack = view.canGoBack()
        ctrl.canGoForward = view.canGoForward()
    }

    override fun doUpdateVisitedHistory(view: WebView, url: String?, isReload: Boolean) {
        ctrl.historyChanged(url)
        ctrl.canGoBack = view.canGoBack()
        ctrl.canGoForward = view.canGoForward()
    }

    override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
        if (request.isForMainFrame) ctrl.pageFailed(error.errorCode)
    }

    override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, errorResponse: WebResourceResponse) {
        if (request.isForMainFrame && isProxyRefusal(errorResponse.statusCode)) ctrl.pageRefused()
    }

    // Returning false would end the app with the renderer.
    override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
        ctrl.rendererGone()
        return true
    }
}

/** The preview's cover while it isn't showing a page: connecting, or why it can't. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun PreviewNotice(status: PreviewStatus, device: String, authority: String, onRetry: () -> Unit) {
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        Column(
            Modifier.fillMaxSize().padding(32.dp),
            verticalArrangement = Arrangement.Center,
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            when (status) {
                PreviewStatus.Live -> {}
                PreviewStatus.Connecting -> {
                    LoadingIndicator(Modifier.size(48.dp))
                    Spacer(Modifier.height(16.dp))
                    Text("Connecting to $device…", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                is PreviewStatus.Failed -> {
                    val (title, body) = previewFailureText(status.failure, device, authority)
                    ZIcon(
                        if (status.failure == PreviewFailure.DEVICE_OFFLINE || status.failure == PreviewFailure.DIRECT_BLOCKED) ZIcons.Offline else ZIcons.Warning,
                        null,
                        Modifier.size(32.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Spacer(Modifier.height(16.dp))
                    Text(title, style = MaterialTheme.typography.titleMediumEmphasized, textAlign = TextAlign.Center)
                    Spacer(Modifier.height(8.dp))
                    Text(body, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
                    if (status.failure != PreviewFailure.WEBVIEW_UNSUPPORTED) {
                        Spacer(Modifier.height(24.dp))
                        Button(onClick = onRetry) { Text("Try again") }
                    }
                }
            }
        }
    }
}

/** The title and the explanation of a failure: the computer, the port or the network. */
internal fun previewFailureText(failure: PreviewFailure, device: String, authority: String): Pair<String, String> = when (failure) {
    PreviewFailure.DEVICE_OFFLINE ->
        "$device is offline" to "Zeron can't reach $device right now. Start it, or check that it's online, then try again."
    PreviewFailure.NO_SERVICE ->
        "Nothing is serving $authority" to "The dev server on $device stopped, or it moved to another port. Start it again, then try again."
    PreviewFailure.NOT_ANSWERING ->
        "$authority isn't answering" to "$device is reachable, but the page didn't load. The server may be restarting, or it may have crashed."
    PreviewFailure.DIRECT_BLOCKED ->
        "Can't connect directly to $device" to
            "Previews go straight from this phone to $device, with no server in between, and this network doesn't allow that. " +
            "Some mobile and work networks block it. Try the same Wi-Fi as $device, or another network."
    PreviewFailure.WEBVIEW_UNSUPPORTED ->
        "Previews aren't available on this device" to
            "Its WebView can't be routed through Zeron's connection. Update Android System WebView in Google Play, then open the preview again."
}
