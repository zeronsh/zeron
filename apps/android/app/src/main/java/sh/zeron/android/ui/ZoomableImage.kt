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

/** How far a picture zooms, as a multiple of the size it fits the screen at. */
internal const val MIN_ZOOM = 1f
internal const val MAX_ZOOM = 8f

/** What a double tap zooms to from the fitted size. */
internal const val DOUBLE_TAP_ZOOM = 3f

/**
 * How a picture is shown: `scale` (1 = fitted to the screen) and `offset`, how
 * far its centre has moved from the screen's centre, in pixels. The picture is
 * scaled about its centre, then moved, as `graphicsLayer` does.
 */
internal data class ZoomState(val scale: Float = MIN_ZOOM, val offset: Offset = Offset.Zero)

/** `image` fitted inside `container`, keeping its proportions; empty when either has no size. */
internal fun fitSize(image: Size, container: Size): Size {
    if (image.width <= 0f || image.height <= 0f || container.width <= 0f || container.height <= 0f) return Size.Zero
    val factor = minOf(container.width / image.width, container.height / image.height)
    return Size(image.width * factor, image.height * factor)
}

/** How far a `content`-long picture, scaled, can move from the centre of a `container` before an edge leaves it: none when it is smaller. */
internal fun panLimit(content: Float, container: Float, scale: Float): Float =
    maxOf(0f, (content * scale - container) / 2f)

/** This state kept in range: the zoom within [MIN_ZOOM, MAX_ZOOM], the picture never moved so far that an edge of it shows a gap. */
internal fun ZoomState.clamped(fit: Size, container: Size): ZoomState {
    val s = scale.coerceIn(MIN_ZOOM, MAX_ZOOM)
    val x = panLimit(fit.width, container.width, s)
    val y = panLimit(fit.height, container.height, s)
    return ZoomState(s, Offset(offset.x.coerceIn(-x, x), offset.y.coerceIn(-y, y)))
}

/**
 * A pinch or drag: the point `focus` (in the container's own coordinates)
 * moves by `pan` and the picture grows by `zoom` about it, so the part of the
 * picture under the fingers stays under them.
 */
internal fun ZoomState.zoomedAbout(focus: Offset, pan: Offset, zoom: Float, fit: Size, container: Size): ZoomState {
    val next = (scale * zoom).coerceIn(MIN_ZOOM, MAX_ZOOM)
    val ratio = next / scale
    val fromCentre = focus - Offset(container.width / 2f, container.height / 2f)
    return ZoomState(next, offset * ratio + fromCentre * (1f - ratio) + pan).clamped(fit, container)
}

/** A double tap: back to the fitted picture when zoomed in, else zoomed in on the tapped point. */
internal fun ZoomState.doubleTapped(focus: Offset, fit: Size, container: Size): ZoomState =
    if (scale > MIN_ZOOM + 0.01f) ZoomState() else zoomedAbout(focus, Offset.Zero, DOUBLE_TAP_ZOOM, fit, container)

/**
 * A picture fitted to its space, with pinch to zoom, drag to move (while
 * zoomed) and double tap to zoom in or back out.
 */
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
                // A new size (rotation, split screen) is a new fit: start from it.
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
