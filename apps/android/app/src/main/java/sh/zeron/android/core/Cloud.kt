package sh.zeron.android.core

import android.content.Context
import android.net.Uri
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.zeron_core.BillingInfo
import uniffi.zeron_core.CloudAccountInfo
import uniffi.zeron_core.CloudInfo
import uniffi.zeron_core.CloudSessionInfo
import uniffi.zeron_core.CloudUsageInfo
import uniffi.zeron_core.CoreClient
import uniffi.zeron_core.CoreException
import uniffi.zeron_core.GithubRepoInfo
import uniffi.zeron_core.VaultInfo
import java.text.NumberFormat
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.coroutines.cancellation.CancellationException
import kotlin.math.floor

@Stable
class CloudStore(private val scope: CoroutineScope, private val client: () -> CoreClient?, private val workspaceChanged: () -> Unit) {
    data class Agent(
        val harness: String,
        val name: String,
        val login: String,
        val key: String,
        val signInTitle: String,
        val keyName: String,
    )

    data class Problem(val title: String, val detail: String, val billing: Boolean)

    var info by mutableStateOf<CloudInfo?>(null); private set
    var vault by mutableStateOf<VaultInfo?>(null); private set
    var repos by mutableStateOf<List<GithubRepoInfo>?>(null); private set
    var accounts by mutableStateOf<Map<String, List<CloudAccountInfo>>>(emptyMap()); private set
    var usage by mutableStateOf<Map<String, CloudUsageInfo>>(emptyMap()); private set
    var usageErrors by mutableStateOf<Map<String, String>>(emptyMap()); private set
    var billing by mutableStateOf<BillingInfo?>(null); private set
    var billingError by mutableStateOf<String?>(null); private set
    var sessions by mutableStateOf<List<CloudSessionInfo>>(emptyList()); private set
    var loading by mutableStateOf(false); private set
    var error by mutableStateOf<String?>(null); private set

    val available: Boolean get() = info?.available == true
    val credits: Double? get() = billing?.creditsTotal ?: info?.credits

    val outOfCredits: Boolean get() = (info?.credits ?: billing?.creditsTotal)?.let { it <= 0 } == true

    val problem: Problem?
        get() {
            val i = info ?: return null
            if (!i.available) return null
            if (i.state == "error") return Problem("Cloud ran into a problem", i.error ?: "Something went wrong with Cloud.", billing = false)
            if (outOfCredits) return Problem("Out of credits", "Cloud sessions can't start or wake until you add credits.", billing = true)
            return null
        }

    fun sessionError(chatId: String, device: String?): String? {
        val s = sessions.firstOrNull { it.chatId == chatId } ?: sessions.firstOrNull { it.deviceId == device } ?: return null
        return if (s.state == "error") s.error ?: "Its machine failed to start." else null
    }

    val githubAccount: String? get() = vault?.connections?.firstOrNull { it.provider == "github" && !it.needsReconnect }?.account
    val githubConnected: Boolean get() = vault?.connections?.any { it.provider == "github" && !it.needsReconnect } == true

    fun activeAccount(agent: Agent): CloudAccountInfo? =
        accounts[agent.login]?.firstOrNull { it.active } ?: accounts[agent.key]?.firstOrNull { it.active }

    fun hasAccount(agent: Agent): Boolean =
        !accounts[agent.login].isNullOrEmpty() || !accounts[agent.key].isNullOrEmpty() ||
            vault?.connections?.any { (it.provider == agent.login || it.provider == agent.key) && it.accounts > 0u } == true

    fun reaches(repo: String?): Boolean {
        if (!available || repo == null) return false
        return repos?.any { it.fullName.equals(repo, ignoreCase = true) } == true
    }

    private var refreshJob: Job? = null
    private var retryDelayMs = 30_000L
    private var sessionsReadAt = 0L

    fun refresh() {
        val c = client() ?: return
        if (refreshJob?.isActive == true) return
        loading = true
        refreshJob = scope.launch {
            try {
                var status = c.cloudStatus()
                if (status.available && status.state == "off") status = runCatching { c.cloudEnable() }.getOrDefault(status)
                if (client() !== c) return@launch
                info = status
                error = null
                if (!status.available) return@launch
                coroutineScope {
                    val v = async { runCatching { c.vaultStatus() }.getOrNull() }
                    val r = async { runCatching { c.githubRepos(null) }.getOrNull() }
                    val b = async { runCatching { c.billingStatus() }.getOrNull() }
                    val lists = readAccounts(c)
                    if (client() !== c) return@coroutineScope
                    vault = v.await()
                    repos = r.await() ?: emptyList()
                    billing = b.await()
                    accounts = lists
                }
                retryDelayMs = 30_000L
                refreshUsage()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (client() !== c) return@launch
                error = message(e)
                val wait = retryDelayMs
                retryDelayMs = minOf(wait * 2, 300_000L)
                scope.launch {
                    delay(wait)
                    if (client() === c && (info == null || error != null)) refresh()
                }
            } finally {
                if (client() === c) loading = false
            }
        }
    }

    private suspend fun readAccounts(c: CoreClient): Map<String, List<CloudAccountInfo>> = coroutineScope {
        agents.flatMap { listOf(it.login, it.key) }
            .map { provider -> async { provider to (runCatching { c.vaultAccounts(provider) }.getOrNull() ?: emptyList()) } }
            .awaitAll()
            .toMap()
    }

    fun refreshSessions() {
        val c = client() ?: return
        if (!available && info != null) return
        val now = System.currentTimeMillis()
        if (now - sessionsReadAt < 8_000) return
        sessionsReadAt = now
        scope.launch {
            val list = runCatching { c.cloudSessions() }.getOrNull()
            val status = runCatching { c.cloudStatus() }.getOrNull()
            if (client() !== c) return@launch
            list?.let { sessions = it }
            status?.let { info = it }
        }
    }

    fun refreshAccounts() {
        val c = client() ?: return
        scope.launch {
            val lists = readAccounts(c)
            val v = runCatching { c.vaultStatus() }.getOrNull()
            if (client() !== c) return@launch
            accounts = lists
            v?.let { vault = it }
            refreshUsage()
        }
    }

    fun refreshUsage() {
        val c = client() ?: return
        val logins = agents.flatMap { agent -> accounts[agent.login].orEmpty().map { agent.login to it.slot } }
        scope.launch {
            val results = logins.map { (provider, slot) ->
                async { "$provider:$slot" to runCatching { c.vaultUsage(provider, slot) } }
            }.awaitAll()
            if (client() !== c) return@launch
            val u = usage.toMutableMap()
            val errors = usageErrors.toMutableMap()
            for ((key, result) in results) {
                result.onSuccess { u[key] = it; errors.remove(key) }.onFailure { errors[key] = message(it) }
            }
            usage = u
            usageErrors = errors
        }
    }

    suspend fun refreshGitHub() {
        val c = client() ?: return
        val v = runCatching { c.vaultStatus() }.getOrNull()
        val r = runCatching { c.githubRepos(null) }.getOrNull()
        if (client() !== c) return
        v?.let { vault = it }
        r?.let { repos = it }
    }

    suspend fun refreshBilling() {
        val c = client() ?: return
        val read = runCatching { c.billingStatus() }
        val status = runCatching { c.cloudStatus() }.getOrNull()
        if (client() !== c) return
        read.onSuccess { billing = it; billingError = null }.onFailure { billingError = message(it) }
        status?.let { info = it }
    }

    fun reset() {
        refreshJob?.cancel()
        refreshJob = null
        info = null
        vault = null
        repos = null
        accounts = emptyMap()
        usage = emptyMap()
        usageErrors = emptyMap()
        billing = null
        billingError = null
        retryDelayMs = 30_000L
        sessions = emptyList()
        sessionsReadAt = 0L
        error = null
        loading = false
    }

    suspend fun activate(account: CloudAccountInfo, provider: String) {
        val c = client() ?: return
        accounts = accounts + (provider to c.vaultActivate(provider, account.slot))
    }

    suspend fun remove(account: CloudAccountInfo, provider: String) {
        val c = client() ?: return
        accounts = accounts + (provider to c.vaultForget(provider, account.slot))
        refreshAccounts()
    }

    suspend fun saveKey(key: String, agent: Agent) {
        val c = client() ?: return
        c.vaultPutApiKey(agent.key, key)
        refreshAccounts()
    }

    suspend fun createProject(repo: String): String {
        val c = client() ?: throw CoreException.Closed()
        return c.createCloudProject(repo).also { workspaceChanged() }
    }

    companion object {
        val agents = listOf(
            Agent("claude-code", "Claude Code", "claude", "anthropic-key", "Sign in with Claude", "Anthropic API key"),
            Agent("codex", "Codex", "codex", "openai-key", "Sign in with ChatGPT", "OpenAI API key"),
        )

        val harnesses = listOf(
            "claude-code", "codex", "cursor", "devin", "grok", "hermes", "fx", "pi", "opencode", "antigravity", "muse",
        )

        const val OUT_OF_CREDITS = "Out of Cloud credits"

        fun message(e: Throwable): String = when (e) {
            is CoreException.Closed -> "You're signed out."
            is CoreException.NotFound -> e.reason
            is CoreException.InvalidArgument -> e.reason
            is CoreException.HostUnavailable -> e.reason
            is CoreException.Unsupported -> e.reason
            is CoreException.HostException -> e.reason
            is CoreException.Network -> e.reason
            is CoreException.Auth -> e.reason
            is CoreException.Storage -> e.reason
            is CoreException.NotImplemented -> e.reason
            is CoreException.Internal -> e.reason
            else -> e.message ?: "Something went wrong."
        }

        fun isOutOfCredits(e: Throwable) = message(e).contains("out of Cloud credits", ignoreCase = true)

        fun credits(value: Double): String = NumberFormat.getIntegerInstance().format(floor(value).toLong())

        fun price(cents: UInt): String = if (cents % 100u == 0u) "$${cents / 100u}" else String.format(Locale.US, "$%.2f", cents.toDouble() / 100)

        fun shortDate(ms: Long): String = SimpleDateFormat("MMM d", Locale.getDefault()).format(Date(ms))
    }
}

class BrowserReturns {
    val links = MutableSharedFlow<Uri>(extraBufferCapacity = 8)
    val resumes = MutableSharedFlow<Unit>(extraBufferCapacity = 8)

    fun open(context: Context, url: String) {
        CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(context, Uri.parse(url))
    }

    suspend fun browse(context: Context, url: String, host: String): Boolean = coroutineScope {
        val returned = kotlinx.coroutines.CompletableDeferred<Boolean>()
        val link = launch { links.first { it.host == host }; returned.complete(true) }
        val resume = launch {
            resumes.first()
            delay(900)
            returned.complete(false)
        }
        open(context, url)
        val result = returned.await()
        link.cancel()
        resume.cancel()
        result
    }

    suspend fun <T> browseUntil(context: Context, url: String, host: String, finished: suspend () -> T): T? = coroutineScope {
        val work = async { runCatching { finished() } }
        val closed = async { !browse(context, url, host) }
        while (!work.isCompleted && !closed.isCompleted) delay(100)
        if (closed.isCompleted && closed.await() && !work.isCompleted) {
            withTimeoutOrNull(4_000) { work.await() }?.getOrThrow() ?: run {
                work.cancel()
                null
            }
        } else {
            closed.cancel()
            work.await().getOrThrow()
        }
    }

    companion object {
        const val SIGNED_IN = "zeron://signed-in"
    }
}

suspend fun AppModel.signInToCloud(context: Context, agent: CloudStore.Agent) {
    val c = client.value ?: throw CoreException.Closed()
    val start = c.providerLoginStart(agent.login, BrowserReturns.SIGNED_IN)
    val done = browser.browseUntil(context, start.url, "signed-in") {
        c.providerLoginFinish(start.loginId)
        true
    }
    if (done == null) {
        c.providerLoginCancel(start.loginId)
        throw CancellationException("The sign-in page was closed")
    }
    cloud.refreshAccounts()
}
