package sh.zeron.android.ui

import android.view.HapticFeedbackConstants
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import sh.zeron.android.core.AppModel
import sh.zeron.android.design.ZIcons
import uniffi.zeron_core.DeviceAccountInfo
import uniffi.zeron_core.HarnessInfo
import uniffi.zeron_core.agentLoginRules
import kotlin.coroutines.cancellation.CancellationException

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun ProvidersScreen(model: AppModel, target: String?, onBack: () -> Unit, onOpenAccounts: (AccountsTarget) -> Unit) {
    val context = LocalContext.current
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val workspace by model.workspace.collectAsState()
    val client by model.client.collectAsState()
    val prefs = remember { context.getSharedPreferences("settings", 0) }
    val computers = workspace?.devices.orEmpty().filter { it.isExecutionHost }

    var selected by remember {
        val remembered = prefs.getString("providersDevice", null)?.takeIf { r -> computers.any { it.id == r } }
        mutableStateOf(target ?: remembered ?: computers.firstOrNull { it.online }?.id ?: computers.firstOrNull()?.id ?: "")
    }
    if (selected.isEmpty() && computers.isNotEmpty()) selected = computers.first().id
    val device = computers.firstOrNull { it.id == selected }
    val name = if (selected.isEmpty()) "No computer" else device?.name ?: model.deviceName(selected)
    val online = selected.isNotEmpty() && device?.online == true

    val harnesses = remember { mutableStateMapOf<String, List<HarnessInfo>>() }
    val accounts = remember { mutableStateMapOf<String, List<DeviceAccountInfo>>() }
    val failed = remember { mutableStateMapOf<String, String>() }
    val toggling = remember { mutableStateMapOf<String, Boolean>() }
    var refreshing by remember { mutableStateOf(false) }
    var toggleError by remember { mutableStateOf<Pair<String, String>?>(null) }

    suspend fun loadAccounts(id: String) {
        val c = client ?: return
        if (computers.firstOrNull { it.id == id }?.online != true) return
        try {
            accounts[id] = c.deviceAgentAccounts(id)
            failed.remove(id)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            failed[id] = coreErrorMessage(e)
        }
    }

    suspend fun load(id: String) {
        if (id.isEmpty()) return
        val c = client ?: return
        runCatching { c.listHarnesses(id) }.onSuccess { harnesses[id] = it }
        loadAccounts(id)
    }

    LaunchedEffect(selected, client) { load(selected) }

    fun select(id: String) {
        if (id == selected) return
        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
        selected = id
        prefs.edit().putString("providersDevice", id).apply()
    }

    fun setEnabled(h: HarnessInfo, on: Boolean) {
        val c = client ?: return
        val id = selected
        toggling[h.id] = true
        scope.launch {
            try {
                harnesses[id] = c.setHarnessEnabled(id, h.id, on)
                view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                toggleError = (if (on) "Couldn't turn it on" else "Couldn't turn it off") to coreErrorMessage(e)
            } finally {
                toggling.remove(h.id)
            }
        }
    }

    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = {
            refreshing = true
            scope.launch {
                load(selected)
                refreshing = false
            }
        },
        modifier = Modifier.fillMaxSize(),
    ) {
        CloudPage("Providers", "Agents and their accounts on each device", onBack) {
            item("devices") {
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for (c in computers) {
                        Pill(c.name + if (c.online) "" else " · offline", c.id == selected, onClick = { select(c.id) }, icon = sh.zeron.android.voice.platformIcon(c))
                    }
                }
            }
            val footer = when {
                selected.isEmpty() -> "Connect to a Zeron host to run agents and manage their accounts here."
                !online -> "$name is offline — showing what it last reported."
                else -> "Agents run with the logins on $name. Switch accounts here; to add one, sign in from Zeron on that computer."
            }
            cloudSection("Agents", footer = footer, key = "agents-$selected") {
                if (selected.isEmpty()) {
                    CloudRow(0, 1, "No computers yet", "Connect to a Zeron host to run agents and manage their accounts here.", leading = { IconTile(ZIcons.Monitor) })
                } else {
                    val list = harnesses[selected]
                    if (list == null) {
                        CloudRow(0, 1, "Loading…", leading = { LoadingIndicator(Modifier.size(32.dp)) })
                    } else {
                        val logins = accounts[selected]
                        val enabledCount = list.count { it.offered }
                        val sorted = list.sortedWith(compareBy({ if (it.installed) 0 else 1 }, { it.label }))
                        sorted.forEachIndexed { i, h ->
                            val mine = logins.orEmpty().filter { it.harness == h.id }
                            val rules = remember(h.id) { agentLoginRules(h.id) }
                            val detail = when {
                                !h.installed -> "Not installed"
                                logins == null -> failed[selected] ?: if (online) "Installed" else "Offline"
                                else -> accountSummary(mine.firstOrNull { it.active }?.let(::deviceAccountTitle), mine.size, showsNone = rules.signsIn)
                            }
                            val opens = h.installed && (rules.signsIn || mine.isNotEmpty())
                            CloudRow(
                                i, sorted.size, h.label, detail,
                                leading = { Box(Modifier.alpha(if (h.installed) 1f else 0.45f)) { AgentTile(h.id) } },
                                trailing = {
                                    if (toggling[h.id] == true) {
                                        LoadingIndicator(Modifier.size(32.dp))
                                    } else {
                                        Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                            Switch(
                                                checked = h.installed && h.offered,
                                                onCheckedChange = { setEnabled(h, it) },
                                                enabled = online && h.installed && !(h.offered && enabledCount <= 1),
                                            )
                                            if (opens) Chevron()
                                        }
                                    }
                                },
                                titleColor = if (h.installed) androidx.compose.ui.graphics.Color.Unspecified else MaterialTheme.colorScheme.outline,
                                onClick = if (opens) ({ onOpenAccounts(AccountsTarget.Device(selected, name, h.id, h.label)) }) else null,
                            )
                        }
                        if (sorted.isEmpty()) CloudRow(0, 1, "No agents", if (online) "$name hasn't reported any agents." else "$name is offline.")
                    }
                }
            }
        }
    }

    toggleError?.let { (title, message) ->
        AlertDialog(
            onDismissRequest = { toggleError = null },
            title = { Text(title) },
            text = { Text(message) },
            confirmButton = { TextButton(onClick = { toggleError = null }) { Text("OK") } },
        )
    }
}

fun deviceAccountTitle(a: DeviceAccountInfo): String = a.email ?: a.displayName ?: if (a.apiKey) "API key" else "Account"

fun accountSummary(active: String?, count: Int, showsNone: Boolean = true): String? = when {
    active != null && count > 1 -> "$active · $count accounts"
    active != null -> active
    count == 0 -> if (showsNone) "No account" else null
    count == 1 -> "1 account"
    else -> "$count accounts"
}
