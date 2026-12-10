package sh.zeron.android.core

import android.content.Context
import android.net.Uri
import androidx.browser.customtabs.CustomTabsIntent
import kotlinx.coroutines.flow.MutableSharedFlow

class BrowserReturns {
    val links = MutableSharedFlow<Uri>(extraBufferCapacity = 8)
    val resumes = MutableSharedFlow<Unit>(extraBufferCapacity = 8)

    fun open(context: Context, url: String) {
        CustomTabsIntent.Builder().build().launchUrl(context, Uri.parse(url))
    }

    companion object {
        const val SIGNED_IN = "zeron://provider-auth/done"
    }
}
