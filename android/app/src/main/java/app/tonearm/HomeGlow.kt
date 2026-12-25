package app.tonearm

import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.Image
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import coil3.SingletonImageLoader
import coil3.request.ImageRequest
import coil3.request.SuccessResult
import coil3.request.allowHardware
import coil3.toBitmap
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.layout
import androidx.compose.ui.unit.Constraints

/**
 * The picture YouTube Music puts behind the top of Home, a new one for each
 * mood chip, as its own app shows it: the page's width, darkened under the
 * title and fading into the page below. It takes no height of its own, so
 * nothing under it moves when it comes or changes, and one picture fades
 * into the next as a chip is picked.
 */
/** The picture Home shows and its link. Kept by Home itself, not by the
 *  backdrop: the backdrop is drawn again in a new place as a chip's page
 *  loads and once it has, and starting from nothing each time faded the
 *  picture already showing in again before the new one. */
class Backdrop {
    var url by mutableStateOf("")
    var shown by mutableStateOf<ImageBitmap?>(null)
}

/** The brightest the picture gets, as luma out of 255, as the desktop's
 *  `BRIGHTEST`: white text stays readable on a bright one (Party's orange). */
private const val BRIGHTEST = 105f

/** A copy of [source] with no pixel brighter than [BRIGHTEST], its colour
 *  kept by scaling the three channels alike. Dark pictures come back as
 *  they were. */
private fun tamed(source: android.graphics.Bitmap): android.graphics.Bitmap {
    val bitmap = source.copy(android.graphics.Bitmap.Config.ARGB_8888, true)
    val (w, h) = bitmap.width to bitmap.height
    val pixels = IntArray(w * h)
    bitmap.getPixels(pixels, 0, w, 0, 0, w, h)
    for (i in pixels.indices) {
        val p = pixels[i]
        val r = (p shr 16) and 0xff
        val g = (p shr 8) and 0xff
        val b = p and 0xff
        val luma = 0.2126f * r + 0.7152f * g + 0.0722f * b
        if (luma > BRIGHTEST) {
            val k = BRIGHTEST / luma
            pixels[i] = (p and 0xff000000.toInt()) or
                ((r * k).toInt() shl 16) or ((g * k).toInt() shl 8) or (b * k).toInt()
        }
    }
    bitmap.setPixels(pixels, 0, w, 0, 0, w, h)
    return bitmap
}

@Composable
fun HomeBackdrop(url: String, state: Backdrop) {
    // The picture is loaded first and only then shown, so it always fades
    // in: shown as it was still loading, it cut in once it came.
    val context = LocalContext.current
    LaunchedEffect(url) {
        if (url.isEmpty() || url == state.url) return@LaunchedEffect
        val request = ImageRequest.Builder(context).data(url).allowHardware(false).build()
        val result = SingletonImageLoader.get(context).execute(request)
        if (result is SuccessResult) {
            state.url = url
            val bitmap = result.image.toBitmap()
            state.shown = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) { tamed(bitmap) }.asImageBitmap()
        }
    }
    val shown = state.shown
    Box(
        Modifier.fillMaxWidth().layout { measurable, constraints ->
            val placeable = measurable.measure(constraints.copy(minHeight = 0, maxHeight = Constraints.Infinity))
            layout(placeable.width, 0) { placeable.place(0, 0) }
        },
    ) {
        Crossfade(shown, animationSpec = tween(400), label = "backdrop") { picture ->
            if (picture != null) Box(Modifier.fillMaxWidth().aspectRatio(1500f / 844f * 0.8f)) {
                Image(
                    bitmap = picture,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.matchParentSize(),
                )
                Box(
                    Modifier.matchParentSize().background(
                        Brush.verticalGradient(
                            0f to Tonearm.bg.copy(alpha = 0.45f),
                            0.45f to Tonearm.bg.copy(alpha = 0.55f),
                            1f to Tonearm.bg,
                        ),
                    ),
                )
            }
        }
        if (Season.christmas) {
            Snowfall(Modifier.fillMaxWidth().aspectRatio(1500f / 844f * 0.8f))
            FairyLights(Modifier.statusBarsPadding())
        }
    }
}
