package app.tonearm

import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListItemInfo
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt

/** How rows passed by a dragged one slide aside, as on Windows. */
internal val slideEasing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f)

/** How far a list scrolls each second with a row held right at its edge: at
 *  first, and once held there a while. */
private val edgeSpeed = 1200.dp
private val edgeSpeedHeld = 3600.dp

/**
 * Dragging rows of a list into a new order, the same in every list that
 * has it (the queue's Next up, Edit order and a Party's members; the Windows build's
 * `DragList` does the same). A press on a row's handle picks it up: the
 * row hides, a raised copy ([raisedRow], placed by [liftedAt]) rides on the
 * finger, the rows in between step aside ([rowShift]), and near the list's
 * top or bottom the list scrolls on.
 */
class RowDrag {
    /** The row picked up and where it would drop, by place; -1 none. */
    var from by mutableIntStateOf(-1)
    var to by mutableIntStateOf(-1)
    /** Where the finger is down the list's view, and where on the row it
     *  took hold. */
    var fingerY by mutableFloatStateOf(0f)
    var grab by mutableFloatStateOf(0f)
    var viewHeight by mutableFloatStateOf(0f)
    /** Where the first draggable row would sit in the view, scrolled or
     *  not; kept from the last time one was in sight, as what is above the
     *  rows can be any height. */
    private var rowsTop by mutableFloatStateOf(0f)
    /** The places a held row may take. */
    private var slots by mutableStateOf(0..0)

    val active get() = from >= 0

    /** Where the held row would drop among [slots], measured from a row in
     *  sight; [place] gives a visible item's place, or -1. */
    fun target(list: LazyListState, rowPx: Float, slots: IntRange, place: (LazyListItemInfo) -> Int): Int {
        this.slots = slots
        list.layoutInfo.visibleItemsInfo.firstNotNullOfOrNull { info ->
            place(info).takeIf { it >= 0 }?.let { info to it }
        }?.let { (info, at) -> rowsTop = info.offset - at * rowPx }
        return ((fingerY - grab - rowsTop) / rowPx).roundToInt().coerceIn(slots.first, slots.last.coerceAtLeast(slots.first))
    }

    /** Where the raised copy sits: on the finger, but in the view and never
     *  past the first or last place it could drop. */
    fun liftedY(rowPx: Float): Float {
        val highest = (viewHeight - rowPx).coerceAtLeast(0f)
        val first = (rowsTop + slots.first * rowPx).coerceIn(0f, highest)
        val last = (rowsTop + slots.last * rowPx).coerceIn(first, highest)
        return (fingerY - grab).coerceIn(first, last)
    }
}

/**
 * The list's side of a [RowDrag]: caught here, ahead of the list, so the
 * list doesn't scroll instead, and so the drag lives on when the row
 * scrolls away. Only a press on the handle picks a row up, the rows ending
 * [inset] short of the list's right edge. [place] gives a visible item's place among the rows, or
 * -1 for one that isn't picked up; a held row drops only in [slots]; [onMove] is told a drop that
 * moved one, from place to place.
 */
@Composable
fun Modifier.rowDrag(
    drag: RowDrag,
    list: LazyListState,
    rowPx: Float,
    slots: IntRange,
    enabled: Boolean = true,
    inset: Dp = 0.dp,
    place: (LazyListItemInfo) -> Int,
    onMove: (Int, Int) -> Unit,
): Modifier {
    val density = LocalDensity.current
    val handlePx = with(density) { (56.dp + inset).toPx() }
    val edgePx = with(density) { 72.dp.toPx() }
    val latestPlace by rememberUpdatedState(place)
    val latestMove by rememberUpdatedState(onMove)
    val latestSlots by rememberUpdatedState(slots)
    // Near the list's top or bottom edge the list scrolls under the held
    // row, faster the closer it gets and the longer it is held there. By the
    // clock, so it is as fast on any screen.
    LaunchedEffect(drag, drag.active) {
        if (!drag.active) return@LaunchedEffect
        var last = withFrameNanos { it }
        var held = 0f
        while (true) {
            val now = withFrameNanos { it }
            val seconds = ((now - last) / 1e9f).coerceAtMost(0.05f)
            last = now
            val y = drag.fingerY
            // Its end is what shows over the player and tabs, not behind them.
            val h = drag.viewHeight - list.layoutInfo.afterContentPadding
            val near = when {
                y < edgePx -> -(edgePx - y) / edgePx
                y > h - edgePx -> (y - (h - edgePx)) / edgePx
                else -> 0f
            }
            if (near == 0f) {
                held = 0f
                continue
            }
            held += seconds
            val speed = edgeSpeed + (edgeSpeedHeld - edgeSpeed) * (held / 1.5f).coerceAtMost(1f)
            list.scrollBy(near * with(density) { speed.toPx() } * seconds)
            drag.to = drag.target(list, rowPx, latestSlots, latestPlace)
        }
    }
    return this
        .onSizeChanged { drag.viewHeight = it.height.toFloat() }
        .pointerInput(drag, enabled) {
            if (!enabled) return@pointerInput
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                if (down.position.x < size.width - handlePx) return@awaitEachGesture
                val row = list.layoutInfo.visibleItemsInfo.firstOrNull {
                    down.position.y >= it.offset && down.position.y < it.offset + it.size
                } ?: return@awaitEachGesture
                val at = latestPlace(row)
                if (at < 0) return@awaitEachGesture
                down.consume()
                drag.grab = down.position.y - row.offset
                drag.fingerY = down.position.y
                drag.target(list, rowPx, latestSlots, latestPlace)
                drag.from = at
                drag.to = at
                try {
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val change = event.changes.firstOrNull { it.id == down.id } ?: break
                        change.consume()
                        if (!change.pressed) break
                        drag.fingerY = change.position.y.coerceIn(0f, drag.viewHeight)
                        drag.to = drag.target(list, rowPx, latestSlots, latestPlace)
                    }
                    val a = drag.from
                    val b = drag.target(list, rowPx, latestSlots, latestPlace)
                    if (a >= 0 && a != b) latestMove(a, b)
                } finally {
                    drag.from = -1
                    drag.to = -1
                }
            }
        }
}

/** A row's handle, at its end within reach of [rowDrag]: six dots, to hold
 *  and drag it by. */
@Composable
internal fun DragHandle() {
    Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
        Canvas(Modifier.size(width = 12.dp, height = 18.dp)) {
            val r = 1.6.dp.toPx()
            for (col in 0 until 2) for (row in 0 until 3) {
                drawCircle(
                    Tonearm.dim,
                    radius = r,
                    center = Offset(r + col * (size.width - 2 * r), r + row * (size.height - 2 * r) / 2),
                )
            }
        }
    }
}

/** Row [i] of a dragged list: it steps aside to open the held row's gap,
 *  and hides while it is the one held (its raised copy shows instead). */
@Composable
fun Modifier.rowShift(drag: RowDrag, i: Int, rowPx: Float): Modifier {
    val from = drag.from
    val to = drag.to
    val lifted = i == from
    val shift by animateFloatAsState(
        when {
            from < 0 || lifted -> 0f
            to > from && i in (from + 1)..to -> -rowPx
            to < from && i in to until from -> rowPx
            else -> 0f
        },
        if (from < 0) snap() else tween(180, easing = slideEasing),
        label = "row shift",
    )
    return graphicsLayer {
        // Off at once when the drag ends: the animated value lags a frame
        // behind, which drew the rows a row out of place over the new order.
        translationY = if (from < 0) 0f else shift
        alpha = if (lifted) 0f else 1f
    }
}

/** Where the held row's raised copy rides. */
fun Modifier.liftedAt(drag: RowDrag, rowPx: Float): Modifier = offset {
    IntOffset(0, drag.liftedY(rowPx).roundToInt())
}

/** A row's look: raised, with a shadow, when [lifted]. */
fun Modifier.raisedRow(lifted: Boolean): Modifier {
    val shape = Tonearm.rowShape
    return graphicsLayer {
        if (lifted) {
            shadowElevation = 18.dp.toPx()
            this.shape = shape
            clip = true
        }
    }
        .clip(shape)
        .background(if (lifted) Tonearm.raised else Color.Transparent)
}
