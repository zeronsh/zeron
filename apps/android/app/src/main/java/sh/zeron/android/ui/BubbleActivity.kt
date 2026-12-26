package sh.zeron.android.ui

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import sh.zeron.android.ZeronApplication
import sh.zeron.android.core.AgentNotifications
import sh.zeron.android.core.LaunchOptions
import sh.zeron.android.design.ZeronTheme

/// Hosts one chat inside a conversation bubble: the floating window the
/// system offers on an agent's needs-you notification.
class BubbleActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        val chatId = intent.getStringExtra(AgentNotifications.EXTRA_CHAT)
        if (chatId == null) {
            finish()
            return
        }
        val model = (application as ZeronApplication).model
        // The bubble may be the process's first window; a booted model keeps
        // its launch options.
        if (model.client.value == null) model.boot(LaunchOptions())
        AgentNotifications.opened(this, chatId)
        setContent {
            val appearance by model.appearance.collectAsState()
            ZeronTheme(appearance) {
                SessionScreen(model, chatId, onBack = { finish() })
            }
        }
    }
}
