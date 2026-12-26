package app.tonearm

import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sign

/** Swiped right: into the queue. The green the charts' rises use. */
private val QueueGreen = Color(0xFF3EC46D)
/** Swiped left: out of the list. The red the charts' falls use. */
private val RemoveRed = Color(0xFFFF4F5E)

/**
 * A song row that swipes, as Spotify's lists do. From left to right it adds
 * the song to the queue; where the list lets songs be taken out, from right
 * to left it asks to take it out (`onRemove` shows the question). The row
 * follows the finger and uncovers a coloured panel with the action's icon, which
 * grows and the phone ticks once the swipe has gone far enough. Let go
 * there and the row springs back and the action happens; let go short of
 * it and nothing does. Either can be null, and then that way doesn't move.
 * Rows in it keep their own side padding, so the panel starts at the screen's edge.
 */
@Composable
fun SwipeRow(
    onQueue: (() -> Unit)?,
    onRemove: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    if (onQueue == null && onRemove == null) {
        content()
        return
    }
    val queue by rememberUpdatedState(onQueue)
    val remove by rememberUpdatedState(onRemove)
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    val mark = with(LocalDensity.current) { 96.dp.toPx() }
    var width by remember { mutableFloatStateOf(0f) }
    // How far the row is pulled: right is positive.
    var pulled by remember { mutableFloatStateOf(0f) }
    // How far the finger is from where the row rests, further than `pulled`
    // where the row gives or can't go: back where it began is no swipe.
    var finger by remember { mutableFloatStateOf(0f) }
    // Past the mark, so letting go acts; the tick comes as it changes.
    var armed by remember { mutableStateOf(false) }
    // The spring back after letting go. A new swipe stops it, or it would
    // keep pulling the row home from under the finger.
    var settle by remember { mutableStateOf<Job?>(null) }

    fun limit(x: Float): Float {
        val most = (width * 0.75f).coerceAtLeast(mark)
        val lo = if (remove != null) -most else 0f
        val hi = if (queue != null) most else 0f
        return x.coerceIn(lo, hi)
    }

    val drag = rememberDraggableState { delta ->
        finger += delta
        // Past the mark it gives, so the finger feels where it is.
        val past = (abs(finger) - mark).coerceAtLeast(0f)
        pulled = limit(finger - sign(finger) * past * 0.5f)
        val now = abs(pulled) >= mark
        if (now != armed) {
            armed = now
            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        }
    }

    Box(
        Modifier
            .fillMaxWidth()
            .onSizeChanged { width = it.width.toFloat() }
            .draggable(
                drag,
                Orientation.Horizontal,
                // Springing back, a finger takes hold of the row at once,
                // where it is, with no slop to cross first.
                startDragImmediately = settle?.isActive == true,
                onDragStarted = {
                    settle?.cancel()
                    settle = null
                    finger = pulled + sign(pulled) * (abs(pulled) - mark).coerceAtLeast(0f)
                },
                onDragStopped = { velocity ->
                    val from = pulled
                    val act = abs(from) >= mark
                    armed = false
                    if (act) {
                        if (from > 0) queue?.invoke() else remove?.invoke()
                    }
                    // The flick's speed carries only toward home, and the
                    // spring doesn't bounce.
                    val homeward = if ((from > 0f && velocity < 0f) || (from < 0f && velocity > 0f)) velocity else 0f
                    settle = scope.launch {
                        animate(from, 0f, homeward, spring(dampingRatio = 1f, stiffness = 500f)) { v, _ ->
                            // Never past home: a fast flick's spring would
                            // overshoot and flash the other side's panel,
                            // even on a row that can't go that way.
                            pulled = if (from >= 0f) v.coerceAtLeast(0f) else v.coerceAtMost(0f)
                        }
                        // Home: taps and scrolls on the row act as usual again.
                        settle = null
                    }
                },
            ),
    ) {
        if (pulled != 0f) {
            val right = pulled > 0
            val reached = abs(pulled) >= mark
            val shown = with(LocalDensity.current) { abs(pulled).toDp() }
            // As tall as the row, whatever the list allows.
            Box(Modifier.matchParentSize()) {
                Box(
                    Modifier
                        .align(if (right) Alignment.CenterStart else Alignment.CenterEnd)
                        .width(shown)
                        .fillMaxHeight()
                        .background(if (right) QueueGreen else RemoveRed, if (right) Tonearm.swipedRight else Tonearm.swipedLeft),
                    contentAlignment = Alignment.Center,
                ) {
                    // The icon grows as the swipe reaches the mark.
                    val grow = (abs(pulled) / mark).coerceIn(0f, 1f)
                    Icon(
                        if (right) Icons.addQueue else Icons.trash,
                        // Outline only: the filled font lacks these glyphs.
                        role = IconRole.Nav,
                        tone = IconTone.Dark,
                        modifier = Modifier.graphicsLayer {
                            val s = 0.7f + 0.3f * grow + if (reached) 0.2f else 0f
                            scaleX = s
                            scaleY = s
                            alpha = 0.4f + 0.6f * grow
                        },
                    )
                }
            }
        }
        Box(Modifier.offset { IntOffset(pulled.roundToInt(), 0) }) { content() }
    }
}
