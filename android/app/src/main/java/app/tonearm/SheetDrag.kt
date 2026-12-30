package app.tonearm

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * A sheet that rises from the bottom (a song's menu, the sleep timer,
 * Devices) and can be pulled down to close. It follows the finger down;
 * let go past a quarter of its height, or with a downward flick, and it
 * slides off and closes, otherwise it springs back. Pulling up does
 * nothing. A list inside scrolls first, and the sheet moves once it is at
 * its top.
 *
 * `open` is whether the sheet is wanted. One reopened while still sliding
 * off is the same sheet, so it starts from the top again: it kept how far it
 * had been pulled, and came back as a dimmed screen with no sheet on it.
 *
 * It also takes every touch that lands on it. Without that, a drag on an
 * empty part of the sheet fell through to the dimmed screen behind, whose
 * tap closed the sheet when the finger lifted, up or down.
 */
/** Where a full-height sheet with no ground of its own has got to, so what
 *  is under it can end at its top edge and leave only its background. */
class SheetEdge {
    /** The sheet's top, in pixels from the top; read while drawing. */
    var top by mutableStateOf(NONE)
        internal set

    internal companion object {
        val NONE = { Float.MAX_VALUE }
    }
}

/** A sheet over the whole app, as every one of App's sheets is: the
 *  screen dimmed behind (a tap there, or Back, closes it), the sheet rising
 *  from the bottom, and dragged down to close (`DragToClose`). Not `dim`, the
 *  screen stays as it is, for a sheet that changes what is on it. */
@Composable
fun androidx.compose.foundation.layout.BoxScope.Sheet(open: Boolean, onClose: () -> Unit, dim: Boolean = true, edge: SheetEdge? = null, content: @Composable () -> Unit) {
    // How far off the bottom it is, 1 all the way. Read only while drawing,
    // it moves by parts of a pixel: slid in layout, it went in whole pixels
    // and juddered as it slowed to a stop.
    val off = remember { Animatable(if (open) 0f else 1f) }
    LaunchedEffect(open) {
        if (open) {
            off.animateTo(0f, tween(300, easing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f)))
        } else {
            off.animateTo(1f, tween(220, easing = FastOutSlowInEasing))
        }
    }
    val showing by remember { derivedStateOf { off.value < 1f } }
    if (!open && !showing) return
    // Composed as it opens, so it comes before the pages' and sheets' under it.
    val back = rememberBackSwipe()
    if (open) BackSwipeHandler(back, onBack = onClose)
    Box(
        Modifier.fillMaxSize()
            .graphicsLayer { alpha = 1f - off.value }
            .background(if (dim) androidx.compose.ui.graphics.Color(0x99000000) else androidx.compose.ui.graphics.Color.Transparent)
            .clickable(
                interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
                indication = null,
                onClick = onClose,
            ),
    )
    Box(
        Modifier.align(androidx.compose.ui.Alignment.BottomCenter)
            .graphicsLayer { translationY = off.value * size.height },
    ) {
        DragToClose(open, onClose, back, edge, { off.value }, content)
    }
    // The second tap of a double tap on what opened it picks nothing.
    var opening by remember { mutableStateOf(open) }
    LaunchedEffect(open) {
        opening = open
        delay(350)
        opening = false
    }
    if (opening) {
        Box(
            Modifier.fillMaxSize().pointerInput(Unit) {
                awaitPointerEventScope { while (true) awaitPointerEvent().changes.forEach { it.consume() } }
            },
        )
    }
}

/** What a sheet is drawn on: its rounded top, its grab bar, and [content] from
 *  the top down, kept clear of the status bar, the keyboard and the navigation
 *  bar. What may be too tall for that goes in a [SheetScroll]. */
@Composable
fun SheetFrame(bottom: Dp = 16.dp, content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier
            .statusBarsPadding()
            // A strip of the page left to tap, to close it.
            .padding(top = 24.dp)
            .fillMaxWidth()
            .clip(Tonearm.sheetShape)
            .background(Tonearm.raised)
            .navigationBarsPadding()
            .imePadding()
            .padding(top = 10.dp, bottom = bottom),
    ) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally))
        content()
    }
}

/** The part of a [SheetFrame] that scrolls when the sheet has no room for all
 *  of it. `inside` is for what scrolls. */
@Composable
fun ColumnScope.SheetScroll(inside: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) =
    FadingScroll(Modifier.weight(1f, fill = false).fillMaxWidth(), inside = inside, content = content)

/** Scrolls its content, with a fade at the bottom while more is below. */
@Composable
fun FadingScroll(modifier: Modifier, inside: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    val scroll = rememberScrollState()
    Box(modifier) {
        // Content that fits doesn't stretch when pulled.
        Column(
            Modifier.fillMaxWidth().verticalScroll(scroll, enabled = scroll.canScrollForward || scroll.canScrollBackward).then(inside),
            content = content,
        )
        if (scroll.canScrollForward) {
            Box(
                Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(36.dp)
                    .background(Brush.verticalGradient(listOf(Color.Transparent, Tonearm.raised))),
            )
        }
    }
}

@Composable
fun DragToClose(
    open: Boolean,
    onClose: () -> Unit,
    back: BackSwipe,
    edge: SheetEdge? = null,
    /** How far off the bottom it is held from outside, 1 all the way. */
    off: () -> Float = { 0f },
    content: @Composable () -> Unit,
) {
    val scope = rememberCoroutineScope()
    // How far down the sheet has been pulled, in pixels.
    var y by remember { mutableFloatStateOf(0f) }
    var height by remember { mutableIntStateOf(0) }
    var settling by remember { mutableStateOf<Job?>(null) }
    val flick = with(LocalDensity.current) { 1000.dp.toPx() }
    // Once it is going, so is what catches its touches: it stays the size of
    // the sheet while that slides off, and would take the taps meant for
    // what is under it.
    var closing by remember { mutableStateOf(false) }

    LaunchedEffect(open) {
        if (open) {
            settling?.cancel()
            closing = false
            y = 0f
        }
    }

    if (edge != null) {
        DisposableEffect(edge) {
            edge.top = { if (height == 0) Float.MAX_VALUE else (off() + back.sinking * SINK) * height + y }
            onDispose { edge.top = SheetEdge.NONE }
        }
    }

    fun pull(dy: Float) {
        settling?.cancel()
        y = (y + dy).coerceAtLeast(0f)
    }

    fun settle(speed: Float) {
        settling?.cancel()
        settling = scope.launch {
            if (y > 0f && (y > height / 4f || speed > flick)) {
                closing = true
                animate(y, height.toFloat(), speed, tween(180, easing = FastOutSlowInEasing)) { v, _ -> y = v }
                onClose()
            } else if (y > 0f) {
                animate(y, 0f, speed, spring(stiffness = 600f)) { v, _ -> y = v }
            }
        }
    }

    // A list inside the sheet scrolls first. Pulled down at its top, the
    // rest of the drag moves the sheet; pushed up with the sheet pulled
    // down, the sheet goes back up before the list scrolls.
    val connection = remember {
        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                if (available.y < 0f && y > 0f) {
                    val take = maxOf(available.y, -y)
                    pull(take)
                    return Offset(0f, take)
                }
                return Offset.Zero
            }

            override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
                if (available.y > 0f && source == NestedScrollSource.UserInput) {
                    pull(available.y)
                    return Offset(0f, available.y)
                }
                return Offset.Zero
            }

            override suspend fun onPreFling(available: Velocity): Velocity {
                if (y > 0f) {
                    settle(available.y)
                    return available
                }
                return Velocity.Zero
            }
        }
    }

    Box(
        Modifier
            .onSizeChanged { height = it.height }
            .sinksWith(back)
            .graphicsLayer { translationY = y }
            .nestedScroll(connection)
            .draggable(
                rememberDraggableState { pull(it) },
                Orientation.Vertical,
                enabled = !closing,
                onDragStopped = { speed -> settle(speed) },
            )
            // Taps on the sheet itself stay on it.
            .then(if (closing) Modifier else Modifier.pointerInput(Unit) { detectTapGestures { } }),
    ) {
        content()
    }
}

/**
 * Whether a side panel is open, and how far out it is drawn: 0 hidden, 1
 * all the way. Kept outside the panel so the page it pushes aside can
 * follow it (`pushedBy`).
 */
@Stable
class SidePanelState {
    var open by mutableStateOf(false)

    /** How far out it is drawn, 0 to 1. */
    var fraction by mutableFloatStateOf(0f)
        internal set

    /** The same while a back swipe is taking it in. */
    internal fun out(back: BackSwipe) = fraction * (1f - SINK * back.sinking)

    /** Its width in pixels, once laid out. */
    var widthPx by mutableFloatStateOf(0f)
        internal set

    /** Let go by a drag, which carries it the rest of the way itself. */
    internal var flung = false

    /** Whether it is drawn at all. Read while composing, it changes only
     *  as it opens or finishes closing, not on every frame of a drag. */
    internal val shown by derivedStateOf { open || fraction > 0f }
}

/** Moves the page aside as [panel] comes out, as Spotify's sidebar does. */
fun Modifier.pushedBy(panel: SidePanelState, back: BackSwipe): Modifier = graphicsLayer { translationX = -panel.out(back) * panel.widthPx }

/**
 * A panel over the whole app from the right edge (the profile sidebar),
 * the side counterpart of [Sheet]: the page dimmed behind it (a tap there
 * closes it), the panel sliding in, and dragged to the right to close. It
 * follows the finger; let go past a quarter of its width, or with a flick
 * to the right, and it slides away, otherwise it springs back. The page
 * moves aside with it through [pushedBy]. Back closing it is App's.
 */
@Composable
fun androidx.compose.foundation.layout.BoxScope.SidePanel(state: SidePanelState, back: BackSwipe, content: @Composable () -> Unit) {
    val flick = with(LocalDensity.current) { 1000.dp.toPx() }
    // Opened or closed by a tap or Back. A drag that lets go settles it
    // itself, at the speed the finger had.
    LaunchedEffect(state.open) {
        if (state.flung) return@LaunchedEffect
        animate(state.fraction, if (state.open) 1f else 0f, animationSpec = tween(260, easing = FastOutSlowInEasing)) { v, _ ->
            state.fraction = v
        }
    }
    if (!state.shown) return
    Box(
        Modifier.fillMaxSize()
            .graphicsLayer { alpha = state.out(back) }
            .background(androidx.compose.ui.graphics.Color(0x99000000))
            .clickable(
                interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
                indication = null,
            ) { state.open = false },
    )
    Box(
        Modifier.align(androidx.compose.ui.Alignment.CenterEnd)
            .fillMaxHeight()
            .fillMaxWidth(0.86f)
            .onSizeChanged { state.widthPx = it.width.toFloat() }
            .graphicsLayer { translationX = (1f - state.out(back)) * size.width }
            .background(Tonearm.raised)
            .draggable(
                orientation = Orientation.Horizontal,
                state = rememberDraggableState { dx ->
                    if (state.widthPx > 0f) state.fraction = (state.fraction - dx / state.widthPx).coerceIn(0f, 1f)
                },
                onDragStopped = { speed ->
                    // Out past three quarters, or flicked to the left, it
                    // stays; otherwise it closes. Either way it goes on at
                    // the finger's speed (to the right is closing), with
                    // no bounce, rather than a fixed-length slide.
                    val close = speed > flick || (state.fraction < 0.75f && speed > -flick)
                    val velocity = if (state.widthPx > 0f) -speed / state.widthPx else 0f
                    val settle = spring<Float>(dampingRatio = 1f, stiffness = 500f)
                    state.flung = true
                    if (close) state.open = false
                    try {
                        animate(state.fraction, if (close) 0f else 1f, velocity, settle) { v, _ -> state.fraction = v.coerceIn(0f, 1f) }
                    } finally {
                        state.flung = false
                    }
                },
            )
            // Every touch on the panel is its own: none falls through to
            // the dimmed page behind, whose tap would close it.
            .pointerInput(Unit) { detectTapGestures { } },
    ) {
        content()
    }
}
