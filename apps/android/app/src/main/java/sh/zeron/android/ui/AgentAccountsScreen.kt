package sh.zeron.android.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.view.HapticFeedbackConstants
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import sh.zeron.android.core.AppModel
import sh.zeron.android.core.BrowserReturns
import sh.zeron.android.design.ZIcon
import sh.zeron.android.design.ZIcons
import uniffi.zeron_core.CoreException
import uniffi.zeron_core.DeviceAccountInfo
import uniffi.zeron_core.LoginOptionInfo
import uniffi.zeron_core.UsageWindowInfo
import uniffi.zeron_core.agentLoginRules
import kotlin.coroutines.cancellation.CancellationException

private data class Account(
    val id: String,
    val title: String,
    val detail: String?,
    val usage: List<UsageWindowInfo>,
    val note: String?,
    val active: Boolean,
    val switchable: Boolean,
    val isKey: Boolean,
)

private data class SignInState(val option: String, val message: String? = null)

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun AgentAccountsScreen(model: AppModel, target: AccountsTarget, signIn: Boolean, onBack: () -> Unit) {
    val deviceTarget = target as AccountsTarget.Device
    val context = LocalContext.current
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val client by model.client.collectAsState()
    val rules = remember(deviceTarget.harness) { agentLoginRules(deviceTarget.harness) }
    val deviceName = deviceTarget.name
    val title = rules.name.ifEmpty { deviceTarget.label }

    var deviceAccounts by remember { mutableStateOf<List<DeviceAccountInfo>?>(null) }
    var loadError by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf<String?>(null) }
    var signing by remember { mutableStateOf<SignInState?>(null) }
    var signJob by remember { mutableStateOf<Job?>(null) }
    var codeRequest by remember { mutableStateOf<CompletableDeferred<String?>?>(null) }
    var removing by remember { mutableStateOf<Account?>(null) }

    suspend fun load() {
        val c = client ?: return
        try {
            deviceAccounts = c.deviceAgentAccounts(deviceTarget.deviceId)
            loadError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            loadError = coreErrorMessage(e)
        }
    }
    LaunchedEffect(deviceTarget, client) { load() }

    val accounts: List<Account> = deviceAccounts.orEmpty().filter { it.harness == deviceTarget.harness }.map { a ->
        val option = a.provider?.let { p -> if (rules.options.size > 1) rules.options.firstOrNull { it.provider == p }?.label else null }
        Account(
            id = a.id,
            title = deviceAccountTitle(a),
            detail = listOfNotNull(a.planLabel, a.organization, option).joinToString(" · ").ifEmpty { null },
            usage = if (rules.reportsUsage) a.usage else emptyList(),
            note = a.usageError,
            active = a.active,
            switchable = a.switchable && rules.switches,
            isKey = a.apiKey,
        )
    }

    val addRows: List<Pair<String, LoginOptionInfo>> = buildList {
        if (accounts.isEmpty() || !rules.keepsOneLogin) {
            rules.options.forEach { add((if (accounts.isEmpty()) it.firstTitle else it.moreTitle) to it) }
        }
    }

    fun run(key: String, work: suspend () -> Unit) {
        if (busy != null) return
        busy = key
        scope.launch {
            try {
                work()
                view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                model.toast(coreErrorMessage(e))
            } finally {
                busy = null
            }
        }
    }

    fun activate(a: Account) {
        if (a.active || !a.switchable) return
        val c = client ?: return
        run(a.id) {
            deviceAccounts = c.deviceActivateAccount(deviceTarget.deviceId, deviceTarget.harness, a.id)
        }
    }

    fun remove(a: Account) {
        val c = client ?: return
        run(a.id) {
            deviceAccounts = c.deviceForgetAccount(deviceTarget.deviceId, deviceTarget.harness, a.id)
        }
    }

    suspend fun askForCode(): String? {
        val request = CompletableDeferred<String?>()
        codeRequest = request
        return try {
            request.await()
        } finally {
            codeRequest = null
        }
    }

    suspend fun deviceSignIn(t: AccountsTarget.Device, option: LoginOptionInfo) {
        val c = client ?: throw CoreException.Closed()
        val done = BrowserReturns.SIGNED_IN
        val start = c.deviceLoginStart(t.deviceId, t.harness, option.provider, done)
        try {
            if (start.pasteCode) {
                model.browser.open(context, start.url)
                val code = askForCode() ?: throw CancellationException("No code")
                deviceAccounts = c.deviceLoginComplete(t.deviceId, start.loginId, code)
                return
            }
            var opened = false
            if (start.url.isNotEmpty()) {
                model.browser.open(context, start.url)
                opened = true
            }
            val deadline = System.currentTimeMillis() + 10 * 60_000
            while (System.currentTimeMillis() < deadline) {
                delay(1_500)
                val poll = c.deviceLoginPoll(t.deviceId, start.loginId, done)
                when (poll.status) {
                    "done" -> {
                        load()
                        return
                    }
                    "error" -> throw IllegalStateException(poll.message ?: "The sign-in failed.")
                    else -> {
                        val url = poll.url
                        if (url != null && !opened) {
                            model.browser.open(context, url)
                            opened = true
                        }
                        poll.message?.let { note ->
                            signing = signing?.copy(message = note)
                            note.split(' ').firstOrNull { it.contains('-') && it.length >= 7 }?.let { code ->
                                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Code", code.trim('.', ',')))
                            }
                        }
                    }
                }
            }
            throw IllegalStateException("The sign-in timed out.")
        } catch (e: Throwable) {
            runCatching { c.deviceLoginCancel(t.deviceId, start.loginId) }
            throw e
        }
    }

    fun startSignIn(option: LoginOptionInfo) {
        if (signing != null || busy != null) return
        signing = SignInState(option.provider ?: "")
        signJob = scope.launch {
            try {
                deviceSignIn(deviceTarget, option)
                view.performHapticFeedback(HapticFeedbackConstants.CONFIRM)
            } catch (e: CancellationException) {
            } catch (e: Exception) {
                model.toast(coreErrorMessage(e))
            } finally {
                signing = null
                signJob = null
            }
        }
    }

    LaunchedEffect(Unit) { if (signIn) rules.options.firstOrNull()?.let(::startSignIn) }
    DisposableEffect(Unit) { onDispose { signJob?.cancel() } }

    CloudPage(title, deviceName, onBack) {
        val footer = listOfNotNull(
            rules.note,
            "Account changes affect new sessions on ${deviceTarget.name}. Signing in runs on ${deviceTarget.name}; you finish in the browser here.",
        ).joinToString("\n\n")
        cloudSection("Accounts on $deviceName", footer = footer) {
            val placeholder: Pair<String, String?>? = when {
                deviceAccounts == null ->
                    (if (loadError == null) "Loading accounts…" else "Couldn't load accounts") to loadError
                loadError != null && accounts.isEmpty() -> "Couldn't load accounts" to loadError
                else -> null
            }
            val count = (if (placeholder != null) 1 else accounts.size) + addRows.size + (if (signing != null) 1 else 0)
            var i = 0
            if (placeholder != null) {
                val (text, detail) = placeholder
                CloudRow(
                    i++, count, text, detail,
                    leading = {
                        if (detail == null) LoadingIndicator(Modifier.size(32.dp))
                        else IconTile(ZIcons.Warning, MaterialTheme.colorScheme.errorContainer, MaterialTheme.colorScheme.onErrorContainer)
                    },
                )
            } else {
                for (a in accounts) {
                    AccountRow(
                        a, deviceTarget.harness, i++, count,
                        busy = busy == a.id,
                        onSwitch = { activate(a) },
                        onRemove = if (a.switchable && busy == null) ({ removing = a }) else null,
                    )
                }
            }
            val disabled = signing != null || busy != null
            for ((label, option) in addRows) {
                CloudRow(
                    i++, count, label,
                    leading = { IconTile(ZIcons.Plus, chipContainer(), MaterialTheme.colorScheme.onSurfaceVariant) },
                    trailing = {},
                    enabled = !disabled,
                    titleColor = if (disabled) MaterialTheme.colorScheme.outline else Color.Unspecified,
                    onClick = { startSignIn(option) },
                )
            }
            signing?.let { s ->
                CloudRow(
                    i, count, "Finish signing in in the browser…",
                    listOfNotNull(s.message, "Tap to cancel").joinToString(" · ").ifEmpty { null },
                    leading = { LoadingIndicator(Modifier.size(32.dp)) },
                    trailing = {},
                    onClick = { signJob?.cancel() },
                )
            }
        }
    }

    codeRequest?.let { request ->
        PasteCodeDialog(onDismiss = { request.complete(null) }, onCode = { request.complete(it) })
    }
    removing?.let { a ->
        AlertDialog(
            onDismissRequest = { removing = null },
            icon = { ZIcon(ZIcons.Delete, null) },
            title = { Text("Remove account?") },
            text = {
                Text("“${a.title}” will be signed out on $deviceName.")
            },
            confirmButton = {
                TextButton(onClick = {
                    removing = null
                    remove(a)
                }) { Text("Remove", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { removing = null }) { Text("Cancel") } },
        )
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun AccountRow(a: Account, harness: String, index: Int, count: Int, busy: Boolean, onSwitch: () -> Unit, onRemove: (() -> Unit)?) {
    val view = LocalView.current
    var menu by remember { mutableStateOf(false) }
    val fixed = !a.active && !a.switchable
    Box {
        SegmentedListItem(
            onClick = { if (!a.active && a.switchable && !busy) onSwitch() },
            onLongClick = if (onRemove != null) ({
                view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                menu = true
            }) else null,
            shapes = segmentedShapes(index, count),
            colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
            leadingContent = {
                if (a.isKey) IconTile(ZIcons.Key, chipContainer(), MaterialTheme.colorScheme.onSurface) else AgentTile(harness)
            },
            supportingContent = if (a.detail != null || a.usage.isNotEmpty() || a.note != null) {
                {
                    Column {
                        a.detail?.let { Text(it, maxLines = 2, overflow = TextOverflow.Ellipsis) }
                        if (a.usage.isNotEmpty()) {
                            Spacer(Modifier.height(10.dp))
                            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                a.usage.take(3).forEach { UsageBar(it) }
                            }
                        }
                        a.note?.let {
                            Spacer(Modifier.height(6.dp))
                            Text(it, style = MaterialTheme.typography.bodySmall, color = Color(0xFFD97706))
                        }
                    }
                }
            } else {
                null
            },
            trailingContent = {
                when {
                    busy -> LoadingIndicator(Modifier.size(32.dp))
                    a.active -> InUseBadge()
                    a.switchable -> FilledTonalButton(onClick = onSwitch) { Text("Switch") }
                }
            },
        ) {
            Text(
                a.title,
                maxLines = 1,
                overflow = TextOverflow.MiddleEllipsis,
                color = if (fixed) MaterialTheme.colorScheme.outline else MaterialTheme.colorScheme.onSurface,
            )
        }
        Box(Modifier.align(Alignment.TopEnd)) {
            ActionMenu(
                menu,
                { menu = false },
                listOfNotNull(
                    if (!a.active && a.switchable) MenuAction("Switch to this account", ZIcons.Refresh) { onSwitch() } else null,
                    onRemove?.let { MenuAction("Remove account", ZIcons.Delete, destructive = true) { it() } },
                ),
            )
        }
    }
}

@Composable
private fun InUseBadge() {
    val tone = successColor()
    Surface(shape = RoundedCornerShape(8.dp), color = tone.copy(alpha = 0.12f), contentColor = tone) {
        Text("In use", style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp))
    }
}


@Composable
private fun PasteCodeDialog(onDismiss: () -> Unit, onCode: (String) -> Unit) {
    var code by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Paste the code") },
        text = {
            Column {
                Text("Copy the code the sign-in page shows, then paste it here.", style = MaterialTheme.typography.bodyMedium)
                Spacer(Modifier.height(12.dp))
                OutlinedTextField(
                    code, { code = it },
                    singleLine = true,
                    placeholder = { Text("Authorization code") },
                    keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
                    shape = RoundedCornerShape(16.dp),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = { TextButton(onClick = { onCode(code.trim()) }, enabled = code.isNotBlank()) { Text("Continue") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
