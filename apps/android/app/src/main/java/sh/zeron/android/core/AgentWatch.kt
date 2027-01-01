package sh.zeron.android.core

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.app.ServiceCompat
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import sh.zeron.android.MainActivity
import sh.zeron.android.R
import sh.zeron.android.ZeronApplication
import sh.zeron.android.ui.BubbleActivity
import uniffi.zeron_core.ChatIndicator
import uniffi.zeron_core.SessionRow
import uniffi.zeron_core.WorkspaceSnapshot

/// Posts agent-activity notifications while the app is backgrounded: a chat
/// that starts needing input becomes a conversation notification that the
/// system can float as a bubble, and a run that ends becomes a plain one.
object AgentNotifications {
    const val EXTRA_CHAT = "chat"
    private const val CHANNEL_NEEDS_YOU = "agent-needs-you"
    private const val CHANNEL_ENDED = "agent-ended"

    fun ensureChannels(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (manager.getNotificationChannel(CHANNEL_NEEDS_YOU) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL_NEEDS_YOU, "Agent needs you", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "An agent is waiting on your answer or approval"
                },
            )
        }
        if (manager.getNotificationChannel(CHANNEL_ENDED) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL_ENDED, "Agent finished", NotificationManager.IMPORTANCE_DEFAULT).apply {
                    description = "An agent completed or failed while you were away"
                },
            )
        }
    }

    fun needsYou(context: Context, row: SessionRow) {
        ensureChannels(context)
        val person = Person.Builder()
            .setName(row.harnessLabel ?: "Agent")
            .setIcon(IconCompat.createWithResource(context, R.drawable.zi_status_input))
            .setBot(true)
            .build()
        // Bubbles require a long-lived shortcut carrying the same conversation id.
        val shortcut = ShortcutInfoCompat.Builder(context, shortcutId(row.id))
            .setLongLived(true)
            .setShortLabel(row.title.ifBlank { "Zeron chat" })
            .setIcon(IconCompat.createWithResource(context, R.mipmap.ic_launcher))
            .setIntent(openIntent(context, row.id).setAction(Intent.ACTION_VIEW))
            .setPerson(person)
            .build()
        runCatching { ShortcutManagerCompat.pushDynamicShortcut(context, shortcut) }
            .onFailure { Log.w("Zeron", "shortcut push refused", it) }
        val bubbleIntent = PendingIntent.getActivity(
            context,
            row.id.hashCode(),
            Intent(context, BubbleActivity::class.java)
                .setAction(Intent.ACTION_VIEW)
                .putExtra(EXTRA_CHAT, row.id),
            // The system mutates bubble intents when expanding them.
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val bubble = NotificationCompat.BubbleMetadata.Builder(
            bubbleIntent,
            IconCompat.createWithResource(context, R.drawable.zi_status_input),
        )
            .setDesiredHeight(640)
            .build()
        val style = NotificationCompat.MessagingStyle(person)
            .setConversationTitle(row.title.ifBlank { null })
            .addMessage(row.preview ?: "Waiting on your input", System.currentTimeMillis(), person)
        val notification = NotificationCompat.Builder(context, CHANNEL_NEEDS_YOU)
            .setSmallIcon(R.drawable.zi_status_input)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setStyle(style)
            .setShortcutId(shortcutId(row.id))
            .addPerson(person)
            .setBubbleMetadata(bubble)
            .setContentIntent(tapIntent(context, row.id))
            .setAutoCancel(true)
            .build()
        post(context, row.id, notification)
    }

    fun ended(context: Context, row: SessionRow, failed: Boolean) {
        ensureChannels(context)
        val notification = NotificationCompat.Builder(context, CHANNEL_ENDED)
            .setSmallIcon(if (failed) R.drawable.zi_danger_triangle else R.drawable.zi_check)
            .setContentTitle(row.title.ifBlank { "Zeron chat" })
            .setContentText(if (failed) "The run failed" else row.preview ?: "Done")
            .setContentIntent(tapIntent(context, row.id))
            .setAutoCancel(true)
            .build()
        post(context, row.id, notification)
    }

    /// Opening a chat settles its notification; a bubbled one is left alone so
    /// the bubble survives.
    fun opened(context: Context, chatId: String) {
        val manager = NotificationManagerCompat.from(context)
        val bubbled = runCatching {
            context.getSystemService(NotificationManager::class.java)
                ?.activeNotifications
                ?.any { it.id == id(chatId) && it.notification.bubbleMetadata != null }
        }.getOrNull() == true
        if (!bubbled) manager.cancel(id(chatId))
    }

    private fun post(context: Context, chatId: String, notification: Notification) {
        if (!NotificationManagerCompat.from(context).areNotificationsEnabled()) return
        runCatching { NotificationManagerCompat.from(context).notify(id(chatId), notification) }
            .onFailure { Log.w("Zeron", "agent notification refused", it) }
    }

    private fun tapIntent(context: Context, chatId: String): PendingIntent = PendingIntent.getActivity(
        context,
        chatId.hashCode(),
        openIntent(context, chatId),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun openIntent(context: Context, chatId: String): Intent =
        Intent(context, MainActivity::class.java)
            .putExtra("route", "chat:$chatId")
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    private fun shortcutId(chatId: String) = "chat:$chatId"

    private fun id(chatId: String) = 7200 + (chatId.hashCode() and 0x3FFFFF)
}

/// Watches agent activity so the user can leave: started (as a plain service)
/// while the app is still visible, because Android 12+ refuses a foreground
/// start from the background. When the app backgrounds it promotes itself to
/// a foreground hold — the allowance was captured at start — keeps the relay
/// client connected, and turns indicator changes into notifications.
class AgentWatchService : Service(), DefaultLifecycleObserver {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var watcher: Job? = null
    private var last: Map<String, ChatIndicator>? = null
    private var held = false
    private var background = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val model = (application as ZeronApplication).model
        running = true
        if (watcher == null) {
            ProcessLifecycleOwner.get().lifecycle.addObserver(this)
            watcher = scope.launch {
                model.workspace.collect { ws -> ws?.let { observe(it) } }
            }
            scope.launch {
                // A needs-input chat changes nothing by itself: hold only while
                // runs are moving, with a short grace for back-to-back turns.
                while (true) {
                    delay(5_000)
                    val ws = model.workspace.value ?: continue
                    if (watchRows(ws).none { it.indicator == ChatIndicator.WORKING || it.indicator == ChatIndicator.WAITING }) {
                        delay(15_000)
                        val again = model.workspace.value
                        if (again == null || watchRows(again).none { it.indicator == ChatIndicator.WORKING || it.indicator == ChatIndicator.WAITING }) {
                            stopSelf()
                            return@launch
                        }
                    }
                }
            }
        }
        return START_NOT_STICKY
    }

    override fun onStart(owner: LifecycleOwner) {
        background = false
        // Seen on screen again: the quiet hold can go, the watcher stays.
        if (held) {
            held = false
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        }
    }

    override fun onStop(owner: LifecycleOwner) {
        background = true
        last = null
        try {
            ServiceCompat.startForeground(
                this,
                NOTIFICATION_ID,
                summary(0, 0),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
            held = true
            (application as? ZeronApplication)?.model?.workspace?.value?.let { update(watchRows(it)) }
        } catch (e: Exception) {
            Log.w("Zeron", "agent watch hold refused", e)
            stopSelf()
        }
    }

    private fun observe(ws: WorkspaceSnapshot) {
        // On screen the UI already shows every change; only the background
        // watcher speaks up.
        if (!background) return
        val rows = watchRows(ws)
        val prev = last
        last = rows.associate { it.id to it.indicator }
        // The first snapshot seeds silently: whatever already needed input was
        // on screen when the app left the foreground.
        if (prev == null) {
            update(rows)
            return
        }
        for (row in rows) {
            val before = prev[row.id] ?: continue
            if (row.indicator == before) continue
            when (row.indicator) {
                ChatIndicator.AWAITING_INPUT -> AgentNotifications.needsYou(this, row)
                ChatIndicator.COMPLETED, ChatIndicator.IDLE ->
                    if (before == ChatIndicator.WORKING || before == ChatIndicator.WAITING) {
                        AgentNotifications.ended(this, row, failed = false)
                    }
                ChatIndicator.ERRORED ->
                    if (before == ChatIndicator.WORKING || before == ChatIndicator.WAITING) {
                        AgentNotifications.ended(this, row, failed = true)
                    }
                else -> {}
            }
        }
        update(rows)
    }

    private fun update(rows: List<SessionRow>) {
        if (!held) return
        val working = rows.count { it.indicator == ChatIndicator.WORKING || it.indicator == ChatIndicator.WAITING }
        val needsYou = rows.count { it.indicator == ChatIndicator.AWAITING_INPUT }
        runCatching {
            NotificationManagerCompat.from(this).notify(NOTIFICATION_ID, summary(working, needsYou))
        }
    }

    private fun summary(working: Int, needsYou: Int): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Agent activity", NotificationManager.IMPORTANCE_LOW).apply {
                    description = "Shown while agents keep working in the background"
                    setShowBadge(false)
                },
            )
        }
        val text = listOfNotNull(
            if (working > 0) "$working working" else null,
            if (needsYou > 0) "$needsYou need${if (needsYou == 1) "s" else ""} you" else null,
        ).joinToString(" · ").ifEmpty { "Watching your agents" }
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.zi_layers)
            .setContentTitle("Agents running")
            .setContentText(text)
            .setContentIntent(open)
            .setSilent(true)
            .setOngoing(true)
            .build()
    }

    override fun onTimeout(startId: Int) = stopSelf()

    override fun onTimeout(startId: Int, fgsType: Int) = stopSelf()

    override fun onDestroy() {
        running = false
        ProcessLifecycleOwner.get().lifecycle.removeObserver(this)
        scope.cancel()
        (application as? ZeronApplication)?.model?.agentWatchEnded()
        super<Service>.onDestroy()
    }

    companion object {
        private const val CHANNEL = "agent-watch"
        private const val NOTIFICATION_ID = 7102

        @Volatile var running = false
            private set

        fun watchRows(ws: WorkspaceSnapshot): List<SessionRow> {
            val seen = HashSet<String>()
            return (ws.front.pinned + ws.front.sections.flatMap { it.sessions } + ws.front.recent)
                .filter { seen.add(it.id) }
                .filter { !it.archived && it.parentChatId == null }
        }

        fun wanted(ws: WorkspaceSnapshot?): Boolean {
            ws ?: return false
            return watchRows(ws).any {
                it.indicator == ChatIndicator.WORKING || it.indicator == ChatIndicator.WAITING
            }
        }

        fun start(context: Context) {
            if (running) return
            // A plain start: the foreground promotion waits for the app to
            // background, which Android only allows because the service began
            // while the app was visible.
            try {
                context.startService(Intent(context, AgentWatchService::class.java))
            } catch (e: Exception) {
                Log.w("Zeron", "agent watch refused", e)
            }
        }
    }
}
