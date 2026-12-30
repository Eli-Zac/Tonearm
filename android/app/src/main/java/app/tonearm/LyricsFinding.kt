package app.tonearm

import android.os.SystemClock
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.EnterExitState
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.EaseInOut
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.updateTransition
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import uniffi.tonearm_android.Lyrics

// The desktop's `LyricsIn`, `LyricsGhost` and `LyricsFinding` (ui/backdrop.slint):
// keep the two the same.

/** How long all the lyrics take to come in, in milliseconds. */
private const val WHOLE = 1500f

/** By now they have been laid out and scrolled to their place, unseen, and
 *  the blurred lines are theirs. */
private const val SETTLED = 120f

/** How lyrics come in once found: line by line from the top, each out of the
 *  blurred line standing in for it. [now] is the milliseconds since they
 *  were found. They are in letters of [font], [em] tall, with [gap] between
 *  lines, the first [above] from the top and [room] left under it, and
 *  [lines] of them are stood in for, by blurred lines [risen] so far into
 *  view. A line's `top` is how far it is under the first. */
class LyricsIn(
    private val now: State<Float>,
    val risen: State<Float>,
    val font: TextUnit,
    val em: Dp,
    gap: Dp,
    val lines: Int,
    val above: Dp,
    val room: Dp,
) {
    /** From one line to the next. */
    val pitch = em * 1.3f + gap

    /** Whether the lyrics have the blurred lines, and are not yet all in. */
    val handing by derivedStateOf { now.value >= SETTLED && now.value < WHOLE }

    /** How far a part that takes [over] milliseconds is, begun at [from]. */
    fun part(over: Float, from: Float = 0f): Float = ((now.value - from) / over).coerceIn(0f, 1f)

    /** The same, easing off and to rest. */
    private fun eased(over: Float, from: Float) = part(over, from).let { it * it * (3f - 2f * it) }

    /** How far in the line is: out of its blurred line halfway through that
     *  one's glide, or the first as the words before it go. The blurred line
     *  goes by as much. */
    fun come(top: () -> Dp): Float {
        if (now.value >= WHOLE) return 1f
        val line = (top() / pitch).coerceIn(0f, 8f)
        return eased(600f, 180f + 200f * line.coerceAtMost(1f) + 60f * line)
    }

    /** How far the blurred line [number] has taken its lyric's place and width. */
    fun met(number: Int): Float = eased(520f, SETTLED + 60f * number)
}

/** A slow swell, 0 to 1 and back, by the one clock, so what takes over from
 *  a blurred line is as bright as it was. */
private fun wave(period: Long, after: Long) =
    0.5f - 0.5f * cos((SystemClock.uptimeMillis() + after) % period / period.toFloat() * 2f * PI.toFloat())

/** Coming in with the lyrics: it brightens and sharpens. */
private fun Modifier.arriving(come: () -> Float) = roomyLayer {
    alpha = come()
    outOfFocus(6.dp * (1f - alpha))
}

/**
 * A song's lyrics making way for the next's, the same for the full lyrics
 * and the few lines under the cover: `found` draws them, in letters of
 * [font] with [gap] between lines, and their first row sits [top] of the way
 * down, its words [inset] into it. Lyrics that took finding come in line by
 * line as what stood in for them goes; otherwise one song's fade out, then the
 * next's fade in.
 */
@Composable
fun LyricsSwap(
    state: LyricsState,
    time: LongState,
    cover: String?,
    font: TextUnit,
    gap: Dp,
    lines: Int,
    modifier: Modifier = Modifier,
    top: Float = 0f,
    inset: Dp = 0.dp,
    found: @Composable (Lyrics, LongState, LyricsIn) -> Unit,
) {
    // Whether the search has been on screen.
    var seen by remember { mutableStateOf(false) }
    // As slowly as the lyrics come in.
    val risen = animateFloatAsState(if (seen) 1f else 0f, if (seen) tween(600, easing = EaseInOut) else snap(), label = "finding")
    val swap = updateTransition(state, label = "lyrics")
    val handover = { seen && swap.segment.initialState == LyricsState.Loading }
    BoxWithConstraints(modifier) {
        val above = maxHeight * top + inset
        val room = maxHeight - above
        val em = with(LocalDensity.current) { font.toDp() }
        swap.AnimatedContent(
            Modifier.fillMaxSize(),
            transitionSpec = {
                if (handover()) ContentTransform(EnterTransition.None, ExitTransition.None, sizeTransform = null)
                // The search fades itself in: a fade round it cuts its glow off.
                else if (targetState == LyricsState.Loading) ContentTransform(EnterTransition.None, fadeOut(tween(300)), sizeTransform = null)
                else ContentTransform(fadeIn(tween(300, delayMillis = 300)), fadeOut(tween(300)), sizeTransform = null)
            },
        ) { shown ->
            val before = if (shown == LyricsState.Loading) EnterExitState.Visible else EnterExitState.PreEnter
            val now = transition.animateFloat(
                { if (handover()) tween(WHOLE.toInt(), easing = LinearEasing) else snap() }, label = "in",
            ) { if (it <= before) 0f else WHOLE }
            val arrival = remember(above, room) { LyricsIn(now, risen, font, em, gap, lines, above, room) }
            val place = Modifier.padding(top = above).fillMaxWidth()
            when (shown) {
                is LyricsState.Found ->
                    found(shown.lyrics, heldWhileLeaving(time, transition.targetState == EnterExitState.PostExit), arrival)
                LyricsState.Loading -> {
                    // Again from the start when a skip has it look anew while
                    // the last song's lyrics were still coming in.
                    val looking = state == LyricsState.Loading
                    LaunchedEffect(looking) {
                        if (!looking) return@LaunchedEffect
                        seen = false
                        delay(SONG_SKELETON_WAIT.toLong())
                        seen = true
                    }
                    DisposableEffect(Unit) { onDispose { seen = false } }
                    LyricsFinding(arrival, state is LyricsState.Found, cover, seen, place)
                }
                else -> Text(
                    when (shown) {
                        LyricsState.Offline -> "You're offline. Lyrics show once you're back online."
                        LyricsState.Failed -> "Couldn't load the lyrics"
                        else -> "No lyrics for this track"
                    },
                    style = lyricStyle(font * 0.9f, 0, Tonearm.dim),
                    modifier = place.arriving { arrival.come { 0.dp } },
                )
            }
        }
    }
}

/** The song's clock, standing still once `leaving`: lyrics fading out as
 *  the next song's come in stay where they were, rather than follow the
 *  new song's clock back to their top. */
@Composable
private fun heldWhileLeaving(time: LongState, leaving: Boolean): LongState {
    val held = remember(time) { HeldTime(time) }
    SideEffect { held.leaving = leaving }
    return held
}

private class HeldTime(private val live: LongState) : LongState {
    var leaving by mutableStateOf(false)
    private var last = 0L
    override val longValue: Long
        get() = if (leaving) last else live.longValue.also { last = it }
}

/** The words of each blurred line, as wide as they are at a 20 unit font. */
private val WORDS = listOf(
    listOf(14, 48, 66), listOf(58, 24, 42, 30), listOf(34, 20, 58, 26), listOf(62, 30, 48), listOf(26, 54, 38),
)

/** A line of lyrics, [top] under the first, coming in out of the blurred line
 *  standing in for it, which lies along its [text] in its [style], [inset]
 *  from its top. Where the line [above] it is near enough to come out of the
 *  same blurred one, this fades in as the two part. */
@Composable
internal fun ArrivingLine(
    arrival: LyricsIn,
    top: () -> Dp,
    text: String,
    style: TextStyle,
    modifier: Modifier = Modifier,
    inset: Dp = 0.dp,
    above: Dp = arrival.pitch,
    content: @Composable () -> Unit,
) {
    Box(modifier) {
        if (arrival.handing && text.isNotBlank()) LyricsGhost(arrival, top, Modifier.padding(top = inset), text, style, above)
        Box(Modifier.arriving { arrival.come(top) }) { content() }
    }
}

@Composable
private fun rememberTick(): State<Float> = rememberInfiniteTransition(label = "tick").animateFloat(
    0f, 1f, infiniteRepeatable(tween(1000, easing = LinearEasing)), label = "tick",
)

/**
 * A blurred line standing in for one of the lyrics, [top] under where the
 * first goes. Given a lyric's [text], it starts from the blurred line nearest
 * it, and glides to its place and width as it turns into it. Drawn from the
 * top of the lyric's own line, in its [style].
 */
@Composable
private fun LyricsGhost(arrival: LyricsIn, top: () -> Dp, modifier: Modifier = Modifier, text: String? = null, style: TextStyle = lyricStyle(arrival.font, 0), above: Dp = arrival.pitch) {
    val em = arrival.em
    // As it was at the start, whatever scrolls after.
    val from = remember { Snapshot.withoutReadObservation(top) }
    val number = (from / arrival.pitch).roundToInt()
    if (number !in 1..arrival.lines) return
    val start = arrival.pitch * number
    val parts = ((from - above) / arrival.pitch).roundToInt() == number
    // Faint near the end of the room, as a lyric there already is: under the
    // cover both the line and the view fade.
    val fits = if (text != null) 1f else (1f - (start + em * 1.3f - (arrival.room - 20.dp)) / 36.dp).coerceIn(0f, 1f).let { it * it }
    val tick by rememberTick()
    val measurer = rememberTextMeasurer()
    val words = WORDS[number - 1]
    Spacer(
        modifier
            .fillMaxWidth()
            .height(with(LocalDensity.current) { style.lineHeight.toDp() })
            .graphicsLayer {
                translationY = if (text == null) 0f else (start - from).toPx() * (1f - arrival.met(number))
                outOfFocus(em * (0.24f + 0.11f * number))
            }
            .drawWithCache {
                val space = 0.35f * em.toPx()
                val solid = words.sum() * minOf(size.width / 190f, em.toPx() * 0.08f)
                val own = solid + space * (words.size - 1)
                val lyric = text?.let { measurer.measure(it, style, constraints = Constraints(maxWidth = size.width.toInt())) }
                val left = lyric?.getLineLeft(0) ?: 0f
                val wide = lyric?.let { it.getLineRight(0) - left } ?: own
                val tall = 0.7f * style.fontSize.toPx()
                onDrawBehind {
                    @Suppress("UNUSED_EXPRESSION") tick
                    // Not the layer's alpha, which would cut the blur off at its edges.
                    val alpha = (0.49f - 0.07f * number) * fits * (0.6f + 0.4f * wave(4000, number * 350L)) *
                        // With no lyrics to turn into, they all go together.
                        (1f - arrival.come { if (text == null) 0.dp else from }) * (if (parts) arrival.met(number) else 1f) *
                        arrival.risen.value
                    val met = if (lyric == null) 0f else arrival.met(number)
                    val scale = 1f + (wide / own - 1f) * met
                    var x = left * met
                    for (word in words) {
                        val width = solid * word / words.sum() * scale
                        drawRoundRect(Color.White, Offset(x, (size.height - tall) / 2f), Size(width, tall), CornerRadius(tall / 2f), alpha = alpha)
                        x += width + space * scale
                    }
                }
            },
    )
}

/** Stands in for lyrics being looked for: "Finding lyrics" where the first
 *  line goes, light passing over it, on a faint glow in the cover's
 *  colours, and blurred lines where the next ones go. Once [found], the
 *  lyrics take those over. */
@Composable
private fun LyricsFinding(arrival: LyricsIn, found: Boolean, cover: String?, seen: Boolean, modifier: Modifier) {
    val context = LocalContext.current
    var colours by remember { mutableStateOf<List<Color>?>(null) }
    LaunchedEffect(cover, seen) {
        if (seen && cover != null) coverColours(context, cover)?.let { colours = it }
    }
    val near by animateColorAsState(colours?.get(0) ?: Color.Transparent, tween(700), label = "glow")
    val far by animateColorAsState(colours?.get(1) ?: Color.Transparent, tween(700), label = "glow")
    // Only to redraw every frame; the light and waves come from the clock.
    val tick by rememberTick()
    Box(
        modifier
            // Each part fades in by itself: a fading layer round them all would
            // cut the glow off at its edges.
            .drawBehind {
                @Suppress("UNUSED_EXPRESSION") tick
                val left = 0.35f * (1f - arrival.part(700f)) * arrival.risen.value
                val em = arrival.em.toPx()
                glow(near, Offset(3.95f, 0.75f) * em, Size(4.75f, 3.3f) * em, left, wave(5000, 0))
                glow(far, Offset(6.5f, 1.7f) * em, Size(4.5f, 3.1f) * em, left, wave(5000, 2500))
            },
    ) {
        if (!found || !arrival.handing) {
            for (i in 1..arrival.lines) LyricsGhost(arrival, { arrival.pitch * i }, Modifier.offset(y = arrival.pitch * i))
        }
        Text(
            "Finding lyrics",
            style = lyricStyle(arrival.font, 0),
            modifier = Modifier
                .graphicsLayer {
                    alpha = (1f - arrival.part(220f)) * arrival.risen.value
                    compositingStrategy = CompositingStrategy.Offscreen
                }
                .drawWithContent {
                    @Suppress("UNUSED_EXPRESSION") tick
                    drawContent()
                    val light = (SystemClock.uptimeMillis() % 2200 / 2200f * 1.8f - 0.4f) * size.width
                    val faint = Color.Black.copy(alpha = 0.62f)
                    drawRect(
                        Brush.horizontalGradient(
                            listOf(faint, Color.Black, faint),
                            startX = light - 0.34f * size.width, endX = light + 0.34f * size.width,
                        ),
                        blendMode = BlendMode.DstIn,
                    )
                },
        )
    }
}

/** A soft round light, `reach` from its middle to its edges, at its
 *  brightest and largest as `pulse` nears 1. */
private fun DrawScope.glow(colour: Color, middle: Offset, reach: Size, strength: Float, pulse: Float) {
    val grown = 0.92f + 0.18f * pulse
    withTransform({
        translate(middle.x, middle.y)
        scale(reach.width * grown, reach.height * grown, Offset.Zero)
    }) {
        drawCircle(
            Brush.radialGradient(
                0f to colour, 0.5f to colour.copy(alpha = colour.alpha * 0.4f), 1f to colour.copy(alpha = 0f),
                center = Offset.Zero, radius = 1f,
            ),
            radius = 1f, center = Offset.Zero, alpha = strength * (0.5f + 0.35f * pulse),
        )
    }
}
