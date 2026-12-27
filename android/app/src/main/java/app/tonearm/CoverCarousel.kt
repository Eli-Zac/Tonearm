package app.tonearm

import androidx.compose.animation.core.AnimationSpec
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.GraphicsLayerScope
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.drawscope.Stroke
import kotlin.math.PI
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.horizontalDrag
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.changedToUpIgnoreConsumed
import androidx.compose.ui.input.pointer.positionChange
import kotlin.math.abs
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.media3.session.MediaController
import coil3.compose.AsyncImage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Tonearm as Core

/** A song's cover, as the carousel holds it. */
data class CoverSong(val id: String, val cover: String?)

/**
 * Now Playing's cover. When the song changes it slides: the new cover in
 * from the right and the old out to the left going forward, the other way
 * going back. It can be dragged sideways too, with the next or previous
 * song's cover coming in beside it; let go far or fast enough and that
 * song plays, the slide carrying on from where the finger left it.
 *
 * Positions are read only while drawing, so a slide or a drag redraws
 * without recomposing. Each cover is keyed by its song, so the one that
 * slides in keeps its image (and moving cover) as it becomes the current.
 */
@Composable
fun CoverCarousel(
    song: CoverSong?,
    index: Int,
    queueVersion: ULong,
    core: Core,
    controller: MediaController,
    modifier: Modifier = Modifier,
    /** The playing song's music video, to show in its cover's place. */
    video: uniffi.tonearm_android.VideoStream? = null,
    onVideoFailed: () -> Unit = {},
    onVideoShown: () -> Unit = {},
    /** Told when a mix's pair animation starts and ends. */
    onMixing: (Boolean) -> Unit = {},
    /** Off, a swipe only gives a little, as with no song that way. */
    canSkip: Boolean = true,
) {
    val skips by rememberUpdatedState(canSkip)
    val scope = rememberCoroutineScope()
    val (gap, margin) = with(LocalDensity.current) { 32.dp.toPx() to 8.dp.toPx() }
    var width by remember { mutableIntStateOf(0) }
    // How far one cover sits from the next: off the screen's edge. A short
    // screen shrinks the cover narrower than the room, and a span of the
    // cover's own width then left the neighbours showing at the sides, so it
    // is measured from the screen, the cover centred on it. Not from where
    // the box is drawn, which the bass pulse moves every frame.
    val screen = LocalWindowInfo.current.containerSize.width
    val span = maxOf(width + gap, (screen + width) / 2f + margin)
    // Where the current cover is, sideways. The others sit a span away.
    // A plain value the finger writes straight into, so the cover keeps up
    // with it frame for frame; slides animate it through `glide`.
    var x by remember { mutableFloatStateOf(0f) }
    // Its speed as the last slide left it, so a swipe's momentum carries on
    // into the next song's slide.
    var speed by remember { mutableFloatStateOf(0f) }
    var slide by remember { mutableStateOf<Job?>(null) }
    fun glide(to: Float, from: Float, spec: AnimationSpec<Float>): Job {
        slide?.cancel()
        return scope.launch {
            animate(x, to, from, spec) { value, v -> x = value; speed = v }
            speed = 0f
        }.also { slide = it }
    }
    // A swipe's slide: a spring, so the finger's speed carries through.
    val swipeSpring = spring<Float>(dampingRatio = 1f, stiffness = 700f)
    var current by remember { mutableStateOf(song) }
    var currentIndex by remember { mutableIntStateOf(index) }
    var leaving by remember { mutableStateOf<CoverSong?>(null) }
    var leavingDir by remember { mutableIntStateOf(1) }
    // While dragging: the songs either side, from the queue.
    var before by remember { mutableStateOf<CoverSong?>(null) }
    var after by remember { mutableStateOf<CoverSong?>(null) }
    // A swipe's direction, waiting for its song to come on.
    var pending by remember { mutableIntStateOf(0) }
    var giveUp by remember { mutableStateOf<Job?>(null) }
    // A mix under way: the song going out, how long the mix runs and how
    // far in it is, in milliseconds. Elapsed is read only while drawing.
    var mixFrom by remember { mutableStateOf<CoverSong?>(null) }
    var mixLength by remember { mutableFloatStateOf(0f) }
    var mixElapsed by remember { mutableFloatStateOf(0f) }
    val mixing = mixFrom != null
    LaunchedEffect(mixing) { onMixing(mixing) }

    // A new song: the old cover goes, the new one comes in a span beyond
    // it, from wherever the old one was.
    LaunchedEffect(song?.id) {
        val old = current
        if (song?.id == old?.id) return@LaunchedEffect
        // A song that arrives with no cover yet takes the one its place beside
        // the current song has already loaded, so the mix or slide never
        // brings in a blank square.
        val arrived = if (song != null && song.cover.isNullOrEmpty()) {
            listOfNotNull(after, before).firstOrNull { it.id == song.id }?.let { song.copy(cover = it.cover) } ?: song
        } else song
        // Where the song is in the queue, read from the core now: the index
        // passed in can lag the song by a moment.
        val now = placeOf(core, song?.id)
        val swiped = pending != 0
        // Back when it is the song that was before (a Tonearm Connect
        // remote's queue starts at the song playing, so its places say
        // nothing), or earlier in the queue.
        val dir = when {
            swiped -> pending
            song != null && song.id == before?.id -> -1
            now in 0 until currentIndex -> -1
            else -> 1
        }
        pending = 0
        giveUp?.cancel()
        // Song | Video: the same song in its other version, so it changes in
        // place instead of sliding in as the next song.
        if (old != null && android.os.SystemClock.uptimeMillis() - VersionSwap.at < 5000) {
            VersionSwap.at = 0
            slide?.cancel()
            x = 0f
            current = arrived
            currentIndex = now
            before = null
            after = null
            return@LaunchedEffect
        }
        // Moved on by a mix long enough to show it: the pair animation, as
        // the desktop's, instead of the slide.
        val mix = if (old == null || swiped || width == 0) null
        else withContext(Dispatchers.IO) { runCatching { core.mixShown() }.getOrNull() }
            ?.takeIf { it.lengthMs >= 2000uL }
        if (mix != null && old != null) {
            slide?.cancel()
            x = 0f
            current = arrived
            currentIndex = now
            before = null
            after = null
            // Before the pair shows, so its first frame isn't drawn where
            // the last mix ended.
            mixElapsed = mix.elapsedMs.toFloat()
            mixFrom = old
            mixLength = mix.lengthMs.toFloat()
            try {
                val start = withFrameMillis { it } - mix.elapsedMs.toLong()
                while (mixFrom != null) {
                    val t = (withFrameMillis { it } - start).toFloat()
                    mixElapsed = t
                    if (t >= mixLength) break
                }
            } finally {
                mixFrom = null
            }
            return@LaunchedEffect
        }
        leaving = old
        leavingDir = dir
        current = arrived
        currentIndex = now
        before = null
        after = null
        try {
            if (old == null || width == 0) {
                slide?.cancel()
                x = 0f
            } else {
                val v = speed
                slide?.cancel()
                x += dir * span
                // A swipe carries on at the finger's speed; a skip from the
                // buttons slides in from rest.
                (if (swiped) glide(0f, v, swipeSpring)
                else glide(0f, 0f, tween(420, easing = FastOutSlowInEasing))).join()
            }
        } finally {
            // Also when a drag cuts the slide short: the old cover must go,
            // or it would stay beside the new one and block every swipe.
            leaving = null
        }
    }
    // The same song's cover can arrive a moment after the song does. Kept in
    // `current` as well, so the cover that slides away on the next skip is
    // the one on show, not the one the song first came with.
    val live = if (song != null && song.id == current?.id && !(song.cover.isNullOrEmpty() && !current?.cover.isNullOrEmpty())) song else current
    SideEffect { if (live !== current) current = live }

    // The songs either side, looked up off the main thread once each song
    // has settled in, so their covers are loaded (off the screen's edges)
    // before a swipe ever starts. Looked up again as the queue moves on or
    // changes: a song's radio comes in after the song has started.
    LaunchedEffect(current?.id, index, queueVersion, leaving == null, pending) {
        if (leaving != null || pending != 0) return@LaunchedEffect
        val id = current?.id ?: return@LaunchedEffect
        val found = withContext(Dispatchers.IO) {
            runCatching {
                val queue = core.queue()
                val i = placeOf(core, id, queue)
                Triple(
                    i,
                    // From the core: a remote's comes from the device that plays.
                    core.songBefore()?.let { CoverSong(it.videoId, bigCover(it.cover)) },
                    if (i >= 0) queue.getOrNull(i + 1)?.let { CoverSong(it.videoId, bigCover(it.cover)) } else null,
                )
            }.getOrNull()
        } ?: return@LaunchedEffect
        if (current?.id != id || pending != 0) return@LaunchedEffect
        currentIndex = found.first
        before = found.second
        after = found.third
    }

    fun settle(from: Float = 0f) {
        glide(0f, from, spring(dampingRatio = 0.85f, stiffness = Spring.StiffnessMediumLow))
    }

    val velocity = remember { VelocityTracker() }
    Box(
        modifier
            .onSizeChanged { width = it.width }
            .pointerInput(core, controller) {
                detectSidewaysDrag(
                    onDragStart = {
                        velocity.resetTracking()
                        // A drag during a slide takes over from it, and
                        // ends a mix's animation.
                        slide?.cancel()
                        leaving = null
                        mixFrom = null
                    },
                    onDragEnd = {
                        val fling = velocity.calculateVelocity().x
                        val far = width * 0.3f
                        when {
                            pending != 0 || !skips -> settle(fling)
                            after != null && (x < -far || (fling < -900f && x < 0f)) -> {
                                pending = 1
                                // Next is the song beside it; a remote
                                // shows it at once (see the core's Link).
                                scope.launch(Dispatchers.IO) { runCatching { core.next() } }
                                glide(-span, fling, swipeSpring)
                            }
                            before != null && (x > far || (fling > 900f && x > 0f)) -> {
                                pending = -1
                                // The song before, even well into this one,
                                // where the previous button would restart it.
                                scope.launch(Dispatchers.IO) { runCatching { core.back() } }
                                glide(span, fling, swipeSpring)
                            }
                            else -> settle(fling)
                        }
                        if (pending != 0) {
                            // Should the song not change, the cover comes back.
                            giveUp = scope.launch {
                                delay(4000)
                                if (pending != 0) {
                                    pending = 0
                                    settle()
                                }
                            }
                        }
                    },
                    onDragCancel = { settle() },
                ) { change, amount ->
                    change.consume()
                    velocity.addPosition(change.uptimeMillis, change.position)
                    // Against the end of the queue it gives, but only a little.
                    val stiff = !skips || (x + amount > 0 && before == null) || (x + amount < 0 && after == null)
                    x += if (stiff) amount * 0.25f else amount
                }
            },
    ) {
        val from = mixFrom?.takeIf { live != null && it.id != live.id }
        val pad = with(LocalDensity.current) { 12.dp.toPx() }
        val elapsed = { mixElapsed }
        if (from != null) MixRays(elapsed, mixLength, Modifier.matchParentSize())
        // The covers on show, each where it sits; one per song. A mix shows
        // the song going out and the one coming in as a pair. The same
        // covers stay composed into the mix and out of it, so neither
        // flickers while its image or moving cover loads again.
        val shown = if (from != null) {
            listOf(Triple(from, MIX_OUT, true), Triple(live!!, MIX_IN, true))
        } else buildList {
            live?.let { add(Triple(it, 0, true)) }
            leaving?.let { add(Triple(it, -leavingDir, true)) }
            before?.let { add(Triple(it, -1, false)) }
            after?.let { add(Triple(it, 1, false)) }
        }.distinctBy { it.first.id }
        shown.forEach { (s, place, moving) ->
            key(s.id) {
                val layer = when (place) {
                    MIX_OUT -> Modifier.matchParentSize().graphicsLayer { mixOut(elapsed(), mixLength, pad) }
                    MIX_IN -> Modifier.matchParentSize().graphicsLayer { mixIn(elapsed(), mixLength, pad) }
                    else -> Modifier.matchParentSize().graphicsLayer { translationX = x + place * span }
                }
                CoverFace(
                    s, core, moving, layer,
                    // The music video belongs to the song playing alone.
                    video = video?.takeIf { from == null && moving && s.id == song?.id },
                    onVideoFailed = onVideoFailed,
                    onVideoShown = onVideoShown,
                    // Its controls belong to the song playing, at rest.
                    current = from == null && place == 0 && s.id == song?.id,
                )
            }
        }
        if (from != null) MixRims(elapsed, mixLength, pad, Modifier.matchParentSize())
    }
}

/** When Song | Video was last tapped, so the swap it brings isn't taken
 *  for a skip. */
object VersionSwap {
    @Volatile var at = 0L
}

/** Places for the pair in a mix, apart from the carousel's -1, 0 and 1. */
private const val MIX_OUT = 100
private const val MIX_IN = 101

/** An ease from 0 to 1, as the desktop's: it starts from rest and settles
 *  to rest, with no overshoot (smootherstep). */
private fun spring01(x: Float): Float = when {
    x <= 0f -> 0f
    x >= 1f -> 1f
    else -> x * x * x * (x * (x * 6f - 15f) + 10f)
}

/**
 * The mix animation, as the desktop's and Spotify's mid-mix Now Playing:
 * the cover going out shrinks to the left while the new one comes in from
 * the right, the two side by side through the mix with rays of light
 * sweeping beneath them and light running round their borders, then the old one is
 * pushed off and the new one grows to fill again. `elapsed` is read only
 * while drawing, so the animation never recomposes.
 */
/** Where everything in the mix animation is at `t` ms into a mix `length`
 *  ms long, for a box `w` by `h`. */
private class Frame(t: Float, length: Float, w: Float, h: Float) {
    private val lag = 140f
    private val step = minOf(1800f, (length - 2 * lag) / 2.4f)
    private val leaveAt = length - step - lag
    val oe = spring01(t / step)
    val ie = spring01((t - lag) / step)
    val ol = spring01((t - leaveAt) / step)
    val il = spring01((t - leaveAt - lag) / step)
    val hold = min(oe, ie).coerceIn(0f, 1f) * (1f - max(ol, il).coerceIn(0f, 1f))
    val m = min(w, h)
    // Room beside the pair for the light's glow, cut off at the edge.
    val c = m * 0.43f
    val g = m * 0.05f
    val cy = (h - c) / 2
    val lx = w / 2 - c - g / 2
    val rx = w / 2 + g / 2
    val secs = t / 1000f
}

/** The cover going out: full size to the left slot, then off. */
private fun GraphicsLayerScope.mixOut(t: Float, length: Float, pad: Float) {
    val f = Frame(t, length, size.width, size.height)
    transformOrigin = TransformOrigin(0f, 0f)
    translationX = f.lx * f.oe + (-f.c - pad - f.lx) * f.ol
    translationY = f.cy * min(1f, f.oe)
    scaleX = (size.width + (f.c - size.width) * f.oe) / size.width
    scaleY = (size.height + (f.c - size.height) * f.oe) / size.height
    alpha = 1f - f.ol.coerceIn(0f, 1f)
    shadowElevation = 16f * f.hold
    shape = Tonearm.tileShape
    clip = true
}

/** The cover coming in: from the right to the right slot, then to the
 *  middle and full size. */
private fun GraphicsLayerScope.mixIn(t: Float, length: Float, pad: Float) {
    val f = Frame(t, length, size.width, size.height)
    val il = min(1f, f.il)
    transformOrigin = TransformOrigin(0f, 0f)
    translationX = (size.width + pad) + (f.rx - size.width - pad) * f.ie - f.rx * f.il
    translationY = f.cy - f.cy * il
    scaleX = (f.c + (size.width - f.c) * il) / size.width
    scaleY = (f.c + (size.height - f.c) * il) / size.height
    shadowElevation = 16f * f.hold
    shape = Tonearm.tileShape
    clip = true
}

/** Rays of light falling from beneath the covers, as stage lights: two
 *  from each, one leaning out and one more upright, each sweeping slowly
 *  from side to side at its own pace and shimmering. Two soft layers
 *  each, the inner narrower, so the edges blur. */
@Composable
private fun MixRays(elapsed: () -> Float, length: Float, modifier: Modifier) {
        Canvas(modifier) {
            val f = Frame(elapsed(), length, size.width, size.height)
            if (f.hold <= 0.01f) return@Canvas
            val turn = 2 * PI.toFloat()
            val top = f.cy + f.c - 2f
            for (side in listOf(-1, 1)) {
                val x0 = if (side < 0) f.lx else f.rx
                for (r in 0..1) {
                    val tc = x0 + f.c * (0.5f + side * (if (r == 0) 0.2f else -0.18f))
                    val phase = r * 0.37f + (if (side > 0) 0.5f else 0f)
                    val lean = side * f.c * (if (r == 0) 0.55f else 0.05f) +
                        f.c * 0.35f * sin((f.secs / (if (r == 0) 4.2f else 5.6f) + phase) * turn)
                    val shimmer = 0.75f + 0.25f * sin((f.secs * 0.9f + r * 0.4f + side * 0.2f) * turn)
                    for (layer in 0..1) {
                        val th = f.c * (0.16f - 0.06f * layer)
                        val len = f.c * (1.9f - 0.2f * layer)
                        val bh = f.c * (0.42f - 0.12f * layer)
                        val path = Path().apply {
                            moveTo(tc - th, top)
                            lineTo(tc + th, top)
                            lineTo(tc + lean + bh, top + len)
                            lineTo(tc + lean - bh, top + len)
                            close()
                        }
                        drawPath(
                            path,
                            Brush.verticalGradient(
                                0f to Color.White.copy(alpha = 0.1f),
                                0.4f to Color.White.copy(alpha = 0.04f),
                                1f to Color.Transparent,
                                startY = top, endY = top + len,
                            ),
                            alpha = f.hold * shimmer,
                        )
                    }
                }
            }
        }
}

/** A thin rim of light on each cover of the mix, with light running
 *  round it. */
@Composable
private fun MixRims(elapsed: () -> Float, length: Float, pad: Float, modifier: Modifier) {
        Canvas(modifier) {
            val f = Frame(elapsed(), length, size.width, size.height)
            if (f.hold <= 0.01f) return@Canvas
            val rim = Color.White.copy(alpha = 0.14f * f.hold)
            val stroke = Stroke(1.dp.toPx())
            val radius = Tonearm.radius.toPx()
            // Where each cover is drawn and how big, as the layers above
            // have them, so the outline stays on its edges while the covers
            // scale into and out of place. A cover's corners scale with it.
            val oy = f.cy * min(1f, f.oe)
            val ox = f.lx * f.oe + (-f.c - pad - f.lx) * f.ol
            val ow = size.width + (f.c - size.width) * f.oe
            val oh = size.height + (f.c - size.height) * f.oe
            val il = min(1f, f.il)
            val ix = (size.width + pad) + (f.rx - size.width - pad) * f.ie - f.rx * f.il
            val iy = f.cy - f.cy * il
            val iw = f.c + (size.width - f.c) * il
            val ih = f.c + (size.height - f.c) * il
            val covers = listOf(
                listOf(ox, oy, ow, oh),
                listOf(ix, iy, iw, ih),
            )
            for ((x, y, w, h) in covers) {
                drawRoundRect(
                    rim, Offset(x, y), Size(w, h),
                    CornerRadius(radius * w / size.width, radius * h / size.height), stroke,
                )
            }
            // Light running round each cover's border, a lap every 2.6 s,
            // half a lap apart: a bright head with a glow, and a tail of
            // light fading behind it.
            // Round the corners as the rim has them, so the light follows the
            // rounding: four sides and four quarter circles, clockwise from
            // the top side's start.
            fun around(x0: Float, y0: Float, w: Float, h: Float, u: Float): Offset {
                val r = min(radius * min(w / size.width, h / size.height), min(w, h) / 2f)
                val a = w - 2 * r
                val b = h - 2 * r
                val q = r * (Math.PI.toFloat() / 2f)
                var l = (((u % 1f) + 1f) % 1f) * (2 * a + 2 * b + 4 * q)
                fun arc(cx: Float, cy: Float, from: Float): Offset {
                    val t = from + if (r > 0f) l / r else 0f
                    return Offset(cx + r * kotlin.math.cos(t), cy + r * kotlin.math.sin(t))
                }
                val half = Math.PI.toFloat() / 2f
                if (l < a) return Offset(x0 + r + l, y0)
                l -= a
                if (l < q) return arc(x0 + w - r, y0 + r, -half)
                l -= q
                if (l < b) return Offset(x0 + w, y0 + r + l)
                l -= b
                if (l < q) return arc(x0 + w - r, y0 + h - r, 0f)
                l -= q
                if (l < a) return Offset(x0 + w - r - l, y0 + h)
                l -= a
                if (l < q) return arc(x0 + r, y0 + h - r, half)
                l -= q
                if (l < b) return Offset(x0, y0 + h - r - l)
                l -= b
                return arc(x0 + r, y0 + r, 2 * half)
            }
            val width = 2.5.dp.toPx()
            val glow = f.c * 0.08f
            for ((n, rect) in covers.withIndex()) {
                val (x, y, w, h) = rect
                val head = f.secs / 2.6f + n * 0.5f
                val steps = 40
                for (i in 0 until steps) {
                    val fade = 1f - i / steps.toFloat()
                    drawLine(
                        Color.White.copy(alpha = 0.9f * fade * fade * f.hold),
                        around(x, y, w, h, head - i * 0.003f),
                        around(x, y, w, h, head - (i + 1) * 0.003f),
                        strokeWidth = width * (0.5f + 0.5f * fade),
                        cap = StrokeCap.Butt,
                    )
                }
                val p = around(x, y, w, h, head)
                drawCircle(
                    Brush.radialGradient(
                        0f to Color.White.copy(alpha = 0.8f),
                        0.4f to Color.White.copy(alpha = 0.25f),
                        1f to Color.Transparent,
                        center = p, radius = glow,
                    ),
                    radius = glow, center = p, alpha = f.hold,
                )
            }
        }
}

/** Where the song `id` is in the queue: the core's own place when that is
 *  the song, else its first place. -1 when it isn't queued. */
private fun placeOf(core: Core, id: String?, queue: List<uniffi.tonearm_android.Song>? = null): Int {
    if (id == null) return -1
    val songs = queue ?: runCatching { core.queue() }.getOrDefault(emptyList())
    val at = runCatching { core.playback().index.toInt() }.getOrDefault(-1)
    return if (songs.getOrNull(at)?.videoId == id) at else songs.indexOfFirst { it.videoId == id }
}

/** A cover image that keeps showing the last one it loaded while a new
 *  address for it loads: the same song's cover can come first from the
 *  media session and then from the queue, mid-animation, and a blank frame
 *  between them flickers. */
@Composable
private fun SteadyImage(model: String?) {
    val context = androidx.compose.ui.platform.LocalContext.current
    var shown by remember { mutableStateOf<coil3.memory.MemoryCache.Key?>(null) }
    val request = remember(model) {
        coil3.request.ImageRequest.Builder(context).data(model).placeholderMemoryCacheKey(shown).build()
    }
    AsyncImage(
        model = request,
        contentDescription = null,
        contentScale = ContentScale.Crop,
        modifier = Modifier.fillMaxSize(),
        onSuccess = { shown = it.result.memoryCacheKey },
    )
}

/** One cover: the still image, with the album's moving cover over it once
 *  found, for the song playing and the one sliding away. */
@Composable
private fun CoverFace(
    song: CoverSong,
    core: Core,
    moving: Boolean,
    modifier: Modifier,
    video: uniffi.tonearm_android.VideoStream? = null,
    onVideoFailed: () -> Unit = {},
    onVideoShown: () -> Unit = {},
    /** The song playing, at rest: a tap shows its controls. */
    current: Boolean = false,
) {
    Box(modifier.clip(Tonearm.tileShape).background(Tonearm.raised)) {
        // The smaller cover the lists and the media session have loaded
        // already, under the big one while it comes, so a song that has
        // just arrived (from a remote's device, most often) is never blank.
        val small = song.cover?.let(::smallCover)
        if (small != null && small != song.cover) SteadyImage(small)
        SteadyImage(song.cover)
        // Settings > Customization can keep the still cover.
        if (moving) {
            val clip by produceState<String?>(null, song.id, Prefs.version) {
                value = withContext(Dispatchers.IO) {
                    if (!core.animatedCovers()) null
                    else runCatching { core.animatedCover(song.id) }.getOrNull()
                }
            }
            // A music video, found by Now playing, over everything else.
            // While it fills the screen, the fullscreen one plays instead
            // (`VideoFullscreenLayer`).
            if (video != null) {
                DisposableEffect(video) {
                    VideoScreen.stream = video
                    onDispose { if (VideoScreen.stream == video) VideoScreen.stream = null }
                }
                if (!VideoScreen.full) {
                    VideoCover(video, core, Modifier.fillMaxSize(), onVideoFailed, onVideoShown)
                }
            } else {
                clip?.let { MotionCover(it, Modifier.fillMaxSize()) }
            }
        }
        // A tap on the playing song's cover shows its controls for 3 s:
        // Song | Video when it has its other version, and a music video's
        // fullscreen button.
        if (current && !VideoScreen.full) {
            val activity = androidx.compose.ui.platform.LocalContext.current as? android.app.Activity
            val scope = rememberCoroutineScope()
            // Looked up once Now playing has finished sliding up, so the
            // search doesn't compete with the animation.
            // None with music videos off: the video would be a still picture.
            val videosOn = remember(Prefs.version) { core.musicVideosNow(false) }
            val other by produceState<Pair<Boolean, Boolean>?>(null, song.id, videosOn) {
                value = null
                if (!videosOn) return@produceState
                kotlinx.coroutines.delay(700)
                value = withContext(Dispatchers.IO) {
                    runCatching { core.hasOtherVersion() to core.playingIsVideo() }.getOrNull()
                }
            }
            CoverTapControls(
                video = video != null,
                other = other?.first == true,
                isVideo = other?.second == true,
                onFull = { VideoScreen.enter(activity, byButton = true) },
                onSwitch = {
                    VersionSwap.at = android.os.SystemClock.uptimeMillis()
                    scope.launch(Dispatchers.IO) { runCatching { core.switchVersion() } }
                },
            )
        }
    }
}


/**
 * A sideways drag, taken only when the finger goes clearly sideways. Once
 * it has moved past the touch slop, more than half again as far across as
 * down (within about 34 degrees of level), the drag is the cover's;
 * otherwise it is left alone, so Now playing's swipe down gets a pull that
 * strays a little to the side instead of skipping the song. Compose's own
 * `detectHorizontalDragGestures` took any touch that moved the slop across,
 * however far it had gone down.
 */
private suspend fun PointerInputScope.detectSidewaysDrag(
    onDragStart: (Offset) -> Unit,
    onDragEnd: () -> Unit,
    onDragCancel: () -> Unit,
    onHorizontalDrag: (PointerInputChange, Float) -> Unit,
) = awaitEachGesture {
    val down = awaitFirstDown(requireUnconsumed = false)
    val slop = viewConfiguration.touchSlop
    var moved = Offset.Zero
    var start: PointerInputChange
    while (true) {
        val event = awaitPointerEvent()
        val change = event.changes.firstOrNull { it.id == down.id } ?: return@awaitEachGesture
        if (change.changedToUpIgnoreConsumed() || change.isConsumed) return@awaitEachGesture
        moved += change.positionChange()
        if (moved.getDistance() > slop) {
            if (abs(moved.x) > abs(moved.y) * 1.5f) {
                start = change
                break
            }
            return@awaitEachGesture
        }
    }
    onDragStart(start.position)
    // The way the finger has come so far, so the cover starts under it.
    onHorizontalDrag(start, moved.x)
    if (horizontalDrag(start.id) { onHorizontalDrag(it, it.positionChange().x) }) onDragEnd() else onDragCancel()
}
