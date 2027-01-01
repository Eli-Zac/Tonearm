package app.tonearm

import android.graphics.Typeface
import android.os.SystemClock
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.withFrameMillis
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.style.ResolvedTextDirection
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.graphics.graphicsLayer
import kotlinx.coroutines.delay
import kotlin.math.roundToInt
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.ui.Alignment
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.background

/** How long the bands take to move up one gap, as the desktop's. */
private const val SWEEP_MS = 2000L

/**
 * The desktop's `Bone`, which every skeleton is built from: a faint block
 * with a band of light sweeping left to right across it. The band's place
 * is worked out across the whole window from one shared clock, so a single
 * wave passes over every bone on the screen together, as on the desktop.
 *
 * The desktop's bands are 800px wide, 1100px apart, moving 550px a second over a
 * window about 1400px across; here the same proportions of the phone's
 * width. It moves in the draw phase only, so it costs no recomposition.
 *
 * With `appearAfterMs`, it shows only once that long has gone by, fading in:
 * for what is often found at once, as a song's details and lyrics from the
 * cache, so a skeleton never flashes up for a frame or two before them.
 */
/** A song's analysis state, as the core gives it in a playlist row
 *  (`analysis_state`): done, worked out here, waiting its turn, left for
 *  after a play, or being fetched from the community's analyses. */
object Analysis {
    const val DONE = 0
    const val WORKING = 1
    const val QUEUED = 2
    const val AFTER_A_PLAY = 3
    const val FETCHING = 4
}

/**
 * A song's analysis under way, in a playlist row: a bar with "Analysing" in
 * it, the shape of every chip. Worked out here, it fills as it goes; while
 * it's [fetching] from the community's analyses it shimmers as a [Bone], as
 * the mix editor's tempo and key do while they load.
 */
@Composable
fun AnalysisPill(fetching: Boolean, fraction: Float, modifier: Modifier = Modifier) {
    val done = fraction.coerceIn(0f, 1f)
    Box(modifier.width(100.dp).height(22.dp), contentAlignment = Alignment.Center) {
        if (fetching) {
            Bone(Modifier.matchParentSize(), Tonearm.iconShape)
        } else {
            Box(Modifier.matchParentSize().clip(Tonearm.iconShape).background(Tonearm.faint.copy(alpha = 0.18f))) {
                Box(Modifier.fillMaxHeight().fillMaxWidth(done).background(Tonearm.accent))
            }
        }
        Title(if (fetching) "Analysing" else "Analysing ${(done * 100).toInt()}%", size = 12.sp, weight = FontWeight.SemiBold, figures = true)
    }
}

@Composable
fun Bone(modifier: Modifier, shape: Shape = Tonearm.textBone, appearAfterMs: Int = 0) {
    val shown = remember { Animatable(if (appearAfterMs > 0) 0f else 1f) }
    if (appearAfterMs > 0) {
        LaunchedEffect(Unit) {
            delay(appearAfterMs.toLong())
            shown.animateTo(1f, tween(200))
        }
    }
    // Only to redraw every frame; the place comes from the clock, so bones
    // that appeared at different times still share one wave.
    val tick by rememberInfiniteTransition(label = "bone").animateFloat(
        0f, 1f, infiniteRepeatable(tween(SWEEP_MS.toInt(), easing = LinearEasing)), label = "tick",
    )
    val screen = LocalWindowInfo.current.containerSize.width.toFloat()
    var left by remember { mutableFloatStateOf(0f) }
    Box(
        modifier
            .graphicsLayer { alpha = shown.value }
            .clip(shape)
            .onGloballyPositioned { left = it.positionInWindow().x }
            .drawBehind {
                @Suppress("UNUSED_EXPRESSION") tick
                sweep(Rect(Offset.Zero, size), left, screen, 1f)
            },
    )
}

/** Whether what is drawn only stands in for something on its way: its words,
 *  pictures and buttons (`coming`) then show the room they take, and nothing
 *  else. What a page looks like while it loads is so the page itself, of made
 *  up songs (the core's `bones`), and can't come to differ from it. */
val LocalBones = androidx.compose.runtime.staticCompositionLocalOf { false }

/** Draws [content] as what is on its way while [blank]; no tap reaches it. */
@Composable
fun Bones(blank: Boolean = true, content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalBones provides (blank || LocalBones.current)) {
        Box(if (blank) Modifier.untapped() else Modifier) { content() }
    }
}

/** Takes the end of every touch, so nothing is tapped, and still scrolls. */
private fun Modifier.untapped() = pointerInput(Unit) {
    awaitPointerEventScope {
        while (true) {
            val event = awaitPointerEvent(PointerEventPass.Initial)
            if (event.type == PointerEventType.Release) event.changes.forEach { it.consume() }
        }
    }
}

/** A page's own rows have just taken over from their blanks: whatever is made
 *  now fades in over its bone. */
object Arriving {
    private var until = 0L
    val now get() = SystemClock.uptimeMillis() < until
    /** Long enough for a page to be made, in the next frame or a few. */
    fun begin() { until = SystemClock.uptimeMillis() + 300 }
}

private val LocalStayed = androidx.compose.runtime.staticCompositionLocalOf { false }

/** [content] made again where it was already on the screen, if it [was]: it
 *  is just drawn, however new what is around it. */
@Composable
fun Stayed(was: Boolean, content: @Composable () -> Unit) {
    val stayed = remember { was }
    CompositionLocalProvider(LocalStayed provides stayed, content)
}

/** What is drawn after this fades in once [waiting] is over. */
@Composable
fun ArrivesAfter(waiting: Boolean) {
    val was = remember { booleanArrayOf(false) }
    if (was[0] && !waiting) Arriving.begin()
    was[0] = waiting
}

/** The words a `Text` laid out, which its bone runs along. [across]: the bone's
 *  length where the words' own won't do, as for numbers down a column. */
class Laid(val across: Dp? = null) {
    var text: TextLayoutResult? = null
    /** How far `onEdge` moved the words left. */
    var lead = 0
}

/** Starts the words exactly where they are put: a font leaves a space before
 *  a letter, wider the larger it is, which set a big title in from the small
 *  print under it. Digits keep theirs, so a number counting doesn't shake.
 *  Goes just before `coming`. */
fun Modifier.onEdge(laid: Laid): Modifier = layout { measurable, constraints ->
    val words = measurable.measure(constraints)
    val lead = laid.text?.let { leadOf(it, laid.lead) } ?: 0
    laid.lead = lead
    layout((words.width - lead).coerceAtLeast(constraints.minWidth), words.height) { words.place(-lead, 0) }
}

/** How far left of its place a text starts, for its first letter to be on it.
 *  [unsized]: for a text that gives no size, as one that fits itself to its
 *  room can on being laid out again. */
fun leadOf(words: TextLayoutResult, unsized: Int = 0): Int {
    val size = words.layoutInput.style.fontSize
    if (!size.isSp) return unsized
    return with(words.layoutInput.density) { (spaceBefore(words) * size.toPx()).roundToInt() }
}

private val spaces = HashMap<Pair<Typeface, Char>, Float>()

/** The space before the first letter, as a part of the font's size. */
private fun spaceBefore(words: TextLayoutResult): Float {
    val input = words.layoutInput
    val first = input.text.firstOrNull()?.takeIf { it.isLetter() } ?: return 0f
    // Centred, at the right, or read from there.
    if (words.getLineLeft(0) > 0f || words.getParagraphDirection(0) == ResolvedTextDirection.Rtl) return 0f
    val face = input.fontFamilyResolver.resolve(input.style.fontFamily, input.style.fontWeight ?: FontWeight.Normal).value as? Typeface ?: return 0f
    return spaces.getOrPut(face to first) {
        val ink = android.graphics.Rect()
        android.graphics.Paint().apply { typeface = face; textSize = 1000f }.getTextBounds(first.toString(), 0, 1, ink)
        ink.left.coerceAtLeast(0) / 1000f
    }
}

private const val ARRIVE_MS = 260f
/** Sooner than this it was there already, as a picture kept in memory. */
private const val AT_ONCE_MS = 60L
/** The same for what was on the screen already (`Stayed`): its picture is
 *  read from memory again, with nothing in its place meanwhile. */
private const val STAYED_MS = 400L

/** Something waited for: when it began to be, and when it came. */
private class Coming(private val late: Boolean, stayed: Boolean) {
    private val born = SystemClock.uptimeMillis()
    private val atOnce = if (stayed) STAYED_MS else AT_ONCE_MS
    private var at = -1L
    val bare = { stayed && SystemClock.uptimeMillis() - born < STAYED_MS }
    var left = 0f
    var done by mutableStateOf(false)

    fun here() { if (at < 0) at = SystemClock.uptimeMillis() }

    /** How far it has faded in. */
    fun shown(): Float = when {
        at < 0 -> 0f
        !late && at - born < atOnce -> 1f
        else -> LinearOutSlowInEasing.transform(((SystemClock.uptimeMillis() - at) / ARRIVE_MS).coerceIn(0f, 1f))
    }
}

/**
 * A bone in this one's place until it is [here] and not a blank (`LocalBones`),
 * then it fades in over it. What was there from the start is just drawn.
 * [laid]: a bone runs along each line of the words. [corner]: the bone's, where this
 * isn't clipped to a shape already.
 */
@Composable
fun Modifier.coming(laid: Laid? = null, corner: Dp = 0.dp, here: (() -> Boolean)? = null): Modifier {
    val blank = LocalBones.current
    val stayed = LocalStayed.current
    val late = Arriving.now && !stayed
    val slot = remember { mutableStateOf(if (late) Coming(true, false) else null) }
    // `here` can only be asked while drawing, so it is waited for a moment.
    val first = remember(here) { booleanArrayOf(here != null) }
    val waits = blank || first[0]
    if (waits && slot.value?.done != false) slot.value = Coming(late, stayed && !blank)
    first[0] = false
    val coming = slot.value?.takeUnless { it.done } ?: return this
    val frame = remember { mutableLongStateOf(0L) }
    LaunchedEffect(coming) {
        while (!coming.done) {
            withFrameMillis { frame.longValue = it }
            if (coming.shown() >= 1f) coming.done = true
        }
    }
    val screen = LocalWindowInfo.current.containerSize.width.toFloat()
    return onGloballyPositioned { coming.left = it.positionInWindow().x }.drawWithContent {
        frame.longValue
        if (!blank && here?.invoke() != false) coming.here()
        val shown = coming.shown()
        if (shown >= 1f || coming.bare()) return@drawWithContent drawContent()
        val words = laid?.text
        val bones = when {
            laid == null -> listOf(Rect(Offset.Zero, size))
            words == null || words.layoutInput.text.isEmpty() -> emptyList()
            else -> List(words.lineCount) { line ->
                val tall = words.layoutInput.style.fontSize.toPx() * 0.72f
                val middle = (words.getLineTop(line) + words.getLineBottom(line)) / 2
                val left = words.getLineLeft(line) + laid.lead
                val right = words.getLineRight(line)
                val spare = laid.across?.let { (it.toPx() - (right - left)) / 2 } ?: 0f
                Rect(left - spare, middle - tall / 2, right + spare, middle + tall / 2)
            }
        }
        for (place in bones) {
            if (place.isEmpty) continue
            val round = if (laid != null) CornerRadius(place.height * 0.3f) else CornerRadius(corner.toPx())
            val outline = Path().apply { addRoundRect(RoundRect(place, round)) }
            clipPath(outline) { sweep(place, coming.left, screen, 1f - shown) }
        }
        if (shown > 0f) {
            // Room for a glow around it, which the layer would cut square.
            drawIntoCanvas { it.saveLayer(Rect(Offset.Zero, size).inflate(24.dp.toPx()), Paint().apply { alpha = shown }) }
            drawContent()
            drawIntoCanvas { it.restore() }
        }
    }
}

/** The bone's block and its bands of light, over [place]. */
private fun DrawScope.sweep(place: Rect, left: Float, screen: Float, alpha: Float) {
    // Bands one after another, a gap apart, moving one gap every SWEEP_MS:
    // always one in sight, never a wait.
    val phase = (SystemClock.uptimeMillis() % SWEEP_MS) / SWEEP_MS.toFloat()
    val band = screen * 0.57f
    val gap = screen * 0.8f
    var start = ((phase * gap - left) % gap + gap) % gap - gap
    drawRect(BASE, place.topLeft, place.size, alpha)
    while (start < place.right) {
        drawRect(
            Brush.horizontalGradient(
                0f to Color.Transparent, 0.5f to LIGHT, 1f to Color.Transparent,
                startX = start, endX = start + band,
            ),
            place.topLeft, place.size, alpha,
        )
        start += gap
    }
}

/** Home's moods while there are none yet to show. */
@Composable
fun BlankChips() = Bones {
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState(), enabled = false).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        listOf("Podcasts", "Energise", "Feel good", "Relax", "Workout", "Commute").forEach { Chip(it) {} }
    }
}

/** A row and a card of a list on its way. */
@Composable
fun BlankRow(seed: Int) = Bones { ItemRow(remember(seed) { uniffi.tonearm_android.blankItem(seed.toUInt()) }, playing = false, onClick = {}) }

@Composable
fun BlankCard(seed: Int, actions: Actions) = Bones {
    ItemCard(remember(seed) { uniffi.tonearm_android.blankItem(seed.toUInt()) }, 150.dp, false, actions)
}

/** A row's bones on a card, its art 48 dp and shaped as [shape]. */
@Composable
fun ArtRowBones(modifier: Modifier, shape: Shape = Tonearm.artShape(48.dp)) {
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Bone(Modifier.size(48.dp).outlined(shape), shape)
        TextBones(Modifier.weight(1f).padding(start = 14.dp))
    }
}

/** A title over a line. */
@Composable
fun TextBones(modifier: Modifier = Modifier, seed: Int = 0) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(9.dp)) {
        Bone(Modifier.fillMaxWidth(0.62f - (seed * 7 % 5) * 0.055f).height(12.dp))
        Bone(Modifier.fillMaxWidth(0.4f - (seed * 3 % 4) * 0.04f).height(10.dp))
    }
}

// The desktop's #ffffff0e block and #ffffff16 band.
private val BASE = Color(0x0EFFFFFF)
private val LIGHT = Color(0x16FFFFFF)

/** A line of text's bone: as tall as the letters, in a box as tall as the
 *  line, so the lines under it sit where the text's will. */
@Composable
internal fun TextBone(width: Dp, line: Dp, modifier: Modifier = Modifier) {
    Box(modifier.height(line), contentAlignment = Alignment.CenterStart) {
        Bone(Modifier.widthIn(max = width).fillMaxWidth().height(line * 0.62f))
    }
}
