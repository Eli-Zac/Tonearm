package app.tonearm

import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.lerp

/**
 * Every seek bar's track, to drag or tap: filled up to [value], 0 to 1. It
 * grows taller while a finger is on it, within its own room, so nothing else
 * moves. [onDrag] hears where the finger is, null once it has let go, and
 * [onSeek] where a tap or drag left it. [rest] is the unfilled part, and
 * [marks] go over the track, given its height to read as they draw.
 */
@Composable
internal fun SeekTrack(
    value: Float,
    modifier: Modifier = Modifier,
    rest: Color = Color(0x33FFFFFF),
    loading: Boolean = false,
    /** Only shows the place, for a Party guest who can't seek. */
    fixed: Boolean = false,
    marks: @Composable (() -> Dp) -> Unit = {},
    onDrag: (Float?) -> Unit,
    onSeek: (Float) -> Unit,
) {
    val drag by rememberUpdatedState(onDrag)
    val seek by rememberUpdatedState(onSeek)
    var held by remember { mutableStateOf(false) }
    // Springs, so letting go part way turns it round without a jolt: up at
    // once under the finger, down a little softer.
    val grown = animateFloatAsState(
        if (held) 1f else 0f,
        spring(Spring.DampingRatioNoBouncy, if (held) 1500f else 500f),
        label = "seek bar height",
    )
    val thick = { lerp(4.dp, 10.dp, grown.value) }
    val sweep = if (loading) rememberLoadingSweep() else null
    val shown = value.coerceIn(0f, 1f)
    Box(
        modifier
            .fillMaxWidth()
            .height(28.dp)
            .semantics {
                progressBarRangeInfo = ProgressBarRangeInfo(shown, 0f..1f)
                if (!fixed) setProgress { seek(it.coerceIn(0f, 1f)); true }
            }
            .then(
                if (fixed) Modifier else Modifier
                    // Only watches: the tap and the drag below take the touch.
                    .pointerInput(Unit) {
                        awaitEachGesture {
                            awaitFirstDown(requireUnconsumed = false)
                            held = true
                            try {
                                do { val event = awaitPointerEvent() } while (event.changes.any { it.pressed })
                            } finally {
                                held = false
                            }
                        }
                    }
                    .pointerInput(Unit) {
                        detectTapGestures { seek((it.x / size.width).coerceIn(0f, 1f)) }
                    }
                    .pointerInput(Unit) {
                        var at = 0f
                        fun move(x: Float) {
                            at = (x / size.width).coerceIn(0f, 1f)
                            drag(at)
                        }
                        detectHorizontalDragGestures(
                            onDragStart = { move(it.x) },
                            onDragEnd = { seek(at); drag(null) },
                            onDragCancel = { drag(null) },
                        ) { change, _ -> move(change.position.x) }
                    },
            ),
        contentAlignment = Alignment.CenterStart,
    ) {
        // Drawn, not laid out: a layout's height steps in whole pixels.
        Canvas(Modifier.matchParentSize()) {
            val h = thick().toPx()
            fun bar(brush: Brush) =
                drawRoundRect(brush, Offset(0f, (size.height - h) / 2), Size(size.width, h), CornerRadius(h / 2))
            when {
                sweep != null -> {
                    bar(SolidColor(rest))
                    bar(loadingBand(sweep.value))
                }
                shown <= 0f -> bar(SolidColor(rest))
                else -> bar(Brush.horizontalGradient(0f to Tonearm.text, shown to Tonearm.text, shown to rest, 1f to rest))
            }
        }
        marks(thick)
    }
}
