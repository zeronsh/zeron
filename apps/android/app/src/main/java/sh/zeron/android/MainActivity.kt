package sh.zeron.android

import android.content.Intent
import android.content.pm.ApplicationInfo
import android.os.Build
import android.os.Bundle
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import sh.zeron.android.core.LaunchOptions
import sh.zeron.android.ui.ZeronRoot

class MainActivity : ComponentActivity() {
    private val model get() = (application as ZeronApplication).model

    override fun onCreate(savedInstanceState: Bundle?) {
        installSplashScreen()
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        val extras = intent.extras
        val debuggable = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        val rig = extras.takeIf { debuggable }
        model.boot(
            LaunchOptions(
                demo = extras?.getBoolean("demo") == true,
                fast = extras?.getBoolean("fast") == true,
                longReply = extras?.getBoolean("longreply") == true,
                big = extras?.getBoolean("big") == true,
                huge = extras?.getBoolean("huge") == true,
                noProjects = extras?.getBoolean("noprojects") == true,
                signedOut = extras?.getBoolean("signedout") == true,
                route = extras?.getString("route"),
                companion = extras?.getString("companion"),
                terminalDemo = extras?.getBoolean("terminal-demo") == true,
                cloud = extras?.getBoolean("cloud") == true,
                wallpaper = extras?.getString("wallpaper"),
                wallpaperEffect = extras?.getString("wallpaper-effect"),
                voicePreview = extras?.getBoolean("voice-preview") == true,
                voiceStage = extras?.getBoolean("voice-stage") == true,
                remoteVoice = extras?.getBoolean("remote-voice") == true,
                voiceSelfTest = extras?.getBoolean("voice-selftest") == true,
                dev = rig?.getString("dev-user")?.let { user -> rig.getString("dev-org")?.let { org -> user to org } },
                edge = rig?.getString("edge"),
                noRelayLayer = rig?.getBoolean("no-relay-layer") == true,
                sendOnOpen = rig?.getString("send-on-open"),
            ),
        )
        handleCallback(intent)
        setContent { ZeronRoot(model) }
    }

    private val fastestModeId by lazy { fastestDisplayModeId() }
    private val releaseFastestMode = Runnable { preferDisplayMode(0) }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                window.decorView.removeCallbacks(releaseFastestMode)
                preferDisplayMode(fastestModeId)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL ->
                window.decorView.postDelayed(releaseFastestMode, 10_000)
        }
        return super.dispatchTouchEvent(ev)
    }

    private fun preferDisplayMode(id: Int) {
        if (window.attributes.preferredDisplayModeId != id) {
            window.attributes = window.attributes.apply { preferredDisplayModeId = id }
        }
    }

    private fun fastestDisplayModeId(): Int {
        @Suppress("DEPRECATION")
        val display = (if (Build.VERSION.SDK_INT >= 30) display else windowManager.defaultDisplay) ?: return 0
        val current = display.mode
        return display.supportedModes
            .filter { it.physicalWidth == current.physicalWidth && it.physicalHeight == current.physicalHeight }
            .maxByOrNull { it.refreshRate }?.modeId ?: 0
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleCallback(intent)
    }

    private fun handleCallback(intent: Intent?) {
        if (sh.zeron.android.voice.VoiceController.opensStage(intent)) {
            if (model.voice.live) model.voice.requestStage()
            return
        }
        val route = intent?.getStringExtra("route")
        if (route?.startsWith("chat:") == true) model.requestOpen(route.removePrefix("chat:"))
        val data = intent?.data ?: return
        if (data.scheme != "zeron") return
        if (data.host == "callback") model.handleCallback(data.toString()) else model.browser.links.tryEmit(data)
    }

    override fun onResume() {
        super.onResume()
        model.browser.resumes.tryEmit(Unit)
    }
}
