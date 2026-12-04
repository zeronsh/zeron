package sh.zeron.android.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.toSize

internal const val MIN_ZOOM = 1f
internal const val MAX_ZOOM = 8f

internal const val DOUBLE_TAP_ZOOM = 3f

internal data class ZoomState(val scale: Float = MIN_ZOOM, val offset: Offset = Offset.Zero)

internal fun fitSize(image: Size, container: Size): Size {
    if (image.width <= 0f || image.height <= 0f || container.width <= 0f || container.height <= 0f) return Size.Zero
    val factor = minOf(container.width / image.width, container.height / image.height)
    return Size(image.width * factor, image.height * factor)
}

internal fun panLimit(content: Float, container: Float, scale: Float): Float =
    maxOf(0f, (content * scale - container) / 2f)

internal fun ZoomState.clamped(fit: Size, container: Size): ZoomState {
    val s = scale.coerceIn(MIN_ZOOM, MAX_ZOOM)
    val x = panLimit(fit.width, container.width, s)
    val y = panLimit(fit.height, container.height, s)
    return ZoomState(s, Offset(offset.x.coerceIn(-x, x), offset.y.coerceIn(-y, y)))
}

internal fun ZoomState.zoomedAbout(focus: Offset, pan: Offset, zoom: Float, fit: Size, container: Size): ZoomState {
    val next = (scale * zoom).coerceIn(MIN_ZOOM, MAX_ZOOM)
    val ratio = next / scale
    val fromCentre = focus - Offset(container.width / 2f, container.height / 2f)
    return ZoomState(next, offset * ratio + fromCentre * (1f - ratio) + pan).clamped(fit, container)
}

internal fun ZoomState.doubleTapped(focus: Offset, fit: Size, container: Size): ZoomState =
    if (scale > MIN_ZOOM + 0.01f) ZoomState() else zoomedAbout(focus, Offset.Zero, DOUBLE_TAP_ZOOM, fit, container)

@Composable
internal fun ZoomableImage(bitmap: ImageBitmap, description: String, modifier: Modifier = Modifier) {
    var zoom by remember(bitmap) { mutableStateOf(ZoomState()) }
    var container by remember { mutableStateOf(Size.Zero) }
    val fit = remember(bitmap, container) {
        fitSize(Size(bitmap.width.toFloat(), bitmap.height.toFloat()), container)
    }
    Box(
        modifier
            .fillMaxSize()
            .clipToBounds()
            .onSizeChanged {
                container = it.toSize()
                zoom = ZoomState()
            }
            .pointerInput(bitmap, container) {
                detectTransformGestures { centroid, pan, gestureZoom, _ ->
                    zoom = zoom.zoomedAbout(centroid, pan, gestureZoom, fit, container)
                }
            }
            .pointerInput(bitmap, container) {
                detectTapGestures(onDoubleTap = { tap -> zoom = zoom.doubleTapped(tap, fit, container) })
            },
    ) {
        Image(
            bitmap,
            description,
            Modifier.fillMaxSize().graphicsLayer {
                scaleX = zoom.scale
                scaleY = zoom.scale
                translationX = zoom.offset.x
                translationY = zoom.offset.y
            },
            contentScale = ContentScale.Fit,
        )
    }
}
