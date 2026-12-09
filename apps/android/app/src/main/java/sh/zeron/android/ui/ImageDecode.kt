package sh.zeron.android.ui

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.io.ByteArrayInputStream
import java.io.IOException

internal const val IMAGE_MAX_SIDE = 3072

internal fun imageSampleSize(width: Int, height: Int, maxSide: Int = IMAGE_MAX_SIDE): Int {
    require(maxSide >= 1) { "a picture needs at least one pixel" }
    val longest = maxOf(width, height).toLong()
    var sample = 1
    while ((longest + sample - 1) / sample > maxSide) sample *= 2
    return sample
}

internal data class ExifTransform(val degrees: Float, val flipX: Boolean) {
    val isIdentity: Boolean get() = degrees == 0f && !flipX
}

internal fun exifTransform(orientation: Int): ExifTransform = when (orientation) {
    ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> ExifTransform(0f, true)
    ExifInterface.ORIENTATION_ROTATE_180 -> ExifTransform(180f, false)
    ExifInterface.ORIENTATION_FLIP_VERTICAL -> ExifTransform(180f, true)
    ExifInterface.ORIENTATION_TRANSPOSE -> ExifTransform(90f, true)
    ExifInterface.ORIENTATION_ROTATE_90 -> ExifTransform(90f, false)
    ExifInterface.ORIENTATION_TRANSVERSE -> ExifTransform(-90f, true)
    ExifInterface.ORIENTATION_ROTATE_270 -> ExifTransform(-90f, false)
    else -> ExifTransform(0f, false)
}

internal fun hasExifOrientation(mime: String): Boolean = mime == "image/jpeg" || mime == "image/webp"

private fun exifOrientation(bytes: ByteArray, mime: String): Int {
    if (!hasExifOrientation(mime)) return ExifInterface.ORIENTATION_NORMAL
    return try {
        ExifInterface(ByteArrayInputStream(bytes))
            .getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)
    } catch (e: IOException) {
        ExifInterface.ORIENTATION_NORMAL
    } catch (e: RuntimeException) {
        ExifInterface.ORIENTATION_NORMAL
    }
}

private fun Bitmap.upright(transform: ExifTransform): Bitmap {
    if (transform.isIdentity) return this
    val matrix = Matrix().apply {
        setRotate(transform.degrees)
        if (transform.flipX) postScale(-1f, 1f)
    }
    val turned = Bitmap.createBitmap(this, 0, 0, width, height, matrix, true)
    if (turned !== this) recycle()
    return turned
}

internal fun decodeImage(bytes: ByteArray, mime: String, maxSide: Int = IMAGE_MAX_SIDE, checkpoint: () -> Unit = {}): ImageBitmap? {
    checkpoint()
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val options = BitmapFactory.Options().apply {
        inSampleSize = imageSampleSize(bounds.outWidth, bounds.outHeight, maxSide)
    }
    checkpoint()
    val decoded = try {
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    } catch (e: OutOfMemoryError) {
        null
    } ?: return null
    val transform = exifTransform(exifOrientation(bytes, mime))
    try {
        checkpoint()
    } catch (e: Throwable) {
        decoded.recycle()
        throw e
    }
    return try {
        decoded.upright(transform).asImageBitmap()
    } catch (e: OutOfMemoryError) {
        null
    }
}
