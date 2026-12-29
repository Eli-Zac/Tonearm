package app.tonearm

import androidx.activity.BackEventCompat
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

// The system's own curve for a back swipe: most of the way early on.
private val curve = CubicBezierEasing(0.1f, 0.1f, 0f, 1f)

/**
 * A swipe from the screen's edge to go back, while it is held: what it would
 * close follows the finger, showing what is under it. Let go, that goes the
 * rest of the way; taken back to the edge, it returns. Made with
 * [rememberBackSwipe] and driven by a [BackSwipeHandler]. Its numbers change
 * every frame: read them only while drawing.
 */
@Stable
class BackSwipe(private val scope: CoroutineScope) {
    /** How far the finger has taken it, 0 to 1. */
    var pull by mutableFloatStateOf(0f)
        private set

    /** Once let go to close, how far along that is, 0 to 1. */
    var gone by mutableFloatStateOf(0f)
        private set

    /** Held, or on its way back from a swipe given up. */
    var held by mutableStateOf(false)
        private set

    /** Let go, and closing. */
    var going by mutableStateOf(false)
        private set

    private var settling: Job? = null

    /** What is left of the pull while a sheet's own slide takes over: both
     *  run on one curve, so together they only ever go down. */
    val sinking get() = pull * (1f - gone)

    internal fun follow(event: BackEventCompat) {
        settling?.cancel()
        gone = 0f
        going = false
        held = true
        pull = curve.transform(event.progress)
    }

    internal fun giveUp() = settle {
        animate(pull, 0f, animationSpec = tween(200, easing = FastOutSlowInEasing)) { v, _ -> pull = v }
        held = false
    }

    internal fun go() {
        held = false
        // A press of the back button has nothing to carry on from.
        if (pull == 0f) return
        going = true
        settle {
            animate(0f, 1f, animationSpec = tween(220, easing = FastOutSlowInEasing)) { v, _ -> gone = v }
            going = false
            pull = 0f
            gone = 0f
        }
    }

    private fun settle(run: suspend () -> Unit) {
        settling?.cancel()
        settling = scope.launch { run() }
    }
}

@Composable
fun rememberBackSwipe(): BackSwipe {
    val scope = rememberCoroutineScope()
    return remember { BackSwipe(scope) }
}

/** Back, by swipe or button, runs [onBack], and a swipe moves [swipe] while
 *  it is held. The last one composed goes first, as with `BackHandler`.
 *  [asks]: it asks before it closes, so what was swiped comes back. */
@Composable
fun BackSwipeHandler(swipe: BackSwipe, enabled: Boolean = true, asks: Boolean = false, onBack: () -> Unit) {
    val close by rememberUpdatedState(onBack)
    val stays by rememberUpdatedState(asks)
    PredictiveBackHandler(enabled) { events ->
        try {
            events.collect { swipe.follow(it) }
        } catch (e: CancellationException) {
            swipe.giveUp()
            throw e
        }
        if (stays) swipe.giveUp() else swipe.go()
        close()
    }
}

/** What rose from the bottom going down with [swipe]. */
fun Modifier.sinksWith(swipe: BackSwipe): Modifier = graphicsLayer { translationY = swipe.sinking * SINK * size.height }

/** How much of its height a swipe takes a sheet down while held. */
internal const val SINK = 0.2f

/** A whole page going back with [swipe]: it fades where it stands, so what it
 *  shares with the page under it (the account's picture, the corner buttons)
 *  never moves or shows twice, and a held swipe shows all of that page. */
fun Modifier.fadesWith(swipe: BackSwipe): Modifier = graphicsLayer {
    alpha = (1f - FastOutSlowInEasing.transform(((swipe.pull - FADES_FROM) / FADES_OVER).coerceIn(0f, 1f))) * (1f - swipe.gone)
}

// A short stretch of the pull, about where letting go starts to count: both
// pages' words show in it, so a swipe should seldom rest there.
private const val FADES_FROM = 0.28f
private const val FADES_OVER = 0.2f

/**
 * The page in sight, [now], and while [swipe] is held the one Back leads to,
 * [before], under it. Each stays composed as it goes from one to the
 * other, so nothing loads or jumps when the swipe is let go. [id] tells them
 * apart.
 */
@Composable
fun <T : Any> BackPages(now: T, before: T?, swipe: BackSwipe, id: (T) -> Any, page: @Composable (T) -> Unit) {
    // The page held last, which is the one leaving once it is let go.
    var last by remember { mutableStateOf<T?>(null) }
    if (swipe.held) SideEffect { last = now }
    val leaving = last.takeIf { swipe.going && it != null && id(it) != id(now) }
    val under = before.takeIf { swipe.held }
    val moving = leaving != null || under != null
    val pages = listOfNotNull(under, now, leaving)
    Box(Modifier.fillMaxSize()) {
        pages.forEachIndexed { i, shown ->
            key(id(shown)) {
                val front = moving && i == pages.lastIndex
                Box((if (front) Modifier.fadesWith(swipe) else Modifier).fillMaxSize().background(Tonearm.bg)) {
                    page(shown)
                }
            }
        }
        // The page leaving takes no touch meant for the one arriving.
        if (moving) Box(Modifier.fillMaxSize().pointerInput(Unit) { detectTapGestures { } })
    }
}
