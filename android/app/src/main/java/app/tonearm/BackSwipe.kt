package app.tonearm

import androidx.activity.BackEventCompat
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalFocusManager
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.rememberLifecycleOwner
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlin.math.abs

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

    /** How far a page has faded, 0 to 1: with the finger all along the
     *  swipe, a little behind it so a quick one isn't rushed. */
    var faded by mutableFloatStateOf(0f)
        private set

    private var settling: Job? = null
    private var fading: Job? = null
    private var fadesTo = 0f
    private var fadesAt = FOLLOWS

    /** What is left of the pull while a sheet's own slide takes over: both
     *  run on one curve, so together they only ever go down. */
    val sinking get() = pull * (1f - gone)

    internal fun follow(event: BackEventCompat) {
        settling?.cancel()
        // The page before this one was still leaving.
        if (going) {
            fading?.cancel()
            faded = 0f
        }
        gone = 0f
        going = false
        held = true
        pull = curve.transform(event.progress)
        fadeTo((event.progress / FADES_OVER).coerceAtMost(1f), FOLLOWS)
    }

    internal fun giveUp() {
        fadeTo(0f, FINISHES)
        settle {
            animate(pull, 0f, animationSpec = tween(200, easing = FastOutSlowInEasing)) { v, _ -> pull = v }
            fading?.join()
            held = false
        }
    }

    internal fun go() {
        held = false
        // A press of the back button has nothing to carry on from.
        if (pull == 0f) return
        going = true
        fadeTo(1f, FINISHES)
        settle {
            animate(0f, 1f, animationSpec = tween(220, easing = FastOutSlowInEasing)) { v, _ -> gone = v }
            fading?.join()
            going = false
            pull = 0f
            gone = 0f
            faded = 0f
        }
    }

    /** A spring without a bounce, stepped by one loop however often it is
     *  sent elsewhere: an `animateTo` for each move of the finger was stopped
     *  by the next before it had moved at all. */
    private fun fadeTo(to: Float, speed: Float) {
        fadesTo = to
        fadesAt = speed
        if (fading?.isActive == true) return
        fading = scope.launch {
            var moving = 0f
            var last = withFrameNanos { it }
            while (abs(fadesTo - faded) > 0.004f || abs(moving) > 0.05f) {
                withFrameNanos { now ->
                    val dt = ((now - last) / 1e9f).coerceAtMost(0.032f)
                    last = now
                    moving += (fadesAt * fadesAt * (fadesTo - faded) - 2f * fadesAt * moving) * dt
                    moving = moving.coerceIn(-FADES_FASTEST, FADES_FASTEST)
                    faded = (faded + moving * dt).coerceIn(0f, 1f)
                }
            }
            faded = fadesTo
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

/** A page going back, and the one before it coming in: the first is all but
 *  gone before the second shows, so their words never mix and nothing they
 *  share shows twice. */
private val BackSwipe.leavingAlpha get() = 1f - ease(faded / 0.5f)
private val BackSwipe.arrivingAlpha get() = ease((faded - 0.4f) / 0.6f)

private fun ease(at: Float) = at.coerceIn(0f, 1f).let { it * it * (3f - 2f * it) }

/** How much of the longest swipe a page fades over: about as far as a thumb
 *  goes. */
private const val FADES_OVER = 0.45f

/** How closely the fade keeps to the finger, and how gently it finishes once
 *  let go. */
private const val FOLLOWS = 26f
private const val FINISHES = 13f

/** The most it fades in a second, so a flick still shows it. */
private const val FADES_FASTEST = 3f

/** How many pages out of sight stay built. */
private const val KEPT = 2

/** Whether the page this is on shows at all. One kept out of sight has
 *  nothing to animate. */
val LocalPageInSight = compositionLocalOf { true }

/** Counts the times the page this is on has come into sight. A page kept
 *  while another was over it isn't built again on Back, so what it reads as it
 *  opens is keyed by this. */
val LocalPageVisit = compositionLocalOf { 1 }

/** The pages lately left, the last one last. Changed only while composing. */
private class LeftPages<T : Any>(private val id: (T) -> Any) {
    val pages = ArrayList<T>()
    private var front: T? = null

    fun turnTo(now: T, keeps: (T) -> Boolean, open: Set<Any>) {
        front?.takeIf { id(it) != id(now) && keeps(it) }?.let(::keep)
        front = now
        pages.removeAll { id(it) == id(now) || id(it) !in open }
        while (pages.size > KEPT) pages.removeAt(0)
    }

    fun keep(page: T) {
        pages.removeAll { id(it) == id(page) }
        pages.add(page)
    }
}

/**
 * The page in sight, [now], and while [swipe] is held the one Back leads to,
 * [before], coming in under it. [id] tells them apart, and [open] is the ids
 * of all that are open.
 *
 * The last few left stay built, unseen and still, where [keeps] says so:
 * building one as a swipe began held the whole app up for a moment.
 */
@Composable
fun <T : Any> BackPages(
    now: T,
    before: T?,
    swipe: BackSwipe,
    id: (T) -> Any,
    open: Set<Any>,
    keeps: (T) -> Boolean,
    page: @Composable (T) -> Unit,
) {
    val left = remember { LeftPages(id) }
    left.turnTo(now, keeps, open)
    // The page held last, which is the one leaving once it is let go.
    var last by remember { mutableStateOf<T?>(null) }
    if (swipe.held) SideEffect { last = now }
    val leaving = last.takeIf { swipe.going && it != null && id(it) != id(now) }
    val under = before.takeIf { swipe.held }
    if (under != null && keeps(under)) left.keep(under)
    val moving = leaving != null || under != null
    // Let go, the page gone back to is on top at once, so it takes the first
    // tap while the other still fades.
    val shown = listOfNotNull(under, leaving, now)
    val unseen = left.pages.filter { p -> shown.none { id(it) == id(p) } }
    Box(Modifier.fillMaxSize()) {
        (unseen + shown).forEachIndexed { i, place ->
            key(id(place)) {
                val inSight = i >= unseen.size
                val goes = if (leaving != null) place == leaving else place == now
                Box(
                    Modifier.graphicsLayer {
                        alpha = if (!inSight) 0f else if (!moving) 1f else if (goes) swipe.leavingAlpha else swipe.arrivingAlpha
                    }.fillMaxSize().background(Tonearm.bg)
                        // No touch goes through to a page under this one.
                        .pointerInput(Unit) { },
                ) {
                    PageLife(current = id(place) == id(now), inSight) { page(place) }
                }
            }
        }
    }
}

/** What a page is told of its place. One that isn't the [current] is stopped,
 *  as the app is in the background: its videos wait and Back is not its. */
@Composable
private fun PageLife(current: Boolean, inSight: Boolean, page: @Composable () -> Unit) {
    val visits = remember { intArrayOf(0, 0) }
    if (current && visits[0] == 0) visits[1]++
    visits[0] = if (current) 1 else 0
    val focus = LocalFocusManager.current
    LaunchedEffect(current) { if (!current) focus.clearFocus(force = true) }
    CompositionLocalProvider(
        LocalLifecycleOwner provides rememberLifecycleOwner(if (current) Lifecycle.State.RESUMED else Lifecycle.State.CREATED),
        LocalPageInSight provides inSight,
        LocalPageVisit provides visits[1].coerceAtLeast(1),
        content = page,
    )
}
