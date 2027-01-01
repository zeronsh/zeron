package sh.zeron.android.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.zeron_core.ComposerPicks
import uniffi.zeron_core.ComposerQuery
import uniffi.zeron_core.FileMatch
import uniffi.zeron_core.InvocationMatch
import uniffi.zeron_core.OutgoingAttachment
import uniffi.zeron_core.composerQuery
import java.io.ByteArrayOutputStream
import java.util.UUID
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

class StagedImage(val id: String, val name: String, val bytes: ByteArray, val thumb: ImageBitmap) {
    val outgoing get() = OutgoingAttachment(name, "image/jpeg", bytes)
}

@Stable
class ComposerModel(initial: String = "") {
    private val picks = ComposerPicks()
    var value by mutableStateOf(shown(initial))
    val images = mutableStateListOf<StagedImage>()

    val text: String get() = picks.encode(value.text)
    val hasContent: Boolean get() = value.text.isNotBlank() || images.isNotEmpty()

    private fun shown(s: String): TextFieldValue {
        val plain = picks.load(s)
        return TextFieldValue(plain, TextRange(plain.length))
    }

    fun setText(s: String) {
        value = shown(s)
    }

    fun clear() {
        setText("")
        images.clear()
    }

    fun activeQuery(): ComposerQuery? =
        if (value.selection.collapsed) composerQuery(value.text, value.selection.start.toUInt()) else null

    fun insertMention(file: FileMatch) = insert { picks.addFile(file.path, file.isDir) }

    fun insertInvocation(found: InvocationMatch) = insert { picks.addInvocation(found) }

    private fun insert(pick: () -> String) {
        val start = activeQuery()?.start?.toInt() ?: return
        val token = pick()
        val t = value.text
        val next = t.substring(0, start) + token + " " + t.substring(value.selection.start)
        value = TextFieldValue(next, TextRange(start + token.length + 1))
    }

    fun encoded(): String = text.trim()
}

object Staging {
    const val MAX_IMAGES = 8
    private const val MAX_SIDE = 2560
    private const val MAX_BYTES = 24 * 1024 * 1024

    suspend fun stage(context: Context, uri: Uri): StagedImage? = withContext(Dispatchers.IO) {
        runCatching {
            val source = ImageDecoder.createSource(context.contentResolver, uri)
            val bitmap = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                val w = info.size.width
                val h = info.size.height
                val scale = min(1f, MAX_SIDE.toFloat() / max(w, h))
                if (scale < 1f) decoder.setTargetSize((w * scale).roundToInt(), (h * scale).roundToInt())
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            }
            stage(bitmap)
        }.getOrNull()
    }

    fun stage(bitmap: Bitmap): StagedImage? {
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.JPEG, 86, out)
        val bytes = out.toByteArray()
        if (bytes.size > MAX_BYTES) return null
        val t = 180f / max(bitmap.width, bitmap.height)
        val thumb = if (t < 1f) Bitmap.createScaledBitmap(bitmap, (bitmap.width * t).roundToInt(), (bitmap.height * t).roundToInt(), true) else bitmap
        val id = UUID.randomUUID().toString()
        return StagedImage(id, "image-${id.take(8)}.jpg", bytes, thumb.asImageBitmap())
    }
}
