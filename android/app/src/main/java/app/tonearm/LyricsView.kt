package app.tonearm

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.EaseOut
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.BiasAlignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.BlurredEdgeTreatment
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.GraphicsLayerScope
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.session.MediaController
import kotlin.math.pow
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import uniffi.tonearm_android.LyricLine
import uniffi.tonearm_android.Lyrics
import uniffi.tonearm_android.PartyRoomLine
import uniffi.tonearm_android.Syllable

// The motion here is the desktop's (the lyrics panel in ui/app.slint):
// keep the two the same.

/** Where a song's lyrics stand. */
sealed interface LyricsState {
    data object Loading : LyricsState
    data object None : LyricsState
    data object Offline : LyricsState
    data object Failed : LyricsState
    data class Found(val lyrics: Lyrics) : LyricsState
}

/** A row down the lyrics: a line, or the three dots of a long wait before
 *  the line `next`. */
private sealed interface LyricRow {
    /** The line number the ripple counts from. */
    val line: Int

    data class Line(val number: Int, val text: LyricLine) : LyricRow {
        override val line get() = number
    }

    data class Gap(val start: Long, val end: Long, val next: Int) : LyricRow {
        override val line get() = next - 1
    }
}

/** The rows as the shared core lays them out (the desktop's too): a long
 *  wait between lines gets the interlude dots. */
private fun rowsOf(lyrics: Lyrics): List<LyricRow> =
    lyrics.rows.mapNotNull { row: uniffi.tonearm_android.LyricRow ->
        val number = row.line.toInt()
        if (row.gap) {
            LyricRow.Gap(row.start.toLong(), row.end.toLong(), number)
        } else {
            lyrics.lines.getOrNull(number)?.let { LyricRow.Line(number, it) }
        }
    }

/** The line being sung at `t`: the last one started, or -1 before the
 *  first. A sung line stays lit through the quiet after it. */
private fun lineAt(lyrics: Lyrics, t: Long): Int {
    if (!lyrics.synced) return -1
    var found = -1
    for ((i, line) in lyrics.lines.withIndex()) {
        if (line.start.toLong() > t) break
        found = i
    }
    return found
}

/**
 * The time into the song, for every frame, from the core's own place (as
 * Tonearm Connect sends it), not Media3's clock, which can run a second
 * ahead. Small steps back as a reading lands are smoothed over; a seek
 * jumps.
 */
@Composable
fun rememberSongTime(controller: MediaController, playing: Boolean, song: String): LongState {
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    val time = remember { mutableLongStateOf(core.positionNowMs().toLong()) }
    // A new song starts from the top. For a moment its readings can still
    // be the last song's place, so those are passed over until one from
    // near the start comes, or a couple of seconds go by (a song resumed
    // part way through).
    var fresh by remember { mutableStateOf<Pair<String, Long>?>(null) }
    var seen by remember { mutableStateOf(song) }
    if (seen != song) {
        seen = song
        fresh = song to System.nanoTime()
        time.longValue = 0
    }
    LaunchedEffect(controller, playing) {
        var raw = (core.positionNowMs().toLong() - CarLag.ms()).coerceAtLeast(0)
        var stamp = -1L
        while (true) {
            withFrameNanos { frame ->
                // In the car the sound arrives a little after the phone's position.
                var reading = (core.positionNowMs().toLong() - CarLag.ms()).coerceAtLeast(0)
                fresh?.let { (_, since) ->
                    val waited = (System.nanoTime() - since) / 1_000_000
                    if (reading < 1500 || waited > 2500) fresh = null else reading = 0
                }
                if (reading != raw || stamp < 0) {
                    raw = reading
                    stamp = frame
                }
                val ran = if (playing) ((frame - stamp) / 1_000_000).coerceAtMost(1500) else 0
                val guess = raw + ran
                val shown = time.longValue
                time.longValue = if (guess < shown && shown - guess < 400) shown else guess
            }
        }
    }
    return time
}

/**
 * The song's lyrics in place of its cover: the line being sung bright and
 * a little larger, a fifth of the way down, the rest faint and out of
 * focus by how far they are from it. Words fill syllable by syllable where
 * the source times them. Tap a line to play from it; scroll by hand and
 * the lyrics stay put for a few seconds. Hold a line, or press Share lyrics
 * from the corner, to share it: [onShare] gets the song's lines and that one's
 * place among them.
 */
@Composable
fun LyricsPane(
    state: LyricsState,
    cover: String?,
    controller: MediaController,
    time: LongState,
    onShare: (lines: List<String>, first: Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val lyrics = (state as? LyricsState.Found)?.lyrics
    val share = { line: Int ->
        val lines = lyrics?.lines.orEmpty().withIndex().filter { it.value.text.isNotBlank() }
        if (lines.isNotEmpty()) onShare(lines.map { it.value.text.trim() }, lines.indexOfLast { it.index <= line }.coerceAtLeast(0))
    }
    val room = rememberRoomLine()
    Box(modifier) {
        Column(Modifier.fillMaxSize()) {
            // Its room stays while a song nobody sings plays, so the lyrics never move.
            if (room != null) RoomLine(room, Modifier.fillMaxWidth().height(32.dp))
            LyricsViews(state, cover, controller, time, share, Modifier.weight(1f).fillMaxWidth())
        }
        val shareSung = lyrics?.let { { share(if (it.synced) lineAt(it, time.longValue) else 0) } }
        val singing = rememberSinging(controller)
        if (singing.available) {
            SingingButton(singing, shareSung, Modifier.align(Alignment.BottomEnd))
        } else if (shareSung != null) {
            Box(
                Modifier.align(Alignment.BottomEnd).size(48.dp).clip(Tonearm.iconShape)
                    .clickable(onClick = shareSung)
                    .semantics { contentDescription = "Share lyrics" },
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.share, role = IconRole.Secondary, tone = IconTone.Idle) }
        }
    }
}

/** Who sings now and who is next, on one line. A name too long for it is cut
 *  short, into the room the other leaves, so both always show. */
@Composable
private fun RoomLine(line: PartyRoomLine, modifier: Modifier) {
    androidx.compose.ui.layout.Layout(
        {
            Title(line.now, size = 18.sp, weight = FontWeight.Bold)
            // Spaces that hold, as those at a text's end may not be measured.
            Title(line.between.replace(' ', '\u00A0'), size = 18.sp, weight = FontWeight.Bold)
            Title(line.next, size = 18.sp, weight = FontWeight.Bold)
        },
        modifier,
    ) { (now, between, next), constraints ->
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val words = between.measure(loose)
        val room = (constraints.maxWidth - words.width).coerceAtLeast(0)
        val wanted = next.maxIntrinsicWidth(constraints.maxHeight)
        val first = now.measure(loose.copy(maxWidth = maxOf(room / 2, room - wanted)))
        val last = next.measure(loose.copy(maxWidth = (room - first.width).coerceAtLeast(0)))
        layout(constraints.maxWidth, constraints.maxHeight) {
            first.placeRelative(0, 0)
            words.placeRelative(first.width, 0)
            last.placeRelative(first.width + words.width, 0)
        }
    }
}

/** Whose turn it is to sing in a Party's Karaoke, or null outside it. The
 *  screen stays on meanwhile, to sing from. */
@Composable
private fun rememberRoomLine(): PartyRoomLine? {
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    val view = androidx.compose.ui.platform.LocalView.current
    var line by remember { mutableStateOf(core.partyRoomLine()) }
    LaunchedEffect(core) {
        while (true) {
            delay(400)
            line = core.partyRoomLine()
        }
    }
    if (line != null) {
        DisposableEffect(view) {
            view.keepScreenOn = true
            onDispose { view.keepScreenOn = false }
        }
    }
    return line
}

/** How far down the view the sung line sits, and so the first. */
private const val SUNG_AT = 0.2f

/** The room over and under each line. */
private val ROW_ROOM = 9.dp

@Composable
private fun LyricsViews(state: LyricsState, cover: String?, controller: MediaController, time: LongState, onHold: (Int) -> Unit, modifier: Modifier) {
    LyricsSwap(state, time, cover, lineFont, gap = ROW_ROOM * 2, lines = 5, modifier, top = SUNG_AT, inset = ROW_ROOM) { lyrics, shownTime, arrival ->
        if (lyrics.synced) SyncedLyrics(lyrics, controller, shownTime, arrival, onHold, Modifier.fillMaxSize())
        else PlainLyrics(lyrics, arrival, onHold, Modifier.fillMaxSize())
    }
}

/** How far down the list the item is, in pixels, from where the first rests. */
private fun LazyListState.offsetOf(index: Int): Int =
    layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }?.offset ?: 0

@Composable
private fun PlainLyrics(lyrics: Lyrics, arrival: LyricsIn, onHold: (Int) -> Unit, modifier: Modifier) {
    val list = rememberLazyListState()
    val density = LocalDensity.current
    val style = TextStyle(fontFamily = Tonearm.font, fontSize = 16.sp, lineHeight = 24.sp, color = Tonearm.text)
    LazyColumn(modifier.sideRoom().fadeEdges(), list, contentPadding = PaddingValues(horizontal = SIDE_ROOM, vertical = 24.dp)) {
        itemsIndexed(lyrics.lines) { i, line ->
            ArrivingLine(arrival, { with(density) { list.offsetOf(i).toDp() } + 24.dp - arrival.above }, line.text, style, above = 24.dp) {
                Text(line.text.ifBlank { " " }, style = style, modifier = Modifier.fillMaxWidth().tapOrHold({}) { onHold(i) })
            }
        }
        item { Credit(lyrics.source) }
    }
}

@Composable
private fun Credit(source: String) {
    Dim("Lyrics from $source", 12.sp, modifier = Modifier.padding(top = 28.dp))
}

/** One move of the lyrics to a new sung line. Every row starts `delta`
 *  pixels from where it now sits and rides back in, each on its own beat. */
private class Move(val delta: Float, val at: Long, val sung: Int)

/** Apple Music's ripple, as AMLL measures it, and the desktop draws it: a
 *  spring fitted by this curve over 800 ms. */
private val rippleEasing = CubicBezierEasing(0.228f, 0.481f, 0.069f, 1.05f)
private const val RIPPLE_MS = 800f

/** The line above the sung one moves first; each line under it 50 ms after
 *  the last, the step shrinking by 5% a line from the sung one down. Moving
 *  back up (a negative delta), it runs from the bottom, so no line overtakes
 *  the one it moves towards. */
private fun rippleDelay(rel: Int): Float =
    if (rel < 0) 0f else 50f + 1050f * (1f - (1f / 1.05f).pow(rel))

/** A frame clock for [moves], letting go of each once it has settled. */
@Composable
private fun rememberRippleClock(moves: MutableList<Move>): LongState {
    val clock = remember { mutableLongStateOf(0L) }
    LaunchedEffect(moves) {
        while (true) {
            withFrameNanos { frame ->
                clock.longValue = frame
                // The last row starts at most 1.15 s late.
                if (moves.isNotEmpty() && frame - moves.first().at > 2_100_000_000L) moves.removeAt(0)
            }
        }
    }
    return clock
}

/**
 * How far a row still sits from its place, from the moves under way. With
 * none it leaves the clock unread, or every row would work it out each frame.
 */
private fun shiftOf(line: Int, moves: List<Move>, clock: LongState): Float {
    if (moves.isEmpty()) return 0f
    val now = clock.longValue
    var shift = 0f
    for (move in moves) {
        val rel = if (move.delta < 0f) move.sung - line else line - move.sung
        val ms = (now - move.at) / 1_000_000f - rippleDelay(rel)
        val progress = (ms / RIPPLE_MS).coerceIn(0f, 1f)
        shift += move.delta * (1f - rippleEasing.transform(progress))
    }
    return shift
}

@Composable
private fun SyncedLyrics(
    lyrics: Lyrics,
    controller: MediaController,
    time: LongState,
    arrival: LyricsIn,
    onHold: (Int) -> Unit,
    modifier: Modifier,
) {
    val rows = remember(lyrics) { rowsOf(lyrics) }
    val rowOfLine = remember(rows) {
        IntArray(lyrics.lines.size).also { index ->
            rows.forEachIndexed { i, row -> if (row is LyricRow.Line) index[row.number] = i }
        }
    }
    val sung by remember(lyrics) { derivedStateOf { lineAt(lyrics, time.longValue) } }
    // The interlude dots, while a long wait runs.
    val gap by remember(rows) {
        derivedStateOf {
            val t = time.longValue
            rows.indexOfFirst { it is LyricRow.Gap && t >= it.start && t < it.end }
        }
    }
    // The row brought into place: the dots in a wait, else the sung line.
    val target = when {
        gap >= 0 -> gap
        sung >= 0 -> rowOfLine[sung]
        else -> -1
    }

    // The moves still rippling, and their clock.
    val moves = remember(lyrics) { mutableStateListOf<Move>() }
    val clock = rememberRippleClock(moves)

    val list = rememberLazyListState()
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()
    // Scrolled by hand: the lyrics stop following the song for a while,
    // the lines stay sharp and evenly faint.
    var free by remember { mutableStateOf(false) }
    LaunchedEffect(list) {
        var settle: Job? = null
        list.interactionSource.interactions.collect { interaction ->
            when (interaction) {
                is DragInteraction.Start -> {
                    settle?.cancel()
                    moves.clear()
                    free = true
                }
                is DragInteraction.Stop, is DragInteraction.Cancel -> {
                    settle?.cancel()
                    settle = scope.launch {
                        delay(3000)
                        free = false
                    }
                }
            }
        }
    }

    // Felt: each line snapping into place, and each line passing the sung
    // line's place under a finger (and as a flick coasts on).
    val tick = rememberLyricTick()
    LaunchedEffect(list) {
        snapshotFlow { list.firstVisibleItemIndex }.drop(1).collect {
            if (free && list.isScrollInProgress) tick(true)
        }
    }

    BoxWithConstraints(modifier) {
        val top = maxHeight * SUNG_AT
        // The first placing jumps, so the lyrics open on the sung line.
        var placed by remember(lyrics) { mutableStateOf(false) }
        LaunchedEffect(target, free, lyrics) {
            if (free || target < 0) return@LaunchedEffect
            if (!placed) {
                moves.clear()
                list.scrollToItem(target)
                placed = true
                return@LaunchedEffect
            }
            // The list jumps to its new place at once, and every row starts
            // from where it was, so the move is drawn by the rows' ripple. A
            // line out of view starts a screen away, the way it lies.
            val now = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == target }
            val screen = list.layoutInfo.viewportSize.height.toFloat()
            val delta = now?.offset?.toFloat() ?: if (target < list.firstVisibleItemIndex) -screen else screen
            if (delta == 0f) return@LaunchedEffect
            tick(false)
            val line = rows[target].line
            Snapshot.withMutableSnapshot {
                moves.add(Move(delta, clock.longValue, if (rows[target] is LyricRow.Gap) line + 1 else line))
                list.requestScrollToItem(target)
            }
        }
        LazyColumn(
            Modifier.fillMaxSize().sideRoom().fadeEdges(),
            state = list,
            contentPadding = PaddingValues(SIDE_ROOM, top, SIDE_ROOM, maxHeight - top),
        ) {
            itemsIndexed(rows) { index, row ->
                val ripple = Modifier.graphicsLayer {
                    translationY = shiftOf(row.line, moves, clock)
                }
                ArrivingLine(
                    arrival, { with(density) { list.offsetOf(index).toDp() } },
                    text = (row as? LyricRow.Line)?.text?.text.orEmpty(),
                    style = lyricStyle(lineFont, (row as? LyricRow.Line)?.text?.align?.toInt() ?: 0),
                    inset = ROW_ROOM,
                ) {
                    when (row) {
                        is LyricRow.Gap -> Interlude(row, index == gap, time, ripple)
                        is LyricRow.Line -> Line(
                            row.text,
                            active = row.number == sung || lyrics.synced && stillSung(row.text, time),
                            distance = kotlin.math.abs(row.number - sung.coerceAtLeast(0)),
                            free = free,
                            time = time,
                            modifier = ripple,
                            onHold = { onHold(row.number) },
                        ) { at ->
                            // A word tapped plays from that word, anywhere else
                            // on the line from the line's start.
                            controller.seekTo(at)
                            free = false
                        }
                    }
                }
            }
            item {
                Box(Modifier.graphicsLayer { translationY = shiftOf(lyrics.lines.size, moves, clock) }) {
                    Credit(lyrics.source)
                }
            }
        }
    }
}

/** Lyrics you can feel: a tick as each line snaps into place, and a lighter
 *  one for each line passing the sung line's place as you scroll them. This
 *  phone's own setting (Settings > Lyrics), off at first; never synced. */
object LyricHaptics {
    private const val PREFS = "lyrics"
    private const val KEY = "haptics"
    var on by mutableStateOf(false)
        private set
    private var loaded = false

    fun load(context: android.content.Context) {
        if (loaded) return
        loaded = true
        on = context.getSharedPreferences(PREFS, android.content.Context.MODE_PRIVATE).getBoolean(KEY, false)
    }

    fun set(context: android.content.Context, value: Boolean) {
        on = value
        context.getSharedPreferences(PREFS, android.content.Context.MODE_PRIVATE).edit().putBoolean(KEY, value).apply()
    }
}

/** A tick for a line snapping into place, when Settings say so. `light` for
 *  lines passing under a finger. */
@Composable
private fun rememberLyricTick(): (light: Boolean) -> Unit {
    val haptics = LocalHapticFeedback.current
    val context = LocalContext.current
    remember { LyricHaptics.load(context) }
    return remember(haptics) {
        { light ->
            if (LyricHaptics.on) {
                haptics.performHapticFeedback(if (light) HapticFeedbackType.SegmentFrequentTick else HapticFeedbackType.SegmentTick)
            }
        }
    }
}

private val lineFont = 26.sp
private const val GROW = 1.04f
private val growEasing = CubicBezierEasing(0.45f, 0f, 0.2f, 1f)

/** Whether the line is sung on past the next one's start. It stays lit until
 *  it ends, so its last word fills to its end instead of jumping full as the
 *  focus moves on. */
@Composable
private fun stillSung(line: LyricLine, time: LongState): Boolean {
    val singing by remember(line, time) {
        derivedStateOf {
            line.syllables.isNotEmpty() && time.longValue >= line.start.toLong() && time.longValue < line.end.toLong()
        }
    }
    return singing
}

/** How a line looks as it becomes the sung one and stops being it. */
private class Lit(val active: Boolean, val fade: State<Float>, val grow: State<Float>, val unsung: State<Float>)

/** [rest] is how bright the line is while it isn't the one sung. */
@Composable
private fun rememberLit(active: Boolean, rest: Float) = Lit(
    active,
    animateFloatAsState(if (active) 1f else rest, tween(350, easing = EaseOut), label = "fade"),
    // The sung line grows.
    animateFloatAsState(if (active) GROW else 1f, tween(700, easing = growEasing), label = "grow"),
    // Its words yet to be sung dim as the line brightens, on the same curve,
    // so the two together never dip darker than the line was.
    animateFloatAsState(if (active) 0.4f else 1f, tween(350, easing = EaseOut), label = "unsung"),
)

/** A line's words, the same in the full lyrics, under the cover and over a
 *  video: always drawn the same way, sung or not, so they never shift as the
 *  line lights up, grows and settles back. */
@Composable
private fun LitLine(
    line: LyricLine,
    size: TextUnit,
    align: Int,
    lit: Lit,
    time: LongState,
    modifier: Modifier = Modifier,
    onHold: () -> Unit = {},
    onTap: ((Long) -> Unit)? = null,
) {
    // -1 to 1, where the line starts from.
    val side = when (align) {
        1 -> 1f
        2 -> 0f
        else -> -1f
    }
    Box(Modifier.fillMaxWidth(), contentAlignment = BiasAlignment(side, 0f)) {
        // Laid out narrower by the growth, so the sung line, drawn larger,
        // still fits the width. As the desktop wraps for the grown size.
        Box(
            Modifier
                .fillMaxWidth(1f / GROW)
                .graphicsLayer {
                    alpha = lit.fade.value
                    scaleX = lit.grow.value
                    scaleY = lit.grow.value
                    transformOrigin = TransformOrigin((side + 1f) / 2f, 0.5f)
                }
                .then(modifier),
        ) {
            if (line.syllables.isNotEmpty()) {
                Words(line.syllables, align, size, lit.active, time, lit.unsung, onHold, onTap)
            } else {
                Text(line.text, style = lyricStyle(size, align), modifier = Modifier.fillMaxWidth())
            }
        }
    }
}

/** The desktop's two blur levels, light and heavy, as standard deviations
 *  of 1.2 and 3.2: as radii, with what's between drawn between. */
private fun blurOf(level: Float): Dp = when {
    level <= 0f -> 0.dp
    level <= 1f -> (1.2f * level).dp
    else -> (1.2f + 3.5f * (level - 1f).coerceAtMost(1f)).dp
}

@Composable
private fun Line(
    line: LyricLine,
    active: Boolean,
    distance: Int,
    free: Boolean,
    time: LongState,
    modifier: Modifier,
    onHold: () -> Unit,
    onTap: (Long) -> Unit,
) {
    // Lines fade with distance from the one being sung.
    val rest = if (free) 0.6f else (0.42f - 0.03f * distance).coerceIn(0.28f, 0.42f)
    val lit = rememberLit(active, rest)
    // And go out of focus: 0 sharp, 1 a little, 2 a lot.
    val blur by animateFloatAsState(
        if (!free && distance > 1) minOf(2f, 0.6f * (distance - 1)) else 0f,
        tween(400, easing = EaseOut),
    )
    val align = line.align.toInt()
    val horizontal = when (align) {
        1 -> Alignment.End
        2 -> Alignment.CenterHorizontally
        else -> Alignment.Start
    }
    Column(
        modifier
            .fillMaxWidth()
            .tapOrHold({ onTap(line.start.toLong()) }, onHold)
            .padding(vertical = ROW_ROOM),
        horizontalAlignment = horizontal,
    ) {
        LitLine(line, lineFont, align, lit, time, Modifier.blur(blurOf(blur), BlurredEdgeTreatment.Unbounded), onHold, onTap)
        // Backing vocals come out from under their line while it is sung,
        // and tuck away after.
        if (line.background.isNotEmpty() || line.backgroundText.isNotBlank()) {
            val tenPx = with(LocalDensity.current) { 10.dp.roundToPx() }
            AnimatedVisibility(
                visible = active,
                enter = expandVertically(tween(300, easing = EaseOut)) +
                    fadeIn(tween(350, easing = EaseOut)) +
                    slideInVertically(tween(350, easing = EaseOut)) { -tenPx },
                exit = shrinkVertically(tween(300, easing = EaseOut)) +
                    fadeOut(tween(350, easing = EaseOut)) +
                    slideOutVertically(tween(350, easing = EaseOut)) { -tenPx },
            ) {
                Box(Modifier.padding(top = 4.dp).graphicsLayer { alpha = 0.85f }) {
                    if (line.background.isNotEmpty()) {
                        Words(line.background, align, lineFont * 0.6f, active, time, lit.unsung, onHold, onTap)
                    } else {
                        Text(line.backgroundText, style = lyricStyle(lineFont * 0.6f, align), modifier = Modifier.fillMaxWidth())
                    }
                }
            }
        }
        if (line.translation.isNotBlank()) {
            Text(
                line.translation,
                style = lyricStyle(lineFont * 0.6f, align).copy(fontWeight = FontWeight.Medium),
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp).graphicsLayer { alpha = lit.fade.value * 0.7f },
            )
        }
    }
}

@Composable
private fun Modifier.tapOrHold(onTap: () -> Unit, onHold: () -> Unit) =
    combinedClickable(remember { MutableInteractionSource() }, indication = null, onLongClick = onHold, onClick = onTap)

internal fun lyricStyle(size: TextUnit, align: Int, color: Color = Color.White) = TextStyle(
    fontFamily = Tonearm.font,
    fontWeight = FontWeight.Bold,
    fontSize = size,
    lineHeight = size * 1.3f,
    color = color,
    textAlign = when (align) {
        1 -> TextAlign.End
        2 -> TextAlign.Center
        else -> TextAlign.Start
    },
)

/** A line's syllables, grouped into words so a word never breaks across
 *  rows, each filling left to right as it is sung. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Words(
    syllables: List<Syllable>,
    align: Int,
    size: TextUnit,
    active: Boolean,
    time: LongState,
    unsung: State<Float>,
    onHold: () -> Unit = {},
    onWord: ((Long) -> Unit)? = null,
) {
    val words = remember(syllables) {
        val words = mutableListOf<MutableList<Syllable>>(mutableListOf())
        for (syllable in syllables) {
            words.last().add(syllable)
            if (syllable.text.endsWith(" ")) words.add(mutableListOf())
        }
        words.filter { it.isNotEmpty() }
    }
    val space = with(LocalDensity.current) { (size * 0.3f).toDp() }
    FlowRow(
        Modifier.fillMaxWidth(),
        horizontalArrangement = when (align) {
            1 -> Arrangement.spacedBy(space, Alignment.End)
            2 -> Arrangement.spacedBy(space, Alignment.CenterHorizontally)
            else -> Arrangement.spacedBy(space)
        },
    ) {
        for (word in words) {
            // A tap on a word plays from where it is sung.
            val tap = onWord?.let { seek ->
                Modifier.tapOrHold({ seek(word.first().start.toLong()) }, onHold)
            } ?: Modifier
            Row(tap) {
                for (syllable in word) SyllableText(syllable, size, active, time, unsung)
            }
        }
    }
}

/** How wide the soft edge of a word's fill is, as a share of the font size:
 *  the light that runs along the line. The desktop's (`SyllableView`). */
private const val FILL_EDGE = 0.6f

/** One syllable: faint until sung, then white from the left as far as the
 *  song has got through it, with a soft edge. Only the sung line's syllables
 *  fill; the rest are drawn whole. */
@Composable
private fun SyllableText(syllable: Syllable, fontSize: TextUnit, active: Boolean, time: LongState, unsung: State<Float>) {
    val start = syllable.start.toLong()
    val end = syllable.end.toLong()
    val text = syllable.text.trimEnd()
    val style = lyricStyle(fontSize, 0)
    if (!active) {
        Text(text, style = style)
        return
    }
    val laid = remember { mutableStateOf<TextLayoutResult?>(null) }
    Text(
        text,
        style = style,
        onTextLayout = { laid.value = it },
        modifier = Modifier.drawWithContent {
            val layout = laid.value ?: return@drawWithContent
            val waiting = Color.White.copy(alpha = unsung.value)
            val progress = ((time.longValue - start).toFloat() / (end - start).coerceAtLeast(1)).coerceIn(0f, 1f)
            if (progress <= 0f || progress >= 1f) {
                drawText(layout, color = if (progress <= 0f) waiting else Color.White)
            } else {
                val edge = FILL_EDGE * fontSize.toPx() / size.width.coerceAtLeast(1f)
                val reach = progress * (1 + edge)
                drawText(
                    layout,
                    Brush.horizontalGradient(
                        (reach - edge).coerceIn(0f, 1f) to Color.White,
                        reach.coerceIn(0f, 1f) to waiting,
                        endX = size.width,
                    ),
                )
            }
        },
    )
}

/** A wait's three dots, filling one after another as it runs. */
@Composable
private fun WaitDots(gap: LyricRow.Gap, time: LongState, modifier: Modifier) {
    Row(modifier, Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
        for (n in 0 until 3) {
            Box(
                Modifier
                    .size(10.dp)
                    .graphicsLayer {
                        val progress = ((time.longValue - gap.start).toFloat() / (gap.end - gap.start).coerceAtLeast(1))
                            .coerceIn(0f, 1f)
                        alpha = 0.25f + 0.75f * (progress * 3 - n).coerceIn(0f, 1f)
                    }
                    .clip(CircleShape)
                    .background(Color.White),
            )
        }
    }
}

/** Three dots that fill one after another through a long wait between
 *  lines. They take no room until the wait begins. */
@Composable
private fun Interlude(gap: LyricRow.Gap, active: Boolean, time: LongState, modifier: Modifier) {
    AnimatedVisibility(
        visible = active,
        modifier = modifier,
        enter = expandVertically(tween(300, easing = EaseOut)) + fadeIn(tween(300, easing = EaseOut)),
        exit = shrinkVertically(tween(300, easing = EaseOut)) + fadeOut(tween(300, easing = EaseOut)),
    ) {
        WaitDots(gap, time, Modifier.padding(start = 2.dp, top = 9.dp, bottom = 9.dp).height(34.dp))
    }
}

/** How far past a small window its lines are still drawn, so one leaving it
 *  rides out over the edge, and one coming in is there to ride in. */
private val PAST_WINDOW = 120.dp

/**
 * The lyrics as a small window shows them: the full lyrics' lines and
 * ripple, the line being sung at the top, no scrolling by hand. As in the full
 * lyrics only the lines in reach are made. As tall as its window, [height],
 * and drawn past it either way, so the window clips it. [arrival] brings the
 * lines in, and [faded] says how bright each is from how far down it ends.
 */
@Composable
private fun LyricWindow(
    lyrics: Lyrics,
    singing: Int,
    time: LongState,
    size: TextUnit,
    align: Int,
    height: Dp,
    list: LazyListState,
    arrival: LyricsIn? = null,
    faded: (Float) -> Float = { 1f },
) {
    val current = singing.coerceAtLeast(0)
    val moves = remember(lyrics) { mutableStateListOf<Move>() }
    val clock = rememberRippleClock(moves)
    val density = LocalDensity.current
    LaunchedEffect(lyrics, current) {
        // Jumps to the new line, the lines riding up from where they were.
        // After a seek to one out of reach they are just there.
        val now = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == current }
        if (now?.offset == 0) return@LaunchedEffect
        Snapshot.withMutableSnapshot {
            if (now == null) moves.clear() else moves.add(Move(now.offset.toFloat(), clock.longValue, current))
            list.requestScrollToItem(current)
        }
    }
    LazyColumn(
        Modifier
            .fillMaxWidth()
            .wrapContentHeight(Alignment.Top, unbounded = true)
            .offset(y = -PAST_WINDOW)
            .height(height + PAST_WINDOW * 2),
        state = list,
        contentPadding = PaddingValues(top = PAST_WINDOW, bottom = height + PAST_WINDOW),
        verticalArrangement = Arrangement.spacedBy(8.dp),
        userScrollEnabled = false,
    ) {
        itemsIndexed(lyrics.lines) { i, line ->
            Box(
                Modifier.fillMaxWidth().roomyLayer {
                    val shift = shiftOf(i, moves, clock)
                    translationY = shift
                    // By where it is drawn, so it brightens as it rides up
                    // rather than all at once; the sung one, at rest, is whole.
                    val near = faded(list.offsetOf(i) + shift + this.size.height)
                    alpha = if (i == current) near + (1f - near) * (1f - kotlin.math.abs(shift) / this.size.height).coerceIn(0f, 1f) else near
                },
            ) {
                val words = @Composable {
                    val active = lyrics.synced && (i == singing || stillSung(line, time))
                    LitLine(line, size, align, rememberLit(active, if (lyrics.synced) 0.5f else 1f), time)
                }
                if (arrival == null) words()
                else ArrivingLine(arrival, { with(density) { list.offsetOf(i).toDp() } }, line.text, lyricStyle(size, align), content = words)
            }
        }
    }
}

/** The line being sung, -1 before the first starts: none is lit then, as on
 *  the desktop. A small window still sits at the first. */
@Composable
private fun rememberSinging(lyrics: Lyrics, time: LongState): State<Int> =
    remember(lyrics, time) { derivedStateOf { lineAt(lyrics, time.longValue) } }

/** A small window's list, opening at the line being sung. */
@Composable
private fun rememberWindowList(lyrics: Lyrics, singing: Int): LazyListState =
    remember(lyrics) { LazyListState(singing.coerceAtLeast(0)) }

/**
 * The lyrics in a small window under the cover, as on the desktop's Now
 * playing: the line being sung at the top, the lines under it fading out. Tap
 * it to open the lyrics.
 */
@Composable
fun LyricsPreview(lyrics: Lyrics, time: LongState, arrival: LyricsIn, height: Dp, felt: Boolean, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    val singing by rememberSinging(lyrics, time)
    // Felt as each line rides up, while the lines show (not under the
    // full lyrics, which have their own).
    val tick = rememberLyricTick()
    val feel by rememberUpdatedState(felt)
    LaunchedEffect(lyrics) {
        snapshotFlow { singing }.drop(1).collect { if (lyrics.synced && feel && it >= 0) tick(false) }
    }
    val density = LocalDensity.current
    val fadeFrom = with(density) { (height - 20.dp).toPx() }
    val fadeOver = with(density) { 36.dp.toPx() }
    Box(
        modifier
            .fillMaxWidth()
            .height(height)
            .sideRoom()
            .clipToBounds()
            // The line under the sung one fades into the cut, and a line
            // rippling down from above comes in soft.
            .fadeEdges(top = 0.05f, bottom = 0.55f)
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onOpen)
            .padding(horizontal = SIDE_ROOM),
    ) {
        LyricWindow(
            lyrics, singing, time, 18.sp, align = 0, height, rememberWindowList(lyrics, singing), arrival,
            // Lines fade out as they reach the bottom.
            faded = { bottom -> (1f - (bottom - fadeFrom) / fadeOver).coerceIn(0.15f, 1f) },
        )
    }
}

/**
 * The line being sung along a fullscreen music video's foot: the Now
 * playing preview's lines and moves, centred, in a window one line tall.
 * White whatever the theme: it sits on the video, over a shade that keeps it
 * readable.
 */
@Composable
fun VideoLyricLine(lyrics: Lyrics, time: LongState, size: TextUnit, modifier: Modifier = Modifier) {
    val singing by rememberSinging(lyrics, time)
    val list = rememberWindowList(lyrics, singing)
    // As tall as the sung line, which a long one can wrap past.
    val tall by remember(list) {
        derivedStateOf { list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == singing.coerceAtLeast(0) }?.size ?: 0 }
    }
    val window by androidx.compose.animation.core.animateDpAsState(
        with(LocalDensity.current) { tall.toDp() },
        tween(300, easing = EaseOut),
        label = "window",
    )
    // Through a long wait between lines the line gives way to the three
    // dots, as in the full lyrics.
    val gaps = remember(lyrics) { rowsOf(lyrics).filterIsInstance<LyricRow.Gap>() }
    val gap by remember(lyrics) { derivedStateOf { gaps.firstOrNull { time.longValue >= it.start && time.longValue < it.end } } }
    val linesAlpha by animateFloatAsState(if (gap == null) 1f else 0f, tween(300), label = "linesAlpha")
    Box(modifier.fillMaxWidth().height(window).clipToBounds()) {
        gap?.let { WaitDots(it, time, Modifier.align(Alignment.Center)) }
        Box(Modifier.graphicsLayer { alpha = linesAlpha }) {
            LyricWindow(lyrics, singing, time, size, align = 2, PAST_WINDOW, list)
        }
    }
}

/** Room at each side for the blur of lyrics coming in, which [fadeEdges]
 *  would cut off. */
private val SIDE_ROOM = 16.dp

/** A layer the blur of what is in it can reach out of at the sides. */
internal fun Modifier.roomyLayer(block: GraphicsLayerScope.() -> Unit) =
    sideRoom().graphicsLayer(block).padding(horizontal = SIDE_ROOM)

/** Reaches [SIDE_ROOM] past each side; what is inside keeps that far in. */
private fun Modifier.sideRoom() = layout { measurable, constraints ->
    val more = SIDE_ROOM.roundToPx()
    val placeable = measurable.measure(constraints.copy(minWidth = constraints.maxWidth + 2 * more, maxWidth = constraints.maxWidth + 2 * more))
    layout(constraints.maxWidth, placeable.height) { placeable.place(-more, 0) }
}

/** Fades the content out at the top and bottom edges rather than cutting
 *  it off there: whole from `top` to `bottom`, as shares of the height. */
internal fun Modifier.fadeEdges(top: Float = 0.06f, bottom: Float = 0.88f) = this
    .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
    .drawWithContent {
        drawContent()
        drawRect(
            Brush.verticalGradient(
                0f to Color.Transparent,
                top to Color.Black,
                bottom to Color.Black,
                1f to Color.Transparent,
            ),
            blendMode = BlendMode.DstIn,
        )
    }
