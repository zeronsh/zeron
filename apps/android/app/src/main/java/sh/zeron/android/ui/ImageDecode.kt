package sh.zeron.android.ui

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.io.ByteArrayInputStream
import java.io.IOException

/**
 * The longest side, in pixels, a decoded picture is kept at. A 10 MiB file can
 * hold a picture of hundreds of megapixels; decoded whole it would not fit in
 * memory, and a bitmap past the GPU's texture size can't be drawn. At this size
 * a picture is at most about 36 MB, and a phone screen can still zoom in on it.
 */
internal const val IMAGE_MAX_SIDE = 3072

/**
 * The `inSampleSize` that brings a `width` × `height` picture to at most
 * `maxSide` on its longest side: a power of two, the smallest that does (1 when
 * it already fits, which `BitmapFactory` reads as "don't scale").
 */
internal fun imageSampleSize(width: Int, height: Int, maxSide: Int = IMAGE_MAX_SIDE): Int {
    require(maxSide >= 1) { "a picture needs at least one pixel" }
    val longest = maxOf(width, height).toLong()
    var sample = 1
    // A decoder rounds a sampled side up, so the check does too.
    while ((longest + sample - 1) / sample > maxSide) sample *= 2
    return sample
}

/** What turns a decoded picture upright: a turn, then a mirror when `flipX`. */
internal data class ExifTransform(val degrees: Float, val flipX: Boolean) {
    val isIdentity: Boolean get() = degrees == 0f && !flipX
}

/** The turn and mirror an EXIF `orientation` asks for; none for 1 and for any value it doesn't define. */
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

/** Whether a picture of this `mime` can carry an EXIF orientation: JPEG, and WebP (read by `ExifInterface` from API 29, the app's minSdk). */
internal fun hasExifOrientation(mime: String): Boolean = mime == "image/jpeg" || mime == "image/webp"

/** A camera's JPEG is stored sideways and says so in EXIF; `BitmapFactory` ignores that. */
private fun exifOrientation(bytes: ByteArray, mime: String): Int {
    if (!hasExifOrientation(mime)) return ExifInterface.ORIENTATION_NORMAL
    return try {
        ExifInterface(ByteArrayInputStream(bytes))
            .getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)
    } catch (e: IOException) {
        ExifInterface.ORIENTATION_NORMAL
    } catch (e: RuntimeException) {
        // The parser is lenient but not total: a damaged header is no reason to lose the picture.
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

/**
 * The picture in `bytes`, at most `maxSide` on its longest side, or `null`
 * when `BitmapFactory` can't read it (damaged, or not what `mime` says), or when
 * there is not the memory for it. Decodes: call it off the main thread.
 *
 * A decode can't be interrupted, so `checkpoint` is called between its steps
 * (before the bounds, the pixels and the turn); it throws to stop, as
 * `CoroutineScope.ensureActive` does, and what it throws is not caught here.
 */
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
    // Read here, not inside the memory guard below: a stop must reach the caller.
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
