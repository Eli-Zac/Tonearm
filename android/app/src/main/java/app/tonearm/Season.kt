package app.tonearm

import android.animation.ValueAnimator
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import kotlin.math.min
import kotlin.math.sin
import uniffi.tonearm_android.Tonearm as Core

/** Holiday themes, as the desktop's `Season`: whether Tonearm is dressed
 *  for Christmas. Asked again each time the app opens. */
object Season {
    var christmas by mutableStateOf(false)
        private set
    /** Snow falls over Home for a moment each time Tonearm starts. */
    var snowed by mutableStateOf(false)

    fun refresh(core: Core) {
        christmas = core.christmas()
    }
}

/** A string of fairy lights across the width: one tile, repeated. */
@Composable
fun FairyLights(modifier: Modifier = Modifier) {
    val tile = painterResource(R.drawable.fairy_lights)
    Canvas(modifier.fillMaxWidth().height(28.dp).clipToBounds()) {
        val width = size.height * tile.intrinsicSize.width / tile.intrinsicSize.height
        var x = 0f
        while (x < size.width) {
            translate(left = x) { with(tile) { draw(Size(width, this@Canvas.size.height)) } }
            x += width
        }
    }
}

/** The logo in its hat, before Home's title. */
@Composable
fun ChristmasLogo() =
    Image(painterResource(R.drawable.logo_christmas), null, Modifier.padding(end = 10.dp).size(32.dp))

private const val SNOW_SECS = 14f
private const val FLAKES = 26

/** Snow, the desktop's `Snowfall`: falls for a while, then is gone for
 *  good, so nothing keeps drawing. Not with animations off. */
@Composable
fun Snowfall(modifier: Modifier = Modifier) {
    if (Season.snowed || !ValueAnimator.areAnimatorsEnabled()) return
    var secs by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(Unit) {
        val start = withFrameNanos { it }
        while (secs < SNOW_SECS) withFrameNanos { secs = (it - start) / 1_000_000_000f }
        Season.snowed = true
    }
    Canvas(modifier) {
        val shown = min(1f, min(secs / 1.5f, (SNOW_SECS - secs) / 3f)).coerceAtLeast(0f)
        for (i in 0 until FLAKES) {
            // From 0 far away, small, slow and faint, to 1 close by.
            val near = i * 0.618f % 1f
            val down = (secs * (18f + 30f * near) / size.height.toDp().value + i * 0.569f) % 1f
            val x = i * 0.755f % 1f * size.width + sin(secs * 0.6f + i) * (6f + 10f * near).dp.toPx()
            val alpha = shown * min(1f, 2f * (1f - down)) * (0.2f + 0.45f * near)
            drawCircle(Color.White.copy(alpha = alpha), (1f + 1.8f * near).dp.toPx(), Offset(x, down * size.height))
        }
    }
}
